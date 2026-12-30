//! Desktop-only recovery. Choices are IDs from the exact preview, never labels.
use super::{fingerprint, same_content, Plan};
use crate::{db, domain::decisions};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use workbench_core::records::{binding, collect, Record};

pub type Choices = BTreeMap<String, String>;

pub fn choices(request: &Value, field: &str) -> Result<Choices> {
    match request.get(field) {
        None => Ok(Choices::new()),
        Some(value) => Ok(serde_json::from_value(value.clone()).context("需要按编号选择记录")?),
    }
}

fn source(row: &Record) -> Option<&str> {
    if row.kind == "decisions" && row.row["deleted"] == 0 {
        row.row["source_note_id"].as_str()
    } else {
        None
    }
}

/// A single conversion per side with different IDs is the ordinary
/// simultaneous-conversion conflict. It must still use quarantine.
pub fn sources(local: &[Record], remote: &[Record]) -> Result<Value> {
    let mut duplicates = BTreeSet::new();
    for rows in [local, remote] {
        let mut seen = BTreeSet::new();
        for note in rows.iter().filter_map(source) {
            if !seen.insert(note) {
                duplicates.insert(note);
            }
        }
    }
    let mut groups = BTreeMap::new();
    for note in duplicates {
        groups.insert(note, json!({"notes":[],"decisions":[]}));
    }
    if !groups.is_empty() {
        for (side, rows) in [("本机", local), ("服务器", remote)] {
            for r in rows {
                let (note, kind) = if let Some(note) = source(r) {
                    (note, "decisions")
                } else if r.kind == "quick_notes" {
                    (r.id()?, "notes")
                } else {
                    continue;
                };
                if let Some(group) = groups.get_mut(note) {
                    group[kind]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"side":side,"row":r.row}));
                }
            }
        }
    }
    Ok(json!(groups))
}

pub fn check_choices(groups: &Value, selected: &Choices) -> Result<()> {
    let groups = groups.as_object().context("缺少来源清单")?;
    ensure!(
        groups.len() == selected.len(),
        "请为每条重复的随手记选择主关联"
    );
    for (note, id) in selected {
        ensure!(
            groups
                .get(note)
                .and_then(|g| g["decisions"].as_array())
                .is_some_and(|rows| rows.iter().any(|r| r["row"]["id"] == *id)),
            "选择不属于该随手记，请重新核对"
        );
    }
    Ok(())
}

/// The unique live FK represents the primary. Keep any original explanation
/// verbatim, including for dropped decisions. Older rows may lack one.
fn release(row: &mut Record, selected: &Choices) -> Result<bool> {
    let Some(note) = source(row) else {
        return Ok(false);
    };
    let id = row.id()?;
    if selected.get(note).is_none_or(|primary| primary == id) {
        return Ok(false);
    }
    if row.row["source_ref"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
    {
        row.row["source_ref"] = json!(note);
    }
    row.row["source_note_id"] = Value::Null;
    Ok(true)
}

/// A previously repaired peer may already have cleared the FK on the exact
/// ID now explicitly chosen on the other side. Release before reassignment
/// even when the primary sorts first. Never repoint a different live source.
pub fn stage_sources(rows: &mut [Record], primary: &Choices) -> Result<Vec<usize>> {
    if primary.is_empty() {
        return Ok(Vec::new());
    }
    let by_decision: BTreeMap<_, _> = primary.iter().map(|(n, d)| (d.as_str(), n)).collect();
    ensure!(
        by_decision.len() == primary.len(),
        "同一决定不能作为多条随手记的主关联"
    );
    let mut changes = Vec::new();
    let mut restore = Vec::new();
    for (i, r) in rows.iter_mut().enumerate() {
        if r.kind != "decisions" || r.row["deleted"] != 0 {
            continue;
        }
        if let Some(note) = by_decision.get(r.id()?) {
            if r.row["source_note_id"].is_null() {
                r.row["source_note_id"] = json!(note);
                restore.push(i);
            } else {
                ensure!(
                    r.row["source_note_id"] == **note,
                    "这条决定在两端关联的随手记不同，请先核对"
                );
            }
        } else if release(r, primary)? {
            changes.push(i);
        }
    }
    changes.extend(restore);
    Ok(changes)
}

pub fn local_sources(c: &Connection, request: &Value) -> Result<Value> {
    let b = binding(c)?;
    ensure!(
        b.as_ref()
            .is_none_or(|b| matches!(b.phase.as_str(), "ready" | "paused")),
        "请在配对预览中选择主关联"
    );
    let mut local = collect(c, false)?;
    let groups = sources(&local, &[])?;
    let token = fingerprint(&(&b, &groups))?;
    if request["action"] == "sources" {
        return Ok(json!({"sources":groups,"source_token":token}));
    }
    ensure!(
        request["source_token"] == token && super::outbox(c)?.is_none(),
        "内容已变化或正在等待回执，请重新核对"
    );
    let selected = choices(request, "primary")?;
    check_choices(&groups, &selected)?;
    for i in stage_sources(&mut local, &selected)? {
        local[i].put(c)?;
    }
    workbench_core::records::validate_links(c)?;
    Ok(json!({"primary":selected}))
}

#[derive(Default, serde::Serialize)]
pub struct Candidates<'a> {
    decisions: BTreeMap<&'a str, (&'static str, &'a Value)>,
    todos: BTreeMap<&'a str, (&'static str, &'a Value)>,
}

