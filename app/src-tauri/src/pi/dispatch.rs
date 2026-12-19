//! 业务任务派发（V8）：单待办活动任务原子约束 + 审批快照 + 执行会话 + 普通写入范围。
//!
//! 入口分三类，全部收敛到同一份 domain 规则：
//! - GUI 明确确认（`confirmed=true`）：创建请求后立即审批，仍保留一条已批准记录；
//! - 外部 MCP / Pi 工具：只创建 `awaiting_approval` 请求，等待 GUI 决议；
//! - 审批决议：CAS 后建执行会话/轮次、授予任务会话 scope，结束撤权。
//!
//! `agent_tasks.session_id` 保持来源会话语义；执行会话单独放 `execution_session_id`。

use crate::db;
use crate::domain::model::{AgentTask, PiTaskSnapshot};
use crate::domain::{agent_tasks, agent_dispatch, agents, boards, projects, sessions, todos};
use rusqlite::Connection;

pub const SOURCE_GUI: &str = "gui";
pub const SOURCE_MCP: &str = "mcp";
pub const SOURCE_PI: &str = "pi";

#[derive(Debug, Clone)]
pub struct DispatchRequest {
    pub agent_id: String,
    pub prompt: String,
    pub todo_id: Option<String>,
    /// 来源会话（可为空：MCP 独立派发）；只作追溯，不作授权。
    pub source_session_id: Option<String>,
    /// 独立派发显式项目（可选）；有来源会话时默认继承，显式值必须与之一致。
    pub project_id: Option<String>,
    pub scopes: Vec<String>,
}

fn validate_agent(conn: &Connection, agent_id: &str) -> anyhow::Result<crate::domain::model::Agent> {
    let agent = agents::get(conn, agent_id)?;
    if agent.kind != "pi" {
        return Err(crate::domain::validation("旧 agent 通道已退出，只能派发给 Pi"));
    }
    if !agent.enabled {
        return Err(crate::domain::validation(format!(
            "agent「{}」已停用，无法派发",
            agent.name
        )));
    }
    Ok(agent)
}

fn task_prompt(conn: &Connection, req: &DispatchRequest, agent: &crate::domain::model::Agent) -> anyhow::Result<String> {
    if !req.prompt.trim().is_empty() {
        return Ok(req.prompt.clone());
    }
    let Some(tid) = &req.todo_id else {
        return Err(crate::domain::validation("任务 prompt 不能为空"));
    };
    let todo = todos::get(conn, tid)?;
    Ok(agent_dispatch::build_dispatch_prompt(conn, &todo, agent))
}

