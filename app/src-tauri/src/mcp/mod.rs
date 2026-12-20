//! Local stdio transport, desktop-only tools, and guarded database access.
pub(crate) mod extensions;
mod handoff;
mod operations;
pub(crate) mod review;
use crate::{db, domain::*, export::markdown};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::handler::server::{router::tool::ToolRouter, tool::ToolCallContext};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{schemars, tool, tool_router, ServiceExt};
use rmcp::{tool_handler, ErrorData as McpError, ServerHandler};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use workbench_core::db::Context;
use workbench_mcp::params::{IdParam, Items};
use workbench_mcp::{err, resources, Business, Host};

/// 会话来源标注的进程间载体（V5 S7）：hub 派发/轮次时给 agent 子进程注入本变量，
/// agent 拉起的 `--mcp` 进程继承之——启动时读一次作为「本进程会话上下文」，
/// `create_todo` 据此回填 `todos.session_id`（不新增工具、不改工具参数面）。
/// hub 只保证身份标注（值来自库内会话行）；伪造该变量只能改待办的来源指针，
/// 不扩权（派发/指派/写 roster/删仍不可达，session-model.md §8）。
pub const SESSION_ENV_VAR: &str = "WORKBENCH_SESSION_ID";

#[derive(Debug, Clone)]
struct Local {
    db_path: PathBuf,
    session_id: Option<String>,
}

impl Host for Local {
    type Access<'a> = db::GuardedConnection;

    fn access(&self) -> Result<db::GuardedConnection, McpError> {
        db::connect(&self.db_path).map_err(err)
    }

    fn context<'a>(&self, c: &'a Connection) -> Context<'a> {
        db::context(c)
    }

    fn session_id(&self) -> Option<String> {
        self.session_id.clone()
    }

    fn refresh(&self, conn: &Connection, change: markdown::Change<'_>) {
        markdown::refresh(conn, change, |message| eprintln!("[mcp export] {message}"));
    }
}

impl resources::SkillSource for Local {
    fn index(&self, c: &Connection, project: Option<&str>) -> anyhow::Result<String> {
        match project {
            None => skills::render_index(c),
            Some(_) => skills::delivery::render_index(c, project),
        }
    }

