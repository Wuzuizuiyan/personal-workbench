//! 调度循环（设计文档 §6.2 伪代码的落地）：GUI 常驻进程内的单 worker 轮询。
//!
//! - 主循环 TICK=2s：SQLite 即队列，CAS 认领（claim_next）→ 读 roster+config →
//!   dispatch → poll 循环（hub 判 started_at+timeout 超时 → adapter.kill → timeout 终态）
//!   → done 路径 fetch_result + mark_done + B 层反哺（§8）。
//! - 会话通道（V5 §11.3）：TICK 轮询多查一类「pending 轮次」（messages 表 assistant
//!   占位行，status='pending'），与 queued 任务**同一 FIFO**（queued_at/created_at
//!   先到先认领、无优先级）；claim/finish/requeue/fail 全走 domain/messages.rs 收敛
//!   函数（CAS）；chat 为单发调用，超时由 hub 判（tokio::time::timeout 到点 drop
//!   future → CLI 侧 KillOnDrop 杀进程树）→ fail_turn；重试闸与任务同口径
//!   （retryable 且 attempt<max → 回 pending 全量历史重放，耗尽 failed）。
//! - 状态机严格 §6.1：timeout 终态不重试；dispatch/poll/fetch_result 的 HarnessError
//!   retryable 且 attempt<max 才回 queued；poll=Failed 按可重试处理直到 attempt 耗尽。
//! - 取消：SchedulerHandle.cancel_task（H3 命令层入口）。queued 直接标 failed；
//!   running 进 CancelRegistry，调度循环在下一个 poll 周期 take 后 kill + 标 failed——
//!   库状态与 OS 进程两侧都收，且状态推进仍只在调度循环内发生。
//! - 跨进程终态收敛（H4）：MCP 进程没有调度循环，其 cancel_task 只能标库
//!   （try_cancel_queued / try_cancel_running）。本循环在 dispatch 前与每 poll 周期
//!   检查库态非 running 即收（Outcome::ExternalTerminal：kill 进程 + 保留外部终态）；
//!   所有自身终态推进走 CAS（finalize_cas / requeue_cas），外部终态永不被
//!   Done/timeout/重试覆盖或复活。
//! - 启动孤儿回收（开放问题 #9 的本期答案）：残留 running 一律标 failed
//!   （error='process restart: orphan'）；适配器句柄表随进程重启即丢，残留 OS 进程
//!   本期无法定位回收，记 workbench.log 提示。
//! - 所有失败路径记 workbench.log；每轮 tick 单独 spawn，panic 收进 JoinError 记日志
//!   不杀循环（release panic=abort 下 panic 语义由 profile 决定，循环内对不可信数据
//!   一律走 Result 不 unwrap）。

use super::{AdapterConfig, AgentAdapter, ChatEnvelope, ChatMessage, HarnessError, RunState, TaskEnvelope};
use crate::db;
use crate::domain::model::{AgentTask, Message};
use crate::domain::{agent_tasks, agents, messages, period, report, sessions};
use crate::export::markdown;
use crate::log_line;
use chrono::NaiveDateTime;
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// 主循环节拍（§6.3 拍板：TICK=2s，代码常量）。
const TICK: Duration = Duration::from_secs(2);
/// poll_interval_secs 的下限：config 给小值/0 时按此走，防忙轮询（测试用极小值换速度）。
const MIN_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// 默认调度参数（config_json 可按 agent 覆盖，§6.3）。
const DEFAULT_TIMEOUT_SECS: u64 = 1800;
const DEFAULT_POLL_INTERVAL_SECS: u64 = 5;
const DEFAULT_MAX_ATTEMPTS: u64 = 2;

/// 调度循环持有的库连接共享壳：Mutex 只为让 &SharedConn 跨 await 仍是 Send
/// （rusqlite::Connection 是 Send 非 Sync）；每个 tick 一个连接、单 worker 顺序访问，
/// 实际无并发竞争。中毒（上一 panic 残留）时取回数据继续用。
type SharedConn = Arc<Mutex<db::GuardedConnection>>;

fn lock(conn: &SharedConn) -> MutexGuard<'_, db::GuardedConnection> {
    conn.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_conn<T>(
    conn: &SharedConn,
    f: impl FnOnce(&Connection) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    f(&lock(conn))
}

fn cfg_u64(cfg: &AdapterConfig, key: &str, default: u64) -> u64 {
    cfg.get(key).and_then(serde_json::Value::as_u64).unwrap_or(default)
}

fn parse_ts(s: Option<&str>) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s?, "%Y-%m-%d %H:%M:%S").ok()
}

/// 默认仓库解析链（评审 高#1：机器特定路径不硬编码进二进制/前端预设）——
/// config_json 显式 repo_path 优先；缺省 → settings `agent.default_repo` →
/// exe 向上探测 `.git`（开发态兜底，打包安装探不到）。都无果就留空：CLI 适配器
/// 派发前报清晰 config 错误；非 CLI 适配器不消费 repo_path，此处不得 fail。
fn inject_default_repo(conn: &SharedConn, cfg: &mut AdapterConfig) {
    if !cfg.is_object() {
        return;
    }
    let has_repo = cfg
        .get("repo_path")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if has_repo {
        return;
    }
    let resolved = with_conn(conn, |c| crate::domain::settings::get(c, "agent.default_repo"))
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| super::cli::probe_repo_from_exe().map(|p| p.display().to_string()));
    if let Some(repo) = resolved {
        cfg["repo_path"] = serde_json::Value::String(repo);
    }
}

/// run_log 追加；失败只记 workbench.log 不阻断主流程（§6.3 约定）。
fn log_event(conn: &SharedConn, task_id: &str, event: &str) {
    if let Err(e) = with_conn(conn, |c| agent_tasks::append_run_log(c, task_id, event)) {
        log_line(&format!("[agent-sched] {task_id} run_log 追加失败: {e:#}"));
    }
}

/// B 层反哺摘要（§8 + 拍板）：结果首部 500 字符 + 任务 ID + worktree 分支/路径指针。
/// worktree 指针从 CLI 适配器 result_text 头部约定行（branch:/worktree:）摘出；
/// 其余适配器没有这两行时只留任务 ID 指针。
pub fn feed_summary(agent_name: &str, task_id: &str, result_text: &str) -> String {
    let head: String = result_text.chars().take(500).collect();
    let mut pointer = format!("任务 ID: {task_id}");
    for line in result_text.lines().take(6) {
        if let Some(v) = line.strip_prefix("branch: ") {
            pointer.push_str(&format!("；分支: {v}"));
        } else if let Some(v) = line.strip_prefix("worktree: ") {
            pointer.push_str(&format!("；worktree: {v}"));
        }
    }
    format!("[{agent_name} · agent 任务完成]\n{head}\n—— {pointer}；全文见任务记录")
}

/// done 路径的 B 层反哺 + 联动导出（走 export_after_dates 共用 helper）。
/// 失败不阻断主流程：记 run_log + workbench.log（拍板）。
fn feed_result(conn: &SharedConn, agent_name: &str, task_id: &str, result_text: &str) {
    let summary = feed_summary(agent_name, task_id, result_text);
    let today = db::today();
    if let Err(e) = with_conn(conn, |c| report::append_section(c, period::DAY, &today, &summary, "ai")) {
        log_line(&format!("[agent-sched] {task_id} B 层反哺失败（任务已 done，不阻断）: {e:#}"));
        return; // B 层没写上，导出同期文件也没有这段内容，不必空导
    }
    match with_conn(conn, |c| Ok(markdown::export_after_dates(c, std::slice::from_ref(&today)))) {
        Ok(failures) => {
            for (d, err) in failures {
                log_line(&format!("[agent-sched] {task_id} 反哺导出失败 date={d}: {err:#}"));
            }
        }
        Err(e) => log_line(&format!("[agent-sched] {task_id} 反哺导出失败: {e:#}")),
    }
}

/// 会话摘要反哺 B 层（session-model §7，V5 S5）：归档触发——
/// `report_sections(source='ai', period_type='day', period_key=触发日)` 只追加
/// （B 层不变量：不覆盖）+ 联动 `export_after_dates`（开放问题 #8 裁决）。
/// 摘要本体在 sessions::archive 生成（首部 500 字符 + 会话 ID 指针 + branch/worktree
/// 头部行，机械截取）；本函数只负责落 B 层。失败只记 workbench.log 不阻断
/// （归档已生效）。归档路径之外的调用（如未来手动触发）复用本函数。
pub fn feed_session_summary(conn: &Connection, session: &crate::domain::model::Session) {
    let Some(summary) = session.summary.as_deref() else { return };
    let today = db::today();
    if let Err(e) = report::append_section(conn, period::DAY, &today, summary, "ai") {
        log_line(&format!(
            "[agent-sched] 会话 {} 摘要反哺失败（已归档，不阻断）: {e:#}",
            session.id
        ));
        return; // B 层没写上，不必空导
    }
    for (d, err) in markdown::export_after_dates(conn, std::slice::from_ref(&today)) {
        log_line(&format!("[agent-sched] 会话 {} 反哺导出失败 date={d}: {err:#}", session.id));
    }
}

/// 取消注册表：running 任务的取消请求（task_id → reason）。
/// 命令层（H3）经 SchedulerHandle 写入，调度循环在 poll 周期 take 后执行 kill + 标 failed。
#[derive(Clone, Default)]
pub struct CancelRegistry {
    pending: Arc<Mutex<HashMap<String, String>>>,
}

impl CancelRegistry {
    pub fn request(&self, task_id: &str, reason: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(task_id.to_string(), reason.to_string());
    }

    fn take(&self, task_id: &str) -> Option<String> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(task_id)
    }
}

/// 取消受理结果（命令层展示用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelOutcome {
    /// 已受理：queued 立即标 failed；running 由调度循环在下一个 poll 周期 kill + 标 failed
    Accepted,
    /// 任务不存在（或已软删）
    NotFound,
    /// 已处终态，无可取消
    AlreadyTerminal(String),
}

/// 调度器对外句柄：H3 命令层经此取消任务。CancelRegistry 是 Arc 共享，
/// 句柄与调度循环持有的注册表是同一份。
#[derive(Clone)]
pub struct SchedulerHandle {
    cancel: CancelRegistry,
}

impl SchedulerHandle {
    /// 取消任务（queued / running 可取消；终态返回 AlreadyTerminal）。
    /// queued：直接标 failed（error=reason），调度循环的 CAS 认领自然跳过。
    /// running：只登记注册表——状态推进保持调度循环单写入点，由循环 kill 进程 + 标 failed。
    pub fn cancel_task(
        &self,
        conn: &Connection,
        task_id: &str,
        reason: &str,
    ) -> anyhow::Result<CancelOutcome> {
        let task = match agent_tasks::get(conn, task_id) {
            Ok(t) => t,
            Err(_) => return Ok(CancelOutcome::NotFound),
        };
        match task.status.as_str() {
            "queued" => {
                if agent_tasks::try_cancel_queued(conn, task_id, reason)? {
                    Ok(CancelOutcome::Accepted)
                } else {
                    // 与认领竞态输了：任务刚被调度循环 claim 走，转 running 取消路径
                    self.cancel.request(task_id, reason);
                    Ok(CancelOutcome::Accepted)
                }
            }
            "running" => {
                self.cancel.request(task_id, reason);
                Ok(CancelOutcome::Accepted)
            }
            "awaiting_approval" => {
                if agent_tasks::cancel_awaiting_approval(conn, task_id, reason)? {
                    Ok(CancelOutcome::Accepted)
                } else {
                    let cur = agent_tasks::status(conn, task_id)?;
                    Ok(CancelOutcome::AlreadyTerminal(cur))
                }
            }
            other => Ok(CancelOutcome::AlreadyTerminal(other.to_string())),
        }
    }

