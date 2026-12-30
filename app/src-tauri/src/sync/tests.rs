use super::{engine::*, records::*, *};
use crate::domain::{decisions, model::TodoPatch, quick_notes, todos};
use rusqlite::Connection;

mod file_origin;
mod ownership;
mod pairing;

fn replica(phase: &str) -> Connection {
    let c = db::test_conn();
    c.execute(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase,capture)
        VALUES(1,'workspace','epoch','desktop',?1,?2)",
        rusqlite::params![phase, phase != "preview"],
    )
    .unwrap();
    c
}
fn state(c: &Connection) -> Binding {
    binding(c).unwrap().unwrap()
}
fn todo(c: &Connection) -> String {
    todos::create(
        &crate::db::context(c),
        &todos::NewTodo {
            title: "待办原稿".into(),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}
fn change(c: &Connection, id: &str, title: &str) {
    todos::update(
        &crate::db::context(c),
        id,
        &TodoPatch {
            title: Some(title.into()),
            ..Default::default()
        },
    )
    .unwrap();
}
fn commit(seq: i64, mut rows: Vec<Record>) -> Commit {
    for r in &mut rows {
        r.rev = seq;
    }
    Commit {
        seq,
        actor: "server".into(),
        op: db::new_id(),
        rows,
    }
}
fn echo(c: &Connection) -> Commit {
    let b = state(c);
    let frozen = freeze(c, &b).unwrap().unwrap();
    let mut e = commit(b.cursor + 1, frozen.rows);
    e.actor = b.device;
    e.op = frozen.op;
    e
}
fn flush(c: &Connection) {
    let e = echo(c);
    accept(c, &state(c), &[e]).unwrap();
    assert_eq!(pending(c).unwrap(), 0);
    assert!(outbox(c).unwrap().is_none());
}
fn empty(c: &Connection) -> Snapshot {
    Snapshot {
        space: Binding {
            phase: "empty".into(),
            device: "server".into(),
            ..state(c)
        },
        rows: vec![],
    }
}

#[test]
fn restoring_then_deleting_a_private_row_does_not_leave_a_permanent_pending_count() {
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let published = todo(&c);
    flush(&c);
    // A losing local task can be kept as a private (rev=0) deletion marker.
    let private = todo(&c);
    todos::delete(&ctx, &private).unwrap();
    let marker = current(&c, "todos", &private).unwrap().unwrap();
    marker.save_base(&c).unwrap();
    marker.clear_dirty(&c).unwrap();
    todos::restore(&ctx, &private).unwrap();
    todos::delete(&ctx, &private).unwrap();
    todos::delete(&ctx, &published).unwrap();
    let ack = echo(&c);
    assert_eq!(ack.rows.len(), 1);
    assert_eq!(ack.rows[0].id().unwrap(), published);
    assert_eq!(ack.rows[0].row["deleted"], 1);
    accept(&c, &state(&c), &[ack]).unwrap();
    assert!(freeze(&c, &state(&c)).unwrap().is_none());
    assert_eq!(pending(&c).unwrap(), 0);
    // A subsequent restore remains a real local change until acknowledged.
    todos::restore(&ctx, &private).unwrap();
    let visible = echo(&c);
    assert_eq!(visible.rows.len(), 1);
    assert_eq!(visible.rows[0].id().unwrap(), private);
    assert_eq!(visible.rows[0].row["deleted"], 0);
    accept(&c, &state(&c), &[visible]).unwrap();
    assert_eq!(pending(&c).unwrap(), 0);
}

#[test]
fn preview_binds_the_actual_snapshot_and_initial_batch_is_frozen() {
    let c = replica("preview");
    let b = state(&c);
    let snap = empty(&c);
    let v = preview(&c, &b, &snap).unwrap();
    assert_eq!(v["outgoing"], 0);
    let id = todo(&c);
    assert!(activate(&c, &b, &snap, v["preview"].as_str().unwrap()).is_err());
    assert_eq!(state(&c).phase, "preview");
    let v = preview(&c, &b, &snap).unwrap();
    activate(&c, &b, &snap, v["preview"].as_str().unwrap()).unwrap();
    let before = outbox(&c).unwrap().unwrap();
    assert!(before.initial);
    assert_eq!(before.rows[0].id().unwrap(), id);
    change(&c, &id, "确认后修改");
    assert_eq!(
        freeze(&c, &state(&c)).unwrap().unwrap().rows[0].row["title"],
        "待办原稿"
    );
    assert!(db::seed::seed_demo_data(&c).is_err());
}

#[test]
fn incremental_pull_never_skips_edits_before_or_after_our_receipt() {
    let c = replica("ready");
    let id = todo(&c);
    let mut own = echo(&c);
    let retry = echo(&c);
    assert_eq!(own.op, retry.op);
    change(&c, &id, "第二次修改");
    let mut other = own.rows[0].clone();
    other.row["id"] = json!(db::new_id());
    let incoming = commit(1, vec![other.clone()]);
    own.seq = 2;
    own.rows[0].rev = 2;
    let mut after = own.rows[0].clone();
    after.row["note"] = json!("别处增加的备注");
    accept(&c, &state(&c), &[incoming, own, commit(3, vec![after])]).unwrap();
    assert_eq!(state(&c).cursor, 3);
    assert!(todos::get(&c, other.id().unwrap()).is_ok());
    let visible = todos::get(&c, &id).unwrap();
    assert_eq!(visible.title, "第二次修改");
    assert_eq!(visible.note, "别处增加的备注");
    assert_eq!(pending(&c).unwrap(), 1);
    assert_eq!(echo(&c).rows[0].row["note"], "别处增加的备注");
    flush(&c);
    assert!(freeze(&c, &state(&c)).unwrap().is_none());
}

#[test]
fn partial_page_bogus_receipt_and_deferred_fk_failure_roll_back() {
    let c = replica("ready");
    let id = todo(&c);
    let mut invalid = echo(&c);
    invalid.rows[0].row["title"] = json!("篡改");
    assert!(accept(&c, &state(&c), &[invalid]).is_err());
    let own = echo(&c);
    let mut bad = own.rows[0].clone();
    bad.row["project_id"] = json!(db::new_id());
    assert!(accept(&c, &state(&c), &[own.clone(), commit(3, vec![bad.clone()])]).is_err());
    assert!(accept(&c, &state(&c), &[own, commit(2, vec![bad])]).is_err());
    assert!(c.is_autocommit());
    assert_eq!(state(&c).cursor, 0);
    assert!(outbox(&c).unwrap().is_some());
    assert!(base(&c, "todos", &id).unwrap().is_none());
    flush(&c);
    change(&c, &id, "写入仍有捕获");
    assert_eq!(pending(&c).unwrap(), 1);
}

#[test]
fn conflicting_changes_require_a_fresh_choice_and_do_not_block_another_item() {
    let c = replica("ready");
    let id = todo(&c);
    flush(&c);
    let mut incoming = current(&c, "todos", &id).unwrap().unwrap();
    change(&c, &id, "本地草稿");
    incoming.row["title"] = json!("远端标题");
    accept(&c, &state(&c), &[commit(2, vec![incoming.clone()])]).unwrap();
    let a = review(&c).unwrap().pop().unwrap();
    assert_eq!(a["local"]["title"], "本地草稿");
    assert_eq!(a["base"]["title"], "待办原稿");
    assert_eq!(a["remote"]["title"], "远端标题");
    todo(&c);
    flush(&c);
    incoming.row["title"] = json!("远端再次修改");
    accept(&c, &state(&c), &[commit(4, vec![incoming])]).unwrap();
    assert!(resolve(&c, a["token"].as_str().unwrap(), "remote", &Value::Null).is_err());
    let b = review(&c).unwrap().pop().unwrap();
    let token = b["token"].as_str().unwrap();
    assert!(resolve(&c, token, "merge", &json!({"project_id":"other"})).is_err());
    resolve(&c, token, "merge", &json!({"title":"共同修订"})).unwrap();
    assert_eq!(todos::get(&c, &id).unwrap().title, "共同修订");
    assert_eq!(count_conflicts(&c).unwrap(), 0);
    flush(&c);
}

#[test]
fn adopting_a_draft_cannot_reintroduce_a_corrected_legacy_completion() {
    for corrected in [false, true] {
        let c = replica("ready");
        let id = todo(&c);
        flush(&c);
        let mut old = current(&c, "todos", &id).unwrap().unwrap();
        old.row["status"] = json!("done");
        old.row["done"] = json!(1);
        old.row["done_at"] = json!("2024-2-1");
        accept(&c, &state(&c), &[commit(2, vec![old.clone()])]).unwrap();
        change(&c, &id, "本机标题");
        old.row["title"] = json!("另一端标题");
        if corrected {
            old.row["done_at"] = json!("2024-02-01 10:00:00");
        }
        accept(&c, &state(&c), &[commit(3, vec![old.clone()])]).unwrap();
        let draft = review(&c).unwrap().pop().unwrap();
        let token = draft["token"].as_str().unwrap();
        let result = resolve(&c, token, "local", &Value::Null);
        if corrected {
            assert!(result.unwrap_err().to_string().contains("完成时间"));
            assert_eq!(review(&c).unwrap(), vec![draft.clone()]);
            assert_eq!(pending(&c).unwrap(), 0);
            assert_eq!(current(&c, "todos", &id).unwrap().unwrap().row, old.row);
            resolve(&c, token, "merge", &json!({"title":"本机标题"})).unwrap();
        } else {
            result.unwrap();
        }
        let upload = freeze(&c, &state(&c)).unwrap().unwrap();
        assert_eq!(upload.rows.len(), 1);
        assert_eq!(upload.rows[0].row["done_at"], old.row["done_at"]);
        assert_eq!(upload.rows[0].row["title"], "本机标题");
        assert_eq!(count_conflicts(&c).unwrap(), 0);
    }
}

#[test]
fn deleting_vs_editing_preserves_both_and_never_silently_resurrects() {
    let c = replica("ready");
    let id = todo(&c);
    flush(&c);
    let mut deletion = current(&c, "todos", &id).unwrap().unwrap();
    deletion.row["deleted"] = json!(1);
    change(&c, &id, "断线时输入");
    accept(&c, &state(&c), &[commit(2, vec![deletion])]).unwrap();
    assert!(todos::get(&c, &id).is_err());
    assert_eq!(pending(&c).unwrap(), 0);
    let draft = review(&c).unwrap().pop().unwrap();
    assert_eq!(draft["local"]["title"], "断线时输入");
    resolve(&c, draft["token"].as_str().unwrap(), "remote", &Value::Null).unwrap();
    assert!(todos::get(&c, &id).is_err());
}

#[test]
fn competing_resolutions_and_note_conversions_do_not_duplicate_actions() {
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let note = quick_notes::create(&ctx, "2026-10-19", "仅一次", None).unwrap();
    let d = decisions::create(
        &ctx,
        &decisions::NewDecision {
            title: "前往下一步？".into(),
            ..Default::default()
        },
    )
    .unwrap();
    flush(&c);
    decisions::resolve(&ctx, &d.id, "继续", true).unwrap();
    let mut duplicate = current(
        &c,
        "todos",
        &todos::list_backlog(&c, None, None).unwrap()[0].id,
    )
    .unwrap()
    .unwrap();
    let local_id = duplicate.id().unwrap().to_owned();
    duplicate.row["id"] = json!(db::new_id());
    let same_decision = current(&c, "decisions", &d.id).unwrap().unwrap();
    accept(
        &c,
        &state(&c),
        &[commit(2, vec![duplicate.clone(), same_decision])],
    )
    .unwrap();
    let todos = todos::list_backlog(&c, None, None).unwrap();
    assert_eq!(todos.len(), 1);
    assert_eq!(todos[0].id, duplicate.id().unwrap());
    let draft = review(&c).unwrap().pop().unwrap();
    assert_eq!(draft["derived"]["id"], local_id);
    assert_eq!(pending(&c).unwrap(), 0);
    let token = draft["token"].as_str().unwrap();
    assert!(resolve(&c, token, "local", &Value::Null).is_err());
    resolve(&c, token, "remote", &Value::Null).unwrap();
    let next = decisions::create(
        &ctx,
        &decisions::NewDecision {
            title: "本地决定".into(),
            source_note_id: Some(note.id),
            ..Default::default()
        },
    )
    .unwrap();
    let mut other = current(&c, "decisions", &next.id).unwrap().unwrap();
    other.row["id"] = json!(db::new_id());
    other.row["title"] = json!("服务器决定");
    accept(&c, &state(&c), &[commit(3, vec![other.clone()])]).unwrap();
    assert!(decisions::get(&c, &next.id).is_err());
    assert!(decisions::get(&c, other.id().unwrap()).is_ok());
    assert_eq!(review(&c).unwrap()[0]["local"]["title"], "本地决定");
    assert_eq!(pending(&c).unwrap(), 0);
    validate_links(&c).unwrap();
}

#[test]
fn upload_is_atomic_with_business_writes_and_old_sessions() {
    let c = replica("ready");
    let res = with_immediate_tx(&c, |tx| -> Result<()> {
        todo(tx);
        bail!("abort")
    });
    assert!(res.is_err());
    assert_eq!(pending(&c).unwrap(), 0);
    let id = todo(&c);
    flush(&c);
    // Same SQL an already-open pre-upgrade connection would use; no new
    // Rust hooks execute, yet the durable queue is updated in the transaction.
    c.execute("UPDATE todos SET note='old writer' WHERE id=?1", [&id])
        .unwrap();
    assert_eq!(pending(&c).unwrap(), 1);
    assert!(c.execute("DELETE FROM todos WHERE id=?1", [&id]).is_err());
    assert_eq!(echo(&c).rows[0].row["note"], "old writer");
}

#[test]
fn standalone_never_initializes_a_connection_or_creates_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("app.db");
    drop(db::open_initialized(&path).unwrap());
    let v = control(&path, json!({"action":"status"})).unwrap();
    assert_eq!(v["phase"], "local");
    assert!(control(&path, json!({"action":"run"})).is_err());
    assert!(control(
        &path,
        json!({"action":"pair","address":"http://localhost",
        "ticket":"no","name":"test"})
    )
    .is_err());
    assert!(binding(&*db::connect(&path).unwrap()).unwrap().is_none());
    assert!(std::fs::read_dir(tmp.path()).unwrap().all(|f| !f
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".json")));
}

