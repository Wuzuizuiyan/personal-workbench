use super::{
    super::{validation, with_read_snapshot},
    index, links, *,
};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};

fn short(v: &str, n: usize) -> String {
    if v.chars().count() <= n {
        v.into()
    } else {
        format!("{}…", v.chars().take(n - 1).collect::<String>())
    }
}

fn access(env: &Catalog, item: &Item) -> (&'static str, &'static str) {
    if !env.running(&item.object.source) {
        return ("provider_unavailable", "unavailable");
    }
    if item.object.kind == "action" && item.object.source.starts_with("plugin/") {
        ("available", "package_approved")
    } else if item.object.source == "mcp" {
        ("available", "host_tool")
    } else if item.object.source == "workbench" {
        ("available", "read")
    } else {
        (
            match item.availability.as_str() {
                "available" => "reported_available",
                "missing" => "missing",
                "retired" => "retired",
                _ => "unknown",
            },
            "unverified",
        )
    }
}

pub(super) fn status(
    c: &Connection,
    env: &Catalog,
    item: &Item,
    scope: Option<&str>,
) -> Result<(&'static str, &'static str)> {
    let state = access(env, item);
    if matches!(state.0, "available" | "reported_available") {
        if let Some(cap) = &item.metadata.capability {
            for dep in &cap.dependencies {
                let found = index::object(c, env, dep, scope)?;
                if found
                    .as_ref()
                    .is_none_or(|v| !matches!(access(env, v).0, "available" | "reported_available"))
                {
                    return Ok(("dependency_unavailable", state.1));
                }
            }
        }
    }
    Ok(state)
}

fn rank(i: &Item, query: &str, history: bool) -> Option<(i32, &'static str)> {
    if history {
        return Some((1, "历史资料正文"));
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some((0, "符合筛选范围"));
    }
    if i.object.id.to_lowercase() == q || i.title.to_lowercase() == q {
        return Some((6, "名称或编号一致"));
    }
    if i.title.to_lowercase().contains(&q) {
        return Some((5, "名称包含查询词"));
    }
    if i.metadata
        .keywords
        .iter()
        .any(|v| v.to_lowercase().contains(&q))
    {
        return Some((4, "匹配关键词"));
    }
    if i.object.source != "workbench" && i.summary.to_lowercase().contains(&q) {
        return Some((3, "用途包含查询词"));
    }
    if i.object.id.to_lowercase().contains(&q) || i.object.source.to_lowercase().contains(&q) {
        return Some((2, "来源或编号匹配"));
    }
    None
}

fn find(
    c: &Connection,
    env: &Catalog,
    f: &Search,
    history: bool,
) -> Result<Vec<(i32, &'static str, Item)>> {
    let mut hits = Vec::new();
    for item in index::candidates(c, env, f, history)? {
        if f.kind.as_ref().is_some_and(|k| k != &item.object.kind)
            || f.source.as_ref().is_some_and(|s| s != &item.object.source)
            || f.capabilities_only && item.metadata.capability.is_none()
        {
            continue;
        }
        if let Some((score, reason)) = rank(&item, &f.query, history) {
            hits.push((score, reason, item));
        }
    }
    hits.sort_by(|a, b| {
        let x = &a.2;
        let y = &b.2;
        b.0.cmp(&a.0)
            .then_with(|| {
                y.metadata
                    .capability
                    .is_some()
                    .cmp(&x.metadata.capability.is_some())
            })
            .then_with(|| y.updated_at.cmp(&x.updated_at))
            .then_with(|| x.object.source.cmp(&y.object.source))
            .then_with(|| x.object.kind.cmp(&y.object.kind))
            .then_with(|| x.object.id.cmp(&y.object.id))
    });
    Ok(hits)
}

pub fn discover(c: &Connection, env: &Catalog, f: &Search) -> Result<Value> {
    if f.query.len() > 1024 {
        return Err(validation("请缩短检索词"));
    }
    with_read_snapshot(c, |c| {
        let mut history = f.history;
        let mut hits = find(c, env, f, history)?;
        if !history && hits.is_empty() && !f.query.trim().is_empty() && !f.capabilities_only {
            history = true;
            hits = find(c, env, f, true)?;
        }
        let budget = f.byte_budget.unwrap_or(4096).clamp(2048, 32768);
        let limit = f.limit.unwrap_or(6).clamp(1, 32);
        let total = hits.len();
        let mut rows = Vec::new();
        let response = |rows: &Vec<Value>| {
            let next = f.offset.saturating_add(rows.len());
            json!({"items":rows,"history":history,"truncated":next<total,
               "next_offset":(next<total).then_some(next),"byte_budget":budget,
               "details":"describe_object","notice":"仅供发现。操作前核对版本、依赖和本次授权。"})
        };
        for (_, reason, item) in hits.into_iter().skip(f.offset).take(limit) {
            let (availability, access) = status(c, env, &item, f.project_id.as_deref())?;
            let mut entry = json!({"object":item.object,"title":short(&item.title,60),
                "summary":short(&item.summary,88),"project_id":item.project_id,
                "version":short(&item.version,48),"availability":availability,
                "access":access,"authorized_for_task":false,"reason":reason});
            if let Some(cap) = item.metadata.capability {
                entry["write"] = json!(cap.write);
                entry["requires"] = json!(cap.permissions.len());
                entry["dependencies"] = json!(cap.dependencies.len());
            }
            rows.push(entry);
            if serde_json::to_vec(&response(&rows))?.len() > budget {
                let mut last = rows.pop().unwrap();
                if rows.is_empty() {
                    last.as_object_mut().unwrap().remove("summary");
                    rows.push(last);
                    if serde_json::to_vec(&response(&rows))?.len() > budget {
                        return Err(validation("此对象编号过长，请提高 byte_budget 后续读"));
                    }
                }
                break;
            }
        }
        Ok(response(&rows))
    })
}

pub fn describe(c: &Connection, env: &Catalog, f: &Lookup) -> Result<Value> {
    with_read_snapshot(c, |c| {
        let key = &f.object;
        let scope = f.project_id.as_deref();
        let Some(mut item) = index::object(c, env, key, scope)? else {
            return Ok(
                json!({"object":key,"availability":"missing_or_out_of_scope","authorized_for_task":false}),
            );
        };
        let (availability, access) = status(c, env, &item, scope)?;
        let relations = std::mem::take(&mut item.metadata.refs);
        let mut dependencies = Vec::new();
        if let Some(cap) = &mut item.metadata.capability {
            for dep in std::mem::take(&mut cap.dependencies) {
                if !index::visible(env, &dep) {
                    dependencies.push(json!({"availability":"missing_or_out_of_scope"}));
                    continue;
                }
                let found = index::object(c, env, &dep, None)?;
                if found.as_ref().is_some_and(|v| !index::in_scope(v, scope)) {
                    dependencies.push(json!({"availability":"missing_or_out_of_scope"}));
                    continue;
                }
                let state = found
                    .as_ref()
                    .map(|v| self::access(env, v).0)
                    .unwrap_or("missing_or_out_of_scope");
                dependencies.push(json!({"object":dep,"availability":state}));
            }
        }
        item.availability = availability.into();
        let links = links::related(c, env, f, relations)?;
        Ok(
            json!({"item":item,"availability":availability,"access":access,
           "authorized_for_task":false,"dependencies":dependencies,"related":links,
           "notice":"入口和资料不授予本次操作权限。外部位置需要由获准的客户端核实。"}),
        )
    })
}