/// 创建审批请求：先建独立执行会话（未批准前不建轮次、不授权），再建 awaiting_approval 任务，
/// 最后写 pending 审批。整段同一事务；R2 唯一索引保证同待办最多一条活动任务。
pub fn request_approval(
    conn: &Connection,
    req: &DispatchRequest,
    source: &str,
) -> anyhow::Result<(AgentTask, crate::pi::approvals::Approval)> {
    let agent = validate_agent(conn, &req.agent_id)?;
    let prompt = task_prompt(conn, req, &agent)?;
    let scopes = crate::pi::grants::normalize(&req.scopes)?;
    let todo = match &req.todo_id {
        Some(tid) => Some(todos::get(conn, tid)?),
        None => None,
    };
    let source_session = match &req.source_session_id {
        Some(sid) => Some(sessions::get(conn, sid)?),
        None => None,
    };
    let todo_id = todo.as_ref().map(|t| t.id.clone());
    // 项目继承：待办 > 显式 > 来源会话；显式与来源不一致时拒绝，绝不猜。
    let todo_project = todo.as_ref().and_then(|t| t.project_id.clone());
    let source_project = source_session.as_ref().and_then(|s| s.project_id.clone());
    if let (Some(explicit), Some(src)) = (&req.project_id, &source_project) {
        if explicit != src {
            return Err(crate::domain::validation(
                "派发 project_id 与来源会话项目不一致，拒绝猜测",
            ));
        }
    }
    let project_id = if let Some(p) = todo_project {
        // 显式项目与待办项目冲突必须拒绝；与来源会话是否存在无关。
        if let Some(explicit) = &req.project_id {
            if explicit != &p {
                return Err(crate::domain::validation(
                    "派发 project_id 与待办项目不一致，拒绝猜测",
                ));
            }
        }
        Some(p)
    } else {
        req.project_id.clone().or(source_project)
    };
    if let Some(pid) = &project_id {
        projects::get(conn, pid)?;
    }
    let source_session_id = req.source_session_id.clone();
    let agent_id = agent.id.clone();
    let agent_name = agent.name.clone();
    let prompt_for_tx = prompt.clone();
    let source = source.to_string();

    crate::domain::with_immediate_tx(conn, move |tx| {
        let exec = sessions::create(
            tx,
            &sessions::NewSession {
                agent_id: agent_id.clone(),
                project_id: project_id.clone(),
                first_message: Some(format!("任务：{prompt_for_tx}")),
                ..Default::default()
            },
        )?;
        let snapshot = PiTaskSnapshot {
            action: "dispatch_task".into(),
            agent_id: agent_id.clone(),
            agent_name: agent_name.clone(),
            prompt: prompt_for_tx.clone(),
            todo_id: todo_id.clone(),
            source_session_id: source_session_id.clone(),
            project_id: project_id.clone(),
            scopes: scopes.clone(),
        };
        let approval = crate::pi::approvals::create(
            tx,
            &crate::pi::approvals::NewApproval {
                kind: "task",
                session_id: &exec.id,
                turn_id: None,
                task_id: None,
                agent_id: &agent_id,
                operation_key: &format!("task-request:{}", db::new_id()),
                snapshot_json: serde_json::to_string(&snapshot)?,
                prompt: Some(&prompt_for_tx),
                tool_name: None,
                arguments_json: None,
                scopes: &scopes,
            },
        )?;
        // 任务先落 awaiting_approval：approval_id 在创建时即绑定，审批快照不可变。
        let task = agent_tasks::enqueue_with_status(
            tx,
            &agent_tasks::NewAgentTask {
                agent_id: agent_id.clone(),
                todo_id: todo_id.clone(),
                prompt: prompt_for_tx.clone(),
                session_id: source_session_id.clone(),
                execution_session_id: Some(exec.id.clone()),
                approval_id: Some(approval.id.clone()),
                scopes: scopes.clone(),
                ..Default::default()
            },
            "awaiting_approval",
        )?;
        // 回填 approval.task_id（审批卡可直接跳到任务）
        tx.execute(
            "UPDATE approval_requests SET task_id=?2 WHERE id=?1",
            rusqlite::params![approval.id, task.id],
        )?;
        let _ = source;
        let approval = crate::pi::approvals::get(tx, &approval.id)?;
        Ok((task, approval))
    })
}

/// 审批通过的任务：CAS 审批 → CAS 任务 → 建轮次 → 授予执行会话 scope。
/// 任何一步失败整体回滚（不会出现「任务已排队但没授权/没轮次」）。
pub fn approve_task(conn: &Connection, approval_id: &str) -> anyhow::Result<AgentTask> {
    let approval = crate::pi::approvals::get(conn, approval_id)?;
    if approval.kind != "task" {
        return Err(crate::domain::validation("该审批不是任务派发"));
    }
    if approval.status != crate::pi::approvals::PENDING {
        let task_id = approval
            .task_id
            .clone()
            .ok_or_else(|| crate::domain::validation("审批缺少任务关联"))?;
        return agent_tasks::get(conn, &task_id);
    }
    let task_id = approval
        .task_id
        .clone()
        .ok_or_else(|| crate::domain::validation("审批缺少任务关联"))?;
    let task = agent_tasks::get(conn, &task_id)?;
    let exec_sid = task
        .execution_session_id
        .clone()
        .ok_or_else(|| crate::domain::validation("任务缺少执行会话"))?;
    let scopes: Vec<String> = serde_json::from_str(&task.scopes_json).unwrap_or_default();
    let prompt = task.prompt.clone();
    let task_id_for_tx = task.id.clone();
    crate::domain::with_immediate_tx(conn, |tx| {
        if !crate::pi::approvals::cas_resolve(tx, approval_id, true)? {
            return Err(crate::domain::validation("审批已被其他操作处理"));
        }
        if !agent_tasks::approve_queued(tx, &task_id_for_tx, &exec_sid)? {
            return Err(crate::domain::validation("任务已不是等待审批状态"));
        }
        crate::pi::grants::set_scopes(tx, &exec_sid, &scopes, "task_approval", Some(&task_id_for_tx))?;
        crate::pi::turns::enqueue(tx, &exec_sid, &prompt, "task", Some(&task_id_for_tx))?;
        Ok(())
    })?;
    agent_tasks::get(conn, &task_id)
}