#[test]
fn cloned_workspace_has_no_device_secret_or_implicit_network() {
    let tmp = tempfile::tempdir().unwrap();
    let original = tmp.path().join("original.db");
    let clone = tmp.path().join("colocated-copy.db");
    let c = db::open_initialized(&original).unwrap();
    c.execute(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase)
        VALUES(1,'w','e',?1,'ready')",
        [db::new_id()],
    )
    .unwrap();
    let b = state(&c);
    c.execute("VACUUM INTO ?1", [clone.to_str().unwrap()])
        .unwrap();
    assert_eq!(required(&clone).unwrap().device, b.device);
    assert!(Remote::load(&clone, &b).is_err());
    assert_eq!(pending(&c).unwrap(), 0);
    assert!(control(&clone, json!({"action":"run"})).is_err());
}

#[test]
fn revoked_desktop_keeps_drafts_during_offline_detach_and_restore() {
    let _guard = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let _env = crate::backup_integration_tests::isolated_sync_roots(tmp.path());
    let path = tmp.path().join("workbench.db");
    let pkg = tmp.path().join("copy.json");
    let c = db::open_initialized(&path).unwrap();
    c.execute(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase,blocked)
        VALUES(1,'w','e',?1,'ready','设备已撤销')",
        [db::new_id()],
    )
    .unwrap();
    let id = todo(&c);
    flush(&c);
    let mut other = current(&c, "todos", &id).unwrap().unwrap();
    change(&c, &id, "要保留的草稿");
    other.row["title"] = json!("已收到的标题");
    accept(&c, &state(&c), &[commit(2, vec![other])]).unwrap();
    let token = review(&c).unwrap()[0]["token"].clone();
    let waiting = todo(&c);
    freeze(&c, &state(&c)).unwrap().unwrap();
    drop(c);
    let package = crate::backup::create_backup(
        &path,
        &pkg,
        "full",
        "sync-test",
        Duration::from_secs(30),
        None,
    )
    .unwrap();
    assert!(control(&path, json!({"action":"detach","offline":true})).is_err());
    let detached = control(
        &path,
        json!({"action":"detach","offline":true,"keep_local":true}),
    )
    .unwrap();
    assert_eq!(detached["phase"], "local");
    assert_eq!(detached["conflicts"], 1);
    assert!(control(
        &path,
        json!({"action":"resolve","token":token,"choice":"remote"})
    )
    .is_err());
    let c = db::connect(&path).unwrap();
    assert!(outbox(&c).unwrap().is_none());
    let old = review(&c).unwrap().pop().unwrap();
    change(&c, &id, "解绑后新写入");
    assert!(resolve(&c, old["token"].as_str().unwrap(), "local", &Value::Null).is_err());
    let live = review(&c).unwrap().pop().unwrap();
    assert_eq!(live["remote"]["title"], "解绑后新写入");
    resolve(&c, live["token"].as_str().unwrap(), "remote", &Value::Null).unwrap();
    assert_eq!(todos::get(&c, &id).unwrap().title, "解绑后新写入");
    drop(c);
    let restored = crate::backup::restore_backup(
        &path,
        &pkg,
        &package.package_sha256,
        "sync-test",
        Duration::from_secs(30),
        None,
    )
    .unwrap();
    assert_eq!(restored.status, "restored");
    assert_eq!(
        control(&path, json!({"action":"status"})).unwrap()["phase"],
        "local"
    );
    assert!(control(&path, json!({"action":"run"})).is_err());
    let c = db::connect(&path).unwrap();
    assert!(todos::get(&c, &waiting).is_ok());
    let draft = review(&c).unwrap().pop().unwrap();
    assert_eq!(draft["detached"], true);
    assert_eq!(draft["local"]["title"], "要保留的草稿");
    resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    assert_eq!(todos::get(&c, &id).unwrap().title, "要保留的草稿");
}

