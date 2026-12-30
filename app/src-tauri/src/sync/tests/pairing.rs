use super::*;

fn decided(c: &Connection) -> (String, String) {
    let d = decisions::create(
        &crate::db::context(c),
        &decisions::NewDecision {
            title: "提交设计".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let result = decisions::resolve_with_todo_title(&crate::db::context(c), &d.id, "结论", true, Some("行动")).unwrap();
    (d.id, result.spawned_todo_id.unwrap())
}

fn start_preview(c: &Connection) {
    c.execute_batch(
        "DELETE FROM sync_state;
         INSERT INTO sync_state(id,workspace,epoch,device,phase,capture)
         VALUES(1,'workspace','epoch','new','preview',0)",
    )
    .unwrap();
}

fn server_copy(c: &Connection) -> Snapshot {
    Snapshot {
        space: Binding {
            device: "server".into(),
            phase: "ready".into(),
            cursor: 4,
            ..state(c)
        },
        rows: commit(4, collect(c, false).unwrap()).rows,
    }
}

fn verify_and_pair(c: &Connection, snap: &Snapshot) -> Value {
    let b = state(c);
    let v = pairing_preview(c, &b, snap, true).unwrap();
    let summary = preview(c, &b, snap).unwrap();
    assert_eq!(summary["preview"], v["preview"]);
    assert!(summary.get("details").is_none());
    activate(c, &b, snap, v["preview"].as_str().unwrap()).unwrap();
    assert_eq!(v["outgoing"], pending(c).unwrap());
    assert_eq!(v["conflicts"], count_conflicts(c).unwrap());
    v
}

#[test]
fn same_decision_two_tasks_holds_latest_local_edit_and_only_uploads_unrelated_rows() {
    for (same, remote_spawned) in [(true, true), (false, true), (true, false), (false, false)] {
        let c = db::test_conn(); // Local-only creation, without change capture.
        let (decision, task) = decided(&c);
        start_preview(&c);
        let mut snap = server_copy(&c);
        let other_id = db::new_id();
        for r in &mut snap.rows {
            if r.kind == "todos" {
                r.row["id"] = json!(other_id);
            } else if r.kind == "decisions" && !same {
                r.row["resolution"] = json!("另一结论");
            }
        }
        if !remote_spawned {
            snap.rows.retain(|r| r.kind != "todos");
        }
        let independent = todo(&c);
        change(&c, &task, "离线修改的标题");
        let v = verify_and_pair(&c, &snap);
        assert_eq!(v["held"], 1);
        assert_eq!(v["outgoing"], 1);
        assert!(v["details"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |item| item["label"] == "离线修改的标题" && item["direction"] == "随决定保存到草稿"
            ));
        let draft = review(&c).unwrap().pop().unwrap();
        assert_eq!(draft["id"], decision);
        assert_eq!(draft["derived"]["id"], task);
        assert_eq!(draft["derived"]["title"], "离线修改的标题");
        assert!(todos::get(&c, &task).is_err());
        assert_eq!(todos::get(&c, &other_id).is_ok(), remote_spawned);
        let out = freeze(&c, &state(&c)).unwrap().unwrap();
        assert_eq!(out.rows.len(), 1);
        assert_eq!(out.rows[0].id().unwrap(), independent);
        flush(&c);
        resolve(&c, draft["token"].as_str().unwrap(), "remote", &Value::Null).unwrap();
        start_preview(&c);
        assert!(!collect(&c, false)
            .unwrap()
            .iter()
            .any(|r| r.id().unwrap() == task));
    }
}

#[test]
fn matching_task_id_in_snapshot_survives_lost_or_received_receipt_in_any_order() {
    for ack in [false, true] {
        let c = replica("ready");
        let (d, t) = decided(&c);
        let receipt = echo(&c);
        if ack {
            accept(&c, &state(&c), &[receipt]).unwrap();
        }
        assert_eq!(decisions::spawned_task(&c, &d).unwrap(), Some(t.clone()));
        start_preview(&c);
        let mut snap = server_copy(&c);
        snap.rows.reverse(); // Decision first, identical task later.
        let v = verify_and_pair(&c, &snap);
        assert_eq!(v["held"], 0);
        assert_eq!(v["same"], 2);
        assert_eq!(count_conflicts(&c).unwrap(), 0);
        assert!(freeze(&c, &state(&c)).unwrap().is_none());
        assert!(todos::get(&c, &t).is_ok());
        start_preview(&c);
        change(&c, &t, "提交后编辑");
        let v = verify_and_pair(&c, &snap);
        assert_eq!(v["held"], 0);
        let draft = review(&c).unwrap().pop().unwrap();
        assert_eq!(draft["kind"], "todos");
        assert_eq!(draft["local"]["title"], "提交后编辑");
    }
}

fn private_task(c: &Connection) -> String {
    let id = todo(c);
    todos::delete(&crate::db::context(c), &id).unwrap();
    let marker = current(c, "todos", &id).unwrap().unwrap();
    marker.save_base(c).unwrap();
    marker.clear_dirty(c).unwrap();
    id
}

#[test]
fn re_pair_after_lost_restore_receipt_preserves_new_deletion_without_publishing_other_markers() {
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let id = private_task(&c);
    let hidden = private_task(&c);
    todos::restore(&ctx, &id).unwrap();
    let sent = echo(&c);
    assert_eq!(sent.rows.len(), 1);
    let peer = replica("ready");
    accept(&peer, &state(&peer), &[sent]).unwrap();
    let snapshot = server_copy(&peer);
    // The server has committed, but this device hasn't seen its own receipt.
    todos::delete(&ctx, &id).unwrap();
    c.execute_batch(
        "DELETE FROM sync_state; DELETE FROM sync_outbox; DELETE FROM sync_dirty;
         DELETE FROM sync_base WHERE rev>0;",
    )
    .unwrap();
    start_preview(&c);
    let v = verify_and_pair(&c, &snapshot);
    assert_eq!(v["conflicts"], 1);
    assert_eq!(v["incoming"], 0);
    assert_eq!(v["outgoing"], 0);
    assert_eq!(v["local"]["total"], 1);
    assert!(freeze(&c, &state(&c)).unwrap().is_none());
    let draft = review(&c).unwrap().remove(0);
    assert_eq!(draft["id"], id);
    assert_eq!(draft["local"]["deleted"], 1);
    assert_eq!(draft["remote"]["deleted"], 0);
    resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    let request = freeze(&c, &state(&c)).unwrap().unwrap();
    assert_eq!(request.rows.len(), 1);
    assert_eq!(request.rows[0].id().unwrap(), id);
    assert_eq!(request.rows[0].row["deleted"], 1);
    assert!(collect(&c, false)
        .unwrap()
        .iter()
        .all(|r| r.id().unwrap() != hidden));
}

#[test]
fn hiding_a_local_row_is_not_an_intent_to_delete_a_later_matching_remote_row() {
    let c = replica("preview");
    let id = private_task(&c);
    let mut snap = server_copy(&c);
    assert!(snap.rows.is_empty());
    let mut peer = current(&c, "todos", &id).unwrap().unwrap();
    peer.rev = snap.space.cursor;
    peer.row["deleted"] = json!(0);
    snap.rows.push(peer);
    let v = verify_and_pair(&c, &snap);
    assert_eq!(v["local"]["total"], 0);
    assert_eq!(v["incoming"], 1);
    assert_eq!(v["conflicts"], 0);
    assert!(todos::get(&c, &id).is_ok());
    assert!(freeze(&c, &state(&c)).unwrap().is_none());
}

#[test]
fn unacknowledged_restore_then_delete_never_sends_a_marker_to_an_empty_server() {
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let id = private_task(&c);
    todos::restore(&ctx, &id).unwrap();
    let _attempt = echo(&c);
    todos::delete(&ctx, &id).unwrap();
    start_preview(&c);
    let v = verify_and_pair(&c, &empty(&c));
    assert_eq!(v["outgoing"], 0);
    assert_eq!(v["conflicts"], 0);
    assert!(outbox(&c).unwrap().unwrap().rows.is_empty());
}

#[test]
fn same_source_different_decision_ids_do_not_upload_an_orphan() {
    let c = replica("preview");
    let ctx = crate::db::context(&c);
    let note = quick_notes::create(&ctx, "2026-10-01", "转化", None).unwrap();
    let d = decisions::from_note(&ctx, &note.id).unwrap();
    decisions::resolve(&ctx, &d.id, "结论", true).unwrap();
    let mut snap = server_copy(&c);
    for r in &mut snap.rows {
        if matches!(r.kind.as_str(), "todos" | "decisions") {
            r.row["id"] = json!(db::new_id());
        }
    }
    let v = verify_and_pair(&c, &snap);
    assert_eq!(v["outgoing"], 0);
    assert_eq!(v["conflicts"], 1);
    assert_eq!(v["held"], 1);
    assert!(review(&c).unwrap()[0]["derived"].is_object());
    assert_eq!(todos::list_backlog(&c, None, None).unwrap().len(), 1);
    assert!(freeze(&c, &state(&c)).unwrap().is_none());
}

#[test]
fn unknown_provenance_invalidates_preview_and_never_hides_a_namesake() {
    let c = replica("preview");
    let (d, t) = decided(&c);
    let mut snap = server_copy(&c);
    for r in &mut snap.rows {
        if r.kind == "todos" {
            r.row["id"] = json!(db::new_id());
        }
    }
    let b = state(&c);
    let old = preview(&c, &b, &snap).unwrap();
    c.execute("DELETE FROM sync_derived WHERE decision_id=?1", [&d])
        .unwrap();
    assert!(activate(&c, &b, &snap, old["preview"].as_str().unwrap()).is_err());
    let v = verify_and_pair(&c, &snap);
    assert_eq!(v["held"], 0);
    assert_eq!(v["outgoing"], 1);
    assert!(v["details"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["direction"].as_str().unwrap().contains("请核对关联")));
    assert!(todos::get(&c, &t).is_ok());
    assert_eq!(todos::list_backlog(&c, None, None).unwrap().len(), 2);
}

#[test]
fn complete_backup_restore_and_offline_detach_repair_the_pair_together() {
    let _guard = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _env = crate::backup_integration_tests::isolated_sync_roots(tmp.path());
    let path = tmp.path().join("workbench.db");
    let pkg = tmp.path().join("pair.json");
    let c = db::open_initialized(&path).unwrap();
    c.execute(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase)
         VALUES(1,'workspace','epoch',?1,'ready')",
        [db::new_id()],
    )
    .unwrap();
    let (d, t) = decided(&c);
    let mut snap = server_copy(&c);
    for r in &mut snap.rows {
        if r.kind == "todos" {
            r.row["id"] = json!(db::new_id());
        } else if r.kind == "decisions" {
            r.row["resolution"] = json!("对端处理");
        }
    }
    freeze(&c, &state(&c)).unwrap().unwrap();
    change(&c, &t, "冻结后又编辑");
    drop(c);
    let package = crate::backup::create_backup(
        &path,
        &pkg,
        "full",
        "restore-pair",
        Duration::from_secs(30),
        None,
    )
    .unwrap();
    control(
        &path,
        json!({"action":"detach","offline":true,"keep_local":true}),
    )
    .unwrap();
    for restore in [false, true] {
        if restore {
            let restored = crate::backup::restore_backup(
                &path,
                &pkg,
                &package.package_sha256,
                "restore-pair",
                Duration::from_secs(30),
                None,
            )
            .unwrap();
            assert_eq!(restored.status, "restored");
        }
        let c = db::connect(&path).unwrap();
        assert!(binding(&c).unwrap().is_none());
        assert_eq!(decisions::spawned_task(&c, &d).unwrap(), Some(t.clone()));
        start_preview(&c);
        let v = verify_and_pair(&c, &snap);
        assert_eq!(v["outgoing"], 0);
        assert_eq!(v["held"], 1);
        assert!(freeze(&c, &state(&c)).unwrap().is_none());
        assert_eq!(todos::list_backlog(&c, None, None).unwrap().len(), 1);
        let draft = review(&c).unwrap().pop().unwrap();
        assert_eq!(draft["derived"]["id"], t);
        assert_eq!(draft["derived"]["title"], "冻结后又编辑");
    }
}

#[test]
fn historical_references_must_survive_projection_before_adoption_or_undo() {
    use crate::domain::{boards, milestones};

    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let board = boards::create(&ctx, "远端删除的板块", "#112233").unwrap();
    flush(&c);
    let m = milestones::create(
        &ctx,
        &milestones::NewMilestone {
            board_id: board.id.clone(),
            title: "仅本机".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "保留历史引用".into(),
            milestone_id: Some(m.id),
            ..Default::default()
        },
    )
    .unwrap();
    let other = todo(&c);
    let mut gone = current(&c, "boards", &board.id).unwrap().unwrap();
    gone.row["deleted"] = json!(1);
    accept(&c, &state(&c), &[commit(2, vec![gone])]).unwrap();
    let drafts = review(&c).unwrap();
    assert_eq!(drafts.len(), 2);
    let draft = drafts.iter().find(|d| d["id"] == t.id).unwrap();
    let err = resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap_err();
    assert!(err.to_string().contains("里程碑仅保留在本机"));
    assert!(todos::restore(&ctx, &t.id).is_err());
    assert_eq!(review(&c).unwrap(), drafts);
    assert_eq!(pending(&c).unwrap(), 1);
    let request = freeze(&c, &state(&c)).unwrap().unwrap();
    assert_eq!(request.rows.len(), 1);
    assert_eq!(request.rows[0].id().unwrap(), other);
}

#[test]
fn private_sources_cannot_leak_into_a_frozen_batch_or_pairing_proof() {
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let n = quick_notes::create(&ctx, "2026-10-01", "来源", None).unwrap();
    let d = decisions::from_note(&ctx, &n.id).unwrap();
    quick_notes::delete(&ctx, &n.id).unwrap();
    // Simulate a legacy writer which adopted a private note's dependant.
    let marker = current(&c, "quick_notes", &n.id).unwrap().unwrap();
    marker.save_base(&c).unwrap();
    marker.clear_dirty(&c).unwrap();
    assert!(freeze(&c, &state(&c))
        .err()
        .unwrap()
        .to_string()
        .contains("来源随手记"));
    assert!(outbox(&c).unwrap().is_none());
    start_preview(&c);
    assert!(preview(&c, &state(&c), &empty(&c)).is_err());
    // A private child is also absent from the projection and is safe.
    let mut child = current(&c, "decisions", &d.id).unwrap().unwrap();
    child.row["deleted"] = json!(1);
    child.put(&c).unwrap();
    child.save_base(&c).unwrap();
    assert_eq!(preview(&c, &state(&c), &empty(&c)).unwrap()["outgoing"], 0);
}

#[test]
fn deleting_a_restored_private_parent_checks_new_references_in_the_same_write() {
    use crate::domain::{boards, milestones};
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let board = boards::create(&ctx, "可用板块", "#112233").unwrap();
    flush(&c);
    let m = milestones::create(
        &ctx,
        &milestones::NewMilestone {
            board_id: board.id,
            title: "未确认里程碑".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let n = quick_notes::create(&ctx, "2026-10-01", "未确认来源", None).unwrap();
    milestones::delete(&ctx, &m.id).unwrap();
    quick_notes::delete(&ctx, &n.id).unwrap();
    for (table, id) in [("milestones", &m.id), ("quick_notes", &n.id)] {
        let row = current(&c, table, id).unwrap().unwrap();
        row.save_base(&c).unwrap();
        row.clear_dirty(&c).unwrap();
    }
    milestones::restore(&ctx, &m.id).unwrap();
    quick_notes::restore(&ctx, &n.id).unwrap();
    todos::create(
        &ctx,
        &todos::NewTodo {
            title: "新增任务".into(),
            milestone_id: Some(m.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    decisions::from_note(&ctx, &n.id).unwrap();
    let before = collect(&c, true).unwrap();
    assert_eq!(before.len(), 4);
    assert!(milestones::delete(&ctx, &m.id).is_err());
    assert!(quick_notes::delete(&ctx, &n.id).is_err());
    assert_eq!(collect(&c, true).unwrap(), before);
    flush(&c);
    // Once published, normal historical references no longer require live parents.
    milestones::delete(&ctx, &m.id).unwrap();
    quick_notes::delete(&ctx, &n.id).unwrap();
    flush(&c);
    assert_eq!(count_conflicts(&c).unwrap(), 0);
}

#[test]
fn identical_tombstones_with_historical_references_are_not_conflicts() {
    use crate::domain::{boards, milestones};
    let c = replica("preview");
    let ctx = crate::db::context(&c);
    let b = boards::create(&ctx, "板块", "#112233").unwrap();
    let m = milestones::create(
        &ctx,
        &milestones::NewMilestone {
            board_id: b.id,
            title: "阶段".into(),
            ..Default::default()
        },
    )
    .unwrap();
    todos::create(
        &ctx,
        &todos::NewTodo {
            title: "保留任务".into(),
            milestone_id: Some(m.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    milestones::delete(&ctx, &m.id).unwrap();
    let n = quick_notes::create(&ctx, "2026-10-01", "保留决定来源", None).unwrap();
    decisions::from_note(&ctx, &n.id).unwrap();
    quick_notes::delete(&ctx, &n.id).unwrap();
    let snap = server_copy(&c);
    let v = verify_and_pair(&c, &snap);
    assert_eq!(v["same"], snap.rows.len());
    assert_eq!(v["conflicts"], 0);
    assert!(review(&c).unwrap().is_empty());
}

#[test]
fn unpublished_deleted_descendants_stay_local_but_confirmed_deletes_propagate() {
    use crate::domain::{links, projects};
    let c = replica("preview");
    let ctx = crate::db::context(&c);
    let p = projects::create(&ctx, "已删项目", "#112233", None).unwrap();
    let mut snap = server_copy(&c);
    snap.rows[0].row["deleted"] = json!(1);
    let parent = links::create_folder(&ctx, &p.id, "从未上传", None).unwrap();
    let folder = links::create_folder(&ctx, &p.id, "已删", Some(&parent.id)).unwrap();
    let link = links::create_link(&ctx, &folder.id, "旧链接", "https://example.org", None).unwrap();
    links::delete_link(&ctx, &link.id).unwrap();
    links::delete_folder(&ctx, &folder.id).unwrap();
    let v = verify_and_pair(&c, &snap);
    assert_eq!(v["private"], 2);
    assert_eq!(v["outgoing"], 0);
    assert_eq!(collect(&c, false).unwrap().len(), 1);
    assert!(freeze(&c, &state(&c)).unwrap().is_none());

    let other = replica("ready");
    let other_ctx = crate::db::context(&other);
    let p = projects::create(&other_ctx, "已同步项目", "#112233", None).unwrap();
    let f = links::create_folder(&other_ctx, &p.id, "已同步目录", None).unwrap();
    let l = links::create_link(&other_ctx, &f.id, "旧链接", "https://example.org", None).unwrap();
    flush(&other);
    links::delete_link(&other_ctx, &l.id).unwrap();
    let mut remote = current(&other, "link_folders", &f.id).unwrap().unwrap();
    remote.row["deleted"] = json!(1);
    accept(&other, &state(&other), &[commit(2, vec![remote])]).unwrap();
    let upload = freeze(&other, &state(&other)).unwrap().unwrap();
    assert_eq!(upload.rows.len(), 1);
    assert_eq!(upload.rows[0].row["id"], l.id);
    assert_eq!(upload.rows[0].row["deleted"], 1);
}

#[test]
fn reviewed_action_uses_only_selected_local_or_remote_id_and_rejects_stale_preview() {
    for choose_remote in [false, true] {
        let c = replica("preview");
        let (d, t) = decided(&c);
        decisions::detach_spawned_task(&c, &d, &t).unwrap();
        let mut snap = server_copy(&c);
        let remote = snap.rows.iter_mut().find(|r| r.kind == "todos").unwrap();
        remote.row["id"] = json!("remote-task");
        remote.row["note"] = json!("服务器任务的详细说明");
        let other = todo(&c);
        change(&c, &other, "行动");
        let b = state(&c);
        let original = collect(&c, false).unwrap();
        let v = pairing_preview(&c, &b, &snap, true).unwrap();
        assert!(preview(&c, &b, &snap).unwrap().get("candidates").is_none());
        assert_eq!(v["candidates"]["todos"].as_object().unwrap().len(), 3);
        assert_eq!(
            v["candidates"]["todos"]["remote-task"][1]["note"],
            "服务器任务的详细说明"
        );
        assert_eq!(v["candidates"]["decisions"][&d][1]["resolution"], "结论");
        assert_eq!(collect(&c, false).unwrap(), original);
        assert!(decisions::spawned_task(&c, &d).unwrap().is_none());
        let chosen = if choose_remote { "remote-task" } else { &t };
        let request = json!({"preview":v["preview"],"actions":{(d.clone()):chosen}});
        let mut stale = snap.clone();
        stale.rows[0].row["updated_at"] = json!("changed");
        assert!(activate_request(&c, &b, &stale, &request).is_err());
        assert!(activate_request(
            &c,
            &b,
            &snap,
            &json!({"preview":v["preview"],"actions":{(d.clone()):"absent"}})
        )
        .is_err());
        assert_eq!(collect(&c, false).unwrap(), original);
        activate_request(&c, &b, &snap, &request).unwrap();
        assert_eq!(
            decisions::spawned_task(&c, &d).unwrap().as_deref(),
            Some(chosen)
        );
        assert_eq!(
            decisions::get(&c, &d)
                .unwrap()
                .followup
                .unwrap()
                .todo_id
                .as_deref(),
            Some(chosen)
        );
        assert_eq!(todos::list_backlog(&c, None, None).unwrap().len(), 3);
        for r in original {
            assert_eq!(
                current(&c, &r.kind, r.id().unwrap()).unwrap().unwrap().row,
                r.row
            );
        }
        let upload = freeze(&c, &state(&c)).unwrap().unwrap();
        assert!(upload
            .rows
            .iter()
            .all(|r| r.kind == "todos" && r.row.get("decision_id").is_none()));
        flush(&c);
        assert_eq!(count_conflicts(&c).unwrap(), 0);
    }
}

fn duplicate_history() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    db::migrate::apply_through(&c, 11).unwrap();
    c.execute_batch("INSERT INTO quick_notes(id,date,content,created_at,updated_at)
          VALUES('n','2026-12-01','原记','t','t');
        INSERT INTO decisions(id,title,context,status,resolution,source_note_id,source_ref,created_date,created_at,updated_at)
          VALUES('a','原题','背景甲','decided','结论甲','n',NULL,'2026-12-01','t','t'),
                ('b','原题','背景乙','dropped','结论乙','n','来源乙','2026-12-01','t','t')").unwrap();
    db::migrate::run(&c).unwrap();
    start_preview(&c);
    c
}

#[test]
fn source_review_is_read_only_then_recovers_both_replicas_with_real_bases() {
    for (local, remote, primary) in [(true, false, "b"), (false, true, "a"), (true, true, "a")] {
        let c = if local {
            duplicate_history()
        } else {
            replica("preview")
        };
        let server = if remote {
            duplicate_history()
        } else {
            replica("preview")
        };
        let snap = server_copy(&server);
        let before = collect(&c, false).unwrap();
        let b = state(&c);
        let first = pairing_preview(&c, &b, &snap, true).unwrap();
        assert!(first.get("preview").is_none());
        assert!(preview(&c, &b, &snap).is_err());
        assert_eq!(first["sources"]["n"]["notes"][0]["row"]["content"], "原记");
        let mut req =
            json!({"details":true,"source_token":first["source_token"],"primary":{"n":"bad"}});
        assert!(preview_request(&c, &b, &snap, &req).is_err());
        req["primary"]["n"] = json!(primary);
        let v = preview_request(&c, &b, &snap, &req).unwrap();
        assert_eq!(collect(&c, false).unwrap(), before);
        assert_eq!(server_copy(&server).rows, snap.rows);
        req["preview"] = v["preview"].clone();
        let mut forged = req.clone();
        forged["primary"]["n"] = json!(if primary == "a" { "b" } else { "a" });
        assert!(activate_request(&c, &b, &snap, &forged).is_err());
        assert_eq!(collect(&c, false).unwrap(), before);
        activate_request(&c, &b, &snap, &req).unwrap();
        let frozen = freeze(&c, &state(&c)).unwrap().unwrap();
        assert_eq!(frozen.after, Some(4));
        for r in source_release_first(&frozen.rows) {
            assert_eq!(r.rev, if remote { 4 } else { 0 });
            r.put(&server).unwrap();
        }
        flush(&c);
        for peer in [&server, &c] {
            validate_links(peer).unwrap();
            let a = decisions::get(peer, "a").unwrap();
            let b = decisions::get(peer, "b").unwrap();
            assert_eq!(a.source_note_id.is_some(), primary == "a");
            assert_eq!(b.source_note_id.is_some(), primary == "b");
            assert_eq!(b.source_ref.as_deref(), Some("来源乙"));
            if primary == "b" {
                assert_eq!(a.source_ref.as_deref(), Some("n"));
            }
            assert_eq!(a.resolution.as_deref(), Some("结论甲"));
            assert_eq!(b.resolution.as_deref(), Some("结论乙"));
            assert_eq!(b.status, "dropped");
            assert_eq!(b.context, "背景乙");
        }
        assert_eq!(count_conflicts(&c).unwrap(), 0);
        assert!(freeze(&c, &state(&c)).unwrap().is_none());
    }
}

#[test]
fn local_primary_selection_rechecks_every_history_row_and_queues_only_released_sources() {
    let c = duplicate_history();
    c.execute_batch("UPDATE sync_state SET phase='ready',capture=1")
        .unwrap();
    let view = || recovery::local_sources(&c, &json!({"action":"sources"})).unwrap();
    let first = view();
    assert!(validate_links(&c).is_err());
    c.execute_batch("UPDATE decisions SET context='改动' WHERE id='a'; DELETE FROM sync_dirty;")
        .unwrap();
    let choose = |v: Value| {
        with_immediate_tx(&c, |tx| {
            recovery::local_sources(
                tx,
                &json!({"action":"choose_primary","source_token":v["source_token"],"primary":{"n":"a"}}),
            )
        })
    };
    assert!(choose(first).is_err());
    assert!(validate_links(&c).is_err());
    choose(view()).unwrap();
    let rows = collect(&c, true).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id().unwrap(), "b");
    validate_links(&c).unwrap();
}

#[test]
fn explicit_primary_can_replace_a_prior_repair_on_either_replica() {
    for repaired_server in [true, false] {
        let c = duplicate_history();
        let server = duplicate_history();
        let peer = if repaired_server { &server } else { &c };
        // A prior repair kept a and converted b's FK to its original description.
        peer.execute("UPDATE decisions SET source_note_id=NULL WHERE id='b'", [])
            .unwrap();
        let snap = server_copy(&server);
        let b = state(&c);
        let v = pairing_preview(&c, &b, &snap, true).unwrap();
        let mut choice = json!({"source_token":v["source_token"],"primary":{"n":"b"}});
        choice["preview"] = preview_request(&c, &b, &snap, &choice).unwrap()["preview"].clone();
        activate_request(&c, &b, &snap, &choice).unwrap();
        let out = freeze(&c, &state(&c)).unwrap().unwrap();
        for record in source_release_first(&out.rows) {
            record.put(&server).unwrap();
        }
        flush(&c);
        assert_eq!(count_conflicts(&c).unwrap(), 0);
        for conn in [&c, &server] {
            validate_links(conn).unwrap();
            assert_eq!(decisions::get(conn, "a").unwrap().source_note_id, None);
            let chosen = decisions::get(conn, "b").unwrap();
            assert_eq!(chosen.source_note_id.as_deref(), Some("n"));
            assert_eq!(chosen.source_ref.as_deref(), Some("来源乙"));
        }
    }
}
