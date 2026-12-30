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
    let response = projects::change(&tx, &subject, &b, None)?;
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
fn permanent_delegation_survives_reopen_but_not_logout() {
    let (_tmp, path, mut c) = sample();
    let project = project(&mut c);
    let parent = hash(b"persistent member");
    c.execute(
        "INSERT INTO sessions VALUES(?1,'a','g',?2)",
        params![parent, NO_EXPIRY],
    )
    .unwrap();
    let me = db::session(&c, &parent).unwrap();
    let grant = delegation::issue(
        &c,
        &me,
        &parent,
        &json!({"project_id":project,"label":"本人","scopes":["read"]}),
    )
    .unwrap();
    let key = hash(grant["agent_token"].as_str().unwrap().as_bytes());
    assert_eq!(grant["grant"]["expires_at"], "9999-12-31T00:00:00.000Z");
    drop(c);
    let c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let agent = delegation::session(&c, &key, true).unwrap();
    assert_eq!(agent.project(), Some(project.as_str()));
    assert_eq!(delegation::list(&c, &me).unwrap()[0], grant["grant"]);
    c.execute("DELETE FROM sessions WHERE token_hash=?1", [&parent])
        .unwrap();
    assert!(db::session(&c, &parent).is_err());
    assert!(delegation::session(&c, &key, true).is_err());
    assert_eq!(delegation::list(&c, &me).unwrap()[0]["revoked"], true);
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
        let result = projects::change(&tx, &agent, &body, None).unwrap();
        assert_eq!(projects::change(&tx, &agent, &body, None).unwrap(), result);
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
    planning::attach(&c, &mut data, None).unwrap();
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

// Use the actual V4 layout, including old delivery and authorization records.
#[test]
fn v4_upgrade_keeps_links_login_and_receipts() {
    let (_tmp, path, mut c) = sample();
    let p = project(&mut c);
    let decision=write(&mut c,"a",json!({"op":"material_create","project_id":p,"kind":"decision","title":"调整","body":"讨论确认","request_id":uuid()})).unwrap();
    write(&mut c,"a",json!({"op":"decision_apply","project_id":p,"material_id":decision["material_id"],"expected_version":1,"project_version":1,"tasks":[],"exit_criteria":"新目标","request_id":uuid()})).unwrap();
    let mid=write(&mut c,"a",json!({"op":"milestone_create","request_id":uuid(),"project_id":p,"title":"节点","acceptance":"可运行","owner_id":"b"})).unwrap();
    let b = json!({"op":"task_create","request_id":uuid(),"project_id":p,"title":"设计","purpose":"说明","acceptance":"可读","milestone_id":mid["milestone_id"],"planned_end":"2027-02-15"});
    let receipt = write(&mut c, "b", b.clone()).unwrap();
    let grant = agent_key(&c, "b", &p, &["read"]);
    let events = count(&c);
    c.execute_batch(
        "ALTER TABLE tasks DROP COLUMN board_id; DROP TABLE team_boards;
        ALTER TABLE decision_actions DROP COLUMN via;
        ALTER TABLE delegations DROP COLUMN snapshot_version; PRAGMA user_version=4;",
    )
    .unwrap();
    drop(c);
    for _ in 0..2 {
        db::init(&path, ORIGIN, CLIENT).unwrap();
    }
    let mut c = Connection::open(path).unwrap();
    assert_eq!(
        c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        5
    );
    let me = delegation::session(&c, &grant, true).unwrap();
    assert!(!me.agent.as_ref().unwrap().reads_planning());
    let parent: Vec<u8> = c
        .query_row("SELECT parent_hash FROM delegations", [], |r| r.get(0))
        .unwrap();
    let member = db::session(&c, &parent).unwrap();
    let snapshot = projects::snapshot(&c, "team", "小组", &member).unwrap();
    assert_eq!(snapshot["decision_actions"][0]["via"], "member");
    assert_eq!(write(&mut c, "b", b).unwrap(), receipt);
    assert_eq!(count(&c), events);
    let row = projects::rows(
        &c,
        "SELECT planned_end,milestone_id,board_id FROM tasks",
        [],
    )
    .unwrap();
    assert_eq!(
        row[0],
        json!({"planned_end":"2027-02-15","milestone_id":mid["milestone_id"],"board_id":null})
    );
    assert!(projects::rows(&c, "PRAGMA foreign_key_check", [])
        .unwrap()
        .is_empty());
}

fn batch(p: &str) -> V {
    json!({"op":"task_batch_create","project_id":p,"request_id":uuid(),"title":"测试","purpose":"独立检查","acceptance":"交回结果","assignee_ids":["b","c"],"planned_start":"2027-02-01","planned_end":"2027-02-15","due_date":"2027-02-12"})
}

#[test]
fn batch_is_atomic_idempotent_and_independent() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let other = project(&mut c);
    let dep = task(&mut c, &p, "依赖", vec![]);
    let foreign = task(&mut c, &other, "外部", vec![]);
    let mut b = batch(&p);
    b["depends_on"] = json!([dep]);
    let before = count(&c);
    for patch in [
        json!({"assignee_ids":[]}),
        json!({"assignee_ids":["b","b"]}),
        json!({"assignee_ids":["b",null]}),
        json!({"assignee_ids":["b","missing"]}),
        json!({"assignee_ids":vec!["a";65]}),
        json!({"assignee_id":"b"}),
        json!({"planned_start":"2027-02-17"}),
        json!({"due_date":"2027-02-29"}),
        json!({"milestone_id":"missing"}),
        json!({"title":" "}),
        json!({"depends_on":[foreign]}),
        json!({"depends_on":[dep,dep]}),
    ] {
        let mut invalid = b.clone();
        invalid
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert_eq!(write(&mut c, "b", invalid).unwrap_err().0, 422);
    }
    assert_eq!(count(&c), before);
    assert_eq!(
        projects::rows(&c, "SELECT id FROM tasks", [])
            .unwrap()
            .len(),
        2
    );
    let ack = write(&mut c, "b", b.clone()).unwrap();
    assert_eq!(ack["version"], 1);
    assert_eq!(ack["task_ids"].as_array().unwrap().len(), 2);
    assert_eq!(write(&mut c, "b", b.clone()).unwrap(), ack);
    b["title"] = json!("改名");
    assert_eq!(write(&mut c, "b", b).unwrap_err().0, 409);
    assert_eq!(count(&c), before + 1);
    let ids = &ack["task_ids"];
    assert_ne!(ids[0], ids[1]);
    let done = json!({"op":"task_update","task_id":ids[0],"expected_version":1,"status":"done","request_id":uuid()});
    assert_eq!(write(&mut c, "b", done.clone()).unwrap_err().0, 409);
    write(&mut c,"a",json!({"op":"task_update","task_id":dep,"expected_version":1,"status":"done","request_id":uuid()})).unwrap();
    write(&mut c, "b", done).unwrap();
    let rows=projects::rows(&c,"SELECT id,status,version,assignee_id,assignment,planned_start,planned_end,due_date FROM tasks JOIN dependencies ON task_id=id ORDER BY assignee_id",[]).unwrap();
    assert_eq!(rows.len(), 2);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["id"], ids[i]);
        assert_eq!(row["assignment"], "assigned");
        assert_eq!(row["assignee_id"], ["b", "c"][i]);
        assert_eq!(row["status"], ["done", "todo"][i]);
        assert_eq!(row["version"], [2, 1][i]);
        for key in ["planned_start", "planned_end", "due_date"] {
            assert_eq!(row[key], batch(&p)[key]);
        }
    }
}

