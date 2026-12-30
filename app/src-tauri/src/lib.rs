//! workbench_lib：Tauri GUI 模式入口 + 全库模块树。

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("桌面端支持 Windows 和 Linux");

pub mod agents;
pub mod backup;
pub mod backup_commands;
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod backup_integration_tests;
pub mod commands;
pub mod db;
pub mod desktop;
pub mod domain;
pub mod export;
pub mod mcp;
pub mod pi;
pub mod reminder;
pub mod skill_commands;
#[cfg_attr(target_os = "linux", path = "startup_linux.rs")]
mod startup;
pub mod sync;
mod team;
pub use team::run_stdio as team_stdio;
pub mod tray;
mod updater;

use commands::AppState;
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

/// 主窗口最近一次「正常态」矩形（内存缓存）：Moved/Resized 只更新这里，**不写库**；
/// 关闭 / 隐藏 / 退出前才持久化到 settings（避免拖拽时数据库洪泛）。
/// 仅 main 窗口——chat 几何与会话折叠态不在此持久化。
static MAIN_WINDOW_RECT: std::sync::Mutex<Option<domain::settings::WindowRect>> =
    std::sync::Mutex::new(None);

fn current_window_rect(w: &tauri::WebviewWindow) -> Option<domain::settings::WindowRect> {
    let p = w.outer_position().ok()?;
    // 外框位置 + 客户区尺寸 + 外框边距；恢复侧 set_position(外框)/set_size(客户区) 同口径。
    // 不能存 outer_size 再交给 set_size：后者按客户区解释，会把外框边距每次再加一遍（逐渐变大）。
    let outer = w.outer_size().ok()?;
    let inner = w.inner_size().ok()?;
    Some(domain::settings::WindowRect {
        x: p.x,
        y: p.y,
        width: inner.width,
        height: inner.height,
        frame_width: outer.width.saturating_sub(inner.width),
        frame_height: outer.height.saturating_sub(inner.height),
        scale_factor: w.scale_factor().unwrap_or(1.0),
    })
}

/// 显示器**工作区**（已扣任务栏）+ DPI；**主屏显式排第一**（`available_monitors` 的首个不保证主屏）。
/// `Monitor::work_area` 是 Tauri 2.12 的公开 API；离屏/任务栏判断都用它，不再只看整屏矩形。
fn monitor_rects(w: &tauri::WebviewWindow) -> Vec<(i32, i32, u32, u32, f64)> {
    fn area(m: &tauri::Monitor) -> (i32, i32, u32, u32, f64) {
        let wa = m.work_area();
        (
            wa.position.x,
            wa.position.y,
            wa.size.width,
            wa.size.height,
            m.scale_factor(),
        )
    }
    let mut out = Vec::new();
    if let Ok(Some(p)) = w.primary_monitor() {
        out.push(area(&p));
    }
    if let Ok(all) = w.available_monitors() {
        for m in all {
            let rect = area(&m);
            if !out.iter().any(|r| *r == rect) {
                out.push(rect);
            }
        }
    }
    out
}

/// 记录正常态矩形；最大化/最小化期间不覆盖（否则恢复出来会变成全屏尺寸）。
fn remember_main_rect(w: &tauri::WebviewWindow) {
    if w.is_maximized().unwrap_or(false) || w.is_minimized().unwrap_or(false) {
        return;
    }
    if let Some(rect) = current_window_rect(w) {
        if let Ok(mut guard) = MAIN_WINDOW_RECT.lock() {
            *guard = Some(rect);
        }
    }
}

/// 退出 / 隐藏前落库（settings internal `window.main_state`，值经序列化前校验）。
fn persist_main_rect(db_path: &std::path::Path) {
    let Ok(guard) = MAIN_WINDOW_RECT.lock() else { return };
    let Some(rect) = *guard else { return };
    // “保存仍保留正常尺寸语义”：小屏临时压小后，落库仍按逻辑最小 900×600 记录；
    // 下次启动再按当时工作区临时夹取（不把临时 min_size 写成长期配置）。
    let rect = domain::settings::normalize_for_persist(rect);
    if domain::settings::parse_window_state(&domain::settings::serialize_window_state(&rect)).is_none() {
        return;
    }
    let Ok(conn) = db::connect(db_path) else { return };
    if let Err(e) = domain::settings::set_internal(
        &conn,
        domain::settings::WINDOW_STATE_KEY,
        &domain::settings::serialize_window_state(&rect),
    ) {
        log_line(&format!("[window] 主窗口状态保存失败: {e:#}"));
    }
}