    /// 看板拖回「待办」的取消入口（H3）：库态由 agent_tasks::cancel_running_for_todo
    /// 统一收敛（queued+running 标 failed，CAS 单条原子）；其中 running 任务的进程
    /// kill 经 CancelRegistry 登记，由调度循环在下一个 poll 周期 take 后执行。
    /// queued 任务无残留进程，不登记——避免注册表堆积永不被 take 的条目。
    /// 返回被标记 failed 的任务 id 列表（供调用方反馈「已取消 N 个任务」）。
    pub fn cancel_for_todo(
        &self,
        conn: &Connection,
        todo_id: &str,
        reason: &str,
    ) -> anyhow::Result<Vec<String>> {
        // 先记下 running 集合：标库之后状态不可再辨（一律 failed）
        let running: Vec<String> = agent_tasks::list(conn, None, Some(todo_id))?
            .into_iter()
            .filter(|t| t.status == "running")
            .map(|t| t.id)
            .collect();
        let ids = agent_tasks::cancel_running_for_todo(conn, todo_id, reason)?;
        for id in &running {
            self.cancel.request(id, reason);
        }
        Ok(ids)
    }
}

/// poll 循环的六种出口（对应 §6.1 状态机的四条推进边 + 取消 + 外部终态收敛）。
enum Outcome {
    Done,
    PollFailed(String),
    PollError(HarnessError),
    Timeout,
    Cancelled(String),
    /// 库态被外部进程改为终态（MCP cancel_task 标 failed 等）：停止轮询、杀进程、保留外部终态
    ExternalTerminal(String),
}

/// 调度器：适配器注册表 + 取消注册表。生产装配见 `production()`，测试注入假适配器。
#[derive(Clone)]
pub struct Scheduler {
    adapters: HashMap<&'static str, Arc<dyn AgentAdapter>>,
    cancel: CancelRegistry,
}

/// S6：任务的会话 worktree——agent_tasks.session_id 非空且该会话已回填
/// worktree_dir/branch → Some（沿用，不另建任务 worktree）；否则 None（V3 每任务
/// 一个 worktree 的旧行为）。session_id 为 NULL（V5 可空列）→ 安静返回 None，
/// 不报错也不走「解析失败」兜底日志；会话软删/缺失同理按 None 处理。
fn task_session_worktree(conn: &Connection, task: &AgentTask) -> anyhow::Result<Option<(String, String)>> {
    let Some(sid) = task.session_id.as_deref() else { return Ok(None) };
    let Ok(session) = sessions::get(conn, sid) else { return Ok(None) };
    Ok(match (&session.worktree_dir, &session.branch) {
        (Some(d), Some(b)) => Some((d.clone(), b.clone())),
        _ => None,
    })
}

impl Scheduler {
    pub fn new(adapters: Vec<Arc<dyn AgentAdapter>>) -> Self {
        let adapters = adapters.into_iter().map(|a| (a.kind(), a)).collect();
        Scheduler { adapters, cancel: CancelRegistry::default() }
    }

    /// 生产装配：cli → CliAdapter（设计文档 §5.2 拍板实现）；
    /// http → HttpAdapter（BYOK 第 1 步 S1：只开 chat 通道，任务通道报 config 错误）。
    pub fn production() -> Self {
        Self::new(vec![
            Arc::new(super::cli::CliAdapter::new()),
            Arc::new(super::http_api::HttpAdapter::new()),
        ])
    }

    /// H3 命令层的取消入口。
    pub fn handle(&self) -> SchedulerHandle {
        SchedulerHandle { cancel: self.cancel.clone() }
    }

    /// 一轮：同一 FIFO 认领一个对象（queued 任务或 pending 轮次，先到先认领）并
    /// 处理到终态；无可认领返回 Ok(false)。单 worker 语义由调用方保证
    /// （start() 的循环串行 await 每轮）。
    pub async fn run_once(&self, conn: &SharedConn) -> anyhow::Result<bool> {
        // .peek 用（claim 前先看两边谁早）：任务侧用既有 list 取最老的 queued，
        // 轮次侧 next_pending（JOIN active 会话）；比较键 = 入队时间戳（秒级文本可排序）
        let (task_peek, turn_peek) = with_conn(conn, |c| {
            let t = agent_tasks::list(c, Some("queued"), None)?.into_iter().next();
            let m = messages::next_pending(c)?;
            Ok((t, m))
        })?;
        let turn_first = match (&turn_peek, &task_peek) {
            (Some(m), Some(t)) => {
                m.queued_at.clone().unwrap_or_else(|| m.created_at.clone()) < t.created_at
            }
            (Some(_), None) => true,
            (None, _) => false,
        };
        if turn_first {
            let Some(m) = turn_peek else { return Ok(false) };
            // claim_turn CAS：并发双 worker 下后到者收 None（正确性预留）
            match with_conn(conn, |c| messages::claim_turn(c, &m.id))? {
                Some(claimed) => {
                    self.process_turn(conn, claimed).await;
                    Ok(true)
                }
                None => Ok(false),
            }
        } else {
            let Some(_) = task_peek else { return Ok(false) };
            match with_conn(conn, |c| agent_tasks::claim_next(c))? {
                Some(task) => {
                    self.process(conn, task).await;
                    Ok(true)
                }
                None => Ok(false), // 被别的 worker 抢走
            }
        }
    }

    /// 终态 failed 的公共落点（不重试）：标 failed + run_log + workbench.log。
    /// CAS 收敛：库态已被外部（MCP 取消等）改为终态时不覆盖。
    fn fail(&self, conn: &SharedConn, task: &AgentTask, error: &str) {
        log_event(conn, &task.id, &format!("failed: {error}"));
        match with_conn(conn, |c| agent_tasks::finalize_cas(c, &task.id, "failed", Some(error), None)) {
            Ok(true) => {}
            Ok(false) => log_line(&format!("[agent-sched] {} 库态已被外部改为终态，failed 不覆盖", task.id)),
            Err(e) => log_line(&format!("[agent-sched] {} mark_failed 落库失败: {e:#}", task.id)),
        }
        log_line(&format!("[agent-sched] 任务 {} failed: {error}", task.id));
    }

    /// §6.1 重试闸：retryable 且 attempt<max_attempts → 回 queued（清 error/finished_at）；
    /// 否则 failed 终态。attempt 在认领时已 +1，故 max_attempts=2 = 共 2 次尝试。
    /// 回队走 requeue_cas：外部已标终态的任务不得被重试复活。
    async fn retry_or_fail(
        &self,
        conn: &SharedConn,
        task: &AgentTask,
        max_attempts: u64,
        error: &str,
        retryable: bool,
    ) {
        if retryable && (task.attempt as u64) < max_attempts {
            match with_conn(conn, |c| agent_tasks::requeue_cas(c, &task.id)) {
                Ok(true) => log_event(conn, &task.id, &format!("requeue: {error}")),
                Ok(false) => log_line(&format!("[agent-sched] {} 库态已被外部改为终态，不重试", task.id)),
                Err(e) => log_line(&format!("[agent-sched] {} requeue 失败: {e:#}", task.id)),
            }
        } else {
            self.fail(conn, task, error);
        }
    }

