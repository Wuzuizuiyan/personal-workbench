//! 待办：CRUD、勾选、backlog（start_date IS NULL）、排期。

use super::model::{Todo, TodoPatch};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub mod focus;
mod ordering;
mod query;
pub use ordering::{reorder, TodoPosition};
pub use query::{
    backlog_count, list_all_filtered, list_all_filtered_ex, list_backlog, list_by_date,
    list_by_session, list_calendar, list_due_on, list_due_up_to, list_for_day, list_range,
    list_range_ex, list_upcoming, TodoQuery,
};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewTodo {
    pub title: String,
    pub board_id: Option<String>,
    pub milestone_id: Option<String>,
    pub project_id: Option<String>,
    pub note: Option<String>,
    pub start_date: Option<String>, // None = backlog
    pub due_date: Option<String>,
    /// 析出指针（V5 S7）：会话视图「转为待办」/ agent 经 MCP 自建时回填；普通新建恒 None。
    pub session_id: Option<String>,
}

pub(super) fn row_to_todo(r: &rusqlite::Row) -> rusqlite::Result<Todo> {
    Ok(Todo {
        id: r.get("id")?,
        board_id: r.get("board_id")?,
        milestone_id: r.get("milestone_id")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        note: r.get("note")?,
        start_date: r.get("start_date")?,
        due_date: r.get("due_date")?,
        done: r.get::<_, i64>("done")? != 0,
        done_at: r.get("done_at")?,
        status: r.get("status")?,
        assigned_agent_id: r.get("assigned_agent_id")?,
        session_id: r.get("session_id")?,
        sort_order: r.get("sort_order")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Todo> {
    conn.query_row(
        "SELECT * FROM todos WHERE id=?1 AND deleted=0",
        [id],
        row_to_todo,
    )
    .map_err(super::map_no_rows)
}

fn validate_dates(start: Option<&str>, due: Option<&str>) -> anyhow::Result<()> {
    if let Some(s) = start {
        super::period::parse_date(s)?;
    }
    if let Some(d) = due {
        super::period::parse_date(d)?;
    }
    Ok(())
}

/// 确认只针对本次排期，不随任务保存。已有倒挂日期不妨碍编辑其他字段。
fn check_schedule(
    old: Option<&Todo>, start: Option<&str>, due: Option<&str>, allow: bool,
) -> anyhow::Result<()> {
    validate_dates(start, due)?;
    let Some(start) = start else { return Ok(()) };
    if let Some(t) = old {
        let original = t.due_date.as_deref();
        if Some(start) == t.start_date.as_deref() && due == original {
            return Ok(());
        }
        if Some(start) != t.start_date.as_deref() && due != original
            && original.is_some_and(|d| start > d || due.is_some_and(|new| start > new))
        {
            return Err(super::validation("逾期改期必须保留原截止日，请分开修改两个日期"));
        }
    }
    if let Some(d) = due.filter(|d| start > *d && !allow) {
        return Err(super::validation(format!(
            "开工日 {start} 晚于截止日 {d}，确认保留截止日和逾期信息后请传 allow_after_due=true"
        )));
    }
    Ok(())
}

pub fn create(conn: &db::Context<'_>, input: &NewTodo) -> anyhow::Result<Todo> {
    create_confirmed(conn, input, false)
}

pub fn create_confirmed(conn: &db::Context<'_>, input: &NewTodo, allow_after_due: bool) -> anyhow::Result<Todo> {
    conn.write(|conn| {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(super::validation("待办标题不能为空"));
        }
        check_schedule(None, input.start_date.as_deref(), input.due_date.as_deref(), allow_after_due)?;
        if let Some(bid) = &input.board_id {
            let b = super::boards::get(conn, bid)?;
            // 写面对齐读面——归档板块列表默认读不到、也不可写入；
            // 与「读不到」同为校验类错误（MCP → invalid_params/-32602）
            if b.archived {
                return Err(super::validation(format!(
                    "板块「{}」已归档，不能新建待办（先取消归档，或换一个未归档板块）",
                    b.name
                )));
            }
        }
        // C7：milestone_id 存在性同 board_id 走校验类错误（此前只靠 FK，MCP 侧落 -32603）
        if let Some(mid) = &input.milestone_id {
            super::milestones::get(conn, mid)?;
        }
        if let Some(pid) = &input.project_id {
            super::projects::get(conn, pid)?;
        }
        if let Some(sid) = &input.session_id {
            conn.verify_session(sid)?;
        }
        let id = db::new_id();
        let now = conn.now_ts();
        // C8 / V3.1 S5：新待办排到待办列尾（status 列缺省 'todo'），保持「新任务在列尾」的既有观感
        let next_order: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM todos WHERE deleted=0 AND status='todo'",
            [],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO todos (id, board_id, milestone_id, project_id, title, note, start_date, due_date, sort_order, session_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            rusqlite::params![
                id,
                input.board_id,
                input.milestone_id,
                input.project_id,
                title,
                input.note.clone().unwrap_or_default(),
                input.start_date,
                input.due_date,
                next_order,
                input.session_id,
                now
            ],
        )?;
        get(conn, &id)
    })
}

pub fn update(conn: &db::Context<'_>, id: &str, patch: &TodoPatch) -> anyhow::Result<Todo> {
    update_checked(conn, id, patch, None).map(|(_, after)| after)
}

/// 读旧值、比较完整快照和局部更新处于同一写事务中。秒级 updated_at 不能独立判断冲突。
/// 已有外层事务时复用它，独立调用时先取得写锁。返回真实变更前后的记录供联动导出。
pub fn update_checked(
    conn: &db::Context<'_>,
    id: &str,
    patch: &TodoPatch,
    expected: Option<&Todo>,
) -> anyhow::Result<(Todo, Todo)> {
    edit_existing(conn, id, expected, |tx, t| apply_patch(tx, t, patch))
}

/// The before-image used for export is exactly the row checked for this
/// mutation. Compose with an outer MCP transaction via a savepoint.
fn edit_existing<T>(
    conn: &db::Context<'_>,
    id: &str,
    expected: Option<&Todo>,
    edit: impl FnOnce(&db::Context<'_>, &Todo) -> anyhow::Result<T>,
) -> anyhow::Result<(Todo, T)> {
    conn.write(|tx| {
        let before = get(tx, id)?;
        if expected.is_some_and(|snapshot| snapshot != &before) {
            return Err(super::validation("任务已被更新，请重新读取并核对修改"));
        }
        let result = edit(tx, &before)?;
        Ok((before, result))
    })
}

fn apply_patch(conn: &db::Context<'_>, t: &Todo, patch: &TodoPatch) -> anyhow::Result<Todo> {
    let id = &t.id;
    let title = patch
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&t.title);
    let note = patch.note.as_deref().unwrap_or(&t.note);
    // 空字符串统一视为「清除」（JSON null 与缺省无法区分，哨兵值约定与 MCP 一致）
    let norm = |o: Option<String>| o.and_then(|s| if s.is_empty() { None } else { Some(s) });
    let board_id = patch.board_id.clone().map(norm).unwrap_or_else(|| t.board_id.clone());
    let milestone_id = patch
        .milestone_id
        .clone()
        .map(norm)
        .unwrap_or_else(|| t.milestone_id.clone());
    let project_id = patch
        .project_id
        .clone()
        .map(norm)
        .unwrap_or_else(|| t.project_id.clone());
    let start_date = patch
        .start_date
        .clone()
        .map(norm)
        .unwrap_or_else(|| t.start_date.clone());
    let due_date = patch
        .due_date
        .clone()
        .map(norm)
        .unwrap_or_else(|| t.due_date.clone());
    let sort_order = patch.sort_order.unwrap_or(t.sort_order);
    check_schedule(Some(t), start_date.as_deref(), due_date.as_deref(), patch.allow_after_due.unwrap_or(false))?;
    if let Some(bid) = &board_id {
        super::boards::get(conn, bid)?;
    }
    // 软删除仅关闭新关联。重送相同 ID 和省略字段都保留历史引用。
    if let Some(mid) = milestone_id.as_ref().filter(|_| milestone_id != t.milestone_id) {
        super::milestones::get(conn, mid)?;
    }
    if let Some(pid) = &project_id {
        super::projects::get(conn, pid)?;
    }
    conn.execute(
        "UPDATE todos SET title=?2, note=?3, board_id=?4, milestone_id=?5, project_id=?6,
            start_date=?7, due_date=?8, sort_order=?9, updated_at=?10
         WHERE id=?1",
        rusqlite::params![
            id, title, note, board_id, milestone_id, project_id, start_date, due_date, sort_order,
            conn.now_ts()
        ],
    )?;
    get(conn, id)
}

/// 解析回填的完成时间：先经 `db::normalize_timestamp` 无歧义归一
/// （R6：`YYYY-M-D`、`YYYY/M/D`、`YYYY.M.D`、`YYYY年M月D日`、`T` 分隔、省略秒等；日期简写补
/// `12:00:00`）——歧义写法（`MM/DD/YYYY`、带时区、自然语言）一律不猜、拒绝。
/// 拒绝未来时刻——回填只面向「昨天做完了忘了勾」的补录场景。校验只有这一份，GUI 命令与 MCP 工具共用。
pub fn parse_done_at(s: &str, now: chrono::NaiveDateTime) -> anyhow::Result<String> {
    let full = db::normalize_timestamp(s).ok_or_else(|| {
        super::validation(format!(
            "无效完成时间 '{s}'（接受无歧义写法：YYYY-MM-DD、YYYY-M-D、YYYY/M/D、YYYY.M.D、\
             YYYY年M月D日，可带 HH:MM[:SS] 或 THH:MM[:SS]；不接受月日顺序歧义/时区/自然语言）"
        ))
    })?;
    let dt = chrono::NaiveDateTime::parse_from_str(&full, "%Y-%m-%d %H:%M:%S")
        .map_err(|e| super::validation(format!("无效完成时间 '{s}'：{e}")))?;
    if dt > now {
        return Err(super::validation(format!("完成时间不能在未来：{full}")));
    }
    Ok(full)
}

/// `export_dates` 的结果：`dates` = 可安全导出的规范日期；`skipped` = 无法无歧义解析的
/// 原始值（含 todo_id/字段），供 GUI/MCP 记录日志，**绝不猜测后传给导出链**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportDates {
    pub dates: Vec<String>,
    pub skipped: Vec<String>,
}

/// 写操作联动导出的日期集合（R7）：GUI 命令与 MCP 工具共用的唯一收集点。
/// 覆盖**变更前后**的 `start_date` / `due_date` / `done_at`（日期部分）并附带今天——
/// 删除、恢复、完成撤销、改期覆盖都不会漏刷旧/新日、周、月文件。去重由
/// `markdown::export_after_dates` 兜底（此处保持稳定顺序：before → after → today）。
/// **只收规范可解析日期**：`done_at` 先经 `db::normalize_timestamp`（无歧义才收）；
/// 历史脏值原样进 `skipped` 并继续处理其余有效日期——异常旧值不能短路今天/新周期的导出。
pub fn export_dates(before: Option<&Todo>, after: Option<&Todo>, today: &str) -> ExportDates {
    fn push_date(out: &mut Vec<String>, d: &str) {
        if !d.is_empty() && !out.iter().any(|x| x == d) {
            out.push(d.to_string());
        }
    }
    fn push_skipped(out: &mut Vec<String>, s: String) {
        if !out.iter().any(|x| x == &s) {
            out.push(s);
        }
    }
    fn add(out: &mut ExportDates, t: &Todo) {
        for (field, raw) in [("start_date", t.start_date.as_deref()), ("due_date", t.due_date.as_deref())] {
            if let Some(raw) = raw.filter(|d| !d.is_empty()) {
                if super::period::parse_date(raw).is_ok() {
                    push_date(&mut out.dates, raw);
                } else {
                    push_skipped(&mut out.skipped, format!("todo {} {field}={raw}", t.id));
                }
            }
        }
        if let Some(raw) = t.done_at.as_deref().filter(|d| !d.is_empty()) {
            match db::normalize_timestamp(raw) {
                // normalize 已保证规范形 YYYY-MM-DD HH:MM:SS，取前 10 位是安全日期
                Some(canonical) => push_date(&mut out.dates, &canonical[..10]),
                None => push_skipped(&mut out.skipped, format!("todo {} done_at={raw}", t.id)),
            }
        }
    }
    let mut out = ExportDates::default();
    if let Some(t) = before {
        add(&mut out, t);
    }
    if let Some(t) = after {
        add(&mut out, t);
    }
    push_date(&mut out.dates, today);
    out
}

/// 看板移列与复选框的排序规则不同。只有显式补录才会附带完成时间。
#[derive(Clone, Copy)]
pub enum StatusChange<'a> {
    Column(&'a str),
    Completion { done: bool, at: Option<&'a str> },
}

/// 桌面提交所见完整记录和目标。已达到目标时只回读，避免重记完成时间或制造同步写入。
pub fn transition_checked(
    conn: &db::Context<'_>,
    id: &str,
    expected: &Todo,
    change: StatusChange<'_>,
) -> anyhow::Result<(Todo, Todo)> {
    transition(conn, id, Some(expected), change)
}

/// 无快照的 MCP 和历史调用保留现有定向设定、补录与列排序语义。
pub fn set_done(conn: &db::Context<'_>, id: &str, done: bool, at: Option<&str>) -> anyhow::Result<Todo> {
    transition(conn, id, None, StatusChange::Completion { done, at }).map(|(_, after)| after)
}

pub fn set_status(conn: &db::Context<'_>, id: &str, status: &str) -> anyhow::Result<Todo> {
    transition(conn, id, None, StatusChange::Column(status)).map(|(_, after)| after)
}

pub fn transition(
    conn: &db::Context<'_>,
    id: &str,
    expected: Option<&Todo>,
    change: StatusChange<'_>,
) -> anyhow::Result<(Todo, Todo)> {
    let (target, timestamp) = match change {
        StatusChange::Column(s @ ("todo" | "doing" | "done")) => (s, None),
        StatusChange::Column(s) => {
            return Err(super::validation(format!("非法状态：{s}（仅支持 todo / doing / done）")));
        }
        StatusChange::Completion { done: true, at } => ("done", at.map(|s| parse_done_at(s, conn.now())).transpose()?),
        StatusChange::Completion { done: false, .. } => ("todo", None),
    };
    conn.write(|tx| {
        let before = get(tx, id)?;
        if expected.is_some_and(|snapshot| snapshot.id != id) {
            return Err(super::validation("任务快照与目标不一致，请重新读取"));
        }
        // 同一目标的重试包括无快照的新 MCP 请求。显式补录仍需核对快照。
        if before.status == target && (timestamp.is_none() || timestamp == before.done_at) {
            return Ok((before.clone(), before));
        }
        if expected.is_some_and(|snapshot| snapshot != &before) {
            return Err(super::validation("任务已被更新，请核对最新内容后重试"));
        }
        let order = if matches!(change, StatusChange::Column(_))
            && before.status != target && target != "done"
        {
            tx.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM todos
                 WHERE deleted=0 AND status=?1 AND id!=?2",
                rusqlite::params![target, id],
                |r| r.get::<_, i64>(0),
            )?
        } else {
            before.sort_order
        };
        let now = conn.now_ts();
        let done = target == "done";
        let done_at = done.then(|| timestamp.as_deref().unwrap_or(&now));
        tx.execute(
            "UPDATE todos SET status=?2, done=?3, done_at=?4, sort_order=?5, updated_at=?6
             WHERE id=?1 AND deleted=0",
            rusqlite::params![id, target, done, done_at, order, now],
        )?;
        Ok((before, get(tx, id)?))
    })
}

pub fn delete(conn: &db::Context<'_>, id: &str) -> anyhow::Result<()> {
    delete_checked(conn, id, None).map(|_| ())
}

pub fn delete_checked(conn: &db::Context<'_>, id: &str, expected: Option<&Todo>) -> anyhow::Result<Todo> {
    let (before, ()) = edit_existing(conn, id, expected, |tx, _| {
        tx.execute(
            "UPDATE todos SET deleted=1, updated_at=?2 WHERE id=?1 AND deleted=0",
            rusqlite::params![id, conn.now_ts()],
        )?;
        Ok(())
    })?;
    Ok(before)
}

/// 撤销删除（C1：删除 toast 内嵌「撤销」入口）：翻回 deleted 位；对未删除行是幂等空操作
pub fn restore(conn: &db::Context<'_>, id: &str) -> anyhow::Result<Todo> {
    super::relations::restore(conn, super::relations::Restorable::Todo, id, get)
}

/// 排期：backlog → 某日（拖入日历）；date=None 表示退回 backlog
pub fn schedule(conn: &db::Context<'_>, id: &str, date: Option<&str>) -> anyhow::Result<Todo> {
    schedule_checked(conn, id, date, None, false).map(|(_, after)| after)
}

pub fn schedule_checked(
    conn: &db::Context<'_>,
    id: &str,
    date: Option<&str>,
    expected: Option<&Todo>,
    allow_after_due: bool,
) -> anyhow::Result<(Todo, Todo)> {
    edit_existing(conn, id, expected, |tx, t| {
        check_schedule(Some(t), date, t.due_date.as_deref(), allow_after_due)?;
        if t.start_date.as_deref() == date {
            return Ok(t.clone());
        }
        tx.execute(
            "UPDATE todos SET start_date=?2, updated_at=?3 WHERE id=?1 AND deleted=0",
            rusqlite::params![id, date, conn.now_ts()],
        )?;
        get(tx, id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let b = crate::domain::boards::create(&crate::db::context(&conn), "程序", "#5b8def").unwrap();
        (conn, b.id)
    }

    fn check(c: &Connection, snapshot: &Todo, done: bool) -> anyhow::Result<Todo> {
        transition_checked(
            &crate::db::context(c), &snapshot.id, snapshot, StatusChange::Completion { done, at: None },
        ).map(|(_, after)| after)
    }

    #[test]
    fn repeated_checkbox_keeps_the_original_completion_and_causes_no_write() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let shown = create(&ctx, &NewTodo { title: "先完成".into(), ..Default::default() }).unwrap();
        let completed = set_done(&ctx, &shown.id, true, Some("2025-01-02")).unwrap();
        let writes = c.total_changes();
        assert_eq!(set_done(&ctx, &shown.id, true, None).unwrap(), completed);
        assert_eq!(set_status(&ctx, &shown.id, "done").unwrap(), completed);
        assert_eq!(check(&c, &shown, true).unwrap(), completed);
        assert_eq!(check(&c, &shown, true).unwrap(), completed);
        assert_eq!(c.total_changes(), writes);
        let reopened = check(&c, &completed, false).unwrap();
        assert!(!reopened.done && reopened.done_at.is_none());
        assert_eq!(check(&c, &completed, false).unwrap(), reopened);
        let count = |day| crate::domain::report::aggregate(&c, "day", day, false).unwrap().todos_done;
        assert_eq!(count("2025-01-02"), 0);
        let again = set_done(&ctx, &shown.id, true, None).unwrap();
        assert_ne!(again.done_at, completed.done_at);
        set_done(&ctx, &shown.id, true, Some("2025-01-02")).unwrap();
        assert_eq!(count("2025-01-02"), 1);
        set_done(&ctx, &shown.id, true, Some("2025-01-03")).unwrap();
        assert_eq!((count("2025-01-02"), count("2025-01-03")), (0, 1));
    }

    #[test]
    fn after_due_confirmation_is_transactional_and_preserves_deadline() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let due = "2025-01-01";
        let late = "2025-01-02";
        let input = NewTodo { title: "排期".into(), due_date: Some(due.into()), ..Default::default() };
        let t = create(&ctx, &input).unwrap();
        let equal = schedule(&ctx, &t.id, Some(due)).unwrap();
        let writes = c.total_changes();
        let mut patch = TodoPatch { start_date: Some(Some(late.into())), ..Default::default() };
        assert!(schedule(&ctx, &t.id, Some(late)).is_err());
        assert!(update(&ctx, &t.id, &patch).unwrap_err().to_string().contains("allow_after_due"));
        patch.allow_after_due = Some(true);
        patch.due_date = Some(None);
        assert!(update(&ctx, &t.id, &patch).is_err());
        assert_eq!(get(&c, &t.id).unwrap(), equal);
        assert_eq!(c.total_changes(), writes);
        let (_, moved) = schedule_checked(&ctx, &t.id, Some(late), Some(&equal), true).unwrap();
        assert_eq!(moved.due_date, t.due_date);
        let unchanged = update(&ctx, &t.id, &TodoPatch { note: Some("说明".into()), ..Default::default() }).unwrap();
        assert_eq!(unchanged.start_date.as_deref(), Some(late));
        patch.due_date = None;
        patch.start_date = Some(Some("2025-01-03".into()));
        assert_eq!(update(&ctx, &t.id, &patch).unwrap().due_date, t.due_date);
    }

    #[test]
    fn stale_snapshot_never_overwrites_same_second_edits_or_a_reopen() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let shown = create(&ctx, &NewTodo { title: "原标题".into(), ..Default::default() }).unwrap();
        let changed = update(&ctx, &shown.id, &TodoPatch {
            title: Some("另一标题".into()), ..Default::default()
        }).unwrap();
        let stale = Todo { updated_at: changed.updated_at.clone(), ..shown };
        let err = check(&c, &stale, true).unwrap_err();
        assert!(err.is::<super::super::ValidationError>());
        assert!(transition_checked(&ctx, &stale.id, &stale, StatusChange::Column("doing")).is_err());
        assert_eq!(get(&c, &stale.id).unwrap(), changed);
        let completed = check(&c, &changed, true).unwrap();
        let reopened = set_status(&ctx, &completed.id, "doing").unwrap();
        assert!(check(&c, &completed, false).is_err());
        assert!(transition_checked(&ctx, &completed.id, &completed, StatusChange::Completion {
            done: true, at: Some("2025-01-02")
        }).is_err());
        assert_eq!(get(&c, &completed.id).unwrap(), reopened);
        assert!(c.is_autocommit());
        let other = Todo { id: "wrong-id".to_owned(), ..reopened.clone() };
        assert!(transition_checked(&ctx, &reopened.id, &other, StatusChange::Column("doing")).is_err());
    }

    #[test]
    fn checked_completion_supports_explicit_backdating_and_nested_rollback() {
        let (c, _) = setup();
        let t = create(&crate::db::context(&c), &NewTodo { title: "补录".into(), ..Default::default() }).unwrap();
        let done = check(&c, &t, true).unwrap();
        let tx = c.unchecked_transaction().unwrap();
        let (old, dated) = transition_checked(&crate::db::context(&tx), &done.id, &done, StatusChange::Completion {
            done: true, at: Some("2025-01-02")
        }).unwrap();
        assert_eq!(old, done);
        assert_eq!(dated.done_at.as_deref(), Some("2025-01-02 12:00:00"));
        tx.rollback().unwrap();
        assert_eq!(get(&c, &done.id).unwrap(), done);
    }

    #[test]
    fn update_checks_complete_snapshot_and_releases_lock_on_conflict() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let initial = create(&ctx, &NewTodo { title: "试航".into(), ..Default::default() }).unwrap();
        let patch = TodoPatch { title: Some("靠岸".into()), ..Default::default() };
        let (before, after) = update_checked(&ctx, &initial.id, &patch, Some(&initial)).unwrap();
        assert_eq!(before, initial);
        assert_eq!(after.title, "靠岸");
        // 两次写入可能发生在同一秒，模拟时间戳完全相同的过时快照。
        let stale = Todo { updated_at: after.updated_at.clone(), ..initial };
        let note = TodoPatch { note: Some("已测试".into()), ..Default::default() };
        let err = update_checked(&ctx, &after.id, &note, Some(&stale)).unwrap_err();
        assert!(err.to_string().contains("任务已被更新"));
        assert!(c.is_autocommit());
        assert_eq!(get(&c, &after.id).unwrap(), after);
        assert_eq!(update(&ctx, &after.id, &note).unwrap().note, "已测试");
    }

    #[test]
    fn schedule_and_delete_check_the_rendered_task_inside_the_write_lock() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let shown = create(&ctx, &NewTodo { title: "old".into(), ..Default::default() }).unwrap();
        c.execute("UPDATE todos SET note='later' WHERE id=?1", [&shown.id]).unwrap();
        let latest = get(&c, &shown.id).unwrap();
        assert_eq!(shown.updated_at, latest.updated_at);
        let before_writes = c.total_changes();
        assert!(schedule_checked(&ctx, &shown.id, Some("2026-10-09"), Some(&shown), false).is_err());
        assert!(delete_checked(&ctx, &shown.id, Some(&shown)).is_err());
        assert_eq!(c.total_changes(), before_writes);
        assert_eq!(get(&c, &shown.id).unwrap(), latest);

        let tx = c.unchecked_transaction().unwrap();
        let (before, after) = schedule_checked(&crate::db::context(&tx), &shown.id, Some("2026-10-09"), Some(&latest), false).unwrap();
        assert_eq!(before, latest);
        assert_eq!(after.start_date.as_deref(), Some("2026-10-09"));
        assert!(delete_checked(&crate::db::context(&tx), &shown.id, Some(&before)).is_err());
        assert_eq!(delete_checked(&crate::db::context(&tx), &shown.id, Some(&after)).unwrap(), after);
        assert!(get(&tx, &shown.id).is_err());
        tx.rollback().unwrap();
        assert_eq!(get(&c, &shown.id).unwrap(), latest);
    }

    #[test]
    fn update_checked_respects_callers_transaction() {
        let (c, _) = setup();
        let initial = create(&crate::db::context(&c), &NewTodo { title: "任务".into(), ..Default::default() }).unwrap();
        let tx = c.unchecked_transaction().unwrap();
        let patch = TodoPatch { note: Some("暂存".into()), ..Default::default() };
        update_checked(&crate::db::context(&tx), &initial.id, &patch, Some(&initial)).unwrap();
        assert_eq!(get(&tx, &initial.id).unwrap().note, "暂存");
        tx.rollback().unwrap();
        assert_eq!(get(&c, &initial.id).unwrap(), initial);
    }

    #[test]
    fn backlog_lifecycle() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(
            &ctx,
            &NewTodo {
                title: "任务".into(),
                board_id: Some(bid),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(t.start_date.is_none()); // 新建即 backlog
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 1);
        let t = schedule(&ctx, &t.id, Some("2026-10-12")).unwrap();
        assert_eq!(t.start_date.as_deref(), Some("2026-10-12"));
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 0);
        assert_eq!(list_by_date(&conn, "2026-10-12").unwrap().len(), 1);
        // 退回 backlog
        let t = schedule(&ctx, &t.id, None).unwrap();
        assert!(t.start_date.is_none());
    }

    /// create 的板块校验补归档检查——归档板块拒绝写入
    /// （校验类错误，与「读不到」对齐）；取消归档后恢复可写。
    #[test]
    fn create_rejects_archived_board() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        assert!(create(
            &ctx,
            &NewTodo { title: "正常".into(), board_id: Some(bid.clone()), ..Default::default() }
        )
        .is_ok());
        crate::domain::boards::set_archived(&ctx, &bid, true).unwrap();
        let e = create(
            &ctx,
            &NewTodo { title: "归档后".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .expect_err("归档板块应拒绝新建待办");
        assert!(
            e.downcast_ref::<crate::domain::ValidationError>().is_some(),
            "应为校验类错误: {e}"
        );
        assert!(e.to_string().contains("已归档"), "{e}");
        // 归档只拦该板块：其他板块照常可写
        let b2 = crate::domain::boards::create(&ctx, "设计", "#e8833a").unwrap();
        assert!(create(
            &ctx,
            &NewTodo { title: "别处可写".into(), board_id: Some(b2.id), ..Default::default() }
        )
        .is_ok());
        // 取消归档 → 恢复可写
        crate::domain::boards::set_archived(&ctx, &bid, false).unwrap();
        assert!(create(
            &ctx,
            &NewTodo { title: "恢复".into(), board_id: Some(bid), ..Default::default() }
        )
        .is_ok());
    }

    /// 日视图 / 日历认 due。start 空 + due 当日 → 进；start 当日 + due 别日 →
    /// 只按 start 出现一次（且 due 日不出现）；双空真 backlog / start 别日 due 当日 → 不进
    /// （start 非空时 due 不顶用）。全景「今日一行」的 start-only 口径由
    /// list_by_date 单测与本断言守（本批不改动它）。
    #[test]
    fn day_view_caliber_start_or_due_when_backlog() {
        let (conn, bid) = setup();
        let mk = |title: &str, start: Option<&str>, due: Option<&str>| {
            create(
                &crate::db::context(&conn),
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    start_date: start.map(str::to_string),
                    due_date: due.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let only_due = mk("只 DDL", None, Some("2026-10-16"));
        let start_same = mk("排期当日", Some("2026-10-16"), None);
        let both_same = mk("排期与 DDL 同当日", Some("2026-10-16"), Some("2026-10-16"));
        let start_elsewhere = mk("排期 15 日 DDL 16 日", Some("2026-10-15"), Some("2026-10-16"));
        let both_null = mk("真 backlog", None, None);

        let day = list_for_day(&conn, "2026-10-16").unwrap();
        let titles: Vec<&str> = day.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["只 DDL", "排期当日", "排期与 DDL 同当日"]);
        // start 与 due 同落当日也只出现一次（OR 条件天然去重）
        assert_eq!(day.iter().filter(|t| t.id == both_same.id).count(), 1);
        // start 非空、due 当日：不进（start 优先）
        assert!(!day.iter().any(|t| t.id == start_elsewhere.id));
        assert!(!day.iter().any(|t| t.id == both_null.id));
        // due-only 项在 due 当日进、在他日不进
        assert!(list_for_day(&conn, "2026-10-17").unwrap().iter().all(|t| t.id != only_due.id));
        // start 别日项在 start 当日进（排期落点不受本改动影响）
        let day15 = list_for_day(&conn, "2026-10-15").unwrap();
        assert!(day15.iter().any(|t| t.id == start_elsewhere.id));
        // 划界：start-only 口径的 list_by_date 不受本改动影响
        let scheduled = list_by_date(&conn, "2026-10-16").unwrap();
        assert_eq!(scheduled.len(), 2);
        assert!(scheduled.iter().any(|t| t.id == start_same.id));
        assert!(scheduled.iter().any(|t| t.id == both_same.id));
    }

    /// done / status / done_at 三方同步不变量：任何写入后 done == (status=='done') == done_at.is_some()
    fn assert_in_sync(t: &Todo) {
        assert_eq!(t.done, t.status == "done", "done 与 status 脱节：{:?}", t);
        assert_eq!(t.done_at.is_some(), t.done, "done_at 与 done 脱节：{:?}", t);
    }

    /// 看板列的测试口径：某板块下指定 status 的待办，按看板同款排序（sort_order, created_at）。
    /// 注意 backlog 查询是排期口径（start_date IS NULL），doing 未排期项也在其中，不能代理「列」。
    fn col_ids(conn: &Connection, bid: &str, status: &str) -> Vec<String> {
        let mut v: Vec<Todo> = list_range(conn, "2000-01-01", "2100-01-01", Some(bid), true, None, None)
            .unwrap()
            .items
            .into_iter()
            .filter(|t| t.status == status)
            .collect();
        v.sort_by(|x, y| {
            x.sort_order.cmp(&y.sort_order).then_with(|| x.created_at.cmp(&y.created_at))
        });
        v.into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn status_done_sync_invariant() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(&ctx, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 方向 1：勾完成（set_done true）→ done=1, done_at=now, status='done'
        let t = set_done(&ctx, &t.id, true, None).unwrap();
        assert!(t.done);
        assert!(t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);

        // 方向 2：取消完成（set_done false）→ 回到待办列（status='todo'，不是 doing）
        let t = set_done(&ctx, &t.id, false, None).unwrap();
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 方向 3：拖到进行中（set_status doing）→ done=0, done_at=NULL，不引入完成态
        let t = set_status(&ctx, &t.id, "doing").unwrap();
        assert_eq!(t.status, "doing");
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_in_sync(&t);

        // doing → 拖进已完成
        let t = set_status(&ctx, &t.id, "done").unwrap();
        assert!(t.done && t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);

        // 方向 4：从已完成拖回待办（set_status todo）→ done=0, done_at=NULL
        let t = set_status(&ctx, &t.id, "todo").unwrap();
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 从已完成拖回进行中：同样清空完成态
        let t = set_status(&ctx, &t.id, "done").unwrap();
        let t = set_status(&ctx, &t.id, "doing").unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert_in_sync(&t);

        // 桌面复选框按所见快照设为完成或取消。
        let t = check(&conn, &t, true).unwrap();
        assert_eq!(t.status, "done");
        assert_in_sync(&t);
        let t = check(&conn, &t, false).unwrap();
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 进行中勾选完成，再取消时回到待办。
        let t = set_status(&ctx, &t.id, "doing").unwrap();
        let t = check(&conn, &t, true).unwrap();
        assert!(t.done && t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);
        let t = check(&conn, &t, false).unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 非法状态被拒绝
        assert!(set_status(&ctx, &t.id, "doingg").is_err());
        assert!(set_status(&ctx, &t.id, "").is_err());
        let t2 = get(&conn, &t.id).unwrap();
        assert_eq!(t2.status, "todo"); // 拒绝后不产生任何写入
    }

    #[test]
    fn done_toggle_and_validation() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(&ctx, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        let t = set_done(&ctx, &t.id, true, None).unwrap();
        assert!(t.done && t.done_at.is_some());
        let t = set_done(&ctx, &t.id, false, None).unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert!(create(&ctx, &NewTodo { title: "  ".into(), ..Default::default() }).is_err());
        assert!(create(
            &ctx,
            &NewTodo { title: "y".into(), start_date: Some("bad".into()), ..Default::default() }
        )
        .is_err());
    }

    #[test]
    fn project_filter_keeps_default_behavior() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        // project_id=None 与旧行为一致
        create(&ctx, &NewTodo { title: "无项目".into(), ..Default::default() }).unwrap();
        create(
            &ctx,
            &NewTodo {
                title: "有项目".into(),
                project_id: Some(pid.clone()),
                start_date: Some("2026-10-12".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(create(&ctx, &NewTodo { title: "x".into(), project_id: Some("no-such".into()), ..Default::default() }).is_err());
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 1);
        assert_eq!(list_backlog(&conn, None, Some(&pid)).unwrap().len(), 0);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, false, None, None).unwrap().items.len(), 1);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, false, Some(&pid), None).unwrap().items.len(), 1);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", Some(&bid), false, Some(&pid), None).unwrap().items.len(), 0);
        // 全量（含 backlog + 项目）过滤
        assert_eq!(list_range(&conn, "2000-01-01", "2100-01-01", None, true, Some(&pid), None).unwrap().items.len(), 1);
        // patch：设置 / 清空 project_id（空串 = 清除）
        let t = list_range(&conn, "2026-10-01", "2026-10-31", None, false, Some(&pid), None).unwrap().items[0].clone();
        let t2 = update(&ctx, &t.id, &TodoPatch { project_id: Some(None), ..Default::default() }).unwrap();
        assert!(t2.project_id.is_none());
        let t3 = update(&ctx, &t.id, &TodoPatch { project_id: Some(Some(pid.clone())), ..Default::default() }).unwrap();
        assert_eq!(t3.project_id.as_deref(), Some(pid.as_str()));
        assert!(update(&ctx, &t.id, &TodoPatch { project_id: Some(Some("no-such".into())), ..Default::default() }).is_err());
    }

    #[test]
    fn update_patch_partial() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(
            &ctx,
            &NewTodo { title: "a".into(), board_id: Some(bid), ..Default::default() },
        )
        .unwrap();
        let t2 = update(
            &ctx,
            &t.id,
            &TodoPatch { title: Some("b".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t2.title, "b");
        assert!(t2.board_id.is_some()); // 未触碰字段保留
        let t3 = update(
            &ctx,
            &t.id,
            &TodoPatch { board_id: Some(None), ..Default::default() },
        )
        .unwrap();
        assert!(t3.board_id.is_none()); // 显式清空生效
    }

    /// R6：完成时间入库统一规范形（无歧义写法），并计入规范化后的 done_at 日
    #[test]
    fn done_at_normalizes_unambiguous_formats() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(&ctx, &NewTodo { title: "归一".into(), ..Default::default() }).unwrap();
        for (raw, want) in [
            ("2026/1/5 14:30", "2026-01-05 14:30:00"),
            ("2026.1.6", "2026-01-06 12:00:00"),
            ("2026年1月7日 9:05:07", "2026-01-07 09:05:07"),
            ("2026-01-08T8:00", "2026-01-08 08:00:00"),
        ] {
            let t = set_done(&ctx, &t.id, false, None).unwrap();
            assert!(!t.done);
            let t = set_done(&ctx, &t.id, true, Some(raw)).unwrap();
            assert_eq!(t.done_at.as_deref(), Some(want), "raw={raw}");
            assert_in_sync(&t);
        }
        // 规范化后的日期进入 A 层完成数
        let a = crate::domain::report::aggregate(&conn, "day", "2026-01-08", false).unwrap();
        assert_eq!(a.todos_done, 1);
    }

    /// R7：变更前后 start/due/done_at 全部进入联动导出集合（GUI 与 MCP 共用）
    #[test]
    fn export_dates_collects_before_and_after() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(
            &ctx,
            &NewTodo {
                title: "改期".into(),
                start_date: Some("2026-10-01".into()),
                due_date: Some("2026-10-02".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let before = set_done(&ctx, &t.id, true, Some("2026-10-03 10:00:00")).unwrap();
        // 分开调整截止日和开工日，验证导出集合仍覆盖前后两个快照。
        update(&ctx, &t.id, &TodoPatch {
            due_date: Some(Some("2026-10-05".into())), ..Default::default()
        }).unwrap();
        let after = update(
            &ctx,
            &t.id,
            &TodoPatch {
                start_date: Some(Some("2026-10-04".into())),
                ..Default::default()
            },
        )
        .unwrap();
        let plan = export_dates(Some(&before), Some(&after), &db::today());
        let dates = &plan.dates;
        for d in ["2026-10-01", "2026-10-02", "2026-10-03", "2026-10-04", "2026-10-05"] {
            assert!(dates.iter().any(|x| x == d), "缺 {d}: {dates:?}");
        }
        assert!(dates.iter().any(|x| x == &db::today()));
        assert!(plan.skipped.is_empty(), "正常值不应产生异常: {plan:?}");
        // 删除（after=None）时仍覆盖被删行的全部旧日期 + 今天
        let deleted_plan = export_dates(Some(&after), None, &db::today());
        for d in ["2026-10-04", "2026-10-05", "2026-10-03"] {
            assert!(deleted_plan.dates.iter().any(|x| x == d), "删除应刷新 {d}: {deleted_plan:?}");
        }
        // 去重（稳定顺序）
        let mut uniq = std::collections::HashSet::new();
        assert!(dates.iter().all(|d| uniq.insert(d.clone())), "导出日期集合不应有重复: {dates:?}");
    }

    /// R6/R7：异常旧 done_at 不能被截取 10 字符后当日期传给导出链；应进 skipped 并继续
    /// 收集其余有效日期（今天不被短路），不猜测自然语言。
    #[test]
    fn export_dates_skips_unparseable_history_without_short_circuit() {
        let (conn, _) = setup();
        let t = create(
            &crate::db::context(&conn),
            &NewTodo {
                title: "脏历史".into(),
                start_date: Some("2026-09-30".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let mut dirty_before = t.clone();
        dirty_before.done_at = Some("昨天下午".into());
        let mut bad_start = t.clone();
        bad_start.start_date = Some("2026/13/40".into());
        let plan = export_dates(Some(&dirty_before), Some(&bad_start), &db::today());
        assert_eq!(plan.dates, vec!["2026-09-30".to_string(), db::today()], "有效 start 与 today 保留: {plan:?}");
        assert!(plan.skipped.iter().any(|s| s.contains("done_at=昨天下午")), "{plan:?}");
        assert!(plan.skipped.iter().any(|s| s.contains("start_date=2026/13/40")), "{plan:?}");
        // 合法新完成时间 + 异常旧值并存：新日期与今天都保留
        let mut good_after = t.clone();
        good_after.done_at = Some("2026-10-06 09:00:00".into());
        let plan = export_dates(Some(&dirty_before), Some(&good_after), &db::today());
        assert!(plan.dates.iter().any(|d| d == "2026-10-06"), "{plan:?}");
        assert!(plan.dates.iter().any(|d| d == &db::today()), "{plan:?}");
        assert!(!plan.dates.iter().any(|d| d.contains("昨天")), "{plan:?}");
    }

    /// 日历窗口（GUI 新契约）：start 优先、start 空认 due；不拉全量 backlog；项目可过滤
    #[test]
    fn calendar_window_start_first_then_due() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, start: Option<&str>, due: Option<&str>, project: Option<&str>| {
            create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    start_date: start.map(str::to_string),
                    due_date: due.map(str::to_string),
                    project_id: project.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let win_start = mk("窗内排期", Some("2026-10-20"), None, None);
        let win_due_only = mk("窗内 due-only", None, Some("2026-10-21"), Some(&pid));
        let outside_backlog = mk("窗外 backlog", None, None, None);
        let start_outside_due_inside = mk("start 窗外 due 窗内", Some("2026-10-01"), Some("2026-10-21"), None);
        let deleted = mk("已删除", Some("2026-10-20"), None, None);
        delete(&ctx, &deleted.id).unwrap();

        let rows = list_calendar(&conn, "2026-10-19", "2026-10-25", None).unwrap();
        let ids: Vec<&str> = rows.iter().map(|t| t.id.as_str()).collect();
        // start 优先：start 非空时即使 due 落窗也不重复/不因 due 入选
        assert_eq!(ids, vec![win_start.id.as_str(), win_due_only.id.as_str()]);
        assert!(!rows.iter().any(|t| t.id == outside_backlog.id));
        assert!(!rows.iter().any(|t| t.id == start_outside_due_inside.id));
        assert!(!rows.iter().any(|t| t.id == deleted.id));

        // 项目过滤同型
        let filtered = list_calendar(&conn, "2026-10-19", "2026-10-25", Some(&pid)).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, win_due_only.id);
    }

    /// backlog 计数（GUI 新契约）：与 list_backlog 实际列表严格同条件（含已完成）
    #[test]
    fn backlog_count_matches_list_backlog() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, project: Option<&str>| {
            create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    project_id: project.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        mk("普通 backlog", None);
        let done = mk("已完成 backlog", None);
        set_done(&ctx, &done.id, true, None).unwrap();
        mk("项目 backlog", Some(&pid));
        let deleted = mk("已删除 backlog", None);
        delete(&ctx, &deleted.id).unwrap();
        // 排期项不计入
        let scheduled = mk("排期项", None);
        schedule(&ctx, &scheduled.id, Some("2026-10-21")).unwrap();

        assert_eq!(backlog_count(&conn, None).unwrap(), 3);
        assert_eq!(backlog_count(&conn, None).unwrap(), list_backlog(&conn, None, None).unwrap().len() as i64);
        assert_eq!(backlog_count(&conn, Some(&pid)).unwrap(), 1);
        assert_eq!(
            backlog_count(&conn, Some(&pid)).unwrap(),
            list_backlog(&conn, None, Some(&pid)).unwrap().len() as i64
        );
        assert_eq!(backlog_count(&conn, Some("no-such")).unwrap(), 0);
    }

    /// done_at 回填（补录历史完成）——写入点纪律：只在 set_done 白名单函数内
    #[test]
    fn done_at_backfill_into_a_layer() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(
            &ctx,
            &NewTodo { title: "回填任务".into(), start_date: Some("2026-10-05".into()), ..Default::default() },
        )
        .unwrap();
        // 完整时间戳回填 → done_at 原样落库，且计入该日 A 层完成数（done_at 口径）
        let t = set_done(&ctx, &t.id, true, Some("2026-10-05 14:30:00")).unwrap();
        assert!(t.done && t.status == "done");
        assert_eq!(t.done_at.as_deref(), Some("2026-10-05 14:30:00"));
        assert_in_sync(&t);
        let a = crate::domain::report::aggregate(&conn, "day", "2026-10-05", false).unwrap();
        assert_eq!(a.todos_done, 1);
        assert_eq!(a.todos_total, 1);
        // 日期简写补 12:00:00（先取消再回填另一天）
        let t = set_done(&ctx, &t.id, false, None).unwrap();
        assert!(t.done_at.is_none());
        let t = set_done(&ctx, &t.id, true, Some("2026-10-06")).unwrap();
        assert_eq!(t.done_at.as_deref(), Some("2026-10-06 12:00:00"));
        // 回填只影响对应周期：10-05 完成数归零，10-06 = 1
        let a5 = crate::domain::report::aggregate(&conn, "day", "2026-10-05", false).unwrap();
        let a6 = crate::domain::report::aggregate(&conn, "day", "2026-10-06", false).unwrap();
        assert_eq!(a5.todos_done, 0);
        assert_eq!(a6.todos_done, 1);
        // 省略 at = 现状（now）
        let t = set_done(&ctx, &t.id, false, None).unwrap();
        let t = set_done(&ctx, &t.id, true, None).unwrap();
        assert!(t.done_at.is_some());
        assert_ne!(t.done_at.as_deref(), Some("2026-10-06 12:00:00"));
    }

    #[test]
    fn done_at_rejects_future_and_bad_format() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(&ctx, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        // 未来日期 / 未来时刻拒绝
        assert!(set_done(&ctx, &t.id, true, Some("2999-01-01")).is_err());
        let later = (crate::db::business_now() + chrono::Duration::hours(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        assert!(set_done(&ctx, &t.id, true, Some(&later)).is_err());
        // 非法 / 歧义格式拒绝（R6：无歧义写法才归一，月日顺序歧义不猜）
        assert!(set_done(&ctx, &t.id, true, Some("bad")).is_err());
        assert!(set_done(&ctx, &t.id, true, Some("2026-10-05 25:00:00")).is_err());
        assert!(set_done(&ctx, &t.id, true, Some("10/05/2026")).is_err());
        assert!(set_done(&ctx, &t.id, true, Some("2026-10-05T10:00:00Z")).is_err());
        // 拒绝后不产生任何写入
        let t2 = get(&conn, &t.id).unwrap();
        assert!(!t2.done && t2.done_at.is_none() && t2.status == "todo");
        // 过去时刻可入（时间旅行夹具）
        assert!(set_done(&ctx, &t.id, true, Some("2020-01-01 08:00:00")).is_ok());
    }

    /// C1：软删除撤销——翻回 deleted 位 + updated_at；未删除行幂等空操作；不存在的 id 报错
    #[test]
    fn delete_and_restore() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let t = create(&ctx, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        delete(&ctx, &t.id).unwrap();
        assert!(get(&conn, &t.id).is_err()); // 软删除后常规查询不可见
        let deleted_flag: i64 = conn
            .query_row("SELECT deleted FROM todos WHERE id=?1", [&t.id], |r| r.get(0))
            .unwrap();
        assert_eq!(deleted_flag, 1);
        let restored = restore(&ctx, &t.id).unwrap();
        assert_eq!(restored.id, t.id); // restore 后 get 可见即 deleted=0
        assert!(list_backlog(&conn, None, None).unwrap().iter().any(|x| x.id == t.id));
        // 幂等：对未删除行再 restore 不报错
        assert!(restore(&ctx, &t.id).is_ok());
        // 不存在的 id 报错
        assert!(restore(&ctx, "no-such").is_err());
    }

    /// C8 / V3.1 S5：新建待办排进待办列尾（sort_order 随创建递增），「新任务在列尾」观感不变
    #[test]
    fn create_appends_to_todo_tail() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let t1 = create(
            &ctx,
            &NewTodo { title: "a".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let t2 = create(
            &ctx,
            &NewTodo { title: "b".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let t3 = create(&ctx, &NewTodo { title: "c".into(), ..Default::default() }).unwrap();
        assert!(t1.sort_order < t2.sort_order && t2.sort_order < t3.sort_order);
        // backlog 顺序 = 创建顺序（既有口径：sort_order, created_at）
        let ids: Vec<String> = list_backlog(&conn, Some(&bid), None)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, vec![t1.id, t2.id]);
    }

    /// C8：reorder 整列重编 sort_order（0,1,2…），查询侧按新顺序返回
    #[test]
    fn reorder_column_renumbers_and_persists() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let mk = |title: &str| {
            create(
                &ctx,
                &NewTodo { title: title.into(), board_id: Some(bid.clone()), ..Default::default() },
            )
            .unwrap()
        };
        let a = mk("a");
        let b = mk("b");
        let c = mk("c");
        let d = mk("d");
        // 库内顺序 a,b,c,d；拖成 d,a,c,b
        reorder(
            &ctx,
            "todo",
            Some(&bid),
            &[(&d).into(), (&a).into(), (&c).into(), (&b).into()],
        )
        .unwrap();
        let ts = list_backlog(&conn, Some(&bid), None).unwrap();
        let ids: Vec<String> = ts.iter().map(|t| t.id.clone()).collect();
        assert_eq!(ids, vec![d.id, a.id, c.id, b.id]);
        // 重编为 0,1,2…（规避中值/小数：全整型连续）
        assert_eq!(
            ts.iter().map(|t| t.sort_order).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
    }

    /// C8：reorder 的列成员校验——非法 status / 重复 id / 跨列 / 跨板块 / 不存在 id 全部拒绝且零写入
    #[test]
    fn reorder_validates_column_membership() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let b2 = crate::domain::boards::create(&ctx, "美术", "#e8833a").unwrap();
        let a = create(
            &ctx,
            &NewTodo { title: "a".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let b = create(
            &ctx,
            &NewTodo { title: "b".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let x = create(
            &ctx,
            &NewTodo { title: "x".into(), board_id: Some(b2.id.clone()), ..Default::default() },
        )
        .unwrap();
        let doing = create(
            &ctx,
            &NewTodo { title: "d".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        set_status(&ctx, &doing.id, "doing").unwrap();
        // 非法 status
        assert!(reorder(&ctx, "bogus", Some(&bid), &[(&a).into(), (&b).into()]).is_err());
        // 重复 id
        assert!(reorder(&ctx, "todo", Some(&bid), &[(&a).into(), (&a).into()]).is_err());
        // 跨列 id（doing 项混进 todo 列）
        assert!(reorder(&ctx, "todo", Some(&bid), &[(&a).into(), (&doing).into()]).is_err());
        // 跨板块 id（x 属于 b2）
        assert!(reorder(&ctx, "todo", Some(&bid), &[(&a).into(), (&x).into()]).is_err());
        // 不存在 id
        let missing = TodoPosition { id: "no-such".into(), ..TodoPosition::from(&b) };
        assert!(reorder(&ctx, "todo", Some(&bid), &[(&a).into(), missing]).is_err());
        // 全部拒绝路径零写入：todo 列 a,b 位次仍按创建时
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![a.id.clone(), b.id.clone()]);
        // 全局列（board_id=None）接受跨板块列表，重编 0,1,2…
        reorder(&ctx, "todo", None, &[(&x).into(), (&a).into(), (&b).into()]).unwrap();
        assert_eq!(get(&conn, &x.id).unwrap().sort_order, 0);
        assert_eq!(get(&conn, &a.id).unwrap().sort_order, 1);
        assert_eq!(get(&conn, &b.id).unwrap().sort_order, 2);
        // 板块域排序只影响本板块列，不打乱其他板块成员
        assert_eq!(get(&conn, &x.id).unwrap().sort_order, 0);
        assert_eq!(list_backlog(&conn, Some(&b2.id), None).unwrap()[0].id, x.id);
    }

    /// C8：跨列拖拽（set_status）落到目标列尾；同列重复调用不挪动；done 收敛不变量不受影响
    #[test]
    fn cross_column_status_change_appends_to_tail() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let mk = |title: &str| {
            create(
                &ctx,
                &NewTodo { title: title.into(), board_id: Some(bid.clone()), ..Default::default() },
            )
            .unwrap()
        };
        let a = mk("a");
        let b = mk("b");
        let c = mk("c");
        // 初始列序 a,b,c；a 拖进 doing（空列 → 位次 0）
        let moved = set_status(&ctx, &a.id, "doing").unwrap();
        assert_eq!(moved.status, "doing");
        assert_eq!(moved.sort_order, 0);
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![b.id.clone(), c.id.clone()]);
        // b 拖进 doing → 排尾（a 之后）
        let b2 = set_status(&ctx, &b.id, "doing").unwrap();
        assert!(b2.sort_order > 0);
        // a 拖回 todo → 排尾（c 之后）
        let a2 = set_status(&ctx, &a.id, "todo").unwrap();
        assert_eq!(a2.status, "todo");
        assert_in_sync(&a2);
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![c.id.clone(), a.id.clone()]);
        // 幂等：c 已在 todo，重复 set_status('todo') 不挪动
        set_status(&ctx, &c.id, "todo").unwrap();
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![c.id.clone(), a.id.clone()]);
    }

    /// 全景「接下来」：区间边界——今天排除、今天+7 包含、+8 排除；
    /// 已完成 / 已删除 / backlog（两日期皆 NULL）排除；start 与 due 同落区间去重
    #[test]
    fn upcoming_window_boundaries_and_exclusions() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let d = |o: i64| (crate::db::business_now() + chrono::Duration::days(o)).format("%Y-%m-%d").to_string();
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    start_date: start,
                    due_date: due,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let today_start = mk("今天开始", Some(d(0)), None);
        let today_due = mk("今天到期", None, Some(d(0)));
        let tomorrow = mk("明天", Some(d(1)), None);
        let last_day = mk("第七天到期", None, Some(d(7)));
        let beyond = mk("第八天", Some(d(8)), None);
        let both = mk("起止同区间", Some(d(3)), Some(d(3))); // start/due 同天 → 只出一行
        let backlog = mk("backlog", None, None);
        let done_one = mk("已完成", Some(d(2)), None);
        set_done(&ctx, &done_one.id, true, None).unwrap();
        let deleted_one = mk("已删除", Some(d(2)), None);
        delete(&ctx, &deleted_one.id).unwrap();

        let up = list_upcoming(&ctx, 7).unwrap();
        let titles: Vec<&str> = up.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["明天", "起止同区间", "第七天到期"]); // 相关日期升序
        assert_eq!(up.first().unwrap().id, tomorrow.id);
        assert_eq!(up.last().unwrap().id, last_day.id);
        assert_eq!(up.iter().filter(|t| t.id == both.id).count(), 1); // 去重
        assert!(!up.iter().any(|t| t.id == today_start.id)); // 今天排除
        assert!(!up.iter().any(|t| t.id == today_due.id)); // 今天排除
        assert!(!up.iter().any(|t| t.id == beyond.id)); // 今天+8 出界
        assert!(!up.iter().any(|t| t.id == backlog.id)); // 两日期皆 NULL 排除
        assert!(!up.iter().any(|t| t.id == done_one.id));
        assert!(!up.iter().any(|t| t.id == deleted_one.id));
    }

    /// 全景「接下来」：相关日期 = 落在区间内的 start/due 取早者——
    /// start 在区间外、due 在区间内按 due 排序；start 早于 due 时按 start 排序
    #[test]
    fn upcoming_orders_by_earliest_in_range_date() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let d = |o: i64| (crate::db::business_now() + chrono::Duration::days(o)).format("%Y-%m-%d").to_string();
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    start_date: start,
                    due_date: due,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        // a：start 昨天（出界）、due +5 → 相关日期 = +5
        let a = mk("a", Some(d(-1)), Some(d(5)));
        // b：start +2、due +6 → 相关日期 = +2（取早者，不是 due）
        let b = mk("b", Some(d(2)), Some(d(6)));
        // c：start +4 → 相关日期 = +4
        let c = mk("c", Some(d(4)), None);
        let up = list_upcoming(&ctx, 7).unwrap();
        let ids: Vec<&str> = up.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec![b.id.as_str(), c.id.as_str(), a.id.as_str()]);
    }

    /// 提醒取数扩到全部 due ≤ 当日且未完成——旧逾期在列；
    /// 未来 / 无 DDL / 已完成 / 已删除不在列；list_due_on 保持「只今天」单口径（其他调用方不受影响）。
    #[test]
    fn due_up_to_covers_overdue_with_caliber_kept() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let mk = |title: &str, due: Option<&str>| {
            create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    due_date: due.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let _old_overdue = mk("旧逾期", Some("2026-10-13"));
        let _today_due = mk("今天到期", Some("2026-10-15"));
        let _future_due = mk("未来到期", Some("2026-10-16"));
        let _no_due = mk("无 DDL", None);
        let done_old = mk("已完成旧逾期", Some("2026-10-12"));
        set_done(&ctx, &done_old.id, true, None).unwrap();
        let deleted_old = mk("已删除旧逾期", Some("2026-10-11"));
        delete(&ctx, &deleted_old.id).unwrap();

        let dues = list_due_up_to(&conn, "2026-10-15").unwrap();
        let titles: Vec<&str> = dues.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["旧逾期", "今天到期"], "due_date 升序，只含未完成且 due ≤ 当日");
        // 单口径函数不受影响：list_due_on 仍只认「今天」
        let on_rows = list_due_on(&conn, "2026-10-15").unwrap();
        let on: Vec<&str> = on_rows.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(on, vec!["今天到期"]);
    }

    /// C7：milestone_id 存在性校验（create + update 两路径）——非法值走校验类错误
    /// （mcp-api 调用约定 9「不存在 id → -32602」），不再只靠 FK 落 -32603
    #[test]
    fn milestone_id_validated_as_validation_error() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let ms = crate::domain::milestones::create(
            &ctx,
            &crate::domain::milestones::NewMilestone {
                board_id: bid,
                title: "第一章".into(),
                target_date: None,
                ..Default::default()
            },
        )
        .unwrap();
        // 合法值照常写入
        let t = create(
            &ctx,
            &NewTodo { title: "有里程碑".into(), milestone_id: Some(ms.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t.milestone_id.as_deref(), Some(ms.id.as_str()));

        // create：不存在的里程碑 → 校验类错误
        let e = create(
            &ctx,
            &NewTodo { title: "x".into(), milestone_id: Some("no-such".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");

        // update：同样走校验类错误；空串仍是「清除」哨兵（不受影响）
        let e = update(
            &ctx,
            &t.id,
            &TodoPatch { milestone_id: Some(Some("no-such".into())), ..Default::default() },
        )
        .unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");
        let cleared = update(
            &ctx,
            &t.id,
            &TodoPatch { milestone_id: Some(None), ..Default::default() },
        )
        .unwrap();
        assert!(cleared.milestone_id.is_none());

        let linked = create(&ctx, &NewTodo {
            title: "旧关联".into(), milestone_id: Some(ms.id.clone()), ..Default::default()
        }).unwrap();
        // 软删的里程碑不可再挂（get 带 deleted=0）
        crate::domain::milestones::delete(&ctx, &ms.id).unwrap();
        let edit = TodoPatch {
            note: Some("保留".into()), start_date: Some(Some("2025-03-01".into())),
            ..Default::default()
        };
        let saved = update(&ctx, &linked.id, &edit).unwrap();
        assert_eq!(saved.milestone_id.as_ref(), Some(&ms.id));
        let attach = TodoPatch { milestone_id: Some(Some(ms.id.clone())), ..Default::default() };
        assert!(update(&ctx, &cleared.id, &attach).is_err());
        assert!(update(&ctx, &linked.id, &attach).is_ok());
        assert!(create(
            &ctx,
            &NewTodo { title: "y".into(), milestone_id: Some(ms.id.clone()), ..Default::default() },
        )
        .is_err());
        crate::domain::milestones::restore(&ctx, &ms.id).unwrap();
        let restored = get(&conn, &linked.id).unwrap();
        assert_eq!(restored.note, "保留");
        assert_eq!(restored.milestone_id, Some(ms.id));
    }

    /// E1 跨实体检索（T2）：关键词与既有过滤 AND、trim 空串忽略、`%` / `_` / `\` 字面量转义、
    /// 上限 200 条 + `truncated` 旗标（不无声截断）
    #[test]
    fn keyword_search_ands_filters_and_truncates() {
        let (conn, bid) = setup();
        let mk = |title: &str, note: Option<&str>, start: Option<&str>| {
            create(
                &crate::db::context(&conn),
                &NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    note: note.map(str::to_string),
                    start_date: start.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let a = mk("跳跃手感", Some("碰撞盒调过了"), Some("2026-10-10"));
        let b = mk("存档方案", Some("跳跃相关的坑"), None); // 备注命中
        let c = mk("100%完成度", None, Some("2026-10-11")); // 字面量 % 命中
        let d = mk("别的任务", Some("100x 不算"), Some("2026-10-11"));

        // T2 两字段（title / note）命中
        let r = list_all_filtered(&conn, None, None, true, Some("跳跃")).unwrap();
        assert_eq!(r.items.len(), 2);
        assert!(r.items.iter().any(|t| t.id == a) && r.items.iter().any(|t| t.id == b));
        assert!(!r.truncated);

        // AND：关键词 + 区间过滤（未排期的 b 出局）
        let r = list_range(&conn, "2026-10-01", "2026-10-31", None, false, None, Some("跳跃")).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].id, a);

        // trim / 空串 = 未检索（等价于不带关键词，且不走上限）
        let none = list_all_filtered(&conn, None, None, true, None).unwrap();
        let blank = list_all_filtered(&conn, None, None, true, Some("   ")).unwrap();
        assert_eq!(blank.items.len(), none.items.len());
        assert_eq!(blank.items.len(), 4);
        assert!(!blank.truncated);

        // 转义：`%` / `_` / `\` 只作字面量
        let r = list_all_filtered(&conn, None, None, true, Some("100%")).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].id, c);
        assert!(!r.items.iter().any(|t| t.id == d), "搜「100%」不得命中「100x」");
        let r = list_all_filtered(&conn, None, None, true, Some("100")).unwrap();
        assert_eq!(r.items.len(), 2);
        let r = list_all_filtered(&conn, None, None, true, Some("100_")).unwrap();
        assert!(r.items.is_empty(), "下划线按字面量匹配");
        let e = mk("反斜杠 C:\\path", None, Some("2026-10-12"));
        let r = list_all_filtered(&conn, None, None, true, Some("C:\\path")).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].id, e);

        // 先装满一页，再多放一条和多条。两种入口都必须保留最先排入的 200 个 ID。
        let mut matches = Vec::new();
        for count in [200, 201, 205] {
            for i in matches.len()..count {
                matches.push(mk(&format!("批量命中 {i:03}"), None, None));
            }
            let all = list_all_filtered(&conn, None, None, true, Some("批量命中")).unwrap();
            let ranged = list_range(
                &conn,
                "2026-10-01",
                "2026-10-31",
                None,
                true,
                None,
                Some("批量命中"),
            )
            .unwrap();
            assert_eq!(all.truncated, count > 200, "命中 {count} 条");
            assert_eq!(ranged.truncated, all.truncated, "命中 {count} 条");
            assert_eq!(ranged.items, all.items);
            assert_eq!(all.items.len(), 200);
            for (row, id) in all.items.iter().zip(&matches) {
                assert_eq!(&row.id, id);
            }
        }
        let without_backlog = list_range(
            &conn, "2026-10-01", "2026-10-31", None, false, None, Some("批量命中"),
        ).unwrap();
        assert!(without_backlog.items.is_empty() && !without_backlog.truncated);
        // 未带关键词不设上限（旧行为不变），truncated 恒 false
        let all = list_all_filtered(&conn, None, None, true, None).unwrap();
        assert!(all.items.len() > 200);
        assert!(!all.truncated);
    }

    #[test]
    fn json_task_patch_preserves_null_and_clears_with_empty_strings() {
        use crate::domain::{milestones, projects};
        use serde_json::json;

        let (conn, board) = setup();
        let ctx = crate::db::context(&conn);
        let project = projects::create(&ctx, "项目", "#113355", None).unwrap();
        let milestone = milestones::create(
            &ctx,
            &milestones::NewMilestone {
                board_id: board.clone(),
                title: "阶段".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let task = create(
            &ctx,
            &NewTodo {
                title: "保留归属".into(),
                board_id: Some(board),
                project_id: Some(project.id),
                milestone_id: Some(milestone.id),
                start_date: Some("2026-10-01".into()),
                due_date: Some("2026-10-02".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let apply = |before: &Todo, fields| {
            let patch: TodoPatch = serde_json::from_value(fields).unwrap();
            update_checked(&ctx, &task.id, &patch, Some(before))
                .unwrap()
                .1
        };
        let kept = apply(
            &task,
            json!({
                "note": "继续推进", "board_id": null, "project_id": null,
                "milestone_id": null, "start_date": null, "due_date": null
            }),
        );
        assert_eq!(kept.note, "继续推进");
        assert_eq!(kept.board_id, task.board_id);
        assert_eq!(kept.project_id, task.project_id);
        assert_eq!(kept.milestone_id, task.milestone_id);
        assert_eq!(kept.start_date, task.start_date);
        assert_eq!(kept.due_date, task.due_date);
        let cleared = apply(
            &kept,
            json!({
                "board_id": "", "project_id": "", "milestone_id": "",
                "start_date": "", "due_date": ""
            }),
        );
        assert_eq!(cleared.note, kept.note);
        assert!(cleared.board_id.is_none());
        assert!(cleared.project_id.is_none());
        assert!(cleared.milestone_id.is_none());
        assert!(cleared.start_date.is_none());
        assert!(cleared.due_date.is_none());
    }
}
