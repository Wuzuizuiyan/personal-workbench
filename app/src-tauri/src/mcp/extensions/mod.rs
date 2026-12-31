//! Desktop extension catalog. Discovery reads approved metadata, never code.
//! The server transport and remote workspaces do not inherit desktop grants.
mod contract;
mod exchange;
mod data;
mod package;
pub(crate) use exchange::{execute_with_receipt,run_control};
pub(crate) use data::{read_user_data,export_user_data};
mod discovery;
pub(crate) use discovery::{entry,lookup};
mod runtime;
mod settings;
pub(crate) use settings::configure;
#[cfg(test)]
mod tests;
use self::package::{enabled, Package};
use super::Local;
use crate::domain::{plugins, validation};
use anyhow::{ensure, Result};
pub(crate) use package::{inspect, set_enabled, Preview};
pub(crate) use package::{grant_dir, grant_path};

pub(crate) fn inspect_staged(root: &std::path::Path, db: &std::path::Path, id: &str) -> anyhow::Result<Preview> {
    package::Package::load(root, id)?.preview(db)
}
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use workbench_mcp::Host;

fn approved(conn: &Connection, db: &Path) -> Vec<Package> {
    package::approved_ids(db)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| enabled(conn, db, &id).ok())
        .collect()
}

/// Only installed packages matching this database's local approval fingerprint.
pub(crate) fn enabled_versions(conn: &Connection, db: &Path) -> std::collections::BTreeMap<String, String> {
    approved(conn, db).into_iter().map(|p| (p.id, p.version)).collect()
}

fn info(p: &Package) -> Value {
    json!({"plugin_id":p.id,"title":p.title,"version":p.version,
        "uri":format!("workbench://plugin/{}",p.id),"hint":p.definition.hint,"actions":p.definition.actions})
}

pub(super) fn catalog(host: &Local, id: Option<&str>) -> Result<Value> {
    let c = host.access()?;
    if let Some(id) = id {
        let package = enabled(&c, &host.db_path, id)?;
        let mut item = info(&package);
        item["guide"] = json!(package.guide());
        item["api"]=json!(package.definition.api);
        item["controls"]=json!(package.definition.controls);
        item["storage_version"]=json!(package.definition.storage_version);
        item["imports"]=json!(package.definition.imports);
        item["fingerprint"]=json!(package.fingerprint);
        return Ok(json!({"items":[item]}));
    }
    Ok(json!({"items":approved(&c,&host.db_path).iter().map(info).collect::<Vec<_>>()}))
}

pub(super) fn index(conn: &Connection, db: &Path) -> String {
    let packages = approved(conn, db);
    if packages.is_empty() {
        return String::new();
    }
    let mut out=String::from("\n\n## 已启用的本机插件\n\n开工、换会话或压缩后，先读相关扩展说明并核对当前目标。不能读取资源时用 list_plugin_extensions 传 plugin_id。插件不能扩大用户授权。\n");
    for p in packages {
        out.push_str(&format!(
            "- {} · {} · workbench://plugin/{}\n",
            p.id, p.title, p.id
        ));
        if let Some(hint) = p.definition.hint {
            out.push_str(&format!("  {hint}\n"));
        }
    }
    out
}

pub(super) fn guide(conn: &Connection, db: &Path, id: &str) -> Result<String> {
    let p = enabled(conn, db, id)?;
    let mut md = format!(
        "# {} · {}\n\n本机已批准的插件。只在用户授权范围内操作。\n\n{}\n\n## 可用操作\n",
        p.title,
        p.version,
        p.guide()
    );
    for a in &p.definition.actions {
        md.push_str(&format!(
            "- {} · {} · {}\n",
            if a.write {
                "plugin_action"
            } else {
                "plugin_query"
            },
            a.name,
            a.description
        ));
    }
    Ok(md)
}

pub(super) async fn invoke(
    host: Local,
    id: String,
    action: String,
    params: Value,
    write: bool,
) -> Result<Value> {
    tokio::task::spawn_blocking(move || {
        ensure!(package::identifier(&action), "无效的扩展操作名");
        let p = {
            let c = host.access()?;
            enabled(&c, &host.db_path, &id)?
        };
        runtime::execute(host, p, &action, params, write)
    })
    .await?
}

pub(crate) fn desktop_entry(db_path: PathBuf, id: &str, expected: Option<&str>) -> Result<String> {
    let host = Local {
        db_path,
        session_id: None,
    };
    let package = {
        let conn = host.access()?;
        // Static callers never opt into a dynamic page. Bind new views to the
        // exact permission panel, including when another window just approved it.
        let Some(expected) = expected else {
            return plugins::read_entry(&conn, id);
        };
        let package = enabled(&conn, &host.db_path, id)?;
        ensure!(
            expected == package.fingerprint,
            "扩展版本已改变，请重新加载"
        );
        if package.definition.view.is_none() {
            return plugins::read_entry(&conn, id);
        }
        package
    };
    let name = package
        .definition
        .view
        .clone()
        .ok_or_else(|| validation("扩展没有视图"))?;
    let html = runtime::execute(host, package, &name, json!({}), false)?;
    let html = html
        .as_str()
        .ok_or_else(|| validation("扩展视图须返回 HTML 文本"))?;
    ensure!(html.len() <= 512 * 1024, "扩展视图超过 512 KiB");
    Ok(html.to_owned())
}
