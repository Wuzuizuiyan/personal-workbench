//! 会话历史 / 归档 / 导出 / 转待办（Pi 原生正文权威，legacy messages 只读）。

use crate::db;
use crate::domain::model::{
    AgentTask, PiGrant, PiHistory, PiMessage, PiSendResult, PiSessionSummary,
};
use crate::domain::{messages, sessions, todos};
use crate::pi::{approvals, grants, turns};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static ARCHIVING: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

fn settings_key(session_id: &str) -> String {
    format!("pi.archive.{session_id}")
}

pub fn is_archiving(conn: &Connection, session_id: &str) -> bool {
    let db_hit: bool = conn
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [settings_key(session_id)],
            |r| r.get::<_, String>(0),
        )
        .map(|v| v == "1")
        .unwrap_or(false);
    db_hit
        || ARCHIVING
            .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
            .lock()
            .map(|g| g.contains(session_id))
            .unwrap_or(false)
}

struct ArchiveReservation {
    session_id: String,
    db_path: Option<std::path::PathBuf>,
}

impl ArchiveReservation {
    fn new(conn: &Connection, session_id: &str) -> anyhow::Result<Self> {
        let db_path: Option<String> = conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name='main'",
                [],
                |r| r.get(0),
            )
            .ok()
            .filter(|p: &String| !p.trim().is_empty());
        // 跨进程预约：scheduler owner 在 claim 前读同一 settings key。
        // 内存库（测试）没有跨进程 owner，只用进程内集合。
        if db_path.is_some() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, '1')",
                [settings_key(session_id)],
            )?;
        } else if let Ok(mut g) = ARCHIVING
            .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
            .lock()
        {
            g.insert(session_id.to_string());
        }
        Ok(Self {
            session_id: session_id.to_string(),
            db_path: db_path.map(std::path::PathBuf::from),
        })
    }
}
impl Drop for ArchiveReservation {
    fn drop(&mut self) {
        if let Some(p) = &self.db_path {
            if let Ok(c) = crate::db::connect(p) {
                let _ = c.execute(
                    "DELETE FROM settings WHERE key=?1",
                    [settings_key(&self.session_id)],
                );
            }
        }
        if let Ok(mut g) = ARCHIVING
            .get_or_init(|| Mutex::new(std::collections::HashSet::new()))
            .lock()
        {
            g.remove(&self.session_id);
        }
    }
}
/// 会话列表项：运行时派生字段 + 最近轮次/任务。
pub fn session_summary(conn: &Connection, s: &crate::domain::model::Session) -> PiSessionSummary {
    let agent = crate::domain::agents::get(conn, &s.agent_id).ok();
    let runtime_kind = agent.as_ref().map(|a| a.kind.clone()).unwrap_or_default();
    let agent_name = agent.as_ref().map(|a| a.name.clone()).unwrap_or_default();
    let writable = runtime_kind == "pi" && s.status == "active";
    let turns = turns::list_by_session(conn, &s.id).unwrap_or_default();
    let turn_status = turns.last().map(|t| t.status.clone());
    let task = crate::domain::agent_tasks::list(conn, None, None)
        .ok()
        .and_then(|v| {
            v.into_iter().find(|t| {
                t.execution_session_id.as_deref() == Some(s.id.as_str())
                    || t.session_id.as_deref() == Some(s.id.as_str())
            })
        });
    PiSessionSummary {
        session: s.clone(),
        runtime_kind,
        agent_name,
        writable,
        turn_status,
        task_id: task.as_ref().map(|t| t.id.clone()),
        task_status: task.as_ref().map(|t| t.status.clone()),
    }
}

pub fn list_sessions(
    conn: &Connection,
    agent_id: Option<&str>,
) -> anyhow::Result<Vec<PiSessionSummary>> {
    let mut list = sessions::list(conn, agent_id, None)?;
    list.sort_by(|a, b| {
        let ka = a.last_msg_at.clone().unwrap_or_else(|| a.created_at.clone());
        let kb = b.last_msg_at.clone().unwrap_or_else(|| b.created_at.clone());
        kb.cmp(&ka).then_with(|| b.id.cmp(&a.id))
    });
    Ok(list.iter().map(|s| session_summary(conn, s)).collect())
}

