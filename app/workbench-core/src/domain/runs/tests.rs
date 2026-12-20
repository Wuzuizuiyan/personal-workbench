use super::{
    super::{projects, todos},
    *,
};
use crate::db;
use serde_json::json;

#[test]
fn original_survives_retries_and_stale_handoffs() {
    let conn = db::test_conn();
    let ctx = db::context(&conn);
    let project = projects::create(&ctx, "运行测试", "#123456", None).unwrap();
    let todo = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "验收".into(),
            project_id: Some(project.id.clone()),
            note: Some("保留原文".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let event = json!({"kind":"start","actor":"甲","state":"running","summary":"开始","details":{"data":{"private":true}}});
    let new = || {
        serde_json::from_value(json!({"project_id":project.id,"todo_id":todo.id,"expected_todo":todo,"exclusive":true,"origin":{"goal":"目标","authorization":"讨论","parameters":{"local":true}},"event":event})).unwrap()
    };
    let first = start(&ctx, "a", new()).unwrap();
    assert!(start(&ctx, "a", new()).is_err());
    let update = |revision, state: &str| {
        serde_json::from_value(json!({"run_id":first.run_id,"expected_revision":revision,"event":{"kind":"observation","actor":"乙","state":state,"summary":"新材料","details":{"refs":[{"object":{"source":"provider","kind":"doc","id":"one"},"relation":"input"}]}}})).unwrap()
    };
    assert!(append(&ctx, "b", update(1, "running")).is_err());
    append(&ctx, "a", update(1, "waiting")).unwrap();
    assert!(append(&ctx, "a", update(1, "running")).is_err());
    append(&ctx, "a", update(2, "failed")).unwrap();
    let second = start(&ctx, "a", new()).unwrap();
    assert_ne!(first.run_id, second.run_id);
    let query = Read {
        run_id: first.run_id.clone(),
        after: Some(0),
        limit: Some(2),
    };
    let prior = read(&conn, &query, Some("b")).unwrap();
    assert!(prior.origin.parameters.is_null());
    assert_eq!(prior.origin.goal, "目标");
    assert_eq!(prior.origin.authorization, "讨论");
    assert!(prior.history.unwrap()[0].event.details.data.is_null());
    assert_eq!(prior.next_after, Some(2));
    assert_eq!(
        read(&conn, &query, None).unwrap().history.unwrap()[0]
            .event
            .details
            .data["private"],
        true
    );
    assert_eq!(todos::get(&conn, &todo.id).unwrap(), todo);
    let filter = Filter {
        todo_id: Some(todo.id.clone()),
        ..Default::default()
    };
    assert_eq!(list(&conn, &filter).unwrap().items.len(), 2);
    let by_object = Filter {
        object: Some(ObjectKey {
            source: "provider".into(),
            kind: "doc".into(),
            id: "one".into(),
        }),
        ..filter
    };
    let found = list(&conn, &by_object).unwrap();
    assert_eq!(found.items.len(), 1);
    assert_eq!(found.items[0].run_id, first.run_id);

    // Moving a task retains its history but does not transfer or block a run.
    let dest = projects::create(&ctx, "下一项目", "#987654", None).unwrap();
    let moved = todos::update(
        &ctx,
        &todo.id,
        &super::super::model::TodoPatch {
            project_id: Some(Some(dest.id.clone())),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(list(
        &conn,
        &Filter {
            active: true,
            ..Default::default()
        }
    )
    .unwrap()
    .items
    .is_empty());
    let mut third: Start = new();
    third.project_id = dest.id;
    third.expected_todo = Some(moved);
    assert!(start(&ctx, "a", third).is_ok());
    assert_eq!(
        read(&conn, &query, None).unwrap().current.project_id,
        project.id
    );
}