    fn read(&self, c: &Connection, project: Option<&str>, name: &str) -> anyhow::Result<String> {
        match project {
            None => skills::render_skill(c, name),
            Some(_) => Ok(skills::delivery::read_scoped(c, project, name)?.1),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesktopCallParams {
    /// 操作名。先读 list_desktop_operations，专用工具直接使用其原名
    pub action: String,
    /// 按目录填写的参数对象。无参数时可省略
    pub params: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FullBackupParams {
    /// 可选的正整数，供同一连接在等待时查询进度或取消
    pub operation_id: Option<u64>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DesktopResponse {
    /// 桌面操作的结果。awaiting_user 仅表示已提交，必须核实最终状态
    pub result: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExtensionListParams {
    /// 省略列出已启用的本机插件，指定后另附该插件的协作说明
    pub plugin_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExtensionCallParams {
    /// 已获本机批准的插件目录标识
    pub plugin_id: String,
    /// 清单声明的操作名
    pub action: String,
    /// 操作参数对象，按已批准的插件说明填写
    pub params: serde_json::Value,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExtensionResponse {
    /// 插件返回值，或包含 items 的已启用插件清单
    pub result: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetSettingParams {
    /// 设置键（白名单只读：skills.dir / export_dir / pano_mode / pano_stream_days / theme / ui.style / ui.launch / ui.minimize_to_tray）
    pub key: String,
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

/// `get_setting` 返回包装（同因）：`Option<String>` 的 schema 顶层 `type` 为
/// `["string","null"]`，同样不满足 object 约束；包成 `{ "value": ... }`
/// （`value: null` = 未设置即用默认）。
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct SettingValue {
    pub value: Option<String>,
}

impl Local {
    fn plugin_index(&self) -> String {
        self.access().ok()
            .map(|conn| extensions::entry(&conn, &self.db_path))
            .unwrap_or_default()
    }

    async fn run_extension(
        &self,
        p: ExtensionCallParams,
        write: bool,
    ) -> Result<Json<ExtensionResponse>, McpError> {
        let result = extensions::invoke(self.clone(), p.plugin_id, p.action, p.params, write)
            .await
            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
        Ok(Json(ExtensionResponse { result }))
    }
}

#[tool_router(router = desktop_router)]
impl Local {
    #[tool(
        description = "列出桌面操作、对应的 MCP 工具、参数和本机确认要求。专用工具直接调用，其他操作用 desktop_query 或 desktop_action",
        annotations(read_only_hint = true)
    )]
    async fn list_desktop_operations(&self) -> Result<Json<DesktopResponse>, McpError> {
        Ok(Json(DesktopResponse { result: operations::catalog() }))
    }

    #[tool(
        description = "读取桌面数据，例如全景、日历、项目资料、插件与备份预览。team_connection 仅看本机团队登录和期限，不联网。先读 list_desktop_operations 查看 action 与 params。不能写入",
        annotations(read_only_hint = true)
    )]
    async fn desktop_query(
        &self,
        Parameters(p): Parameters<DesktopCallParams>,
    ) -> Result<Json<DesktopResponse>, McpError> {
        operations::call(self.db_path.clone(), p, false).await
    }

    #[tool(
        description = "按 list_desktop_operations 的 action 和 params 整理、撤销、导出或发起本机操作。open_team 申请打开团队页，可预填 HTTPS 根地址，登录仍由本人完成。打开团队页、覆盖、授权和设备绑定需本人确认。awaiting_user 表示等待，用 desktop_query 的 review_status 回查",
        annotations(read_only_hint = false)
    )]
    async fn desktop_action(
        &self,
        Parameters(p): Parameters<DesktopCallParams>,
    ) -> Result<Json<DesktopResponse>, McpError> {
        operations::call(self.db_path.clone(), p, true).await
    }

    #[tool(
        description = "立即创建完整备份。自动保存至本机备份目录并重新校验可恢复性，返回路径、SHA-256 和统计，不返回备份正文。无需打开窗口",
        annotations(read_only_hint = false)
    )]
    async fn create_full_backup(
        &self,
        Parameters(p): Parameters<FullBackupParams>,
    ) -> Result<Json<DesktopResponse>, McpError> {
        operations::call(self.db_path.clone(), DesktopCallParams {
            action: "create_full_backup".into(),
            params: Some(serde_json::json!({"operation_id": p.operation_id})),
        }, true).await
    }

    #[tool(
        description = "开工或接手时发现本机已启用的插件。传 plugin_id 同时读取该插件说明。不会执行代码、启用插件或改变授权",
        annotations(read_only_hint = true)
    )]
    async fn list_plugin_extensions(
        &self,
        Parameters(p): Parameters<ExtensionListParams>,
    ) -> Result<Json<ExtensionResponse>, McpError> {
        extensions::catalog(self, p.plugin_id.as_deref())
            .map(|result| Json(ExtensionResponse { result }))
            .map_err(err)
    }