#[test]
fn boards_keep_historical_links_and_require_active_targets() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let other = project(&mut c);
    let create = json!({"op":"board_create","project_id":p,"request_id":uuid(),"name":"美术"});
    assert_eq!(write(&mut c, "b", create.clone()).unwrap_err().0, 403);
    let board = write(&mut c, "a", create).unwrap()["board_id"].clone();
    let mut update = json!({"op":"board_update","board_id":board,"request_id":uuid(),"expected_version":1,"name":"程序","sort_order":-1,"color":"#11aa00"});
    for bad in [json!(-1), json!(101), json!(1.5), json!("88"), json!(true)] {
        update["manual_progress"] = bad;
        assert_eq!(write(&mut c, "a", update.clone()).unwrap_err().0, 422);
    }
    update["manual_progress"] = json!(0);
    write(&mut c, "a", update.clone()).unwrap();
    update["request_id"] = json!(uuid());
    assert_eq!(write(&mut c, "a", update.clone()).unwrap_err().0, 409);
    let mut data = json!({});
    planning::attach(&c, &mut data, Some(&p)).unwrap();
    assert_eq!(data["boards"][0]["manual_progress"], 0);
    assert_eq!(data["boards"][0]["name"], "程序");
    update["expected_version"] = json!(2);
    update["manual_progress"] = V::Null;
    write(&mut c, "a", update).unwrap();
    let mut b = batch(&other);
    b["board_id"] = board.clone();
    assert_eq!(write(&mut c, "a", b.clone()).unwrap_err().0, 422);
    b["project_id"] = json!(p);
    let tid = write(&mut c, "a", b).unwrap()["task_ids"][0].clone();
    write(
        &mut c,
        "a",
        json!({"op":"board_delete","board_id":board,"request_id":uuid(),"expected_version":3}),
    )
    .unwrap();
    planning::attach(&c, &mut data, Some(&p)).unwrap();
    assert!(data["boards"][0]["manual_progress"].is_null());
    assert_eq!(data["boards"][0]["deleted"], 1);
    let t = task(&mut c, &p, "独立", vec![]);
    let mut edit = json!({"op":"task_update","task_id":t,"request_id":uuid(),"expected_version":1,"board_id":board,"purpose":"校对"});
    assert_eq!(write(&mut c, "b", edit.clone()).unwrap_err().0, 422);
    edit["task_id"] = tid.clone();
    write(&mut c, "b", edit).unwrap();
    let row = projects::one(&c, "SELECT board_id FROM tasks", tid.as_str().unwrap()).unwrap();
    assert_eq!(row["board_id"], board);
    write(&mut c,"b",json!({"op":"task_update","task_id":tid,"expected_version":2,"request_id":uuid(),"board_id":null})).unwrap();
    let mut invalid = batch(&p);
    invalid["board_id"] = board;
    assert_eq!(write(&mut c, "a", invalid).unwrap_err().0, 422);
}

