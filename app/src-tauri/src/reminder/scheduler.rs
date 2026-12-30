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
use notify_rust::Notification;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

fn overdue_hour(conn: &rusqlite::Connection) -> anyhow::Result<u32> {
    Ok(crate::domain::settings::get(conn, "overdue_hour")?
        .and_then(|v| v.parse().ok())
        .unwrap_or(21))
}

fn deliver_once(
    conn: &rusqlite::Connection,
    todo_id: &str,
    date: &str,
    kind: &str,
    send: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let sent: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reminder_log WHERE todo_id=?1 AND remind_date=?2 AND kind=?3)",
        rusqlite::params![todo_id, date, kind],
        |r| r.get(0),
    )?;
    if sent {
        return Ok(());
    }
    send()?;
    // 仅重试去重记录的原子插入，不重放本轮已经发出的通知。
    workbench_core::db::retry_locked(|| {
        conn.execute(
            "INSERT INTO reminder_log (id, todo_id, remind_date, kind, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(todo_id, remind_date, kind) DO NOTHING",
            rusqlite::params![db::new_id(), todo_id, date, kind, db::now_ts()],
        )?;
        Ok(())
    })
}

// 插件的 show 只确认任务已派发。直接等待 notify-rust 的 WinRT / D-Bus 发送结果。
// 整轮在同一个阻塞任务里串行执行，连接不跨 await，发送期间不持有写事务。
async fn run_check(
    db_path: PathBuf,
    _identifier: String,
    now: chrono::NaiveDateTime,
    show: impl Fn(&Notification) -> notify_rust::error::Result<()> + Send + 'static,
) -> Result<bool, tokio::task::JoinError> {
    tokio::task::spawn_blocking(move || {
        check(&db_path, now, |title, body| {
            let mut notification = Notification::new();
            notification.summary(title).body(body).auto_icon();
            #[cfg(windows)]
            {
                // 和 Tauri 插件一致，开发目录使用后端默认 ID，安装版使用注册的应用 ID。
                let exe = tauri::utils::platform::current_exe()?;
                if !exe.parent().is_some_and(|dir| {
                    dir.ends_with("target/debug") || dir.ends_with("target/release")
                }) {
                    notification.app_id(&_identifier);
                }
            }
            show(&notification)?;
            Ok(())
        })
    })
    .await
}

fn check(
    db_path: &Path,
    now: chrono::NaiveDateTime,
    notify: impl Fn(&str, &str) -> anyhow::Result<()>,
) -> bool {
    let conn = match db::connect(db_path) {
        Ok(c) => c,
        Err(e) => {
            log_line(&format!("[reminder] 打开数据库失败: {e:#}"));
            return false;
        }
    };
    let today = now.format("%Y-%m-%d").to_string();
    let hour = now.hour();

    // 到期 + 逾期提醒（设计约定：取数 = 全部 due ≤ today 且未完成——
    // 旧逾期不再静默消失；每条每天去重一次的机制保留）
    let query =
        todos::list_due_up_to(&conn, &today).and_then(|dues| Ok((dues, overdue_hour(&conn)?)));
    match query {
        Err(e) => log_line(&format!("[reminder] 读取提醒失败，下轮重试: {e:#}")),
        Ok((dues, overdue_after)) => {
            for t in &dues {
                let deliver = |kind, title, body: &str| {
                    if let Err(e) = deliver_once(&conn, &t.id, &today, kind, || notify(title, body))
                    {
                        log_line(&format!(
                            "[reminder] {kind} 通知或记录失败，下轮重试: {e:#}"
                        ));
                    }
                };
                let due_today = t.due_date.as_deref() == Some(today.as_str());
                // 到期提醒：仅「今天到期」的项（「今日 DDL」语义）
                if due_today {
                    deliver("due", "今日 DDL", &t.title);
                }
                // 逾期提醒：今天到期项过 overdue_hour 后提醒；旧逾期项当天首次检查即提醒
                // （已经逾期，不必等 overdue_hour）
                let overdue_now = if due_today {
                    hour >= overdue_after
                } else {
                    true
                };
                if overdue_now {
                    let body = if due_today {
                        format!("今天快结束了，还未完成：{}", t.title)
                    } else {
                        format!(
                            "逾期未完成：{}（DDL {}）",
                            t.title,
                            t.due_date.as_deref().unwrap_or("?")
                        )
                    };
                    deliver("overdue", "DDL 已逾期", &body);
                }
            }
        }
    }

    // 每日 23:50-23:59 兜底导出
    if hour == 23 && now.minute() >= 50 {
        if let Err(e) = deliver_once(&conn, "-", &today, "exported", || {
            let paths = markdown::export_chain_for_date(&conn, &today)?;
            log_line(&format!("[reminder] 每日导出完成: {} 个文件", paths.len()));
            Ok(())
        }) {
            log_line(&format!("[reminder] 每日导出或记录失败: {e:#}"));
        }
    }
    // Reuse this tick's short connection. Do not scan plugins or create an
    // HTTP client on the ordinary (not due) path.
    crate::updater::due(&conn, chrono::Utc::now().timestamp()).unwrap_or_else(|e| {
        log_line(&format!("[update] 无法读取检查时间: {e}"));
        false
    })
}

