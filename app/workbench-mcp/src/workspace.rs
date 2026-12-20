//! Opt-in workspace operations. A host must supply an authenticated caller,
//! access guard and mode. No remote or plugin access is granted by registration.
use anyhow::{bail, ensure, Result};
use rmcp::serde_json::{from_value, to_value, Value};
use workbench_core::{db::Context, domain::runs};

#[derive(Clone, Copy)]
pub enum Caller<'a> {
    Local,
    Plugin(&'a str),
}

pub fn is_write(name: &str) -> Option<bool> {
    match name {
        "list_runs" | "read_run" => Some(false),
        "start_run" | "append_run" | "register_object" => Some(true),
        "discover" | "describe_object" => Some(false),
        _ => None,
    }
}

pub fn lookup(
    ctx: &Context<'_>,
    env: &workbench_core::domain::catalog::Catalog,
    name: &str,
    args: Value,
) -> Result<Value> {
    use workbench_core::domain::catalog;
    match name {
        "discover" => catalog::discover(ctx, env, &from_value(args)?),
        "describe_object" => catalog::describe(ctx, env, &from_value(args)?),
        _ => bail!("不支持此查找操作"),
    }
}

pub fn call(
    ctx: &Context<'_>,
    caller: Caller<'_>,
    name: &str,
    args: Value,
    allow_write: bool,
) -> Result<Value> {
    ensure!(
        matches!(is_write(name), Some(false)) || allow_write,
        "只读入口不能写入"
    );
    let owner = match caller {
        Caller::Local => None,
        Caller::Plugin(id) => Some(format!("plugin/{id}")),
    };
    let provider = owner.as_deref().unwrap_or("client");
    Ok(match name {
        "register_object" => to_value(workbench_core::domain::catalog::register(
            ctx,
            owner.as_deref(),
            from_value(args)?,
        )?)?,
        "list_runs" => to_value(runs::list(ctx, &from_value(args)?)?)?,
        "read_run" => to_value(runs::read(ctx, &from_value(args)?, owner.as_deref())?)?,
        "start_run" => to_value(runs::start(ctx, provider, from_value(args)?)?)?,
        "append_run" => to_value(runs::append(ctx, provider, from_value(args)?)?)?,
        _ => bail!("未开放此工作空间操作"),
    })
}
