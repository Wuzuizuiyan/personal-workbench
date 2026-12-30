//! 待决定项：悬置中 → 已决定（可选一键生成 backlog）/ 已放弃（留痕不删除）。

use super::model::Decision;
use crate::db;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

mod followup;
#[cfg(test)]
mod followup_tests;
pub use followup::{submit, DecisionAction, EntryPoint, FollowupInput, FollowupUpdate};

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
    let (followup, hold) = followup::projection(r)?;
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
        followup_revision: r.get("followup_revision")?,
        followup,
        hold,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Decision> {
    conn.query_row(
        &format!("{} WHERE id=?1 AND deleted=0", followup::SELECT),
        [id],
        row_to_decision,
    )
    .map_err(super::map_no_rows)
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

pub fn create(conn: &db::Context<'_>, input: &NewDecision) -> anyhow::Result<Decision> {
    conn.write(|tx| {
        let note = input
            .source_note_id
            .as_deref()
            .map(|id| super::quick_notes::get(tx, id))
            .transpose()?;
        insert(tx, input, note.as_ref())
    })
}

// Both entry points load a live source inside the write transaction. Explicit
// ownership wins over inherited ownership, including for MCP custom titles.
fn insert(
    conn: &db::Context<'_>,
    input: &NewDecision,
    note: Option<&super::model::QuickNote>,
) -> anyhow::Result<Decision> {
    let board_id = input.board_id.as_deref().or_else(|| note?.board_id.as_deref());
    let project_id = input.project_id.as_deref().or_else(|| note?.project_id.as_deref());
    let title = input.title.trim();
    if title.is_empty() {
        return Err(super::validation("待决定标题不能为空"));
    }
    if let Some(bid) = board_id {
        super::boards::get(conn, bid)?;
    }
    if let Some(pid) = project_id {
        super::projects::get(conn, pid)?;
    }
    let source_kind = resolve_source_kind(input)?;
    let source_ref = resolve_source_ref(input, &source_kind);
    // A retry after an interrupted immediate answer must find the exact
    // original question. Never deduplicate ordinary entries merely by title.
    if source_kind == "session" && input.source_note_id.is_none() {
        if let Some(run) = source_ref.as_deref().and_then(|s| s.strip_prefix("工作流即时 ")) {
            let valid: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM work_runs WHERE id=?1 AND project_id=?2)",
                rusqlite::params![run, project_id], |r| r.get(0),
            )?;
            if !valid {
                return Err(super::validation("即时决定需要本项目的原执行编号"));
            }
            let prior: Option<String> = conn.query_row(
                "SELECT id FROM decisions WHERE deleted=0 AND source_kind='session'
                 AND source_note_id IS NULL AND source_ref=?1 AND project_id=?2
                 AND title=?3 AND context=?4 AND board_id IS ?5 ORDER BY created_at,id LIMIT 1",
                rusqlite::params![source_ref, project_id, title, input.context.as_deref().unwrap_or(""), board_id],
                |r| r.get(0),
            ).optional()?;
            if let Some(id) = prior {
                return get(conn, &id);
            }
        }
    }
    // 同源幂等：同一随手记已有未删除决定时拒绝，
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
    let now = conn.now_ts();
    conn.execute(
        "INSERT INTO decisions (id, board_id, project_id, title, context, status, source_note_id, source_kind, source_ref, created_date, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?9, ?10, ?10)",
        rusqlite::params![
            id,
            board_id,
            project_id,
            title,
            input.context.clone().unwrap_or_default(),
            input.source_note_id,
            source_kind,
            source_ref,
            conn.today(),
            now
        ],
    )?;
    get(conn, &id)
}

