//! One durable commit log for the same-host MCP and HTTPS clients.
use crate::{db, records::*};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub fn digest(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn initialize(path: &Path, empty: bool) -> Result<()> {
    ensure!(!path.exists(), "数据库已存在，拒绝再次初始化");
    let c = Connection::open(path)?;
    c.execute_batch("PRAGMA journal_mode=WAL;PRAGMA foreign_keys=ON;PRAGMA synchronous=FULL;")?;
    db::migrate::run(&c)?;
    c.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE server_log(seq INTEGER PRIMARY KEY,body TEXT NOT NULL,received_at INTEGER);
        CREATE TABLE server_receipts(actor TEXT NOT NULL,op TEXT NOT NULL,digest TEXT NOT NULL,
            result TEXT NOT NULL,PRIMARY KEY(actor,op));
        CREATE TABLE server_devices(id TEXT PRIMARY KEY,name TEXT NOT NULL,digest TEXT NOT NULL UNIQUE,
            revoked INTEGER NOT NULL DEFAULT 0,created TEXT NOT NULL);
        CREATE TABLE server_codes(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL);")?;
    c.execute(
        "INSERT INTO sync_state(id,workspace,epoch,device,phase) VALUES(1,?1,?2,'server',?3)",
        params![
            db::new_id(),
            db::new_id(),
            if empty { "ready" } else { "empty" }
        ],
    )?;
    c.execute_batch("COMMIT;")?;
    Ok(())
}

pub fn state(c: &Connection) -> Result<Binding> {
    binding(c)?.context("需要管理员初始化工作空间")
}
pub fn check_ready(c: &Connection) -> Result<()> {
    ensure!(state(c)?.phase == "ready", "请先完成初始化");
    Ok(())
}

pub fn receipt(c: &Connection, actor: &str, op: &str, hash: Option<&str>) -> Result<Option<Value>> {
    let r: Option<(String, String)> = c
        .query_row(
            "SELECT digest,result FROM server_receipts WHERE actor=?1 AND op=?2",
            params![actor, op],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((d, result)) = r {
        if let Some(hash) = hash {
            if d != hash {
                return Err(crate::domain::validation("请求编号已用于其他内容"));
            }
        }
        return Ok(Some(serde_json::from_str(&result)?));
    }
    Ok(None)
}
pub(crate) fn remember(
    c: &Connection,
    actor: &str,
    op: &str,
    hash: &str,
    value: &Value,
) -> Result<()> {
    c.execute(
        "INSERT INTO server_receipts(actor,op,digest,result) VALUES(?1,?2,?3,?4)",
        params![actor, op, hash, value.to_string()],
    )?;
    Ok(())
}
pub(crate) fn append(c: &Connection, actor: &str, op: &str) -> Result<i64> {
    ensure!(!c.is_autocommit(), "写入必须处于事务中");
    let mut rows = collect(c, true)?;
    let last = state(c)?.cursor;
    if rows.is_empty() {
        return Ok(last);
    }
    let seq = last + 1;
    for r in &mut rows {
        r.rev = seq;
        r.validate()?;
        r.save_base(c)?;
    }
    let event = Commit {
        seq,
        actor: actor.into(),
        op: op.into(),
        rows,
    };
    let body = serde_json::to_string(&event)?;
    ensure!(body.len() < MAX_BYTES - 16384, "单次写入过大");
    c.execute(
        "INSERT INTO server_log(seq,body,received_at) VALUES (?1,?2,unixepoch())",
        params![seq, body],
    )?;
    c.execute("UPDATE sync_state SET cursor=?1 WHERE id=1", [seq])?;
    c.execute("DELETE FROM sync_dirty", [])?;
    Ok(seq)
}

// Caller owns BEGIN IMMEDIATE, including authentication and epoch check.
pub fn upload(c: &Connection, actor: &str, input: &Upload) -> Result<Value> {
    ensure!(!c.is_autocommit(), "缺少外层事务");
    ensure!(uuid::Uuid::parse_str(&input.op).is_ok(), "无效操作标识");
    let hash = digest(serde_json::to_vec(input)?);
    if let Some(r) = receipt(c, actor, &input.op, Some(&hash))? {
        return Ok(r);
    }
    let st = state(c)?;
    if (input.initial && (st.phase != "empty" || st.cursor != 0))
        || (!input.initial && st.phase != "ready")
    {
        return Ok(json!({"error":"recheck"}));
    }
    // Another transaction can change a parent or claim a source note between
    // pull and push. Let the client ingest that commit first.
    if input.after.is_some_and(|after| after != st.cursor) {
        return Ok(json!({"error":"stale","head":st.cursor}));
    }
    validate_batch(&input.rows)?;
    for item in &input.rows {
        let id = item.id()?;
        let old = base(c, &item.kind, id)?;
        if old.as_ref().map_or(0, |r| r.rev) != item.rev {
            return Ok(json!({"error":"stale","head":st.cursor}));
        }
        item.validate_change(old.as_ref())?;
        if let Some(old) = old {
            ensure!(
                old.row["created_at"] == item.row["created_at"],
                "创建时间不可变更"
            );
            ensure!(
                item.kind != "report_sections" || item.row == old.row,
                "报告只能追加"
            );
            if item.kind == "decisions" && old.row["status"] != "pending" {
                ensure!(
                    old.row["status"] == item.row["status"]
                        && old.row["resolution"] == item.row["resolution"],
                    "已处理的决定不可改写"
                );
            }
        }
    }
    c.execute_batch("PRAGMA defer_foreign_keys=ON;")?;
    for item in source_release_first(&input.rows) {
        item.put(c)?;
    }
    validate_links(c)?;
    let seq = append(c, actor, &input.op)?;
    if input.initial {
        c.execute("UPDATE sync_state SET phase='ready' WHERE id=1", [])?;
    }
    let result = json!({"op":input.op,"seq":seq});
    remember(c, actor, &input.op, &hash, &result)?;
    Ok(result)
}

pub fn page(c: &Connection, after: i64, until: Option<i64>) -> Result<Value> {
    check_ready(c)?;
    let head = state(c)?.cursor;
    let until = until.unwrap_or(head);
    ensure!(after >= 0 && after <= until && until <= head, "无效游标");
    let mut stmt = c.prepare(
        "SELECT seq,body FROM server_log WHERE seq>?1 AND seq<=?2 ORDER BY seq LIMIT 100",
    )?;
    let mut iter = stmt.query(params![after, until])?;
    let mut events = Vec::<Commit>::new();
    let mut size = 0;
    while let Some(r) = iter.next()? {
        let body: String = r.get(1)?;
        if size + body.len() > MAX_BYTES - 8192 {
            break;
        }
        size += body.len();
        let event: Commit = serde_json::from_str(&body)?;
        ensure!(
            event.seq == after + events.len() as i64 + 1,
            "同步日志缺页，需重新核对"
        );
        events.push(event);
    }
    ensure!(
        !events.is_empty() || after == until,
        "日志已过期，请重新核对"
    );
    Ok(json!({"events":events,"until":until}))
}
