//! Local replica state. No SQLite write transaction spans a network request.
use super::records::*;
use crate::{db, domain::with_immediate_tx};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[path = "file_origin.rs"]
pub(super) mod file_origin;
#[path = "pairing.rs"]
mod pairing;
#[path = "reconcile.rs"]
mod reconcile;
#[path = "recovery.rs"]
pub(super) mod recovery;
pub use pairing::preview_request;
#[cfg(test)]
pub use pairing::{pairing_preview, preview};
use reconcile::{Pending, Plan};

pub fn fingerprint<T: Serialize>(v: &T) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(v)?)))
}
fn capture(c: &Connection, on: bool) -> Result<()> {
    ensure!(
        c.execute("UPDATE sync_state SET capture=?1 WHERE id=1", [on])? == 1,
        "绑定已经改变"
    );
    if !on {
        c.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
    }
    Ok(())
}
pub fn check(c: &Connection, b: &Binding) -> Result<Binding> {
    let live = binding(c)?.context("此设备未绑定")?;
    ensure!(
        live.device == b.device
            && live.epoch == b.epoch
            && live.workspace == b.workspace
            && live.phase == b.phase,
        "配对信息已改变，请刷新"
    );
    Ok(live)
}

#[derive(Deserialize, Serialize, Clone)]
pub struct Snapshot {
    pub space: Binding,
    pub rows: Vec<Record>,
}

fn mark(c: &Connection, kind: &str, id: &str) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO sync_dirty(kind,rid) VALUES(?1,?2)",
        params![kind, id],
    )?;
    Ok(())
}
#[cfg(test)]
pub fn activate(c: &Connection, b: &Binding, snap: &Snapshot, proof: &str) -> Result<()> {
    activate_request(c, b, snap, &json!({"preview":proof}))
}

