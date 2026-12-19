//! Per-operation services. The caller keeps the SQLite connection (and any
//! desktop access guard or server receipt transaction) for the entire call.
use super::Clock;
use crate::domain::{validation, with_immediate_tx};
use anyhow::Result;
use rusqlite::Connection;
use std::ops::Deref;

type CheckSession = fn(&Connection, &str) -> Result<()>;

/// Time-dependent operations require an explicit host clock. Read-only
/// projections that do not depend on the host still accept a raw connection.
pub struct Context<'db> {
    connection: &'db Connection,
    clock: Clock,
    check_session: Option<CheckSession>,
}

impl<'db> Context<'db> {
    pub fn new(connection: &'db Connection, clock: Clock) -> Self {
        Self {
            connection,
            clock,
            check_session: None,
        }
    }

    /// Only the desktop can validate links to its legacy sessions.
    pub fn with_session_check(mut self, check: CheckSession) -> Self {
        self.check_session = Some(check);
        self
    }

    pub(crate) fn verify_session(&self, id: &str) -> Result<()> {
        let check = self
            .check_session
            .ok_or_else(|| validation("远端工作区不接受旧会话指针"))?;
        check(self.connection, id)
    }

    pub fn now(&self) -> chrono::NaiveDateTime {
        self.clock.now()
    }

    pub fn now_ts(&self) -> String {
        self.clock.now_ts()
    }

    pub fn today(&self) -> String {
        self.clock.today()
    }

    pub(crate) fn write<T>(&self, action: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        with_immediate_tx(self.connection, |_| action(self))
    }
}

impl Deref for Context<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.connection
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::todos::{self, NewTodo};

    #[test]
    fn a_shared_database_does_not_share_session_authority() {
        let conn = crate::db::test_conn();
        let input = NewTodo {
            title: "来源".into(),
            session_id: Some("private".into()),
            ..Default::default()
        };
        let before = conn.total_changes();
        let untrusted = Context::new(&conn, Clock::UtcPlusEight);
        let local = Context::new(&conn, Clock::Local)
            .with_session_check(|_, _| Err(validation("会话不存在")));
        for (ctx, expected) in [
            (&untrusted, "远端工作区不接受旧会话指针"),
            (&local, "会话不存在"),
            (&untrusted, "远端工作区不接受旧会话指针"),
        ] {
            assert_eq!(
                todos::create(ctx, &input).unwrap_err().to_string(),
                expected
            );
            assert!(conn.is_autocommit());
            assert_eq!(conn.total_changes(), before);
        }
    }

    #[test]
    fn reorder_participates_in_the_callers_transaction() {
        use crate::domain::{boards, projects};

        let db = crate::db::test_conn();
        let ctx = crate::db::context(&db);
        let first = boards::create(&ctx, "开发", "#315470").unwrap();
        let second = boards::create(&ctx, "美术", "#802679").unwrap();
        let p = projects::create(&ctx, "A", "#315470", None).unwrap();
        let q = projects::create(&ctx, "B", "#802679", None).unwrap();

        let outer = db.unchecked_transaction().unwrap();
        boards::reorder(&ctx, &[second.id.clone(), first.id.clone()]).unwrap();
        projects::reorder(&ctx, &[q.id.clone(), p.id.clone()]).unwrap();
        assert_eq!(boards::list(&db, false).unwrap()[0].id, second.id);
        assert_eq!(projects::list(&db, false).unwrap()[0].id, q.id);
        outer.rollback().unwrap();
        assert_eq!(boards::list(&db, false).unwrap()[0].id, first.id);
        assert_eq!(projects::list(&db, false).unwrap()[0].id, p.id);

        // A later statement failing must roll back the first move only,
        // without discarding the host's earlier work in the same transaction.
        db.execute_batch(
            "CREATE TEMP TRIGGER refuse_reorder BEFORE UPDATE OF sort_order ON boards
             WHEN NEW.sort_order = 1 BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
        )
        .unwrap();
        let outer = db.unchecked_transaction().unwrap();
        projects::reorder(&ctx, &[q.id.clone(), p.id]).unwrap();
        assert!(boards::reorder(&ctx, &[second.id, first.id.clone()]).is_err());
        assert_eq!(boards::get(&db, &first.id).unwrap().sort_order, 0);
        assert_eq!(boards::list(&db, false).unwrap()[1].sort_order, 1);
        outer.commit().unwrap();
        assert_eq!(projects::list(&db, false).unwrap()[0].id, q.id);
    }
}
