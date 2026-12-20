use super::*;
use crate::db;
use serde_json::{from_value, json, Value};

#[test]
fn data_is_separate_and_migrations_keep_originals() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let item = json!({"collection":"library","key":"one","expected_revision":0,"title":"资料","body":{"value":1}});
    let key: Key = from_value(json!({"collection":"library","key":"one"})).unwrap();
    let write = |version, records: Value| {
        commit(
            &ctx,
            "first",
            version,
            from_value(json!({"records":records})).unwrap(),
        )
    };
    write(1, json!([item])).unwrap();
    assert!(get(&c, "other", &key).unwrap().is_none());
    let mut copy = item.clone();
    copy["key"] = json!("another");
    assert!(write(1, json!([copy, item])).is_err());
    assert_eq!(inventory(&c).unwrap()["items"][0]["records"], 1);
    let mut update = item;
    update["body"] = json!({"new":2});
    update["expected_revision"] = json!(1);
    assert!(write(2, json!([update])).is_err());
    update["migrate_from"] = json!(1);
    write(2, json!([update])).unwrap();
    assert_eq!(get(&c, "first", &key).unwrap().unwrap()["body"]["new"], 2);
    assert_eq!(
        get(
            &c,
            "first",
            &Key {
                revision: Some(1),
                ..key
            }
        )
        .unwrap()
        .unwrap()["body"]["value"],
        1
    );
    let mut out = vec![];
    assert_eq!(export(&c, "first", &mut out).unwrap(), 2);
    let contents: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(contents["records"].as_array().unwrap().len(), 2);
}

#[test]
fn replay_requires_the_same_confirmed_result() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let q = receipts::Request {
        caller: "one",
        request_id: "once",
        provider: "two",
        operation: "write",
        fingerprint: "installed",
        request_hash: "param",
    };
    assert!(receipts::begin(&ctx, &q).unwrap().is_none());
    assert!(receipts::begin(&ctx, &q).is_err());
    receipts::finish(&ctx, &q, Some(&json!(42))).unwrap();
    assert_eq!(receipts::begin(&ctx, &q).unwrap().unwrap()["result"], 42);
    assert!(receipts::begin(
        &ctx,
        &receipts::Request {
            request_hash: "changed",
            ..q
        }
    )
    .is_err());
    let next = receipts::Request {
        request_id: "interrupted",
        ..q
    };
    receipts::begin(&ctx, &next).unwrap();
    receipts::finish(&ctx, &next, None).unwrap();
    assert!(receipts::begin(&ctx, &next).is_err());
    assert!(receipts::get(&c, "other", "once").unwrap().is_none());
}
