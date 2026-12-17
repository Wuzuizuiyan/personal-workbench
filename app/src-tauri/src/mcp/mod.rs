//! MCP Server（--mcp stdio 模式）：AI agent 是工作台的「第二类用户」。
//! 所有工具/资源都是 `domain` 层同一函数的转发——MCP 与 GUI 行为天然一致。
//! 每个 handler 新建短连接（WAL 下与 GUI 进程并发安全）。

use crate::db;
use crate::domain::*;
use crate::export::markdown;
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::{Json, Parameters}};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler, ServiceExt};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// 会话来源标注的进程间载体（V5 S7）：hub 派发/轮次时给 agent 子进程注入本变量，
/// agent 拉起的 `--mcp` 进程继承之——启动时读一次作为「本进程会话上下文」，
/// `create_todo` 据此回填 `todos.session_id`（不新增工具、不改工具参数面）。
/// hub 只保证身份标注（值来自库内会话行）；伪造该变量只能改待办的来源指针，
/// 不扩权（派发/指派/写 roster/删仍不可达，session-model.md §8）。
pub const SESSION_ENV_VAR: &str = "WORKBENCH_SESSION_ID";

#[derive(Debug, Clone)]
pub struct WorkbenchMcp {
    db_path: PathBuf,
    /// 本进程会话上下文（env `WORKBENCH_SESSION_ID` → 已校验的 sessions.id；无则 None）
    session_id: Option<String>,
    tool_router: ToolRouter<Self>,
}

/// 错误码分流（C9）：领域校验类错误（`ValidationError` 标记，AI 可修正参数重试）→
/// `invalid_params`（-32602）；其余真内部错（DB/IO/时间换算等）→ `internal_error`（-32603）。
/// 消息文本两侧完全一致（Display 原样透传）。
fn err(e: anyhow::Error) -> McpError {
    match e.downcast_ref::<ValidationError>() {
        Some(v) => McpError::invalid_params(v.message().to_string(), None),
        None => McpError::internal_error(e.to_string(), None),
    }
}

fn conn(path: &PathBuf) -> Result<db::GuardedConnection, McpError> {
    db::connect(path).map_err(err)
}

/// 写工具后联动 Markdown 导出（与 GUI commands 同一约定；失败只记日志不阻断）
fn export_after(path: &PathBuf, dates: &[String]) {
    let Ok(c) = db::connect(path) else { return };
    // 去重与逐日链路在 export::markdown::export_after_dates（与 GUI 侧共用一份）
    for (d, e) in markdown::export_after_dates(&c, dates) {
        eprintln!("[mcp export] 联动导出失败 ({d}): {e:#}");
    }
}

/// 待办写工具的导出入口（R7）：只把可解析日期交给导出链；异常原值记 stderr、不短路 today。
fn export_todo_change(path: &PathBuf, before: Option<&model::Todo>, after: Option<&model::Todo>) {
    let plan = todos::export_dates(before, after);
    for raw in &plan.skipped {
        eprintln!("[mcp export] 跳过无法解析的日期（原值保留）：{raw}");
    }
    export_after(path, &plan.dates);
}

