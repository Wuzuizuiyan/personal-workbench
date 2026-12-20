//! Relationships are derived from executions and references, including ones
//! retained after removal of a provider. Never follow a path or an external URL.
use super::{
    super::runs::{self, ObjectKey, Reference},
    index, *,
};
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn related(
    c: &Connection,
    env: &Catalog,
    f: &Lookup,
    mut refs: Vec<Reference>,
) -> Result<Value> {
    let k = &f.object;
    let mut counts = (0, 0);
    let mut recent = Vec::new();
    if env.allows("list_runs") {
        let params = params![k.source, k.kind, k.id, f.project_id];
        let base = "FROM work_runs r WHERE (?4 IS NULL OR r.project_id=?4) AND
                ((?1='workbench' AND ?2='run' AND r.id=?3) OR r.id IN
                (SELECT run_id FROM work_run_refs WHERE source=?1 AND kind=?2 AND object_id=?3))";
        counts = c.query_row(
            &format!("SELECT count(*),count(*) FILTER (WHERE r.state='completed') {base}"),
            params,
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        let mut stmt = c.prepare(&format!(
            "SELECT DISTINCT source,kind,object_id,relation FROM work_run_refs
            WHERE run_id IN (SELECT r.id {base}) ORDER BY source,kind,object_id,relation"
        ))?;
        let rows = stmt.query_map(params, |r| {
            Ok(Reference {
                object: ObjectKey {
                    source: r.get(0)?,
                    kind: r.get(1)?,
                    id: r.get(2)?,
                },
                relation: r.get(3)?,
            })
        })?;
        refs.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        let page = runs::list(
            c,
            &runs::Filter {
                project_id: f.project_id.clone(),
                object: Some(k.clone()),
                limit: Some(3),
                ..Default::default()
            },
        )?;
        for run in page.items {
            recent.push(json!({"run_id":run.run_id,"state":run.state,"goal":run.goal,"summary":run.summary,"updated_at":run.updated_at}));
        }
    }
    // Incoming, explicitly declared relationships do not require a new graph.
    let mut stmt=c.prepare("SELECT DISTINCT wi.source,wi.kind,wi.object_id FROM workspace_items wi,
      json_each(wi.metadata_json,'$.refs') edge
      WHERE json_extract(edge.value,'$.object.source')=? AND json_extract(edge.value,'$.object.kind')=?
      AND json_extract(edge.value,'$.object.id')=? AND (?4 IS NULL OR wi.project_id IS NULL OR wi.project_id=?4)
      ORDER BY wi.source,wi.kind,wi.object_id")?;
    let rev = stmt.query_map(params![k.source, k.kind, k.id, f.project_id], |r| {
        Ok(Reference {
            object: ObjectKey {
                source: r.get(0)?,
                kind: r.get(1)?,
                id: r.get(2)?,
            },
            relation: "referenced_by".into(),
        })
    })?;
    refs.extend(rev.collect::<rusqlite::Result<Vec<_>>>()?);
    let mut unique = HashSet::new();
    let mut items = Vec::new();
    let mut more = false;
    let offset = f.offset.unwrap_or_default();
    let limit = f.limit.unwrap_or(8).clamp(1, 32);
    let mut consumed = 0;
    for reference in refs {
        let key = &reference.object;
        if key == k || !index::visible(env, key) || !unique.insert(key.clone()) {
            continue;
        }
        let item = index::object(c, env, key, None)?;
        if item
            .as_ref()
            .is_some_and(|i| !index::in_scope(i, f.project_id.as_deref()))
        {
            continue;
        }
        consumed += 1;
        if consumed <= offset {
            continue;
        }
        if items.len() == limit {
            more = true;
            break;
        }
        let state = match item.as_ref() {
            Some(v) => super::lookup::status(c, env, v, f.project_id.as_deref())?.0,
            None => "missing",
        };
        items.push(json!({"object":key,"relation":reference.relation,
           "title":item.as_ref().map(|v|&v.title),"status":state}));
    }
    Ok(
        json!({"runs":recent,"run_count":counts.0,"completed_runs":counts.1,"items":items,
        "next_offset":more.then_some(offset+limit)}),
    )
}
