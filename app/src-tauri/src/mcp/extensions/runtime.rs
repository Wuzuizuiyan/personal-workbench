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
    rc::Rc,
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
(async ({module,assets,action,params,settings,methods,provider,storageVersion}, send) => {
  function request(method, args) {
    const reply=JSON.parse(send(method,JSON.stringify(args)));
    if (!reply.ok) throw new Error(reply.error);
    return reply.value;
  }
  const port=Object.freeze({
    settings,
    provider,
    storageVersion,
    supports(name){return methods.includes(name);},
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

#[derive(Clone)]
pub(super) struct Grant {
    pub id: String,
    pub fingerprint: String,
    pub permissions: Vec<String>,
    budget: Rc<Budget>,
}

struct Budget {
    calls: Cell<usize>,
    writes: Cell<usize>,
    deadline: Instant,
}

struct Access {
    business: Business<Local>,
    handle: tokio::runtime::Handle,
    id: String,
    fingerprint: String,
    permissions: Vec<String>,
    writing: bool,
    storage_version: Option<i64>,
    imports: Vec<super::contract::Import>,
    parent: Option<Grant>,
    budget: Rc<Budget>,
}

// The decision tool can now follow a live task. Authorizing the decision
// alone must not give a plugin task lookup or task creation privileges.
fn can_read_todos(permissions: &[String]) -> bool {
    permissions
        .iter()
        .any(|p| matches!(p.as_str(), "get_todo" | "list_todos"))
}

fn check_decision_access(permissions: &[String], name: &str, args: &Value) -> Result<()> {
    let allowed = |method: &str| permissions.iter().any(|p| p == method);
    if name == "create_decision"
        && args["source_kind"].as_str().map(str::trim) == Some("session")
        && args["source_ref"]
            .as_str()
            .is_some_and(|s| s.trim().starts_with("工作流即时 "))
    {
        ensure!(
            allowed("list_decisions") && allowed("read_run"),
            "复用即时决定需获准读取决定和执行记录"
        );
    }
    if name == "resolve_decision" {
        let followup = &args["followup"];
        let update = &args["update"];
        if update.is_null() && args["spawn_todo"].as_bool().unwrap_or(followup.is_null()) {
            ensure!(allowed("create_todo"), "派生行动需获准创建待办");
        }
        if !followup["todo_id"].is_null()
            || (update["op"] == "verify" && update["version"].is_null())
        {
            ensure!(can_read_todos(permissions), "关联或核实行动需获准读取待办");
        }
    }
    Ok(())
}

fn filter_decision_result(permissions: &[String], name: &str, result: &mut Value) {
    if can_read_todos(permissions) {
        return;
    }
    let redact = |item: &mut Value| {
        if matches!(item["followup"]["kind"].as_str(), Some("task" | "current")) {
            if let Some(object) = item.as_object_mut() {
                object.remove("followup");
            }
        }
    };
    match name {
        "list_decisions" => {
            if let Some(items) = result["items"].as_array_mut() {
                items.iter_mut().for_each(redact);
            }
        }
        "create_decision" | "resolve_decision" => redact(result),
        _ => {}
    }
}

impl Access {
    fn call(&self, name: &str, raw: &str) -> Result<Value> {
        self.budget.calls.set(self.budget.calls.get() + 1);
        ensure!(
            self.budget.calls.get() <= MAX_CALLS && Instant::now() < self.budget.deadline,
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
        if let Some(parent) = &self.parent {
            let conn = host.access()?;
            ensure!(
                package::enabled(&conn, &host.db_path, &parent.id)?.fingerprint
                    == parent.fingerprint,
                "调用方授权已变化"
            );
        }
        if write {
            self.budget.writes.set(self.budget.writes.get() + 1);
            ensure!(
                self.writing && self.budget.writes.get() <= MAX_WRITES,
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
        match name {
            "store_get" | "store_list" | "store_commit" => {
                return super::data::call(
                    &host.access()?,
                    &self.id,
                    self.storage_version,
                    name,
                    args,
                )
            }
            "call_plugin" | "run_plugin" => {
                ensure!(self.parent.is_none(), "互调只允许一跳");
                let caller = Grant {
                    id: self.id.clone(),
                    fingerprint: self.fingerprint.clone(),
                    permissions: self.permissions.clone(),
                    budget: self.budget.clone(),
                };
                return super::exchange::forward(host.clone(), caller, &self.imports, args, write);
            }
            "get_receipt" => {
                ensure!(self.parent.is_none(), "互调不得代查回执");
                let request = args["request_id"]
                    .as_str()
                    .ok_or_else(|| anyhow!("缺少请求编号"))?;
                return super::exchange::receipt(host, &self.id, &self.fingerprint, request);
            }
            _ => {}
        }
        if matches!(name, "discover" | "describe_object") {
            return super::lookup(&host.db_path, name, args, Some(&self.permissions));
        }
        if workbench_mcp::workspace::is_write(name).is_some() {
            let conn = host.access()?;
            return workbench_mcp::workspace::call(
                &conn.context(),
                workbench_mcp::workspace::Caller::Plugin(&self.id),
                name,
                args,
                self.writing,
            );
        }
        check_decision_access(&self.permissions, name, &args)?;
        let mut result = self
            .handle
            .block_on(self.business.plugin_call(name, args, self.writing))
            .map_err(|e| anyhow!("{}", e.message))?;
        filter_decision_result(&self.permissions, name, &mut result);
        Ok(result)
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
    execute_as(host, package, action, params, write, None)
}

pub(super) fn execute_as(
    host: Local,
    package: Package,
    action: &str,
    params: Value,
    write: bool,
    parent: Option<Grant>,
) -> Result<Value> {
    let settings = if package.definition.settings {
        super::settings::read(&host.db_path, &package.id)?
    } else {
        Value::Null
    };
    run(host, package, action, params, write, settings, parent)
}

pub(super) fn run(
    host: Local,
    package: Package,
    action: &str,
    params: Value,
    write: bool,
    settings: Value,
    parent: Option<Grant>,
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
    let budget = parent
        .as_ref()
        .map(|p| p.budget.clone())
        .unwrap_or_else(|| {
            Rc::new(Budget {
                calls: Cell::new(0),
                writes: Cell::new(0),
                deadline: Instant::now() + Duration::from_secs(6),
            })
        });
    let deadline = budget.deadline;
    let permitted = |s: &&String| {
        parent.as_ref().is_none_or(|p| {
            matches!(s.as_str(), "store_get" | "store_list" | "store_commit")
                || (!matches!(s.as_str(), "call_plugin" | "run_plugin" | "get_receipt")
                    && p.permissions.contains(s))
        })
    };
    let methods: Vec<String> = def
        .read
        .iter()
        .chain(def.write.iter())
        .filter(permitted)
        .cloned()
        .collect();
    let input =
        json!({"module":def.module,"assets":package.assets,"action":action,"params":params,"settings":settings,
              "provider":format!("plugin/{}",package.id),
              "methods":methods,"storageVersion":def.storage_version})
            .to_string();
    let permissions = methods
        .into_iter()
        .filter(|name| write || def.read.contains(name))
        .collect();
    let access = Access {
        handle: tokio::runtime::Handle::try_current()?,
        business: Business { host: host.clone() },
        id: package.id.clone(),
        fingerprint: package.fingerprint.clone(),
        permissions,
        writing: write,
        parent,
        budget,
        imports: def.imports,
        storage_version: def.storage_version,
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

#[cfg(test)]
mod decision_permissions {
    use super::*;

    #[test]
    fn decision_permission_alone_cannot_create_or_inspect_tasks() {
        let permissions = vec!["resolve_decision".to_string(), "list_decisions".to_string()];
        let resolve = |args| check_decision_access(&permissions, "resolve_decision", &args);
        assert!(resolve(json!({"resolution":"已决定"})).is_err());
        assert!(resolve(json!({"followup":{"kind":"task"},"spawn_todo":true})).is_err());
        assert!(resolve(json!({"followup":{"kind":"current","todo_id":"t"}})).is_err());
        assert!(resolve(json!({"update":{"op":"verify","evidence":"e"}})).is_err());
        assert!(resolve(json!({"followup":{"kind":"record"}})).is_ok());
        assert!(resolve(json!({"update":{"op":"verify","version":"v1"}})).is_ok());
        let immediate = json!({"source_kind":" session ","source_ref":" 工作流即时 r "});
        assert!(check_decision_access(&permissions, "create_decision", &immediate).is_err());
        let task = json!({"kind":"task","todo_id":"t","todo_title":"不应披露"});
        let mut result = json!({"items":[{"id":"d","followup":task},{"followup":{"kind":"rule"}}]});
        let mut full = result.clone();
        filter_decision_result(&permissions, "list_decisions", &mut result);
        assert_eq!(result["items"][0], json!({"id":"d"}));
        assert_eq!(result["items"][1]["followup"]["kind"], "rule");
        filter_decision_result(&["get_todo".into()], "list_decisions", &mut full);
        assert_eq!(full["items"][0]["followup"], task);
    }
}
