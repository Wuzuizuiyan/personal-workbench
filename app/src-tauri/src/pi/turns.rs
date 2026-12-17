//! Pi 轮次索引（`pi_turns`）：身份/队列/终态只在这里，正文在原生会话文件。
//!
//! 严格 FIFO：全局 `seq` 单调递增，调度器只取最小 seq 的 queued 轮次；未发送正文只存在
//! `<agent>/queue/<turn_id>.txt`，发送成功前不会进入任何一轮原生上下文。
//! 取消/重启/归档后，迟到事件以 CAS（`WHERE status IN (...)`）拒绝。

use crate::db;
use crate::domain::model::PiTurnInfo;
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

pub const QUEUED: &str = "queued";
pub const RUNNING: &str = "running";
pub const AWAITING_APPROVAL: &str = "awaiting_approval";
pub const COMPLETED: &str = "completed";
pub const ABORTED: &str = "aborted";
pub const ERROR: &str = "error";
pub const INTERRUPTED: &str = "interrupted";

#[derive(Debug, Clone)]
pub struct PiTurn {
    pub id: String,
    pub session_id: String,
    pub seq: i64,
    pub kind: String,
    pub task_id: Option<String>,
    pub status: String,
    pub input_ref: Option<String>,
    pub input_sha256: Option<String>,
    pub prompt_chars: i64,
    pub pending_call_id: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

pub(crate) fn row_to_turn(r: &rusqlite::Row) -> rusqlite::Result<PiTurn> {
    Ok(PiTurn {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        seq: r.get("seq")?,
        kind: r.get("kind")?,
        task_id: r.get("task_id")?,
        status: r.get("status")?,
        input_ref: r.get("input_ref")?,
        input_sha256: r.get("input_sha256")?,
        prompt_chars: r.get("prompt_chars")?,
        pending_call_id: r.get("pending_call_id")?,
        error: r.get("error")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<PiTurn> {
    Ok(conn
        .query_row(
            "SELECT * FROM pi_turns WHERE id=?1 AND deleted=0",
            [id],
            row_to_turn,
        )
        .map_err(crate::domain::map_no_rows)?)
}

pub fn list_by_session(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<PiTurn>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM pi_turns WHERE session_id=?1 AND deleted=0 ORDER BY seq, id",
    )?;
    let rows = stmt.query_map([session_id], row_to_turn)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 最近轮次（含终态）——会话列表 turn_status 用。
pub fn latest_for_session(conn: &Connection, session_id: &str) -> anyhow::Result<Option<PiTurn>> {
    Ok(conn
        .query_row(
            "SELECT * FROM pi_turns WHERE session_id=?1 AND deleted=0
             ORDER BY seq DESC LIMIT 1",
            [session_id],
            row_to_turn,
        )
        .optional()?)
}

pub fn infos(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<PiTurnInfo>> {
    Ok(list_by_session(conn, session_id)?
        .into_iter()
        .map(|t| PiTurnInfo {
            id: t.id,
            status: t.status,
            error: t.error,
        })
        .collect())
}

pub fn sha256_hex(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

/// 入队新轮次：写队列文件 + 插入索引同事务；返回 (turn, 是否新建)。
/// 会话必须存在且 active；旧 agent 会话拒绝（只读历史）。
pub fn enqueue(
    conn: &Connection,
    session_id: &str,
    text: &str,
    kind: &str,
    task_id: Option<&str>,
) -> anyhow::Result<PiTurn> {
    if text.trim().is_empty() {
        return Err(crate::domain::validation("消息不能为空"));
    }
    if text.chars().count() > 262_144 {
        return Err(crate::domain::validation("消息超过 256 KiB 上限"));
    }
    let session = crate::domain::sessions::get(conn, session_id)?;
    if session.status != "active" {
        return Err(crate::domain::validation("会话已归档，不能发送新消息"));
    }
    let agent = crate::domain::agents::get(conn, &session.agent_id)?;
    if agent.kind != "pi" {
        return Err(crate::domain::validation("旧 agent 会话只读，不能继续发送"));
    }
    if !agent.enabled {
        return Err(crate::domain::validation("agent 已停用，不能发送新轮次"));
    }
    let paths = crate::pi::paths::agent_paths(&agent.id)?;
    let id = db::new_id();
    crate::pi::paths::validate_turn_id(&id)?;
    let input_ref = paths.write_queue_input(&id, text)?;
    let hash = sha256_hex(text);
    let now = db::now_ts();
    let inserted = crate::domain::with_immediate_tx(conn, |tx| {
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM pi_turns",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO pi_turns
               (id, session_id, seq, kind, task_id, status, input_ref, input_sha256,
                prompt_chars, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7, ?8, ?9, ?9)",
            rusqlite::params![
                id,
                session_id,
                seq,
                kind,
                task_id,
                input_ref,
                hash,
                text.chars().count() as i64,
                now
            ],
        )?;
        Ok(())
    });
    if let Err(e) = inserted {
        let _ = std::fs::remove_file(paths.queue_file(&id));
        return Err(e);
    }
    crate::domain::sessions::touch_activity(conn, session_id)?;
    get(conn, &id)
}

/// 由 host 读取队列输入；文件缺失/哈希不符 → 显式错误（不猜、不发送空 prompt）。
pub fn read_input(conn: &Connection, turn: &PiTurn) -> anyhow::Result<String> {
    let session = crate::domain::sessions::get(conn, &turn.session_id)?;
    let paths = crate::pi::paths::agent_paths(&session.agent_id)?;
    let rel = turn
        .input_ref
        .as_deref()
        .ok_or_else(|| crate::domain::validation(format!("轮次 {} 缺少队列输入引用", turn.id)))?;
    let text = paths.read_queue_input(rel)?;
    if let Some(expected) = &turn.input_sha256 {
        if &sha256_hex(&text) != expected {
            return Err(crate::domain::validation(format!(
                "轮次 {} 队列输入哈希不符（文件被改写），拒绝发送",
                turn.id
            )));
        }
    }
    Ok(text)
}

/// 下一待发送轮次：active Pi 会话、启用 agent、queued；严格按 seq。
pub fn next_queued(conn: &Connection) -> anyhow::Result<Option<PiTurn>> {
    Ok(conn
        .query_row(
            "SELECT t.* FROM pi_turns t
               JOIN sessions s ON s.id=t.session_id AND s.deleted=0 AND s.status='active'
               JOIN agent_roster a ON a.id=s.agent_id AND a.deleted=0 AND a.kind='pi' AND a.enabled=1
              WHERE t.deleted=0 AND t.status='queued'
                AND NOT EXISTS (
                  SELECT 1 FROM pi_turns x
                   WHERE x.session_id=t.session_id AND x.deleted=0
                     AND x.status IN ('running','awaiting_approval')
                )
              ORDER BY t.seq, t.id LIMIT 1",
            [],
            row_to_turn,
        )
        .optional()?)
}

/// CAS 认领：queued → running（并发双调度器只有一个成功）。
pub fn claim(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status='running', started_at=?2, error=NULL, updated_at=?2
          WHERE id=?1 AND status='queued'",
        rusqlite::params![id, now],
    )?;
    Ok(n > 0)
}

/// 等待审批：running → awaiting_approval（记录 pending call）。
pub fn mark_awaiting(conn: &Connection, id: &str, call_id: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status='awaiting_approval', pending_call_id=?2, updated_at=?3
          WHERE id=?1 AND status IN ('running','awaiting_approval')",
        rusqlite::params![id, call_id, now],
    )?;
    Ok(n > 0)
}

/// 审批已决议后重新取得执行许可：awaiting_approval → running。
pub fn resume(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status='running', updated_at=?2
          WHERE id=?1 AND status='awaiting_approval'",
        rusqlite::params![id, now],
    )?;
    Ok(n > 0)
}

/// 终态 CAS：只允许 running → 终态（取消/归档的迟到事件不能覆盖已结算轮次）。
pub fn finish(conn: &Connection, id: &str, status: &str, error: Option<&str>) -> anyhow::Result<bool> {
    if !matches!(status, COMPLETED | ABORTED | ERROR | INTERRUPTED) {
        return Err(crate::domain::validation(format!("非法轮次终态: {status}")));
    }
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status=?2, error=?3, finished_at=?4, pending_call_id=NULL, updated_at=?4
          WHERE id=?1 AND status IN ('running','awaiting_approval')",
        rusqlite::params![id, status, error, now],
    )?;
    Ok(n > 0)
}

/// 取消排队轮次（本会话全部 queued）：archive/停止时用；返回取消数。
pub fn cancel_queued_for_session(conn: &Connection, session_id: &str, reason: &str) -> anyhow::Result<usize> {
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status='aborted', error=?2, finished_at=?3, updated_at=?3
          WHERE session_id=?1 AND status='queued' AND deleted=0",
        rusqlite::params![session_id, reason, now],
    )?;
    Ok(n)
}

