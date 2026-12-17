//! 全部 DTO：前端 / MCP / Markdown 导出共享线格式。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Board {
    pub id: String,
    pub name: String,
    pub color: String,
    pub sort_order: i64,
    pub manual_progress: Option<i64>,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// 板块 + 实时进度（manual 优先）
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardWithProgress {
    #[serde(flatten)]
    pub board: Board,
    pub pct: i64,
    pub manual: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Todo {
    pub id: String,
    pub board_id: Option<String>,
    pub milestone_id: Option<String>,
    pub project_id: Option<String>,
    pub title: String,
    pub note: String,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub done: bool,
    pub done_at: Option<String>,
    pub status: String, // todo|doing|done —— 与 done/done_at 由 set_status/set_done 双写收敛
    /// 指派的协作 agent（agent_roster.id）；看板拖入「进行中」自动派发的依据。
    /// serde(default) 兼容 V3 之前的外部位面；不受 done/status 双写点纪律约束。
    #[serde(default)]
    pub assigned_agent_id: Option<String>,
    /// 会话→任务析出指针（sessions.id，V5 S7 起生产写入）：GUI 手动提升与
    /// agent 经 MCP create_todo 自建两通道回填；普通待办恒 None（旧行为不变）。
    #[serde(default)]
    pub session_id: Option<String>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct TodoPatch {
    pub title: Option<String>,
    pub note: Option<String>,
    pub board_id: Option<Option<String>>,
    pub milestone_id: Option<Option<String>>,
    pub project_id: Option<Option<String>>,
    pub start_date: Option<Option<String>>,
    pub due_date: Option<Option<String>>,
    pub sort_order: Option<i64>,
}

/// 待办分页返回（GUI 新契约 `list_todos_page`）：口径同 `list_todos_range`——
/// 仅关键词检索面上限 200 + `truncated`，未带关键词时不设上限、旗标恒 false。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TodoPage {
    pub items: Vec<Todo>,
    pub truncated: bool,
}

/// 待决定分页返回（GUI 新契约 `list_decisions_page`）：口径同 `decisions::list`。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DecisionPage {
    pub items: Vec<Decision>,
    pub truncated: bool,
}

/// 板块未完成计数（GUI 新契约 `list_board_open_counts`）：status ∈ todo/doing，
/// 含排期与 backlog，排除 done/deleted；无未完成项的板块回 0。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardOpenCount {
    pub board_id: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QuickNote {
    pub id: String,
    pub date: String,
    pub board_id: Option<String>,
    pub project_id: Option<String>,
    pub content: String,
    pub created_at: String,
    pub updated_at: String,
}

