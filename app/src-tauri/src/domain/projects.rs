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
    Ok(conn
        .query_row(
            "SELECT * FROM projects WHERE id=?1 AND deleted=0",
            [id],
            row_to_project,
        )
        .map_err(super::map_no_rows)?)
}

pub fn create(
    conn: &Connection,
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
    let now = db::now_ts();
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
    conn: &Connection,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
    description: Option<&str>,
) -> anyhow::Result<Project> {
    let p = get(conn, id)?;
    let new_name = name.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(&p.name);
    let new_color = color.unwrap_or(&p.color);
    if !is_valid_color(new_color) {
        return Err(super::validation(format!("无效颜色: {new_color}")));
    }
    let new_desc = description.map(str::trim).unwrap_or(&p.description);
    conn.execute(
        "UPDATE projects SET name=?2, color=?3, description=?4, updated_at=?5 WHERE id=?1",
        rusqlite::params![id, new_name, new_color, new_desc, db::now_ts()],
    )?;
    get(conn, id)
}

pub fn set_archived(conn: &Connection, id: &str, archived: bool) -> anyhow::Result<Project> {
    get(conn, id)?;
    conn.execute(
        "UPDATE projects SET archived=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, archived as i64, db::now_ts()],
    )?;
    get(conn, id)
}

pub fn reorder(conn: &Connection, ids: &[String]) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    let now = db::now_ts();
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE projects SET sort_order=?2, updated_at=?3 WHERE id=?1 AND deleted=0",
            rusqlite::params![id, i as i64, now],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// 软删除：项目下还有链接文件夹/待办/随手记/待决定时拒绝（提示先归档）
pub fn delete(conn: &Connection, id: &str) -> anyhow::Result<()> {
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
    conn.execute(
        "UPDATE projects SET deleted=1, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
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
        let p = create(&conn, "星屑旅人", "#c2843a", Some("独立游戏项目")).unwrap();
        assert_eq!(p.sort_order, 0);
        assert_eq!(p.description, "独立游戏项目");
        assert!(!p.archived);
        assert!(create(&conn, "  ", "#fff", None).is_err());
        assert!(create(&conn, "x", "red", None).is_err());
        let p2 = update(&conn, &p.id, Some("星屑旅人 V2"), None, Some("")).unwrap();
        assert_eq!(p2.name, "星屑旅人 V2");
        assert_eq!(p2.color, "#c2843a");
        assert_eq!(p2.description, ""); // 空串清除描述
        assert!(update(&conn, &p.id, None, Some("bad"), None).is_err());
        assert!(get(&conn, "no-such-id").is_err());
    }

    #[test]
    fn archive_and_list() {
        let conn = setup();
        let p = create(&conn, "星屑旅人", "#c2843a", None).unwrap();
        create(&conn, "原型迭代", "#5b8def", None).unwrap();
        assert_eq!(list(&conn, false).unwrap().len(), 2);
        let p = set_archived(&conn, &p.id, true).unwrap();
        assert!(p.archived);
        assert_eq!(list(&conn, false).unwrap().len(), 1); // 归档默认隐藏
        assert_eq!(list(&conn, true).unwrap().len(), 2); // 含归档可见
        let p = set_archived(&conn, &p.id, false).unwrap();
        assert!(!p.archived);
    }

    #[test]
    fn reorder_and_delete_guard() {
        let conn = setup();
        let p1 = create(&conn, "A", "#c2843a", None).unwrap();
        let p2 = create(&conn, "B", "#5b8def", None).unwrap();
        reorder(&conn, &[p2.id.clone(), p1.id.clone()]).unwrap();
        let ls = list(&conn, false).unwrap();
        assert_eq!(ls[0].name, "B");
        assert_eq!(ls[1].name, "A");
        // 空项目可删（软删除）
        delete(&conn, &p1.id).unwrap();
        assert_eq!(list(&conn, true).unwrap().len(), 1);
    }

    #[test]
    fn delete_blocked_by_children() {
        let conn = setup();
        let p = create(&conn, "星屑旅人", "#c2843a", None).unwrap();
        let f = crate::domain::links::create_folder(&conn, &p.id, "参考资料", None).unwrap();
        let l = crate::domain::links::create_link(&conn, &f.id, "itch.io", "https://itch.io", None).unwrap();
        assert!(delete(&conn, &p.id).is_err()); // 有链接文件夹
        crate::domain::links::delete_link(&conn, &l.id).unwrap();
        crate::domain::links::delete_folder(&conn, &f.id).unwrap();
        // 清空后可删（软删除）
        delete(&conn, &p.id).unwrap();
    }

    #[test]
    fn delete_blocked_by_decision() {
        let conn = setup();
        let p = create(&conn, "星屑旅人", "#c2843a", None).unwrap();
        crate::domain::decisions::create(
            &conn,
            &crate::domain::decisions::NewDecision {
                title: "挂项目的决定".into(),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(delete(&conn, &p.id).is_err()); // 有待决定项
        assert_eq!(list(&conn, true).unwrap().len(), 1); // 未误删
    }
}