    async fn process(&self, conn: &SharedConn, task: AgentTask) {
        let id = task.id.clone();
        log_event(conn, &id, &format!("claim ok attempt={}", task.attempt));

        // 取消可能落在 claim 与 dispatch 之间：登记时任务还是 queued，claim 后已是 running
        if let Some(reason) = self.cancel.take(&id) {
            log_event(conn, &id, &format!("cancelled: {reason}"));
            match with_conn(conn, |c| agent_tasks::finalize_cas(c, &id, "failed", Some(&reason), None)) {
                Ok(true) => {}
                Ok(false) => log_line(&format!("[agent-sched] {id} 库态已被外部改为终态，取消不覆盖")),
                Err(e) => log_line(&format!("[agent-sched] {id} 取消标 failed 落库失败: {e:#}")),
            }
            return;
        }

        // 跨进程收敛（H4）：claim 后 dispatch 前任务可能已被 MCP 等外部标终态——不派发直接收
        match with_conn(conn, |c| agent_tasks::status(c, &id)) {
            Ok(s) if s != "running" => {
                log_event(conn, &id, &format!("external terminal: claim 后库态={s}，不派发"));
                return;
            }
            Ok(_) => {}
            Err(e) => log_line(&format!("[agent-sched] {id} dispatch 前终态检查读库失败（继续派发）: {e:#}")),
        }

        // 1. 读 roster + 解析 config（调度参数从 agent 的 config_json 读，§6.3）
        let agent = match with_conn(conn, |c| agents::get(c, &task.agent_id)) {
            Ok(a) => a,
            Err(e) => {
                self.fail(conn, &task, &format!("agent 载入失败（可能已删除）: {e:#}"));
                return;
            }
        };
        if !agent.enabled {
            self.fail(conn, &task, &format!("agent「{}」已停用（enabled=0），任务不派发", agent.name));
            return;
        }
        let Some(adapter) = self.adapters.get(agent.kind.as_str()) else {
            self.fail(conn, &task, &format!("无「{}」类适配器（kind 未注册）", agent.kind));
            return;
        };
        let adapter = adapter.clone();
        // dispatch 信息出口（CLI 裸名回落 cmd /c 等）→ run_log；闭包随本任务，单 worker 串行覆盖安全
        let sink_conn = conn.clone();
        let sink_task = id.clone();
        adapter.set_run_log_sink(Arc::new(move |line: &str| log_event(&sink_conn, &sink_task, line)));
        let mut cfg: AdapterConfig = match serde_json::from_str(&agent.config_json) {
            Ok(v) => v,
            Err(e) => {
                self.fail(conn, &task, &format!("config_json 解析失败: {e}"));
                return;
            }
        };
        inject_default_repo(conn, &mut cfg);
        let timeout_secs = cfg_u64(&cfg, "timeout_secs", DEFAULT_TIMEOUT_SECS);
        let poll_interval = Duration::from_secs(cfg_u64(&cfg, "poll_interval_secs", DEFAULT_POLL_INTERVAL_SECS))
            .max(MIN_POLL_INTERVAL);
        let max_attempts = cfg_u64(&cfg, "max_attempts", DEFAULT_MAX_ATTEMPTS).max(1);
        // 超时判定：started_at（认领时写入）+ timeout_secs；解析不了就不能安全轮询
        let Some(started_at) = parse_ts(task.started_at.as_deref()) else {
            self.fail(conn, &task, "started_at 缺失或无法解析，无法判定超时");
            return;
        };
        let deadline = started_at + chrono::Duration::seconds(timeout_secs as i64);
        // S6：会话内派发的任务沿用会话 worktree（agent_tasks.session_id 非空 →
        // 不另建任务 worktree）；读库失败 / 会话无 worktree → None（V3 旧行为）
        let session_wt = match with_conn(conn, |c| task_session_worktree(c, &task)) {
            Ok(wt) => wt,
            Err(e) => {
                log_line(&format!("[agent-sched] {id} 会话 worktree 解析失败（按任务 worktree 处理）: {e:#}"));
                None
            }
        };
        // S7：会话来源随信封下发（适配器给子进程注入 WORKBENCH_SESSION_ID；
        // 会话内任务经 MCP 自建的待办据此回填 todos.session_id）
        let envelope = TaskEnvelope {
            task_id: id.clone(),
            prompt: task.prompt.clone(),
            timeout_secs,
            work_dir: session_wt.as_ref().map(|w| w.0.clone()),
            work_dir_branch: session_wt.as_ref().map(|w| w.1.clone()),
            session_id: task.session_id.clone(),
        };

        // 2. dispatch（瞬时错误按 retryable 走 §6.1）
        let handle = match adapter.dispatch(&cfg, &envelope).await {
            Ok(h) => h,
            Err(e) => {
                self.retry_or_fail(conn, &task, max_attempts, &format!("dispatch 失败: {}", e.msg), e.retryable).await;
                return;
            }
        };
        log_event(conn, &id, "dispatch ok");

        // poll 循环：Running → 超时判定 + sleep；其余出口交状态机
        let outcome = loop {
            if let Some(reason) = self.cancel.take(&id) {
                break Outcome::Cancelled(reason);
            }
            // 跨进程收敛（H4）：MCP cancel_task 只标库（该进程无调度循环）——库态非
            // running 即停止轮询；终态写入另有 finalize_cas/requeue_cas 兜底竞态。
            match with_conn(conn, |c| agent_tasks::status(c, &id)) {
                Ok(s) if s != "running" => break Outcome::ExternalTerminal(s),
                Ok(_) => {}
                Err(e) => log_line(&format!("[agent-sched] {id} poll 期终态检查读库失败（继续轮询）: {e:#}")),
            }
            match adapter.poll(&cfg, &handle).await {
                Err(e) => break Outcome::PollError(e),
                Ok(RunState::Running) => {
                    // timeout 由 hub 判定（§5.1）：到点 kill 进程树，timeout 终态不重试（§6.1）
                    if chrono::Local::now().naive_local() >= deadline {
                        break Outcome::Timeout;
                    }
                    tokio::time::sleep(poll_interval).await;
                }
                Ok(RunState::Failed(e)) => break Outcome::PollFailed(e),
                Ok(RunState::Done) => break Outcome::Done,
            }
        };

        match outcome {
            Outcome::Done => match adapter.fetch_result(&cfg, &handle).await {
                Ok(text) => {
                    // CAS：外部已标终态（MCP 取消等）时不覆盖、不反哺——结果随取消丢弃
                    match with_conn(conn, |c| agent_tasks::finalize_cas(c, &id, "done", None, Some(&text))) {
                        Ok(true) => {
                            log_event(conn, &id, "done：result_text 已落库，B 层反哺");
                            feed_result(conn, &agent.name, &id, &text);
                        }
                        Ok(false) => log_line(&format!(
                            "[agent-sched] {id} 库态已被外部改为终态，done 不覆盖（fetch 结果丢弃，不反哺）"
                        )),
                        Err(e) => log_line(&format!("[agent-sched] {id} mark_done 落库失败: {e:#}")),
                    }
                }
                // fetch_result 失败 → failed；HarnessError 仍按 retryable 闸（与 §6.1
                // 「任何状态返回 HarnessError(retryable) 且 attempt<max → 回 queued」一致）
                Err(e) => {
                    self.retry_or_fail(conn, &task, max_attempts, &format!("fetch_result 失败: {}", e.msg), e.retryable).await;
                }
            },
            Outcome::Cancelled(reason) => {
                if let Err(e) = adapter.kill(&handle).await {
                    log_line(&format!("[agent-sched] {id} 取消 kill 失败: {e}"));
                }
                log_event(conn, &id, &format!("cancelled: {reason}"));
                match with_conn(conn, |c| agent_tasks::finalize_cas(c, &id, "failed", Some(&reason), None)) {
                    Ok(true) => {}
                    Ok(false) => log_line(&format!("[agent-sched] {id} 库态已被外部改为终态，取消不覆盖")),
                    Err(e) => log_line(&format!("[agent-sched] {id} 取消标 failed 落库失败: {e:#}")),
                }
            }
            // 外部终态（MCP 取消标 failed）：进程可能还活着——best-effort 杀；终态保留外部写入
            Outcome::ExternalTerminal(db_status) => {
                if let Err(e) = adapter.kill(&handle).await {
                    log_line(&format!("[agent-sched] {id} 外部终态 kill 失败: {e}"));
                }
                log_event(conn, &id, &format!("external terminal: 库态已被外部改为 {db_status}（如 MCP 取消），停止轮询并杀进程，保留外部终态"));
            }
            Outcome::Timeout => {
                if let Err(e) = adapter.kill(&handle).await {
                    log_line(&format!("[agent-sched] {id} 超时 kill 失败: {e}"));
                }
                let msg = format!("超时：运行超过 {timeout_secs}s（timeout 终态，不重试）");
                log_event(conn, &id, &msg);
                match with_conn(conn, |c| agent_tasks::finalize_cas(c, &id, "timeout", Some(&msg), None)) {
                    Ok(true) => {}
                    Ok(false) => log_line(&format!("[agent-sched] {id} 库态已被外部改为终态，timeout 不覆盖")),
                    Err(e) => log_line(&format!("[agent-sched] {id} mark_timeout 落库失败: {e:#}")),
                }
                log_line(&format!("[agent-sched] 任务 {id} timeout: 超 {timeout_secs}s"));
            }
            Outcome::PollError(e) => {
                // 状态未知：无论是否可重试都先杀进程防孤儿（best-effort），再按重试闸收敛
                let _ = adapter.kill(&handle).await;
                self.retry_or_fail(conn, &task, max_attempts, &format!("poll 错误: {}", e.msg), e.retryable).await;
            }
            // poll=Failed 无 retryable 标志（RunState::Failed(String)），按可重试处理直到
            // attempt 耗尽——CLI 非零退出多为瞬时崩溃/限流，重跑成本低于漏跑（§6.1 测试矩阵口径）
            Outcome::PollFailed(e) => {
                self.retry_or_fail(conn, &task, max_attempts, &format!("poll=Failed: {e}"), true).await;
            }
        }
    }

    /// 轮次失败收敛落点（fail_turn + workbench.log）。CAS 收敛：库态已被外部
    /// （MCP 标库等）改为终态时不覆盖。
    fn fail_turn_log(conn: &SharedConn, id: &str, error: &str) {
        match with_conn(conn, |c| messages::fail_turn(c, id, error)) {
            Ok(true) => log_line(&format!("[agent-sched] 轮次 {id} failed: {error}")),
            Ok(false) => log_line(&format!("[agent-sched] 轮次 {id} 库态已被外部改为终态，failed 不覆盖")),
            Err(e) => log_line(&format!("[agent-sched] 轮次 {id} failed 落库失败: {e:#}")),
        }
    }

