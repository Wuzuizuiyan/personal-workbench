//! Pi 单许可调度器：GUI 对话与业务任务共用一个模型执行许可，严格按 `pi_turns.seq` FIFO。
//!
//! 关键契约：
//! - 等待审批时持久化请求并**让出**许可（函数返回），Node 会话保持挂起；
//! - 批准后再次取得许可才回 `tool_result`，不会同时跑两个模型；
//! - 取消/归档/重启后的迟到事件按 turn_id 过滤，终态写入全部 CAS；
//! - 重启只把 running/awaiting 轮次标 interrupted，不自动重发 prompt/工具。

use crate::db;
use crate::domain::model::AgentTask;
use crate::domain::{agent_tasks, agents, sessions};
use crate::pi::executions::Execution;
use crate::pi::host::Host;
use crate::pi::turns::{self, PiTurn};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct PiScheduler {
    db_path: PathBuf,
    /// 唯一模型执行许可（进程内单 worker 的显式凭证；审批等待时必须释放）。
    permit: Arc<Mutex<()>>,
    stop: Arc<AtomicBool>,
}

impl PiScheduler {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            permit: Arc::new(Mutex::new(())),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// 启动线程：先在 owner 上下文同步完成重启收敛；失败返回 Err，不进入 worker。
    pub fn start(self) -> anyhow::Result<std::thread::JoinHandle<()>> {
        {
            let conn = db::connect(&self.db_path)?;
            startup_interrupt(&conn)?;
        }
        std::thread::Builder::new()
            .name("pi-scheduler".into())
            .spawn(move || {
                while !self.stop.load(Ordering::Relaxed) {
                    let busy = match db::connect(&self.db_path) {
                        Ok(conn) => match self.run_once(&conn) {
                            Ok(v) => v,
                            Err(e) => {
                                crate::log_line(&format!("[pi-sched] tick 失败: {e:#}"));
                                false
                            }
                        },
                        Err(e) => {
                            crate::log_line(&format!("[pi-sched] 打开数据库失败: {e:#}"));
                            false
                        }
                    };
                    if !busy {
                        std::thread::sleep(Duration::from_millis(150));
                    }
                }
            })
            .map_err(|e| anyhow::anyhow!("启动 Pi scheduler 线程失败: {e}"))
    }

