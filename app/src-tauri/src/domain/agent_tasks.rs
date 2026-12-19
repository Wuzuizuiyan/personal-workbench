//! agent 任务队列（agent_tasks）：入队、CAS 认领、状态推进、运行日志。
//! **status 唯一写入点纪律**（对齐 todos.status 双写点收敛）：本模块的
//! claim_next / mark_done / mark_failed / mark_timeout / requeue /
//! cancel_running_for_todo 之外，任何地方不得 UPDATE agent_tasks.status。
//! 终态推进的生产路径只走 CAS 系（finalize_cas / requeue_cas / try_cancel_*，
//! 带 status='running' 守卫）；非 CAS 的 mark_done / mark_failed / mark_timeout
//! 是测试专用入口（#[cfg(test)]，评审 低#7 收口）。

use super::model::AgentTask;
use crate::db;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// 状态机（V8 扩展）：旧五态 + 等待审批 / 取消 / 重启中断。
/// running 唯一入口仍是 CAS 认领；等待审批的持久化状态不占调度 worker。
pub const STATUSES: &[&str] = &[
    "queued",
    "awaiting_approval",
    "running",
    "done",
    "failed",
    "timeout",
    "cancelled",
    "interrupted",
];

fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "done" | "failed" | "timeout" | "cancelled" | "interrupted"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewAgentTask {
    pub agent_id: String,
    pub todo_id: Option<String>,
    pub prompt: String,
    pub idem_key: Option<String>, // 幂等键；预留列（§6.4），本期不做去重
    /// 会话内派生任务指针（V5 S7）：析出待办派发时随 todo.session_id 回填；
    /// 独立任务 / 会话外任务恒 None。
    pub session_id: Option<String>,
    /// 任务执行会话（V8）：与来源 session_id 分离；授权对象。
    pub execution_session_id: Option<String>,
    /// 派发审批请求 id（V8）：非空 = 该任务经审批创建/批准。
    pub approval_id: Option<String>,
    /// 批准时授予执行会话的普通写入范围（V8）。
    pub scopes: Vec<String>,
}

fn row_to_task(r: &rusqlite::Row) -> rusqlite::Result<AgentTask> {
    Ok(AgentTask {
        id: r.get("id")?,
        todo_id: r.get("todo_id")?,
        agent_id: r.get("agent_id")?,
        prompt: r.get("prompt")?,
        status: r.get("status")?,
        attempt: r.get("attempt")?,
        run_log: r.get("run_log")?,
        result_text: r.get("result_text")?,
        error: r.get("error")?,
        idem_key: r.get("idem_key")?,
        session_id: r.get("session_id")?,
        execution_session_id: r.get("execution_session_id")?,
        approval_id: r.get("approval_id")?,
        scopes_json: r.get("scopes_json")?,
        queued_at: r.get("queued_at")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<AgentTask> {
    conn.query_row(
        "SELECT * FROM agent_tasks WHERE id=?1 AND deleted=0",
        [id],
        row_to_task,
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => super::validation("任务不存在或已删除"),
        other => other.into(),
    })
}

/// 入队：prompt 为调用方组装好的完整文本快照（派发后改待办不影响已入队语义）。
pub fn enqueue(conn: &Connection, input: &NewAgentTask) -> anyhow::Result<AgentTask> {
    enqueue_with_status(conn, input, "queued")
}

/// 指定初始状态入队（V8）：Pi 任务先 `awaiting_approval` 持久化，GUI 确认后 CAS 转 queued。
/// `awaiting_approval|queued` 都受同待办唯一活动任务索引约束（R2）。
pub fn enqueue_with_status(
    conn: &Connection,
    input: &NewAgentTask,
    status: &str,
) -> anyhow::Result<AgentTask> {
    if input.prompt.trim().is_empty() {
        return Err(super::validation("任务 prompt 不能为空"));
    }
    if !matches!(status, "queued" | "awaiting_approval") {
        return Err(super::validation(format!("非法入队状态: {status}")));
    }
    super::agents::get(conn, &input.agent_id)?; // FK 之外的友好校验（含软删除可见性）
    if let Some(tid) = &input.todo_id {
        super::todos::get(conn, tid)?;
    }
    if let Some(sid) = &input.session_id {
        super::sessions::get(conn, sid)?; // 会话内派生指针（V5 S7）：同款友好校验
    }
    if let Some(sid) = &input.execution_session_id {
        super::sessions::get(conn, sid)?; // V8：执行会话与来源会话分离，仍须存在
    }
    let scopes_json = serde_json::to_string(&input.scopes)?;
    let id = db::new_id();
    let now = db::now_ts();
    let inserted = conn.execute(
        "INSERT INTO agent_tasks
           (id, agent_id, todo_id, prompt, status, idem_key, session_id,
            execution_session_id, approval_id, scopes_json, queued_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?11)",
        rusqlite::params![
            id,
            input.agent_id,
            input.todo_id,
            input.prompt,
            status,
            input.idem_key,
            input.session_id,
            input.execution_session_id,
            input.approval_id,
            scopes_json,
            now
        ],
    );
    if let Err(e) = inserted {
        // R2 的数据库原子约束：同待办已有一条活动任务（含等待审批）。
        let msg = e.to_string();
        if msg.contains("UNIQUE constraint failed: agent_tasks.todo_id") {
            return Err(super::validation(
                "该待办已有等待审批、排队或运行中的 agent 任务，请先取消或等待审批",
            ));
        }
        return Err(e.into());
    }
    get(conn, &id)
}

/// 派发审批通过：CAS awaiting_approval → queued，并写执行会话（幂等：非 awaiting 返回 false）。
pub fn approve_queued(
    conn: &Connection,
    id: &str,
    execution_session_id: &str,
) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks
            SET status='queued', execution_session_id=?2, queued_at=?3, error=NULL, updated_at=?3
          WHERE id=?1 AND status='awaiting_approval'",
        rusqlite::params![id, execution_session_id, now],
    )?;
    Ok(n > 0)
}

