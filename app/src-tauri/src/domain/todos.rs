//! 待办：CRUD、勾选、backlog（start_date IS NULL）、排期。

use super::model::{Todo, TodoPatch};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub mod focus;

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
    Ok(conn
        .query_row(
            "SELECT * FROM todos WHERE id=?1 AND deleted=0",
            [id],
            row_to_todo,
        )
        .map_err(super::map_no_rows)?)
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

pub fn create(conn: &Connection, input: &NewTodo) -> anyhow::Result<Todo> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(super::validation("待办标题不能为空"));
    }
    validate_dates(input.start_date.as_deref(), input.due_date.as_deref())?;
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
        super::sessions::get(conn, sid)?; // 析出指针：外键之外的友好校验（含软删除可见性）
    }
    let id = db::new_id();
    let now = db::now_ts();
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
}

pub fn update(conn: &Connection, id: &str, patch: &TodoPatch) -> anyhow::Result<Todo> {
    update_checked(conn, id, patch, None).map(|(_, after)| after)
}

/// 读旧值、比较完整快照和局部更新处于同一写事务中。秒级 updated_at 不能独立判断冲突。
/// 已有外层事务时复用它，独立调用时先取得写锁。返回真实变更前后的记录供联动导出。
pub fn update_checked(
    conn: &Connection,
    id: &str,
    patch: &TodoPatch,
    expected: Option<&Todo>,
) -> anyhow::Result<(Todo, Todo)> {
    let tx = if conn.is_autocommit() {
        Some(rusqlite::Transaction::new_unchecked(
            conn,
            rusqlite::TransactionBehavior::Immediate,
        )?)
    } else {
        None
    };
    let t = get(conn, id)?;
    if expected.is_some_and(|snapshot| snapshot != &t) {
        return Err(super::validation("任务已被更新，请重新读取并核对修改"));
    }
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
    validate_dates(start_date.as_deref(), due_date.as_deref())?;
    if let Some(bid) = &board_id {
        super::boards::get(conn, bid)?;
    }
    // C7：milestone_id 存在性同 board_id 走校验类错误（此前只靠 FK，MCP 侧落 -32603）
    if let Some(mid) = &milestone_id {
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
            db::now_ts()
        ],
    )?;
    let after = get(conn, id)?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok((t, after))
}

