//! Skill 送达：**一个函数**产出 always 内联内容、按需索引与资源指针。
//!
//! 送达规则：
//! - 全局 `active` + `inject: always` + 非参考类 → 全文内联；
//! - 当前项目（scope = 该项目名）`active` 非参考类 → 全文内联（项目规矩随活儿走）；
//! - 参考类 / `inject: never` → 只给 resource 指针，永不内联；
//! - 全局 `on-demand` → 只进索引，由业务 resource 工具按需读取，**不做关键词猜测自动执行**；
//! - `draft` / `deprecated` / 未知状态 → 不注入、不索引，只在 skipped 里说明原因。
//!
//! 项目隔离：项目 skill 只按**当前项目目录**扫描；同名 stem 不会跨项目或回落全局匹配。

use super::target::{self, is_link};
use super::SkillMeta;
use rusqlite::Connection;
use serde::Serialize;
use std::path::{Path, PathBuf};
use workbench_mcp::resources::skill_uri;

#[derive(Debug, Clone, Serialize)]
pub struct SkillInline {
    pub name: String,
    pub class: String,
    pub scope: String,
    pub version: String,
    /// 全文（已落盘、用户批准的当前版）
    pub content: String,
    pub uri: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillEntry {
    pub name: String,
    pub class: String,
    pub scope: String,
    pub version: String,
    pub status: String,
    pub inject: String,
    pub audience: String,
    /// 业务 resource 工具读取入口；不暴露绝对路径
    pub uri: String,
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillSkipped {
    pub name: String,
    pub scope: String,
    pub status: String,
    pub inject: String,
    pub reason: String,
}

/// 一次送达的完整结果。GUI 预览/调试与 prompt 注入共用同一份，禁止各自再扫目录。
#[derive(Debug, Clone, Serialize)]
pub struct SkillDelivery {
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub inline: Vec<SkillInline>,
    pub index: Vec<SkillEntry>,
    pub pointers: Vec<SkillEntry>,
    pub skipped: Vec<SkillSkipped>,
}

fn purpose_of(src: &str) -> String {
    let mut lines = src.lines();
    let mut hit = false;
    let mut buf = String::new();
    for line in lines.by_ref() {
        let t = line.trim_start();
        if !hit {
            if t.starts_with("## 用途") {
                hit = true;
            }
            continue;
        }
        if t.starts_with("## ") {
            break;
        }
        let t = t.trim();
        if t.is_empty() {
            if !buf.is_empty() {
                break;
            }
            continue;
        }
        if !buf.is_empty() {
            buf.push(' ');
        }
        buf.push_str(t);
    }
    let mut out: String = buf.chars().take(160).collect();
    if buf.chars().count() > 160 {
        out.push('…');
    }
    out
}

fn is_skill_file(path: &Path) -> Option<String> {
    if is_link(path) {
        return None;
    }
    let md = std::fs::symlink_metadata(path).ok()?;
    if !md.is_file() {
        return None;
    }
    if path.extension().and_then(|e| e.to_str()) != Some("md") {
        return None;
    }
    let stem = path.file_stem().and_then(|s| s.to_str())?.to_string();
    if stem.starts_with('.') {
        return None;
    }
    Some(stem)
}

/// 扫描一个 scope 目录（全局根或某项目目录）的顶层 skill；链接与不可读文件跳过。
fn scan_scope(dir: &Path) -> anyhow::Result<Vec<(SkillMeta, String)>> {
    if !dir.is_dir() || is_link(dir) {
        return Ok(Vec::new());
    }
    let mut out: Vec<(SkillMeta, String)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let Some(stem) = is_skill_file(&path) else {
            continue;
        };
        // 单个文件不可读/非 UTF-8 不拖垮整次送达（同既有索引纪律）
        let Ok(src) = std::fs::read_to_string(&path) else {
            eprintln!("[skills] 跳过不可读文件 {}", path.display());
            continue;
        };
        if src.len() as u64 > target::MAX_SKILL_BYTES {
            eprintln!("[skills] 跳过超过上限文件 {}", path.display());
            continue;
        }
        out.push((super::parse_meta(&stem, &path, &src), src));
    }
    out.sort_by(|a, b| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()));
    Ok(out)
}

