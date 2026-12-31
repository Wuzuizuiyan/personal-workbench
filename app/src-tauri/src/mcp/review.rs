//! One-shot requests to the trusted main window. No capability, ticket or
//! decision travels from an MCP caller back to the desktop. Only the window
//! can consume a request, then use its normal APIs with the reviewed values.
use super::operations;
use crate::{
    db,
    domain::{links, skills},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const TTL: u64 = 600;
const MAX: u64 = 256 * 1024;
const STAGES: &[&str] = &[
    "awaiting_user",
    "running",
    "completed",
    "declined",
    "failed",
    "expired",
];

fn folder(db: &Path) -> Result<PathBuf> {
    let dir = db.with_extension("mcp-requests");
    skills::target::check_root(&dir)?;
    Ok(dir)
}

fn key(raw: &str) -> Result<&str> {
    ensure!(
        uuid::Uuid::parse_str(raw)?.to_string() == raw,
        "请求编号无效"
    );
    Ok(raw)
}

fn age(file: &Path) -> Result<u64> {
    ensure!(
        !skills::target::is_link(file) && file.is_file(),
        "确认请求不可用"
    );
    Ok(file
        .metadata()?
        .modified()?
        .elapsed()
        .unwrap_or_default()
        .as_secs())
}

fn requests(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    let mut active = vec![];
    for e in fs::read_dir(dir)? {
        let file = e?.path();
        let Some(stage) = file.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !STAGES.contains(&stage)
            || key(file.file_stem().and_then(|s| s.to_str()).unwrap_or("")).is_err()
        {
            continue;
        }
        let Ok(since) = age(&file) else { continue };
        if since > 86400 {
            let _ = fs::remove_file(&file);
        } else if stage == "awaiting_user" {
            if since > TTL {
                finish(&file, "expired")?
            } else {
                active.push(file)
            }
        }
    }
    active.sort_by_key(|f| f.metadata().and_then(|m| m.modified()).ok());
    Ok(active)
}

fn finish(file: &Path, outcome: &str) -> Result<()> {
    // Keep only an empty receipt. Never write to a pre-existing file.
    fs::File::create_new(file.with_extension(outcome))?;
    fs::remove_file(file)?;
    Ok(())
}

pub(crate) fn submit(db: &Path, action: &str, p: &Value) -> Result<Value> {
    let dir = folder(db)?;
    fs::create_dir_all(&dir)?;
    ensure!(
        requests(&folder(db)?)?.len() < 8,
        "请先处理已有的本机确认请求"
    );
    let id = db::new_id();
    let packet = serde_json::to_vec(&json!({"action":action,"params":p}))?;
    ensure!(
        packet.len() <= MAX as usize,
        "确认内容过长，请在工作台内操作"
    );
    let draft = dir.join(format!("{id}.tmp"));
    let target = draft.with_extension("awaiting_user");
    fs::File::create_new(&draft)?.write_all(&packet)?;
    fs::rename(&draft, &target)?;
    // Reuse the normal single-instance launch. Never inherit the stdio transport.
    #[cfg(not(test))]
    {
        use std::process::{Command, Stdio};
        if let Err(e) = Command::new(std::env::current_exe()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = fs::remove_file(target);
            bail!("无法唤起工作台进行确认：{e}")
        }
    }
    Ok(json!({"request_id":id,"status":"awaiting_user","expires_in_seconds":TTL}))
}

pub(crate) fn status(db: &Path, id: &str) -> Result<Value> {
    let file = folder(db)?.join(key(id)?);
    for &stage in STAGES.iter().rev() {
        let path = file.with_extension(stage);
        if !path.try_exists()? {
            continue;
        }
        let elapsed = age(&path)?;
        let status = if elapsed > TTL && stage == "awaiting_user" {
            "expired"
        } else {
            stage
        };
        return Ok(json!({"request_id":id,"status":status}));
    }
    bail!("没有这条申请的回执，请核对实际状态")
}

// Called only after require_main_window. The browser never supplies an
// operation name or an authorization flag through this channel.
pub(crate) fn exchange(db: &Path, id: Option<&str>, outcome: Option<&str>) -> Result<Value> {
    let dir = folder(db)?;
    if let Some(id) = id {
        let base = dir.join(key(id)?);
        let file = base.with_extension("running");
        let requested = base.with_extension("awaiting_user");
        match outcome {
            Some("running") => {
                ensure!(age(&requested)? <= TTL, "确认已超时，请重新申请");
                fs::rename(requested, file)?;
            }
            Some("declined") => finish(&requested, "declined")?,
            Some(state @ ("failed" | "completed")) => {
                if file.try_exists()? {
                    finish(&file, state)?
                } else if state == "failed" {
                    finish(&requested, state)?
                } else {
                    bail!("申请尚未执行")
                }
            }
            _ => bail!("请求状态不正确"),
        }
        return Ok(Value::Null);
    }
    let Some(path) = requests(&dir)?.into_iter().next() else {
        return Ok(Value::Null);
    };
    let load = || -> Result<Value> {
        let mut raw = vec![];
        fs::File::open(&path)?.take(MAX + 1).read_to_end(&mut raw)?;
        ensure!(raw.len() <= MAX as usize, "申请内容过长");
        let req: Value = serde_json::from_slice(&raw)?;
        let action = req["action"].as_str().context("未指定操作")?;
        let p = &req["params"];
        ensure!(operations::validate(action, p, true)?, "不属于确认操作");
        let mut context = Value::Null;
        match action {
            "restore_full_backup" => context = json!(operations::backup_path(db, p)?),
            "open_link" => {
                let c = db::connect(db)?;
                let id = p["id"].as_str().context("请选择链接")?;
                let url = links::get_url(&c, id)?;
                ensure!(
                    p.get("expected_url").is_none_or(|expected| expected.as_str() == Some(url.as_str())),
                    "链接地址已变化，请重新核对"
                );
                ensure!(
                    !crate::sync::external_file(&c, id, &url)?,
                    "其他设备的本机路径仅供查看和复制"
                );
                context = json!(url);
            }
            _ => {}
        }
        Ok(
            json!({"request_id":path.file_stem().and_then(|s|s.to_str()),"action":action,"params":p,"context":context}),
        )
    };
    let v = load();
    if v.is_err() {
        finish(&path, "failed")?
    }
    v
}
