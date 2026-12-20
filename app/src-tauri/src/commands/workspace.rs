//! Display the same projections as MCP even when the provider is disabled.
#[tauri::command]
pub async fn search_workspace(
    state: State<'_, AppState>,
    query: serde_json::Value,
    detail: bool,
) -> Result<serde_json::Value, String> {
    let db = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::mcp::extensions::lookup(
            &db,
            if detail {
                "describe_object"
            } else {
                "discover"
            },
            query,
            None,
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "查询被中断".to_string())?
}
use super::{conn, AppState, State};
use crate::mcp::extensions;
use serde_json::{json, Value};

#[tauri::command]
pub async fn execute_plugin(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    request: Value,
    write: bool,
) -> Result<Value, String> {
    crate::desktop::require_main_window(&window)?;
    let db = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        extensions::run_control(&db, request, write).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|_| "插件中断，请先核对回执".to_owned())?
}

#[tauri::command]
pub fn plugin_inventory(
    window: tauri::WebviewWindow,
    state: State<AppState>,
) -> Result<Value, String> {
    crate::desktop::require_main_window(&window)?;
    extensions::read_user_data(&state.db_path, "plugin_inventory", &json!({}))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export_plugin_data(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    plugin_id: String,
) -> Result<Value, String> {
    crate::desktop::require_main_window(&window)?;
    let db = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        extensions::export_user_data(&db, &plugin_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "导出被中断".to_owned())?
}
use workbench_core::domain::runs;

#[tauri::command]
pub fn list_runs(state: State<AppState>, filter: runs::Filter) -> Result<runs::Page, String> {
    runs::list(&*conn(&state)?, &filter).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_run(state: State<AppState>, query: runs::Read) -> Result<runs::Record, String> {
    runs::read(&*conn(&state)?, &query, None).map_err(|e| e.to_string())
}
