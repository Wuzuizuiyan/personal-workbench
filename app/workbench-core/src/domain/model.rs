//! 桌面、服务端与报告共用的数据结构和序列化字段。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// 历史指派记录（agent_roster.id）。当前版本的看板仅更新状态。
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
    pub allow_after_due: Option<bool>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DecisionHold {
    pub reason: String,
    pub owner: String,
    pub trigger: String,
}

/// Read projection only. The linked task remains the authority for its status.
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DecisionFollowup {
    pub kind: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo_status: Option<String>,
    /// 独立任务上一次记录仍为原落定，且关联仍有效。该标记本身不授予开工权限。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_unchanged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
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
    #[serde(default)]
    pub followup_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followup: Option<DecisionFollowup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<DecisionHold>,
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
    /// 周、月、季、年报的前一期完成数与完成率。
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
/// 窗口默认 12 月（本月首日 −2 月 → +9 月的月末）。
#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoMacro {
    pub from: String,
    pub to: String,
    pub lanes: Vec<PanoMacroLane>,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PanoMacroLane {
    /// 方向 = 板块（板块 `sort_order` 序；含 0 里程碑的泳道——「空转方向」可见）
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
