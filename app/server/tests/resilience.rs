//! Synthetic protocol storage: the input is built via the domain, no user DB.
use rusqlite::{Connection, ErrorCode};
#[cfg(unix)]
use workbench_server::admin;
use workbench_server::{
    db,
    domain::quick_notes,
    records::{collect, Upload},
    store,
};

fn synthetic(count: usize) -> Upload {
    let c = Connection::open_in_memory().unwrap();
    db::migrate::run(&c).unwrap();
    let text = "离线编辑".repeat(1024);
    for _ in 0..count {
        quick_notes::create(&workbench_server::db::context(&c), "2026-10-18", &text, None).unwrap();
    }
    Upload {
        op: db::new_id(),
        after: Some(0),
        rows: collect(&c, false).unwrap(),
        initial: true,
    }
}

#[test]
fn disk_full_keeps_the_space_empty_and_same_request_can_be_retried() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    store::initialize(&path, false).unwrap();
    let mut c = db::connect(&path).unwrap();
    let req = synthetic(20);
    let count: i64 = c
        .pragma_query_value(None, "page_count", |r| r.get(0))
        .unwrap();
    let max = count + 5;
    let _: i64 = c
        .query_row(&format!("PRAGMA max_page_count={max}"), [], |r| r.get(0))
        .unwrap();
    {
        let tx = c.transaction().unwrap();
        let err = store::upload(&tx, "desktop", &req).unwrap_err();
        assert_eq!(
            err.downcast_ref::<rusqlite::Error>()
                .unwrap()
                .sqlite_error_code(),
            Some(ErrorCode::DiskFull)
        );
    }
    assert_eq!(store::state(&c).unwrap().phase, "empty");
    assert_eq!(store::state(&c).unwrap().cursor, 0);
    assert!(collect(&c, false).unwrap().is_empty());
    assert!(store::receipt(&c, "desktop", &req.op, None)
        .unwrap()
        .is_none());
    drop(c);
    let mut c = db::connect(&path).unwrap();
    let tx = c.transaction().unwrap();
    assert_eq!(store::upload(&tx, "desktop", &req).unwrap()["seq"], 1);
    tx.commit().unwrap();
    assert_eq!(collect(&c, false).unwrap().len(), 20);
}

#[test]
fn competing_initializations_and_lost_history_never_advance_silently() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    store::initialize(&path, false).unwrap();
    let mut c = db::connect(&path).unwrap();
    let tx = c.transaction().unwrap();
    let a = synthetic(1);
    let b = synthetic(2);
    let ack = store::upload(&tx, "a", &a).unwrap();
    assert_eq!(store::upload(&tx, "a", &a).unwrap(), ack);
    assert_eq!(store::upload(&tx, "b", &b).unwrap()["error"], "recheck");
    assert_eq!(collect(&tx, false).unwrap().len(), 1);
    let received: i64 = tx
        .query_row("SELECT received_at FROM server_log WHERE seq=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!((chrono::Utc::now().timestamp() - received).abs() < 10);
    tx.commit().unwrap();
    // Fixture-only log loss. A stale cursor must fail instead of skipping a page.
    c.execute_batch("DELETE FROM server_log WHERE seq=1")
        .unwrap();
    assert!(store::page(&c, 0, None).is_err());
    assert_eq!(store::state(&c).unwrap().cursor, 1);
}

