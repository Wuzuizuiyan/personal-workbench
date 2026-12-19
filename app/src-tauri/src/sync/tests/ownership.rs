use super::*;

#[test]
fn undo_requires_live_owners_and_rolls_back_before_queueing() {
    use crate::domain::{boards, links, milestones, projects, ValidationError};
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let p = projects::create(&ctx, "项目", "#446688", None).unwrap();
    let b = boards::create(&ctx, "板块", "#446688").unwrap();
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "子任务".into(),
            project_id: Some(p.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let n = quick_notes::create(&ctx, "2026-12-19", "随手记", Some(&b.id)).unwrap();
    let m = milestones::create(
        &ctx,
        &milestones::NewMilestone {
            board_id: b.id.clone(),
            title: "里程碑".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let f = links::create_folder(&ctx, &p.id, "资料", None).unwrap();
    let l = links::create_link(&ctx, &f.id, "链接", "https://example.org", None).unwrap();
    flush(&c);
    todos::delete(&ctx, &t.id).unwrap();
    quick_notes::delete(&ctx, &n.id).unwrap();
    milestones::delete(&ctx, &m.id).unwrap();
    links::delete_link(&ctx, &l.id).unwrap();
    links::delete_folder(&ctx, &f.id).unwrap();
    boards::delete(&ctx, &b.id).unwrap();
    projects::delete(&ctx, &p.id).unwrap();
    flush(&c);

    let before = collect(&c, false).unwrap();
    let rev = crate::db::revision::current(&c).unwrap();
    for (err, label) in [
        (todos::restore(&ctx, &t.id).unwrap_err(), "项目"),
        (quick_notes::restore(&ctx, &n.id).unwrap_err(), "板块"),
        (milestones::restore(&ctx, &m.id).unwrap_err(), "板块"),
        (links::restore(&ctx, &l.id).unwrap_err(), "文件夹"),
    ] {
        assert!(err.is::<ValidationError>() && err.to_string().contains(label));
    }
    assert_eq!(collect(&c, false).unwrap(), before);
    assert_eq!(crate::db::revision::current(&c).unwrap(), rev);
    assert_eq!(pending(&c).unwrap(), 0);
    let other = todo(&c);
    let batch = freeze(&c, &state(&c)).unwrap().unwrap();
    assert_eq!(batch.rows.len(), 1);
    assert_eq!(batch.rows[0].id().unwrap(), other);
}

#[test]
fn undo_accepts_archived_owners_and_repeated_undo_is_a_noop() {
    use crate::domain::{boards, projects};
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let p = projects::create(&ctx, "归档", "#446688", None).unwrap();
    let b = boards::create(&ctx, "归档", "#446688").unwrap();
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "保留".into(),
            board_id: Some(b.id.clone()),
            project_id: Some(p.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    todos::delete(&ctx, &t.id).unwrap();
    projects::set_archived(&ctx, &p.id, true).unwrap();
    boards::set_archived(&ctx, &b.id, true).unwrap();
    todos::restore(&ctx, &t.id).unwrap();
    flush(&c);
    todos::restore(&ctx, &t.id).unwrap();
    assert_eq!(pending(&c).unwrap(), 0);
}

#[test]
fn deleting_a_parent_concurrently_quarantines_offline_children() {
    use crate::domain::projects;
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let p = projects::create(&ctx, "项目", "#446688", None).unwrap();
    flush(&c);
    let t = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "离线任务".into(),
            project_id: Some(p.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut parent = base(&c, "projects", &p.id).unwrap().unwrap();
    parent.row["deleted"] = json!(1);
    accept(&c, &state(&c), &[commit(2, vec![parent])]).unwrap();
    assert!(todos::get(&c, &t.id).is_err());
    let draft = review(&c).unwrap().pop().unwrap();
    assert_eq!(draft["local"]["title"], "离线任务");
    let token = draft["token"].as_str().unwrap();
    assert!(resolve(&c, token, "local", &Value::Null).is_err());
    resolve(&c, token, "remote", &Value::Null).unwrap();
    validate_links(&c).unwrap();
    assert_eq!(collect(&c, false).unwrap().len(), 1);
    assert_eq!(pending(&c).unwrap(), 0);
}

#[test]
fn reverting_a_moved_task_quarantines_deletions_of_its_original_owners_only_if_needed() {
    use crate::domain::{boards, projects};
    for peer_moved_task in [false, true] {
        let c = replica("ready");
        let ctx = crate::db::context(&c);
        let p = projects::create(&ctx, "原项目", "#113355", None).unwrap();
        let q = projects::create(&ctx, "新项目", "#113355", None).unwrap();
        let b = boards::create(&ctx, "原板块", "#113355").unwrap();
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "离线移动".into(),
                project_id: Some(p.id.clone()),
                board_id: Some(b.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        flush(&c);
        todos::update(
            &ctx,
            &t.id,
            &TodoPatch {
                project_id: Some(Some(q.id.clone())),
                board_id: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        projects::delete(&ctx, &p.id).unwrap();
        boards::delete(&ctx, &b.id).unwrap();
        let other = todo(&c);
        let mut removed = base(&c, "projects", &q.id).unwrap().unwrap();
        removed.row["deleted"] = json!(1);
        let mut rows = vec![removed];
        if peer_moved_task {
            let mut moved = base(&c, "todos", &t.id).unwrap().unwrap();
            moved.row["project_id"] = Value::Null;
            moved.row["board_id"] = Value::Null;
            rows.push(moved);
        }
        accept(&c, &state(&c), &[commit(2, rows)]).unwrap();
        let request = freeze(&c, &state(&c)).unwrap().unwrap();
        assert!(request.rows.iter().any(|r| r.id().unwrap() == other));
        assert_eq!(request.rows.len(), if peer_moved_task { 3 } else { 1 });
        let drafts = review(&c).unwrap();
        assert_eq!(drafts.len(), if peer_moved_task { 1 } else { 3 });
        let task = drafts.iter().find(|r| r["id"] == t.id).unwrap();
        assert_eq!(task["local"]["project_id"], q.id);
        let visible = todos::get(&c, &t.id).unwrap();
        if peer_moved_task {
            assert!(visible.project_id.is_none() && visible.board_id.is_none());
            assert!(projects::get(&c, &p.id).is_err() && boards::get(&c, &b.id).is_err());
        } else {
            assert_eq!(visible, t);
            projects::get(&c, &p.id).unwrap();
            boards::get(&c, &b.id).unwrap();
            for id in [&p.id, &b.id] {
                assert!(drafts
                    .iter()
                    .any(|r| r["id"] == *id && r["local"]["deleted"] == 1));
            }
        }
        validate_links(&c).unwrap();
    }
}

fn delete_remotely(c: &Connection, table: &str, id: &str) {
    let mut deleted = base(c, table, id).unwrap().unwrap();
    deleted.row["deleted"] = json!(1);
    let b = state(c);
    accept(c, &b, &[commit(b.cursor + 1, vec![deleted])]).unwrap();
}

fn restore_conflicting_edit(c: &Connection, table: &str, id: &str) {
    delete_remotely(c, table, id);
    let draft = review(c).unwrap().pop().unwrap();
    assert_eq!(draft["id"], id);
    assert_eq!(draft["remote"]["deleted"], 1);
    resolve(c, draft["token"].as_str().unwrap(), "local", &Value::Null).unwrap();
    assert_eq!(pending(c).unwrap(), 1);
}

#[test]
fn rolling_back_a_restored_folder_holds_live_links_but_keeps_deletions_publishable() {
    use crate::domain::{links, projects};
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let project = projects::create(&ctx, "项目", "#225588", None).unwrap();
    let root = links::create_folder(&ctx, &project.id, "原目录", None).unwrap();
    flush(&c);
    links::update_folder(&ctx, &root.id, Some("恢复的目录")).unwrap();
    restore_conflicting_edit(&c, "link_folders", &root.id);
    let create =
        |name| links::create_link(&ctx, &root.id, name, "https://example.invalid", None).unwrap();
    let active = create("保留我的新链接");
    let removed = create("普通删除");
    links::delete_link(&ctx, &removed.id).unwrap();
    let unrelated = todo(&c);

    delete_remotely(&c, "projects", &project.id);
    assert_eq!(state(&c).cursor, 3);
    validate_links(&c).unwrap();
    assert!(links::get_folder(&c, &root.id).is_err());
    assert!(links::get_link(&c, &active.id).is_err());
    let drafts = review(&c).unwrap();
    assert_eq!(drafts.len(), 2);
    assert!(drafts
        .iter()
        .any(|d| d["id"] == root.id && d["local"]["name"] == "恢复的目录"));
    assert!(drafts
        .iter()
        .any(|d| d["id"] == active.id && d["local"]["title"] == active.title));
    let request = freeze(&c, &state(&c)).unwrap().unwrap();
    assert_eq!(request.rows.len(), 2);
    assert!(request
        .rows
        .iter()
        .any(|r| r.id().unwrap() == removed.id && r.row["deleted"] == 1));
    assert!(request.rows.iter().any(|r| r.id().unwrap() == unrelated));
    flush(&c);
    assert_eq!(count_conflicts(&c).unwrap(), 2);
}

#[test]
fn rolling_back_a_restored_milestone_does_not_hide_a_historical_task_reference() {
    use crate::domain::{boards, milestones};
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let board = boards::create(&ctx, "项目板块", "#225588").unwrap();
    let milestone = milestones::create(
        &ctx,
        &milestones::NewMilestone {
            board_id: board.id.clone(),
            title: "阶段".into(),
            ..Default::default()
        },
    )
    .unwrap();
    flush(&c);
    milestones::update(&ctx, &milestone.id, Some("阶段改名"), None, None).unwrap();
    restore_conflicting_edit(&c, "milestones", &milestone.id);
    let task = todos::create(
        &ctx,
        &todos::NewTodo {
            title: "保留历史引用".into(),
            milestone_id: Some(milestone.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    delete_remotely(&c, "boards", &board.id);
    assert_eq!(count_conflicts(&c).unwrap(), 1);
    assert_eq!(todos::get(&c, &task.id).unwrap(), task);
    let request = freeze(&c, &state(&c)).unwrap().unwrap();
    assert_eq!(request.rows.len(), 1);
    assert_eq!(request.rows[0].id().unwrap(), task.id);
    assert_eq!(request.rows[0].row["milestone_id"], milestone.id);
}

#[test]
fn invalid_owner_at_end_of_page_rolls_back_cursor_and_prior_rows() {
    use crate::domain::projects;
    let c = replica("ready");
    let ctx = crate::db::context(&c);
    let p = projects::create(&ctx, "不能丢失", "#113355", None).unwrap();
    let id = todo(&c);
    todos::update(
        &ctx,
        &id,
        &TodoPatch {
            project_id: Some(Some(p.id.clone())),
            ..Default::default()
        },
    )
    .unwrap();
    flush(&c);
    let mut renamed = base(&c, "projects", &p.id).unwrap().unwrap();
    renamed.row["name"] = json!("未提交");
    let mut deleted = renamed.clone();
    deleted.row["deleted"] = json!(1);
    assert!(accept(
        &c,
        &state(&c),
        &[commit(2, vec![renamed]), commit(3, vec![deleted])]
    )
    .is_err());
    assert_eq!(state(&c).cursor, 1);
    assert_eq!(projects::get(&c, &p.id).unwrap().name, p.name);
    assert_eq!(base(&c, "projects", &p.id).unwrap().unwrap().rev, 1);
    change(&c, &id, "仍可编辑");
    assert_eq!(pending(&c).unwrap(), 1);
}
