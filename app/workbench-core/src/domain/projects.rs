//! 项目：CRUD、归档、排序；与 boards 平行的一维。
//! 归档语义：项目下待办/灵感默认过滤隐藏，数据保留（前端过滤，后端只翻转 archived）。

use super::model::Project;
use crate::db;
use rusqlite::Connection;

fn row_to_project(r: &rusqlite::Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get("id")?,
        name: r.get("name")?,
        color: r.get("color")?,
        description: r.get("description")?,
        sort_order: r.get("sort_order")?,
        archived: r.get::<_, i64>("archived")? != 0,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn list(conn: &Connection, include_archived: bool) -> anyhow::Result<Vec<Project>> {
    let sql = if include_archived {
        "SELECT * FROM projects WHERE deleted=0 ORDER BY sort_order, created_at"
    } else {
        "SELECT * FROM projects WHERE deleted=0 AND archived=0 ORDER BY sort_order, created_at"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], row_to_project)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Project> {
    conn.query_row(
        "SELECT * FROM projects WHERE id=?1 AND deleted=0",
        [id],
        row_to_project,
    )
    .map_err(super::map_no_rows)
}

pub fn create(
    conn: &db::Context<'_>,
    name: &str,
    color: &str,
    description: Option<&str>,
) -> anyhow::Result<Project> {
    let name = name.trim();
    if name.is_empty() {
        return Err(super::validation("项目名称不能为空"));
    }
    if !is_valid_color(color) {
        return Err(super::validation(format!("无效颜色: {color}（期望 #rrggbb）")));
    }
    let id = db::new_id();
    let now = conn.now_ts();
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM projects WHERE deleted=0",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO projects (id, name, color, description, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        rusqlite::params![id, name, color, description.unwrap_or_default(), next_order, now],
    )?;
    get(conn, &id)
}

fn is_valid_color(c: &str) -> bool {
    c.len() == 7
        && c.starts_with('#')
        && c[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

pub fn update(
    conn: &db::Context<'_>,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
    description: Option<&str>,
) -> anyhow::Result<Project> {
    update_checked(conn, id, name, color, description, None)
}

pub fn update_checked(
    conn: &db::Context<'_>,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
    description: Option<&str>,
    expected: Option<&Project>,
) -> anyhow::Result<Project> {
    conn.write(|tx| {
        let p = get(tx, id)?;
        if expected.is_some_and(|old| {
            old.id != p.id || old.created_at != p.created_at || old.archived != p.archived
        }) {
            return Err(super::validation("项目或归档状态已变化，请重新读取"));
        }
        let new_name = super::edit_text(
            "项目名称", &p.name, expected.map(|v| v.name.as_str()),
            name.map(str::trim).filter(|s| !s.is_empty()),
        )?;
        let new_color = super::edit_text("项目颜色", &p.color, expected.map(|v| v.color.as_str()), color)?;
        let new_desc = super::edit_text(
            "项目描述", &p.description, expected.map(|v| v.description.as_str()), description.map(str::trim),
        )?;
        if !is_valid_color(new_color) {
            return Err(super::validation(format!("无效颜色: {new_color}")));
        }
        if expected.is_some() && new_name == p.name && new_color == p.color && new_desc == p.description {
            return Ok(p);
        }
        tx.execute(
            "UPDATE projects SET name=?2, color=?3, description=?4, updated_at=?5 WHERE id=?1",
            rusqlite::params![id, new_name, new_color, new_desc, conn.now_ts()],
        )?;
        get(tx, id)
    })
}

pub fn set_archived(conn: &db::Context<'_>, id: &str, archived: bool) -> anyhow::Result<Project> {
    get(conn, id)?;
    conn.execute(
        "UPDATE projects SET archived=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, archived as i64, conn.now_ts()],
    )?;
    get(conn, id)
}

pub fn reorder(conn: &db::Context<'_>, ids: &[String]) -> anyhow::Result<()> {
    conn.write(|tx| {
        let now = tx.now_ts();
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE projects SET sort_order=?2, updated_at=?3 WHERE id=?1 AND deleted=0",
                rusqlite::params![id, i as i64, now],
            )?;
        }
        Ok(())
    })
}