/// 审批被拒/撤销：CAS awaiting_approval → cancelled（幂等：非 awaiting 返回 false）。
pub fn cancel_awaiting_approval(conn: &Connection, id: &str, reason: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks
            SET status='cancelled', error=?2, finished_at=?3, updated_at=?3
          WHERE id=?1 AND status='awaiting_approval'",
        rusqlite::params![id, reason, now],
    )?;
    Ok(n > 0)
}

/// Pi 任务启动：CAS queued → running（轮次被认领时调用；running 唯一入口）。
pub fn start_pi_task(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks SET status='running', started_at=?2, attempt=attempt+1, updated_at=?2
          WHERE id=?1 AND status='queued'",
        rusqlite::params![id, now],
    )?;
    Ok(n > 0)
}

/// Pi 任务失败/中断终态：允许 queued/running → cancelled/failed/interrupted（done 只走 finalize_pi_task）。
pub fn fail_pi_task_from_active(conn: &Connection, id: &str, status: &str, error: &str) -> anyhow::Result<bool> {
    if !matches!(status, "cancelled" | "failed" | "interrupted" | "timeout") {
        return Err(super::validation(format!("非法任务失败终态: {status}")));
    }
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks
            SET status=?2, error=?3, finished_at=?4, updated_at=?4
          WHERE id=?1 AND status IN ('queued','running','awaiting_approval')",
        rusqlite::params![id, status, error, now],
    )?;
    Ok(n > 0)
}

/// Pi 任务终态（CAS running → terminal）：done 写 result_text，其余写 error。
pub fn finalize_pi_task(
    conn: &Connection,
    id: &str,
    status: &str,
    result_text: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<bool> {
    if !is_terminal(status) {
        return Err(super::validation(format!("非法任务终态: {status}")));
    }
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks
            SET status=?2, result_text=?3, error=?4, finished_at=?5, updated_at=?5
          WHERE id=?1 AND status='running'",
        rusqlite::params![id, status, result_text, error, now],
    )?;
    Ok(n > 0)
}

/// CAS 认领：先取最早入队的 queued 行，再原子 UPDATE … WHERE status='queued'。
/// 并发双 worker 下后到者 CAS 影响 0 行 → 返回 None（正确性预留，§6.2）。
/// 认领成功即写入 running + started_at + attempt+1——这是 running 态的唯一入口。
/// 排序 created_at 优先；秒级同值时按 rowid 兜底（同秒内入队 = 物理插入序，FIFO 稳定）。
/// V8：旧调度器只认领非 Pi agent 的任务；Pi 轮次由 `pi` 宿主单许可调度器处理。
pub fn claim_next(conn: &Connection) -> anyhow::Result<Option<AgentTask>> {
    let id: Option<String> = conn
        .query_row(
            "SELECT id FROM agent_tasks WHERE deleted=0 AND status='queued'
               AND agent_id IN (SELECT id FROM agent_roster WHERE deleted=0 AND kind != 'pi')
             ORDER BY created_at, rowid LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(None) };
    let n = conn.execute(
        "UPDATE agent_tasks SET status='running', started_at=?2, attempt=attempt+1, updated_at=?2
         WHERE id=?1 AND status='queued'",
        rusqlite::params![id, db::now_ts()],
    )?;
    if n == 0 {
        return Ok(None); // 被别的 worker 抢走
    }
    Ok(Some(get(conn, &id)?))
}

