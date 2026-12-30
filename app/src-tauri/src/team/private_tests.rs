use super::*;
use chrono::{Duration as Span, Utc};
use std::collections::HashSet;

fn session() -> Session {
    Session {
        team_id: "club".into(),
        member_id: "alex".into(),
        server: "https://local.invalid".into(),
        token: "synthetic-token-not-for-storage".into(),
        epoch: Uuid::new_v4().to_string(),
        expires_at: (Utc::now() + Span::hours(1)).to_rfc3339(),
    }
}

#[test]
fn personal_mcp_reports_only_local_expiry_without_mutating_the_session() {
    fn check(s: Option<Session>, status: &str, signed_in: Option<bool>) {
        let mut vault = Vault::temporary();
        vault.set(s.clone()).unwrap();
        let expires = s.as_ref().filter(|_| signed_in.is_some()).map(|v| {
            chrono::DateTime::parse_from_rfc3339(&v.expires_at)
                .unwrap()
                .with_timezone(&Utc)
                .to_rfc3339()
        });
        let result = connection_status(&vault);
        let next = result["next"].as_str().unwrap();
        assert!(next.contains("本人"));
        if status == "signed_in" {
            assert!(next.contains("--team-mcp"));
        }
        assert_eq!(
            result,
            json!({"status":status,"signed_in":signed_in,"expires_at":expires,
                   "server_verified":false,"next":next})
        );
        if let Some(v) = &s {
            for field in [&v.token, &v.server, &v.epoch, &v.member_id, &v.team_id] {
                assert!(field.is_empty() || !next.contains(field.as_str()));
            }
        }
        assert_eq!(connection_status(&vault), result);
        assert_eq!(json!(vault.get().unwrap()), json!(s));
    }
    check(None, "signed_out", Some(false));
    let mut s = session();
    s.expires_at = (Utc::now() + Span::hours(1))
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .to_rfc3339();
    check(Some(s), "signed_in", Some(true));
    let mut permanent = session();
    permanent.expires_at = "9999-12-31T00:00:00.000Z".into();
    let mut vault = Vault::temporary();
    vault.set(Some(permanent)).unwrap();
    let status = connection_status(&vault);
    assert_eq!(status["status"], "signed_in");
    assert_eq!(status["signed_in"], true);
    assert_eq!(status["expires_at"], Value::Null);
    assert_eq!(status["server_verified"], false);
    assert!(status["next"].as_str().unwrap().contains("无固定期限"));
    assert!(Client::active(&mut vault, None).unwrap().is_some());
    let mut expired = session();
    expired.expires_at = (Utc::now() - Span::hours(1)).to_rfc3339();
    check(Some(expired), "expired", Some(false));
    for (field, value) in [
        ("expires_at", "invalid date"),
        ("server", "http://local.invalid"),
        ("epoch", "invalid session"),
        ("token", ""),
        ("team_id", ""),
        ("member_id", ""),
    ] {
        let mut broken = json!(session());
        broken[field] = json!(value);
        check(
            Some(serde_json::from_value(broken).unwrap()),
            "unavailable",
            None,
        );
    }
}

#[tokio::test]
async fn delegated_mcp_cannot_open_the_desktop_or_read_personal_connection() {
    // Both the grant and the credential store are synthetic in this test.
    let grant = Uuid::new_v4().to_string();
    delegations::synthetic(
        "https://local.invalid".into(),
        "test-only".into(),
        grant.clone(),
    )
    .unwrap();
    let list = agent::rpc(
        &grant,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .unwrap();
    let mut names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["team_change", "team_material", "team_snapshot"]);
    for (tool, action) in [
        ("desktop_query", "team_connection"),
        ("desktop_action", "open_team"),
        ("workspace_team", "status"),
    ] {
        let answer = agent::rpc(
            &grant,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":tool,"arguments":{"action":action,"params":{}}}}),
        )
        .await
        .unwrap();
        assert_eq!(answer["result"]["isError"], true);
        let body: Value =
            serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["code"], "input");
    }
    assert!(delegations::load(&grant).is_ok());
    delegations::clear_invalid(&grant);
}

