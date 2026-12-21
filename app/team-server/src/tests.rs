//! All tests use empty disposable team databases and fabricated subjects.
use super::*;
use db::Identity;
const ORIGIN: &str = "https://forum.invalid";
const CLIENT: &str = "isolated-team";
fn sample() -> (tempfile::TempDir, PathBuf, Connection) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("team.db");
    db::init(&path, ORIGIN, CLIENT).unwrap();
    let c = Connection::open(&path).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for name in ["a", "b", "c"] {
        c.execute(
            "INSERT INTO members(id,forum_sub,name,username) VALUES(?1,?1,?1,?1)",
            [name],
        )
        .unwrap();
    }
    (tmp, path, c)
}
fn write(c: &mut Connection, member: &str, b: V) -> Api<V> {
    let subject = Identity {
        id: member.to_string(),
        sub: member.to_string(),
        name: member.to_string(),
        username: member.to_string(),
        grant: "test".into(),
        agent: None,
    };
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let response = projects::change(&tx, &subject, &b)?;
    tx.commit()?;
    Ok(response)
}
fn project(c: &mut Connection) -> String {
    write(c,"a",json!({"op":"project_create","request_id":uuid(),"title":"试作","goal":"通过验收","stage":"原型","exit_criteria":"第一次试玩"})).unwrap()["project_id"].as_str().unwrap().to_string()
}
fn task(c: &mut Connection, p: &str, title: &str, deps: Vec<&str>) -> String {
    write(c,"b",json!({"op":"task_create","request_id":uuid(),"project_id":p,"title":title,"purpose":"演示","acceptance":"可运行","depends_on":deps})).unwrap()["task_id"].as_str().unwrap().to_string()
}
fn count(c: &Connection) -> usize {
    c.query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap()
}
#[test]
fn service_identity_is_bound_and_never_reuses_an_unrelated_database() {
    let (tmp, path, c) = sample();
    let team: String = c
        .query_row("SELECT team_id FROM team_meta", [], |r| r.get(0))
        .unwrap();
    assert_eq!(db::init(&path, ORIGIN, CLIENT).unwrap(), team);
    assert!(db::init(&path, "https://different.invalid", CLIENT).is_err());
    assert!(db::init(&path, ORIGIN, "other-client").is_err());
    let unrelated = tmp.path().join("other.db");
    let fake = Connection::open(&unrelated).unwrap();
    fake.execute_batch(
        "CREATE TABLE sample_private(value TEXT); INSERT INTO sample_private VALUES('kept');",
    )
    .unwrap();
    drop(fake);
    let before = std::fs::read(&unrelated).unwrap();
    assert!(db::init(&unrelated, ORIGIN, CLIENT).is_err());
    assert_eq!(before, std::fs::read(&unrelated).unwrap());
}
#[test]
fn anonymous_and_expired_tokens_do_not_identify_a_member() {
    let (_tmp, _path, c) = sample();
    let raw = B64.encode([123u8; 32]);
    let mut headers = HeaderMap::new();
    assert!(bearer(&headers).is_err());
    headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {raw}").parse().unwrap(),
    );
    let digest = bearer(&headers).unwrap();
    assert_ne!(digest, raw.as_bytes());
    c.execute(
        "INSERT INTO sessions VALUES(?1,'a','g',?2)",
        params![digest, Utc::now().timestamp() + 30],
    )
    .unwrap();
    assert_eq!(db::session(&c, &digest).unwrap().id, "a");
    headers.append(
        header::AUTHORIZATION,
        format!("Bearer {raw}").parse().unwrap(),
    );
    assert!(bearer(&headers).is_err());
    c.execute("UPDATE sessions SET expires_at=0", []).unwrap();
    assert!(db::session(&c, &digest).is_err());
}
#[test]
fn project_owner_history_and_idempotency_are_independent_of_the_event_window() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let update = json!({"op":"project_update","project_id":p,"request_id":"same","stage":"切片","reason":"试玩完成","expected_version":1});
    assert_eq!(write(&mut c, "b", update.clone()).unwrap_err().0, 403);
    let first = write(&mut c, "a", update.clone()).unwrap();
    assert_eq!(write(&mut c, "a", update.clone()).unwrap(), first);
    assert_eq!(write(&mut c, "c", update.clone()).unwrap_err().0, 403);
    let mut changed = update.clone();
    changed["stage"] = json!("交付");
    assert_eq!(write(&mut c, "a", changed).unwrap_err().0, 409);
    assert_eq!(count(&c), 2);
    for version in 2..205 {
        write(&mut c,"a",json!({"op":"project_update","request_id":uuid(),"project_id":p,"goal":format!("目标 {version}"),"reason":"细化","expected_version":version})).unwrap();
    }
    assert_eq!(
        c.query_row("SELECT stage_reason FROM projects", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "试玩完成"
    );
    assert_eq!(write(&mut c, "a", update).unwrap(), first);
    assert_eq!(count(&c), 205);
}
#[test]
fn claims_compete_once_at_the_same_version() {
    let (_tmp, path, mut c) = sample();
    let p = project(&mut c);
    let t = task(&mut c, &p, "排查依赖", vec![]);
    let start = Arc::new(std::sync::Barrier::new(2));
    let claim = json!({"op":"claim","request_id":"same","task_id":t,"expected_version":1});
    let run = |member: &'static str| {
        let mut conn = Connection::open(&path).unwrap();
        let gate = start.clone();
        let b = claim.clone();
        std::thread::spawn(move || {
            gate.wait();
            (member, write(&mut conn, member, b))
        })
    };
    let (a, b) = (run("a"), run("b"));
    let results = [a.join().unwrap(), b.join().unwrap()];
    assert_eq!(results.iter().filter(|(_, r)| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|(_, r)| matches!(r, Err(Fault(409, _, _))))
            .count(),
        1
    );
    let (winner, first) = results.iter().find(|(_, r)| r.is_ok()).unwrap();
    assert_eq!(
        &write(&mut c, winner, claim).unwrap(),
        first.as_ref().unwrap()
    );
    assert_eq!(count(&c), 3);
    let owner: String = c
        .query_row(
            "SELECT assignee_id FROM tasks WHERE assignment='claimed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owner, *winner);
    let bad = json!({"op":"assign","request_id":"bad","task_id":t,"assignee_id":"out","expected_version":2});
    assert_eq!(write(&mut c, "a", bad).unwrap_err().0, 422);
    let assign = json!({"op":"assign","request_id":"next","task_id":t,"assignee_id":"c","expected_version":2});
    write(&mut c, "a", assign).unwrap();
    assert_eq!(
        c.query_row(
            "SELECT assignment FROM tasks WHERE assignee_id='c'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "assigned"
    );
}
#[test]
fn invalid_graph_and_spoofed_actor_leave_no_receipts_or_state_changes() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let other = project(&mut c);
    let a = task(&mut c, &p, "A", vec![]);
    let b = task(&mut c, &p, "B", vec![&a]);
    let d = task(&mut c, &p, "D", vec![&b]);
    let x = task(&mut c, &other, "X", vec![]);
    let initial = count(&c);
    for dep in [&a, &b, &d, &x] {
        let change = json!({"op":"task_update","request_id":"invalid","task_id":a,"depends_on":[dep],"expected_version":1});
        assert_eq!(write(&mut c, "a", change).unwrap_err().0, 422);
    }
    let spoof = json!({"op":"claim","request_id":"bad-actor","task_id":b,"expected_version":1,"via":"ai","actor_id":"a"});
    assert_eq!(write(&mut c, "b", spoof).unwrap_err().0, 422);
    assert_eq!(count(&c), initial);
    let claim = json!({"op":"claim","request_id":"claim","task_id":b,"expected_version":1});
    write(&mut c, "b", claim).unwrap();
    let block = json!({"op":"task_update","request_id":"block","task_id":b,"expected_version":2,"blocked_reason":"尚缺图稿","help_needed":"请设计协助"});
    write(&mut c, "b", block).unwrap();
    let next = json!({"op":"task_update","request_id":"ready","task_id":b,"status":"doing","expected_version":3});
    assert_eq!(write(&mut c, "b", next.clone()).unwrap_err().0, 409);
    write(&mut c,"a",json!({"op":"task_update","request_id":"done","task_id":a,"status":"done","expected_version":1})).unwrap();
    let (status, blocked): (String, String) = c
        .query_row(
            "SELECT status,blocked_reason FROM tasks WHERE id=?1",
            [&b],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "todo");
    assert_eq!(blocked, "尚缺图稿");
    write(&mut c, "b", next).unwrap();
    assert_eq!(
        c.query_row("SELECT COUNT(*) FROM change_receipts", [], |r| r
            .get::<_, usize>(0))
            .unwrap(),
        count(&c)
    );
}