#[cfg(unix)]
#[test]
fn daily_and_weekly_backups_capture_the_first_real_commit_and_keep_7_and_4() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("live.db");
    let backups = tmp.path().join("snapshots");
    store::initialize(&path, false).unwrap();
    admin::rotate(&path, &backups).unwrap();
    assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 0);
    let now = db::business_now();
    let names = [
        format!("daily-{}.db", now.format("%Y-%m-%d")),
        format!("weekly-{}.db", now.format("%G-W%V")),
    ];
    // Simulate upgrading a server that took both snapshots before enrollment.
    for name in &names {
        admin::snapshot(&path, &backups.join(name)).unwrap();
    }
    for i in 1..=9 {
        for name in [
            format!("daily-2000-01-{i:02}.db"),
            format!("weekly-2000-W{i:02}.db"),
        ] {
            std::fs::copy(backups.join(&names[0]), backups.join(name)).unwrap();
        }
    }
    let mut c = db::connect(&path).unwrap();
    let tx = c.transaction().unwrap();
    store::upload(&tx, "desktop", &synthetic(2)).unwrap();
    tx.commit().unwrap();
    admin::rotate(&path, &backups).unwrap();
    admin::rotate(&path, &backups).unwrap();
    for name in &names {
        let restored = tmp.path().join(name);
        admin::restore(&backups.join(name), &restored).unwrap();
        let copy = db::connect(&restored).unwrap();
        assert_eq!(store::state(&copy).unwrap().cursor, 1);
        assert_eq!(collect(&copy, false).unwrap().len(), 2);
    }
    let count = |prefix: &str| {
        std::fs::read_dir(&backups)
            .unwrap()
            .filter(|f| {
                f.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(prefix)
            })
            .count()
    };
    assert_eq!(count("daily-"), 7);
    assert_eq!(count("weekly-"), 4);
    assert_eq!(count("pre-enrollment-"), 2);
}

#[test]
fn an_empty_first_device_is_safe_and_does_not_create_phantom_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    store::initialize(&path, false).unwrap();
    let mut c = db::connect(&path).unwrap();
    let tx = c.transaction().unwrap();
    let req = synthetic(0);
    assert_eq!(store::upload(&tx, "a", &req).unwrap()["seq"], 0);
    tx.commit().unwrap();
    assert_eq!(store::state(&c).unwrap().phase, "ready");
    assert!(collect(&c, false).unwrap().is_empty());
    assert_eq!(store::page(&c, 0, None).unwrap()["until"], 0);
}

#[test]
fn primary_move_releases_unique_source_first_and_replays_exact_receipt() {
    use workbench_server::records::{current, validate_links};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("primary.db");
    store::initialize(&path, true).unwrap();
    let mut c = db::connect(&path).unwrap();
    let tx = c.transaction().unwrap();
    tx.execute_batch("INSERT INTO quick_notes(id,date,content,created_at,updated_at)
        VALUES('n','2026-10-18','原文','t','t');
        INSERT INTO decisions(id,title,status,source_note_id,resolution,source_ref,created_date,created_at,updated_at)
        VALUES('z','历史','dropped','n','原结论','原说明','2026-10-18','t','t')").unwrap();
    let initial = Upload {
        op: db::new_id(),
        after: Some(0),
        initial: false,
        rows: collect(&tx, false).unwrap(),
    };
    store::upload(&tx, "desktop", &initial).unwrap();
    tx.commit().unwrap();
    let tx = c.transaction().unwrap();
    let mut old = collect(&tx, false)
        .unwrap()
        .into_iter()
        .find(|r| r.kind == "decisions")
        .unwrap();
    let mut new = old.clone();
    new.rev = 0;
    new.row["id"] = "a".into();
    new.row["status"] = "decided".into();
    old.row["source_note_id"] = serde_json::Value::Null;
    let mut req = Upload {
        op: db::new_id(),
        after: Some(1),
        initial: false,
        rows: vec![new, old],
    };
    let ack = store::upload(&tx, "desktop", &req).unwrap();
    assert_eq!(ack["seq"], 2);
    assert_eq!(store::upload(&tx, "desktop", &req).unwrap(), ack);
    req.rows[1].row["resolution"] = "不可改写".into();
    assert!(store::upload(&tx, "desktop", &req).is_err());
    validate_links(&tx).unwrap();
    assert_eq!(
        current(&tx, "decisions", "a").unwrap().unwrap().row["source_note_id"],
        "n"
    );
    let z = current(&tx, "decisions", "z").unwrap().unwrap();
    assert!(z.row["source_note_id"].is_null());
    assert_eq!(z.row["resolution"], "原结论");
    assert_eq!(z.row["source_ref"], "原说明");
    assert_eq!(
        store::page(&tx, 1, None).unwrap()["events"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    tx.commit().unwrap();
}
