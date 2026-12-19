use super::*;
use crate::domain::{links, model::Link, projects};

fn delivered_file() -> (Connection, Link, Record) {
    let sender = replica("ready");
    let sender_ctx = crate::db::context(&sender);
    let receiver = replica("ready");
    let p = projects::create(&sender_ctx, "项目", "#335577", None).unwrap();
    let f = links::create_folder(&sender_ctx, &p.id, "资料", None).unwrap();
    let link = links::create_link(&sender_ctx, &f.id, "标题", "file:///C:/from-peer.md", None).unwrap();
    accept(
        &receiver,
        &state(&receiver),
        &[commit(1, collect(&sender, false).unwrap())],
    )
    .unwrap();
    let remote = current(&sender, "links", &link.id).unwrap().unwrap();
    (receiver, link, remote)
}

#[test]
fn path_only_links_are_marked_on_receiving_device_and_survive_detach() {
    let sender = replica("ready");
    let sender_ctx = crate::db::context(&sender);
    let p = projects::create(&sender_ctx, "归档", "#335577", None).unwrap();
    let f = links::create_folder(&sender_ctx, &p.id, "资料", None).unwrap();
    let url = "file:///C:/sample.md";
    let l = links::create_link(&sender_ctx, &f.id, "设计", url, None).unwrap();
    let e = echo(&sender);
    accept(&sender, &state(&sender), &[e]).unwrap();
    assert!(!external_file(&sender, &l.id, url).unwrap());
    let receiver = replica("preview");
    let snap = Snapshot {
        space: state(&sender),
        rows: collect(&sender, false).unwrap(),
    };
    let v = pairing_preview(&receiver, &state(&receiver), &snap, true).unwrap();
    assert_eq!(v["remote"]["file_links"], 1);
    assert_eq!(v["details"].as_array().unwrap().len(), 3);
    assert_eq!(v["file_paths"][0], format!("服务器 · {url}"));
    activate(
        &receiver,
        &state(&receiver),
        &snap,
        v["preview"].as_str().unwrap(),
    )
    .unwrap();
    assert!(external_file(&receiver, &l.id, url).unwrap());
    receiver
        .execute_batch("DELETE FROM sync_state;DELETE FROM sync_base;")
        .unwrap();
    assert!(external_file(&receiver, &l.id, url).unwrap());
    assert!(!external_file(&receiver, &l.id, "https://example.org").unwrap());
}

#[test]
fn stale_link_form_cannot_revert_another_devices_path_or_lift_text_only_status() {
    let (receiver, old, mut updated) = delivered_file();
    let receiver_ctx = crate::db::context(&receiver);
    let seen = links::get_link(&receiver, &old.id).unwrap();
    assert!(external_file(&receiver, &old.id, &old.url).unwrap());
    let next = "file:///C:/after.md";
    updated.row["url"] = json!(next);
    updated.row["note"] = json!("外部备注");
    accept(&receiver, &state(&receiver), &[commit(2, vec![updated])]).unwrap();

    let merged = links::update_link_checked(
        &receiver_ctx,
        &old.id,
        Some("新标题"),
        Some(&seen.url),
        None,
        Some(&seen),
    )
    .unwrap();
    assert_eq!(merged.url, next);
    assert_eq!(merged.note, "外部备注");
    assert!(external_file(&receiver, &old.id, &merged.url).unwrap());
    let writes = receiver.total_changes();
    assert!(links::update_link_checked(
        &receiver_ctx,
        &old.id,
        None,
        Some("https://example.invalid/other"),
        None,
        Some(&seen),
    )
    .is_err());
    assert_eq!(receiver.total_changes(), writes);
    let upload = freeze(&receiver, &state(&receiver)).unwrap().unwrap();
    assert_eq!(upload.rows[0].row["title"], "新标题");
    assert_eq!(upload.rows[0].row["url"], next);
}

fn conflicting_file_link(local_path: bool) -> (Connection, String, String, String) {
    let (receiver, link, mut remote) = delivered_file();
    let local = links::update_link(
        &crate::db::context(&receiver),
        &link.id,
        Some("本机标题"),
        local_path.then_some("file:///D:/mine.md"),
        None,
    )
    .unwrap();
    assert_eq!(
        external_file(&receiver, &link.id, &local.url).unwrap(),
        !local_path
    );

    remote.row["title"] = json!("对端标题");
    let next = "file:///C:/next.md";
    remote.row["url"] = json!(next);
    accept(&receiver, &state(&receiver), &[commit(2, vec![remote])]).unwrap();
    assert_eq!(count_conflicts(&receiver).unwrap(), 1);
    assert!(external_file(&receiver, &link.id, next).unwrap());
    (receiver, link.id, local.url, next.into())
}

#[test]
fn file_link_draft_keeps_original_device_restriction_when_reapplied() {
    for local_path in [false, true] {
        let (c, id, local, _) = conflicting_file_link(local_path);
        let draft = review(&c).unwrap().remove(0);
        assert_eq!(draft["local_file_text_only"], !local_path);
        assert!(draft["local"].get("local_file_text_only").is_none());
        resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
        assert_eq!(links::get_url(&c, &id).unwrap(), local);
        assert_eq!(external_file(&c, &id, &local).unwrap(), !local_path);
        flush(&c);
        assert_eq!(external_file(&c, &id, &local).unwrap(), !local_path);
    }
}