fn native_messages(
    conn: &Connection,
    session: &crate::domain::model::Session,
) -> anyhow::Result<Vec<PiMessage>> {
    let paths = crate::pi::paths::agent_paths(&session.agent_id)?;
    let read = crate::pi::native::read(
        &paths,
        &session.id,
        session.native_session_ref.as_deref(),
    )?;
    let existing = turns::list_by_session(conn, &session.id)?;
    if read.native_file.is_none()
        && existing.iter().any(|t| t.status == turns::COMPLETED)
    {
        return Err(anyhow::anyhow!(
            "原生会话文件缺失（会话 {} 有已完成轮次但索引/文件不存在）",
            session.id
        ));
    }
    Ok(read.messages)
}
/// 合并原生正文与未提交 queued 轮次；legacy 会话只读 messages。
pub fn history(conn: &Connection, session_id: &str) -> anyhow::Result<PiHistory> {
    let session = sessions::get(conn, session_id)?;
    let agent = crate::domain::agents::get(conn, &session.agent_id)?;
    let msgs = if agent.kind == "pi" {
        native_messages(conn, &session)?
    } else {
        messages::list_by_session(conn, session_id)?
            .into_iter()
            .map(|m| PiMessage {
                id: m.id.clone(),
                role: m.role.clone(),
                content: m.content.clone(),
                created_at: m.created_at.clone(),
                turn_id: None,
                state: m.status.unwrap_or_else(|| "done".into()),
            })
            .collect()
    };
    let turns_list = turns::list_by_session(conn, session_id)?;
    let native_turn_ids: std::collections::HashSet<String> = msgs
        .iter()
        .filter_map(|m| m.turn_id.clone())
        .collect();
    // 尚未进入原生文件的输入（queued/启动前中断/取消/失败）单独展示；缺文件/哈希不符
    // 必须显式报错，不能以空白消息冒充历史。
    let mut pending: Vec<(i64, PiMessage)> = Vec::new();
    for t in &turns_list {
        if t.status == turns::COMPLETED || native_turn_ids.contains(&t.id) {
            continue;
        }
        let text = turns::read_input(conn, t).map_err(|e| {
            anyhow::anyhow!(
                "轮次 {} 的输入文件缺失/损坏，历史无法完整显示：{e:#}",
                t.id
            )
        })?;
        pending.push((
            t.seq,
            PiMessage {
                id: format!("queue:{}", t.id),
                role: "user".into(),
                content: text,
                created_at: t.created_at.clone(),
                turn_id: Some(t.id.clone()),
                state: t.status.clone(),
            },
        ));
    }
    pending.sort_by_key(|(seq, _)| *seq);
    let seq_of: std::collections::HashMap<&str, i64> =
        turns_list.iter().map(|t| (t.id.as_str(), t.seq)).collect();
    let mut pending_iter = pending.into_iter().peekable();
    let mut merged: Vec<PiMessage> = Vec::new();
    for m in msgs {
        if let Some(tid) = m.turn_id.as_deref() {
            let current_seq = seq_of.get(tid).copied().unwrap_or(i64::MAX);
            while let Some((seq, _)) = pending_iter.peek() {
                if *seq < current_seq {
                    if let Some((_, q)) = pending_iter.next() {
                        merged.push(q);
                    }
                } else {
                    break;
                }
            }
        }
        merged.push(m);
    }
    for (_, q) in pending_iter {
        merged.push(q);
    }
    // 正在生成的文本：稳定 stream:<turn> 身份，状态 streaming；不写入原生文件/不参与导出。
    for p in crate::pi::stream::snapshot(session_id) {
        if let Some(t) = turns_list.iter().find(|t| t.id == p.turn_id) {
            if !matches!(t.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
                continue;
            }
        } else {
            continue;
        }
        merged.push(PiMessage {
            id: format!("stream:{}", p.turn_id),
            role: "assistant".into(),
            content: if p.truncated {
                format!("{}…\n（流式预览已截断；完整原文以原生会话文件为准）", p.content)
            } else {
                p.content
            },
            created_at: p.updated_at,
            turn_id: Some(p.turn_id),
            state: "streaming".into(),
        });
    }
    let msgs = merged;
    let scopes = grants::active_scopes(conn, session_id)?;
    let pending = approvals::pending_for_session(conn, session_id)?;
    let mut pending_dto = Vec::new();
    for a in &pending {
        pending_dto.push(approvals::to_dto(conn, a)?);
    }
    let unrecovered_executions = crate::pi::executions::list_unrecovered(conn, session_id)?
        .into_iter()
        .map(|e| crate::domain::model::PiExecutionRecovery {
            id: e.id,
            turn_id: e.turn_id,
            tool_name: e.tool_name,
            status: e.status,
            error: e.error,
            created_at: e.created_at,
        })
        .collect();
    Ok(PiHistory {
        session: session_summary(conn, &session),
        messages: msgs,
        turns: turns::infos(conn, session_id)?,
        grant: PiGrant {
            active: !scopes.is_empty(),
            scopes,
        },
        pending_approvals: pending_dto,
        unrecovered_executions,
    })
}

