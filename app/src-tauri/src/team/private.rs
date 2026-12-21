//! A separate OS-user store. No personal SQLite connection, credential,
//! plugin store or export helper is involved.
use super::{err, invalid, Error, Result, Session};
use chrono::{NaiveDate, Utc};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

const APP_ID: i64 = 0x57425054;
const SCHEMA: &str = "
CREATE TABLE local_view(id INTEGER PRIMARY KEY CHECK(id=1),epoch TEXT NOT NULL,as_of TEXT NOT NULL);
CREATE TABLE personal_items(
 project_id TEXT NOT NULL,task_id TEXT NOT NULL,project_title TEXT NOT NULL,old_title TEXT NOT NULL,
 task_json TEXT,waits_json TEXT NOT NULL DEFAULT '[]',
 note TEXT NOT NULL DEFAULT '',steps_json TEXT NOT NULL DEFAULT '[]',local_date TEXT,
 version INTEGER NOT NULL DEFAULT 0 CHECK(version>=0),PRIMARY KEY(project_id,task_id)
);
CREATE TABLE personal_changes(
 request_id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL,task_id TEXT NOT NULL,
 team_version INTEGER NOT NULL CHECK(team_version>0),status TEXT NOT NULL CHECK(status IN('todo','done')),
 epoch TEXT NOT NULL,state TEXT NOT NULL CHECK(state IN('pending','sent','conflict','confirmed','discarded'))
);
CREATE UNIQUE INDEX one_outstanding ON personal_changes(project_id,task_id)
 WHERE state IN('pending','sent','conflict');";
