use super::*;
use crate::{
    db,
    domain::{projects, runs, todos},
};
use serde_json::{from_value, json};

#[test]
fn bounded_search_recovers_prior_work_and_respects_project_and_grants() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let p = projects::create(&ctx, "可复用资料", "#328855", None).unwrap();
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            project_id: Some(p.id.clone()),
            title: "处理记录".into(),
            note: Some("正文里有关键词".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let key = json!({"source":"external/library","kind":"method","id":"same"});
    let data = json!({"object":key,"project_id":p.id,"title":"复用处理方法","summary":"用于持续处理",
         "version":"1","availability":"unknown","locator":"library:item","metadata":{"capability":{"entry":"external"}}});
    register(&ctx, None, from_value(data.clone()).unwrap()).unwrap();
    let same = register(&ctx, None, from_value(data.clone()).unwrap()).unwrap();
    assert_eq!(same.revision, Some(1));
    assert!(register(
        &ctx,
        Some("plugin/other"),
        from_value(data.clone()).unwrap()
    )
    .is_err());
    let mut changed = data.clone();
    changed["availability"] = json!("missing");
    assert!(register(&ctx, None, from_value(changed.clone()).unwrap()).is_err());
    changed["expected_revision"] = json!(1);
    register(&ctx, None, from_value(changed).unwrap()).unwrap();
    let done = runs::start(
        &ctx,
        "client",
        from_value(json!({"project_id":p.id,"todo_id":t.id,
       "origin":{"goal":"同对象复查","authorization":"实现","method":{"object":key,"version":"1"}},
       "event":{"kind":"result","state":"completed","actor":"独立测试","summary":"原始成果"}}))
        .unwrap(),
    )
    .unwrap();
    let query = from_value(json!({"object":key})).unwrap();
    let env = Catalog::default();
    let details = describe(&c, &env, &query).unwrap();
    assert_eq!(details["availability"], "missing");
    assert_eq!(details["related"]["completed_runs"], 1);
    assert_eq!(details["related"]["runs"][0]["run_id"], done.run_id);
    assert!(details["related"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["object"]["id"] == t.id));
    let result = |q: &str, env: &Catalog| {
        discover(
            &c,
            env,
            &Search {
                query: q.into(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let previous = result("复用处理方法", &env);
    let only_one = Catalog {
        permissions: Some(vec!["get_todo".into()]),
        ..Default::default()
    };
    let one = from_value(json!({"object":{"source":"workbench","kind":"todo","id":t.id}})).unwrap();
    assert_eq!(
        describe(&c, &only_one, &one).unwrap()["item"]["title"],
        "处理记录"
    );
    assert_eq!(result("处理记录", &only_one)["items"], json!([]));
    let mut private = data.clone();
    private["title"] = json!("依赖项");
    private["object"]["id"] = json!("sensitive");
    private["availability"] = json!("available");
    private["metadata"]["capability"]["dependencies"] =
        json!([{"source":"workbench","kind":"todo","id":t.id}]);
    private["metadata"]["refs"] =
        json!([{"object":{"source":"workbench","kind":"todo","id":t.id},"relation":"linked"}]);
    let lookup = from_value(json!({"object":private["object"]})).unwrap();
    register(&ctx, None, from_value(private).unwrap()).unwrap();
    let hidden = describe(
        &c,
        &Catalog {
            permissions: Some(vec![]),
            ..Default::default()
        },
        &lookup,
    )
    .unwrap();
    assert_eq!(hidden["availability"], "dependency_unavailable");
    assert!(!hidden.to_string().contains(&t.id));
    assert_eq!(previous["items"][0]["object"], key);
    assert_eq!(result("正文里", &env)["history"], true);
    assert_eq!(result("正文里", &env)["items"][0]["object"]["id"], t.id);
    let restricted = Catalog {
        permissions: Some(vec![]),
        ..Default::default()
    };
    assert!(result("正文里", &restricted)["items"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(discover(
        &c,
        &env,
        &Search {
            project_id: Some("elsewhere".into()),
            query: "复用处理".into(),
            ..Default::default()
        }
    )
    .unwrap()["items"]
        .as_array()
        .unwrap()
        .is_empty());
    for n in 0..25 {
        let mut unrelated = data.clone();
        unrelated["object"]["id"] = json!(n.to_string());
        unrelated["title"] = json!(format!("其他资料 {n}"));
        register(&ctx, None, from_value(unrelated).unwrap()).unwrap();
    }
    assert_eq!(previous, result("复用处理方法", &env));
    let page = result("资料", &env);
    assert!(serde_json::to_vec(&page).unwrap().len() <= 4096);
    assert_eq!(page["truncated"], true);
    assert!(page["next_offset"].is_number());
}