/// 启动恢复：读 settings → 校验 → 工作区纠正（主屏优先 + DPI + 外框边距）→ 应用；
/// 坏值/缺失保持 tauri.conf 默认。小屏/高 DPI 工作区不足时按纠正后的客户区临时下调
/// `min_size`（不修改持久化值与 tauri.conf 的 900×600 逻辑最小）。
fn restore_main_window(app: &tauri::AppHandle, conn: &rusqlite::Connection) {
    let Some(w) = app.get_webview_window("main") else { return };
    let stored = domain::settings::get(conn, domain::settings::WINDOW_STATE_KEY)
        .ok()
        .flatten()
        .and_then(|raw| domain::settings::parse_window_state(&raw));
    let had_stored = stored.is_some();
    let current = current_window_rect(&w);
    let mut rect = match stored {
        Some(r) => r,
        None => match current {
            Some(r) => r,
            None => return,
        },
    };
    // 旧版 JSON 没有 frame 字段：用当前窗口边距按 DPI 折算补齐（当前窗口在默认屏创建）。
    if had_stored && rect.frame_width == 0 && rect.frame_height == 0 {
        if let Some(cur) = current {
            if cur.scale_factor > 0.0 && rect.scale_factor > 0.0 {
                let f = rect.scale_factor / cur.scale_factor;
                rect.frame_width = (cur.frame_width as f64 * f).round() as u32;
                rect.frame_height = (cur.frame_height as f64 * f).round() as u32;
            }
        }
    }
    let monitors = monitor_rects(&w);
    let rect = if had_stored {
        domain::settings::correct_window_rect(rect, &monitors)
    } else {
        rect
    };
    if had_stored {
        // 先下调有效 min_size，避免小屏上 set_size 被 900×600 逻辑最小尺寸卡住；
        // set_size 是客户区（inner）尺寸、set_position 是外框左上角，与保存口径一致。
        let (min_w, min_h) = domain::settings::effective_min_inner(&rect);
        let _ = w.set_min_size(Some(tauri::PhysicalSize::new(min_w, min_h)));
        let _ = w.set_size(tauri::PhysicalSize::new(rect.width, rect.height));
        let _ = w.set_position(tauri::PhysicalPosition::new(rect.x, rect.y));
    }
    if let Ok(mut guard) = MAIN_WINDOW_RECT.lock() {
        *guard = Some(rect);
    }
}