fn isolated(root: &Path, workspace: &str, s: &Session) -> Client {
    let mut vault = Vault::temporary();
    vault.set(Some(s.clone())).unwrap();
    Client {
        vault: Mutex::new(vault),
        attempt: AtomicU64::new(0),
        private_dir: Some(private::workspace(root, Path::new(workspace))),
        updates: tokio::sync::Mutex::new(()),
    }
}
fn snapshot(s: &Session) -> Value {
    json!({"team_id":s.team_id,"me":{"id":s.member_id},
  "projects":[{"id":"p","title":"原项目"}],
  "tasks":[{"id":"t","title":"本人负责","project_id":"p","assignee_id":s.member_id,
     "version":1,"status":"todo","depends_on":["prior"],"extra":"unrequested-metadata"},
    {"id":"prior","title":"等待材料","project_id":"p","assignee_id":"other",
     "version":1,"status":"todo","depends_on":[],"progress":"someone-else-only"}]})
}
fn refresh(c: &Client, s: &Session, value: &Value) -> Result<()> {
    c.local(&s.epoch, |tx, session| {
        private::refresh(tx, session, value, &HashSet::new())
    })
}
fn note() -> Value {
    json!({"note":"my-note","date":"2031-04-21","steps":[{"title":"check","done":false}]})
}
fn save(c: &Client, s: &Session) -> Value {
    c.local(&s.epoch, |tx, session| {
        private::save(tx, session, "p", "t", 0, note())
    })
    .unwrap()
}
fn view(c: &Client, s: &Session) -> Value {
    c.local(&s.epoch, private::view).unwrap()
}

#[test]
fn independent_workspaces_servers_teams_and_members_do_not_share_local_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session();
    let c = isolated(tmp.path(), "w", &s);
    refresh(&c, &s, &snapshot(&s)).unwrap();
    let before = save(&c, &s);
    assert_eq!(before["rows"].as_array().unwrap().len(), 1);
    assert_eq!(before["rows"][0]["waits"], json!(["等待材料"]));
    assert_eq!(before["rows"][0]["private"], note());
    let path = std::fs::read_dir(c.private_dir.as_ref().unwrap())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = std::fs::read(path).unwrap();
    for disallowed in [
        "unrequested-metadata",
        "someone-else-only",
        &s.token,
        &s.epoch,
    ] {
        assert!(!file
            .windows(disallowed.len())
            .any(|w| w == disallowed.as_bytes()));
    }
    let mut server = s.clone();
    server.server = "https://other.invalid".into();
    let mut team = s.clone();
    team.team_id = "other-club".into();
    let mut member = s.clone();
    member.member_id = "other".into();
    for (workspace, s2) in [("w2", &s), ("w", &server), ("w", &team), ("w", &member)] {
        let other = isolated(tmp.path(), workspace, s2);
        assert_eq!(view(&other, s2)["rows"], json!([]));
        refresh(&other, s2, &snapshot(s2)).unwrap();
        assert!(!view(&other, s2).to_string().contains("my-note"));
    }
    let reopened = isolated(tmp.path(), "w", &s);
    assert_eq!(view(&reopened, &s), before);
}

#[test]
fn another_epoch_requires_fresh_verification_and_expiry_clears_access() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session();
    let c = isolated(tmp.path(), "w", &s);
    refresh(&c, &s, &snapshot(&s)).unwrap();
    save(&c, &s);
    let mut fresh = s.clone();
    fresh.epoch = Uuid::new_v4().to_string();
    let renewed = isolated(tmp.path(), "w", &fresh);
    assert_eq!(view(&renewed, &fresh), json!({"as_of":null,"rows":[]}));
    assert!(renewed.local(&s.epoch, private::view).is_err());
    assert!(renewed
        .local(&fresh.epoch, |tx, v| private::save(
            tx,
            v,
            "p",
            "t",
            1,
            note()
        ))
        .is_err());
    refresh(&renewed, &fresh, &snapshot(&fresh)).unwrap();
    assert_eq!(view(&renewed, &fresh)["rows"][0]["private"], note());
    let mut expired = fresh.clone();
    expired.expires_at = (Utc::now() - Span::minutes(1)).to_rfc3339();
    let stale = isolated(tmp.path(), "w", &expired);
    assert_eq!(
        stale.local(&fresh.epoch, private::view).unwrap_err().code,
        "expired"
    );
    assert!(stale.lock().unwrap().get().unwrap().is_none());
}

#[test]
fn malformed_or_wrong_snapshots_roll_back_and_transfer_preserves_only_original_draft() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session();
    let c = isolated(tmp.path(), "w", &s);
    let mut data = snapshot(&s);
    refresh(&c, &s, &data).unwrap();
    let saved = save(&c, &s);
    let mut incorrect = data.clone();
    incorrect["me"]["id"] = json!("other");
    assert!(refresh(&c, &s, &incorrect).is_err());
    let mut broken = data.clone();
    broken["tasks"][0]["depends_on"] = json!(["unknown"]);
    assert!(refresh(&c, &s, &broken).is_err());
    assert_eq!(view(&c, &s), saved);
    data["tasks"][0]["assignee_id"] = json!("other");
    data["tasks"][0]["title"] = json!("接手后的新标题");
    data["projects"][0]["title"] = json!("接手后的新项目名");
    refresh(&c, &s, &data).unwrap();
    let visible = view(&c, &s);
    let row = &visible["rows"][0];
    assert_eq!(row["assigned"], false);
    assert_eq!(row["task"], Value::Null);
    assert_eq!(row["old_title"], "本人负责");
    assert_eq!(row["project_title"], "原项目");
    assert_eq!(row["private"], note());
    assert_eq!(row["waits"], json!([]));
    assert!(!visible.to_string().contains("接手后"));
}