fn duplicate_project_names(conn: &Connection, name: &str) -> anyhow::Result<usize> {
    Ok(super::super::projects::list(conn, true)?
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .count())
}

/// 找项目目录（`skills/projects/{项目名}`）：大小写不敏感匹配但必须唯一；链接目录不进入。
fn find_project_dir(conn: &Connection, project_name: &str) -> anyhow::Result<Option<PathBuf>> {
    let root = super::skills_root(conn);
    target::check_root(&root)?;
    let projects = root.join("projects");
    if !projects.is_dir() {
        return Ok(None);
    }
    if is_link(&projects) {
        return Err(super::super::validation(format!(
            "skills/projects 是符号链接/junction，拒绝跟随：{}",
            projects.display()
        )));
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(&projects)? {
        let entry = entry?;
        let path = entry.path();
        if is_link(&path) || !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.eq_ignore_ascii_case(project_name) {
            found.push(path);
        }
    }
    if found.len() > 1 {
        return Err(super::super::validation(format!(
            "项目目录大小写重名，无法唯一定位项目 skill：{project_name}"
        )));
    }
    Ok(found.pop())
}

fn resolve_project(conn: &Connection, project_id: &str) -> anyhow::Result<String> {
    let project = super::super::projects::get(conn, project_id)?;
    if duplicate_project_names(conn, &project.name)? > 1 {
        return Err(super::super::validation(format!(
            "项目名「{}」重复，无法唯一定位项目 skill（请先改名）",
            project.name
        )));
    }
    Ok(project.name)
}

fn classify(m: &SkillMeta, project_scope: bool) -> &'static str {
    if m.status != "active" {
        return "skip";
    }
    if m.class == "参考类" || m.inject == "never" {
        return "pointer";
    }
    if project_scope {
        return "inline";
    }
    match m.inject.as_str() {
        "always" => "inline",
        "on-demand" | "" => "index",
        _ => "skip",
    }
}

fn push_entries(
    scope: &str,
    project_id: Option<&str>,
    list: Vec<(SkillMeta, String)>,
    out: &mut SkillDelivery,
) {
    let mut seen: Vec<String> = Vec::new();
    for (m, src) in list {
        // 路径/目录 scope 与头部 scope 必须一致：不一致的存量文件不得被当作当前项目规则注入
        if m.scope != scope {
            out.skipped.push(SkillSkipped {
                name: m.name,
                scope: scope.to_string(),
                status: m.status,
                inject: m.inject,
                reason: format!(
                    "头部 scope「{}」与目录 scope「{scope}」不一致，已跳过",
                    m.scope
                ),
            });
            continue;
        }
        let key = m.stem.to_lowercase();
        if seen.contains(&key) {
            out.skipped.push(SkillSkipped {
                name: m.name,
                scope: scope.to_string(),
                status: m.status,
                inject: m.inject,
                reason: "同一 scope 内 stem 大小写重名，已跳过歧义项".into(),
            });
            continue;
        }
        seen.push(key);
        match classify(&m, project_id.is_some()) {
            "inline" => out.inline.push(SkillInline {
                name: m.name,
                class: m.class,
                scope: scope.to_string(),
                version: m.version,
                content: src,
                uri: skill_uri(project_id, &m.stem),
            }),
            "index" => out.index.push(SkillEntry {
                name: m.name,
                class: m.class,
                scope: scope.to_string(),
                version: m.version,
                status: m.status,
                inject: m.inject,
                audience: m.audience,
                uri: skill_uri(project_id, &m.stem),
                purpose: purpose_of(&src),
            }),
            "pointer" => out.pointers.push(SkillEntry {
                name: m.name,
                class: m.class,
                scope: scope.to_string(),
                version: m.version,
                status: m.status,
                inject: m.inject,
                audience: m.audience,
                uri: skill_uri(project_id, &m.stem),
                purpose: purpose_of(&src),
            }),
            _ => {
                let reason = if m.status != "active" {
                    format!("status={}，不自动注入", m.status)
                } else {
                    format!("未知 inject={}，不自动注入", m.inject)
                };
                out.skipped.push(SkillSkipped {
                    name: m.name,
                    scope: scope.to_string(),
                    status: m.status,
                    inject: m.inject,
                    reason,
                });
            }
        }
    }
}

