//! Only currently approved packages contribute executable actions. A static
//! page, a stale manifest or a catalog entry is never proof of permission.
use super::{approved, enabled, package};
use crate::db;
use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;
use workbench_core::domain::{
    catalog::{Catalog, Item, Metadata},
    runs::ObjectKey,
};

pub(crate) fn entry(conn: &Connection, db: &Path) -> String {
    const NOTE:&str="\n\n开工、换会话或压缩后，核对原目标和授权。用 desktop_query 的 discover 按需求找已启用的方法和资料，再用 describe_object 查详情。完整目录 workbench://plugins 或 list_plugin_extensions。插件不扩大用户授权。\n";
    let Ok(mut ids) = package::approved_ids(db) else {
        return String::new();
    };
    if ids.is_empty() {
        return String::new();
    }
    // A workflow should not fall off the three-package shortlist because a
    // library was installed first. Bound both manifest and full-package I/O.
    let root = crate::domain::plugins::plugins_root(conn);
    ids.truncate(64);
    ids.sort_by_cached_key(|id| !package::records_runs(&root, id));
    let mut out = NOTE.to_string();
    for id in ids.into_iter().take(3) {
        if let Ok(p) = enabled(conn, db, &id) {
            let uri = format!("workbench://plugin/{}", p.id);
            let line = format!("{}　{}\n", uri, p.definition.hint.unwrap_or(p.title));
            if out.len() + line.len() <= 1080 {
                out.push_str(&line);
            } else if out.len() + uri.len() < 1080 {
                out.push_str(&uri);
                out.push('\n');
            }
        }
    }
    out
}

pub(super) fn environment(c: &Connection, db: &Path, permissions: Option<&[String]>) -> Catalog {
    let mut result = Catalog {
        permissions: permissions.map(|ps| ps.to_vec()),
        ..Default::default()
    };
    result.actions.extend(
        tool_index()
            .iter()
            .filter(|item| permissions.is_none_or(|names| names.contains(&item.object.id)))
            .cloned(),
    );
    for p in approved(c, db) {
        let source = format!("plugin/{}", p.id);
        result.enabled.push(source.clone());
        for action in &p.definition.actions {
            let mut cap = action.capability.clone().unwrap_or_default();
            cap.write = action.write;
            cap.entry = format!(
                "{} {}/{}",
                if action.write {
                    "plugin_action"
                } else {
                    "plugin_query"
                },
                p.id,
                action.name
            );
            cap.permissions = p.definition.read.clone();
            if action.write {
                cap.permissions.extend(p.definition.write.clone());
            }
            result.actions.push(Item {
                object: ObjectKey {
                    source: source.clone(),
                    kind: "action".into(),
                    id: action.name.clone(),
                },
                project_id: None,
                title: format!("{} · {}", p.title, action.name),
                summary: action.description.clone(),
                locator: format!("workbench://plugin/{}", p.id),
                metadata: Metadata {
                    keywords: action.keywords.clone(),
                    capability: Some(cap),
                    refs: vec![],
                },
                version: p.version.clone(),
                revision: None,
                availability: "available".into(),
                updated_at: String::new(),
            });
        }
    }
    result
}

// Cache only compiled, public schemas. Installed code, capabilities and
// approvals are always read again and never kept in this index.
fn tool_index() -> &'static [Item] {
    use super::super::Local;
    use std::sync::OnceLock;
    use workbench_core::domain::catalog::Capability;
    static TOOLS: OnceLock<Vec<Item>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let mut tools = workbench_mcp::Business::<Local>::router().list_all();
        tools.extend(Local::desktop_router().list_all());
        tools
            .into_iter()
            .map(|t| {
                let name = t.name.to_string();
                let write = !t
                    .annotations
                    .as_ref()
                    .is_some_and(|a| a.read_only_hint == Some(true));
                let fields = |map: &serde_json::Map<String, Value>| {
                    map.get("properties")
                        .and_then(Value::as_object)
                        .map(|props| props.keys().cloned().collect())
                        .unwrap_or_default()
                };
                let cap = Capability {
                    entry: name.clone(),
                    write,
                    scope: "本机 MCP，按工具约定核对实际权限".into(),
                    inputs: fields(&t.input_schema),
                    outputs: t
                        .output_schema
                        .as_ref()
                        .map(|map| fields(map))
                        .unwrap_or_default(),
                    ..Default::default()
                };
                Item {
                    object: ObjectKey {
                        source: "mcp".into(),
                        kind: "action".into(),
                        id: name.clone(),
                    },
                    title: name.clone(),
                    project_id: None,
                    version: env!("CARGO_PKG_VERSION").into(),
                    summary: t.description.map(|s| s.into_owned()).unwrap_or_default(),
                    availability: "available".into(),
                    metadata: Metadata {
                        capability: Some(cap),
                        ..Default::default()
                    },
                    updated_at: String::new(),
                    revision: None,
                    locator: format!("tools/list#{name}"),
                }
            })
            .collect()
    })
}

pub(crate) fn lookup(
    db: &Path,
    name: &str,
    args: Value,
    permissions: Option<&[String]>,
) -> Result<Value> {
    let c = db::connect(db)?;
    let env = environment(&c, db, permissions);
    workbench_mcp::workspace::lookup(&c.context(), &env, name, args)
}
