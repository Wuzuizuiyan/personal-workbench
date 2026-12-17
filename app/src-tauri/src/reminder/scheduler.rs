//! DDL 提醒调度：GUI 常驻进程内 60s interval 驱动。
//! - 到期提醒：due_date = 今天且未完成 → 每条当天只提醒一次（reminder_log 去重）
//! - 逾期提醒：今天到期项过当天 overdue_hour（默认 21:00）后再提醒一次；旧逾期（due < 今天）
//!   当天首次检查即提醒一次——旧逾期不再静默消失
//! - 顺带：每日 23:50 兜底导出当日 Markdown 链路

use crate::db;
use crate::domain::todos;
use crate::export::markdown;
use crate::log_line;
use chrono::Timelike;
use std::path::PathBuf;
use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

fn overdue_hour(conn: &rusqlite::Connection) -> u32 {
    crate::domain::settings::get(conn, "overdue_hour")
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(21)
}

fn already_sent(
    conn: &rusqlite::Connection,
    todo_id: &str,
    date: &str,
    kind: &str,
) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM reminder_log WHERE todo_id=?1 AND remind_date=?2 AND kind=?3",
        rusqlite::params![todo_id, date, kind],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

fn mark_sent(conn: &rusqlite::Connection, todo_id: &str, date: &str, kind: &str) {
    let _ = conn.execute(
        "INSERT OR IGNORE INTO reminder_log (id, todo_id, remind_date, kind, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![db::new_id(), todo_id, date, kind, db::now_ts()],
    );
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show()
    {
        log_line(&format!("[reminder] 通知发送失败: {e}"));
    }
}

fn check(app: &AppHandle, db_path: &PathBuf) {
    let conn = match db::connect(db_path) {
        Ok(c) => c,
        Err(e) => {
            log_line(&format!("[reminder] 打开数据库失败: {e:#}"));
            return;
        }
    };
    let today = db::today();
    let now = chrono::Local::now();
    let hour = now.hour();

    // 到期 + 逾期提醒（设计约定：取数 = 全部 due ≤ today 且未完成——
    // 旧逾期不再静默消失；每条每天去重一次的机制保留）
    if let Ok(dues) = todos::list_due_up_to(&conn, &today) {
        // overdue_hour 与循环无关（settings 读一次即可），提到循环外避免逐条重复查询
        let overdue_after = overdue_hour(&conn);
        for t in &dues {
            let due_today = t.due_date.as_deref() == Some(today.as_str());
            // 到期提醒：仅「今天到期」的项（「今日 DDL」语义）
            if due_today && !already_sent(&conn, &t.id, &today, "due") {
                notify(app, "今日 DDL", &t.title);
                mark_sent(&conn, &t.id, &today, "due");
            }
            // 逾期提醒：今天到期项过 overdue_hour 后提醒；旧逾期项当天首次检查即提醒
            // （已经逾期，不必等 overdue_hour）
            let overdue_now = if due_today { hour >= overdue_after } else { true };
            if overdue_now && !already_sent(&conn, &t.id, &today, "overdue") {
                let body = if due_today {
                    format!("今天快结束了，还未完成：{}", t.title)
                } else {
                    format!(
                        "逾期未完成：{}（DDL {}）",
                        t.title,
                        t.due_date.as_deref().unwrap_or("?")
                    )
                };
                notify(app, "DDL 已逾期", &body);
                mark_sent(&conn, &t.id, &today, "overdue");
            }
        }
    }

    // 每日 23:50-23:59 兜底导出
    if hour == 23 && now.minute() >= 50 {
        if !already_sent(&conn, "-", &today, "exported") {
            match markdown::export_chain_for_date(&conn, &today) {
                Ok(paths) => {
                    log_line(&format!("[reminder] 每日导出完成: {} 个文件", paths.len()));
                    mark_sent(&conn, "-", &today, "exported");
                }
                Err(e) => log_line(&format!("[reminder] 每日导出失败: {e:#}")),
            }
        }
    }
}

pub fn start(app: AppHandle, db_path: PathBuf) {
    tauri::async_runtime::spawn(async move {
        // 启动即检查一次（开机时当天 DDL 立即提醒），随后每 60s
        check(&app, &db_path);
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            interval.tick().await;
            check(&app, &db_path);
        }
    });
}
