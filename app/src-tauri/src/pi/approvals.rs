//! 审批请求（`approval_requests`）：完整不可变操作快照 + CAS 决议。
//!
//! 身份只来自宿主记录（session/turn/task/agent 列）；审批卡展示的 prompt/arguments
//! 全部读 `snapshot_json`，决议命令只收 id + approved，不能由模型重新组装参数。
//! 同一 operation_key 的 pending 由唯一索引拒绝；重复/已撤销决议返回当前状态。

use crate::db;
use crate::domain::model::{PiApproval, PiTaskSnapshot};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const PENDING: &str = "pending";
pub const APPROVED: &str = "approved";
pub const REJECTED: &str = "rejected";
pub const CANCELLED: &str = "cancelled";
pub const SUPERSEDED: &str = "superseded";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: String,
    pub operation_key: String,
    pub snapshot_json: String,
    pub prompt: Option<String>,
    pub tool_name: Option<String>,
    pub arguments_json: Option<String>,
    pub scopes_json: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
    pub resolved_by: Option<String>,
}

fn row_to_approval(r: &rusqlite::Row) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: r.get("id")?,
        kind: r.get("kind")?,
        status: r.get("status")?,
        session_id: r.get("session_id")?,
        turn_id: r.get("turn_id")?,
        task_id: r.get("task_id")?,
        agent_id: r.get("agent_id")?,
        operation_key: r.get("operation_key")?,
        snapshot_json: r.get("snapshot_json")?,
        prompt: r.get("prompt")?,
        tool_name: r.get("tool_name")?,
        arguments_json: r.get("arguments_json")?,
        scopes_json: r.get("scopes_json")?,
        created_at: r.get("created_at")?,
        resolved_at: r.get("resolved_at")?,
        resolved_by: r.get("resolved_by")?,
    })
}

pub struct NewApproval<'a> {
    pub kind: &'a str,
    pub session_id: &'a str,
    pub turn_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    pub agent_id: &'a str,
    pub operation_key: &'a str,
    pub snapshot_json: String,
    pub prompt: Option<&'a str>,
    pub tool_name: Option<&'a str>,
    pub arguments_json: Option<String>,
    pub scopes: &'a [String],
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Approval> {
    Ok(conn
        .query_row(
            "SELECT * FROM approval_requests WHERE id=?1",
            [id],
            row_to_approval,
        )
        .map_err(crate::domain::map_no_rows)?)
}

/// 创建 pending 审批；同 operation_key 已 pending 时返回校验类错误（不新建第二张卡）。
pub fn create(conn: &Connection, input: &NewApproval<'_>) -> anyhow::Result<Approval> {
    if !matches!(input.kind, "tool" | "task") {
        return Err(crate::domain::validation("审批 kind 必须是 tool|task"));
    }
    let id = db::new_id();
    let scopes = serde_json::to_string(input.scopes)?;
    let now = db::now_ts();
    let res = conn.execute(
        "INSERT INTO approval_requests
           (id, kind, status, session_id, turn_id, task_id, agent_id, operation_key,
            snapshot_json, prompt, tool_name, arguments_json, scopes_json, created_at)
         VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            id,
            input.kind,
            input.session_id,
            input.turn_id,
            input.task_id,
            input.agent_id,
            input.operation_key,
            input.snapshot_json,
            input.prompt,
            input.tool_name,
            input.arguments_json,
            scopes,
            now
        ],
    );
    if let Err(e) = res {
        if e.to_string().contains("UNIQUE constraint failed") {
            return Err(crate::domain::validation(
                "该操作已有等待审批的请求，请先在审批列表处理（重复请求不新建）",
            ));
        }
        return Err(e.into());
    }
    get(conn, &id)
}

pub fn list(conn: &Connection, session_id: Option<&str>) -> anyhow::Result<Vec<Approval>> {
    let mut sql = String::from("SELECT * FROM approval_requests WHERE status='pending'");
    if session_id.is_some() {
        sql.push_str(" AND session_id=?1");
    }
    sql.push_str(" ORDER BY created_at, id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = match session_id {
        Some(sid) => stmt.query_map([sid], row_to_approval)?.collect::<Result<Vec<_>, _>>()?,
        None => stmt.query_map([], row_to_approval)?.collect::<Result<Vec<_>, _>>()?,
    };
    Ok(rows)
}

