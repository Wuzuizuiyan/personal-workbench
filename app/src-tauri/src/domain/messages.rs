//! 消息（messages）：发送（user 行 + assistant 占位轮次同事务）、会话历史查询、
//! 轮次收敛函数（agent-harness §11.2 四态：pending|running|done|failed）。
//! **messages.status 唯一写入点纪律**（对齐 agent_tasks）：轮次推进只允许经本模块的
//! claim_turn / finish_turn / requeue_turn / fail_turn，任何地方不得第三处直写。

use super::model::Message;
use crate::db;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const ROLES: &[&str] = &["user", "assistant", "system"];

/// 轮次四态（session-model.md §5）：刻意不用任务五态——无 queued（认领即时）、
/// 超时不单列终态（统一 failed + error 摘要），防两套状态机纠缠。
pub const TURN_STATUSES: &[&str] = &["pending", "running", "done", "failed"];

/// 正文上限：messages.content 与 agent_tasks.result_text 同一 64KB 尾部截断纪律
/// （开放问题 #4 裁决口径）；截断在 hub 写入点（send_message / finish_turn）统一执行。
const MAX_CONTENT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewMessage {
    pub session_id: String,
    pub content: String,
}

/// 一次发送落库的两行：用户消息 + assistant 占位轮次（前端直接渲染 pending = 等待回复）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentTurn {
    pub user: Message,
    pub turn: Message,
}

/// 尾部截断：超过 64KB 只保留尾部，并附截断标记（含原始字节数；与 cli.rs 同口径）。
/// 切点回退到 UTF-8 字符边界（评审 低#8）：源是 &str 必为合法 UTF-8，
/// 边界回退后切片无需 lossy，不再产生头部 U+FFFD。
fn truncate_content(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() <= MAX_CONTENT_BYTES {
        return s.to_string();
    }
    let mut start = bytes.len() - MAX_CONTENT_BYTES;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!(
        "... [截断：原始 {} 字节，仅保留尾部 64KB] ...\n{}",
        bytes.len(),
        &s[start..]
    )
}

fn row_to_message(r: &rusqlite::Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        role: r.get("role")?,
        content: r.get("content")?,
        status: r.get("status")?,
        attempt: r.get("attempt")?,
        error: r.get("error")?,
        token_count: r.get("token_count")?,
        queued_at: r.get("queued_at")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Message> {
    Ok(conn
        .query_row(
            "SELECT * FROM messages WHERE id=?1 AND deleted=0",
            [id],
            row_to_message,
        )
        .map_err(super::map_no_rows)?)
}

/// 发消息：同事务 INSERT user 行 + assistant 占位行（status='pending'），并同事务
/// 更新 sessions.last_msg_at（§3：消息流按 created_at 天然有序，不另建轮次表）。
/// 会话须存在且 active（archived = 只读收口，§11.2）。
pub fn send_message(conn: &Connection, input: &NewMessage) -> anyhow::Result<SentTurn> {
    let content = input.content.trim();
    if content.is_empty() {
        return Err(super::validation("消息内容不能为空"));
    }
    let session = super::sessions::get(conn, &input.session_id)?;
    if session.status != "active" {
        return Err(super::validation("会话已归档，为只读状态，不能发送新消息"));
    }
    let content = truncate_content(content);
    let tx = conn.unchecked_transaction()?;
    let now = db::now_ts();
    let user_id = db::new_id();
    tx.execute(
        "INSERT INTO messages (id, session_id, role, content, created_at, updated_at)
         VALUES (?1, ?2, 'user', ?3, ?4, ?4)",
        rusqlite::params![user_id, input.session_id, content, now],
    )?;
    let turn_id = db::new_id();
    tx.execute(
        "INSERT INTO messages (id, session_id, role, content, status, queued_at, created_at, updated_at)
         VALUES (?1, ?2, 'assistant', '', 'pending', ?3, ?3, ?3)",
        rusqlite::params![turn_id, input.session_id, now],
    )?;
    tx.execute(
        "UPDATE sessions SET last_msg_at=?2, updated_at=?2 WHERE id=?1",
        rusqlite::params![input.session_id, now],
    )?;
    tx.commit()?;
    Ok(SentTurn { user: get(conn, &user_id)?, turn: get(conn, &turn_id)? })
}

/// 会话历史：created_at 优先，秒级同值按 rowid 兜底（同一事务插入的 user/assistant
/// 对物理序 = 消息流序；§4 idx_messages_session 同序）。
pub fn list_by_session(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<Message>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM messages WHERE session_id=?1 AND deleted=0 ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([session_id], row_to_message)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// CAS 认领轮次：pending→running，attempt+1、started_at 置位——running 唯一入口
/// （对齐 agent_tasks::claim_next 纪律）。并发双抢下后到者影响 0 行 → Ok(None)。
pub fn claim_turn(conn: &Connection, id: &str) -> anyhow::Result<Option<Message>> {
    let m = get(conn, id)?;
    if m.role != "assistant" {
        return Err(super::validation("只有 assistant 消息是轮次，可认领"));
    }
    let n = conn.execute(
        "UPDATE messages SET status='running', started_at=?2, attempt=attempt+1, updated_at=?2
         WHERE id=?1 AND status='pending'",
        rusqlite::params![id, db::now_ts()],
    )?;
    if n == 0 {
        return Ok(None); // 被别的 worker 抢走或已收敛
    }
    Ok(Some(get(conn, id)?))
}

/// 轮次成功收敛：running→done，回复正文入库（64KB 截断在写入点统一执行）。
/// 返回 true = 写入生效；false = 库态已非 running（外部终态收敛，不得覆盖，H4 纪律）。
pub fn finish_turn(conn: &Connection, id: &str, content: &str) -> anyhow::Result<bool> {
    let content = truncate_content(content);
    let n = conn.execute(
        "UPDATE messages SET status='done', content=?2, finished_at=?3, updated_at=?3
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, content, db::now_ts()],
    )?;
    Ok(n > 0)
}

/// 轮次失败收敛：running→failed + error 摘要（超时 / 不可重试 / 重试耗尽，
/// §11.2 统一 failed——轮次不引入 timeout 终态）。终态不被覆盖（CAS running 条件）。
pub fn fail_turn(conn: &Connection, id: &str, error: &str) -> anyhow::Result<bool> {
    let n = conn.execute(
        "UPDATE messages SET status='failed', error=?2, finished_at=?3, updated_at=?3
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, error, db::now_ts()],
    )?;
    Ok(n > 0)
}

