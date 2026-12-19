//! 会话（sessions）：CRUD、归档、按 agent / 项目过滤的最近活跃列表。
//! 会话中途不换 agent（换 = 归档旧会话 + 新开会话，agent-harness.md §11.3）；
//! 无「运行中」态——「等回复」体现在末条 assistant 消息的 pending（§11.2）。

use super::model::Session;
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// 会话两态（session-model.md §5）：active 正常收发；archived 只读收口。
pub const STATUSES: &[&str] = &["active", "archived"];

/// 标题截断长度：title = 首条用户消息截断生成（char 截断，不撕裂 UTF-8）。
const TITLE_MAX_CHARS: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewSession {
    pub agent_id: String,
    pub project_id: Option<String>,
    pub todo_id: Option<String>,
    /// 首条用户消息（懒创建场景，S4 发送时建会话）：非空时截断生成 title；
    /// None/空白 = 默认标题。消息本身仍由 messages::send_message 落库。
    pub first_message: Option<String>,
}

fn row_to_session(r: &rusqlite::Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get("id")?,
        agent_id: r.get("agent_id")?,
        title: r.get("title")?,
        project_id: r.get("project_id")?,
        todo_id: r.get("todo_id")?,
        status: r.get("status")?,
        worktree_dir: r.get("worktree_dir")?,
        branch: r.get("branch")?,
        native_session_ref: r.get("native_session_ref")?,
        summary: r.get("summary")?,
        last_msg_at: r.get("last_msg_at")?,
        archived_at: r.get("archived_at")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Session> {
    Ok(conn
        .query_row(
            "SELECT * FROM sessions WHERE id=?1 AND deleted=0",
            [id],
            row_to_session,
        )
        .map_err(super::map_no_rows)?)
}

/// title：首条用户消息截断生成（session-model.md §2 title 字段）；无消息 = 默认标题。
fn title_of(input: &NewSession) -> String {
    let Some(msg) = input.first_message.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return "新会话".into();
    };
    let mut chars = msg.chars();
    let head: String = chars.by_ref().take(TITLE_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn create(conn: &Connection, input: &NewSession) -> anyhow::Result<Session> {
    super::agents::get(conn, &input.agent_id)?; // FK 之外的友好校验（含软删除可见性）
    if let Some(pid) = &input.project_id {
        super::projects::get(conn, pid)?;
    }
    if let Some(tid) = &input.todo_id {
        super::todos::get(conn, tid)?;
    }
    let id = db::new_id();
    let now = db::now_ts();
    conn.execute(
        "INSERT INTO sessions (id, agent_id, title, project_id, todo_id, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'active', ?6, ?6)",
        rusqlite::params![id, input.agent_id, title_of(input), input.project_id, input.todo_id, now],
    )?;
    get(conn, &id)
}

/// 归档：只读收口（不再接收新消息，发送校验在 messages::send_message）。
/// 同事务生成摘要（session-model §7：首部 500 字符 + 会话 ID 指针；worktree 模式
/// 附 branch:/worktree: 头部约定行——机械截取非 agent 生成，与任务通道
/// feed_summary 同口径）；B 层反哺与联动导出由调用方（hub/命令层）触发。
pub fn archive(conn: &Connection, id: &str) -> anyhow::Result<Session> {
    let s = get(conn, id)?;
    if s.status == "archived" {
        return Err(super::validation("该会话已归档"));
    }
    let agent = super::agents::get(conn, &s.agent_id)?;
    let messages = super::messages::list_by_session(conn, id)?;
    let summary = build_summary(&agent.name, &s, &messages);
    let (out, _) = archive_with_summary(conn, id, &summary)?;
    Ok(out)
}

/// 归档的 CAS 内核（V8）：只有 `status='active'` 才写摘要并转 archived。
/// 返回 `(会话, 是否本次生效)`——重复点击/并发归档只有一次 `true`，
/// 调用方据此保证 B 层摘要只追加一份。
pub fn archive_with_summary(
    conn: &Connection,
    id: &str,
    summary: &str,
) -> anyhow::Result<(Session, bool)> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE sessions SET status='archived', archived_at=?2, summary=?3, updated_at=?2
          WHERE id=?1 AND status='active' AND deleted=0",
        rusqlite::params![id, now, summary],
    )?;
    Ok((get(conn, id)?, n > 0))
}

/// 回填/更新 Pi 原生会话文件引用（相对管理目录；正文始终以原生文件为准）。
pub fn set_native_ref(conn: &Connection, id: &str, native_ref: Option<&str>) -> anyhow::Result<Session> {
    get(conn, id)?;
    conn.execute(
        "UPDATE sessions SET native_session_ref=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, native_ref, db::now_ts()],
    )?;
    get(conn, id)
}