/// 重启收敛：尚未开始的 queued 轮次（chat/task）不自动续跑，转 interrupted 保留原输入。
pub fn interrupt_queued(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let now = db::now_ts();
    let mut stmt = conn.prepare(
        "SELECT id FROM pi_turns WHERE deleted=0 AND status='queued' ORDER BY seq, id",
    )?;
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    drop(stmt);
    for id in &ids {
        conn.execute(
            "UPDATE pi_turns SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
              WHERE id=?1 AND status='queued'",
            rusqlite::params![id, reason, now],
        )?;
    }
    Ok(ids)
}
/// 显式取消某轮：queued 立即 aborted；running/awaiting 标 aborted（调用方负责先 abort 进程）。
pub fn cancel(conn: &Connection, session_id: &str, turn_id: &str, reason: &str) -> anyhow::Result<bool> {
    let t = get(conn, turn_id)?;
    if t.session_id != session_id {
        return Err(crate::domain::validation("轮次不属于该会话"));
    }
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE pi_turns SET status='aborted', error=?3, finished_at=?4, pending_call_id=NULL, updated_at=?4
          WHERE id=?1 AND session_id=?2 AND status IN ('queued','running','awaiting_approval')",
        rusqlite::params![turn_id, session_id, reason, now],
    )?;
    Ok(n > 0)
}

