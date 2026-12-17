//! 本地工作台窗口身份检查和跨进程刷新。旧会话与模型操作不再暴露给桌面端。
use crate::commands::AppState;
use crate::db;
use crate::pi::revision;
use tauri::State;

/// 校验真实 Tauri 窗口身份 + 本地 URL/origin，不接受调用者自报 label。
pub(crate) fn trusted_parts(label: &str, scheme: &str, host: &str) -> bool {
    label == "main"
        && matches!(host, "localhost" | "tauri.localhost" | "127.0.0.1" | "::1")
        && matches!(scheme, "tauri" | "http" | "https")
}

fn trusted_window(window: &tauri::WebviewWindow) -> Result<(), String> {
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

/// 工作台只注册主窗口，备份和技能操作共用本地窗口检查。
pub(crate) fn require_main_window(window: &tauri::WebviewWindow) -> Result<(), String> {
    trusted_window(window)
}

pub(crate) use require_main_window as require_workbench_window;

#[tauri::command]
pub fn get_change_revision(state: State<AppState>) -> Result<i64, String> {
    let conn = db::connect(&state.db_path).map_err(|e| e.to_string())?;
    revision::current(&conn).map_err(|e| e.to_string())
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
