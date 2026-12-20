use super::super::{validation, with_read_snapshot};
use crate::db::Context;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::Write;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub collection: String,
    pub key: String,
    pub revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub collection: String,
    pub prefix: Option<String>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub collection: String,
    pub key: String,
    pub title: String,
    pub body: Value,
    pub expected_revision: i64,
    pub migrate_from: Option<i64>,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub records: Vec<Change>,
}

fn head(row: &Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "collection":row.get::<_,String>(0)?,"key":row.get::<_,String>(1)?,
        "revision":row.get::<_,i64>(2)?,"schema_version":row.get::<_,i64>(3)?,
        "title":row.get::<_,String>(4)?,"archived":row.get::<_,bool>(5)?,
        "updated_at":row.get::<_,String>(6)?
    }))
}

fn record(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut out = head(row)?;
    let body: String = row.get(7)?;
    out["body"] = serde_json::from_str(&body).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(out)
}

const ALL: &str =
    "SELECT collection,record_key,revision,schema_version,title,archived,updated_at,body_json
    FROM plugin_records WHERE plugin_id=?1";

pub fn get(c: &Connection, owner: &str, k: &Key) -> Result<Option<Value>> {
    Ok(c.query_row(
        &format!(
            "{ALL} AND collection=?2 AND record_key=?3 AND (?4 IS NULL OR revision=?4)
         ORDER BY revision DESC LIMIT 1"
        ),
        params![owner, k.collection, k.key, k.revision],
        record,
    )
    .optional()?)
}

pub fn list(c: &Connection, owner: &str, q: &Query) -> Result<Value> {
    let limit = q.limit.unwrap_or(24).clamp(1, 100);
    let mut stmt=c.prepare("SELECT collection,record_key,revision,schema_version,title,archived,updated_at
      FROM plugin_records r WHERE plugin_id=?1 AND collection=?2 AND (?3 OR archived=0)
      AND (?4 IS NULL OR instr(record_key,?4)=1)
      AND NOT EXISTS(SELECT 1 FROM plugin_records other WHERE other.plugin_id=r.plugin_id
        AND other.collection=r.collection AND other.record_key=r.record_key AND other.revision>r.revision)
      ORDER BY updated_at DESC,rowid DESC LIMIT ?5 OFFSET ?6")?;
    let mut items = stmt
        .query_map(
            params![
                owner,
                q.collection,
                q.include_archived,
                q.prefix,
                limit + 1,
                q.offset
            ],
            head,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = items.len() > limit;
    items.truncate(limit);
    Ok(json!({"items":items,"truncated":more,"next_offset":more.then(||q.offset+limit)}))
}

fn valid(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}

pub fn commit(ctx: &Context<'_>, owner: &str, version: i64, p: Commit) -> Result<Value> {
    if version < 1 || !(1..=32).contains(&p.records.len()) {
        return Err(validation("须声明存储版本，每批提交 1 至 32 项"));
    }
    ctx.write(|ctx|{
        let mut touched=std::collections::HashSet::new();
        let mut heads=vec![];
        let now=ctx.now_ts();
        for change in &p.records{
            let key=&change.key;
            let collection=&change.collection;
            let body=serde_json::to_string(&change.body)?;
            if !valid(collection,96)||!valid(key,512)||!valid(&change.title,800)||body.len()>256*1024||
              !touched.insert((collection,key)){
                return Err(validation("记录集合、键、标题或正文大小不合要求，或同次提交出现重复记录"));
            }
            let previous=ctx.query_row("SELECT revision,schema_version FROM plugin_records
                WHERE plugin_id=? AND collection=? AND record_key=? ORDER BY revision DESC LIMIT 1",
                params![owner,collection,key],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional()?;
            let (revision,old)=previous.unwrap_or((0,version));
            if revision!=change.expected_revision{return Err(validation("记录已变化，请先读回最新版本再继续"));}
            if old>version || change.migrate_from!=(old<version).then_some(old){
                return Err(validation("记录格式不符。请先核对数据版本，升级时明确 migrate_from，不得降级覆盖"));
            }
            ctx.execute("INSERT INTO plugin_records
                (plugin_id,collection,record_key,revision,schema_version,title,body_json,archived,updated_at)
                VALUES(?,?,?,?,?,?,?,?,?)",params![owner,collection,key,revision+1,version,change.title,body,change.archived,now])?;
            heads.push(json!({"collection":collection,"key":key,"revision":revision+1,"schema_version":version,"updated_at":now}));
        }
        Ok(json!({"items":heads}))
    })
}

/// User-only access survives disable/uninstall. No module has to be loaded.
pub fn inventory(c: &Connection) -> Result<Value> {
    let mut stmt = c.prepare(
        "SELECT plugin_id,collection,count(DISTINCT record_key),count(*),max(updated_at)
       FROM plugin_records GROUP BY plugin_id,collection ORDER BY plugin_id,collection",
    )?;
    let items=stmt.query_map([],|r|Ok(json!({"plugin_id":r.get::<_,String>(0)?,"collection":r.get::<_,String>(1)?,
       "records":r.get::<_,i64>(2)?,"versions":r.get::<_,i64>(3)?,"updated_at":r.get::<_,String>(4)?})))?
       .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"items":items}))
}

pub fn export(c: &Connection, owner: &str, mut out: impl Write) -> Result<usize> {
    with_read_snapshot(c, |c| {
        let mut stmt = c.prepare(&format!("{ALL} ORDER BY collection,record_key,revision"))?;
        let records = stmt.query_map([owner], record)?;
        write!(
            out,
            "{{\"format\":1,\"plugin_id\":{},\"records\":[",
            serde_json::to_string(owner)?
        )?;
        let mut count = 0;
        for row in records {
            if count > 0 {
                out.write_all(b",")?;
            }
            serde_json::to_writer(&mut out, &row?)?;
            count += 1;
        }
        out.write_all(b"]}")?;
        out.flush()?;
        Ok(count)
    })
}