#[test]
fn no_private_or_nested_fields_cross_the_public_port() {
    let apply = json!({"op":"decision_apply","project_id":"p","project_version":1,
        "material_id":"m","expected_version":2,"request_id":Uuid::new_v4().to_string(),
        "tasks":[{"task_id":"t","expected_version":3,"acceptance":"仅首次启动"}]});
    personal::public_change(&apply).unwrap();
    personal::validate_change(&apply, true).unwrap();
    for key in [
        "private",
        "steps",
        "note",
        "date",
        "acceptance",
        "expected_version",
        "task_id",
    ] {
        let mut attempt = apply.clone();
        attempt["tasks"][0][key] = note();
        assert_eq!(personal::public_change(&attempt).unwrap_err().code, "input");
    }
    let body = json!({"op":"task_update","task_id":"t","request_id":Uuid::new_v4().to_string(),
  "expected_version":1,"status":"done","depends_on":["one"],"due_date":null});
    personal::public_change(&body).unwrap();
    for key in [
        "private",
        "note",
        "steps",
        "date",
        "pending",
        "progress",
        "depends_on",
    ] {
        let mut attempt = body.clone();
        attempt[key] = if key == "depends_on" {
            json!([note()])
        } else {
            note()
        };
        assert_eq!(personal::public_change(&attempt).unwrap_err().code, "input");
    }
    let q = private::Change {
        id: Uuid::new_v4().to_string(),
        project: "p".into(),
        task: "t".into(),
        version: 1,
        status: "done".into(),
        epoch: "secret".into(),
        state: "pending".into(),
    };
    assert_eq!(
        q.body(),
        json!({"op":"task_update","task_id":"t","expected_version":1,"status":"done","request_id":q.id})
    );
    assert!(q
        .check_receipt(&json!({"project_id":"q","task_id":"t","version":2}))
        .is_err());
    assert!(q
        .check_receipt(&json!({"project_id":"p","task_id":"t","version":1}))
        .is_err());
    q.check_receipt(&json!({"project_id":"p","task_id":"t","version":2}))
        .unwrap();
}

#[test]
fn identical_refresh_only_updates_the_verification_time() {
    let tmp = tempfile::tempdir().unwrap();
    let s = session();
    let c = isolated(tmp.path(), "desktop", &s);
    let values = snapshot(&s);
    refresh(&c, &s, &values).unwrap();
    save(&c, &s);
    c.local(&s.epoch, |tx, session| {
        let before = tx.total_changes();
        private::refresh(tx, session, &values, &HashSet::new())?;
        assert_eq!(tx.total_changes() - before, 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(view(&c, &s)["rows"][0]["private"], note());
}

#[cfg(any(windows, unix))]
#[test]
fn refuse_redirected_private_root_before_creating_any_records() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("other-store");
    let alias = tmp.path().join("link");
    std::fs::create_dir(&target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let created = std::process::Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&alias)
            .arg(&target)
            .output()
            .unwrap();
        assert!(created.status.success(), "隔离目录需支持 junction 测试");
    }
    let s = session();
    let c = isolated(&alias, "w", &s);
    assert_eq!(refresh(&c, &s, &snapshot(&s)).unwrap_err().code, "private");
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    #[cfg(windows)]
    std::fs::remove_dir(&alias).unwrap();
}

#[test]
fn personal_backup_neither_resurrects_team_login_nor_rewinds_private_notes() {
    use crate::{backup, db};
    use std::fs;
    let _guard = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workbench.db");
    let managed = tmp.path().join("personal");
    let file = managed.join("skills/fixture.md");
    let private_root = tmp.path().join("device-private");
    let original = session();
    let c = isolated(&private_root, path.to_str().unwrap(), &original);
    refresh(&c, &original, &snapshot(&original)).unwrap();
    let saved = save(&c, &original);
    // A controlled positive marker proves the personal restore actually ran.
    db::open_initialized(&path).unwrap();
    {
        let conn = db::raw_connect(&path).unwrap();
        for (k, folder) in [
            ("skills.dir", "skills"),
            ("plugins.dir", "plugins"),
            ("export_dir", "exports"),
        ] {
            let dir = managed.join(folder);
            fs::create_dir_all(&dir).unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO settings(key,value) VALUES (?1,?2)",
                rusqlite::params![k, dir.display().to_string()],
            )
            .unwrap();
        }
    }
    fs::write(&file, b"original-personal-content").unwrap();
    let package = tmp.path().join("personal.json");
    let proof = backup::create_backup(
        &path,
        &package,
        "full",
        "test",
        Duration::from_secs(10),
        None,
    )
    .unwrap();
    fs::write(&file, b"edited-personal-content").unwrap();
    let mut newer = note();
    newer["note"] = json!("newer-only-here");
    c.local(&original.epoch, |tx, s| {
        private::save(
            tx,
            s,
            "p",
            "t",
            saved["rows"][0]["version"].as_i64().unwrap(),
            newer.clone(),
        )
    })
    .unwrap();
    c.forget(&original.epoch).unwrap();
    let restored = backup::restore_backup(
        &path,
        &package,
        &proof.package_sha256,
        "restore-team-boundary-test",
        Duration::from_secs(20),
        None,
    )
    .unwrap();
    assert_eq!(restored.status, "restored");
    assert_eq!(fs::read(&file).unwrap(), b"original-personal-content");
    assert!(c.session(&original.epoch).is_err());
    assert!(c.local(&original.epoch, private::view).is_err());
    let again = session();
    let fresh = isolated(&private_root, path.to_str().unwrap(), &again);
    assert_eq!(view(&fresh, &again)["rows"], json!([]));
    refresh(&fresh, &again, &snapshot(&again)).unwrap();
    assert_eq!(view(&fresh, &again)["rows"][0]["private"], newer);
}