/// 启动时把所有 running/awaiting_approval 轮次标 interrupted：不自动继续曾运行内容。
/// 待审批请求本身保留（由 approvals 模块处理），这里只收敛轮次状态。
pub fn interrupt_running(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM pi_turns WHERE deleted=0 AND status IN ('running','awaiting_approval')",
    )?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    for id in &ids {
        // 用 CAS 再收敛一次：启动期间可能有并发终态，不能覆盖
        let n = conn.execute(
            "UPDATE pi_turns SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
              WHERE id=?1 AND status IN ('running','awaiting_approval')",
            rusqlite::params![id, reason, db::now_ts()],
        )?;
        if n == 0 {
            // 已被外部结算：保留原终态
            continue;
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String, String) {
        let conn = crate::db::test_conn();
        let agent = crate::domain::agents::create(
            &conn,
            &crate::domain::agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession {
                agent_id: agent.id.clone(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        (conn, agent.id.clone(), sid)
    }

    #[test]
    fn fifo_seq_and_input_file() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, _, sid) = setup();
        let t1 = enqueue(&conn, &sid, "第一", "chat", None).unwrap();
        let t2 = enqueue(&conn, &sid, "第二", "chat", None).unwrap();
        assert!(t2.seq > t1.seq);
        assert_eq!(read_input(&conn, &t1).unwrap(), "第一");
        assert_eq!(next_queued(&conn).unwrap().unwrap().id, t1.id);
        assert!(claim(&conn, &t1.id).unwrap());
        assert!(!claim(&conn, &t1.id).unwrap(), "CAS 不可二次认领");
        // 同会话已有运行中轮次：后一问必须等待前轮 settled，不能进入同 Node。
        assert!(next_queued(&conn).unwrap().is_none());
        finish(&conn, &t1.id, COMPLETED, None).unwrap();
        assert_eq!(next_queued(&conn).unwrap().unwrap().id, t2.id);
        // 哈希不符拒绝发送
        let paths = crate::pi::paths::agent_paths(
            &crate::domain::sessions::get(&conn, &sid).unwrap().agent_id,
        )
        .unwrap();
        std::fs::write(paths.queue_file(&t1.id), "被改写").unwrap();
        assert!(read_input(&conn, &t1).unwrap_err().to_string().contains("哈希不符"));
    }

    #[test]
    fn finish_cas_and_interrupt() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, _, sid) = setup();
        let t = enqueue(&conn, &sid, "x", "chat", None).unwrap();
        assert!(claim(&conn, &t.id).unwrap());
        assert!(finish(&conn, &t.id, COMPLETED, None).unwrap());
        assert!(!finish(&conn, &t.id, ABORTED, Some("迟到")).unwrap(), "终态不可覆盖");
        let t2 = enqueue(&conn, &sid, "y", "chat", None).unwrap();
        assert!(claim(&conn, &t2.id).unwrap());
        let ids = interrupt_running(&conn, "process restart").unwrap();
        assert!(ids.contains(&t2.id));
        assert_eq!(get(&conn, &t2.id).unwrap().status, INTERRUPTED);
        assert_eq!(get(&conn, &t.id).unwrap().status, COMPLETED);
    }

    #[test]
    fn cancel_queued_only_for_session() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, agent_id, sid) = setup();
        let sid2 = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession {
                agent_id,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let a = enqueue(&conn, &sid, "a", "chat", None).unwrap();
        let b = enqueue(&conn, &sid2, "b", "chat", None).unwrap();
        assert_eq!(cancel_queued_for_session(&conn, &sid, "archive").unwrap(), 1);
        assert_eq!(get(&conn, &a.id).unwrap().status, ABORTED);
        assert_eq!(get(&conn, &b.id).unwrap().status, QUEUED);
    }
}
