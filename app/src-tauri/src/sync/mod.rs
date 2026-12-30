//! Trusted desktop / local operator entry. No MCP tool is allowed to pair or
//! reconfigure a machine. Only a foreground confirmation can enable replication.
mod engine;
mod network;
use workbench_core::records;
#[cfg(test)]
mod tests;

use crate::{db, domain::with_immediate_tx};
use anyhow::{bail, ensure, Context, Result};
pub(crate) use engine::file_origin::{external_file, external_file_ids};
use network::Remote;
use records::*;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Attempt {
    device: String,
    error: Option<String>,
}
static LAST: Mutex<Option<Attempt>> = Mutex::new(None);
fn last_attempt(device: &str) -> Option<Attempt> {
    LAST.lock()
        .ok()
        .and_then(|v| v.as_ref().filter(|v| v.device == device).cloned())
}

fn locked(path: &Path) -> Result<fs::File> {
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .truncate(false)
        .create(true)
        .open(path.with_extension("sync.lock"))?;
    f.try_lock().context("正在同步，请稍后重试")?;
    Ok(f)
}
fn required(path: &Path) -> Result<Binding> {
    binding(&*db::connect(path)?)?.context("尚未配对")
}
fn snapshot(b: &Binding, remote: &Remote) -> Result<engine::Snapshot> {
    Ok(serde_json::from_value(remote.call(
        b,
        "snapshot",
        Value::Null,
    )?)?)
}

fn transfer(
    path: &Path,
    b: &Binding,
    remote: &Remote,
    request: &Upload,
    retry: bool,
) -> Result<bool> {
    // If a previous transport failed, it is unknown whether the commit landed.
    let saved = if retry {
        remote.call(b, "receipt", json!({"op":request.op}))?["receipt"].clone()
    } else {
        Value::Null
    };
    let result = if saved.is_null() {
        remote.call(b, "operations", serde_json::to_value(request)?)?
    } else {
        saved
    };
    let c = db::connect(path)?;
    with_immediate_tx(&c, |tx| {
        engine::check(tx, b)?;
        ensure!(
            engine::outbox(tx)?.is_some_and(|o| o.op == request.op),
            "待确认的操作已改变"
        );
        if result["error"] == "stale" {
            tx.execute("DELETE FROM sync_outbox", [])?;
            return Ok(false);
        }
        if result["error"] == "recheck" {
            tx.execute_batch(
                "DELETE FROM sync_outbox; UPDATE sync_state SET phase='preview',capture=0;",
            )?;
            return Ok(false);
        }
        ensure!(
            result["op"] == request.op && result["seq"].is_i64(),
            "未收到匹配的写入回执"
        );
        if request.initial {
            if request.rows.is_empty() && result["seq"] == 0 {
                tx.execute("DELETE FROM sync_outbox", [])?;
            }
            tx.execute("UPDATE sync_state SET phase='ready' WHERE id=1", [])?;
        }
        // Only pull can advance the contiguous cursor. In particular, a higher
        // upload acknowledgment never implies we have seen the changes before it.
        Ok(true)
    })
}

fn pull(path: &Path, b: &Binding, remote: &Remote) -> Result<()> {
    let mut cursor = b.cursor;
    let mut through = None;
    loop {
        let page = remote.call(b, "changes", json!({"after":cursor,"until":through}))?;
        let end = page["until"].as_i64().context("服务器没有返回同步上界")?;
        ensure!(
            through.unwrap_or(end) == end && end >= cursor,
            "服务端代次或进度异常"
        );
        let events: Vec<Commit> = serde_json::from_value(page["events"].clone())?;
        if events.is_empty() {
            ensure!(end == cursor, "服务端有遗漏的变更，请核对");
            break;
        }
        ensure!(events.last().is_some_and(|e| e.seq <= end), "分页上界错误");
        let c = db::connect(path)?;
        cursor = engine::accept(&c, b, &events)?;
        if cursor == end {
            break;
        }
        through = Some(end);
    }
    Ok(())
}

