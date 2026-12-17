//! 工具执行幂等台账（`tool_executions`）：稳定 call id + 参数指纹 + 结果/CAS。
//!
//! - 键 = `(session_id, turn_id, call_id)`；同键不同参数指纹 → 拒绝执行（不覆盖原记录）；
//! - 业务写入与台账在同一事务提交（调用方用 `domain::with_immediate_tx`）；
//! - 磁盘/进程结果不明 → `uncertain`，必须核对，绝不自动重放副作用。

use crate::db;
use rusqlite::{Connection, OptionalExtension};

pub const RUNNING: &str = "running";
pub const AWAITING_APPROVAL: &str = "awaiting_approval";
pub const SUCCEEDED: &str = "succeeded";
pub const FAILED: &str = "failed";
pub const UNCERTAIN: &str = "uncertain";
pub const CANCELLED: &str = "cancelled";

#[derive(Debug, Clone)]
pub struct Execution {
    pub id: String,
    pub session_id: String,
    pub turn_id: String,
    pub call_id: String,
    pub tool_name: String,
    pub args_json: String,
    pub args_sha256: String,
    pub status: String,
    pub approval_id: Option<String>,
    pub result_json: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

fn row_to_exec(r: &rusqlite::Row) -> rusqlite::Result<Execution> {
    Ok(Execution {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        turn_id: r.get("turn_id")?,
        call_id: r.get("call_id")?,
        tool_name: r.get("tool_name")?,
        args_json: r.get("args_json")?,
        args_sha256: r.get("args_sha256")?,
        status: r.get("status")?,
        approval_id: r.get("approval_id")?,
        result_json: r.get("result_json")?,
        error: r.get("error")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        completed_at: r.get("completed_at")?,
    })
}

pub fn get_by_call(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    call_id: &str,
) -> anyhow::Result<Option<Execution>> {
    Ok(conn
        .query_row(
            "SELECT * FROM tool_executions
              WHERE session_id=?1 AND turn_id=?2 AND call_id=?3",
            rusqlite::params![session_id, turn_id, call_id],
            row_to_exec,
        )
        .optional()?)
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Execution> {
    Ok(conn
        .query_row("SELECT * FROM tool_executions WHERE id=?1", [id], row_to_exec)
        .map_err(crate::domain::map_no_rows)?)
}

pub fn list_by_turn(conn: &Connection, turn_id: &str) -> anyhow::Result<Vec<Execution>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM tool_executions WHERE turn_id=?1 ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([turn_id], row_to_exec)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 登记执行（running 或 awaiting_approval）。若同键已存在：参数指纹相同返回既有记录；
/// 不同则显式拒绝（同 callId 不同参数）。返回 `(execution, created)`。
pub struct NewExecution<'a> {
    pub session_id: &'a str,
    pub turn_id: &'a str,
    pub call_id: &'a str,
    pub tool_name: &'a str,
    pub args_json: String,
    pub args_sha256: String,
    pub status: &'a str,
    pub approval_id: Option<&'a str>,
}

pub fn begin(conn: &Connection, input: NewExecution<'_>) -> anyhow::Result<(Execution, bool)> {
    if !matches!(input.status, RUNNING | AWAITING_APPROVAL) {
        return Err(crate::domain::validation("工具执行初始状态非法"));
    }
    if let Some(existing) =
        get_by_call(conn, input.session_id, input.turn_id, input.call_id)?
    {
        if existing.args_sha256 != input.args_sha256 {
            return Err(crate::domain::validation(format!(
                "同一 call id {} 携带了不同参数，拒绝执行（幂等键冲突）",
                input.call_id
            )));
        }
        return Ok((existing, false));
    }
    let id = db::new_id();
    let now = db::now_ts();
    conn.execute(
        "INSERT INTO tool_executions
           (id, session_id, turn_id, call_id, tool_name, args_json, args_sha256,
            status, approval_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        rusqlite::params![
            id,
            input.session_id,
            input.turn_id,
            input.call_id,
            input.tool_name,
            input.args_json,
            input.args_sha256,
            input.status,
            input.approval_id,
            now
        ],
    )?;
    Ok((get(conn, &id)?, true))
}

/// CAS 结果落库：只允许从运行/等审批态进入终态，避免迟到结果覆盖。
pub fn finish(
    conn: &Connection,
    id: &str,
    status: &str,
    result_json: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<bool> {
    if !matches!(status, SUCCEEDED | FAILED | UNCERTAIN | CANCELLED) {
        return Err(crate::domain::validation(format!("非法执行终态: {status}")));
    }
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions
            SET status=?2, result_json=?3, error=?4, completed_at=?5, updated_at=?5
          WHERE id=?1 AND status IN ('running','awaiting_approval')",
        rusqlite::params![id, status, result_json, error, now],
    )?;
    Ok(n > 0)
}

/// 审批通过/拒绝后把等待态转成可投递状态（CAS；审批决议本身仍是唯一状态来源）。
pub fn resolve_awaiting(
    conn: &Connection,
    id: &str,
    approved: bool,
    result_json: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<bool> {
    let status = if approved { SUCCEEDED } else { CANCELLED };
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions
            SET status=?2, result_json=?3, error=?4, completed_at=?5, updated_at=?5
          WHERE id=?1 AND status='awaiting_approval'",
        rusqlite::params![id, status, result_json, error, now],
    )?;
    Ok(n > 0)
}

/// 重启收敛：进程退出时仍在 running 的调用结果未知 → uncertain（需核对，不重放）。
/// 会话归档/停止时取消所有未完成执行。
pub fn cancel_for_session(conn: &Connection, session_id: &str, reason: &str) -> anyhow::Result<usize> {
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions SET status='cancelled', error=?2, completed_at=?3, updated_at=?3
          WHERE session_id=?1 AND status IN ('running','awaiting_approval')",
        rusqlite::params![session_id, reason, now],
    )?;
    Ok(n)
}

/// 重启收敛：running 是“未提交业务写”的证明（业务写与 ledger 结果同事务），
/// 标 failed 而不是抹成 cancelled/uncertain，保留可核对语义。
pub fn fail_running_for_turn(conn: &Connection, turn_id: &str, reason: &str) -> anyhow::Result<usize> {
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions SET status='failed', error=?2, completed_at=?3, updated_at=?3
          WHERE turn_id=?1 AND status='running'",
        rusqlite::params![turn_id, reason, now],
    )?;
    Ok(n)
}