    #[tool(
        description = "调用已批准插件的只读操作。先用 list_plugin_extensions 核对说明和操作名",
        annotations(read_only_hint = true)
    )]
    async fn plugin_query(
        &self,
        Parameters(p): Parameters<ExtensionCallParams>,
    ) -> Result<Json<ExtensionResponse>, McpError> {
        self.run_extension(p, false).await
    }

    #[tool(
        description = "调用已批准插件声明的写入操作。先核对用户授权及插件说明。部分写入中断后请先重读",
        annotations(read_only_hint = false)
    )]
    async fn plugin_action(
        &self,
        Parameters(p): Parameters<ExtensionCallParams>,
    ) -> Result<Json<ExtensionResponse>, McpError> {
        self.run_extension(p, true).await
    }

    #[tool(
        description = "读取设置值（G10 白名单只读：skills.dir / export_dir / pano_mode / pano_stream_days / theme / ui.style / ui.launch / ui.minimize_to_tray；null = 未设置即用默认；其他偏好及写入范围见 list_desktop_operations）",
        annotations(read_only_hint = true)
    )]
    async fn get_setting(
        &self,
        Parameters(p): Parameters<GetSettingParams>,
    ) -> Result<Json<SettingValue>, McpError> {
        let c = self.access()?;
        settings::get_mcp(&c, &p.key)
            .map(|value| Json(SettingValue { value }))
            .map_err(err)
    }

    // 旧版助理记录仅供追溯和取消。新任务使用普通待办工具，不再向已停用的宿主派发。
    #[tool(
        description = "读取历史助理名册摘要，enabled 恒为 false，仅供追溯。无指派或派发能力，不返回 config_json",
        annotations(read_only_hint = true)
    )]
    async fn list_agents(&self) -> Result<Json<Items<AgentSummary>>, McpError> {
        let c = self.access()?;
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

    #[tool(
        description = "列出历史助理任务（status / todo_id 可选过滤；queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted，按入队序）",
        annotations(read_only_hint = true)
    )]
    async fn list_agent_tasks(
        &self,
        Parameters(p): Parameters<ListAgentTasksParams>,
    ) -> Result<Json<Items<model::AgentTask>>, McpError> {
        let c = self.access()?;
        agent_tasks::list(&c, p.status.as_deref(), p.todo_id.as_deref())
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "读取单个历史助理任务全文（含 run_log 过程日志与 result_text 结果正文）",
        annotations(read_only_hint = true)
    )]
    async fn get_agent_task(
        &self,
        Parameters(p): Parameters<IdParam>,
    ) -> Result<Json<model::AgentTask>, McpError> {
        let c = self.access()?;
        agent_tasks::get(&c, &p.id).map(Json).map_err(err)
    }

    #[tool(
        description = "取消旧版未结束的助理任务。queued/running 记为 failed，awaiting_approval 记为 cancelled。同一事务处理轮次、审批、执行记录和授权，不启动模型。",
        annotations(read_only_hint = false)
    )]
    async fn cancel_task(
        &self,
        Parameters(p): Parameters<IdParam>,
    ) -> Result<Json<CancelTaskResult>, McpError> {
        const REASON: &str = "MCP 取消";
        let c = self.access()?;
        let outcome = crate::pi::cancel::cancel_task(&c, &p.id, REASON).map_err(err)?;
        Ok(Json(CancelTaskResult {
            task_id: outcome.task_id,
            previous_status: outcome.previous_status,
            status: outcome.terminal_status,
            note: "已取消旧任务并处理关联的轮次、审批、执行记录和授权。".into(),
        }))
    }
}

/// rmcp uses list_all and get for capability discovery. Both route sets
/// keep their concrete handler type, so local tools cannot leak to a server.
#[derive(Debug, Clone)]
struct Routes {
    shared: ToolRouter<Business<Local>>,
    local: ToolRouter<Local>,
}

impl Routes {
    fn list_all(&self) -> Vec<Tool> {
        let mut tools = self.shared.list_all();
        tools.extend(self.local.list_all());
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools
    }

    fn get(&self, name: &str) -> Option<&Tool> {
        self.shared.get(name).or_else(|| self.local.get(name))
    }
}

#[derive(Debug, Clone)]
pub struct WorkbenchMcp {
    business: Business<Local>,
    routes: Routes,
}

impl WorkbenchMcp {
    pub fn new(db_path: PathBuf, session_id: Option<String>) -> Self {
        Self {
            business: Business {
                host: Local {
                    db_path,
                    session_id,
                },
            },
            routes: Routes {
                shared: Business::router(),
                local: Local::desktop_router(),
            },
        }
    }
}