fn round(path: &Path) -> Result<()> {
    network::check_zone()?;
    let _maintenance = db::access::shared(path)?;
    let mut b = required(path)?;
    ensure!(
        matches!(b.phase.as_str(), "ready" | "initializing"),
        "同步已暂停或需重新预览"
    );
    let remote = Remote::load(path, &b)?;
    let existing = engine::outbox(&*db::connect(path)?)?;
    if let Some(existing) = existing {
        transfer(path, &b, &remote, &existing, true)?;
        b = required(path)?;
    }
    for _ in 0..4 {
        if b.phase == "ready" {
            pull(path, &b, &remote)?;
            ensure!(
                engine::outbox(&*db::connect(path)?)?.is_none(),
                "等待回执对应的变更记录"
            );
        }
        b = required(path)?;
        ensure!(b.phase != "preview", "初始化期间目标发生变化，请重新预览");
        let Some(request) = engine::freeze(&*db::connect(path)?, &b)? else {
            return Ok(());
        };
        transfer(path, &b, &remote, &request, false)?;
        b = required(path)?;
    }
    bail!("两端仍有改动，将自动继续同步")
}

fn send_now(path: &Path) -> Result<()> {
    let b = required(path)?;
    let result = round(path);
    let error = result.as_ref().err().map(|e| e.to_string());
    let manual = result
        .as_ref()
        .err()
        .is_some_and(|e| e.is::<network::Attention>());
    if let Ok(mut last) = LAST.lock() {
        *last = Some(Attempt {
            device: b.device.clone(),
            error: error.clone(),
        });
    }
    // A successful HTTP exchange alone is not a synchronization guarantee.
    // This predicate and the timestamp share one write boundary with the queue.
    if result.is_ok() || manual {
        let c = db::connect(path)?;
        c.execute(
            "UPDATE sync_state SET blocked=?1,
            last_success=CASE WHEN ?1 IS NULL AND phase='ready'
            AND NOT EXISTS(SELECT 1 FROM sync_dirty)
            AND NOT EXISTS(SELECT 1 FROM sync_conflicts)
            AND NOT EXISTS(SELECT 1 FROM sync_outbox)
            THEN ?2 ELSE last_success END WHERE device=?3",
            rusqlite::params![error, db::now_ts(), b.device],
        )?;
    }
    result
}

fn draft_scope(path: &Path, bound: Option<&Binding>) -> Result<String> {
    engine::fingerprint(&(
        path.canonicalize()?,
        bound.map(|b| (&b.workspace, &b.epoch)),
    ))
}

fn status(path: &Path) -> Result<Value> {
    let c = db::connect(path)?;
    let bound = binding(&c)?;
    let scope = draft_scope(path, bound.as_ref())?;
    let needs_primary = db::migrate::duplicate_decision_source(&c)?.is_some();
    let Some(b) = bound else {
        return Ok(
            json!({"phase":"local","conflicts":engine::count_conflicts(&c)?,"scope":scope,"needs_primary":needs_primary}),
        );
    };
    let info = last_attempt(&b.device);
    let (last, blocked): (Option<String>, Option<String>) = c.query_row(
        "SELECT last_success,blocked FROM sync_state WHERE device=?1",
        [&b.device],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (address, name) = network::identity(path, &b).unwrap_or_default();
    Ok(
        json!({"phase":b.phase,"scope":scope,"needs_primary":needs_primary,"workspace":b.workspace,"device":b.device,"cursor":b.cursor,
        "address":address,"name":name,"pending":engine::pending(&c)?,
        "confirming":engine::outbox(&c)?.is_some(),"conflicts":engine::count_conflicts(&c)?,
        "last":last,"error":blocked.as_ref().or_else(||info.as_ref().and_then(|v|v.error.as_ref())),
        "blocked":blocked.is_some(),
        "zone":"Asia/Shanghai"}),
    )
}

/// Compare the exact allowed projection at one common cursor. Never print raw
/// titles, URLs, content or even one per-record hash to a maintenance process.
fn verify(path: &Path) -> Result<Value> {
    let _guard = db::access::shared(path)?;
    let b = required(path)?;
    ensure!(b.phase == "ready", "请先完成配对和同步");
    let snap = snapshot(&b, &Remote::load(path, &b)?)?;
    ensure!(
        snap.space.workspace == b.workspace
            && snap.space.epoch == b.epoch
            && snap.space.cursor == b.cursor,
        "两端位置有变化，请再次同步"
    );
    let c = db::connect(path)?;
    let tx = c.unchecked_transaction()?;
    engine::check(&tx, &b)?;
    ensure!(
        engine::pending(&tx)? == 0
            && engine::outbox(&tx)?.is_none()
            && engine::count_conflicts(&tx)? == 0,
        "还有待发送或待核对的内容"
    );
    let rows = collect(&tx, false)?;
    validate_batch(&rows)?;
    validate_links(&tx)?;
    ensure!(rows == snap.rows, "两端数据或版本存在差异，请检查");
    Ok(
        json!({"verified":true,"cursor":b.cursor,"summary":summary(&rows),
        "digest":engine::fingerprint(&rows)?}),
    )
}

fn backup_before_pair(path: &Path) -> Result<()> {
    let dir = path.parent().context("无法定位备份目录")?.join("backups");
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!("workbench-pre-sync-{}.json", db::new_id()));
    let result = crate::backup::create_backup(
        path,
        &dest,
        "full",
        "sync-backup",
        Duration::from_secs(120),
        None,
    )?;
    let preview = crate::backup::preview_backup(path, &dest)?;
    ensure!(
        preview.can_restore && preview.package_sha256 == result.package_sha256,
        "配对前备份无法验证"
    );
    Ok(())
}
fn field<'a>(args: &'a Value, k: &str) -> Result<&'a str> {
    args[k].as_str().context("缺少必要的操作参数")
}

