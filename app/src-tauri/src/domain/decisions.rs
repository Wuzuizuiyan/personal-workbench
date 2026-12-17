//! 待决定项：悬置中 → 已决定（可选一键生成 backlog）/ 已放弃（留痕不删除）。

use super::model::Decision;
use crate::db;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const PENDING: &str = "pending";
pub const DECIDED: &str = "decided";
pub const DROPPED: &str = "dropped";

// V7 决策来源类别（data-model.md §2.19）：DB 默认 / MCP 省略 = unknown；
// GUI 新建缺省 manual；随手记转化 = note。显式非法值一律校验类拒绝。
pub const SOURCE_MANUAL: &str = "manual";
pub const SOURCE_NOTE: &str = "note";
pub const SOURCE_UNKNOWN: &str = "unknown";
pub const SOURCE_KINDS: &[&str] = &[
    SOURCE_MANUAL,
    SOURCE_NOTE,
    "review",
    "gui",
    "session",
    "other",
    SOURCE_UNKNOWN,
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewDecision {
    pub title: String,
    pub context: Option<String>,
    pub board_id: Option<String>,
    pub project_id: Option<String>,
    pub source_note_id: Option<String>,
    /// 来源类别（V7，可选）：省略时由入口决定（见 `create` / `create_from_gui` / `from_note`）。
    #[serde(default)]
    pub source_kind: Option<String>,
    /// 来源说明 / 指针字符串（V7，可选）：只记录，不读取所指内容。
    #[serde(default)]
    pub source_ref: Option<String>,
}

fn row_to_decision(r: &rusqlite::Row) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: r.get("id")?,
        board_id: r.get("board_id")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        context: r.get("context")?,
        status: r.get("status")?,
        resolution: r.get("resolution")?,
        source_note_id: r.get("source_note_id")?,
        source_kind: r.get("source_kind")?,
        source_ref: r.get("source_ref")?,
        created_date: r.get("created_date")?,
        decided_date: r.get("decided_date")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Decision> {
    Ok(conn
        .query_row(
            "SELECT * FROM decisions WHERE id=?1 AND deleted=0",
            [id],
            row_to_decision,
        )
        .map_err(super::map_no_rows)?)
}

/// 来源类别归一（V7）：显式值必须命中枚举；省略时——带 `source_note_id`（确证来源）→ note，
/// 否则 unknown（**不猜测**）。GUI 新建的 `manual` 缺省由 `create_from_gui` 负责。
fn resolve_source_kind(input: &NewDecision) -> anyhow::Result<String> {
    match input.source_kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) if SOURCE_KINDS.contains(&k) => Ok(k.to_string()),
        Some(k) => Err(super::validation(format!(
            "未知来源类别: {k}（仅支持 {}）",
            SOURCE_KINDS.join(" / ")
        ))),
        None if input.source_note_id.is_some() => Ok(SOURCE_NOTE.into()),
        None => Ok(SOURCE_UNKNOWN.into()),
    }
}

/// 来源说明归一：显式非空值优先；`note` 未显式给说明时回落随手记 id（确证指针）。
/// 只存字符串，**不读取** source_ref 指向的任何链接/文件内容。
fn resolve_source_ref(input: &NewDecision, kind: &str) -> Option<String> {
    input
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if kind == SOURCE_NOTE {
                input.source_note_id.clone()
            } else {
                None
            }
        })
}