/// release 下无控制台（windows_subsystem = "windows"），CLI/GUI 全路径错误日志
/// 统一收口到 workbench.log（与数据库同目录）；debug 构建同时打印到 stderr 便于开发。
pub fn log_line(msg: &str) {
    #[cfg(debug_assertions)]
    eprintln!("{msg}");
    let path = db::db_path().with_file_name("workbench.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = format!("{} {msg}\n", db::now_ts());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

/// CLI 入口：`--seed-demo`
pub fn seed_demo_cli() -> anyhow::Result<usize> {
    let path = db::db_path();
    let conn = db::open_initialized(&path)?;
    db::seed::seed_demo_data(&conn)
}

pub fn run() {
    let db_path = db::db_path();
    let launch = startup::Launch::from_args(std::env::args().skip(1));
    let instance = match startup::claim(&db_path, launch) {
        Ok(Some(instance)) => Some(instance),
        Ok(None) => return,
        Err(e) => {
            log_line(&format!("[startup] 无法联络已有窗口: {e}"));
            None
        }
    };
    let exit_db_path = db_path.clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(team::Client::system(&db_path))
        .manage(commands::reselect::Selection::default())
        .manage(AppState {
            db_path: db_path.clone(),
        })
        .setup(move |app| {
            // 迁移与默认板块种子：失败即早失败，不带病运行。
            // 放 setup 内（而非 Builder 之前）是有意的——此时 dialog 插件已就绪，
            // release 无控制台，静默 exit(1) 用户无从知晓原因，必须追加系统原生错误弹窗。
            match db::open_initialized(&db_path) {
                Err(e) => {
                    let msg = format!("数据库初始化失败（{}）：{e:#}", db_path.display());
                    log_line(&msg);
                    let _ = app
                        .dialog()
                        .message(format!("{msg}\n\n详情已写入 workbench.log，可凭此信息寻求帮助。"))
                        .title("个人工作台启动失败")
                        .blocking_show();
                    std::process::exit(1);
                }
                Ok(conn) => {
                    // 主窗口位置/尺寸恢复（仅 main）：settings 校验 + 多屏离屏纠正；
                    // 坏值保持 tauri.conf 默认。恢复早于用户可见交互。
                    restore_main_window(app.handle(), &conn);
                    // hello-world demo 插件种子（P2 加载器验收）：同「补齐缺失、永不覆盖」语义。
                    if let Err(e) = domain::plugins::ensure_seeded(&conn) {
                        log_line(&format!("demo 插件种子写入失败（不影响启动）：{e:#}"));
                    }
                }
            }
            // C7 滚动备份：仅 GUI 进程（--mcp 模式不进 run()，双进程不同时 VACUUM）。
            // 迁移完成后后台线程跑，VACUUM INTO 与 MCP 短连接并发由 WAL + busy_timeout
            // 兜底；失败只记 workbench.log 不阻断启动（backup.rs 内全兜底）。
            let backup_db_path = db_path.clone();
            std::thread::spawn(move || db::backup::run_auto_backup(&backup_db_path));
            sync::launch(db_path.clone());

            // 仅监听本地 revision，及时刷新外部 MCP 带来的变化。
            // 不启动模型宿主、任务调度器或会话恢复，也不改动旧任务状态。
            {
                let app_watch = app.handle().clone();
                let watch_db = db_path.clone();
                std::thread::spawn(move || {
                    let mut last: i64 = -1;
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(1000));
                        let Ok(c) = db::connect(&watch_db) else { continue };
                        let Ok(rev) = db::revision::current(&c) else { continue };
                        if rev != last {
                            if last >= 0 {
                                use tauri::Emitter;
                                let _ = app_watch.emit("workbench:changed", rev);
                            }
                            last = rev;
                        }
                    }
                });
            }
            #[cfg(windows)]
            tray::setup(app.handle())?;
            if let Some(instance) = instance {
                startup::listen(instance, app.handle().clone())?;
            }
            if launch != startup::Launch::Tray {
                tray::show_main_window(app.handle());
            }
            // Linux 桌面不一定有托盘。关闭即退出，最小化交给窗口管理器。
            // 关闭/隐藏前落盘窗口状态（仅 main）；Moved/Resized 只更新内存缓存，避免拖拽洪泛 DB。
            if let Some(w) = app.get_webview_window("main") {
                let w2 = w.clone();
                let win_db_path = db_path.clone();
                w.on_window_event(move |event| match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        remember_main_rect(&w2);
                        persist_main_rect(&win_db_path);
                        if cfg!(windows) {
                            api.prevent_close();
                            let _ = w2.hide();
                        }
                    }
                    tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                        if w2.is_minimized().unwrap_or(false) {
                            if cfg!(windows) && w2.is_visible().unwrap_or(false)
                                && domain::settings::minimize_to_tray(&win_db_path)
                            {
                                let _ = w2.hide();
                            }
                        } else {
                            remember_main_rect(&w2);
                        }
                    }
                    _ => {}
                });
            }
            reminder::scheduler::start(app.handle().clone(), db::db_path());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::workspace::search_workspace,
            commands::workspace::execute_plugin,
            commands::workspace::plugin_inventory,
            commands::workspace::export_plugin_data,
            commands::workspace::list_runs,
            commands::workspace::read_run,
            commands::list_boards,
            commands::list_boards_progress,
            commands::list_board_open_counts,
            commands::create_board,
            // 已有板块的编辑和排序要求传入界面所见快照。
            commands::update_board,
            commands::archive_board,
            commands::delete_board,
            commands::set_board_manual_progress,
            commands::reorder_boards,
            commands::get_todo,
            commands::get_work_focus,
            commands::list_todos_by_date,
            commands::list_todos_for_day,
            commands::list_calendar_todos,
            commands::list_todos_range,
            commands::list_todos_page,
            // 新建、编辑、排期都在共享领域层复核逾期确认。
            commands::create_todo,
            commands::update_todo,
            commands::set_todo_status,
            commands::reorder_todos,
            commands::delete_todo,
            commands::restore_todo,
            commands::complete_todo,
            commands::list_backlog,
            commands::get_backlog_count,
            commands::schedule_todo,
            commands::list_calendar_note_dates,
            commands::list_notes_by_date,
            commands::add_quick_note,
            commands::update_quick_note,
            commands::delete_quick_note,
            commands::restore_quick_note,
            commands::search_notes, // 兼容按 ID 回查及可选游标页
            commands::list_decisions,
            commands::list_decisions_page,
            commands::create_decision,
            commands::note_to_decision,
            commands::resolve_decision,
            commands::drop_decision,
            commands::list_milestones,
            commands::create_milestone,
            commands::update_milestone,
            commands::complete_milestone,
            commands::delete_milestone,
            commands::restore_milestone,
            commands::get_report,
            commands::list_report_completions,
            commands::append_report_section,
            commands::get_day_bundle,
            commands::get_event_stream,
            commands::get_pano_summary,
            commands::get_pano_gantt,
            commands::get_pano_macro,
            commands::get_upcoming,
            commands::export_report,
            commands::export_today,
            commands::export_all_json,
            backup_commands::create_full_backup,
            backup_commands::preview_backup_file,
            backup_commands::restore_full_backup,
            backup_commands::backup_progress,
            backup_commands::cancel_backup_wait,
            commands::get_update_status,
            commands::set_update_auto_check,
            commands::check_for_updates,
            commands::download_desktop_update,
            commands::download_plugin_update,
            commands::get_setting,
            commands::set_setting,
            commands::get_export_dir,
            commands::set_export_dir,
            commands::backup_now,
            commands::workspace_sync,
            commands::workspace_team,
            commands::seed_demo,
            commands::list_projects,
            commands::create_project,
            commands::update_project,
            commands::archive_project,
            commands::delete_project,
            commands::reorder_projects,
            commands::materials::get_project_materials,
            commands::materials::list_link_folders,
            commands::materials::create_link_folder,
            commands::materials::update_link_folder,
            commands::materials::delete_link_folder,
            commands::materials::list_links,
            commands::materials::create_link,
            commands::materials::update_link,
            commands::materials::delete_link,
            commands::materials::restore_link,
            commands::materials::open_link,
            commands::reselect::reselect_link_file,
            commands::list_plugins,
            commands::read_plugin_entry,
            commands::plugin_settings,
            commands::inspect_plugin_extension,
            commands::set_plugin_extension,
            commands::open_plugins_dir,
            commands::get_migration_report,
            skill_commands::skill_catalog,
            skill_commands::propose_skill_template,
            skill_commands::open_skills_dir,
            skill_commands::list_skill_proposals,
            skill_commands::preview_skill_revision,
            skill_commands::apply_skill_revision,
            skill_commands::recover_skill_transactions,
            skill_commands::ensure_skill_reference_proposal,
            desktop::get_change_revision,
            desktop::review_mcp_action,
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => app.run(move |_handle, event| {
            // 托盘「退出」/ 系统退出：窗口事件不一定先到，退出钩子再兜底保存一次
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                persist_main_rect(&exit_db_path);
            }
        }),
        Err(e) => {
            // release 无控制台：expect 的 panic 输出不可见，收口到 workbench.log
            log_line(&format!("Tauri 运行错误: {e:#}"));
        }
    }
}
