//! Tauri Commands（内部 API，插件预留注册点）：薄壳——参数校验在领域层，
//! 这里只做连接管理、错误转 String、写后联动 Markdown 导出。

pub mod materials;
pub mod reselect;
pub mod workspace;

use crate::db;
use crate::domain::*;
use crate::export::markdown::{self, Change as ReportChange};
use crate::log_line;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
/// GUI 一律从 Tauri 取得受管理的状态。本机 MCP 仅能传入自己的工作台路径，
/// 复用同一套冲突检查、归档限制与报表刷新，不接受调用方提供的数据库。
pub struct State<'a, T>(pub(crate) &'a T);

impl<T> std::ops::Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &T { self.0 }
}

impl<'a, 'de: 'a, T: Send + Sync + 'static, R: tauri::Runtime>
    tauri::ipc::CommandArg<'de, R> for State<'a, T> {
    fn from_command(item: tauri::ipc::CommandItem<'de, R>) -> Result<Self, tauri::ipc::InvokeError> {
        Ok(Self(tauri::State::<T>::from_command(item)?.inner()))
    }
}

pub struct AppState {
    pub db_path: PathBuf,
}

#[tauri::command]
pub async fn workspace_team(
    window: tauri::WebviewWindow,
    client: tauri::State<'_, crate::team::Client>,
    request: crate::team::Request,
) -> Result<serde_json::Value, crate::team::Error> {
    crate::desktop::require_main_window(&window)
        .map_err(|_| crate::team::err("forbidden", "请在工作台主窗口中操作团队"))?;
    client
        .dispatch(
            request,
            |url| {
                // Only open the validated, Rust-built OAuth URL.
                #[allow(deprecated)]
                tauri_plugin_shell::ShellExt::shell(&window)
                    .open(url, None)
                    .map_err(|_| crate::team::err("browser", "无法打开系统浏览器，请检查默认浏览器"))
            },
            |suggestion| {
                use tauri_plugin_dialog::DialogExt;
                let picker = window.dialog().file().set_parent(&window);
                let selected = match suggestion {
                    Some(name) => picker
                        .set_title("另存团队附件，请选择新的文件名")
                        .set_file_name(name)
                        .blocking_save_file(),
                    None => picker.set_title("选择要与团队共享的文件").blocking_pick_file(),
                };
                selected
                    .ok_or_else(|| crate::team::err("cancelled", "已取消选择文件"))?
                    .into_path()
                    .map_err(|_| crate::team::err("file", "请选择本机文件"))
            },
        )
        .await
}

/// Only the main desktop window can enroll a device or review a private draft.
#[tauri::command]
pub async fn workspace_sync(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    request: serde_json::Value,
) -> Result<serde_json::Value, String> {
    crate::desktop::require_main_window(&window)?;
    let path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::sync::control(&path, request).map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "同步操作异常中断，请核对状态".to_owned())?
}

fn conn(state: &State<AppState>) -> Result<db::GuardedConnection, String> {
    db::connect(&state.db_path).map_err(|e| e.to_string())
}

fn refresh_reports(conn: &Connection, change: ReportChange<'_>) {
    markdown::refresh(conn, change, |message| log_line(&format!("[export] {message}")));
}

// ==================== 板块 ====================

