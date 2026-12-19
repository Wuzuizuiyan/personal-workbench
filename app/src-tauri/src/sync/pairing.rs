//! Pairing is a read-only comparison. Command-line summaries must not contain
//! titles, file names or other business content.
use super::super::records::*;
use super::reconcile::{pairing_plan, Plan};
use super::{fingerprint, same_content, Snapshot};
use anyhow::{ensure, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub fn preview(c: &Connection, b: &Binding, snap: &Snapshot) -> Result<Value> {
    pairing_preview(c, b, snap, false)
}

pub fn pairing_preview(
    c: &Connection,
    b: &Binding,
    snap: &Snapshot,
    details: bool,
) -> Result<Value> {
    Ok(compare(c, b, snap, details)?.result)
}

/// The write transaction rechecks the proof, then applies precisely the
/// records and decisions it compared. A summary never serializes this state.
pub(super) struct Comparison {
    pub result: Value,
    pub local: Vec<Record>,
    pub plan: Plan,
}

fn local_rows(c: &Connection, remote: &[Record]) -> Result<Vec<Record>> {
    let mut local = collect(c, false)?;
    if remote.is_empty() {
        return Ok(local);
    }
    // An active rev=0 projection was frozen after an explicit restore. If
    // the receipt was lost and the user deleted again, compare the deletion
    // only when this peer actually has that key. Never export a hidden row.
    let mut stmt = c.prepare(
        "SELECT kind,rid FROM sync_base WHERE rev=0 AND json_extract(body,'$.deleted')=0",
    )?;
    let attempts = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    if !attempts.is_empty() {
        for row in remote {
            if row.row["deleted"] == 0 && attempts.contains(&row.key()?) {
                if let Some(deleted) =
                    current(c, &row.kind, row.id()?)?.filter(|r| r.row["deleted"] == 1)
                {
                    local.push(deleted);
                }
            }
        }
    }
    Ok(local)
}

pub(super) fn compare(
    c: &Connection,
    b: &Binding,
    snap: &Snapshot,
    details: bool,
) -> Result<Comparison> {
    ensure!(
        snap.space.epoch == b.epoch && snap.space.workspace == b.workspace && b.phase == "preview",
        "配对信息已变化"
    );
    ensure!(
        matches!(snap.space.phase.as_str(), "empty" | "ready"),
        "服务端暂不可用"
    );
    ensure!(
        snap.space.phase != "empty" || (snap.rows.is_empty() && snap.space.cursor == 0),
        "服务端初始化状态异常"
    );
    validate_batch(&snap.rows)?;
    let local = local_rows(c, &snap.rows)?;
    let invalid = local
        .iter()
        .filter_map(|r| r.validate().err().map(|e| format!("{} · {e}", r.kind)))
        .collect::<Vec<_>>();
    ensure!(
        invalid.is_empty(),
        "本机有 {} 条记录需要核对（{}）。本机内容未上传",
        invalid.len(),
        invalid.first().map(String::as_str).unwrap_or("")
    );
    validate_batch(&local)?;
    validate_links(c)?;
    let plan = pairing_plan(c, &local, &snap.rows)?;
    let held: BTreeSet<_> = plan.children.values().map(String::as_str).collect();
    let remote = snap
        .rows
        .iter()
        .map(|r| {
            ensure!(r.rev > 0 && r.rev <= snap.space.cursor, "快照版本错误");
            Ok((r.key()?, r))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    let local_keys = local
        .iter()
        .map(Record::key)
        .collect::<Result<BTreeSet<_>>>()?;
    let (mut same, mut conflicts, mut incoming, mut outgoing) = (0, 0, 0, 0);
    let mut list = Details::default();
    for r in &local {
        let key = r.key()?;
        let direction = if plan.private.contains(&key) {
            Direction::Private
        } else if r.kind == "todos" && held.contains(r.id()?) {
            Direction::Held
        } else if plan.related.contains_key(&key) || plan.child(&key).is_some() {
            conflicts += 1;
            Direction::Conflict
        } else if let Some(other) = remote.get(&key) {
            if same_content(&r.row, &other.row) {
                same += 1;
                continue;
            }
            conflicts += 1;
            Direction::Conflict
        } else {
            r.validate_change(None)?;
            outgoing += 1;
            if r.kind == "todos" && r.row["deleted"] == 0 && plan.uncertain_origin {
                Direction::VerifyOrigin
            } else {
                Direction::Upload
            }
        };
        if details {
            list.add(direction, r);
        }
    }
    for r in &snap.rows {
        if !local_keys.contains(&r.key()?) {
            incoming += 1;
            if details {
                list.add(Direction::Receive, r);
            }
        }
    }
    // Include provenance in the proof, even when the business rows match.
    let mut result = json!({
        "preview":fingerprint(&(&local, snap, &plan.children, plan.uncertain_origin))?,
        "local":summary(&local), "remote":summary(&snap.rows),
        "same":same, "conflicts":conflicts, "incoming":incoming, "outgoing":outgoing,
        "held":held.len(), "private":plan.private.len(), "initial":snap.space.phase=="empty"
    });
    if details {
        list.attach(&local, &snap.rows, &mut result);
    }
    Ok(Comparison {
        result,
        local,
        plan,
    })
}

enum Direction {
    Upload,
    VerifyOrigin,
    Receive,
    Conflict,
    Held,
    Private,
}

impl Direction {
    fn label(&self) -> &'static str {
        match self {
            Self::Upload => "上传",
            Self::VerifyOrigin => "上传（旧决定缺少派生记录，请核对关联）",
            Self::Receive => "接收",
            Self::Conflict => "需核对",
            Self::Held => "随决定保存到草稿",
            Self::Private => "仅在本机保留删除标记",
        }
    }
}

#[derive(Default)]
struct Details {
    items: Vec<Value>,
    names: BTreeSet<(String, String)>,
    matches: usize,
}

impl Details {
    fn add(&mut self, direction: Direction, r: &Record) {
        let title = ["name", "title", "content"]
            .iter()
            .find_map(|k| r.row[*k].as_str())
            .unwrap_or("");
        if let Some(label) = r.row["name"].as_str().or_else(|| r.row["title"].as_str()) {
            let key = (r.kind.clone(), label.to_owned());
            match direction {
                Direction::Upload | Direction::VerifyOrigin => {
                    self.names.insert(key);
                }
                Direction::Receive if self.names.contains(&key) => self.matches += 1,
                _ => {}
            }
        }
        self.items.push(json!({
            "direction":direction.label(), "kind":r.kind, "label":title.chars().take(80).collect::<String>(),
            "deleted":r.row["deleted"]==1
        }));
    }

    fn attach(self, local: &[Record], remote: &[Record], result: &mut Value) {
        let mut paths = Vec::new();
        for (side, rows) in [("本机", local), ("服务器", remote)] {
            for r in rows {
                if let Some(url) = r.row["url"].as_str().filter(|u| u.starts_with("file://")) {
                    paths.push(format!("{side} · {url}"));
                }
            }
        }
        result["details"] = Value::Array(self.items);
        result["file_paths"] = json!(paths);
        result["same_labels"] = json!(self.matches);
    }
}