fn summary_from_history(h: &PiHistory) -> String {
    let body = h
        .messages
        .iter()
        .filter(|m| !m.content.trim().is_empty() && m.role != "tool")
        .map(|m| m.content.clone())
        .collect::<Vec<_>>()
        .join("\n");
    let head: String = body.chars().take(500).collect();
    format!(
        "[{} · Pi 会话归档]\n{}\n—— 会话 ID: {}；全文见原生会话文件 {}\n",
        h.session.agent_name,
        head,
        h.session.session.id,
        h.session
            .session
            .native_session_ref
            .as_deref()
            .unwrap_or("（Pi 管理目录）")
    )
}

/// 归档：有运行/排队轮次时要求 `stop_confirmed=true`；确认后停止当前、取消本会话排队、
/// 撤权、取消待审批，并只追加一次 B 摘要（确定性 report_sections.id + CAS）。
pub fn archive_session(
    conn: &Connection,
    session_id: &str,
    stop_confirmed: bool,
) -> anyhow::Result<crate::domain::model::Session> {
    let session = sessions::get(conn, session_id)?;
    let _archive_reservation = ArchiveReservation::new(conn, session_id)?;
    let active: Vec<_> = turns::list_by_session(conn, session_id)?
        .into_iter()
        .filter(|t| {
            matches!(
                t.status.as_str(),
                turns::QUEUED | turns::RUNNING | turns::AWAITING_APPROVAL
            )
        })
        .collect();
    if !active.is_empty() && !stop_confirmed {
        return Err(crate::domain::validation(
            "会话仍有运行/排队/等审批轮次；归档需显式 stop_confirmed=true",
        ));
    }
    if session.status == "archived" {
        return Ok(session);
    }
    let agent = crate::domain::agents::get(conn, &session.agent_id)?;
    if agent.kind != "pi" {
        // legacy 只读：沿用既有归档摘要规则（仍由本命令触发一次）
        let s = sessions::archive(conn, session_id)?;
        crate::agents::scheduler::feed_session_summary(conn, &s);
        return Ok(s);
    }

    // 先停止 Node 当前轮，再读历史/做事务；读取失败不得归档成空摘要。
    if stop_confirmed {
        // awaiting_approval 的 SDK prompt 仍挂在 Node 等 tool_result，必须 abort 让 handle settle。
        let live: Vec<_> = active
            .iter()
            .filter(|t| matches!(t.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL))
            .cloned()
            .collect();
        for t in live {
            if let Some(host) = crate::pi::manager::global().get(&session.agent_id) {
                // 等 Node abort 应答：SDK finalize 后才返回，避免事务后仍写 native。
                host.abort_turn_confirmed(&session.id, &t.id, std::time::Duration::from_secs(20))?;
                host.end_turn(&session.id, &t.id);
            }
        }
    }

    // 损坏/缺失原生内容时显式失败，不能用空历史生成一次“成功”归档摘要。
    let h = history(conn, session_id)?;
    let summary = summary_from_history(&h);
    let today = db::today();
    let applied = crate::domain::with_immediate_tx(conn, |tx| {
        let mut active_now: Vec<_> = turns::list_by_session(tx, session_id)?
            .into_iter()
            .filter(|t| {
                matches!(
                    t.status.as_str(),
                    turns::QUEUED | turns::RUNNING | turns::AWAITING_APPROVAL
                )
            })
            .collect();
        active_now.sort_by_key(|t| t.seq);
        for t in &active_now {
            match t.status.as_str() {
                turns::RUNNING => {
                    if !turns::finish(tx, &t.id, turns::ABORTED, Some("会话归档，停止当前轮次"))?
                        && turns::get(tx, &t.id)?.status == turns::RUNNING
                    {
                        return Err(crate::domain::validation("停止运行轮次 CAS 失败"));
                    }
                }
                turns::AWAITING_APPROVAL => {
                    if let Some(a) = approvals::pending_for_turn(tx, &t.id)? {
                        approvals::cancel(tx, &a.id)?;
                    }
                    if !turns::finish(
                        tx,
                        &t.id,
                        turns::ABORTED,
                        Some("会话归档，取消待审批轮次"),
                    )? && turns::get(tx, &t.id)?.status == turns::AWAITING_APPROVAL
                    {
                        return Err(crate::domain::validation("取消待审批轮次 CAS 失败"));
                    }
                }
                _ => {}
            }
        }
        turns::cancel_queued_for_session(tx, session_id, "会话归档，取消本会话排队")?;
        approvals::cancel_for_session(tx, session_id)?;
        crate::pi::executions::cancel_for_session(tx, session_id, "会话归档")?;
        // 业务任务终态 + 撤权同事务；已终态允许幂等，但仍在活动态却 CAS 失败必须报错。
        for t in turns::list_by_session(tx, session_id)? {
            if let Some(task_id) = &t.task_id {
                let ok = crate::domain::agent_tasks::finalize_pi_task(
                    tx,
                    task_id,
                    "cancelled",
                    None,
                    Some("执行会话归档"),
                )?;
                let ok2 = if !ok {
                    crate::domain::agent_tasks::fail_pi_task_from_active(
                        tx,
                        task_id,
                        "cancelled",
                        "执行会话归档",
                    )?
                } else {
                    false
                };
                if !ok && !ok2 {
                    let cur = crate::domain::agent_tasks::get(tx, task_id)?;
                    if matches!(
                        cur.status.as_str(),
                        "queued" | "awaiting_approval" | "running"
                    ) {
                        return Err(crate::domain::validation(format!(
                            "任务 {task_id} 取消 CAS 失败，归档事务回滚"
                        )));
                    }
                }
                crate::pi::dispatch::revoke_task_grant(tx, task_id)?;
            }
        }
        let (s, applied) = sessions::archive_with_summary(tx, session_id, &summary)?;
        if applied {
            grants::revoke_all(tx, session_id)?;
            // 一次性 B 摘要：确定性 id 保证重复/并发归档只有一份
            tx.execute(
                "INSERT OR IGNORE INTO report_sections
                   (id, period_type, period_key, content, source, created_at, updated_at)
                 VALUES (?1, 'day', ?2, ?3, 'ai', ?4, ?4)",
                rusqlite::params![
                    format!("pi-archive-{session_id}"),
                    today,
                    summary,
                    db::now_ts()
                ],
            )?;
        }
        Ok((s, applied))
    })?;
    for t in turns::list_by_session(conn, session_id)? {
        crate::pi::stream::finish(&t.id);
    }
    Ok(applied.0)
}

