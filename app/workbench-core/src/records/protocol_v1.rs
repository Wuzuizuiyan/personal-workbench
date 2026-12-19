//! Check the shared wire format against the actual migrations. Classify
//! each new column explicitly before deciding whether it belongs in the wire format.
use super::*;
use crate::db;

#[test]
fn projections_and_capture_triggers_match_the_migrated_database() {
    let c = db::test_conn();
    let mut triggers = c.prepare(
        "SELECT tbl_name, name FROM sqlite_schema WHERE type='trigger' AND name GLOB 'wb_capture_*'",
    ).unwrap();
    let actual = triggers
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<BTreeSet<_>>>()
        .unwrap();
    let mut expected = BTreeSet::new();
    let mut fields = 0;
    for &(kind, projection) in TABLES {
        let mut columns = c.prepare("SELECT name FROM pragma_table_info(?1)").unwrap();
        let mut schema = columns
            .query_map([kind], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .unwrap();
        if kind == "todos" {
            for private in ["assigned_agent_id", "session_id"] {
                assert!(schema.remove(private));
            }
        }
        let projected = projection
            .split(',')
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        assert_eq!(projected, schema, "classify new columns on {kind}");
        assert_eq!(projected.len(), projection.split(',').count());
        fields += projected.len();
        for op in ["INSERT", "UPDATE"] {
            expected.insert((kind.to_owned(), format!("wb_capture_{kind}_{op}")));
        }
        for (pattern, n) in [(format!("wb_guard_{kind}"), 1), ("trg_rev_*".to_owned(), 3)] {
            let count: i64 = c.query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger' AND tbl_name=?1 AND name GLOB ?2",
                params![kind,pattern],|r| r.get(0),
            ).unwrap();
            assert_eq!(count, n, "{kind} {pattern}");
        }
    }
    assert_eq!(actual, expected);
    assert_eq!((VERSION, TABLES.len(), fields), (1, 9, 92));
}

// A saved v1 event is independent of today's projection, the sender's clock
// and the current DTO. Never generate this fixture from TABLES.
const LEGACY: &str = r#"{"seq":1,"actor":"old","op":"replay","rows":[
    {"kind":"todos","rev":1,"row":{"id":"t1","board_id":null,"milestone_id":null,
    "title":"legacy","note":"","start_date":null,"due_date":null,"done":1,
    "done_at":"2024-2-1","sort_order":0,"created_at":"2024-02-01 12:00:00",
    "updated_at":"2024-02-01 12:00:00","deleted":0,"status":"done","project_id":null}}
]}"#;

#[test]
fn validate_new_completion_dates_without_corrupting_or_rejecting_v1_history() {
    let event: Commit = serde_json::from_str(LEGACY).unwrap();
    let c = db::test_conn();
    let original = &event.rows[0];
    original.put(&c).unwrap();
    original.save_base(&c).unwrap();
    assert_eq!(collect(&c, false).unwrap(), event.rows);
    let mut next = original.clone();
    next.row["title"] = json!("edited");
    next.validate_change(Some(original)).unwrap();
    assert!(next.validate_change(None).is_err());
    for bad in [
        "2026-02-30 10:30:00",
        "2025-02-29 10:30:00",
        "2024-02-29",
        "2024-02-29 25:00:00",
    ] {
        next.row["done_at"] = json!(bad);
        assert!(next.validate_change(Some(original)).is_err(), "{bad}");
    }
    next.row["done_at"] = json!("2024-02-29 10:30:00");
    next.validate_change(None).unwrap();
    next.row["session_id"] = json!("private");
    assert!(next.validate().is_err());
}

#[test]
fn old_duplicate_sources_identify_the_records_without_exposing_content() {
    let c = Connection::open_in_memory().unwrap();
    db::migrate::apply_through(&c, 11).unwrap();
    c.execute_batch(
        "INSERT INTO quick_notes(id,date,content,created_at,updated_at)
         VALUES ('note-1','2024-01-01','private text','t','t');
         INSERT INTO decisions(id,title,source_note_id,created_date,created_at,updated_at,status)
         VALUES ('decision-1','private title','note-1','2024-01-01','t','t','decided'),
                ('decision-2','private title','note-1','2024-01-01','t','t','dropped');",
    )
    .unwrap();
    db::migrate::run(&c).unwrap();
    let before = c.total_changes();
    let message = validate_links(&c).unwrap_err().to_string();
    for part in ["note-1", "decision-1", "decision-2"] {
        assert!(message.contains(part), "{message}");
    }
    assert!(!message.contains("private"));
    assert_eq!(c.total_changes(), before);
}