/// 审批拒绝的任务：CAS 审批 → 任务 cancelled（不授权、不建轮次）。
pub fn reject_task(conn: &Connection, approval_id: &str, reason: &str) -> anyhow::Result<()> {
    let approval = crate::pi::approvals::get(conn, approval_id)?;
    let task_id = approval
        .task_id
        .clone()
        .ok_or_else(|| crate::domain::validation("审批缺少任务关联"))?;
    crate::domain::with_immediate_tx(conn, |tx| {
        if !crate::pi::approvals::cas_resolve(tx, approval_id, false)? {
            return Err(crate::domain::validation("审批已被其他操作处理"));
        }
        agent_tasks::cancel_awaiting_approval(tx, &task_id, reason)?;
        // 被拒的派发不留下可写空会话：归档执行会话（无 B 摘要，未执行任何内容）
        let _ = sessions::archive_with_summary(tx, &approval.session_id, "派发请求被拒绝，未执行")?;
        crate::pi::grants::revoke_all(tx, &approval.session_id)?;
        Ok(())
    })?;
    Ok(())
}

/// Pi 工具 `workbench_dispatch_task` 经审批后的执行：不再创建第二张审批卡，
/// 直接把本次已批准的工具审批作为任务授权来源。
pub fn dispatch_from_approved_tool(
    conn: &Connection,
    approval_id: &str,
    agent_id: &str,
    prompt: &str,
    todo_id: Option<&str>,
    source_session_id: Option<&str>,
    project_id: Option<&str>,
    scopes: &[String],
) -> anyhow::Result<AgentTask> {
    let agent = validate_agent(conn, agent_id)?;
    if prompt.trim().is_empty() {
        return Err(crate::domain::validation("任务 prompt 不能为空"));
    }
    let todo_project = if let Some(tid) = todo_id {
        Some(todos::get(conn, tid)?.project_id)
    } else {
        None
    }
    .flatten();
    let source_project = match source_session_id {
        Some(sid) => sessions::get(conn, sid)?.project_id,
        None => None,
    };
    let project_id = match (project_id.map(str::to_string), todo_project, source_project) {
        (Some(p), Some(t), _) if p != t => {
            return Err(crate::domain::validation("project_id 与待办项目不一致"))
        }
        (Some(p), _, _) => Some(p),
        (None, Some(t), _) => Some(t),
        (None, None, Some(s)) => Some(s),
        _ => None,
    };
    if let Some(pid) = &project_id {
        projects::get(conn, pid)?;
    }
    let scopes = crate::pi::grants::normalize(scopes)?;
    crate::domain::with_immediate_tx(conn, |tx| {
        let exec = sessions::create(
            tx,
            &sessions::NewSession {
                agent_id: agent.id.clone(),
                project_id: project_id.clone(),
                first_message: Some(format!("任务：{prompt}")),
                ..Default::default()
            },
        )?;
        let task = agent_tasks::enqueue_with_status(
            tx,
            &agent_tasks::NewAgentTask {
                agent_id: agent.id.clone(),
                todo_id: todo_id.map(str::to_string),
                prompt: prompt.to_string(),
                session_id: source_session_id.map(str::to_string),
                execution_session_id: Some(exec.id.clone()),
                approval_id: Some(approval_id.to_string()),
                scopes: scopes.clone(),
                ..Default::default()
            },
            "queued",
        )?;
        crate::pi::grants::set_scopes(tx, &exec.id, &scopes, "task_approval", Some(&task.id))?;
        crate::pi::turns::enqueue(tx, &exec.id, prompt, "task", Some(&task.id))?;
        Ok(task)
    })
}