impl<'a> Candidates<'a> {
    pub(super) fn build(
        c: &Connection,
        local: &'a [Record],
        remote: &'a [Record],
        plan: &Plan,
    ) -> Result<Self> {
        let mut list = Self::default();
        let mut taken = BTreeSet::new();
        let mut known = BTreeSet::new();
        let mut stmt = c.prepare("SELECT decision_id,todo_id FROM sync_derived")?;
        let mut pairs = stmt.query([])?;
        while let Some(pair) = pairs.next()? {
            known.insert(pair.get::<_, String>(0)?);
            taken.insert(pair.get::<_, String>(1)?);
        }
        // Explicit follow-ups from newer versions are not missing history.
        let mut stmt=c.prepare("SELECT decision_id,todo_id FROM decision_followups f WHERE kind IS NOT NULL AND
            revision=(SELECT MAX(revision) FROM decision_followups WHERE decision_id=f.decision_id)")?;
        let mut active = stmt.query([])?;
        while let Some(row) = active.next()? {
            known.insert(row.get::<_, String>(0)?);
            if let Some(todo) = row.get::<_, Option<String>>(1)? {
                taken.insert(todo);
            }
        }
        let peers = remote
            .iter()
            .map(|r| Ok((r.key()?, r)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut seen = BTreeSet::new();
        for (i, r) in local.iter().chain(remote).enumerate() {
            if !matches!(r.kind.as_str(), "decisions" | "todos") {
                continue;
            }
            let key = r.key()?;
            if !seen.insert(key.clone()) || r.row["deleted"] != 0 || plan.related.contains_key(&key)
            {
                continue;
            }
            let side = match peers.get(&key) {
                None => "本机",
                Some(_) if i >= local.len() => "服务器",
                Some(peer) if same_content(&r.row, &peer.row) => "两端",
                _ => continue, // Resolve conflicting versions first.
            };
            let id = r.id()?;
            if r.kind == "decisions" && r.row["status"] == "decided" && !known.contains(id) {
                list.decisions.insert(id, (side, &r.row));
            } else if r.kind == "todos" && !taken.contains(id) {
                list.todos.insert(id, (side, &r.row));
            }
        }
        if list.decisions.is_empty() {
            list.todos.clear();
        }
        Ok(list)
    }

    pub fn validate(&self, actions: &Choices) -> Result<()> {
        let mut linked = BTreeSet::new();
        for (d, t) in actions {
            let (_, decision) = self.decisions.get(d.as_str()).context("请重新核对决定")?;
            let (_, todo) = self.todos.get(t.as_str()).context("请重新核对任务")?;
            ensure!(
                decision["project_id"] == todo["project_id"] && linked.insert(t),
                "任务必须同项目且只能认领一次"
            );
        }
        Ok(())
    }
}

pub fn attach(c: &Connection, actions: &Choices) -> Result<()> {
    for (d, t) in actions {
        decisions::link_legacy_action(c, d, t, &db::now_ts())?;
        ensure!(
            decisions::spawned_task(c, d)?.as_ref() == Some(t)
                && decisions::get(c, d)?
                    .followup
                    .and_then(|f| f.todo_id)
                    .as_ref()
                    == Some(t),
            "行动关联核对失败"
        );
    }
    Ok(())
}
