use super::*;
use crate::domain::{projects, todos};
use serde_json::{json, Value};

fn question(ctx: &db::Context<'_>) -> String {
    create(
        ctx,
        &NewDecision {
            title: "采用哪个方案？".into(),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn settle(
    ctx: &db::Context<'_>,
    id: &str,
    route: Value,
    title: Option<&str>,
) -> anyhow::Result<ResolvedDecision> {
    submit(
        ctx,
        id,
        DecisionAction {
            resolution: Some("采用甲".into()),
            followup: Some(serde_json::from_value(route)?),
            spawn_todo: Some(title.is_some()),
            todo_title: title.map(str::to_string),
            ..Default::default()
        },
        EntryPoint::Mcp,
    )
}

fn update(
    ctx: &db::Context<'_>,
    id: &str,
    caller: EntryPoint,
    value: Value,
) -> anyhow::Result<Decision> {
    Ok(submit(
        ctx,
        id,
        DecisionAction {
            update: Some(serde_json::from_value(value)?),
            ..Default::default()
        },
        caller,
    )?
    .decision)
}

#[test]
fn human_attestation_and_actual_verification_are_separate() {
    use EntryPoint::*;
    let c = db::test_conn();
    let ctx = db::context(&c);
    let id = question(&ctx);
    let r = settle(
        &ctx,
        &id,
        json!({"kind":"rule","rule_ref":"规范第 3 段"}),
        None,
    )
    .unwrap();
    assert_eq!(r.decision.followup.unwrap().state, "pending");
    let attest = json!({"op":"activate_rule","expected_revision":1,"version":"v2","evidence":"主窗口核对生效版本"});
    let check = |rev, version| json!({"op":"verify","expected_revision":rev,"version":version,"evidence":"用例 A 通过"});
    assert!(update(&ctx, &id, Mcp, attest.clone()).is_err());
    assert!(update(&ctx, &id, Mcp, check(1, "v2")).is_err());
    let activated = update(&ctx, &id, MainWindow, attest.clone()).unwrap();
    let f = activated.followup.unwrap();
    assert_eq!(f.state, "applying");
    assert_eq!(f.version.as_deref(), Some("v2"));
    assert!(f.evidence.is_none());
    assert_eq!(
        update(&ctx, &id, MainWindow, attest.clone())
            .unwrap()
            .followup_revision,
        2
    );
    assert!(update(&ctx, &id, Mcp, attest).is_err());
    assert!(update(&ctx, &id, MainWindow, check(2, "v1")).is_err());
    let result = update(&ctx, &id, Mcp, check(2, "v2")).unwrap();
    let f = result.followup.unwrap();
    assert_eq!(f.state, "verified");
    assert_eq!(f.activation_evidence.as_deref(), Some("主窗口核对生效版本"));
    assert_eq!(f.evidence.as_deref(), Some("用例 A 通过"));
    assert_eq!(
        update(&ctx, &id, MainWindow, check(2, "v2"))
            .unwrap()
            .followup_revision,
        3
    );
    c.execute(
        "UPDATE decisions SET resolution='远端修改' WHERE id=?1",
        [&id],
    )
    .unwrap();
    assert!(get(&c, &id).unwrap().followup.is_none());
    assert!(update(&ctx, &id, Mcp, check(3, "v2")).is_err());
}

#[test]
fn local_hold_requires_all_fields_and_cas_without_dirtying_sync() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let id = question(&ctx);
    c.execute_batch(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase) VALUES (1,'w','e','d','live')",
    )
    .unwrap();
    let op = |rev, owner| json!({"op":"defer","expected_revision":rev,"reason":"信息不足","owner":owner,"trigger":"收齐报价"});
    let change = |value| update(&ctx, &id, EntryPoint::Mcp, value);
    assert!(change(op(0, " ")).is_err());
    assert_eq!(change(op(0, "甲")).unwrap().hold.unwrap().owner, "甲");
    assert_eq!(change(op(0, "甲")).unwrap().followup_revision, 1);
    assert!(change(op(0, "乙")).is_err());
    assert!(change(json!({"op":"resume","expected_revision":0})).is_err());
    let resumed = change(json!({"op":"resume","expected_revision":1})).unwrap();
    assert!(resumed.hold.is_none());
    assert_eq!(resumed.status, PENDING);
    assert_eq!(
        c.query_row("SELECT COUNT(*) FROM sync_dirty", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    change(op(2, "甲")).unwrap();
    c.execute(
        "UPDATE decisions SET context='项目条件已变化' WHERE id=?1",
        [&id],
    )
    .unwrap();
    assert!(get(&c, &id).unwrap().hold.is_none());
    assert!(change(op(3, "甲")).is_err());
    let r = settle(&ctx, &id, json!({"kind":"record"}), None).unwrap();
    assert_eq!(r.decision.followup.unwrap().state, "recorded");
    assert!(change(op(5, "甲")).is_err());
}

#[test]
fn verify_by_exact_task_id_and_invalidate_on_reopen_or_transfer() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let pid = projects::create(&ctx, "其他项目", "#112233", None)
        .unwrap()
        .id;
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "检查用例".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let other = todos::create(
        &ctx,
        &todos::NewTodo {
            title: t.title.clone(),
            project_id: Some(pid.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let id = question(&ctx);
    let now = question(&ctx);
    let current = json!({"kind":"current","todo_id":t.id});
    let task = json!({"kind":"task","todo_id":t.id});
    assert!(settle(&ctx, &id, json!({"kind":"task","todo_id":other.id}), None).is_err());
    let r = settle(&ctx, &id, task.clone(), None).unwrap();
    assert!(r.spawned_todo_id.is_none());
    assert_eq!(
        r.decision.followup.unwrap().todo_id.as_deref(),
        Some(t.id.as_str())
    );
    todos::set_status(&ctx, &t.id, "doing").unwrap();
    settle(&ctx, &now, current.clone(), None).unwrap();
    let verify = |id: &str, rev| {
        update(
            &ctx,
            id,
            EntryPoint::Mcp,
            json!({"op":"verify","expected_revision":rev,"evidence":"运行通过"}),
        )
    };
    assert!(verify(&id, 1).is_err());
    assert_eq!(verify(&now, 1).unwrap().followup.unwrap().state, "verified");
    todos::set_status(&ctx, &t.id, "done").unwrap();
    assert_eq!(verify(&id, 1).unwrap().followup.unwrap().state, "verified");
    assert!(settle(&ctx, &question(&ctx), current, None).is_err());
    todos::set_status(&ctx, &t.id, "doing").unwrap();
    todos::set_status(&ctx, &t.id, "done").unwrap();
    assert!(verify(&id, 1).is_err());
    let d = get(&c, &id).unwrap();
    assert_eq!(d.followup.unwrap().state, "applying");
    verify(&id, d.followup_revision).unwrap();
    c.execute(
        "UPDATE todos SET project_id=?2,title='私有标题' WHERE id=?1",
        [&t.id, &pid],
    )
    .unwrap();
    let f = get(&c, &id).unwrap().followup.unwrap();
    assert_eq!(f.state, "pending");
    assert!(f.todo_title.is_none() && f.todo_id.is_none() && f.evidence.is_none());
    assert!(settle(&ctx, &id, task, None).is_err());
    c.execute("UPDATE todos SET project_id=NULL WHERE id=?1", [&t.id])
        .unwrap();
    assert_eq!(get(&c, &id).unwrap().followup.unwrap().state, "applying");
}

#[test]
fn new_task_needs_a_distinct_title_and_exact_retries_reuse_one_task() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("decisions.db");
    let c = Connection::open(&path).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
        .unwrap();
    db::migrate::run(&c).unwrap();
    let ctx = db::context(&c);
    let id = question(&ctx);
    let route = json!({"kind":"task"});
    assert!(submit(
        &ctx,
        &id,
        DecisionAction {
            resolution: Some("采用甲".into()),
            spawn_todo: Some(true),
            followup: Some(FollowupInput::Task { todo_id: None }),
            ..Default::default()
        },
        EntryPoint::Mcp
    )
    .is_err());
    assert!(settle(&ctx, &id, route.clone(), Some("采用哪个方案？")).is_err());
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let spawn = || {
        let conn = Connection::open(&path).unwrap();
        let meeting = barrier.clone();
        let decision = id.clone();
        let action = route.clone();
        std::thread::spawn(move || {
            meeting.wait();
            settle(&db::context(&conn), &decision, action, Some("落实方案甲"))
                .unwrap()
                .spawned_todo_id
                .unwrap()
        })
    };
    let (a, b) = (spawn(), spawn());
    let tid = a.join().unwrap();
    assert_eq!(tid, b.join().unwrap());
    let other = question(&ctx);
    assert!(settle(&ctx, &other, route.clone(), Some("落实方案甲")).is_err());
    assert_eq!(get(&c, &other).unwrap().status, PENDING);
    assert!(settle(&ctx, &id, route.clone(), Some("落实方案乙")).is_err());
    assert!(settle(&ctx, &id, json!({"kind":"record"}), None).is_err());
    assert!(resolve(&ctx, &id, "采用甲", true).is_err());
    assert_eq!(todos::list_backlog(&c, None, None).unwrap().len(), 1);
    detach_spawned_task(&c, &id, &tid).unwrap();
    assert!(get(&c, &id).unwrap().followup.is_none());
    assert!(settle(&ctx, &id, route, Some("落实方案甲")).is_err());
}

#[test]
fn interrupted_start_checks_last_operation_after_hold_and_resume() {
    use EntryPoint::Mcp;
    let c = db::test_conn();
    let ctx = db::context(&c);
    let id = question(&ctx);
    update(
        &ctx,
        &id,
        Mcp,
        json!({"op":"defer","expected_revision":0,
        "reason":"尚缺确认","owner":"甲","trigger":"确定方案"}),
    )
    .unwrap();
    update(&ctx, &id, Mcp, json!({"op":"resume","expected_revision":1})).unwrap();
    let result = settle(&ctx, &id, json!({"kind":"task"}), Some("执行方案甲")).unwrap();
    let target = result.spawned_todo_id.unwrap();
    let unchanged = || get(&c, &id).unwrap().followup.unwrap().action_unchanged;
    assert_eq!(result.decision.followup_revision, 3);
    assert_eq!(unchanged(), Some(true));
    todos::set_status(&ctx, &target, "doing").unwrap();
    todos::set_status(&ctx, &target, "todo").unwrap();
    assert_eq!(unchanged(), Some(false));
    let retry = settle(&ctx, &id, json!({"kind":"task"}), Some("执行方案甲")).unwrap();
    assert_eq!(
        retry.decision.followup.unwrap().action_unchanged,
        Some(false)
    );
    todos::delete(&ctx, &target).unwrap();
    assert_eq!(unchanged(), Some(false));
}

#[test]
fn immediate_answer_reuses_only_its_run_and_exact_original_question() {
    let c = db::test_conn();
    let ctx = db::context(&c);
    let p = projects::create(&ctx, "项目", "#123456", None).unwrap();
    let other = projects::create(&ctx, "另一项目", "#123456", None).unwrap();
    c.execute(
        "INSERT INTO work_runs VALUES ('r',?1,NULL,'p','{}','running',1,'t','t')",
        [&p.id],
    )
    .unwrap();
    let mut input = NewDecision {
        project_id: Some(p.id),
        title: "决策".into(),
        source_kind: Some("session".into()),
        source_ref: Some("工作流即时 r".into()),
        ..Default::default()
    };
    let d = create(&ctx, &input).unwrap();
    assert_eq!(create(&ctx, &input).unwrap().id, d.id);
    settle(&ctx, &d.id, json!({"kind":"record"}), None).unwrap();
    assert_eq!(create(&ctx, &input).unwrap().status, DECIDED);
    input.context = Some("其他条件".into());
    assert_ne!(create(&ctx, &input).unwrap().id, d.id);
    input.project_id = Some(other.id);
    assert!(create(&ctx, &input).is_err());
    input.source_ref = Some("普通会话".into());
    assert_ne!(
        create(&ctx, &input).unwrap().id,
        create(&ctx, &input).unwrap().id
    );
}

#[test]
fn upgrade_only_carries_over_live_local_provenance() {
    let c = Connection::open_in_memory().unwrap();
    db::migrate::apply_through(&c, 15).unwrap();
    c.execute_batch("INSERT INTO decisions(id,title,status,created_date,created_at,updated_at)
                       VALUES ('one','相同标题','decided','d','t','t'),('two','相同标题','decided','d','t','t');
                     INSERT INTO todos(id,title,created_at,updated_at) VALUES ('t','相同标题','t','t');
                     INSERT INTO sync_derived VALUES ('one','t');").unwrap();
    db::migrate::run(&c).unwrap();
    db::migrate::run(&c).unwrap();
    let one = get(&c, "one").unwrap();
    assert_eq!(one.followup_revision, 1);
    assert_eq!(one.followup.as_ref().unwrap().action_unchanged, Some(false));
    assert_eq!(one.followup.unwrap().todo_id.as_deref(), Some("t"));
    assert!(get(&c, "two").unwrap().followup.is_none());
    assert!(settle(
        &db::context(&c),
        "one",
        json!({"kind":"task"}),
        Some("落实甲")
    )
    .is_err());
}

#[test]
fn manual_legacy_link_never_replaces_an_action_or_crosses_a_project() {
    let c = db::test_conn();
    c.execute_batch("INSERT INTO decisions(id,title,status,created_date,created_at,updated_at)
        VALUES('one','Q','decided','d','t','t'),('two','Q','decided','d','t','t'),
              ('closed','Q','dropped','d','t','t');
        INSERT INTO todos(id,title,created_at,updated_at) VALUES('a','T','t','t'),('b','T','t','t');").unwrap();
    let other = projects::create(&db::context(&c), "其他", "#123456", None).unwrap();
    c.execute("UPDATE todos SET project_id=?1 WHERE id='b'", [other.id])
        .unwrap();
    assert!(link_legacy_action(&c, "one", "b", "t").is_err());
    assert!(link_legacy_action(&c, "closed", "a", "t").is_err());
    assert!(link_legacy_action(&c, "one", "missing", "t").is_err());
    link_legacy_action(&c, "one", "a", "t").unwrap();
    assert!(link_legacy_action(&c, "two", "a", "t").is_err());
    assert!(link_legacy_action(&c, "one", "a", "t").is_err());
    assert_eq!(get(&c, "one").unwrap().followup_revision, 1);
    assert_eq!(spawned_task(&c, "one").unwrap().as_deref(), Some("a"));
    assert!(get(&c, "two").unwrap().followup.is_none());
}