/// GUI 新建入口（V7 契约）：未显式指定来源时缺省 `manual`；其余与 `create` 同实现。
/// MCP 面不走本函数（省略来源 = unknown，见 `resolve_source_kind`）。
pub fn create_from_gui(conn: &db::Context<'_>, input: &NewDecision) -> anyhow::Result<Decision> {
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
/// 决定时拒绝（两种入口共用事务内校验）。
pub fn from_note(conn: &db::Context<'_>, note_id: &str) -> anyhow::Result<Decision> {
    conn.write(|tx| {
        let note = super::quick_notes::get(tx, note_id)?;
        let input = NewDecision {
            title: note.content.clone(),
            context: Some("来自随手记".into()),
            source_note_id: Some(note.id.clone()),
            ..Default::default()
        };
        insert(tx, &input, Some(&note))
    })
}

fn ensure_pending(d: &Decision) -> anyhow::Result<()> {
    if d.status != PENDING {
        return Err(super::validation(format!("该待决定项已落定（{}），不能再操作", d.status)));
    }
    Ok(())
}

/// 派生行动时返回原任务编号，显式去向的精确重试也沿用该编号。
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ResolvedDecision {
    #[serde(flatten)]
    pub decision: Decision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawned_todo_id: Option<String>,
}

/// 兼容既有领域调用，省略行动标题时沿用原问题。
pub fn resolve(
    conn: &db::Context<'_>,
    id: &str,
    resolution: &str,
    spawn_todo: bool,
) -> anyhow::Result<Decision> {
    Ok(resolve_with_todo_title(conn, id, resolution, spawn_todo, None)?.decision)
}

/// 可选生成未排期任务。标题本身绝不触发派生，Pi 也只按 spawn_todo 计算写入权限。
pub fn resolve_with_todo_title(
    conn: &db::Context<'_>,
    id: &str,
    resolution: &str,
    spawn_todo: bool,
    todo_title: Option<&str>,
) -> anyhow::Result<ResolvedDecision> {
    resolve_action(conn, id, resolution, spawn_todo, todo_title, None)
}

fn resolve_action(
    conn: &db::Context<'_>,
    id: &str,
    resolution: &str,
    spawn_todo: bool,
    todo_title: Option<&str>,
    followup: Option<FollowupInput>,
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
    let route = followup::Route::new(followup, spawn_todo, todo_title)?;
    // 可组合事务：独立调用 = BEGIN IMMEDIATE；被 Pi 宿主外层事务包裹时 = SAVEPOINT。
    // 先取得写锁再读状态，避免桌面与 MCP 同时看见 pending，重复派生待办。
    conn.write(|tx| {
        let d = get(tx, id)?;
        if d.status == DECIDED && route.explicit() {
            return route.retry(tx, d, resolution, spawn_todo);
        }
        ensure_pending(&d)?;
        route.validate_target(tx, &d)?;
        if route.explicit() && spawn_todo {
            let title = todo_title.filter(|title| *title != d.title.trim())
                .ok_or_else(|| super::validation("请另填行动标题，不能直接沿用原问题"))?;
            let duplicate: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM todos WHERE deleted=0 AND done=0
                 AND project_id IS ?1 AND TRIM(title)=?2)",
                rusqlite::params![d.project_id, title], |r| r.get(0),
            )?;
            if duplicate {
                return Err(super::validation("本项目已有同名未完成任务，请核对并提供准确的 todo_id"));
            }
        }
        tx.execute(
            "UPDATE decisions SET status='decided', resolution=?2, decided_date=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, resolution, conn.today(), conn.now_ts()],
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
            // Local provenance belongs to the decision, independently of
            // enrollment, the dirty queue or an outstanding upload receipt.
            tx.execute(
                "INSERT INTO sync_derived(decision_id,todo_id) VALUES (?1,?2)",
                rusqlite::params![id, todo.id],
            )?;
            Some(todo.id)
        } else {
            None
        };
        route.record(tx, id, spawned_todo_id.as_deref())?;
        Ok(ResolvedDecision { decision: get(tx, id)?, spawned_todo_id })
    })
}

