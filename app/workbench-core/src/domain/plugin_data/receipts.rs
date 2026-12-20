//! A reservation is committed before invoking another provider. A crash may
//! leave a pending operation; it must never cause an automatic second write.
use super::super::validation;
use crate::db::Context;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub struct Request<'a> {
    pub caller: &'a str,
    pub request_id: &'a str,
    pub provider: &'a str,
    pub operation: &'a str,
    pub fingerprint: &'a str,
    pub request_hash: &'a str,
}

pub fn get(c: &Connection, caller: &str, id: &str) -> Result<Option<Value>> {
    let row=c.query_row("SELECT provider,operation,fingerprint,request_hash,state,result_json,created_at,updated_at
        FROM plugin_receipts WHERE caller=? AND request_id=?",params![caller,id],|r|{
           let payload:Option<String>=r.get(5)?;
           Ok((json!({"request_id":id,"provider":r.get::<_,String>(0)?,"operation":r.get::<_,String>(1)?,
             "fingerprint":r.get::<_,String>(2)?,"request_hash":r.get::<_,String>(3)?,
             "state":r.get::<_,String>(4)?,"created_at":r.get::<_,String>(6)?,"updated_at":r.get::<_,String>(7)?}),payload))
        }).optional()?;
    let Some((mut value, payload)) = row else {
        return Ok(None);
    };
    if let Some(s) = payload {
        value["result"] = serde_json::from_str(&s)?;
    }
    Ok(Some(value))
}

/// None reserves the single attempt. Some returns its existing complete receipt.
pub fn begin(ctx: &Context<'_>, q: &Request<'_>) -> Result<Option<Value>> {
    if q.request_id.trim().is_empty()
        || q.request_id.len() > 200
        || q.request_id.chars().any(char::is_control)
    {
        return Err(validation("请提供最多 200 字节的稳定请求编号"));
    }
    ctx.write(|ctx|{
        if let Some(prior)=get(ctx,q.caller,q.request_id)?{
            if prior["request_hash"]!=q.request_hash || prior["provider"]!=q.provider ||
               prior["operation"]!=q.operation ||prior["fingerprint"]!=q.fingerprint{
                return Err(validation("同一请求号对应不同操作、内容或版本，请核对原回执"));
            }
            if prior["state"]!="completed"{
                return Err(validation("调用结果尚未核实，请先查回执与实际成果，不能自动重放"));
            }
            return Ok(Some(prior));
        }
        let now=ctx.now_ts();
        ctx.execute("INSERT INTO plugin_receipts
           (caller,request_id,provider,operation,fingerprint,request_hash,state,created_at,updated_at)
           VALUES(?1,?2,?3,?4,?5,?6,'pending',?7,?7)",params![q.caller,q.request_id,q.provider,q.operation,q.fingerprint,q.request_hash,now])?;
        Ok(None)
    })
}

pub fn finish(ctx: &Context<'_>, q: &Request<'_>, result: Option<&Value>) -> Result<Value> {
    ctx.write(|ctx| {
        let state = if result.is_some() {
            "completed"
        } else {
            "unknown"
        };
        let body = result.map(serde_json::to_string).transpose()?;
        let count = ctx.execute(
            "UPDATE plugin_receipts SET state=?,result_json=?,updated_at=?
          WHERE caller=? AND request_id=? AND request_hash=? AND state='pending'",
            params![
                state,
                body,
                ctx.now_ts(),
                q.caller,
                q.request_id,
                q.request_hash
            ],
        )?;
        if count != 1 {
            return Err(validation("无法登记调用结果，请核对回执"));
        }
        get(ctx, q.caller, q.request_id)?.ok_or_else(|| validation("回执无法回查"))
    })
}