/// GUI 明确确认的派发：请求 + 立即批准（同一事务边界内两次 CAS，保留已批准审计记录）。
pub fn dispatch_confirmed(conn: &Connection, req: &DispatchRequest) -> anyhow::Result<AgentTask> {
    // 明确确认的派发必须在同一事务内完成 request+approve；不能先提交 awaiting 再 approve。
    crate::domain::with_immediate_tx(conn, |tx| {
        let (task, _approval) = request_approval(tx, req, SOURCE_GUI)?;
        if task.status != "awaiting_approval" {
            return Err(crate::domain::validation("任务状态异常"));
        }
        let approval_id = task
            .approval_id
            .clone()
            .ok_or_else(|| crate::domain::validation("派发缺少审批"))?;
        approve_task(tx, &approval_id)
    })
}

/// 任务结束（轮次终态）：撤销执行会话授权；失败/完成都撤。
pub fn revoke_task_grant(conn: &Connection, task_id: &str) -> anyhow::Result<()> {
    let task = agent_tasks::get(conn, task_id)?;
    if let Some(sid) = &task.execution_session_id {
        crate::pi::grants::revoke_all(conn, sid)?;
    }
    Ok(())
}

/// 任务取消/结束的统一副作用：撤权 + 取消该执行会话排队轮次/待审批/未完成执行。
/// 任何入口（GUI/MCP）取消任务都必须调用，避免任务结束后授权残留。
pub fn cancel_task_side_effects(conn: &Connection, task_id: &str, reason: &str) -> anyhow::Result<()> {
    let task = agent_tasks::get(conn, task_id)?;
    let Some(sid) = &task.execution_session_id else {
        return Ok(());
    };
    // running/awaiting 不能只撤 grant：DB 落 aborted，owner 才能据此 abort Node。
    for t in crate::pi::turns::list_by_session(conn, sid)? {
        if matches!(
            t.status.as_str(),
            crate::pi::turns::RUNNING | crate::pi::turns::AWAITING_APPROVAL
        ) {
            if let Some(a) = crate::pi::approvals::pending_for_turn(conn, &t.id)? {
                crate::pi::approvals::cancel(conn, &a.id)?;
            }
            crate::pi::executions::cancel_for_turn(conn, &t.id, reason)?;
            if !crate::pi::turns::finish(conn, &t.id, crate::pi::turns::ABORTED, Some(reason))? {
                let cur = crate::pi::turns::get(conn, &t.id)?;
                if matches!(
                    cur.status.as_str(),
                    crate::pi::turns::RUNNING | crate::pi::turns::AWAITING_APPROVAL
                ) {
                    return Err(crate::domain::validation(format!(
                        "轮次 {} 取消 CAS 失败",
                        t.id
                    )));
                }
            }
        }
    }
    crate::pi::turns::cancel_queued_for_session(conn, sid, reason)?;
    crate::pi::approvals::cancel_for_session(conn, sid)?;
    crate::pi::executions::cancel_for_session(conn, sid, reason)?;
    crate::pi::grants::revoke_all(conn, sid)?;
    Ok(())
}