pub fn create(conn: &Connection, input: &NewDecision) -> anyhow::Result<Decision> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(super::validation("待决定标题不能为空"));
    }
    if let Some(bid) = &input.board_id {
        super::boards::get(conn, bid)?;
    }
    if let Some(pid) = &input.project_id {
        super::projects::get(conn, pid)?;
    }
    let source_kind = resolve_source_kind(input)?;
    let source_ref = resolve_source_ref(input, &source_kind);
    // 同源幂等（G8 起从 from_note 下沉至此）：同一随手记已有未删除决定时拒绝，
    // create 与 from_note 两条写入路径同守卫，防重复转化刷出多条同源 pending
    if let Some(nid) = &input.source_note_id {
        let dup = conn
            .query_row(
                "SELECT 1 FROM decisions WHERE source_note_id=?1 AND deleted=0",
                [nid],
                |_| Ok(()),
            )
            .optional()?;
        if dup.is_some() {
            return Err(super::validation("该随手记已转为待决定"));
        }
    }
    let id = db::new_id();
    let now = db::now_ts();
    conn.execute(
        "INSERT INTO decisions (id, board_id, project_id, title, context, status, source_note_id, source_kind, source_ref, created_date, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?9, ?10, ?10)",
        rusqlite::params![
            id,
            input.board_id,
            input.project_id,
            title,
            input.context.clone().unwrap_or_default(),
            input.source_note_id,
            source_kind,
            source_ref,
            db::today(),
            now
        ],
    )?;
    get(conn, &id)
}

/// GUI 新建入口（V7 契约）：未显式指定来源时缺省 `manual`；其余与 `create` 同实现。
/// MCP 面不走本函数（省略来源 = unknown，见 `resolve_source_kind`）。
pub fn create_from_gui(conn: &Connection, input: &NewDecision) -> anyhow::Result<Decision> {
    let mut input = input.clone();
    if input
        .source_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        input.source_kind = Some(SOURCE_MANUAL.into());
    }
    create(conn, &input)
}

/// 随手记一键转化（板块与项目上下文一并继承）；幂等——同一随手记已有未删除
/// 决定时拒绝（守卫在 create 内，防 GUI 连点/重复调用刷出多条同源 pending）
pub fn from_note(conn: &Connection, note_id: &str) -> anyhow::Result<Decision> {
    let note = super::quick_notes::get(conn, note_id)?;
    create(
        conn,
        &NewDecision {
            title: note.content.clone(),
            context: Some("来自随手记".into()),
            board_id: note.board_id.clone(),
            project_id: note.project_id.clone(),
            source_note_id: Some(note.id.clone()),
            source_kind: Some(SOURCE_NOTE.into()),
            source_ref: Some(note.id.clone()),
        },
    )
}

fn ensure_pending(d: &Decision) -> anyhow::Result<()> {
    if d.status != PENDING {
        return Err(super::validation(format!("该待决定项已落定（{}），不能再操作", d.status)));
    }
    Ok(())
}

/// 只在本次落定的响应中提供新待办的准确 id。平铺原字段，列表与备份仍为 Decision。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ResolvedDecision {
    #[serde(flatten)]
    pub decision: Decision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawned_todo_id: Option<String>,
}

/// 兼容既有领域调用，省略行动标题时沿用原问题。
pub fn resolve(
    conn: &Connection,
    id: &str,
    resolution: &str,
    spawn_todo: bool,
) -> anyhow::Result<Decision> {
    Ok(resolve_with_todo_title(conn, id, resolution, spawn_todo, None)?.decision)
}