    /// chat 轮次处理到终态（§11.2 状态机）。与任务通道同纪律：取消注册表（键=消息 id）
    /// + H4 外部终态收敛（claim 后/chat 前查库态）+ 全 CAS 推进（收敛函数在
    /// domain/messages.rs，messages.status 唯一写入点）。trait 内不轮询：
    /// chat 单发由 hub 用 tokio::time::timeout 包裹，到点 drop future
    /// （CLI 侧 KillOnDrop 杀进程树）→ fail_turn；不做 B 层反哺（会话反哺是 S5）。
    async fn process_turn(&self, conn: &SharedConn, turn: Message) {
        let id = turn.id.clone();
        let sid = turn.session_id.clone();

        // 取消落在 claim 与 chat 之间：登记时还是 pending，claim 后已是 running
        if let Some(reason) = self.cancel.take(&id) {
            Self::fail_turn_log(conn, &id, &reason);
            return;
        }

        // 跨进程收敛（H4）：claim 后 chat 前轮次可能已被外部标终态——不派发直接收
        match with_conn(conn, |c| messages::status(c, &id)) {
            Ok(s) if s != "running" => {
                log_line(&format!("[agent-sched] 轮次 {id} external terminal: claim 后库态={s}，不派发"));
                return;
            }
            Ok(_) => {}
            Err(e) => log_line(&format!("[agent-sched] 轮次 {id} chat 前终态检查读库失败（继续派发）: {e:#}")),
        }

        // 会话 / agent / 适配器 / 配置（timeout_secs、max_attempts 与任务通道同 config 键）
        let session = match with_conn(conn, |c| sessions::get(c, &sid)) {
            Ok(s) => s,
            Err(e) => {
                Self::fail_turn_log(conn, &id, &format!("会话载入失败（可能已删除）: {e:#}"));
                return;
            }
        };
        if session.status != "active" {
            Self::fail_turn_log(conn, &id, "会话已归档（只读收口），轮次收敛为失败");
            return;
        }
        let agent = match with_conn(conn, |c| agents::get(c, &session.agent_id)) {
            Ok(a) => a,
            Err(e) => {
                Self::fail_turn_log(conn, &id, &format!("agent 载入失败（可能已删除）: {e:#}"));
                return;
            }
        };
        if !agent.enabled {
            Self::fail_turn_log(conn, &id, &format!("agent「{}」已停用（enabled=0），轮次不派发", agent.name));
            return;
        }
        let Some(adapter) = self.adapters.get(agent.kind.as_str()) else {
            Self::fail_turn_log(conn, &id, &format!("无「{}」类适配器（kind 未注册）", agent.kind));
            return;
        };
        let adapter = adapter.clone();
        let mut cfg: AdapterConfig = match serde_json::from_str(&agent.config_json) {
            Ok(v) => v,
            Err(e) => {
                Self::fail_turn_log(conn, &id, &format!("config_json 解析失败: {e}"));
                return;
            }
        };
        inject_default_repo(conn, &mut cfg);
        let timeout_secs = cfg_u64(&cfg, "timeout_secs", DEFAULT_TIMEOUT_SECS);
        let max_attempts = cfg_u64(&cfg, "max_attempts", DEFAULT_MAX_ATTEMPTS).max(1);
        // S6：会话 worktree 懒创建——首轮派发时 git worktree add
        // {repo}-runs\session-<前 8 位>\wt -b agent/<前 8 位>（复用 cli::ensure_worktree
        // 幂等口径）并回填 sessions.worktree_dir/branch；后续轮与
        // 会话内派发任务沿用。chat 的 cwd 由适配器按同一路径推导（见 CliAdapter::chat）。
        // 缺省 true（设计约定：安全默认、隔离优先）——与 CliConfig::parse
        // 同口径（缺省即隔离，直跑主仓须显式 worktree=false）
        if cfg.get("worktree").and_then(serde_json::Value::as_bool).unwrap_or(true)
            && session.worktree_dir.is_none()
        {
            match super::cli::plan_session_worktree(&cfg, &session.id) {
                Ok(plan) => {
                    if let Err(e) = super::cli::ensure_worktree(&plan.repo, &plan.dir, &plan.branch) {
                        Self::fail_turn_log(conn, &id, &format!("会话 worktree 创建失败: {}", e.msg));
                        return;
                    }
                    let dir = plan.dir.display().to_string();
                    if let Err(e) = with_conn(conn, |c| sessions::set_worktree(c, &session.id, &dir, &plan.branch)) {
                        log_line(&format!("[agent-sched] 轮次 {id} 会话 worktree 回填失败（派发继续，下轮重建）: {e:#}"));
                    }
                }
                Err(e) => {
                    Self::fail_turn_log(conn, &id, &format!("会话 worktree 配置错误: {}", e.msg));
                    return;
                }
            }
        }
        // 超时判定：started_at（claim_turn 时写入）+ timeout_secs；解析不了就不能安全派发
        let Some(started_at) = parse_ts(turn.started_at.as_deref()) else {
            Self::fail_turn_log(conn, &id, "started_at 缺失或无法解析，无法判定超时");
            return;
        };
        let deadline = started_at + chrono::Duration::seconds(timeout_secs as i64);

        // 消息历史由 hub 组装（适配器不读库，星型 hub 纪律）：除本轮回次外全量回放；
        // 空正文 assistant 行（占位/失败无产出）不回放
        let history = match with_conn(conn, |c| messages::list_by_session(c, &sid)) {
            Ok(rows) => rows
                .into_iter()
                .filter(|m| m.id != id && (m.role != "assistant" || !m.content.is_empty()))
                .map(|m| ChatMessage { role: m.role, content: m.content })
                .collect::<Vec<_>>(),
            Err(e) => {
                Self::fail_turn_log(conn, &id, &format!("历史读取失败: {e:#}"));
                return;
            }
        };
        let envelope = ChatEnvelope { session_id: sid, messages: history, timeout_secs };

        // chat（单发）+ hub 判超时：到点 drop future，子进程树由适配器侧 KillOnDrop 收
        let remaining = (deadline - chrono::Local::now().naive_local())
            .to_std()
            .unwrap_or(Duration::ZERO);
        match tokio::time::timeout(remaining, adapter.chat(&cfg, &envelope)).await {
            Err(_) => {
                // 超时不重试（§11.2 统一 failed + error 摘要，轮次无 timeout 终态）
                Self::fail_turn_log(conn, &id, &format!("超时：运行超过 {timeout_secs}s"));
            }
            Ok(Ok(reply)) => {
                // 回复入库（64KB 尾部截断在 finish_turn 写入点统一执行）
                match with_conn(conn, |c| messages::finish_turn(c, &id, &reply.text)) {
                    Ok(true) => log_line(&format!("[agent-sched] 轮次 {id} done：回复已入库")),
                    Ok(false) => log_line(&format!("[agent-sched] 轮次 {id} 库态已被外部改为终态，done 不覆盖")),
                    Err(e) => log_line(&format!("[agent-sched] 轮次 {id} done 落库失败: {e:#}")),
                }
            }
            Ok(Err(e)) => {
                // §11.2 重试闸：retryable 且 attempt<max → 回 pending（全量历史重放）；
                // 不可重试 / 耗尽 → failed + error 摘要
                if e.retryable && (turn.attempt as u64) < max_attempts {
                    match with_conn(conn, |c| messages::requeue_turn(c, &id)) {
                        Ok(true) => log_line(&format!("[agent-sched] 轮次 {id} requeue: {}", e.msg)),
                        Ok(false) => log_line(&format!("[agent-sched] 轮次 {id} 库态已被外部改为终态，不重试")),
                        Err(err) => log_line(&format!("[agent-sched] 轮次 {id} requeue 失败: {err:#}")),
                    }
                } else {
                    Self::fail_turn_log(conn, &id, &e.msg);
                }
            }
        }
    }
}

/// 启动孤儿回收：库内残留 running 一律标 failed（error='process restart: orphan'）。
fn orphan_recover(db_path: &Path) {
    let conn = match db::connect(db_path) {
        Ok(c) => c,
        Err(e) => {
            log_line(&format!("[agent-sched] 孤儿回收打开数据库失败: {e:#}"));
            return;
        }
    };
    match agent_tasks::fail_orphans(&conn, "process restart: orphan") {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => {
            log_line(&format!(
                "[agent-sched] 孤儿回收：{} 个 running 任务标 failed（适配器句柄表随进程重启丢失，\
                 残留 OS 子进程本期无法定位回收，若发现 stray 进程请手动结束）",
                ids.len()
            ));
        }
        Err(e) => log_line(&format!("[agent-sched] 孤儿回收失败: {e:#}")),
    }
    // chat 轮次同口径：GUI 重启时残留的 running 轮次收敛为 failed
    match messages::fail_orphan_turns(&conn, "process restart: orphan") {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => log_line(&format!(
            "[agent-sched] 孤儿回收：{} 个 running 轮次标 failed（chat 子进程随进程重启即成孤儿，\
             残留进程口径同任务：不定位回收，若发现 stray 进程请手动结束）",
            ids.len()
        )),
        Err(e) => log_line(&format!("[agent-sched] 轮次孤儿回收失败: {e:#}")),
    }
}

/// 打开短连接并跑一轮（每 tick 一个连接；生产循环与测试共用）。
async fn run_once_at(sched: Scheduler, path: PathBuf) -> anyhow::Result<bool> {
    let conn = db::connect(&path)?;
    sched.run_once(&Arc::new(Mutex::new(conn))).await
}

