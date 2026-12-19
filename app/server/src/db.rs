//! No GUI startup, registry or automatic seeding.
use workbench_core::db::Clock;
pub use workbench_core::db::{migrate, new_id};

const CLOCK: Clock = Clock::UtcPlusEight;

pub fn business_now() -> chrono::NaiveDateTime {
    CLOCK.now()
}

pub fn today() -> String {
    CLOCK.today()
}

pub fn now_ts() -> String {
    CLOCK.now_ts()
}

pub fn context(c: &rusqlite::Connection) -> workbench_core::db::Context<'_> {
    workbench_core::db::Context::new(c, CLOCK)
}

pub fn connect(path: &std::path::Path) -> anyhow::Result<rusqlite::Connection> {
    let c =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    c.execute_batch("PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    Ok(c)
}

#[cfg(test)]
pub fn test_conn() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::run(&conn).unwrap();
    conn
}