#[tauri::command]
pub fn list_boards(state: State<AppState>, include_archived: Option<bool>) -> Result<Vec<model::Board>, String> {
    boards::list(&*conn(&state)?, include_archived.unwrap_or(false)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_boards_progress(state: State<AppState>) -> Result<Vec<model::BoardWithProgress>, String> {
    boards::list_with_progress(&*conn(&state)?).map_err(|e| e.to_string())
}

/// 板块未完成计数（B 前端新契约，2026-10-21）：status ∈ todo/doing，含排期 + backlog，
/// 排除 done/deleted；覆盖全部未删除板块（**含归档**），无未完成项回 0。
#[tauri::command]
pub fn list_board_open_counts(
    state: State<AppState>,
) -> Result<Vec<model::BoardOpenCount>, String> {
    boards::list_open_counts(&*conn(&state)?).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_board(state: State<AppState>, name: String, color: String) -> Result<model::Board, String> {
    boards::create(&conn(&state)?.context(), &name, &color).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_board(
    state: State<AppState>, id: String, expected: model::Board,
    name: Option<String>, color: Option<String>,
) -> Result<model::Board, String> {
    boards::edit_checked(&conn(&state)?.context(), &id, &expected, |tx, id| {
        boards::update(tx, id, name.as_deref(), color.as_deref())
    }).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn archive_board(state: State<AppState>, id: String, archived: bool, expected: model::Board) -> Result<model::Board, String> {
    boards::edit_checked(&conn(&state)?.context(), &id, &expected, |tx, id| {
        boards::set_archived(tx, id, archived)
    }).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_board(state: State<AppState>, id: String, expected: model::Board) -> Result<(), String> {
    boards::edit_checked(&conn(&state)?.context(), &id, &expected, boards::delete).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_board_manual_progress(
    state: State<AppState>,
    id: String,
    pct: Option<i64>,
    expected: model::Board,
) -> Result<model::Board, String> {
    boards::edit_checked(&conn(&state)?.context(), &id, &expected, |tx, id| {
        boards::set_manual_progress(tx, id, pct)
    }).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reorder_boards(state: State<AppState>, ids: Vec<String>, expected: Vec<model::Board>) -> Result<(), String> {
    boards::reorder_checked(&conn(&state)?.context(), &ids, Some(&expected)).map_err(|e| e.to_string())
}

// ==================== 待办 ====================

#[tauri::command]
pub fn get_todo(state: State<AppState>, id: String) -> Result<model::Todo, String> {
    todos::get(&*conn(&state)?, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_work_focus(
    state: State<AppState>,
    date: Option<String>,
    days: Option<i64>,
    include_overdue: Option<bool>,
    project_id: Option<String>,
) -> Result<todos::focus::WorkFocus, String> {
    todos::focus::read(&conn(&state)?.context(), date.as_deref(), days, include_overdue, project_id.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_todos_by_date(state: State<AppState>, date: String) -> Result<Vec<model::Todo>, String> {
    todos::list_by_date(&*conn(&state)?, &date).map_err(|e| e.to_string())
}

/// 某日待办（日视图口径）：`start_date = date` 或（start 为空时）`due_date = date`。
/// 全景「最近几天」区块的 未做/要做(今天) 消费；与 `list_todos_by_date`（start-only 排期口径）
/// 有意并存、互不替换。
#[tauri::command]
pub fn list_todos_for_day(state: State<AppState>, date: String) -> Result<Vec<model::Todo>, String> {
    todos::list_for_day(&*conn(&state)?, &date).map_err(|e| e.to_string())
}

/// 日历可见窗口取数（B 前端新契约，2026-10-21）：start 优先 / start 空认 due 落窗，
/// 排除 deleted 且**不拉全量 backlog**；可选项目过滤。
#[tauri::command]
pub fn list_calendar_todos(
    state: State<AppState>,
    from: String,
    to: String,
    project_id: Option<String>,
) -> Result<Vec<model::Todo>, String> {
    todos::list_calendar(&*conn(&state)?, &from, &to, project_id.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_todos_range(
    state: State<AppState>,
    from: String,
    to: String,
    board_id: Option<String>,
    include_backlog: Option<bool>,
    project_id: Option<String>,
    keyword: Option<String>,
) -> Result<Vec<model::Todo>, String> {
    todos::list_range(
        &*conn(&state)?,
        &from,
        &to,
        board_id.as_deref(),
        include_backlog.unwrap_or(false),
        project_id.as_deref(),
        keyword.as_deref(),
    )
    .map(|page| page.items)
    .map_err(|e| e.to_string())
}

/// 待办分页返回（B 前端新契约）：参数与 `list_todos_range` 完全一致，返回 `{items,truncated}`
/// ——关键词检索面 200 条上限的截断旗标不再丢失（旧 Vec 命令保留）。
#[tauri::command]
pub fn list_todos_page(
    state: State<AppState>,
    from: String,
    to: String,
    board_id: Option<String>,
    include_backlog: Option<bool>,
    project_id: Option<String>,
    keyword: Option<String>,
) -> Result<model::TodoPage, String> {
    let page = todos::list_range(
        &*conn(&state)?,
        &from,
        &to,
        board_id.as_deref(),
        include_backlog.unwrap_or(false),
        project_id.as_deref(),
        keyword.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(model::TodoPage { items: page.items, truncated: page.truncated })
}

#[tauri::command]
pub fn create_todo(state: State<AppState>, input: todos::NewTodo, allow_after_due: Option<bool>) -> Result<model::Todo, String> {
    let c = conn(&state)?;
    let t = todos::create_confirmed(&c.context(), &input, allow_after_due.unwrap_or(false)).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Todo { before: None, after: Some(&t) });
    Ok(t)
}

#[tauri::command]
pub fn update_todo(
    state: State<AppState>,
    id: String,
    patch: model::TodoPatch,
    expected: model::Todo,
) -> Result<model::Todo, String> {
    let c = conn(&state)?;
    // R7：变更前后的 start/due/done_at 全量收集（改期覆盖旧/新日、周、月）
    let (before, t) = todos::update_checked(&c.context(), &id, &patch, Some(&expected))
        .map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Todo { before: Some(&before), after: Some(&t) });
    Ok(t)
}

#[derive(serde::Serialize)]
pub struct TodoTransition {
    task: model::Todo,
    applied: bool,
}

fn change_todo_status(
    state: &State<AppState>,
    id: &str,
    expected: &model::Todo,
    change: todos::StatusChange<'_>,
) -> Result<TodoTransition, String> {
    let c = conn(state)?;
    let (before, task) = todos::transition_checked(&c.context(), id, expected, change)
        .map_err(|e| e.to_string())?;
    let applied = before != task;
    if applied {
        refresh_reports(&c, ReportChange::Todo { before: Some(&before), after: Some(&task) });
    }
    Ok(TodoTransition { task, applied })
}

#[tauri::command]
pub fn set_todo_status(
    state: State<AppState>,
    id: String,
    status: String,
    expected: model::Todo,
) -> Result<TodoTransition, String> {
    change_todo_status(&state, &id, &expected, todos::StatusChange::Column(&status))
}

/// Sort a visible subset using the positions observed by the board.
#[tauri::command]
pub fn reorder_todos(
    state: State<AppState>,
    status: String,
    board_id: Option<String>,
    order: Vec<todos::TodoPosition>,
) -> Result<(), String> {
    todos::reorder(&conn(&state)?.context(), &status, board_id.as_deref(), &order).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_todo(state: State<AppState>, id: String, expected: model::Todo) -> Result<(), String> {
    let c = conn(&state)?;
    let before = todos::delete_checked(&c.context(), &id, Some(&expected)).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Todo { before: Some(&before), after: None });
    Ok(())
}

/// 撤销删除（C1）：翻回 deleted 位；与 delete_todo 同口径联动导出
#[tauri::command]
pub fn restore_todo(state: State<AppState>, id: String) -> Result<model::Todo, String> {
    let c = conn(&state)?;
    let t = todos::restore(&c.context(), &id).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Todo { before: None, after: Some(&t) });
    Ok(t)
}

/// 桌面勾选、取消和补录共用显式目标。重复提交不重写完成时间或重复导出。
#[tauri::command]
pub fn complete_todo(
    state: State<AppState>,
    id: String,
    done: bool,
    done_at: Option<String>,
    expected: model::Todo,
) -> Result<TodoTransition, String> {
    change_todo_status(
        &state,
        &id,
        &expected,
        todos::StatusChange::Completion { done, at: done_at.as_deref() },
    )
}

#[tauri::command]
pub fn list_backlog(
    state: State<AppState>,
    board_id: Option<String>,
    project_id: Option<String>,
) -> Result<Vec<model::Todo>, String> {
    todos::list_backlog(&*conn(&state)?, board_id.as_deref(), project_id.as_deref())
        .map_err(|e| e.to_string())
}

/// backlog 计数（B 前端新契约）：与 `list_backlog` 实际列表同源同条件（**含已完成**，
/// 不擅改既有口径）；项目过滤可空。
#[tauri::command]
pub fn get_backlog_count(
    state: State<AppState>,
    project_id: Option<String>,
) -> Result<i64, String> {
    todos::backlog_count(&*conn(&state)?, project_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn schedule_todo(
    state: State<AppState>,
    id: String,
    date: Option<String>,
    expected: model::Todo,
    allow_after_due: Option<bool>,
) -> Result<model::Todo, String> {
    let c = conn(&state)?;
    let (before, t) = todos::schedule_checked(&c.context(), &id, date.as_deref(), Some(&expected), allow_after_due.unwrap_or(false))
        .map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Todo { before: Some(&before), after: Some(&t) });
    Ok(t)
}

// ==================== 随手记 ====================

#[tauri::command]
pub fn list_calendar_note_dates(
    state: State<AppState>,
    from: String,
    to: String,
    project_id: Option<String>,
) -> Result<Vec<String>, String> {
    quick_notes::calendar_dates(&*conn(&state)?, &from, &to, project_id.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_notes_by_date(
    state: State<AppState>,
    date: String,
    project_id: Option<String>,
) -> Result<Vec<model::QuickNote>, String> {
    quick_notes::list_by_date_filtered(&*conn(&state)?, &date, project_id.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_quick_note(
    state: State<AppState>,
    date: String,
    content: String,
    board_id: Option<String>,
    project_id: Option<String>,
) -> Result<model::QuickNote, String> {
    let c = conn(&state)?;
    let n = quick_notes::create_in_project(&c.context(), &date, &content, board_id.as_deref(), project_id.as_deref())
        .map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Date(&n.date));
    Ok(n)
}

#[tauri::command]
pub fn update_quick_note(
    state: State<AppState>,
    id: String,
    content: String,
) -> Result<model::QuickNote, String> {
    let c = conn(&state)?;
    let n = quick_notes::update_content(&c.context(), &id, &content).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Date(&n.date));
    Ok(n)
}

#[tauri::command]
pub fn delete_quick_note(state: State<AppState>, id: String) -> Result<(), String> {
    let c = conn(&state)?;
    let note = quick_notes::delete_returning(&c.context(), &id).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Date(&note.date));
    Ok(())
}

/// 撤销删除（C1）：翻回 deleted 位；与 delete_quick_note 同口径联动导出
#[tauri::command]
pub fn restore_quick_note(state: State<AppState>, id: String) -> Result<model::QuickNote, String> {
    let c = conn(&state)?;
    let n = quick_notes::restore(&c.context(), &id).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Date(&n.date));
    Ok(n)
}

#[tauri::command]
pub fn search_notes(
    state: State<AppState>,
    keyword: Option<String>,
    board_id: Option<String>,
    from: Option<String>,
    to: Option<String>,
    project_id: Option<String>,
    note_id: Option<String>,
    page: Option<quick_notes::NotePage>,
) -> Result<Vec<model::QuickNote>, String> {
    quick_notes::search_page(
        &*conn(&state)?,
        keyword.as_deref(),
        board_id.as_deref(),
        from.as_deref(),
        to.as_deref(),
        project_id.as_deref(),
        note_id.as_deref(),
        page.as_ref(),
    )
    .map_err(|e| e.to_string())
}

// ==================== 待决定 ====================

/// 待决定列表；`keyword` 为可选的跨实体检索关键词（`title` / `context` / `resolution` 子串，E1）。
/// GUI 返回 `Vec<Decision>`（视图沿用数组；关键词检索的服务端上限 200 条，截断旗标只在 MCP 面下发）。
#[tauri::command]
pub fn list_decisions(state: State<AppState>, status: Option<String>, project_id: Option<String>, keyword: Option<String>) -> Result<Vec<model::Decision>, String> {
    decisions::list(&*conn(&state)?, status.as_deref(), project_id.as_deref(), keyword.as_deref())
        .map(|page| page.items)
        .map_err(|e| e.to_string())
}

/// 待决定分页返回（B 前端新契约）：参数与 `list_decisions` 完全一致，返回 `{items,truncated}`
/// ——真实超过 200 条时不再无声截断（旧 Vec 命令保留）。
#[tauri::command]
pub fn list_decisions_page(
    state: State<AppState>,
    status: Option<String>,
    project_id: Option<String>,
    keyword: Option<String>,
) -> Result<model::DecisionPage, String> {
    let page = decisions::list(
        &*conn(&state)?,
        status.as_deref(),
        project_id.as_deref(),
        keyword.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    Ok(model::DecisionPage { items: page.items, truncated: page.truncated })
}

#[tauri::command]
pub fn create_decision(
    state: State<AppState>,
    input: decisions::NewDecision,
) -> Result<model::Decision, String> {
    // V7 来源契约：GUI 新建缺省 manual（MCP 面通过 decisions::create 缺省 unknown）
    decisions::create_from_gui(&conn(&state)?.context(), &input).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn note_to_decision(state: State<AppState>, note_id: String) -> Result<model::Decision, String> {
    decisions::from_note(&conn(&state)?.context(), &note_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn resolve_decision(
    window: tauri::WebviewWindow,
    state: State<AppState>,
    id: String,
    resolution: Option<String>,
    spawn_todo: Option<bool>,
    todo_title: Option<String>,
    followup: Option<decisions::FollowupInput>,
    update: Option<decisions::FollowupUpdate>,
) -> Result<decisions::ResolvedDecision, String> {
    crate::desktop::require_main_window(&window)?;
    let c = conn(&state)?;
    let settling = update.is_none();
    let d = decisions::submit(
        &c.context(),
        &id,
        decisions::DecisionAction { resolution, spawn_todo, todo_title, followup, update },
        decisions::EntryPoint::MainWindow,
    )
    .map_err(|e| e.to_string())?;
    if let Some(date) = d.decision.decided_date.as_ref().filter(|_| settling) {
        refresh_reports(&c, ReportChange::Date(date));
    }
    Ok(d)
}

#[tauri::command]
pub fn drop_decision(
    state: State<AppState>,
    id: String,
    reason: String,
) -> Result<model::Decision, String> {
    let c = conn(&state)?;
    let d = decisions::drop_decision(&c.context(), &id, &reason).map_err(|e| e.to_string())?;
    if let Some(date) = &d.decided_date {
        refresh_reports(&c, ReportChange::Date(date));
    }
    Ok(d)
}

// ==================== 里程碑 ====================

#[tauri::command]
pub fn list_milestones(
    state: State<AppState>,
    board_id: Option<String>,
) -> Result<Vec<model::Milestone>, String> {
    milestones::list(&*conn(&state)?, board_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_milestone(
    state: State<AppState>,
    input: milestones::NewMilestone,
) -> Result<model::Milestone, String> {
    milestones::create(&conn(&state)?.context(), &input).map_err(|e| e.to_string())
}

/// 更新里程碑：标题 / 目标日 / 阶段（`phase` 省略 = 不改、空串 = 清除——同 `target_date` 哨兵，
/// V6/宏观里程碑视图 S1 扩参）。
#[tauri::command]
pub fn update_milestone(
    state: State<AppState>,
    id: String,
    title: Option<String>,
    target_date: Option<Option<String>>,
    phase: Option<Option<String>>,
) -> Result<model::Milestone, String> {
    milestones::update(
        &conn(&state)?.context(),
        &id,
        title.as_deref(),
        target_date.as_ref().map(|o| o.as_deref()),
        phase.as_ref().map(|o| o.as_deref()),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn complete_milestone(
    state: State<AppState>,
    id: String,
    done: bool,
) -> Result<model::Milestone, String> {
    let c = conn(&state)?;
    let (before, m) = milestones::set_done_with_previous(&c.context(), &id, done).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Milestone { before: Some(&before), after: Some(&m) });
    Ok(m)
}

#[tauri::command]
pub fn delete_milestone(state: State<AppState>, id: String) -> Result<(), String> {
    let c = conn(&state)?;
    let m = milestones::delete_returning(&c.context(), &id).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Milestone { before: Some(&m), after: None });
    Ok(())
}

/// 撤销删除（C1）：翻回 deleted 位
#[tauri::command]
pub fn restore_milestone(state: State<AppState>, id: String) -> Result<model::Milestone, String> {
    let c = conn(&state)?;
    let m = milestones::restore(&c.context(), &id).map_err(|e| e.to_string())?;
    refresh_reports(&c, ReportChange::Milestone { before: None, after: Some(&m) });
    Ok(m)
}

// ==================== 报告 ====================

#[tauri::command]
pub fn list_report_completions(
    state: State<AppState>,
    period_type: String,
    period_key: String,
) -> Result<Vec<model::Todo>, String> {
    report::list_completions(&*conn(&state)?, &period_type, &period_key).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_report(
    state: State<AppState>,
    period_type: String,
    period_key: String,
) -> Result<model::Report, String> {
    report::get_report(&*conn(&state)?, &period_type, &period_key).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn append_report_section(
    state: State<AppState>,
    period_type: String,
    period_key: String,
    content: String,
) -> Result<model::ReportSection, String> {
    append_report_section_impl(&*conn(&state)?, &period_type, &period_key, &content)
        .map_err(|e| e.to_string())
}

/// 桌面与 MCP 的报告分节共用同一导出策略，失败记录日志。
fn append_report_section_impl(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
    content: &str,
) -> anyhow::Result<model::ReportSection> {
    let s = report::append_section(&db::context(conn), period_type, period_key, content, "human")?;
    refresh_reports(conn, ReportChange::Section(period_type, period_key));
    Ok(s)
}

#[tauri::command]
pub fn get_day_bundle(state: State<AppState>, date: String) -> Result<model::DayBundle, String> {
    report::get_day(&*conn(&state)?, &date).map_err(|e| e.to_string())
}

// ==================== 全景 ====================

#[tauri::command]
pub fn get_event_stream(state: State<AppState>, days: Option<i64>) -> Result<Vec<model::DayEvents>, String> {
    event_stream::events(&conn(&state)?.context(), days.unwrap_or(7)).map_err(|e| e.to_string())
}

/// 全景摘要；`project_id` 生效时「悬而未决」只含该项目——与待决定列表 / 红点、
/// MCP `list_decisions` 同口径（同一 `decisions::list(pending, project_id)` 调用）。
#[tauri::command]
pub fn get_pano_summary(
    state: State<AppState>,
    project_id: Option<String>,
) -> Result<model::PanoSummary, String> {
    event_stream::pano_summary(&conn(&state)?.context(), project_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_pano_gantt(
    state: State<AppState>,
    project_id: Option<String>,
) -> Result<model::PanoGantt, String> {
    event_stream::pano_gantt(&conn(&state)?.context(), project_id.as_deref()).map_err(|e| e.to_string())
}

/// 全景宏观里程碑（第三模式 `macro`，D2 S1）：方向（板块）泳道 × 里程碑节点；无参——
/// 窗口策略内置（默认 12 月档），**不消费项目过滤**（全量口径）。
#[tauri::command]
pub fn get_pano_macro(state: State<AppState>) -> Result<model::PanoMacro, String> {
    event_stream::pano_macro(&conn(&state)?.context()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_upcoming(state: State<AppState>, days: Option<i64>) -> Result<Vec<model::Todo>, String> {
    todos::list_upcoming(&conn(&state)?.context(), days.unwrap_or(7)).map_err(|e| e.to_string())
}

// ==================== 导出 / 设置 ====================

#[tauri::command]
pub fn export_report(
    state: State<AppState>,
    period_type: String,
    period_key: String,
) -> Result<String, String> {
    let c = conn(&state)?;
    let p = markdown::export_period(&c, &period_type, &period_key).map_err(|e| e.to_string())?;
    Ok(p.to_string_lossy().to_string())
}

#[tauri::command]
pub fn export_today(state: State<AppState>) -> Result<Vec<String>, String> {
    let c = conn(&state)?;
    let paths = markdown::export_chain_for_date(&c, &db::today()).map_err(|e| e.to_string())?;
    Ok(paths.iter().map(|p| p.to_string_lossy().to_string()).collect())
}

/// 全量 JSON 导出：全部业务表（含软删除行）落一个带时间戳的 JSON 到导出目录/json/，
/// 返回文件路径；设置页「导出全部数据」按钮入口
#[tauri::command]
pub async fn export_all_json(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String, String> {
    crate::desktop::require_main_window(&window)?;
    let db_path = state.db_path.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        crate::export::json::export_all_snapshot(&db_path, None)
            .map(|p| p.to_string_lossy().to_string())
    })
    .await;
    joined.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

// Tauri 调用仅限主窗口。下载只接收确认时看到的版本和文件名，不接收 URL 或落盘目录。
#[tauri::command]
pub async fn get_update_status(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<crate::updater::Status, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::status(state.db_path.clone(), None).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_update_auto_check(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<crate::updater::Status, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::status(state.db_path.clone(), Some(enabled)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn check_for_updates(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::updater::Status, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::check(&app, state.db_path.clone(), true).await
        .map_err(|e| e.to_string())?.ok_or_else(|| "请稍后再检查更新".into())
}

#[tauri::command]
pub async fn download_desktop_update(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    version: String,
    file_name: String,
) -> Result<crate::updater::Saved, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::download(state.db_path.clone(), None, version, file_name, true).await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn download_plugin_update(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    plugin_id: String,
    version: String,
    file_name: String,
) -> Result<crate::updater::Saved, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::download(state.db_path.clone(), Some(plugin_id), version, file_name, false).await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn install_plugin_update(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    request: serde_json::Value,
) -> Result<serde_json::Value, String> {
    crate::desktop::require_main_window(&window)?;
    crate::updater::window_operation(state.db_path.clone(), request).await
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub fn get_setting(state: State<AppState>, key: String) -> Result<Option<String>, String> {
    let c = conn(&state)?;
    settings::get(&c, &key).map_err(|e| e.to_string())
}

/// V7 迁移报告只读出口（GUI 普通用户可见；不开 MCP settings 全读面）。
/// 不存在 / 空值 → `{}`；存在 → `{normalized:[{todo_id,raw,canonical}], normalized_count, issues:[{todo_id,raw}]}`。
fn migration_report_value(conn: &Connection) -> anyhow::Result<serde_json::Value> {
    match settings::get(conn, "migration.v7_report")? {
        Some(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .map_err(|e| anyhow::anyhow!("migration.v7_report 不是合法 JSON：{e}")),
        _ => Ok(serde_json::json!({})),
    }
}

#[tauri::command]
pub fn get_migration_report(state: State<AppState>) -> Result<serde_json::Value, String> {
    migration_report_value(&*conn(&state)?).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_setting(state: State<AppState>, key: String, value: String) -> Result<(), String> {
    if key == "ui.launch" {
        return crate::startup::set_mode(&value).map_err(|e| e.to_string());
    }
    let c = conn(&state)?;
    // 写面收口：键白名单 + 校验器在 domain/settings.rs 注册表
    settings::set(&c, &key, &value).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_export_dir(state: State<AppState>) -> Result<String, String> {
    let c = conn(&state)?;
    Ok(markdown::export_root(&c).to_string_lossy().to_string())
}

#[tauri::command]
pub fn set_export_dir(state: State<AppState>, dir: String) -> Result<(), String> {
    if dir.trim().is_empty() {
        return Err("导出目录不能为空".into());
    }
    set_setting(state, "export_dir".into(), dir)
}

/// 兼容旧 GUI 的“立即备份”：显式完整备份到 DB 旁 backups/<uuid>.json；
/// 新 UI 使用 backup_commands；旧入口保留 String 返回形态，但不再走仅 SQLite 的 C7 滚动备份。
#[tauri::command]
pub async fn backup_now(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String, String> {
    crate::desktop::require_main_window(&window)?;
    let db_path = state.db_path.clone();
    let joined = tauri::async_runtime::spawn_blocking(move || {
        let dir = db::backup::backup_dir(&db_path);
        std::fs::create_dir_all(&dir)?;
        let destination = dir.join(format!("{}.json", db::new_id()));
        crate::backup::create_backup(
            &db_path,
            &destination,
            "full",
            "gui-backup-legacy",
            std::time::Duration::from_secs(300),
            None,
        )
        .map(|created| created.path)
    })
    .await;
    joined.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

#[tauri::command]
pub fn seed_demo(state: State<AppState>) -> Result<usize, String> {
    let c = conn(&state)?;
    db::seed::seed_demo_data(&c).map_err(|e| e.to_string())
}

// ==================== 项目 ====================

#[tauri::command]
pub fn list_projects(
    state: State<AppState>,
    include_archived: Option<bool>,
) -> Result<Vec<model::Project>, String> {
    projects::list(&*conn(&state)?, include_archived.unwrap_or(false)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_project(
    state: State<AppState>,
    name: String,
    color: String,
    description: Option<String>,
) -> Result<model::Project, String> {
    projects::create(&conn(&state)?.context(), &name, &color, description.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_project(
    state: State<AppState>,
    id: String,
    name: Option<String>,
    color: Option<String>,
    description: Option<String>,
    expected: model::Project,
) -> Result<model::Project, String> {
    projects::update_checked(
        &conn(&state)?.context(),
        &id,
        name.as_deref(),
        color.as_deref(),
        description.as_deref(),
        Some(&expected),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn archive_project(state: State<AppState>, id: String, archived: bool) -> Result<model::Project, String> {
    projects::set_archived(&conn(&state)?.context(), &id, archived).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_project(state: State<AppState>, id: String) -> Result<(), String> {
    projects::delete(&conn(&state)?.context(), &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reorder_projects(state: State<AppState>, ids: Vec<String>) -> Result<(), String> {
    projects::reorder(&conn(&state)?.context(), &ids).map_err(|e| e.to_string())
}

// 仅供迁移兼容性测试准备旧派发记录。生产 GUI 不创建、执行或取消这些历史请求。
#[cfg(test)]
fn dispatch_task_impl(conn: &Connection, todo_id: &str) -> anyhow::Result<model::AgentTask> {
    let t = todos::get(conn, todo_id)?;
    let agent_id = t
        .assigned_agent_id
        .clone()
        .ok_or_else(|| validation("该待办未指派 agent，无法派发"))?;
    let agent = agents::get(conn, &agent_id)?;
    let prompt = agent_dispatch::build_dispatch_prompt(conn, &t, &agent);
    let req = crate::pi::dispatch::DispatchRequest {
        agent_id,
        prompt,
        todo_id: Some(todo_id.to_string()),
        source_session_id: t.session_id.clone(),
        project_id: None,
        scopes: vec![],
    };
    crate::pi::dispatch::request_approval(conn, &req, crate::pi::dispatch::SOURCE_GUI)
        .map(|(task, _)| task)
}
#[cfg(test)]
fn dispatch_adhoc_impl(
    conn: &Connection,
    agent_id: &str,
    prompt: &str,
) -> anyhow::Result<model::AgentTask> {
    let req = crate::pi::dispatch::DispatchRequest {
        agent_id: agent_id.to_string(),
        prompt: prompt.to_string(),
        todo_id: None,
        source_session_id: None,
        project_id: None,
        scopes: vec![],
    };
    crate::pi::dispatch::request_approval(conn, &req, crate::pi::dispatch::SOURCE_GUI)
        .map(|(task, _)| task)
}
// ==================== 插件（P2 加载器：只读面） ====================
//
// 本地插件目录扫描（默认 文档/个人工作台/plugins，settings `plugins.dir` 可覆盖），
// 无远程加载；入口 HTML 由前端注入 sandbox iframe（srcdoc）渲染。两个命令均只读、
// 不联动导出。demo 插件种子在 lib.rs setup（plugins::ensure_seeded）。

/// 已发现插件清单：清单缺失/非法的插件以 `error` 字段带回（不进前端导航）。
#[tauri::command]
pub fn list_plugins(state: State<AppState>) -> Result<Vec<model::PluginInfo>, String> {
    plugins::list(&*conn(&state)?).map_err(|e| e.to_string())
}

/// 无扩展时读取静态 HTML。已授权视图仅可调用声明过的只读接口。
#[tauri::command]
pub async fn read_plugin_entry(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    expected: Option<String>,
) -> Result<String, String> {
    crate::desktop::require_main_window(&window)?;
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::mcp::extensions::desktop_entry(db_path, &id, expected.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "插件视图中断，请重新加载".to_owned())?
}

/// 已授权扩展的本机配置，仅接受主窗口直接提交的表单。
#[tauri::command]
pub async fn plugin_settings(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    expected: String,
    revision: Option<String>,
    request: serde_json::Value,
) -> Result<serde_json::Value, String> {
    crate::desktop::require_main_window(&window)?;
    let db = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::mcp::extensions::configure(db, &id, &expected, revision, request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "插件设置中断，请重新加载".to_owned())?
}

/// 只读取可选扩展的申请内容。主窗口在用户做决定前展示原文和权限。
#[tauri::command]
pub fn inspect_plugin_extension(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::mcp::extensions::Preview, String> {
    crate::desktop::require_main_window(&window)?;
    crate::mcp::extensions::inspect(&*conn(&state)?, &state.db_path, &id)
        .map_err(|e| e.to_string())
}

/// 启用必须与主窗口刚才展示的内容完全一致。MCP 只能提交待本人确认的请求。
#[tauri::command]
pub fn set_plugin_extension(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    expected: String,
    enabled: bool,
) -> Result<(), String> {
    crate::desktop::require_main_window(&window)?;
    crate::mcp::extensions::set_enabled(&*conn(&state)?, &state.db_path, &id, &expected, enabled)
        .map_err(|e| e.to_string())?;
    use tauri::Emitter;
    let _ = window.emit("workbench:updates", ());
    Ok(())
}

/// Shell/Explorer 边界转换：`std::fs::canonicalize` 在 Windows 返回
/// `\\?\F:\...`（本地）或 `\\?\UNC\server\share\...`（UNC），资源管理器不认
/// verbatim 前缀。仅在交给 Shell 前去掉该前缀；其他 verbatim 命名空间、相对路径、
/// 非 Unicode 路径一律拒绝，不做 lossy 转换。调用方只能传 `plugins::open_root`
/// 已校验为目录的路径。
#[cfg(windows)]
fn shell_path_without_verbatim(raw: &str) -> Result<String, String> {
    let local_or_unc = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        if rest.split('\\').filter(|s| !s.is_empty()).count() < 2 {
            return Err(format!("非法 UNC 插件目录：{raw}"));
        }
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
        {
            return Err(format!("拒绝打开非本地/UNC verbatim 路径：{raw}"));
        }
        rest.to_string()
    } else if raw.starts_with(r"\\") {
        if raw[2..].split('\\').filter(|s| !s.is_empty()).count() < 2 {
            return Err(format!("非法 UNC 插件目录：{raw}"));
        }
        raw.to_string()
    } else {
        let bytes = raw.as_bytes();
        if bytes.len() < 3
            || !bytes[0].is_ascii_alphabetic()
            || bytes[1] != b':'
            || !matches!(bytes[2], b'\\' | b'/')
        {
            return Err(format!("拒绝打开非绝对 Windows 本地/UNC 路径：{raw}"));
        }
        raw.to_string()
    };
    if local_or_unc.starts_with(r"\\?\") {
        return Err(format!("Shell 路径仍含 verbatim 前缀：{local_or_unc}"));
    }
    Ok(local_or_unc)
}

#[cfg(windows)]
pub(crate) fn shell_open_path(path: &Path) -> Result<String, String> {
    if !path.is_dir() {
        return Err(format!("插件目录不存在或不是目录：{}", path.display()));
    }
    let raw = path
        .to_str()
        .ok_or_else(|| "插件目录路径包含非 Unicode 字符，拒绝 lossy 转换".to_string())?;
    let converted = shell_path_without_verbatim(raw)?;
    // Explorer 的普通 Win32 路径会重新解释尾点/尾空格；这类目录只能经
    // verbatim 访问，去掉前缀后无法保证仍打开同一目录，直接拒绝。
    let converted_path = Path::new(&converted);
    if converted_path.components().any(|c| match c {
        std::path::Component::Normal(s) => s
            .to_str()
            .map(|s| s.ends_with('.') || s.ends_with(' '))
            .unwrap_or(true),
        _ => false,
    }) {
        return Err(format!("插件目录含 Shell 无法稳定表示的尾点/尾空格：{raw}"));
    }
    // 不能只相信字符串去掉前缀：canonicalize 后再比较实际目录身份。
    let resolved = converted_path
        .canonicalize()
        .map_err(|e| format!("Shell 路径无法重新解析 {converted}: {e}"))?;
    if resolved != path {
        return Err(format!(
            "Shell 路径转换后指向不同目录：原={} 转后={}",
            path.display(),
            resolved.display()
        ));
    }
    Ok(converted)
}

#[cfg(not(windows))]
pub(crate) fn shell_open_path(path: &Path) -> Result<String, String> {
    if !path.is_dir() {
        return Err(format!("插件目录不存在或不是目录：{}", path.display()));
    }
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| "插件目录路径包含非 Unicode 字符，拒绝 lossy 转换".to_string())
}

/// 打开**当前实际插件根**（B 前端新契约，2026-10-21）：路径解析与 `list_plugins` 同源
/// （`plugins::plugins_root` → settings `plugins.dir` + 统一数据根），再 canonicalize 校验
/// 为已存在目录；GUI 不提供 MCP 任意路径打开能力。
#[tauri::command]
#[allow(deprecated)]
pub fn open_plugins_dir(
    app: tauri::AppHandle,
    state: State<AppState>,
) -> Result<(), String> {
    let root = plugins::open_root(&*conn(&state)?).map_err(|e| e.to_string())?;
    let path = shell_open_path(&root)?;
    tauri_plugin_shell::ShellExt::shell(&app)
        .open(path, None)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::agents::NewAgent;

    fn setup() -> (Connection, String, String) {
        let conn = db::test_conn();
        let ctx = db::context(&conn);
        let board = boards::create(&ctx, "开发", "#5b8def").unwrap();
        // 项目行是固件（dispatch_prompt 测试经 projects::list 重新取回，见该用例），句柄本身不用
        let _project = projects::create(&ctx, "星屑旅人", "#e8833a", None).unwrap();
        let agent = agents::create(
            &conn,
            &NewAgent {
                name: "Kimi".into(),
                kind: "pi".into(),
                config_json: Some(
                    serde_json::json!({
                        "provider": "deepseek",
                        "model": "deepseek-flash",
                        "base_url": "https://api.deepseek.com/v1",
                        "role": "你是工作台开发助手"
                    })
                    .to_string(),
                ),
                enabled: Some(true),
            },
        )
        .unwrap();
        (conn, board.id, agent.id)
    }

    fn new_todo(conn: &Connection, board_id: &str, project_id: Option<&str>) -> model::Todo {
        todos::create(
            &db::context(conn),
            &todos::NewTodo {
                title: "修复存档 bug".into(),
                note: Some("读档时道具数量翻倍".into()),
                board_id: Some(board_id.into()),
                project_id: project_id.map(Into::into),
                due_date: Some("2026-10-20".into()),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn dispatch_requires_assigned_enabled_agent() {
        let (conn, board_id, agent_id) = setup();
        let t = new_todo(&conn, &board_id, None);
        // 未指派 → 拒绝
        let err = dispatch_task_impl(&conn, &t.id).unwrap_err().to_string();
        assert!(err.contains("未指派"), "{err}");
        // 指派后停用 agent → 派发拒绝且不产生任务；停用状态下也不允许新指派
        todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();
        agents::set_enabled(&conn, &agent_id, false).unwrap();
        let err = dispatch_task_impl(&conn, &t.id).unwrap_err().to_string();
        assert!(err.contains("已停用"), "{err}");
        assert!(todos::assign_agent(&conn, &t.id, Some(&agent_id)).is_err());
        assert_eq!(agent_tasks::list(&conn, None, None).unwrap().len(), 0);
        // 重新启用后指派成功
        agents::set_enabled(&conn, &agent_id, true).unwrap();
        let t = todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();
        assert_eq!(t.assigned_agent_id.as_deref(), Some(agent_id.as_str()));
    }

    #[test]
    fn dispatch_prompt_snapshot_shape() {
        let (conn, board_id, agent_id) = setup();
        let project = projects::list(&conn, false).unwrap().pop().unwrap();
        let t = new_todo(&conn, &board_id, Some(&project.id));
        todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();

        let task = dispatch_task_impl(&conn, &t.id).unwrap();
        assert_eq!(task.status, "awaiting_approval");
        assert_eq!(task.todo_id.as_deref(), Some(t.id.as_str()));
        assert_eq!(task.agent_id, agent_id);
        let p = &task.prompt;
        // role 前缀（config_json.role）
        assert!(p.starts_with("【角色】\n你是工作台开发助手\n\n"), "{p}");
        // 标题 / 备注 / 上下文 / 工作约定
        assert!(p.contains("【任务】\n修复存档 bug"), "{p}");
        assert!(p.contains("【备注】\n读档时道具数量翻倍"), "{p}");
        assert!(p.contains("· 板块：开发"), "{p}");
        assert!(p.contains("· 项目：星屑旅人"), "{p}");
        assert!(p.contains("· 截止：2026-10-20"), "{p}");
        assert!(p.contains("【工作约定】"), "{p}");
        assert!(p.contains("不要提交 task.md 本身"), "{p}");
        assert!(p.contains("worktree"), "{p}");
    }

    #[test]
    fn dispatch_rejects_duplicate_until_cancelled() {
        let (conn, board_id, agent_id) = setup();
        let t = new_todo(&conn, &board_id, None);
        todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();
        let first = dispatch_task_impl(&conn, &t.id).unwrap();
        // 同 todo 已有 awaiting_approval → 拒绝重复请求（R2）
        let err = dispatch_task_impl(&conn, &t.id).unwrap_err().to_string();
        assert!(err.contains("等待审批"), "{err}");
        // 取消后可再次派发（同一 todo 生命周期内允许重发）
        let outcome = crate::pi::cancel::cancel_task(&conn, &first.id, "测试取消").unwrap();
        assert_eq!(outcome.terminal_status, "cancelled");
        let second = dispatch_task_impl(&conn, &t.id).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(agent_tasks::list(&conn, None, Some(&t.id)).unwrap().len(), 2);
    }

    #[test]
    fn adhoc_dispatch_validation() {
        let (conn, _board_id, agent_id) = setup();
        // 空 prompt 拒绝（领域层校验）
        assert!(dispatch_adhoc_impl(&conn, &agent_id, "   ").is_err());
        let task = dispatch_adhoc_impl(&conn, &agent_id, "总结一下本周进展").unwrap();
        assert!(task.todo_id.is_none());
        assert_eq!(task.prompt, "总结一下本周进展");
        // 停用 agent 拒绝
        agents::set_enabled(&conn, &agent_id, false).unwrap();
        assert!(dispatch_adhoc_impl(&conn, &agent_id, "x").is_err());
        // 不存在 agent 拒绝
        assert!(dispatch_adhoc_impl(&conn, "no-such", "x").is_err());
    }

    #[test]
    fn board_moves_never_dispatch_for_existing_assignment() {
        let (conn, board_id, agent_id) = setup();
        let t = new_todo(&conn, &board_id, None);
        todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();
        for state in ["doing", "todo", "doing", "done"] {
            let (_, changed) = todos::transition_checked(
                &db::context(&conn), &t.id, &todos::get(&conn, &t.id).unwrap(), todos::StatusChange::Column(state),
            ).unwrap();
            assert_eq!(changed.status, state);
            assert_eq!(changed.assigned_agent_id.as_deref(), Some(agent_id.as_str()));
        }
        assert!(agent_tasks::list(&conn, None, Some(&t.id)).unwrap().is_empty());
    }

    #[test]
    fn board_moves_leave_legacy_requests_untouched() {
        let (conn, board_id, agent_id) = setup();
        let t = new_todo(&conn, &board_id, None);
        todos::assign_agent(&conn, &t.id, Some(&agent_id)).unwrap();
        let legacy = dispatch_task_impl(&conn, &t.id).unwrap();
        for state in ["doing", "todo", "done"] {
            todos::transition_checked(
                &db::context(&conn), &t.id, &todos::get(&conn, &t.id).unwrap(), todos::StatusChange::Column(state),
            ).unwrap();
            let tasks = agent_tasks::list(&conn, None, Some(&t.id)).unwrap();
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].id, legacy.id);
            assert_eq!(tasks[0].status, "awaiting_approval");
        }
    }

    /// GUI append_report_section 全周期联动导出（对齐 MCP
    /// write_report_section）——day 走既有日/周/月三文件链路；其余周期按 period_key
    /// 直接导出本周期文件（改造前周/月/季/年 B 层写入不落盘）。
    #[test]
    fn append_report_section_exports_all_periods() {
        let conn = db::test_conn();
        let tmp = tempfile::TempDir::new().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            rusqlite::params![tmp.path().join("exports").display().to_string()],
        )
        .unwrap();
        let reports = tmp.path().join("exports").join("reports");

        append_report_section_impl(&conn, "week", "2026-W42", "本周总结").unwrap();
        assert!(reports.join("weekly").join("2026-W42.md").exists(), "周报应联动导出");
        append_report_section_impl(&conn, "month", "2026-10", "月度总结").unwrap();
        assert!(reports.join("monthly").join("2026-10.md").exists(), "月报应联动导出");
        append_report_section_impl(&conn, "quarter", "2026-Q4", "季度总结").unwrap();
        assert!(reports.join("quarterly").join("2026-Q4.md").exists(), "季报应联动导出");
        append_report_section_impl(&conn, "year", "2026", "年度总结").unwrap();
        assert!(reports.join("yearly").join("2026.md").exists(), "年报应联动导出");

        // day：既有日/周/月三文件链路不变
        append_report_section_impl(&conn, "day", "2026-10-15", "今日总结").unwrap();
        assert!(reports.join("daily").join("2026-10-15.md").exists());
        assert!(reports.join("monthly").join("2026-10.md").exists());
        let wk = crate::domain::period::key_of(
            crate::domain::period::WEEK,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 15).unwrap(),
        )
        .unwrap();
        assert!(reports.join("weekly").join(format!("{wk}.md")).exists(), "该日所在周文件应导出");

        // 导出文件确含 B 层内容（追写与导出同链路）
        let md = std::fs::read_to_string(reports.join("quarterly").join("2026-Q4.md")).unwrap();
        assert!(md.contains("季度总结"), "导出应含 B 层内容");
    }

    /// V7 报告只读出口：不存在 / 空串 → `{}`；合法 JSON 原样可读；损坏 JSON 明确报错。
    #[test]
    fn migration_report_readonly_shape() {
        let conn = db::test_conn();
        conn.execute("DELETE FROM settings WHERE key='migration.v7_report'", [])
            .unwrap();
        assert_eq!(migration_report_value(&conn).unwrap(), serde_json::json!({}));
        let raw = serde_json::json!({
            "normalized": [{"todo_id":"t-1","raw":"2026/1/5","canonical":"2026-01-05 12:00:00"}],
            "normalized_count": 1,
            "issues": [{"todo_id":"t-2","raw":"昨天下午"}]
        });
        settings::set_internal(&conn, "migration.v7_report", &raw.to_string()).unwrap();
        assert_eq!(migration_report_value(&conn).unwrap(), raw);
        settings::set_internal(&conn, "migration.v7_report", "{bad").unwrap();
        assert!(migration_report_value(&conn).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn plugin_shell_path_strips_only_verbatim_local_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        let canonical = plugins.canonicalize().unwrap();
        let shell = shell_open_path(&canonical).unwrap();
        assert!(!shell.starts_with(r"\\?\"), "Shell 边界不得保留 verbatim: {shell}");
        assert!(Path::new(&shell).is_dir());
        assert_eq!(Path::new(&shell).canonicalize().unwrap(), canonical);
    }

    #[cfg(windows)]
    #[test]
    fn plugin_shell_path_preserves_a_real_chinese_space_path() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins = tmp.path().join("插件 目录");
        std::fs::create_dir_all(&plugins).unwrap();
        let canonical = plugins.canonicalize().unwrap();
        let shell = shell_open_path(&canonical).unwrap();
        let resolved = Path::new(&shell).canonicalize().unwrap();
        assert_eq!(resolved, canonical, "去掉 verbatim 后必须仍是同一实际目录");
        assert!(shell.contains("插件 目录"));
    }

    #[cfg(windows)]
    #[test]
    fn plugin_shell_path_rejects_verbatim_trailing_dot_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("plugins.");
        let verbatim = PathBuf::from(format!(r"\\?\{}", base.display()));
        std::fs::create_dir(&verbatim).expect("Windows verbatim trailing-dot dir");
        let canonical = verbatim.canonicalize().unwrap();
        assert!(
            canonical.to_string_lossy().ends_with('.'),
            "platform must retain verbatim trailing dot for this boundary test: {canonical:?}"
        );
        let err = shell_open_path(&canonical).unwrap_err();
        assert!(err.contains("尾点") || err.contains("不同目录"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn plugin_shell_path_converts_unc_and_rejects_nonlocal_verbatim() {
        assert_eq!(
            shell_path_without_verbatim(r"\\?\UNC\server\share\个人工作台\plugins").unwrap(),
            r"\\server\share\个人工作台\plugins"
        );
        assert_eq!(
            shell_path_without_verbatim(r"\\server\share\个人工作台\plugins").unwrap(),
            r"\\server\share\个人工作台\plugins"
        );
        assert!(shell_path_without_verbatim(r"\\server").is_err());
        assert!(shell_path_without_verbatim(r"\\?\Volume{00000000-0000-0000-0000-000000000000}\plugins").is_err());
        assert!(shell_path_without_verbatim(r"\\?\GLOBALROOT\Device\HarddiskVolume1").is_err());
        assert!(shell_path_without_verbatim(r"relative\plugins").is_err());
        assert!(shell_path_without_verbatim(r"\\").is_err());
    }
}
