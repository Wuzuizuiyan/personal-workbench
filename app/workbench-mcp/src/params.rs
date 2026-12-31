//! Wire types shared by both MCP hosts.
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use workbench_core::domain::{decisions, model, quick_notes};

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
    /// 开工日晚于截止日时，明确确认保留截止日与逾期信息。
    pub allow_after_due: Option<bool>,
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
    /// 此待办的排序值。整列排序使用桌面操作 reorder_todos。
    pub sort_order: Option<i64>,
    /// 开工日晚于截止日时，明确确认保留截止日与逾期信息。
    pub allow_after_due: Option<bool>,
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
    /// 上次读取的完整待办，传入时按桌面相同规则核对变更。
    pub expected: Option<model::Todo>,
    /// true=完成（默认），false=取消完成
    pub done: Option<bool>,
    /// 完成时间（可选，回填「昨天做完了忘了勾」）：YYYY-MM-DD HH:MM:SS 或 YYYY-MM-DD（补 12:00:00）；
    /// 仅允许过去或当前时刻。省略时首次完成取当前时间，重复完成保留原时间
    pub done_at: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CompleteMilestoneParams {
    /// 里程碑 id
    pub id: String,
    /// true=达成（默认），false=取消达成
    pub done: Option<bool>,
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
    /// 开工日晚于截止日时，明确确认保留截止日与逾期信息。
    pub allow_after_due: Option<bool>,
    /// 待办 id
    pub id: String,
    /// 排期日期 YYYY-MM-DD
    pub date: String,
    /// 上次读取的完整待办，防止覆盖别人修改的排期。
    pub expected: Option<model::Todo>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct UnscheduleParams {
    /// 待办 id
    pub id: String,
    /// 上次读取的完整待办，防止取消别人修改的排期。
    pub expected: Option<model::Todo>,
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

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DecisionList {
    pub items: Vec<model::Decision>,
    pub truncated: bool,
    /// 无须创建试验数据即可判断当前连接是否支持决定去向和核实。
    pub followup_supported: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveDecisionParams {
    /// 待决定 id
    pub id: String,
    /// 落定时必填。仅更新暂留或复验时请省略。
    pub resolution: Option<String>,
    /// 省略 followup 的旧调用默认生成未排期待办。显式去向时默认不生成。
    pub spawn_todo: Option<bool>,
    /// 仅生成待办时可传，去除首尾空白后 1–200 字符。显式 task 派生必填，须与原问题及本项目未完成任务标题不同。旧调用省略时沿用原问题。
    pub todo_title: Option<String>,
    /// record 留据，current 改变已有工作，task 关联或派生行动，rule 登记规则修订来源。
    pub followup: Option<decisions::FollowupInput>,
    /// 仅传 id 和 update。defer 暂留，resume 恢复，verify 核实。expected_revision 取 followup_revision。
    pub update: Option<decisions::FollowupUpdate>,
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
    /// 无项目过滤时是否包含归档项目，默认包含。设为 false 可对齐桌面灵感池。
    pub include_archived: Option<bool>,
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
    /// 每页条数 1 到 500，默认 500。
    pub limit: Option<usize>,
    /// 上页返回的 next_cursor，续读时保留其他筛选条件。
    pub cursor: Option<quick_notes::NoteCursor>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NoteResults {
    pub items: Vec<model::QuickNote>,
    pub truncated: bool,
    pub next_cursor: Option<quick_notes::NoteCursor>,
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
    /// 上次读取的完整项目，按桌面相同规则核对所改字段。
    pub expected: Option<model::Project>,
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
    /// 可传 get_todo 返回的完整快照。状态已达到目标时只回读，其他并发变化请先核对。
    pub expected: Option<model::Todo>,
}

/// 列表类工具的返回包装（结构化输出合规，2026-10-14）：MCP 规范与严格客户端
/// 的 tools/list 校验要求工具 outputSchema 顶层 `type` 为 `object`；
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

#[cfg(test)]
mod decision_contract {
    use super::*;
    use rmcp::serde_json::{from_value, json};

    #[test]
    fn reject_misspelled_routes_without_exposing_desktop_activation() {
        let decode = from_value::<ResolveDecisionParams>;
        assert!(decode(json!({"id":"d","resolution":"ok"})).is_ok());
        assert!(decode(json!({"id":"d","resolution":"ok","follow_up":{"kind":"record"}})).is_err());
        assert!(decode(json!({"id":"d","resolution":"ok","followup":{"kind":"record","todo_id":"t"}})).is_err());
        assert!(decode(json!({"id":"d","update":{"op":"resume","expected_revision":1},"caller":"main"})).is_err());
        let schema = json!(schemars::schema_for!(ResolveDecisionParams)).to_string();
        assert!(schema.contains("defer") && schema.contains("verify") && schema.contains("resume"));
        assert!(!schema.contains("activate_rule"));
    }
}
