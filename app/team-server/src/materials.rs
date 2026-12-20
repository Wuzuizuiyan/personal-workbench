//! Material versions are immutable. An adoption points to an exact version.
//! Attachment bytes never enter the team's poll response or an event.
use super::*;
use base64::engine::general_purpose::STANDARD;
use db::Identity;
use projects::{object, rows, text, Change};
use rusqlite::OptionalExtension;

const LIMIT: usize = 4 * 1024 * 1024;
pub const TOO_LARGE: Fault = Fault(413, "too_large", "文件不能超过 4 MiB，请另选文件");
const MISSING: Fault = Fault(404, "not_found", "资料或指定版本不存在");
const BROKEN: Fault = Fault(503, "integrity", "附件校验失败，请联系管理员核对资料");
const VIEW:&str="SELECT m.id,m.project_id,m.task_id,m.kind,m.author_id,v.title,v.body,v.url,
 v.scenario,v.inputs,v.outputs,v.flagged,v.filename,v.size,v.sha256,v.version,v.actor_id,v.actor_name,v.via,v.updated_at
 FROM materials m JOIN material_versions v ON m.id=v.material_id";

fn flag(v: &mut V) {
    v["flagged"] = json!(v["flagged"] == 1)
}
pub fn list(c: &Connection, me: &Identity) -> Api<Vec<V>> {
    let mut entries = rows(
        c,
        &format!(
            "{VIEW} WHERE v.version=m.version AND (?1 IS NULL OR m.project_id=?1)
       ORDER BY v.updated_at DESC,v.rowid DESC"
        ),
        [me.project()],
    )?;
    entries.iter_mut().for_each(flag);
    Ok(entries)
}
pub fn uses(c: &Connection, me: &Identity) -> Api<Vec<V>> {
    rows(
        c,
        "SELECT u.id,u.project_id,u.task_id,u.material_id,u.material_version,v.title AS material_title,
         u.actor_id,u.actor_name,u.via,u.at,u.outcome,u.outcome_via,u.outcome_actor_name,u.outcome_at
         FROM workflow_uses u JOIN material_versions v ON u.material_id=v.material_id AND u.material_version=v.version
         WHERE ?1 IS NULL OR u.project_id=?1 ORDER BY u.rowid DESC",
        [me.project()],
    )
}
fn missing(me: &Identity) -> Fault {
    if me.agent.is_some() {
        DENIED
    } else {
        MISSING
    }
}
fn version(c: &Connection, me: &Identity, mid: &str, number: Option<i64>) -> Api<V> {
    let mut entry = c
        .query_row(
            &format!(
                "{VIEW} WHERE m.id=?1 AND v.version=COALESCE(?2,m.version)
        AND (?3 IS NULL OR m.project_id=?3)"
            ),
            params![mid, number, me.project()],
            object,
        )
        .optional()?
        .ok_or_else(|| missing(me))?;
    flag(&mut entry);
    Ok(entry)
}
fn positive(b: &V, key: &str) -> Api<i64> {
    b[key].as_i64().filter(|v| *v > 0).ok_or(INVALID)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read(c: &Connection, entry: &V) -> Api<Vec<u8>> {
    let bytes: Vec<u8> = c.query_row(
        "SELECT content FROM material_versions WHERE material_id=?1 AND version=?2",
        params![id(entry, "id")?, positive(entry, "version")?],
        |r| r.get(0),
    )?;
    if bytes.len() > LIMIT || entry["size"] != bytes.len() || entry["sha256"] != digest(&bytes) {
        return Err(BROKEN);
    }
    Ok(bytes)
}
pub fn get(c: &Connection, me: &Identity, b: &V) -> Api<V> {
    check_fields(b, &["material_id", "version"])?;
    let entry = version(c, me, &id(b, "material_id")?, Some(positive(b, "version")?))?;
    let mut out = json!({});
    if entry["kind"] == "attachment" {
        me.scope("files")?;
        out["content_base64"] = json!(STANDARD.encode(read(c, &entry)?));
    }
    out["material"] = entry;
    Ok(out)
}
fn validate_url(value: &str) -> Api<()> {
    if value.is_empty() {
        return Ok(());
    }
    let scheme = value.to_ascii_lowercase();
    if !(scheme.starts_with("http://") || scheme.starts_with("https://"))
        || value.contains('\\')
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
        || value
            .split_once("://")
            .and_then(|(_, s)| s.split(['/', '?', '#']).next())
            .is_none_or(|s| s.is_empty() || s.contains('@'))
    {
        return Err(INVALID);
    }
    let u = reqwest::Url::parse(value).map_err(|_| INVALID)?;
    if u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
        return Err(INVALID);
    }
    Ok(())
}
fn local_path(s: &str) -> bool {
    s.starts_with(['\\', '/'])
        || s.starts_with("~/")
        || s.to_ascii_lowercase().starts_with("file:")
        || (s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && s.as_bytes().get(1) == Some(&b':')
            && matches!(s.as_bytes().get(2), Some(b'/' | b'\\')))
}
fn filename(s: &str) -> Api<&str> {
    let stem = s.split('.').next().unwrap_or("").trim().to_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|d| d.chars().count() == 1 && "0123456789¹²³".contains(d))
    });
    if s.is_empty()
        || s.len() > 240
        || s.trim() != s
        || s.ends_with('.')
        || reserved
        || s.chars().any(|c| {
            c.is_control()
                || "\\/:*?\"<>|".contains(c)
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return Err(INVALID);
    }
    Ok(s)
}
fn attachment(
    c: &Connection,
    me: &Identity,
    b: &V,
    n: &mut V,
    existing: bool,
) -> Api<Option<Vec<u8>>> {
    let has_file = b.get("filename").is_some() || b.get("content_base64").is_some();
    if n["kind"] != "attachment" {
        return if has_file { Err(INVALID) } else { Ok(None) };
    }
    me.scope("files")?;
    if existing && !has_file {
        return Ok(Some(read(c, n)?));
    }
    let name = filename(b["filename"].as_str().ok_or(INVALID)?)?;
    let encoded = b["content_base64"].as_str().ok_or(INVALID)?;
    if encoded.len() > LIMIT.div_ceil(3) * 4 {
        return Err(TOO_LARGE);
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    if bytes.len() > LIMIT {
        return Err(TOO_LARGE);
    }
    if bytes.is_empty() {
        return Err(INVALID);
    }
    n["filename"] = json!(name);
    n["size"] = json!(bytes.len());
    n["sha256"] = json!(digest(&bytes));
    Ok(Some(bytes))
}
fn same_task(c: &Connection, me: &Identity, p: &str, t: &str) -> Api<()> {
    let yes: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE project_id=?1 AND id=?2)",
        params![p, t],
        |r| r.get(0),
    )?;
    if !yes {
        return Err(if me.agent.is_some() { DENIED } else { INVALID });
    }
    Ok(())
}

