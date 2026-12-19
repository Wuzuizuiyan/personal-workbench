//! Read projections for tasks. Calendar bucketing is intentionally separate
//! from the scheduled-range search and its optional undated backlog.
use super::{row_to_todo, Todo};
use crate::{
    db,
    domain::{period, push_like_clause, search_limit_clause, ListPage},
};
use rusqlite::{params_from_iter, Connection, ToSql};

type Args = Vec<Box<dyn ToSql>>;

fn fetch(conn: &Connection, sql: &str, args: &[Box<dyn ToSql>]) -> anyhow::Result<Vec<Todo>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter().map(Box::as_ref)), row_to_todo)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn add_scope(
    sql: &mut String,
    args: &mut Args,
    board: Option<&str>,
    project: Option<&str>,
    session: Option<&str>,
) {
    for (clause, id) in [
        (" AND board_id = ?", board),
        (" AND project_id = ?", project),
        (" AND session_id = ?", session),
    ] {
        if let Some(id) = id {
            sql.push_str(clause);
            args.push(Box::new(id.to_owned()));
        }
    }
}

/// 某日**排期**待办（start_date = date，单口径）。
/// 消费方 = 全景「今日一行」（`event_stream::pano_summary`，保留按排期日口径）；
/// 日视图 / 日历 / MCP get_day 请用 `list_for_day`（认 due，见其文档）。
pub fn list_by_date(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    period::parse_date(date)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND start_date=?1
         ORDER BY done, sort_order, created_at",
    )?;
    let rows = stmt.query_map([date], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 某日待办（日视图 / 日历 / MCP get_day 口径）：start_date = date，
/// 或 start_date 为空（backlog）且 due_date = date——对齐「接下来」（list_upcoming）
/// 的落窗取早者与全景时间条，start=NULL + due 落窗的待办跳转后有落点。
/// start_date 非空时 due_date 不参与匹配（start 优先，不重复计入另一日）；两日期皆空不进。
/// 与 `list_by_date`（start_date 单口径）**有意并存**：全景「今日一行」（pano_summary）
/// 保留 start_date 口径，勿让该调用方改用本函数。
pub fn list_for_day(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    period::parse_date(date)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND (start_date=?1 OR (start_date IS NULL AND due_date=?1))
         ORDER BY done, sort_order, created_at",
    )?;
    let rows = stmt.query_map([date], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 日历可见窗口取数（GUI 新契约 `list_calendar_todos`）：**start 优先、start 空认 due**——
/// `start_date ∈ [from,to]`，或 `start_date IS NULL` 且 `due_date ∈ [from,to]`（与 `list_for_day`
/// 同一分桶语义，窗口化后不拉全量 backlog）；排除 `deleted`；可选项目过滤；含已完成项。
/// 排序按命中日（`COALESCE(start_date, due_date)`）→ done → sort_order → created_at。
pub fn list_calendar(
    conn: &Connection,
    from: &str,
    to: &str,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<Todo>> {
    period::parse_date(from)?;
    period::parse_date(to)?;
    let mut sql = String::from(
        "SELECT * FROM todos WHERE deleted=0
           AND ((start_date >= ?1 AND start_date <= ?2)
                OR (start_date IS NULL AND due_date >= ?1 AND due_date <= ?2))",
    );
    let mut args: Args = vec![Box::new(from.to_owned()), Box::new(to.to_owned())];
    add_scope(&mut sql, &mut args, None, project_id, None);
    sql.push_str(" ORDER BY COALESCE(start_date, due_date), done, sort_order, created_at");
    fetch(conn, &sql, &args)
}

/// The interval is inclusive. With no interval every scheduled task is in
/// scope. Undated rows are included only when explicitly requested.
#[derive(Default)]
pub struct TodoQuery<'a> {
    pub range: Option<(&'a str, &'a str)>,
    pub include_backlog: bool,
    pub board_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub keyword: Option<&'a str>,
}

impl TodoQuery<'_> {
    pub fn list(self, conn: &Connection) -> anyhow::Result<ListPage<Todo>> {
        let mut sql = String::from("SELECT * FROM todos WHERE deleted=0");
        let mut args = Args::new();
        if let Some((from, to)) = self.range {
            period::parse_date(from)?;
            period::parse_date(to)?;
            sql.push_str(if self.include_backlog {
                " AND ((start_date >= ?1 AND start_date <= ?2) OR start_date IS NULL)"
            } else {
                " AND (start_date >= ?1 AND start_date <= ?2)"
            });
            args.push(Box::new(from.to_owned()));
            args.push(Box::new(to.to_owned()));
        } else if !self.include_backlog {
            sql.push_str(" AND start_date IS NOT NULL");
        }
        add_scope(
            &mut sql,
            &mut args,
            self.board_id,
            self.project_id,
            self.session_id,
        );
        let keyword = self.keyword.map(str::trim).filter(|s| !s.is_empty());
        if let Some(keyword) = keyword {
            push_like_clause(&mut sql, &mut args, &["title", "note"], keyword);
        }
        sql.push_str(" ORDER BY start_date, done, sort_order, created_at");
        if keyword.is_some() {
            sql.push_str(&search_limit_clause());
            Ok(ListPage::cut(fetch(conn, &sql, &args)?))
        } else {
            Ok(ListPage::plain(fetch(conn, &sql, &args)?))
        }
    }
}

// Compatibility entry points for existing callers. Keep SQL in TodoQuery.
pub fn list_range(
    conn: &Connection,
    from: &str,
    to: &str,
    board_id: Option<&str>,
    include_backlog: bool,
    project_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<ListPage<Todo>> {
    list_range_ex(
        conn,
        from,
        to,
        board_id,
        include_backlog,
        project_id,
        None,
        keyword,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn list_range_ex(
    conn: &Connection,
    from: &str,
    to: &str,
    board_id: Option<&str>,
    include_backlog: bool,
    project_id: Option<&str>,
    session_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<ListPage<Todo>> {
    TodoQuery {
        range: Some((from, to)),
        board_id,
        include_backlog,
        project_id,
        session_id,
        keyword,
    }
    .list(conn)
}

pub fn list_all_filtered(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
    include_backlog: bool,
    keyword: Option<&str>,
) -> anyhow::Result<ListPage<Todo>> {
    list_all_filtered_ex(conn, board_id, project_id, include_backlog, None, keyword)
}

pub fn list_all_filtered_ex(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
    include_backlog: bool,
    session_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<ListPage<Todo>> {
    TodoQuery {
        range: None,
        board_id,
        project_id,
        include_backlog,
        session_id,
        keyword,
    }
    .list(conn)
}

/// The backlog list and badge both include completed, unscheduled tasks.
fn backlog_source(board_id: Option<&str>, project_id: Option<&str>) -> (String, Args) {
    let mut source = String::from(" FROM todos WHERE deleted=0 AND start_date IS NULL");
    let mut args = Args::new();
    add_scope(&mut source, &mut args, board_id, project_id, None);
    (source, args)
}

pub fn list_backlog(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<Todo>> {
    let (source, args) = backlog_source(board_id, project_id);
    let mut sql = format!("SELECT *{source}");
    if board_id.is_none() {
        sql.push_str(" ORDER BY board_id, sort_order, created_at");
    } else {
        sql.push_str(" ORDER BY sort_order, created_at");
    }
    fetch(conn, &sql, &args)
}

pub fn backlog_count(conn: &Connection, project_id: Option<&str>) -> anyhow::Result<i64> {
    let (source, args) = backlog_source(None, project_id);
    Ok(conn.query_row(
        &format!("SELECT COUNT(*){source}"),
        params_from_iter(args.iter().map(Box::as_ref)),
        |r| r.get(0),
    )?)
}

/// 某会话析出的待办（V5 S7 查询面，走 idx_todos_session）：两个析出通道同一张指针，
/// 按析出先后序（created_at, rowid；同秒物理插入序）。
pub fn list_by_session(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<Todo>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND session_id=?1 ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([session_id], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 今日到期未完成（提醒用）
pub fn list_due_on(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND done=0 AND due_date=?1
         ORDER BY sort_order, created_at",
    )?;
    let rows = stmt.query_map([date], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 到期与旧逾期未完成（提醒用）：所有 due_date ≤ date 的
/// 未完成待办——昨天及更早的旧逾期不再静默消失；每条每天去重一次的机制由 reminder_log
/// 兜底（见 reminder/scheduler.rs）。排序：due_date 升序（旧逾期在前），其余同 list_due_on。
pub fn list_due_up_to(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND done=0 AND due_date IS NOT NULL AND due_date<=?1
         ORDER BY due_date, sort_order, created_at",
    )?;
    let rows = stmt.query_map([date], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 接下来（全景「接下来」区块）：明天起到今天+days 的未完成待办。
/// 命中：start_date ∈ (今天, 今天+days] 或 due_date ∈ (今天, 今天+days]；
/// 两日期都 NULL 的 backlog 自然排除，已完成 / 已删除排除（一天 start 与 due
/// 同落区间也只有一行，OR 条件天然去重）。
/// 排序：相关日期（落在区间内的那个，两个都落在取早者）升序，其后 sort_order, created_at。
pub fn list_upcoming(conn: &db::Context<'_>, days: i64) -> anyhow::Result<Vec<Todo>> {
    let from_s = conn.today();
    let today = period::parse_date(&from_s)?;
    let to = today + chrono::Duration::days(days.clamp(0, 90));
    let to_s = to.to_string();
    let mut stmt = conn.prepare(
        "SELECT * FROM todos
         WHERE deleted=0 AND done=0
           AND ((start_date > ?1 AND start_date <= ?2) OR (due_date > ?1 AND due_date <= ?2))
         ORDER BY MIN(IFNULL(CASE WHEN start_date > ?1 AND start_date <= ?2 THEN start_date END, '9999-12-31'),
                      IFNULL(CASE WHEN due_date  > ?1 AND due_date  <= ?2 THEN due_date  END, '9999-12-31')),
                  sort_order, created_at",
    )?;
    let rows = stmt.query_map(rusqlite::params![from_s, to_s], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
