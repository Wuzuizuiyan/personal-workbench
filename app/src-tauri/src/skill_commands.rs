//! Skill 修订闸门的 Tauri 命令（GUI 入口；apply/recover 仅 main 窗口）。
//!
//! 安全约定：
//! - 批准只收 `todo_id + fingerprint`，目标/内容从库内 `todo.note` 重读，前端原文/路径不参与；
//! - MCP/Pi 没有直达 skill 文件的写通道，也不提供「按路径读/写 skill」的命令；
//! - 本模块只做短连接与错误转 String，全部规则在 `domain::skills`。

use crate::commands::AppState;
use crate::db;
use crate::domain::skills;
use tauri::State;

/// 接口参考候选（自动生成物，编译期嵌入）：发布/升级候选也只能走本入口生成待审提案。
/// 生成器：`node scripts/generate-skill-reference.mjs`；漂移检查：`--check`。
pub(crate) const REFERENCE_CANDIDATE: &str = include_str!("../../generated/工作台接口参考.md");

fn conn(state: &State<AppState>) -> Result<db::GuardedConnection, String> {
    db::connect(&state.db_path).map_err(|e| e.to_string())
}

/// 只读目录。帮助和示例不会作为用户的 Skill 暴露给外部客户端。
#[derive(serde::Serialize)]
pub struct SkillCatalog {
    help: &'static [(&'static str, &'static str)],
    templates: &'static [(&'static str, &'static str)],
}

#[tauri::command]
pub fn skill_catalog(window: tauri::WebviewWindow) -> Result<SkillCatalog, String> {
    crate::desktop::require_main_window(&window)?;
    Ok(SkillCatalog {
        help: skills::HELP,
        templates: skills::TEMPLATES,
    })
}

#[tauri::command]
pub fn propose_skill_template(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    name: String,
) -> Result<String, String> {
    crate::desktop::require_main_window(&window)?;
    skills::propose_template(&*conn(&state)?, &name).map_err(|e| e.to_string())
}

/// 仅打开设置里解析出的本机目录，调用方不能指定路径。
#[tauri::command]
#[allow(deprecated)]
pub fn open_skills_dir(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: State<AppState>,
) -> Result<(), String> {
    crate::desktop::require_main_window(&window)?;
    let root = skills::skills_root(&*conn(&state)?);
    skills::target::check_root(&root).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    skills::target::check_root(&root).map_err(|e| e.to_string())?;
    let real = root.canonicalize().map_err(|e| e.to_string())?;
    let path = crate::commands::shell_open_path(&real)?;
    tauri_plugin_shell::ShellExt::shell(&app)
        .open(path, None)
        .map_err(|e| e.to_string())
}

/// 待审 skill 提案列表（仅未完成待办里的有效 note；note 非法者静默跳过）。
#[tauri::command]
pub fn list_skill_proposals(
    window: tauri::WebviewWindow,
    state: State<AppState>,
) -> Result<Vec<skills::proposal::SkillProposalSummary>, String> {
    crate::desktop::require_main_window(&window)?;
    skills::proposal::list(&*conn(&state)?).map_err(|e| e.to_string())
}

/// 预览：返回旧/新完整文本、行差异、fingerprint、base 版本与冲突。只读，不写文件。
#[tauri::command]
pub fn preview_skill_revision(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    todo_id: String,
) -> Result<skills::proposal::SkillProposalPreview, String> {
    crate::desktop::require_main_window(&window)?;
    skills::proposal::preview(&*conn(&state)?, &todo_id).map_err(|e| e.to_string())
}

/// 批准并应用：GUI 只提交预览里实际显示的 todo_id + fingerprint。
#[tauri::command]
pub fn apply_skill_revision(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    todo_id: String,
    fingerprint: String,
) -> Result<skills::store::SkillApplyOutcome, String> {
    crate::desktop::require_main_window(&window)?;
    skills::store::apply(&*conn(&state)?, &todo_id, &fingerprint).map_err(|e| e.to_string())
}

/// 恢复未完成 journal（替换前/后中断）；幂等。GUI 启动或设置页进入时可调用一次。
#[tauri::command]
pub fn recover_skill_transactions(
    window: tauri::WebviewWindow,
    state: State<AppState>,
) -> Result<Vec<skills::store::SkillRecoveryReport>, String> {
    crate::desktop::require_main_window(&window)?;
    skills::store::recover(&*conn(&state)?).map_err(|e| e.to_string())
}

/// 接口参考升级入口：当前已相同则不建；已有同候选提案则不重复；其余生成待审 backlog。
#[tauri::command]
pub fn ensure_skill_reference_proposal(
    window: tauri::WebviewWindow,
    state: State<AppState>,
) -> Result<skills::proposal::ReferenceProposalOutcome, String> {
    crate::desktop::require_main_window(&window)?;
    skills::proposal::ensure_reference_proposal(&*conn(&state)?, REFERENCE_CANDIDATE)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    /// 生成器必须已产出候选且头部可被 domain 审核（不启动 Tauri，只测嵌入内容的基本形状）。
    #[test]
    fn embedded_reference_candidate_is_reference_skill() {
        assert!(super::REFERENCE_CANDIDATE.starts_with("# Skill：工作台接口参考"));
        assert!(super::REFERENCE_CANDIDATE.contains("> class: 参考类"));
        assert!(super::REFERENCE_CANDIDATE.contains("> scope: global"));
        assert!(super::REFERENCE_CANDIDATE.contains("> inject: never"));
        assert!(super::REFERENCE_CANDIDATE.contains("自动生成，勿手改"));
        assert!(super::REFERENCE_CANDIDATE.contains("## 用途"));
        assert!(super::REFERENCE_CANDIDATE.contains("## 何时"));
        assert!(super::REFERENCE_CANDIDATE.contains("## 流程"));
        assert!(super::REFERENCE_CANDIDATE.contains("## 边界"));
    }
}
