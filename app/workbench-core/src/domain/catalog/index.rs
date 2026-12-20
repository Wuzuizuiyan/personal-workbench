//! Native projections stay next to the existing tables; no new copies of
//! notes or documents. All SQL fragments below are compile-time constants.
use super::{super::runs::ObjectKey, *};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};

const FIELDS:&str="SELECT source,kind,object_id,project_id,title,summary,locator,version,availability,metadata_json,revision,updated_at FROM workspace_items";

fn registered_row(r: &Row<'_>) -> rusqlite::Result<Item> {
    let raw: String = r.get(9)?;
    Ok(Item {
        object: ObjectKey {
            source: r.get(0)?,
            kind: r.get(1)?,
            id: r.get(2)?,
        },
        project_id: r.get(3)?,
        title: r.get(4)?,
        summary: r.get(5)?,
        locator: r.get(6)?,
        version: r.get(7)?,
        availability: r.get(8)?,
        metadata: serde_json::from_str(&raw).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e))
        })?,
        revision: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

pub(super) fn registered(c: &Connection, k: &ObjectKey) -> Result<Option<Item>> {
    Ok(c.query_row(
        &format!("{FIELDS} WHERE source=? AND kind=? AND object_id=?"),
        params![k.source, k.kind, k.id],
        registered_row,
    )
    .optional()?)
}

// Native rows project ID, scope, title, text, revision pointer and locator.
// For plugin callers both discovery AND the underlying permission are required.
const NATIVE:&[(&str,&str,&str)]=&[
    ("project","list_projects","SELECT id,id,name,description,updated_at,'' FROM projects WHERE deleted=0"),
    ("todo","get_todo","SELECT id,project_id,title,note,updated_at,'' FROM todos WHERE deleted=0"),
    ("decision","list_decisions","SELECT id,project_id,title,context||' '||coalesce(resolution,''),updated_at,coalesce(source_ref,'') FROM decisions WHERE deleted=0"),
    ("note","search_notes","SELECT id,project_id,substr(content,1,60),content,updated_at,'' FROM quick_notes WHERE deleted=0"),
    ("folder","list_link_folders","SELECT id,project_id,name,'',updated_at,'' FROM link_folders WHERE deleted=0"),
    ("link","list_links","SELECT l.id,f.project_id,l.title,l.note,l.updated_at,l.url FROM links l JOIN link_folders f ON l.folder_id=f.id WHERE l.deleted=0 AND f.deleted=0"),
    ("report","read_report","SELECT id,NULL,period_type||' '||period_key,content,updated_at,'' FROM report_sections WHERE deleted=0"),
    ("board","list_boards","SELECT id,NULL,name,'',updated_at,'' FROM boards WHERE deleted=0"),
    ("milestone","list_milestones","SELECT id,NULL,title,coalesce(phase,''),updated_at,'' FROM milestones WHERE deleted=0"),
    ("run","list_runs","SELECT r.id,r.project_id,coalesce(json_extract(e.details_json,'$.current_goal'),json_extract(r.origin_json,'$.goal')),e.summary,r.updated_at,'' FROM work_runs r JOIN work_run_events e ON e.run_id=r.id AND e.revision=r.revision"),
];

pub(super) fn visible(env: &Catalog, key: &ObjectKey) -> bool {
    key.source != "workbench"
        || key.kind == "todo" && env.allows("list_todos")
        || key.kind != "todo"
            && NATIVE
                .iter()
                .any(|(kind, perm, _)| key.kind == *kind && env.allows(perm))
}

fn native(r: &Row<'_>, kind: &str) -> rusqlite::Result<Item> {
    let updated_at: String = r.get(4)?;
    let id: String = r.get(0)?;
    let locator: String = r.get(5)?;
    Ok(Item {
        object: ObjectKey {
            source: "workbench".into(),
            kind: kind.into(),
            id: id.clone(),
        },
        project_id: r.get(1)?,
        title: r.get(2)?,
        summary: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        locator: if locator.is_empty() {
            format!("workbench:{kind}/{id}")
        } else {
            locator
        },
        availability: "available".into(),
        version: updated_at.clone(),
        updated_at,
        revision: None,
        metadata: Metadata::default(),
    })
}

pub(super) fn object(
    c: &Connection,
    env: &Catalog,
    key: &ObjectKey,
    scope: Option<&str>,
) -> Result<Option<Item>> {
    let item = if key.source == "workbench" {
        let Some((_, _, sql)) = NATIVE.iter().find(|(kind, permission, _)| {
            *kind == key.kind
                && (env.allows(permission) || *kind == "todo" && env.allows("list_todos"))
        }) else {
            return Ok(None);
        };
        c.query_row(
            &format!(
                "WITH o(k,p,t,s,v,l) AS ({sql}) SELECT k,p,t,substr(s,1,900),v,l FROM o WHERE k=?"
            ),
            [&key.id],
            |r| native(r, &key.kind),
        )
        .optional()?
    } else if key.kind == "action" {
        env.actions.iter().find(|item| &item.object == key).cloned()
    } else {
        registered(c, key)?
    };
    Ok(item.filter(|i| in_scope(i, scope)))
}
pub(super) fn in_scope(item: &Item, scope: Option<&str>) -> bool {
    scope.is_none()
        || item.project_id.as_deref() == scope
        || (item.project_id.is_none() && item.object.source != "workbench")
}

pub(super) fn candidates(
    c: &Connection,
    env: &Catalog,
    f: &Search,
    history: bool,
) -> Result<Vec<Item>> {
    let mut result = Vec::new();
    let q = f.query.trim();
    if !history {
        result.extend(
            env.actions
                .iter()
                .filter(|i| in_scope(i, f.project_id.as_deref()))
                .cloned(),
        );
        let mut stmt = c.prepare(&format!(
            "{FIELDS} WHERE (?1 IS NULL OR project_id IS NULL OR project_id=?1)
             AND (?2 IS NULL OR kind=?2) AND (?3 IS NULL OR source=?3)
             AND (instr(lower(title||' '||summary||' '||object_id||' '||source),lower(?4))>0
                OR instr(lower(json_extract(metadata_json,'$.keywords')),lower(?4))>0)"
        ))?;
        let matches = stmt.query_map(params![f.project_id, f.kind, f.source, q], registered_row)?;
        result.extend(matches.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    if f.capabilities_only || f.source.as_deref().is_some_and(|s| s != "workbench") {
        return Ok(result);
    }
    for &(kind, permission, sql) in NATIVE {
        let list_permission = if kind == "todo" {
            "list_todos"
        } else {
            permission
        };
        if !env.allows(list_permission) || f.kind.as_deref().is_some_and(|k| kind != k) {
            continue;
        }
        let column = if history {
            "coalesce(s,'')||' '||l"
        } else {
            "t||' '||k"
        };
        // An empty search is a capability/object index. Do not enumerate all
        // tasks and notes until the caller selects a category or enters a term.
        if q.is_empty() && f.kind.is_none() {
            continue;
        }
        let mut stmt = c.prepare(&format!(
            "WITH o(k,p,t,s,v,l) AS ({sql})
            SELECT k,p,t,substr(s,1,180),v,l FROM o
            WHERE (?1 IS NULL OR p=?1) AND instr(lower({column}),lower(?2))>0"
        ))?;
        let matches = stmt.query_map(params![f.project_id, q], |r| native(r, kind))?;
        result.extend(matches.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    Ok(result)
}
