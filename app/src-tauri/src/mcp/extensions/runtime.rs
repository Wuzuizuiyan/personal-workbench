//! An invocation gets a fresh in-memory runtime and a narrow, checked port.
//! No Node, OS, network, filesystem, Tauri APIs or filesystem module resolver.
//! The regular MCP methods remain the only implementation of business writes.
use super::{
    super::Local,
    package::{self, Package},
};
use anyhow::{anyhow, bail, ensure, Result};
use rquickjs::{
    function::Func,
    loader::{BuiltinLoader, BuiltinResolver},
    CatchResultExt, Context, Promise, Runtime,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use workbench_mcp::{resources, Business, Host};

const MAX_INPUT: usize = 512 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_CALLS: usize = 96;
const MAX_WRITES: usize = 8;

// Untrusted values cross as strings, never as evaluated JavaScript source.
// The Rust closure validates every method, including calls which bypass this wrapper.
const START: &str = r#"
(async ({module,assets,action,params,settings}, send) => {
  function request(method, args) {
    const reply=JSON.parse(send(method,JSON.stringify(args)));
    if (!reply.ok) throw new Error(reply.error);
    return reply.value;
  }
  const port=Object.freeze({
    settings,
    async call(method,args={}) {return request(method,args);},
    async read(uri) {return request('@read',{uri});}
  });
  const api=await import(module);
  const value=action==='@settings' ? await api.configure(port,Object.freeze(assets),params)
    : await api.invoke(port,Object.freeze(assets),action,params);
  if(value===undefined)throw new Error('扩展没有返回结果');
  return JSON.stringify(value);
})(JSON.parse(input),bridge)
"#;

struct Access {
    business: Business<Local>,
    handle: tokio::runtime::Handle,
    id: String,
    fingerprint: String,
    permissions: Vec<String>,
    writing: bool,
    calls: Cell<usize>,
    writes: Cell<usize>,
    deadline: Instant,
}

impl Access {
    fn call(&self, name: &str, raw: &str) -> Result<Value> {
        self.calls.set(self.calls.get() + 1);
        ensure!(
            self.calls.get() <= MAX_CALLS && Instant::now() < self.deadline,
            "扩展已超出本次调用限额"
        );
        ensure!(raw.len() <= MAX_INPUT, "扩展调用参数过大");
        let args: Value = serde_json::from_str(raw)?;
        ensure!(args.is_object(), "扩展调用参数须为对象");
        let resource = if name == "@read" {
            let uri = args["uri"]
                .as_str()
                .ok_or_else(|| anyhow!("资源地址无效"))?;
            let kind = uri
                .strip_prefix("workbench://")
                .and_then(|s| s.split('/').next());
            match kind {
                Some(key @ ("project-skill" | "project-skills")) => Some((key, uri)),
                _ => bail!("扩展不能读取此资源"),
            }
        } else {
            ensure!(
                !matches!(name, "project-skill" | "project-skills"),
                "请使用资源读取接口"
            );
            None
        };
        let method = resource.map_or(name, |r| r.0);
        ensure!(
            self.permissions.iter().any(|s| s == method),
            "扩展未获准使用此接口"
        );
        let write = package::method_write(method).ok_or_else(|| anyhow!("不支持此接口"))?;
        let host = &self.business.host;
        if write {
            self.writes.set(self.writes.get() + 1);
            ensure!(
                self.writing && self.writes.get() <= MAX_WRITES,
                "只读操作或超过写入上限"
            );
            if method == "update_todo" {
                ensure!(args["expected"].is_object(), "更新必须附带原待办快照");
            }
            let conn = host.access()?;
            let current = package::enabled(&conn, &host.db_path, &self.id)?;
            ensure!(
                current.fingerprint == self.fingerprint,
                "扩展已变更，已停止写入"
            );
        } else {
            ensure!(
                package::approval(&host.db_path, &self.id)?.as_deref() == Some(&self.fingerprint),
                "扩展已停用"
            );
        }
        if let Some((_, uri)) = resource {
            let conn = host.access()?;
            return Ok(Value::String(resources::render(
                &conn.context(),
                uri,
                host,
            )?));
        }
        self.handle
            .block_on(self.business.plugin_call(name, args, self.writing))
            .map_err(|e| anyhow!("{}", e.message))
    }

    fn send(&self, name: String, raw: String) -> String {
        let response = match self.call(&name, &raw) {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(e) => json!({"ok":false,"error":e.to_string()}),
        };
        let text = response.to_string();
        if text.len() > MAX_OUTPUT {
            return r#"{"ok":false,"error":"工作台结果过大，请缩小读取范围"}"#.to_owned();
        }
        text
    }
}

fn js_error(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!(
        "扩展执行失败 · {}",
        e.to_string().chars().take(600).collect::<String>()
    )
}

// Caller runs this on a blocking worker. Every business handler opens its own
// guarded connection; no database guard or transaction is held across JS code.
pub(super) fn execute(
    host: Local,
    package: Package,
    action: &str,
    params: Value,
    write: bool,
) -> Result<Value> {
    let settings = if package.definition.settings {
        super::settings::read(&host.db_path, &package.id)?
    } else {
        Value::Null
    };
    run(host, package, action, params, write, settings)
}

pub(super) fn run(
    host: Local,
    package: Package,
    action: &str,
    params: Value,
    write: bool,
    settings: Value,
) -> Result<Value> {
    ensure!(
        (action == "@settings" && package.definition.settings && !write)
            || package
                .definition
                .actions
                .iter()
                .any(|a| a.name == action && a.write == write),
        "操作未声明或查询与写入类型不符"
    );
    ensure!(
        params.is_object() && params.to_string().len() <= MAX_INPUT,
        "参数须为不超过 512 KiB 的对象"
    );
    let def = package.definition;
    let input =
        json!({"module":def.module,"assets":package.assets,"action":action,"params":params,"settings":settings})
            .to_string();
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut permissions = def.read;
    if write {
        permissions.extend(def.write);
    }
    let access = Access {
        handle: tokio::runtime::Handle::try_current()?,
        business: Business { host: host.clone() },
        id: package.id.clone(),
        fingerprint: package.fingerprint.clone(),
        permissions,
        writing: write,
        calls: Cell::new(0),
        writes: Cell::new(0),
        deadline,
    };

    let rt = Runtime::new().map_err(js_error)?;
    rt.set_memory_limit(64 * 1024 * 1024);
    rt.set_max_stack_size(512 * 1024);
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let mut loader = BuiltinLoader::default();
    let mut resolver = BuiltinResolver::default();
    for (name, src) in package.modules {
        resolver.add_module(&name);
        loader.add_module(name, src);
    }
    rt.set_loader(resolver, loader);
    let ctx = Context::full(&rt).map_err(js_error)?;
    let text = ctx.with(|c| -> Result<String> {
        let g = c.globals();
        g.set("input", input).map_err(js_error)?;
        g.set(
            "workbenchSHA256",
            Func::from(|s: String| format!("{:x}", Sha256::digest(s.as_bytes()))),
        )
        .map_err(js_error)?;
        g.set(
            "bridge",
            Func::from(move |method: String, raw: String| access.send(method, raw)),
        )
        .map_err(js_error)?;
        let p: Promise = c.eval(START).catch(&c).map_err(js_error)?;
        for _ in 0..20_000 {
            ensure!(Instant::now() < deadline, "扩展执行超时，请核对工作台记录");
            if let Some(result) = p.result::<String>() {
                return result.catch(&c).map_err(js_error);
            }
            ensure!(c.execute_pending_job(), "扩展等待无法完成的外部操作");
        }
        bail!("扩展异步操作过多")
    })?;
    ensure!(text.len() <= MAX_OUTPUT, "扩展输出过大");
    let conn = host.access()?;
    let current = package::enabled(&conn, &host.db_path, &package.id)?;
    ensure!(
        current.fingerprint == package.fingerprint,
        "扩展已变化，请重新加载"
    );
    Ok(serde_json::from_str(&text)?)
}
