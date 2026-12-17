//! Skill 体系：目录扫描 + 头部引用块元信息解析 + 索引/概览渲染 + 首启种子。
//! 存储决策＝Markdown 文件而非库表：数量级为个位数到十位数，目录扫描即索引，不建表不迁移。
//! Slice 1（只读面）之上，2026-10-21 收尾批补齐：`delivery`（统一送达）、`proposal`
//! （todo.note 严格 JSON 提案/预览）、`store`（GUI 批准后的 journal 事务落盘）、`target`
//! （路径/链接/scope 审核）、`sha256`（`sha2 = "=0.10.9"` 小封装）。
//! 除「首启种子补齐」与「GUI 批准后的修订事务」外不写盘——MCP/Pi 无直达 skill 文件的写通道。

use crate::db;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub mod delivery;
pub mod proposal;
pub mod sha256;
pub mod store;
pub mod target;

/// 五份适用于空白空间的公开示例。只补齐缺少的文件，不覆盖个人已有内容。
const SEEDS: &[(&str, &str)] = &[
    ("讨论存档", include_str!("../../../templates/讨论存档.md")),
    (
        "任务创建规范",
        include_str!("../../../templates/任务创建规范.md"),
    ),
    (
        "工作台接口参考",
        include_str!("../../../templates/工作台接口参考.md"),
    ),
    (
        "工作台速览",
        include_str!("../../../templates/工作台速览.md"),
    ),
    ("自我迭代", include_str!("../../../templates/自我迭代.md")),
];

/// 默认根（C6 / 2026-10-21 隔离）：统一数据根 `db::data_root`——`WORKBENCH_DATA_DIR`
/// 在首启前设置即可把 skill 种子隔离到临时目录（不先污染真实文档目录再改 settings）；
/// 未设置时 = 平台文档目录，不可得时回退 db 同级目录（不按进程 CWD 解析，MCP 进程被
/// agent 拉起时 CWD 是 agent 自己的工作目录，种子可能写进用户别的仓库）。
fn default_root() -> PathBuf {
    crate::db::data_root()
}

/// skill 目录：settings `skills.dir` 可覆盖——相对路径按默认根（文档目录）解析，
/// 不随进程 CWD（C6）；默认 文档/个人工作台/skills
/// （与 `export::markdown::export_root` 同一模式，skill-system §3）。
pub fn skills_root(conn: &Connection) -> PathBuf {
    if let Ok(Some(dir)) = super::settings::get(conn, "skills.dir") {
        let dir = dir.trim();
        if !dir.is_empty() {
            let p = PathBuf::from(dir);
            return if p.is_absolute() {
                p
            } else {
                default_root().join(p)
            };
        }
    }
    default_root().join("个人工作台").join("skills")
}

/// 单个 skill 的元信息（头部引用块，§4）
#[derive(Debug, Clone)]
pub struct SkillMeta {
    /// 文件 stem = skill 名（URI `workbench://skill/{name}` 的匹配键）
    pub stem: String,
    /// 头部 `name`（缺省回退 stem）
    pub name: String,
    /// 参考类 | 约定类 | 流程类
    pub class: String,
    /// global | {项目名}
    pub scope: String,
    /// v{n}
    pub version: String,
    /// draft | active | deprecated
    pub status: String,
    /// YYYY-MM-DD
    pub updated: String,
    /// always | on-demand | never（推送注入策略，Slice 2 用）
    pub inject: String,
    /// 头部「面向」行（本批未渲染，Slice 2 注入备查）
    pub audience: String,
    pub path: PathBuf,
}