pub fn activate_request(
    c: &Connection,
    b: &Binding,
    snap: &Snapshot,
    request: &Value,
) -> Result<()> {
    with_immediate_tx(c, |tx| {
        check(tx, b)?;
        let pairing::Review::Ready(compared) = pairing::compare(tx, b, snap, request)? else {
            bail!("请先核对历史来源");
        };
        ensure!(
            compared.result["preview"] == request["preview"],
            "两端内容发生了变化，请重新预览"
        );
        capture(tx, false)?;
        ensure!(count_conflicts(tx)? == 0, "请先处理上一次的冲突");
        tx.execute_batch(
            "DELETE FROM sync_dirty; DELETE FROM sync_base WHERE rev>0; DELETE FROM sync_outbox;",
        )?;
        for i in compared.source_changes {
            compared.local[i].put(tx)?;
        }
        for local in &compared.local {
            mark(tx, &local.kind, local.id()?)?;
        }
        if snap.space.phase == "ready" {
            apply_plan(tx, &compared.incoming, false, &compared.plan)?;
            // The server still has the unmodified secondary references. Keep
            // their real bases until our ordinary upload gets its receipt.
            for (raw, normalized) in snap.rows.iter().zip(&compared.incoming) {
                if raw != normalized {
                    raw.save_base(tx)?;
                    mark(tx, &raw.kind, raw.id()?)?;
                }
            }
        }
        validate_links(tx)?;
        for (note, id) in recovery::choices(request, "primary")? {
            let r = current(tx, "decisions", &id)?.context("主关联不存在")?;
            ensure!(
                r.row["deleted"] == 0 && r.row["source_note_id"] == note,
                "主关联有冲突，请先核对两端版本"
            );
        }
        // Linking before apply_plan would hide an unpublished task as
        // though the original decision had created it during this exchange.
        recovery::attach(tx, &compared.actions)?;
        let phase = if snap.space.phase == "ready" {
            "ready"
        } else {
            "initializing"
        };
        tx.execute(
            "UPDATE sync_state SET cursor=?1,phase=?2 WHERE id=1",
            params![snap.space.cursor, phase],
        )?;
        capture(tx, true)?;
        if phase == "initializing" {
            freeze_inside(tx, &binding(tx)?.context("缺少绑定")?)?;
        }
        Ok(())
    })
}
fn same_content(a: &Value, b: &Value) -> bool {
    let mut left = a.clone();
    left["updated_at"] = b["updated_at"].clone();
    left == *b
}
fn merge(kind: &str, base: &Value, local: &Value, remote: &Value) -> Option<Value> {
    if same_content(local, remote) || same_content(local, base) {
        return Some(remote.clone());
    }
    if same_content(remote, base) {
        return Some(local.clone());
    }
    if local["deleted"] != remote["deleted"]
        || base["deleted"] != remote["deleted"]
        || matches!(kind, "decisions" | "report_sections")
    {
        return None;
    }
    for fields in [
        &["status", "done", "done_at", "done_date"][..],
        &["start_date", "due_date"][..],
        &[
            "project_id",
            "board_id",
            "milestone_id",
            "parent_id",
            "folder_id",
        ][..],
    ] {
        let differs = |a: &Value, b: &Value| fields.iter().any(|f| a[*f] != b[*f]);
        if differs(local, base) && differs(remote, base) && differs(local, remote) {
            return None;
        }
    }
    let mut next = remote.clone();
    for (key, value) in local.as_object()? {
        if key == "updated_at" || value == &base[key] {
            continue;
        }
        if remote[key] != base[key] && value != &remote[key] {
            return None;
        }
        next[key] = value.clone();
    }
    next["updated_at"] = json!(db::now_ts());
    Some(next)
}
pub fn count_conflicts(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT count(*) FROM sync_conflicts", [], |r| r.get(0))?)
}
pub fn pending(c: &Connection) -> Result<i64> {
    Ok(c.query_row("SELECT count(*) FROM sync_dirty", [], |r| r.get(0))?)
}
fn save_draft(c: &Connection, local: &Record, reason: &str, child: Option<&str>) -> Result<()> {
    let id = local.id()?;
    let old = base(c, &local.kind, id)?;
    let mut draft = json!({"draft_id":db::new_id(),"local":local.row,"base":old.as_ref().map(|r|&r.row),"reason":reason});
    file_origin::save(c, local, &mut draft)?;
    if let Some(tid) = child {
        let todo = current(c, "todos", tid)?.context("派生任务缺失，请重新核对")?;
        draft["derived"] = todo.row.clone();
        hide(c, &todo)?;
        todo.clear_dirty(c)?;
        crate::domain::decisions::detach_spawned_task(c, id, tid)?;
    }
    let prior: Option<String> = c
        .query_row(
            "SELECT body FROM sync_conflicts WHERE kind=?1 AND rid=?2",
            params![local.kind, id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(prior) = prior {
        let mut earlier: Value = serde_json::from_str(&prior)?;
        let mut versions = earlier
            .as_object_mut()
            .and_then(|m| m.remove("earlier"))
            .and_then(|a| a.as_array().cloned())
            .unwrap_or_default();
        versions.push(earlier);
        draft["earlier"] = json!(versions);
    }
    c.execute(
        "INSERT INTO sync_conflicts(kind,rid,body) VALUES(?1,?2,?3)
        ON CONFLICT(kind,rid) DO UPDATE SET body=excluded.body",
        params![local.kind, id, draft.to_string()],
    )?;
    local.clear_dirty(c)?;
    Ok(())
}
fn hide(c: &Connection, r: &Record) -> Result<()> {
    let mut hidden = r.clone();
    hidden.row["deleted"] = json!(1);
    hidden.put(c)?;
    // Never publish the losing side of a duplicate conversion when re-pairing.
    hidden.rev = 0;
    hidden.save_base(c)
}
/// Installing a confirmed baseline during quarantine and applying a peer
/// commit are both deliveries. Compare against the old visible row before
/// replacing it, even if a later row in the batch will replace it again.
fn put_delivery(c: &Connection, previous: Option<&Record>, next: &Record, own: bool) -> Result<()> {
    if previous.map(|r| &r.row) != Some(&next.row) {
        if !own {
            file_origin::received(c, previous, next)?;
        }
        next.put(c)?;
    }
    Ok(())
}

fn quarantine(c: &Connection, r: &Record, reason: &str, child: Option<&str>) -> Result<()> {
    save_draft(c, r, reason, child)?;
    if let Some(confirmed) = base(c, &r.kind, r.id()?)? {
        put_delivery(c, Some(r), &confirmed, false)
    } else {
        hide(c, r)
    }
}

fn apply_rows(c: &Connection, rows: &[Record], own: bool, pending: &mut Pending) -> Result<()> {
    validate_batch(rows)?;
    let plan = if own {
        Plan::default()
    } else {
        pending.plan(c, rows)?
    };
    if apply_plan(c, rows, own, &plan)? {
        pending.invalidate();
    }
    Ok(())
}

/// Returns whether a cached index of pending edits needs to be rebuilt.
fn apply_plan(c: &Connection, rows: &[Record], own: bool, plan: &Plan) -> Result<bool> {
    let mut changed_pending = !plan.private.is_empty() || !plan.related.is_empty();
    for key in &plan.private {
        let row = current(c, &key.0, &key.1)?.context("删除标记缺失")?;
        ensure!(row.row["deleted"] == 1, "本机记录状态已变化");
        // Already deleted. A rev=0 marker prevents a later full re-pair from
        // resurrecting this unpublished tombstone as a new outgoing row.
        let mut hidden = row;
        hidden.rev = 0;
        hidden.save_base(c)?;
        hidden.clear_dirty(c)?;
    }
    for (key, reason) in &plan.related {
        let local = current(c, &key.0, &key.1)?.context("本机记录缺失")?;
        quarantine(c, &local, reason, plan.child(key))?;
    }
    for incoming in source_release_first(rows) {
        let kind = &incoming.kind;
        let id = incoming.id()?;
        let dirty = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_dirty WHERE kind=?1 AND rid=?2)",
            params![kind, id],
            |r| r.get::<_, bool>(0),
        )?;
        let mut visible = incoming.clone();
        let mut keep = false;
        if dirty {
            changed_pending = true;
            let local = current(c, kind, id)?.context("本机记录缺失")?;
            let child = plan.child(&local.key()?);
            if !same_content(&local.row, &incoming.row) {
                if own {
                    visible = local;
                    keep = true;
                } else {
                    let old = base(c, kind, id)?;
                    let merged = old
                        .as_ref()
                        .and_then(|old| merge(kind, &old.row, &local.row, &incoming.row));
                    if let Some(row) = merged {
                        keep = !same_content(&row, &incoming.row);
                        if keep {
                            visible.row = row;
                        }
                    } else {
                        save_draft(c, &local, "两端同时修改", child)?;
                    }
                }
            } else if child.is_some() {
                // Equal conclusions can still have two different tasks.
                save_draft(c, &local, "同一决定已在另一端处理", child)?;
            }
        }
        let previous = current(c, kind, id)?;
        put_delivery(c, previous.as_ref(), &visible, own)?;
        incoming.save_base(c)?;
        if !keep {
            incoming.clear_dirty(c)?;
        }
    }
    Ok(changed_pending)
}

