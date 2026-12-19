//! File paths from another device are text, never a local launch target.
//! Origin belongs to the exact visible value or saved draft, not the wire row.
use super::Record;
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::Value;

/// Compare the exact saved URL as well as the link ID. A local replacement
/// must not inherit the previous device's text-only flag. The same check is
/// used by the single-link open command and by project reads.
pub(crate) fn external_file_ids<'a>(
    c: &Connection,
    links: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<std::collections::HashSet<String>> {
    let requested: std::collections::HashMap<_, _> = links
        .into_iter()
        .filter(|(_, url)| url.starts_with("file://"))
        .collect();
    if requested.is_empty() {
        return Ok(Default::default());
    }
    let mut stmt = c.prepare(
        "SELECT x.rid FROM json_each(?1) AS input
         JOIN sync_external_links AS x ON x.rid=input.key AND x.url=input.value",
    )?;
    let rows = stmt.query_map([serde_json::to_string(&requested)?], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn external_file(c: &Connection, id: &str, url: &str) -> Result<bool> {
    Ok(external_file_ids(c, [(id, url)])?.contains(id))
}

fn file_url(record: &Record) -> Option<&str> {
    if record.kind != "links" {
        return None;
    }
    record.row["url"]
        .as_str()
        .filter(|url| url.starts_with("file://"))
}

fn remember(c: &Connection, id: &str, url: &str) -> Result<()> {
    c.execute(
        "INSERT INTO sync_external_links(rid,url) VALUES(?1,?2)
         ON CONFLICT(rid) DO UPDATE SET url=excluded.url",
        params![id, url],
    )?;
    Ok(())
}

/// Only a newly visible path is from this delivery. A merged title or a
/// received update with an unchanged local URL must not change its origin.
pub(super) fn received(c: &Connection, previous: Option<&Record>, visible: &Record) -> Result<()> {
    if let Some(url) = file_url(visible) {
        if previous.and_then(file_url) != Some(url) {
            remember(c, visible.id()?, url)?;
        }
    }
    Ok(())
}

pub(super) fn save(c: &Connection, local: &Record, draft: &mut Value) -> Result<()> {
    if let Some(url) = file_url(local) {
        draft["local_file_text_only"] = Value::Bool(external_file(c, local.id()?, url)?);
    }
    Ok(())
}

pub(super) fn restore(c: &Connection, local: &Record, draft: &Value) -> Result<()> {
    if let Some(url) = file_url(local) {
        // Drafts from earlier versions carry no evidence of local origin.
        if draft["local_file_text_only"].as_bool() == Some(false) {
            // A later delivery can match a previously authored local path.
            // Only this explicit selection can revoke the exact matching flag.
            c.execute(
                "DELETE FROM sync_external_links WHERE rid=?1 AND url=?2",
                params![local.id()?, url],
            )?;
        } else {
            remember(c, local.id()?, url)?;
        }
    }
    Ok(())
}