/// 软删除：项目下还有链接文件夹/待办/随手记/待决定时拒绝（提示先归档）
pub fn delete(conn: &db::Context<'_>, id: &str) -> anyhow::Result<()> {
    conn.write(|conn| {
        get(conn, id)?;
        let folders: i64 = conn.query_row(
            "SELECT COUNT(*) FROM link_folders WHERE project_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let todos: i64 = conn.query_row(
            "SELECT COUNT(*) FROM todos WHERE project_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let notes: i64 = conn.query_row(
            "SELECT COUNT(*) FROM quick_notes WHERE project_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let decisions: i64 = conn.query_row(
            "SELECT COUNT(*) FROM decisions WHERE project_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        if folders > 0 || todos > 0 || notes > 0 || decisions > 0 {
            return Err(super::validation(format!(
                "项目下还有 {folders} 个链接文件夹、{todos} 条待办、{notes} 条随手记、{decisions} 项待决定，请先归档而不是删除"
            )));
        }
        super::relations::delete_parent(conn, super::relations::Parent::Project, id)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        crate::db::test_conn()
    }

    #[test]
    fn crud_and_validation() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let p = create(&ctx, "星屑旅人", "#c2843a", Some("独立游戏项目")).unwrap();
        assert_eq!(p.sort_order, 0);
        assert_eq!(p.description, "独立游戏项目");
        assert!(!p.archived);
        assert!(create(&ctx, "  ", "#fff", None).is_err());
        assert!(create(&ctx, "x", "red", None).is_err());
        let p2 = update(&ctx, &p.id, Some("星屑旅人 V2"), None, Some("")).unwrap();
        assert_eq!(p2.name, "星屑旅人 V2");
        assert_eq!(p2.color, "#c2843a");
        assert_eq!(p2.description, ""); // 空串清除描述
        assert!(update(&ctx, &p.id, None, Some("bad"), None).is_err());
        assert!(get(&conn, "no-such-id").is_err());
    }

    #[test]
    fn editing_project_merges_disjoint_fields_and_rejects_lost_updates() {
        let c = setup();
        let ctx = crate::db::context(&c);
        let original = create(&ctx, "原名", "#123456", Some("原说明")).unwrap();
        let id = &original.id;
        update(&ctx, id, None, None, Some("其他窗口的说明")).unwrap();
        let saved = update_checked(&ctx, id, Some("新名"), None, Some("原说明"), Some(&original)).unwrap();
        assert_eq!(saved.name, "新名");
        assert_eq!(saved.description, "其他窗口的说明");
        let writes = c.total_changes();
        update_checked(&ctx, id, Some("新名"), None, None, Some(&original)).unwrap();
        assert!(update_checked(&ctx, id, Some("又一名"), Some("#abcdef"), None, Some(&original)).is_err());
        assert_eq!(c.total_changes(), writes);
        assert_eq!(get(&c, id).unwrap().color, "#123456");
        set_archived(&ctx, id, true).unwrap();
        assert!(update_checked(&ctx, id, None, None, Some("旧窗口"), Some(&saved)).is_err());
        let archived = get(&c, id).unwrap();
        assert!(archived.archived);
        assert_eq!(archived.description, saved.description);
    }

    #[test]
    fn archive_and_list() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let p = create(&ctx, "星屑旅人", "#c2843a", None).unwrap();
        create(&ctx, "原型迭代", "#5b8def", None).unwrap();
        assert_eq!(list(&conn, false).unwrap().len(), 2);
        let p = set_archived(&ctx, &p.id, true).unwrap();
        assert!(p.archived);
        assert_eq!(list(&conn, false).unwrap().len(), 1); // 归档默认隐藏
        assert_eq!(list(&conn, true).unwrap().len(), 2); // 含归档可见
        let p = set_archived(&ctx, &p.id, false).unwrap();
        assert!(!p.archived);
    }

    #[test]
    fn reorder_and_delete_guard() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let p1 = create(&ctx, "A", "#c2843a", None).unwrap();
        let p2 = create(&ctx, "B", "#5b8def", None).unwrap();
        reorder(&ctx, &[p2.id.clone(), p1.id.clone()]).unwrap();
        let ls = list(&conn, false).unwrap();
        assert_eq!(ls[0].name, "B");
        assert_eq!(ls[1].name, "A");
        // 空项目可删（软删除）
        delete(&ctx, &p1.id).unwrap();
        assert_eq!(list(&conn, true).unwrap().len(), 1);
    }

    #[test]
    fn delete_blocked_by_children() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let p = create(&ctx, "星屑旅人", "#c2843a", None).unwrap();
        let f = crate::domain::links::create_folder(&ctx, &p.id, "参考资料", None).unwrap();
        let l = crate::domain::links::create_link(&ctx, &f.id, "itch.io", "https://itch.io", None).unwrap();
        assert!(delete(&ctx, &p.id).is_err()); // 有链接文件夹
        crate::domain::links::delete_link(&ctx, &l.id).unwrap();
        crate::domain::links::delete_folder(&ctx, &f.id).unwrap();
        // 清空后可删（软删除）
        delete(&ctx, &p.id).unwrap();
    }

    #[test]
    fn delete_blocked_by_decision() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let p = create(&ctx, "星屑旅人", "#c2843a", None).unwrap();
        crate::domain::decisions::create(
            &ctx,
            &crate::domain::decisions::NewDecision {
                title: "挂项目的决定".into(),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(delete(&ctx, &p.id).is_err()); // 有待决定项
        assert_eq!(list(&conn, true).unwrap().len(), 1); // 未误删
    }
}