/// 导出（绑定 session id / 原生 message id；保留出处）。返回文件路径。
/// 只含已持久原文（原生/legacy messages）的历史；导出/转待办只允许这个集合。
fn persisted_history(conn: &Connection, session_id: &str) -> anyhow::Result<PiHistory> {
    let session = sessions::get(conn, session_id)?;
    let agent = crate::domain::agents::get(conn, &session.agent_id)?;
    let msgs = if agent.kind == "pi" {
        native_messages(conn, &session)?
    } else {
        messages::list_by_session(conn, session_id)?
            .into_iter()
            .map(|m| PiMessage {
                id: m.id.clone(),
                role: m.role.clone(),
                content: m.content.clone(),
                created_at: m.created_at.clone(),
                turn_id: None,
                state: m.status.unwrap_or_else(|| "done".into()),
            })
            .collect()
    };
    let scopes = grants::active_scopes(conn, session_id)?;
    Ok(PiHistory {
        session: session_summary(conn, &session),
        messages: msgs,
        turns: turns::infos(conn, session_id)?,
        grant: PiGrant {
            active: !scopes.is_empty(),
            scopes,
        },
        pending_approvals: vec![],
        unrecovered_executions: vec![],
    })
}
pub fn export_session(conn: &Connection, session_id: &str) -> anyhow::Result<String> {
    let h = persisted_history(conn, session_id)?;
    let root = crate::export::markdown::export_root(conn).join("pi-sessions");
    std::fs::create_dir_all(&root)?;
    let safe = session_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect::<String>();
    let path = root.join(format!("{safe}-{}.md", db::now_ts().replace([' ', ':'], "-")));
    let mut md = format!(
        "# Pi 会话导出\n\n- session_id: `{}`\n- agent: {}（{}）\n- project_id: {}\n- 状态: {}\n- 导出时间: {}\n\n",
        h.session.session.id,
        h.session.agent_name,
        h.session.runtime_kind,
        h.session.session.project_id.as_deref().unwrap_or("—"),
        h.session.session.status,
        db::now_ts()
    );
    for m in &h.messages {
        md.push_str(&format!(
            "## {} · {} · `{}`{}\n\n{}\n\n",
            m.created_at,
            m.role,
            m.id,
            m.turn_id
                .as_deref()
                .map(|t| format!(" · turn `{t}`"))
                .unwrap_or_default(),
            m.content
        ));
    }
    md.push_str("\n## 轮次\n\n");
    for t in &h.turns {
        md.push_str(&format!("- `{}` {} {}\n", t.id, t.status, t.error.clone().unwrap_or_default()));
    }
    std::fs::write(&path, md)?;
    Ok(path.display().to_string())
}

