//! 任务/轮次取消统一领域事务：GUI、看板、MCP 都必须走这里，不依赖旧 SchedulerHandle。
//!
//! 所有 CAS、turn/approval/tool-execution 取消、任务终态与 grant 撤销在一个
//! `with_immediate_tx` 内提交；失败整体回滚。跨进程实际 Node abort 由 scheduler owner
//! 观察 DB 取消意图后执行（MCP 进程不持有 GUI Host）。

use crate::domain::{agent_tasks, sessions};
use crate::pi::{approvals, dispatch, executions, turns};
use rusqlite::Connection;

#[derive(Debug, Clone)]
pub struct TaskCancelled {
    pub task_id: String,
    pub previous_status: String,
    pub terminal_status: String,
}

/// 在调用方事务内取消一个活动任务；queued/running→failed，awaiting→cancelled。
pub fn cancel_task_tx(
    conn: &Connection,
    task_id: &str,
    reason: &str,
) -> anyhow::Result<TaskCancelled> {
    let task = agent_tasks::get(conn, task_id)?;
    let previous = task.status.clone();
    let terminal = match previous.as_str() {
        "queued" => {
            if !agent_tasks::try_cancel_queued(conn, task_id, reason)? {
                return Err(crate::domain::validation("任务已不是排队状态，取消失败"));
            }
            "failed"
        }
        "awaiting_approval" => {
            if !agent_tasks::cancel_awaiting_approval(conn, task_id, reason)? {
                return Err(crate::domain::validation("任务已不是待审批状态，取消失败"));
            }
            "cancelled"
        }
        "running" => {
            if !agent_tasks::try_cancel_running(conn, task_id, reason)? {
                return Err(crate::domain::validation("任务已不是运行状态，取消失败"));
            }
            "failed"
        }
        other => {
            return Err(crate::domain::validation(format!(
                "任务已结束（{other}），无需取消"
            )))
        }
    };
    if let Some(aid) = &task.approval_id {
        approval_cancel_if_pending(conn, aid)?;
    }
    // 统一副作用：先让该执行会话的 running/awaiting 轮次落终态，再取消审批/执行/授权。
    abort_session_turns(conn, task.execution_session_id.as_deref(), reason)?;
    dispatch::cancel_task_side_effects(conn, task_id, reason)?;
    Ok(TaskCancelled {
        task_id: task_id.to_string(),
        previous_status: previous,
        terminal_status: terminal.to_string(),
    })
}

pub fn cancel_task(
    conn: &Connection,
    task_id: &str,
    reason: &str,
) -> anyhow::Result<TaskCancelled> {
    crate::domain::with_immediate_tx(conn, |tx| cancel_task_tx(tx, task_id, reason))
}

/// 取消某待办的全部活动任务（同事务；看板 doing→todo 使用）。
pub fn cancel_tasks_for_todo_tx(
    conn: &Connection,
    todo_id: &str,
    reason: &str,
) -> anyhow::Result<usize> {
    let list = agent_tasks::list(conn, None, Some(todo_id))?;
    let mut n = 0;
    for t in list {
        if matches!(t.status.as_str(), "queued" | "running" | "awaiting_approval") {
            cancel_task_tx(conn, &t.id, reason)?;
            n += 1;
        }
    }
    Ok(n)
}

/// 取消指定轮次（只此轮）：queued/running/awaiting 落 aborted；取消其待审批/未完成执行；
/// 若属于任务，任务终态 cancelled + 撤任务授权。不触碰同会话其他轮/授权。
pub fn cancel_turn(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    reason: &str,
) -> anyhow::Result<turns::PiTurn> {
    crate::domain::with_immediate_tx(conn, |tx| {
        let t = turns::get(tx, turn_id)?;
        if t.session_id != session_id {
            return Err(crate::domain::validation("轮次不属于该会话"));
        }
        match t.status.as_str() {
            "queued" => {
                if !turns::cancel(tx, session_id, turn_id, reason)? {
                    return Err(crate::domain::validation("排队轮次取消失败"));
                }
            }
            "running" | "awaiting_approval" => {
                if let Some(a) = approvals::pending_for_turn(tx, turn_id)? {
                    approval_cancel_if_pending(tx, &a.id)?;
                }
                executions::cancel_for_turn(tx, turn_id, reason)?;
                if !turns::finish(tx, turn_id, turns::ABORTED, Some(reason))? {
                    return Err(crate::domain::validation("轮次取消失败（状态已变化）"));
                }
            }
            other => {
                return Err(crate::domain::validation(format!(
                    "轮次已结束（{other}），无需取消"
                )))
            }
        }
        if let Some(task_id) = &t.task_id {
            let ok = agent_tasks::finalize_pi_task(tx, task_id, "cancelled", None, Some(reason))?;
            if !ok {
                // 已终态允许；仍在活动态则失败。
                let cur = agent_tasks::get(tx, task_id)?;
                if matches!(cur.status.as_str(), "queued" | "awaiting_approval" | "running") {
                    return Err(crate::domain::validation(format!(
                        "任务 {task_id} 取消 CAS 失败"
                    )));
                }
            }
            dispatch::revoke_task_grant(tx, task_id)?;
        }
        Ok(turns::get(tx, turn_id)?)
    })
}

fn approval_cancel_if_pending(conn: &Connection, approval_id: &str) -> anyhow::Result<()> {
    approvals::cancel(conn, approval_id)?;
    Ok(())
}

/// 只按执行会话取消 running/awaiting 轮次；queued 由 dispatch 副作用统一取消。
fn abort_session_turns(
    conn: &Connection,
    execution_session_id: Option<&str>,
    reason: &str,
) -> anyhow::Result<()> {
    let Some(sid) = execution_session_id else {
        return Ok(());
    };
    sessions::get(conn, sid)?;
    for t in turns::list_by_session(conn, sid)? {
        if matches!(t.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
            if let Some(a) = approvals::pending_for_turn(conn, &t.id)? {
                approval_cancel_if_pending(conn, &a.id)?;
            }
            executions::cancel_for_turn(conn, &t.id, reason)?;
            if !turns::finish(conn, &t.id, turns::ABORTED, Some(reason))? {
                let cur = turns::get(conn, &t.id)?;
                if matches!(cur.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
                    return Err(crate::domain::validation(format!(
                        "轮次 {} 取消 CAS 失败",
                        t.id
                    )));
                }
            }
        }
    }
    Ok(())
}

/// 任务是否处于可取消状态（MCP/GUI 统一判定）。
pub fn is_active_status(status: &str) -> bool {
    matches!(status, "queued" | "running" | "awaiting_approval")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_turn_does_not_touch_other_turns() {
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
        let t1 = turns::enqueue(&conn, &sid, "一", "chat", None).unwrap();
        let t2 = turns::enqueue(&conn, &sid, "二", "chat", None).unwrap();
        turns::claim(&conn, &t1.id).unwrap();
        turns::claim(&conn, &t2.id).unwrap();
        let out = cancel_turn(&conn, &sid, &t1.id, "取消一").unwrap();
        assert_eq!(out.status, turns::ABORTED);
        assert_eq!(
            turns::get(&conn, &t2.id).unwrap().status,
            turns::RUNNING
        );
    }

    #[test]
    fn active_statuses_are_known() {
        assert!(is_active_status("running"));
        assert!(!is_active_status("done"));
        assert!(!is_active_status("cancelled"));
    }
}
