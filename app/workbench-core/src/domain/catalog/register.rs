use super::{
    super::{projects, validation},
    index::registered,
    *,
};
use crate::db::Context;
use anyhow::Result;
use rusqlite::params;

fn bounded(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}

pub(super) fn valid_key(key: &super::super::runs::ObjectKey) -> bool {
    bounded(&key.source, 128) && bounded(&key.kind, 80) && bounded(&key.id, 360)
}

fn validate(input: &Registration, owner: Option<&str>) -> Result<()> {
    let key = &input.object;
    let authorized = match owner {
        Some(id) => id == key.source,
        None => key
            .source
            .strip_prefix("external/")
            .is_some_and(|s| !s.trim().is_empty()),
    };
    if !authorized || !valid_key(key) || key.kind == "action" {
        return Err(validation(
            "请使用自己的对象来源、种类与稳定编号，不能冒充工作台或插件操作",
        ));
    }
    if !bounded(&input.title, 640)
        || !bounded(&input.summary, 4096)
        || !bounded(&input.locator, 2048)
        || !bounded(&input.version, 160)
        || !matches!(
            input.availability.as_str(),
            "unknown" | "available" | "missing" | "retired"
        )
    {
        return Err(validation("请核对名称、摘要、位置、版本与可用状态"));
    }
    let meta = &input.metadata;
    if serde_json::to_vec(meta)?.len() > 16384
        || meta.refs.len() > 64
        || meta
            .refs
            .iter()
            .any(|r| !valid_key(&r.object) || !bounded(&r.relation, 160))
        || meta.capability.as_ref().is_some_and(|c| {
            !bounded(&c.entry, 1024) || c.dependencies.iter().any(|k| !valid_key(k))
        })
    {
        return Err(validation("请缩短对象声明并核对引用、依赖和能力入口"));
    }
    Ok(())
}

pub fn register(ctx: &Context<'_>, owner: Option<&str>, input: Registration) -> Result<Item> {
    validate(&input, owner)?;
    ctx.write(|ctx|{
        if let Some(id)=&input.project_id{
            if projects::get(ctx,id)?.archived{return Err(validation("已归档项目不再登记对象"));}
        }
        let key=&input.object;
        let metadata=serde_json::to_string(&input.metadata)?;
        let prior=registered(ctx,key)?;
        if let Some(before)=&prior{
            if before.project_id!=input.project_id{return Err(validation("已有对象归属不同，请核对来源和编号"));}
            if before.title==input.title && before.summary==input.summary && before.version==input.version &&
               before.locator==input.locator&&before.availability==input.availability&&serde_json::to_string(&before.metadata)?==metadata{
                return Ok(before.clone());
            }
        }
        if prior.and_then(|v|v.revision)!=input.expected_revision{return Err(validation("对象已变化，请先读取现有版本再更新"));}
        ctx.execute("INSERT INTO workspace_items
            (source,kind,object_id,project_id,title,summary,locator,version,availability,metadata_json,revision,updated_at)
            VALUES(?,?,?,?,?,?,?,?,?,?,1,?)
            ON CONFLICT(source,kind,object_id) DO UPDATE SET title=excluded.title,
            summary=excluded.summary,locator=excluded.locator,version=excluded.version,availability=excluded.availability,
            metadata_json=excluded.metadata_json,revision=revision+1,updated_at=excluded.updated_at",
            params![key.source,key.kind,key.id,input.project_id,input.title,input.summary,input.locator,input.version,
              input.availability,metadata,ctx.now_ts()])?;
        registered(ctx,key)?.ok_or_else(||validation("登记未能回查"))
    })
}