fn agent_key(c: &Connection, member: &str, project: &str, scopes: &[&str]) -> Vec<u8> {
    hash(agent_token(c, member, project, scopes).as_bytes())
}
fn agent_token(c: &Connection, member: &str, project: &str, scopes: &[&str]) -> String {
    let parent = hash(uuid().as_bytes());
    c.execute(
        "INSERT INTO sessions VALUES(?1,?2,'g',?3)",
        params![parent, member, i64::MAX],
    )
    .unwrap();
    let me = db::session(c, &parent).unwrap();
    let grant = delegation::issue(
        c,
        &me,
        &parent,
        &json!({"project_id":project,"label":"测试","scopes":scopes}),
    )
    .unwrap();
    grant["agent_token"].as_str().unwrap().to_owned()
}
fn delegated(c: &mut Connection, key: &[u8], b: &V) -> Api<V> {
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let me = delegation::session(&tx, key, true)?;
    let out = projects::change(&tx, &me, b, None)?;
    tx.commit()?;
    Ok(out)
}

// Drive the real routes, Bearer parsing and transaction checks without TCP.
// Only the forum's answer for this member and parent grant is supplied locally.
fn agent_api(path: &std::path::Path, member: &str) -> Router {
    let team_id = Connection::open(path)
        .unwrap()
        .query_row("SELECT team_id FROM team_meta", [], |r| r.get(0))
        .unwrap();
    router(Arc::new(Service {
        forum: forum::Portal::for_test(ORIGIN, CLIENT, member, "g"),
        db: path.to_owned(),
        team_id,
        team_name: "小组".into(),
    }))
}

