//! 系统托盘：菜单「打开工作台 / 今天 / 退出」；左键单击 = 显示并聚焦主窗口。
//! 主窗口关闭请求被拦截为隐藏（托盘常驻），真退出只走托盘「退出」。

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub const MENU_OPEN: &str = "open";
pub const MENU_TODAY: &str = "today";
pub const MENU_QUIT: &str = "quit";

pub(crate) fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(not(feature = "desktop-review"))]
    let title = "个人工作台";
    #[cfg(feature = "desktop-review")]
    let title = match crate::db::data_root()
        .file_name()
        .and_then(|name| name.to_str())
    {
        Some("sample") => "个人工作台 · 样例验收",
        Some("empty") => "个人工作台 · 空白体验",
        _ => "个人工作台 · 隔离验收",
    };
    #[cfg(feature = "desktop-review")]
    if let Some(w) = app.get_webview_window("main") {
        w.set_title(title)?;
    }
    let open = MenuItem::with_id(app, MENU_OPEN, "打开工作台", true, None::<&str>)?;
    let today = MenuItem::with_id(app, MENU_TODAY, "今天", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &today, &quit])?;

    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
        .unwrap_or_else(|_| tauri::image::Image::new(&[255, 255, 255, 255], 1, 1));

    TrayIconBuilder::with_id("main-tray")
        .icon(icon)
        .tooltip(title)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN => show_main_window(app),
            MENU_TODAY => {
                show_main_window(app);
                let _ = app.emit("navigate:day", crate::db::today());
            }
            MENU_QUIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}