/// 可选生成未排期任务。标题本身绝不触发派生，Pi 也只按 spawn_todo 计算写入权限。
pub fn resolve_with_todo_title(
    conn: &Connection,
    id: &str,
    resolution: &str,
    spawn_todo: bool,
    todo_title: Option<&str>,
) -> anyhow::Result<ResolvedDecision> {
    let resolution = resolution.trim();
    if resolution.is_empty() {
        return Err(super::validation("结论不能为空"));
    }
    let todo_title = todo_title.map(str::trim);
    if let Some(title) = todo_title {
        if !spawn_todo {
            return Err(super::validation("仅记录结论时请省略 todo_title"));
        }
        if title.is_empty() || title.chars().nth(200).is_some() {
            return Err(super::validation("行动标题需为 1–200 个字符"));
        }
    }
    // 可组合事务：独立调用 = BEGIN IMMEDIATE；被 Pi 宿主外层事务包裹时 = SAVEPOINT。
    // 先取得写锁再读状态，避免桌面与 MCP 同时看见 pending，重复派生待办。
    super::with_immediate_tx(conn, |tx| {
        let d = get(tx, id)?;
        ensure_pending(&d)?;
        tx.execute(
            "UPDATE decisions SET status='decided', resolution=?2, decided_date=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, resolution, db::today(), db::now_ts()],
        )?;
        let spawned_todo_id = if spawn_todo {
            let title = todo_title.unwrap_or(&d.title);
            let note = if title == d.title {
                format!("源自待决定：{resolution}")
            } else {
                format!("源自待决定：{}\n结论：{resolution}", d.title)
            };
            let todo = super::todos::create(
                tx,
                &super::todos::NewTodo {
                    title: title.to_owned(),
                    board_id: d.board_id,
                    project_id: d.project_id,
                    note: Some(note),
                    ..Default::default()
                },
            )?;
            Some(todo.id)
        } else {
            None
        };
        Ok(ResolvedDecision { decision: get(tx, id)?, spawned_todo_id })
    })
}

/// 放弃（留痕不删除）
pub fn drop_decision(conn: &Connection, id: &str, reason: &str) -> anyhow::Result<Decision> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(super::validation("放弃理由不能为空"));
    }
    super::with_immediate_tx(conn, |tx| {
        ensure_pending(&get(tx, id)?)?;
        tx.execute(
            "UPDATE decisions SET status='dropped', resolution=?2, decided_date=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, reason, db::today(), db::now_ts()],
        )?;
        get(tx, id)
    })
}

