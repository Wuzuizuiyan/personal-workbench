//! Skill 目标路径审核与内容审核（修订闸门的安全边界）。
//!
//! 安全不变量（全部为校验类错误，MCP/GUI 只展示文本）：
//! - 目标只允许 `skills` 根下的顶层 `{name}.md` 或 `projects/{项目名}/{name}.md`；
//! - 拒绝绝对/UNC/盘符、`..`、ADS（`:`）、保留设备名（CON/NUL/COM1…）、
//!   尾随点/空格、隐藏段（`.history` 等）、大小写别名与任何符号链接/junction；
//! - 写入内容必须与路径自洽：头部 `name` = 文件 stem，`scope` = `global` 或项目目录名；
//! - 读取目标只走受审路径，不跟随链接，不读 skills 根之外的文件。

use super::sha256::sha256_hex;
use rusqlite::Connection;
use std::path::{Component, Path, PathBuf};

/// 目标不存在时 `base_sha256` 的显式哨兵（空文件的真实 SHA 另有所指，不能混用）。
pub const ABSENT_SHA: &str = "absent";

/// 单个修订目标最多 2 MiB（skill 是纯文本方法论，超过即视为异常，避免整块读入内存）。
pub const MAX_SKILL_BYTES: u64 = 2 * 1024 * 1024;

/// 受审目标：`relative` 统一用 `/`；`absolute` 从实际 skills 根拼出（未 canonicalize 写入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillTarget {
    pub relative: String,
    pub absolute: PathBuf,
    /// `Some(项目名)` = `projects/{项目名}/…`；`None` = 全局顶层
    pub project_name: Option<String>,
    pub stem: String,
}

/// 目标当前快照：`text=None` = 目标不存在（`sha256 = "absent"`）。
#[derive(Debug, Clone)]
pub struct TargetSnapshot {
    pub text: Option<String>,
    pub sha256: String,
    pub meta: Option<super::SkillMeta>,
}

/// skills 根（读 settings `skills.dir`；默认根由另一批的 `WORKBENCH_DATA_DIR` 接管，本模块不改）。
pub fn root(conn: &Connection) -> PathBuf {
    super::skills_root(conn)
}

/// 目标相对路径的**纯词法**审核与规范化。不访问文件系统（供解析/单测独立使用）。
pub fn normalize_relative(target: &str) -> anyhow::Result<String> {
    if target.is_empty() {
        return Err(super::super::validation("skill 目标不能为空"));
    }
    if target != target.trim() {
        return Err(super::super::validation(format!(
            "skill 目标不能含首尾空白：{target:?}"
        )));
    }
    if target.starts_with('/') || target.starts_with('\\') {
        return Err(super::super::validation(format!(
            "skill 目标必须是 skills 根下的相对路径，拒绝绝对/UNC：{target}"
        )));
    }
    let mut chars = target.chars();
    if let (Some(first), Some(second)) = (chars.next(), chars.next()) {
        if first.is_ascii_alphabetic() && second == ':' {
            return Err(super::super::validation(format!(
                "skill 目标不能带盘符：{target}"
            )));
        }
    }

    let normalized = target.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').collect();
    for &part in &parts {
        validate_component(part, target)?;
    }

    let (_project_name, file) = match parts.as_slice() {
        [file] => (None, *file),
        ["projects", project, file] => (Some(*project), *file),
        // 覆盖 "projects" 大小写别名（Windows 上 Projects/projects 是同一目录）
        [first, ..] if first.eq_ignore_ascii_case("projects") => {
            return Err(super::super::validation(format!(
                "skill 目标目录必须精确写作 projects（拒绝大小写别名）：{target}"
            )));
        }
        _ => {
            return Err(super::super::validation(format!(
                "skill 目标只允许 `名称.md` 或 `projects/项目名/名称.md`：{target}"
            )));
        }
    };

    let Some(stem) = file.strip_suffix(".md") else {
        return Err(super::super::validation(format!(
            "skill 目标必须使用小写 .md 扩展名：{target}"
        )));
    };
    if file.ends_with(".MD") || file.ends_with(".Md") || file.ends_with(".mD") {
        return Err(super::super::validation(format!(
            "skill 目标扩展名必须精确为 .md（拒绝大小写别名）：{target}"
        )));
    }
    if stem.is_empty() {
        return Err(super::super::validation(format!(
            "skill 文件名不能为空：{target}"
        )));
    }

    Ok(parts.join("/"))
}