/// GUI setup 接线点（lib.rs 调用）：启动孤儿回收 + spawn 主循环，返回取消句柄给命令层（H3）。
pub fn start(db_path: PathBuf) -> SchedulerHandle {
    let scheduler = Scheduler::production();
    let handle = scheduler.handle();
    tauri::async_runtime::spawn(async move {
        orphan_recover(&db_path);
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            // 每轮独立 spawn + join：panic 收进 JoinError 只记日志，循环与 GUI 都不死；
            // 串行 await 保证单 worker 顺序处理。
            let joined = tokio::spawn(run_once_at(scheduler.clone(), db_path.clone())).await;
            match joined {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log_line(&format!("[agent-sched] tick 错误: {e:#}")),
                Err(e) => log_line(&format!("[agent-sched] tick panic（已隔离，循环继续）: {e}")),
            }
        }
    });
    handle
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::AgentCard;
    use super::super::ChatReply;
    use super::super::TaskHandle;
    use crate::domain::agents::NewAgent;
    use std::collections::VecDeque;
    use tempfile::TempDir;

    /// 假适配器：三路行为全部脚本化（弹出式），kill 记录句柄供断言。
    /// poll_gate：仅首个 poll 发 entered 信号并等待 release；用于确定性的外部取消窗口，
    /// 不使用 Barrier，避免第二次 poll 无第二个参与者时永久阻塞 tokio worker。
    /// chat_*：会话通道轮次用（S3），chat_sleep 模拟长回复（超时测试）。
    struct PollGate {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        used: std::sync::atomic::AtomicBool,
    }

    impl PollGate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entered: Arc::new(tokio::sync::Notify::new()),
                release: Arc::new(tokio::sync::Notify::new()),
                used: std::sync::atomic::AtomicBool::new(false),
            })
        }
    }

    struct FakeAdapter {
        kind: &'static str,
        dispatch_script: Mutex<VecDeque<Result<TaskHandle, HarnessError>>>,
        poll_script: Mutex<VecDeque<Result<RunState, HarnessError>>>,
        fetch_script: Mutex<VecDeque<Result<String, HarnessError>>>,
        default_fetch: String,
        kills: Mutex<Vec<String>>,
        dispatch_calls: Mutex<usize>,
        poll_gate: Option<Arc<PollGate>>,
        chat_script: Mutex<VecDeque<Result<ChatReply, HarnessError>>>,
        chat_sleep: Mutex<Option<Duration>>,
        chat_envelopes_seen: Mutex<Vec<ChatEnvelope>>,
        task_envelopes_seen: Mutex<Vec<TaskEnvelope>>,
    }

    impl FakeAdapter {
        fn new() -> Arc<Self> {
            Arc::new(FakeAdapter {
                kind: "cli",
                dispatch_script: Mutex::new(VecDeque::new()),
                poll_script: Mutex::new(VecDeque::new()),
                fetch_script: Mutex::new(VecDeque::new()),
                default_fetch: String::new(),
                kills: Mutex::new(vec![]),
                dispatch_calls: Mutex::new(0),
                poll_gate: None,
                chat_script: Mutex::new(VecDeque::new()),
                chat_sleep: Mutex::new(None),
                chat_envelopes_seen: Mutex::new(vec![]),
                task_envelopes_seen: Mutex::new(vec![]),
            })
        }

        /// 一路全绿灯的假适配器：dispatch→"h"，poll→Done，fetch→default_fetch
        fn ok(default_fetch: &str) -> Arc<Self> {
            let mut f = Self::new();
            f.dispatch_script.lock().unwrap().push_back(Ok(TaskHandle("h".into())));
            f.poll_script.lock().unwrap().push_back(Ok(RunState::Done));
            Arc::get_mut(&mut f).unwrap().default_fetch = default_fetch.to_string();
            f
        }

        fn push_dispatch(&self, r: Result<TaskHandle, HarnessError>) {
            self.dispatch_script.lock().unwrap().push_back(r);
        }
        fn push_poll(&self, r: Result<RunState, HarnessError>) {
            self.poll_script.lock().unwrap().push_back(r);
        }
        fn push_fetch(&self, r: Result<String, HarnessError>) {
            self.fetch_script.lock().unwrap().push_back(r);
        }
        fn push_chat(&self, r: Result<ChatReply, HarnessError>) {
            self.chat_script.lock().unwrap().push_back(r);
        }
        fn set_chat_sleep(&self, d: Duration) {
            *self.chat_sleep.lock().unwrap() = Some(d);
        }
        fn envelopes(&self) -> Vec<ChatEnvelope> {
            self.chat_envelopes_seen.lock().unwrap().clone()
        }
        fn task_envelopes(&self) -> Vec<TaskEnvelope> {
            self.task_envelopes_seen.lock().unwrap().clone()
        }
        fn kill_list(&self) -> Vec<String> {
            self.kills.lock().unwrap().clone()
        }
        fn dispatch_count(&self) -> usize {
            *self.dispatch_calls.lock().unwrap()
        }
    }

    #[async_trait::async_trait]
    impl AgentAdapter for FakeAdapter {
        fn kind(&self) -> &'static str {
            self.kind
        }
        async fn card(&self, _cfg: &AdapterConfig) -> Result<AgentCard, HarnessError> {
            Ok(AgentCard { name: "fake".into(), description: String::new(), capabilities: vec![], url: None })
        }
        async fn dispatch(&self, _cfg: &AdapterConfig, task: &TaskEnvelope) -> Result<TaskHandle, HarnessError> {
            *self.dispatch_calls.lock().unwrap() += 1;
            self.task_envelopes_seen.lock().unwrap().push(task.clone());
            self.dispatch_script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(TaskHandle("h".into())))
        }
        async fn poll(&self, _cfg: &AdapterConfig, _handle: &TaskHandle) -> Result<RunState, HarnessError> {
            if let Some(g) = &self.poll_gate {
                if !g.used.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    g.entered.notify_one();
                    if tokio::time::timeout(Duration::from_secs(10), g.release.notified())
                        .await
                        .is_err()
                    {
                        return Err(HarnessError::permanent("test poll gate release timeout"));
                    }
                }
            }
            // 脚本耗尽后默认 Running（供取消/超时测试的轮询循环）
            Ok(self.poll_script.lock().unwrap().pop_front().unwrap_or(Ok(RunState::Running))?)
        }
        async fn fetch_result(&self, _cfg: &AdapterConfig, _handle: &TaskHandle) -> Result<String, HarnessError> {
            Ok(self
                .fetch_script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(self.default_fetch.clone()))?)
        }
        async fn kill(&self, handle: &TaskHandle) -> Result<(), HarnessError> {
            self.kills.lock().unwrap().push(handle.0.clone());
            Ok(())
        }
        async fn chat(&self, _cfg: &AdapterConfig, envelope: &ChatEnvelope) -> Result<ChatReply, HarnessError> {
            self.chat_envelopes_seen.lock().unwrap().push(envelope.clone());
            let sleep_for = *self.chat_sleep.lock().unwrap();
            if let Some(d) = sleep_for {
                tokio::time::sleep(d).await;
            }
            Ok(self
                .chat_script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Ok(ChatReply { text: "FAKE-CHAT-REPLY".into() }))?)
        }
    }

    /// 测试配置：毫秒级 poll（被 MIN_POLL_INTERVAL 兜到 20ms）、默认重试 2 次。
    /// worktree 显式 false：既有用例不走会话 worktree 路径（缺省 true 的安全默认由
    /// `session_worktree_created_when_worktree_field_missing` 与 cli.rs 解析单测覆盖）。
    fn base_config() -> serde_json::Value {
        serde_json::json!({ "timeout_secs": 1800, "poll_interval_secs": 0, "max_attempts": 2, "worktree": false })
    }

    /// 内存库 + 注册了导出目录（TempDir）的 agent。导出目录必须显式指到临时目录，
    /// 否则 done 路径的联动导出会写默认「文档/个人工作台」。
    fn setup() -> (SharedConn, String, TempDir) {
        let conn = Arc::new(Mutex::new(db::test_conn_guarded()));
        let tmp = TempDir::new().unwrap();
        conn.lock().unwrap()
            .execute(
                "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
                rusqlite::params![tmp.path().display().to_string()],
            )
            .unwrap();
        let agent = agents::create_legacy_for_test(
            &conn.lock().unwrap(),
            &NewAgent {
                name: "Fake".into(),
                kind: "cli".into(),
                config_json: Some(base_config().to_string()),
                enabled: Some(true),
            },
        )
        .unwrap();
        (conn, agent.id, tmp)
    }

    fn enqueue(conn: &SharedConn, agent_id: &str, prompt: &str) -> String {
        let t = agent_tasks::enqueue(
            &conn.lock().unwrap(),
            &agent_tasks::NewAgentTask { agent_id: agent_id.into(), todo_id: None, prompt: prompt.into(), ..Default::default() },
        )
        .unwrap();
        t.id
    }

    fn get(conn: &SharedConn, id: &str) -> AgentTask {
        agent_tasks::get(&conn.lock().unwrap(), id).unwrap()
    }

    fn sched_with(fake: &Arc<FakeAdapter>) -> Scheduler {
        Scheduler::new(vec![fake.clone()])
    }

    #[tokio::test]
    async fn done_path_feeds_report_and_exports() {
        let (conn, agent_id, tmp) = setup();
        let fake = FakeAdapter::ok("AGENT-RESULT-TEXT");
        let task_id = enqueue(&conn, &agent_id, "写个总结");

        assert!(sched_with(&fake).run_once(&conn).await.unwrap());

        let t = get(&conn, &task_id);
        assert_eq!(t.status, "done");
        assert_eq!(t.result_text.as_deref(), Some("AGENT-RESULT-TEXT"));
        assert!(t.run_log.contains("claim ok attempt=1"));
        assert!(t.run_log.contains("dispatch ok"));
        assert!(t.run_log.contains("B 层反哺"));

        // B 层反哺：period_type='day'、period_key=完成日、source='ai'，含首部 + 任务 ID
        let today = db::today();
        let sections = report::sections(&conn.lock().unwrap(), period::DAY, &today).unwrap();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].source, "ai");
        assert!(sections[0].content.contains("AGENT-RESULT-TEXT"));
        assert!(sections[0].content.contains(&task_id));
        assert!(sections[0].content.contains("Fake · agent 任务完成"));

        // 联动导出：走 export_after_dates 共用 helper（日/周/月三文件，日志只看日报）
        let daily = tmp.path().join("reports").join("daily").join(format!("{today}.md"));
        assert!(daily.exists(), "导出文件应存在: {}", daily.display());
        let md = std::fs::read_to_string(&daily).unwrap();
        assert!(md.contains("AGENT-RESULT-TEXT"), "导出应含反哺摘要");
        assert!(md.contains(&task_id));
        assert!(tmp.path().join("reports").join("weekly").is_dir());
        assert!(tmp.path().join("reports").join("monthly").is_dir());
    }

    #[tokio::test]
    async fn poll_failed_requeues_then_fails_when_attempts_exhausted() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_dispatch(Ok(TaskHandle("h1".into())));
        fake.push_dispatch(Ok(TaskHandle("h2".into())));
        fake.push_poll(Ok(RunState::Failed("boom".into())));
        fake.push_poll(Ok(RunState::Failed("boom".into())));
        let sched = sched_with(&fake);
        let task_id = enqueue(&conn, &agent_id, "p");

        // 第 1 次：poll=Failed → retryable 且 attempt(1)<2 → 回 queued
        sched.run_once(&conn).await.unwrap();
        let t = get(&conn, &task_id);
        assert_eq!(t.status, "queued", "第 1 次失败应回队");
        assert_eq!(t.attempt, 1);
        assert!(t.error.is_none() && t.finished_at.is_none());
        assert!(t.run_log.contains("requeue: poll=Failed: boom"));

        // 第 2 次：attempt(2)==max → failed 终态
        sched.run_once(&conn).await.unwrap();
        let t = get(&conn, &task_id);
        assert_eq!(t.status, "failed");
        assert_eq!(t.attempt, 2);
        assert!(t.error.as_deref().unwrap().contains("boom"));
        assert_eq!(fake.dispatch_count(), 2, "共派发 2 次（max_attempts=2）");
    }

    #[tokio::test]
    async fn timeout_kills_process_and_is_terminal() {
        let (conn, agent_id, _tmp) = setup();
        // timeout_secs=0：deadline=started_at，首个 Running 即超时
        conn.lock().unwrap().execute(
            "UPDATE agent_roster SET config_json=?2 WHERE id=?1",
            rusqlite::params![agent_id, serde_json::json!({ "timeout_secs": 0, "poll_interval_secs": 0, "max_attempts": 2 }).to_string()],
        ).unwrap();
        let fake = FakeAdapter::new();
        fake.push_dispatch(Ok(TaskHandle("h-timeout".into())));
        // poll 脚本为空 → 默认 Running，循环不会自己到 Done
        let task_id = enqueue(&conn, &agent_id, "p");

        sched_with(&fake).run_once(&conn).await.unwrap();

        let t = get(&conn, &task_id);
        assert_eq!(t.status, "timeout", "超时是终态");
        assert!(t.error.as_deref().unwrap().contains("超时"), "error: {:?}", t.error);
        assert_eq!(t.attempt, 1, "timeout 不重试");
        assert_eq!(fake.kill_list(), vec!["h-timeout".to_string()], "超时必须先杀进程树");
    }

    #[tokio::test]
    async fn dispatch_retryable_error_requeues_then_succeeds() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_dispatch(Err(HarnessError::retryable("io blip")));
        fake.push_dispatch(Ok(TaskHandle("h-ok".into())));
        fake.push_poll(Ok(RunState::Done));
        let sched = sched_with(&fake);
        let task_id = enqueue(&conn, &agent_id, "p");

        sched.run_once(&conn).await.unwrap();
        let t = get(&conn, &task_id);
        assert_eq!(t.status, "queued", "瞬时 dispatch 错误应回队");
        assert_eq!(t.attempt, 1);
        assert!(t.run_log.contains("requeue: dispatch 失败: io blip"));

        sched.run_once(&conn).await.unwrap();
        let t = get(&conn, &task_id);
        assert_eq!(t.status, "done");
        assert_eq!(t.attempt, 2);
        assert_eq!(fake.dispatch_count(), 2);
    }

    #[tokio::test]
    async fn dispatch_non_retryable_error_fails_without_retry() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_dispatch(Err(HarnessError::config("command 不在白名单")));
        let task_id = enqueue(&conn, &agent_id, "p");

        sched_with(&fake).run_once(&conn).await.unwrap();

        let t = get(&conn, &task_id);
        assert_eq!(t.status, "failed", "配置类错误不可重试");
        assert!(t.error.as_deref().unwrap().contains("白名单"));
        assert_eq!(t.attempt, 1);
        assert_eq!(fake.dispatch_count(), 1, "不可重试不得二次派发");
    }

    #[tokio::test]
    async fn fetch_result_failure_goes_failed_when_not_retryable() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_dispatch(Ok(TaskHandle("h".into())));
        fake.push_poll(Ok(RunState::Done));
        fake.push_fetch(Err(HarnessError::permanent("读取 stdout 失败")));
        let task_id = enqueue(&conn, &agent_id, "p");

        sched_with(&fake).run_once(&conn).await.unwrap();

        let t = get(&conn, &task_id);
        assert_eq!(t.status, "failed");
        assert!(t.error.as_deref().unwrap().contains("fetch_result 失败"));
        assert!(t.result_text.is_none());
        // 不可重试 → 没有 B 层反哺
        let today = db::today();
        assert!(report::sections(&conn.lock().unwrap(), period::DAY, &today).unwrap().is_empty());
    }

    /// CAS 双认领竞争：两个 worker（两个连接、多线程）同时 run_once，
    /// 同一任务只被处理一次（§6.2 CAS 认领的正确性预留）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cas_double_claim_processes_task_once() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("cas.db");
        let conn = db::open_initialized(&path).unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            rusqlite::params![tmp.path().join("export").display().to_string()],
        ).unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &NewAgent { name: "Fake".into(), kind: "cli".into(), config_json: Some(base_config().to_string()), enabled: Some(true) },
        )
        .unwrap();
        let task = agent_tasks::enqueue(
            &conn,
            &agent_tasks::NewAgentTask { agent_id: agent.id.clone(), todo_id: None, prompt: "race".into(), ..Default::default() },
        )
        .unwrap();
        drop(conn);

        let fake = FakeAdapter::ok("RACE-RESULT");
        let sched_a = sched_with(&fake);
        let sched_b = sched_with(&fake);
        let path_a = path.clone();
        let path_b = path.clone();
        let (ra, rb) = tokio::join!(
            tokio::spawn(run_once_at(sched_a, path_a)),
            tokio::spawn(run_once_at(sched_b, path_b)),
        );
        let claimed: usize = [ra, rb].into_iter().map(|r| r.unwrap().unwrap() as usize).sum();
        assert_eq!(fake.dispatch_count(), 1, "任务只许派发一次，got {}", fake.dispatch_count());
        assert!(claimed >= 1);

        let conn = db::connect(&path).unwrap();
        let t = agent_tasks::get(&conn, &task.id).unwrap();
        assert_eq!(t.status, "done");
        assert_eq!(t.attempt, 1, "CAS 输家不得二次认领累加 attempt");
        assert_eq!(t.result_text.as_deref(), Some("RACE-RESULT"));
    }

    /// 取消 running 中任务：kill 被调 + 库态 failed（经注册表，调度循环执行两侧收敛）。
    #[tokio::test]
    async fn cancel_running_task_kills_and_marks_failed() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("cancel.db");
        let conn = db::open_initialized(&path).unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &NewAgent { name: "Fake".into(), kind: "cli".into(), config_json: Some(base_config().to_string()), enabled: Some(true) },
        )
        .unwrap();
        let task = agent_tasks::enqueue(
            &conn,
            &agent_tasks::NewAgentTask { agent_id: agent.id.clone(), todo_id: None, prompt: "长跑任务".into(), ..Default::default() },
        )
        .unwrap();
        drop(conn);

        let fake = FakeAdapter::new();
        fake.push_dispatch(Ok(TaskHandle("h-running".into())));
        // poll 脚本空 → 永远 Running，等待取消
        let sched = sched_with(&fake);
        let handle = sched.handle();
        let path2 = path.clone();
        let run = tokio::spawn(run_once_at(sched, path2));
        // 等调度循环进入 poll 轮询
        tokio::time::sleep(Duration::from_millis(150)).await;

        let cancel_conn = db::connect(&path).unwrap();
        let outcome = handle.cancel_task(&cancel_conn, &task.id, "用户取消").unwrap();
        assert_eq!(outcome, CancelOutcome::Accepted);

        tokio::time::timeout(Duration::from_secs(5), run).await.unwrap().unwrap().unwrap();

        let conn = db::connect(&path).unwrap();
        let t = agent_tasks::get(&conn, &task.id).unwrap();
        assert_eq!(t.status, "failed");
        assert_eq!(t.error.as_deref(), Some("用户取消"));
        assert!(t.finished_at.is_some());
        assert_eq!(fake.kill_list(), vec!["h-running".to_string()], "running 中取消必须 kill 进程");
    }

    /// 取消 queued 任务：立即标 failed，调度循环不会再认领派发。
    #[tokio::test]
    async fn cancel_queued_task_fails_immediately() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let task_id = enqueue(&conn, &agent_id, "还没跑");

        let outcome = sched.handle()
            .cancel_task(&conn.lock().unwrap(), &task_id, "排队中取消")
            .unwrap();
        assert_eq!(outcome, CancelOutcome::Accepted);

        let t = get(&conn, &task_id);
        assert_eq!(t.status, "failed");
        assert_eq!(t.error.as_deref(), Some("排队中取消"));
        assert_eq!(fake.dispatch_count(), 0, "取消的 queued 任务不得派发");
        // 调度循环扫不到可认领任务
        assert!(!sched.run_once(&conn).await.unwrap());
    }

    /// MCP 式外部取消（只标库）的收敛：调度循环 poll 期间库态被外部改为 failed →
    /// 下一检查点停止轮询、杀进程、保留外部终态（不被 Done/timeout/重试覆盖或复活）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_cancel_from_mcp_converges_poll_loop() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("ext-cancel.db");
        let conn = db::open_initialized(&path).unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &NewAgent { name: "Fake".into(), kind: "cli".into(), config_json: Some(base_config().to_string()), enabled: Some(true) },
        )
        .unwrap();
        let task = agent_tasks::enqueue(
            &conn,
            &agent_tasks::NewAgentTask { agent_id: agent.id.clone(), todo_id: None, prompt: "长跑任务".into(), ..Default::default() },
        )
        .unwrap();
        drop(conn);

        let mut fake = FakeAdapter::new();
        fake.push_dispatch(Ok(TaskHandle("h-ext".into())));
        let gate = PollGate::new();
        Arc::get_mut(&mut fake).unwrap().poll_gate = Some(gate.clone());
        let path2 = path.clone();
        let mut run = tokio::spawn(run_once_at(sched_with(&fake), path2));

        // 首个 poll 已进入的确定性信号（有界等待，不依赖 sleep/第二个 Barrier 参与者）。
        if tokio::time::timeout(Duration::from_secs(5), gate.entered.notified())
            .await
            .is_err()
        {
            run.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut run).await;
            let c = db::connect(&path).unwrap();
            let _ = agent_tasks::try_cancel_running(&c, &task.id, "test cleanup");
            panic!("调度循环未在 5s 内进入首个 poll");
        }
        let cancel_conn = db::connect(&path).unwrap();
        assert!(agent_tasks::try_cancel_running(&cancel_conn, &task.id, "MCP 取消").unwrap());
        drop(cancel_conn);
        // 取消已提交后释放首个 poll；notify_one 保留 permit，避免丢失唤醒。
        gate.release.notify_one();

        let run_result = tokio::time::timeout(Duration::from_secs(5), &mut run).await;
        if run_result.is_err() {
            // 超时主动 abort 并等待 JoinHandle 结束，再 best-effort 标库清理。
            run.abort();
            let _ = tokio::time::timeout(Duration::from_secs(2), &mut run).await;
            let c = db::connect(&path).unwrap();
            let _ = agent_tasks::try_cancel_running(&c, &task.id, "test timeout cleanup");
            panic!("外部取消后调度循环未在 5s 内收敛");
        }
        assert!(run_result.unwrap().unwrap().unwrap());

        let conn = db::connect(&path).unwrap();
        let t = agent_tasks::get(&conn, &task.id).unwrap();
        assert_eq!(t.status, "failed");
        assert_eq!(t.error.as_deref(), Some("MCP 取消"), "外部终态不得被调度循环覆盖");
        assert_eq!(fake.kill_list(), vec!["h-ext".to_string()], "外部终态仍要 best-effort 杀进程");
        assert!(t.result_text.is_none());
        assert!(t.run_log.contains("external terminal"));
        // 未 done：无 B 层反哺
        let today = db::today();
        assert!(report::sections(&conn, period::DAY, &today).unwrap().is_empty());
    }

    #[test]
    fn cancel_terminal_task_is_rejected() {
        let (conn, agent_id, _tmp) = setup();
        let sched = sched_with(&FakeAdapter::new());
        let done_task = enqueue(&conn, &agent_id, "p");
        agent_tasks::mark_done(&conn.lock().unwrap(), &done_task, "ok").unwrap();
        let outcome = sched.handle()
            .cancel_task(&conn.lock().unwrap(), &done_task, "x")
            .unwrap();
        assert_eq!(outcome, CancelOutcome::AlreadyTerminal("done".into()));
        assert_eq!(sched.handle().cancel_task(&conn.lock().unwrap(), "no-such", "x").unwrap(), CancelOutcome::NotFound);
    }

    #[test]
    fn orphan_recovery_marks_running_failed() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("orphan.db");
        let conn = db::open_initialized(&path).unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &NewAgent { name: "Fake".into(), kind: "cli".into(), config_json: Some(base_config().to_string()), enabled: Some(true) },
        )
        .unwrap();
        let orphan = agent_tasks::enqueue(
            &conn,
            &agent_tasks::NewAgentTask { agent_id: agent.id.clone(), todo_id: None, prompt: "孤儿".into(), ..Default::default() },
        )
        .unwrap();
        let queued = agent_tasks::enqueue(
            &conn,
            &agent_tasks::NewAgentTask { agent_id: agent.id.clone(), todo_id: None, prompt: "正常排队".into(), ..Default::default() },
        )
        .unwrap();
        agent_tasks::claim_next(&conn).unwrap().unwrap(); // 孤儿 → running
        drop(conn);

        orphan_recover(&path);

        let conn = db::connect(&path).unwrap();
        let t = agent_tasks::get(&conn, &orphan.id).unwrap();
        assert_eq!(t.status, "interrupted");
        assert_eq!(t.error.as_deref(), Some("process restart: orphan"));
        assert_eq!(agent_tasks::get(&conn, &queued.id).unwrap().status, "queued");
    }

    /// 摘要形态：首部 500 字符截断 + 任务 ID + worktree 分支/路径指针（H1 的头部约定行）。
    #[test]
    fn feed_summary_shape() {
        let long_tail = "x".repeat(1000);
        let result = format!("branch: agent/abcdef12\nworktree: F:\\repo-runs\\t1\\wt\n--- stdout ---\nRESULT-BODY{long_tail}");
        let s = feed_summary("Kimi", "task-123", &result);
        assert!(s.contains("Kimi · agent 任务完成"));
        assert!(s.contains("RESULT-BODY"));
        assert!(s.contains("任务 ID: task-123"));
        assert!(s.contains("分支: agent/abcdef12"));
        assert!(s.contains(r"worktree: F:\repo-runs\t1\wt"));
        // 首部截断：1000+ 个 x 不得全文进入摘要（头部行 + 500 字 + 指针行之外的内容）
        let body: String = s.chars().filter(|c| *c == 'x').collect();
        assert!(body.len() <= 500, "摘要只保留结果首部 500 字符，got {}", body.len());

        // 无 worktree 指针的适配器：只留任务 ID
        let s2 = feed_summary("Bot", "t-9", "plain text");
        assert!(s2.contains("任务 ID: t-9"));
        assert!(!s2.contains("分支:"));
    }

    // —— 会话通道 chat 轮次（V5 §11.2/§11.3）——

    fn new_session(conn: &SharedConn, agent_id: &str) -> String {
        sessions::create(
            &conn.lock().unwrap(),
            &sessions::NewSession { agent_id: agent_id.into(), ..Default::default() },
        )
        .unwrap()
        .id
    }

    fn send_turn(conn: &SharedConn, session_id: &str, content: &str) -> messages::SentTurn {
        messages::send_message(
            &conn.lock().unwrap(),
            &messages::NewMessage { session_id: session_id.into(), content: content.into() },
        )
        .unwrap()
    }

    fn turn_status(conn: &SharedConn, id: &str) -> Option<String> {
        messages::get(&conn.lock().unwrap(), id).unwrap().status
    }

    /// 轮次出队 → done：回复入库 + hub 组装历史（排除本轮占位行与空正文 assistant 行）。
    #[tokio::test]
    async fn turn_done_path_writes_reply_and_assembled_history() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sid = new_session(&conn, &agent_id);
        // 先走完一轮（done 的 assistant 正文应进下一轮的历史）
        let first = send_turn(&conn, &sid, "第一问");
        assert!(sched_with(&fake).run_once(&conn).await.unwrap());
        assert_eq!(turn_status(&conn, &first.turn.id).as_deref(), Some("done"));
        let second = send_turn(&conn, &sid, "第二问");
        assert!(sched_with(&fake).run_once(&conn).await.unwrap());

        let m = messages::get(&conn.lock().unwrap(), &second.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("done"));
        assert_eq!(m.content, "FAKE-CHAT-REPLY");
        assert!(m.finished_at.is_some());
        let envs = fake.envelopes();
        assert_eq!(envs.len(), 2);
        let h = &envs[1];
        assert_eq!(h.session_id, sid);
        assert_eq!(h.messages.len(), 3, "历史 = 第一问 + 第一答 + 第二问（排除本轮占位行）");
        let roles: Vec<&str> = h.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, vec!["user", "assistant", "user"]);
        assert_eq!(h.messages[1].content, "FAKE-CHAT-REPLY");
        assert_eq!(h.messages[2].content, "第二问");
    }

    /// 同一 FIFO（§11.3）：轮次（queued_at）与任务（created_at）先到先认领，两个方向。
    #[tokio::test]
    async fn turn_and_task_share_one_fifo_older_first() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent_id);

        // 阶段 A：轮次入队早于任务 → 轮次先被认领
        let task_a = enqueue(&conn, &agent_id, "任务A");
        let sent_a = send_turn(&conn, &sid, "问题A");
        conn.lock().unwrap().execute(
            "UPDATE agent_tasks SET created_at='2026-01-02 00:00:01' WHERE id=?1",
            [&task_a],
        ).unwrap();
        conn.lock().unwrap().execute(
            "UPDATE messages SET queued_at='2026-01-01 00:00:01' WHERE id=?1",
            [&sent_a.turn.id],
        ).unwrap();
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(turn_status(&conn, &sent_a.turn.id).as_deref(), Some("done"));
        assert_eq!(get(&conn, &task_a).status, "queued", "晚到的任务仍在排队");
        fake.push_poll(Ok(RunState::Done));
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(get(&conn, &task_a).status, "done");

        // 阶段 B：任务入队早于轮次 → 任务先被认领
        let task_b = enqueue(&conn, &agent_id, "任务B");
        let sent_b = send_turn(&conn, &sid, "问题B");
        conn.lock().unwrap().execute(
            "UPDATE agent_tasks SET created_at='2026-01-01 00:00:01' WHERE id=?1",
            [&task_b],
        ).unwrap();
        fake.push_poll(Ok(RunState::Done));
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(get(&conn, &task_b).status, "done", "早到的任务先被认领");
        assert_eq!(turn_status(&conn, &sent_b.turn.id).as_deref(), Some("pending"));
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(turn_status(&conn, &sent_b.turn.id).as_deref(), Some("done"));
        assert_eq!(fake.envelopes().len(), 2, "两个轮次各派发一次 chat");
    }

    /// 重试闸（§11.2）：retryable 且 attempt<max → 回 pending 重放；耗尽 → failed。
    #[tokio::test]
    async fn turn_retryable_requeues_then_done_then_exhausted_fails() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent_id);

        // 第 1 轮：retryable 错 → 回 pending（attempt 1），再认领 → done（attempt 2）
        fake.push_chat(Err(HarnessError::retryable("io blip")));
        let a = send_turn(&conn, &sid, "q1");
        assert!(sched.run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &a.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("pending"), "retryable 应回队");
        assert_eq!(m.attempt, 1);
        assert!(m.error.is_none() && m.finished_at.is_none());
        assert!(sched.run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &a.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("done"));
        assert_eq!(m.attempt, 2);

        // 第 2 轮：连续 retryable → attempt 耗尽 failed（max_attempts=2）
        fake.push_chat(Err(HarnessError::retryable("限流")));
        fake.push_chat(Err(HarnessError::retryable("限流")));
        let b = send_turn(&conn, &sid, "q2");
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(turn_status(&conn, &b.turn.id).as_deref(), Some("pending"));
        assert!(sched.run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &b.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert_eq!(m.attempt, 2);
        assert_eq!(m.error.as_deref(), Some("限流"));
        assert!(m.finished_at.is_some());
        assert_eq!(fake.envelopes().len(), 4, "共派发 4 次 chat（1 重试成功 + 2 耗尽）");
    }

    /// 不可重试（配置类错误）：直接 failed，不得二次派发。
    #[tokio::test]
    async fn turn_non_retryable_fails_without_retry() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_chat(Err(HarnessError::config("command 不在白名单")));
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "q");
        assert!(sched_with(&fake).run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert!(m.error.as_deref().unwrap().contains("白名单"));
        assert_eq!(m.attempt, 1);
        assert_eq!(fake.envelopes().len(), 1, "不可重试不得二次派发");
    }

    /// 轮次超时：hub 判 started_at+timeout 到点 drop chat future（KillOnDrop 杀进程树）
    /// → fail_turn，不重试（§11.2 统一 failed，轮次无 timeout 终态）。
    #[tokio::test]
    async fn turn_timeout_fails_without_retry() {
        let (conn, agent_id, _tmp) = setup();
        // timeout_secs=0：deadline=started_at，chat 一调起即超时
        // （worktree 显式 false：本用例只为超时语义，不走会话 worktree 懒创建）
        conn.lock().unwrap().execute(
            "UPDATE agent_roster SET config_json=?2 WHERE id=?1",
            rusqlite::params![agent_id, serde_json::json!({ "timeout_secs": 0, "max_attempts": 2, "worktree": false }).to_string()],
        ).unwrap();
        let fake = FakeAdapter::new();
        fake.set_chat_sleep(Duration::from_secs(60)); // 挂起，只能被 hub 超时打断
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "q");
        assert!(sched_with(&fake).run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert!(m.error.as_deref().unwrap().contains("超时"));
        assert_eq!(m.attempt, 1, "超时不重试");
        assert_eq!(fake.envelopes().len(), 1, "chat 已调起、future 被 drop");
    }

    /// H4 外部终态收敛：claim 后 chat 前轮次被外部标 failed → 不派发、不覆盖外部终态。
    #[tokio::test]
    async fn turn_external_terminal_before_chat_not_dispatched() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "q");
        // 模拟跨进程竞态：claim（running）后被外部标终态，随后调度循环走到 chat 前检查
        let claimed = messages::claim_turn(&conn.lock().unwrap(), &sent.turn.id).unwrap().unwrap();
        assert!(messages::fail_turn(&conn.lock().unwrap(), &claimed.id, "外部取消").unwrap());
        sched.process_turn(&conn, claimed).await;
        let m = messages::get(&conn.lock().unwrap(), &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert_eq!(m.error.as_deref(), Some("外部取消"), "外部终态保留不被覆盖");
        assert!(fake.envelopes().is_empty(), "外部终态后不得派发 chat");
    }

    /// 取消落在 claim 与 chat 之间（GUI 经 CancelRegistry，键 = 轮次消息 id）。
    #[tokio::test]
    async fn turn_cancel_between_claim_and_chat_marks_failed() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "q");
        sched.handle().cancel.request(&sent.turn.id, "用户取消");
        assert!(sched.run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert_eq!(m.error.as_deref(), Some("用户取消"));
        assert!(fake.envelopes().is_empty(), "取消的轮次不得派发 chat");
    }

    /// 64KB 截断在 hub 写入点：超长发回复落库时由 finish_turn 统一截断（§6 数据契约）。
    #[tokio::test]
    async fn turn_done_truncates_reply_at_hub_write_point() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_chat(Ok(ChatReply { text: "z".repeat(64 * 1024 + 100) }));
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "q");
        assert!(sched_with(&fake).run_once(&conn).await.unwrap());
        let m = messages::get(&conn.lock().unwrap(), &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("done"));
        assert!(m.content.contains("截断"), "回复超 64KB 应在写入点截断");
        assert!(m.content.contains("原始 65636 字节"), "标记含原始字节数");
    }

    /// 启动孤儿回收：残留 running 轮次标 failed；未认领的 pending 轮次不受影响。
    #[tokio::test]
    async fn orphan_recovery_marks_running_turns_failed() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("orphan-turn.db");
        let conn = db::open_initialized(&path).unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &NewAgent { name: "Fake".into(), kind: "cli".into(), config_json: Some(base_config().to_string()), enabled: Some(true) },
        )
        .unwrap();
        let sid = sessions::create(
            &conn,
            &sessions::NewSession { agent_id: agent.id.clone(), ..Default::default() },
        )
        .unwrap()
        .id;
        let sent = messages::send_message(
            &conn,
            &messages::NewMessage { session_id: sid.clone(), content: "q".into() },
        )
        .unwrap();
        messages::claim_turn(&conn, &sent.turn.id).unwrap(); // running
        drop(conn);

        orphan_recover(&path);

        let conn = db::connect(&path).unwrap();
        let m = messages::get(&conn, &sent.turn.id).unwrap();
        assert_eq!(m.status.as_deref(), Some("failed"));
        assert_eq!(m.error.as_deref(), Some("process restart: orphan"));
        // 未认领的 pending 轮次不受孤儿回收影响
        let pending = messages::send_message(
            &conn,
            &messages::NewMessage { session_id: sid, content: "q2".into() },
        )
        .unwrap();
        drop(conn);
        orphan_recover(&path);
        let conn = db::connect(&path).unwrap();
        assert_eq!(messages::get(&conn, &pending.turn.id).unwrap().status.as_deref(), Some("pending"));
    }

    /// 会话摘要反哺 B 层（S5）：归档触发，report_sections(source='ai') 只追加不覆盖
    /// （B 层不变量），并联动导出当日 Markdown（export_dir 指到临时目录）。
    #[tokio::test]
    async fn session_summary_feeds_report_appends_only() {
        let (conn, agent_id, tmp) = setup();
        let sid = new_session(&conn, &agent_id);
        let sent = send_turn(&conn, &sid, "定了：存档走原生 ResourceSaver");
        // 模拟调度循环认领完成一轮（摘要取正文，不轮空占位行）
        crate::domain::messages::finish_turn(
            &conn.lock().unwrap(),
            &sent.turn.id,
            "收到，方案已记录。",
        )
        .unwrap();

        let session = sessions::archive(&conn.lock().unwrap(), &sid).unwrap();
        assert!(session.summary.as_deref().unwrap().contains("会话归档"));
        feed_session_summary(&conn.lock().unwrap(), &session);

        let today = db::today();
        let sections = report::sections(&conn.lock().unwrap(), period::DAY, &today).unwrap();
        assert_eq!(sections.len(), 1, "反哺只追加一条");
        assert_eq!(sections[0].source, "ai");
        assert!(sections[0].content.contains("会话归档"));
        assert!(sections[0].content.contains(&sid));
        assert!(sections[0].content.contains("ResourceSaver"));

        // 只追加不覆盖：再次 feed（如未来手动触发口径）→ 两条并存
        feed_session_summary(&conn.lock().unwrap(), &session);
        let sections = report::sections(&conn.lock().unwrap(), period::DAY, &today).unwrap();
        assert_eq!(sections.len(), 2, "B 层只追加不覆盖");

        // 联动导出：当日日报文件存在且含摘要
        let daily = tmp.path().join("reports").join("daily").join(format!("{today}.md"));
        assert!(daily.exists(), "导出文件应存在: {}", daily.display());
        let md = std::fs::read_to_string(&daily).unwrap();
        assert!(md.contains("会话归档"), "导出应含会话摘要");

        // 无摘要的会话（理论防御）feed 为空操作
        let sid2 = new_session(&conn, &agent_id);
        let bare = sessions::get(&conn.lock().unwrap(), &sid2).unwrap();
        feed_session_summary(&conn.lock().unwrap(), &bare);
        let sections = report::sections(&conn.lock().unwrap(), period::DAY, &today).unwrap();
        assert_eq!(sections.len(), 2, "无摘要不得写 B 层");
    }

    /// S6：首轮派发懒创建会话 worktree 并回填；第二轮沿用同一目录（幂等）。
    #[tokio::test]
    async fn turn_dispatch_creates_and_reuses_session_worktree() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);

        let (conn, _agent_id, _tmp2) = setup();
        let agent = agents::create_legacy_for_test(
            &conn.lock().unwrap(),
            &NewAgent {
                name: "Wt".into(),
                kind: "cli".into(),
                config_json: Some(serde_json::json!({
                    "timeout_secs": 1800, "poll_interval_secs": 0, "max_attempts": 2,
                    "worktree": true, "repo_path": repo.display().to_string(),
                }).to_string()),
                enabled: Some(true),
            },
        )
        .unwrap();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent.id);

        // 首轮：懒创建 + 回填，chat 正常完成
        let first = send_turn(&conn, &sid, "第一问");
        assert!(sched.run_once(&conn).await.unwrap());
        let s = sessions::get(&conn.lock().unwrap(), &sid).unwrap();
        let wt_dir = s.worktree_dir.clone().unwrap();
        assert!(wt_dir.contains("session-"), "会话目录: {wt_dir}");
        assert!(Path::new(&wt_dir).join(".git").exists(), "worktree 已建成: {wt_dir}");
        let short = &sid[..sid.len().min(8)];
        assert_eq!(s.branch.as_deref(), Some(format!("agent/{short}").as_str()));
        assert_eq!(turn_status(&conn, &first.turn.id).as_deref(), Some("done"));

        // 第二轮：沿用同一 worktree（不新建第二个目录）
        let second = send_turn(&conn, &sid, "第二问");
        assert!(sched.run_once(&conn).await.unwrap());
        assert_eq!(turn_status(&conn, &second.turn.id).as_deref(), Some("done"));
        let s2 = sessions::get(&conn.lock().unwrap(), &sid).unwrap();
        assert_eq!(s2.worktree_dir.as_deref(), Some(wt_dir.as_str()), "多轮复用同一 worktree");
        let runs_dir = repo.with_file_name(format!("{}-runs", repo.file_name().unwrap().to_string_lossy()));
        let session_dirs: Vec<_> = std::fs::read_dir(&runs_dir).unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("session-"))
            .collect();
        assert_eq!(session_dirs.len(), 1, "只建一个会话 worktree");
        // 收尾：git worktree remove 由测试自身清理（归档不自动清是产品口径）
        git(&["worktree", "remove", "--force", &wt_dir]);
    }

    /// config 缺 worktree 字段 → 缺省隔离——会话通道同样
    /// 懒建会话 worktree（hub 门与 CliConfig::parse 同口径）。
    #[tokio::test]
    async fn session_worktree_created_when_worktree_field_missing() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "init"]);

        let (conn, _agent_id, _tmp2) = setup();
        let agent = agents::create_legacy_for_test(
            &conn.lock().unwrap(),
            &NewAgent {
                name: "WtDefault".into(),
                kind: "cli".into(),
                // 缺 worktree 字段（安全默认：隔离）
                config_json: Some(serde_json::json!({
                    "timeout_secs": 1800, "poll_interval_secs": 0, "max_attempts": 2,
                    "repo_path": repo.display().to_string(),
                }).to_string()),
                enabled: Some(true),
            },
        )
        .unwrap();
        let fake = FakeAdapter::new();
        let sched = sched_with(&fake);
        let sid = new_session(&conn, &agent.id);

        let sent = send_turn(&conn, &sid, "缺省也要隔离");
        assert!(sched.run_once(&conn).await.unwrap());
        let s = sessions::get(&conn.lock().unwrap(), &sid).unwrap();
        let wt_dir = s.worktree_dir.clone().expect("缺 worktree 字段应懒建会话 worktree（安全默认）");
        assert!(Path::new(&wt_dir).join(".git").exists(), "worktree 已建成: {wt_dir}");
        assert_eq!(turn_status(&conn, &sent.turn.id).as_deref(), Some("done"));
        git(&["worktree", "remove", "--force", &wt_dir]);
    }

    /// S6：agent_tasks.session_id 非空的任务沿用会话 worktree（不另建任务 worktree）；
    /// 无 session_id 的任务保持 V3 行为（work_dir = None）。
    #[tokio::test]
    async fn task_dispatch_reuses_session_worktree() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_poll(Ok(RunState::Done));
        fake.push_poll(Ok(RunState::Done));
        let sched = sched_with(&fake);

        // 会话 worktree 由夹具直接回填（生产口径见 turn_dispatch_creates_and_reuses_*）
        let sid = new_session(&conn, &agent_id);
        let s = sessions::set_worktree(
            &conn.lock().unwrap(),
            &sid,
            r"F:\repo-runs\session-abc\wt",
            "agent/abcdef12",
        )
        .unwrap();

        // 任务 A：回填 session_id → 派发信封带会话 worktree
        let task_a = enqueue(&conn, &agent_id, "会话内任务");
        conn.lock().unwrap().execute(
            "UPDATE agent_tasks SET session_id=?2 WHERE id=?1",
            rusqlite::params![task_a, sid],
        ).unwrap();
        assert!(sched.run_once(&conn).await.unwrap());
        let envs = fake.task_envelopes();
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].work_dir.as_deref(), s.worktree_dir.as_deref());
        assert_eq!(envs[0].work_dir_branch.as_deref(), Some("agent/abcdef12"));
        assert_eq!(get(&conn, &task_a).status, "done");

        // 任务 B：无 session_id → V3 旧行为（None = 每任务一个 worktree 由适配器决定）
        let task_b = enqueue(&conn, &agent_id, "会话外任务");
        assert!(sched.run_once(&conn).await.unwrap());
        let envs = fake.task_envelopes();
        assert_eq!(envs.len(), 2);
        assert!(envs[1].work_dir.is_none(), "会话外任务不得沿用会话 worktree");
        assert_eq!(get(&conn, &task_b).status, "done");
    }

    /// V5 S7 ③：析出待办走任务通道的生产写入侧接通——dispatch_todo 回填
    /// agent_tasks.session_id → 派发信封带会话 worktree（S6 消费点）与会话来源
    /// （env 注入依据），不另建任务 worktree。
    #[tokio::test]
    async fn extracted_todo_dispatch_inherits_session_worktree() {
        let (conn, agent_id, _tmp) = setup();
        let fake = FakeAdapter::new();
        fake.push_poll(Ok(RunState::Done));
        let sched = sched_with(&fake);

        // 会话已回填 worktree（S6 懒创建口径见 turn_dispatch_creates_and_reuses_*）
        let sid = new_session(&conn, &agent_id);
        sessions::set_worktree(
            &conn.lock().unwrap(),
            &sid,
            r"F:\repo-runs\session-abc\wt",
            "agent/abcdef12",
        )
        .unwrap();

        // 析出待办（GUI 手动提升 / agent 经 MCP 自建同一张指针）→ 指派 → 派发
        let todo = crate::domain::todos::create(
            &conn.lock().unwrap(),
            &crate::domain::todos::NewTodo {
                title: "析出的待办".into(),
                session_id: Some(sid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        crate::domain::todos::assign_agent(&conn.lock().unwrap(), &todo.id, Some(&agent_id)).unwrap();
        let task = crate::domain::agent_dispatch::dispatch_todo(&conn.lock().unwrap(), &todo.id).unwrap();
        assert_eq!(task.session_id.as_deref(), Some(sid.as_str()), "派发回填会话指针");
        assert!(task.prompt.contains("【会话来源】"));

        assert!(sched.run_once(&conn).await.unwrap());
        let envs = fake.task_envelopes();
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].session_id.as_deref(), Some(sid.as_str()), "信封带会话来源");
        assert_eq!(envs[0].work_dir.as_deref(), Some(r"F:\repo-runs\session-abc\wt"), "沿用会话 worktree");
        assert_eq!(envs[0].work_dir_branch.as_deref(), Some("agent/abcdef12"));
        assert_eq!(get(&conn, &task.id).status, "done");
    }

    /// 高#1：config 缺 repo_path 时的 best-effort 注入链——显式值不被覆盖；
    /// 缺省/空串 → settings agent.default_repo 命中；settings 没有 → exe 探测兜底
    /// （测试二进制在 target/ 下，探测必中本仓，故「全空留 None」态在本机不可达）。
    #[test]
    fn inject_default_repo_chain() {
        let (conn, _agent_id, tmp) = setup();
        // 显式值优先，不被覆盖
        let mut cfg = serde_json::json!({ "repo_path": "D:\\explicit" });
        inject_default_repo(&conn, &mut cfg);
        assert_eq!(cfg["repo_path"], "D:\\explicit");
        // 缺省 → settings 命中（校验器要求已存在目录，用 TempDir）
        crate::domain::settings::set(
            &conn.lock().unwrap(),
            "agent.default_repo",
            &tmp.path().display().to_string(),
        )
        .unwrap();
        let mut cfg = serde_json::json!({});
        inject_default_repo(&conn, &mut cfg);
        assert_eq!(cfg["repo_path"], tmp.path().display().to_string());
        // 空串视为缺省
        let mut cfg = serde_json::json!({ "repo_path": "  " });
        inject_default_repo(&conn, &mut cfg);
        assert_eq!(cfg["repo_path"], tmp.path().display().to_string());
        // 非对象 cfg 不注入也不 panic（适配器侧自会报「必须是 JSON 对象」）
        let mut cfg = serde_json::json!(null);
        inject_default_repo(&conn, &mut cfg);
        assert!(cfg.get("repo_path").is_none());
    }

    /// S6 修复：session_id 为 NULL（无会话任务）时 worktree 解析安静返回 None——
    /// Ok(None) 而非报错（旧实现对可空列按非空 String 读，Invalid column type Null
    /// 被上层兜成 None 但每派发一条刷一条「解析失败」噪音日志）。
    #[test]
    fn task_session_worktree_quiet_none_without_session() {
        let (conn, agent_id, _tmp) = setup();
        let task_id = enqueue(&conn, &agent_id, "无会话任务");
        let conn = conn.lock().unwrap();
        let task = agent_tasks::get(&conn, &task_id).unwrap();
        let raw: Option<String> = conn
            .query_row("SELECT session_id FROM agent_tasks WHERE id=?1", [&task_id], |r| r.get(0))
            .unwrap();
        assert!(raw.is_none(), "夹具任务应无 session_id（NULL）");
        assert_eq!(task_session_worktree(&conn, &task).unwrap(), None);
    }
}