pub(super) fn error() -> Error {
    err("private", "无法读写本机团队私人记录，请核对本机存储")
}
pub(super) fn input() -> Error {
    err("input", "请核对私人安排、任务状态及操作编号")
}
pub(super) fn conflict() -> Error {
    err("conflict", "任务归属、状态或本机记录已变化，请刷新并核对")
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn root(db: &Path) -> Option<PathBuf> {
    super::private_root().map(|base| workspace(&base, db))
}
pub(super) fn workspace(root: &Path, db: &Path) -> PathBuf {
    root.join(digest(db.as_os_str().as_encoded_bytes()))
}
pub(super) fn epoch(s: &Session) -> String {
    digest(s.epoch.as_bytes())
}
fn open(root: &Path, s: &Session) -> Result<Connection> {
    let key = serde_json::to_vec(&(&s.server, &s.team_id, &s.member_id)).map_err(|_| error())?;
    let redirected = || err("private", "本机团队私人记录路径含链接或重定向，已停止访问");
    if !root.is_absolute() || crate::pi::acl::has_reparse_component(root).map_err(|_| error())? {
        return Err(redirected());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(root).map_err(|_| error())?;
    let name = format!("{}.sqlite3", digest(&key));
    let file = root.join(&name);
    if crate::pi::acl::has_reparse_component(&file).map_err(|_| error())? {
        return Err(redirected());
    }
    // SQLite itself opens these neighbours. Refuse existing sidecars which
    // would redirect a private transaction out of this workspace.
    for suffix in ["-journal", "-wal", "-shm"] {
        let sidecar = root.join(format!("{name}{suffix}"));
        match std::fs::symlink_metadata(&sidecar) {
            Ok(meta)
                if meta.is_file()
                    && !crate::pi::acl::has_reparse_component(&sidecar).map_err(|_| error())? => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(redirected()),
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let c = Connection::open_with_flags(file, flags)?;
    c.busy_timeout(Duration::from_secs(3))?;
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")?;
    Ok(c)
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        error()
    }
}
pub(super) fn transaction<T>(
    root: &Path,
    s: &Session,
    f: impl FnOnce(&Transaction<'_>, &Session) -> Result<T>,
) -> Result<T> {
    let mut c = open(root, s)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let app: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let v: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app == 0
        && v == 0
        && tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })? == 0
    {
        tx.execute_batch(SCHEMA)?;
        tx.pragma_update(None, "application_id", APP_ID)?;
        tx.pragma_update(None, "user_version", 1)?;
    } else if app != APP_ID || v != 1 {
        return Err(error());
    }
    let result = f(&tx, s)?;
    tx.commit()?;
    Ok(result)
}
fn verified(tx: &Connection, s: &Session) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT as_of FROM local_view WHERE id=1 AND epoch=?1",
            [epoch(s)],
            |r| r.get(0),
        )
        .optional()?)
}
pub(super) fn require_view(tx: &Connection, s: &Session) -> Result<()> {
    if verified(tx, s)?.is_none() {
        return Err(err("account", "请先联网核对本次会话的团队和任务"));
    }
    Ok(())
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    title: String,
    done: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Private {
    note: String,
    steps: Vec<Step>,
    date: Option<String>,
}
pub(super) fn save(
    tx: &Transaction<'_>,
    s: &Session,
    project: &str,
    task: &str,
    version: i64,
    data: Value,
) -> Result<Value> {
    require_view(tx, s)?;
    let p: Private = serde_json::from_value(data).map_err(|_| input())?;
    if p.note.chars().nth(20000).is_some()
        || p.note.contains('\0')
        || p.steps.len() > 256
        || p.steps.iter().any(|v| {
            v.title.trim().is_empty()
                || v.title.chars().nth(400).is_some()
                || v.title.contains('\0')
        })
        || p.date.as_ref().is_some_and(|d| {
            d.len() != 10
                || NaiveDate::parse_from_str(d, "%Y-%m-%d")
                    .map_or(true, |date| date.to_string() != *d)
        })
    {
        return Err(input());
    }
    let count = tx.execute(
        "UPDATE personal_items SET note=?4,steps_json=?5,local_date=?6,version=version+1
    WHERE project_id=?1 AND task_id=?2 AND version=?3",
        params![
            project,
            task,
            version,
            p.note,
            serde_json::to_string(&p.steps).map_err(|_| input())?,
            p.date
        ],
    )?;
    if count != 1 {
        return Err(conflict());
    }
    prune(tx)?;
    view(tx, s)
}
fn prune(tx: &Connection) -> Result<()> {
    tx.execute("DELETE FROM personal_items AS i WHERE task_json IS NULL AND note='' AND steps_json='[]' AND local_date IS NULL
   AND NOT EXISTS(SELECT 1 FROM personal_changes q WHERE q.project_id=i.project_id AND q.task_id=i.task_id
     AND q.state IN('pending','sent','conflict'))",[])?;
    Ok(())
}
fn parse(raw: &str) -> Result<Value> {
    serde_json::from_str(raw).map_err(|_| error())
}
pub(super) fn view(tx: &Transaction<'_>, s: &Session) -> Result<Value> {
    let Some(stamp) = verified(tx, s)? else {
        return Ok(json!({"as_of":null,"rows":[]}));
    };
    let mut stmt=tx.prepare("SELECT i.project_id,i.task_id,i.project_title,i.old_title,i.task_json,i.waits_json,
   i.note,i.steps_json,i.local_date,i.version,q.request_id,q.status,q.epoch,q.state
   FROM personal_items i LEFT JOIN personal_changes q ON i.project_id=q.project_id AND i.task_id=q.task_id
   AND q.state IN('pending','sent','conflict') ORDER BY i.project_id,i.task_id")?;
    let mut rows = stmt.query([])?;
    let mut result = Vec::new();
    let current = epoch(s);
    while let Some(r) = rows.next()? {
        let task = r
            .get::<_, Option<String>>(4)?
            .map(|v| parse(&v))
            .transpose()?;
        let pending = if let Some(id) = r.get::<_, Option<String>>(10)? {
            let state = if r.get::<_, String>(12)? == current {
                r.get::<_, String>(13)?
            } else {
                "other_session".into()
            };
            json!({"request_id":id,"status":r.get::<_,String>(11)?,"state":state})
        } else {
            Value::Null
        };
        result.push(json!({"project_id":r.get::<_,String>(0)?,"task_id":r.get::<_,String>(1)?,
     "project_title":r.get::<_,String>(2)?,"old_title":r.get::<_,String>(3)?,
     "assigned":task.is_some(),"task":task,"waits":parse(&r.get::<_,String>(5)?)?,
     "private":{"note":r.get::<_,String>(6)?,"steps":parse(&r.get::<_,String>(7)?)?,"date":r.get::<_,Option<String>>(8)?},
     "version":r.get::<_,i64>(9)?,"pending":pending}));
    }
    Ok(json!({"as_of":stamp,"rows":result}))
}
fn string<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str().filter(|t| !t.is_empty()).ok_or_else(invalid)
}
// Loaded from the verified source only. Strip unknown future fields even
// when the team server expands its public response.
fn task_projection(task: &Value) -> Value {
    let mut out = json!({});
    for key in [
        "id",
        "project_id",
        "title",
        "purpose",
        "acceptance",
        "assignee_id",
        "assignment",
        "status",
        "depends_on",
        "blocked_reason",
        "help_needed",
        "progress",
        "result",
        "due_date",
        "planned_start",
        "planned_end",
        "milestone_id",
        "version",
        "updated_at",
        "done_at",
        "completed_by",
    ] {
        if let Some(v) = task.get(key) {
            out[key] = v.clone()
        }
    }
    out
}
pub(super) fn refresh(
    tx: &Transaction<'_>,
    s: &Session,
    data: &Value,
    confirmed: &HashSet<String>,
) -> Result<()> {
    if data["team_id"] != s.team_id || data["me"]["id"] != s.member_id {
        return Err(invalid());
    }
    let mut projects = HashMap::new();
    for p in data["projects"].as_array().ok_or_else(invalid)? {
        if projects
            .insert(string(p, "id")?, string(p, "title")?)
            .is_some()
        {
            return Err(invalid());
        }
    }
    let mut tasks = HashMap::new();
    for t in data["tasks"].as_array().ok_or_else(invalid)? {
        if tasks.insert(string(t, "id")?, t).is_some()
            || !matches!(t["status"].as_str(), Some("todo" | "doing" | "done"))
            || t["version"].as_i64().is_none_or(|n| n <= 0)
        {
            return Err(invalid());
        }
    }
    // Only forget tasks no longer assigned to the current member. Do not
    // write unchanged task bodies, including their potentially large notes.
    let previous = tx
        .prepare("SELECT project_id,task_id FROM personal_items WHERE task_json IS NOT NULL")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (p, key) in previous {
        if tasks
            .get(key.as_str())
            .is_none_or(|t| t["assignee_id"] != s.member_id || t["project_id"] != p)
        {
            tx.execute(
                "UPDATE personal_items SET task_json=NULL,waits_json='[]'
                 WHERE project_id=?1 AND task_id=?2",
                params![p, key],
            )?;
        }
    }
    let mut upsert = tx.prepare(
        "INSERT INTO personal_items(project_id,task_id,project_title,old_title,task_json,waits_json)
         VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(project_id,task_id) DO UPDATE SET
          project_title=excluded.project_title,old_title=excluded.old_title,
          task_json=excluded.task_json,waits_json=excluded.waits_json
         WHERE personal_items.project_title IS NOT excluded.project_title
            OR personal_items.old_title IS NOT excluded.old_title
            OR personal_items.task_json IS NOT excluded.task_json
            OR personal_items.waits_json IS NOT excluded.waits_json"
    )?;
    for (key, t) in &tasks {
        if t["assignee_id"] != s.member_id {
            continue;
        }
        let p = string(t, "project_id")?;
        let project = projects.get(p).ok_or_else(invalid)?;
        let title = string(t, "title")?;
        let mut waits = Vec::new();
        for prior in t["depends_on"].as_array().ok_or_else(invalid)? {
            let row = tasks
                .get(prior.as_str().ok_or_else(invalid)?)
                .filter(|r| r["project_id"] == p)
                .ok_or_else(invalid)?;
            if row["status"] != "done" {
                waits.push(string(row, "title")?)
            }
        }
        upsert.execute(params![
            p,
            key,
            project,
            title,
            task_projection(t).to_string(),
            json!(waits).to_string()
        ])?;
    }
    let current = epoch(s);
    for q in outstanding(tx, s)? {
        let same = tasks
            .get(q.task.as_str())
            .filter(|t| t["project_id"] == q.project);
        let state = if confirmed.contains(&q.id) || q.state == "sent" {
            if same.is_some_and(|t| t["version"].as_i64().is_some_and(|n| n <= q.version)) {
                return Err(invalid());
            }
            "confirmed"
        } else if same.is_none_or(|t| t["assignee_id"] != s.member_id || t["version"] != q.version)
        {
            "conflict"
        } else {
            continue;
        };
        if q.state != state {
            set_state(tx, &q, state)?;
        }
    }
    prune(tx)?;
    tx.execute("INSERT INTO local_view VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET epoch=excluded.epoch,as_of=excluded.as_of",
 params![current,Utc::now().to_rfc3339()])?;
    Ok(())
}
#[derive(Clone)]
pub(super) struct Change {
    pub id: String,
    pub project: String,
    pub task: String,
    pub version: i64,
    pub status: String,
    pub epoch: String,
    pub state: String,
}
impl Change {
    pub fn body(&self) -> Value {
        json!({"op":"task_update","request_id":self.id,"task_id":self.task,"expected_version":self.version,"status":self.status})
    }
    pub fn check_receipt(&self, value: &Value) -> Result<()> {
        if value["task_id"] != self.task
            || value["project_id"] != self.project
            || Some(value["version"].as_i64().ok_or_else(invalid)?) != self.version.checked_add(1)
        {
            return Err(invalid());
        }
        Ok(())
    }
}
fn change(r: &rusqlite::Row<'_>) -> rusqlite::Result<Change> {
    Ok(Change {
        id: r.get(0)?,
        project: r.get(1)?,
        task: r.get(2)?,
        version: r.get(3)?,
        status: r.get(4)?,
        epoch: r.get(5)?,
        state: r.get(6)?,
    })
}
pub(super) fn outstanding(tx: &Transaction<'_>, s: &Session) -> Result<Vec<Change>> {
    let mut stmt = tx.prepare(
        "SELECT request_id,project_id,task_id,team_version,status,epoch,state FROM personal_changes
    WHERE epoch=?1 AND state IN('pending','sent','conflict')",
    )?;
    let rows = stmt
        .query_map([epoch(s)], change)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}
pub(super) fn lookup(
    tx: &Transaction<'_>,
    s: &Session,
    p: &str,
    t: &str,
    id: &str,
) -> Result<Change> {
    require_view(tx, s)?;
    tx.query_row(
        "SELECT request_id,project_id,task_id,team_version,status,epoch,state FROM personal_changes
    WHERE request_id=?1 AND project_id=?2 AND task_id=?3",
        params![id, p, t],
        change,
    )
    .optional()?
    .ok_or_else(conflict)
}
pub(super) fn enqueue(tx: &Transaction<'_>, s: &Session, q: &Change) -> Result<bool> {
    require_view(tx, s)?;
    if !matches!(q.status.as_str(), "done" | "todo")
        || q.version < 1
        || uuid::Uuid::parse_str(&q.id).is_err()
    {
        return Err(input());
    }
    let prior:Option<Change>=tx.query_row("SELECT request_id,project_id,task_id,team_version,status,epoch,state FROM personal_changes
    WHERE request_id=?1 OR (project_id=?2 AND task_id=?3 AND state IN('pending','conflict','sent'))",
    params![q.id,q.project,q.task],change).optional()?;
    if let Some(old) = prior {
        if old.id == q.id
            && old.task == q.task
            && old.project == q.project
            && old.version == q.version
            && old.status == q.status
            && old.epoch == q.epoch
            && old.state != "discarded"
        {
            return Ok(false);
        }
        return Err(conflict());
    }
    let current:Option<String>=tx.query_row("SELECT task_json FROM personal_items WHERE project_id=?1 AND task_id=?2 AND task_json IS NOT NULL",
   params![q.project,q.task],|r|r.get(0)).optional()?;
    let t = parse(&current.ok_or_else(conflict)?)?;
    if t["assignee_id"] != s.member_id
        || t["version"] != q.version
        || (t["status"] == "done") == (q.status == "done")
    {
        return Err(conflict());
    }
    tx.execute("INSERT INTO personal_changes(request_id,project_id,task_id,team_version,status,epoch,state) VALUES(?1,?2,?3,?4,?5,?6,'pending')",
    params![q.id,q.project,q.task,q.version,q.status,q.epoch])?;
    Ok(true)
}
pub(super) fn set_state(tx: &Transaction<'_>, q: &Change, state: &str) -> Result<()> {
    if tx.execute(
        "UPDATE personal_changes SET state=?2 WHERE request_id=?1 AND epoch=?3 AND state=?4",
        params![q.id, state, q.epoch, q.state],
    )? != 1
    {
        return Err(conflict());
    }
    Ok(())
}
pub(super) fn discard(
    tx: &Transaction<'_>,
    s: &Session,
    p: &str,
    t: &str,
    id: &str,
) -> Result<Value> {
    let old = lookup(tx, s, p, t, id)?;
    if !matches!(old.state.as_str(), "pending" | "conflict" | "sent") {
        return Err(conflict());
    }
    set_state(tx, &old, "discarded")?;
    prune(tx)?;
    view(tx, s)
}