/// 重试回队（仅 retryable，调度循环判定）：running→pending，queued_at 重置、
/// 清 error/finished_at；started_at/attempt 保留作尝试历史（对齐 agent_tasks::requeue）。
pub fn requeue_turn(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    let n = conn.execute(
        "UPDATE messages SET status='pending', queued_at=?2, finished_at=NULL, error=NULL,
            updated_at=?2
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(n > 0)
}

/// 调度循环 FIFO 认领用：最老的 pending 轮次（assistant 行）。JOIN sessions 取
/// active 会话（archived 只读收口不派发，软删同理）；queued_at 优先，
/// created_at/rowid 兜底同秒序（与 list_by_session 同口径）。
pub fn next_pending(conn: &Connection) -> anyhow::Result<Option<Message>> {
    Ok(conn
        .query_row(
            "SELECT m.* FROM messages m JOIN sessions s ON s.id = m.session_id
             WHERE m.deleted=0 AND m.role='assistant' AND m.status='pending'
               AND s.deleted=0 AND s.status='active'
             ORDER BY m.queued_at, m.created_at, m.rowid LIMIT 1",
            [],
            row_to_message,
        )
        .optional()?)
}

/// 只读当前 status（调度循环跨进程收敛检查用，同 agent_tasks::status 口径）。
pub fn status(conn: &Connection, id: &str) -> anyhow::Result<String> {
    Ok(conn.query_row(
        "SELECT status FROM messages WHERE id=?1 AND deleted=0",
        [id],
        |r| r.get(0),
    )?)
}

/// 启动孤儿回收（开放问题 #9 口径，同 agent_tasks::fail_orphans）：GUI 重启后
/// 残留的 running 轮次一律 fail_turn（error=reason）；chat 子进程随进程重启
/// 即成孤儿，残留 OS 子进程口径同任务（记日志提示，不定位回收）。
pub fn fail_orphan_turns(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM messages WHERE deleted=0 AND status='running' ORDER BY created_at, rowid",
    )?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &ids {
        fail_turn(conn, id, reason)?;
    }
    Ok(ids)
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
        let session = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap();
        (conn, session.id)
    }

    fn send(conn: &Connection, session_id: &str, content: &str) -> SentTurn {
        send_message(conn, &NewMessage { session_id: session_id.into(), content: content.into() }).unwrap()
    }

    #[test]
    fn send_message_inserts_pair_and_updates_last_msg_at() {
        let (conn, sid) = setup();
        let s = send(&conn, &sid, "  第一条消息  ");
        // user 行：内容去空白、status 恒 NULL
        assert_eq!(s.user.role, "user");
        assert_eq!(s.user.content, "第一条消息");
        assert!(s.user.status.is_none() && s.user.attempt == 0);
        // assistant 占位行：空正文 + pending + queued_at
        assert_eq!(s.turn.role, "assistant");
        assert_eq!(s.turn.content, "");
        assert_eq!(s.turn.status.as_deref(), Some("pending"));
        assert_eq!(s.turn.attempt, 0);
        assert!(s.turn.queued_at.is_some());
        assert!(s.turn.started_at.is_none() && s.turn.finished_at.is_none());
        // 同事务更新 sessions.last_msg_at
        let session = crate::domain::sessions::get(&conn, &sid).unwrap();
        assert_eq!(session.last_msg_at.as_deref(), Some(s.user.created_at.as_str()));
        // 再发一条 → 消息流序 user→assistant→user→assistant（同秒由 rowid 兜底）
        let s2 = send(&conn, &sid, "第二条");
        let history = list_by_session(&conn, &sid).unwrap();
        let ids: Vec<String> = history.into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![s.user.id, s.turn.id, s2.user.id, s2.turn.id]);
        let roles: Vec<String> = list_by_session(&conn, &sid).unwrap().into_iter().map(|m| m.role).collect();
        assert_eq!(roles, vec!["user", "assistant", "user", "assistant"]);
    }

    #[test]
    fn send_message_validations() {
        let (conn, sid) = setup();
        assert!(send_message(&conn, &NewMessage { session_id: sid.clone(), content: "   ".into() }).is_err());
        assert!(send_message(&conn, &NewMessage { session_id: "no-such".into(), content: "x".into() }).is_err());
        // archived 会话只读收口
        crate::domain::sessions::archive(&conn, &sid).unwrap();
        assert!(send_message(&conn, &NewMessage { session_id: sid, content: "x".into() }).is_err());
    }

    #[test]
    fn claim_turn_cas_no_double_claim() {
        let (conn, sid) = setup();
        let s = send(&conn, &sid, "hi");
        // user 行不是轮次，拒绝认领；不存在的 id 报错
        assert!(claim_turn(&conn, &s.user.id).is_err());
        assert!(claim_turn(&conn, &format!("{}x", s.turn.id)).is_err());
        // 首次认领成功：running + attempt 1 + started_at
        let claimed = claim_turn(&conn, &s.turn.id).unwrap().unwrap();
        assert_eq!(claimed.status.as_deref(), Some("running"));
        assert_eq!(claimed.attempt, 1);
        assert!(claimed.started_at.is_some());
        assert!(claimed.queued_at.is_some()); // 入队时间保留
        // 第二次认领 CAS 失败（防双抢）；不存在的 running 无轮次可抢
        assert!(claim_turn(&conn, &s.turn.id).unwrap().is_none());
    }

    #[test]
    fn turn_convergence_terminal_protection() {
        let (conn, sid) = setup();
        // done：正文入库、finished_at 置位
        let s = send(&conn, &sid, "q1");
        assert!(claim_turn(&conn, &s.turn.id).unwrap().is_some());
        assert!(finish_turn(&conn, &s.turn.id, "回复正文").unwrap());
        let m = get(&conn, &s.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("done"));
        assert_eq!(m.content, "回复正文");
        assert!(m.finished_at.is_some() && m.error.is_none());
        // 终态不被覆盖：done 之后 fail / requeue 均 CAS 失败，内容不动
        assert!(!fail_turn(&conn, &s.turn.id, "迟到失败").unwrap());
        assert!(!requeue_turn(&conn, &s.turn.id).unwrap());
        let m = get(&conn, &s.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("done"));
        assert_eq!(m.content, "回复正文");
        // failed：error 摘要落库；之后再 finish 不生效
        let s2 = send(&conn, &sid, "q2");
        assert!(claim_turn(&conn, &s2.turn.id).unwrap().is_some());
        assert!(fail_turn(&conn, &s2.turn.id, "exit 3").unwrap());
        let m2 = get(&conn, &s2.turn.id).unwrap();
        assert_eq!(m2.status.as_deref(), Some("failed"));
        assert_eq!(m2.error.as_deref(), Some("exit 3"));
        assert!(!finish_turn(&conn, &s2.turn.id, "迟到回复").unwrap());
        assert!(!requeue_turn(&conn, &s2.turn.id).unwrap()); // 终态 failed 不回队（防重试复活）
        // requeue 回队后可再认领，attempt 累加；started_at 尝试历史保留至下一次认领
        let s4 = send(&conn, &sid, "q4");
        let first = claim_turn(&conn, &s4.turn.id).unwrap().unwrap();
        assert!(requeue_turn(&conn, &s4.turn.id).unwrap());
        let m4 = get(&conn, &s4.turn.id).unwrap();
        assert_eq!(m4.status.as_deref(), Some("pending"));
        assert!(m4.error.is_none() && m4.finished_at.is_none());
        assert_eq!(m4.started_at.as_deref(), first.started_at.as_deref()); // 历史 started_at 不动
        let again = claim_turn(&conn, &s4.turn.id).unwrap().unwrap();
        assert_eq!(again.attempt, 2);
        assert!(again.started_at.is_some());
        // 未认领的 pending 轮次：finish/fail/requeue 均不生效（CAS 条件是 running）
        let s5 = send(&conn, &sid, "q5");
        assert!(!finish_turn(&conn, &s5.turn.id, "x").unwrap());
        assert!(!fail_turn(&conn, &s5.turn.id, "x").unwrap());
        assert!(!requeue_turn(&conn, &s5.turn.id).unwrap());
        assert_eq!(get(&conn, &s5.turn.id).unwrap().status.as_deref(), Some("pending"));
    }

    #[test]
    fn content_truncation_64kb_at_write_points() {
        let (conn, sid) = setup();
        // 用户消息超 64KB：尾部截断 + 标记（含原始字节数）
        let big = "x".repeat(MAX_CONTENT_BYTES + 100);
        let s = send(&conn, &sid, &big);
        let expected_prefix = format!(
            "... [截断：原始 {} 字节，仅保留尾部 64KB] ...\n",
            big.len()
        );
        assert!(s.user.content.starts_with(&expected_prefix));
        assert_eq!(s.user.content.len(), expected_prefix.len() + MAX_CONTENT_BYTES);
        // 回复正文同纪律：finish_turn 写入点统一截断
        assert!(claim_turn(&conn, &s.turn.id).unwrap().is_some());
        let reply = format!("{}END", "y".repeat(MAX_CONTENT_BYTES + 50));
        assert!(finish_turn(&conn, &s.turn.id, &reply).unwrap());
        let m = get(&conn, &s.turn.id).unwrap();
        assert!(m.content.starts_with("... [截断：原始 "));
        assert!(m.content.ends_with("END")); // 尾部保留（截断不丢末尾）
        // 64KB 以内不截断
        let small = send(&conn, &sid, "短回复");
        assert_eq!(small.user.content, "短回复");
    }

    /// 低#8：切点恰好劈开三字节字符时回退到字符边界——结果不得出现 U+FFFD。
    /// 构造：x*(MAX-1) + 中(3B) + y*(MAX-2) → 总 2*MAX 字节，切点 = MAX =
    /// 「中」的第二字节（续字节），回退后尾部 = 纯 y 段。
    #[test]
    fn truncation_backs_off_to_char_boundary() {
        let s = format!(
            "{}{}{}",
            "x".repeat(MAX_CONTENT_BYTES - 1),
            "中",
            "y".repeat(MAX_CONTENT_BYTES - 2)
        );
        let out = truncate_content(&s);
        assert!(out.contains("截断"), "应触发截断: 总长 {} 字节", s.len());
        assert!(!out.contains('\u{FFFD}'), "边界回退后不得出现替换字符");
        assert!(out.contains(&format!("原始 {} 字节", s.len())));
        let tail = out.rsplit('\n').next().unwrap();
        assert_eq!(tail.len(), MAX_CONTENT_BYTES - 2, "尾部应为纯 y 段（中字整体让位）");
        assert!(tail.chars().all(|c| c == 'y'));
        // ASCII 全长用例不受影响：截断后净负载恒为 64KB
        let ascii = "x".repeat(MAX_CONTENT_BYTES + 100);
        let out = truncate_content(&ascii);
        let tail = out.rsplit('\n').next().unwrap();
        assert_eq!(tail.len(), MAX_CONTENT_BYTES);
    }

    #[test]
    fn fk_constraint_enforced() {
        let conn = crate::db::test_conn();
        // messages.session_id → sessions(id)：直插不存在会话违反外键
        let e = conn
            .execute(
                "INSERT INTO messages (id, session_id, role, content, created_at, updated_at)
                 VALUES ('m-1', 'no-such', 'user', 'x', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
                [],
            )
            .unwrap_err();
        assert!(e.to_string().contains("FOREIGN KEY"), "应触发外键约束：{e}");
        // sessions.agent_id → agent_roster(id) 同理
        let e = conn
            .execute(
                "INSERT INTO sessions (id, agent_id, title, created_at, updated_at)
                 VALUES ('s-1', 'no-such', 't', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
                [],
            )
            .unwrap_err();
        assert!(e.to_string().contains("FOREIGN KEY"), "应触发外键约束：{e}");
        // 发送入口经 sessions::get 收敛：不存在（或软删）会话到不了 INSERT
        assert!(send_message(&conn, &NewMessage { session_id: "s-1".into(), content: "x".into() }).is_err());
    }
}