pub fn publish(c: &Connection, me: &Identity, b: &V, now: &str, response: &mut V) -> Api<Change> {
    let creating = b["op"] == "material_create";
    let mut keys = vec![
        "op",
        "request_id",
        "title",
        "body",
        "url",
        "scenario",
        "inputs",
        "outputs",
        "filename",
        "content_base64",
    ];
    if creating {
        keys.extend(["project_id", "task_id", "kind"])
    } else {
        keys.extend(["material_id", "expected_version", "flagged"])
    }
    check_fields(b, &keys)?;
    let (mut next, revision) = if creating {
        let p = id(b, "project_id")?;
        me.check_project(&p)?;
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [&p],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(MISSING);
        }
        if !b["task_id"].is_null() {
            same_task(c, me, &p, &id(b, "task_id")?)?
        }
        let n = json!({"id":uuid(),"project_id":p,"task_id":b["task_id"],"kind":id(b,"kind")?,"title":"",
            "body":"","url":"","scenario":"","inputs":"","outputs":"","flagged":false,"filename":"","size":0,"sha256":""});
        (n, 1)
    } else {
        let n = version(c, me, &id(b, "material_id")?, None)?;
        if n["author_id"] != me.id {
            let owner: bool = me.agent.is_none()
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND owner_id=?2)",
                    params![id(&n, "project_id")?, me.id],
                    |r| r.get(0),
                )?;
            if !owner {
                return Err(DENIED);
            }
        }
        let revision = projects::version(&n, b)?;
        (n, revision)
    };
    let base = next.clone();
    let mid = id(&next, "id")?;
    let project = id(&next, "project_id")?;
    let task = next["task_id"].as_str().map(str::to_owned);
    let kind = id(&next, "kind")?;
    for k in ["title", "body", "url", "scenario", "inputs", "outputs"] {
        if b.get(k).is_some() {
            next[k] = json!(text(b, k, k == "title")?)
        }
    }
    if let Some(v) = b.get("flagged") {
        next["flagged"] = json!(v.as_bool().ok_or(INVALID)?)
    }
    let title = text(&next, "title", true)?;
    let body = text(&next, "body", false)?;
    let url = text(&next, "url", false)?;
    validate_url(&url)?;
    if local_path(&title) || local_path(&body) {
        return Err(INVALID);
    }
    if kind != "workflow"
        && ["scenario", "inputs", "outputs"]
            .iter()
            .any(|k| next[*k] != "")
    {
        return Err(INVALID);
    }
    match kind.as_str() {
        "workflow" => {
            for k in ["scenario", "inputs", "outputs", "body"] {
                text(&next, k, true)?;
            }
        }
        "decision" if !body.is_empty() => {}
        "result" | "resource" | "handoff" if !body.is_empty() || !url.is_empty() => {}
        "attachment" => {}
        _ => return Err(INVALID),
    }
    let bytes = attachment(c, me, b, &mut next, !creating)?;
    if next == base {
        return Err(INVALID);
    }
    if creating {
        c.execute("INSERT INTO materials(id,project_id,task_id,kind,author_id,version) VALUES(?1,?2,?3,?4,?5,1)",
            params![mid,project,task,kind,me.id])?;
    } else {
        c.execute(
            "UPDATE materials SET version=?1 WHERE id=?2",
            params![revision, mid],
        )?;
    }
    c.execute("INSERT INTO material_versions(material_id,version,title,body,url,scenario,inputs,outputs,flagged,
        filename,size,sha256,content,actor_id,actor_name,via,updated_at) VALUES(
        ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
        params![mid,revision,title,body,url,next["scenario"].as_str(),next["inputs"].as_str(),next["outputs"].as_str(),next["flagged"].as_bool(),
            next["filename"].as_str(),next["size"].as_i64(),next["sha256"].as_str(),bytes,me.id,me.name,me.via(),now])?;
    response["material_id"] = json!(mid);
    let operation = if creating { "发布" } else { "更新" };
    Ok(Change {
        project,
        task,
        version: revision,
        summary: format!("{operation}资料 {title} · 第 {revision} 版"),
    })
}
pub fn workflow(c: &Connection, me: &Identity, b: &V, now: &str, response: &mut V) -> Api<Change> {
    let adopting = b["op"] == "workflow_use";
    let (uid, project, task, mid, number) = if adopting {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "task_id",
                "material_id",
                "material_version",
            ],
        )?;
        let mid = id(b, "material_id")?;
        let number = positive(b, "material_version")?;
        let source = version(c, me, &mid, Some(number))?;
        if source["kind"] != "workflow" {
            return Err(INVALID);
        }
        let project = id(&source, "project_id")?;
        let task = id(b, "task_id")?;
        same_task(c, me, &project, &task)?;
        let uid = uuid();
        c.execute("INSERT INTO workflow_uses(id,project_id,task_id,material_id,material_version,actor_id,actor_name,via,at)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![uid,project,task,mid,number,me.id,me.name,me.via(),now])?;
        (uid, project, task, mid, number)
    } else {
        check_fields(b, &["op", "request_id", "use_id", "outcome"])?;
        let uid = id(b, "use_id")?;
        let (p,t,mid,number,done):(String,String,String,i64,bool)=c.query_row(
            "SELECT project_id,task_id,material_id,material_version,outcome<>'' FROM workflow_uses
            WHERE id=?1 AND actor_id=?2 AND (?3 IS NULL OR project_id=?3)", params![uid,me.id,me.project()],
            |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or(DENIED)?;
        if done {
            return Err(CONFLICT);
        }
        let outcome = text(b, "outcome", true)?;
        if local_path(&outcome) {
            return Err(INVALID);
        }
        c.execute("UPDATE workflow_uses SET outcome=?1,outcome_via=?2,outcome_actor_name=?3,outcome_at=?4 WHERE id=?5",
            params![outcome,me.via(),me.name,now,uid])?;
        (uid, p, t, mid, number)
    };
    let source = version(c, me, &mid, Some(number))?;
    let title = text(&source, "title", true)?;
    response["use_id"] = json!(uid);
    response["material_id"] = json!(mid);
    let action = if adopting {
        "选用流程"
    } else {
        "补交流程结果"
    };
    Ok(Change {
        project,
        task: Some(task),
        version: if adopting { 1 } else { 2 },
        summary: format!("{action} {title} · 第 {number} 版"),
    })
}