/// 头部引用块解析（§4）：只认 `> key: value` 已知键与 `> 面向：…`，
/// 其余 `>` 行（版本流水注记等）忽略；元信息缺失留空——索引照出，不因头部不全而丢 skill。
fn parse_meta(stem: &str, path: &Path, src: &str) -> SkillMeta {
    let mut m = SkillMeta {
        stem: stem.to_string(),
        name: String::new(),
        class: String::new(),
        scope: String::new(),
        version: String::new(),
        status: String::new(),
        updated: String::new(),
        inject: String::new(),
        audience: String::new(),
        path: path.to_path_buf(),
    };
    let mut began = false; // 已进入头部引用块（标题行在前，首个 `>` 行是块起点）
    for line in src.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('>') {
            let rest = rest.trim();
            began = true;
            if let Some(v) = rest
                .strip_prefix("面向：")
                .or_else(|| rest.strip_prefix("面向:"))
            {
                if m.audience.is_empty() {
                    m.audience = v.trim().to_string();
                }
                continue;
            }
            if let Some((k, v)) = rest.split_once(':') {
                let v = v.trim().to_string();
                match k.trim() {
                    "name" => m.name = v,
                    "class" => m.class = v,
                    "scope" => m.scope = v,
                    "version" => m.version = v,
                    "status" => m.status = v,
                    "updated" => m.updated = v,
                    "inject" => m.inject = v,
                    _ => {}
                }
            }
        } else if t.is_empty() {
            continue; // 头部块内允许空行
        } else if began {
            break; // 头部引用块结束，正文里的引用不再参与解析
        }
    }
    if m.name.is_empty() {
        m.name = stem.to_string();
    }
    m
}

/// 目录扫描 = 索引（不建表）：顶层非隐藏 `*.md` 即 skill。
/// `.history\`（历史版）与 `projects\{项目名}\`（项目级）为子目录，本期不进全局索引（§3）。
/// 目录不存在（未种子 / 用户未用）不是错误——返回空索引。
pub fn index(conn: &Connection) -> anyhow::Result<Vec<SkillMeta>> {
    let root = skills_root(conn);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    target::check_root(&root)?;
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root)? {
        let path = entry?.path();
        // 不跟随符号链接/junction（索引即读取面；链接可能指向项目外文件）
        let Ok(md) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if target::is_link(&path) || !md.is_file() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.starts_with('.') {
            continue; // 隐藏文件（编辑器临时档等）
        }
        // C1：单个文件不可读 / 非 UTF-8 只跳过它，不让整张索引（含 status 概览与首启种子）陪葬
        let src = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[skills] 跳过不可读文件 {}: {e}", path.display());
                continue;
            }
        };
        out.push(parse_meta(stem, &path, &src));
    }
    // 排序：global 在前，同 scope 按名（小写归一）字典序——索引顺序稳定可预期
    out.sort_by(|a, b| {
        (a.scope != "global", a.name.to_lowercase())
            .cmp(&(b.scope != "global", b.name.to_lowercase()))
    });
    Ok(out)
}

/// 单个 skill 全文直读：name 与文件 stem 比较按小写归一（Windows 文件系统大小写不敏感，§3）。
/// 未知 name 返回校验类错误（对齐既有「未知 URI 返回错误」约定）。
pub fn get(conn: &Connection, name: &str) -> anyhow::Result<(SkillMeta, String)> {
    let key = name.trim().to_lowercase();
    match index(conn)?
        .into_iter()
        .find(|m| m.stem.to_lowercase() == key)
    {
        Some(m) => {
            let text = std::fs::read_to_string(&m.path)?;
            Ok((m, text))
        }
        None => Err(super::validation(format!("未知 skill: {name}"))),
    }
}

/// 表格单元格：空值显示 `—`，`|` 转义（会破坏 Markdown 表）
fn cell(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        "—".to_string()
    } else {
        s.replace('|', "\\|")
    }
}

/// `workbench://skills` 渲染：全部 skill 的元信息表（名称/类/scope/版本/状态/inject，§5.1）
pub fn render_index(conn: &Connection) -> anyhow::Result<String> {
    let list = index(conn)?;
    let mut md = format!(
        "# Skill 索引\n\n> 目录：`{}` · 共 {} 个\n\n",
        skills_root(conn).display(),
        list.len()
    );
    md.push_str("| 名称 | 类 | scope | 版本 | 状态 | inject |\n");
    md.push_str("|---|---|---|---|---|---|\n");
    for m in &list {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            cell(&m.name),
            cell(&m.class),
            cell(&m.scope),
            cell(&m.version),
            cell(&m.status),
            cell(&m.inject)
        ));
    }
    if list.is_empty() {
        md.push_str("\n> 目录内暂无 skill 文件。\n");
    }
    md.push_str(
        "\n> 读取单个 skill 全文：`workbench://skill/{name}`（name = 文件 stem；\
         项目级 skill 在 `projects/{项目名}/` 下，暂不进本索引）。\n",
    );
    Ok(md)
}