#[test]
fn completion_belongs_to_transition_not_last_edit() {
    let (_d, _path, mut c) = sample();
    let p = project(&mut c);
    let t = task(&mut c, &p, "验收", vec![]);
    let change = |version, status| json!({"op":"task_update","request_id":uuid(),"task_id":t,"expected_version":version,"status":status});
    let fact = |db: &Connection| -> (Option<String>, Option<String>) {
        db.query_row(
            "SELECT done_at,completed_by FROM tasks WHERE id=?1",
            [&t],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(fact(&c), (None, None));
    let mut forged = change(1, "done");
    forged["completed_by"] = json!("a");
    assert!(write(&mut c, "b", forged).is_err());
    let command = change(1, "done");
    let original = write(&mut c, "b", command.clone()).unwrap();
    let first = fact(&c);
    assert_eq!(first.1.as_deref(), Some("b"));
    assert!(DateTime::parse_from_rfc3339(first.0.as_ref().unwrap()).is_ok());
    write(&mut c,"a",json!({"op":"task_update","request_id":uuid(),"task_id":t,"expected_version":2,"result":"补上成果说明"})).unwrap();
    assert_eq!(first, fact(&c));
    write(&mut c, "c", change(3, "todo")).unwrap();
    assert_eq!(fact(&c), (None, None));
    assert_eq!(write(&mut c, "b", command).unwrap(), original);
    assert_eq!(fact(&c), (None, None));
    write(&mut c, "c", change(4, "done")).unwrap();
    assert_eq!(fact(&c).1.as_deref(), Some("c"));
}

#[test]
fn old_team_upgrade_preserves_work_receipts_sources_and_event_order() {
    for version in [1, 2] {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("old.db");
        let mut c = Connection::open(&path).unwrap();
        c.execute_batch(db::SCHEMA).unwrap();
        c.execute(
            "INSERT INTO team_meta VALUES(1,'team',?1,?2)",
            params![ORIGIN, CLIENT],
        )
        .unwrap();
        c.pragma_update(None, "application_id", 0x5742544D).unwrap();
        c.pragma_update(None, "user_version", version).unwrap();
        c.execute_batch("INSERT INTO members VALUES('a','a','a','a');
            INSERT INTO projects VALUES('p','demo','g','s','exit','','a',1,'now');
            INSERT INTO tasks VALUES('t','p','work','why','test','a','assigned','done','','','','',NULL,2,'now');
            INSERT INTO events VALUES(41,'e','p','t','a','a','member','task_update','finish','now');").unwrap();
        let change = json!({"op":"task_update","task_id":"t","status":"done","request_id":"before","expected_version":1});
        let receipt = json!({"project_id":"p","task_id":"t","version":2});
        c.execute(
            "INSERT INTO change_receipts VALUES('a','before',?1,?2)",
            params![hash(change.to_string().as_bytes()), receipt.to_string()],
        )
        .unwrap();
        if version == 2 {
            c.execute_batch("ALTER TABLE tasks ADD COLUMN done_at TEXT; ALTER TABLE tasks ADD COLUMN completed_by TEXT REFERENCES members(id);
            UPDATE tasks SET done_at='2026-12-01T04:00:00Z',completed_by='a';").unwrap();
        }
        assert!(db::init(&path, "https://different.invalid", CLIENT).is_err());
        assert_eq!(
            c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        assert_eq!(db::init(&path, ORIGIN, CLIENT).unwrap(), "team");
        assert_eq!(db::init(&path, ORIGIN, CLIENT).unwrap(), "team");
        assert_eq!(write(&mut c, "a", change).unwrap(), receipt);
        assert_eq!(
            c.query_row("SELECT seq FROM events WHERE id='e'", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            41
        );
        let fact:(Option<String>,Option<String>,Option<String>)=c.query_row("SELECT done_at,completed_by,completed_via FROM tasks WHERE id='t' AND status='done'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(
            fact,
            if version == 1 {
                (None, None, None)
            } else {
                (
                    Some("2026-12-01T04:00:00Z".into()),
                    Some("a".into()),
                    Some("member".into()),
                )
            }
        );
        project(&mut c);
        assert_eq!(
            c.query_row("SELECT max(seq) FROM events", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );
    }
}

#[test]
fn revoked_or_expired_delegation_can_neither_act_nor_replay() {
    let (_d, _p, mut c) = sample();
    let p = project(&mut c);
    let mut grants = Vec::new();
    let parent = hash(b"parent");
    c.execute(
        "INSERT INTO sessions VALUES(?1,'a','g',?2)",
        params![parent, Utc::now().timestamp() + 60],
    )
    .unwrap();
    let me = db::session(&c, &parent).unwrap();
    let body = json!({"op":"material_create","request_id":"same","project_id":p,"kind":"handoff","title":"进度","body":"剩下一项"});
    for _ in 0..3 {
        let grant = delegation::issue(
            &c,
            &me,
            &parent,
            &json!({"project_id":p,"label":"本人","scopes":["read","materials"]}),
        )
        .unwrap();
        let key = hash(grant["agent_token"].as_str().unwrap().as_bytes());
        assert!(db::session(&c, &key).is_err());
        let agent = delegation::session(&c, &key, true).unwrap();
        let tx = c.transaction().unwrap();
        assert!(projects::receipt(&tx, &agent, &body).unwrap().is_none());
        let result = projects::change(&tx, &agent, &body).unwrap();
        assert_eq!(projects::change(&tx, &agent, &body).unwrap(), result);
        tx.commit().unwrap();
        grants.push((key, grant["grant"]["id"].clone()));
    }
    assert!(projects::receipt(&c, &me, &body).unwrap().is_none());
    let revoke = json!({"delegation_id":grants[0].1});
    delegation::revoke(&c, &me, &revoke).unwrap();
    assert!(delegation::session(&c, &grants[0].0, true).is_err());
    c.execute(
        "UPDATE delegations SET expires_at=?1 WHERE token_hash=?2",
        params![Utc::now().timestamp(), grants[1].0],
    )
    .unwrap();
    assert!(delegation::session(&c, &grants[1].0, true).is_err());
    assert!(delegation::session(&c, &grants[2].0, true).is_ok());
    c.execute("UPDATE sessions SET expires_at=0", []).unwrap();
    assert!(delegation::session(&c, &grants[2].0, true).is_err());
    c.execute("DELETE FROM sessions", []).unwrap();
    c.execute(
        "INSERT INTO sessions VALUES(?1,'a','g',?2)",
        params![parent, Utc::now().timestamp() + 60],
    )
    .unwrap();
    assert!(delegation::session(&c, &grants[2].0, true).is_err());
}

#[test]
fn bytes_verified_before_delivery_and_author_is_unchanged_after_owner_edit() {
    let (_d, _p, mut c) = sample();
    let p = project(&mut c);
    let first=write(&mut c,"b",json!({"op":"material_create","request_id":uuid(),"project_id":p,"kind":"attachment","title":"稿","filename":"稿.bin","content_base64":"AQID"})).unwrap();
    for (ver, actor) in [(1, "a"), (2, "b")] {
        write(&mut c,actor,json!({"op":"material_update","request_id":uuid(),"material_id":first["material_id"],"expected_version":ver,"title":format!("稿 {ver}")})).unwrap();
    }
    c.execute(
        "INSERT INTO sessions VALUES(X'00','b','g',?1)",
        [Utc::now().timestamp() + 60],
    )
    .unwrap();
    let b = db::session(&c, &[0]).unwrap();
    let q = json!({"material_id":first["material_id"],"version":1});
    assert_eq!(
        materials::get(&c, &b, &q).unwrap()["content_base64"],
        "AQID"
    );
    c.execute(
        "UPDATE material_versions SET content=X'010205' WHERE version=1",
        [],
    )
    .unwrap();
    assert_eq!(materials::get(&c, &b, &q).unwrap_err().1, "integrity");
    assert_eq!(materials::list(&c, &b).unwrap()[0]["author_id"], "b");
}
#[test]
fn early_materials_database_keeps_versions_and_does_not_infer_text_authors() {
    let (_d, path, mut c) = sample();
    let p = project(&mut c);
    let t = task(&mut c, &p, "交接测试", vec![]);
    let flow=write(&mut c,"a",json!({"op":"material_create","project_id":p,"request_id":uuid(),
        "kind":"workflow","title":"原流程","inputs":"资料","scenario":"交接","outputs":"结果","body":"对照实际操作"})).unwrap();
    let mid = flow["material_id"].clone();
    let used=write(&mut c,"a",json!({"op":"workflow_use","task_id":t,"material_id":mid,"material_version":1,"request_id":uuid()})).unwrap();
    write(&mut c,"a",json!({"op":"material_update","material_id":mid,"expected_version":1,"title":"更新流程名称","request_id":uuid()})).unwrap();
    c.execute_batch("DROP TABLE task_text_sources; UPDATE tasks SET progress='历史进展';")
        .unwrap();
    drop(c);
    db::init(&path, ORIGIN, CLIENT).unwrap();
    let mut c = Connection::open(&path).unwrap();
    c.execute(
        "INSERT INTO sessions VALUES(X'AA','a','g',?1)",
        [Utc::now().timestamp() + 60],
    )
    .unwrap();
    let me = db::session(&c, &[0xAA]).unwrap();
    let records = materials::uses(&c, &me).unwrap();
    assert_eq!(records[0]["material_title"], "原流程");
    assert_eq!(records[0]["id"], used["use_id"]);
    assert_eq!(
        materials::list(&c, &me).unwrap()[0]["title"],
        "更新流程名称"
    );
    write(
        &mut c,
        "c",
        json!({"op":"task_update","request_id":uuid(),"task_id":t,"expected_version":1,
        "result":"新结果","progress":"历史进展"}),
    )
    .unwrap();
    write(
        &mut c,
        "b",
        json!({"op":"task_update","request_id":uuid(),"task_id":t,"expected_version":2,
        "result":"新结果","status":"done"}),
    )
    .unwrap();
    let sources = projects::rows(
        &c,
        "SELECT task_id,field,actor_id,via FROM task_text_sources",
        [],
    )
    .unwrap();
    assert_eq!(
        sources,
        vec![json!({"task_id":t,"field":"result","actor_id":"c","via":"member"})]
    );
    write(&mut c,"c",json!({"op":"task_update","request_id":uuid(),"task_id":t,"expected_version":3,"result":""})).unwrap();
    assert!(
        projects::rows(&c, "SELECT task_id FROM task_text_sources", [])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn earlier_v3_can_apply_only_stage_or_only_tasks_without_changing_the_other() {
    let (_d, path, mut c) = sample();
    let p = project(&mut c);
    let t = task(&mut c, &p, "制作", vec![]);
    let d = write(
        &mut c,
        "b",
        json!({"op":"material_create","request_id":uuid(),
        "kind":"decision","project_id":p,"title":"只验证启动","body":"仍缺旧版数据"}),
    )
    .unwrap();
    c.execute_batch("DROP TABLE decision_actions;").unwrap();
    drop(c);
    db::init(&path, ORIGIN, CLIENT).unwrap();
    let mut c = Connection::open(path).unwrap();
    let input = json!({"op":"decision_apply","project_id":p,"project_version":1,"material_id":d["material_id"],
        "expected_version":1,"request_id":uuid(),"tasks":[],"exit_criteria":"首次启动成功"});
    let r = write(&mut c, "a", input).unwrap();
    assert_eq!(r["version"], 2);
    let actions =
        projects::rows(&c, "SELECT stage_json,tasks_json FROM decision_actions", []).unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0]["tasks_json"], "[]");
    assert!(actions[0]["stage_json"]
        .as_str()
        .unwrap()
        .contains("第一次试玩"));
    let b = json!({"op":"decision_apply","project_id":p,"project_version":2,"material_id":d["material_id"],
        "expected_version":1,"request_id":uuid(),"tasks":[{"task_id":t,"expected_version":1,"acceptance":"可首次启动"}]});
    let r = write(&mut c, "a", b).unwrap();
    assert_eq!(r["version"], 2);
    let rows = projects::rows(
        &c,
        "SELECT stage_json,tasks_json FROM decision_actions ORDER BY rowid",
        [],
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["stage_json"], V::Null);
    assert!(rows[1]["tasks_json"].as_str().unwrap().contains("可运行"));
    let r = write(
        &mut c,
        "b",
        json!({"op":"task_update","task_id":t,"request_id":uuid(),
        "expected_version":2,"progress":"已开始"}),
    )
    .unwrap();
    assert_eq!(r["version"], 3);
}

#[test]
fn current_phase_and_legacy_project_share_versions_without_losing_the_schedule() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let phase: String = c
        .query_row("SELECT current_phase_id FROM projects", [], |r| r.get(0))
        .unwrap();
    let update = json!({"op":"phase_update","phase_id":phase,"request_id":uuid(),"reason":"定档","expected_version":1,"start_date":"2028-02-29","end_date":"2028-03-02","due_date":"2028-03-01"});
    assert_eq!(write(&mut c, "b", update.clone()).unwrap_err().0, 403);
    let changed = write(&mut c, "a", update.clone()).unwrap();
    assert_eq!(changed["project_version"], 2);
    let legacy_project = projects::one(&c, projects::PROJECT, &p).unwrap();
    assert_eq!(legacy_project["stage_reason"], "");
    assert_eq!(write(&mut c, "a", update.clone()).unwrap(), changed);
    let mut legacy = json!({"op":"project_update","project_id":p,"stage":"试玩","expected_version":1,"reason":"旧端调整","request_id":uuid()});
    assert_eq!(write(&mut c, "a", legacy.clone()).unwrap_err().0, 409);
    legacy["expected_version"] = json!(2);
    write(&mut c, "a", legacy).unwrap();
    let mut stale = update;
    stale["request_id"] = json!(uuid());
    stale["expected_version"] = json!(2);
    assert_eq!(write(&mut c, "a", stale).unwrap_err().0, 409);
    let mut data = json!({});
    planning::attach(&c, &mut data).unwrap();
    let row = &data["phases"][0];
    assert_eq!(row["version"], 3);
    assert_eq!(row["title"], "试玩");
    assert_eq!(row["start_date"], "2028-02-29");
    assert_eq!(row["end_date"], "2028-03-02");
    assert_eq!(row["due_date"], "2028-03-01");
    assert_eq!(count(&c), 3);
}

#[test]
fn tasks_keep_commitments_and_only_accept_milestones_in_their_project() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let other = project(&mut c);
    let m = write(
        &mut c,
        "a",
        json!({"op":"milestone_create","request_id":uuid(),"project_id":p,
        "owner_id":"b","title":"首测","acceptance":"可以运行","target_date":"2028-03-03"}),
    )
    .unwrap();
    let t = task(&mut c, &p, "配置", vec![]);
    let wrong = task(&mut c, &other, "美术", vec![]);
    let mut change = json!({"op":"task_update","task_id":wrong,"expected_version":1,"milestone_id":m["milestone_id"],"request_id":uuid(),"due_date":"2028-03-01","planned_end":"2028-03-03"});
    assert!(write(&mut c, "b", change.clone()).is_err());
    change["task_id"] = json!(t);
    write(&mut c, "b", change).unwrap();
    for bad in ["2028-03-04", "2028-02-30", "0000-01-01", "2028-2-4"] {
        assert!(write(&mut c,"a",json!({"op":"task_update","task_id":t,"expected_version":2,"request_id":uuid(),"planned_start":bad})).is_err());
    }
    write(&mut c,"b",json!({"op":"task_update","task_id":t,"expected_version":2,"request_id":uuid(),"progress":"旧端更新"})).unwrap();
    let row = projects::one(
        &c,
        "SELECT id,planned_start,planned_end,due_date,milestone_id,version FROM tasks",
        &t,
    )
    .unwrap();
    assert_eq!(row["planned_start"], V::Null);
    assert_eq!(row["planned_end"], "2028-03-03");
    assert_eq!(row["due_date"], "2028-03-01");
    assert_eq!(row["milestone_id"], m["milestone_id"]);
    assert_eq!(row["version"], 3);
}