pub fn control(path: &Path, request: Value) -> Result<Value> {
    let action = field(&request, "action")?;
    if action == "status" {
        return status(path);
    }
    if action == "conflicts" {
        let c = db::connect(path)?;
        let tx = c.unchecked_transaction()?;
        return Ok(
            json!({"scope":draft_scope(path,binding(&tx)?.as_ref())?,"items":engine::review(&tx)?}),
        );
    }
    let _lock = locked(path)?;
    match action {
        "sources" | "choose_primary" => {
            let c = db::connect(path)?;
            if action == "sources" {
                let tx = c.unchecked_transaction()?;
                return engine::recovery::local_sources(&tx, &request);
            }
            return with_immediate_tx(&c, |tx| engine::recovery::local_sources(tx, &request));
        }
        "verify" => return verify(path),
        "pair" | "preview" => {
            if action == "pair" {
                let c = db::connect(path)?;
                ensure!(binding(&c)?.is_none(), "请先解除原有绑定");
                ensure!(engine::count_conflicts(&c)? == 0, "请先处理恢复的冲突记录");
                drop(c);
                network::pair(
                    path,
                    field(&request, "address")?,
                    field(&request, "ticket")?,
                    field(&request, "name")?,
                )?;
            }
            let b = required(path)?;
            ensure!(b.phase == "preview", "请核对设备状态");
            let remote = Remote::load(path, &b)?;
            let snap = snapshot(&b, &remote)?;
            let c = db::connect(path)?;
            let tx = c.unchecked_transaction()?;
            let mut v = engine::preview_request(&tx, &b, &snap, &request)?;
            v["workspace"] = json!(b.workspace);
            if request["details"] == true {
                v["scope"] = json!(draft_scope(path, Some(&b))?);
            }
            return Ok(v);
        }
        "confirm" => {
            let b = required(path)?;
            ensure!(b.phase == "preview", "请重新预览");
            let proof = field(&request, "preview")?;
            let remote = Remote::load(path, &b)?;
            let snap = snapshot(&b, &remote)?;
            ensure!(
                engine::preview_request(&*db::connect(path)?, &b, &snap, &request)?["preview"]
                    == proof,
                "内容已变化，请重新预览"
            );
            backup_before_pair(path)?;
            engine::activate_request(&*db::connect(path)?, &b, &snap, &request)?;
            send_now(path)?;
        }
        "run" => send_now(path)?,
        "pause" | "resume" => {
            let (before, after) = if action == "pause" {
                ("ready", "paused")
            } else {
                ("paused", "ready")
            };
            ensure!(
                db::connect(path)?.execute(
                    "UPDATE sync_state SET phase=?1 WHERE id=1 AND phase=?2",
                    [after, before]
                )? == 1,
                "同步当前不能切换"
            );
            if after == "ready" {
                send_now(path)?;
            }
        }
        "resolve" => {
            let active = binding(&*db::connect(path)?)?;
            if let Some(scope) = request.get("scope") {
                ensure!(
                    *scope == draft_scope(path, active.as_ref())?,
                    "工作空间已改变，请重新核对"
                );
            }
            if let Some(b) = active {
                ensure!(b.phase == "ready", "请先恢复同步，再核对最新版本");
                send_now(path)?;
            }
            engine::resolve(
                &*db::connect(path)?,
                field(&request, "token")?,
                field(&request, "choice")?,
                &request["patch"],
            )?;
        }
        "detach" => {
            let b = required(path)?;
            let offline = request["offline"] == true;
            let c = db::connect(path)?;
            // A revoked device cannot contact the service to resolve a draft.
            // Explicit offline detach keeps the draft and the current business
            // version. New enrollment remains locked until review is complete.
            ensure!(
                engine::count_conflicts(&c)? == 0 || (offline && request["keep_local"] == true),
                "请先处理冲突。若授权已失效，可离线解除绑定并保留草稿"
            );
            ensure!(
                b.phase == "preview"
                    || (engine::pending(&c)? == 0 && engine::outbox(&c)?.is_none())
                    || request["keep_local"] == true,
                "还有未发送内容。请先同步，或确认仅保留本机副本"
            );
            drop(c);
            if !offline {
                Remote::load(path, &b)?.call(&b, "unpair", Value::Null)?;
            }
            let c = db::connect(path)?;
            with_immediate_tx(&c, |tx| {
                engine::check(tx, &b)?;
                tx.execute_batch(
                    "DELETE FROM sync_state; DELETE FROM sync_base WHERE rev>0; DELETE FROM sync_outbox;
                    DELETE FROM sync_dirty;",
                )?;
                Ok(())
            })?;
            network::forget(path, &b)?;
        }
        _ => bail!("未知的同步操作"),
    }
    status(path)
}

