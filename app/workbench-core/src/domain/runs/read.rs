use super::{
    super::{validation, with_read_snapshot},
    *,
};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};

const SUMMARY: &str = "SELECT r.id, r.project_id,r.todo_id,t.title,t.status,r.provider,
   COALESCE(json_extract(e.details_json,'$.current_goal'),json_extract(r.origin_json,'$.goal')),
   COALESCE(json_extract(e.details_json,'$.current_authorization'),json_extract(r.origin_json,'$.authorization')),
   r.revision,r.state,e.actor,e.kind,e.summary,
   json_extract(e.details_json,'$.action'),json_extract(e.details_json,'$.deliverable'),
   json_extract(e.details_json,'$.blockers'),json_extract(e.details_json,'$.next'),r.created_at,r.updated_at
   FROM work_runs r JOIN work_run_events e ON r.id=e.run_id AND r.revision=e.revision
   LEFT JOIN todos t ON t.id=r.todo_id AND t.project_id=r.project_id AND t.deleted=0 ";

fn summary(r: &Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        run_id: r.get(0)?,
        project_id: r.get(1)?,
        todo_id: r.get(2)?,
        title: r.get(3)?,
        task_status: r.get(4)?,
        provider: r.get(5)?,
        goal: r.get(6)?,
        authorization: r.get(7)?,
        revision: r.get(8)?,
        state: r.get(9)?,
        actor: r.get(10)?,
        kind: r.get(11)?,
        summary: r.get(12)?,
        action: r.get(13)?,
        deliverable: r.get(14)?,
        blockers: serde_json::from_str(&r.get::<_, String>(15)?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(15, rusqlite::types::Type::Text, Box::new(e))
        })?,
        next: r.get(16)?,
        created_at: r.get(17)?,
        updated_at: r.get(18)?,
    })
}

pub(super) fn current(c: &Connection, id: &str) -> Result<Summary> {
    c.query_row(&format!("{SUMMARY} WHERE r.id=?"), [id], summary)
        .optional()?
        .ok_or_else(|| validation("找不到这次执行"))
}

pub fn list(c: &Connection, f: &Filter) -> Result<Page> {
    let limit = f.limit.unwrap_or(12).clamp(1, 50);
    let sql = format!(
        "{SUMMARY} WHERE (?1 IS NULL OR r.project_id=?1)
            AND (?2 IS NULL OR r.todo_id=?2) AND (?3 IS NULL OR r.provider=?3)
            AND (NOT ?4 OR (r.state IN ('running','waiting') AND (r.todo_id IS NULL OR t.id IS NOT NULL)
                AND EXISTS(SELECT 1 FROM projects p WHERE p.id=r.project_id AND p.deleted=0 AND p.archived=0)))
            AND (?5 IS NULL OR r.id IN (SELECT run_id FROM work_run_refs
                WHERE source=?5 AND kind=?6 AND object_id=?7))
            ORDER BY r.updated_at DESC,r.rowid DESC LIMIT ?8 OFFSET ?9"
    );
    let key = f.object.as_ref();
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(
        params![
            f.project_id,
            f.todo_id,
            f.provider,
            f.active,
            key.map(|v| &v.source),
            key.map(|v| &v.kind),
            key.map(|v| &v.id),
            limit + 1,
            f.offset
        ],
        summary,
    )?;
    let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let truncated = items.len() > limit;
    items.truncate(limit);
    Ok(Page {
        items,
        next_offset: truncated.then(|| f.offset + limit),
        truncated,
    })
}

fn entry(r: &Row<'_>, private: bool) -> Result<Entry> {
    let mut details: Details = serde_json::from_str(&r.get::<_, String>(6)?)?;
    if !private {
        details.data = serde_json::Value::Null;
    }
    Ok(Entry {
        revision: r.get(0)?,
        at: r.get(1)?,
        event: Event {
            actor: r.get(2)?,
            kind: r.get(3)?,
            state: r.get(4)?,
            summary: r.get(5)?,
            details,
        },
    })
}

/// The owner and local user can recover the original payload. Other approved
/// readers receive public facts and references only. No implicit history.
pub fn read(c: &Connection, f: &Read, plugin: Option<&str>) -> Result<Record> {
    with_read_snapshot(c, |c| {
        let current = current(c, &f.run_id)?;
        let private = plugin.is_none_or(|p| p == current.provider);
        let raw: String = c.query_row(
            "SELECT origin_json FROM work_runs WHERE id=?",
            [&f.run_id],
            |r| r.get(0),
        )?;
        let mut origin: Origin = serde_json::from_str(&raw)?;
        if !private {
            origin.parameters = serde_json::Value::Null;
            origin.data = serde_json::Value::Null;
        }
        let mut stmt = c.prepare(
            "SELECT revision,created_at,actor,kind,state,summary,details_json
          FROM work_run_events WHERE run_id=?1 AND revision>?2 ORDER BY revision LIMIT ?3",
        )?;
        let latest = entry(
            stmt.query(params![f.run_id, current.revision - 1, 1])?
                .next()?
                .ok_or_else(|| validation("执行记录缺少最新事件"))?,
            private,
        )?;
        let mut next_after = None;
        let history = if let Some(after) = f.after {
            let limit = f.limit.unwrap_or(12).clamp(1, 64);
            let mut rows = stmt.query(params![f.run_id, after.max(0), limit])?;
            let mut page = Vec::new();
            let mut bytes = 0;
            while let Some(row) = rows.next()? {
                bytes += row.get_ref(6)?.as_str()?.len();
                if bytes > 384 * 1024 && !page.is_empty() {
                    break;
                }
                page.push(entry(row, private)?);
            }
            next_after = page
                .last()
                .map(|v| v.revision)
                .filter(|n| *n < current.revision);
            Some(page)
        } else {
            None
        };
        Ok(Record {
            current,
            origin,
            latest,
            history,
            next_after,
        })
    })
}