pub fn outbox(c: &Connection) -> Result<Option<Upload>> {
    let frozen: Option<String> = c
        .query_row("SELECT body FROM sync_outbox WHERE id=1", [], |r| r.get(0))
        .optional()?;
    frozen
        .map(|json| serde_json::from_str(&json).map_err(Into::into))
        .transpose()
}
pub fn freeze(c: &Connection, b: &Binding) -> Result<Option<Upload>> {
    with_immediate_tx(c, |tx| freeze_inside(tx, b))
}
fn freeze_inside(tx: &Connection, b: &Binding) -> Result<Option<Upload>> {
    check(tx, b)?;
    if let Some(existing) = outbox(tx)? {
        return Ok(Some(existing));
    }
    let initial = b.phase == "initializing";
    ensure!(initial || b.phase == "ready", "同步未启用");
    if !initial && pending(tx)? == 0 {
        return Ok(None);
    }
    let changes = project_records(tx, true)?;
    for (kind, id) in changes.private_deletions {
        clear_dirty(tx, &kind, &id)?;
    }
    let mut rows = Vec::new();
    for r in changes.rows {
        let stored = stored_version(tx, &r.kind, r.id()?)?;
        // Keep evidence of a restored private row in the same transaction as
        // its outbox entry. An offline detach can discard an unacknowledged request.
        if stored.as_ref().is_some_and(|s| s.rev == 0) {
            ensure!(r.rev == 0 && r.row["deleted"] == 0, "本机隔离记录状态已改变");
            r.save_base(tx)?;
        }
        let old = stored.filter(|s| s.rev > 0);
        if old.as_ref().is_some_and(|old| old.row == r.row) {
            r.clear_dirty(tx)?;
            continue;
        }
        r.validate_change(old.as_ref())?;
        rows.push(r);
    }
    if !initial && rows.is_empty() {
        return Ok(None);
    }
    validate_batch(&rows)?;
    validate_links(tx)?;
    let frozen = Upload {
        op: db::new_id(),
        after: Some(b.cursor),
        rows,
        initial,
    };
    let json = serde_json::to_string(&frozen)?;
    ensure!(
        json.len() < MAX_BYTES - 16384,
        "待发送内容过大，请保留本地备份"
    );
    tx.execute("INSERT INTO sync_outbox(id,body) VALUES(1,?1)", [json])?;
    Ok(Some(frozen))
}