/// Reconstruct only explicitly reviewed, missing local provenance. The caller
/// has already installed the reviewed pair of business rows in this transaction.
pub fn link_legacy_action(
    c: &Connection,
    decision: &str,
    todo: &str,
    now: &str,
) -> anyhow::Result<()> {
    super::with_immediate_tx(c, |tx| {
        let inserted = tx.execute(
            "INSERT INTO sync_derived(decision_id,todo_id)
             SELECT d.id,t.id FROM decisions d JOIN todos t ON t.project_id IS d.project_id
             WHERE d.id=?1 AND d.deleted=0 AND d.status='decided' AND t.id=?2 AND t.deleted=0
               AND NOT EXISTS(SELECT 1 FROM sync_derived WHERE decision_id=d.id OR todo_id=t.id)
               AND NOT EXISTS(SELECT 1 FROM decision_followups f WHERE (f.decision_id=d.id OR f.todo_id=t.id)
                 AND f.kind IS NOT NULL AND f.revision=(
                   SELECT MAX(revision) FROM decision_followups WHERE decision_id=f.decision_id))",
            rusqlite::params![decision, todo],
        )?;
        anyhow::ensure!(inserted == 1, "决定或行动已变化，请重新核对来源");
        tx.execute(
            "INSERT INTO decision_followups(decision_id,revision,operation,kind,todo_id,created_at)
             VALUES(?1,COALESCE((SELECT MAX(revision) FROM decision_followups WHERE decision_id=?1),0)+1,
                    'legacy','task',?2,?3)",
            rusqlite::params![decision,todo,now],
        )?;
        Ok(())
    })
}

/// The old table name is retained for compatibility with V10/V11 backups.
pub fn spawned_task(conn: &Connection, decision_id: &str) -> anyhow::Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT todo_id FROM sync_derived WHERE decision_id=?1",
            [decision_id],
            |r| r.get(0),
        )
        .optional()?)
}

/// Only called in the transaction that transfers the losing pair to a draft.
pub fn detach_spawned_task(
    conn: &Connection,
    decision_id: &str,
    todo_id: &str,
) -> anyhow::Result<()> {
    let changed = conn.execute(
        "DELETE FROM sync_derived WHERE decision_id=?1 AND todo_id=?2",
        rusqlite::params![decision_id, todo_id],
    )?;
    anyhow::ensure!(changed == 1, "决定和派生任务的关系已变化，请重新核对");
    Ok(())
}