// In GUI mode the existing desktop singleton owns this worker. The per-round
// file lock also serializes foreground actions and another maintenance process.
pub(crate) fn launch(path: PathBuf) {
    std::thread::spawn(move || {
        let mut next = Instant::now();
        let mut failures = 0u32;
        let mut active = String::new();
        loop {
            let state = (|| -> Result<_> {
                let c = db::connect(&path)?;
                let blocked: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sync_state WHERE blocked IS NOT NULL)",
                    [],
                    |r| r.get(0),
                )?;
                Ok((binding(&c)?, engine::pending(&c)?, blocked))
            })();
            if let Ok((Some(b), pending, false)) = state {
                if matches!(b.phase.as_str(), "ready" | "initializing") {
                    if active != b.device {
                        active = b.device.clone();
                        next = Instant::now();
                        failures = 0;
                    }
                    if Instant::now() >= next || (pending > 0 && failures == 0) {
                        if let Ok(_lock) = locked(&path) {
                            // Re-check binding after acquiring lock. Never auto-pair.
                            if send_now(&path).is_ok() {
                                next = Instant::now() + Duration::from_secs(30);
                                failures = 0;
                            } else {
                                failures = (failures + 1).min(6);
                                let jitter = uuid::Uuid::new_v4().as_bytes()[0] as u64;
                                next = Instant::now()
                                    + Duration::from_secs((2u64 << failures) + jitter % 3);
                            }
                        }
                    }
                } else {
                    active.clear();
                }
            } else {
                active.clear();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Private operator interface. Accept one control message on stdin, so an
/// enrollment secret never appears in process arguments, output or a log.
pub fn maintenance_cli() -> i32 {
    let result = (|| -> Result<Value> {
        let mut bytes = Vec::new();
        std::io::stdin().take(65537).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65536, "操作参数过长");
        let mut request: Value = serde_json::from_slice(&bytes).context("需要 JSON 操作")?;
        if let Some(fields) = request.as_object_mut() {
            for field in ["details", "actions", "primary", "source_token"] {
                fields.remove(field);
            }
        }
        ensure!(
            matches!(
                field(&request, "action")?,
                "status"
                    | "pair"
                    | "preview"
                    | "confirm"
                    | "pause"
                    | "resume"
                    | "run"
                    | "detach"
                    | "verify"
            ),
            "该操作仅在桌面界面可用"
        );
        let path = db::db_path();
        drop(db::open_initialized(&path)?);
        let mut response = control(&path, request)?;
        if let Some(fields) = response.as_object_mut() {
            fields.remove("scope");
        }
        Ok(response)
    })();
    let (code, response) = match result {
        Ok(v) => (0, v),
        Err(e) => (1, json!({"error":e.to_string()})),
    };
    let _ = writeln!(std::io::stdout(), "{response}");
    code
}