fn validate_component(part: &str, whole: &str) -> anyhow::Result<()> {
    if part.is_empty() {
        return Err(super::super::validation(format!(
            "skill 目标含空路径段：{whole}"
        )));
    }
    if part == "." || part == ".." {
        return Err(super::super::validation(format!(
            "skill 目标不得含 . 或 ..：{whole}"
        )));
    }
    if part.starts_with('.') {
        return Err(super::super::validation(format!(
            "skill 目标不得含隐藏路径段（.history 等）：{whole}"
        )));
    }
    if part.ends_with('.') || part.ends_with(' ') {
        return Err(super::super::validation(format!(
            "skill 目标路径段不得以点或空格结尾：{whole}"
        )));
    }
    if part != part.trim() {
        return Err(super::super::validation(format!(
            "skill 目标路径段不得含首尾空白：{whole}"
        )));
    }
    if part.chars().any(|c| c.is_control()) {
        return Err(super::super::validation(format!(
            "skill 目标路径段含控制字符：{whole}"
        )));
    }
    if part.chars().any(|c| "<>:\"|?*".contains(c)) {
        return Err(super::super::validation(format!(
            "skill 目标路径段含非法字符（<>:\"|?*）：{whole}"
        )));
    }
    if part.encode_utf16().count() > 200 {
        return Err(super::super::validation(format!(
            "skill 目标路径段过长（>200 字符）：{whole}"
        )));
    }
    if is_reserved_device(part) {
        return Err(super::super::validation(format!(
            "skill 目标不得使用 Windows 保留设备名：{part}"
        )));
    }
    Ok(())
}

/// Windows 保留设备名（含带扩展名形态，如 `CON.md`）。
pub fn is_reserved_device(component: &str) -> bool {
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "CLOCK$", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3",
        "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4",
        "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let base = component.split('.').next().unwrap_or("").trim_end();
    RESERVED.contains(&base.to_ascii_uppercase().as_str())
}

fn is_link_meta(md: &std::fs::Metadata) -> bool {
    if md.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// 路径（存在时）是否为符号链接 / junction / 其他 reparse point。不存在返回 false。
pub fn is_link(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(md) => is_link_meta(&md),
        Err(_) => false,
    }
}