/// 可选 status / todo_id 过滤（看板卡片「此待办跑过哪些 agent」用 todo_id 维度）。
pub fn list(
    conn: &Connection,
    status: Option<&str>,
    todo_id: Option<&str>,
) -> anyhow::Result<Vec<AgentTask>> {
    if let Some(s) = status {
        if !STATUSES.contains(&s) {
            return Err(super::validation(format!("非法任务状态：{s}（仅支持 {}）", STATUSES.join(" / "))));
        }
    }
    let mut sql = String::from("SELECT * FROM agent_tasks WHERE deleted=0");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(s) = status {
        sql.push_str(" AND status = ?");
        params.push(Box::new(s.to_string()));
    }
    if let Some(t) = todo_id {
        sql.push_str(" AND todo_id = ?");
        params.push(Box::new(t.to_string()));
    }
    sql.push_str(" ORDER BY created_at, id");
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_task)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// run_log 追加：关键节点追加一行时间戳事件（设计文档 §6.3）。
/// 若任务已处终态，追加后截断保留首尾 50 行（开放问题 #2 的收敛策略）。
/// 失败不阻断主流程的约定由调用方保证（调度循环侧处理）。
/// 读-改-写包在可组合事务内（评审 低#7）：GUI 调度循环与 MCP 进程可并发
/// 追加同一任务的 run_log，裸读-改-写互相覆盖（最后写者赢、丢事件）。
/// 独立调用 = BEGIN IMMEDIATE；被 Pi 宿主外层事务包裹时 = SAVEPOINT（不能嵌套 BEGIN）。
pub fn append_run_log(conn: &Connection, id: &str, event: &str) -> anyhow::Result<()> {
    super::with_immediate_tx(conn, |tx| {
        let t = get(tx, id)?;
        let mut log = format!("{}{} {}\n", t.run_log, db::now_ts(), event);
        if is_terminal(&t.status) {
            log = truncate_log(&log);
        }
        tx.execute(
            "UPDATE agent_tasks SET run_log=?2, updated_at=?3 WHERE id=?1",
            rusqlite::params![id, log, db::now_ts()],
        )?;
        Ok(())
    })
}

/// 终态截断：保留首尾各 KEEP 行，中间以带省略行数的标记行替代。
fn truncate_log(log: &str) -> String {
    const KEEP: usize = 50;
    let lines: Vec<&str> = log.lines().collect();
    if lines.len() <= KEEP * 2 + 1 {
        return log.to_string();
    }
    let omitted = lines.len() - KEEP * 2;
    let mut out = lines[..KEEP].join("\n");
    out.push_str(&format!("\n... [截断：共 {} 行，省略中间 {} 行] ...\n", lines.len(), omitted));
    out.push_str(&lines[lines.len() - KEEP..].join("\n"));
    out
}

/// 三个终态推进的公共落点：写 status/error/result_text/finished_at，run_log 终态截断。
/// 仅测试用（评审 低#7）：无 status 守卫，生产终态推进只走 finalize_cas 系。
#[cfg(test)]
fn finalize(
    conn: &Connection,
    id: &str,
    status: &str,
    error: Option<&str>,
    result_text: Option<&str>,
) -> anyhow::Result<AgentTask> {
    let t = get(conn, id)?;
    let log = truncate_log(&t.run_log);
    let now = db::now_ts();
    conn.execute(
        "UPDATE agent_tasks SET status=?2, error=?3, result_text=?4, finished_at=?5,
            run_log=?6, updated_at=?5
         WHERE id=?1",
        rusqlite::params![id, status, error, result_text, now, log],
    )?;
    get(conn, id)
}

/// poll=Done 且 fetch_result 成功后的终态（结果正文入库的唯一落点）。
/// 测试造终态数据用；生产路径是 finalize_cas（带 status='running' 守卫）。
#[cfg(test)]
pub fn mark_done(conn: &Connection, id: &str, result_text: &str) -> anyhow::Result<AgentTask> {
    finalize(conn, id, "done", None, Some(result_text))
}

/// 终态 failed：非零退出 / 不可重试错误 / fetch_result 失败 / 取消（见 cancel_running_for_todo）。
/// 测试造终态数据用；生产路径是 finalize_cas（带 status='running' 守卫）。
#[cfg(test)]
pub fn mark_failed(conn: &Connection, id: &str, error: &str) -> anyhow::Result<AgentTask> {
    finalize(conn, id, "failed", Some(error), None)
}

/// 终态 timeout：由 hub 判 started_at+timeout 超时后推进；超时不再重试（§6.1）。
/// 测试造终态数据用；生产路径是 finalize_cas（带 status='running' 守卫）。
#[cfg(test)]
pub fn mark_timeout(conn: &Connection, id: &str, error: &str) -> anyhow::Result<AgentTask> {
    finalize(conn, id, "timeout", Some(error), None)
}

