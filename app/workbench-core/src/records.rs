//! Protocol v1. Only these columns ever cross a device boundary. SQL identifiers
//! below are taken from this static list, never directly from a request.
use crate::domain::relations::{parent_fields, Reference};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod protocol_v1;

pub const VERSION: i64 = 1;
pub const MAX_BYTES: usize = 48 * 1024 * 1024;
pub const TABLES: &[(&str, &str)] = &[
    ("projects","id,name,color,description,sort_order,archived,created_at,updated_at,deleted"),
    ("boards","id,name,color,sort_order,manual_progress,archived,created_at,updated_at,deleted"),
    ("milestones","id,board_id,title,done,done_date,target_date,sort_order,created_at,updated_at,deleted,phase"),
    ("quick_notes","id,date,board_id,content,created_at,updated_at,deleted,project_id"),
    ("todos","id,board_id,milestone_id,title,note,start_date,due_date,done,done_at,sort_order,created_at,updated_at,deleted,status,project_id"),
    ("decisions","id,board_id,title,context,status,resolution,source_note_id,created_date,decided_date,created_at,updated_at,deleted,project_id,source_kind,source_ref"),
    ("link_folders","id,project_id,name,sort_order,created_at,updated_at,deleted,parent_id"),
    ("links","id,folder_id,title,url,note,sort_order,created_at,updated_at,deleted"),
    ("report_sections","id,period_type,period_key,content,source,created_at,updated_at,deleted"),
];

