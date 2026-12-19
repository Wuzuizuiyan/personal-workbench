//! Database format and host-selected business time. No paths or process state.
mod clock;
mod context;
pub mod migrate;

pub use clock::{new_id, normalize_timestamp, Clock};
pub use context::Context;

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