fn default_source_kind() -> String {
    "unknown".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Decision {
    pub id: String,
    pub board_id: Option<String>,
    /// 所属项目（可空）；serde(default) 兼容旧客户端反序列化
    #[serde(default)]
    pub project_id: Option<String>,
    pub title: String,
    pub context: String,
    pub status: String, // pending|decided|dropped
    pub resolution: Option<String>,
    pub source_note_id: Option<String>,
    /// 来源类别（V7）：manual|note|review|gui|session|other|unknown。
    /// 旧客户端 / 旧数据反序列化缺字段时按 unknown（与 DB 默认一致，不猜测来源）。
    #[serde(default = "default_source_kind")]
    pub source_kind: String,
    /// 来源说明 / 指针字符串（V7，可空）：只记录，**不读取所指链接/文件内容**。
    #[serde(default)]
    pub source_ref: Option<String>,
    pub created_date: String,
    pub decided_date: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub color: String,
    pub description: String,
    pub sort_order: i64,
    pub archived: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LinkFolder {
    pub id: String,
    pub project_id: String,
    /// 父文件夹（link_folders.id）；None = 项目顶层。V4（C6）起真嵌套，≤3 层，serde(default) 兼容旧客户端
    #[serde(default)]
    pub parent_id: Option<String>,
    pub name: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Link {
    pub id: String,
    pub folder_id: String,
    pub title: String,
    pub url: String,
    pub note: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Milestone {
    pub id: String,
    pub board_id: String,
    pub title: String,
    pub done: bool,
    pub done_date: Option<String>,
    pub target_date: Option<String>,
    /// 阶段 / 期次（V6 增量列）：自由文本（如 `P2` / `2026 H2`）；None = 未分期。
    /// 仅作展示分组维度（宏观里程碑视图按阶段分段），不进任何统计口径；
    /// serde(default) 兼容 V6 之前的外部位面（缺字段 = 未分期）。
    #[serde(default)]
    pub phase: Option<String>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReportSection {
    pub id: String,
    pub period_type: String,
    pub period_key: String,
    pub content: String,
    pub source: String, // ai|human
    pub created_at: String,
    pub updated_at: String,
}

/// 报告 A 层（程序实时聚合，不落库）
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ReportA {
    pub period_type: String,
    pub period_key: String,
    pub range_from: String,
    pub range_to: String,
    pub todos_done: i64,
    pub todos_total: i64,
    pub completion_rate: Option<i64>, // 分母为 0 时 None
    pub notes_count: i64,
    pub milestones_done: i64,
    pub decisions_resolved: i64,
    /// 完成项按板块分布：(board_id, count)，board_id 为空串表示未分板块
    pub board_distribution: Vec<(String, i64)>,
    /// 完成项按项目分布：与 board_distribution 完全同口径；serde(default) 兼容 V2 之前的旧客户端
    #[serde(default)]
    pub project_distribution: Vec<(String, i64)>,
    /// 环比（仅周/月报）：(前一期完成数, 前一期完成率)
    pub compare_prev: Option<(i64, Option<i64>)>,
}

/// 完整报告 = A 层 + B 层 sections
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Report {
    pub layer_a: ReportA,
    pub layer_b: Vec<ReportSection>,
}

/// 某日全部信息（MCP get_day / 前端日视图）
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DayBundle {
    pub date: String,
    pub todos: Vec<Todo>,
    pub notes: Vec<QuickNote>,
    pub report: Report,
}

/// 全景事件流：单日事件组
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DayEvents {
    pub date: String,
    pub events: Vec<StreamEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StreamEvent {
    /// done_todo | note | milestone | decision | ai_report | ddl
    pub kind: String,
    pub board_id: Option<String>,
    pub text: String,
    pub meta: String,
    /// ai_report 事件的 B 层摘录
    pub block: Option<String>,
}

/// 全景摘要（顶部板块条 + 悬而未决 + 今日一行）
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoSummary {
    pub boards: Vec<BoardWithProgress>,
    pub pending_decisions: Vec<Decision>,
    pub today_done: i64,
    pub today_total: i64,
    pub today_ddl: Option<Todo>,
    pub today_notes: i64,
}

/// 全景时间条（gantt，双模式切换态）：42 天窗口（D(-7) → D(+34)）内的待办跨度行 + 里程碑，
/// 按板块分组；行选取与跨度语义见 `event_stream::pano_gantt`。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoGantt {
    pub from: String,
    pub to: String,
    pub groups: Vec<PanoGanttGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoGanttGroup {
    /// None = 未分板块（殿后）
    pub board_id: Option<String>,
    pub milestones: Vec<PanoGanttMilestone>,
    pub rows: Vec<PanoGanttRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoGanttRow {
    pub id: String,
    pub title: String,
    /// 跨度起点：单侧缺失以另一侧补（单日退化）；两侧皆无的已完成项回退完成日
    pub start: String,
    /// 跨度终点（口径同 start；start > due 时已交换）
    pub due: String,
    /// 原 due_date 是否非空（硬性截止旗标依据——退化出的 due 不算 DDL）
    pub ddl: bool,
    pub done: bool,
    /// 已完成项的完成日期（done_at 前 10 字符）；未完成 = None
    pub done_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoGanttMilestone {
    pub id: String,
    pub title: String,
    pub target: String,
    pub done: bool,
}

/// 全景宏观里程碑（第三种模式 `macro`，D2 S1）：方向（板块）泳道 × 时间轴，节点 = 里程碑。
/// 窗口默认 12 月（本月首日 −2 月 → +9 月的月末）；取数与口径见
/// [`milestone-macro-view.md`](../../../docs/design/milestone-macro-view.md) §4.1–4.3。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoMacro {
    pub from: String,
    pub to: String,
    pub lanes: Vec<PanoMacroLane>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoMacroLane {
    /// 方向 = 板块（板块 `sort_order` 序；含 0 里程碑的泳道——「空转方向」可见，Q4 拍板 (a)）
    pub board_id: String,
    pub milestones: Vec<PanoMacroMilestone>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoMacroMilestone {
    pub id: String,
    pub title: String,
    /// 目标日 `YYYY-MM-DD`；None = 未定档（前端落行尾粘性槽，不进时间轴）
    pub target: Option<String>,
    pub done: bool,
    pub done_date: Option<String>,
    /// `done` | `overdue` | `planned` | `undated`——后端单点判定（口径见 event_stream::pano_macro），前端不重算
    pub state: String,
    /// 阶段 / 期次（V6，可空 = 未分期）；与 `state` 正交（不参与状态判定）
    pub phase: Option<String>,
}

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