pub type Key = (String, String);
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub kind: String,
    pub row: Value,
    pub rev: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub seq: i64,
    pub actor: String,
    pub op: String,
    pub rows: Vec<Record>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upload {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
    pub rows: Vec<Record>,
    #[serde(default)]
    pub initial: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Binding {
    pub workspace: String,
    pub epoch: String,
    pub device: String,
    pub phase: String,
    pub cursor: i64,
}

pub fn binding(c: &Connection) -> Result<Option<Binding>> {
    Ok(c.query_row(
        "SELECT workspace,epoch,device,phase,cursor FROM sync_state WHERE id=1",
        [],
        |r| {
            Ok(Binding {
                workspace: r.get(0)?,
                epoch: r.get(1)?,
                device: r.get(2)?,
                phase: r.get(3)?,
                cursor: r.get(4)?,
            })
        },
    )
    .optional()?)
}

pub fn spec(kind: &str) -> Result<(&'static str, &'static str)> {
    TABLES
        .iter()
        .copied()
        .find(|(k, _)| *k == kind)
        .context("未知的同步类型")
}

fn projection(columns: &str) -> String {
    let args = columns
        .split(',')
        .map(|s| format!("'{s}',t.{s}"))
        .collect::<Vec<_>>();
    format!("json_object({})", args.join(","))
}

impl Record {
    pub fn id(&self) -> Result<&str> {
        self.row["id"]
            .as_str()
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
            .context("无效的记录标识")
    }
    pub fn key(&self) -> Result<Key> {
        Ok((self.kind.clone(), self.id()?.to_owned()))
    }
    pub fn validate(&self) -> Result<()> {
        use crate::domain::{decisions, links, period};
        let (kind, cols) = spec(&self.kind)?;
        self.id()?;
        let obj = self.row.as_object().context("无效的记录")?;
        ensure!(
            self.rev >= 0 && obj.len() == cols.split(',').count(),
            "同步版本或字段数量错误"
        );
        let r = &self.row;
        for field in cols.split(',') {
            let v = obj.get(field).context("同步记录字段不完整")?;
            if v.is_null() {
                continue;
            } // NOT NULL constraints are enforced in the transaction.
            match field {
                "done" | "archived" | "deleted" => {
                    ensure!(matches!(v.as_i64(), Some(0 | 1)), "状态位错误")
                }
                "manual_progress" => ensure!(matches!(v.as_i64(), Some(0..=100)), "进度越界"),
                "sort_order" => ensure!(v.is_i64(), "顺序字段错误"),
                _ => {
                    let s = v.as_str().context("同步记录需要文本字段")?;
                    ensure!(!s.contains('\0'), "字段含空字符");
                    if matches!(field, "name" | "title" | "content") {
                        ensure!(!s.trim().is_empty(), "空标题或正文");
                    }
                    if matches!(
                        field,
                        "start_date"
                            | "due_date"
                            | "date"
                            | "created_date"
                            | "decided_date"
                            | "done_date"
                            | "target_date"
                    ) {
                        period::parse_date(s)?;
                    }
                    if field == "color" {
                        ensure!(
                            s.len() == 7
                                && s.starts_with('#')
                                && s[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                            "颜色无效"
                        );
                    }
                }
            }
        }
        match kind {
            "todos" => {
                let status = r["status"].as_str().unwrap_or("");
                ensure!(
                    matches!(status, "todo" | "doing" | "done")
                        && (r["done"] == 1) == (status == "done")
                        && r["done_at"].is_null() == (status != "done"),
                    "完成状态不一致"
                );
            }
            "decisions" => {
                ensure!(
                    matches!(
                        r["status"].as_str(),
                        Some("pending" | "decided" | "dropped")
                    ),
                    "决定状态错误"
                );
                ensure!(
                    decisions::SOURCE_KINDS.contains(&r["source_kind"].as_str().unwrap_or("")),
                    "来源错误"
                );
            }
            "links" => ensure!(
                links::is_valid_url(r["url"].as_str().unwrap_or("")),
                "链接格式错误"
            ),
            "report_sections" => {
                period::period_date_range(
                    r["period_type"].as_str().unwrap_or(""),
                    r["period_key"].as_str().unwrap_or(""),
                )?;
                ensure!(
                    matches!(r["source"].as_str(), Some("human" | "ai")),
                    "报告来源错误"
                );
            }
            _ => {}
        }
        Ok(())
    }

    /// New timestamps must be canonical. Stored v1 logs and unrelated edits
    /// to an old row may carry legacy text. Replay must not depend on the
    /// receiving device's current clock or alter its confirmed baseline.
    pub fn validate_change(&self, prior: Option<&Record>) -> Result<()> {
        if self.kind == "todos"
            && !prior.is_some_and(|old| old.row["done_at"] == self.row["done_at"])
        {
            if let Some(at) = self.row["done_at"].as_str() {
                ensure!(
                    crate::db::normalize_timestamp(at).as_deref() == Some(at),
                    "任务 {} 的完成时间需要核对，请使用有效的 YYYY-MM-DD HH:MM:SS",
                    self.id()?
                );
            }
        }
        Ok(())
    }

    // Called only inside a transaction, after the complete write set has been checked.
    // On update leave all device-private fields intact, including old session/agent FKs.
    pub fn put(&self, c: &Connection) -> Result<()> {
        self.validate()?;
        let (kind, cols) = spec(&self.kind)?;
        let fields: Vec<_> = cols.split(',').collect();
        let values = fields
            .iter()
            .map(|f| format!("json_extract(?1,'$.{f}')"))
            .collect::<Vec<_>>()
            .join(",");
        let updates = fields
            .iter()
            .skip(1)
            .map(|f| format!("{f}=excluded.{f}"))
            .collect::<Vec<_>>()
            .join(",");
        c.execute(&format!("INSERT INTO {kind}({cols}) VALUES ({values}) ON CONFLICT(id) DO UPDATE SET {updates}"),
                  [self.row.to_string()])?;
        Ok(())
    }
    pub fn save_base(&self, c: &Connection) -> Result<()> {
        c.execute(
            "INSERT INTO sync_base(kind,rid,rev,body) VALUES(?1,?2,?3,?4)
          ON CONFLICT(kind,rid) DO UPDATE SET rev=excluded.rev,body=excluded.body",
            params![self.kind, self.id()?, self.rev, self.row.to_string()],
        )?;
        Ok(())
    }
    pub fn clear_dirty(&self, c: &Connection) -> Result<()> {
        clear_dirty(c, &self.kind, self.id()?)
    }
    pub fn parents(&self) -> impl Iterator<Item = (Key, Reference)> + '_ {
        parent_fields(&self.kind).filter_map(|(field, parent, role)| {
            let id = self.row[field].as_str()?;
            Some(((parent.to_owned(), id.to_owned()), role))
        })
    }
}

pub fn base(c: &Connection, kind: &str, id: &str) -> Result<Option<Record>> {
    Ok(stored_version(c, kind, id)?.filter(|record| record.rev > 0))
}

/// Includes the local rev=0 marker. It is never a confirmed merge baseline.
pub fn stored_version(c: &Connection, kind: &str, id: &str) -> Result<Option<Record>> {
    let pair: Option<(i64, String)> = c
        .query_row(
            "SELECT rev,body FROM sync_base WHERE kind=?1 AND rid=?2",
            params![kind, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    pair.map(|(rev, text)| {
        Ok(Record {
            kind: kind.into(),
            rev,
            row: serde_json::from_str(&text)?,
        })
    })
    .transpose()
}
pub fn current(c: &Connection, kind: &str, id: &str) -> Result<Option<Record>> {
    let (kind, cols) = spec(kind)?;
    let q = format!("SELECT {} FROM {kind} t WHERE t.id=?1", projection(cols));
    let text: Option<String> = c.query_row(&q, [id], |r| r.get(0)).optional()?;
    text.map(|text| {
        Ok(Record {
            kind: kind.into(),
            rev: 0,
            row: serde_json::from_str(&text)?,
        })
    })
    .transpose()
}
pub fn clear_dirty(c: &Connection, kind: &str, id: &str) -> Result<()> {
    c.execute(
        "DELETE FROM sync_dirty WHERE kind=?1 AND rid=?2",
        params![kind, id],
    )?;
    Ok(())
}

pub fn collect(c: &Connection, dirty: bool) -> Result<Vec<Record>> {
    Ok(project_records(c, dirty)?.rows)
}

/// A private rev=0 deletion must not be published, but its dirty marker
/// can still need acknowledgement after a local restore then re-delete.
#[derive(Default)]
pub struct Projection {
    pub rows: Vec<Record>,
    pub private_deletions: Vec<Key>,
}

pub fn project_records(c: &Connection, dirty: bool) -> Result<Projection> {
    let mut out = Projection::default();
    for &(kind, cols) in TABLES {
        let join = if dirty {
            format!(" JOIN sync_dirty d ON d.kind='{kind}' AND d.rid=t.id")
        } else {
            String::new()
        };
        let sql = format!(
            "SELECT CASE WHEN b.rev=0 AND t.deleted=1 THEN NULL ELSE {} END,
                    COALESCE(b.rev,0), t.id FROM {kind} t {join}
             LEFT JOIN sync_base b ON b.kind='{kind}' AND b.rid=t.id
             ORDER BY t.id",
            projection(cols)
        );
        let mut stmt = c.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let Some(body) = r.get::<_, Option<String>>(0)? else {
                if dirty {
                    out.private_deletions.push((kind.to_owned(), r.get(2)?));
                }
                continue;
            };
            out.rows.push(Record {
                kind: kind.to_owned(),
                row: serde_json::from_str(&body)?,
                rev: r.get(1)?,
            });
        }
    }
    Ok(out)
}
pub fn summary(rows: &[Record]) -> Value {
    let mut types = BTreeMap::new();
    let mut paths = 0;
    let mut deleted = 0;
    for r in rows {
        *types.entry(&r.kind).or_insert(0) += 1;
        if r.row["deleted"] == 1 {
            deleted += 1;
        }
        if r.row["url"]
            .as_str()
            .is_some_and(|s| s.starts_with("file:"))
        {
            paths += 1;
        }
    }
    json!({"counts":types,"deleted":deleted,"file_links":paths,"total":rows.len()})
}
pub fn validate_batch(rows: &[Record]) -> Result<()> {
    let mut keys = BTreeSet::new();
    for r in rows {
        r.validate()?;
        ensure!(keys.insert(r.key()?), "同一批中记录重复");
    }
    Ok(())
}

/// When a reviewed historical group changes its primary, a unique live
/// source may have to be released before the new primary can be inserted.
/// Stable within each pass, independent of wire order. Never modifies a row.
pub fn source_release_first(rows: &[Record]) -> impl Iterator<Item = &Record> {
    let release = |r: &&Record| r.kind == "decisions" && r.row["source_note_id"].is_null();
    rows.iter()
        .filter(release)
        .chain(rows.iter().filter(move |r| !release(r)))
}

// Check cross-row invariants after staging all rows, before COMMIT.
pub fn validate_links(c: &Connection) -> Result<()> {
    if let Some((note, count)) = crate::db::migrate::duplicate_decision_source(c)? {
        let mut stmt = c.prepare(
            "SELECT id FROM decisions WHERE deleted=0 AND source_note_id=?1 ORDER BY id LIMIT 3",
        )?;
        let ids = stmt
            .query_map([&note], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        anyhow::bail!(
            "随手记 {note} 关联了 {count} 条决定（{}）。请核对历史来源，原记录已保留",
            ids.join("、")
        );
    }
    validate_owners(c)
}

// Pairing may stage a user-reviewed repair of duplicate conversions. All
// other checks still apply before preview and the full check runs at commit.
pub fn validate_owners(c: &Connection) -> Result<()> {
    ensure!(!c.query_row("SELECT EXISTS(SELECT 1 FROM link_folders f
       LEFT JOIN link_folders p ON f.parent_id=p.id
       LEFT JOIN link_folders g ON p.parent_id=g.id
       WHERE f.deleted=0 AND (p.deleted=1 OR g.deleted=1 OR p.project_id!=f.project_id OR g.project_id!=f.project_id OR g.parent_id IS NOT NULL))",
        [],|r|r.get::<_,bool>(0))?,"链接文件夹层级或归属不合法");
    crate::domain::relations::validate_live_parents(c)
}
