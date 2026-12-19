//! Skill 体系：目录扫描 + 头部引用块元信息解析 + 索引/概览渲染 + 可选模板。
//! 存储决策＝Markdown 文件而非库表：数量级为个位数到十位数，目录扫描即索引，不建表不迁移。
//! Slice 1（只读面）之上，2026-10-21 收尾批补齐：`delivery`（统一送达）、`proposal`
//! （todo.note 严格 JSON 提案/预览）、`store`（GUI 批准后的 journal 事务落盘）、`target`
//! （路径/链接/scope 审核）、`sha256`（`sha2 = "=0.10.9"` 小封装）。
//! 除「GUI 批准后的修订事务」外不写盘——MCP/Pi 无直达 skill 文件的写通道。

#[cfg(test)]
use crate::db;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub mod delivery;
pub mod proposal;
pub mod sha256;
pub mod store;
pub mod target;

/// 内置帮助只在设置中展示。流程模板必须先生成待审提案，不在启动时写入用户目录。
pub const HELP: &[(&str, &str)] = &[
    (
        "工作台速览",
        include_str!("../../../templates/工作台速览.md"),
    ),
    (
        "工作台接口参考",
        include_str!("../../../templates/工作台接口参考.md"),
    ),
];
pub const TEMPLATES: &[(&str, &str)] = &[
    ("讨论存档", include_str!("../../../templates/讨论存档.md")),
    (
        "任务创建规范",
        include_str!("../../../templates/任务创建规范.md"),
    ),
    ("自我迭代", include_str!("../../../templates/自我迭代.md")),
];

pub fn propose_template(conn: &Connection, name: &str) -> anyhow::Result<String> {
    let (_, content) = TEMPLATES
        .iter()
        .find(|(key, _)| *key == name)
        .ok_or_else(|| super::validation("请选择内置流程模板"))?;
    let file = format!("{name}.md");
    let target = target::validate_target(conn, &file)?;
    let meta = target::validate_content(&target, content)?;
    if target::snapshot(&target)?.text.is_some() {
        return Err(super::validation("本机已有同名文件，请打开目录查看或编辑"));
    }
    let tx = conn.unchecked_transaction()?;
    if proposal::list(&tx)?.iter().any(|item| item.target == file) {
        return Err(super::validation("已有同名待审提案，请先在下方查看"));
    }
    let p =
        proposal::build_for_target(&tx, &meta.version, &file, content, "从内置模板添加可选流程")?;
    // 防止检查和生成提案之间出现用户自己的文件。批准时仍由 store 复核基线。
    if p.base_sha256 != target::ABSENT_SHA {
        return Err(super::validation("目标已存在，请重新检查本机文件"));
    }
    let todo = super::todos::create(
        &crate::db::context(&tx),
        &super::todos::NewTodo {
            title: format!("添加流程模板 · {name}"),
            note: Some(proposal::build_note(&p)?),
            ..Default::default()
        },
    )?;
    tx.commit()?;
    Ok(todo.id)
}

/// 默认根（C6 / 2026-10-21 隔离）：统一数据根 `db::data_root`——`WORKBENCH_DATA_DIR`
/// 在首启前设置即可把 Skill 文件隔离到临时目录（不先污染真实文档目录再改 settings）；
/// 未设置时 = 平台文档目录，不可得时回退 db 同级目录（不按进程 CWD 解析，MCP 进程被
/// agent 拉起时 CWD 是 agent 自己的工作目录，写入目标必须限定在用户指定的目录）。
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
/// 目录不存在（用户未添加流程）不是错误——返回空索引。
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

pub fn render_status(c: &rusqlite::Connection) -> anyhow::Result<String> {
    super::overview::render_status(&crate::db::context(c))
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

    #[test]
    fn templates_require_approval_and_respect_user_files() {
        let (conn, dir) = setup();
        let root = dir.path().join("new-skills");
        conn.execute(
            "UPDATE settings SET value = ?1 WHERE key='skills.dir'",
            [root.to_str().unwrap()],
        )
        .unwrap();
        assert!(index(&conn).unwrap().is_empty());
        for invalid in ["../讨论存档", "工作台速览", "任务创建规范.md", "不存在"]
        {
            assert!(propose_template(&conn, invalid).is_err());
        }
        for (name, content) in TEMPLATES {
            let path = root.join(format!("{name}.md"));
            assert!(content.contains("> inject: on-demand"));
            let id = propose_template(&conn, name).unwrap();
            assert!(!path.exists());
            assert!(propose_template(&conn, name).is_err());
            let preview = proposal::preview(&conn, &id).unwrap();
            assert!(preview.can_apply, "{:?}", preview.conflicts);
            store::apply(&conn, &id, &preview.fingerprint).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), *content);
            std::fs::write(&path, "用户自定义").unwrap();
            assert!(propose_template(&conn, name).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "用户自定义");
            std::fs::remove_file(&path).unwrap();
            assert!(index(&conn).unwrap().is_empty());
        }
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
        let ctx = crate::db::context(&conn);
        let today = db::today();
        let p =
            super::super::projects::create(&ctx, "星屑旅人", "#c2843a", Some("独立游戏")).unwrap();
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
            &ctx,
            &super::super::todos::NewTodo {
                title: "存档系统".into(),
                project_id: Some(p.id.clone()),
                start_date: Some(today.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        super::super::todos::set_done(&ctx, &t.id, true, None).unwrap();
        let due = super::super::todos::create(
            &ctx,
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
            &ctx,
            &super::super::todos::NewTodo {
                title: "核对战斗反馈".into(),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        super::super::todos::set_status(&ctx, &ongoing.id, "doing").unwrap();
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