#[test]
fn file_link_old_draft_is_text_only_even_when_detached() {
    let (c, id, local, _) = conflicting_file_link(true);
    c.execute_batch(
        "UPDATE sync_conflicts SET body=json_remove(body,'$.local_file_text_only');
         DELETE FROM sync_state; DELETE FROM sync_base;",
    )
    .unwrap();
    let draft = review(&c).unwrap().remove(0);
    assert!(draft["local_file_text_only"].is_null());
    resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    assert_eq!(links::get_url(&c, &id).unwrap(), local);
    assert!(external_file(&c, &id, &local).unwrap());
}

#[test]
fn file_link_remote_and_manual_text_merge_keep_received_url_restricted() {
    for choice in ["remote", "merge"] {
        let (c, id, _, remote) = conflicting_file_link(true);
        let draft = review(&c).unwrap().remove(0);
        resolve(
            &c,
            draft["token"].as_str().unwrap(),
            choice,
            &json!({"title":"合并"}),
        )
        .unwrap();
        let saved = links::get_link(&c, &id).unwrap();
        assert_eq!(
            saved.title,
            if choice == "merge" {
                "合并"
            } else {
                "对端标题"
            }
        );
        assert_eq!(saved.url, remote);
        assert!(external_file(&c, &id, &saved.url).unwrap());
    }
}

#[test]
fn file_link_failure_to_restore_origin_rolls_back_selection_and_keeps_draft() {
    let (c, id, _, remote) = conflicting_file_link(false);
    c.execute_batch(
        "CREATE TEMP TRIGGER fail_origin BEFORE UPDATE ON sync_external_links
         BEGIN SELECT RAISE(ABORT,'mark failed'); END;",
    )
    .unwrap();
    let draft = review(&c).unwrap().remove(0);
    let err = resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap_err();
    assert!(err.to_string().contains("mark failed"));
    assert_eq!(review(&c).unwrap(), vec![draft]);
    assert_eq!(links::get_url(&c, &id).unwrap(), remote);
    assert!(external_file(&c, &id, &remote).unwrap());
    assert_eq!(pending(&c).unwrap(), 0);
}

#[test]
fn quarantining_local_selection_then_restoring_the_folder_keeps_remote_path_text_only() {
    let (c, id, local, remote) = conflicting_file_link(false);
    let draft = review(&c).unwrap().remove(0);
    resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    assert!(external_file(&c, &id, &local).unwrap());

    // Before our draft is uploaded, the peer removes the folder and the
    // confirmed link together. A subsequent restore keeps the peer's URL.
    let link = base(&c, "links", &id).unwrap().unwrap();
    assert_eq!(link.row["url"], remote);
    let folder_id = link.row["folder_id"].as_str().unwrap();
    let folder = base(&c, "link_folders", folder_id).unwrap().unwrap();
    let restored = vec![folder, link];
    let mut removed = restored.clone();
    for r in &mut removed {
        r.row["deleted"] = json!(1);
    }
    accept(&c, &state(&c), &[commit(3, removed), commit(4, restored)]).unwrap();
    assert_eq!(links::get_url(&c, &id).unwrap(), remote);
    assert_eq!(review(&c).unwrap()[0]["local"]["url"], local);
    assert!(external_file(&c, &id, &remote).unwrap());
}

#[test]
fn explicitly_selecting_a_known_local_path_after_a_matching_delivery_keeps_it_local() {
    let (c, id, local, _) = conflicting_file_link(true);
    let mut remote = base(&c, "links", &id).unwrap().unwrap();
    remote.row["url"] = json!(local);
    accept(&c, &state(&c), &[commit(3, vec![remote])]).unwrap();
    assert!(external_file(&c, &id, &local).unwrap());

    let draft = review(&c).unwrap().remove(0);
    assert_eq!(draft["local_file_text_only"], false);
    resolve(&c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    assert_eq!(links::get_url(&c, &id).unwrap(), local);
    assert!(!external_file(&c, &id, &local).unwrap());
    flush(&c);
    assert!(!external_file(&c, &id, &local).unwrap());
}

#[test]
fn automatic_merge_keeps_the_origin_of_the_selected_path() {
    for local_path in [false, true] {
        let (c, link, mut remote) = delivered_file();
        let ctx = crate::db::context(&c);
        let url = "file:///D:/replacement.md";
        if local_path {
            links::update_link(&ctx, &link.id, None, Some(url), None).unwrap();
            remote.row["title"] = json!("新标题");
        } else {
            links::update_link(&ctx, &link.id, Some("新标题"), None, None).unwrap();
            remote.row["url"] = json!(url);
        }
        accept(&c, &state(&c), &[commit(2, vec![remote])]).unwrap();
        assert_eq!(count_conflicts(&c).unwrap(), 0);
        let visible = links::get_link(&c, &link.id).unwrap();
        assert_eq!(visible.title, "新标题");
        assert_eq!(visible.url, url);
        assert_eq!(external_file(&c, &link.id, url).unwrap(), !local_path);
        let upload = freeze(&c, &state(&c)).unwrap().unwrap();
        assert_eq!(upload.rows.len(), 1);
        assert_eq!(upload.rows[0].row["url"], url);
        assert!(upload.rows[0].row.get("local_file_text_only").is_none());
    }
}