    /// 跑一轮；返回 true = 处理了某个轮次（调用方立即继续下一轮）。
    fn abort_cancelled_hosts(&self, conn: &Connection) -> anyhow::Result<()> {
        // pending：等审批轮次（active_turn 已释放）；active：正在跑的模型/慢网络。
        let pending: Vec<(String, Arc<Host>)> = pending_hosts()
            .lock()
            .map(|g| g.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        for (tid, host) in pending {
            if let Ok(t) = turns::get(conn, &tid) {
                if !matches!(t.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
                    match host.abort_turn_confirmed(&t.session_id, &tid, Duration::from_secs(20)) {
                        Ok(_) => {
                            // 只有 SDK abort 应答后才释放 native lease/remove pending。
                            host.end_turn(&t.session_id, &tid);
                            if let Ok(mut g) = pending_hosts().lock() {
                                g.remove(&tid);
                            }
                        }
                        Err(e) => {
                            // 保留 lease 与 pending，maintenance 会继续等待；错误可见。
                            crate::log_line(&format!(
                                "[pi-sched] 取消 pending 轮次 {tid} abort 未确认: {e:#}"
                            ));
                        }
                    }
                }
            }
        }
        for host in crate::pi::manager::global().active_hosts() {
            for (sid, tid) in host.active_turns() {
                if let Ok(t) = turns::get(conn, &tid) {
                    if !matches!(t.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
                        match host.abort_turn_confirmed(&sid, &tid, Duration::from_secs(20)) {
                            Ok(_) => host.end_turn(&sid, &tid),
                            Err(e) => crate::log_line(&format!(
                                "[pi-sched] 取消运行轮次 {tid} abort 未确认: {e:#}"
                            )),
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn sync_recovery_terminal(
        &self,
        conn: &Connection,
        adapter: &crate::pi::recovery_host::HostRecovery<'_>,
        batch: &crate::pi::recovery::RecoveryBatch,
    ) -> anyhow::Result<()> {
        let now = turns::get(conn, &batch.turn_id)?;
        if !matches!(now.status.as_str(), turns::INTERRUPTED | turns::ERROR) {
            return Ok(());
        }
        use crate::pi::recovery::RecoveryHost;
        let state = match adapter.get_turn_state(&batch.session_id, &batch.turn_id) {
            Ok(s) => s,
            Err(_) => return Ok(()),
        };
        let mapped = match state.status.as_str() {
            "completed" => turns::COMPLETED,
            "aborted" => turns::ABORTED,
            "error" => turns::ERROR,
            _ => return Ok(()),
        };
        let n = conn.execute(
            "UPDATE pi_turns SET status=?2, error=NULL, finished_at=?3, updated_at=?3
              WHERE id=?1 AND status IN ('interrupted','error')",
            rusqlite::params![batch.turn_id, mapped, db::now_ts()],
        )?;
        if n == 0 {
            return Ok(());
        }
        if let Some(task_id) = &now.task_id {
            let task_status = match mapped {
                turns::COMPLETED => "done",
                turns::ABORTED => "cancelled",
                _ => "failed",
            };
            let now_ts = db::now_ts();
            conn.execute(
                "UPDATE agent_tasks
                    SET status=?2, error=?3, finished_at=?4, updated_at=?4
                  WHERE id=?1 AND status IN ('interrupted','running')",
                rusqlite::params![
                    task_id,
                    task_status,
                    if task_status == "done" { None } else { Some(task_status) },
                    now_ts
                ],
            )?;
            let _ = crate::pi::dispatch::revoke_task_grant(conn, task_id)?;
        }
        Ok(())
    }
    fn drive_recovery_once(&self, conn: &Connection) -> anyhow::Result<bool> {
        let Some(pending) = crate::pi::recovery::next_queued_recovery(conn)? else {
            return Ok(false);
        };
        if crate::pi::history::is_archiving(conn, &pending.session_id) {
            return Ok(false);
        }
        let Some(_start_gate) = crate::db::access::try_start_shared(&self.db_path)? else {
            return Ok(false);
        };
        let _guard = self.permit.lock().unwrap();
        let Some(batch) = crate::pi::recovery::next_queued_recovery(conn)? else {
            return Ok(false);
        };
        if batch.id != pending.id {
            return Ok(true);
        }
        let (host, session) = self.host_for(conn, &batch.session_id)?;
        let mut lease = TurnLease::new(&host, &batch.session_id, &batch.turn_id)?;
        if let Err(e) = self.ensure_native_session(conn, &host, &session) {
            drop(lease);
            return Err(e);
        }
        let adapter = crate::pi::recovery_host::HostRecovery { host: &host };
        // 启动短门只保护 claim/lease 建立；之后必须由 active native lease 保护，
        // 不能让维护在长模型/审批期间一直等“启动阶段”。
        drop(_start_gate);
        let result = crate::pi::recovery::drive_recovery(
            conn,
            &batch.id,
            "scheduler",
            &adapter,
        );
        use crate::pi::recovery::RecoveryHost;
        let runtime = adapter.get_turn_state(&batch.session_id, &batch.turn_id);
        let runtime_active = match &runtime {
            Ok(s) => s.active || s.status == "continuing",
            Err(_) => true, // 未知运行时状态不能证明 idle
        };
        if let Err(e) = &result {
            // 任何已触达 recover/continue 的失败都不能仅凭 DB 非 running 释放 lease。
            if runtime_active {
                if let Err(se) = stop_turn(&host, &batch.session_id, &batch.turn_id) {
                    lease.retain();
                    return Err(anyhow::anyhow!(
                        "恢复失败且运行时停止未确认: {e:#}; {se:#}"
                    ));
                }
            }
            drop(lease);
            return Err(anyhow::anyhow!("{e:#}"));
        }
        if runtime_active {
            let mut now = turns::get(conn, &batch.turn_id)?;
            if now.status != turns::RUNNING {
                // 只从 interrupted/error 提升；aborted/归档/终态绝不覆盖。
                let n = conn.execute(
                    "UPDATE pi_turns SET status='running', error=NULL, finished_at=NULL, updated_at=?2
                      WHERE id=?1 AND status IN ('interrupted','error')",
                    rusqlite::params![batch.turn_id, db::now_ts()],
                )?;
                now = turns::get(conn, &batch.turn_id)?;
                if n == 0 && now.status != turns::RUNNING {
                    if let Err(se) = stop_turn(&host, &batch.session_id, &batch.turn_id) {
                        lease.retain();
                        return Err(anyhow::anyhow!(
                            "恢复后运行时仍 active，但 turn 状态 {} 不可提升且停止未确认: {se:#}",
                            now.status
                        ));
                    }
                    drop(lease);
                    return Err(anyhow::anyhow!(
                        "恢复后运行时仍 active，但 turn 状态 {} 已取消/终态；已停止 Node",
                        now.status
                    ));
                }
            }
            lease.disarm();
            let outcome = self.consume(conn, &host, &now, &session);
            self.apply_outcome(conn, &now, outcome)?;
            return Ok(true);
        }
        // 运行时明确 idle/terminal；失败结果也必须先核对，不能只看 DB 非 running。
        self.sync_recovery_terminal(conn, &adapter, &batch)?;
        drop(lease);
        Ok(true)
    }
    pub fn run_once(&self, conn: &Connection) -> anyhow::Result<bool> {
        // 0) 跨进程取消意图：DB 已终态但 Node 仍活跃的 handle 必须 abort。
        self.abort_cancelled_hosts(conn)?;
        // 0.5) 恢复批次必须由持有 permit 的 owner 驱动；GUI 只 enqueue。
        if self.drive_recovery_once(conn)? {
            return Ok(true);
        }
        // 1) 已决议的审批：重新取得许可 → 回 tool_result → 继续读事件
        if let Some(_work) = next_resume(conn)? {
            let _guard = self.permit.lock().unwrap();
            // 双检查：拿到许可后审批可能已被归档/取消
            let still = next_resume(conn)?;
            let Some(work) = still else { return Ok(true) };
            self.resume_tool(conn, work)?;
            return Ok(true);
        }
        // 2) 新 queued 轮次：先拿“启动短门”，维护持有独占启动门时不得 claim。
        //    guard 持有到 claim 完成，避免 check→claim 之间维护插入。
        let Some(_start_gate) = crate::db::access::try_start_shared(&self.db_path)? else {
            return Ok(false);
        };
        let Some(_turn) = turns::next_queued(conn)? else {
            return Ok(false);
        };
        if crate::pi::history::is_archiving(conn, &_turn.session_id) {
            return Ok(false);
        }
        let _guard = self.permit.lock().unwrap();
        // 拿到许可后重新确认（可能被取消/归档）
        let Some(turn) = turns::next_queued(conn)? else { return Ok(true) };
        if crate::pi::history::is_archiving(conn, &turn.session_id) {
            return Ok(false);
        }
        if !turns::claim(conn, &turn.id)? {
            return Ok(true);
        }
        // claim 已落库；后续运行由 active_work 保护，释放启动门让维护可进入阶段 A 等待。
        drop(_start_gate);
        self.start_turn(conn, turn)?;
        Ok(true)
    }

    fn host_for(&self, conn: &Connection, session_id: &str) -> anyhow::Result<(Arc<Host>, crate::domain::model::Session)> {
        let session = sessions::get(conn, session_id)?;
        if session.status != "active" {
            return Err(anyhow::anyhow!("会话已归档"));
        }
        let host = crate::pi::manager::global().ensure(conn, &session.agent_id)?;
        Ok((host, session))
    }

    fn ensure_native_session(
        &self,
        conn: &Connection,
        host: &Host,
        session: &crate::domain::model::Session,
    ) -> anyhow::Result<String> {
        let agent = agents::get(conn, &session.agent_id)?;
        let project = session.project_id.as_deref();
        let system_prompt = crate::pi::tools::system_prompt(conn, &agent.name, project)?;
        let tools: Vec<&str> = crate::pi::tools::TOOLS.to_vec();
        let open = host.call(
            "open_session",
            Some(json!({
                "session_id": session.id,
                "tools": tools,
                "system_prompt": system_prompt,
            })),
            None,
            None,
            Duration::from_secs(30),
        );
        let native_file = match open {
            Ok(v) => v
                .get("native_file")
                .and_then(Value::as_str)
                .map(str::to_string),
            Err(e) if format!("{e:#}").contains("session_not_found") => {
                let created = host.call(
                    "create_session",
                    Some(json!({
                        "session_id": session.id,
                        "tools": tools,
                        "system_prompt": system_prompt,
                    })),
                    None,
                    None,
                    Duration::from_secs(30),
                )?;
                created
                    .get("native_file")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }
            Err(e) => return Err(e),
        };
        if let Some(f) = &native_file {
            sessions::set_native_ref(conn, &session.id, Some(f))?;
        }
        Ok(native_file.unwrap_or_default())
    }

    fn start_turn(&self, conn: &Connection, turn: PiTurn) -> anyhow::Result<()> {
        let outcome = (|| -> anyhow::Result<TurnOutcome> {
            let (host, session) = self.host_for(conn, &turn.session_id)?;
            let mut lease = TurnLease::new(&host, &turn.session_id, &turn.id)?;
            if let Some(task_id) = &turn.task_id {
                if !agent_tasks::start_pi_task(conn, task_id)? {
                    return Err(anyhow::anyhow!("任务已不是排队状态，拒绝启动轮次"));
                }
            }
            if let Err(e) = self.ensure_native_session(conn, &host, &session) {
                let msg = format!("打开原生会话失败: {e:#}");
                if let Err(se) = stop_turn(&host, &turn.session_id, &turn.id) {
                    lease.retain();
                    return Err(anyhow::anyhow!("{msg}; Node 停止未确认: {se:#}"));
                }
                return Ok(TurnOutcome::Settled {
                    status: turns::INTERRUPTED.into(),
                    text: String::new(),
                    error: Some(msg),
                });
            }
            let text = turns::read_input(conn, &turn)?;
            let resp = host.call(
                "prompt",
                Some(json!({"text": text})),
                Some(&turn.session_id),
                Some(&turn.id),
                Duration::from_secs(30),
            );
            match resp {
                Ok(_) => {
                    lease.disarm();
                    self.consume(conn, &host, &turn, &session)
                }
                Err(e) => {
                    let msg = format!("{e:#}");
                    if let Err(se) = stop_turn(&host, &turn.session_id, &turn.id) {
                        lease.retain();
                        return Err(anyhow::anyhow!("prompt 失败且 Node 停止未确认: {e:#}; {se:#}"));
                    }
                    let status = if msg.contains("credential_required") {
                        turns::ERROR
                    } else {
                        turns::INTERRUPTED
                    };
                    Ok(TurnOutcome::Settled { status: status.into(), text: String::new(), error: Some(msg) })
                }
            }
        })();
        self.apply_outcome(conn, &turn, outcome)
    }

    fn resume_tool(&self, conn: &Connection, work: ResumeWork) -> anyhow::Result<()> {
        if let Ok(mut g) = pending_hosts().lock() {
            g.remove(&work.turn.id);
        }
        // CAS 轮次：awaiting → running（只有本次拿到许可的 worker 能推进）
        if !turns::resume(conn, &work.turn.id)? {
            return Ok(());
        }
        let (host, session) = match self.host_for(conn, &work.turn.session_id) {
            Ok(v) => v,
            Err(e) => {
                let msg = format!("恢复审批结果失败: {e:#}");
                for exec in &work.execs {
                    let _ = crate::pi::executions::finish(
                        conn,
                        &exec.id,
                        crate::pi::executions::UNCERTAIN,
                        None,
                        Some(&msg),
                    );
                }
                return self.apply_outcome(
                    conn,
                    &work.turn,
                    Ok(TurnOutcome::Settled { status: turns::INTERRUPTED.into(), text: String::new(), error: Some(msg) }),
                );
            }
        };
        let mut lease = TurnLease::new(&host, &work.turn.session_id, &work.turn.id)?;
        if let Err(e) = self.ensure_native_session(conn, &host, &session) {
            let msg = format!("恢复原生会话失败: {e:#}");
            if let Err(se) = stop_turn(&host, &work.turn.session_id, &work.turn.id) {
                lease.retain();
                return Err(anyhow::anyhow!("{msg}; Node 停止未确认: {se:#}"));
            }
            return self.apply_outcome(
                conn,
                &work.turn,
                Ok(TurnOutcome::Settled { status: turns::INTERRUPTED.into(), text: String::new(), error: Some(msg) }),
            );
        }
        // 多工具并发：全部已决议结果逐一回传，全部回完才恢复模型。
        for exec in &work.execs {
            let (text, details, is_error) = exec_payload(exec);
            let resp = host.call(
                "tool_result",
                Some(json!({"call_id": exec.call_id, "text": text, "is_error": is_error, "details": details})),
                Some(&work.turn.session_id),
                Some(&work.turn.id),
                Duration::from_secs(20),
            );
            if let Err(e) = resp {
                let msg = format!("回传 tool_result 被拒绝/失败（不重试同一副作用）: {e:#}");
                let _ = crate::pi::executions::finish(
                    conn,
                    &exec.id,
                    crate::pi::executions::UNCERTAIN,
                    None,
                    Some(&msg),
                );
                if let Err(se) = stop_turn(&host, &work.turn.session_id, &work.turn.id) {
                    lease.retain();
                    return Err(anyhow::anyhow!("tool_result 失败且 Node 停止未确认: {e:#}; {se:#}"));
                }
                return self.apply_outcome(
                    conn,
                    &work.turn,
                    Ok(TurnOutcome::Settled { status: turns::INTERRUPTED.into(), text: String::new(), error: Some(msg) }),
                );
            }
        }
        lease.disarm();
        let outcome = self.consume(conn, &host, &work.turn, &session);
        self.apply_outcome(conn, &work.turn, outcome)
    }

    fn consume(
        &self,
        conn: &Connection,
        host: &Arc<Host>,
        turn: &PiTurn,
        _session: &crate::domain::model::Session,
    ) -> anyhow::Result<TurnOutcome> {
        let mut active = ActiveTurnGuard { host, sid: &turn.session_id, tid: &turn.id, keep: false };
        let timeout_secs = std::env::var("WORKBENCH_PI_TURN_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(300);
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut text = String::new();
        let mut awaiting = false;
        let outcome = (|| -> anyhow::Result<TurnOutcome> {
        loop {
            // 跨进程取消意图：MCP/GUI 只写 DB，owner 必须在慢网络/无事件/等审批时 abort 真实 Node。
            let cur = turns::get(conn, &turn.id)?;
            if !matches!(cur.status.as_str(), turns::RUNNING | turns::AWAITING_APPROVAL) {
                match host.abort_turn_confirmed(&turn.session_id, &turn.id, Duration::from_secs(20)) {
                    Ok(_) => {
                        return Ok(TurnOutcome::Settled {
                            status: cur.status,
                            text: text.clone(),
                            error: cur.error.or_else(|| Some("轮次已被取消".into())),
                        });
                    }
                    Err(e) => {
                        // 由外层统一 stop_turn：成功则释放，kill/退出失败则保留 lease。
                        return Err(anyhow::anyhow!(
                            "轮次已取消但 Node abort 未确认: {e:#}"
                        ));
                    }
                }
            }
            if self.stop.load(Ordering::Relaxed) {
                stop_turn(host, &turn.session_id, &turn.id)?;
                return Ok(TurnOutcome::Settled {
                    status: turns::INTERRUPTED.into(),
                    text: text.clone(),
                    error: Some("宿主退出，轮次中断".into()),
                });
            }
            if Instant::now() >= deadline {
                stop_turn(host, &turn.session_id, &turn.id)?;
                let msg = "轮次超时，已确认 abort（迟到事件不会覆盖中断终态）";
                return Ok(TurnOutcome::Settled {
                    status: turns::INTERRUPTED.into(),
                    text: text.clone(),
                    error: Some(msg.into()),
                });
            }
            let poll = if awaiting { Duration::from_millis(120) } else { Duration::from_secs(2) };
            let ev = match host.next_event(&turn.session_id, poll) {
                Ok(Some(v)) => v,
                Ok(None) => {
                    if awaiting {
                        if let Ok(mut g) = pending_hosts().lock() {
                            g.insert(turn.id.clone(), host.clone());
                        }
                        active.keep = true;
                        return Ok(TurnOutcome::Awaiting);
                    }
                    continue;
                }
                Err(e) => {
                    stop_turn(host, &turn.session_id, &turn.id)?;
                    return Ok(TurnOutcome::Settled {
                        status: turns::INTERRUPTED.into(),
                        text: text.clone(),
                        error: Some(format!("{e:#}（Node 已确认停止）")),
                    })
                }
            };
            let sid = ev.get("session_id").and_then(Value::as_str).unwrap_or("");
            let tid = ev.get("turn_id").and_then(Value::as_str).unwrap_or("");
            if sid != turn.session_id || tid != turn.id {
                continue; // 旧轮/旧会话迟到事件：丢弃
            }
            match ev.get("event").and_then(Value::as_str).unwrap_or("") {
                "text_delta" => {
                    if let Some(d) = ev.get("delta").and_then(Value::as_str) {
                        text.push_str(d);
                        crate::pi::stream::delta(&turn.session_id, &turn.id, d);
                    }
                }
                "tool_request" => {
                    let call_id = ev.get("call_id").and_then(Value::as_str).unwrap_or("");
                    let name = ev.get("name").and_then(Value::as_str).unwrap_or("");
                    let args = ev.get("args").cloned().unwrap_or_else(|| json!({}));
                    let agent_id = sessions::get(conn, &turn.session_id)?.agent_id;
                    let ctx = crate::pi::tools::ToolCtx {
                        session_id: turn.session_id.clone(),
                        turn_id: turn.id.clone(),
                        agent_id,
                    };
                    match crate::pi::tools::handle_tool_request(conn, &ctx, call_id, name, &args) {
                        Ok(crate::pi::tools::ToolOutcome::AwaitingApproval) => {
                            // 同一助手消息可能有多个并发工具请求：继续短暂收集全部审批，
                            // 不因第一个审批就丢掉后续 tool_request。
                            awaiting = true;
                        }
                        Ok(crate::pi::tools::ToolOutcome::Result(out)) => {
                            self.send_tool_result(conn, host, turn, call_id, &out)?;
                        }
                        Err(e) => {
                            let out = crate::pi::tools::ToolOutput {
                                text: format!("工具执行失败: {e:#}"),
                                details: json!({"error": format!("{e:#}")}),
                                is_error: true,
                            };
                            // 参数/身份拒绝也以工具错误回传，不中断整轮
                            if let Some(exec) = crate::pi::executions::get_by_call(
                                conn,
                                &turn.session_id,
                                &turn.id,
                                call_id,
                            )? {
                                let _ = crate::pi::executions::finish(
                                    conn,
                                    &exec.id,
                                    crate::pi::executions::FAILED,
                                    None,
                                    Some(&out.text),
                                );
                            }
                            self.send_tool_result(conn, host, turn, call_id, &out)?;
                        }
                    }
                }
                "settled" => {
                    let status = ev.get("status").and_then(Value::as_str).unwrap_or("error");
                    let err = ev
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let mapped = match status {
                        "completed" => turns::COMPLETED,
                        "aborted" => turns::ABORTED,
                        _ => turns::ERROR,
                    };
                    return Ok(TurnOutcome::Settled {
                        status: mapped.into(),
                        text: text.clone(),
                        error: err,
                    });
                }
                "runtime_error" => {
                    let msg = ev
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Pi runtime_error")
                        .to_string();
                    return Ok(TurnOutcome::Settled {
                        status: turns::INTERRUPTED.into(),
                        text: text.clone(),
                        error: Some(msg),
                    });
                }
                _ => {}
            }
        }
        })();
        match outcome {
            Ok(TurnOutcome::Awaiting) => Ok(TurnOutcome::Awaiting),
            Ok(TurnOutcome::Settled { status, text: t, error }) => {
                Ok(TurnOutcome::Settled { status, text: t, error })
            }
            Err(e) => match stop_turn(host, &turn.session_id, &turn.id) {
                Ok(()) => Ok(TurnOutcome::Settled {
                    status: turns::INTERRUPTED.into(),
                    text: text.clone(),
                    error: Some(format!("{e:#}（Node 已确认停止）")),
                }),
                Err(se) => {
                    active.keep = true;
                    Err(anyhow::anyhow!("{e:#}; 停止失败，保留 native lease: {se:#}"))
                }
            },
        }
    }

    fn send_tool_result(
        &self,
        conn: &Connection,
        host: &Arc<Host>,
        turn: &PiTurn,
        call_id: &str,
        out: &crate::pi::tools::ToolOutput,
    ) -> anyhow::Result<()> {
        let resp = host.call(
            "tool_result",
            Some(json!({
                "call_id": call_id,
                "text": out.text,
                "is_error": out.is_error,
                "details": out.details,
            })),
            Some(&turn.session_id),
            Some(&turn.id),
            Duration::from_secs(20),
        );
        if let Err(e) = resp {
            let msg = format!("回传工具结果失败: {e:#}");
            if let Some(exec) = crate::pi::executions::get_by_call(conn, &turn.session_id, &turn.id, call_id)? {
                let _ = crate::pi::executions::finish(
                    conn,
                    &exec.id,
                    crate::pi::executions::UNCERTAIN,
                    None,
                    Some(&msg),
                );
            }
            return Err(anyhow::anyhow!(msg));
        }
        Ok(())
    }

    fn apply_outcome(
        &self,
        conn: &Connection,
        turn: &PiTurn,
        outcome: anyhow::Result<TurnOutcome>,
    ) -> anyhow::Result<()> {
        match outcome {
            Ok(TurnOutcome::Awaiting) => Ok(()), // 许可已让出，等待 GUI 审批
            Ok(TurnOutcome::Settled { status, text, error }) => {
                if let Ok(mut g) = pending_hosts().lock() {
                    g.remove(&turn.id);
                }
                // 轮次终态 + 任务终态 + 撤授权同事务：崩溃不会留下「任务已完成但授权仍在」。
                let advanced = crate::domain::with_immediate_tx(conn, |tx| {
                    let advanced = if status == turns::COMPLETED {
                        turns::finish(tx, &turn.id, turns::COMPLETED, None)?
                    } else {
                        turns::finish(tx, &turn.id, &status, error.as_deref())?
                    };
                    if !advanced {
                        return Ok(false);
                    }
                    if let Some(task_id) = &turn.task_id {
                        let task_status = match status.as_str() {
                            turns::COMPLETED => "done",
                            turns::ABORTED => "cancelled",
                            turns::INTERRUPTED => "interrupted",
                            _ => "failed",
                        };
                        let ok = agent_tasks::finalize_pi_task(
                            tx,
                            task_id,
                            task_status,
                            if task_status == "done" { Some(&text) } else { None },
                            error.as_deref(),
                        )?;
                        let ok2 = if !ok && task_status != "done" {
                            agent_tasks::fail_pi_task_from_active(
                                tx,
                                task_id,
                                task_status,
                                error.as_deref().unwrap_or("任务中断"),
                            )?
                        } else {
                            false
                        };
                        if !ok && !ok2 {
                            crate::log_line(&format!(
                                "[pi-sched] 任务 {task_id} 终态 CAS 未生效（可能已被外部取消），仍撤授权"
                            ));
                        }
                        crate::pi::dispatch::revoke_task_grant(tx, task_id)?;
                    }
                    Ok(true)
                })?;
                let _ = advanced;
                crate::pi::stream::finish(&turn.id);
                Ok(())
            }
            Err(e) => {
                if let Ok(mut g) = pending_hosts().lock() {
                    g.remove(&turn.id);
                }
                let msg = format!("{e:#}");
                crate::domain::with_immediate_tx(conn, |tx| {
                    let advanced = turns::finish(tx, &turn.id, turns::INTERRUPTED, Some(&msg))?;
                    if advanced {
                        if let Some(task_id) = &turn.task_id {
                            let ok = agent_tasks::finalize_pi_task(tx, task_id, "interrupted", None, Some(&msg))?;
                            if !ok {
                                let _ = agent_tasks::fail_pi_task_from_active(tx, task_id, "interrupted", &msg)?;
                            }
                            crate::pi::dispatch::revoke_task_grant(tx, task_id)?;
                        }
                    }
                    Ok(())
                })?;
                crate::pi::stream::finish(&turn.id);
                Err(e)
            }
        }
    }
}

/// 停止协议：优先等待 abort 应答（SDK finalize 后返回）；失败则 kill 并确认进程退出。
/// 只有确认停止/退出后才允许释放该轮 native lease。
fn stop_turn(host: &Arc<Host>, sid: &str, tid: &str) -> anyhow::Result<()> {
    match host.abort_turn_confirmed(sid, tid, Duration::from_secs(20)) {
        Ok(_) => Ok(()),
        Err(e) => {
            crate::log_line(&format!("[pi-sched] abort {tid} 未确认，执行 kill: {e:#}"));
            host.clone()
                .shutdown()
                .map_err(|se| anyhow::anyhow!("abort 失败且 kill/退出未确认: {e:#}; {se:#}"))
        }
    }
}
struct TurnLease<'a> {
    host: &'a Host,
    sid: &'a str,
    tid: &'a str,
    armed: bool,
}
impl<'a> TurnLease<'a> {
    fn new(host: &'a Host, sid: &'a str, tid: &'a str) -> anyhow::Result<Self> {
        host.begin_turn(sid, tid)?;
        Ok(Self { host, sid, tid, armed: true })
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
    fn retain(&mut self) {
        self.armed = false;
    }
}
impl Drop for TurnLease<'_> {
    fn drop(&mut self) {
        if self.armed && !std::thread::panicking() {
            self.host.end_turn(self.sid, self.tid);
        }
    }
}
struct ActiveTurnGuard<'a> {
    host: &'a Host,
    sid: &'a str,
    tid: &'a str,
    keep: bool,
}
impl Drop for ActiveTurnGuard<'_> {
    fn drop(&mut self) {
        if !self.keep && !std::thread::panicking() {
            self.host.end_turn(self.sid, self.tid);
        }
    }
}

enum TurnOutcome {
    Awaiting,
    Settled {
        status: String,
        text: String,
        error: Option<String>,
    },
}

struct ResumeWork {
    turn: PiTurn,
    execs: Vec<Execution>,
}

fn exec_payload(e: &Execution) -> (String, Value, bool) {
    let v: Value = e
        .result_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    (
        v.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
        v.get("details").cloned().unwrap_or(Value::Null),
        v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
    )
}

fn next_resume(conn: &Connection) -> anyhow::Result<Option<ResumeWork>> {
    // 只有「本 turn 已无 awaiting_approval 执行，且至少一个已决议」才恢复；
    // 多个并发工具必须全部返回结果后才继续模型。
    let turn_id: Option<String> = conn
        .query_row(
            "SELECT t.id FROM pi_turns t
              WHERE t.deleted=0 AND t.status='awaiting_approval'
                AND EXISTS (SELECT 1 FROM tool_executions e WHERE e.turn_id=t.id
                             AND e.status IN ('succeeded','failed','cancelled'))
                AND NOT EXISTS (SELECT 1 FROM tool_executions e WHERE e.turn_id=t.id
                                 AND e.status='awaiting_approval')
              ORDER BY t.seq LIMIT 1",
            [],
            |r| r.get(0),
        )
        .ok();
    let Some(turn_id) = turn_id else { return Ok(None) };
    let turn = turns::get(conn, &turn_id)?;
    let all = crate::pi::executions::list_by_turn(conn, &turn.id)?;
    let execs: Vec<Execution> = all
        .into_iter()
        .filter(|e| matches!(e.status.as_str(), "succeeded" | "failed" | "cancelled"))
        .collect();
    if execs.is_empty() {
        return Ok(None);
    }
    Ok(Some(ResumeWork { turn, execs }))
}

/// 启动收敛：不自动继续曾运行内容；任务派发审批保留，旧工具审批失效且不产生副作用。
fn startup_interrupt(conn: &Connection) -> anyhow::Result<()> {
    // 崩溃遗留的归档预约必须清理，否则该 session 的 queued 永远不被 claim。
    conn.execute("DELETE FROM settings WHERE key LIKE 'pi.archive.%'", [])?;
    let affected: Vec<PiTurn> = {
        let mut stmt = conn.prepare(
            "SELECT * FROM pi_turns WHERE deleted=0 AND status IN ('running','awaiting_approval')",
        )?;
        let rows = stmt.query_map([], crate::pi::turns::row_to_turn)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let interrupted = turns::interrupt_running(conn, "process restart: interrupted")?;
    // 未开始的 chat/task 轮也不自动跑；保留输入/任务供手动处理。
    let queued = turns::interrupt_queued(conn, "process restart: queued work requires manual continue")?;
    if !queued.is_empty() {
        crate::log_line(&format!("[pi-sched] 重启收敛：{} 个 queued 轮次转 interrupted（不自动续跑）", queued.len()));
    }
    crate::domain::agent_tasks::interrupt_queued_pi_tasks(
        conn,
        "process restart: approved queued task requires manual redispatch",
    )?;
    let n = crate::pi::recovery::mark_restart_recovery_manual(conn)?;
    if n > 0 {
        crate::log_line(&format!("[pi-sched] 重启收敛：{n} 个恢复批次转人工重试"));
    }
    for t in &affected {
        // 旧工具审批不能再执行；任务派发审批（kind=task）不在此列。
        crate::pi::approvals::supersede_for_turn(conn, &t.id, "process restart")?;
        // running 只可能是业务写尚未提交（写+ledger 同事务）→ failed；
        // 旧工具审批从未执行 → cancelled；uncertain 保持原样供核对。
        crate::pi::executions::fail_running_for_turn(conn, &t.id, "process restart before commit")?;
        crate::pi::executions::cancel_awaiting_for_turn(conn, &t.id, "process restart")?;
        if let Some(task_id) = &t.task_id {
            crate::pi::dispatch::revoke_task_grant(conn, task_id)?;
        }
    }
    if !interrupted.is_empty() {
        crate::log_line(&format!(
            "[pi-sched] 重启收敛：{} 个运行中/等审批轮次标 interrupted（任务派发审批保留）",
            interrupted.len()
        ));
    }
    agent_tasks_interrupt_pi_running_impl(conn)?;
    Ok(())
}

/// 供 app 退出时调用：停止调度 + 结束所有 Host。
pub fn shutdown(handle: Option<std::thread::JoinHandle<()>>, stop: Option<Arc<AtomicBool>>) {
    if let Some(s) = stop {
        s.store(true, Ordering::Relaxed);
    }
    if let Some(h) = handle {
        let _ = h.join();
    }
    crate::pi::manager::global().stop_all();
}

static PENDING_HOSTS: std::sync::OnceLock<Mutex<HashMap<String, Arc<Host>>>> =
    std::sync::OnceLock::new();

fn pending_hosts() -> &'static Mutex<HashMap<String, Arc<Host>>> {
    PENDING_HOSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

static GLOBAL_STOP: std::sync::OnceLock<Arc<AtomicBool>> = std::sync::OnceLock::new();
static GLOBAL_JOIN: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static GLOBAL_OWNER: Mutex<Option<crate::db::maintenance::KernelLock>> = Mutex::new(None);

/// GUI setup：先取得跨进程唯一 scheduler owner 锁，只有 owner 才做启动收敛并启动 worker。
/// 非 owner GUI 仍可读写/审批，但不能启动第二个模型 worker。
pub fn start_global(db_path: PathBuf) -> bool {
    let owner = match crate::db::maintenance::acquire_owner_lock(
        &crate::db::maintenance::scheduler_lock_path(&db_path),
        "gui-scheduler",
        "pi-scheduler",
    ) {
        Ok(v) => v,
        Err(e) => {
            crate::log_line(&format!("[pi-sched] 取得 scheduler owner 锁失败: {e:#}"));
            None
        }
    };
    if owner.is_none() {
        crate::log_line("[pi-sched] 另一个 GUI 进程已是 Pi scheduler owner；本进程不启动 worker");
        return false;
    }
    if let Ok(mut g) = GLOBAL_OWNER.lock() {
        *g = owner;
    }
    // 只有 owner 才收敛旧记录；非 owner 在第 650 行前已 return，不会改别人的运行状态。
    let legacy = (|| -> anyhow::Result<()> {
        let c = db::connect(&db_path)?;
        crate::domain::agent_tasks::fail_orphans_excluding_pi(&c, "process restart: interrupted")?;
        crate::domain::messages::fail_orphan_turns(&c, "process restart: interrupted")?;
        Ok(())
    })();
    if let Err(e) = legacy {
        crate::log_line(&format!("[pi-sched] 旧记录收敛失败，不进入 worker: {e:#}"));
        if let Ok(mut g) = GLOBAL_OWNER.lock() {
            *g = None;
        }
        return false;
    }
    let sched = PiScheduler::new(db_path);
    let stop = sched.stop_flag();
    let _ = GLOBAL_STOP.set(stop);
    let handle = match sched.start() {
        Ok(h) => h,
        Err(e) => {
            crate::log_line(&format!("[pi-sched] 启动收敛失败，不进入 worker: {e:#}"));
            if let Ok(mut g) = GLOBAL_OWNER.lock() {
                *g = None;
            }
            return false;
        }
    };
    if let Ok(mut g) = GLOBAL_JOIN.lock() {
        *g = Some(handle);
    }
    true
}

/// app 退出：停 tick → 结束所有 Node（abort 模型）→ join → 释放 owner 锁。
pub fn shutdown_global() {
    if let Some(stop) = GLOBAL_STOP.get() {
        stop.store(true, Ordering::Relaxed);
    }
    crate::pi::manager::global().stop_all();
    let handle = GLOBAL_JOIN.lock().ok().and_then(|mut g| g.take());
    if let Some(h) = handle {
        let _ = h.join();
    }
    if let Ok(mut g) = GLOBAL_OWNER.lock() {
        *g = None;
    }
}

/// 任务侧启动收敛（domain 写入点收敛）：Pi agent 的 running 任务 → interrupted。
pub fn agent_tasks_interrupt_pi_running_impl(conn: &Connection) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT t.id FROM agent_tasks t JOIN agent_roster a ON a.id=t.agent_id
          WHERE t.deleted=0 AND t.status='running' AND a.kind='pi'",
    )?;
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    drop(stmt);
    for id in &ids {
        let n = conn.execute(
            "UPDATE agent_tasks SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
              WHERE id=?1 AND status='running'",
            rusqlite::params![id, "process restart: interrupted", db::now_ts()],
        )?;
        if n > 0 {
            let _ = crate::domain::agent_tasks::append_run_log(conn, id, "interrupted: 重启不自动继续");
            crate::pi::dispatch::revoke_task_grant(conn, id)?;
        }
    }
    Ok(ids)
}

#[allow(dead_code)]
pub fn task_result_text(task: &AgentTask) -> String {
    task.result_text.clone().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::agents::{self, NewAgent};
    use crate::domain::todos;
    use serde_json::json;

    struct DbEnvGuard(Option<std::ffi::OsString>);
    impl DbEnvGuard {
        fn new(path: &std::path::Path) -> Self {
            let old = std::env::var_os("WORKBENCH_DB_PATH");
            std::env::set_var("WORKBENCH_DB_PATH", path);
            Self(old)
        }
    }
    impl Drop for DbEnvGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(v) => std::env::set_var("WORKBENCH_DB_PATH", v),
                None => std::env::remove_var("WORKBENCH_DB_PATH"),
            }
        }
    }
    /// 隔离假运行时：manifest + 占位文件（真正执行的是当前测试二进制扮演的 Node）。
    fn fake_runtime(root: &std::path::Path) {
        let files = [
            ("node/node.exe", b"fake node placeholder".as_slice()),
            ("sdk/src/main.mjs", b"// fake sdk entry".as_slice()),
            ("sdk/package.json", br#"{"version":"1.3.0"}"#.as_slice()),
            ("sdk/package-lock.json", b"fake lock".as_slice()),
            ("sdk/THIRD_PARTY_NOTICES.md", b"notices".as_slice()),
            (
                "sdk/node_modules/@earendil-works/pi-coding-agent/package.json",
                br#"{"name":"@earendil-works/pi-coding-agent","version":"1.3.0"}"#.as_slice(),
            ),
        ];
        let mut manifest_files = Vec::new();
        for (rel, bytes) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            manifest_files.push(json!({
                "path": rel,
                "size": bytes.len(),
                "sha256": crate::pi::runtime::sha256_file(&p).unwrap(),
            }));
        }
        let nsha = crate::pi::runtime::sha256_file(&root.join("node/node.exe")).unwrap();
        let lsha = crate::pi::runtime::sha256_file(&root.join("sdk/package-lock.json")).unwrap();
        let manifest = json!({
            "generatedAt": "2026-10-21T00:00:00.000Z",
            "node": {"version": "22.22.2", "arch": "win-x64", "sha256": nsha},
            "sdk": {"name": "@earendil-works/pi-coding-agent", "version": "1.3.0",
                    "entry": "sdk/src/main.mjs"},
            "packageLock": {"file": "sdk/package-lock.json", "sha256": lsha},
            "files": manifest_files
        });
        std::fs::write(
            root.join("RUNTIME_MANIFEST.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
    }
    fn pi_agent(conn: &Connection, name: &str) -> String {
        agents::create(
            conn,
            &NewAgent {
                name: name.into(),
                kind: "pi".into(),
                config_json: Some(
                    r#"{"provider":"deepseek","model":"deepseek-flash","base_url":"https://api.deepseek.com/v1"}"#.into(),
                ),
                enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }

    fn new_session(conn: &Connection, agent_id: &str) -> String {
        sessions::create(
            conn,
            &sessions::NewSession {
                agent_id: agent_id.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }

    /// 真实宿主协议链路（假进程扮演 Node）：握手/配置/建会话/prompt/settled/history，
    /// 审批等待让出许可、批准后回 tool_result 才继续，迟到终态 CAS 拒绝。
    #[test]
    fn host_protocol_approval_and_history_flow() {
        // HostManager 是进程级 OnceLock。前面的测试/构建清理可能已缓存旧 runtime；
        // 本用例必须从 env 初始化 fake runtime，故在独立子进程执行，避免全局 root 污染。
        if std::env::var_os("WORKBENCH_PI_SCHED_TEST_CHILD").is_none() {
            let exe = std::env::current_exe().unwrap();
            let status = std::process::Command::new(exe)
                .args([
                    "pi::scheduler::tests::host_protocol_approval_and_history_flow",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("WORKBENCH_PI_SCHED_TEST_CHILD", "1")
                .status()
                .unwrap();
            assert!(status.success(), "隔离 scheduler 子进程失败: {status}");
            return;
        }
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::TempDir::new().unwrap();
        let _db_env = DbEnvGuard::new(&tmp.path().join("workbench.db"));
        let rt = tmp.path().join("runtime");
        fake_runtime(&rt);
        // 子进程只使用自己的临时管理根，绝不继承父测试进程可能残留的 PI 根。
        let pi_root = tmp.path().join("pi");
        std::fs::create_dir_all(&pi_root).unwrap();
        std::env::set_var("WORKBENCH_PI_ROOT", &pi_root);
        std::env::set_var("WORKBENCH_PI_RUNTIME", &rt);
        std::env::set_var("WORKBENCH_PI_TEST_SKIP_ACL", "1");
        std::env::set_var("WORKBENCH_PI_TEST_FAKE_PROCESS", "1");
        std::env::set_var("WORKBENCH_PI_TURN_TIMEOUT_SECS", "20");
        std::env::remove_var("PI_FAKE_TOOL");
        std::env::remove_var("PI_FAKE_RECORD");

        let conn = crate::db::test_conn();
        let sched = PiScheduler::new(tmp.path().join("workbench.db"));

        // 1) 普通对话：完成并写入原生引用
        let a1 = pi_agent(&conn, "Pi-A");
        let s1 = new_session(&conn, &a1);
        let t1 = turns::enqueue(&conn, &s1, "你好", "chat", None).unwrap();
        assert!(sched.run_once(&conn).unwrap());
        let t1 = turns::get(&conn, &t1.id).unwrap();
        assert_eq!(t1.status, turns::COMPLETED, "{:?}", t1.error);
        assert!(sessions::get(&conn, &s1).unwrap().native_session_ref.is_some());
        // history 现在是离线 JSONL 读取器：写一份与 SDK 当前格式一致的 fixture
        let s1row = sessions::get(&conn, &s1).unwrap();
        let paths = crate::pi::paths::agent_paths(&a1).unwrap();
        let native = paths.session_dir.join(s1row.native_session_ref.unwrap());
        let fixture = format!(
            "{{\"type\":\"session\",\"version\":3,\"id\":\"{}\",\"timestamp\":\"2026-10-21T00:00:00Z\"}}\n\
             {{\"type\":\"message\",\"id\":\"e1\",\"parentId\":null,\"timestamp\":\"2026-10-21T00:00:01Z\",\"message\":{{\"role\":\"user\",\"content\":\"你好\"}}}}\n\
             {{\"type\":\"message\",\"id\":\"e2\",\"parentId\":\"e1\",\"timestamp\":\"2026-10-21T00:00:02Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"回应\"}}]}}}}\n",
            s1
        );
        std::fs::write(&native, fixture).unwrap();
        let h = crate::pi::history::history(&conn, &s1).unwrap();
        assert!(h.messages.iter().any(|m| m.content.contains("你好")), "{:?}", h.messages);
        assert_eq!(h.turns.len(), 1);

        // 1.1 空闲时 DB 配置变化 → 下一次 ensure 重新 configure（不是永远用启动旧模型）
        crate::domain::agents::update(
            &conn,
            &a1,
            &crate::domain::model::AgentPatch {
                config_json: Some(
                    r#"{"provider":"deepseek","model":"deepseek-reasoner","base_url":"https://api.deepseek.com/v1"}"#
                        .into(),
                ),
                ..Default::default()
            },
        )
        .unwrap();
        let reconfigured = crate::pi::manager::global().ensure(&conn, &a1).unwrap();
        assert!(
            reconfigured
                .configured_sig
                .lock()
                .unwrap()
                .as_deref()
                .unwrap_or("")
                .contains("deepseek-reasoner"),
            "配置变更后必须重新 configure"
        );
        // 停用后已有 host 不得继续被调用
        crate::domain::agents::set_enabled(&conn, &a1, false).unwrap();
        assert!(crate::pi::manager::global().ensure(&conn, &a1).is_err());
        assert!(crate::pi::manager::global().get(&a1).is_none());

        // 2) 删除工具 → 持久化审批并让出许可
        let a2 = pi_agent(&conn, "Pi-B");
        let s2 = new_session(&conn, &a2);
        conn.execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('todo-1','待删','2026-10-21 10:00:00','2026-10-21 10:00:00')",
            [],
        )
        .unwrap();
        std::env::set_var("PI_FAKE_TOOL", "workbench_delete_todo");
        let t2 = turns::enqueue(&conn, &s2, "删了它", "chat", None).unwrap();
        assert!(sched.run_once(&conn).unwrap());
        assert_eq!(turns::get(&conn, &t2.id).unwrap().status, turns::AWAITING_APPROVAL);
        let pending = crate::pi::approvals::list(&conn, Some(&s2)).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "tool");

        // 2.1 一个会话挂起审批时，另一个会话仍可运行（单许可已让出，不串事件）。
        std::env::remove_var("PI_FAKE_TOOL");
        let a_other = pi_agent(&conn, "Pi-Other");
        let s_other = new_session(&conn, &a_other);
        let t_other = turns::enqueue(&conn, &s_other, "另一会话", "chat", None).unwrap();
        assert!(sched.run_once(&conn).unwrap());
        assert_eq!(
            turns::get(&conn, &t_other.id).unwrap().status,
            turns::COMPLETED
        );
        assert_eq!(
            turns::get(&conn, &t2.id).unwrap().status,
            turns::AWAITING_APPROVAL,
            "运行另一会话不得误消耗/推进挂起会话"
        );
        assert_eq!(pending[0].tool_name.as_deref(), Some("workbench_delete_todo"));
        // 许可已释放：同一调度器可继续处理其它轮次
        assert!(sched.permit.try_lock().is_ok(), "等待审批必须让出执行许可");

        // 3) 审批等待期间另一普通查询/对话轮次可完成（不占 worker）
        std::env::set_var("PI_FAKE_TOOL", "");
        let a3 = pi_agent(&conn, "Pi-C");
        let s3 = new_session(&conn, &a3);
        let t3 = turns::enqueue(&conn, &s3, "普通问题", "chat", None).unwrap();
        assert!(sched.run_once(&conn).unwrap());
        assert_eq!(turns::get(&conn, &t3.id).unwrap().status, turns::COMPLETED);

        // 4) 批准：CAS + 执行删除（与执行台账同事务），随后回 tool_result 继续
        let approval = pending[0].clone();
        crate::domain::with_immediate_tx(&conn, |tx| {
            assert!(crate::pi::approvals::cas_resolve(tx, &approval.id, true)?);
            let approved = crate::pi::approvals::get(tx, &approval.id)?;
            crate::pi::tools::execute_approved(tx, &approved)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            conn.query_row("SELECT deleted FROM todos WHERE id='todo-1'", [], |r| r.get::<_, i64>(0)).unwrap(),
            1
        );
        assert!(sched.run_once(&conn).unwrap());
        assert_eq!(turns::get(&conn, &t2.id).unwrap().status, turns::COMPLETED);
        // 迟到终态不能覆盖已完成轮次
        assert!(!turns::finish(&conn, &t2.id, turns::ABORTED, Some("late")).unwrap());
        assert_eq!(turns::get(&conn, &t2.id).unwrap().status, turns::COMPLETED);

        // 5) 重启不重放：running 标 interrupted 后不会被再次认领
        let t4 = turns::enqueue(&conn, &s3, "会中断", "chat", None).unwrap();
        turns::claim(&conn, &t4.id).unwrap();
        turns::interrupt_running(&conn, "process restart").unwrap();
        assert!(turns::next_queued(&conn).unwrap().is_none());
        assert_eq!(turns::get(&conn, &t4.id).unwrap().status, turns::INTERRUPTED);

        // 5.1 迟到 settled 不能覆盖已取消终态（CAS 拒绝）
        let late = turns::enqueue(&conn, &s3, "取消后迟到", "chat", None).unwrap();
        turns::claim(&conn, &late.id).unwrap();
        turns::cancel(&conn, &s3, &late.id, "用户取消").unwrap();
        let late_turn = turns::get(&conn, &late.id).unwrap();
        sched
            .apply_outcome(
                &conn,
                &late_turn,
                Ok(TurnOutcome::Settled {
                    status: turns::COMPLETED.into(),
                    text: "迟到的完成".into(),
                    error: None,
                }),
            )
            .unwrap();
        assert_eq!(turns::get(&conn, &late.id).unwrap().status, turns::ABORTED);

        // 6) 业务任务与 chat 共用同一许可；任务完成后撤销执行会话授权
        let task_todo = todos::create(
            &crate::db::context(&conn),
            &todos::NewTodo {
                title: "业务任务".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let task = crate::pi::dispatch::dispatch_confirmed(
            &conn,
            &crate::pi::dispatch::DispatchRequest {
                agent_id: a3.clone(),
                prompt: "执行任务".into(),
                todo_id: Some(task_todo.id),
                source_session_id: None,
                project_id: None,
                scopes: vec!["todos".into()],
            },
        )
        .unwrap();
        assert_eq!(task.status, "queued");
        let exec_sid = task.execution_session_id.clone().unwrap();
        let task_turns = turns::list_by_session(&conn, &exec_sid).unwrap();
        assert_eq!(task_turns.len(), 1, "审批通过应恰好建一个任务轮次");
        assert_eq!(task_turns[0].status, turns::QUEUED);
        assert!(turns::next_queued(&conn).unwrap().is_some(), "任务轮次应可被调度");
        assert!(sched.run_once(&conn).unwrap());
        let done_task = agent_tasks::get(&conn, &task.id).unwrap();
        assert_eq!(done_task.status, "done", "{:?}", done_task.error);
        assert_eq!(done_task.result_text.as_deref(), Some("回应"));
        let exec_sid = done_task.execution_session_id.unwrap();
        assert!(crate::pi::grants::active_scopes(&conn, &exec_sid).unwrap().is_empty());

        // 7) 原生文件缺失是显式错误，不返回空历史
        std::env::set_var("PI_FAKE_MISSING", "1");
        let a4 = pi_agent(&conn, "Pi-Missing");
        let s4 = new_session(&conn, &a4);
        let t4b = turns::enqueue(&conn, &s4, "有历史但文件没了", "chat", None).unwrap();
        turns::claim(&conn, &t4b.id).unwrap();
        turns::finish(&conn, &t4b.id, turns::COMPLETED, None).unwrap();
        let err = crate::pi::history::history(&conn, &s4).unwrap_err().to_string();
        assert!(err.contains("原生会话文件缺失"), "{err}");
        std::env::remove_var("PI_FAKE_MISSING");

        // 8) 慢模型（>2s 无事件）不判死；同一助手消息两个工具并发请求全部进入审批，
        //    两个都批准前不恢复模型。
        std::env::set_var("PI_FAKE_TOOL", "workbench_delete_todo,workbench_delete_todo");
        std::env::set_var("PI_FAKE_DELAY_MS", "2500");
        for id in ["todo-1", "todo-2"] {
            conn.execute(
                "INSERT OR REPLACE INTO todos (id,title,created_at,updated_at) VALUES (?1,'多工具','2026-10-21 10:00:00','2026-10-21 10:00:00')",
                [id],
            )
            .unwrap();
        }
        let a5 = pi_agent(&conn, "Pi-Multi");
        let s5 = new_session(&conn, &a5);
        let t5 = turns::enqueue(&conn, &s5, "删两个", "chat", None).unwrap();
        assert!(sched.run_once(&conn).unwrap(), "慢模型应继续等待而不是中断");
        assert_eq!(turns::get(&conn, &t5.id).unwrap().status, turns::AWAITING_APPROVAL);
        let approvals = crate::pi::approvals::list(&conn, Some(&s5)).unwrap();
        assert_eq!(approvals.len(), 2, "两个并发 tool_request 都要记录审批");
        assert!(approvals.iter().all(|a| a.status == "pending"));
        // 只批准一个：仍不恢复模型（另一执行仍 awaiting_approval）
        let execs: Vec<(String, String, String)> = {
            let mut stmt = conn
                .prepare("SELECT approval_id, call_id, status FROM tool_executions WHERE turn_id=?1")
                .unwrap();
            stmt.query_map([&t5.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(execs.len(), 2, "{execs:?}");
        assert!(execs.iter().all(|e| !e.0.is_empty() && e.0 != "NULL"), "{execs:?}");
        assert!(
            approvals.iter().all(|a| execs.iter().any(|e| e.0 == a.id)),
            "approvals={:?} execs={:?}",
            approvals.iter().map(|a| &a.id).collect::<Vec<_>>(),
            execs
        );
        crate::domain::with_immediate_tx(&conn, |tx| {
            crate::pi::approvals::cas_resolve(tx, &approvals[0].id, true)?;
            let a = crate::pi::approvals::get(tx, &approvals[0].id)?;
            crate::pi::tools::execute_approved(tx, &a)?;
            Ok(())
        })
        .unwrap();
        assert!(!sched.run_once(&conn).unwrap(), "仍有待审批执行时不得 resume");
        assert_eq!(turns::get(&conn, &t5.id).unwrap().status, turns::AWAITING_APPROVAL);
        // 批准第二个后才恢复模型、回传两个结果、收终态
        crate::domain::with_immediate_tx(&conn, |tx| {
            crate::pi::approvals::cas_resolve(tx, &approvals[1].id, true)?;
            let a = crate::pi::approvals::get(tx, &approvals[1].id)?;
            crate::pi::tools::execute_approved(tx, &a)?;
            Ok(())
        })
        .unwrap();
        assert!(sched.run_once(&conn).unwrap());
        assert_eq!(turns::get(&conn, &t5.id).unwrap().status, turns::COMPLETED);
        for id in ["todo-1", "todo-2"] {
            let deleted: i64 = conn
                .query_row("SELECT deleted FROM todos WHERE id=?1", [id], |r| r.get(0))
                .unwrap();
            assert_eq!(deleted, 1, "{id} 应已删除");
        }

        std::env::remove_var("PI_FAKE_DELAY_MS");
        std::env::remove_var("PI_FAKE_TOOL");

        // 9) 凭据变化必须递增 revision（不把 key 存 DB），其他窗口轮询能感知。
        let a6 = pi_agent(&conn, "Pi-Cred");
        let rev0 = crate::db::revision::current(&conn).unwrap();
        crate::pi::manager::global()
            .set_credential(&conn, &a6, "sk-test-not-real")
            .unwrap();
        let rev1 = crate::db::revision::current(&conn).unwrap();
        assert!(rev1 > rev0, "set_credential 必须递增 revision");
        crate::pi::manager::global()
            .clear_credential(&conn, &a6)
            .unwrap();
        assert!(crate::db::revision::current(&conn).unwrap() > rev1);
        let stored: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key LIKE '%sk-test-not-real%'",
                [],
                |r| r.get(0),
            )
            .ok();
        assert!(stored.is_none(), "密钥不得写入 DB settings");
        crate::pi::manager::global().stop_all();
    }

    #[test]
    fn startup_interrupts_queued_chat_without_autorun() {
        let conn = crate::db::test_conn();
        let a = pi_agent(&conn, "Pi-Queued-Restart");
        let sid = new_session(&conn, &a);
        let t = turns::enqueue(&conn, &sid, "重启前排队", "chat", None).unwrap();
        startup_interrupt(&conn).unwrap();
        let got = turns::get(&conn, &t.id).unwrap();
        assert_eq!(got.status, turns::INTERRUPTED);
        assert_eq!(turns::read_input(&conn, &got).unwrap(), "重启前排队");
    }
    #[test]
    fn startup_keeps_succeeded_ledger_and_fails_only_uncommitted_running() {
        let conn = crate::db::test_conn();
        let a = pi_agent(&conn, "Pi-Restart-Ledger");
        let sid = new_session(&conn, &a);
        let t = turns::enqueue(&conn, &sid, "重启", "chat", None).unwrap();
        turns::claim(&conn, &t.id).unwrap();
        let running = crate::pi::executions::begin(
            &conn,
            crate::pi::executions::NewExecution {
                session_id: &sid,
                turn_id: &t.id,
                call_id: "call-running",
                tool_name: "workbench_create_todo",
                args_json: "{}".into(),
                args_sha256: "r".into(),
                status: crate::pi::executions::RUNNING,
                approval_id: None,
            },
        )
        .unwrap()
        .0;
        let succeeded = crate::pi::executions::begin(
            &conn,
            crate::pi::executions::NewExecution {
                session_id: &sid,
                turn_id: &t.id,
                call_id: "call-done",
                tool_name: "workbench_create_todo",
                args_json: "{}".into(),
                args_sha256: "d".into(),
                status: crate::pi::executions::RUNNING,
                approval_id: None,
            },
        )
        .unwrap()
        .0;
        crate::pi::executions::finish(
            &conn,
            &succeeded.id,
            crate::pi::executions::SUCCEEDED,
            Some("{}"),
            None,
        )
        .unwrap();
        startup_interrupt(&conn).unwrap();
        assert_eq!(turns::get(&conn, &t.id).unwrap().status, turns::INTERRUPTED);
        assert_eq!(
            crate::pi::executions::get(&conn, &running.id).unwrap().status,
            crate::pi::executions::FAILED
        );
        assert_eq!(
            crate::pi::executions::get(&conn, &succeeded.id).unwrap().status,
            crate::pi::executions::SUCCEEDED,
            "已提交成功不能被抹成 cancelled"
        );
        assert!(crate::pi::executions::unrecovered_for_session(&conn, &sid).unwrap() > 0);
    }
}