/// 旧 waiting 审批不再可执行；cancelled 保留“未执行”事实。
pub fn cancel_awaiting_for_turn(conn: &Connection, turn_id: &str, reason: &str) -> anyhow::Result<usize> {
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions SET status='cancelled', error=?2, completed_at=?3, updated_at=?3
          WHERE turn_id=?1 AND status='awaiting_approval'",
        rusqlite::params![turn_id, reason, now],
    )?;
    Ok(n)
}

/// 当前会话是否存在不能裸继续的执行：uncertain/running/awaiting，或
/// 中断轮次上已有 succeeded（已提交业务写但没有回传模型）。
pub fn unrecovered_for_session(conn: &Connection, session_id: &str) -> anyhow::Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM tool_executions e
           JOIN pi_turns t ON t.id=e.turn_id
          WHERE e.session_id=?1 AND e.recovered_at IS NULL AND (
                e.status IN ('running','awaiting_approval','uncertain')
             OR (e.status='succeeded' AND t.status IN ('interrupted','aborted','error'))
          )",
        [session_id],
        |r| r.get(0),
    )?)
}

pub fn list_unrecovered(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<Execution>> {
    let mut stmt = conn.prepare(
        "SELECT e.* FROM tool_executions e
           JOIN pi_turns t ON t.id=e.turn_id
          WHERE e.session_id=?1 AND e.recovered_at IS NULL AND (
                e.status IN ('running','awaiting_approval','uncertain')
             OR (e.status='succeeded' AND t.status IN ('interrupted','aborted','error'))
          )
          ORDER BY e.created_at, e.rowid",
    )?;
    let rows = stmt.query_map([session_id], row_to_exec)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
pub fn cancel_for_turn(conn: &Connection, turn_id: &str, reason: &str) -> anyhow::Result<usize> {
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE tool_executions SET status='cancelled', error=?2, completed_at=?3, updated_at=?3
          WHERE turn_id=?1 AND status IN ('running','awaiting_approval')",
        rusqlite::params![turn_id, reason, now],
    )?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String, String, String) {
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
                agent_id: agent.id,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let turn = crate::pi::turns::enqueue(&conn, &sid, "x", "chat", None).unwrap();
        (conn, sid, turn.id, "call-1".into())
    }

    fn new_exec<'a>(sid: &'a str, tid: &'a str, call: &'a str, args: &str, hash: &str) -> NewExecution<'a> {
        NewExecution {
            session_id: sid,
            turn_id: tid,
            call_id: call,
            tool_name: "workbench_query",
            args_json: args.into(),
            args_sha256: hash.into(),
            status: RUNNING,
            approval_id: None,
        }
    }

    #[test]
    fn same_call_same_args_is_idempotent_different_args_rejected() {
        let (conn, sid, tid, call) = setup();
        let (e, created) = begin(&conn, new_exec(&sid, &tid, &call, r#"{"query":"a"}"#, "h1")).unwrap();
        assert!(created);
        let (e2, created) = begin(&conn, new_exec(&sid, &tid, &call, r#"{"query":"a"}"#, "h1")).unwrap();
        assert!(!created);
        assert_eq!(e.id, e2.id);
        let err = begin(&conn, new_exec(&sid, &tid, &call, r#"{"query":"b"}"#, "h2")).unwrap_err();
        assert!(err.to_string().contains("不同参数"), "{err}");
        // CAS：成功后再来一次终态写入不生效
        assert!(finish(&conn, &e.id, SUCCEEDED, Some("{}"), None).unwrap());
        assert!(!finish(&conn, &e.id, FAILED, None, Some("late")).unwrap());
        assert_eq!(get(&conn, &e.id).unwrap().status, SUCCEEDED);
    }

    #[test]
    fn awaiting_approval_resolution_is_cas() {
        let (conn, sid, tid, call) = setup();
        let (e, _) = begin(
            &conn,
            NewExecution {
                status: AWAITING_APPROVAL,
                ..new_exec(&sid, &tid, &call, "{}", "h")
            },
        )
        .unwrap();
        assert!(resolve_awaiting(&conn, &e.id, true, Some(r#"{"ok":true}"#), None).unwrap());
        assert!(!resolve_awaiting(&conn, &e.id, false, None, Some("late")).unwrap());
        assert_eq!(get(&conn, &e.id).unwrap().status, SUCCEEDED);
    }
}