/// skills 根本身：存在则必须是普通目录且不是链接。
pub fn check_root(root: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(root) {
        Ok(md) => {
            if is_link_meta(&md) {
                return Err(super::super::validation(format!(
                    "skills 根是符号链接/junction，拒绝跟随：{}",
                    root.display()
                )));
            }
            if !md.is_dir() {
                return Err(super::super::validation(format!(
                    "skills 根不是目录：{}",
                    root.display()
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// 目录名大小写别名审核：父目录里已有同小写但不同大小写的项即拒绝
/// （Windows 上二者是同一路径，静默写入会覆盖别人的文件）。
fn reject_case_alias(parent: &Path, exact: &str) -> anyhow::Result<()> {
    if !parent.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name != exact && name.to_lowercase() == exact.to_lowercase() {
            return Err(super::super::validation(format!(
                "路径大小写别名冲突：已有「{name}」，拒绝写入「{exact}」"
            )));
        }
    }
    Ok(())
}

/// 目标父链审核：逐段拒绝链接、确认存在段是目录并做大小写别名检查。
fn check_ancestors(root: &Path, parts: &[&str]) -> anyhow::Result<()> {
    let mut cur = root.to_path_buf();
    for &part in parts {
        let parent = cur.clone();
        cur.push(part);
        reject_case_alias(&parent, part)?;
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if is_link_meta(&md) {
                    return Err(super::super::validation(format!(
                        "skill 目标路径含符号链接/junction，拒绝跟随：{}",
                        cur.display()
                    )));
                }
                if !md.is_dir() {
                    return Err(super::super::validation(format!(
                        "skill 目标路径段不是目录：{}",
                        cur.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// 已存在的最深祖先 canonicalize 后必须仍在 skills 根 canonical 内。
fn check_containment(root: &Path, target: &Path) -> anyhow::Result<()> {
    let root_canon = match std::fs::canonicalize(root) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut probe = target;
    while !probe.exists() {
        match probe.parent() {
            Some(p) if p != root && !p.as_os_str().is_empty() => probe = p,
            _ => break,
        }
    }
    if !probe.exists() {
        return Ok(());
    }
    let canon = std::fs::canonicalize(probe)?;
    if !canon.starts_with(&root_canon) {
        return Err(super::super::validation(format!(
            "skill 目标越出 skills 根：{}（实际 {}）",
            target.display(),
            canon.display()
        )));
    }
    Ok(())
}

/// 完整目标审核：词法安全 + 链接/别名/包含关系 + 与 DB 项目的 scope 关系（仅路径层）。
pub fn validate_target(conn: &Connection, target: &str) -> anyhow::Result<SkillTarget> {
    let relative = normalize_relative(target)?;
    let root = root(conn);
    check_root(&root)?;
    let parts: Vec<&str> = relative.split('/').collect();
    let (project_name, file) = match parts.as_slice() {
        [file] => (None, *file),
        ["projects", project, file] => (Some((*project).to_string()), *file),
        _ => unreachable!("normalize_relative 已限定形态"),
    };
    let stem = file
        .strip_suffix(".md")
        .expect("normalize_relative 已校验扩展名")
        .to_string();

    let dir_parts = &parts[..parts.len() - 1];
    check_ancestors(&root, dir_parts)?;
    let mut parent = root.clone();
    for &p in dir_parts {
        parent.push(p);
    }
    let file_path = parent.join(file);
    if let Ok(md) = std::fs::symlink_metadata(&file_path) {
        if is_link_meta(&md) {
            return Err(super::super::validation(format!(
                "skill 目标文件是符号链接/junction，拒绝跟随：{}",
                file_path.display()
            )));
        }
        if !md.is_file() {
            return Err(super::super::validation(format!(
                "skill 目标不是普通文件：{}",
                file_path.display()
            )));
        }
    }
    reject_case_alias(&parent, file)?;
    check_containment(&root, &file_path)?;

    Ok(SkillTarget {
        relative,
        absolute: file_path,
        project_name,
        stem,
    })
}

/// 读取目标当前内容（受审路径，不跟随链接；不存在 = `absent`）。
pub fn snapshot(target: &SkillTarget) -> anyhow::Result<TargetSnapshot> {
    match std::fs::symlink_metadata(&target.absolute) {
        Ok(md) => {
            if is_link_meta(&md) {
                return Err(super::super::validation(format!(
                    "skill 目标文件是符号链接/junction，拒绝读取：{}",
                    target.absolute.display()
                )));
            }
            if !md.is_file() {
                return Err(super::super::validation(format!(
                    "skill 目标不是普通文件：{}",
                    target.absolute.display()
                )));
            }
            if md.len() > MAX_SKILL_BYTES {
                return Err(super::super::validation(format!(
                    "skill 目标超过 {} 字节上限：{}",
                    MAX_SKILL_BYTES,
                    target.absolute.display()
                )));
            }
            let bytes = std::fs::read(&target.absolute)?;
            if bytes.len() as u64 > MAX_SKILL_BYTES {
                return Err(super::super::validation(format!(
                    "skill 目标超过 {} 字节上限：{}",
                    MAX_SKILL_BYTES,
                    target.absolute.display()
                )));
            }
            let text = String::from_utf8(bytes).map_err(|_| {
                super::super::validation(format!(
                    "skill 目标不是 UTF-8 文本：{}",
                    target.absolute.display()
                ))
            })?;
            let sha256 = sha256_hex(text.as_bytes());
            let meta = Some(super::parse_meta(
                &target.stem,
                Path::new(&target.relative),
                &text,
            ));
            Ok(TargetSnapshot {
                text: Some(text),
                sha256,
                meta,
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TargetSnapshot {
            text: None,
            sha256: ABSENT_SHA.to_string(),
            meta: None,
        }),
        Err(e) => Err(e.into()),
    }
}

/// 版本号：`vN` 或 `vN.M`（仅十进制数字，拒绝前导 `+`/空格/多段）。
pub fn is_valid_version(version: &str) -> bool {
    let Some(rest) = version.strip_prefix('v') else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    (1..=2).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn version_key(version: &str) -> Option<(u64, u64)> {
    if !is_valid_version(version) {
        return None;
    }
    let rest = version.strip_prefix('v')?;
    let mut it = rest.split('.');
    let major: u64 = it.next()?.parse().ok()?;
    let minor: u64 = match it.next() {
        Some(x) => x.parse().ok()?,
        None => 0,
    };
    if it.next().is_some() {
        return None;
    }
    Some((major, minor))
}

/// 新版本是否严格大于旧版本（同版本 = false；无法解析 = false）。
pub fn version_is_newer(new_version: &str, old_version: &str) -> bool {
    match (version_key(new_version), version_key(old_version)) {
        (Some(n), Some(o)) => n > o,
        _ => false,
    }
}

/// 版本递增（补丁位 +1）：`v0.2` → `v0.3`；`v1` → `v1.1`。
pub fn next_version(version: &str) -> anyhow::Result<String> {
    let Some((major, minor)) = version_key(version) else {
        return Err(super::super::validation(format!(
            "无法解析 skill 版本号：{version}"
        )));
    };
    Ok(format!("v{major}.{}", minor + 1))
}

/// 只替换头部引用块里的 `> version:` 行（保留原始换行风格；其余内容一字不动）。
pub fn replace_header_version(content: &str, version: &str) -> anyhow::Result<String> {
    if !is_valid_version(version) {
        return Err(super::super::validation(format!(
            "非法 skill 版本号：{version}"
        )));
    }
    let mut out = String::with_capacity(content.len() + 8);
    let mut replaced = false;
    for part in content.split_inclusive('\n') {
        let line = part.trim_end_matches('\n').trim_end_matches('\r');
        let ending = if part.ends_with("\r\n") {
            "\r\n"
        } else if part.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        if !replaced && line.trim_start().starts_with("> version:") {
            out.push_str(&format!("> version: {version}{ending}"));
            replaced = true;
        } else {
            out.push_str(part);
        }
    }
    if !replaced {
        return Err(super::super::validation(
            "skill 内容缺少头部 `> version:` 行",
        ));
    }
    Ok(out)
}

/// 修订内容审核：头部字段与路径自洽，且字段值在允许域内。
pub fn validate_content(target: &SkillTarget, content: &str) -> anyhow::Result<super::SkillMeta> {
    if content.trim().is_empty() {
        return Err(super::super::validation("skill 修订内容为空"));
    }
    if content.len() as u64 > MAX_SKILL_BYTES {
        return Err(super::super::validation(format!(
            "skill 修订内容超过 {} 字节上限",
            MAX_SKILL_BYTES
        )));
    }
    let meta = super::parse_meta(&target.stem, Path::new(&target.relative), content);
    if meta.name != target.stem {
        return Err(super::super::validation(format!(
            "skill 头部 name「{}」与文件 stem「{}」不一致",
            meta.name, target.stem
        )));
    }
    let expected_scope = target.project_name.as_deref().unwrap_or("global");
    if meta.scope != expected_scope {
        return Err(super::super::validation(format!(
            "skill 头部 scope「{}」与目标路径 scope「{expected_scope}」不一致",
            meta.scope
        )));
    }
    if !matches!(meta.class.as_str(), "参考类" | "约定类" | "流程类") {
        return Err(super::super::validation(format!(
            "skill 头部 class 非法：「{}」（仅 参考类/约定类/流程类）",
            meta.class
        )));
    }
    if !matches!(meta.status.as_str(), "draft" | "active" | "deprecated") {
        return Err(super::super::validation(format!(
            "skill 头部 status 非法：「{}」（仅 draft/active/deprecated）",
            meta.status
        )));
    }
    if !matches!(meta.inject.as_str(), "always" | "on-demand" | "never") {
        return Err(super::super::validation(format!(
            "skill 头部 inject 非法：「{}」（仅 always/on-demand/never）",
            meta.inject
        )));
    }
    if !is_valid_version(&meta.version) {
        return Err(super::super::validation(format!(
            "skill 头部 version 非法：「{}」（形如 v1.0）",
            meta.version
        )));
    }
    if meta.updated.is_empty() {
        return Err(super::super::validation("skill 头部缺少 updated 日期"));
    }
    super::super::period::parse_date(&meta.updated).map_err(|_| {
        super::super::validation(format!("skill 头部 updated 不是合法日期：{}", meta.updated))
    })?;
    Ok(meta)
}

/// 把路径拆成 Windows 兼容的组件（仅供日志/测试断言，不参与写入）。
pub fn components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// 目标是否在 `.history` 下（写入历史只能走 store 内部，不接受外部目标）。
pub fn is_history_path(target: &SkillTarget) -> bool {
    target.relative.split('/').next() == Some(".history")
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

    const VALID: &str = "> name: 工作台速览\n> class: 流程类\n> scope: global\n> version: v0.1\n> status: active\n> updated: 2026-10-21\n> inject: on-demand\n\n## 用途\n\nx\n\n## 边界\n\ny\n";

    #[test]
    fn rejects_escape_aliases_and_reserved_names() {
        for bad in [
            "../x.md",
            "projects/../x.md",
            "projects/星屑/../../x.md",
            "C:/x.md",
            "C:x.md",
            "\\\\server\\share\\x.md",
            "/x.md",
            "项目/x.md:evil",
            "CON.md",
            "nul.md",
            "com1.md",
            "projects/CON/x.md",
            "x.MD",
            "x.txt",
            "projects/星屑/x.md/",
            ".history/x.md",
            "projects/星屑/深层/x.md",
            "x.md ",
            "",
        ] {
            assert!(normalize_relative(bad).is_err(), "应拒绝非法目标 {bad:?}");
        }
        assert_eq!(
            normalize_relative("工作台速览.md").unwrap(),
            "工作台速览.md"
        );
        assert_eq!(
            normalize_relative("projects\\星屑旅人\\项目规矩.md").unwrap(),
            "projects/星屑旅人/项目规矩.md"
        );
    }

    #[test]
    fn validates_content_against_path_and_header() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        let t = validate_target(&conn, "工作台速览.md").unwrap();
        let meta = validate_content(&t, VALID).unwrap();
        assert_eq!(meta.version, "v0.1");
        assert!(matches!(
            validate_content(&t, &VALID.replace("scope: global", "scope: 别的项目")),
            Err(_)
        ));
        assert!(matches!(
            validate_content(&t, &VALID.replace("name: 工作台速览", "name: 别的名字")),
            Err(_)
        ));
        assert!(matches!(
            validate_content(&t, &VALID.replace("status: active", "status: 已批准")),
            Err(_)
        ));
        assert!(matches!(
            validate_content(
                &t,
                &VALID.replace("updated: 2026-10-21", "updated: 2026-13-40")
            ),
            Err(_)
        ));

        let p = validate_target(&conn, "projects/星屑旅人/项目规矩.md").unwrap();
        let project_content = VALID
            .replace("name: 工作台速览", "name: 项目规矩")
            .replace("scope: global", "scope: 星屑旅人");
        assert!(validate_content(&p, &project_content).is_ok());
        fs::create_dir_all(root.join("projects")).unwrap();
        assert!(
            validate_content(&p, &VALID).is_err(),
            "scope 与项目路径不符必须拒绝"
        );
    }

    #[test]
    fn case_alias_is_rejected() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        fs::write(
            root.join("BuildOPS.md"),
            VALID.replace("工作台速览", "BuildOPS"),
        )
        .unwrap();
        let err = validate_target(&conn, "buildops.md")
            .unwrap_err()
            .to_string();
        assert!(err.contains("大小写别名"), "{err}");
    }

    #[test]
    fn version_helpers() {
        assert!(is_valid_version("v1.0"));
        assert!(is_valid_version("v2"));
        assert!(!is_valid_version("1.0"));
        assert!(!is_valid_version("v1.0.0"));
        assert!(version_is_newer("v0.3", "v0.2"));
        assert!(!version_is_newer("v0.2", "v0.2"));
        assert_eq!(next_version("v0.2").unwrap(), "v0.3");
        assert_eq!(next_version("v1").unwrap(), "v1.1");
        let replaced = replace_header_version(VALID, "v0.3").unwrap();
        assert!(replaced.contains("> version: v0.3"));
        assert!(replaced.contains("## 用途"));
    }

    /// Windows 符号链接/junction：能建则必须拒绝；无权限时**明确打印 SKIP**（不把跳过当通过）。
    /// 验收时以测试输出为准：出现 `[SKIP]` 即记录为未覆盖，不得声称链接路径已测。
    #[cfg(windows)]
    #[test]
    fn rejects_links_or_reports_skip() {
        let (conn, tmp) = setup();
        let root = tmp.path().join("skills");
        let outside = tmp.path().join("outside.md");
        std::fs::write(&outside, VALID.replace("工作台速览", "外链")).unwrap();

        let link = root.join("外链.md");
        match std::os::windows::fs::symlink_file(&outside, &link) {
            Ok(()) => {
                let err = validate_target(&conn, "外链.md").unwrap_err().to_string();
                assert!(
                    err.contains("符号链接") || err.contains("junction"),
                    "{err}"
                );
            }
            Err(e) => eprintln!(
                "[SKIP] Windows 文件符号链接创建失败（权限/开发者模式不足），链接文件路径未覆盖：{e}"
            ),
        }

        let outside_dir = tmp.path().join("outside-dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("x.md"), VALID.replace("工作台速览", "x")).unwrap();
        let projects = root.join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let junction = projects.join("外链项目");
        let junction_arg = junction.to_string_lossy().to_string();
        let outside_arg = outside_dir.to_string_lossy().to_string();
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                junction_arg.as_str(),
                outside_arg.as_str(),
            ])
            .status();
        match status {
            Ok(s) if s.success() => {
                let err = validate_target(&conn, "projects/外链项目/x.md")
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains("符号链接") || err.contains("junction"),
                    "{err}"
                );
            }
            Ok(s) => eprintln!(
                "[SKIP] mklink /J 失败（exit={s}），junction 目录路径未覆盖；不做通过结论"
            ),
            Err(e) => eprintln!("[SKIP] 无法执行 mklink /J（{e}），junction 目录路径未覆盖"),
        }
    }
}
