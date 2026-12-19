//! Pi 工具结果恢复收据（预览 → 人工核对 → 回执 → 同轮继续）。
//!
//! 目标：解决 `succeeded`（业务已提交但工具结果未回传模型）与 `uncertain`
//! （结果不明）把会话永久卡死的问题，同时不伪造成功、不自动重放副作用。
//!
//! 安全边界：
//! - GUI 只调用 `enqueue_recovery` 登记批次；真正 `continue_turn` 只能由持有
//!   scheduler permit 的单 worker 调 `drive_recovery`，GUI 不直接续跑模型；
//! - 登记只收 `preview_fingerprint + 人工动作`，args/result 全部从库内台账与原生
//!   active branch 重读，绝不信任前端自报结果；
//! - 预览绑定 execution 状态/结果 hash、turn 状态、最新轮次、原生文件 hash 与
//!   每个 call 的 args/result；登记时在短事务内重新核对，陈旧预览直接拒绝；
//! - `succeeded` 必须有库内结果 + 原生 call/name/args/result 双向一致；
//! - `uncertain` 只有在原生持久结果（且与库内结果不冲突）时才能确认成功；无证据
//!   只能由用户明确选择 `manual_failed`（无法确认、按失败结束）或
//!   `manual_not_executed`（用户确知未执行），生成 error 收据，不伪造成功；
//! - 取消/归档/任务失败或取消/授权撤销/迟到结果一律拒绝；不恢复 aborted 轮次；
//! - 普通写授权不因恢复增加：本模块不写 grants，不执行任何业务写，只发回执/继续同轮。
//!
//! 收据与崩溃重试：
//! - `enqueue_recovery` 先把 batch+receipts 以 queued/confirmed 落库（短事务）；
//! - worker 调 `get_turn_state` 核对真实状态后才 `recover_tool_results` /
//!   `continue_turn`；Host 响应必须回 session/turn、`complete/remaining` 或
//!   `accepted/resumed/status/duplicate`，缺字段/空 turn/任意 status 不算成功；
//! - `recover_tool_results` 完成 → `delivered`；`continue_turn` accepted → `continued`；
//!   最终事务把 execution 标 `recovered_at` 并置 batch/receipt `resolved`；
//! - 任一阶段失败只记录 error，不写 recovered_at；同 fingerprint 可重试；
//!   `get_turn_state` 的 active/duplicate 只返回 in_progress，绝不重复续跑。
//!
//! 协议边界：本模块定义 `RecoveryHost` 抽象与 C 的
//! `get_turn_state` / `recover_tool_results` / `continue_turn` 线格式；
//! H 的 Host 适配器负责映射，Node 协议由 C 独占。

use crate::db;
use crate::domain::model::{AgentTask, Session};
use crate::domain::{agent_tasks, agents, decisions, sessions, todos};
use crate::pi::executions::{self, Execution};
use crate::pi::native;
use crate::pi::paths;
use crate::pi::turns::{self, PiTurn};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const ACTION_RECOVER_SUCCESS: &str = "recover_success";
pub const ACTION_SEND_EXISTING_FAILURE: &str = "send_existing_failure";
pub const ACTION_MANUAL_NOT_EXECUTED: &str = "manual_not_executed";
pub const ACTION_MANUAL_FAILED: &str = "manual_failed";

const STATE_CONFIRMED: &str = "confirmed";
const STATE_DELIVERED: &str = "delivered";
const STATE_CONTINUED: &str = "continued";
const STATE_RESOLVED: &str = "resolved";

const BATCH_QUEUED: &str = "queued";
const BATCH_CLAIMED: &str = "claimed";
const BATCH_DELIVERED: &str = "delivered";
const BATCH_CONTINUED: &str = "continued";
const BATCH_RESOLVED: &str = "resolved";

/// GUI 人工动作：只允许对预览里 `allowed_actions` 包含的动作做选择。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryDecision {
    pub call_id: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoveryReceipt {
    pub receipt_id: String,
    pub call_id: String,
    pub tool_name: String,
    /// 原始参数（从 tool_executions.args_json 重读）
    pub args: Value,
    pub text: String,
    pub details: Value,
    pub is_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoveryRemainingCall {
    pub call_id: String,
    pub tool_name: String,
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoverToolResultsRequest {
    pub session_id: String,
    pub turn_id: String,
    pub receipts: Vec<RecoveryReceipt>,
}

/// C `recover_tool_results` 的实际响应。H 适配器必须原样填这些字段，
/// 不得用空 turn_id / 缺失 complete / 非空 remaining 冒充成功。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecoverToolResultsAck {
    pub session_id: String,
    pub turn_id: String,
    pub native_session_id: String,
    pub native_file: String,
    #[serde(default)]
    pub recovered: Vec<String>,
    #[serde(default)]
    pub already: Vec<String>,
    #[serde(default)]
    pub remaining: Vec<RecoveryRemainingCall>,
    pub complete: bool,
}

/// C `get_turn_state` 的只读核对响应。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnStateAck {
    pub session_id: String,
    pub turn_id: String,
    pub native_session_id: String,
    pub native_file: String,
    pub status: String,
    pub active: bool,
    #[serde(default)]
    pub terminal: Option<Value>,
    #[serde(default)]
    pub pending_tool_calls: Vec<Value>,
    pub native_results_complete: bool,
    pub needs_reconciliation: bool,
    #[serde(default)]
    pub can_recover: bool,
    #[serde(default)]
    pub can_continue: bool,
    #[serde(default)]
    pub requires_resume: bool,
}

/// C `continue_turn` 的实际响应。`accepted=true/resumed=true/status=continuing`
/// 才可能推进；`duplicate=true` 表示同一 active turn，交给 get_turn_state 等待，
/// 不能当作已经完成。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ContinueTurnAck {
    pub session_id: String,
    pub turn_id: String,
    pub accepted: bool,
    pub resumed: bool,
    #[serde(default)]
    pub duplicate: bool,
    pub status: String,
    pub active: bool,
    #[serde(default)]
    pub terminal: Option<Value>,
    #[serde(default)]
    pub pending_tool_calls: Vec<Value>,
    pub native_results_complete: bool,
    pub needs_reconciliation: bool,
    pub native_session_id: String,
    pub native_file: String,
}