/// 最近活动时间（会话列表稳定排序键）：Pi 轮次入队/结算时更新。
pub fn touch_activity(conn: &Connection, id: &str) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE sessions SET last_msg_at=?2, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
}

/// S6：首轮派发懒创建后回填会话 worktree（worktree_dir / branch 全库唯一写入点；
/// 重复调用幂等直写）。归档 / 软删不自动清（残留复用保幂等，同任务口径）。
pub fn set_worktree(conn: &Connection, id: &str, worktree_dir: &str, branch: &str) -> anyhow::Result<Session> {
    get(conn, id)?;
    conn.execute(
        "UPDATE sessions SET worktree_dir=?2, branch=?3, updated_at=?4 WHERE id=?1",
        rusqlite::params![id, worktree_dir, branch, db::now_ts()],
    )?;
    get(conn, id)
}

/// 会话摘要（§7）：消息正文（空正文占位/失败行剔除）拼接取首部 500 字符 + 指针行。
fn build_summary(agent_name: &str, session: &Session, messages: &[super::model::Message]) -> String {
    let body = messages
        .iter()
        .filter(|m| !m.content.is_empty())
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let head: String = body.chars().take(500).collect();
    let mut pointer = format!("会话 ID: {}", session.id);
    if let Some(b) = &session.branch {
        pointer.push_str(&format!("；分支: {b}"));
    }
    if let Some(w) = &session.worktree_dir {
        pointer.push_str(&format!("；worktree: {w}"));
    }
    format!("[{agent_name} · 会话归档]\n{head}\n—— {pointer}；全文见会话记录")
}

