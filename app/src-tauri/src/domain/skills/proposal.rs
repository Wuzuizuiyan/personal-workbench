//! Skill 修订提案：复用 `todo.note` 内的**严格 JSON**，不新增表。
//!
//! 固定字段（缺一/多一/类型不符即拒绝，`serde(deny_unknown_fields)`）：
//! ```json
//! {
//!   "version": "v0.3",
//!   "target": "工作台接口参考.md",
//!   "base_sha256": "<提案生成时目标文件的 SHA-256；目标不存在为 absent>",
//!   "content": "<完整目标文本>",
//!   "reason": "<修订理由>"
//! }
//! ```
//! 提案只存在于待办 note；审批时 GUI 只提交 `todo_id + fingerprint`，目标与内容**从库里重读**，
//! 前端原文/路径一律不信任。MCP/Pi 没有直达 skill 文件的写通道。

use super::sha256::sha256_hex;
use super::target::{self, ABSENT_SHA};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// 提案 JSON（严格字段，顺序即序列化顺序）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SkillProposal {
    pub version: String,
    pub target: String,
    pub base_sha256: String,
    pub content: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillProposalSummary {
    pub todo_id: String,
    pub title: String,
    pub target: String,
    pub version: String,
    pub reason: String,
    /// todo | doing（done 提案不进列表；重复批准由 apply 幂等处理）
    pub status: String,
    pub created_at: String,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffLine {
    /// same | add | remove
    pub kind: String,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillProposalPreview {
    pub todo_id: String,
    pub todo_title: String,
    pub todo_status: String,
    pub todo_done: bool,
    /// 相对 skills 根的目标（唯一可信来源 = 库内 note）
    pub target: String,
    pub scope: String,
    pub version: String,
    pub base_sha256: String,
    pub base_version: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    /// 只绑定 todo_id + 库内提案 JSON 的确定性摘要；GUI 审批回传它，不传内容
    pub fingerprint: String,
    pub old_text: Option<String>,
    pub new_text: String,
    pub diff: Vec<DiffLine>,
    /// 阻断应用的冲突（base 不匹配、路径非法、版本未递增…）
    pub conflicts: Vec<String>,
    /// 非阻断提示（目标已是提案内容的重试状态、项目尚不存在等）
    pub warnings: Vec<String>,
    pub can_apply: bool,
    pub is_new: bool,
    /// 上次应用在文件事务后中断：目标已等于新内容，重试只补 DB 完成
    pub resume: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReferenceProposalOutcome {
    /// created | exists | unchanged
    pub status: String,
    pub todo_id: Option<String>,
    pub version: Option<String>,
    pub target: String,
    pub message: String,
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn validate_fields(p: &SkillProposal) -> anyhow::Result<()> {
    if !target::is_valid_version(&p.version) {
        return Err(super::super::validation(format!(
            "提案 version 非法：{}（形如 v1.0）",
            p.version
        )));
    }
    target::normalize_relative(&p.target)?;
    if p.target.trim() != p.target {
        return Err(super::super::validation("提案 target 不能含首尾空白"));
    }
    if p.base_sha256 != ABSENT_SHA && !is_sha256(&p.base_sha256) {
        return Err(super::super::validation(
            "提案 base_sha256 必须是 64 位小写十六进制或 absent",
        ));
    }
    if p.content.trim().is_empty() {
        return Err(super::super::validation("提案 content 不能为空"));
    }
    if p.reason.trim().is_empty() {
        return Err(super::super::validation("提案 reason 不能为空"));
    }
    Ok(())
}

/// 解析 `todo.note` 内的严格 JSON；不访问文件系统。
pub fn parse_note(note: &str) -> anyhow::Result<SkillProposal> {
    let text = note.trim();
    if !text.starts_with('{') || !text.ends_with('}') {
        return Err(super::super::validation(
            "note 不是 skill 修订提案（要求严格 JSON 对象）",
        ));
    }
    let p: SkillProposal = serde_json::from_str(text)
        .map_err(|e| super::super::validation(format!("skill 提案 JSON 非法：{e}")))?;
    validate_fields(&p)?;
    Ok(p)
}

/// 生成严格 JSON note（pretty 输出便于人工审阅；字段集合固定）。
pub fn build_note(p: &SkillProposal) -> anyhow::Result<String> {
    validate_fields(p)?;
    serde_json::to_string_pretty(p)
        .map_err(|e| super::super::validation(format!("skill 提案序列化失败：{e}")))
}

/// 指纹：绑定 todo_id + 库内提案全文（含 base），与会话/前端无关。
pub fn fingerprint(todo_id: &str, p: &SkillProposal) -> String {
    let canonical = serde_json::to_string(p).unwrap_or_default();
    sha256_hex(format!("workbench-skill-proposal-v1\n{todo_id}\n{canonical}").as_bytes())
}

/// 由调用方给出目标/内容，读取当前目标计算 base_sha256 并做路径/内容/版本审核。
pub fn build_for_target(
    conn: &Connection,
    version: &str,
    target_rel: &str,
    content: &str,
    reason: &str,
) -> anyhow::Result<SkillProposal> {
    let t = target::validate_target(conn, target_rel)?;
    let meta = target::validate_content(&t, content)?;
    if !target::is_valid_version(version) {
        return Err(super::super::validation(format!(
            "提案 version 非法：{version}"
        )));
    }
    if meta.version != version {
        return Err(super::super::validation(format!(
            "提案 version「{version}」与内容头部 version「{}」不一致",
            meta.version
        )));
    }
    let snap = target::snapshot(&t)?;
    if let Some(old) = snap.meta.as_ref().map(|m| m.version.as_str()) {
        if !target::version_is_newer(version, old) {
            return Err(super::super::validation(format!(
                "提案版本未递增：当前 {old} → 提案 {version}"
            )));
        }
    }
    let p = SkillProposal {
        version: version.to_string(),
        target: t.relative.clone(),
        base_sha256: snap.sha256,
        content: content.to_string(),
        reason: reason.trim().to_string(),
    };
    validate_fields(&p)?;
    Ok(p)
}

fn find_project_id(conn: &Connection, project_name: &str) -> anyhow::Result<Option<String>> {
    let mut hits: Vec<String> = super::super::projects::list(conn, true)?
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(project_name))
        .map(|p| p.id)
        .collect();
    if hits.len() > 1 {
        return Err(super::super::validation(format!(
            "项目名「{project_name}」重复，提案无法归属唯一项目"
        )));
    }
    Ok(hits.pop())
}

/// 生成提案待办（backlog，note = 严格 JSON）。落盘仍必须走 GUI 审批。
pub fn create(
    conn: &Connection,
    version: &str,
    target_rel: &str,
    content: &str,
    reason: &str,
) -> anyhow::Result<super::super::model::Todo> {
    let p = build_for_target(conn, version, target_rel, content, reason)?;
    let note = build_note(&p)?;
    let t = target::validate_target(conn, &p.target)?;
    let project_id = match t.project_name.as_deref() {
        Some(name) => find_project_id(conn, name)?,
        None => None,
    };
    super::super::todos::create(
        &crate::db::context(conn),
        &super::super::todos::NewTodo {
            title: format!("Skill 修订：{} {}", t.stem, p.version),
            note: Some(note),
            project_id,
            ..Default::default()
        },
    )
}

/// 列表（仅未完成待办里的有效提案）。无效 note 静默跳过，不影响其他提案。
pub fn list(conn: &Connection) -> anyhow::Result<Vec<SkillProposalSummary>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM todos WHERE deleted=0 AND done=0 AND note LIKE '{%'
         ORDER BY created_at DESC, id DESC",
    )?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for id in ids {
        let Ok(todo) = super::super::todos::get(conn, &id) else {
            continue;
        };
        let Ok(p) = parse_note(&todo.note) else {
            continue;
        };
        out.push(SkillProposalSummary {
            todo_id: todo.id,
            title: todo.title,
            target: p.target,
            version: p.version,
            reason: p.reason,
            status: todo.status,
            created_at: todo.created_at,
            project_id: todo.project_id,
        });
    }
    Ok(out)
}

/// 行差异（LCS）；超过 4M 单元时退化为「公共前缀/后缀 + 中间整块增删」，不阻塞大文件预览。
pub fn line_diff(old: Option<&str>, new: &str) -> Vec<DiffLine> {
    let new_lines: Vec<&str> = new.split('\n').collect();
    let Some(old) = old else {
        return new_lines
            .iter()
            .enumerate()
            .map(|(i, l)| DiffLine {
                kind: "add".into(),
                old_line: None,
                new_line: Some(i + 1),
                text: (*l).to_string(),
            })
            .collect();
    };
    let old_lines: Vec<&str> = old.split('\n').collect();
    let (n, m) = (old_lines.len(), new_lines.len());
    if n.saturating_mul(m) > 4_000_000 {
        let mut out = Vec::new();
        let mut prefix = 0;
        while prefix < n && prefix < m && old_lines[prefix] == new_lines[prefix] {
            out.push(DiffLine {
                kind: "same".into(),
                old_line: Some(prefix + 1),
                new_line: Some(prefix + 1),
                text: old_lines[prefix].to_string(),
            });
            prefix += 1;
        }
        for i in prefix..n {
            out.push(DiffLine {
                kind: "remove".into(),
                old_line: Some(i + 1),
                new_line: None,
                text: old_lines[i].to_string(),
            });
        }
        for j in prefix..m {
            out.push(DiffLine {
                kind: "add".into(),
                old_line: None,
                new_line: Some(j + 1),
                text: new_lines[j].to_string(),
            });
        }
        return out;
    }

    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old_lines[i] == new_lines[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old_lines[i] == new_lines[j] {
            out.push(DiffLine {
                kind: "same".into(),
                old_line: Some(i + 1),
                new_line: Some(j + 1),
                text: old_lines[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffLine {
                kind: "remove".into(),
                old_line: Some(i + 1),
                new_line: None,
                text: old_lines[i].to_string(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: "add".into(),
                old_line: None,
                new_line: Some(j + 1),
                text: new_lines[j].to_string(),
            });
            j += 1;
        }
    }
    while i < n {
        out.push(DiffLine {
            kind: "remove".into(),
            old_line: Some(i + 1),
            new_line: None,
            text: old_lines[i].to_string(),
        });
        i += 1;
    }
    while j < m {
        out.push(DiffLine {
            kind: "add".into(),
            old_line: None,
            new_line: Some(j + 1),
            text: new_lines[j].to_string(),
        });
        j += 1;
    }
    out
}

fn project_name_for(conn: &Connection, project_id: Option<&str>) -> Option<String> {
    project_id.and_then(|id| super::super::projects::get(conn, id).ok().map(|p| p.name))
}

/// 预览：返回旧/新完整文本、行差异、指纹、base 版本与冲突；不写任何文件。
pub fn preview(conn: &Connection, todo_id: &str) -> anyhow::Result<SkillProposalPreview> {
    let todo = super::super::todos::get(conn, todo_id)?;
    let p = parse_note(&todo.note)?;
    let t = target::validate_target(conn, &p.target)?;
    let content_meta = target::validate_content(&t, &p.content)?;
    let snap = target::snapshot(&t)?;

    let mut conflicts = Vec::new();
    let mut warnings = Vec::new();
    let mut is_new = false;
    let mut resume = false;

    if p.base_sha256 == ABSENT_SHA {
        if let Some(_existing) = snap.text.as_deref() {
            if snap.sha256 == sha256_hex(p.content.as_bytes()) {
                resume = true;
                warnings.push(
                    "目标已是提案内容（上次应用在文件事务后中断）；重试只补完成待办，不重复历史"
                        .into(),
                );
            } else {
                conflicts.push("目标文件已存在，但提案按「新建」提交（基线为 absent）".into());
            }
        } else {
            is_new = true;
        }
    } else if snap.text.is_none() {
        conflicts.push("目标文件已不存在，提案基线丢失；请重新生成提案".into());
    } else if snap.sha256 != p.base_sha256 {
        if snap.sha256 == sha256_hex(p.content.as_bytes()) {
            resume = true;
            warnings.push(
                "目标已是提案内容（上次应用在文件事务后中断）；重试只补完成待办，不重复历史".into(),
            );
        } else {
            conflicts.push(format!(
                "base 冲突：目标当前内容已变化（提案 base {}，当前 {}）；请重新预览/重新生成提案",
                &p.base_sha256[..8.min(p.base_sha256.len())],
                &snap.sha256[..8.min(snap.sha256.len())]
            ));
        }
    }

    let base_version = snap.meta.as_ref().map(|m| m.version.clone());
    if p.version != content_meta.version {
        conflicts.push(format!(
            "提案 version「{}」与内容头部 version「{}」不一致",
            p.version, content_meta.version
        ));
    }
    if let Some(old) = base_version.as_deref() {
        if !resume && !target::version_is_newer(&content_meta.version, old) {
            conflicts.push(format!(
                "版本未递增：当前 {old} → 提案 {}（同版或降版不能覆盖）",
                content_meta.version
            ));
        }
    }

    let project_name = t.project_name.clone();
    if let Some(name) = project_name.as_deref() {
        let count = super::super::projects::list(conn, true)?
            .into_iter()
            .filter(|x| x.name.eq_ignore_ascii_case(name))
            .count();
        if count > 1 {
            conflicts.push(format!("项目名「{name}」重复，规则无法唯一归属"));
        } else if count == 0 {
            warnings.push(format!(
                "尚不存在同名项目「{name}」；规则落盘后在项目创建前不会被注入"
            ));
        }
    }

    if todo.done {
        conflicts.push("待办已完成；同一提案不会再应用（若目标已是提案内容则幂等返回）".into());
    }

    let fingerprint = fingerprint(&todo.id, &p);
    let old_text = snap.text.clone();
    let diff = line_diff(snap.text.as_deref(), &p.content);
    let target_rel = t.relative.clone();
    let scope = t.project_name.clone().unwrap_or_else(|| "global".into());
    Ok(SkillProposalPreview {
        todo_id: todo.id,
        todo_title: todo.title,
        todo_status: todo.status,
        todo_done: todo.done,
        target: target_rel,
        scope,
        version: p.version,
        base_sha256: p.base_sha256,
        base_version,
        project_id: todo.project_id.clone(),
        project_name: project_name_for(conn, todo.project_id.as_deref()),
        fingerprint,
        old_text,
        new_text: p.content,
        diff,
        can_apply: conflicts.is_empty() && !todo.done,
        is_new,
        resume,
        conflicts,
        warnings,
    })
}

/// 发布/升级候选入口：接口参考当前内容与候选相同 → 不建；已有同候选待办 → 不重复。
/// 候选版本不高于当前版本时自动递增补丁位（生成器可保持稳定版本，落盘前仍由人审）。
pub fn ensure_reference(
    conn: &Connection,
    candidate: &str,
) -> anyhow::Result<ReferenceProposalOutcome> {
    const TARGET: &str = "工作台接口参考.md";
    let t = target::validate_target(conn, TARGET)?;
    let meta = target::validate_content(&t, candidate)?;
    if meta.class != "参考类" || meta.scope != "global" || meta.inject != "never" {
        return Err(super::super::validation(
            "接口参考候选必须是 class=参考类 / scope=global / inject=never",
        ));
    }
    if meta.status != "active" {
        return Err(super::super::validation("接口参考候选必须是 status=active"));
    }
    let snap = target::snapshot(&t)?;
    if snap.text.as_deref() == Some(candidate) {
        return Ok(ReferenceProposalOutcome {
            status: "unchanged".into(),
            todo_id: None,
            version: Some(meta.version),
            target: TARGET.into(),
            message: "当前接口参考与候选完全一致，不生成提案".into(),
        });
    }

    let mut candidate = candidate.to_string();
    let mut version = meta.version.clone();
    if let Some(old) = snap.meta.as_ref().map(|m| m.version.as_str()) {
        if !target::version_is_newer(&version, old) {
            version = target::next_version(old)?;
            candidate = target::replace_header_version(&candidate, &version)?;
            target::validate_content(&t, &candidate)?;
        }
    }

    let p = build_for_target(
        conn,
        &version,
        TARGET,
        &candidate,
        "MCP 工具契约 + 权威业务口径自动生成候选；发布/升级须经 GUI 审校后落盘",
    )?;
    for item in list(conn)? {
        if item.target != p.target {
            continue;
        }
        if let Ok(existing) = super::super::todos::get(conn, &item.todo_id) {
            if let Ok(existing_p) = parse_note(&existing.note) {
                if existing_p.content == p.content {
                    return Ok(ReferenceProposalOutcome {
                        status: "exists".into(),
                        todo_id: Some(item.todo_id),
                        version: Some(item.version),
                        target: TARGET.into(),
                        message: "已有同候选待审提案，不重复创建".into(),
                    });
                }
            }
        }
    }
    let todo = create(conn, &version, TARGET, &candidate, &p.reason)?;
    Ok(ReferenceProposalOutcome {
        status: "created".into(),
        todo_id: Some(todo.id),
        version: Some(version),
        target: TARGET.into(),
        message: "已生成待审提案（backlog）；必须经 GUI 预览并人工批准才会落盘".into(),
    })
}

/// 语义化别名；行为与 `ensure_reference` 完全一致。
pub fn ensure_reference_proposal(
    conn: &Connection,
    candidate: &str,
) -> anyhow::Result<ReferenceProposalOutcome> {
    ensure_reference(conn, candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn setup() -> (Connection, TempDir) {
        let conn = crate::db::test_conn();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
            [root.display().to_string()],
        )
        .unwrap();
        (conn, tmp)
    }

    fn body(version: &str, extra: &str) -> String {
        format!(
            "# Skill：工作台速览\n\n> name: 工作台速览\n> class: 流程类\n> scope: global\n> version: {version}\n> status: active\n> updated: 2026-10-21\n> inject: always\n\n## 用途\n\n速览。\n\n## 边界\n\n{extra}\n"
        )
    }

    fn write_target(tmp: &TempDir, text: &str) {
        fs::write(tmp.path().join("skills/工作台速览.md"), text).unwrap();
    }

    #[test]
    fn strict_json_roundtrip_rejects_missing_extra_and_bad_types() {
        let p = SkillProposal {
            version: "v0.2".into(),
            target: "工作台速览.md".into(),
            base_sha256: ABSENT_SHA.into(),
            content: body("v0.2", "旧"),
            reason: "补充".into(),
        };
        let note = build_note(&p).unwrap();
        assert_eq!(parse_note(&note).unwrap(), p);
        let mut v: serde_json::Value = serde_json::from_str(&note).unwrap();
        v.as_object_mut()
            .unwrap()
            .insert("extra".into(), serde_json::json!(1));
        assert!(parse_note(&v.to_string()).is_err());
        v.as_object_mut().unwrap().remove("extra");
        v.as_object_mut().unwrap().remove("reason");
        assert!(parse_note(&v.to_string()).is_err());
        let mut v: serde_json::Value = serde_json::from_str(&note).unwrap();
        v["version"] = serde_json::json!(2);
        assert!(parse_note(&v.to_string()).is_err());
        assert!(parse_note("不是 JSON").is_err());
        assert!(parse_note("[1,2]").is_err());
    }

    #[test]
    fn preview_shows_old_new_diff_fingerprint_and_conflicts() {
        let (conn, tmp) = setup();
        write_target(&tmp, &body("v0.1", "旧边界"));
        let todo = create(
            &conn,
            "v0.2",
            "工作台速览.md",
            &body("v0.2", "新边界"),
            "补充边界",
        )
        .unwrap();
        // 未批准：目标文件未变
        assert_eq!(
            fs::read_to_string(tmp.path().join("skills/工作台速览.md")).unwrap(),
            body("v0.1", "旧边界")
        );
        let pv = preview(&conn, &todo.id).unwrap();
        assert_eq!(
            pv.old_text.as_deref(),
            Some(body("v0.1", "旧边界").as_str())
        );
        assert_eq!(pv.new_text, body("v0.2", "新边界"));
        assert!(pv.can_apply);
        assert_eq!(pv.version, "v0.2");
        assert_eq!(pv.base_version.as_deref(), Some("v0.1"));
        assert_eq!(pv.fingerprint.len(), 64);
        assert!(pv
            .diff
            .iter()
            .any(|d| d.kind == "remove" && d.text.contains("旧边界")));
        assert!(pv
            .diff
            .iter()
            .any(|d| d.kind == "add" && d.text.contains("新边界")));

        // base 被外部改动 → 冲突，不可应用
        write_target(&tmp, &body("v0.1", "别人改过"));
        let pv2 = preview(&conn, &todo.id).unwrap();
        assert!(!pv2.can_apply);
        assert!(pv2.conflicts.iter().any(|c| c.contains("base 冲突")));

        // 同提案指纹稳定；note 改内容后指纹变化
        assert_eq!(
            pv.fingerprint,
            preview(&conn, &todo.id).unwrap().fingerprint
        );
    }

    #[test]
    fn ensure_reference_creates_once_then_unchanged_and_bumps_version() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        let reference = |v: &str, tool_line: &str| {
            format!(
                "# Skill：工作台接口参考\n\n> name: 工作台接口参考\n> class: 参考类\n> scope: global\n> version: {v}\n> status: active\n> updated: 2026-10-21\n> inject: never\n\n## 用途\n\n接口参考。\n\n## 流程\n\n{tool_line}\n\n## 边界\n\n自动生成。\n"
            )
        };
        fs::write(root.join("工作台接口参考.md"), reference("v0.2", "tool A")).unwrap();
        let cand = reference("v0.3", "tool A + B");
        let first = ensure_reference(&conn, &cand).unwrap();
        assert_eq!(first.status, "created");
        let second = ensure_reference(&conn, &cand).unwrap();
        assert_eq!(second.status, "exists");
        assert_eq!(first.todo_id, second.todo_id);
        assert_eq!(list(&conn).unwrap().len(), 1);

        // 当前已与候选相同 → 不建
        fs::write(root.join("工作台接口参考.md"), &cand).unwrap();
        let same = ensure_reference(&conn, &cand).unwrap();
        assert_eq!(same.status, "unchanged");

        // 内容变化但版本相同 → 自动递增补丁位（仍需 GUI 批准）
        let cand2 = reference("v0.3", "tool A + B + C");
        let bumped = ensure_reference(&conn, &cand2).unwrap();
        assert_eq!(bumped.status, "created");
        assert_eq!(bumped.version.as_deref(), Some("v0.4"));
    }

    #[test]
    fn project_scope_and_version_audit() {
        let (conn, tmp) = setup();
        let p = super::super::super::projects::create(&crate::db::context(&conn), "星屑旅人", "#c2843a", None).unwrap();
        let content = "# Skill：项目规矩\n\n> name: 项目规矩\n> class: 约定类\n> scope: 星屑旅人\n> version: v0.1\n> status: active\n> updated: 2026-10-21\n> inject: always\n\n## 用途\n\n项目规矩。\n";
        let todo = create(
            &conn,
            "v0.1",
            "projects/星屑旅人/项目规矩.md",
            content,
            "新建项目规矩",
        )
        .unwrap();
        assert_eq!(todo.project_id.as_deref(), Some(p.id.as_str()));
        let pv = preview(&conn, &todo.id).unwrap();
        assert!(pv.is_new);
        assert_eq!(pv.scope, "星屑旅人");
        // 预览新提案不得在批准前写入目标文件。
        assert!(!tmp.path().join("skills/projects/星屑旅人/项目规矩.md").exists());
        // 版本与 target 头部不一致 → 拒绝
        assert!(create(&conn, "v0.2", "projects/星屑旅人/项目规矩.md", content, "x").is_err());
    }

    #[test]
    fn rejects_path_escape_and_absolute_targets_before_todo() {
        let (conn, _tmp) = setup();
        for bad in [
            "../逃逸.md",
            "projects/../逃逸.md",
            "C:/逃逸.md",
            "\\\\server\\share\\逃逸.md",
            "工作台速览.md:ads",
            "CON.md",
        ] {
            let err = create(&conn, "v0.2", bad, &body("v0.2", "x"), "逃逸").unwrap_err();
            assert!(
                err.to_string().contains("目标") || err.to_string().contains("拒绝"),
                "{bad}: {err}"
            );
        }
        assert!(list(&conn).unwrap().is_empty(), "非法目标不得产生提案待办");
    }
}
