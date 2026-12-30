//! Database format and host-selected business time. No paths or process state.
mod clock;
mod context;
pub mod migrate;

pub use clock::{new_id, normalize_timestamp, Clock};
pub use context::Context;

/// 仅用于尚未进入业务回调的抢锁，或可重入的初始化。不能重放提交结果未知的写入。
pub fn retry_locked<T>(mut attempt: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<T> {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
    use std::time::{Duration, Instant};
    let start = Instant::now();
    for delay in [25, 50, 100] {
        let error = match attempt() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let code = error.downcast_ref::<rusqlite::Error>().and_then(|e| e.sqlite_error_code());
        // SQLite 自身已按 busy_timeout 等过时，不再叠加完整等待窗口。
        if !matches!(code, Some(DatabaseBusy | DatabaseLocked)) || start.elapsed() >= Duration::from_secs(1) {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(delay));
    }
    attempt()
}

#[cfg(test)]
#[test]
fn only_transient_lock_failures_are_retried() {
    let mut attempts = 0;
    let result = retry_locked(|| {
        attempts += 1;
        if attempts == 1 {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), None
            ).into());
        }
        Ok(42)
    }).unwrap();
    assert_eq!((attempts, result), (2, 42));
    let result: anyhow::Result<()> = retry_locked(|| {
        attempts += 1;
        anyhow::bail!("不可重试");
    });
    assert!(result.is_err());
    assert_eq!(attempts, 3);
}

#[cfg(test)]
pub(crate) fn test_conn() -> rusqlite::Connection {
    let c = rusqlite::Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::run(&c).unwrap();
    c
}

#[cfg(test)]
pub(crate) fn context(c: &rusqlite::Connection) -> Context<'_> {
    Context::new(c, Clock::UtcPlusEight)
}

#[cfg(test)]
pub(crate) fn business_now() -> chrono::NaiveDateTime {
    Clock::UtcPlusEight.now()
}

#[cfg(test)]
pub(crate) fn today() -> String {
    Clock::UtcPlusEight.today()
}