async fn agent_request(api: &Router, token: &str, change: Option<&V>, status: StatusCode) -> V {
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;
    let request = Request::builder().header(header::AUTHORIZATION, format!("Bearer {token}"));
    let request = match change {
        None => request.uri("/v1/agent/snapshot").body(Body::empty()),
        Some(body) => request
            .method("POST")
            .uri("/v1/agent/change")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
    };
    let response = api.clone().oneshot(request.unwrap()).await.unwrap();
    assert_eq!(response.status(), status);
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn add_snapshot_history(c: &mut Connection, p: &str) {
    let phase = projects::one(c, projects::PROJECT, p).unwrap()["current_phase_id"].clone();
    let mut apply = |mut body: V| {
        body["request_id"] = json!(uuid());
        write(c, "a", body).unwrap()
    };
    apply(
        json!({"op":"project_update","project_id":p,"expected_version":1,
        "goal":"准备发布","reason":"项目调整依据"}),
    );
    apply(
        json!({"op":"phase_update","phase_id":phase,"expected_version":1,
        "exit_criteria":"交付原型","reason":"阶段调整依据"}),
    );
    let mid = apply(
        json!({"op":"milestone_create","project_id":p,"phase_id":phase,
        "owner_id":"b","title":"检查点","acceptance":"可运行"}),
    )["milestone_id"]
        .clone();
    apply(
        json!({"op":"milestone_finish","milestone_id":mid,"expected_version":1,"result":"首次通过"}),
    );
    apply(
        json!({"op":"milestone_reopen","milestone_id":mid,"expected_version":2,"reason":"重开依据"}),
    );
    let board = apply(json!({"op":"board_create","project_id":p,"name":"程序"}));
    apply(
        json!({"op":"task_create","project_id":p,"title":"核对","purpose":"交付","acceptance":"可读",
        "planned_start":"2027-02-01","planned_end":"2027-02-12","due_date":"2027-02-15",
        "milestone_id":mid,"board_id":board["board_id"]}),
    );
    let doc = apply(
        json!({"op":"material_create","project_id":p,"kind":"decision","title":"范围","body":"公开决定"}),
    );
    apply(
        json!({"op":"decision_apply","project_id":p,"project_version":3,
        "material_id":doc["material_id"],"expected_version":1,"exit_criteria":"交付正式版","tasks":[]}),
    );
}

fn check_plan(view: &V) {
    assert_eq!(
        view["projects"][0]["current_phase_id"],
        view["phases"][0]["id"]
    );
    assert!(view["phases"][0]["id"].is_string());
    assert_eq!(view["milestones"][0]["title"], "检查点");
    assert_eq!(view["boards"][0]["name"], "程序");
    let task = &view["tasks"][0];
    assert_eq!(task["planned_start"], "2027-02-01");
    assert_eq!(task["planned_end"], "2027-02-12");
    assert_eq!(task["milestone_id"], view["milestones"][0]["id"]);
    assert_eq!(task["board_id"], view["boards"][0]["id"]);
}

fn check_management(view: &V, visible: bool) {
    let events = view["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["kind"] == "task_create"));
    assert_eq!(view["materials"][0]["body"], "公开决定");
    assert_eq!(view["tasks"][0]["due_date"], "2027-02-15");
    for kind in [
        "phase_update",
        "project_update",
        "milestone_create",
        "milestone_finish",
        "milestone_reopen",
        "board_create",
        "decision_apply",
    ] {
        assert_eq!(events.iter().any(|e| e["kind"] == kind), visible, "{kind}");
    }
    let raw = view.to_string();
    for reason in [
        "项目调整依据",
        "阶段调整依据",
        "重开依据",
        "关键决定《范围》第 1 版",
    ] {
        assert_eq!(raw.contains(reason), visible, "{reason}");
    }
    if visible {
        let stage = &view["decision_actions"][0]["stage"];
        assert_eq!(stage["previous_reason"], "阶段调整依据");
        assert_eq!(stage["reason"], "关键决定《范围》第 1 版");
        assert_eq!(view["projects"][0]["stage_reason"], stage["reason"]);
    } else {
        assert!(view["projects"][0].get("stage_reason").is_none());
        assert_eq!(view["decision_actions"], json!([]));
    }
}

#[tokio::test]
async fn snapshot_v4_migration_requires_explicit_regrant_for_planning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v4.db");
    let mut c = Connection::open(&path).unwrap();
    let tx = c.transaction().unwrap();
    db::migrate_through_v4(&tx, ORIGIN, CLIENT).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        c.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    c.execute_batch("INSERT INTO members VALUES('a','a','a','a'),('b','b','b','b');")
        .unwrap();
    let p = project(&mut c);
    let parent = hash(b"v4 parent");
    let old = token().unwrap();
    c.execute(
        "INSERT INTO sessions VALUES(?1,'a','g',?2)",
        params![parent, NO_EXPIRY],
    )
    .unwrap();
    c.execute(
        "INSERT INTO delegations VALUES('old','a',?1,'V4','[\"read\"]',?2,?3,?4,0)",
        params![p, NO_EXPIRY, hash(old.as_bytes()), parent],
    )
    .unwrap();
    c.execute("INSERT INTO tasks(id,project_id,title,purpose,acceptance,assignment,status,blocked_reason,
        help_needed,progress,result,due_date,version,updated_at,planned_start,planned_end)
        VALUES('old-task',?1,'原任务','检查','可运行','unassigned','todo','','','','','2027-02-15',1,
        '2026-01-01','2027-01-01','2027-01-02')",[&p]).unwrap();
    drop(c);

    db::init(&path, ORIGIN, CLIENT).unwrap();
    let mut c = Connection::open(&path).unwrap();
    add_snapshot_history(&mut c, &p);
    let api = agent_api(&path, "a");
    let before = agent_request(&api, &old, None, StatusCode::OK).await;
    assert_eq!(before["grant"]["id"], "old");
    assert_eq!(before["tasks"].as_array().unwrap().len(), 2);
    for key in ["phases", "milestones", "boards"] {
        assert!(before.get(key).is_none(), "{key}");
    }
    assert!(before["projects"][0].get("current_phase_id").is_none());
    for task in before["tasks"].as_array().unwrap() {
        for key in ["planned_start", "planned_end", "milestone_id", "board_id"] {
            assert!(task.get(key).is_none(), "{key}");
        }
    }
    check_management(&before, false);

    let me = db::session(&c, &parent).unwrap();
    let fresh = delegation::issue(
        &c,
        &me,
        &parent,
        &json!({"project_id":p,"label":"V5","scopes":["read"]}),
    )
    .unwrap();
    db::init(&path, ORIGIN, CLIENT).unwrap();
    let renewed = agent_request(
        &api,
        fresh["agent_token"].as_str().unwrap(),
        None,
        StatusCode::OK,
    )
    .await;
    check_plan(&renewed);
    check_management(&renewed, false);
    assert_eq!(renewed["tasks"][1]["planned_start"], "2027-01-01");
    let after = agent_request(&api, &old, None, StatusCode::OK).await;
    assert_eq!(after["tasks"], before["tasks"]);
    assert_eq!(after["projects"], before["projects"]);
    for key in ["phases", "milestones", "boards"] {
        assert!(after.get(key).is_none(), "{key}");
    }
    check_management(&after, false);
}

#[tokio::test]
async fn snapshot_unmarked_v5_grant_does_not_infer_visibility_from_manage() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    add_snapshot_history(&mut c, &p);
    let token = agent_token(&c, "a", &p, &["read", "manage"]);
    // Early V5 had explicit write scopes but no per-grant snapshot version.
    c.execute_batch("ALTER TABLE delegations DROP COLUMN snapshot_version;")
        .unwrap();
    drop(c);
    db::init(&path, ORIGIN, CLIENT).unwrap();
    let api = agent_api(&path, "a");
    let view = agent_request(&api, &token, None, StatusCode::OK).await;
    assert!(view.get("phases").is_none());
    check_management(&view, false);
    let change =
        json!({"op":"board_create","project_id":p,"name":"已授权写入","request_id":uuid()});
    agent_request(&api, &token, Some(&change), StatusCode::OK).await;
}