// ==================== 参数结构 ====================

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DateParam {
    /// 日期，格式 YYYY-MM-DD
    pub date: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListTodosParams {
    /// 起始日期（含），YYYY-MM-DD；与 to 同时省略时返回全部排期待办
    pub from: Option<String>,
    /// 结束日期（含）
    pub to: Option<String>,
    /// 板块 id 过滤
    pub board_id: Option<String>,
    /// 项目 id 过滤（可空 = 全部）
    pub project_id: Option<String>,
    /// 会话 id 过滤（G5：查「本会话析出了哪些待办」，与板块/项目/区间同型组合）
    pub session_id: Option<String>,
    /// 是否附带 backlog（未排期待办）
    pub include_backlog: Option<bool>,
    /// 关键词（E1 跨实体检索）：`title` / `note` 子串匹配（LIKE 子串，同 `search_notes` 口径），
    /// 与其余过滤是 AND 关系；空串 / 纯空白 = 未检索。带关键词时结果上限 200 条 + `truncated` 旗标
    pub keyword: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateTodoParams {
    /// 待办标题（必填）
    pub title: String,
    /// 所属板块 id（可空）
    pub board_id: Option<String>,
    /// 关联里程碑 id（可空）
    pub milestone_id: Option<String>,
    /// 所属项目 id（可空）
    pub project_id: Option<String>,
    /// 备注
    pub note: Option<String>,
    /// 排期日期 YYYY-MM-DD；省略 = 进 backlog（未排期）
    pub start_date: Option<String>,
    /// DDL 日期 YYYY-MM-DD（可空）
    pub due_date: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdateTodoParams {
    /// 待办 id
    pub id: String,
    /// 可传 get_todo 返回的完整快照。内容已变更时本次更新会被拒绝。
    pub expected: Option<model::Todo>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub board_id: Option<String>,
    /// 关联里程碑 id；传空字符串表示清除
    pub milestone_id: Option<String>,
    /// 所属项目 id；传空字符串表示清除
    pub project_id: Option<String>,
    /// 排期日期；传空字符串表示清除排期（退回 backlog）
    pub start_date: Option<String>,
    /// DDL 日期；传空字符串表示清除
    pub due_date: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct WorkFocusParams {
    /// 窗口第一天 YYYY-MM-DD，默认本机今天
    pub date: Option<String>,
    /// 含首日的天数，默认 14，支持 1 到 62
    pub days: Option<i64>,
    /// deadlines 是否额外包含首日之前的未完成截止任务，默认 true
    pub include_overdue: Option<bool>,
    /// 限定项目，默认所有非归档项目及未分项目
    pub project_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct IdParam {
    /// 记录 id
    pub id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CompleteTodoParams {
    /// 待办 id
    pub id: String,
    /// true=完成（默认），false=取消完成
    pub done: Option<bool>,
    /// 完成时间（可选，回填「昨天做完了忘了勾」）：YYYY-MM-DD HH:MM:SS 或 YYYY-MM-DD（补 12:00:00）；
    /// 仅允许过去/当前时刻，省略 = 当前时间
    pub done_at: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddNoteParams {
    /// 日期 YYYY-MM-DD
    pub date: String,
    /// 随手记内容
    pub content: String,
    /// 所属板块 id（可空）
    pub board_id: Option<String>,
    /// 所属项目 id（可空）
    pub project_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdateNoteParams {
    /// 随手记 id
    pub id: String,
    /// 新内容（必填；只改内容，日期/板块/项目归属不变）
    pub content: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ReportParam {
    /// 周期类型：day | week | month | quarter | year
    pub period_type: String,
    /// 周期 key：day=YYYY-MM-DD，week=YYYY-Www（ISO 周），month=YYYY-MM，quarter=YYYY-Qn，year=YYYY
    pub period_key: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct WriteReportParams {
    /// 周期类型：day | week | month | quarter | year
    pub period_type: String,
    /// 周期 key（同 read_report：day=YYYY-MM-DD / week=YYYY-Www / month=YYYY-MM / quarter=YYYY-Qn / year=YYYY）
    pub period_key: String,
    /// B 层内容（只追加，程序绝不覆盖已有内容）
    pub content: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct BoardIdParam {
    /// 板块 id（可空 = 全部）
    pub board_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateBoardParams {
    /// 板块名称（必填，去除前后空白）
    pub name: String,
    /// 板块颜色 #rrggbb
    pub color: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListBoardsParams {
    /// 是否包含已归档板块（默认 false，旧行为不变）
    pub include_archived: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListBacklogParams {
    /// 板块 id（可空 = 全部）
    pub board_id: Option<String>,
    /// 项目 id（可空 = 全部）
    pub project_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ScheduleParams {
    /// 待办 id
    pub id: String,
    /// 排期日期 YYYY-MM-DD
    pub date: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateMilestoneParams {
    /// 所属板块 id（必填）
    pub board_id: String,
    /// 里程碑标题
    pub title: String,
    /// 目标日期 YYYY-MM-DD（可空）
    pub target_date: Option<String>,
    /// 阶段 / 期次（V6 可空，自由文本如 P2 / 2026 H2）；省略 / 空串 = 未分期
    pub phase: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdateMilestoneParams {
    /// 里程碑 id
    pub id: String,
    /// 新标题（可空 = 不改）
    pub title: Option<String>,
    /// 目标日期 YYYY-MM-DD；省略或 null = 不改，传空串 = 清除（空串哨兵，同 §3 约定 2）
    pub target_date: Option<Option<String>>,
    /// 阶段 / 期次（V6）；省略或 null = 不改，传空串 = 清除（同 target_date 哨兵）
    pub phase: Option<Option<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct EventStreamParams {
    /// 最近几天（默认 7，最大 90）
    pub days: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpcomingParams {
    /// 向前看几天（默认 7，最大 90）：start 或 due 落在（今天, 今天+days] 的未完成待办
    pub days: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListDecisionsParams {
    /// 状态过滤：pending | decided | dropped；省略 = 全部（悬置在前）
    pub status: Option<String>,
    /// 项目 id 过滤（可空 = 全部）
    pub project_id: Option<String>,
    /// 关键词（E1 跨实体检索）：`title` / `context` / `resolution` 子串匹配（LIKE 子串，
    /// 同 `search_notes` 口径），与 status / project_id 是 AND 关系；空串 = 未检索。
    /// 带关键词时结果上限 200 条 + `truncated` 旗标
    pub keyword: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateDecisionParams {
    /// 待决定标题
    pub title: String,
    /// 背景说明（可空）
    pub context: Option<String>,
    /// 所属板块 id（可空）
    pub board_id: Option<String>,
    /// 所属项目 id（可空）
    pub project_id: Option<String>,
    /// 来源随手记 id（G8：随手记→待决定转化；board_id/project_id 省略时继承随手记的归属；
    /// 同一随手记只允许转化一次，重复拒绝）
    pub source_note_id: Option<String>,
    /// 来源类别（V7）：manual | note | review | gui | session | other | unknown；
    /// 省略 = unknown（带 source_note_id 时默认 note）。显式非法值 → -32602
    pub source_kind: Option<String>,
    /// 来源说明 / 指针字符串（V7，可选）：只记录，不读取所指链接/文件内容
    pub source_ref: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResolveDecisionParams {
    /// 待决定 id
    pub id: String,
    /// 结论
    pub resolution: String,
    /// 是否同时生成 backlog 待办（默认 true）
    pub spawn_todo: Option<bool>,
    /// 行动标题。仅生成待办时可传，去除首尾空白后 1–200 字符，省略时沿用原问题标题
    pub todo_title: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DropDecisionParams {
    /// 待决定 id
    pub id: String,
    /// 放弃理由（留痕）
    pub reason: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchNotesParams {
    /// 关键词（可空）
    pub keyword: Option<String>,
    /// 板块 id 过滤（可空）
    pub board_id: Option<String>,
    /// 项目 id 过滤（可空 = 全部）
    pub project_id: Option<String>,
    /// 起始日期（含）
    pub from: Option<String>,
    /// 结束日期（含）
    pub to: Option<String>,
    /// 按随手记 id 精确查找，可用于回查决定的 source_note_id，和其他筛选同时生效
    pub note_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListProjectsParams {
    /// 是否包含已归档项目（默认 false）
    pub include_archived: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateProjectParams {
    /// 项目名称（必填）
    pub name: String,
    /// 项目颜色 #rrggbb
    pub color: String,
    /// 项目描述（可空）
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UpdateProjectParams {
    /// 项目 id
    pub id: String,
    /// 新名称（可空 = 不改）
    pub name: Option<String>,
    /// 新颜色 #rrggbb（可空 = 不改）
    pub color: Option<String>,
    /// 新描述（可空 = 不改；传空串 = 清除描述）
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ArchiveProjectParams {
    /// 项目 id
    pub id: String,
    /// true=归档，false=取消归档（归档 = 列表默认隐藏、数据保留）
    pub archived: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ProjectIdParam {
    /// 项目 id
    pub project_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FolderIdParam {
    /// 链接文件夹 id
    pub folder_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetSettingParams {
    /// 设置键（白名单只读：skills.dir / export_dir / pano_mode / pano_stream_days / theme / ui.style / ui.launch / ui.minimize_to_tray）
    pub key: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CreateLinkFolderParams {
    /// 所属项目 id
    pub project_id: String,
    /// 文件夹名称（项目内的链接分组）
    pub name: String,
    /// 父文件夹 id（可空 = 项目顶层）；嵌套最多 3 层，不能跨项目、不能成环
    pub parent_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct AddLinkParams {
    /// 链接文件夹 id
    pub folder_id: String,
    /// 链接标题（必填）
    pub title: String,
    /// 链接地址（仅支持 http/https/file）
    pub url: String,
    /// 备注（可空）
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetTodoStatusParams {
    /// 待办 id
    pub id: String,
    /// 目标状态：todo | doing | done（done 同步写 done_at，与 GUI 三态看板同口径）
    pub status: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListAgentTasksParams {
    /// 状态过滤：queued | awaiting_approval | running | done | failed | timeout | cancelled | interrupted；省略 = 全部
    pub status: Option<String>,
    /// 待办 id 过滤（查「此待办跑过哪些 agent」）
    pub todo_id: Option<String>,
}

/// roster 摘要（MCP 专用）：config_json 原文**不下发**——可能含环境变量名与密钥引用串，
/// 按 agent-harness §9 收敛；role 键按非空摘要下发。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AgentSummary {
    pub id: String,
    pub name: String,
    /// 历史适配器类别
    pub kind: String,
    /// 当前版本不执行内置任务，统一返回 false，原始设置保留。
    pub enabled: bool,
    /// config_json 的 role 键（非空才下发）
    pub role: Option<String>,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// cancel_task 返回（MCP 无 GUI toast，结构化返回 + 收敛说明）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CancelTaskResult {
    pub task_id: String,
    /// 取消前状态（queued | running | awaiting_approval）
    pub previous_status: String,
    /// 取消后状态（failed | cancelled）
    pub status: String,
    /// 旧任务的取消结果说明
    pub note: String,
}

/// 列表类工具的返回包装（结构化输出合规，2026-10-14）：MCP 规范与严格客户端
/// 要求工具 outputSchema 顶层 `type` 为 `object`；
/// rmcp 按返回类型 `Json<T>` 自动生成 outputSchema，裸 `Vec<T>` 会生成顶层 array
/// （回包 structuredContent 亦为数组）——曾被客户端判 invalid 致整 server unavailable。
/// 统一包成 `{ "items": [...] }`：schema 与 structuredContent 同形（不撒谎），消费方按 `.items` 取值。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Items<T> {
    pub items: Vec<T>,
}

/// 关键词检索工具的返回包装（E1 跨实体检索，2026-10-15）：在 `{ "items": [...] }` 基础上
/// **恒定**多下发 `truncated`——`true` = 命中数超过上限（200 条），只回了前 200 条，
/// 消费方据此收窄关键词（**不无声截断**；与 `search_notes` 的 `LIMIT 500` 静默口径有意不同）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ItemsPage<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

/// `get_setting` 返回包装（同因）：`Option<String>` 的 schema 顶层 `type` 为
/// `["string","null"]`，同样不满足 object 约束；包成 `{ "value": ... }`
/// （`value: null` = 未设置即用默认）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SettingValue {
    pub value: Option<String>,
}

// ==================== 工具实现 ====================

#[tool_router(router = tool_router)]
impl WorkbenchMcp {
    pub fn new(db_path: PathBuf, session_id: Option<String>) -> Self {
        Self {
            db_path,
            session_id,
            tool_router: Self::tool_router(),
        }
    }

    // ---- P0 核心接口 ----

    #[tool(description = "按待办 id 精确读取原任务，包括进展备注、项目、开工日、截止日和状态")]
    async fn get_todo(&self, Parameters(p): Parameters<IdParam>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        todos::get(&c, &p.id).map(Json).map_err(err)
    }

    #[tool(description = "全景工作安排。scheduled 为首日排期，deadlines 为未完成截止任务，doing 按最近更新排序，recent_done 为最后完成。跨组按 id 去重")]
    async fn get_work_focus(&self, Parameters(p): Parameters<WorkFocusParams>) -> Result<Json<todos::focus::WorkFocus>, McpError> {
        let c = conn(&self.db_path)?;
        todos::focus::read(&c, p.date.as_deref(), p.days, p.include_overdue, p.project_id.as_deref())
            .map(Json).map_err(err)
    }

    /// 读取某日全部信息（待办 + 随手记 + 报告 A/B 层）
    #[tool(description = "读取某日全部信息：待办、随手记、日报（A 层实时聚合 + B 层内容）")]
    async fn get_day(&self, Parameters(p): Parameters<DateParam>) -> Result<Json<model::DayBundle>, McpError> {
        let c = conn(&self.db_path)?;
        report::get_day(&c, &p.date).map(Json).map_err(err)
    }

    #[tool(description = "按日期范围/板块/项目/会话/关键词查询待办；from/to 必须成对提供；可附带 backlog（未排期）")]
    async fn list_todos(&self, Parameters(p): Parameters<ListTodosParams>) -> Result<Json<ItemsPage<model::Todo>>, McpError> {
        // 单边区间是参数错误——静默降级会让 AI 拿到非预期数据
        if p.from.is_some() != p.to.is_some() {
            return Err(err(validation("from 与 to 必须同时提供")));
        }
        let c = conn(&self.db_path)?;
        let page = match (&p.from, &p.to) {
            (Some(f), Some(t)) => todos::list_range_ex(&c, f, t, p.board_id.as_deref(), p.include_backlog.unwrap_or(false), p.project_id.as_deref(), p.session_id.as_deref(), p.keyword.as_deref()),
            // 未给区间：全部排期待办（含可选 backlog），过滤下沉领域层，MCP 只做转发
            _ => todos::list_all_filtered_ex(&c, p.board_id.as_deref(), p.project_id.as_deref(), p.include_backlog.unwrap_or(false), p.session_id.as_deref(), p.keyword.as_deref()),
        }
        .map_err(err)?;
        Ok(Json(ItemsPage { items: page.items, truncated: page.truncated }))
    }

    #[tool(description = "创建待办；start_date 省略时进入 backlog（已决定未排期）")]
    async fn create_todo(&self, Parameters(p): Parameters<CreateTodoParams>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let t = todos::create(&c, &todos::NewTodo {
            title: p.title,
            board_id: p.board_id,
            milestone_id: p.milestone_id,
            project_id: p.project_id,
            note: p.note,
            start_date: p.start_date,
            due_date: p.due_date,
            // 会话来源标注（V5 S7）：会话内 agent 自建的待办回填来源指针；
            // 普通 MCP 调用（无会话上下文）恒 None，行为不变
            session_id: self.session_id.clone(),
        })
        .map_err(err)?;
        export_todo_change(&self.db_path, None, Some(&t));
        Ok(Json(t))
    }

    #[tool(description = "更新待办字段（只改传入的字段；board_id/milestone_id/project_id/start_date/due_date 传空字符串表示清除）")]
    async fn update_todo(&self, Parameters(p): Parameters<UpdateTodoParams>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let norm = |o: Option<String>| o.map(|s| if s.is_empty() { None } else { Some(s) });
        let (before, t) = todos::update_checked(&c, &p.id, &model::TodoPatch {
            title: p.title,
            note: p.note,
            board_id: p.board_id.map(Some),
            milestone_id: norm(p.milestone_id),
            project_id: norm(p.project_id),
            start_date: norm(p.start_date),
            due_date: norm(p.due_date),
            ..Default::default()
        }, p.expected.as_ref())
        .map_err(err)?;
        export_todo_change(&self.db_path, Some(&before), Some(&t));
        Ok(Json(t))
    }

    #[tool(description = "勾选/取消完成待办（写/清 done_at；可选回填完成时间，仅允许过去时刻）")]
    async fn complete_todo(&self, Parameters(p): Parameters<CompleteTodoParams>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let before = todos::get(&c, &p.id).ok();
        let t = todos::set_done(&c, &p.id, p.done.unwrap_or(true), p.done_at.as_deref()).map_err(err)?;
        // 完成撤销 / 改完成日：变更前后 start/due/done_at 一起刷新日/周/月
        export_todo_change(&self.db_path, before.as_ref(), Some(&t));
        Ok(Json(t))
    }

    #[tool(description = "写入某日随手记")]
    async fn add_quick_note(&self, Parameters(p): Parameters<AddNoteParams>) -> Result<Json<model::QuickNote>, McpError> {
        let c = conn(&self.db_path)?;
        let n = quick_notes::create_in_project(&c, &p.date, &p.content, p.board_id.as_deref(), p.project_id.as_deref())
            .map_err(err)?;
        export_after(&self.db_path, &[n.date.clone()]);
        Ok(Json(n))
    }

    #[tool(description = "更新随手记内容（自纠写错/写重；只改内容，日期与板块/项目归属不变；删除不开——MCP 无删除类工具）")]
    async fn update_quick_note(&self, Parameters(p): Parameters<UpdateNoteParams>) -> Result<Json<model::QuickNote>, McpError> {
        let c = conn(&self.db_path)?;
        let n = quick_notes::update_content(&c, &p.id, &p.content).map_err(err)?;
        // 与 GUI update_quick_note 同口径：刷新该记所属日期的导出链路
        export_after(&self.db_path, &[n.date.clone()]);
        Ok(Json(n))
    }

    #[tool(description = "读取报告：A 层实时聚合统计 + B 层持久化内容（day|week|month|quarter|year）")]
    async fn read_report(&self, Parameters(p): Parameters<ReportParam>) -> Result<Json<model::Report>, McpError> {
        let c = conn(&self.db_path)?;
        report::get_report(&c, &p.period_type, &p.period_key)
            .map(Json)
            .map_err(err)
    }

    #[tool(description = "回查报告完成数对应的原始任务，按实际完成时间倒序，含别期排期和已归档项目，参数同 read_report")]
    async fn list_report_completions(&self, Parameters(p): Parameters<ReportParam>) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = conn(&self.db_path)?;
        report::list_completions(&c, &p.period_type, &p.period_key)
            .map(|items| Json(Items { items }))
            .map_err(err)
    }

    #[tool(description = "写入报告 B 层（AI 用）：只追加，永不覆盖已有内容")]
    async fn write_report_section(&self, Parameters(p): Parameters<WriteReportParams>) -> Result<Json<model::ReportSection>, McpError> {
        let c = conn(&self.db_path)?;
        let s = report::append_section(&c, &p.period_type, &p.period_key, &p.content, "ai")
            .map_err(err)?;
        if p.period_type == period::DAY {
            // 日报 B 层写入 → 刷新该日导出链路（日/周/月三文件）
            export_after(&self.db_path, &[p.period_key.clone()]);
        } else {
            // 非 day 周期（G2）：按 period_key 直接导出对应周期文件（周/月/季/年落各自子目录）；
            // 与 export_after 同约定——失败只记日志不阻断
            if let Ok(c) = db::connect(&self.db_path) {
                if let Err(e) = markdown::export_period(&c, &p.period_type, &p.period_key) {
                    eprintln!("[mcp export] 联动导出失败 ({}/{}): {e:#}", p.period_type, p.period_key);
                }
            }
        }
        Ok(Json(s))
    }

    #[tool(description = "创建板块，名称不能为空，颜色为 #rrggbb。先用 list_boards 核对，避免重复。")]
    async fn create_board(&self, Parameters(p): Parameters<CreateBoardParams>) -> Result<Json<model::Board>, McpError> {
        let c = conn(&self.db_path)?;
        boards::create(&c, &p.name, &p.color).map(Json).map_err(err)
    }

    #[tool(description = "读取板块列表与实时进度（manual 优先，否则按待办完成率）；include_archived=true 时含已归档板块（默认 false 旧行为不变）")]
    async fn list_boards(&self, Parameters(p): Parameters<ListBoardsParams>) -> Result<Json<Items<model::BoardWithProgress>>, McpError> {
        let c = conn(&self.db_path)?;
        if p.include_archived.unwrap_or(false) {
            // G9 归档放行分支：逐板块取进度（归档是低频路径，boards 量级下 N+1 可接受）
            let mut out = Vec::new();
            for b in boards::list(&c, true).map_err(err)? {
                out.push(boards::progress(&c, &b).map_err(err)?);
            }
            return Ok(Json(Items { items: out }));
        }
        boards::list_with_progress(&c).map(|v| Json(Items { items: v })).map_err(err)
    }

    // ---- P1 扩展 ----

    #[tool(description = "读取 backlog（已决定、未排期的待办）")]
    async fn list_backlog(&self, Parameters(p): Parameters<ListBacklogParams>) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = conn(&self.db_path)?;
        todos::list_backlog(&c, p.board_id.as_deref(), p.project_id.as_deref()).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "把 backlog 任务排期到某日（拖入日历的 MCP 等价操作）")]
    async fn schedule_todo(&self, Parameters(p): Parameters<ScheduleParams>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let before = todos::get(&c, &p.id).ok();
        let t = todos::schedule(&c, &p.id, Some(&p.date)).map_err(err)?;
        export_todo_change(&self.db_path, before.as_ref(), Some(&t));
        Ok(Json(t))
    }

    #[tool(description = "取消排期，退回 backlog")]
    async fn unschedule_todo(&self, Parameters(p): Parameters<IdParam>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let before = todos::get(&c, &p.id).ok();
        let t = todos::schedule(&c, &p.id, None).map_err(err)?;
        export_todo_change(&self.db_path, before.as_ref(), Some(&t));
        Ok(Json(t))
    }

    #[tool(description = "读取里程碑列表")]
    async fn list_milestones(&self, Parameters(p): Parameters<BoardIdParam>) -> Result<Json<Items<model::Milestone>>, McpError> {
        let c = conn(&self.db_path)?;
        milestones::list(&c, p.board_id.as_deref()).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "创建里程碑；phase 为阶段/期次（V6 可空，自由文本如 P2；省略 = 未分期）")]
    async fn create_milestone(&self, Parameters(p): Parameters<CreateMilestoneParams>) -> Result<Json<model::Milestone>, McpError> {
        let c = conn(&self.db_path)?;
        milestones::create(&c, &milestones::NewMilestone {
            board_id: p.board_id,
            title: p.title,
            target_date: p.target_date,
            phase: p.phase,
        })
        .map(Json)
        .map_err(err)
    }

    #[tool(description = "更新里程碑：改标题 / 改期 / 改阶段（target_date、phase 省略或 null = 不改，传空串 = 清除）")]
    async fn update_milestone(&self, Parameters(p): Parameters<UpdateMilestoneParams>) -> Result<Json<model::Milestone>, McpError> {
        let c = conn(&self.db_path)?;
        milestones::update(
            &c,
            &p.id,
            p.title.as_deref(),
            p.target_date.as_ref().map(|o| o.as_deref()),
            p.phase.as_ref().map(|o| o.as_deref()),
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(description = "达成/取消达成里程碑（写/清 done_date）")]
    async fn complete_milestone(&self, Parameters(p): Parameters<CompleteTodoParams>) -> Result<Json<model::Milestone>, McpError> {
        let c = conn(&self.db_path)?;
        // 取消达成会清 done_date，先取旧值以便重导原达成日的报告文件（与 update_todo 改期同口径）
        let old_date = milestones::get(&c, &p.id).ok().and_then(|m| m.done_date);
        let m = milestones::set_done(&c, &p.id, p.done.unwrap_or(true)).map_err(err)?;
        export_after(&self.db_path, &[m.done_date.clone().unwrap_or_default(), old_date.unwrap_or_default()]);
        Ok(Json(m))
    }

    #[tool(description = "读取全景事件流（按日分组：完成待办/随手记/里程碑/决定/AI 日报）")]
    async fn get_event_stream(&self, Parameters(p): Parameters<EventStreamParams>) -> Result<Json<Items<model::DayEvents>>, McpError> {
        let c = conn(&self.db_path)?;
        event_stream::events(&c, p.days.unwrap_or(7)).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "「接下来 N 天」未完成待办：start 或 due 落在（今天, 今天+days] 的未完成待办（默认 7 天，最大 90；与 GUI 全景同口径）")]
    async fn get_upcoming(&self, Parameters(p): Parameters<UpcomingParams>) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = conn(&self.db_path)?;
        todos::list_upcoming(&c, p.days.unwrap_or(7)).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "读取待决定项（悬置/已决定/已放弃；可按项目过滤、按关键词检索）")]
    async fn list_decisions(&self, Parameters(p): Parameters<ListDecisionsParams>) -> Result<Json<ItemsPage<model::Decision>>, McpError> {
        let c = conn(&self.db_path)?;
        let page = decisions::list(&c, p.status.as_deref(), p.project_id.as_deref(), p.keyword.as_deref())
            .map_err(err)?;
        Ok(Json(ItemsPage { items: page.items, truncated: page.truncated }))
    }

    #[tool(description = "新建待决定项（悬置中）；source_note_id 可选手记来源——board_id/project_id 省略时继承该随手记归属，同一随手记仅可转化一次；source_kind/source_ref 可选记录来源（省略 = unknown，带 note 来源默认 note；ref 只记录不读取）")]
    async fn create_decision(&self, Parameters(p): Parameters<CreateDecisionParams>) -> Result<Json<model::Decision>, McpError> {
        let c = conn(&self.db_path)?;
        let mut board_id = p.board_id;
        let mut project_id = p.project_id;
        if let Some(nid) = &p.source_note_id {
            // 存在性校验（同 milestone_id 先例 → -32602）；继承逻辑同 decisions::from_note
            let note = quick_notes::get(&c, nid).map_err(err)?;
            if board_id.is_none() {
                board_id = note.board_id.clone();
            }
            if project_id.is_none() {
                project_id = note.project_id.clone();
            }
        }
        decisions::create(&c, &decisions::NewDecision {
            title: p.title,
            context: p.context,
            board_id,
            project_id,
            source_note_id: p.source_note_id,
            source_kind: p.source_kind,
            source_ref: p.source_ref,
        })
        .map(Json)
        .map_err(err)
    }

    #[tool(description = "做出决定，默认生成未排期待办并返回 spawned_todo_id，可传 todo_title。只记录结论请传 spawn_todo=false")]
    async fn resolve_decision(&self, Parameters(p): Parameters<ResolveDecisionParams>) -> Result<Json<decisions::ResolvedDecision>, McpError> {
        let c = conn(&self.db_path)?;
        let d = decisions::resolve_with_todo_title(
            &c, &p.id, &p.resolution, p.spawn_todo.unwrap_or(true), p.todo_title.as_deref(),
        )
        .map_err(err)?;
        if let Some(date) = &d.decision.decided_date {
            export_after(&self.db_path, &[date.clone()]);
        }
        Ok(Json(d))
    }

    #[tool(description = "放弃待决定项（留痕不删除，需填写放弃理由）")]
    async fn drop_decision(&self, Parameters(p): Parameters<DropDecisionParams>) -> Result<Json<model::Decision>, McpError> {
        let c = conn(&self.db_path)?;
        let d = decisions::drop_decision(&c, &p.id, &p.reason).map_err(err)?;
        if let Some(date) = &d.decided_date {
            export_after(&self.db_path, &[date.clone()]);
        }
        Ok(Json(d))
    }

    #[tool(description = "检索灵感池，可按随手记 id、关键词、板块、项目和日期区间筛选")]
    async fn search_notes(&self, Parameters(p): Parameters<SearchNotesParams>) -> Result<Json<Items<model::QuickNote>>, McpError> {
        let c = conn(&self.db_path)?;
        quick_notes::search_with_id(
            &c, p.keyword.as_deref(), p.board_id.as_deref(), p.from.as_deref(),
            p.to.as_deref(), p.project_id.as_deref(), p.note_id.as_deref(),
        )
        .map(|v| Json(Items { items: v }))
        .map_err(err)
    }

    #[tool(description = "读取设置值（G10 白名单只读：skills.dir / export_dir / pano_mode / pano_stream_days / theme / ui.style / ui.launch / ui.minimize_to_tray；null = 未设置即用默认；写面永久不开）")]
    async fn get_setting(&self, Parameters(p): Parameters<GetSettingParams>) -> Result<Json<SettingValue>, McpError> {
        let c = conn(&self.db_path)?;
        settings::get_mcp(&c, &p.key).map(|value| Json(SettingValue { value })).map_err(err)
    }

    /// 三态切换（与 GUI 看板拖列同入口）：done 同步写 done_at，反向改回清除
    #[tool(description = "待办三态切换：todo | doing | done；done 同步写 done_at，改回清除（与 GUI 看板同口径）")]
    async fn set_todo_status(&self, Parameters(p): Parameters<SetTodoStatusParams>) -> Result<Json<model::Todo>, McpError> {
        let c = conn(&self.db_path)?;
        let before = todos::get(&c, &p.id).ok();
        let t = todos::set_status(&c, &p.id, &p.status).map_err(err)?;
        // done_at 变化影响前后日期链路，与 GUI 同口径刷新
        export_todo_change(&self.db_path, before.as_ref(), Some(&t));
        Ok(Json(t))
    }

    // ---- 项目 / 链接（V2） ----

    #[tool(description = "读取项目列表（默认不含已归档）")]
    async fn list_projects(&self, Parameters(p): Parameters<ListProjectsParams>) -> Result<Json<Items<model::Project>>, McpError> {
        let c = conn(&self.db_path)?;
        projects::list(&c, p.include_archived.unwrap_or(false)).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "创建项目：名称非空、颜色 #rrggbb")]
    async fn create_project(&self, Parameters(p): Parameters<CreateProjectParams>) -> Result<Json<model::Project>, McpError> {
        let c = conn(&self.db_path)?;
        projects::create(&c, &p.name, &p.color, p.description.as_deref())
            .map(Json)
            .map_err(err)
    }

    #[tool(description = "更新项目：改名/改色/改描述（只改传入字段；description 传空串 = 清除；删除不开——MCP 无删除类工具）")]
    async fn update_project(&self, Parameters(p): Parameters<UpdateProjectParams>) -> Result<Json<model::Project>, McpError> {
        let c = conn(&self.db_path)?;
        projects::update(&c, &p.id, p.name.as_deref(), p.color.as_deref(), p.description.as_deref())
            .map(Json)
            .map_err(err)
    }

    #[tool(description = "归档/取消归档项目（archived=true 归档：列表默认隐藏、数据保留；delete 维持不开）")]
    async fn archive_project(&self, Parameters(p): Parameters<ArchiveProjectParams>) -> Result<Json<model::Project>, McpError> {
        let c = conn(&self.db_path)?;
        projects::set_archived(&c, &p.id, p.archived).map(Json).map_err(err)
    }

    #[tool(description = "读取项目内的链接文件夹列表（C6 起真嵌套树，含 parent_id，≤3 层）")]
    async fn list_link_folders(&self, Parameters(p): Parameters<ProjectIdParam>) -> Result<Json<Items<model::LinkFolder>>, McpError> {
        let c = conn(&self.db_path)?;
        links::list_folders(&c, &p.project_id).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "在项目内创建链接文件夹；parent_id 省略 = 顶层，嵌套最多 3 层、不跨项目、不成环")]
    async fn create_link_folder(&self, Parameters(p): Parameters<CreateLinkFolderParams>) -> Result<Json<model::LinkFolder>, McpError> {
        let c = conn(&self.db_path)?;
        links::create_folder(&c, &p.project_id, &p.name, p.parent_id.as_deref()).map(Json).map_err(err)
    }

    #[tool(description = "读取链接文件夹内的链接条目清单（标题/URL/备注；打开只能由 GUI 触发，MCP 侧只读）")]
    async fn list_links(&self, Parameters(p): Parameters<FolderIdParam>) -> Result<Json<Items<model::Link>>, McpError> {
        let c = conn(&self.db_path)?;
        links::list_links(&c, &p.folder_id).map(|v| Json(Items { items: v })).map_err(err)
    }

    #[tool(description = "向链接文件夹添加链接（仅支持 http/https/file，URL 后端校验）")]
    async fn add_link(&self, Parameters(p): Parameters<AddLinkParams>) -> Result<Json<model::Link>, McpError> {
        let c = conn(&self.db_path)?;
        links::create_link(&c, &p.folder_id, &p.title, &p.url, p.note.as_deref())
            .map(Json)
            .map_err(err)
    }

    // 旧版助理记录仅供追溯和取消。新任务使用普通待办工具，不再向已停用的宿主派发。
    #[tool(description = "读取历史助理名册摘要，enabled 恒为 false，仅供追溯。无指派或派发能力，不返回 config_json")]
    async fn list_agents(&self) -> Result<Json<Items<AgentSummary>>, McpError> {
        let c = conn(&self.db_path)?;
        let list = agents::list(&c)
            .map_err(err)?
            .into_iter()
            .map(|a| {
                let role = agent_dispatch::agent_role(&a);
                AgentSummary {
                    id: a.id,
                    name: a.name,
                    kind: a.kind,
                    enabled: false,
                    role,
                    sort_order: a.sort_order,
                    created_at: a.created_at,
                    updated_at: a.updated_at,
                }
            })
            .collect();
        Ok(Json(Items { items: list }))
    }

    #[tool(description = "列出历史助理任务（status / todo_id 可选过滤；queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted，按入队序）")]
    async fn list_agent_tasks(&self, Parameters(p): Parameters<ListAgentTasksParams>) -> Result<Json<Items<model::AgentTask>>, McpError> {
        let c = conn(&self.db_path)?;
        agent_tasks::list(&c, p.status.as_deref(), p.todo_id.as_deref())
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(description = "读取单个历史助理任务全文（含 run_log 过程日志与 result_text 结果正文）")]
    async fn get_agent_task(&self, Parameters(p): Parameters<IdParam>) -> Result<Json<model::AgentTask>, McpError> {
        let c = conn(&self.db_path)?;
        agent_tasks::get(&c, &p.id).map(Json).map_err(err)
    }

    #[tool(description = "取消旧版未结束的助理任务。queued/running 记为 failed，awaiting_approval 记为 cancelled。同一事务处理轮次、审批、执行记录和授权，不启动模型。")]
    async fn cancel_task(&self, Parameters(p): Parameters<IdParam>) -> Result<Json<CancelTaskResult>, McpError> {
        const REASON: &str = "MCP 取消";
        let c = conn(&self.db_path)?;
        let outcome = crate::pi::cancel::cancel_task(&c, &p.id, REASON).map_err(err)?;
        Ok(Json(CancelTaskResult {
            task_id: outcome.task_id,
            previous_status: outcome.previous_status,
            status: outcome.terminal_status,
            note: "已取消旧任务并处理关联的轮次、审批、执行记录和授权。".into(),
        }))
    }
}
// ==================== ServerHandler（含 resources） ====================

#[tool_handler(router = self.tool_router)]
impl ServerHandler for WorkbenchMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_instructions(
            "个人工作台 MCP：面向独立游戏开发者的本地工作台。\
             典型用法：get_day 读今日 → add_quick_note 写随手记 → write_report_section 写日报 B 层。\
             报告 A 层为程序实时聚合，B 层只追加不覆盖。\
             内置助理已经停用。新工作请用 create_decision 或 create_todo 记录，历史助理任务只能查询或取消。",
        )
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(ListResourceTemplatesResult {
            resource_templates: vec![
                ResourceTemplate::new("workbench://calendar/{date}", "calendar-day")
                    .with_description("某日日历信息（待办/随手记/日报），date=YYYY-MM-DD")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://report/{period_type}/{key}", "report")
                    .with_description("报告 Markdown（day=YYYY-MM-DD / week=YYYY-Www / month=YYYY-MM / quarter=YYYY-Qn / year=YYYY）")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://skills", "skill-index")
                    .with_description("skill 索引：全部 skill 的元信息表（名称/类/scope/版本/状态/inject）")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://skill/{name}", "skill")
                    .with_description("单个 skill 全文直读（name = 文件 stem，如 讨论存档；未知 name 报错）")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://project-skills/{project_id}", "project-skill-index")
                    .with_description("项目 Skill 送达索引（project_id = 项目 UUID；未知/重名项目报错）")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://project-skill/{project_id}/{name}", "project-skill")
                    .with_description("项目 Skill 全文（project_id + name；仅该项目 scope）")
                    .with_mime_type("text/markdown"),
                ResourceTemplate::new("workbench://status", "status")
                    .with_description("工作台概览：当前项目 / 进行中任务（queued|running）/ 今日日历 / 最近 7 天事件流摘要 / 板块进度与悬置决定计数（G11）")
                    .with_mime_type("text/markdown"),
            ],
            ..Default::default()
        })
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = request.uri.clone();
        let c = conn(&self.db_path)?;
        let md = render_resource(&c, &uri).map_err(err)?;
        Ok(ReadResourceResult::new(vec![
            ResourceContents::TextResourceContents {
                uri,
                mime_type: Some("text/markdown".into()),
                text: md,
                meta: None,
            },
        ])
        .into())
    }
}

/// workbench:// 各 resource 模板的只读渲染（未知 URI 返回校验类错误）
fn render_resource(c: &Connection, uri: &str) -> anyhow::Result<String> {
    let path = uri
        .strip_prefix("workbench://")
        .ok_or_else(|| validation(format!("未知 resource URI: {uri}")))?;
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["calendar", date] => {
            let bundle = report::get_day(c, date)?;
            let mut md = markdown::render_report(c, period::DAY, date)?;
            md.push_str("\n## 待办清单\n\n");
            for t in &bundle.todos {
                let mark = if t.done { "[x]" } else { "[ ]" };
                let ddl = if t.due_date.as_deref() == Some(date) && !t.done { "（今日 DDL）" } else { "" };
                md.push_str(&format!("- {mark} {}{}\n", t.title, ddl));
            }
            Ok(md)
        }
        ["report", period_type, key] => markdown::render_report(c, period_type, key),
        // skill 体系（Slice 1）：索引 / 单 skill 全文 / 概览——渲染全在 domain::skills
        ["skills"] => skills::render_index(c),
        ["skill", name] => skills::render_skill(c, name),
        ["project-skills", project_id] => {
            crate::domain::skills::delivery::render_index(c, Some(project_id))
        }
        ["project-skill", project_id, name] => {
            Ok(crate::domain::skills::delivery::read_scoped(c, Some(project_id), name)?.1)
        }
        ["status"] => {
            let mut md = skills::render_status(c)?;
            // G11：板块进度 / 悬置决定计数（resource 面扩行、不加工具；数据全来自既有 domain 读函数）
            let bs = boards::list_with_progress(c)?;
            let progress = if bs.is_empty() {
                "（无板块）".to_string()
            } else {
                bs.iter()
                    .map(|b| format!("{} {}%{}", b.board.name, b.pct, if b.manual { "（手动）" } else { "" }))
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let pending = decisions::list(c, Some(decisions::PENDING), None, None)?.items.len();
            md.push_str(&format!("\n## 板块进度与悬置决定\n\n- 板块进度：{progress}\n- 悬置决定：{pending} 项\n"));
            Ok(md)
        }
        _ => return Err(validation(format!("未知 resource URI: {uri}"))),
    }
}

/// 会话上下文解析（V5 S7）：读 env `WORKBENCH_SESSION_ID`（hub 派发/轮次时注入，
/// agent 拉起的 --mcp 进程继承）并校验会话存在——无效/缺失安静降级为 None
/// （手工启动带残留变量不阻断 MCP 面，只是待办不标来源）。
fn session_context(db_path: &PathBuf) -> Option<String> {
    let sid = std::env::var(SESSION_ENV_VAR).ok()?.trim().to_string();
    if sid.is_empty() {
        return None;
    }
    let Ok(c) = db::connect(db_path) else { return None };
    match sessions::get(&c, &sid) {
        Ok(_) => Some(sid),
        Err(e) => {
            eprintln!("[mcp] {SESSION_ENV_VAR}={sid} 无效（会话不存在，待办不标来源）: {e:#}");
            None
        }
    }
}

/// stdio 模式入口：由 main.rs `--mcp` 分支调用
pub async fn run_stdio() -> anyhow::Result<()> {
    let path = db::db_path();
    // 确保迁移与默认板块就绪（MCP 进程可能先于 GUI 运行）
    {
        let c = db::open_initialized(&path)?;
        // skill 首启种子（Slice 1）：逐文件补齐缺失的预置 skill（永不覆盖用户文件）。
        // MCP 可能先于 GUI 首启（与迁移/默认板块同因）；失败只记 stderr 不阻断 serve
        if let Err(e) = skills::ensure_seeded(&c) {
            eprintln!("[mcp skills] 首启种子写入失败: {e:#}");
        }
    }
    // 会话来源标注（V5 S7）：本进程作为会话内 agent 的子进程启动时带来源，create_todo 回填
    let session_id = session_context(&path);
    let service = WorkbenchMcp::new(path, session_id)
        .serve(rmcp::transport::stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C9：错误码分流——领域校验类（ValidationError 标记）→ invalid_params(-32602)，
    /// 消息文本与领域原样一致；其余 → internal_error(-32603)。
    #[test]
    fn err_splits_validation_and_internal() {
        let v = err(crate::domain::validation("待办标题不能为空"));
        assert_eq!(v.code.0, -32602);
        assert_eq!(v.message.as_ref(), "待办标题不能为空");

        let internal = err(anyhow::anyhow!("disk full"));
        assert_eq!(internal.code.0, -32603);
        assert_eq!(internal.message.as_ref(), "disk full");
    }

    fn todo_params(title: &str) -> CreateTodoParams {
        CreateTodoParams {
            title: title.into(),
            board_id: None,
            milestone_id: None,
            project_id: None,
            note: None,
            start_date: None,
            due_date: None,
        }
    }

    /// V5 S7：MCP 侧会话来源回填——带会话上下文（env 继承而来）的实例 create_todo
    /// 回填 todos.session_id；无上下文恒 NULL（普通 MCP 行为不变）；工具参数面不变。
    #[tokio::test]
    async fn create_todo_backfills_session_context() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("wb.db");
        let c = db::open_initialized(&path).unwrap();
        // 导出目录必须显式指到临时目录，否则联动导出会写默认「文档/个人工作台」
        c.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            rusqlite::params![tmp.path().join("exports").display().to_string()],
        )
        .unwrap();
        let agent = crate::domain::agents::create_legacy_for_test(
            &c,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &c,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;
        drop(c);

        // 会话上下文（生产路径 = run_stdio 从 WORKBENCH_SESSION_ID 解析并校验）
        let srv = WorkbenchMcp::new(path.clone(), Some(sid.clone()));
        let t = srv
            .create_todo(Parameters(todo_params("会话里自建的事项")))
            .await
            .unwrap()
            .0;
        assert_eq!(t.session_id.as_deref(), Some(sid.as_str()), "create_todo 回填来源会话");

        // 无上下文：普通 MCP 调用不标来源
        let srv2 = WorkbenchMcp::new(path.clone(), None);
        let plain = srv2.create_todo(Parameters(todo_params("普通待办"))).await.unwrap().0;
        assert!(plain.session_id.is_none());

        // 反查查询面（idx_todos_session）：仅会话内自建的待办在列
        let c = db::connect(&path).unwrap();
        let rows = crate::domain::todos::list_by_session(&c, &sid).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, t.id);
    }

    /// 结构化输出回归（2026-10-14）：tools/list 的全部工具 outputSchema 顶层 `type` 必须是
    /// `object`——rmcp 按返回类型 `Json<T>` 自动生成 outputSchema，裸 `Vec<T>` / `Option<T>`
    /// 会生成顶层 array / ["string","null"]，被严格客户端（Kimi Code）判 invalid 致整 server
    /// unavailable（历史根因）；列表返回一律经 `Items<T>` / `SettingValue` 包装。
    #[test]
    fn tool_output_schemas_are_object() {
        let srv = WorkbenchMcp::new(PathBuf::from("unused.db"), None);
        let tools = srv.tool_router.list_all();
        assert_eq!(tools.len(), 42, "工具面变化时同步本断言与 mcp-api.md");
        for name in ["dispatch_task", "assign_todo_agent", "dispatch_business_task"] {
            assert!(!tools.iter().any(|t| t.name == name), "不能再向内置助理派发：{name}");
        }
        for name in ["list_agents", "list_agent_tasks", "get_agent_task", "cancel_task",
                     "get_work_focus", "create_decision", "resolve_decision", "create_todo", "write_report_section"] {
            assert!(tools.iter().any(|t| t.name == name), "缺少工作台接口：{name}");
        }
        assert!(
            tools
                .iter()
                .all(|t| !t.name.contains("approve") && !t.name.contains("grant")),
            "MCP 不得暴露 approve/grant"
        );
        for t in &tools {
            let schema = t
                .output_schema
                .as_ref()
                .unwrap_or_else(|| panic!("工具 {} 缺 outputSchema", t.name));
            assert_eq!(
                schema.get("type").and_then(|v| v.as_str()),
                Some("object"),
                "工具 {} 的 outputSchema 顶层 type 非 object：{}",
                t.name,
                serde_json::to_string(schema).unwrap()
            );
        }
    }
}