/// 统一送达入口：`project_id=None` = 仅全局；`Some` = 全局 + 该项目规矩。
pub fn delivery(conn: &Connection, project_id: Option<&str>) -> anyhow::Result<SkillDelivery> {
    let root = super::skills_root(conn);
    target::check_root(&root)?;
    let mut out = SkillDelivery {
        project_id: project_id.map(str::to_string),
        project_name: None,
        inline: Vec::new(),
        index: Vec::new(),
        pointers: Vec::new(),
        skipped: Vec::new(),
    };
    push_entries("global", None, scan_scope(&root)?, &mut out);
    if let Some(pid) = project_id {
        let name = resolve_project(conn, pid)?;
        let dir = find_project_dir(conn, &name)?;
        if let Some(dir) = dir {
            out.project_name = Some(name.clone());
            push_entries(&name, Some(pid), scan_scope(&dir)?, &mut out);
        } else {
            out.project_name = Some(name);
        }
    }
    Ok(out)
}

/// read_scoped 先把项目 UUID 解析成唯一项目名。此处只按该名称和已解码的文件名查找。
/// 只在该项目目录内查找，绝不回落到全局或其他项目。
pub fn read_project_skill(
    conn: &Connection,
    project_name: &str,
    name: &str,
) -> anyhow::Result<(SkillMeta, String)> {
    if duplicate_project_names(conn, project_name)? != 1 {
        return Err(super::super::validation(format!(
            "未知或重名项目：{project_name}"
        )));
    }
    let dir = find_project_dir(conn, project_name)?
        .ok_or_else(|| super::super::validation(format!("项目没有 skill 目录：{project_name}")))?;
    let key = name.trim().to_lowercase();
    let mut hits: Vec<(SkillMeta, String)> = scan_scope(&dir)?
        .into_iter()
        .filter(|(m, _)| m.stem.to_lowercase() == key)
        .collect();
    if hits.len() > 1 {
        return Err(super::super::validation(format!(
            "项目「{project_name}」内 skill 大小写重名，拒绝歧义读取：{name}"
        )));
    }
    if let Some((m, _)) = hits.first() {
        if m.scope != project_name {
            return Err(super::super::validation(format!(
                "项目 skill「{name}」头部 scope「{}」与项目「{project_name}」不一致",
                m.scope
            )));
        }
    }
    hits.pop()
        .ok_or_else(|| super::super::validation(format!("未知项目 skill：{project_name}/{name}")))
}

/// 读取（按项目 id 作用域）：`None` = 现有全局 `get`（兼容旧 resource）；`Some` = 只读该项目。
/// `name` 为已解码 skill 名（URI 解码由调用方完成一次），本函数不再 decode。
pub fn read_scoped(
    conn: &Connection,
    project_id: Option<&str>,
    name: &str,
) -> anyhow::Result<(SkillMeta, String)> {
    match project_id {
        None => super::get(conn, name),
        Some(pid) => {
            let project_name = resolve_project(conn, pid)?;
            read_project_skill(conn, &project_name, name)
        }
    }
}