/// 消息 → 新待办：项目继承、正文完整可核查、来源指针保留。
pub fn message_to_todo(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    title: &str,
) -> anyhow::Result<crate::domain::model::Todo> {
    if message_id.starts_with("stream:") || message_id.starts_with("queue:") {
        return Err(crate::domain::validation(
            "该消息尚未保存为原生完整原文，不能直接转为待办；请等待轮次结束",
        ));
    }
    let h = persisted_history(conn, session_id)?;
    let msg = h
        .messages
        .iter()
        .find(|m| m.id == message_id)
        .ok_or_else(|| crate::domain::validation(format!("消息不存在: {message_id}")))?;
    let title = title.trim();
    if title.is_empty() {
        return Err(crate::domain::validation("待办标题不能为空"));
    }
    let note = format!(
        "来源：会话 {} 消息 {}\n\n{}",
        session_id, message_id, msg.content
    );
    todos::create(
        &crate::db::context(conn),
        &todos::NewTodo {
            title: title.to_string(),
            note: Some(note),
            project_id: h.session.session.project_id.clone(),
            session_id: Some(session_id.to_string()),
            ..Default::default()
        },
    )
}

/// 入队一条 chat 轮次；返回 turn id + status。
pub fn send_message(conn: &Connection, session_id: &str, text: &str) -> anyhow::Result<PiSendResult> {
    if crate::pi::executions::unrecovered_for_session(conn, session_id)? > 0 {
        return Err(crate::domain::validation(
            "该会话存在未恢复的工具执行（已提交/不明/旧审批）；请先在 GUI 核对恢复收据，不能直接继续",
        ));
    }
    let t = turns::enqueue(conn, session_id, text, "chat", None)?;
    Ok(PiSendResult { turn_id: t.id, status: t.status })
}