#[tokio::test]
async fn snapshot_v5_read_tasks_and_owner_manage_have_distinct_access() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    add_snapshot_history(&mut c, &p);
    let api = agent_api(&path, "a");
    for scopes in [&["read"][..], &["read", "tasks"], &["read", "manage"]] {
        let token = agent_token(&c, "a", &p, scopes);
        let view = agent_request(&api, &token, None, StatusCode::OK).await;
        check_plan(&view);
        check_management(&view, scopes.contains(&"manage"));
    }
}

#[tokio::test]
async fn snapshot_non_owner_manage_excludes_history_and_denies_writes() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    add_snapshot_history(&mut c, &p);
    let api = agent_api(&path, "b");
    let token = agent_token(&c, "b", &p, &["read", "manage"]);
    let view = agent_request(&api, &token, None, StatusCode::OK).await;
    check_plan(&view);
    check_management(&view, false);
    let change = json!({"op":"board_create","project_id":p,"name":"新板块","request_id":uuid()});
    agent_request(&api, &token, Some(&change), StatusCode::FORBIDDEN).await;
}

#[tokio::test]
async fn snapshot_owner_change_immediately_hides_history_and_denies_replay() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    add_snapshot_history(&mut c, &p);
    let api = agent_api(&path, "a");
    let token = agent_token(&c, "a", &p, &["read", "manage"]);
    let change = json!({"op":"board_create","project_id":p,"name":"新板块","request_id":uuid()});
    agent_request(&api, &token, Some(&change), StatusCode::OK).await;
    let before = agent_request(&api, &token, None, StatusCode::OK).await;
    check_management(&before, true);
    c.execute("UPDATE projects SET owner_id='b' WHERE id=?1", [&p])
        .unwrap();
    let after = agent_request(&api, &token, None, StatusCode::OK).await;
    assert_eq!(after["projects"][0]["owner_id"], "b");
    check_plan(&after);
    check_management(&after, false);
    agent_request(&api, &token, Some(&change), StatusCode::FORBIDDEN).await;
    let new_change =
        json!({"op":"board_create","project_id":p,"name":"另一板块","request_id":uuid()});
    agent_request(&api, &token, Some(&new_change), StatusCode::FORBIDDEN).await;
}

