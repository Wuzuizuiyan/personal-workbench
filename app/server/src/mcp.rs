//! Remote transport policy. A shared tool can only operate on the current
//! request's transaction, never on an independent desktop connection.
use crate::{
    approved::Approved,
    db,
    tool_tx::{self, Access, ToolTx},
};
use rmcp::handler::server::{router::tool::ToolRouter, tool::ToolCallContext};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{tool_handler, ErrorData as McpError, ServerHandler};
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use workbench_core::db::Context;
use workbench_mcp::{err, resources, Business, Host};

struct Active(Arc<Mutex<Connection>>);

impl Host for Active {
    type Access<'a> = MutexGuard<'a, Connection>;

    fn access(&self) -> Result<Self::Access<'_>, McpError> {
        self.0
            .lock()
            .map_err(|_| McpError::internal_error("事务不可用", None))
    }

    fn context<'a>(&self, c: &'a Connection) -> Context<'a> {
        db::context(c)
    }
}

#[derive(Debug, Clone)]
pub struct WorkbenchMcp {
    db_path: PathBuf,
    tool_router: ToolRouter<Business<Active>>,
}

impl WorkbenchMcp {
    pub fn new(db_path: PathBuf) -> Self {
        let mut tool_router = Business::router();
        for route in tool_router.map.values_mut() {
            Access::describe(&mut route.attr);
        }
        Self {
            db_path,
            tool_router,
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for WorkbenchMcp {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let tool = self
            .tool_router
            .get(&request.name)
            .ok_or_else(|| McpError::invalid_params("未知工具", None))?;
        let access = Access::for_tool(tool)
            .ok_or_else(|| McpError::internal_error("工具未声明访问类型", None))?;
        let handler = self.clone();
        // SQLite lock waits and report aggregation must not occupy a Tokio worker.
        tokio::task::spawn_blocking(move || {
            let mut request = request;
            let tx = ToolTx::start(&handler.db_path, &mut request, access).map_err(err)?;
            if let Some(saved) = tx.saved {
                return Ok(saved.into());
            }
            if context.ct.is_cancelled() {
                return Err(McpError::internal_error("请求已取消", None));
            }
            let business = Business {
                host: Active(tx.conn.clone()),
            };
            let cancel = context.ct.clone();
            let call = ToolCallContext::new(&business, request, context);
            let response =
                tokio::runtime::Handle::current().block_on(handler.tool_router.call(call))?;
            if cancel.is_cancelled() {
                return Err(McpError::internal_error("请求已取消", None));
            }
            if let CallToolResponse::Complete(result) = &response {
                if result.is_error != Some(true) {
                    tx.finish(result).map_err(err)?;
                }
            }
            Ok(response)
        })
        .await
        .map_err(|_| McpError::internal_error("服务端工具执行中断", None))?
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_instructions(
            "私人工作台。操作前读取状态和当日任务。写入后回读，重复请求复用 request_id。仅开放个人业务工具。",
        )
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        Ok(resources::templates())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let path = self.db_path.clone();
        tokio::task::spawn_blocking(move || {
            let c = db::connect(&path).map_err(err)?;
            tool_tx::begin_read(&c).map_err(err)?;
            let md = resources::render(&db::context(&c), &request.uri, &Approved).map_err(err)?;
            c.execute_batch("COMMIT").map_err(|e| err(e.into()))?;
            Ok(resources::response(request.uri, md))
        })
        .await
        .map_err(|_| McpError::internal_error("服务端资源读取中断", None))?
    }
}