/// status 过滤：None=全部（分组 pending → decided → dropped），Some(pending|decided|dropped)；
/// project_id 可选过滤；keyword 可选（`title` / `context` / `resolution` 子串，E1；空串忽略）。
/// 排序：pending 最陈旧在前（对齐全景 C5「决定会腐烂」语义），decided / dropped 新近落定在前。
/// 返回 `ListPage`（关键词检索面上限 200 + `truncated`，不无声截断）
pub fn list(
    conn: &Connection,
    status: Option<&str>,
    project_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<super::ListPage<Decision>> {
    let mut sql = String::from("SELECT * FROM decisions WHERE deleted=0");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    match status {
        Some(s @ (PENDING | DECIDED | DROPPED)) => sql.push_str(&format!(" AND status='{s}'")),
        Some(other) => return Err(super::validation(format!("未知状态: {other}"))),
        None => {}
    }
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    let kw = keyword.map(str::trim).filter(|k| !k.is_empty());
    if let Some(k) = kw {
        // T2 范围（跨实体检索评估 §2 锁定）：标题 + 背景 + 结论
        super::push_like_clause(&mut sql, &mut params, &["title", "context", "resolution"], k);
    }
    // 排序按状态分叉：pending 最陈旧在前（对齐 C5「决定会腐烂」）；None 分支组间
    // pending→decided→dropped，组内序各随其态——CASE 项只在 pending 组取值，不干扰另两组
    sql.push_str(match status {
        Some(PENDING) => " ORDER BY created_date ASC, created_at ASC",
        Some(_) => " ORDER BY created_date DESC, created_at DESC",
        None => " ORDER BY CASE status WHEN 'pending' THEN 0 WHEN 'decided' THEN 1 ELSE 2 END,
                  CASE status WHEN 'pending' THEN created_date END ASC,
                  CASE status WHEN 'pending' THEN created_at END ASC,
                  created_date DESC, created_at DESC",
    });
    if kw.is_some() {
        // 关键词面：多取 1 条用于判定截断（E1：200 条 + truncated）
        sql.push_str(&super::search_limit_clause());
    }
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_decision)?;
    let items = rows.collect::<Result<Vec<_>, _>>()?;
    // 只有关键词检索面才裁上限（未带关键词 = 旧行为，不设上限、旗标恒 false）
    Ok(if kw.is_some() {
        super::ListPage::cut(items)
    } else {
        super::ListPage::plain(items)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        crate::db::test_conn()
    }

    #[test]
    fn state_machine() {
        let conn = setup();
        let d = create(&conn, &NewDecision { title: "做不做手机版".into(), ..Default::default() })
            .unwrap();
        assert_eq!(d.status, PENDING);
        assert!(resolve(&conn, &d.id, "  ", false).is_err());
        let d = resolve(&conn, &d.id, "先不做", false).unwrap();
        assert_eq!(d.status, DECIDED);
        assert!(d.decided_date.is_some());
        // 已落定不可再操作
        assert!(resolve(&conn, &d.id, "再改", false).is_err());
        assert!(drop_decision(&conn, &d.id, "理由").is_err());
    }

    #[test]
    fn resolve_spawns_backlog() {
        let conn = setup();
        let pid = super::super::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let d = create(
            &conn,
            &NewDecision {
                title: "存档方案".into(),
                project_id: Some(pid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        resolve(&conn, &d.id, "用 ResourceSaver", true).unwrap();
        let backlog = super::super::todos::list_backlog(&conn, None, None).unwrap();
        assert_eq!(backlog.len(), 1);
        assert_eq!(backlog[0].title, "存档方案");
        // R8：spawn_todo 继承决定的项目归属
        assert_eq!(backlog[0].project_id.as_deref(), Some(pid.as_str()));
    }

    #[test]
    fn resolve_action_returns_exact_id_and_keeps_question_and_conclusion() {
        let conn = setup();
        let board = crate::domain::boards::create(&conn, "开发", "#5b8def").unwrap();
        let project = crate::domain::projects::create(&conn, "试用版", "#c2843a", None).unwrap();
        let d = create(&conn, &NewDecision {
            title: "是否保留旧版布局？".into(),
            board_id: Some(board.id.clone()),
            project_id: Some(project.id.clone()),
            ..Default::default()
        }).unwrap();
        let result = resolve_with_todo_title(
            &conn, &d.id, " 仅提供新版 ", true, Some("  移除旧版入口  "),
        ).unwrap();
        let response = serde_json::to_value(&result).unwrap();
        assert_eq!(response["title"], d.title);
        assert_eq!(response["status"], DECIDED);
        assert_eq!(response["resolution"], "仅提供新版");
        assert!(response.get("decision").is_none());
        let todo = crate::domain::todos::get(&conn, response["spawned_todo_id"].as_str().unwrap()).unwrap();
        assert_eq!(todo.title, "移除旧版入口");
        assert_eq!(todo.note, "源自待决定：是否保留旧版布局？\n结论：仅提供新版");
        assert_eq!(todo.board_id, Some(board.id));
        assert_eq!(todo.project_id, Some(project.id));
        assert!(todo.start_date.is_none() && todo.due_date.is_none());
        assert!(resolve_with_todo_title(&conn, &d.id, "重试", true, Some("重复")).is_err());
        assert!(drop_decision(&conn, &d.id, "改主意").is_err());
        assert_eq!(crate::domain::todos::list_backlog(&conn, None, None).unwrap().len(), 1);
        assert!(serde_json::to_value(get(&conn, &d.id).unwrap()).unwrap().get("spawned_todo_id").is_none());
    }

    #[test]
    fn resolve_title_validation_preserves_pending_and_legacy_omission() {
        let conn = setup();
        let original = "原".repeat(201);
        let d = create(&conn, &NewDecision { title: original.clone(), ..Default::default() }).unwrap();
        for (spawn, title) in [(true, "   ".to_owned()), (true, "字".repeat(201)), (false, "行动".to_owned())] {
            let err = resolve_with_todo_title(&conn, &d.id, "决定", spawn, Some(&title)).unwrap_err();
            assert!(err.downcast_ref::<crate::domain::ValidationError>().is_some());
            assert_eq!(get(&conn, &d.id).unwrap().status, PENDING);
        }
        resolve_with_todo_title(&conn, &d.id, "决定", true, None).unwrap();
        let first = crate::domain::todos::list_backlog(&conn, None, None).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title, original);
        assert_eq!(first[0].note, "源自待决定：决定");

        let d = create(&conn, &NewDecision { title: "行动".into(), ..Default::default() }).unwrap();
        let title = "𠮷".repeat(200);
        let result = resolve_with_todo_title(&conn, &d.id, "结论", true, Some(&title)).unwrap();
        let todo = crate::domain::todos::get(&conn, result.spawned_todo_id.as_ref().unwrap()).unwrap();
        assert_eq!(todo.title, title);
    }

    #[test]
    fn resolve_rejected_todo_rolls_back_decision_inside_outer_transaction() {
        let conn = setup();
        let board = crate::domain::boards::create(&conn, "开发", "#5b8def").unwrap();
        let d = create(&conn, &NewDecision {
            title: "保留旧版？".into(), board_id: Some(board.id.clone()), ..Default::default()
        }).unwrap();
        crate::domain::boards::set_archived(&conn, &board.id, true).unwrap();
        crate::domain::with_immediate_tx(&conn, |tx| {
            assert!(resolve_with_todo_title(tx, &d.id, "不保留", true, Some("移除入口")).is_err());
            assert_eq!(get(tx, &d.id)?.status, PENDING);
            assert!(crate::domain::todos::list_backlog(tx, None, None)?.is_empty());
            let plain = resolve_with_todo_title(tx, &d.id, "不保留", false, None)?;
            assert!(serde_json::to_value(&plain)?.get("spawned_todo_id").is_none());
            Ok(())
        }).unwrap();
        assert_eq!(get(&conn, &d.id).unwrap().status, DECIDED);
    }

    /// R8 完整回归：决定（板块+项目）→ resolve+spawn → backlog → 排期 → 项目过滤链路。
    /// 不只断言 project_id，而是验证板块/项目上下文确实进待办、能排期、能按项目检索。
    #[test]
    fn resolve_spawn_backlog_schedule_project_filter_chain() {
        let conn = setup();
        let board = super::super::boards::create(&conn, "开发", "#5b8def").unwrap();
        let pid = super::super::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let other = super::super::projects::create(&conn, "别的项目", "#88aa33", None).unwrap().id;
        let d = create(
            &conn,
            &NewDecision {
                title: "存档方案".into(),
                context: Some("需要决定资源格式".into()),
                board_id: Some(board.id.clone()),
                project_id: Some(pid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let decided = resolve(&conn, &d.id, "用 ResourceSaver", true).unwrap();
        assert_eq!(decided.status, DECIDED);

        let backlog = super::super::todos::list_backlog(&conn, None, Some(&pid)).unwrap();
        assert_eq!(backlog.len(), 1, "项目过滤应能检索到派生待办");
        let todo = &backlog[0];
        assert_eq!(todo.title, "存档方案");
        assert_eq!(todo.board_id.as_deref(), Some(board.id.as_str()), "板块继承");
        assert_eq!(todo.project_id.as_deref(), Some(pid.as_str()), "项目继承");
        assert_eq!(todo.status, "todo");
        assert!(todo.start_date.is_none(), "spawn 默认 backlog");
        assert!(todo.note.contains("源自待决定"));

        // 排期后进入日视图 / 区间查询，且项目过滤仍生效、其它项目不串
        let scheduled = super::super::todos::schedule(&conn, &todo.id, Some("2026-10-22")).unwrap();
        assert_eq!(scheduled.start_date.as_deref(), Some("2026-10-22"));
        let day = super::super::todos::list_for_day(&conn, "2026-10-22").unwrap();
        assert!(day.iter().any(|t| t.id == scheduled.id));
        let ranged = super::super::todos::list_range(
            &conn, "2026-10-22", "2026-10-22", None, false, Some(&pid), None,
        )
        .unwrap()
        .items;
        assert_eq!(ranged.len(), 1);
        assert_eq!(ranged[0].id, scheduled.id);
        let other_ranged = super::super::todos::list_range(
            &conn, "2026-10-22", "2026-10-22", None, false, Some(&other), None,
        )
        .unwrap()
        .items;
        assert!(other_ranged.is_empty(), "其它项目过滤不得串入");
        // 退回归 backlog 后仍可按项目检索
        let unscheduled = super::super::todos::schedule(&conn, &todo.id, None).unwrap();
        assert!(unscheduled.start_date.is_none());
        assert_eq!(
            super::super::todos::list_backlog(&conn, None, Some(&pid)).unwrap()[0].id,
            todo.id
        );
    }

    /// V7 来源类别：无显式来源 = unknown；带 source_note_id = note + source_ref 回落 note id；
    /// 显式合法值原样保留；GUI 入口缺省 manual；非法值走校验类错误。
    #[test]
    fn source_kind_defaults_and_validation() {
        let conn = setup();
        let plain = create(&conn, &NewDecision { title: "无来源".into(), ..Default::default() }).unwrap();
        assert_eq!(plain.source_kind, SOURCE_UNKNOWN);
        assert!(plain.source_ref.is_none());

        let n = super::super::quick_notes::create(&conn, "2026-10-13", "来源随手记", None).unwrap();
        // 带 source_note_id 但不显式给 kind：默认 note，source_ref 回落 note id
        let note = create(
            &conn,
            &NewDecision { title: "来自随手记".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(note.source_kind, SOURCE_NOTE);
        assert_eq!(note.source_ref.as_deref(), Some(n.id.as_str()));

        // 显式合法来源 + 说明原样保留（只记录字符串，不读取）
        let explicit = create(
            &conn,
            &NewDecision {
                title: "显式来源".into(),
                source_kind: Some("review".into()),
                source_ref: Some("review-report-2026-10-20.md#3".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(explicit.source_kind, "review");
        assert_eq!(explicit.source_ref.as_deref(), Some("review-report-2026-10-20.md#3"));

        // GUI 新建缺省 manual；显式值不被覆盖
        let gui = create_from_gui(&conn, &NewDecision { title: "GUI 新建".into(), ..Default::default() }).unwrap();
        assert_eq!(gui.source_kind, SOURCE_MANUAL);
        let gui_note = create_from_gui(
            &conn,
            &NewDecision { title: "GUI 指定".into(), source_kind: Some("session".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(gui_note.source_kind, "session");

        // 非法来源 = 校验类错误，不落库
        let err = create(
            &conn,
            &NewDecision { title: "坏来源".into(), source_kind: Some("telepathy".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(err.downcast_ref::<super::super::ValidationError>().is_some(), "{err}");
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 5);
    }

    #[test]
    fn from_note_keeps_board() {
        let conn = setup();
        let b = super::super::boards::create(&conn, "美术", "#e8833a").unwrap();
        let pid = super::super::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let n = super::super::quick_notes::create_in_project(
            &conn, "2026-10-10", "像素还是手绘？", Some(&b.id), Some(&pid),
        )
        .unwrap();
        let d = from_note(&conn, &n.id).unwrap();
        assert_eq!(d.board_id.as_deref(), Some(b.id.as_str()));
        assert_eq!(d.project_id.as_deref(), Some(pid.as_str()));
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
    }

    /// 幂等：同一随手记重复「转为待决定」第二次被拒（C9 校验类），库中仍只有一条
    #[test]
    fn from_note_rejects_duplicate() {
        let conn = setup();
        let n = super::super::quick_notes::create_in_project(
            &conn, "2026-10-11", "要不要上桌面端？", None, None,
        )
        .unwrap();
        let d = from_note(&conn, &n.id).unwrap();
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
        let err = from_note(&conn, &n.id).unwrap_err();
        assert_eq!(err.to_string(), "该随手记已转为待决定");
        assert!(
            err.downcast_ref::<super::super::ValidationError>().is_some(),
            "重复转换应走 C9 ValidationError 标记"
        );
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 1);
    }

    /// G8：同源幂等守卫下沉到 create——直接带 source_note_id 的 create（MCP create_decision 路径）
    /// 与 from_note 同守卫；不存在/已软删的随手记由调用方（MCP 层 quick_notes::get）先行校验
    #[test]
    fn create_with_source_note_rejects_duplicate() {
        let conn = setup();
        let n = super::super::quick_notes::create_in_project(
            &conn, "2026-10-12", "要不要做创意工坊？", None, None,
        )
        .unwrap();
        let d = create(
            &conn,
            &NewDecision { title: "自定义标题".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
        // 重复（create 路径）被拒，消息与 from_note 路径一致
        let err = create(
            &conn,
            &NewDecision { title: "再转一次".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "该随手记已转为待决定");
        assert!(err.downcast_ref::<super::super::ValidationError>().is_some());
        // from_note 路径同样被拒（守卫同源）
        assert!(from_note(&conn, &n.id).is_err());
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 1);
    }

    #[test]
    fn create_and_list_by_project() {
        let conn = setup();
        let pid = super::super::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let d = create(
            &conn,
            &NewDecision { title: "挂项目的决定".into(), project_id: Some(pid.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(d.project_id.as_deref(), Some(pid.as_str()));
        create(&conn, &NewDecision { title: "无项目".into(), ..Default::default() }).unwrap();
        // 项目不存在被拒
        assert!(create(
            &conn,
            &NewDecision { title: "x".into(), project_id: Some("no-such".into()), ..Default::default() }
        )
        .is_err());
        // list：project_id=None 与旧行为一致（2 条）；过滤后只含该项目（NULL 不出现）
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 2);
        let filtered = list(&conn, None, Some(&pid), None).unwrap().items;
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, d.id);
        assert_eq!(list(&conn, Some(PENDING), Some(&pid), None).unwrap().items.len(), 1);
        assert_eq!(list(&conn, None, Some("no-such"), None).unwrap().items.len(), 0);
        // 非法 status 仍被拒
        assert!(list(&conn, Some("bogus"), None, None).is_err());
    }

    /// 造一条指定时间与状态的待决定（create 恒写今日，故落库后回填时间戳）
    fn seed(conn: &Connection, title: &str, date: &str, ts: &str, settle: Option<&str>) -> Decision {
        let d = create(conn, &NewDecision { title: title.into(), ..Default::default() }).unwrap();
        let d = match settle {
            Some(DECIDED) => resolve(conn, &d.id, "就这么办", false).unwrap(),
            Some(DROPPED) => drop_decision(conn, &d.id, "不做了").unwrap(),
            _ => d,
        };
        conn.execute(
            "UPDATE decisions SET created_date=?2, created_at=?3 WHERE id=?1",
            rusqlite::params![d.id, date, ts],
        )
        .unwrap();
        get(conn, &d.id).unwrap()
    }

    fn ids(conn: &Connection, status: Option<&str>) -> Vec<String> {
        list(conn, status, None, None).unwrap().items.into_iter().map(|d| d.id).collect()
    }

    /// 排序按状态分叉——pending 最陈旧在前（同日按 created_at 升序兜底），
    /// decided / dropped 新近落定在前；None 分支分组 pending→decided→dropped 且组内序各随其态
    #[test]
    fn list_order_splits_by_status() {
        let conn = setup();
        let p_old = seed(&conn, "旧悬置", "2026-10-01", "2026-10-01 08:00:00", None);
        let p_tie_a = seed(&conn, "同日早", "2026-10-05", "2026-10-05 09:00:00", None);
        let p_tie_b = seed(&conn, "同日晚", "2026-10-05", "2026-10-05 18:00:00", None);
        let p_new = seed(&conn, "新悬置", "2026-10-10", "2026-10-10 08:00:00", None);
        let d_old = seed(&conn, "早决定", "2026-10-02", "2026-10-02 08:00:00", Some(DECIDED));
        let d_new = seed(&conn, "晚决定", "2026-10-09", "2026-10-09 08:00:00", Some(DECIDED));
        let x = seed(&conn, "已放弃", "2026-10-03", "2026-10-03 08:00:00", Some(DROPPED));

        assert_eq!(
            ids(&conn, Some(PENDING)),
            vec![p_old.id.clone(), p_tie_a.id.clone(), p_tie_b.id.clone(), p_new.id.clone()]
        );
        assert_eq!(ids(&conn, Some(DECIDED)), vec![d_new.id.clone(), d_old.id.clone()]);
        assert_eq!(ids(&conn, Some(DROPPED)), vec![x.id.clone()]);
        let all = list(&conn, None, None, None).unwrap().items;
        assert_eq!(
            all.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
            vec![p_old.id, p_tie_a.id, p_tie_b.id, p_new.id, d_new.id, d_old.id, x.id]
        );
        assert_eq!(
            all.iter().map(|d| d.status.as_str()).collect::<Vec<_>>(),
            vec![PENDING, PENDING, PENDING, PENDING, DECIDED, DECIDED, DROPPED]
        );
    }

    /// E1 跨实体检索（T2）：`decisions` 关键词覆盖 `title` / `context` / `resolution`；
    /// 与 `status` / `project_id` 是 AND；trim 空串忽略；上限 200 + `truncated`
    #[test]
    fn keyword_search_covers_t2_and_ands_filters() {
        let conn = setup();
        let mk = |title: &str, context: &str| {
            create(
                &conn,
                &NewDecision { title: title.into(), context: Some(context.into()), ..Default::default() },
            )
            .unwrap()
            .id
        };
        let a = mk("要不要上手机版", "背景：跳跃手感还没定");
        let b = mk("跳跃相关的方案", ""); // 标题命中
        let _ = mk("完全无关", "别的内容");

        // title / context 两字段命中
        let r = list(&conn, None, None, Some("跳跃")).unwrap();
        assert_eq!(r.items.len(), 2);
        assert!(r.items.iter().any(|d| d.id == a) && r.items.iter().any(|d| d.id == b));
        assert!(!r.truncated);

        // resolution 命中（落定后才写）
        let c = resolve(&conn, &a, "结论：跳跃用老方案", false).unwrap();
        let r = list(&conn, None, None, Some("老方案")).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].id, c.id);

        // AND：关键词 + status 过滤
        assert_eq!(list(&conn, Some(PENDING), None, Some("跳跃")).unwrap().items.len(), 1);
        assert_eq!(list(&conn, Some(DECIDED), None, Some("跳跃")).unwrap().items.len(), 1);
        // trim / 空串 = 未检索
        assert_eq!(list(&conn, None, None, Some("   ")).unwrap().items.len(), 3);
        // 项目过滤 AND（无项目归属时命中空集，不报错）
        let pid = super::super::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        assert!(list(&conn, None, Some(&pid), Some("跳跃")).unwrap().items.is_empty());

        // 上限 200 + truncated（未带关键词不设上限、旗标恒 false）
        for i in 0..205 {
            create(&conn, &NewDecision { title: format!("批量决定 {i:03}"), ..Default::default() }).unwrap();
        }
        let r = list(&conn, None, None, Some("批量决定")).unwrap();
        assert_eq!(r.items.len(), 200);
        assert!(r.truncated);
        let all = list(&conn, None, None, None).unwrap();
        assert!(all.items.len() > 200);
        assert!(!all.truncated);
    }
}
