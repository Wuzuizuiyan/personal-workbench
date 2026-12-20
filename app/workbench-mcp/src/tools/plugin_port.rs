//! Explicit subset of the regular MCP tools. The desktop checks the approval,
//! manifest and action mode before entering here. There is no second path to
//! the database, special commit or alternate validation for a plugin.
use super::{Business, Host, McpError, Parameters};
use rmcp::serde_json::{from_value, to_value, Value};

macro_rules! port {
    ($($method:ident : $write:literal),+ $(,)?) => {
        impl<H: Host> Business<H> {
            pub fn plugin_method_is_write(name: &str) -> Option<bool> {
                match name {
                    $(stringify!($method) => Some($write),)+
                    _ => None,
                }
            }

            pub async fn plugin_call(
                &self,
                name: &str,
                args: Value,
                allow_write: bool,
            ) -> Result<Value, McpError> {
                match name {
                    $(stringify!($method) if !$write || allow_write => {
                        let params = from_value(args)
                            .map_err(|e| McpError::invalid_params(e.to_string(), None))?;
                        let result = self.$method(Parameters(params)).await?;
                        to_value(result.0)
                            .map_err(|e| McpError::internal_error(e.to_string(), None))
                    },)+
                    _ => Err(McpError::invalid_params("此调用没有获得插件访问权限", None)),
                }
            }
        }
    }
}

port! {
    get_todo: false,
    list_todos: false,
    list_backlog: false,
    list_projects: false,
    list_decisions: false,
    list_link_folders: false,
    list_links: false,
    read_report: false,
    create_todo: true,
    update_todo: true,
    set_todo_status: true,
    complete_todo: true,
    create_decision: true,
    resolve_decision: true,
    write_report_section: true,
}