/// 重试回队（仅 retryable 错误，调度循环判定）：回 queued，清 error/finished_at，
/// started_at/attempt 保留作尝试历史，run_log 不截断（任务仍活跃）。
pub fn requeue(conn: &Connection, id: &str) -> anyhow::Result<AgentTask> {
    get(conn, id)?;
    conn.execute(
        "UPDATE agent_tasks SET status='queued', queued_at=?2, finished_at=NULL, error=NULL,
            updated_at=?2
         WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    get(conn, id)
}

/// 看板拖回「待办」时调用：该 todo 的 running/queued 任务全部标 failed（error=reason）。
/// 只动库状态，杀进程由调用方（调度器）据返回 id 列表执行；done/timeout 历史不动。
pub fn cancel_running_for_todo(
    conn: &Connection,
    todo_id: &str,
    reason: &str,
) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_tasks
         WHERE deleted=0 AND todo_id=?1 AND status IN ('running','queued','awaiting_approval')
         ORDER BY created_at, id",
    )?;
    let ids: Vec<String> = stmt
        .query_map([todo_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if ids.is_empty() {
        return Ok(ids);
    }
    let now = db::now_ts();
    for id in &ids {
        // 单条原子 UPDATE（跨进程并发下不丢状态）；status 仍在本模块内收敛
        conn.execute(
            "UPDATE agent_tasks SET status='failed', error=?2, finished_at=?3, updated_at=?3
             WHERE id=?1 AND status IN ('running','queued','awaiting_approval')",
            rusqlite::params![id, reason, now],
        )?;
        let t = get(conn, id)?;
        let log = truncate_log(&t.run_log);
        conn.execute(
            "UPDATE agent_tasks SET run_log=?2 WHERE id=?1",
            rusqlite::params![id, log],
        )?;
    }
    Ok(ids)
}

/// 取消通道的 queued 侧（调度器 cancel_task 用）：只有仍处 queued 的行被标 failed
/// （CAS，防与 claim_next 的认领竞态互相覆盖——claim 赢了就转 running 取消路径）。
/// 返回 true=已取消；false=行已被认领（转 running），调用方走 CancelRegistry。
pub fn try_cancel_queued(conn: &Connection, id: &str, reason: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks SET status='failed', error=?2, finished_at=?3, updated_at=?3
         WHERE id=?1 AND status='queued'",
        rusqlite::params![id, reason, now],
    )?;
    if n == 0 {
        return Ok(false);
    }
    let t = get(conn, id)?;
    let log = truncate_log(&t.run_log);
    conn.execute(
        "UPDATE agent_tasks SET run_log=?2 WHERE id=?1",
        rusqlite::params![id, log],
    )?;
    Ok(true)
}

/// 只读当前 status（调度循环跨进程收敛检查用：poll 周期内一次轻量读，不取整行）。
pub fn status(conn: &Connection, id: &str) -> anyhow::Result<String> {
    Ok(conn.query_row(
        "SELECT status FROM agent_tasks WHERE id=?1 AND deleted=0",
        [id],
        |r| r.get(0),
    )?)
}

/// 调度循环终态推进的 CAS 版：仅当库态仍是 running 才写终态。
/// 跨进程收敛（H4）：MCP cancel_task 等外部取消把任务标 failed 后，GUI 调度循环即便
/// poll 到 Done / 超时 / 走重试闸，也不得覆盖外部终态、更不得 requeue 复活。
/// 返回 true = 本次写入生效；false = 库态已被外部改为终态，调用方只补日志不动 status。
pub fn finalize_cas(
    conn: &Connection,
    id: &str,
    status: &str,
    error: Option<&str>,
    result_text: Option<&str>,
) -> anyhow::Result<bool> {
    let t = get(conn, id)?;
    let log = truncate_log(&t.run_log);
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks SET status=?2, error=?3, result_text=?4, finished_at=?5,
            run_log=?6, updated_at=?5
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, status, error, result_text, now, log],
    )?;
    Ok(n > 0)
}

/// requeue 的 CAS 版（调度循环专用）：仅当库态仍是 running 才回队。
/// 外部已标终态时返回 false——重试不得复活被 MCP 取消的任务。
pub fn requeue_cas(conn: &Connection, id: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let n = conn.execute(
        "UPDATE agent_tasks SET status='queued', queued_at=?2, finished_at=NULL, error=NULL,
            updated_at=?2
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(n > 0)
}

/// MCP 等外部进程的取消通道（running 侧）：CAS 标 failed（error=reason）。
/// MCP 进程无调度循环，取消只能标库；收敛约定：GUI 调度循环在下一 poll 周期
/// （或 dispatch/finalize 的 CAS）发现非 running 即收——杀进程 + 保留本终态，不覆盖。
/// 返回 true = 已标 failed；false = 行已非 running（被并发终态），调用方按终态处理。
pub fn try_cancel_running(conn: &Connection, id: &str, reason: &str) -> anyhow::Result<bool> {
    get(conn, id)?;
    let now = db::now_ts();
    let n = conn.execute(
        "UPDATE agent_tasks SET status='failed', error=?2, finished_at=?3, updated_at=?3
         WHERE id=?1 AND status='running'",
        rusqlite::params![id, reason, now],
    )?;
    if n == 0 {
        return Ok(false);
    }
    let t = get(conn, id)?;
    let log = truncate_log(&t.run_log);
    conn.execute(
        "UPDATE agent_tasks SET run_log=?2 WHERE id=?1",
        rusqlite::params![id, log],
    )?;
    Ok(true)
}

/// 启动孤儿回收：把库内残留的 running 任务全部标 interrupted（error=reason）。
/// V8 起重启不自动继续曾运行内容；Pi 宿主启动时调用 `interrupt_orphans`。
pub fn fail_orphans(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM agent_tasks WHERE deleted=0 AND status='running'
         ORDER BY created_at, id",
    )?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &ids {
        let now = db::now_ts();
        conn.execute(
            "UPDATE agent_tasks SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
             WHERE id=?1 AND status='running'",
            rusqlite::params![id, reason, now],
        )?;
        append_run_log(conn, id, "interrupted: 进程重启，未完成内容不自动继续")?;
    }
    Ok(ids)
}