fn material_revision(c: &mut Connection, project: &str, author: &str) -> V {
    let first = write(
        c,
        author,
        json!({"op":"material_create","request_id":uuid(),"project_id":project,
            "kind":"resource","title":"资料","body":"初稿"}),
    )
    .unwrap();
    json!({"op":"material_update","request_id":uuid(),"material_id":first["material_id"],
        "expected_version":1,"body":"修订稿"})
}

#[tokio::test]
async fn material_update_rechecks_ownership_before_replay_but_preserves_author_access() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    let api = agent_api(&path, "a");
    let token = agent_token(&c, "a", &p, &["read", "materials", "manage"]);
    let other = material_revision(&mut c, &p, "b");
    let own = material_revision(&mut c, &p, "a");
    let receipt = agent_request(&api, &token, Some(&other), StatusCode::OK).await;
    assert_eq!(receipt["version"], 2);

    c.execute("UPDATE projects SET owner_id='c' WHERE id=?1", [&p])
        .unwrap();
    let denied = agent_request(&api, &token, Some(&other), StatusCode::FORBIDDEN).await;
    assert_eq!(denied["code"], DENIED.1);
    let version: i64 = c
        .query_row(
            "SELECT version FROM materials WHERE id=?1",
            [other["material_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, 2);

    let receipt = agent_request(&api, &token, Some(&own), StatusCode::OK).await;
    assert_eq!(receipt["version"], 2);
    assert_eq!(
        agent_request(&api, &token, Some(&own), StatusCode::OK).await,
        receipt
    );
}

#[tokio::test]
async fn material_update_requires_manage_for_others_and_a_target_in_the_granted_project() {
    let (_dir, path, mut c) = sample();
    let p = project(&mut c);
    let q = project(&mut c);
    let api = agent_api(&path, "a");
    let author = agent_token(&c, "a", &p, &["read", "materials"]);
    let manager = agent_token(&c, "a", &p, &["read", "materials", "manage"]);
    let other = material_revision(&mut c, &p, "b");
    let foreign = material_revision(&mut c, &q, "a");
    let mut missing = foreign.clone();
    missing["material_id"] = json!(uuid());
    for (token, change) in [(&author, &other), (&manager, &foreign), (&manager, &missing)] {
        let denied = agent_request(&api, token, Some(change), StatusCode::FORBIDDEN).await;
        assert_eq!(denied["code"], DENIED.1);
    }
    missing.as_object_mut().unwrap().remove("material_id");
    let invalid = agent_request(
        &api,
        &manager,
        Some(&missing),
        StatusCode::UNPROCESSABLE_ENTITY,
    )
    .await;
    assert_eq!(invalid["code"], INVALID.1);
}

#[test]
fn scoped_ai_assign_tasks_and_manage_are_checked_before_replay() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let other = project(&mut c);
    let outside = task(&mut c, &other, "外部", vec![]);
    let manager = agent_key(&c, "a", &p, &["read", "manage"]);
    let non_owner = agent_key(&c, "b", &p, &["read", "manage"]);
    let scheduler = agent_key(&c, "b", &p, &["read", "tasks"]);
    let dispatcher = agent_key(&c, "b", &p, &["read", "assign"]);
    let all = agent_key(
        &c,
        "b",
        &p,
        &["read", "tasks", "progress", "complete", "assign", "manage"],
    );
    let restricted = agent_key(&c, "a", &p, &["read"]);
    let create = json!({"op":"board_create","name":"程序","project_id":p,"request_id":uuid()});
    let before = count(&c);
    for key in [&restricted, &non_owner, &scheduler, &all] {
        assert_eq!(delegated(&mut c, key, &create).unwrap_err().0, 403);
    }
    let mut foreign = create.clone();
    foreign["project_id"] = json!(other);
    assert_eq!(delegated(&mut c, &manager, &foreign).unwrap_err().0, 403);
    assert_eq!(count(&c), before);
    let ack = delegated(&mut c, &manager, &create).unwrap();
    assert_eq!(delegated(&mut c, &manager, &create).unwrap(), ack);
    let mut b = batch(&p);
    b["board_id"] = ack["board_id"].clone();
    assert_eq!(delegated(&mut c, &dispatcher, &b).unwrap_err().0, 403);
    let jobs = delegated(&mut c, &scheduler, &b).unwrap();
    assert_eq!(delegated(&mut c, &scheduler, &b).unwrap(), jobs);
    let t = &jobs["task_ids"][0];
    let mut change = json!({"op":"assign","assignee_id":"c","task_id":outside,"expected_version":1,"request_id":uuid()});
    assert_eq!(delegated(&mut c, &dispatcher, &change).unwrap_err().0, 403);
    change["task_id"] = t.clone();
    assert_eq!(delegated(&mut c, &scheduler, &change).unwrap_err().0, 403);
    delegated(&mut c, &dispatcher, &change).unwrap();
    let mut edit = json!({"op":"task_update","task_id":t,"expected_version":2,"title":"重测","request_id":uuid()});
    for field in ["progress", "result", "status"] {
        let mut mixed = edit.clone();
        mixed[field] = json!("done");
        assert_eq!(delegated(&mut c, &scheduler, &mixed).unwrap_err().0, 403);
    }
    assert_eq!(delegated(&mut c, &dispatcher, &edit).unwrap_err().0, 403);
    delegated(&mut c, &scheduler, &edit).unwrap();
    edit["expected_version"] = json!(3);
    edit["request_id"] = json!(uuid());
    edit["status"] = json!("doing");
    edit["progress"] = json!("已开始");
    delegated(&mut c, &all, &edit).unwrap();
    delegated(&mut c,&dispatcher,&json!({"op":"assign","task_id":t,"assignee_id":null,"request_id":uuid(),"expected_version":4})).unwrap();
    delegated(
        &mut c,
        &dispatcher,
        &json!({"op":"claim","task_id":t,"request_id":uuid(),"expected_version":5}),
    )
    .unwrap();
    let d=write(&mut c,"a",json!({"op":"material_create","project_id":p,"kind":"decision","title":"调整","body":"测试","request_id":uuid()})).unwrap();
    let apply = json!({"op":"decision_apply","project_id":p,"project_version":1,"material_id":d["material_id"],"expected_version":1,"exit_criteria":"新要求","tasks":[],"request_id":uuid()});
    assert_eq!(delegated(&mut c, &all, &apply).unwrap_err().0, 403);
    delegated(&mut c, &manager, &apply).unwrap();
    let agent = delegation::session(&c, &manager, true).unwrap();
    let actions = decisions::list(&c, &agent).unwrap();
    assert_eq!(actions[0]["actor_id"], "a");
    assert_eq!(actions[0]["via"], "ai");
    let log = projects::rows(
        &c,
        "SELECT actor_id,kind,delegation_id FROM events WHERE via='ai' ORDER BY seq",
        [],
    )
    .unwrap();
    assert_eq!(log.len(), 8);
    assert_eq!(log[0]["actor_id"], "a");
    assert_eq!(log[1]["actor_id"], "b");
    assert!(log.iter().all(|row| row["delegation_id"].is_string()));
    c.execute("UPDATE projects SET owner_id='c' WHERE id=?1", [p])
        .unwrap();
    assert_eq!(delegated(&mut c, &manager, &create).unwrap_err().0, 403);
}

// Pipe-only UI fixture. It never opens the user's service or a desktop vault.
#[test]
#[ignore = "controlled by scripts/team-board-ui-test.mjs"]
fn board_ui_fixture() {
    use std::io::{BufRead, Write};
    assert_eq!(
        env::var("WORKBENCH_TEAM_TEST").as_deref(),
        Ok("local-fixtures")
    );
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let phase = projects::one(&c, projects::PROJECT, &p).unwrap()["current_phase_id"].clone();
    write(&mut c,"a",json!({"op":"milestone_create","project_id":p,"phase_id":phase,"owner_id":"a","title":"联调","acceptance":"通过","request_id":uuid()})).unwrap();
    for user in ["a", "b"] {
        c.execute(
            "INSERT INTO sessions VALUES(?1,?2,'fixture',?3)",
            params![hash(user.as_bytes()), user, i64::MAX],
        )
        .unwrap();
    }
    for input in std::io::stdin().lock().lines() {
        let request: V = serde_json::from_str(&input.unwrap()).unwrap();
        let parent = hash(request["user"].as_str().unwrap().as_bytes());
        let subject = db::session(&c, &parent).unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let result = match request["action"].as_str().unwrap() {
            "snapshot" => projects::snapshot(&tx, "sample", "离线演练", &subject),
            "change" => projects::change(&tx, &subject, &request["change"], None),
            "delegate" => delegation::issue(&tx, &subject, &parent, &request["body"])
                .map(|r| json!({"grant":r["grant"],"command":"fixture","args":[]})),
            _ => panic!("unexpected fixture request"),
        };
        let reply = match result {
            Ok(data) => {
                tx.commit().unwrap();
                json!({"ok":data})
            }
            Err(e) => json!({"error":{"code":e.1,"message":e.2}}),
        };
        println!("BOARD_TEST {reply}");
        std::io::stdout().flush().unwrap();
    }
}

#[test]
fn delegated_planning_and_snapshot_never_cross_project_boundaries() {
    let (_tmp, _path, mut c) = sample();
    let p = project(&mut c);
    let q = project(&mut c);
    let manager = agent_key(&c, "a", &p, &["read", "manage", "materials", "tasks"]);
    let member = agent_key(&c, "c", &p, &["read", "manage", "materials"]);
    let reader = agent_key(&c, "a", &p, &["read"]);
    let outside = write(
        &mut c,
        "a",
        json!({"op":"board_create","request_id":uuid(),"project_id":q,"name":"另一项目"}),
    )
    .unwrap();
    let request = |op: &str, fields: V| {
        let mut body = fields;
        body["op"] = json!(op);
        body["request_id"] = json!(uuid());
        body
    };
    let mut manage = |op: &str, fields: V| {
        let body = request(op, fields);
        let before = count(&c);
        for key in [&member, &reader] {
            assert_eq!(delegated(&mut c, key, &body).unwrap_err().0, 403);
        }
        assert_eq!(before, count(&c));
        let result = delegated(&mut c, &manager, &body).unwrap();
        assert_eq!(delegated(&mut c, &manager, &body).unwrap(), result);
        assert_eq!(count(&c), before + 1);
        result
    };
    manage(
        "project_update",
        json!({"project_id":p,"goal":"交付","reason":"新需求","expected_version":1}),
    );
    let phase = manage(
        "phase_create",
        json!({"project_id":p,"title":"回归","goal":"核对","exit_criteria":"实测"}),
    )["phase_id"]
        .clone();
    manage(
        "phase_update",
        json!({"phase_id":phase,"expected_version":1,"reason":"调整","due_date":"2027-01-02"}),
    );
    manage(
        "phase_activate",
        json!({"phase_id":phase,"expected_version":2,"reason":"进入回归","project_version":2}),
    );
    let mid=manage("milestone_create",json!({"project_id":p,"phase_id":phase,"title":"里程碑","owner_id":"b","acceptance":"可试用"}))["milestone_id"].clone();
    manage(
        "milestone_update",
        json!({"milestone_id":mid,"expected_version":1,"target_date":"2027-01-01"}),
    );
    manage(
        "milestone_finish",
        json!({"milestone_id":mid,"expected_version":2,"result":"成功"}),
    );
    manage(
        "milestone_reopen",
        json!({"milestone_id":mid,"expected_version":3,"reason":"复核"}),
    );
    let board = manage("board_create", json!({"project_id":p,"name":"音效"}))["board_id"].clone();
    manage(
        "board_update",
        json!({"board_id":board,"expected_version":1,"manual_progress":100}),
    );
    manage(
        "board_delete",
        json!({"board_id":board,"expected_version":2}),
    );
    let foreign = request(
        "board_delete",
        json!({"board_id":outside["board_id"],"expected_version":1}),
    );
    assert_eq!(delegated(&mut c, &manager, &foreign).unwrap_err().0, 403);
    let task = request(
        "task_create",
        json!({"project_id":p,"title":"单项","purpose":"试验","acceptance":"运行","milestone_id":mid}),
    );
    delegated(&mut c, &manager, &task).unwrap();
    let me = delegation::session(&c, &reader, true).unwrap();
    let view = projects::snapshot(&c, "team", "小组", &me).unwrap();
    assert_eq!(view["projects"][0]["current_phase_id"], phase);
    assert_eq!(view["boards"][0]["manual_progress"], 100);
    assert_eq!(view["milestones"][0]["phase_id"], phase);
    assert_eq!(view["tasks"][0]["milestone_id"], mid);
    assert!(view["tasks"][0].get("board_id").unwrap().is_null());
    assert!(view.get("delegations").is_none());
    assert!(!view.to_string().contains(&q));
    let material = write(
        &mut c,
        "b",
        request(
            "material_create",
            json!({"project_id":p,"title":"公开资料","kind":"resource","body":"说明"}),
        ),
    )
    .unwrap();
    let revise = request(
        "material_update",
        json!({"material_id":material["material_id"],"expected_version":1,"title":"校订"}),
    );
    assert_eq!(delegated(&mut c, &member, &revise).unwrap_err().0, 403);
    delegated(&mut c, &manager, &revise).unwrap();
    let me = delegation::session(&c, &manager, true).unwrap();
    let tx = c.transaction().unwrap();
    let allowed = ["a".to_string(), "b".to_string()].into_iter().collect();
    assert_eq!(
        projects::change(&tx, &me, &batch(&p), Some(&allowed))
            .unwrap_err()
            .0,
        422
    );
}