#[test]
fn member_and_delegated_plan_writes_never_accept_private_content() {
    let mut change = json!({"op":"task_update","task_id":"t","request_id":Uuid::new_v4().to_string(),
        "expected_version":1,"planned_start":"2027-01-13","planned_end":null,"milestone_id":"m"});
    personal::public_change(&change).unwrap();
    personal::validate_change(&change, true).unwrap();
    change["planned_end"] = json!({"note":"private"});
    assert!(personal::public_change(&change).is_err());
    let mut phase = json!({"op":"phase_activate","phase_id":"p","reason":"通过",
        "request_id":Uuid::new_v4().to_string(),"expected_version":2,"project_version":4});
    personal::public_change(&phase).unwrap();
    personal::validate_change(&phase, true).unwrap();
    phase["private"] = json!({"steps":[]});
    assert!(personal::public_change(&phase).is_err());
    assert!(personal::validate_change(&phase, true).is_err());
}

#[test]
fn batch_and_board_fields_are_checked_before_dispatch() {
    let batch = json!({"op":"task_batch_create","project_id":"p","title":"测试","purpose":"核对","acceptance":"可用",
        "request_id":Uuid::new_v4().to_string(),"assignee_ids":["a","b"],"board_id":"group","planned_start":"2028-02-29"});
    let board = json!({"op":"board_update","request_id":Uuid::new_v4().to_string(),"board_id":"group","expected_version":1,
        "color":"#123abc","manual_progress":0,"sort_order":-5});
    let assign = json!({"op":"assign","task_id":"t","assignee_id":null,"expected_version":2,"request_id":Uuid::new_v4().to_string()});
    for agent in [true, false] {
        for request in [&batch, &board, &assign] {
            personal::validate_change(request, agent).unwrap();
        }
        for (request, key, value) in [
            (&batch, "assignee_ids", json!([])),
            (&batch, "assignee_ids", json!(["a", "a"])),
            (&batch, "assignee_ids", json!(["a", note()])),
            (&batch, "board_id", note()),
            (&batch, "planned_end", json!("2028-02-28")),
            (&batch, "due_date", json!("2028-02-30")),
            (&board, "manual_progress", json!(100.5)),
            (&board, "manual_progress", json!(-1)),
            (&board, "board_id", Value::Null),
            (&board, "color", json!("url(test)")),
            (&assign, "assignee_id", note()),
            (&assign, "expected_version", json!(0)),
        ] {
            let mut bad = request.clone();
            bad[key] = value;
            assert!(personal::validate_change(&bad, agent).is_err());
        }
    }
    for op in ["project_create", "delegate", "revoke", "login"] {
        let mut denied = json!({"op":op,"request_id":Uuid::new_v4().to_string()});
        denied["title"] = json!("禁止");
        assert!(personal::validate_change(&denied, true).is_err());
    }
}
