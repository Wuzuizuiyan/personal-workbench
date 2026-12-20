//! Versioned, declarative contract. This file contains no business-specific
//! actions. A control can only invoke an existing operation of its own package.
use super::package::{identifier, Definition};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub plugin_id: String,
    pub version: String,
    pub action: String,
    pub write: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub multiline: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub action: String,
    pub label: String,
    #[serde(default)]
    pub fields: Vec<Field>,
}

fn label(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 240 && !v.chars().any(char::is_control)
}

pub(super) fn validate(id: &str, d: &Definition) -> Result<()> {
    let mut methods = d.read.iter().chain(&d.write);
    let storage = methods
        .clone()
        .any(|s| matches!(s.as_str(), "store_get" | "store_list" | "store_commit"));
    let exchange =
        methods.any(|s| matches!(s.as_str(), "get_receipt" | "run_plugin" | "call_plugin"));
    if d.api == 1 {
        ensure!(
            !storage
                && !exchange
                && d.imports.is_empty()
                && d.storage_version.is_none()
                && d.controls.is_empty()
                && d.actions.iter().all(|a| a.callers.is_empty()),
            "存储、交互组件与跨插件授权须使用 API 2"
        );
        return Ok(());
    }
    ensure!(
        (!storage || d.storage_version.is_some()) && d.storage_version.is_none_or(|v| v > 0),
        "使用隔离存储需声明正整数 storage_version"
    );
    ensure!(
        d.imports.len() <= 32 && d.controls.len() <= 16,
        "互调或交互组件过多"
    );
    let mut imports = BTreeSet::new();
    for i in &d.imports {
        let granted = if i.write {
            d.write.iter().any(|s| s == "run_plugin")
        } else {
            d.read.iter().any(|s| s == "call_plugin")
        };
        ensure!(
            granted
                && identifier(&i.plugin_id)
                && i.plugin_id != id
                && identifier(&i.action)
                && label(&i.version)
                && imports.insert((&i.plugin_id, &i.action)),
            "请核对 imports 的调用权限、版本与操作名"
        );
    }
    for a in &d.actions {
        ensure!(
            a.callers.len() <= 32 && a.callers.iter().all(|c| identifier(c) && c != id),
            "调用者列表需明确其他插件标识"
        );
    }
    let mut actions = BTreeSet::new();
    for control in &d.controls {
        ensure!(
            label(&control.label)
                && control.fields.len() <= 12
                && actions.insert(&control.action)
                && d.actions.iter().any(|a| a.name == control.action),
            "交互组件需绑定本插件已声明且不重复的操作"
        );
        let mut fields = BTreeSet::new();
        for f in &control.fields {
            ensure!(
                identifier(&f.key)
                    && !matches!(f.key.as_str(), "constructor" | "prototype")
                    && fields.insert(&f.key)
                    && label(&f.label),
                "请核对交互字段名称与说明"
            );
        }
    }
    Ok(())
}
