//! Approved scripts see only their own records. The separate local user
//! projection is available even with the plugin directory removed.
use super::package;
use crate::{db, domain::skills::target::is_link, export::markdown};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{from_value, json, to_value, Value};
use std::{fs, path::Path};
use workbench_core::domain::plugin_data as data;

pub(super) fn call(
    c: &db::GuardedConnection,
    id: &str,
    version: Option<i64>,
    name: &str,
    args: Value,
) -> Result<Value> {
    let version = version.context("插件未声明存储版本")?;
    Ok(match name {
        "store_get" => to_value(data::get(c, id, &from_value(args)?)?)?,
        "store_list" => data::list(c, id, &from_value(args)?)?,
        "store_commit" => data::commit(&c.context(), id, version, from_value(args)?)?,
        _ => bail!("未开放该存储方法"),
    })
}

pub(crate) fn read_user_data(path: &Path, name: &str, p: &Value) -> Result<Value> {
    let c = db::connect(path)?;
    if name == "plugin_inventory" {
        return data::inventory(&c);
    }
    if name == "plugin_receipt" {
        let caller = p["caller"].as_str().unwrap_or("client");
        let request = p["request_id"].as_str().context("缺少请求编号")?;
        return Ok(to_value(data::receipts::get(&c, caller, request)?)?);
    }
    let owner = p["plugin_id"].as_str().context("缺少插件编号")?;
    ensure!(package::identifier(owner), "无效插件编号");
    let mut q = p.clone();
    q.as_object_mut()
        .context("参数必须是对象")?
        .remove("plugin_id");
    match name {
        "read_plugin_record" => Ok(to_value(data::get(&c, owner, &from_value(q)?)?)?),
        "list_plugin_records" => data::list(&c, owner, &from_value(q)?),
        _ => bail!("无效的读取入口"),
    }
}

pub(crate) fn export_user_data(path: &Path, id: &str) -> Result<Value> {
    ensure!(package::identifier(id), "无效插件编号");
    let c = db::connect(path)?;
    let dir = markdown::export_root(&c).join("json");
    ensure!(!is_link(&dir), "导出子目录不能是链接");
    fs::create_dir_all(&dir)?;
    let file = dir.join(format!("plugin-{id}-{}.json", db::new_id()));
    let mut writer = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&file)?;
    let count = data::export(&c, id, &mut writer);
    if count.is_err() {
        drop(writer);
        let _ = fs::remove_file(&file);
    } else {
        writer.sync_all()?;
    }
    Ok(json!({"plugin_id":id,"path":file,"versions":count?}))
}
