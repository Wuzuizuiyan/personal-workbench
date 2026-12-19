//! Soft deletion leaves the SQL foreign key intact. Enforce the same live-parent
//! rules for local undo and the final state of an incoming sync transaction.
use super::validation;
use crate::db;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

// A deleted milestone may still be referenced by an old task, and a decision
// can retain its source note. These are historical references, not ownership.
const LIVE_PARENTS: &[(&str, &str, &str, &str)] = &[
    ("links", "folder_id", "link_folders", "链接文件夹"),
    ("link_folders", "project_id", "projects", "项目"),
    ("link_folders", "parent_id", "link_folders", "上级文件夹"),
    ("todos", "project_id", "projects", "项目"),
    ("todos", "board_id", "boards", "板块"),
    ("milestones", "board_id", "boards", "板块"),
    ("quick_notes", "board_id", "boards", "板块"),
    ("decisions", "board_id", "boards", "板块"),
    ("quick_notes", "project_id", "projects", "项目"),
    ("decisions", "project_id", "projects", "项目"),
];

const HISTORICAL: &[(&str, &str, &str, &str)] = &[
    ("todos", "milestone_id", "milestones", "里程碑"),
    ("decisions", "source_note_id", "quick_notes", "来源随手记"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    Owner,
    Historical,
}

/// A historical target can be soft-deleted, but a SQL foreign key still
/// requires its row. Both projections use these same ownership definitions.
pub fn parent_fields(
    child: &str,
) -> impl Iterator<Item = (&'static str, &'static str, Reference)> + '_ {
    LIVE_PARENTS
        .iter()
        .map(|&(kind, field, target, _)| (kind, field, target, Reference::Owner))
        .chain(
            HISTORICAL
                .iter()
                .map(|&(kind, field, target, _)| (kind, field, target, Reference::Historical)),
        )
        .filter_map(move |(kind, field, target, role)| {
            (kind == child).then_some((field, target, role))
        })
}

pub fn validate_live_parents(conn: &Connection) -> Result<()> {
    check_parents(conn, None)
}

fn check_parents(conn: &Connection, single: Option<(&str, &str)>) -> Result<()> {
    for &(child, field, parent, label) in LIVE_PARENTS {
        if single.is_some_and(|(table, _)| table != child) {
            continue;
        }
        // SQL identifiers only come from LIVE_PARENTS. Check one child during
        // undo; unrelated historical inconsistencies cannot block that action.
        let filter = if single.is_some() { " AND t.id=?1" } else { "" };
        let sql = format!(
            "SELECT t.id FROM {child} t LEFT JOIN {parent} p ON p.id=t.{field}
             WHERE t.deleted=0 AND t.{field} IS NOT NULL AND (p.id IS NULL OR p.deleted=1)
             {filter} LIMIT 1"
        );
        let ids = single.map(|(_, id)| id);
        let invalid: Option<String> = conn
            .query_row(&sql, rusqlite::params_from_iter(ids), |r| r.get(0))
            .optional()?;
        if let Some(id) = invalid {
            if single.is_some() {
                return Err(validation(format!(
                    "原{label}已删除或不存在，无法撤销删除。请先核对归属。"
                )));
            }
            return Err(validation(format!(
                "原{label}已删除或不存在，请检查 {child}.{field}（{id}）"
            )));
        }
    }
    let scope = single.map_or(Scope::All, |(kind, id)| Scope::Child(kind, id));
    check_projected_references(conn, scope)
}

pub(super) enum Parent {
    Project,
    Board,
    Folder,
    Milestone,
    Note,
}

enum Scope<'a> {
    All,
    Child(&'a str, &'a str),
    Parent(&'a str, &'a str),
}

/// Caller holds the write transaction and has checked the business deletion rules.
/// A restored private parent can acquire new dependants before its first upload.
pub(super) fn delete_parent(conn: &db::Context<'_>, parent: Parent, id: &str) -> Result<()> {
    anyhow::ensure!(!conn.is_autocommit(), "删除归属项需要写事务");
    let table = match parent {
        Parent::Project => "projects",
        Parent::Board => "boards",
        Parent::Folder => "link_folders",
        Parent::Milestone => "milestones",
        Parent::Note => "quick_notes",
    };
    conn.execute(
        &format!("UPDATE {table} SET deleted=1, updated_at=?2 WHERE id=?1"),
        params![id, conn.now_ts()],
    )?;
    let private: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sync_base WHERE kind=?1 AND rid=?2 AND rev=0)",
        params![table, id],
        |row| row.get(0),
    )?;
    if private {
        check_projected_references(conn, Scope::Parent(table, id))?;
    }
    Ok(())
}

// A deleted row normally still satisfies a foreign key on both devices. A
// private rev=0 tombstone instead exists only in this database. Never publish
// its dependants, including historical references and ordinary tombstones.
fn check_projected_references(conn: &Connection, scope: Scope<'_>) -> Result<()> {
    if matches!(scope, Scope::All)
        && !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_base WHERE rev=0)",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok(());
    }
    // During undo the child is live, so its owners were already checked.
    let owners = if matches!(scope, Scope::Child(..)) {
        &[][..]
    } else {
        LIVE_PARENTS
    };
    for &(child, field, parent, label) in HISTORICAL.iter().chain(owners) {
        let (filter, ids) = match scope {
            Scope::All => ("", None),
            Scope::Child(kind, id) if kind == child => (" AND t.id=?1", Some(id)),
            Scope::Parent(kind, id) if kind == parent => (" AND p.id=?1", Some(id)),
            _ => continue,
        };
        let sql = format!(
            "SELECT t.id FROM {child} t
             JOIN {parent} p ON p.id=t.{field} AND p.deleted=1
             JOIN sync_base b ON b.kind='{parent}' AND b.rid=p.id AND b.rev=0
             WHERE (t.deleted=0 OR NOT EXISTS (
                SELECT 1 FROM sync_base h WHERE h.kind='{child}' AND h.rid=t.id AND h.rev=0
             )) {filter} LIMIT 1"
        );
        let blocked: Option<String> = conn
            .query_row(&sql, rusqlite::params_from_iter(ids), |r| r.get(0))
            .optional()?;
        if let Some(id) = blocked {
            return Err(validation(format!(
                "关联的{label}仅保留在本机，请先核对关联 {child}.{field}（{id}）"
            )));
        }
    }
    Ok(())
}

pub(super) enum Restorable {
    Todo,
    Note,
    Milestone,
    Link,
}

pub(super) fn restore<T>(
    conn: &db::Context<'_>,
    kind: Restorable,
    id: &str,
    get: fn(&Connection, &str) -> Result<T>,
) -> Result<T> {
    let (table, label) = match kind {
        Restorable::Todo => ("todos", "待办"),
        Restorable::Note => ("quick_notes", "随手记"),
        Restorable::Milestone => ("milestones", "里程碑"),
        Restorable::Link => ("links", "链接"),
    };
    conn.write(|tx| {
        let changed = tx.execute(
            &format!("UPDATE {table} SET deleted=0, updated_at=?2 WHERE id=?1 AND deleted=1"),
            params![id, conn.now_ts()],
        )?;
        if changed != 0 {
            // A rejected undo rolls back updated_at, the revision and dirty marker too.
            check_parents(tx, Some((table, id)))?;
        }
        get(tx, id).map_err(|e| {
            if e.is::<super::ValidationError>() {
                validation(format!("{label}不存在: {id}"))
            } else {
                e
            }
        })
    })
}