pub fn accept(c: &Connection, b: &Binding, events: &[Commit]) -> Result<i64> {
    with_immediate_tx(c, |tx| {
        let mut live = check(tx, b)?;
        capture(tx, false)?;
        let mut request = outbox(tx)?;
        let mut pending = Pending::default();
        for e in events {
            ensure!(
                e.seq == live.cursor + 1 && e.rows.iter().all(|r| r.rev == e.seq),
                "同步日志不连续，已保留原位置"
            );
            let own = e.actor == live.device && request.as_ref().is_some_and(|o| o.op == e.op);
            if own {
                let sent = request.take().unwrap();
                let original = sent
                    .rows
                    .iter()
                    .map(|r| Ok((r.key()?, &r.row)))
                    .collect::<Result<BTreeMap<_, _>>>()?;
                ensure!(
                    original.len() == e.rows.len()
                        && e.rows.iter().all(|r| r
                            .key()
                            .ok()
                            .is_some_and(|k| original.get(&k) == Some(&&r.row))),
                    "回执与发送内容不同"
                );
                tx.execute("DELETE FROM sync_outbox", [])?;
            }
            apply_rows(tx, &e.rows, own, &mut pending)?;
            live.cursor = e.seq;
        }
        // One final state check per page, including changes made by conflict
        // handling. No invalid ownership, acknowledgements or cursor can leak.
        if !events.is_empty() {
            validate_links(tx)?;
        }
        tx.execute("UPDATE sync_state SET cursor=?1 WHERE id=1", [live.cursor])?;
        capture(tx, true)?;
        Ok(live.cursor)
    })
}

pub fn review(c: &Connection) -> Result<Vec<Value>> {
    let detached = binding(c)?.is_none();
    let mut q = c.prepare("SELECT kind,rid,body FROM sync_conflicts ORDER BY kind,rid")?;
    let mut iter = q.query([])?;
    let mut result = Vec::new();
    while let Some(row) = iter.next()? {
        let kind: String = row.get(0)?;
        let id: String = row.get(1)?;
        let mut draft: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let confirmed = base(c, &kind, &id)?;
        let visible = current(c, &kind, &id)?;
        let digest = fingerprint(&(&draft, &confirmed, &visible, detached))?;
        draft["token"] = json!(digest);
        draft["kind"] = json!(kind);
        draft["id"] = json!(id);
        draft["detached"] = json!(detached);
        // After a restore or offline detach, the visible record may already
        // have been edited. Compare against it, not a stale previous server.
        draft["remote"] = if detached {
            json!(visible.as_ref().map(|r| &r.row))
        } else {
            json!(confirmed.map(|r| r.row))
        };
        draft["current"] = json!(visible.map(|r| r.row));
        result.push(draft);
    }
    Ok(result)
}

pub fn resolve(c: &Connection, token: &str, choice: &str, patch: &Value) -> Result<()> {
    with_immediate_tx(c, |tx| {
        let bound = binding(tx)?.is_some();
        ensure!(!bound || outbox(tx)?.is_none(), "先等待当前发送完成");
        let draft = review(tx)?
            .into_iter()
            .find(|d| d["token"] == token)
            .context("内容已更新，请重新核对")?;
        let kind = draft["kind"].as_str().context("缺少类型")?;
        let id = draft["id"].as_str().context("缺少标识")?;
        let has_new_edit = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_dirty WHERE kind=?1 AND rid=?2)",
            params![kind, id],
            |r| r.get::<_, bool>(0),
        )?;
        ensure!(
            !bound || !has_new_edit,
            "该记录还有本地修改，请先完成同步再核对"
        );
        match choice {
            "remote" => {}
            "local" | "merge" => {
                ensure!(
                    kind != "report_sections"
                        && !(kind == "decisions"
                            && (draft["remote"]["status"] != "pending"
                                || !draft["derived"].is_null())),
                    "此项不能覆盖已提交的结论或报告，请先复制草稿"
                );
                let mut row = draft["local"].clone();
                if choice == "merge" {
                    ensure!(draft["remote"].is_object(), "远端内容不存在");
                    row = draft["remote"].clone();
                    for (k, v) in patch.as_object().context("没有合并内容")? {
                        ensure!(
                            matches!(
                                k.as_str(),
                                "name" | "title" | "note" | "content" | "context" | "description"
                            ) && row.get(k).is_some()
                                && v.is_string(),
                            "不允许合并此字段"
                        );
                        row[k] = v.clone();
                    }
                }
                if let Some(created) = draft["remote"].get("created_at") {
                    row["created_at"] = created.clone();
                }
                row["updated_at"] = json!(db::now_ts());
                let selected = Record {
                    kind: kind.to_owned(),
                    row,
                    rev: 0,
                };
                // Keep the draft if this selection would fail the next upload.
                // Detached review compares against the current visible record.
                let prior = if bound { base(tx, kind, id)? } else { current(tx, kind, id)? };
                selected.validate_change(prior.as_ref())?;
                selected.put(tx)?;
                if choice == "local" {
                    file_origin::restore(tx, &selected, &draft)?;
                }
                if bound {
                    mark(tx, kind, id)?;
                }
                validate_links(tx)?;
            }
            _ => bail!("未知处理方式"),
        }
        tx.execute(
            "DELETE FROM sync_conflicts WHERE kind=?1 AND rid=?2",
            params![kind, id],
        )?;
        Ok(())
    })
}