#[test]
fn queued_operation_survives_abrupt_application_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path().join("interrupted.db");
    let (id, op) = {
        let c = db::open_initialized(&p).unwrap();
        c.execute(
            "INSERT INTO sync_state(id,workspace,epoch,device,phase)
            VALUES(1,'w','e','desktop','ready')",
            [],
        )
        .unwrap();
        let id = todo(&c);
        let req = freeze(&c, &state(&c)).unwrap().unwrap();
        change(&c, &id, "传输时修改");
        (id, req.op)
    };
    let c = db::open_initialized(&p).unwrap();
    let ack = echo(&c);
    assert_eq!(ack.op, op);
    accept(&c, &state(&c), &[ack]).unwrap();
    assert_eq!(todos::get(&c, &id).unwrap().title, "传输时修改");
    assert_eq!(pending(&c).unwrap(), 1);
    flush(&c);
}

#[test]
fn conflict_scope_survives_restart_but_separates_paths_spaces_and_epochs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("first.db");
    let other = dir.path().join("second.db");
    for p in [&path, &other] {
        drop(db::open_initialized(p).unwrap());
    }
    let scope = |path: &std::path::Path| {
        control(path, json!({"action":"status"})).unwrap()["scope"].clone()
    };
    let local = scope(&path);
    assert_eq!(scope(&path), local);
    assert_ne!(scope(&other), local);
    let c = db::connect(&path).unwrap();
    c.execute_batch(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase)
        VALUES(1,'workspace','epoch','dev','ready')",
    )
    .unwrap();
    let one = scope(&path);
    assert_ne!(one, local);
    assert_eq!(
        control(&path, json!({"action":"conflicts"})).unwrap()["scope"],
        one
    );
    c.execute_batch("UPDATE sync_state SET workspace='two'")
        .unwrap();
    assert_ne!(scope(&path), one);
    c.execute_batch("UPDATE sync_state SET workspace='workspace',epoch='other'")
        .unwrap();
    assert_ne!(scope(&path), one);
    let err = control(
        &path,
        json!({"action":"resolve","scope":one,"token":"stale","choice":"remote"}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("工作空间"));
}