/// 目标待办上下文（审批卡/诊断用）。
pub fn todo_label(conn: &Connection, todo_id: &str) -> Option<String> {
    let t = todos::get(conn, todo_id).ok()?;
    let board = t
        .board_id
        .as_deref()
        .and_then(|id| boards::get(conn, id).ok())
        .map(|b| b.name);
    let project = t
        .project_id
        .as_deref()
        .and_then(|id| projects::get(conn, id).ok())
        .map(|p| p.name);
    let mut parts = vec![t.title];
    if let Some(b) = board {
        parts.push(format!("板块:{b}"));
    }
    if let Some(p) = project {
        parts.push(format!("项目:{p}"));
    }
    Some(parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String, String) {
        let conn = crate::db::test_conn();
        let agent = agents::create(
            &conn,
            &agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                config_json: Some(
                    r#"{"provider":"deepseek","model":"m","base_url":"https://api.deepseek.com/v1"}"#.into(),
                ),
                ..Default::default()
            },
        )
        .unwrap();
        let todo = todos::create(
            &crate::db::context(&conn),
            &todos::NewTodo {
                title: "派发任务".into(),
                ..Default::default()
            },
        )
        .unwrap();
        (conn, agent.id, todo.id)
    }

    fn req(agent_id: &str, todo_id: &str) -> DispatchRequest {
        DispatchRequest {
            agent_id: agent_id.into(),
            prompt: "完整任务 prompt".into(),
            todo_id: Some(todo_id.into()),
            source_session_id: None,
            project_id: None,
            scopes: vec!["todos".into()],
        }
    }

    fn artifact_counts(conn: &Connection) -> (i64, i64, i64) {
        let tasks = conn.query_row("SELECT COUNT(*) FROM agent_tasks", [], |r| r.get(0)).unwrap();
        let approvals = conn.query_row("SELECT COUNT(*) FROM approval_requests", [], |r| r.get(0)).unwrap();
        let sessions = conn.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
        (tasks, approvals, sessions)
    }

    #[test]
    fn todo_project_conflict_without_source_session_rejects_atomically() {
        let (conn, agent, _) = setup();
        let ctx = crate::db::context(&conn);
        let p1 = projects::create(&ctx, "项目一", "#123456", None).unwrap();
        let p2 = projects::create(&ctx, "项目二", "#654321", None).unwrap();
        let todo = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "冲突待办".into(),
                project_id: Some(p2.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let before = artifact_counts(&conn);
        let err = request_approval(
            &conn,
            &DispatchRequest {
                agent_id: agent,
                prompt: "冲突任务".into(),
                todo_id: Some(todo.id.clone()),
                source_session_id: None,
                project_id: Some(p1.id.clone()),
                scopes: vec![],
            },
            SOURCE_MCP,
        )
        .unwrap_err();
        assert!(err.to_string().contains("project_id 与待办项目不一致"), "{err}");
        assert_eq!(artifact_counts(&conn), before, "冲突拒绝不得留下 task/approval/session");
    }

    #[test]
    fn independent_explicit_project_preserved_and_no_project_compat() {
        let (conn, agent, _) = setup();
        let project = projects::create(&crate::db::context(&conn), "显式项目", "#123456", None).unwrap();
        let (task, approval) = request_approval(
            &conn,
            &DispatchRequest {
                agent_id: agent.clone(),
                prompt: "独立项目任务".into(),
                todo_id: None,
                source_session_id: None,
                project_id: Some(project.id.clone()),
                scopes: vec![],
            },
            SOURCE_MCP,
        )
        .unwrap();
        let snap: PiTaskSnapshot = serde_json::from_str(&approval.snapshot_json).unwrap();
        assert_eq!(snap.project_id.as_deref(), Some(project.id.as_str()));
        let exec_sid = task.execution_session_id.clone().unwrap();
        assert_eq!(sessions::get(&conn, &exec_sid).unwrap().project_id.as_deref(), Some(project.id.as_str()));

        let (no_project, no_approval) = request_approval(
            &conn,
            &DispatchRequest {
                agent_id: agent,
                prompt: "无项目任务".into(),
                todo_id: None,
                source_session_id: None,
                project_id: None,
                scopes: vec![],
            },
            SOURCE_MCP,
        )
        .unwrap();
        let snap: PiTaskSnapshot = serde_json::from_str(&no_approval.snapshot_json).unwrap();
        assert!(snap.project_id.is_none());
        let exec_sid = no_project.execution_session_id.unwrap();
        assert!(sessions::get(&conn, &exec_sid).unwrap().project_id.is_none());
    }
    #[test]
    fn request_is_awaiting_and_blocks_second_active_task() {
        let (conn, agent, todo) = setup();
        let (task, approval) = request_approval(&conn, &req(&agent, &todo), SOURCE_MCP).unwrap();
        assert_eq!(task.status, "awaiting_approval");
        assert_eq!(approval.status, "pending");
        assert_eq!(approval.prompt.as_deref(), Some("完整任务 prompt"));
        assert!(approval.task_id.is_some());
        // R2：同待办第二条活动任务被唯一约束拒绝
        assert!(request_approval(&conn, &req(&agent, &todo), SOURCE_MCP).is_err());
        // 审批卡快照包含目标 agent / prompt / 普通写入范围
        let snap: PiTaskSnapshot = serde_json::from_str(&approval.snapshot_json).unwrap();
        assert_eq!(snap.agent_id, agent);
        assert_eq!(snap.prompt, "完整任务 prompt");
        assert_eq!(snap.scopes, vec!["todos"]);
    }

    #[test]
    fn approval_creates_turn_and_grant_and_reject_cancels() {
        let (conn, agent, todo) = setup();
        let (task, approval) = request_approval(&conn, &req(&agent, &todo), SOURCE_MCP).unwrap();
        let approved = approve_task(&conn, &approval.id).unwrap();
        assert_eq!(approved.status, "queued");
        assert_eq!(approved.execution_session_id, task.execution_session_id);
        let exec_sid = approved.execution_session_id.unwrap();
        assert!(crate::pi::grants::has_scopes(&conn, &exec_sid, &["todos"]).unwrap());
        let turns = crate::pi::turns::list_by_session(&conn, &exec_sid).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].kind, "task");
        // 重复批准是幂等读取：返回当前任务，不重复建轮次/授权
        let again = approve_task(&conn, &approval.id).unwrap();
        assert_eq!(again.status, "queued");
        assert_eq!(crate::pi::turns::list_by_session(&conn, &exec_sid).unwrap().len(), 1);

        let todo2 = todos::create(&crate::db::context(&conn), &todos::NewTodo { title: "第二个".into(), ..Default::default() }).unwrap();
        let (_t2, a2) = request_approval(&conn, &req(&agent, &todo2.id), SOURCE_MCP).unwrap();
        reject_task(&conn, &a2.id, "不派发").unwrap();
        let t2 = agent_tasks::get(&conn, &a2.task_id.unwrap()).unwrap();
        assert_eq!(t2.status, "cancelled");
    }

    #[test]
    fn confirmed_dispatch_keeps_approved_audit_and_queues() {
        let (conn, agent, todo) = setup();
        let task = dispatch_confirmed(&conn, &req(&agent, &todo)).unwrap();
        assert_eq!(task.status, "queued");
        let approval_id = task.approval_id.clone().unwrap();
        assert_eq!(crate::pi::approvals::get(&conn, &approval_id).unwrap().status, "approved");
        assert!(task.execution_session_id.is_some());
    }

    /// 真实双进程 fixture 的子进程入口：读取父进程传入的 DB/agent/todo，等 start 文件后
    /// 竞争同一待办的派发；只有一个子进程能成功。
    #[test]
    fn concurrent_dispatch_child_process() {
        if std::env::var("WORKBENCH_PI_DISPATCH_CHILD").as_deref() != Ok("1") {
            return;
        }
        let db = std::env::var("WORKBENCH_PI_TEST_DB").unwrap();
        let agent = std::env::var("WORKBENCH_PI_TEST_AGENT").unwrap();
        let todo = std::env::var("WORKBENCH_PI_TEST_TODO").unwrap();
        let start = std::path::PathBuf::from(std::env::var("WORKBENCH_PI_TEST_START").unwrap());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !start.exists() {
            assert!(std::time::Instant::now() < deadline, "等待父进程 start 超时");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let conn = crate::db::connect(std::path::Path::new(&db)).unwrap();
        request_approval(
            &conn,
            &DispatchRequest {
                agent_id: agent,
                prompt: format!("双进程派发 pid={}", std::process::id()),
                todo_id: Some(todo),
                source_session_id: None,
                project_id: None,
                scopes: vec![],
            },
            SOURCE_MCP,
        )
        .expect("双进程竞争：本进程应恰好一个成功；另一个应失败");
    }

    /// 双进程派发：两个独立测试二进制同时抢同一待办，SQLite 唯一索引只接受一条。
    /// 与线程版 `concurrent_dispatch_two_connections` 互补，证明跨进程而非仅跨连接。
    #[test]
    fn concurrent_dispatch_two_processes_accepts_exactly_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("dispatch-proc.db");
        let conn = crate::db::open_initialized(&path).unwrap();
        let agent = agents::create(
            &conn,
            &agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                config_json: Some(
                    r#"{"provider":"deepseek","model":"m","base_url":"https://api.deepseek.com/v1"}"#.into(),
                ),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let todo = todos::create(
            &crate::db::context(&conn),
            &todos::NewTodo {
                title: "双进程任务".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        drop(conn);
        let start = tmp.path().join("start");
        let exe = std::env::current_exe().unwrap();
        let mut children = Vec::new();
        for _ in 0..2 {
            let mut c = std::process::Command::new(&exe);
            c.args([
                "pi::dispatch::tests::concurrent_dispatch_child_process",
                "--exact",
                "--nocapture",
            ])
            .env("WORKBENCH_PI_DISPATCH_CHILD", "1")
            .env("WORKBENCH_PI_TEST_DB", &path)
            .env("WORKBENCH_PI_TEST_AGENT", &agent)
            .env("WORKBENCH_PI_TEST_TODO", &todo)
            .env("WORKBENCH_PI_TEST_START", &start)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
            children.push(c.spawn().unwrap());
        }
        std::fs::write(&start, b"go").unwrap();
        let statuses: Vec<bool> = children
            .into_iter()
            .map(|mut c| c.wait().unwrap().success())
            .collect();
        assert_eq!(
            statuses.iter().filter(|s| **s).count(),
            1,
            "两个独立进程应恰好一个派发成功: {statuses:?}"
        );
        let conn = crate::db::connect(&path).unwrap();
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_tasks WHERE todo_id=?1 AND status IN ('awaiting_approval','queued','running')",
                [&todo],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active, 1);
    }

    /// R2 并发裁决（线程版）：两个独立连接在同一文件库上同时派发同一待办，
    /// 数据库唯一索引只接受一条，另一条明确失败（不靠先查后写）。
    #[test]
    fn concurrent_dispatch_two_connections_accepts_exactly_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("dispatch.db");
        let conn = crate::db::open_initialized(&path).unwrap();
        let agent = agents::create(
            &conn,
            &agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                config_json: Some(
                    r#"{"provider":"deepseek","model":"m","base_url":"https://api.deepseek.com/v1"}"#.into(),
                ),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let todo = todos::create(
            &crate::db::context(&conn),
            &todos::NewTodo {
                title: "并发任务".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        drop(conn);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut joins = Vec::new();
        for i in 0..2 {
            let path = path.clone();
            let agent = agent.clone();
            let todo = todo.clone();
            let barrier = barrier.clone();
            joins.push(std::thread::spawn(move || {
                let conn = crate::db::connect(&path).unwrap();
                barrier.wait();
                let r = request_approval(
                    &conn,
                    &DispatchRequest {
                        agent_id: agent,
                        prompt: format!("并发派发 {i}"),
                        todo_id: Some(todo),
                        source_session_id: None,
                        project_id: None,
                        scopes: vec![],
                    },
                    SOURCE_MCP,
                );
                r.is_ok()
            }));
        }
        let results: Vec<bool> = joins.into_iter().map(|j| j.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|x| **x).count(), 1, "{results:?}");
        let conn = crate::db::connect(&path).unwrap();
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_tasks WHERE todo_id=?1 AND status IN ('awaiting_approval','queued','running')",
                [&todo],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active, 1);
    }
}
