//! Explicit two-sided delegation. The receipt transaction is short and ends
//! before any extension runs. No retries, nested calls or ambient privileges.
use super::{
    contract::Import,
    enabled,
    package::{identifier, Package},
    runtime::{self, Grant},
    Local,
};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;
use workbench_core::domain::plugin_data::receipts;
use workbench_mcp::Host;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    plugin_id: String,
    action: String,
    params: Value,
    request_id: Option<String>,
    expected: Option<String>,
}

fn resolve(host: &Local, req: &Request, write: bool) -> Result<Package> {
    ensure!(
        identifier(&req.plugin_id) && identifier(&req.action) && req.params.is_object(),
        "请核对目标、操作与参数"
    );
    let p = enabled(&*host.access()?, &host.db_path, &req.plugin_id)?;
    ensure!(
        req.expected.as_ref().is_none_or(|v| v == &p.fingerprint),
        "插件版本已改变"
    );
    ensure!(
        p.definition
            .actions
            .iter()
            .any(|a| a.name == req.action && a.write == write),
        "操作名或读写授权不符"
    );
    Ok(p)
}

fn once(host: Local, p: Package, req: Request, parent: Option<Grant>) -> Result<Value> {
    let caller = parent
        .as_ref()
        .map(|g| format!("plugin/{}", g.id))
        .unwrap_or_else(|| "client".to_owned());
    let request_id = req.request_id.as_deref().context("写入需要稳定请求编号")?;
    let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&req.params)?));
    // Keep a single request namespace across upgrades, but never return
    // a result to a different approved caller or provider version.
    let fingerprint = match parent.as_ref() {
        Some(g) => format!("{}:{}", p.fingerprint, g.fingerprint),
        None => p.fingerprint.clone(),
    };
    let q = receipts::Request {
        caller: &caller,
        request_id,
        provider: &req.plugin_id,
        operation: &req.action,
        fingerprint: &fingerprint,
        request_hash: &hash,
    };
    if let Some(record) = receipts::begin(&host.access()?.context(), &q)? {
        return Ok(record);
    }
    let result = runtime::execute_as(host.clone(), p, &req.action, req.params, true, parent);
    let receipt = receipts::finish(&host.access()?.context(), &q, result.as_ref().ok())?;
    result.with_context(|| format!("请求 {request_id} 的结果待核实，请查看回执和实际成果"))?;
    Ok(receipt)
}

pub(super) fn receipt(host: &Local, id: &str, expected: &str, request: &str) -> Result<Value> {
    let c = host.access()?;
    let Some(previous) = receipts::get(&c, &format!("plugin/{id}"), request)? else {
        return Ok(Value::Null);
    };
    let provider = previous["provider"].as_str().context("原回执缺少提供方")?;
    let allowed = enabled(&c, &host.db_path, provider)
        .is_ok_and(|p| previous["fingerprint"] == format!("{}:{}", p.fingerprint, expected));
    if allowed {
        Ok(previous)
    } else {
        Ok(json!({"request_id":request,"state":previous["state"],"restricted":true}))
    }
}

pub(super) fn forward(
    host: Local,
    caller: Grant,
    imports: &[Import],
    args: Value,
    write: bool,
) -> Result<Value> {
    let req: Request = serde_json::from_value(args)?;
    let grant = imports
        .iter()
        .find(|i| i.plugin_id == req.plugin_id && i.action == req.action && i.write == write)
        .context("调用方未声明这一操作")?;
    let c = host.access()?;
    ensure!(
        enabled(&c, &host.db_path, &caller.id)?.fingerprint == caller.fingerprint,
        "调用方已改变"
    );
    drop(c);
    let package = resolve(&host, &req, write)?;
    ensure!(
        package.version == grant.version,
        "提供方版本与批准的依赖不同"
    );
    ensure!(
        package
            .definition
            .actions
            .iter()
            .any(|a| a.name == req.action && a.callers.contains(&caller.id)),
        "提供方没有向此调用者开放该操作"
    );
    if write {
        once(host, package, req, Some(caller))
    } else {
        runtime::execute_as(host, package, &req.action, req.params, false, Some(caller))
    }
}

pub(crate) fn execute_with_receipt(db: &Path, args: Value) -> Result<Value> {
    let host = Local {
        db_path: db.to_owned(),
        session_id: None,
    };
    let req: Request = serde_json::from_value(args)?;
    let package = resolve(&host, &req, true)?;
    once(host, package, req, None)
}

pub(crate) fn run_control(db: &Path, args: Value, write: bool) -> Result<Value> {
    let host = Local {
        db_path: db.to_owned(),
        session_id: None,
    };
    let req: Request = serde_json::from_value(args)?;
    ensure!(req.expected.is_some(), "请先查看最新授权");
    let package = resolve(&host, &req, write)?;
    let control = package
        .definition
        .controls
        .iter()
        .find(|v| v.action == req.action)
        .context("未声明此交互组件")?;
    let values = req.params.as_object().context("需要输入字段")?;
    ensure!(
        values
            .keys()
            .all(|k| control.fields.iter().any(|f| f.key == *k)),
        "存在未声明的字段"
    );
    for field in &control.fields {
        if let Some(v) = values.get(&field.key) {
            ensure!(v.is_string(), "交互字段只接受文本");
        }
        ensure!(
            !field.required
                || values
                    .get(&field.key)
                    .and_then(Value::as_str)
                    .is_some_and(|v| !v.trim().is_empty()),
            "请填写{}",
            field.label
        );
    }
    if write {
        once(host, package, req, None)
    } else {
        Ok(json!({"result":runtime::execute(host,package,&req.action,req.params,false)?}))
    }
}