pub fn pending_for_session(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<Approval>> {
    list(conn, Some(session_id))
}

pub fn pending_for_turn(conn: &Connection, turn_id: &str) -> anyhow::Result<Option<Approval>> {
    Ok(conn
        .query_row(
            "SELECT * FROM approval_requests WHERE turn_id=?1 AND status='pending'
             ORDER BY created_at LIMIT 1",
            [turn_id],
            row_to_approval,
        )
        .optional()?)
}

/// CAS 决议：只有 pending 被改写。返回是否本次生效；调用方在 0 行时重新读取并给出明确状态。
pub fn cas_resolve(conn: &Connection, id: &str, approved: bool) -> anyhow::Result<bool> {
    get(conn, id)?;
    let status = if approved { APPROVED } else { REJECTED };
    let n = conn.execute(
        "UPDATE approval_requests SET status=?2, resolved_at=?3, resolved_by='gui'
          WHERE id=?1 AND status='pending'",
        rusqlite::params![id, status, db::now_ts()],
    )?;
    Ok(n > 0)
}

/// 取消（归档/停止/取消轮次）：pending → cancelled；返回是否本次生效。
pub fn cancel(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    let n = conn.execute(
        "UPDATE approval_requests SET status='cancelled', resolved_at=?2, resolved_by='system'
          WHERE id=?1 AND status='pending'",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(n > 0)
}

pub fn cancel_for_session(conn: &Connection, session_id: &str) -> anyhow::Result<usize> {
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM approval_requests WHERE session_id=?1 AND status='pending'",
        )?;
        let rows = stmt.query_map([session_id], |r| r.get::<_, String>(0))?;
        let ids = rows.collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        ids
    };
    let mut n = 0;
    for id in ids {
        if cancel(conn, &id)? {
            n += 1;
        }
    }
    Ok(n)
}

/// 重启收敛：中断轮次的旧工具审批不得再产生副作用 → superseded（任务派发审批不动）。
pub fn supersede_for_turn(conn: &Connection, turn_id: &str, _reason: &str) -> anyhow::Result<usize> {
    let n = conn.execute(
        "UPDATE approval_requests
            SET status='superseded', resolved_at=?2, resolved_by='system'
          WHERE turn_id=?1 AND kind='tool' AND status='pending'",
        rusqlite::params![turn_id, db::now_ts()],
    )?;
    Ok(n)
}