/// 放弃（留痕不删除）
pub fn drop_decision(conn: &db::Context<'_>, id: &str, reason: &str) -> anyhow::Result<Decision> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(super::validation("放弃理由不能为空"));
    }
    conn.write(|tx| {
        ensure_pending(&get(tx, id)?)?;
        tx.execute(
            "UPDATE decisions SET status='dropped', resolution=?2, decided_date=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, reason, conn.today(), conn.now_ts()],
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
    let mut sql = format!("{} WHERE deleted=0", followup::SELECT);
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
    fn concurrent_note_conversion_returns_domain_error_to_second_writer() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        static WAITING: AtomicBool = AtomicBool::new(false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let first = Connection::open(&path).unwrap();
        let first_ctx = crate::db::context(&first);
        first.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrate::run(&first).unwrap();
        let second = Connection::open(&path).unwrap();
        let note = super::super::quick_notes::create(&first_ctx, "2026-10-01", "convert once", None).unwrap();
        first.execute_batch("BEGIN IMMEDIATE").unwrap();
        from_note(&first_ctx, &note.id).unwrap();
        second.busy_handler(Some(|attempt| {
            WAITING.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2));
            attempt < 2500
        })).unwrap();
        let worker = std::thread::spawn(move || create(&crate::db::context(&second), &NewDecision {
            title: "MCP".into(),
            source_note_id: Some(note.id),
            ..Default::default()
        }));
        // Wait for actual contention, not an assumed thread schedule.
        let start = Instant::now();
        while !WAITING.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(4) {
            std::thread::yield_now();
        }
        first.execute_batch("COMMIT").unwrap();
        let error = worker.join().unwrap().unwrap_err();
        assert!(WAITING.load(Ordering::SeqCst));
        assert!(error.is::<super::super::ValidationError>());
        assert_eq!(error.to_string(), "该随手记已转为待决定");
        assert_eq!(list(&first, None, None, None).unwrap().items.len(), 1);
    }

    #[test]
    fn conversion_checks_live_note_and_inherits_only_unspecified_fields() {
        use super::super::{boards, projects, quick_notes};
        let c = setup();
        let ctx = crate::db::context(&c);
        let b = boards::create(&ctx, "板块", "#abcdef").unwrap();
        let p = projects::create(&ctx, "原项目", "#abcdef", None).unwrap();
        let other = projects::create(&ctx, "另一个项目", "#abcdef", None).unwrap();
        let n = quick_notes::create_in_project(&ctx, "2026-10-01", "随手记", Some(&b.id), Some(&p.id)).unwrap();
        let input = NewDecision {
            title: "自定义标题".into(),
            source_note_id: Some(n.id.clone()),
            project_id: Some(other.id.clone()),
            ..Default::default()
        };
        quick_notes::delete(&ctx, &n.id).unwrap();
        assert!(create(&ctx, &input).unwrap_err().is::<super::super::ValidationError>());
        quick_notes::restore(&ctx, &n.id).unwrap();
        let d = create(&ctx, &input).unwrap();
        assert_eq!((d.board_id, d.project_id), (Some(b.id), Some(other.id)));
    }

    #[test]
    fn state_machine() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let d = create(&ctx, &NewDecision { title: "做不做手机版".into(), ..Default::default() })
            .unwrap();
        assert_eq!(d.status, PENDING);
        assert!(resolve(&ctx, &d.id, "  ", false).is_err());
        let d = resolve(&ctx, &d.id, "先不做", false).unwrap();
        assert_eq!(d.status, DECIDED);
        assert!(d.decided_date.is_some());
        // 已落定不可再操作
        assert!(resolve(&ctx, &d.id, "再改", false).is_err());
        assert!(drop_decision(&ctx, &d.id, "理由").is_err());
    }

    #[test]
    fn resolve_spawns_backlog() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let pid = super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let d = create(
            &ctx,
            &NewDecision {
                title: "存档方案".into(),
                project_id: Some(pid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        resolve(&ctx, &d.id, "用 ResourceSaver", true).unwrap();
        let backlog = super::super::todos::list_backlog(&conn, None, None).unwrap();
        assert_eq!(backlog.len(), 1);
        assert_eq!(backlog[0].title, "存档方案");
        // R8：spawn_todo 继承决定的项目归属
        assert_eq!(backlog[0].project_id.as_deref(), Some(pid.as_str()));
    }

    #[test]
    fn resolve_action_returns_exact_id_and_keeps_question_and_conclusion() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let board = crate::domain::boards::create(&ctx, "开发", "#5b8def").unwrap();
        let project = crate::domain::projects::create(&ctx, "试用版", "#c2843a", None).unwrap();
        let d = create(&ctx, &NewDecision {
            title: "是否保留旧版布局？".into(),
            board_id: Some(board.id.clone()),
            project_id: Some(project.id.clone()),
            ..Default::default()
        }).unwrap();
        let result = resolve_with_todo_title(
            &ctx, &d.id, " 仅提供新版 ", true, Some("  移除旧版入口  "),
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
        assert!(resolve_with_todo_title(&ctx, &d.id, "重试", true, Some("重复")).is_err());
        assert!(drop_decision(&ctx, &d.id, "改主意").is_err());
        assert_eq!(crate::domain::todos::list_backlog(&conn, None, None).unwrap().len(), 1);
        assert!(serde_json::to_value(get(&conn, &d.id).unwrap()).unwrap().get("spawned_todo_id").is_none());
    }

    #[test]
    fn resolve_title_validation_preserves_pending_and_legacy_omission() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let original = "原".repeat(201);
        let d = create(&ctx, &NewDecision { title: original.clone(), ..Default::default() }).unwrap();
        for (spawn, title) in [(true, "   ".to_owned()), (true, "字".repeat(201)), (false, "行动".to_owned())] {
            let err = resolve_with_todo_title(&ctx, &d.id, "决定", spawn, Some(&title)).unwrap_err();
            assert!(err.downcast_ref::<crate::domain::ValidationError>().is_some());
            assert_eq!(get(&conn, &d.id).unwrap().status, PENDING);
        }
        resolve_with_todo_title(&ctx, &d.id, "决定", true, None).unwrap();
        let first = crate::domain::todos::list_backlog(&conn, None, None).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title, original);
        assert_eq!(first[0].note, "源自待决定：决定");

        let d = create(&ctx, &NewDecision { title: "行动".into(), ..Default::default() }).unwrap();
        let title = "𠮷".repeat(200);
        let result = resolve_with_todo_title(&ctx, &d.id, "结论", true, Some(&title)).unwrap();
        let todo = crate::domain::todos::get(&conn, result.spawned_todo_id.as_ref().unwrap()).unwrap();
        assert_eq!(todo.title, title);
    }

    #[test]
    fn resolve_rejected_todo_rolls_back_decision_inside_outer_transaction() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let board = crate::domain::boards::create(&ctx, "开发", "#5b8def").unwrap();
        let d = create(&ctx, &NewDecision {
            title: "保留旧版？".into(), board_id: Some(board.id.clone()), ..Default::default()
        }).unwrap();
        crate::domain::boards::set_archived(&ctx, &board.id, true).unwrap();
        crate::domain::with_immediate_tx(&conn, |tx| {
            assert!(resolve_with_todo_title(&crate::db::context(tx), &d.id, "不保留", true, Some("移除入口")).is_err());
            assert_eq!(get(tx, &d.id)?.status, PENDING);
            assert!(crate::domain::todos::list_backlog(tx, None, None)?.is_empty());
            let plain = resolve_with_todo_title(&crate::db::context(tx), &d.id, "不保留", false, None)?;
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
        let ctx = crate::db::context(&conn);
        let board = super::super::boards::create(&ctx, "开发", "#5b8def").unwrap();
        let pid = super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let other = super::super::projects::create(&ctx, "别的项目", "#88aa33", None).unwrap().id;
        let d = create(
            &ctx,
            &NewDecision {
                title: "存档方案".into(),
                context: Some("需要决定资源格式".into()),
                board_id: Some(board.id.clone()),
                project_id: Some(pid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let decided = resolve(&ctx, &d.id, "用 ResourceSaver", true).unwrap();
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
        let scheduled = super::super::todos::schedule(&ctx, &todo.id, Some("2026-10-22")).unwrap();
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
        let unscheduled = super::super::todos::schedule(&ctx, &todo.id, None).unwrap();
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
        let ctx = crate::db::context(&conn);
        let plain = create(&ctx, &NewDecision { title: "无来源".into(), ..Default::default() }).unwrap();
        assert_eq!(plain.source_kind, SOURCE_UNKNOWN);
        assert!(plain.source_ref.is_none());

        let n = super::super::quick_notes::create(&ctx, "2026-10-13", "来源随手记", None).unwrap();
        // 带 source_note_id 但不显式给 kind：默认 note，source_ref 回落 note id
        let note = create(
            &ctx,
            &NewDecision { title: "来自随手记".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(note.source_kind, SOURCE_NOTE);
        assert_eq!(note.source_ref.as_deref(), Some(n.id.as_str()));

        // 显式合法来源 + 说明原样保留（只记录字符串，不读取）
        let explicit = create(
            &ctx,
            &NewDecision {
                title: "显式来源".into(),
                source_kind: Some("review".into()),
                source_ref: Some("review-example.md#3".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(explicit.source_kind, "review");
        assert_eq!(explicit.source_ref.as_deref(), Some("review-example.md#3"));

        // GUI 新建缺省 manual；显式值不被覆盖
        let gui = create_from_gui(&ctx, &NewDecision { title: "GUI 新建".into(), ..Default::default() }).unwrap();
        assert_eq!(gui.source_kind, SOURCE_MANUAL);
        let gui_note = create_from_gui(
            &ctx,
            &NewDecision { title: "GUI 指定".into(), source_kind: Some("session".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(gui_note.source_kind, "session");

        // 非法来源 = 校验类错误，不落库
        let err = create(
            &ctx,
            &NewDecision { title: "坏来源".into(), source_kind: Some("telepathy".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(err.downcast_ref::<super::super::ValidationError>().is_some(), "{err}");
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 5);
    }

    #[test]
    fn from_note_keeps_board() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = super::super::boards::create(&ctx, "美术", "#e8833a").unwrap();
        let pid = super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let n = super::super::quick_notes::create_in_project(
            &ctx, "2026-10-10", "像素还是手绘？", Some(&b.id), Some(&pid),
        )
        .unwrap();
        let d = from_note(&ctx, &n.id).unwrap();
        assert_eq!(d.board_id.as_deref(), Some(b.id.as_str()));
        assert_eq!(d.project_id.as_deref(), Some(pid.as_str()));
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
    }

    /// 幂等：同一随手记重复「转为待决定」第二次被拒（C9 校验类），库中仍只有一条
    #[test]
    fn from_note_rejects_duplicate() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let n = super::super::quick_notes::create_in_project(
            &ctx, "2026-10-11", "要不要上桌面端？", None, None,
        )
        .unwrap();
        let d = from_note(&ctx, &n.id).unwrap();
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
        let err = from_note(&ctx, &n.id).unwrap_err();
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
        let ctx = crate::db::context(&conn);
        let n = super::super::quick_notes::create_in_project(
            &ctx, "2026-10-12", "要不要做创意工坊？", None, None,
        )
        .unwrap();
        let d = create(
            &ctx,
            &NewDecision { title: "自定义标题".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(d.source_note_id.as_deref(), Some(n.id.as_str()));
        // 重复（create 路径）被拒，消息与 from_note 路径一致
        let err = create(
            &ctx,
            &NewDecision { title: "再转一次".into(), source_note_id: Some(n.id.clone()), ..Default::default() },
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "该随手记已转为待决定");
        assert!(err.downcast_ref::<super::super::ValidationError>().is_some());
        // from_note 路径同样被拒（守卫同源）
        assert!(from_note(&ctx, &n.id).is_err());
        assert_eq!(list(&conn, None, None, None).unwrap().items.len(), 1);
    }

    #[test]
    fn create_and_list_by_project() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let pid = super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let d = create(
            &ctx,
            &NewDecision { title: "挂项目的决定".into(), project_id: Some(pid.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(d.project_id.as_deref(), Some(pid.as_str()));
        create(&ctx, &NewDecision { title: "无项目".into(), ..Default::default() }).unwrap();
        // 项目不存在被拒
        assert!(create(
            &ctx,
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
        let d = create(&crate::db::context(conn), &NewDecision { title: title.into(), ..Default::default() }).unwrap();
        let d = match settle {
            Some(DECIDED) => resolve(&crate::db::context(conn), &d.id, "就这么办", false).unwrap(),
            Some(DROPPED) => drop_decision(&crate::db::context(conn), &d.id, "不做了").unwrap(),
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
        let ctx = crate::db::context(&conn);
        let mk = |title: &str, context: &str| {
            create(
                &ctx,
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
        let c = resolve(&ctx, &a, "结论：跳跃用老方案", false).unwrap();
        let r = list(&conn, None, None, Some("老方案")).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].id, c.id);

        // AND：关键词 + status 过滤
        assert_eq!(list(&conn, Some(PENDING), None, Some("跳跃")).unwrap().items.len(), 1);
        assert_eq!(list(&conn, Some(DECIDED), None, Some("跳跃")).unwrap().items.len(), 1);
        // trim / 空串 = 未检索
        assert_eq!(list(&conn, None, None, Some("   ")).unwrap().items.len(), 3);
        // 项目过滤 AND（无项目归属时命中空集，不报错）
        let pid = super::super::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        assert!(list(&conn, None, Some(&pid), Some("跳跃")).unwrap().items.is_empty());

        // 上限 200 + truncated（未带关键词不设上限、旗标恒 false）
        for i in 0..205 {
            create(&ctx, &NewDecision { title: format!("批量决定 {i:03}"), ..Default::default() }).unwrap();
        }
        let r = list(&conn, None, None, Some("批量决定")).unwrap();
        assert_eq!(r.items.len(), 200);
        assert!(r.truncated);
        let all = list(&conn, None, None, None).unwrap();
        assert!(all.items.len() > 200);
        assert!(!all.truncated);
    }
}