#[tool_handler(router = self.routes)]
impl ServerHandler for WorkbenchMcp {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if self.routes.shared.has_route(&request.name) {
            // Keep the business payload and first content block byte-compatible.
            // Clients that can handle embedded resources get a fresh link on
            // re-entry, even if they connected before the user enabled the plugin.
            let reentry = matches!(request.name.as_ref(), "get_day" | "get_work_focus" | "get_todo");
            let mut reply = self.routes
                .shared
                .call(ToolCallContext::new(&self.business, request, context))
                .await?;
            if reentry {
                if let CallToolResponse::Complete(result) = &mut reply {
                    let index = self.business.host.plugin_index();
                    if !index.is_empty() && result.is_error != Some(true) {
                        result.content.push(ContentBlock::embedded_text("workbench://plugins", index));
                    }
                }
            }
            Ok(reply)
        } else {
            self.routes
                .local
                .call(ToolCallContext::new(&self.business.host, request, context))
                .await
        }
    }

    fn get_info(&self) -> ServerConfig {
        let additions = self.business.host.plugin_index();
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new("personal-workbench", env!("CARGO_PKG_VERSION")))
        .with_instructions(
            format!("个人工作台 MCP：面向独立游戏开发者的本地工作台。\
             典型用法：get_day 读今日 → add_quick_note 写随手记 → write_report_section 写日报 B 层。\
             报告 A 层为程序实时聚合，B 层只追加不覆盖。\
             内置助理已经停用。新工作请用 create_decision 或 create_todo 记录，历史助理任务只能查询或取消。\
             整理、备份、设置和本机确认见 list_desktop_operations。开工或接手读 workbench://status，用 desktop_query 的 discover 按需查资料和工具，核对相关说明与授权。\
             团队接入先用 desktop_query 的 team_connection 查看本机登录期限，需要打开页面可用 desktop_action 的 open_team 申请。本人自行登录并按项目授权，团队 AI 使用独立 --team-mcp。\
             已启用插件时先读说明，接手已有工作先恢复原记录。缺少 plugin_query 或 plugin_action 时重新读取 tools/list，必要时重连，未核实前不要重复开工或声称已执行。{additions}"),
        )
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        let mut all = resources::templates();
        all.resource_templates.extend([
            ResourceTemplate::new("workbench://plugins", "plugin-index")
                .with_description("已在本机批准且内容未变化的插件列表")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://plugin/{plugin_id}", "plugin-guide")
                .with_description("指定本机插件的说明和可用操作")
                .with_mime_type("text/markdown"),
        ]);
        Ok(all)
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let host = &self.business.host;
        let c = host.access()?;
        let uri = request.uri.as_str();
        let mut md = match uri {
            "workbench://plugins" => {
                let index = extensions::index(&c, &host.db_path);
                if index.is_empty() { "没有已启用的本机插件。".to_owned() } else { index }
            }
            _ if uri.starts_with("workbench://plugin/") => {
                extensions::guide(&c, &host.db_path, &uri["workbench://plugin/".len()..])
                    .map_err(err)?
            }
            "workbench://status" => with_read_snapshot(&c, |conn| {
                let mut text = resources::render(&c.context(), uri, host)?;
                handoff::append(conn, &mut text);
                Ok(text)
            }).map_err(err)?,
            _ => resources::render(&c.context(), uri, host).map_err(err)?,
        };
        if matches!(uri, "workbench://status" | "workbench://skills")
            || uri.starts_with("workbench://project-skills/")
        {
            md.push_str(&extensions::entry(&c, &host.db_path));
        }
        Ok(resources::response(request.uri, md))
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
    let Ok(c) = db::connect(db_path) else {
        return None;
    };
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
    db::open_initialized(&path)?;
    // 会话来源标注（V5 S7）：本进程作为会话内 agent 的子进程启动时带来源，create_todo 回填
    let session_id = session_context(&path);
    let service = WorkbenchMcp::new(path, session_id)
        .serve(rmcp::transport::stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests;