/// `workbench://skill/{name}` 渲染：全文直读，不做任何再加工（skill 文本即用户背书内容）
pub fn render_skill(conn: &Connection, name: &str) -> anyhow::Result<String> {
    Ok(get(conn, name)?.1)
}

/// `workbench://status` 渲染：概览——当前项目 / 进行中任务 / 今日日历 / 最近 7 天事件流摘要。
/// 数据来自 projects、todos::focus、report::get_day、event_stream 和 todos::list_due_on。
pub fn render_status(conn: &Connection) -> anyhow::Result<String> {
    let today = db::today();
    let mut md = format!(
        "# 工作台概览\n\n> 生成时间：{} · skill 索引：`workbench://skills`\n\n",
        db::now_ts()
    );

    // 当前项目（不含已归档）
    let projects = super::projects::list(conn, false)?;
    md.push_str(&format!("## 当前项目（{}）\n\n", projects.len()));
    if projects.is_empty() {
        md.push_str("- （无进行中的项目）\n");
    }
    for p in &projects {
        let desc = p.description.lines().next().unwrap_or("").trim();
        md.push_str(&format!(
            "- {}{}\n",
            p.name,
            if desc.is_empty() {
                String::new()
            } else {
                format!(" — {desc}")
            }
        ));
    }

    // 同首页「接着上次做」，包含未排期的进行中待办，排除归档项目。历史助理队列不代表正在工作。
    let active = super::todos::focus::read(conn, Some(&today), Some(1), Some(false), None)?.doing;
    md.push_str(&format!("\n## 进行中任务（{}）\n\n", active.len()));
    if active.is_empty() {
        md.push_str("- （无进行中任务）\n");
    }
    for t in active {
        let project = t.project_id.as_ref()
            .and_then(|id| projects.iter().find(|p| &p.id == id))
            .map(|p| p.name.as_str())
            .unwrap_or("未分项目");
        md.push_str(&format!(
            "- {} · {} · `{}`\n",
            t.title.replace(['\r', '\n'], " "),
            project.replace(['\r', '\n'], " "),
            t.id
        ));
    }

    // 今日日历摘要：复用 report::get_day（与日历 resource 同一读函数）与 todos::list_due_on（今日 DDL 口径）
    let day = super::report::get_day(conn, &today)?;
    let done = day.todos.iter().filter(|t| t.done).count();
    let ddl = super::todos::list_due_on(conn, &today)?;
    md.push_str(&format!("\n## 今日（{today}）\n\n"));
    md.push_str(&format!("- 待办：完成 {done} / {}\n", day.todos.len()));
    md.push_str(&format!(
        "- 今日 DDL：{}\n",
        if ddl.is_empty() {
            "无".to_string()
        } else {
            format!(
                "{} 项未完成 — {}",
                ddl.len(),
                ddl.iter()
                    .map(|t| t.title.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            )
        }
    ));
    md.push_str(&format!("- 随手记：{} 条\n", day.notes.len()));
    md.push_str(&format!("- 日报 B 层：{} 条\n", day.report.layer_b.len()));

    // 最近事件流摘要：按日计数（复用 event_stream::events，口径与全景一致）
    const STREAM_DAYS: i64 = 7;
    let stream = super::event_stream::events(conn, STREAM_DAYS)?;
    let kinds = [
        ("done_todo", "完成待办"),
        ("note", "随手记"),
        ("milestone", "里程碑"),
        ("decision", "决定"),
        ("ai_report", "AI 日报"),
        ("ddl", "DDL 提示"),
    ];
    md.push_str(&format!("\n## 最近 {STREAM_DAYS} 天事件流\n\n"));
    let mut any = false;
    for g in &stream {
        let parts: Vec<String> = kinds
            .iter()
            .filter_map(|(k, label)| {
                let n = g.events.iter().filter(|e| e.kind == *k).count();
                (n > 0).then(|| format!("{label} {n}"))
            })
            .collect();
        if parts.is_empty() {
            continue;
        }
        any = true;
        md.push_str(&format!("- {}：{}\n", g.date, parts.join(" · ")));
    }
    if !any {
        md.push_str(&format!("- （最近 {STREAM_DAYS} 天无事件）\n"));
    }
    Ok(md)
}

/// 首启种子（§3：预置落到该目录，对齐 db::seed 默认板块种子模式）：逐文件「补齐缺失」——
/// 缺哪个种子文件就写哪个，不再先判「目录是否为空」（C2：判空门 + 逐文件 create_new 的组合
/// 会在并发首启与写失败时留下半截种子且永不补齐）。
/// **永不覆盖用户已有文件**：`create_new` 命中 AlreadyExists 视为已有，跳过；
/// 其他写错误记 stderr 并继续其余种子，写坏的半截文件删除以便下次补齐。返回本次写入数。
pub fn ensure_seeded(conn: &Connection) -> anyhow::Result<usize> {
    let root = skills_root(conn);
    if root.exists() {
        target::check_root(&root)?;
    }
    std::fs::create_dir_all(&root)?;
    target::check_root(&root)?;
    let mut written = 0usize;
    for (stem, content) in SEEDS {
        let path = root.join(format!("{stem}.md"));
        match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
        {
            Ok(mut f) => {
                use std::io::Write;
                if let Err(e) = f.write_all(content.as_bytes()) {
                    eprintln!("[skills] 种子写入失败 {}: {e}", path.display());
                    drop(f);
                    let _ = std::fs::remove_file(&path); // 半截文件删掉，下次首启重新补齐
                    continue;
                }
                written += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!("[skills] 种子文件创建失败 {}: {e}", path.display());
                continue;
            }
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 临时 skills 目录 + settings 覆盖（不碰开发机的真实文档目录）
    fn setup() -> (Connection, TempDir) {
        let conn = crate::db::test_conn();
        let tmp = TempDir::new().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        (conn, tmp)
    }

    fn write(root: &Path, name: &str, content: &str) {
        std::fs::write(root.join(name), content).unwrap();
    }

    /// §4 头部解析：已知键逐个捕获、「面向」行捕获、其余 `>` 注记行忽略、正文引用不参与
    #[test]
    fn parse_meta_reads_header_block() {
        let src = "# Skill：样板\n\n\
                   > name: 样板\n\
                   > class: 流程类\n\
                   > scope: global\n\
                   > version: v1.2\n\
                   > status: active\n\
                   > updated: 2026-10-12\n\
                   > inject: on-demand\n\
                   > 面向：所有接入 MCP 的 agent。\n\
                   > v1.0（2026-10-11）：转正注记，不是字段。\n\n\
                   ## 用途\n\n\
                   > name: 正文里的引用不该被解析\n";
        let m = parse_meta("样板", Path::new("D:/x/样板.md"), src);
        assert_eq!(m.stem, "样板");
        assert_eq!(m.name, "样板");
        assert_eq!(m.class, "流程类");
        assert_eq!(m.scope, "global");
        assert_eq!(m.version, "v1.2");
        assert_eq!(m.status, "active");
        assert_eq!(m.updated, "2026-10-12");
        assert_eq!(m.inject, "on-demand");
        assert_eq!(m.audience, "所有接入 MCP 的 agent。");
        assert_eq!(m.path, PathBuf::from("D:/x/样板.md"));
    }

    /// 头部缺失 / 值缺失：不丢 skill，name 回退 stem、字段留空（目录内 .md 即 skill）
    #[test]
    fn parse_meta_lenient_on_missing_header() {
        let m = parse_meta("无头文件", Path::new("x"), "# 无头文件\n\n正文\n");
        assert_eq!(m.name, "无头文件");
        assert!(m.class.is_empty() && m.inject.is_empty());
    }

    /// 扫描规则：顶层 .md 进索引；.history / projects 子目录与隐藏文件、非 .md 排除
    #[test]
    fn index_scans_top_level_only() {
        let (conn, tmp) = setup();
        let root = tmp.path();
        write(root, "讨论存档.md", "> name: 讨论存档\n> status: active\n");
        write(root, "笔记.txt", "不是 skill");
        write(root, ".临时.md", "> name: 隐藏\n");
        std::fs::create_dir_all(root.join(".history/讨论存档")).unwrap();
        write(&root.join(".history/讨论存档"), "v1-20260101.md", "旧版");
        std::fs::create_dir_all(root.join("projects/星屑旅人")).unwrap();
        write(
            &root.join("projects/星屑旅人"),
            "项目规矩.md",
            "> name: 项目规矩\n",
        );

        let list = index(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].stem, "讨论存档");
        assert_eq!(list[0].status, "active");
    }

    /// 小写归一查找（Windows 大小写不敏感）+ 未知 name 返回校验类错误
    #[test]
    fn get_is_case_insensitive_and_unknown_errors() {
        let (conn, tmp) = setup();
        write(
            tmp.path(),
            "BuildOPS.md",
            "> name: BuildOPS\n> inject: never\n\n## 用途\n\n正文一\n",
        );
        let (m, text) = get(&conn, "buildops").unwrap();
        assert_eq!(m.stem, "BuildOPS");
        assert!(text.contains("正文一"));
        // 中文名同样按 stem 命中
        write(tmp.path(), "讨论存档.md", "> name: 讨论存档\n");
        assert!(get(&conn, "讨论存档").unwrap().1.contains("讨论存档"));

        let err = get(&conn, "不存在").unwrap_err();
        assert_eq!(err.to_string(), "未知 skill: 不存在");
        // 校验类错误标记：MCP 侧据此映射 invalid_params(-32602)
        assert!(err
            .downcast_ref::<super::super::ValidationError>()
            .is_some());
    }

    /// 索引渲染：未种子（目录不存在）也出表头；有 skill 时表含六个元信息列
    #[test]
    fn render_index_table() {
        let (conn, tmp) = setup();
        let empty = render_index(&conn).unwrap();
        assert!(empty.contains("| 名称 | 类 | scope | 版本 | 状态 | inject |"));
        assert!(empty.contains("共 0 个"));

        write(
            tmp.path(),
            "讨论存档.md",
            "> name: 讨论存档\n> class: 流程类\n> scope: global\n> version: v1.0\n> status: active\n> inject: on-demand\n",
        );
        let md = render_index(&conn).unwrap();
        assert!(md.contains("共 1 个"));
        assert!(md.contains("| 讨论存档 | 流程类 | global | v1.0 | active | on-demand |"));
    }

    /// 首启种子（C2「补齐缺失」语义）：缺目录写入预置 5 个；已有文件不覆盖、缺哪个补哪个；
    /// 用户改过的文件永不被覆盖
    #[test]
    fn seed_fills_missing_and_never_overwrites() {
        // 缺目录 → 写入 5 个
        let (conn, tmp) = setup();
        assert_eq!(ensure_seeded(&conn).unwrap(), SEEDS.len());
        for (stem, _) in SEEDS {
            assert!(tmp.path().join(format!("{stem}.md")).exists());
        }
        // 全齐 → 幂等，写 0 个
        assert_eq!(ensure_seeded(&conn).unwrap(), 0);
        // 用户改过的文件不被覆盖
        std::fs::write(tmp.path().join("讨论存档.md"), "用户改过的内容").unwrap();
        assert_eq!(ensure_seeded(&conn).unwrap(), 0);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("讨论存档.md")).unwrap(),
            "用户改过的内容"
        );
        // 只缺一个 → 只补一个（旧「目录判空」语义下这一半永远补不回来）
        std::fs::remove_file(tmp.path().join("自我迭代.md")).unwrap();
        assert_eq!(ensure_seeded(&conn).unwrap(), 1);
        assert!(tmp.path().join("自我迭代.md").exists());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("讨论存档.md")).unwrap(),
            "用户改过的内容"
        );

        // 只剩子目录（.history / projects）而无任一 skill 文件 → 视为空目录，补齐 5 个
        let (conn2, tmp2) = setup();
        std::fs::create_dir_all(tmp2.path().join(".history/讨论存档")).unwrap();
        std::fs::create_dir_all(tmp2.path().join("projects/星屑旅人")).unwrap();
        assert_eq!(ensure_seeded(&conn2).unwrap(), SEEDS.len());
        assert_eq!(ensure_seeded(&conn2).unwrap(), 0);
    }

    /// C1：目录里一个非 UTF-8 的 .md 只跳过自身——索引 / 全文 / 概览不整张挂掉
    #[test]
    fn index_skips_unreadable_file() {
        let (conn, tmp) = setup();
        write(
            tmp.path(),
            "讨论存档.md",
            "> name: 讨论存档\n> status: active\n",
        );
        std::fs::write(tmp.path().join("坏文件.md"), [0xFF_u8, 0xFE, 0x00, 0x9F]).unwrap();

        let list = index(&conn).unwrap();
        assert_eq!(list.len(), 1, "非 UTF-8 文件应被跳过而不是让整张索引失败");
        assert_eq!(list[0].stem, "讨论存档");
        assert!(render_index(&conn).unwrap().contains("共 1 个"));
        assert!(get(&conn, "讨论存档").is_ok());
        // 种子补齐同样不因坏文件而停摆（坏文件不占种子名）
        assert_eq!(ensure_seeded(&conn).unwrap(), SEEDS.len() - 1);
    }

    /// C6：相对 skills.dir 按默认根（文档目录）解析而非进程 CWD——MCP 进程被 agent
    /// 拉起时 CWD 可能是别人的仓库，种子不能落到那里
    #[test]
    fn relative_skills_dir_resolves_against_default_root() {
        let conn = crate::db::test_conn();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', 'wb-skills-rel')",
            [],
        )
        .unwrap();
        let got = skills_root(&conn);
        assert!(
            got.is_absolute(),
            "相对路径不得按 CWD 原样返回: {}",
            got.display()
        );
        assert!(got.ends_with("wb-skills-rel"), "{}", got.display());
        // 权威默认根是 db::data_root（WORKBENCH_DATA_DIR 优先），不得按 CWD 或硬编码文档目录。
        let root = crate::db::data_root();
        assert!(
            got.starts_with(&root),
            "应相对 db::data_root 解析: {}",
            got.display()
        );
        // 绝对路径照旧原样生效
        let abs = std::env::temp_dir().join("wb-skills-abs");
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
            [abs.display().to_string()],
        )
        .unwrap();
        assert_eq!(skills_root(&conn), abs);
    }

    /// 进行中区域跟随实际待办，保留今日日历与事件流，忽略旧助理队列。
    #[test]
    fn render_status_covers_four_sections() {
        let conn = crate::db::test_conn();
        let today = db::today();
        let p =
            super::super::projects::create(&conn, "星屑旅人", "#c2843a", Some("独立游戏")).unwrap();
        let agent = super::super::agents::create_legacy_for_test(
            &conn,
            &super::super::agents::NewAgent {
                name: "Kimi".into(),
                kind: "cli".into(),
                config_json: Some("{}".into()),
                enabled: Some(true),
            },
        )
        .unwrap();
        let t = super::super::todos::create(
            &conn,
            &super::super::todos::NewTodo {
                title: "存档系统".into(),
                project_id: Some(p.id.clone()),
                start_date: Some(today.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        super::super::todos::set_done(&conn, &t.id, true, None).unwrap();
        let due = super::super::todos::create(
            &conn,
            &super::super::todos::NewTodo {
                title: "今天到期的事".into(),
                start_date: Some(today.clone()),
                due_date: Some(today.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        super::super::agent_tasks::enqueue(
            &conn,
            &super::super::agent_tasks::NewAgentTask {
                agent_id: agent.id.clone(),
                todo_id: Some(due.id.clone()),
                prompt: "做".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let ongoing = super::super::todos::create(
            &conn,
            &super::super::todos::NewTodo {
                title: "核对战斗反馈".into(),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        super::super::todos::set_status(&conn, &ongoing.id, "doing").unwrap();
        let md = render_status(&conn).unwrap();
        assert!(md.contains("## 当前项目（1）"));
        assert!(md.contains("星屑旅人 — 独立游戏"));
        assert!(md.contains("## 进行中任务（1）"));
        assert!(md.contains(&format!("核对战斗反馈 · 星屑旅人 · `{}`", ongoing.id)));
        assert!(!md.contains("Kimi"));
        assert!(!md.contains("`queued`"));
        assert!(md.contains(&format!("## 今日（{today}）")));
        assert!(md.contains("- 待办：完成 1 / 2"));
        assert!(md.contains("- 今日 DDL：1 项未完成 — 今天到期的事"));
        assert!(md.contains("## 最近 7 天事件流"));
        assert!(md.contains("完成待办 1")); // 完成待办事件（done_at=今天）
    }
}