/// 旧通道收敛：只失败非 Pi 的 running 任务，Pi 任务由 scheduler owner 的
/// startup_interrupt 在同一收敛链中处理（避免第二 GUI 改掉首进程运行状态）。
pub fn fail_orphans_excluding_pi(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT t.id FROM agent_tasks t JOIN agent_roster a ON a.id=t.agent_id
          WHERE t.deleted=0 AND t.status='running' AND a.kind!='pi'
          ORDER BY t.created_at, t.id",
    )?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &ids {
        let now = db::now_ts();
        conn.execute(
            "UPDATE agent_tasks SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
             WHERE id=?1 AND status='running'",
            rusqlite::params![id, reason, now],
        )?;
        append_run_log(conn, id, "interrupted: 进程重启，未完成内容不自动继续")?;
    }
    Ok(ids)
}
/// 已批准的 Pi 任务若仍 queued（尚未开始执行），重启不自动续跑：转 interrupted，
/// 保留 prompt/授权待用户手动重新派发；awaiting_approval 请求保持 pending 不失效。
pub fn interrupt_queued_pi_tasks(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT t.id FROM agent_tasks t JOIN agent_roster a ON a.id=t.agent_id
          WHERE t.deleted=0 AND t.status='queued' AND a.kind='pi' ORDER BY t.created_at, t.id",
    )?;
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    drop(stmt);
    for id in &ids {
        let now = db::now_ts();
        conn.execute(
            "UPDATE agent_tasks SET status='interrupted', error=?2, finished_at=?3, updated_at=?3
              WHERE id=?1 AND status='queued'",
            rusqlite::params![id, reason, now],
        )?;
        append_run_log(conn, id, "interrupted: 进程重启，已批准任务不自动续跑")?;
    }
    Ok(ids)
}
/// V8 显式命名：重启中断（语义同 fail_orphans，保留旧名供旧调度器调用）。
pub fn interrupt_orphans(conn: &Connection, reason: &str) -> anyhow::Result<Vec<String>> {
    fail_orphans(conn, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String, String) {
        let conn = crate::db::test_conn();
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let todo = crate::domain::todos::create(
            &crate::db::context(&conn),
            &crate::domain::todos::NewTodo { title: "t".into(), ..Default::default() },
        )
        .unwrap();
        (conn, agent.id, todo.id)
    }

    #[test]
    fn missing_task_get_has_domain_error_message() {
        let conn = crate::db::test_conn();
        let err = get(&conn, "no-such-task").unwrap_err().to_string();
        assert!(err.contains("任务不存在或已删除"), "{err}");
    }
    fn new_task(agent_id: &str, todo_id: Option<&str>, prompt: &str) -> NewAgentTask {
        NewAgentTask {
            agent_id: agent_id.into(),
            todo_id: todo_id.map(Into::into),
            prompt: prompt.into(),
            ..Default::default()
        }
    }

    #[test]
    fn enqueue_validation() {
        let (conn, agent_id, todo_id) = setup();
        assert!(enqueue(&conn, &new_task(&agent_id, None, "  ")).is_err());
        assert!(enqueue(&conn, &new_task("no-such", None, "p")).is_err());
        assert!(enqueue(&conn, &new_task(&agent_id, Some("no-such"), "p")).is_err());
        let t = enqueue(&conn, &new_task(&agent_id, Some(&todo_id), "完整 prompt")).unwrap();
        assert_eq!(t.status, "queued");
        assert_eq!(t.attempt, 0);
        assert!(t.queued_at.is_some() && t.started_at.is_none() && t.finished_at.is_none());
        assert_eq!(t.prompt, "完整 prompt");
    }

    /// V5 S7：会话内派生指针写入侧——带 session_id 回填（沿用会话 worktree 的依据），
    /// 无指针恒 NULL（V3 旧行为），不存在的会话友好报错。
    #[test]
    fn enqueue_writes_session_pointer() {
        let (conn, agent_id, _todo_id) = setup();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent_id.clone(), ..Default::default() },
        )
        .unwrap()
        .id;
        let t = enqueue(
            &conn,
            &NewAgentTask { session_id: Some(sid.clone()), ..new_task(&agent_id, None, "会话内任务") },
        )
        .unwrap();
        assert_eq!(t.session_id.as_deref(), Some(sid.as_str()));
        let plain = enqueue(&conn, &new_task(&agent_id, None, "会话外任务")).unwrap();
        assert!(plain.session_id.is_none());
        assert!(enqueue(
            &conn,
            &NewAgentTask { session_id: Some("no-such".into()), ..new_task(&agent_id, None, "p") },
        )
        .is_err());
    }

    #[test]
    fn claim_next_fifo_and_cas() {
        let (conn, agent_id, _todo_id) = setup();
        // 两次认领按入队 FIFO 拿走两个任务、第三次 None（同秒入队由 rowid 兜底排序）。
        let t1 = enqueue(&conn, &new_task(&agent_id, None, "one")).unwrap();
        let t2 = enqueue(&conn, &new_task(&agent_id, None, "two")).unwrap();
        let c1 = claim_next(&conn).unwrap().unwrap();
        assert_eq!(c1.id, t1.id);
        assert_eq!(c1.status, "running");
        assert_eq!(c1.attempt, 1);
        assert!(c1.started_at.is_some());
        // running 中的任务不会被再次认领（CAS 条件）
        let c2 = claim_next(&conn).unwrap().unwrap();
        assert_eq!(c2.id, t2.id);
        assert!(claim_next(&conn).unwrap().is_none());
        // 重试回队后可再认领，attempt 累加、历史 started_at 保留
        let t2 = requeue(&conn, &c2.id).unwrap();
        assert_eq!(t2.status, "queued");
        assert!(t2.error.is_none() && t2.finished_at.is_none());
        assert_eq!(t2.attempt, 1);
        let c2b = claim_next(&conn).unwrap().unwrap();
        assert_eq!(c2b.id, t2.id);
        assert_eq!(c2b.attempt, 2);
        assert!(c2b.started_at.is_some());
        // 不存在的 id 直接 requeue 报错
        assert!(requeue(&conn, &format!("{}x", t1.id)).is_err());
    }

    #[test]
    fn terminal_states() {
        let (conn, agent_id, _) = setup();
        let t = enqueue(&conn, &new_task(&agent_id, None, "p")).unwrap();
        let id = t.id.clone();
        // done：result_text 落库、finished_at 置位、error 清空
        let t = mark_done(&conn, &id, "结果正文").unwrap();
        assert_eq!(t.status, "done");
        assert_eq!(t.result_text.as_deref(), Some("结果正文"));
        assert!(t.finished_at.is_some() && t.error.is_none());
        // failed / timeout 双终态：error 落库、无 result_text
        let t2 = enqueue(&conn, &new_task(&agent_id, None, "p2")).unwrap();
        let t2 = mark_failed(&conn, &t2.id, "exit 3").unwrap();
        assert_eq!(t2.status, "failed");
        assert_eq!(t2.error.as_deref(), Some("exit 3"));
        assert!(t2.result_text.is_none() && t2.finished_at.is_some());
        let t3 = enqueue(&conn, &new_task(&agent_id, None, "p3")).unwrap();
        let t3 = mark_timeout(&conn, &t3.id, "超 1800s").unwrap();
        assert_eq!(t3.status, "timeout");
        assert_eq!(t3.error.as_deref(), Some("超 1800s"));
        // 终态后 requeue 仍然可用（用户手动重发路径），但终态函数幂等
        let t3 = requeue(&conn, &t3.id).unwrap();
        assert_eq!(t3.status, "queued");
        // 过滤
        assert_eq!(list(&conn, Some("done"), None).unwrap().len(), 1);
        assert_eq!(list(&conn, Some("failed"), None).unwrap().len(), 1);
        assert_eq!(list(&conn, None, None).unwrap().len(), 3); // done + failed + requeue 回队的 t3
        assert!(list(&conn, Some("bogus"), None).is_err());
    }

    #[test]
    fn run_log_append_and_terminal_truncate() {
        let (conn, agent_id, _) = setup();
        let t = enqueue(&conn, &new_task(&agent_id, None, "p")).unwrap();
        append_run_log(&conn, &t.id, "queued ok").unwrap();
        append_run_log(&conn, &t.id, "dispatch ok").unwrap();
        let t = get(&conn, &t.id).unwrap();
        assert_eq!(t.run_log.lines().count(), 2);
        assert!(t.run_log.contains("queued ok") && t.run_log.contains("dispatch ok"));
        assert!(t.run_log.lines().all(|l| l.len() > 20)); // 每行带时间戳前缀
        // 终态截断：造 120 行日志 → mark_failed 后首尾各 50 行 + 1 标记行
        for i in 0..120 {
            append_run_log(&conn, &t.id, &format!("event-{i}")).unwrap();
        }
        let t = mark_failed(&conn, &t.id, "boom").unwrap();
        let lines: Vec<&str> = t.run_log.lines().collect();
        assert_eq!(lines.len(), 101, "首尾 50 行 + 1 截断标记行");
        assert!(lines[0].contains("queued ok"));
        assert!(lines[50].contains("截断"));
        assert!(lines[50].contains("共 122 行"));
        assert!(lines[51].contains("event-70")); // 尾部起点 = 原第 122-50 行 = event-(72-2)
        assert!(lines[100].contains("event-119"));
        assert!(!t.run_log.contains("event-60")); // 中间被省略
        // 终态后再追加 → 触发同样的截断
        append_run_log(&conn, &t.id, "post-final").unwrap();
        let t2 = get(&conn, &t.id).unwrap();
        assert_eq!(t2.run_log.lines().count(), 101);
        assert!(t2.run_log.contains("post-final")); // 最新行留在尾部
    }

    #[test]
    fn cancel_running_for_todo_marks_and_returns_ids() {
        let (conn, agent_id, todo_id) = setup();
        let ctx = crate::db::context(&conn);
        let other_todo = crate::domain::todos::create(
            &ctx,
            &crate::domain::todos::NewTodo { title: "other".into(), ..Default::default() },
        )
        .unwrap();
        enqueue(&conn, &new_task(&agent_id, Some(&todo_id), "r")).unwrap();
        let running = claim_next(&conn).unwrap().unwrap();
        // R2：同待办活动任务最多一条——另一条活动任务必须挂到别的待办
        let other = enqueue(&conn, &new_task(&agent_id, Some(&other_todo.id), "o")).unwrap();
        let done_todo = crate::domain::todos::create(
            &ctx,
            &crate::domain::todos::NewTodo { title: "done".into(), ..Default::default() },
        )
        .unwrap();
        let done_task = enqueue(&conn, &new_task(&agent_id, Some(&done_todo.id), "d")).unwrap();
        let done = mark_done(&conn, &done_task.id, "ok").unwrap();
        // 同待办第二条活动任务被唯一约束拒绝
        assert!(enqueue(&conn, &new_task(&agent_id, Some(&todo_id), "q")).is_err());
        let ids = cancel_running_for_todo(&conn, &todo_id, "拖回看板取消").unwrap();
        assert_eq!(ids.len(), 1);
        assert!(ids.contains(&running.id));
        for id in &ids {
            let t = get(&conn, id).unwrap();
            assert_eq!(t.status, "failed");
            assert_eq!(t.error.as_deref(), Some("拖回看板取消"));
            assert!(t.finished_at.is_some());
        }
        // 已完成与其余待办的任务不受影响
        assert_eq!(get(&conn, &done.id).unwrap().status, "done");
        assert_eq!(get(&conn, &other.id).unwrap().status, "queued");
        assert_eq!(cancel_running_for_todo(&conn, &todo_id, "再来一次").unwrap().len(), 0);
    }

    #[test]
    fn try_cancel_queued_cas_paths() {
        let (conn, agent_id, _todo_id) = setup();
        // CAS 赢：仍是 queued → 标 failed
        let q = enqueue(&conn, &new_task(&agent_id, None, "q")).unwrap();
        assert!(try_cancel_queued(&conn, &q.id, "排队取消").unwrap());
        let t = get(&conn, &q.id).unwrap();
        assert_eq!(t.status, "failed");
        assert_eq!(t.error.as_deref(), Some("排队取消"));
        assert!(t.finished_at.is_some());
        // CAS 输：已被 claim 成 running → 返回 false，状态不被取消覆盖
        let r = enqueue(&conn, &new_task(&agent_id, None, "r")).unwrap();
        let claimed = claim_next(&conn).unwrap().unwrap();
        assert_eq!(claimed.id, r.id);
        assert!(!try_cancel_queued(&conn, &r.id, "迟到取消").unwrap());
        assert_eq!(get(&conn, &r.id).unwrap().status, "running");
        // 不存在的 id 报错
        assert!(try_cancel_queued(&conn, &format!("{}x", q.id), "x").is_err());
    }

    #[test]
    fn external_cancel_and_cas_paths() {
        let (conn, agent_id, _todo_id) = setup();
        // status() 只读
        let probe = enqueue(&conn, &new_task(&agent_id, None, "probe")).unwrap();
        assert_eq!(status(&conn, &probe.id).unwrap(), "queued");
        assert!(status(&conn, &format!("{}x", probe.id)).is_err());

        // 外部取消 running：claim 按 FIFO 认领 probe → CAS 标 failed，error/时间戳落库
        let claimed = claim_next(&conn).unwrap().unwrap();
        assert_eq!(claimed.id, probe.id);
        assert!(try_cancel_running(&conn, &probe.id, "MCP 取消").unwrap());
        let t = get(&conn, &probe.id).unwrap();
        assert_eq!(t.status, "failed");
        assert_eq!(t.error.as_deref(), Some("MCP 取消"));
        assert!(t.finished_at.is_some());
        // 再次取消（已终态）→ CAS 输
        assert!(!try_cancel_running(&conn, &probe.id, "再来").unwrap());
        // 终态上 finalize_cas / requeue_cas 均不生效（外部终态不被覆盖/复活）
        assert!(!finalize_cas(&conn, &probe.id, "done", None, Some("x")).unwrap());
        assert!(!requeue_cas(&conn, &probe.id).unwrap());
        assert_eq!(get(&conn, &probe.id).unwrap().status, "failed");

        // running 上 finalize_cas 生效（等价 mark_done 的 CAS 路径）
        let d = enqueue(&conn, &new_task(&agent_id, None, "d")).unwrap();
        let cd = claim_next(&conn).unwrap().unwrap();
        assert_eq!(cd.id, d.id);
        assert!(finalize_cas(&conn, &d.id, "done", None, Some("结果")).unwrap());
        let t = get(&conn, &d.id).unwrap();
        assert_eq!(t.status, "done");
        assert_eq!(t.result_text.as_deref(), Some("结果"));

        // running 上 requeue_cas 生效（重试路径）
        let x = enqueue(&conn, &new_task(&agent_id, None, "x")).unwrap();
        let cx = claim_next(&conn).unwrap().unwrap();
        assert_eq!(cx.id, x.id);
        assert!(requeue_cas(&conn, &x.id).unwrap());
        assert_eq!(get(&conn, &x.id).unwrap().status, "queued");

        // queued 行 finalize_cas / requeue_cas 不生效（CAS 条件是 running）
        let y = enqueue(&conn, &new_task(&agent_id, None, "y")).unwrap();
        assert!(!finalize_cas(&conn, &y.id, "done", None, Some("x")).unwrap());
        assert!(!requeue_cas(&conn, &y.id).unwrap());
        assert_eq!(get(&conn, &y.id).unwrap().status, "queued");
    }

    #[test]
    fn fail_orphans_recovers_only_running() {
        let (conn, agent_id, todo_id) = setup();
        let orphan = enqueue(&conn, &new_task(&agent_id, Some(&todo_id), "o")).unwrap();
        let orphan2 = enqueue(&conn, &new_task(&agent_id, None, "o2")).unwrap();
        let queued = enqueue(&conn, &new_task(&agent_id, None, "q")).unwrap();
        let done_task = enqueue(&conn, &new_task(&agent_id, None, "d")).unwrap();
        mark_done(&conn, &done_task.id, "ok").unwrap();
        claim_next(&conn).unwrap().unwrap(); // orphan → running
        claim_next(&conn).unwrap().unwrap(); // orphan2 → running
        let ids = fail_orphans(&conn, "process restart: orphan").unwrap();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&orphan.id) && ids.contains(&orphan2.id));
        for id in &ids {
            let t = get(&conn, id).unwrap();
            assert_eq!(t.status, "interrupted");
            assert_eq!(t.error.as_deref(), Some("process restart: orphan"));
            assert!(t.finished_at.is_some());
            assert!(t.run_log.contains("interrupted:")); // 回收事件留在 run_log
        }
        // queued / done 不受影响；再次回收为空（幂等）
        assert_eq!(get(&conn, &queued.id).unwrap().status, "queued");
        assert_eq!(get(&conn, &done_task.id).unwrap().status, "done");
        assert!(fail_orphans(&conn, "process restart: orphan").unwrap().is_empty());
    }

    #[test]
    fn list_filters_by_status_and_todo() {
        let (conn, agent_id, todo_id) = setup();
        let t2 = crate::domain::todos::create(
            &crate::db::context(&conn),
            &crate::domain::todos::NewTodo { title: "t2".into(), ..Default::default() },
        )
        .unwrap();
        enqueue(&conn, &new_task(&agent_id, Some(&todo_id), "a")).unwrap();
        let b = enqueue(&conn, &new_task(&agent_id, Some(&t2.id), "b")).unwrap();
        mark_done(&conn, &b.id, "ok").unwrap();
        assert_eq!(list(&conn, None, Some(&todo_id)).unwrap().len(), 1);
        assert_eq!(list(&conn, Some("done"), Some(&t2.id)).unwrap().len(), 1);
        assert_eq!(list(&conn, Some("queued"), Some(&t2.id)).unwrap().len(), 0);
        assert_eq!(list(&conn, None, None).unwrap().len(), 2);
    }
}