/// 手动继续：只重试“没有执行台账”的中断/取消/失败输入。
/// 任何 succeeded/uncertain/running 都拒绝裸重发；已提交成功结果必须走恢复收据，不得当未执行。
pub fn resume_turn_as_new(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<PiSendResult> {
    let old = turns::get(conn, turn_id)?;
    if old.session_id != session_id {
        return Err(crate::domain::validation("轮次不属于该会话"));
    }
    if !matches!(
        old.status.as_str(),
        turns::INTERRUPTED | turns::ABORTED | turns::ERROR
    ) {
        return Err(crate::domain::validation("只有中断/取消/失败的轮次可以手动继续"));
    }
    if old.kind == "task" {
        return Err(crate::domain::validation(
            "业务任务中断需重新派发审批；不能直接续跑",
        ));
    }
    let execs = crate::pi::executions::list_by_turn(conn, turn_id)?;
    if execs.iter().any(|e| {
        matches!(
            e.status.as_str(),
            crate::pi::executions::SUCCEEDED
                | crate::pi::executions::UNCERTAIN
                | crate::pi::executions::RUNNING
                | crate::pi::executions::AWAITING_APPROVAL
        )
    }) {
        return Err(crate::domain::validation(
            "该轮已有已提交/未决工具执行，不能裸重发原输入；请核对执行台账并生成恢复收据",
        ));
    }
    if crate::pi::executions::unrecovered_for_session(conn, session_id)? > 0 {
        return Err(crate::domain::validation(
            "该会话仍有其他未恢复执行，先核对后再继续",
        ));
    }
    let text = turns::read_input(conn, &old)?;
    let t = turns::enqueue(conn, session_id, &text, "chat", None)?;
    Ok(PiSendResult { turn_id: t.id, status: t.status })
}

/// 任务（Pi 执行会话）摘要入口，供审批卡/诊断。
pub fn task_summary(_conn: &Connection, task: &AgentTask) -> Value {
    json!({
        "task_id": task.id,
        "status": task.status,
        "agent_id": task.agent_id,
        "execution_session_id": task.execution_session_id,
        "source_session_id": task.session_id,
        "prompt": task.prompt,
        "scopes": serde_json::from_str::<Value>(&task.scopes_json).unwrap_or_else(|_| json!([])),
    })
}

pub fn export_path_root(conn: &Connection) -> PathBuf {
    crate::export::markdown::export_root(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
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
        let sid = sessions::create(
            &conn,
            &sessions::NewSession {
                agent_id: agent.id,
                first_message: Some("历史会话".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        (conn, sid)
    }

    #[test]
    fn archive_is_once_and_requires_confirmation_with_active_turn() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "排队中", "chat", None).unwrap();
        assert!(archive_session(&conn, &sid, false).is_err());
        // 未运行/未审批的 queued 也要求确认（归档会取消排队）
        let s = archive_session(&conn, &sid, true).unwrap();
        assert_eq!(s.status, "archived");
        assert!(s.summary.unwrap().contains("Pi 会话归档"));
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM report_sections WHERE id=?1",
                [format!("pi-archive-{sid}")],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        // 重复归档：不再追加摘要
        archive_session(&conn, &sid, true).unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM report_sections WHERE id=?1",
                [format!("pi-archive-{sid}")],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(turns::get(&conn, &t.id).unwrap().status, turns::ABORTED);
        // 授权撤清
        assert!(grants::active_scopes(&conn, &sid).unwrap().is_empty());
    }

    #[test]
    fn resume_creates_new_turn_without_replaying_tool() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "继续这个", "chat", None).unwrap();
        turns::claim(&conn, &t.id).unwrap();
        turns::finish(&conn, &t.id, turns::INTERRUPTED, Some("restart")).unwrap();
        let r = resume_turn_as_new(&conn, &sid, &t.id).unwrap();
        assert_ne!(r.turn_id, t.id);
        let new_turn = turns::get(&conn, &r.turn_id).unwrap();
        assert_eq!(turns::read_input(&conn, &new_turn).unwrap(), "继续这个");
        assert!(crate::pi::executions::get_by_call(&conn, &sid, &t.id, "call").unwrap().is_none());
    }

    fn write_native(conn: &Connection, sid: &str) -> crate::pi::paths::AgentPaths {
        let s = sessions::get(conn, sid).unwrap();
        let paths = crate::pi::paths::agent_paths(&s.agent_id).unwrap();
        paths.ensure_dirs().unwrap();
        let name = format!("2026-10-21T00-00-00-000Z_{sid}.jsonl");
        let text = format!(
            "{{\"type\":\"session\",\"version\":3,\"id\":\"{sid}\"}}\n\
             {{\"type\":\"message\",\"id\":\"e1\",\"parentId\":null,\"timestamp\":\"2026-10-21T00:00:01Z\",\"message\":{{\"role\":\"user\",\"content\":\"待办来源正文\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"e2\",\"parentId\":\"e1\",\"timestamp\":\"2026-10-21T00:00:02Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"回答\"}}]}}}}\n"
        );
        std::fs::write(paths.session_dir.join(&name), text).unwrap();
        sessions::set_native_ref(conn, sid, Some(&name)).unwrap();
        paths
    }

    #[test]
    fn message_id_is_bound_and_todo_keeps_provenance() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        write_native(&conn, &sid);
        let h = history(&conn, &sid).unwrap();
        let msg = h.messages.iter().find(|m| m.id == "e1").unwrap();
        let td = message_to_todo(&conn, &sid, &msg.id, "从消息建待办").unwrap();
        assert_eq!(td.session_id.as_deref(), Some(sid.as_str()));
        assert!(td.note.contains("e1"));
        assert!(td.note.contains("待办来源正文"));
        // 停用 agent / 无凭据也不影响只读历史与导出
        let s = sessions::get(&conn, &sid).unwrap();
        crate::domain::agents::set_enabled(&conn, &s.agent_id, false).unwrap();
        assert!(history(&conn, &sid)
            .unwrap()
            .messages
            .iter()
            .any(|m| m.id == "e1"));
        let tmp = tempfile::TempDir::new().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('export_dir', ?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        let export_path = export_session(&conn, &sid).unwrap();
        assert!(std::fs::read_to_string(export_path).unwrap().contains("e1"));
        // 未保存的 queue/stream 预览不能转待办
        assert!(message_to_todo(&conn, &sid, "queue:t1", "x").is_err());
        assert!(message_to_todo(&conn, &sid, "stream:t1", "x").is_err());
    }
    #[test]
    fn streaming_preview_is_visible_but_never_persisted() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "生成中", "chat", None).unwrap();
        turns::claim(&conn, &t.id).unwrap();
        crate::pi::stream::delta(&sid, &t.id, "半句");
        let h = history(&conn, &sid).unwrap();
        let preview = h
            .messages
            .iter()
            .find(|m| m.id == format!("stream:{}", t.id))
            .expect("运行中应有 streaming 预览");
        assert_eq!(preview.content, "半句");
        assert_eq!(preview.state, "streaming");
        assert!(message_to_todo(&conn, &sid, &preview.id, "x").is_err());
        // 终态清除后预览消失
        crate::pi::stream::clear(&t.id);
        turns::finish(&conn, &t.id, turns::ABORTED, Some("cancel")).unwrap();
        assert!(!history(&conn, &sid)
            .unwrap()
            .messages
            .iter()
            .any(|m| m.id.starts_with("stream:")));
    }

    #[test]
    fn archive_reservation_blocks_claims_and_clears() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        {
            let _r = ArchiveReservation::new(&conn, &sid).unwrap();
            assert!(is_archiving(&conn, &sid));
        }
        assert!(!is_archiving(&conn, &sid));
    }
    #[test]
    fn native_turn_markers_and_cancelled_queue_keep_order_and_identity() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t1 = turns::enqueue(&conn, &sid, "同一句", "chat", None).unwrap();
        turns::claim(&conn, &t1.id).unwrap();
        turns::finish(&conn, &t1.id, turns::COMPLETED, None).unwrap();
        let t2 = turns::enqueue(&conn, &sid, "被取消的排队", "chat", None).unwrap();
        turns::cancel(&conn, &sid, &t2.id, "cancel").unwrap();
        let t3 = turns::enqueue(&conn, &sid, "同一句", "chat", None).unwrap();
        turns::claim(&conn, &t3.id).unwrap();
        turns::finish(&conn, &t3.id, turns::COMPLETED, None).unwrap();
        let t1_id = t1.id.clone();
        let t3_id = t3.id.clone();
        let s = sessions::get(&conn, &sid).unwrap();
        let paths = crate::pi::paths::agent_paths(&s.agent_id).unwrap();
        paths.ensure_dirs().unwrap();
        let name = format!("2026-10-21T00-00-00-000Z_{sid}.jsonl");
        let text = format!(
            "{{\"type\":\"session\",\"version\":3,\"id\":\"{sid}\"}}\n\
             {{\"type\":\"custom\",\"id\":\"m1\",\"parentId\":null,\"customType\":\"workbench.turn\",\"data\":{{\"turn_id\":\"{t1}\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"u1\",\"parentId\":\"m1\",\"timestamp\":\"2026-10-21T00:00:01Z\",\"message\":{{\"role\":\"user\",\"content\":\"同一句\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"a1\",\"parentId\":\"u1\",\"timestamp\":\"2026-10-21T00:00:02Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"答一\"}}]}}}}\n\
             {{\"type\":\"custom\",\"id\":\"m3\",\"parentId\":\"a1\",\"customType\":\"workbench.turn\",\"data\":{{\"turn_id\":\"{t3}\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"u3\",\"parentId\":\"m3\",\"timestamp\":\"2026-10-21T00:00:03Z\",\"message\":{{\"role\":\"user\",\"content\":\"同一句\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"a3\",\"parentId\":\"u3\",\"timestamp\":\"2026-10-21T00:00:04Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"答三\"}}]}}}}\n",
            t1 = t1_id,
            t3 = t3_id
        );
        std::fs::write(paths.session_dir.join(&name), text).unwrap();
        sessions::set_native_ref(&conn, &sid, Some(&name)).unwrap();
        let h = history(&conn, &sid).unwrap();
        let qid = format!("queue:{}", t2.id);
        let ids: Vec<&str> = h.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["u1", "a1", qid.as_str(), "u3", "a3"]);
        assert_eq!(
            h.messages[0].turn_id.as_deref(),
            Some(t1_id.as_str())
        );
        assert_eq!(
            h.messages[4].turn_id.as_deref(),
            Some(t3_id.as_str())
        );
        assert_eq!(h.messages[2].content, "被取消的排队");
        assert_eq!(h.messages[2].state, turns::ABORTED);
    }

    #[test]
    fn resume_refuses_committed_or_uncertain_execution() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "已提交写", "chat", None).unwrap();
        turns::claim(&conn, &t.id).unwrap();
        turns::finish(&conn, &t.id, turns::INTERRUPTED, Some("crash")).unwrap();
        let exec = crate::pi::executions::begin(
            &conn,
            crate::pi::executions::NewExecution {
                session_id: &sid,
                turn_id: &t.id,
                call_id: "call-1",
                tool_name: "workbench_create_todo",
                args_json: "{}".into(),
                args_sha256: "x".into(),
                status: crate::pi::executions::RUNNING,
                approval_id: None,
            },
        )
        .unwrap()
        .0;
        assert!(crate::pi::executions::finish(
            &conn,
            &exec.id,
            crate::pi::executions::SUCCEEDED,
            Some("{\"ok\":true}"),
            None,
        )
        .unwrap());
        let err = resume_turn_as_new(&conn, &sid, &t.id).unwrap_err().to_string();
        assert!(err.contains("不能裸重发"), "{err}");
        let err2 = send_message(&conn, &sid, "绕过继续").unwrap_err().to_string();
        assert!(err2.contains("未恢复"), "{err2}");
        let h = history(&conn, &sid).unwrap();
        assert_eq!(h.unrecovered_executions.len(), 1);
        assert_eq!(h.unrecovered_executions[0].status, "succeeded");
        assert_eq!(turns::list_by_session(&conn, &sid).unwrap().len(), 1);
    }

    #[test]
    fn missing_queue_input_is_visible_not_blank() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "丢了输入", "chat", None).unwrap();
        let s = sessions::get(&conn, &sid).unwrap();
        let paths = crate::pi::paths::agent_paths(&s.agent_id).unwrap();
        paths.ensure_dirs().unwrap();
        std::fs::remove_file(paths.queue_file(&t.id)).unwrap();
        let err = history(&conn, &sid).unwrap_err().to_string();
        assert!(err.contains("输入文件缺失/损坏"), "{err}");
    }

    #[test]
    fn interrupted_queued_input_still_visible_after_restart() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        let t = turns::enqueue(&conn, &sid, "重启前未送", "chat", None).unwrap();
        turns::cancel(&conn, &sid, &t.id, "process restart").unwrap();
        let h = history(&conn, &sid).unwrap();
        let q = h
            .messages
            .iter()
            .find(|m| m.id == format!("queue:{}", t.id))
            .expect("中断输入必须仍可见");
        assert_eq!(q.content, "重启前未送");
        assert_eq!(q.state, turns::ABORTED);
    }

    #[test]
    fn export_binds_session_and_message_ids() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (conn, sid) = setup();
        write_native(&conn, &sid);
        let tmp = tempfile::TempDir::new().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('export_dir', ?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        let path = export_session(&conn, &sid).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&sid));
        assert!(text.contains("`e1`"));
        assert!(text.contains("待办来源正文"));
        assert!(!text.contains("queue:"), "导出不得包含未保存队列预览");
    }
}