/// 解析回填的完成时间（C2 / 开放问题 #10）：先经 `db::normalize_timestamp` 无歧义归一
/// （R6：`YYYY-M-D`、`YYYY/M/D`、`YYYY.M.D`、`YYYY年M月D日`、`T` 分隔、省略秒等；日期简写补
/// `12:00:00`）——歧义写法（`MM/DD/YYYY`、带时区、自然语言）一律不猜、拒绝。
/// 拒绝未来时刻——回填只面向「昨天做完了忘了勾」的补录场景。校验只有这一份，GUI 命令与 MCP 工具共用。
pub fn parse_done_at(s: &str) -> anyhow::Result<String> {
    let full = db::normalize_timestamp(s).ok_or_else(|| {
        super::validation(format!(
            "无效完成时间 '{s}'（接受无歧义写法：YYYY-MM-DD、YYYY-M-D、YYYY/M/D、YYYY.M.D、\
             YYYY年M月D日，可带 HH:MM[:SS] 或 THH:MM[:SS]；不接受月日顺序歧义/时区/自然语言）"
        ))
    })?;
    let dt = chrono::NaiveDateTime::parse_from_str(&full, "%Y-%m-%d %H:%M:%S")
        .map_err(|e| super::validation(format!("无效完成时间 '{s}'：{e}")))?;
    if dt > chrono::Local::now().naive_local() {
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
pub fn export_dates(before: Option<&Todo>, after: Option<&Todo>) -> ExportDates {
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
    push_date(&mut out.dates, &db::today());
    out
}

/// 勾选/取消：语义写入点之一（与 set_status 互调收敛；第三条路径 toggle 走原子 SQL）。
/// done 与 status 同步收敛——true → done=1, done_at=now, status='done'；false → 回到待办列（status='todo'，不是 doing）。
/// at=Some → 回填完成时间（补录历史，校验见 parse_done_at）；at=None → 现状（now）。取消完成时 at 忽略。
pub fn set_done(conn: &Connection, id: &str, done: bool, at: Option<&str>) -> anyhow::Result<Todo> {
    get(conn, id)?;
    let done_at = if done {
        match at {
            Some(a) => Some(parse_done_at(a)?),
            None => Some(db::now_ts()),
        }
    } else {
        None
    };
    conn.execute(
        "UPDATE todos SET done=?2, done_at=?3, status=?4, updated_at=?5 WHERE id=?1",
        rusqlite::params![
            id,
            done as i64,
            done_at,
            if done { "done" } else { "todo" },
            db::now_ts()
        ],
    )?;
    get(conn, id)
}

/// 排到目标 status 列尾（C8 / V3.1 S5）：跨列拖拽的落位语义。只写 sort_order
/// （D7 双写纪律只管 done/done_at/status 三列，sort_order 不在其列）。
/// 排除自身：调用前 status 已翻转，被拖入行自身已在目标列内，须按其余成员取尾。
fn move_to_column_tail(conn: &Connection, id: &str, status: &str) -> anyhow::Result<()> {
    let next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM todos WHERE deleted=0 AND status=?1 AND id != ?2",
        rusqlite::params![status, id],
        |r| r.get(0),
    )?;
    conn.execute(
        "UPDATE todos SET sort_order=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, next, db::now_ts()],
    )?;
    Ok(())
}

/// 三态切换：语义写入点之一（与 set_done 互调收敛；第三条路径 toggle 走原子 SQL）。
/// done → done=1, done_at=now；todo/doing → done=0, done_at=NULL；todo↔doing 不引入完成态。
/// C8（V3.1 S5）落位：跨列时排到目标列尾；同列重复调用不挪动 sort_order（保持幂等）。
pub fn set_status(conn: &Connection, id: &str, status: &str) -> anyhow::Result<Todo> {
    match status {
        "done" => set_done(conn, id, true, None),
        "todo" => {
            let before = get(conn, id)?;
            let t = set_done(conn, id, false, None)?;
            if before.status != "todo" {
                move_to_column_tail(conn, id, "todo")?;
                return get(conn, id);
            }
            Ok(t)
        }
        "doing" => {
            let before = get(conn, id)?;
            conn.execute(
                "UPDATE todos SET status='doing', done=0, done_at=NULL, updated_at=?2 WHERE id=?1",
                rusqlite::params![id, db::now_ts()],
            )?;
            if before.status != "doing" {
                move_to_column_tail(conn, id, "doing")?;
            }
            get(conn, id)
        }
        _ => Err(super::validation(format!("非法状态：{status}（仅支持 todo / doing / done）"))),
    }
}

/// 翻转勾选状态。**第三条写入路径，契约：GUI 主线程串行、跨进程靠原子 SQL**——
/// 单条 UPDATE 完成读改写（SET 子句引用的是更新前的列值），done/status/done_at
/// 三方语义与 set_done 完全一致：done=1 → done_at=now, status='done'；翻回 → 待办列。
/// 不用 get+set_done 两步的原因：GUI 与 --mcp 是两个进程，读-改-写之间存在
/// lost-update 窗口（两次 toggle 只生效一次），必须交给 SQLite 原子语句。
pub fn toggle(conn: &Connection, id: &str) -> anyhow::Result<Todo> {
    get(conn, id)?; // 存在性 / 软删除校验，与两写入点同语义
    conn.execute(
        "UPDATE todos SET done = 1 - done,
             done_at = CASE WHEN done = 0 THEN ?2 ELSE NULL END,
             status = CASE WHEN done = 0 THEN 'done' ELSE 'todo' END,
             updated_at = ?2
         WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    get(conn, id)
}

/// 看板列内排序（C8 / V3.1 S5）：前端把拖拽落点展开成「该列新顺序全量 ids」，
/// 这里按 ids 顺序把整列重编 sort_order 为 0,1,2…（规避中值/小数精度问题），一次事务完成。
/// 校验：status 三态合法、ids 无重复、每个 id 都属于该列（status 命中 + 板块域一致 + 未删除）——
/// 拒绝过期/错位拖拽，不产生任何写入。不做成员数对齐：归档项目等前端隐藏项不阻断排序，
/// 未提交成员保留存量位次（看板对它不可见， backlog 等共享视图不受打乱）。
pub fn reorder(
    conn: &Connection,
    status: &str,
    board_id: Option<&str>,
    ids: &[String],
) -> anyhow::Result<()> {
    if !matches!(status, "todo" | "doing" | "done") {
        return Err(super::validation(format!(
            "非法状态：{status}（仅支持 todo / doing / done）"
        )));
    }
    if ids.is_empty() {
        return Ok(());
    }
    let mut uniq = std::collections::HashSet::new();
    if ids.iter().any(|id| !uniq.insert(id.as_str())) {
        return Err(super::validation("排序列表存在重复 id"));
    }
    let mut member_sql = String::from("SELECT id FROM todos WHERE deleted=0 AND status=?1");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(status.to_string())];
    if let Some(bid) = board_id {
        member_sql.push_str(" AND board_id = ?2");
        params.push(Box::new(bid.to_string()));
    }
    let mut stmt = conn.prepare(&member_sql)?;
    let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let members: std::collections::HashSet<String> = stmt
        .query_map(refs.as_slice(), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        if !members.contains(id) {
            return Err(super::validation(format!(
                "待办 {id} 不属于该板块列（status={status}），拒绝重排"
            )));
        }
    }
    let tx = conn.unchecked_transaction()?;
    let now = db::now_ts();
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE todos SET sort_order=?2, updated_at=?3 WHERE id=?1",
            rusqlite::params![id, i as i64, now],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn delete(conn: &Connection, id: &str) -> anyhow::Result<()> {
    get(conn, id)?;
    conn.execute(
        "UPDATE todos SET deleted=1, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
}

/// 撤销删除（C1：删除 toast 内嵌「撤销」入口）：翻回 deleted 位；对未删除行是幂等空操作
pub fn restore(conn: &Connection, id: &str) -> anyhow::Result<Todo> {
    let n = conn.execute(
        "UPDATE todos SET deleted=0, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    if n == 0 {
        return Err(super::validation(format!("待办不存在: {id}")));
    }
    get(conn, id)
}

/// 指派/清除待办的协作 agent（看板卡片指派入口，§7）。
/// agent_id=Some：校验存在且 enabled=1（停用 agent 拒绝新指派）；None：清除指派。
/// assigned_agent_id 不属于 done/status 双写点纪律的受管列（D7 只管 done/done_at/status）。
pub fn assign_agent(conn: &Connection, id: &str, agent_id: Option<&str>) -> anyhow::Result<Todo> {
    get(conn, id)?;
    if let Some(aid) = agent_id {
        let a = super::agents::get(conn, aid)?;
        if !a.enabled {
            return Err(super::validation(format!(
                "agent「{}」已停用，不能指派（可在 agent 视图重新启用）",
                a.name
            )));
        }
    }
    conn.execute(
        "UPDATE todos SET assigned_agent_id=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, agent_id, db::now_ts()],
    )?;
    get(conn, id)
}

/// 某日**排期**待办（start_date = date，单口径）。
/// 消费方 = 全景「今日一行」（`event_stream::pano_summary`，B2 拍板保留按排期日口径）；
/// 日视图 / 日历 / MCP get_day 请用 `list_for_day`（认 due，见其文档）。
pub fn list_by_date(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    super::period::parse_date(date)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM todos WHERE deleted=0 AND start_date=?1
         ORDER BY done, sort_order, created_at",
    )?;
    let rows = stmt.query_map([date], row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 某日待办（日视图 / 日历 / MCP get_day 口径，S1）：start_date = date，
/// 或 start_date 为空（backlog）且 due_date = date——对齐「接下来」（list_upcoming）
/// 的落窗取早者与全景时间条，start=NULL + due 落窗的待办跳转后有落点。
/// start_date 非空时 due_date 不参与匹配（start 优先，不重复计入另一日）；两日期皆空不进。
/// 与 `list_by_date`（start_date 单口径）**有意并存**：全景「今日一行」（pano_summary）
/// 按 B2 拍板保留 start_date 口径，勿让该调用方改用本函数。
pub fn list_for_day(conn: &Connection, date: &str) -> anyhow::Result<Vec<Todo>> {
    super::period::parse_date(date)?;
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
    super::period::parse_date(from)?;
    super::period::parse_date(to)?;
    let mut sql = String::from(
        "SELECT * FROM todos WHERE deleted=0
           AND ((start_date >= ?1 AND start_date <= ?2)
                OR (start_date IS NULL AND due_date >= ?1 AND due_date <= ?2))",
    );
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(from.to_string()),
        Box::new(to.to_string()),
    ];
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    sql.push_str(" ORDER BY COALESCE(start_date, due_date), done, sort_order, created_at");
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 区间查询：start_date ∈ [from, to]；可选板块过滤；可选附带 backlog；可选项目过滤；
/// 可选关键词（title / note 子串，E1；空串忽略）。返回 `ListPage`（关键词检索面上限 200 + `truncated`）。
pub fn list_range(
    conn: &Connection,
    from: &str,
    to: &str,
    board_id: Option<&str>,
    include_backlog: bool,
    project_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<super::ListPage<Todo>> {
    list_range_ex(conn, from, to, board_id, include_backlog, project_id, None, keyword)
}

/// list_range + 会话来源过滤（MCP 补全 G5：`list_todos` 的 `session_id?` 扩参，
/// 与 board_id/project_id 同型组合过滤）+ 关键词扩参（E1）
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
) -> anyhow::Result<super::ListPage<Todo>> {
    super::period::parse_date(from)?;
    super::period::parse_date(to)?;
    let date_cond = if include_backlog {
        "((start_date >= ?1 AND start_date <= ?2) OR start_date IS NULL)"
    } else {
        "(start_date >= ?1 AND start_date <= ?2)"
    };
    let mut sql = format!("SELECT * FROM todos WHERE deleted=0 AND {date_cond}");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(from.to_string()),
        Box::new(to.to_string()),
    ];
    if let Some(bid) = board_id {
        sql.push_str(" AND board_id = ?");
        params.push(Box::new(bid.to_string()));
    }
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    if let Some(sid) = session_id {
        sql.push_str(" AND session_id = ?");
        params.push(Box::new(sid.to_string()));
    }
    let kw = keyword.map(str::trim).filter(|k| !k.is_empty());
    if let Some(k) = kw {
        super::push_like_clause(&mut sql, &mut params, &["title", "note"], k);
    }
    sql.push_str(" ORDER BY start_date, done, sort_order, created_at");
    if kw.is_some() {
        // 关键词面：多取 1 条用于判定截断（E1：200 条 + truncated，不无声截断）
        sql.push_str(&super::search_limit_clause());
    }
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_todo)?;
    let items = rows.collect::<Result<Vec<_>, _>>()?;
    // 只有关键词检索面才裁上限（未带关键词 = 旧行为，不设上限、旗标恒 false）
    Ok(if kw.is_some() {
        super::ListPage::cut(items)
    } else {
        super::ListPage::plain(items)
    })
}

/// 全部排期待办（无日期区间；MCP list_todos 无区间分支的领域层归属）：
/// start_date IS NOT NULL，可选板块 / 项目过滤，可选附带 backlog，可选关键词（E1）
pub fn list_all_filtered(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
    include_backlog: bool,
    keyword: Option<&str>,
) -> anyhow::Result<super::ListPage<Todo>> {
    list_all_filtered_ex(conn, board_id, project_id, include_backlog, None, keyword)
}

/// list_all_filtered + 会话来源过滤（MCP 补全 G5，同 list_range_ex）+ 关键词扩参（E1）
pub fn list_all_filtered_ex(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
    include_backlog: bool,
    session_id: Option<&str>,
    keyword: Option<&str>,
) -> anyhow::Result<super::ListPage<Todo>> {
    let mut sql = String::from("SELECT * FROM todos WHERE deleted=0 AND (start_date IS NOT NULL");
    if include_backlog {
        sql.push_str(" OR start_date IS NULL");
    }
    sql.push(')');
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(bid) = board_id {
        sql.push_str(" AND board_id = ?");
        params.push(Box::new(bid.to_string()));
    }
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    if let Some(sid) = session_id {
        sql.push_str(" AND session_id = ?");
        params.push(Box::new(sid.to_string()));
    }
    let kw = keyword.map(str::trim).filter(|k| !k.is_empty());
    if let Some(k) = kw {
        super::push_like_clause(&mut sql, &mut params, &["title", "note"], k);
    }
    sql.push_str(" ORDER BY start_date, done, sort_order, created_at");
    if kw.is_some() {
        // 关键词面：多取 1 条用于判定截断（E1：200 条 + truncated）
        sql.push_str(&super::search_limit_clause());
    }
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_todo)?;
    let items = rows.collect::<Result<Vec<_>, _>>()?;
    // 只有关键词检索面才裁上限（未带关键词 = 旧行为，不设上限、旗标恒 false）
    Ok(if kw.is_some() {
        super::ListPage::cut(items)
    } else {
        super::ListPage::plain(items)
    })
}

/// backlog = start_date IS NULL；可选板块 / 项目过滤
pub fn list_backlog(
    conn: &Connection,
    board_id: Option<&str>,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<Todo>> {
    let mut sql = String::from("SELECT * FROM todos WHERE deleted=0 AND start_date IS NULL");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(bid) = board_id {
        sql.push_str(" AND board_id = ?");
        params.push(Box::new(bid.to_string()));
    }
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    if board_id.is_none() {
        sql.push_str(" ORDER BY board_id, sort_order, created_at");
    } else {
        sql.push_str(" ORDER BY sort_order, created_at");
    }
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// backlog 计数（GUI 新契约 `get_backlog_count`）：与 `list_backlog` **同源同条件**
/// （`deleted=0 AND start_date IS NULL` + 可选项目过滤；**含已完成**——不擅改既有列表口径）。
pub fn backlog_count(conn: &Connection, project_id: Option<&str>) -> anyhow::Result<i64> {
    let mut sql = String::from("SELECT COUNT(*) FROM todos WHERE deleted=0 AND start_date IS NULL");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(pid.to_string()));
    }
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    Ok(conn.query_row(&sql, param_refs.as_slice(), |r| r.get(0))?)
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

/// 排期：backlog → 某日（拖入日历）；date=None 表示退回 backlog
pub fn schedule(conn: &Connection, id: &str, date: Option<&str>) -> anyhow::Result<Todo> {
    get(conn, id)?;
    if let Some(d) = date {
        super::period::parse_date(d)?;
    }
    conn.execute(
        "UPDATE todos SET start_date=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, date, db::now_ts()],
    )?;
    get(conn, id)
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

/// 到期与旧逾期未完成（提醒用，设计约定 / 2026-10-15）：所有 due_date ≤ date 的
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
pub fn list_upcoming(conn: &Connection, days: i64) -> anyhow::Result<Vec<Todo>> {
    let today = super::period::parse_date(&db::today())?;
    let to = today + chrono::Duration::days(days.clamp(0, 90));
    let (from_s, to_s) = (db::today(), to.to_string());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let b = crate::domain::boards::create(&conn, "程序", "#5b8def").unwrap();
        (conn, b.id)
    }

    #[test]
    fn update_checks_complete_snapshot_and_releases_lock_on_conflict() {
        let (c, _) = setup();
        let initial = create(&c, &NewTodo { title: "试航".into(), ..Default::default() }).unwrap();
        let patch = TodoPatch { title: Some("靠岸".into()), ..Default::default() };
        let (before, after) = update_checked(&c, &initial.id, &patch, Some(&initial)).unwrap();
        assert_eq!(before, initial);
        assert_eq!(after.title, "靠岸");
        // 两次写入可能发生在同一秒，模拟时间戳完全相同的过时快照。
        let stale = Todo { updated_at: after.updated_at.clone(), ..initial };
        let note = TodoPatch { note: Some("已测试".into()), ..Default::default() };
        let err = update_checked(&c, &after.id, &note, Some(&stale)).unwrap_err();
        assert!(err.to_string().contains("任务已被更新"));
        assert!(c.is_autocommit());
        assert_eq!(get(&c, &after.id).unwrap(), after);
        assert_eq!(update(&c, &after.id, &note).unwrap().note, "已测试");
    }

    #[test]
    fn update_checked_respects_callers_transaction() {
        let (c, _) = setup();
        let initial = create(&c, &NewTodo { title: "任务".into(), ..Default::default() }).unwrap();
        let tx = c.unchecked_transaction().unwrap();
        let patch = TodoPatch { note: Some("暂存".into()), ..Default::default() };
        update_checked(&tx, &initial.id, &patch, Some(&initial)).unwrap();
        assert_eq!(get(&tx, &initial.id).unwrap().note, "暂存");
        tx.rollback().unwrap();
        assert_eq!(get(&c, &initial.id).unwrap(), initial);
    }

    #[test]
    fn backlog_lifecycle() {
        let (conn, bid) = setup();
        let t = create(
            &conn,
            &NewTodo {
                title: "任务".into(),
                board_id: Some(bid),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(t.start_date.is_none()); // 新建即 backlog
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 1);
        let t = schedule(&conn, &t.id, Some("2026-10-12")).unwrap();
        assert_eq!(t.start_date.as_deref(), Some("2026-10-12"));
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 0);
        assert_eq!(list_by_date(&conn, "2026-10-12").unwrap().len(), 1);
        // 退回 backlog
        let t = schedule(&conn, &t.id, None).unwrap();
        assert!(t.start_date.is_none());
    }

    /// create 的板块校验补归档检查——归档板块拒绝写入
    /// （校验类错误，与「读不到」对齐）；取消归档后恢复可写。
    #[test]
    fn create_rejects_archived_board() {
        let (conn, bid) = setup();
        assert!(create(
            &conn,
            &NewTodo { title: "正常".into(), board_id: Some(bid.clone()), ..Default::default() }
        )
        .is_ok());
        crate::domain::boards::set_archived(&conn, &bid, true).unwrap();
        let e = create(
            &conn,
            &NewTodo { title: "归档后".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .expect_err("归档板块应拒绝新建待办");
        assert!(
            e.downcast_ref::<crate::domain::ValidationError>().is_some(),
            "应为校验类错误: {e}"
        );
        assert!(e.to_string().contains("已归档"), "{e}");
        // 归档只拦该板块：其他板块照常可写
        let b2 = crate::domain::boards::create(&conn, "设计", "#e8833a").unwrap();
        assert!(create(
            &conn,
            &NewTodo { title: "别处可写".into(), board_id: Some(b2.id), ..Default::default() }
        )
        .is_ok());
        // 取消归档 → 恢复可写
        crate::domain::boards::set_archived(&conn, &bid, false).unwrap();
        assert!(create(
            &conn,
            &NewTodo { title: "恢复".into(), board_id: Some(bid), ..Default::default() }
        )
        .is_ok());
    }

    /// （S1）：日视图 / 日历认 due。start 空 + due 当日 → 进；start 当日 + due 别日 →
    /// 只按 start 出现一次（且 due 日不出现）；双空真 backlog / start 别日 due 当日 → 不进
    /// （start 非空时 due 不顶用，拍板口径）。全景「今日一行」的 start-only 口径由
    /// list_by_date 单测与本断言守（本批不改动它）。
    #[test]
    fn day_view_caliber_start_or_due_when_backlog() {
        let (conn, bid) = setup();
        let mk = |title: &str, start: Option<&str>, due: Option<&str>| {
            create(
                &conn,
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
        assert_eq!(list_by_date(&conn, "2026-10-16").unwrap().len(), 2);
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
        let t = create(&conn, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 方向 1：勾完成（set_done true）→ done=1, done_at=now, status='done'
        let t = set_done(&conn, &t.id, true, None).unwrap();
        assert!(t.done);
        assert!(t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);

        // 方向 2：取消完成（set_done false）→ 回到待办列（status='todo'，不是 doing）
        let t = set_done(&conn, &t.id, false, None).unwrap();
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 方向 3：拖到进行中（set_status doing）→ done=0, done_at=NULL，不引入完成态
        let t = set_status(&conn, &t.id, "doing").unwrap();
        assert_eq!(t.status, "doing");
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_in_sync(&t);

        // doing → 拖进已完成
        let t = set_status(&conn, &t.id, "done").unwrap();
        assert!(t.done && t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);

        // 方向 4：从已完成拖回待办（set_status todo）→ done=0, done_at=NULL
        let t = set_status(&conn, &t.id, "todo").unwrap();
        assert!(!t.done);
        assert!(t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 从已完成拖回进行中：同样清空完成态
        let t = set_status(&conn, &t.id, "done").unwrap();
        let t = set_status(&conn, &t.id, "doing").unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert_in_sync(&t);

        // toggle 收敛到同一不变量：未勾选 → 完成 → 再翻回待办
        let t = toggle(&conn, &t.id).unwrap();
        assert_eq!(t.status, "done");
        assert_in_sync(&t);
        let t = toggle(&conn, &t.id).unwrap();
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // toggle（原子 SQL 路径）全状态覆盖：doing → toggle → done；done → toggle → todo（不是 doing）
        let t = set_status(&conn, &t.id, "doing").unwrap();
        let t = toggle(&conn, &t.id).unwrap();
        assert!(t.done && t.done_at.is_some());
        assert_eq!(t.status, "done");
        assert_in_sync(&t);
        let t = toggle(&conn, &t.id).unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert_eq!(t.status, "todo");
        assert_in_sync(&t);

        // 非法状态被拒绝
        assert!(set_status(&conn, &t.id, "doingg").is_err());
        assert!(set_status(&conn, &t.id, "").is_err());
        let t2 = get(&conn, &t.id).unwrap();
        assert_eq!(t2.status, "todo"); // 拒绝后不产生任何写入
    }

    #[test]
    fn done_toggle_and_validation() {
        let (conn, _) = setup();
        let t = create(&conn, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        let t = set_done(&conn, &t.id, true, None).unwrap();
        assert!(t.done && t.done_at.is_some());
        let t = set_done(&conn, &t.id, false, None).unwrap();
        assert!(!t.done && t.done_at.is_none());
        assert!(create(&conn, &NewTodo { title: "  ".into(), ..Default::default() }).is_err());
        assert!(create(
            &conn,
            &NewTodo { title: "y".into(), start_date: Some("bad".into()), ..Default::default() }
        )
        .is_err());
    }

    #[test]
    fn project_filter_keeps_default_behavior() {
        let (conn, bid) = setup();
        let pid = crate::domain::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        // project_id=None 与旧行为一致
        create(&conn, &NewTodo { title: "无项目".into(), ..Default::default() }).unwrap();
        create(
            &conn,
            &NewTodo {
                title: "有项目".into(),
                project_id: Some(pid.clone()),
                start_date: Some("2026-10-12".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(create(&conn, &NewTodo { title: "x".into(), project_id: Some("no-such".into()), ..Default::default() }).is_err());
        assert_eq!(list_backlog(&conn, None, None).unwrap().len(), 1);
        assert_eq!(list_backlog(&conn, None, Some(&pid)).unwrap().len(), 0);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, false, None, None).unwrap().items.len(), 1);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, false, Some(&pid), None).unwrap().items.len(), 1);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", Some(&bid), false, Some(&pid), None).unwrap().items.len(), 0);
        // 全量（含 backlog + 项目）过滤
        assert_eq!(list_range(&conn, "2000-01-01", "2100-01-01", None, true, Some(&pid), None).unwrap().items.len(), 1);
        // patch：设置 / 清空 project_id（空串 = 清除）
        let t = list_range(&conn, "2026-10-01", "2026-10-31", None, false, Some(&pid), None).unwrap().items[0].clone();
        let t2 = update(&conn, &t.id, &TodoPatch { project_id: Some(None), ..Default::default() }).unwrap();
        assert!(t2.project_id.is_none());
        let t3 = update(&conn, &t.id, &TodoPatch { project_id: Some(Some(pid.clone())), ..Default::default() }).unwrap();
        assert_eq!(t3.project_id.as_deref(), Some(pid.as_str()));
        assert!(update(&conn, &t.id, &TodoPatch { project_id: Some(Some("no-such".into())), ..Default::default() }).is_err());
    }

    #[test]
    fn update_patch_partial() {
        let (conn, bid) = setup();
        let t = create(
            &conn,
            &NewTodo { title: "a".into(), board_id: Some(bid), ..Default::default() },
        )
        .unwrap();
        let t2 = update(
            &conn,
            &t.id,
            &TodoPatch { title: Some("b".into()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t2.title, "b");
        assert!(t2.board_id.is_some()); // 未触碰字段保留
        let t3 = update(
            &conn,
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
        let t = create(&conn, &NewTodo { title: "归一".into(), ..Default::default() }).unwrap();
        for (raw, want) in [
            ("2026/1/5 14:30", "2026-01-05 14:30:00"),
            ("2026.1.6", "2026-01-06 12:00:00"),
            ("2026年1月7日 9:05:07", "2026-01-07 09:05:07"),
            ("2026-01-08T8:00", "2026-01-08 08:00:00"),
        ] {
            let t = set_done(&conn, &t.id, false, None).unwrap();
            assert!(!t.done);
            let t = set_done(&conn, &t.id, true, Some(raw)).unwrap();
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
        let t = create(
            &conn,
            &NewTodo {
                title: "改期".into(),
                start_date: Some("2026-10-01".into()),
                due_date: Some("2026-10-02".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let before = set_done(&conn, &t.id, true, Some("2026-10-03 10:00:00")).unwrap();
        let after = update(
            &conn,
            &t.id,
            &TodoPatch {
                start_date: Some(Some("2026-10-04".into())),
                due_date: Some(Some("2026-10-05".into())),
                ..Default::default()
            },
        )
        .unwrap();
        let plan = export_dates(Some(&before), Some(&after));
        let dates = &plan.dates;
        for d in ["2026-10-01", "2026-10-02", "2026-10-03", "2026-10-04", "2026-10-05"] {
            assert!(dates.iter().any(|x| x == d), "缺 {d}: {dates:?}");
        }
        assert!(dates.iter().any(|x| x == &db::today()));
        assert!(plan.skipped.is_empty(), "正常值不应产生异常: {plan:?}");
        // 删除（after=None）时仍覆盖被删行的全部旧日期 + 今天
        let deleted_plan = export_dates(Some(&after), None);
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
            &conn,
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
        let plan = export_dates(Some(&dirty_before), Some(&bad_start));
        assert_eq!(plan.dates, vec!["2026-09-30".to_string(), db::today()], "有效 start 与 today 保留: {plan:?}");
        assert!(plan.skipped.iter().any(|s| s.contains("done_at=昨天下午")), "{plan:?}");
        assert!(plan.skipped.iter().any(|s| s.contains("start_date=2026/13/40")), "{plan:?}");
        // 合法新完成时间 + 异常旧值并存：新日期与今天都保留
        let mut good_after = t.clone();
        good_after.done_at = Some("2026-10-06 09:00:00".into());
        let plan = export_dates(Some(&dirty_before), Some(&good_after));
        assert!(plan.dates.iter().any(|d| d == "2026-10-06"), "{plan:?}");
        assert!(plan.dates.iter().any(|d| d == &db::today()), "{plan:?}");
        assert!(!plan.dates.iter().any(|d| d.contains("昨天")), "{plan:?}");
    }

    /// 日历窗口（GUI 新契约）：start 优先、start 空认 due；不拉全量 backlog；项目可过滤
    #[test]
    fn calendar_window_start_first_then_due() {
        let (conn, bid) = setup();
        let pid = crate::domain::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, start: Option<&str>, due: Option<&str>, project: Option<&str>| {
            create(
                &conn,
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
        delete(&conn, &deleted.id).unwrap();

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
        let pid = crate::domain::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, project: Option<&str>| {
            create(
                &conn,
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
        set_done(&conn, &done.id, true, None).unwrap();
        mk("项目 backlog", Some(&pid));
        let deleted = mk("已删除 backlog", None);
        delete(&conn, &deleted.id).unwrap();
        // 排期项不计入
        let scheduled = mk("排期项", None);
        schedule(&conn, &scheduled.id, Some("2026-10-21")).unwrap();

        assert_eq!(backlog_count(&conn, None).unwrap(), 3);
        assert_eq!(backlog_count(&conn, None).unwrap(), list_backlog(&conn, None, None).unwrap().len() as i64);
        assert_eq!(backlog_count(&conn, Some(&pid)).unwrap(), 1);
        assert_eq!(
            backlog_count(&conn, Some(&pid)).unwrap(),
            list_backlog(&conn, None, Some(&pid)).unwrap().len() as i64
        );
        assert_eq!(backlog_count(&conn, Some("no-such")).unwrap(), 0);
    }

    /// C2 / 开放问题 #10：done_at 回填（补录历史完成）——写入点纪律：只在 set_done 白名单函数内
    #[test]
    fn done_at_backfill_into_a_layer() {
        let (conn, _) = setup();
        let t = create(
            &conn,
            &NewTodo { title: "回填任务".into(), start_date: Some("2026-10-05".into()), ..Default::default() },
        )
        .unwrap();
        // 完整时间戳回填 → done_at 原样落库，且计入该日 A 层完成数（done_at 口径）
        let t = set_done(&conn, &t.id, true, Some("2026-10-05 14:30:00")).unwrap();
        assert!(t.done && t.status == "done");
        assert_eq!(t.done_at.as_deref(), Some("2026-10-05 14:30:00"));
        assert_in_sync(&t);
        let a = crate::domain::report::aggregate(&conn, "day", "2026-10-05", false).unwrap();
        assert_eq!(a.todos_done, 1);
        assert_eq!(a.todos_total, 1);
        // 日期简写补 12:00:00（先取消再回填另一天）
        let t = set_done(&conn, &t.id, false, None).unwrap();
        assert!(t.done_at.is_none());
        let t = set_done(&conn, &t.id, true, Some("2026-10-06")).unwrap();
        assert_eq!(t.done_at.as_deref(), Some("2026-10-06 12:00:00"));
        // 回填只影响对应周期：10-05 完成数归零，10-06 = 1
        let a5 = crate::domain::report::aggregate(&conn, "day", "2026-10-05", false).unwrap();
        let a6 = crate::domain::report::aggregate(&conn, "day", "2026-10-06", false).unwrap();
        assert_eq!(a5.todos_done, 0);
        assert_eq!(a6.todos_done, 1);
        // 省略 at = 现状（now）
        let t = set_done(&conn, &t.id, false, None).unwrap();
        let t = set_done(&conn, &t.id, true, None).unwrap();
        assert!(t.done_at.is_some());
        assert_ne!(t.done_at.as_deref(), Some("2026-10-06 12:00:00"));
    }

    #[test]
    fn done_at_rejects_future_and_bad_format() {
        let (conn, _) = setup();
        let t = create(&conn, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        // 未来日期 / 未来时刻拒绝
        assert!(set_done(&conn, &t.id, true, Some("2999-01-01")).is_err());
        let later = (chrono::Local::now() + chrono::Duration::hours(2))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        assert!(set_done(&conn, &t.id, true, Some(&later)).is_err());
        // 非法 / 歧义格式拒绝（R6：无歧义写法才归一，月日顺序歧义不猜）
        assert!(set_done(&conn, &t.id, true, Some("bad")).is_err());
        assert!(set_done(&conn, &t.id, true, Some("2026-10-05 25:00:00")).is_err());
        assert!(set_done(&conn, &t.id, true, Some("10/05/2026")).is_err());
        assert!(set_done(&conn, &t.id, true, Some("2026-10-05T10:00:00Z")).is_err());
        // 拒绝后不产生任何写入
        let t2 = get(&conn, &t.id).unwrap();
        assert!(!t2.done && t2.done_at.is_none() && t2.status == "todo");
        // 过去时刻可入（时间旅行夹具）
        assert!(set_done(&conn, &t.id, true, Some("2020-01-01 08:00:00")).is_ok());
    }

    /// C1：软删除撤销——翻回 deleted 位 + updated_at；未删除行幂等空操作；不存在的 id 报错
    #[test]
    fn delete_and_restore() {
        let (conn, _) = setup();
        let t = create(&conn, &NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        delete(&conn, &t.id).unwrap();
        assert!(get(&conn, &t.id).is_err()); // 软删除后常规查询不可见
        let deleted_flag: i64 = conn
            .query_row("SELECT deleted FROM todos WHERE id=?1", [&t.id], |r| r.get(0))
            .unwrap();
        assert_eq!(deleted_flag, 1);
        let restored = restore(&conn, &t.id).unwrap();
        assert_eq!(restored.id, t.id); // restore 后 get 可见即 deleted=0
        assert!(list_backlog(&conn, None, None).unwrap().iter().any(|x| x.id == t.id));
        // 幂等：对未删除行再 restore 不报错
        assert!(restore(&conn, &t.id).is_ok());
        // 不存在的 id 报错
        assert!(restore(&conn, "no-such").is_err());
    }

    /// assign_agent：指派/清除 + 存在性与 enabled 校验；assigned_agent_id 不受 status 联动
    #[test]
    fn assign_agent_lifecycle() {
        let (conn, _) = setup();
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let disabled = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent {
                name: "Off".into(),
                kind: "cli".into(),
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let t = create(&conn, &NewTodo { title: "任务".into(), ..Default::default() }).unwrap();
        assert!(t.assigned_agent_id.is_none());
        // 指派成功 + 状态切换不影响指派列
        let t = assign_agent(&conn, &t.id, Some(&agent.id)).unwrap();
        assert_eq!(t.assigned_agent_id.as_deref(), Some(agent.id.as_str()));
        let t = set_status(&conn, &t.id, "doing").unwrap();
        assert_eq!(t.assigned_agent_id.as_deref(), Some(agent.id.as_str()));
        // 不存在的 agent / 停用 agent 拒绝，且拒绝后不产生写入
        assert!(assign_agent(&conn, &t.id, Some("no-such")).is_err());
        assert!(assign_agent(&conn, &t.id, Some(&disabled.id)).is_err());
        assert_eq!(
            get(&conn, &t.id).unwrap().assigned_agent_id.as_deref(),
            Some(agent.id.as_str())
        );
        // 清除指派
        let t = assign_agent(&conn, &t.id, None).unwrap();
        assert!(t.assigned_agent_id.is_none());
        // 不存在的待办报错
        assert!(assign_agent(&conn, "no-such", Some(&agent.id)).is_err());
    }

    /// C8 / V3.1 S5：新建待办排进待办列尾（sort_order 随创建递增），「新任务在列尾」观感不变
    #[test]
    fn create_appends_to_todo_tail() {
        let (conn, bid) = setup();
        let t1 = create(
            &conn,
            &NewTodo { title: "a".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let t2 = create(
            &conn,
            &NewTodo { title: "b".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let t3 = create(&conn, &NewTodo { title: "c".into(), ..Default::default() }).unwrap();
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
        let mk = |title: &str| {
            create(
                &conn,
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
            &conn,
            "todo",
            Some(&bid),
            &[d.id.clone(), a.id.clone(), c.id.clone(), b.id.clone()],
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
        let b2 = crate::domain::boards::create(&conn, "美术", "#e8833a").unwrap();
        let a = create(
            &conn,
            &NewTodo { title: "a".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let b = create(
            &conn,
            &NewTodo { title: "b".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        let x = create(
            &conn,
            &NewTodo { title: "x".into(), board_id: Some(b2.id.clone()), ..Default::default() },
        )
        .unwrap();
        let doing = create(
            &conn,
            &NewTodo { title: "d".into(), board_id: Some(bid.clone()), ..Default::default() },
        )
        .unwrap();
        set_status(&conn, &doing.id, "doing").unwrap();
        // 非法 status
        assert!(reorder(&conn, "bogus", Some(&bid), &[a.id.clone(), b.id.clone()]).is_err());
        // 重复 id
        assert!(reorder(&conn, "todo", Some(&bid), &[a.id.clone(), a.id.clone()]).is_err());
        // 跨列 id（doing 项混进 todo 列）
        assert!(reorder(&conn, "todo", Some(&bid), &[a.id.clone(), doing.id.clone()]).is_err());
        // 跨板块 id（x 属于 b2）
        assert!(reorder(&conn, "todo", Some(&bid), &[a.id.clone(), x.id.clone()]).is_err());
        // 不存在 id
        assert!(reorder(&conn, "todo", Some(&bid), &[a.id.clone(), "no-such".into()]).is_err());
        // 全部拒绝路径零写入：todo 列 a,b 位次仍按创建时
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![a.id.clone(), b.id.clone()]);
        // 全局列（board_id=None）接受跨板块列表，重编 0,1,2…
        reorder(&conn, "todo", None, &[x.id.clone(), a.id.clone(), b.id.clone()]).unwrap();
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
        let mk = |title: &str| {
            create(
                &conn,
                &NewTodo { title: title.into(), board_id: Some(bid.clone()), ..Default::default() },
            )
            .unwrap()
        };
        let a = mk("a");
        let b = mk("b");
        let c = mk("c");
        // 初始列序 a,b,c；a 拖进 doing（空列 → 位次 0）
        let moved = set_status(&conn, &a.id, "doing").unwrap();
        assert_eq!(moved.status, "doing");
        assert_eq!(moved.sort_order, 0);
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![b.id.clone(), c.id.clone()]);
        // b 拖进 doing → 排尾（a 之后）
        let b2 = set_status(&conn, &b.id, "doing").unwrap();
        assert!(b2.sort_order > 0);
        // a 拖回 todo → 排尾（c 之后）
        let a2 = set_status(&conn, &a.id, "todo").unwrap();
        assert_eq!(a2.status, "todo");
        assert_in_sync(&a2);
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![c.id.clone(), a.id.clone()]);
        // 幂等：c 已在 todo，重复 set_status('todo') 不挪动
        set_status(&conn, &c.id, "todo").unwrap();
        assert_eq!(col_ids(&conn, &bid, "todo"), vec![c.id.clone(), a.id.clone()]);
    }

    /// 全景「接下来」：区间边界——今天排除、今天+7 包含、+8 排除；
    /// 已完成 / 已删除 / backlog（两日期皆 NULL）排除；start 与 due 同落区间去重
    #[test]
    fn upcoming_window_boundaries_and_exclusions() {
        let (conn, bid) = setup();
        let d = |o: i64| (chrono::Local::now() + chrono::Duration::days(o)).format("%Y-%m-%d").to_string();
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            create(
                &conn,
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
        set_done(&conn, &done_one.id, true, None).unwrap();
        let deleted_one = mk("已删除", Some(d(2)), None);
        delete(&conn, &deleted_one.id).unwrap();

        let up = list_upcoming(&conn, 7).unwrap();
        let titles: Vec<&str> = up.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["明天", "起止同区间", "第七天到期"]); // 相关日期升序
        assert!(up.iter().filter(|t| t.id == both.id).count() == 1); // 去重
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
        let d = |o: i64| (chrono::Local::now() + chrono::Duration::days(o)).format("%Y-%m-%d").to_string();
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            create(
                &conn,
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
        let up = list_upcoming(&conn, 7).unwrap();
        let ids: Vec<&str> = up.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec![b.id.as_str(), c.id.as_str(), a.id.as_str()]);
    }

    /// 提醒取数扩到全部 due ≤ 当日且未完成——旧逾期在列；
    /// 未来 / 无 DDL / 已完成 / 已删除不在列；list_due_on 保持「只今天」单口径（其他调用方不受影响）。
    #[test]
    fn due_up_to_covers_overdue_with_caliber_kept() {
        let (conn, bid) = setup();
        let mk = |title: &str, due: Option<&str>| {
            create(
                &conn,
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
        set_done(&conn, &done_old.id, true, None).unwrap();
        let deleted_old = mk("已删除旧逾期", Some("2026-10-11"));
        delete(&conn, &deleted_old.id).unwrap();

        let dues = list_due_up_to(&conn, "2026-10-15").unwrap();
        let titles: Vec<&str> = dues.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["旧逾期", "今天到期"], "due_date 升序，只含未完成且 due ≤ 当日");
        // 单口径函数不受影响：list_due_on 仍只认「今天」
        let on_rows = list_due_on(&conn, "2026-10-15").unwrap();
        let on: Vec<&str> = on_rows.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(on, vec!["今天到期"]);
    }

    /// V5 S7：析出指针写入侧——create 带 session_id 回填、普通新建恒 NULL、
    /// 会话不存在友好报错；list_by_session 按析出先后反查。
    #[test]
    fn session_pointer_written_and_queryable() {
        let (conn, bid) = setup();
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;

        // 析出通道一/二共用同一张指针：create 带 session_id 即回填
        let t1 = create(
            &conn,
            &NewTodo { title: "析出一".into(), board_id: Some(bid.clone()), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t1.session_id.as_deref(), Some(sid.as_str()));
        let t2 = create(
            &conn,
            &NewTodo { title: "析出二".into(), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        // 普通待办（GUI 直接新建 / 旧行为）恒 NULL
        let plain = create(&conn, &NewTodo { title: "普通".into(), ..Default::default() }).unwrap();
        assert!(plain.session_id.is_none());

        // 反查「待办出自哪次会话」：两行按析出先后序（idx_todos_session）
        let ids: Vec<String> = list_by_session(&conn, &sid).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![t1.id.clone(), t2.id.clone()]);
        // 无析出的会话为空；软删的待办不再反查
        let agent2 = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Other".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid2 = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent2.id, ..Default::default() },
        )
        .unwrap()
        .id;
        assert!(list_by_session(&conn, &sid2).unwrap().is_empty());
        delete(&conn, &t1.id).unwrap();
        let ids: Vec<String> = list_by_session(&conn, &sid).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![t2.id.clone()]);

        // 不存在的会话：友好报错（先于外键约束）
        let e = create(
            &conn,
            &NewTodo { title: "x".into(), session_id: Some("no-such".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(!e.to_string().is_empty());
    }

    /// C7：milestone_id 存在性校验（create + update 两路径）——非法值走校验类错误
    /// （mcp-api 调用约定 9「不存在 id → -32602」），不再只靠 FK 落 -32603
    #[test]
    fn milestone_id_validated_as_validation_error() {
        let (conn, bid) = setup();
        let ms = crate::domain::milestones::create(
            &conn,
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
            &conn,
            &NewTodo { title: "有里程碑".into(), milestone_id: Some(ms.id.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t.milestone_id.as_deref(), Some(ms.id.as_str()));

        // create：不存在的里程碑 → 校验类错误
        let e = create(
            &conn,
            &NewTodo { title: "x".into(), milestone_id: Some("no-such".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");

        // update：同样走校验类错误；空串仍是「清除」哨兵（不受影响）
        let e = update(
            &conn,
            &t.id,
            &TodoPatch { milestone_id: Some(Some("no-such".into())), ..Default::default() },
        )
        .unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");
        let cleared = update(
            &conn,
            &t.id,
            &TodoPatch { milestone_id: Some(None), ..Default::default() },
        )
        .unwrap();
        assert!(cleared.milestone_id.is_none());

        // 软删的里程碑不可再挂（get 带 deleted=0）
        crate::domain::milestones::delete(&conn, &ms.id).unwrap();
        assert!(create(
            &conn,
            &NewTodo { title: "y".into(), milestone_id: Some(ms.id.clone()), ..Default::default() },
        )
        .is_err());
    }

    /// G5：session_id 组合过滤——与区间 / 无区间两分支同型组合（与 board_id/project_id 同型），
    /// 不过滤时行为不变；不存在的会话 id 命中空集（与 project_id='no-such' 同口径）
    #[test]
    fn session_filter_composes_in_list_queries() {
        let (conn, _) = setup();
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;
        let scheduled = create(
            &conn,
            &NewTodo { title: "会话内排期".into(), start_date: Some("2026-10-20".into()), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        let backlog = create(
            &conn,
            &NewTodo { title: "会话内 backlog".into(), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        create(
            &conn,
            &NewTodo { title: "普通排期".into(), start_date: Some("2026-10-20".into()), ..Default::default() },
        )
        .unwrap();

        // 区间分支 + session：排期项命中；带 backlog 时会话 backlog 一并命中（NULL 排最前）
        let r = list_range_ex(&conn, "2026-10-01", "2026-10-31", None, true, None, Some(&sid), None).unwrap();
        assert_eq!(
            r.items.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            vec![backlog.id.clone(), scheduled.id.clone()]
        );
        // 不带 backlog：只剩排期项
        let r2 = list_range_ex(&conn, "2026-10-01", "2026-10-31", None, false, None, Some(&sid), None).unwrap();
        assert_eq!(r2.items.len(), 1);
        assert_eq!(r2.items[0].id, scheduled.id);
        // 无区间分支 + session
        let all = list_all_filtered_ex(&conn, None, None, true, Some(&sid), None).unwrap();
        assert_eq!(all.items.len(), 2);
        // 不带 session 过滤 = 旧行为（3 条全见）
        assert_eq!(list_all_filtered(&conn, None, None, true, None).unwrap().items.len(), 3);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, true, None, None).unwrap().items.len(), 3);
        // 不存在的会话 → 空集（不报错）
        assert!(list_all_filtered_ex(&conn, None, None, true, Some("no-such"), None).unwrap().items.is_empty());
    }

    /// E1 跨实体检索（T2）：关键词与既有过滤 AND、trim 空串忽略、`%` / `_` / `\` 字面量转义、
    /// 上限 200 条 + `truncated` 旗标（不无声截断）
    #[test]
    fn keyword_search_ands_filters_and_truncates() {
        let (conn, bid) = setup();
        let mk = |title: &str, note: Option<&str>, start: Option<&str>| {
            create(
                &conn,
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

        // 上限 200 + truncated：205 条命中 → items 200、truncated=true
        for i in 0..205 {
            create(&conn, &NewTodo { title: format!("批量命中 {i:03}"), ..Default::default() }).unwrap();
        }
        let r = list_all_filtered(&conn, None, None, true, Some("批量命中")).unwrap();
        assert_eq!(r.items.len(), 200);
        assert!(r.truncated, "命中超过上限必须置 truncated");
        // 未带关键词不设上限（旧行为不变），truncated 恒 false
        let all = list_all_filtered(&conn, None, None, true, None).unwrap();
        assert!(all.items.len() > 200);
        assert!(!all.truncated);
    }
}