/// 会话列表：按 agent / 项目过滤（均可选），最近活跃在前
/// （ORDER BY last_msg_at DESC，从未发过消息的会话 NULL 天然沉底）。
pub fn list(
    conn: &Connection,
    agent_id: Option<&str>,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<Session>> {
    let mut sql = String::from("SELECT * FROM sessions WHERE deleted=0");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(a) = agent_id {
        sql.push_str(" AND agent_id = ?");
        params.push(Box::new(a.to_string()));
    }
    if let Some(p) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(p.to_string()));
    }
    sql.push_str(" ORDER BY last_msg_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_session)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        (conn, agent.id)
    }

    fn new_session(agent_id: &str) -> NewSession {
        NewSession { agent_id: agent_id.into(), ..Default::default() }
    }

    #[test]
    fn create_title_from_first_message() {
        let (conn, agent_id) = setup();
        // 无首条消息 = 默认标题；短消息原样；超长按 char 截断 + 省略号（不撕裂 UTF-8）
        let s = create(&conn, &new_session(&agent_id)).unwrap();
        assert_eq!(s.title, "新会话");
        assert_eq!(s.status, "active");
        assert!(s.last_msg_at.is_none() && s.archived_at.is_none());
        let s = create(
            &conn,
            &NewSession { first_message: Some("  帮我看看这个报错  ".into()), ..new_session(&agent_id) },
        )
        .unwrap();
        assert_eq!(s.title, "帮我看看这个报错");
        let long = "汉".repeat(60); // 60 个汉字，远超 50 字上限
        let s = create(
            &conn,
            &NewSession { first_message: Some(long.clone()), ..new_session(&agent_id) },
        )
        .unwrap();
        assert_eq!(s.title, format!("{}…", "汉".repeat(TITLE_MAX_CHARS)));
        assert!(s.title.chars().count() == TITLE_MAX_CHARS + 1);
    }

    #[test]
    fn create_validates_references() {
        let (conn, agent_id) = setup();
        let ctx = crate::db::context(&conn);
        assert!(create(&conn, &new_session("no-such")).is_err());
        assert!(
            create(&conn, &NewSession { project_id: Some("no-such".into()), ..new_session(&agent_id) })
                .is_err()
        );
        assert!(
            create(&conn, &NewSession { todo_id: Some("no-such".into()), ..new_session(&agent_id) })
                .is_err()
        );
        let project = crate::domain::projects::create(&ctx, "项目", "#c2843a", None).unwrap();
        let todo = crate::domain::todos::create(
            &ctx,
            &crate::domain::todos::NewTodo { title: "t".into(), ..Default::default() },
        )
        .unwrap();
        let s = create(
            &conn,
            &NewSession { project_id: Some(project.id.clone()), todo_id: Some(todo.id.clone()), ..new_session(&agent_id) },
        )
        .unwrap();
        assert_eq!(s.project_id.as_deref(), Some(project.id.as_str()));
        assert_eq!(s.todo_id.as_deref(), Some(todo.id.as_str()));
    }

    #[test]
    fn list_filters_and_recency_order() {
        let (conn, agent_id) = setup();
        let agent2 = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Other".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let project = crate::domain::projects::create(&crate::db::context(&conn), "项目", "#c2843a", None).unwrap();
        let s1 = create(&conn, &new_session(&agent_id)).unwrap();
        let s2 = create(&conn, &new_session(&agent_id)).unwrap();
        let s3 = create(
            &conn,
            &NewSession { project_id: Some(project.id.clone()), ..new_session(&agent_id) },
        )
        .unwrap();
        let other = create(&conn, &new_session(&agent2.id)).unwrap();

        // last_msg_at 直接夹具成不同时刻（同秒排序无法区分；此处测的是排序键本身）
        conn.execute(
            "UPDATE sessions SET last_msg_at='2026-10-11 10:00:01' WHERE id=?1",
            [&s1.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE sessions SET last_msg_at='2026-10-11 10:00:03' WHERE id=?1",
            [&s2.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE sessions SET last_msg_at='2026-10-11 10:00:02' WHERE id=?1",
            [&s3.id],
        )
        .unwrap();

        // 按 agent 过滤 + 最近活跃在前（s3 虽属项目但同属 agent_id）
        let ids: Vec<String> = list(&conn, Some(&agent_id), None).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![s2.id.clone(), s3.id.clone(), s1.id.clone()]);
        // 按项目过滤
        let ids: Vec<String> = list(&conn, None, Some(&project.id)).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![s3.id.clone()]);
        // 双过滤交叉
        assert!(list(&conn, Some(&agent2.id), Some(&project.id)).unwrap().is_empty());
        assert_eq!(list(&conn, Some(&agent2.id), None).unwrap()[0].id, other.id);
        // 无过滤 = 全量（4 个）
        assert_eq!(list(&conn, None, None).unwrap().len(), 4);
    }

    #[test]
    fn archive_flow() {
        let (conn, agent_id) = setup();
        let s = create(&conn, &new_session(&agent_id)).unwrap();
        let s = archive(&conn, &s.id).unwrap();
        assert_eq!(s.status, "archived");
        assert!(s.archived_at.is_some());
        assert_eq!(get(&conn, &s.id).unwrap().status, "archived");
        // 重复归档拒绝；不存在的会话报错
        assert!(archive(&conn, &s.id).is_err());
        assert!(archive(&conn, &format!("{}x", s.id)).is_err());
    }

    /// 归档生成摘要（§7）：首部 500 字符 + 会话 ID 指针；worktree 头部约定行。
    #[test]
    fn archive_generates_summary() {
        let (conn, agent_id) = setup();
        let s = create(&conn, &new_session(&agent_id)).unwrap();
        let sid = s.id.clone();
        crate::domain::messages::send_message(
            &conn,
            &crate::domain::messages::NewMessage { session_id: sid.clone(), content: "第一句".into() },
        )
        .unwrap();
        crate::domain::messages::send_message(
            &conn,
            &crate::domain::messages::NewMessage { session_id: sid.clone(), content: "第二句".into() },
        )
        .unwrap();
        // worktree 头部行夹具（S6 起由 set_worktree 回填；此处直写列验证摘要口径）
        conn.execute(
            "UPDATE sessions SET worktree_dir='F:\\repo-runs\\session-abc\\wt', branch='agent/abcdef12' WHERE id=?1",
            [&sid],
        )
        .unwrap();

        let s = archive(&conn, &sid).unwrap();
        let summary = s.summary.unwrap();
        assert!(summary.starts_with("[Kimi · 会话归档]\n"), "summary: {summary}");
        assert!(summary.contains("第一句\n第二句"), "空正文占位行剔除、消息按序拼接: {summary}");
        assert!(summary.contains(&format!("会话 ID: {sid}")), "summary: {summary}");
        assert!(summary.contains("；分支: agent/abcdef12"), "summary: {summary}");
        assert!(summary.contains(r"；worktree: F:\repo-runs\session-abc\wt"), "summary: {summary}");
        assert!(summary.ends_with("；全文见会话记录"));

        // 首部截断：造 600 字单条消息，新会话归档后摘要中段 ≤500 字（头行/指针行之外）
        let s2 = create(&conn, &new_session(&agent_id)).unwrap();
        crate::domain::messages::send_message(
            &conn,
            &crate::domain::messages::NewMessage { session_id: s2.id.clone(), content: "汉".repeat(600) },
        )
        .unwrap();
        let s2 = archive(&conn, &s2.id).unwrap();
        let summary2 = s2.summary.unwrap();
        let head = summary2.lines().nth(1).unwrap();
        assert_eq!(head.chars().count(), 500, "首部 500 字符截断");
    }
}
