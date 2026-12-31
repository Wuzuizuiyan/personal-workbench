//! 本地工作台窗口身份检查和跨进程刷新。旧会话与模型操作不再暴露给桌面端。
use crate::commands::AppState;
use crate::db::{self, revision};
use tauri::State;

pub(crate) mod grant;

/// 校验真实 Tauri 窗口身份 + 本地 URL/origin，不接受调用者自报 label。
pub(crate) fn trusted_parts(label: &str, scheme: &str, host: &str) -> bool {
    label == "main"
        && matches!(host, "localhost" | "tauri.localhost" | "127.0.0.1" | "::1")
        && matches!(scheme, "tauri" | "http" | "https")
}

/// 备份、同步和技能入口共用主窗口验证，窗口身份由 Tauri 提供。
pub(crate) fn require_main_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    let url = window.url().map_err(|e| format!("无法读取窗口 URL：{e}"))?;
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or("");
    if !trusted_parts(window.label(), scheme, host) {
        return Err(format!(
            "拒绝非本地工作台页面/窗口调用（{} {scheme}://{host}）",
            window.label()
        ));
    }
    Ok(())
}

#[tauri::command]
pub fn get_change_revision(state: State<AppState>) -> Result<i64, String> {
    let conn = db::connect(&state.db_path).map_err(|e| e.to_string())?;
    revision::current(&conn).map_err(|e| e.to_string())
}

/// 本机窗口单独核对申请，MCP 只能读取状态。
#[tauri::command]
pub fn review_mcp_action(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    selection: tauri::State<'_, crate::commands::reselect::Selection>,
    request_id: Option<String>,
    outcome: Option<String>,
) -> Result<serde_json::Value, String> {
    require_main_window(&window)?;
    let mut item = crate::mcp::review::exchange(&state.db_path, request_id.as_deref(), outcome.as_deref())
        .map_err(|e| e.to_string())?;
    if item["action"] == crate::commands::reselect::ACTION {
        if let Err(e) = selection.attach_request(&state.db_path, &mut item) {
            let _ = crate::mcp::review::exchange(&state.db_path, item["request_id"].as_str(), Some("failed"));
            return Err(e.to_string());
        }
    }
    Ok(item)
}

#[cfg(test)]
mod window_guard_tests {
    use super::trusted_parts;

    #[test]
    fn rejects_remote_or_unknown_windows() {
        assert!(trusted_parts("main", "tauri", "localhost"));
        assert!(!trusted_parts("chat", "https", "tauri.localhost"));
        assert!(!trusted_parts("main", "https", "evil.example.com"));
        assert!(!trusted_parts("plugin", "tauri", "localhost"));
        assert!(!trusted_parts("main", "file", ""));
        assert!(!trusted_parts("main", "http", "192.0.2.2"));
    }
}