/// 把审批行转成 GUI DTO：参数从不可变快照读（arguments_json），范围从 scopes_json 读。
pub fn to_dto(conn: &Connection, a: &Approval) -> anyhow::Result<PiApproval> {
    let agent_name = crate::domain::agents::get(conn, &a.agent_id)
        .map(|x| x.name)
        .unwrap_or_else(|_| a.agent_id.clone());
    let arguments = a
        .arguments_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let scopes: Vec<String> = serde_json::from_str(&a.scopes_json).unwrap_or_default();
    let (project_id, todo_id) = if a.kind == "task" {
        let snap: PiTaskSnapshot = serde_json::from_str(&a.snapshot_json).map_err(|e| {
            anyhow::anyhow!("审批快照损坏或不是合法 task 快照（approval {}）：{e}", a.id)
        })?;
        (snap.project_id, snap.todo_id)
    } else {
        (None, None)
    };
    Ok(PiApproval {
        id: a.id.clone(),
        kind: a.kind.clone(),
        session_id: a.session_id.clone(),
        turn_id: a.turn_id.clone(),
        task_id: a.task_id.clone(),
        project_id,
        todo_id,
        agent_id: a.agent_id.clone(),
        agent_name,
        prompt: a.prompt.clone(),
        tool_name: a.tool_name.clone(),
        arguments,
        scopes,
        status: a.status.clone(),
        created_at: a.created_at.clone(),
    })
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
        (conn, agent.id, sid)
    }

    fn new_tool<'a>(agent: &'a str, sid: &'a str, key: &'a str) -> NewApproval<'a> {
        NewApproval {
            kind: "tool",
            session_id: sid,
            turn_id: None,
            task_id: None,
            agent_id: agent,
            operation_key: key,
            snapshot_json: r#"{"action":"tool","tool_name":"workbench_delete_todo","arguments":{"id":"t"}}"#.into(),
            prompt: None,
            tool_name: Some("workbench_delete_todo"),
            arguments_json: Some(r#"{"id":"t"}"#.into()),
            scopes: &[],
        }
    }

    #[test]
    fn pending_unique_and_cas() {
        let (conn, agent, sid) = setup();
        let a = create(&conn, &new_tool(&agent, &sid, "tool:s:t:c1")).unwrap();
        assert!(create(&conn, &new_tool(&agent, &sid, "tool:s:t:c1")).is_err());
        assert!(cas_resolve(&conn, &a.id, true).unwrap());
        assert!(!cas_resolve(&conn, &a.id, true).unwrap(), "重复批准不生效");
        assert_eq!(get(&conn, &a.id).unwrap().status, APPROVED);
        // 决议后同 operation_key 可建新请求（新的一轮/新的操作）
        assert!(create(&conn, &new_tool(&agent, &sid, "tool:s:t:c1")).is_ok());
        assert_eq!(list(&conn, Some(&sid)).unwrap().len(), 1);
        assert_eq!(list(&conn, None).unwrap().len(), 1);
    }

    #[test]
    fn task_snapshot_project_and_todo_are_projected_without_tool_leak() {
        let (conn, agent, sid) = setup();
        let task_snapshot = serde_json::json!({
            "action":"dispatch_task", "agent_id":agent, "agent_name":"Pi",
            "prompt":"任务", "todo_id":"todo-1", "project_id":"proj-1", "scopes":[]
        }).to_string();
        let task = create(&conn, &NewApproval {
            kind: "task", session_id: &sid, turn_id: None, task_id: None,
            agent_id: &agent, operation_key: "task:project:1",
            snapshot_json: task_snapshot, prompt: Some("任务"),
            tool_name: None, arguments_json: None, scopes: &[],
        }).unwrap();
        let dto = to_dto(&conn, &get(&conn, &task.id).unwrap()).unwrap();
        assert_eq!(dto.project_id.as_deref(), Some("proj-1"));
        assert_eq!(dto.todo_id.as_deref(), Some("todo-1"));
        assert!(dto.arguments.is_none(), "task 卡不得把 task 快照当 tool arguments");

        let independent_snapshot = serde_json::json!({
            "action":"dispatch_task", "agent_id":agent, "agent_name":"Pi",
            "prompt":"独立项目", "todo_id":null, "project_id":"proj-1", "scopes":[]
        }).to_string();
        let independent = create(&conn, &NewApproval {
            kind: "task", session_id: &sid, turn_id: None, task_id: None,
            agent_id: &agent, operation_key: "task:project:independent",
            snapshot_json: independent_snapshot, prompt: Some("独立项目"),
            tool_name: None, arguments_json: None, scopes: &[],
        }).unwrap();
        let dto = to_dto(&conn, &get(&conn, &independent.id).unwrap()).unwrap();
        assert_eq!(dto.project_id.as_deref(), Some("proj-1"));
        assert!(dto.todo_id.is_none(), "独立任务 todo_id 必须为 None");

        let null_snapshot = serde_json::json!({
            "action":"dispatch_task", "agent_id":agent, "agent_name":"Pi",
            "prompt":"无项目", "project_id":null, "scopes":[]
        }).to_string();
        let null_task = create(&conn, &NewApproval {
            kind: "task", session_id: &sid, turn_id: None, task_id: None,
            agent_id: &agent, operation_key: "task:project:2",
            snapshot_json: null_snapshot, prompt: Some("无项目"),
            tool_name: None, arguments_json: None, scopes: &[],
        }).unwrap();
        let dto = to_dto(&conn, &get(&conn, &null_task.id).unwrap()).unwrap();
        assert!(dto.project_id.is_none() && dto.todo_id.is_none(), "optional 缺省必须为 None");

        let missing_snapshot = serde_json::json!({
            "action":"dispatch_task", "agent_id":agent, "agent_name":"Pi",
            "prompt":"字段缺失", "scopes":[]
        }).to_string();
        let missing = create(&conn, &NewApproval {
            kind: "task", session_id: &sid, turn_id: None, task_id: None,
            agent_id: &agent, operation_key: "task:project:missing",
            snapshot_json: missing_snapshot, prompt: Some("字段缺失"),
            tool_name: None, arguments_json: None, scopes: &[],
        }).unwrap();
        let dto = to_dto(&conn, &get(&conn, &missing.id).unwrap()).unwrap();
        assert!(dto.project_id.is_none() && dto.todo_id.is_none());

        let bad = create(&conn, &NewApproval {
            kind: "task", session_id: &sid, turn_id: None, task_id: None,
            agent_id: &agent, operation_key: "task:project:bad",
            snapshot_json: "not-json".into(), prompt: Some("坏快照"),
            tool_name: None, arguments_json: None, scopes: &[],
        }).unwrap();
        assert!(to_dto(&conn, &get(&conn, &bad.id).unwrap()).is_err(), "坏 task 快照不得吞成无项目");

        let tool = create(&conn, &new_tool(&agent, &sid, "tool:project:leak")).unwrap();
        let dto = to_dto(&conn, &get(&conn, &tool.id).unwrap()).unwrap();
        assert!(dto.project_id.is_none() && dto.todo_id.is_none());
        assert_eq!(dto.arguments.unwrap()["id"], "t", "tool arguments 保持原样");
    }

    #[test]
    fn cancel_only_pending_and_dto_uses_snapshot() {
        let (conn, agent, sid) = setup();
        let a = create(&conn, &new_tool(&agent, &sid, "k1")).unwrap();
        assert!(cancel(&conn, &a.id).unwrap());
        assert!(!cancel(&conn, &a.id).unwrap());
        let dto = to_dto(&conn, &get(&conn, &a.id).unwrap()).unwrap();
        assert_eq!(dto.status, CANCELLED);
        assert_eq!(dto.tool_name.as_deref(), Some("workbench_delete_todo"));
        assert_eq!(dto.arguments.unwrap()["id"], "t");
    }
}
