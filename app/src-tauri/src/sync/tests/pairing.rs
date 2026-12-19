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