/// 生成 workbench://project-skills/{project_id} 的 Markdown 索引。
pub fn render_index(conn: &Connection, project_id: Option<&str>) -> anyhow::Result<String> {
    let d = delivery(conn, project_id)?;
    let mut md = String::from("# Skill 送达索引\n\n");
    match (&d.project_name, &d.project_id) {
        (Some(name), Some(id)) => md.push_str(&format!("> 项目：{name}（`{id}`）\n\n")),
        _ => md.push_str("> 项目：全局（未指定当前项目）\n\n"),
    }
    md.push_str(&format!(
        "> 常驻内联 {} · 按需索引 {} · 参考指针 {} · 未生效 {}\n\n",
        d.inline.len(),
        d.index.len(),
        d.pointers.len(),
        d.skipped.len()
    ));
    md.push_str("## 已内联的规则（无需再次读取）\n\n");
    if d.inline.is_empty() {
        md.push_str("- （无）\n");
    }
    for s in &d.inline {
        md.push_str(&format!(
            "- {}（{}，{}，{}）\n",
            s.name, s.scope, s.class, s.version
        ));
    }
    md.push_str("\n## 按需索引（on-demand，需要时用 resource 读取）\n\n");
    if d.index.is_empty() {
        md.push_str("- （无）\n");
    }
    for s in &d.index {
        md.push_str(&format!(
            "- {} — `{}`（{}，{}）{}\n",
            s.name,
            s.uri,
            s.class,
            s.version,
            if s.purpose.is_empty() {
                String::new()
            } else {
                format!("：{}", s.purpose)
            }
        ));
    }
    md.push_str("\n## 参考类 / 显式指针\n\n");
    if d.pointers.is_empty() {
        md.push_str("- （无）\n");
    }
    for s in &d.pointers {
        md.push_str(&format!(
            "- {} — `{}`（{}，{}）\n",
            s.name, s.uri, s.class, s.version
        ));
    }
    md.push_str("\n## 未生效（不注入、不执行）\n\n");
    if d.skipped.is_empty() {
        md.push_str("- （无）\n");
    }
    for s in &d.skipped {
        md.push_str(&format!("- {}（{}）：{}\n", s.name, s.scope, s.reason));
    }
    Ok(md)
}