pub fn start(app: AppHandle, db_path: PathBuf) {
    let identifier = app.config().identifier.clone();
    tauri::async_runtime::spawn(async move {
        // 启动即检查一次（开机时当天 DDL 立即提醒），随后每 60s
        // interval 首个 tick 立即就绪，休眠唤醒后也只检查一次。
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match run_check(
                db_path.clone(),
                identifier.clone(),
                chrono::Local::now().naive_local(),
                |notification| notification.show().map(drop),
            )
            .await
            {
                Err(e) => log_line(&format!("[reminder] 后台检查失败，下轮重试: {e}")),
                Ok(false) => {}
                Ok(true) => {
                    let handle = app.clone();
                    let path = db_path.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = crate::updater::check(&handle, path, false).await {
                            log_line(&format!("[update] 无法检查更新: {e}"));
                        }
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn background_send_failure_retries_then_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reminder.db");
        let conn = db::open_initialized(&path).unwrap();
        let todo = todos::create(
            &conn.context(),
            &todos::NewTodo {
                title: "检查发送回执".into(),
                due_date: Some("2026-01-01".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let now = chrono::NaiveDate::from_ymd_opt(2026, 1, 2)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let receipts = || {
            conn.query_row(
                "SELECT COUNT(*) FROM reminder_log WHERE todo_id=?1
                 AND remind_date='2026-01-02' AND kind='overdue'",
                [&todo.id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap()
        };

        // 只替换平台调用。在后台已拿到通知、尚未返回结果时，从另一连接检查回执。
        let (started, mut pending) = tokio::sync::mpsc::unbounded_channel();
        let (finish, result) = std::sync::mpsc::channel();
        let first = tokio::spawn(run_check(path.clone(), "test".into(), now, move |n| {
            assert_eq!(n.summary, "DDL 已逾期");
            assert!(n.body.contains("检查发送回执"));
            started.send(()).unwrap();
            result
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
        }));
        assert_eq!(pending.recv().await, Some(()));
        assert_eq!(receipts(), 0);
        finish.send(Err("平台拒绝通知".into())).unwrap();
        first.await.unwrap().unwrap();
        assert_eq!(receipts(), 0);

        run_check(path.clone(), "test".into(), now, |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(receipts(), 1);
        run_check(path, "test".into(), now, |_| panic!("不应再次发送"))
            .await
            .unwrap();
        assert_eq!(receipts(), 1);
    }

    #[test]
    fn failure_leaves_no_receipt_success_is_deduplicated_and_read_errors_do_not_send() {
        let c = db::test_conn();
        for kind in ["due", "overdue", "exported"] {
            let run =
                |send: fn() -> anyhow::Result<()>| deliver_once(&c, "t", "2026-01-01", kind, send);
            assert!(run(|| anyhow::bail!("通知未送达")).is_err());
            let receipts: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM reminder_log WHERE kind=?1",
                    [kind],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(receipts, 0);
            run(|| Ok(())).unwrap();
            run(|| panic!("同日不应重复发送")).unwrap();
        }
        assert_eq!(
            c.query_row("SELECT COUNT(*) FROM reminder_log", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            3
        );
        c.execute_batch("DROP TABLE reminder_log").unwrap();
        assert!(deliver_once(&c, "t", "2026-01-02", "due", || panic!("读取失败")).is_err());
    }
}