/// H 集中接线时注入真实 Host；测试用 fake。不得在此 trait 内做业务写。
/// 该 trait 是唯一模型执行边界；GUI 不得直接调用 `continue_turn`。
pub trait RecoveryHost {
    fn get_turn_state(&self, session_id: &str, turn_id: &str) -> anyhow::Result<TurnStateAck>;
    fn recover_tool_results(
        &self,
        request: &RecoverToolResultsRequest,
    ) -> anyhow::Result<RecoverToolResultsAck>;
    /// `resume=true` 仅用于原生状态为 interrupted 且无剩余 call；普通
    /// `ready_to_continue` 传 false。
    fn continue_turn(
        &self,
        session_id: &str,
        turn_id: &str,
        resume: bool,
    ) -> anyhow::Result<ContinueTurnAck>;
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryTargetRecord {
    /// todo | decision | report_section | task
    pub kind: String,
    pub id: String,
    pub label: String,
    /// 执行结果 details 里报告的目标快照
    pub observed: Value,
    /// 当前库内目标（不存在 = null；删除待办等场景可能正常缺失）
    pub current: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryEvidence {
    pub native_file: String,
    pub native_turn_marker: String,
    pub call_entry_id: Option<String>,
    pub result_entry_id: Option<String>,
    pub call_found: bool,
    pub args_match: bool,
    pub result_found: bool,
    /// 库内结果与原生结果一致；仅一方存在时按具体规则单独判定
    pub result_match: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryReceiptView {
    pub receipt_id: String,
    pub batch_id: String,
    pub decision: String,
    pub state: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryCallPreview {
    /// native-only 调用没有台账 id
    pub execution_id: Option<String>,
    pub call_id: String,
    pub tool_name: String,
    pub status: String,
    pub args: Value,
    pub args_sha256: Option<String>,
    pub ledger_result: Option<Value>,
    pub native_result: Option<Value>,
    /// 本轮确认将作为收据发送的规范结果
    pub result: Option<Value>,
    /// ledger | native | manual
    pub result_source: Option<String>,
    pub evidence: RecoveryEvidence,
    pub target_records: Vec<RecoveryTargetRecord>,
    pub receipt: Option<RecoveryReceiptView>,
    pub resolved: bool,
    pub allowed_actions: Vec<String>,
    pub recommended_action: Option<String>,
    pub conflicts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryPreview {
    pub session_id: String,
    pub turn_id: String,
    pub turn_status: String,
    pub turn_error: Option<String>,
    pub task_id: Option<String>,
    pub task_status: Option<String>,
    pub latest_turn_id: String,
    pub native_file: String,
    pub native_sha256: String,
    pub calls: Vec<RecoveryCallPreview>,
    pub pending_call_ids: Vec<String>,
    pub conflicts: Vec<String>,
    pub can_confirm: bool,
    pub already_resolved: bool,
    pub preview_fingerprint: String,
}

/// 只登记恢复批次，不启动模型。H GUI 只能调用这个入口。
#[derive(Debug, Clone, Serialize)]
pub struct RecoveryEnqueueResult {
    pub session_id: String,
    pub turn_id: String,
    /// queued | already_resolved
    pub status: String,
    pub batch_id: Option<String>,
    pub preview_fingerprint: String,
    pub receipts: Vec<RecoveryReceiptView>,
    pub message: String,
}

/// H 单 worker 在取得 scheduler permit 后驱动；`in_progress` 表示同一 turn
/// 已在运行/等待原生完成，必须继续用 get_turn_state 轮询，不能重复 continue。
#[derive(Debug, Clone, Serialize)]
pub struct RecoveryDriveResult {
    pub session_id: String,
    pub turn_id: String,
    pub batch_id: String,
    /// resolved | in_progress
    pub state: String,
    pub receipts: Vec<RecoveryReceiptView>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryBatch {
    pub id: String,
    pub session_id: String,
    pub turn_id: String,
    pub preview_fingerprint: String,
    pub state: String,
    pub owner: Option<String>,
    pub attempts: i64,
    pub error: Option<String>,
}

/// 预览最近可恢复轮次；生产入口使用默认 Pi 根。
pub fn preview_turn(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<RecoveryPreview> {
    preview_turn_at(conn, session_id, turn_id, &paths::pi_root())
}

/// 显式 Pi 根的预览（测试/隔离安装）；H 命令用 `preview_turn` 即可。
pub fn preview_turn_at(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    pi_root: &Path,
) -> anyhow::Result<RecoveryPreview> {
    let ctx = load_preview_context(conn, session_id, turn_id)?;
    let execs = executions::list_by_turn(conn, turn_id)?;
    if execs.is_empty() {
        return Err(validation("该轮没有工具执行台账，无法生成恢复收据"));
    }
    let receipts = receipts_for_turn(conn, session_id, turn_id)?;
    let receipt_by_exec: HashMap<String, &ReceiptRow> = receipts
        .iter()
        .map(|r| (r.execution_id.clone(), r))
        .collect();
    let native = load_native_turn(&ctx.session, &ctx.turn, pi_root)?;

    let mut conflicts = Vec::new();
    let mut calls: Vec<RecoveryCallPreview> = Vec::new();
    let mut seen_ledger: HashSet<String> = HashSet::new();
    let mut native_by_call: HashMap<String, &NativeCall> = HashMap::new();
    for c in &native.calls {
        if native_by_call.insert(c.call_id.clone(), c).is_some() {
            conflicts.push(format!("原生轮次存在重复 call id：{}", c.call_id));
        }
    }
    let mut native_result_by_call: HashMap<String, &NativeResult> = HashMap::new();
    for r in &native.results {
        if native_result_by_call.insert(r.call_id.clone(), r).is_some() {
            conflicts.push(format!("原生轮次存在重复 toolResult：{}", r.call_id));
        }
    }
    for r in &native.results {
        if !native_by_call.contains_key(&r.call_id) {
            conflicts.push(format!(
                "原生轮次有结果但没有对应 toolCall：{}（{}）",
                r.call_id, r.tool_name
            ));
        }
    }

    for e in &execs {
        seen_ledger.insert(e.call_id.clone());
        let call = match build_call_preview(
            conn,
            &native,
            e,
            native_by_call.get(&e.call_id).copied(),
            native_result_by_call.get(&e.call_id).copied(),
            receipt_by_exec.get(&e.id).copied(),
        ) {
            Ok(c) => c,
            Err(err) => {
                let mut c = fallback_call_preview(conn, e);
                c.conflicts.push(format!("{err:#}"));
                conflicts.push(format!("{}: {err:#}", e.call_id));
                c
            }
        };
        for x in &call.conflicts {
            conflicts.push(format!("{}: {x}", call.call_id));
        }
        calls.push(call);
    }
    for c in &native.calls {
        if !seen_ledger.contains(&c.call_id) {
            let mut cp = RecoveryCallPreview {
                execution_id: None,
                call_id: c.call_id.clone(),
                tool_name: c.tool_name.clone(),
                status: "native_only".into(),
                args: c.args.clone(),
                args_sha256: None,
                ledger_result: None,
                native_result: native_result_by_call
                    .get(&c.call_id)
                    .map(|r| result_value(r)),
                result: None,
                result_source: None,
                evidence: RecoveryEvidence {
                    native_file: native.file.clone(),
                    native_turn_marker: native.turn_marker.clone(),
                    call_entry_id: Some(c.entry_id.clone()),
                    result_entry_id: native_result_by_call
                        .get(&c.call_id)
                        .map(|r| r.entry_id.clone()),
                    call_found: true,
                    args_match: true,
                    result_found: native_result_by_call.contains_key(&c.call_id),
                    result_match: false,
                    notes: vec!["原生有 toolCall，但 tool_executions 台账缺失".into()],
                },
                target_records: Vec::new(),
                receipt: None,
                resolved: false,
                allowed_actions: Vec::new(),
                recommended_action: None,
                conflicts: vec!["原生有调用、台账缺失；需人工排查，不得凭空写成功".into()],
            };
            conflicts.push(format!(
                "{}: 原生有 toolCall、台账缺失，拒绝恢复",
                cp.call_id
            ));
            cp.conflicts.push("拒绝恢复".into());
            calls.push(cp);
        }
    }
    calls.sort_by(|a, b| a.call_id.cmp(&b.call_id));

    let pending_call_ids: Vec<String> = calls
        .iter()
        .filter(|c| !c.resolved)
        .map(|c| c.call_id.clone())
        .collect();
    let already_resolved = !calls.is_empty() && pending_call_ids.is_empty();
    if already_resolved {
        conflicts.push("本轮当前没有待恢复 call；重复登记将幂等返回".into());
    }
    let mut fingerprint = preview_fingerprint(&ctx, &native, &calls);
    let mut can_confirm = !already_resolved
        && conflicts.is_empty()
        && calls.iter().filter(|c| !c.resolved).all(|c| {
            c.execution_id.is_some() && !c.allowed_actions.is_empty() && c.conflicts.is_empty()
        });
    if let Some(batch) = active_batch_for_turn(conn, session_id, turn_id)? {
        if batch.error.is_some() {
            // 重启/失败后 GUI 必须能用原批次指纹重试，而不是被原生 hash 变化挡住。
            fingerprint = batch.preview_fingerprint.clone();
            let batch_execs: HashSet<String> = receipts_for_batch(conn, &batch.id)?
                .into_iter()
                .map(|r| r.execution_id)
                .collect();
            if calls.iter().filter(|c| !c.resolved).any(|c| {
                c.execution_id
                    .as_ref()
                    .is_some_and(|id| !batch_execs.contains(id))
            }) {
                conflicts.push("存在不属于待重试批次的新 call；请先重试原批次，新 call 另起批次".into());
                can_confirm = false;
            }
        }
    }

    Ok(RecoveryPreview {
        session_id: ctx.session.id,
        turn_id: ctx.turn.id,
        turn_status: ctx.turn.status,
        turn_error: ctx.turn.error,
        task_id: ctx.task.as_ref().map(|t| t.id.clone()),
        task_status: ctx.task.as_ref().map(|t| t.status.clone()),
        latest_turn_id: ctx.latest_turn_id,
        native_file: native.file,
        native_sha256: native.sha256,
        calls,
        pending_call_ids,
        conflicts,
        can_confirm,
        already_resolved,
        preview_fingerprint: fingerprint,
    })
}

/// GUI 只登记恢复批次：短事务内重读预览/台账并写 receipt；**不启动模型**。
/// H 的 GUI 命令只能调用这个入口。
pub fn enqueue_recovery(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    preview_fingerprint: &str,
    decisions: &[RecoveryDecision],
) -> anyhow::Result<RecoveryEnqueueResult> {
    enqueue_recovery_at(
        conn,
        session_id,
        turn_id,
        preview_fingerprint,
        decisions,
        &paths::pi_root(),
    )
}

/// 显式 Pi 根的登记入口（测试/隔离安装）。
pub fn enqueue_recovery_at(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
    preview_fingerprint: &str,
    decisions: &[RecoveryDecision],
    pi_root: &Path,
) -> anyhow::Result<RecoveryEnqueueResult> {
    crate::domain::with_immediate_tx(conn, |tx| {
        if let Some(resolved) = latest_resolved_batch(tx, session_id, turn_id)? {
            let all_receipts = receipts_for_turn(tx, session_id, turn_id)?;
            let resolved_exec_ids: HashSet<&str> = all_receipts
                .iter()
                .filter(|r| r.state == STATE_RESOLVED)
                .map(|r| r.execution_id.as_str())
                .collect();
            let unresolved: Vec<Execution> = executions::list_by_turn(tx, turn_id)?
                .into_iter()
                .filter(|e| !resolved_exec_ids.contains(e.id.as_str()))
                .collect();
            let turn_status = turns::get(tx, turn_id)?.status;
            if unresolved.is_empty()
                && !matches!(turn_status.as_str(), turns::INTERRUPTED | turns::ERROR)
            {
                let receipts = receipts_for_batch(tx, &resolved.id)?;
                return Ok(RecoveryEnqueueResult {
                    session_id: session_id.to_string(),
                    turn_id: turn_id.to_string(),
                    status: "already_resolved".into(),
                    preview_fingerprint: resolved.preview_fingerprint.clone(),
                    batch_id: Some(resolved.id),
                    receipts: receipts.iter().map(ReceiptRow::to_view).collect(),
                    message: "该轮当前没有待恢复 call；旧批次已 resolved，幂等返回".into(),
                });
            }
        }
        if let Some(batch) = active_batch_for_turn(tx, session_id, turn_id)? {
            validate_batch_context(tx, &batch, false)?;
            if batch.preview_fingerprint != preview_fingerprint {
                return Err(validation(
                    "本次确认指纹与该轮已登记批次不一致；旧指纹不能批准新增 call",
                ));
            }
            let receipts = receipts_for_batch(tx, &batch.id)?;
            if let Some(err) = decisions_mismatch_for_receipts(&receipts, decisions) {
                return Err(validation(err));
            }
            // 失败批次保留错误与 receipts；GUI 用同 fingerprint 再次确认即重新排队，
            // 不是每次 tick 盲目自动重试。
            let requeued = if batch.error.is_some()
                && matches!(
                    batch.state.as_str(),
                    BATCH_CLAIMED | BATCH_DELIVERED | BATCH_CONTINUED
                ) {
                tx.execute(
                    "UPDATE tool_recovery_batches
                        SET state='queued', owner=NULL, error=NULL, updated_at=?2
                      WHERE id=?1 AND error IS NOT NULL",
                    rusqlite::params![batch.id, db::now_ts()],
                )? > 0
            } else {
                false
            };
            let status = if batch.state == BATCH_QUEUED || requeued {
                "queued"
            } else {
                "in_progress"
            };
            return Ok(RecoveryEnqueueResult {
                session_id: session_id.to_string(),
                turn_id: turn_id.to_string(),
                status: status.into(),
                batch_id: Some(batch.id.clone()),
                preview_fingerprint: batch.preview_fingerprint.clone(),
                receipts: receipts.iter().map(ReceiptRow::to_view).collect(),
                message: "该轮已有恢复批次；未重复登记收据，等待单 worker 驱动".into(),
            });
        }

        let preview = preview_turn_at(tx, session_id, turn_id, pi_root)?;
        if preview.preview_fingerprint != preview_fingerprint {
            return Err(validation(
                "恢复预览指纹已过期（轮次/台账/原生结果/状态已变化）；请重新预览",
            ));
        }
        if preview.already_resolved {
            let resolved = latest_resolved_batch(tx, session_id, turn_id)?;
            let receipts = match &resolved {
                Some(b) => receipts_for_batch(tx, &b.id)?,
                None => Vec::new(),
            };
            return Ok(RecoveryEnqueueResult {
                session_id: session_id.to_string(),
                turn_id: turn_id.to_string(),
                status: "already_resolved".into(),
                batch_id: resolved.map(|b| b.id),
                preview_fingerprint: preview.preview_fingerprint,
                receipts: receipts.iter().map(ReceiptRow::to_view).collect(),
                message: "该轮当前没有待恢复 call；旧批次已 resolved，幂等返回".into(),
            });
        }
        if !preview.can_confirm {
            return Err(validation(format!(
                "恢复预览存在未解决冲突，不能登记：{}",
                if preview.conflicts.is_empty() {
                    "存在不可恢复调用".into()
                } else {
                    preview.conflicts.join("；")
                }
            )));
        }
        let actions = validate_pending_decisions(&preview, decisions)?;
        let batch_id = db::new_id();
        let now = db::now_ts();
        tx.execute(
            "INSERT INTO tool_recovery_batches
               (id, session_id, turn_id, preview_fingerprint, state, owner, attempts,
                error, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,NULL,0,NULL,?6,?6)",
            rusqlite::params![
                batch_id,
                session_id,
                turn_id,
                preview.preview_fingerprint,
                BATCH_QUEUED,
                now
            ],
        )?;
        let rows = build_receipt_rows(tx, &preview, &actions, &batch_id)?;
        if rows.is_empty() {
            return Err(validation("没有可生成的恢复收据"));
        }
        for r in &rows {
            insert_receipt(tx, r)?;
        }
        let receipts = receipts_for_batch(tx, &batch_id)?;
        Ok(RecoveryEnqueueResult {
            session_id: session_id.to_string(),
            turn_id: turn_id.to_string(),
            status: "queued".into(),
            batch_id: Some(batch_id),
            preview_fingerprint: preview.preview_fingerprint,
            receipts: receipts.iter().map(ReceiptRow::to_view).collect(),
            message: "恢复批次已登记；等待持有 scheduler permit 的单 worker 驱动".into(),
        })
    })
}

/// owner 启动收敛：任何非 resolved 批次都不能在重启后自动 drive；保留 receipts，
/// 标 error 等 GUI 用同 fingerprint 明确重试（confirm 会重新 queued）。
pub fn mark_restart_recovery_manual(conn: &Connection) -> anyhow::Result<usize> {
    Ok(conn.execute(
        "UPDATE tool_recovery_batches
            SET state='claimed', owner=NULL, error=?1, updated_at=?2
          WHERE state IN ('queued','claimed','delivered','continued')",
        rusqlite::params![
            "process restart: recovery requires manual retry",
            db::now_ts()
        ],
    )?)
}
/// H 单 worker 在取得 scheduler permit 后驱动入口。GUI 不得调用；必须已持有
/// scheduler permit。长模型等待永远发生在 SQLite 短事务之外。
pub fn drive_recovery(
    conn: &Connection,
    batch_id: &str,
    owner: &str,
    host: &dyn RecoveryHost,
) -> anyhow::Result<RecoveryDriveResult> {
    drive_recovery_inner(conn, batch_id, owner, host, None)
}

/// H worker/诊断读取批次状态；只读。
pub fn get_recovery_batch(conn: &Connection, batch_id: &str) -> anyhow::Result<RecoveryBatch> {
    get_batch(conn, batch_id)
}

/// H worker 取下一个待驱动批次；不认领、不启动模型。
pub fn next_queued_recovery(conn: &Connection) -> anyhow::Result<Option<RecoveryBatch>> {
    Ok(conn
        .query_row(
            "SELECT * FROM tool_recovery_batches
              WHERE state='queued'
              ORDER BY created_at, updated_at LIMIT 1",
            [],
            row_to_batch,
        )
        .optional()?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailPoint {
    AfterRecover,
    AfterContinue,
}

fn drive_recovery_inner(
    conn: &Connection,
    batch_id: &str,
    owner: &str,
    host: &dyn RecoveryHost,
    fail: Option<FailPoint>,
) -> anyhow::Result<RecoveryDriveResult> {
    if owner.trim().is_empty() {
        return Err(validation("恢复 worker owner 不能为空"));
    }
    let mut batch = get_batch(conn, batch_id)?;
    if batch.state == BATCH_RESOLVED {
        let receipts = receipts_for_batch(conn, &batch.id)?;
        return Ok(drive_result(
            &batch,
            &receipts,
            "resolved",
            "批次已 resolved；只读幂等返回",
        ));
    }
    batch = claim_batch(conn, &batch, owner)?;
    if batch.state == BATCH_CONTINUED {
        let receipts = receipts_for_batch(conn, &batch.id)?;
        finalize_batch(conn, &batch, &receipts)?;
        let batch = get_batch(conn, &batch.id)?;
        let receipts = receipts_for_batch(conn, &batch.id)?;
        return Ok(drive_result(
            &batch,
            &receipts,
            "resolved",
            "批次已 continued；仅做最终台账收口，不再启动模型",
        ));
    }
    validate_batch_context(conn, &batch, true)?;
    let mut receipts = receipts_for_batch(conn, &batch.id)?;
    validate_batch_source(conn, &batch, &receipts)?;

    if receipts.iter().all(|r| r.state == STATE_CONFIRMED) {
        validate_batch_context(conn, &batch, true)?;
        let req = RecoverToolResultsRequest {
            session_id: batch.session_id.clone(),
            turn_id: batch.turn_id.clone(),
            receipts: receipts.iter().map(ReceiptRow::to_wire).collect(),
        };
        let ack = match host.recover_tool_results(&req) {
            Ok(ack) => ack,
            Err(e) => {
                set_batch_error(conn, &batch.id, &format!("回执发送失败：{e:#}"))?;
                return Err(anyhow::anyhow!(
                    "回执发送失败，未标记 recovered（可重试）：{e:#}"
                ));
            }
        };
        if let Err(e) = validate_recover_ack(&ack, &batch, &receipts) {
            set_batch_error(conn, &batch.id, &format!("回执响应不合规：{e:#}"))?;
            return Err(e);
        }
        if fail == Some(FailPoint::AfterRecover) {
            return Err(anyhow::anyhow!(
                "测试故障注入：回执已发送、未落 delivered（重试应幂等）"
            ));
        }
        mark_receipts_state(conn, &batch.id, STATE_CONFIRMED, STATE_DELIVERED, None)?;
        set_batch_state(conn, &batch.id, BATCH_DELIVERED, None)?;
        receipts = receipts_for_batch(conn, &batch.id)?;
        batch = get_batch(conn, &batch.id)?;
    }

    if receipts.iter().all(|r| r.state == STATE_DELIVERED) {
        let turn = turns::get(conn, &batch.turn_id)?;
        let state = host.get_turn_state(&batch.session_id, &batch.turn_id)?;
        validate_turn_state_ack(&state, &batch)?;
        match state.status.as_str() {
            "completed" => {
                // 回执已送达，运行时已把同轮跑到正常终态；崩溃窗口内不必再 continue。
                mark_receipts_state(conn, &batch.id, STATE_DELIVERED, STATE_CONTINUED, None)?;
                set_batch_state(conn, &batch.id, BATCH_CONTINUED, None)?;
                receipts = receipts_for_batch(conn, &batch.id)?;
                batch = get_batch(conn, &batch.id)?;
            }
            "aborted" | "error" => {
                let msg = format!("runtime 轮次状态 {}，拒绝继续模型", state.status);
                set_batch_error(conn, &batch.id, &msg)?;
                return Err(validation(msg));
            }
            "continuing" => {
                return Ok(drive_result(
                    &batch,
                    &receipts,
                    "in_progress",
                    "同一 turn 仍由 runtime active 持有；只能等待 get_turn_state 完成，不能重复 continue",
                ));
            }
            "needs_reconciliation" => {
                let msg = "runtime 仍有待核对 tool call，拒绝继续";
                set_batch_error(conn, &batch.id, msg)?;
                return Err(validation(msg));
            }
            "ready_to_continue" | "interrupted" => {
                let resume = state.status == "interrupted" || state.requires_resume;
                if turn.status == turns::COMPLETED {
                    mark_receipts_state(conn, &batch.id, STATE_DELIVERED, STATE_CONTINUED, None)?;
                    set_batch_state(conn, &batch.id, BATCH_CONTINUED, None)?;
                    receipts = receipts_for_batch(conn, &batch.id)?;
                    batch = get_batch(conn, &batch.id)?;
                } else {
                    let previous_status = turn.status.clone();
                    let previous_error = turn.error.clone();
                    let running = if turn.status == turns::RUNNING {
                        true
                    } else {
                        let n = conn.execute(
                            "UPDATE pi_turns
                                SET status='running', error=NULL, finished_at=NULL, updated_at=?2
                              WHERE id=?1 AND status IN ('interrupted','error')",
                            rusqlite::params![batch.turn_id, db::now_ts()],
                        )?;
                        n > 0
                    };
                    if !running {
                        return Err(validation(format!(
                            "轮次状态 {} 不允许继续（取消/归档/已完成或仍在跑）",
                            turns::get(conn, &batch.turn_id)?.status
                        )));
                    }
                    // 最窄化取消竞态：CAS 后、Host 调用前再核对一次终态。
                    if turns::get(conn, &batch.turn_id)?.status != turns::RUNNING {
                        return Err(validation("轮次在恢复继续前已离开 running，拒绝调用模型"));
                    }
                    let ack = match host.continue_turn(&batch.session_id, &batch.turn_id, resume) {
                        Ok(ack) => ack,
                        Err(e) => {
                            let _ = restore_turn(
                                conn,
                                &batch.turn_id,
                                &previous_status,
                                previous_error.as_deref(),
                            );
                            set_batch_error(conn, &batch.id, &format!("续轮失败：{e:#}"))?;
                            return Err(anyhow::anyhow!(
                                "回执已送达，但续轮失败（收据保留，可重试）：{e:#}"
                            ));
                        }
                    };
                    let terminal_after = !ack.accepted
                        && ack.terminal.is_some()
                        && matches!(ack.status.as_str(), "completed" | "aborted" | "error");
                    if !ack.accepted && !terminal_after {
                        let _ = restore_turn(
                            conn,
                            &batch.turn_id,
                            &previous_status,
                            previous_error.as_deref(),
                        );
                        let msg = "continue_turn 未接受且无已确认终态";
                        set_batch_error(conn, &batch.id, msg)?;
                        return Err(validation(msg));
                    }
                    if ack.accepted {
                        if let Err(e) = validate_continue_ack(&ack, &batch) {
                            let _ = restore_turn(
                                conn,
                                &batch.turn_id,
                                &previous_status,
                                previous_error.as_deref(),
                            );
                            set_batch_error(conn, &batch.id, &format!("续轮响应不合规：{e:#}"))?;
                            return Err(e);
                        }
                        if ack.duplicate {
                            return Ok(drive_result(
                                &batch,
                                &receipts,
                                "in_progress",
                                "runtime 返回 duplicate active turn；等待 get_turn_state 完成，不重复续轮",
                            ));
                        }
                        if fail == Some(FailPoint::AfterContinue) {
                            return Err(anyhow::anyhow!(
                                "测试故障注入：续轮已接受、未落 continued（重试必须 get_turn_state 核对）"
                            ));
                        }
                        if !ack.native_results_complete || ack.needs_reconciliation {
                            return Ok(drive_result(
                                &batch,
                                &receipts,
                                "in_progress",
                                "runtime 已接受续轮但仍有待核对调用；等待状态完成",
                            ));
                        }
                    }
                    // accepted=false + terminal：get_turn_state 后、continue 前轮次已完成/取消/出错。
                    // 收据已送达，按终态幂等收口；绝不回滚成 running，也不重跑模型。
                    mark_receipts_state(conn, &batch.id, STATE_DELIVERED, STATE_CONTINUED, None)?;
                    set_batch_state(conn, &batch.id, BATCH_CONTINUED, None)?;
                    receipts = receipts_for_batch(conn, &batch.id)?;
                    batch = get_batch(conn, &batch.id)?;
                    if terminal_after {
                        finalize_batch(conn, &batch, &receipts)?;
                        let batch = get_batch(conn, &batch.id)?;
                        let receipts = receipts_for_batch(conn, &batch.id)?;
                        let message = if ack.status == "completed" {
                            "收据已送达；轮次已在 continue 前完成，未重复启动模型"
                        } else {
                            "收据已送达；轮次已 aborted/error，不重跑模型，已收口已核对记录"
                        };
                        return Ok(drive_result(&batch, &receipts, "resolved", message));
                    }
                }
            }
            other => {
                let msg = format!("runtime 返回未知 turn 状态 {other}，拒绝继续");
                set_batch_error(conn, &batch.id, &msg)?;
                return Err(validation(msg));
            }
        }
    }

    if receipts.iter().all(|r| r.state == STATE_CONTINUED) && batch.state == BATCH_CONTINUED {
        finalize_batch(conn, &batch, &receipts)?;
        batch = get_batch(conn, &batch.id)?;
        receipts = receipts_for_batch(conn, &batch.id)?;
        return Ok(drive_result(
            &batch,
            &receipts,
            "resolved",
            "恢复收据已送达并成功继续同轮；execution 已标 recovered，未重复业务写",
        ));
    }

    Ok(drive_result(
        &batch,
        &receipts,
        "in_progress",
        "恢复批次尚未完成；保留 pending 状态，等待单 worker 再核对",
    ))
}

fn drive_result(
    batch: &RecoveryBatch,
    receipts: &[ReceiptRow],
    state: &str,
    message: &str,
) -> RecoveryDriveResult {
    RecoveryDriveResult {
        session_id: batch.session_id.clone(),
        turn_id: batch.turn_id.clone(),
        batch_id: batch.id.clone(),
        state: state.to_string(),
        receipts: receipts.iter().map(ReceiptRow::to_view).collect(),
        message: message.to_string(),
    }
}

fn restore_turn(
    conn: &Connection,
    turn_id: &str,
    status: &str,
    error: Option<&str>,
) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE pi_turns SET status=?2, error=?3, updated_at=?4
          WHERE id=?1 AND status='running'",
        rusqlite::params![turn_id, status, error, db::now_ts()],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
struct Context {
    session: Session,
    turn: PiTurn,
    task: Option<AgentTask>,
    latest_turn_id: String,
}

fn load_preview_context(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<Context> {
    let session = sessions::get(conn, session_id)?;
    if session.status != "active" {
        return Err(validation("会话已归档/非 active，拒绝恢复"));
    }
    let agent = agents::get(conn, &session.agent_id)?;
    if agent.kind != "pi" || !agent.enabled {
        return Err(validation("会话 agent 不是启用中的 Pi，拒绝恢复"));
    }
    let turn = turns::get(conn, turn_id)?;
    if turn.session_id != session_id {
        return Err(validation("轮次不属于该会话，拒绝恢复"));
    }
    let latest =
        turns::latest_for_session(conn, session_id)?.ok_or_else(|| validation("会话没有轮次"))?;
    if latest.id != turn.id {
        return Err(validation(format!(
            "只能恢复最近轮次：目标 {}，最近 {}",
            turn.id, latest.id
        )));
    }
    match turn.status.as_str() {
        turns::INTERRUPTED | turns::ERROR => {}
        turns::ABORTED => return Err(validation("轮次已取消/归档（aborted），拒绝恢复")),
        other => {
            return Err(validation(format!(
                "轮次状态 {other} 不允许恢复；只有 interrupted/error 可核对"
            )));
        }
    }
    let task = match turn.task_id.as_deref() {
        Some(id) => {
            let t = agent_tasks::get(conn, id)?;
            if t.status != "interrupted" {
                return Err(validation(format!(
                    "关联任务 {} 状态 {}，只有 interrupted 任务可恢复（取消/失败/完成均拒绝）",
                    t.id, t.status
                )));
            }
            ensure_task_grant_intact(conn, &t)?;
            Some(t)
        }
        None => None,
    };
    Ok(Context {
        session,
        turn,
        task,
        latest_turn_id: latest.id,
    })
}

fn load_receipt_context(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<Context> {
    let session = sessions::get(conn, session_id)?;
    if session.status != "active" {
        return Err(validation("会话已归档/非 active，拒绝恢复重试"));
    }
    let agent = agents::get(conn, &session.agent_id)?;
    if agent.kind != "pi" || !agent.enabled {
        return Err(validation("会话 agent 不是启用中的 Pi，拒绝恢复重试"));
    }
    let turn = turns::get(conn, turn_id)?;
    if turn.session_id != session_id {
        return Err(validation("轮次不属于该会话，拒绝恢复重试"));
    }
    if turn.status == turns::ABORTED {
        return Err(validation("轮次已取消/归档，拒绝恢复重试"));
    }
    if matches!(
        turn.status.as_str(),
        turns::QUEUED | turns::AWAITING_APPROVAL
    ) {
        return Err(validation(format!(
            "轮次状态 {} 仍在等待，拒绝恢复重试",
            turn.status
        )));
    }
    let latest = turns::latest_for_session(conn, session_id)?;
    if latest.map(|t| t.id).as_deref() != Some(turn_id) {
        return Err(validation("恢复重试期间出现更新轮次，拒绝旧轮恢复"));
    }
    let task = match turn.task_id.as_deref() {
        Some(id) => {
            let t = agent_tasks::get(conn, id)?;
            if !matches!(t.status.as_str(), "interrupted" | "running") {
                return Err(validation(format!(
                    "关联任务 {} 状态 {}，取消/失败/完成均拒绝继续恢复",
                    t.id, t.status
                )));
            }
            ensure_task_grant_intact(conn, &t)?;
            Some(t)
        }
        None => None,
    };
    Ok(Context {
        session,
        turn,
        task,
        latest_turn_id: turn_id.to_string(),
    })
}

fn ensure_task_grant_intact(conn: &Connection, task: &AgentTask) -> anyhow::Result<()> {
    let wanted: Vec<String> = serde_json::from_str(&task.scopes_json).unwrap_or_default();
    if wanted.is_empty() {
        return Ok(());
    }
    let Some(sid) = task.execution_session_id.as_deref() else {
        return Err(validation("任务缺少执行会话，拒绝恢复"));
    };
    let active = crate::pi::grants::active_scopes(conn, sid)?;
    if wanted.iter().any(|s| !active.iter().any(|a| a == s)) {
        return Err(validation(
            "任务普通写授权已被撤销，恢复不得补授；拒绝继续模型",
        ));
    }
    Ok(())
}

fn validate_batch_context(
    conn: &Connection,
    batch: &RecoveryBatch,
    _allow_terminal_task: bool,
) -> anyhow::Result<()> {
    let ctx = load_receipt_context(conn, &batch.session_id, &batch.turn_id)?;
    if ctx.turn.id != batch.turn_id {
        return Err(validation("恢复批次与轮次不一致"));
    }
    Ok(())
}

fn validate_recover_ack(
    ack: &RecoverToolResultsAck,
    batch: &RecoveryBatch,
    receipts: &[ReceiptRow],
) -> anyhow::Result<()> {
    if ack.session_id != batch.session_id || ack.turn_id != batch.turn_id || ack.turn_id.is_empty()
    {
        return Err(validation(
            "recover_tool_results 返回的 session/turn 与批次不一致",
        ));
    }
    if ack.native_session_id.is_empty() || ack.native_file.is_empty() {
        return Err(validation("recover_tool_results 未返回原生会话身份/文件"));
    }
    if !ack.complete || !ack.remaining.is_empty() {
        return Err(validation(
            "recover_tool_results 未完成（complete=false 或 remaining 非空）",
        ));
    }
    let expected: HashSet<&str> = receipts.iter().map(|r| r.call_id.as_str()).collect();
    let mut got = HashSet::new();
    for c in ack.recovered.iter().chain(ack.already.iter()) {
        if !got.insert(c.as_str()) {
            return Err(validation(format!(
                "recover_tool_results 重复返回 call {c}"
            )));
        }
        if !expected.contains(c.as_str()) {
            return Err(validation(format!(
                "recover_tool_results 返回了未提交的 call {c}"
            )));
        }
    }
    if got != expected {
        return Err(validation(
            "recover_tool_results 的 recovered/already 未覆盖全部提交收据",
        ));
    }
    Ok(())
}

fn validate_turn_state_ack(ack: &TurnStateAck, batch: &RecoveryBatch) -> anyhow::Result<()> {
    if ack.session_id != batch.session_id || ack.turn_id != batch.turn_id || ack.turn_id.is_empty()
    {
        return Err(validation(
            "get_turn_state 返回的 session/turn 与批次不一致",
        ));
    }
    if ack.native_session_id.is_empty() || ack.native_file.is_empty() {
        return Err(validation("get_turn_state 未返回原生会话身份/文件"));
    }
    match ack.status.as_str() {
        "completed"
        | "aborted"
        | "error"
        | "continuing"
        | "needs_reconciliation"
        | "ready_to_continue"
        | "interrupted" => {}
        other => {
            return Err(validation(format!(
                "get_turn_state 返回未知状态 {other}，拒绝猜测"
            )))
        }
    }
    if matches!(ack.status.as_str(), "ready_to_continue" | "completed")
        && !ack.pending_tool_calls.is_empty()
    {
        return Err(validation(
            "get_turn_state 声称可继续/完成但仍有 pending tool call",
        ));
    }
    if ack.status == "ready_to_continue" && !ack.native_results_complete {
        return Err(validation(
            "get_turn_state 声称 ready 但 native_results_complete=false",
        ));
    }
    if ack.status == "ready_to_continue" && ack.needs_reconciliation {
        return Err(validation(
            "get_turn_state 状态自相矛盾：ready 但 needs_reconciliation",
        ));
    }
    Ok(())
}

fn validate_continue_ack(ack: &ContinueTurnAck, batch: &RecoveryBatch) -> anyhow::Result<()> {
    if ack.session_id != batch.session_id || ack.turn_id != batch.turn_id || ack.turn_id.is_empty()
    {
        return Err(validation("continue_turn 返回的 session/turn 与批次不一致"));
    }
    if !ack.accepted || !ack.resumed {
        return Err(validation(
            "continue_turn 未接受/未恢复（accepted/resumed 非 true）",
        ));
    }
    if ack.status != "continuing" || !ack.active {
        return Err(validation("continue_turn 未返回 continuing active 状态"));
    }
    if ack.terminal.is_some() {
        return Err(validation("continue_turn 已返回终态，不能当作已继续"));
    }
    if !ack.pending_tool_calls.is_empty() {
        return Err(validation("continue_turn 仍返回 pending tool call"));
    }
    if ack.native_session_id.is_empty() || ack.native_file.is_empty() {
        return Err(validation("continue_turn 未返回原生会话身份/文件"));
    }
    if !ack.duplicate && (!ack.native_results_complete || ack.needs_reconciliation) {
        return Err(validation(
            "continue_turn 新接受但原生结果不完整/仍需核对，拒绝标记 continued",
        ));
    }
    Ok(())
}

fn decisions_mismatch_for_receipts(
    existing: &[ReceiptRow],
    decisions: &[RecoveryDecision],
) -> Option<String> {
    if decisions.is_empty() {
        return None;
    }
    let mut want = HashMap::new();
    for d in decisions {
        if want.insert(d.call_id.as_str(), d.action.as_str()).is_some() {
            return Some(format!("重复决策：{}", d.call_id));
        }
    }
    for r in existing {
        match want.get(r.call_id.as_str()) {
            Some(a) if *a == r.decision => {}
            Some(_) => return Some(format!("call {} 的人工结论与已持久化收据不一致", r.call_id)),
            None => return Some(format!("缺少已持久化 call {} 的人工结论", r.call_id)),
        }
    }
    if want.len() != existing.len() {
        return Some("人工结论包含未知 call id".into());
    }
    None
}

fn validate_batch_source(
    conn: &Connection,
    batch: &RecoveryBatch,
    receipts: &[ReceiptRow],
) -> anyhow::Result<()> {
    if receipts.is_empty() {
        return Err(validation("恢复批次没有收据"));
    }
    let all_receipts = receipts_for_turn(conn, &batch.session_id, &batch.turn_id)?;
    let resolved_exec_ids: HashSet<&str> = all_receipts
        .iter()
        .filter(|r| r.state == STATE_RESOLVED)
        .map(|r| r.execution_id.as_str())
        .collect();
    let execs = executions::list_by_turn(conn, &batch.turn_id)?;
    let expected_unresolved: HashSet<&str> = execs
        .iter()
        .filter(|e| !resolved_exec_ids.contains(e.id.as_str()))
        .map(|e| e.id.as_str())
        .collect();
    let actual: HashSet<&str> = receipts.iter().map(|r| r.execution_id.as_str()).collect();
    if expected_unresolved != actual {
        return Err(validation(
            "恢复批次未覆盖本轮全部待恢复执行（或出现新 call/已消失执行）；请重新预览登记",
        ));
    }
    for r in receipts {
        if r.batch_id != batch.id || r.session_id != batch.session_id || r.turn_id != batch.turn_id
        {
            return Err(validation("恢复收据不属于当前批次/会话/轮次"));
        }
        let exec = executions::get(conn, &r.execution_id)?;
        if exec.session_id != batch.session_id
            || exec.turn_id != batch.turn_id
            || exec.call_id != r.call_id
            || exec.tool_name != r.tool_name
            || exec.args_sha256 != r.args_sha256
        {
            return Err(validation(format!(
                "恢复收据与当前台账不一致（call {}）",
                r.call_id
            )));
        }
        let status_ok = match r.decision.as_str() {
            ACTION_RECOVER_SUCCESS => matches!(
                exec.status.as_str(),
                executions::SUCCEEDED | executions::UNCERTAIN
            ),
            ACTION_MANUAL_NOT_EXECUTED | ACTION_MANUAL_FAILED => {
                exec.status == executions::UNCERTAIN
            }
            ACTION_SEND_EXISTING_FAILURE => matches!(
                exec.status.as_str(),
                executions::FAILED | executions::CANCELLED | executions::UNCERTAIN
            ),
            other => return Err(validation(format!("未知恢复决策：{other}"))),
        };
        if !status_ok {
            return Err(validation(format!(
                "call {} 的台账状态 {} 与决策 {} 不匹配",
                r.call_id, exec.status, r.decision
            )));
        }
        if r.decision == ACTION_RECOVER_SUCCESS && exec.status == executions::SUCCEEDED {
            let current = exec
                .result_json
                .as_deref()
                .ok_or_else(|| validation(format!("call {} 的库内结果缺失", r.call_id)))?;
            let current: Value = serde_json::from_str(current)?;
            let receipt_result: Value = serde_json::from_str(&r.result_json)?;
            if current != receipt_result {
                return Err(validation(format!(
                    "call {} 的库内结果在确认后变化",
                    r.call_id
                )));
            }
        }
    }
    Ok(())
}

fn validate_pending_decisions(
    preview: &RecoveryPreview,
    decisions: &[RecoveryDecision],
) -> anyhow::Result<HashMap<String, String>> {
    let pending: Vec<&RecoveryCallPreview> = preview.calls.iter().filter(|c| !c.resolved).collect();
    if decisions.len() != pending.len() {
        return Err(validation(format!(
            "恢复登记必须覆盖本轮全部 {} 个待恢复调用（实际 {} 个决策）",
            pending.len(),
            decisions.len()
        )));
    }
    let mut out = HashMap::new();
    for d in decisions {
        if out.insert(d.call_id.clone(), d.action.clone()).is_some() {
            return Err(validation(format!("重复恢复决策：{}", d.call_id)));
        }
    }
    for c in &pending {
        let Some(action) = out.get(&c.call_id) else {
            return Err(validation(format!("缺少 call {} 的恢复决策", c.call_id)));
        };
        if !c.allowed_actions.iter().any(|a| a == action) {
            return Err(validation(format!(
                "call {} 不允许动作 {}（可选：{}）",
                c.call_id,
                action,
                c.allowed_actions.join(", ")
            )));
        }
    }
    if out.len() != pending.len() {
        return Err(validation("恢复决策包含待恢复调用之外的 call id"));
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct ReceiptRow {
    id: String,
    batch_id: String,
    execution_id: String,
    session_id: String,
    turn_id: String,
    call_id: String,
    tool_name: String,
    decision: String,
    args_json: String,
    args_sha256: String,
    result_json: String,
    receipt_sha256: String,
    preview_fingerprint: String,
    native_file: Option<String>,
    native_call_entry_id: Option<String>,
    native_result_entry_id: Option<String>,
    state: String,
    error: Option<String>,
}

impl ReceiptRow {
    fn to_wire(&self) -> RecoveryReceipt {
        let args: Value = serde_json::from_str(&self.args_json).unwrap_or(Value::Null);
        let result: Value = serde_json::from_str(&self.result_json).unwrap_or(Value::Null);
        RecoveryReceipt {
            receipt_id: self.id.clone(),
            call_id: self.call_id.clone(),
            tool_name: self.tool_name.clone(),
            args,
            text: result
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            details: result.get("details").cloned().unwrap_or(Value::Null),
            is_error: result
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn to_view(&self) -> RecoveryReceiptView {
        RecoveryReceiptView {
            receipt_id: self.id.clone(),
            batch_id: self.batch_id.clone(),
            decision: self.decision.clone(),
            state: self.state.clone(),
            error: self.error.clone(),
        }
    }
}

fn receipts_for_turn(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<Vec<ReceiptRow>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM tool_recovery_receipts
          WHERE session_id=?1 AND turn_id=?2
          ORDER BY call_id",
    )?;
    let rows = stmt.query_map([session_id, turn_id], row_to_receipt)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn receipts_for_batch(conn: &Connection, batch_id: &str) -> anyhow::Result<Vec<ReceiptRow>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM tool_recovery_receipts
          WHERE batch_id=?1
          ORDER BY call_id",
    )?;
    let rows = stmt.query_map([batch_id], row_to_receipt)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn row_to_receipt(r: &rusqlite::Row) -> rusqlite::Result<ReceiptRow> {
    Ok(ReceiptRow {
        id: r.get("id")?,
        batch_id: r.get("batch_id")?,
        execution_id: r.get("execution_id")?,
        session_id: r.get("session_id")?,
        turn_id: r.get("turn_id")?,
        call_id: r.get("call_id")?,
        tool_name: r.get("tool_name")?,
        decision: r.get("decision")?,
        args_json: r.get("args_json")?,
        args_sha256: r.get("args_sha256")?,
        result_json: r.get("result_json")?,
        receipt_sha256: r.get("receipt_sha256")?,
        preview_fingerprint: r.get("preview_fingerprint")?,
        native_file: r.get("native_file")?,
        native_call_entry_id: r.get("native_call_entry_id")?,
        native_result_entry_id: r.get("native_result_entry_id")?,
        state: r.get("state")?,
        error: r.get("error")?,
    })
}

fn insert_receipt(conn: &Connection, r: &ReceiptRow) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO tool_recovery_receipts
           (id, batch_id, execution_id, session_id, turn_id, call_id, tool_name, decision,
            args_json, args_sha256, result_json, receipt_sha256, preview_fingerprint,
            native_file, native_call_entry_id, native_result_entry_id,
            state, error, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,NULL,?18,?18)",
        rusqlite::params![
            r.id,
            r.batch_id,
            r.execution_id,
            r.session_id,
            r.turn_id,
            r.call_id,
            r.tool_name,
            r.decision,
            r.args_json,
            r.args_sha256,
            r.result_json,
            r.receipt_sha256,
            r.preview_fingerprint,
            r.native_file,
            r.native_call_entry_id,
            r.native_result_entry_id,
            r.state,
            db::now_ts()
        ],
    )?;
    Ok(())
}

fn row_to_batch(r: &rusqlite::Row) -> rusqlite::Result<RecoveryBatch> {
    Ok(RecoveryBatch {
        id: r.get("id")?,
        session_id: r.get("session_id")?,
        turn_id: r.get("turn_id")?,
        preview_fingerprint: r.get("preview_fingerprint")?,
        state: r.get("state")?,
        owner: r.get("owner")?,
        attempts: r.get("attempts")?,
        error: r.get("error")?,
    })
}

fn get_batch(conn: &Connection, batch_id: &str) -> anyhow::Result<RecoveryBatch> {
    conn.query_row(
        "SELECT * FROM tool_recovery_batches WHERE id=?1",
        [batch_id],
        row_to_batch,
    )
    .optional()?
    .ok_or_else(|| validation(format!("恢复批次不存在：{batch_id}")))
}

fn active_batch_for_turn(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<Option<RecoveryBatch>> {
    Ok(conn
        .query_row(
            "SELECT * FROM tool_recovery_batches
              WHERE session_id=?1 AND turn_id=?2
                AND state IN ('queued','claimed','delivered','continued')
              ORDER BY created_at DESC LIMIT 1",
            [session_id, turn_id],
            row_to_batch,
        )
        .optional()?)
}

fn latest_resolved_batch(
    conn: &Connection,
    session_id: &str,
    turn_id: &str,
) -> anyhow::Result<Option<RecoveryBatch>> {
    Ok(conn
        .query_row(
            "SELECT * FROM tool_recovery_batches
              WHERE session_id=?1 AND turn_id=?2 AND state='resolved'
              ORDER BY resolved_at DESC LIMIT 1",
            [session_id, turn_id],
            row_to_batch,
        )
        .optional()?)
}

fn claim_batch(
    conn: &Connection,
    batch: &RecoveryBatch,
    owner: &str,
) -> anyhow::Result<RecoveryBatch> {
    let now = db::now_ts();
    crate::domain::with_immediate_tx(conn, |tx| {
        let n = match batch.state.as_str() {
            BATCH_QUEUED => tx.execute(
                "UPDATE tool_recovery_batches
                    SET state='claimed', owner=?2, attempts=attempts+1,
                        claimed_at=?3, updated_at=?3, error=NULL
                  WHERE id=?1 AND state='queued'",
                rusqlite::params![batch.id, owner, now],
            )?,
            BATCH_CLAIMED => {
                if batch.owner.as_deref() != Some(owner) {
                    return Err(validation("恢复批次由其他 worker 持有，拒绝并发驱动"));
                }
                tx.execute(
                    "UPDATE tool_recovery_batches SET updated_at=?2 WHERE id=?1 AND state='claimed'",
                    rusqlite::params![batch.id, now],
                )?
            }
            BATCH_DELIVERED | BATCH_CONTINUED => tx.execute(
                "UPDATE tool_recovery_batches SET owner=?2, updated_at=?3 WHERE id=?1 AND state=?4",
                rusqlite::params![batch.id, owner, now, batch.state],
            )?,
            BATCH_RESOLVED => 0,
            other => return Err(validation(format!("恢复批次状态 {other} 不可认领"))),
        };
        if n == 0 {
            return Err(validation("恢复批次 CAS 认领失败（状态已变化）"));
        }
        get_batch(tx, &batch.id)
    })
}

fn set_batch_state(
    conn: &Connection,
    batch_id: &str,
    state: &str,
    error: Option<&str>,
) -> anyhow::Result<()> {
    let now = db::now_ts();
    conn.execute(
        "UPDATE tool_recovery_batches
            SET state=?2, error=?3, updated_at=?4,
                resolved_at=CASE WHEN ?2='resolved' THEN ?4 ELSE resolved_at END
          WHERE id=?1",
        rusqlite::params![batch_id, state, error, now],
    )?;
    Ok(())
}

fn set_batch_error(conn: &Connection, batch_id: &str, err: &str) -> anyhow::Result<()> {
    conn.execute(
        "UPDATE tool_recovery_batches SET error=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![batch_id, err, db::now_ts()],
    )?;
    Ok(())
}

fn mark_receipts_state(
    conn: &Connection,
    batch_id: &str,
    from: &str,
    to: &str,
    error: Option<&str>,
) -> anyhow::Result<()> {
    let now = db::now_ts();
    crate::domain::with_immediate_tx(conn, |tx| {
        let n = tx.execute(
            "UPDATE tool_recovery_receipts
                SET state=?3, error=?4, updated_at=?5,
                    delivered_at=CASE WHEN ?3='delivered' THEN ?5 ELSE delivered_at END,
                    continued_at=CASE WHEN ?3='continued' THEN ?5 ELSE continued_at END
              WHERE batch_id=?1 AND state=?2",
            rusqlite::params![batch_id, from, to, error, now],
        )?;
        let total: i64 = tx.query_row(
            "SELECT COUNT(*) FROM tool_recovery_receipts WHERE batch_id=?1",
            [batch_id],
            |r| r.get(0),
        )?;
        if n as i64 != total {
            return Err(validation(format!(
                "恢复收据状态机不一致（更新 {n}/{total}）"
            )));
        }
        Ok(())
    })?;
    Ok(())
}

fn finalize_batch(
    conn: &Connection,
    batch: &RecoveryBatch,
    receipts: &[ReceiptRow],
) -> anyhow::Result<()> {
    let now = db::now_ts();
    crate::domain::with_immediate_tx(conn, |tx| {
        let session = sessions::get(tx, &batch.session_id)?;
        if session.status != "active" {
            return Err(validation("会话已归档/非 active，拒绝恢复收口"));
        }
        let turn = turns::get(tx, &batch.turn_id)?;
        if turn.status == turns::ABORTED {
            return Err(validation("轮次已取消/归档，拒绝恢复收口"));
        }
        for r in receipts {
            if r.batch_id != batch.id {
                return Err(validation("恢复收据不属于当前批次"));
            }
            let exec = executions::get(tx, &r.execution_id)?;
            if exec.call_id != r.call_id
                || exec.tool_name != r.tool_name
                || exec.args_sha256 != r.args_sha256
            {
                return Err(validation(format!(
                    "恢复收口时 call {} 与台账不一致",
                    r.call_id
                )));
            }
            let result: Value = serde_json::from_str(&r.result_json)?;
            let is_error = result
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match r.decision.as_str() {
                ACTION_RECOVER_SUCCESS => {
                    if is_error {
                        return Err(validation(format!(
                            "call {} 的成功收据含 is_error=true",
                            r.call_id
                        )));
                    }
                    match exec.status.as_str() {
                        executions::SUCCEEDED => {
                            let raw = exec.result_json.as_deref().ok_or_else(|| {
                                validation(format!("call {} 已 succeeded 但结果缺失", r.call_id))
                            })?;
                            let current: Value = serde_json::from_str(raw)?;
                            if current != result {
                                return Err(validation(format!(
                                    "call {} 的库内结果与成功收据不一致",
                                    r.call_id
                                )));
                            }
                        }
                        executions::UNCERTAIN => {
                            tx.execute(
                                "UPDATE tool_executions
                                    SET status='succeeded', result_json=?2, error=NULL,
                                        completed_at=?3, updated_at=?3,
                                        recovery_receipt_id=?4, recovered_at=?3
                                  WHERE id=?1 AND status='uncertain'",
                                rusqlite::params![r.execution_id, r.result_json, now, r.id],
                            )?;
                        }
                        other => {
                            return Err(validation(format!(
                                "call {} 状态 {other} 不能恢复为成功",
                                r.call_id
                            )))
                        }
                    }
                }
                ACTION_MANUAL_NOT_EXECUTED | ACTION_MANUAL_FAILED => {
                    if !is_error || exec.status != executions::UNCERTAIN {
                        return Err(validation(format!(
                            "call {} 状态 {} 不允许人工失败收口",
                            r.call_id, exec.status
                        )));
                    }
                    tx.execute(
                        "UPDATE tool_executions
                            SET status='failed', result_json=?2, error=?3,
                                completed_at=?4, updated_at=?4,
                                recovery_receipt_id=?5, recovered_at=?4
                          WHERE id=?1 AND status='uncertain'",
                        rusqlite::params![
                            r.execution_id,
                            r.result_json,
                            result
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("人工核对按失败结束"),
                            now,
                            r.id
                        ],
                    )?;
                }
                ACTION_SEND_EXISTING_FAILURE => {
                    if !is_error {
                        return Err(validation("失败收据必须 is_error=true"));
                    }
                    if !matches!(
                        exec.status.as_str(),
                        executions::FAILED | executions::CANCELLED | executions::UNCERTAIN
                    ) {
                        return Err(validation(format!(
                            "call {} 状态 {} 不允许失败结束",
                            r.call_id, exec.status
                        )));
                    }
                    tx.execute(
                        "UPDATE tool_executions
                            SET result_json=COALESCE(result_json, ?2),
                                status=CASE WHEN status='uncertain' THEN 'failed' ELSE status END,
                                error=COALESCE(error, ?3), updated_at=?4,
                                recovery_receipt_id=?5, recovered_at=?4
                          WHERE id=?1",
                        rusqlite::params![
                            r.execution_id,
                            r.result_json,
                            result
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("工具执行失败"),
                            now,
                            r.id
                        ],
                    )?;
                }
                other => return Err(validation(format!("未知恢复决策：{other}"))),
            }
            if r.decision == ACTION_RECOVER_SUCCESS && exec.status == executions::SUCCEEDED {
                tx.execute(
                    "UPDATE tool_executions
                        SET recovery_receipt_id=?2, recovered_at=?3, updated_at=?3
                      WHERE id=?1",
                    rusqlite::params![r.execution_id, r.id, now],
                )?;
            }
        }
        let n = tx.execute(
            "UPDATE tool_recovery_receipts
                SET state='resolved', resolved_at=?2, updated_at=?2
              WHERE batch_id=?1 AND state='continued'",
            rusqlite::params![batch.id, now],
        )?;
        if n as usize != receipts.len() {
            return Err(validation("恢复收据 resolved 状态机不一致"));
        }
        tx.execute(
            "UPDATE tool_recovery_batches
                SET state='resolved', resolved_at=?2, updated_at=?2, error=NULL
              WHERE id=?1 AND state='continued'",
            rusqlite::params![batch.id, now],
        )?;
        Ok(())
    })?;
    Ok(())
}

fn build_receipt_rows(
    conn: &Connection,
    preview: &RecoveryPreview,
    actions: &HashMap<String, String>,
    batch_id: &str,
) -> anyhow::Result<Vec<ReceiptRow>> {
    let mut rows = Vec::new();
    for call in &preview.calls {
        if call.resolved {
            continue;
        }
        let Some(exec_id) = call.execution_id.as_deref() else {
            return Err(validation("native-only 调用不能生成恢复收据"));
        };
        let Some(action) = actions.get(&call.call_id) else {
            return Err(validation(format!("缺少 call {} 的决策", call.call_id)));
        };
        if !call.allowed_actions.iter().any(|a| a == action) {
            return Err(validation(format!(
                "call {} 不允许动作 {}",
                call.call_id, action
            )));
        }
        let mut result = call
            .result
            .clone()
            .ok_or_else(|| validation(format!("call {} 缺少可发送结果", call.call_id)))?;
        // args/result 以当前台账重读为准；预览结果的指纹已在确认前核对
        let exec = executions::get(conn, exec_id)?;
        if exec.call_id != call.call_id
            || exec.tool_name != call.tool_name
            || Some(exec.args_sha256.as_str()) != call.args_sha256.as_deref()
        {
            return Err(validation(format!(
                "call {} 的台账在确认时变化",
                call.call_id
            )));
        }
        let status_ok = match action.as_str() {
            ACTION_RECOVER_SUCCESS => matches!(
                exec.status.as_str(),
                executions::SUCCEEDED | executions::UNCERTAIN
            ),
            ACTION_MANUAL_NOT_EXECUTED | ACTION_MANUAL_FAILED => {
                exec.status == executions::UNCERTAIN
            }
            ACTION_SEND_EXISTING_FAILURE => matches!(
                exec.status.as_str(),
                executions::FAILED | executions::CANCELLED | executions::UNCERTAIN
            ),
            _ => false,
        };
        if !status_ok {
            return Err(validation(format!(
                "call {} 的台账状态 {} 与动作 {} 不匹配",
                call.call_id, exec.status, action
            )));
        }
        match action.as_str() {
            ACTION_RECOVER_SUCCESS if exec.status == executions::SUCCEEDED => {
                let raw = exec
                    .result_json
                    .as_deref()
                    .ok_or_else(|| validation(format!("call {} 缺少库内结果", call.call_id)))?;
                let current: Value = parse_result_payload(raw)?;
                if current != result {
                    return Err(validation(format!(
                        "call {} 的库内结果在确认时变化",
                        call.call_id
                    )));
                }
                result = current;
            }
            ACTION_RECOVER_SUCCESS => {
                if let Some(raw) = &exec.result_json {
                    let current: Value = parse_result_payload(raw)?;
                    if current != result {
                        return Err(validation(format!(
                            "call {} 的 uncertain 结果与原生证据冲突",
                            call.call_id
                        )));
                    }
                    result = current;
                }
            }
            ACTION_MANUAL_NOT_EXECUTED | ACTION_MANUAL_FAILED => {
                if exec.result_json.is_some() {
                    return Err(validation(format!(
                        "call {} 已有库内结果，不能人工按失败收尾",
                        call.call_id
                    )));
                }
                result = if action == ACTION_MANUAL_NOT_EXECUTED {
                    manual_not_executed_result(&exec)
                } else {
                    manual_failed_result(&exec)
                };
            }
            ACTION_SEND_EXISTING_FAILURE => {
                if let Some(raw) = &exec.result_json {
                    let current: Value = parse_result_payload(raw)?;
                    if current != result {
                        return Err(validation(format!(
                            "call {} 的失败结果在确认时变化",
                            call.call_id
                        )));
                    }
                    result = current;
                }
            }
            _ => {}
        }
        let is_error = result
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if action == ACTION_RECOVER_SUCCESS && is_error {
            return Err(validation("成功动作不能发送 is_error=true 结果"));
        }
        if matches!(
            action.as_str(),
            ACTION_MANUAL_NOT_EXECUTED | ACTION_MANUAL_FAILED
        ) && !is_error
        {
            return Err(validation("人工失败结论必须发送 error 结果"));
        }
        if action == ACTION_SEND_EXISTING_FAILURE && !is_error {
            return Err(validation("失败动作必须发送 error 结果"));
        }
        let args: Value = serde_json::from_str(&exec.args_json)?;
        let result_json = serde_json::to_string(&result)?;
        let receipt = RecoveryReceipt {
            receipt_id: String::new(),
            call_id: call.call_id.clone(),
            tool_name: call.tool_name.clone(),
            args: args.clone(),
            text: result
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            details: result.get("details").cloned().unwrap_or(Value::Null),
            is_error,
        };
        let receipt_sha = receipt_hash(
            &receipt,
            action,
            &preview.session_id,
            &preview.turn_id,
            exec_id,
        );

        let id = format!("rcpt_{}", &receipt_sha[..32]);
        rows.push(ReceiptRow {
            id,
            batch_id: batch_id.to_string(),
            execution_id: exec_id.to_string(),
            session_id: preview.session_id.clone(),
            turn_id: preview.turn_id.clone(),
            call_id: call.call_id.clone(),
            tool_name: call.tool_name.clone(),
            decision: action.clone(),
            args_json: exec.args_json,
            args_sha256: exec.args_sha256,
            result_json,
            receipt_sha256: receipt_sha,
            preview_fingerprint: preview.preview_fingerprint.clone(),
            native_file: Some(call.evidence.native_file.clone()).filter(|s| !s.is_empty()),
            native_call_entry_id: call.evidence.call_entry_id.clone(),
            native_result_entry_id: call.evidence.result_entry_id.clone(),
            state: STATE_CONFIRMED.into(),
            error: None,
        });
    }
    Ok(rows)
}

fn receipt_hash(
    receipt: &RecoveryReceipt,
    action: &str,
    session_id: &str,
    turn_id: &str,
    execution_id: &str,
) -> String {
    let v = json!({
        "action": action,
        "session_id": session_id,
        "turn_id": turn_id,
        "execution_id": execution_id,
        "call_id": receipt.call_id,
        "tool_name": receipt.tool_name,
        "args": receipt.args,
        "text": receipt.text,
        "details": receipt.details,
        "is_error": receipt.is_error,
    });
    crate::pi::turns::sha256_hex(&serde_json::to_string(&v).unwrap_or_default())
}

fn fallback_call_preview(conn: &Connection, e: &Execution) -> RecoveryCallPreview {
    let args = serde_json::from_str::<Value>(&e.args_json).unwrap_or(Value::Null);
    let ledger_result = e
        .result_json
        .as_deref()
        .and_then(|s| parse_result_payload(s).ok());
    RecoveryCallPreview {
        execution_id: Some(e.id.clone()),
        call_id: e.call_id.clone(),
        tool_name: e.tool_name.clone(),
        status: e.status.clone(),
        args,
        args_sha256: Some(e.args_sha256.clone()),
        ledger_result: ledger_result.clone(),
        native_result: None,
        result: None,
        result_source: None,
        evidence: RecoveryEvidence {
            native_file: String::new(),
            native_turn_marker: String::new(),
            call_entry_id: None,
            result_entry_id: None,
            call_found: false,
            args_match: false,
            result_found: false,
            result_match: false,
            notes: Vec::new(),
        },
        target_records: ledger_result
            .as_ref()
            .map(|r| target_records_for_result(conn, r))
            .unwrap_or_default(),
        receipt: None,
        resolved: false,
        allowed_actions: Vec::new(),
        recommended_action: None,
        conflicts: Vec::new(),
    }
}

fn make_call_preview(
    conn: &Connection,
    e: &Execution,
    args: Value,
    ledger_result: Option<Value>,
    native_result: Option<Value>,
    evidence: RecoveryEvidence,
    chosen: Option<Value>,
    source: Option<String>,
    conflicts: Vec<String>,
    allowed: Vec<String>,
    recommended: Option<String>,
    receipt: Option<&ReceiptRow>,
) -> RecoveryCallPreview {
    let resolved = receipt.map(|r| r.state == STATE_RESOLVED).unwrap_or(false);
    let allowed_actions = if resolved { Vec::new() } else { allowed };
    let recommended_action = if resolved { None } else { recommended };
    RecoveryCallPreview {
        execution_id: Some(e.id.clone()),
        call_id: e.call_id.clone(),
        tool_name: e.tool_name.clone(),
        status: e.status.clone(),
        args,
        args_sha256: Some(e.args_sha256.clone()),
        ledger_result,
        native_result,
        result: chosen.clone(),
        result_source: source,
        target_records: chosen
            .as_ref()
            .map(|r| target_records_for_result(conn, r))
            .unwrap_or_default(),
        evidence,
        receipt: receipt.map(ReceiptRow::to_view),
        resolved,
        allowed_actions,
        recommended_action,
        conflicts,
    }
}

fn build_call_preview(
    conn: &Connection,
    native: &NativeTurn,
    e: &Execution,
    call: Option<&NativeCall>,
    result: Option<&NativeResult>,
    receipt: Option<&ReceiptRow>,
) -> anyhow::Result<RecoveryCallPreview> {
    let args: Value = serde_json::from_str(&e.args_json)?;
    let ledger_result = match &e.result_json {
        Some(raw) => Some(parse_result_payload(raw)?),
        None => None,
    };
    let native_result = result.map(result_value);
    let mut conflicts = Vec::new();
    let mut evidence = RecoveryEvidence {
        native_file: native.file.clone(),
        native_turn_marker: native.turn_marker.clone(),
        call_entry_id: call.map(|c| c.entry_id.clone()),
        result_entry_id: result.map(|r| r.entry_id.clone()),
        call_found: call.is_some(),
        args_match: false,
        result_found: result.is_some(),
        result_match: false,
        notes: Vec::new(),
    };
    if call.is_none() {
        conflicts.push("原生轮次缺失对应 toolCall".into());
    }
    if result.is_none() {
        evidence.notes.push("原生轮次尚无 toolResult".into());
    }
    if let Some(c) = call {
        if c.tool_name != e.tool_name {
            conflicts.push(format!(
                "原生 toolCall name「{}」与台账「{}」不一致",
                c.tool_name, e.tool_name
            ));
        }
        if c.args == args {
            evidence.args_match = true;
        } else {
            conflicts.push("原生 toolCall args 与台账 args 不一致".into());
        }
    }
    if let (Some(l), Some(n)) = (&ledger_result, &native_result) {
        if l == n {
            evidence.result_match = true;
        } else {
            conflicts.push("库内结果与原生 toolResult 不一致".into());
        }
    }

    let (chosen, source, allowed, recommended) = match e.status.as_str() {
        executions::SUCCEEDED => {
            let Some(l) = ledger_result.clone() else {
                conflicts.push("succeeded 台账缺少 result_json".into());
                return Ok(make_call_preview(
                    conn,
                    e,
                    args,
                    ledger_result,
                    native_result,
                    evidence,
                    None,
                    None,
                    conflicts,
                    Vec::new(),
                    None,
                    receipt,
                ));
            };
            if l.get("is_error").and_then(Value::as_bool) == Some(true) {
                conflicts.push("succeeded 台账结果却标记 is_error=true".into());
            }
            // succeeded 的权威结果是同一业务事务持久化的 result_json；原生 toolResult
            // 尚未写入正是需要恢复的崩溃窗口，不能把“缺 native result”当冲突。
            if !evidence.call_found || !evidence.args_match {
                conflicts.push("succeeded 缺少原生 toolCall 或 args 与台账不一致".into());
            } else if evidence.result_found && !evidence.result_match {
                conflicts.push("succeeded 库内结果与原生 toolResult 不一致".into());
            }
            let ok = conflicts.is_empty();
            (
                Some(l),
                Some("ledger".to_string()),
                if ok {
                    vec![ACTION_RECOVER_SUCCESS.to_string()]
                } else {
                    Vec::new()
                },
                Some(ACTION_RECOVER_SUCCESS.to_string()),
            )
        }
        executions::UNCERTAIN => {
            if let Some(n) = native_result.clone() {
                if n.get("is_error").and_then(Value::as_bool) == Some(true) {
                    if ledger_result.is_some() {
                        conflicts.push("uncertain 的库内结果与原生 error 冲突".into());
                    }
                    let ok = conflicts.is_empty();
                    (
                        Some(n),
                        Some("native".to_string()),
                        if ok {
                            vec![ACTION_SEND_EXISTING_FAILURE.to_string()]
                        } else {
                            Vec::new()
                        },
                        Some(ACTION_SEND_EXISTING_FAILURE.to_string()),
                    )
                } else {
                    if let Some(l) = &ledger_result {
                        if Some(l) != native_result.as_ref() {
                            conflicts.push("uncertain 的库内结果与原生结果不一致".into());
                        }
                    }
                    let ok = conflicts.is_empty() && evidence.call_found && evidence.args_match;
                    (
                        Some(n),
                        Some("native".to_string()),
                        if ok {
                            vec![ACTION_RECOVER_SUCCESS.to_string()]
                        } else {
                            Vec::new()
                        },
                        Some(ACTION_RECOVER_SUCCESS.to_string()),
                    )
                }
            } else if ledger_result.is_some() {
                conflicts.push("uncertain 有库内结果但缺少原生结果，不能证明成功/失败".into());
                (None, None, Vec::new(), None)
            } else {
                let manual = manual_failed_result(e);
                let ok = evidence.call_found && evidence.args_match && conflicts.is_empty();
                (
                    Some(manual),
                    Some("manual".to_string()),
                    if ok {
                        vec![
                            ACTION_MANUAL_FAILED.to_string(),
                            ACTION_MANUAL_NOT_EXECUTED.to_string(),
                        ]
                    } else {
                        Vec::new()
                    },
                    Some(ACTION_MANUAL_FAILED.to_string()),
                )
            }
        }
        executions::FAILED | executions::CANCELLED => {
            let chosen = match (ledger_result.clone(), native_result.clone()) {
                (Some(l), Some(n)) if l != n => {
                    conflicts.push("失败/取消台账结果与原生结果不一致".into());
                    None
                }
                (Some(l), Some(_)) => Some(l),
                (Some(l), None) => Some(l),
                (None, Some(n)) => Some(n),
                (None, None) => Some(error_result(e)),
            };
            if let Some(v) = &chosen {
                if v.get("is_error").and_then(Value::as_bool) != Some(true) {
                    conflicts.push("失败/取消收据必须是 is_error=true".into());
                }
            }
            let ok = conflicts.is_empty();
            (
                chosen,
                Some("ledger".to_string()),
                if ok {
                    vec![ACTION_SEND_EXISTING_FAILURE.to_string()]
                } else {
                    Vec::new()
                },
                Some(ACTION_SEND_EXISTING_FAILURE.to_string()),
            )
        }
        executions::RUNNING | executions::AWAITING_APPROVAL => {
            conflicts.push(format!("执行仍处于 {}，不是可恢复终态", e.status));
            (None, None, Vec::new(), None)
        }
        other => {
            conflicts.push(format!("未知执行状态 {other}"));
            (None, None, Vec::new(), None)
        }
    };

    Ok(make_call_preview(
        conn,
        e,
        args,
        ledger_result,
        native_result,
        evidence,
        chosen,
        source,
        conflicts,
        allowed,
        recommended,
        receipt,
    ))
}

fn target_records_for_result(conn: &Connection, result: &Value) -> Vec<RecoveryTargetRecord> {
    let Some(details) = result.get("details").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut push = |kind: &str, id: &str, observed: Value, current: Value| {
        let label = observed
            .get("title")
            .or_else(|| observed.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
        out.push(RecoveryTargetRecord {
            kind: kind.to_string(),
            id: id.to_string(),
            label,
            observed,
            current,
        });
    };
    if let Some(id) = details
        .get("todo")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
    {
        let current = todos::get(conn, id)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(Value::Null);
        push(
            "todo",
            id,
            details.get("todo").cloned().unwrap_or(Value::Null),
            current,
        );
    }
    if let Some(id) = details
        .get("decision")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
    {
        let current = decisions::get(conn, id)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(Value::Null);
        push(
            "decision",
            id,
            details.get("decision").cloned().unwrap_or(Value::Null),
            current,
        );
    }
    if let Some(id) = details
        .get("section")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
    {
        let current = report_section_value(conn, id).unwrap_or(Value::Null);
        push(
            "report_section",
            id,
            details.get("section").cloned().unwrap_or(Value::Null),
            current,
        );
    }
    if let Some(id) = details
        .get("task")
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
    {
        let current = agent_tasks::get(conn, id)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(Value::Null);
        push(
            "task",
            id,
            details.get("task").cloned().unwrap_or(Value::Null),
            current,
        );
    }
    if let Some(id) = details.get("deleted_todo_id").and_then(Value::as_str) {
        push(
            "todo",
            id,
            details
                .get("deleted_todo_id")
                .cloned()
                .unwrap_or(Value::Null),
            Value::Null,
        );
    }
    out
}

fn report_section_value(conn: &Connection, id: &str) -> Option<Value> {
    conn.query_row(
        "SELECT id, period_type, period_key, content, source, created_at, updated_at
           FROM report_sections WHERE id=?1 AND deleted=0",
        [id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "period_type": r.get::<_, String>(1)?,
                "period_key": r.get::<_, String>(2)?,
                "content": r.get::<_, String>(3)?,
                "source": r.get::<_, String>(4)?,
                "created_at": r.get::<_, String>(5)?,
                "updated_at": r.get::<_, String>(6)?,
            }))
        },
    )
    .optional()
    .ok()
    .flatten()
}

// ---------- native active-branch 解析 ----------

#[derive(Debug, Clone)]
struct NativeCall {
    entry_id: String,
    call_id: String,
    tool_name: String,
    args: Value,
}

#[derive(Debug, Clone)]
struct NativeResult {
    entry_id: String,
    call_id: String,
    tool_name: String,
    text: String,
    details: Value,
    is_error: bool,
}

#[derive(Debug, Clone)]
struct NativeTurn {
    file: String,
    sha256: String,
    turn_marker: String,
    calls: Vec<NativeCall>,
    results: Vec<NativeResult>,
}

fn load_native_turn(
    session: &Session,
    turn: &PiTurn,
    pi_root: &Path,
) -> anyhow::Result<NativeTurn> {
    let paths = paths::agent_paths_at(pi_root, &session.agent_id)?;
    let Some(path) = native::locate(&paths, &session.id, session.native_session_ref.as_deref())?
    else {
        return Err(anyhow::anyhow!(
            "原生会话文件缺失：会话 {}（索引 ref={:?}）",
            session.id,
            session.native_session_ref
        ));
    };
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("读取原生会话失败（{}）：{e}", path.display()))?;
    let branch = active_branch(&raw, &path, &session.id)?;
    let parsed = parse_native_turn(&branch, &turn.id)?;
    let file = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("native.jsonl")
        .to_string();
    Ok(NativeTurn {
        file,
        sha256: turns::sha256_hex(&raw),
        turn_marker: parsed.0,
        calls: parsed.1,
        results: parsed.2,
    })
}

fn active_branch(raw: &str, path: &Path, session_id: &str) -> anyhow::Result<Vec<Value>> {
    let mut entries: Vec<Value> = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| {
            anyhow::anyhow!(
                "原生会话 JSON 损坏（{} 第 {} 行）：{e}",
                path.display(),
                i + 1
            )
        })?;
        entries.push(v);
    }
    let Some(header) = entries.first() else {
        return Err(anyhow::anyhow!(
            "原生会话文件为空/无 session 头：{}",
            path.display()
        ));
    };
    if header.get("type").and_then(Value::as_str) != Some("session") {
        return Err(anyhow::anyhow!(
            "原生会话首行不是 session 头：{}",
            path.display()
        ));
    }
    let header_id = header.get("id").and_then(Value::as_str).unwrap_or("");
    if header_id != session_id {
        return Err(anyhow::anyhow!(
            "原生会话头 id 与索引不一致（{} != {}）",
            header_id,
            session_id
        ));
    }
    let version = header.get("version").and_then(Value::as_i64).unwrap_or(1);
    if !(1..=3).contains(&version) {
        return Err(anyhow::anyhow!("不支持的原生会话版本: {version}"));
    }
    let mut body: Vec<Value> = entries.split_off(1);
    if version < 2 {
        let mut prev: Option<String> = None;
        for (i, e) in body.iter_mut().enumerate() {
            let id = format!("v1-{i}");
            e["id"] = Value::String(id.clone());
            e["parentId"] = prev.clone().map(Value::String).unwrap_or(Value::Null);
            prev = Some(id);
        }
    }
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for (i, e) in body.iter().enumerate() {
        let id = e
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("原生 entry 缺少 id（第 {} 条）", i + 2))?;
        if by_id.insert(id.to_string(), i).is_some() {
            return Err(anyhow::anyhow!("原生 entry id 重复: {id}"));
        }
    }
    let Some(last) = body.last() else {
        return Ok(Vec::new());
    };
    let mut path_idx = Vec::new();
    let mut cur = last.get("id").and_then(Value::as_str).map(str::to_string);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id.clone()) {
            return Err(anyhow::anyhow!("原生会话 parent 链成环: {id}"));
        }
        let Some(&idx) = by_id.get(&id) else {
            return Err(anyhow::anyhow!("原生会话 parent 链断裂：找不到 entry {id}"));
        };
        path_idx.push(idx);
        cur = body[idx]
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    path_idx.reverse();
    Ok(path_idx.into_iter().map(|i| body[i].clone()).collect())
}

fn parse_native_turn(
    branch: &[Value],
    target_turn: &str,
) -> anyhow::Result<(String, Vec<NativeCall>, Vec<NativeResult>)> {
    let mut current_turn: Option<String> = None;
    let mut target_marker: Option<String> = None;
    let mut last_marker: Option<String> = None;
    let mut calls: Vec<NativeCall> = Vec::new();
    let mut results: Vec<NativeResult> = Vec::new();
    let mut call_ids = HashSet::new();
    let mut result_ids = HashSet::new();

    for e in branch {
        if e.get("type").and_then(Value::as_str) == Some("custom")
            && e.get("customType").and_then(Value::as_str) == Some("workbench.turn")
        {
            let id = e
                .get("data")
                .and_then(|d| d.get("turn_id"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("workbench.turn marker 缺少 turn_id"))?
                .to_string();
            if id == target_turn {
                if target_marker.is_some() {
                    return Err(anyhow::anyhow!("原生轮次存在重复 turn marker：{id}"));
                }
                target_marker = Some(
                    e.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                );
            }
            last_marker = Some(id.clone());
            current_turn = Some(id);
            continue;
        }
        if current_turn.as_deref() != Some(target_turn) {
            continue;
        }
        let Some(message) = e.get("message") else {
            continue;
        };
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "assistant" {
            let Some(content) = message.get("content").and_then(Value::as_array) else {
                continue;
            };
            for block in content {
                if block.get("type").and_then(Value::as_str) != Some("toolCall") {
                    continue;
                }
                let call_id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow::anyhow!("原生 toolCall 缺少 id"))?
                    .to_string();
                let name = block
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow::anyhow!("原生 toolCall 缺少 name"))?
                    .to_string();
                if !call_ids.insert(call_id.clone()) {
                    return Err(anyhow::anyhow!("原生轮次重复 toolCall id：{call_id}"));
                }
                calls.push(NativeCall {
                    entry_id: e
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string(),
                    call_id,
                    tool_name: name,
                    args: block.get("arguments").cloned().unwrap_or_else(|| json!({})),
                });
            }
        } else if role == "toolResult" {
            let call_id = message
                .get("toolCallId")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("原生 toolResult 缺少 toolCallId"))?
                .to_string();
            let name = message
                .get("toolName")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("原生 toolResult 缺少 toolName"))?
                .to_string();
            if !result_ids.insert(call_id.clone()) {
                return Err(anyhow::anyhow!("原生轮次重复 toolResult：{call_id}"));
            }
            results.push(NativeResult {
                entry_id: e
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string(),
                call_id,
                tool_name: name,
                text: content_text(message.get("content")),
                details: message.get("details").cloned().unwrap_or(Value::Null),
                is_error: message.get("isError").and_then(Value::as_bool) == Some(true),
            });
        }
    }

    let marker = target_marker
        .ok_or_else(|| anyhow::anyhow!("原生 active branch 缺少轮次 marker：{target_turn}"))?;
    if last_marker.as_deref() != Some(target_turn) {
        return Err(anyhow::anyhow!(
            "原生 active branch 的最近轮次不是 {target_turn}（最近 {:?}）",
            last_marker
        ));
    }
    for r in &results {
        let call = calls
            .iter()
            .find(|c| c.call_id == r.call_id)
            .ok_or_else(|| anyhow::anyhow!("原生 toolResult 没有对应 toolCall：{}", r.call_id))?;
        if call.tool_name != r.tool_name {
            return Err(anyhow::anyhow!(
                "原生 toolResult name「{}」与 toolCall「{}」不一致",
                r.tool_name,
                call.tool_name
            ));
        }
    }
    Ok((marker, calls, results))
}

fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn result_value(r: &NativeResult) -> Value {
    json!({"text": r.text, "details": r.details, "is_error": r.is_error})
}

fn parse_result_payload(raw: &str) -> anyhow::Result<Value> {
    let v: Value = serde_json::from_str(raw)?;
    let text = v
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| validation("result_json 缺少 text"))?;
    let details = v.get("details").cloned().unwrap_or(Value::Null);
    let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    Ok(json!({"text": text, "details": details, "is_error": is_error}))
}

fn error_result(e: &Execution) -> Value {
    let text = e.error.clone().unwrap_or_else(|| "工具执行失败".into());
    json!({"text": text, "details": {"error": text}, "is_error": true})
}

fn manual_not_executed_result(e: &Execution) -> Value {
    json!({
        "text": "人工核对结论：用户确知该工具调用未执行；按失败结果结束，原写请求不会自动重试。",
        "details": {
            "manual_conclusion": "user_confirmed_not_executed",
            "evidence": "user_attestation",
            "execution_id": e.id,
            "call_id": e.call_id,
        },
        "is_error": true,
    })
}

fn manual_failed_result(e: &Execution) -> Value {
    json!({
        "text": "人工核对结论：无法确认该工具调用是否执行，用户明确选择按失败结束；不重放原写操作。",
        "details": {
            "manual_conclusion": "user_confirmed_failed_no_retry",
            "evidence": "none_found",
            "execution_id": e.id,
            "call_id": e.call_id,
        },
        "is_error": true,
    })
}

// ---------- 指纹 ----------

#[derive(Serialize)]
struct FpSource<'a> {
    session_id: &'a str,
    turn_id: &'a str,
    turn_status: &'a str,
    turn_updated_at: &'a str,
    turn_error: &'a Option<String>,
    task_id: Option<String>,
    task_status: Option<String>,
    latest_turn_id: &'a str,
    native_file: &'a str,
    native_sha256: &'a str,
    calls: Vec<FpCall>,
}

#[derive(Serialize)]
struct FpCall {
    execution_id: Option<String>,
    call_id: String,
    tool_name: String,
    status: String,
    args: Value,
    args_sha256: Option<String>,
    ledger_result: Option<Value>,
    native_result: Option<Value>,
    native_call_entry_id: Option<String>,
    native_result_entry_id: Option<String>,
}

fn preview_fingerprint(
    ctx: &Context,
    native: &NativeTurn,
    calls: &[RecoveryCallPreview],
) -> String {
    let mut fp_calls: Vec<FpCall> = calls
        .iter()
        .map(|c| FpCall {
            execution_id: c.execution_id.clone(),
            call_id: c.call_id.clone(),
            tool_name: c.tool_name.clone(),
            status: c.status.clone(),
            args: c.args.clone(),
            args_sha256: c.args_sha256.clone(),
            ledger_result: c.ledger_result.clone(),
            native_result: c.native_result.clone(),
            native_call_entry_id: c.evidence.call_entry_id.clone(),
            native_result_entry_id: c.evidence.result_entry_id.clone(),
        })
        .collect();
    fp_calls.sort_by(|a, b| a.call_id.cmp(&b.call_id));
    let source = FpSource {
        session_id: &ctx.session.id,
        turn_id: &ctx.turn.id,
        turn_status: &ctx.turn.status,
        turn_updated_at: &ctx.turn.updated_at,
        turn_error: &ctx.turn.error,
        task_id: ctx.task.as_ref().map(|t| t.id.clone()),
        task_status: ctx.task.as_ref().map(|t| t.status.clone()),
        latest_turn_id: &ctx.latest_turn_id,
        native_file: &native.file,
        native_sha256: &native.sha256,
        calls: fp_calls,
    };
    let encoded = serde_json::to_string(&source).unwrap_or_default();
    turns::sha256_hex(&encoded)
}

// ---------- 小工具 ----------

fn validation(msg: impl Into<String>) -> anyhow::Error {
    crate::domain::validation(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{agents, sessions, todos};
    use std::sync::Mutex;
    use tempfile::TempDir;

    #[derive(Default)]
    struct FakeHost {
        recover: Mutex<Vec<RecoverToolResultsRequest>>,
        continue_calls: Mutex<Vec<(String, String, bool)>>,
        recovered_calls: Mutex<HashSet<String>>,
        turn_status: Mutex<String>,
        fail_recover: Mutex<bool>,
        fail_continue: Mutex<bool>,
        bad_recover_ack: Mutex<bool>,
        bad_continue_ack: Mutex<bool>,
    }

    impl FakeHost {
        fn new() -> Self {
            let host = Self::default();
            *host.turn_status.lock().unwrap() = "ready_to_continue".into();
            host
        }
        fn recover_count(&self) -> usize {
            self.recover.lock().unwrap().len()
        }
        fn continue_count(&self) -> usize {
            self.continue_calls.lock().unwrap().len()
        }
        fn set_fail_recover(&self, v: bool) {
            *self.fail_recover.lock().unwrap() = v;
        }
        fn set_fail_continue(&self, v: bool) {
            *self.fail_continue.lock().unwrap() = v;
        }
        fn set_bad_recover_ack(&self, v: bool) {
            *self.bad_recover_ack.lock().unwrap() = v;
        }
        fn set_bad_continue_ack(&self, v: bool) {
            *self.bad_continue_ack.lock().unwrap() = v;
        }
        fn set_turn_status(&self, v: &str) {
            *self.turn_status.lock().unwrap() = v.into();
        }
    }

    impl RecoveryHost for FakeHost {
        fn get_turn_state(&self, session_id: &str, turn_id: &str) -> anyhow::Result<TurnStateAck> {
            let status = self.turn_status.lock().unwrap().clone();
            let terminal = if matches!(status.as_str(), "completed" | "aborted" | "error") {
                Some(json!({"status": status}))
            } else {
                None
            };
            Ok(TurnStateAck {
                session_id: session_id.into(),
                turn_id: turn_id.into(),
                native_session_id: "fake-native".into(),
                native_file: "fake-native.jsonl".into(),
                active: status == "continuing",
                pending_tool_calls: Vec::new(),
                native_results_complete: status != "continuing",
                needs_reconciliation: false,
                can_recover: status == "needs_reconciliation",
                can_continue: status == "ready_to_continue",
                requires_resume: status == "interrupted",
                status,
                terminal,
            })
        }

        fn recover_tool_results(
            &self,
            request: &RecoverToolResultsRequest,
        ) -> anyhow::Result<RecoverToolResultsAck> {
            self.recover.lock().unwrap().push(request.clone());
            if *self.fail_recover.lock().unwrap() {
                return Err(anyhow::anyhow!("fake recover failure"));
            }
            if *self.bad_recover_ack.lock().unwrap() {
                let remaining = request
                    .receipts
                    .first()
                    .map(|r| RecoveryRemainingCall {
                        call_id: r.call_id.clone(),
                        tool_name: r.tool_name.clone(),
                        args: r.args.clone(),
                    })
                    .into_iter()
                    .collect();
                return Ok(RecoverToolResultsAck {
                    session_id: request.session_id.clone(),
                    turn_id: request.turn_id.clone(),
                    native_session_id: "fake-native".into(),
                    native_file: "fake-native.jsonl".into(),
                    recovered: Vec::new(),
                    already: Vec::new(),
                    remaining,
                    complete: false,
                });
            }
            let mut recovered = Vec::new();
            let mut already = Vec::new();
            let mut known = self.recovered_calls.lock().unwrap();
            for r in &request.receipts {
                if known.insert(r.call_id.clone()) {
                    recovered.push(r.call_id.clone());
                } else {
                    already.push(r.call_id.clone());
                }
            }
            *self.turn_status.lock().unwrap() = "ready_to_continue".into();
            Ok(RecoverToolResultsAck {
                session_id: request.session_id.clone(),
                turn_id: request.turn_id.clone(),
                native_session_id: "fake-native".into(),
                native_file: "fake-native.jsonl".into(),
                recovered,
                already,
                remaining: Vec::new(),
                complete: true,
            })
        }

        fn continue_turn(
            &self,
            session_id: &str,
            turn_id: &str,
            resume: bool,
        ) -> anyhow::Result<ContinueTurnAck> {
            self.continue_calls.lock().unwrap().push((
                session_id.to_string(),
                turn_id.to_string(),
                resume,
            ));
            if *self.fail_continue.lock().unwrap() {
                return Err(anyhow::anyhow!("fake continue failure"));
            }
            if *self.bad_continue_ack.lock().unwrap() {
                return Ok(ContinueTurnAck {
                    session_id: session_id.into(),
                    turn_id: String::new(),
                    accepted: false,
                    resumed: false,
                    duplicate: false,
                    status: "running".into(),
                    active: false,
                    terminal: None,
                    pending_tool_calls: Vec::new(),
                    native_results_complete: false,
                    needs_reconciliation: false,
                    native_session_id: String::new(),
                    native_file: String::new(),
                });
            }
            *self.turn_status.lock().unwrap() = "continuing".into();
            Ok(ContinueTurnAck {
                session_id: session_id.into(),
                turn_id: turn_id.into(),
                accepted: true,
                resumed: true,
                duplicate: false,
                status: "continuing".into(),
                active: true,
                terminal: None,
                pending_tool_calls: Vec::new(),
                native_results_complete: true,
                needs_reconciliation: false,
                native_session_id: "fake-native".into(),
                native_file: "fake-native.jsonl".into(),
            })
        }
    }

    fn confirm_at(
        conn: &Connection,
        session_id: &str,
        turn_id: &str,
        preview_fingerprint: &str,
        decisions: &[RecoveryDecision],
        host: &dyn RecoveryHost,
        pi_root: &Path,
    ) -> anyhow::Result<RecoveryDriveResult> {
        let enq = enqueue_recovery_at(
            conn,
            session_id,
            turn_id,
            preview_fingerprint,
            decisions,
            pi_root,
        )?;
        if enq.status == "already_resolved" {
            return Ok(RecoveryDriveResult {
                session_id: session_id.into(),
                turn_id: turn_id.into(),
                batch_id: enq.batch_id.unwrap_or_default(),
                state: "already_resolved".into(),
                receipts: enq.receipts,
                message: enq.message,
            });
        }
        drive_recovery_inner(
            conn,
            enq.batch_id.as_deref().unwrap_or_default(),
            "test-worker",
            host,
            None,
        )
    }

    fn confirm_inner(
        conn: &Connection,
        session_id: &str,
        turn_id: &str,
        preview_fingerprint: &str,
        decisions: &[RecoveryDecision],
        host: &dyn RecoveryHost,
        fail: Option<FailPoint>,
        pi_root: &Path,
    ) -> anyhow::Result<RecoveryDriveResult> {
        let enq = enqueue_recovery_at(
            conn,
            session_id,
            turn_id,
            preview_fingerprint,
            decisions,
            pi_root,
        )?;
        if enq.status == "already_resolved" {
            return Ok(RecoveryDriveResult {
                session_id: session_id.into(),
                turn_id: turn_id.into(),
                batch_id: enq.batch_id.unwrap_or_default(),
                state: "already_resolved".into(),
                receipts: enq.receipts,
                message: enq.message,
            });
        }
        drive_recovery_inner(
            conn,
            enq.batch_id.as_deref().unwrap_or_default(),
            "test-worker",
            host,
            fail,
        )
    }

    struct Fixture {
        conn: Connection,
        agent_id: String,
        sid: String,
        turn: PiTurn,
        _root: TempDir,
        pi_root: std::path::PathBuf,
        native_ref: String,
    }

    impl Fixture {
        fn new(turn_status: &str) -> Self {
            let conn = crate::db::test_conn();
            let agent = agents::create(
                &conn,
                &agents::NewAgent {
                    name: format!("Pi-{}", db::new_id()),
                    kind: "pi".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sid = sessions::create(
                &conn,
                &sessions::NewSession {
                    agent_id: agent.id.clone(),
                    first_message: Some("恢复测试".into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .id;
            let turn = turns::enqueue(&conn, &sid, "原始用户输入", "chat", None).unwrap();
            assert!(turns::claim(&conn, &turn.id).unwrap());
            assert!(turns::finish(&conn, &turn.id, turn_status, Some("test terminal")).unwrap());
            let root = TempDir::new().unwrap();
            let pi_root = root.path().join("pi");
            let paths = paths::agent_paths_at(&pi_root, &agent.id).unwrap();
            paths.ensure_dirs().unwrap();
            let native_ref = format!("native_{sid}.jsonl");
            conn.execute(
                "UPDATE sessions SET native_session_ref=?2 WHERE id=?1",
                rusqlite::params![sid, native_ref],
            )
            .unwrap();
            Self {
                conn,
                agent_id: agent.id,
                sid,
                turn,
                _root: root,
                pi_root,
                native_ref,
            }
        }

        fn root(&self) -> &Path {
            &self.pi_root
        }

        fn write_native(&self, body: &str) {
            let paths = paths::agent_paths_at(&self.pi_root, &self.agent_id).unwrap();
            std::fs::write(paths.session_dir.join(&self.native_ref), body).unwrap();
        }

        fn write_simple_native(
            &self,
            call_id: &str,
            tool_name: &str,
            args: Value,
            result: Option<Value>,
        ) {
            let mut lines = vec![
                json!({"type":"session","version":3,"id":self.sid}).to_string(),
                json!({"type":"custom","customType":"workbench.turn","data":{"turn_id":self.turn.id},"id":"m1","parentId":null}).to_string(),
                json!({"type":"message","id":"a1","parentId":"m1","message":{
                    "role":"assistant",
                    "content":[{"type":"toolCall","id":call_id,"name":tool_name,"arguments":args}]
                }}).to_string(),
            ];
            if let Some(r) = result {
                lines.push(
                    json!({"type":"message","id":"r1","parentId":"a1","message":{
                        "role":"toolResult",
                        "toolCallId":call_id,
                        "toolName":tool_name,
                        "content":[{"type":"text","text":r.get("text").and_then(Value::as_str).unwrap_or("")}],
                        "details":r.get("details").cloned().unwrap_or(Value::Null),
                        "isError":r.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                    }})
                    .to_string(),
                );
            }
            self.write_native(&(lines.join("\n") + "\n"));
        }

        fn write_native_calls(&self, calls: &[(&str, &str, Value, Option<Value>)]) {
            let content: Vec<Value> = calls
                .iter()
                .map(|(call_id, tool_name, args, _)| {
                    json!({"type":"toolCall","id":call_id,"name":tool_name,"arguments":args})
                })
                .collect();
            let mut lines = vec![
                json!({"type":"session","version":3,"id":self.sid}).to_string(),
                json!({"type":"custom","customType":"workbench.turn","data":{"turn_id":self.turn.id},"id":"m1","parentId":null}).to_string(),
                json!({"type":"message","id":"a1","parentId":"m1","message":{
                    "role":"assistant",
                    "content":content
                }})
                .to_string(),
            ];
            let mut parent = "a1".to_string();
            for (idx, (call_id, tool_name, _, result)) in calls.iter().enumerate() {
                let Some(r) = result else { continue };
                let id = format!("r{}", idx + 1);
                lines.push(
                    json!({"type":"message","id":id,"parentId":parent,"message":{
                        "role":"toolResult",
                        "toolCallId":call_id,
                        "toolName":tool_name,
                        "content":[{"type":"text","text":r.get("text").and_then(Value::as_str).unwrap_or("")}],
                        "details":r.get("details").cloned().unwrap_or(Value::Null),
                        "isError":r.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                    }})
                    .to_string(),
                );
                parent = id;
            }
            self.write_native(&(lines.join("\n") + "\n"));
        }

        fn attach_task(&self, status: &str, scopes_json: &str) -> String {
            let task = agent_tasks::enqueue(
                &self.conn,
                &agent_tasks::NewAgentTask {
                    agent_id: self.agent_id.clone(),
                    todo_id: None,
                    prompt: "恢复任务".into(),
                    idem_key: None,
                    session_id: Some(self.sid.clone()),
                    execution_session_id: Some(self.sid.clone()),
                    approval_id: None,
                    scopes: vec![],
                },
            )
            .unwrap();
            self.conn
                .execute(
                    "UPDATE agent_tasks SET status=?2, scopes_json=?3, updated_at=?4 WHERE id=?1",
                    rusqlite::params![task.id, status, scopes_json, db::now_ts()],
                )
                .unwrap();
            self.conn
                .execute(
                    "UPDATE pi_turns SET task_id=?2, updated_at=?3 WHERE id=?1",
                    rusqlite::params![self.turn.id, task.id, db::now_ts()],
                )
                .unwrap();
            task.id
        }

        fn add_exec(
            &self,
            call_id: &str,
            tool_name: &str,
            args: &Value,
            status: &str,
            result: Option<Value>,
            error: Option<&str>,
        ) -> Execution {
            let args_json = serde_json::to_string(args).unwrap();
            let (e, _) = executions::begin(
                &self.conn,
                executions::NewExecution {
                    session_id: &self.sid,
                    turn_id: &self.turn.id,
                    call_id,
                    tool_name,
                    args_json: args_json.clone(),
                    args_sha256: turns::sha256_hex(&args_json),
                    status: executions::RUNNING,
                    approval_id: None,
                },
            )
            .unwrap();
            let result_str = result.map(|v| serde_json::to_string(&v).unwrap());
            assert!(
                executions::finish(&self.conn, &e.id, status, result_str.as_deref(), error)
                    .unwrap()
            );
            executions::get(&self.conn, &e.id).unwrap()
        }

        fn count(&self, table: &str) -> i64 {
            self.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        }

        fn recovered_at(&self, execution_id: &str) -> Option<String> {
            self.conn
                .query_row(
                    "SELECT recovered_at FROM tool_executions WHERE id=?1",
                    [execution_id],
                    |r| r.get(0),
                )
                .unwrap()
        }
    }

    fn ok_result(text: &str, details: Value) -> Value {
        json!({"text": text, "details": details, "is_error": false})
    }

    fn decisions(call_id: &str, action: &str) -> Vec<RecoveryDecision> {
        vec![RecoveryDecision {
            call_id: call_id.into(),
            action: action.into(),
        }]
    }

    #[test]
    fn succeeded_receipt_is_idempotent_and_does_not_duplicate_business_write() {
        let f = Fixture::new(turns::INTERRUPTED);
        let todo = todos::create(
            &crate::db::context(&f.conn),
            &todos::NewTodo {
                title: "已提交待办".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let args = json!({"title":"已提交待办"});
        let result = ok_result("已创建待办", json!({"todo": todo}));
        let e = f.add_exec(
            "call-1",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-1", "workbench_create_todo", args, Some(result));
        assert_eq!(f.count("todos"), 1);
        assert_eq!(f.count("pi_turns"), 1);
        assert_eq!(f.count("agent_tasks"), 0);
        assert_eq!(f.count("session_grants"), 0);
        assert_eq!(
            executions::unrecovered_for_session(&f.conn, &f.sid).unwrap(),
            1
        );

        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(preview.can_confirm, "{:?}", preview.conflicts);
        assert_eq!(preview.calls.len(), 1);
        assert_eq!(
            preview.calls[0].allowed_actions,
            vec![ACTION_RECOVER_SUCCESS]
        );
        assert_eq!(preview.calls[0].target_records.len(), 1);
        assert_eq!(
            preview.calls[0].target_records[0].current["title"],
            "已提交待办"
        );

        let host = FakeHost::new();
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-1", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert_eq!(host.recover_count(), 1);
        assert_eq!(host.continue_count(), 1);
        assert!(f.recovered_at(&e.id).is_some());
        assert_eq!(
            executions::unrecovered_for_session(&f.conn, &f.sid).unwrap(),
            0
        );
        assert_eq!(f.count("todos"), 1, "恢复不得重复业务写");
        assert_eq!(f.count("pi_turns"), 1, "恢复不得新增 user 轮次");
        assert_eq!(f.count("agent_tasks"), 0);

        // 重复确认：幂等，不再发回执/继续
        let again = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-1", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(again.state, "already_resolved");
        assert_eq!(host.recover_count(), 1);
        assert_eq!(host.continue_count(), 1);
    }

    #[test]
    fn uncertain_without_evidence_can_only_be_manually_failed() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"未知"});
        let e = f.add_exec(
            "call-u",
            "workbench_create_todo",
            &args,
            executions::UNCERTAIN,
            None,
            Some("result unknown"),
        );
        f.write_simple_native("call-u", "workbench_create_todo", args, None);
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(preview.can_confirm, "{:?}", preview.conflicts);
        assert!(preview.calls[0]
            .allowed_actions
            .contains(&ACTION_MANUAL_FAILED.to_string()));
        assert!(preview.calls[0]
            .allowed_actions
            .contains(&ACTION_MANUAL_NOT_EXECUTED.to_string()));
        assert_eq!(
            preview.calls[0].recommended_action.as_deref(),
            Some(ACTION_MANUAL_FAILED)
        );

        let host = FakeHost::new();
        let bad = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-u", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(bad.is_err(), "uncertain 不能凭人工勾成功");
        assert_eq!(host.recover_count(), 0);
        assert!(f.recovered_at(&e.id).is_none());

        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-u", ACTION_MANUAL_FAILED),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        let got = executions::get(&f.conn, &e.id).unwrap();
        assert_eq!(got.status, executions::FAILED);
        let raw = got.result_json.unwrap();
        assert!(raw.contains("is_error"));
        assert!(raw.contains("无法确认"));
        assert!(raw.contains("user_confirmed_failed_no_retry"));
        assert!(f.recovered_at(&e.id).is_some());
        let req = host.recover.lock().unwrap();
        assert_eq!(req.len(), 1);
        assert!(req[0].receipts[0].is_error);
        assert!(req[0].receipts[0].text.contains("无法确认"));
        assert_eq!(f.count("todos"), 0, "人工失败不得写业务");
    }

    #[test]
    fn uncertain_with_matching_native_result_can_be_recovered_as_success() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"原生已提交"});
        let result = ok_result("已创建待办", json!({}));
        let e = f.add_exec(
            "call-u-ok",
            "workbench_create_todo",
            &args,
            executions::UNCERTAIN,
            None,
            Some("ledger uncertain"),
        );
        f.write_simple_native(
            "call-u-ok",
            "workbench_create_todo",
            args,
            Some(result.clone()),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(preview.can_confirm, "{:?}", preview.conflicts);
        assert_eq!(
            preview.calls[0].allowed_actions,
            vec![ACTION_RECOVER_SUCCESS]
        );
        assert_eq!(preview.calls[0].result_source.as_deref(), Some("native"));

        let host = FakeHost::new();
        confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-u-ok", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        let got = executions::get(&f.conn, &e.id).unwrap();
        assert_eq!(got.status, executions::SUCCEEDED);
        assert_eq!(
            serde_json::from_str::<Value>(got.result_json.as_ref().unwrap()).unwrap(),
            result
        );
        assert!(f.recovered_at(&e.id).is_some());
    }

    #[test]
    fn failed_batch_preview_still_confirmable_with_original_fingerprint() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"retry-preview"});
        let result = ok_result("已创建", json!({"id":"t-retry"}));
        f.add_exec(
            "call-retry-preview",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-retry-preview", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-retry-preview", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        let batch_id = enq.batch_id.unwrap();
        f.conn.execute(
            "UPDATE tool_recovery_batches SET state='claimed', error='restart retry' WHERE id=?1",
            [&batch_id],
        ).unwrap();
        let again = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(again.can_confirm, "conflicts={:?}", again.conflicts);
        assert_eq!(again.preview_fingerprint, preview.preview_fingerprint);
        assert!(again.calls[0].allowed_actions.contains(&ACTION_RECOVER_SUCCESS.to_string()));
    }
    #[test]
    fn succeeded_ledger_without_native_result_is_confirmable() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"已提交无原生结果"});
        let ledger = ok_result("已创建待办", json!({"id":"t1"}));
        let e = f.add_exec(
            "call-no-native-result",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(ledger),
            None,
        );
        f.write_simple_native(
            "call-no-native-result",
            "workbench_create_todo",
            args,
            None,
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(preview.can_confirm, "conflicts={:?}", preview.conflicts);
        assert!(preview.conflicts.is_empty());
        assert_eq!(preview.calls[0].result_source.as_deref(), Some("ledger"));
        assert!(!preview.calls[0].evidence.result_found);
        let host = FakeHost::new();
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-no-native-result", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert_eq!(host.recover_count(), 1);
        assert!(f.recovered_at(&e.id).is_some());
    }
    #[test]
    fn result_conflict_blocks_confirmation() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"冲突"});
        let ledger = ok_result("库内结果", json!({"value":1}));
        f.add_exec(
            "call-c",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(ledger),
            None,
        );
        f.write_simple_native(
            "call-c",
            "workbench_create_todo",
            args,
            Some(ok_result("原生不同结果", json!({"value":2}))),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!preview.can_confirm);
        assert!(preview.conflicts.iter().any(|c| c.contains("不一致")));
        let host = FakeHost::new();
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-c", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn missing_native_file_or_corrupt_json_is_explicit_error() {
        let f = Fixture::new(turns::INTERRUPTED);
        f.add_exec(
            "call-missing",
            "workbench_create_todo",
            &json!({"title":"x"}),
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        let err = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap_err();
        assert!(format!("{err:#}").contains("原生"), "{err:#}");

        let f = Fixture::new(turns::INTERRUPTED);
        f.add_exec(
            "call-corrupt",
            "workbench_create_todo",
            &json!({"title":"x"}),
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        f.write_native("{not-json\n");
        let err = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap_err();
        assert!(format!("{err:#}").contains("损坏"), "{err:#}");
    }

    #[test]
    fn wrong_session_and_stale_preview_are_rejected() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"stale"});
        let result = ok_result("ok", json!({}));
        f.add_exec(
            "call-s",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-s", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        let wrong = preview_turn_at(&f.conn, "other-session", &f.turn.id, f.root());
        assert!(wrong.is_err());

        // 台账结果在预览后变化 → 旧 fingerprint 必须拒绝
        f.conn
            .execute(
                "UPDATE tool_executions SET result_json=?1, updated_at=?2 WHERE call_id='call-s'",
                rusqlite::params![ok_result("changed", json!({})).to_string(), db::now_ts()],
            )
            .unwrap();
        let stale = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-s", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(stale.is_err());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn cancelled_turn_is_rejected_before_host_call() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"cancel"});
        let result = ok_result("ok", json!({}));
        f.add_exec(
            "call-x",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-x", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        f.conn
            .execute(
                "UPDATE pi_turns SET status='aborted', error='用户取消', updated_at=?2 WHERE id=?1",
                rusqlite::params![f.turn.id, db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-x", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        assert_eq!(host.recover_count(), 0);
        assert_eq!(host.continue_count(), 0);
    }

    #[test]
    fn only_latest_turn_is_recoverable() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"old"});
        let result = ok_result("ok", json!({}));
        f.add_exec(
            "call-old",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-old", "workbench_create_todo", args, Some(result));
        turns::enqueue(&f.conn, &f.sid, "更新一轮", "chat", None).unwrap();
        let err = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap_err();
        assert!(format!("{err:#}").contains("最近"), "{err:#}");
    }

    #[test]
    fn native_name_or_args_mismatch_is_explicit_conflict() {
        // name 不一致
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"name"});
        f.add_exec(
            "call-name",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        f.write_simple_native(
            "call-name",
            "workbench_update_todo",
            args,
            Some(ok_result("ok", json!({}))),
        );
        let p = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p.can_confirm);
        assert!(p.calls[0].conflicts.iter().any(|c| c.contains("name")));

        // args 不一致
        let f = Fixture::new(turns::INTERRUPTED);
        f.add_exec(
            "call-args",
            "workbench_create_todo",
            &json!({"title":"ledger"}),
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        f.write_simple_native(
            "call-args",
            "workbench_create_todo",
            json!({"title":"native"}),
            Some(ok_result("ok", json!({}))),
        );
        let p = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p.can_confirm);
        assert!(p.calls[0].conflicts.iter().any(|c| c.contains("args")));
    }

    #[test]
    fn archived_session_is_rejected_before_host_call() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"archive"});
        let result = ok_result("ok", json!({}));
        f.add_exec(
            "call-archive",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-archive", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        f.conn
            .execute(
                "UPDATE sessions SET status='archived', updated_at=?2 WHERE id=?1",
                rusqlite::params![f.sid, db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-archive", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        assert_eq!(host.recover_count(), 0);
        assert_eq!(host.continue_count(), 0);
    }

    #[test]
    fn cancelled_task_is_rejected_before_host_call() {
        let f = Fixture::new(turns::INTERRUPTED);
        let task = agent_tasks::enqueue(
            &f.conn,
            &agent_tasks::NewAgentTask {
                agent_id: f.agent_id.clone(),
                todo_id: None,
                prompt: "任务".into(),
                idem_key: None,
                session_id: Some(f.sid.clone()),
                execution_session_id: Some(f.sid.clone()),
                approval_id: None,
                scopes: vec![],
            },
        )
        .unwrap();
        f.conn
            .execute(
                "UPDATE agent_tasks SET status='cancelled', updated_at=?2 WHERE id=?1",
                rusqlite::params![task.id, db::now_ts()],
            )
            .unwrap();
        f.conn
            .execute(
                "UPDATE pi_turns SET task_id=?2, updated_at=?3 WHERE id=?1",
                rusqlite::params![f.turn.id, task.id, db::now_ts()],
            )
            .unwrap();
        let err = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap_err();
        assert!(format!("{err:#}").contains("任务"), "{err:#}");
    }

    #[test]
    fn native_only_call_and_missing_native_call_are_explicit_conflicts() {
        // 台账存在、原生缺 call
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"ledger-only"});
        f.add_exec(
            "call-ledger",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        f.write_native(&format!(
            "{}\n{}\n",
            json!({"type":"session","version":3,"id":f.sid}),
            json!({"type":"custom","customType":"workbench.turn","data":{"turn_id":f.turn.id},"id":"m1","parentId":null})
        ));
        let p = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p.can_confirm);
        assert!(p.conflicts.iter().any(|c| c.contains("toolCall")));

        // 原生存在、台账缺 call
        let f = Fixture::new(turns::INTERRUPTED);
        f.write_simple_native(
            "call-native-only",
            "workbench_create_todo",
            json!({"title":"native-only"}),
            None,
        );
        // 没有台账时 preview 会先报「没有台账」；补一个别的台账使流程进入双向核对
        f.add_exec(
            "call-other",
            "workbench_create_todo",
            &json!({"title":"other"}),
            executions::SUCCEEDED,
            Some(ok_result("ok", json!({}))),
            None,
        );
        let p = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p.can_confirm);
        assert!(p.calls.iter().any(|c| c.status == "native_only"));
    }

    #[test]
    fn host_recover_failure_keeps_ledger_unrecovered_and_retry_succeeds() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"retry"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-r",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-r", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        host.set_fail_recover(true);
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-r", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(
            executions::unrecovered_for_session(&f.conn, &f.sid).unwrap(),
            1
        );
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");

        host.set_fail_recover(false);
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-r", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert!(f.recovered_at(&e.id).is_some());
        assert_eq!(host.recover_count(), 2);
        assert_eq!(host.continue_count(), 1);
    }

    #[test]
    fn crash_after_recover_is_idempotently_retried() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"after-recover"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-ar",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-ar", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        let r = confirm_inner(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-ar", ACTION_RECOVER_SUCCESS),
            &host,
            Some(FailPoint::AfterRecover),
            f.root(),
        );
        assert!(r.is_err());
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.recover_count(), 1);
        assert_eq!(host.continue_count(), 0);

        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-ar", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert_eq!(host.recover_count(), 2, "崩溃后重发同稳定收据");
        assert_eq!(host.continue_count(), 1);
        assert!(f.recovered_at(&e.id).is_some());
    }

    #[test]
    fn crash_after_continue_is_idempotently_retried() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"after-continue"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-ac",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-ac", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        let r = confirm_inner(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-ac", ACTION_RECOVER_SUCCESS),
            &host,
            Some(FailPoint::AfterContinue),
            f.root(),
        );
        assert!(r.is_err());
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.continue_count(), 1);
        assert_eq!(
            turns::get(&f.conn, &f.turn.id).unwrap().status,
            turns::RUNNING
        );

        let pending = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-ac", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(pending.state, "in_progress");
        assert_eq!(host.continue_count(), 1, "active turn 不得重复 continue");

        host.set_turn_status("completed");
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-ac", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert_eq!(host.recover_count(), 1);
        assert_eq!(
            host.continue_count(),
            1,
            "由 get_turn_state 确认完成，不再 continue"
        );
        assert!(f.recovered_at(&e.id).is_some());
    }

    #[test]
    fn completed_turn_after_continue_retries_without_second_host_call() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"completed-window"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-cw",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-cw", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        let r = confirm_inner(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-cw", ACTION_RECOVER_SUCCESS),
            &host,
            Some(FailPoint::AfterContinue),
            f.root(),
        );
        assert!(r.is_err());
        f.conn
            .execute(
                "UPDATE pi_turns SET status='completed', finished_at=?2, updated_at=?2 WHERE id=?1",
                rusqlite::params![f.turn.id, db::now_ts()],
            )
            .unwrap();
        host.set_turn_status("completed");
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-cw", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        assert_eq!(host.continue_count(), 1, "已完成轮次不应再次 continue");
        assert!(f.recovered_at(&e.id).is_some());
    }

    #[test]
    fn second_round_only_receipts_new_call_and_old_fingerprint_is_stale() {
        let f = Fixture::new(turns::INTERRUPTED);
        let a1 = json!({"title":"第一轮"});
        let r1 = ok_result("第一轮", json!({}));
        let e1 = f.add_exec(
            "call-round-1",
            "workbench_create_todo",
            &a1,
            executions::SUCCEEDED,
            Some(r1.clone()),
            None,
        );
        f.write_simple_native(
            "call-round-1",
            "workbench_create_todo",
            a1.clone(),
            Some(r1.clone()),
        );
        let p1 = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        let out1 = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &p1.preview_fingerprint,
            &decisions("call-round-1", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out1.state, "resolved");
        let batch1: String = f
            .conn
            .query_row(
                "SELECT id FROM tool_recovery_batches WHERE turn_id=?1 AND state='resolved'",
                [&f.turn.id],
                |r| r.get(0),
            )
            .unwrap();

        // 模型续跑产生第二个 call；第一轮收据已 resolved，不能被第二轮的确认复用
        let a2 = json!({"title":"第二轮"});
        let r2 = ok_result("第二轮", json!({}));
        let e2 = f.add_exec(
            "call-round-2",
            "workbench_create_todo",
            &a2,
            executions::SUCCEEDED,
            Some(r2.clone()),
            None,
        );
        f.write_native_calls(&[
            ("call-round-1", "workbench_create_todo", a1, Some(r1)),
            (
                "call-round-2",
                "workbench_create_todo",
                a2.clone(),
                Some(r2),
            ),
        ]);
        f.conn
            .execute(
                "UPDATE pi_turns SET status='interrupted', updated_at=?2 WHERE id=?1",
                rusqlite::params![f.turn.id, db::now_ts()],
            )
            .unwrap();
        let p2 = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p2.already_resolved);
        assert_eq!(p2.pending_call_ids, vec!["call-round-2"]);
        assert!(p2
            .calls
            .iter()
            .any(|c| c.call_id == "call-round-1" && c.resolved));
        assert!(p2.can_confirm, "{:?}", p2.conflicts);

        // 旧指纹不能批准新 call
        let old = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &p1.preview_fingerprint,
            &decisions("call-round-2", ACTION_RECOVER_SUCCESS),
            f.root(),
        );
        assert!(old.is_err(), "旧 fingerprint 不能批准新 call");
        let batch_count: i64 = f
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tool_recovery_batches WHERE turn_id=?1",
                [&f.turn.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(batch_count, 1);

        let out2 = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &p2.preview_fingerprint,
            &decisions("call-round-2", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out2.state, "resolved");
        let reqs = host.recover.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[1].receipts.len(), 1);
        assert_eq!(reqs[1].receipts[0].call_id, "call-round-2");
        drop(reqs);
        assert!(f.recovered_at(&e1.id).is_some());
        assert!(f.recovered_at(&e2.id).is_some());
        let batch2: String = f
            .conn
            .query_row(
                "SELECT id FROM tool_recovery_batches WHERE turn_id=?1 AND id != ?2",
                rusqlite::params![f.turn.id, batch1],
                |r| r.get(0),
            )
            .unwrap();
        let old_receipts: i64 = f
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tool_recovery_receipts WHERE batch_id=?1",
                [&batch1],
                |r| r.get(0),
            )
            .unwrap();
        let new_receipts: i64 = f
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tool_recovery_receipts WHERE batch_id=?1",
                [&batch2],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((old_receipts, new_receipts), (1, 1));
    }

    #[test]
    fn new_awaiting_approval_call_blocks_second_round() {
        let f = Fixture::new(turns::INTERRUPTED);
        let a1 = json!({"title":"第一轮"});
        let r1 = ok_result("第一轮", json!({}));
        f.add_exec(
            "call-approved",
            "workbench_create_todo",
            &a1,
            executions::SUCCEEDED,
            Some(r1.clone()),
            None,
        );
        f.write_simple_native(
            "call-approved",
            "workbench_create_todo",
            a1.clone(),
            Some(r1.clone()),
        );
        let p1 = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &p1.preview_fingerprint,
            &decisions("call-approved", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();

        // 新 call 是删除待办，等 GUI 审批；没有审批前绝不能登记/续跑
        let a2 = json!({"id":"todo-x"});
        let args_json = serde_json::to_string(&a2).unwrap();
        executions::begin(
            &f.conn,
            executions::NewExecution {
                session_id: &f.sid,
                turn_id: &f.turn.id,
                call_id: "call-delete",
                tool_name: "workbench_delete_todo",
                args_json: args_json.clone(),
                args_sha256: turns::sha256_hex(&args_json),
                status: executions::AWAITING_APPROVAL,
                approval_id: None,
            },
        )
        .unwrap();
        f.write_native_calls(&[
            ("call-approved", "workbench_create_todo", a1, Some(r1)),
            ("call-delete", "workbench_delete_todo", a2, None),
        ]);
        f.conn
            .execute(
                "UPDATE pi_turns SET status='interrupted', updated_at=?2 WHERE id=?1",
                rusqlite::params![f.turn.id, db::now_ts()],
            )
            .unwrap();
        let p2 = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(!p2.can_confirm);
        assert!(p2.pending_call_ids.contains(&"call-delete".into()));
        assert!(p2
            .calls
            .iter()
            .any(|c| c.call_id == "call-delete" && c.status == executions::AWAITING_APPROVAL));
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &p2.preview_fingerprint,
            &decisions("call-delete", ACTION_RECOVER_SUCCESS),
            f.root(),
        );
        assert!(enq.is_err(), "未审批的删除 call 不能恢复");
        let receipts: i64 = f
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tool_recovery_receipts WHERE call_id='call-delete'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(receipts, 0);
    }

    #[test]
    fn invalid_recover_ack_is_rejected_without_recovered_marker() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"bad-recover-ack"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-bad-recover",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-bad-recover",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        host.set_bad_recover_ack(true);
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-bad-recover", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err(), "缺 complete/remaining 的 ack 不能成功");
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.continue_count(), 0);
    }

    #[test]
    fn invalid_continue_ack_is_rejected_and_keeps_delivered_receipt() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"bad-continue-ack"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-bad-continue",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-bad-continue",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        host.set_bad_continue_ack(true);
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-bad-continue", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err(), "空 turn_id/accepted=false 不能当成功");
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "delivered");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(
            turns::get(&f.conn, &f.turn.id).unwrap().status,
            turns::INTERRUPTED,
            "续轮被拒绝后应恢复旧状态"
        );
    }

    #[test]
    fn continue_transport_failure_keeps_delivered_receipt_and_restores_turn() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"continue-transport"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-continue-transport",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-continue-transport",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        host.set_fail_continue(true);
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-continue-transport", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "delivered");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(
            turns::get(&f.conn, &f.turn.id).unwrap().status,
            turns::INTERRUPTED
        );
    }

    #[test]
    fn resolved_batch_duplicate_is_read_only_after_archive() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"resolved-archive"});
        let result = ok_result("ok", json!({}));
        f.add_exec(
            "call-resolved-archive",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-resolved-archive",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-resolved-archive", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        f.conn
            .execute(
                "UPDATE sessions SET status='archived', archived_at=?2, updated_at=?2 WHERE id=?1",
                rusqlite::params![f.sid, db::now_ts()],
            )
            .unwrap();
        let again = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-resolved-archive", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(again.state, "already_resolved");
        assert_eq!(host.recover_count(), 1);
        assert_eq!(host.continue_count(), 1);
    }

    #[test]
    fn pending_batch_retry_rejects_disabled_agent_and_keeps_confirmed_receipt() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"agent-off"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-agent-off",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-agent-off",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-agent-off", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        assert_eq!(enq.status, "queued");
        f.conn
            .execute(
                "UPDATE agent_roster SET enabled=0, updated_at=?2 WHERE id=?1",
                rusqlite::params![f.agent_id, db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = drive_recovery(
            &f.conn,
            enq.batch_id.as_deref().unwrap(),
            "test-worker",
            &host,
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn cancellation_after_delivered_receipt_blocks_retry_before_continue() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"cancel-after-delivered"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-cancel-delivered",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-cancel-delivered",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let host = FakeHost::new();
        host.set_fail_continue(true);
        assert!(confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-cancel-delivered", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        )
        .is_err());
        assert_eq!(host.continue_count(), 1);
        f.conn
            .execute(
                "UPDATE pi_turns SET status='aborted', error='用户取消', updated_at=?2 WHERE id=?1",
                rusqlite::params![f.turn.id, db::now_ts()],
            )
            .unwrap();
        let r = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-cancel-delivered", ACTION_RECOVER_SUCCESS),
            &host,
            f.root(),
        );
        assert!(r.is_err());
        assert_eq!(host.continue_count(), 1, "取消后不得再次 continue");
        assert!(f.recovered_at(&e.id).is_none());
    }

    #[test]
    fn pending_batch_retry_rejects_newer_turn() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"new-turn"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-new-turn",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-new-turn", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-new-turn", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        turns::enqueue(&f.conn, &f.sid, "更新的用户轮次", "chat", None).unwrap();
        let host = FakeHost::new();
        let r = drive_recovery(
            &f.conn,
            enq.batch_id.as_deref().unwrap(),
            "test-worker",
            &host,
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn pending_batch_retry_rejects_archived_session() {
        let f = Fixture::new(turns::INTERRUPTED);
        let args = json!({"title":"archive-retry"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-archive-retry",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-archive-retry",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-archive-retry", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        f.conn
            .execute(
                "UPDATE sessions SET status='archived', archived_at=?2, updated_at=?2 WHERE id=?1",
                rusqlite::params![f.sid, db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = drive_recovery(
            &f.conn,
            enq.batch_id.as_deref().unwrap(),
            "test-worker",
            &host,
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn pending_batch_retry_rejects_mcp_failed_task() {
        let f = Fixture::new(turns::INTERRUPTED);
        let task = f.attach_task("interrupted", "[]");
        let args = json!({"title":"mcp-cancel"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-mcp-cancel",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native(
            "call-mcp-cancel",
            "workbench_create_todo",
            args,
            Some(result),
        );
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-mcp-cancel", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        // GUI/MCP 取消 running 任务 → failed（不是 cancelled）；恢复重试必须拒绝
        f.conn
            .execute(
                "UPDATE agent_tasks SET status='failed', error='cancelled by MCP', updated_at=?2 WHERE id=?1",
                rusqlite::params![task, db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = drive_recovery(
            &f.conn,
            enq.batch_id.as_deref().unwrap(),
            "test-worker",
            &host,
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert!(f.recovered_at(&e.id).is_none());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn pending_batch_retry_rejects_revoked_task_grant_without_regrant() {
        let f = Fixture::new(turns::INTERRUPTED);
        let task = f.attach_task("interrupted", r#"["todos"]"#);
        f.conn
            .execute(
                "INSERT INTO session_grants
                   (id, session_id, scope, active, source, task_id, granted_at, updated_at)
                 VALUES ('g-recovery', ?1, 'todos', 1, 'task_approval', ?2, ?3, ?3)",
                rusqlite::params![f.sid, task, db::now_ts()],
            )
            .unwrap();
        let args = json!({"title":"revoked"});
        let result = ok_result("ok", json!({}));
        let e = f.add_exec(
            "call-revoked",
            "workbench_create_todo",
            &args,
            executions::SUCCEEDED,
            Some(result.clone()),
            None,
        );
        f.write_simple_native("call-revoked", "workbench_create_todo", args, Some(result));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        let enq = enqueue_recovery_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &decisions("call-revoked", ACTION_RECOVER_SUCCESS),
            f.root(),
        )
        .unwrap();
        f.conn
            .execute(
                "UPDATE session_grants SET active=0, revoked_at=?1, updated_at=?1 WHERE id='g-recovery'",
                rusqlite::params![db::now_ts()],
            )
            .unwrap();
        let host = FakeHost::new();
        let r = drive_recovery(
            &f.conn,
            enq.batch_id.as_deref().unwrap(),
            "test-worker",
            &host,
        );
        assert!(r.is_err());
        let state: String = f
            .conn
            .query_row(
                "SELECT state FROM tool_recovery_receipts WHERE execution_id=?1",
                [&e.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "confirmed");
        assert!(f.recovered_at(&e.id).is_none());
        assert!(crate::pi::grants::active_scopes(&f.conn, &f.sid)
            .unwrap()
            .is_empty());
        assert_eq!(host.recover_count(), 0);
    }

    #[test]
    fn multi_call_turn_receipts_all_calls_and_never_fabricates_success() {
        let f = Fixture::new(turns::INTERRUPTED);
        let a1 = json!({"title":"成功"});
        let r1 = ok_result("成功", json!({}));
        let e1 = f.add_exec(
            "call-one",
            "workbench_create_todo",
            &a1,
            executions::SUCCEEDED,
            Some(r1.clone()),
            None,
        );
        let a2 = json!({"title":"不明"});
        let e2 = f.add_exec(
            "call-two",
            "workbench_create_todo",
            &a2,
            executions::UNCERTAIN,
            None,
            Some("unknown"),
        );
        let body = [
            json!({"type":"session","version":3,"id":f.sid}),
            json!({"type":"custom","customType":"workbench.turn","data":{"turn_id":f.turn.id},"id":"m1","parentId":null}),
            json!({"type":"message","id":"a1","parentId":"m1","message":{
                "role":"assistant",
                "content":[
                    {"type":"toolCall","id":"call-one","name":"workbench_create_todo","arguments":a1},
                    {"type":"toolCall","id":"call-two","name":"workbench_create_todo","arguments":a2}
                ]
            }}),
            json!({"type":"message","id":"r1","parentId":"a1","message":{
                "role":"toolResult","toolCallId":"call-one","toolName":"workbench_create_todo",
                "content":[{"type":"text","text":"成功"}],"details":{},"isError":false
            }}),
        ]
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        f.write_native(&(body + "\n"));
        let preview = preview_turn_at(&f.conn, &f.sid, &f.turn.id, f.root()).unwrap();
        assert!(preview.can_confirm, "{:?}", preview.conflicts);
        assert_eq!(preview.calls.len(), 2);
        let host = FakeHost::new();
        let out = confirm_at(
            &f.conn,
            &f.sid,
            &f.turn.id,
            &preview.preview_fingerprint,
            &[
                RecoveryDecision {
                    call_id: "call-one".into(),
                    action: ACTION_RECOVER_SUCCESS.into(),
                },
                RecoveryDecision {
                    call_id: "call-two".into(),
                    action: ACTION_MANUAL_NOT_EXECUTED.into(),
                },
            ],
            &host,
            f.root(),
        )
        .unwrap();
        assert_eq!(out.state, "resolved");
        let req = host.recover.lock().unwrap();
        assert_eq!(req[0].receipts.len(), 2);
        assert!(req[0]
            .receipts
            .iter()
            .any(|r| r.call_id == "call-two" && r.is_error));
        drop(req);
        assert!(f.recovered_at(&e1.id).is_some());
        assert!(f.recovered_at(&e2.id).is_some());
        assert_eq!(
            executions::get(&f.conn, &e2.id).unwrap().status,
            executions::FAILED,
            "未执行 call 必须是失败收尾，不得写成功"
        );
    }
}