/// prompt 注入段（`【技能】`）：主 agent 在 `agent_dispatch::build_dispatch_prompt`
/// 上下文段之后拼接；空送达返回空串。参考类只给指针，不把正文塞进 prompt。
pub fn render_injection(conn: &Connection, project_id: Option<&str>) -> anyhow::Result<String> {
    let d = delivery(conn, project_id)?;
    if d.inline.is_empty() && d.index.is_empty() && d.pointers.is_empty() {
        return Ok(String::new());
    }
    let mut md = String::new();
    if !d.inline.is_empty() {
        md.push_str("### 常驻规则（已内联全文）\n\n");
        for s in &d.inline {
            md.push_str(&format!(
                "#### {}（{} · {} · {}）\n\n{}\n\n",
                s.name,
                s.scope,
                s.class,
                s.version,
                s.content.trim_end()
            ));
        }
    }
    if !d.index.is_empty() {
        md.push_str("### 按需读取（不自动执行；需要时读 resource）\n\n");
        for s in &d.index {
            md.push_str(&format!(
                "- {} — `{}`{}\n",
                s.name,
                s.uri,
                if s.purpose.is_empty() {
                    String::new()
                } else {
                    format!("：{}", s.purpose)
                }
            ));
        }
        md.push('\n');
    }
    if !d.pointers.is_empty() {
        md.push_str("### 参考指针（体量大/易漂移，现用现拉）\n\n");
        for s in &d.pointers {
            md.push_str(&format!("- {} — `{}`\n", s.name, s.uri));
        }
    }
    Ok(md)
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
        fs::create_dir_all(root.join("projects")).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
            [root.display().to_string()],
        )
        .unwrap();
        (conn, tmp)
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel.replace('\\', "/"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn skill(name: &str, class: &str, scope: &str, status: &str, inject: &str) -> String {
        format!(
            "# Skill：{name}\n\n> name: {name}\n> class: {class}\n> scope: {scope}\n> version: v1.0\n> status: {status}\n> updated: 2026-10-21\n> inject: {inject}\n\n## 用途\n\n{name}用途（{scope}）。\n\n## 边界\n\n边界。\n"
        )
    }

    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                assert!(i + 2 < bytes.len(), "截断的 percent-encode：{s}");
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn delivery_classifies_inline_index_pointer_and_skips_unapproved() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        write(
            &root,
            "常驻.md",
            &skill("常驻", "流程类", "global", "active", "always"),
        );
        write(
            &root,
            "按需.md",
            &skill("按需", "流程类", "global", "active", "on-demand"),
        );
        write(
            &root,
            "参考.md",
            &skill("参考", "参考类", "global", "active", "always"),
        );
        write(
            &root,
            "草稿.md",
            &skill("草稿", "约定类", "global", "draft", "always"),
        );
        write(
            &root,
            "废弃.md",
            &skill("废弃", "约定类", "global", "deprecated", "always"),
        );
        write(
            &root,
            "指针.md",
            &skill("指针", "参考类", "global", "active", "never"),
        );

        let d = delivery(&conn, None).unwrap();
        let names = |v: &[SkillInline]| v.iter().map(|x| x.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&d.inline), vec!["常驻".to_string()]);
        assert_eq!(
            d.index.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            vec!["按需"]
        );
        let pointers: Vec<&str> = d.pointers.iter().map(|x| x.name.as_str()).collect();
        assert!(pointers.contains(&"参考"));
        assert!(pointers.contains(&"指针"));
        let skipped: Vec<&str> = d.skipped.iter().map(|x| x.name.as_str()).collect();
        assert!(skipped.contains(&"草稿"));
        assert!(skipped.contains(&"废弃"));
        assert!(d.inline.iter().all(|x| !x.content.is_empty()));
        assert_eq!(d.index[0].uri, skill_uri(None, "按需"));
    }

    #[test]
    fn uri_percent_encoding_roundtrips_special_names_and_scopes() {
        let (conn, tmp) = setup();
        let ctx = crate::db::context(&conn);
        let root = tmp.path().join("skills");
        let project_a = "星屑#1 100% (β)";
        let project_b = "深海 #2 100% (γ)";
        let a = super::super::super::projects::create(&ctx, project_a, "#c2843a", None).unwrap();
        let _b = super::super::super::projects::create(&ctx, project_b, "#5b8def", None).unwrap();
        let stem = "项目#规矩 100% (β)";
        write(
            &root,
            &format!("projects/{project_a}/{stem}.md"),
            &skill(stem, "约定类", project_a, "active", "always"),
        );
        write(
            &root,
            &format!("projects/{project_b}/{stem}.md"),
            &skill(stem, "约定类", project_b, "active", "always"),
        );
        let global_stem = "全局#规则 100% (β)";
        write(
            &root,
            &format!("{global_stem}.md"),
            &skill(global_stem, "流程类", "global", "active", "on-demand"),
        );

        // 编码是逐段标准 percent-encode：保留 unreserved，其余（含中文/#/%/空格/括号）编码
        let uri = delivery(&conn, Some(&a.id))
            .unwrap()
            .inline
            .into_iter()
            .find(|item| item.name == stem)
            .unwrap()
            .uri;
        assert!(uri.starts_with("workbench://project-skill/"));
        assert!(!uri.contains('#'), "raw # 不得出现在 URI：{uri}");
        assert!(!uri.contains(' '), "raw 空格不得出现在 URI：{uri}");
        assert!(
            !uri.contains('(') && !uri.contains(')'),
            "括号必须编码：{uri}"
        );
        assert!(!uri.contains('星'), "中文必须 percent-encode：{uri}");
        assert!(uri.contains("%23") && uri.contains("%25") && uri.contains("%20"));
        assert!(uri.contains("%28") && uri.contains("%29"));
        assert_eq!(skill_uri(None, "A-z_0.~"), "workbench://skill/A-z_0.~");

        let rest = uri.strip_prefix("workbench://project-skill/").unwrap();
        let (enc_scope, enc_name) = rest.split_once('/').unwrap();
        let decoded_scope = percent_decode(enc_scope);
        let decoded_name = percent_decode(enc_name);
        assert_eq!(decoded_scope, a.id);
        assert_eq!(decoded_name, stem);

        // 读取方 decode 一次后传入已解码参数；不能重复 decode，也不能跨项目匹配
        let (_, text_a) = read_scoped(&conn, Some(&decoded_scope), &decoded_name).unwrap();
        assert!(text_a.contains(stem) && text_a.contains(project_a));
        assert!(!text_a.contains(project_b), "项目 A 不得读到项目 B 正文");
        let (_, text_b) = read_project_skill(&conn, project_b, stem).unwrap();
        assert!(text_b.contains(project_b));
        assert!(!text_b.contains(project_a), "项目 B 不得读到项目 A 正文");

        // B 独有的特殊名，用 A 的项目名读取必须拒绝（跨项目不回落）
        let b_only = "仅深海#% (x)";
        write(
            &root,
            &format!("projects/{project_b}/{b_only}.md"),
            &skill(b_only, "约定类", project_b, "active", "always"),
        );
        assert!(
            read_project_skill(&conn, project_a, b_only).is_err(),
            "A 项目不得匹配 B 项目独有 skill"
        );

        // 全局 URI 往返：decode 一次后回全局 get，仍按原始特殊名命中
        let g_uri = skill_uri(None, global_stem);
        assert!(!g_uri.contains('#') && !g_uri.contains(' '));
        let decoded_global = percent_decode(g_uri.strip_prefix("workbench://skill/").unwrap());
        assert_eq!(decoded_global, global_stem);
        let (_, global_text) = super::super::get(&conn, &decoded_global).unwrap();
        assert!(global_text.contains(global_stem));
    }

    #[test]
    fn project_rules_are_scoped_and_never_cross_match() {
        let (conn, tmp) = setup();
        let ctx = crate::db::context(&conn);
        let root = tmp.path().join("skills");
        let a = super::super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap();
        let b = super::super::super::projects::create(&ctx, "深海计划", "#5b8def", None).unwrap();
        write(
            &root,
            "projects/星屑旅人/项目规矩.md",
            &skill("项目规矩", "约定类", "星屑旅人", "active", "always"),
        );
        write(
            &root,
            "projects/深海计划/项目规矩.md",
            &skill("项目规矩", "约定类", "深海计划", "active", "always"),
        );
        write(
            &root,
            "项目规矩.md",
            &skill("项目规矩", "约定类", "global", "active", "always"),
        );

        let da = delivery(&conn, Some(&a.id)).unwrap();
        assert_eq!(da.project_name.as_deref(), Some("星屑旅人"));
        // 全局同名 + 本项目同名各一条；绝不能出现深海计划的正文
        let contents: Vec<&str> = da.inline.iter().map(|x| x.content.as_str()).collect();
        assert!(contents
            .iter()
            .any(|c| c.contains("项目规矩用途（星屑旅人）")));
        assert!(!contents
            .iter()
            .any(|c| c.contains("项目规矩用途（深海计划）")));

        let (m, text) = read_project_skill(&conn, "深海计划", "项目规矩").unwrap();
        assert_eq!(m.scope, "深海计划");
        assert!(text.contains("项目规矩用途（深海计划）"));
        let (_, text_a) = read_scoped(&conn, Some(&a.id), "项目规矩").unwrap();
        assert!(text_a.contains("项目规矩用途（星屑旅人）"));
        let (_, text_b) = read_scoped(&conn, Some(&b.id), "项目规矩").unwrap();
        assert_eq!(text_b, text);
        // 全局资源不得错误匹配项目 skill
        assert!(super::super::get(&conn, "项目规矩").is_ok());
        assert!(read_project_skill(&conn, "星屑旅人", "不存在").is_err());

        // 重名项目 → 拒绝定位（不能猜一个）
        super::super::super::projects::create(&ctx, "星屑旅人", "#000000", None).unwrap();
        assert!(delivery(&conn, Some(&a.id)).is_err());
    }

    #[test]
    fn injection_render_contains_inline_and_pointer_but_not_body_of_reference() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        write(
            &root,
            "常驻.md",
            &skill("常驻", "流程类", "global", "active", "always"),
        );
        write(
            &root,
            "参考.md",
            &skill("参考", "参考类", "global", "active", "never"),
        );
        let md = render_injection(&conn, None).unwrap();
        assert!(md.contains("常驻规则"));
        assert!(md.contains("常驻用途"));
        let ref_uri = skill_uri(None, "参考");
        assert!(md.contains(ref_uri.as_str()));
        assert!(!md.contains("参考用途"));
        assert!(render_index(&conn, None).unwrap().contains("按需索引"));
    }
}
