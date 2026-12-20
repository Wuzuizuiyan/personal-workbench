//! Shared DTOs plus desktop-only legacy, plugin and history records.
pub use workbench_core::domain::model::*;
use serde::{Deserialize, Serialize};

// —— Agent harness（V3）：roster 行 + 任务信封 DTO ——

/// agent 名册行（agent_roster）：一家 agent 的身份、kind 与适配器配置。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub kind: String, // cli|http|mcp
    pub card_json: Option<String>,
    pub config_json: String,
    pub enabled: bool,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// 部分更新：与 TodoPatch 同哨兵约定——Option<Option<T>> 的 Some(None) 表示显式清除。
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentPatch {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub card_json: Option<Option<String>>,
    pub config_json: Option<String>,
    pub enabled: Option<bool>,
    pub sort_order: Option<i64>,
}

/// 任务信封（agent_tasks）：prompt 进，status/attempt/run_log/result_text 出。
/// result_text 是全库唯一存 agent 产出内容的地方（链接优先原则的正文落点）。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentTask {
    pub id: String,
    pub todo_id: Option<String>,
    pub agent_id: String,
    pub prompt: String,
    pub status: String, // queued|running|done|failed|timeout
    pub attempt: i64,
    pub run_log: String,
    pub result_text: Option<String>,
    pub error: Option<String>,
    pub idem_key: Option<String>,
    /// 会话内派生任务指针（sessions.id，V5 S7 起生产写入）：析出待办派发时回填；
    /// 非空 = 沿用会话 worktree（S6 消费侧），会话外任务恒 None。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 任务实际执行会话（V8）：与来源 `session_id` 分离；授权与轮次以它为准。
    #[serde(default)]
    pub execution_session_id: Option<String>,
    /// 派发审批请求 id（V8；非空 = 该任务经审批创建）。
    #[serde(default)]
    pub approval_id: Option<String>,
    /// 批准时授予任务执行会话的普通写入范围（JSON 数组文本，V8）。
    #[serde(default)]
    pub scopes_json: String,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

// —— 会话通道（V5）：会话行 + 消息行 DTO（session-model.md §2/§3/§6） ——

/// 会话（sessions）：一家 agent 多个会话；中途不换 agent（换 = 归档 + 新开会话）。
/// 无「运行中」态——「等回复」体现在末条 assistant 消息的 pending（§11.2）。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Session {
    pub id: String,
    pub agent_id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub todo_id: Option<String>,
    pub status: String, // active|archived
    pub worktree_dir: Option<String>,
    pub branch: Option<String>,
    pub native_session_ref: Option<String>,
    pub summary: Option<String>,
    pub last_msg_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// 消息（messages）：assistant 消息行即轮次（不另建轮次表）——
/// status 四态 pending|running|done|failed 挂 assistant 行，user/system 恒 NULL。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Message {
    pub id: String,
    pub session_id: String,
    pub role: String, // user|assistant|system
    pub content: String,
    pub status: Option<String>, // 仅 assistant：pending|running|done|failed
    pub attempt: i64,
    pub error: Option<String>,
    pub token_count: Option<i64>,
    pub queued_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// 插件信息（P2 加载器）：本地插件目录扫描结果；`error` 非空 = 清单缺失/非法，不可加载。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginInfo {
    pub id: String,          // 插件目录名（plugins/{id}/）
    pub name: String,
    pub version: String,
    pub title: String,       // 侧栏 tooltip / 顶栏标题
    pub entry: String,       // 入口 HTML（相对插件目录）
    pub description: String,
    pub dir: String,         // 插件目录绝对路径（排错用）
    #[serde(default)]
    pub has_extension: bool, // 声明了可选扩展，不代表已通过本机批准
    pub error: Option<String>,
}

// —— Pi 受管宿主（V8）：GUI 专用 DTO（snake_case 线格式） ——

/// `pi_runtime_status`：只报可用性/配置状态，绝不回传密钥或 auth.json 内容。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiRuntimeStatus {
    pub available: bool,
    pub configured: bool,
    pub credential_configured: bool,
    /// 正在启动/握手（不是失败）；前端可显示初始化中并稍后重试。
    #[serde(default)]
    pub initializing: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// 会话列表项：完整 Session（flatten）+ 运行时派生字段。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiSessionSummary {
    #[serde(flatten)]
    pub session: Session,
    /// pi | cli | http | mcp（旧会话只读展示，不可写）
    pub runtime_kind: String,
    pub agent_name: String,
    /// 仅 Pi active 会话可写；旧 agent / archived 恒 false。
    pub writable: bool,
    /// 最近轮次状态（无轮次 = None）
    #[serde(default)]
    pub turn_status: Option<String>,
    /// 关联任务（来源会话或执行会话；无 = None）
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiMessage {
    /// 稳定来源 id：原生 entry id 或 `queue:<turn_id>`
    pub id: String,
    /// user | assistant | tool | system
    pub role: String,
    pub content: String,
    pub created_at: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    /// queued | running | awaiting_approval | completed | aborted | error | interrupted | done
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiTurnInfo {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiGrant {
    pub scopes: Vec<String>,
    pub active: bool,
}

/// 审批卡：完整不可变操作快照的线格式。`arguments` 为快照内参数原文。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiApproval {
    pub id: String,
    /// tool | task
    pub kind: String,
    pub session_id: String,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    /// kind=task 时来自不可变 PiTaskSnapshot；tool 恒 None。
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub todo_id: Option<String>,
    pub agent_id: String,
    pub agent_name: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub arguments: Option<serde_json::Value>,
    pub scopes: Vec<String>,
    pub status: String,
    pub created_at: String,
}

/// `pi_get_history`：原生正文 + 未提交队列轮次 + 轮次状态 + 授权 + 待审批。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiHistory {
    pub session: PiSessionSummary,
    pub messages: Vec<PiMessage>,
    pub turns: Vec<PiTurnInfo>,
    pub grant: PiGrant,
    pub pending_approvals: Vec<PiApproval>,
    /// 不能裸继续的执行：running/awaiting/uncertain，或中断轮次上已 succeeded。
    #[serde(default)]
    pub unrecovered_executions: Vec<PiExecutionRecovery>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiExecutionRecovery {
    pub id: String,
    pub turn_id: String,
    pub tool_name: String,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiSendResult {
    pub turn_id: String,
    pub status: String,
}

/// 任务派发审批快照（`approval_requests.snapshot_json` 的 task 形态）。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PiTaskSnapshot {
    pub action: String, // dispatch_task
    pub agent_id: String,
    pub agent_name: String,
    pub prompt: String,
    #[serde(default)]
    pub todo_id: Option<String>,
    #[serde(default)]
    pub source_session_id: Option<String>,
    /// 任务执行会话项目（用于项目 Skill 送达；独立派发时可为 None）
    #[serde(default)]
    pub project_id: Option<String>,
    pub scopes: Vec<String>,
}
