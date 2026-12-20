//! A delegation derives its identity exclusively from one live member session.
//! Both are re-resolved under the operation's transaction after checking the forum.
use super::*;
use db::Identity;
use rusqlite::{OptionalExtension, Row};
use std::collections::HashSet;

#[derive(PartialEq)]
pub struct Grant {
    pub id: String,
    pub project: String,
    label: String,
    scopes: Vec<String>,
    expires: i64,
    revoked: bool,
}

const FIELDS: &str = "SELECT id,project_id,label,scopes_json,expires_at,revoked OR parent_hash IS NULL FROM delegations";
fn row(r: &Row<'_>) -> rusqlite::Result<Grant> {
    let scopes =
        serde_json::from_str(&r.get::<_, String>(3)?).map_err(|_| rusqlite::Error::InvalidQuery)?;
    Ok(Grant {
        id: r.get(0)?,
        project: r.get(1)?,
        label: r.get(2)?,
        scopes,
        expires: r.get(4)?,
        revoked: r.get(5)?,
    })
}
impl Grant {
    pub fn public(&self) -> Api<V> {
        Ok(
            json!({"id": self.id,"project_id": self.project,"label":self.label,"scopes":self.scopes,
         "expires_at":timestamp(DateTime::from_timestamp(self.expires,0).ok_or(INTERNAL)?),
         "revoked": self.revoked || self.expires<=Utc::now().timestamp()}),
        )
    }
    fn allows(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s == name)
    }
}
impl Identity {
    pub fn project(&self) -> Option<&str> {
        self.agent.as_ref().map(|g| g.project.as_str())
    }
    pub fn via(&self) -> &'static str {
        if self.agent.is_some() {
            "ai"
        } else {
            "member"
        }
    }
    pub fn scope(&self, name: &str) -> Api<()> {
        if self.agent.as_ref().is_some_and(|g| !g.allows(name)) {
            return Err(DENIED);
        }
        Ok(())
    }
    pub fn check_project(&self, p: &str) -> Api<()> {
        if self.project().is_some_and(|allowed| allowed != p) {
            return Err(DENIED);
        }
        Ok(())
    }
    pub fn check_change(&self, c: &Connection, op: &str, b: &V) -> Api<()> {
        let Some(g) = &self.agent else { return Ok(()) };
        match op {
            "task_update" => {
                check_fields(
                    b,
                    &[
                        "op",
                        "request_id",
                        "task_id",
                        "expected_version",
                        "progress",
                        "result",
                        "status",
                    ],
                )
                .map_err(|_| DENIED)?;
                if b.get("progress").is_some() || b.get("result").is_some() {
                    self.scope("progress")?;
                }
                if let Some(v) = b.get("status") {
                    self.scope("complete")?;
                    if !matches!(v.as_str(), Some("done" | "todo")) {
                        return Err(DENIED);
                    }
                }
                let own:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND project_id=?2 AND assignee_id=?3)",
                    params![id(b,"task_id")?,g.project,self.id],|r|r.get(0))?;
                if !own {
                    return Err(DENIED);
                }
            }
            "material_create" | "material_update" | "workflow_use" | "workflow_outcome" => {
                self.scope("materials")?
            }
            _ => return Err(DENIED),
        }
        Ok(())
    }
}

pub fn session(c: &Connection, digest: &[u8], agent: bool) -> Api<Identity> {
    if !agent {
        return db::session(c, digest);
    }
    let (grant,parent,member):(Grant,Vec<u8>,String)=c.query_row(
        "SELECT id,project_id,label,scopes_json,expires_at,revoked,parent_hash,member_id FROM delegations
        WHERE token_hash=?1 AND revoked=0 AND expires_at>?2 AND parent_hash IS NOT NULL",
        params![digest,Utc::now().timestamp()], |r|Ok((row(r)?, r.get(6)?, r.get(7)?))
    ).optional()?.ok_or(AUTH)?;
    let mut me = db::session(c, &parent)?;
    if me.id != member || !grant.allows("read") {
        return Err(AUTH);
    }
    me.agent = Some(grant);
    Ok(me)
}
pub fn list(c: &Connection, me: &Identity) -> Api<Vec<V>> {
    if me.agent.is_some() {
        return Err(DENIED);
    }
    let mut s = c.prepare(&format!("{FIELDS} WHERE member_id=?1 ORDER BY rowid DESC"))?;
    let grants = s
        .query_map([&me.id], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    grants.into_iter().map(|g| g.public()).collect()
}
fn audit(c: &Connection, me: &Identity, project: &str, kind: &str, summary: &str) -> Api<()> {
    c.execute(
        "INSERT INTO events(id,project_id,actor_id,actor_name,via,kind,summary,at)
        VALUES(?1,?2,?3,?4,'member',?5,?6,?7)",
        params![
            uuid(),
            project,
            me.id,
            me.name,
            kind,
            summary,
            timestamp(Utc::now())
        ],
    )?;
    Ok(())
}
pub fn issue(c: &Connection, me: &Identity, parent: &[u8], b: &V) -> Api<V> {
    if me.agent.is_some() {
        return Err(DENIED);
    }
    check_fields(b, &["project_id", "label", "scopes"])?;
    let project = id(b, "project_id")?;
    let label = projects::text(b, "label", true)?;
    if label.chars().count() > 80 || label.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let mut seen = HashSet::new();
    let mut scopes = Vec::new();
    for v in b["scopes"].as_array().ok_or(INVALID)? {
        let scope = v.as_str().ok_or(INVALID)?;
        if !matches!(
            scope,
            "read" | "materials" | "progress" | "complete" | "files"
        ) || !seen.insert(scope)
        {
            return Err(INVALID);
        }
        scopes.push(scope.to_owned());
    }
    if !seen.contains("read") {
        return Err(INVALID);
    }
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [&project],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(INVALID);
    }
    let expires=c.query_row("SELECT expires_at FROM sessions WHERE token_hash=?1 AND member_id=?2 AND expires_at>?3",
        params![parent,me.id,Utc::now().timestamp()],|r|r.get(0)).optional()?.ok_or(AUTH)?;
    let grant = Grant {
        id: uuid(),
        project,
        label,
        scopes,
        expires,
        revoked: false,
    };
    let token = token()?;
    c.execute("INSERT INTO delegations (id,member_id,project_id,label,scopes_json,expires_at,token_hash,parent_hash)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![grant.id,me.id,grant.project,grant.label,json!(grant.scopes).to_string(),expires,hash(token.as_bytes()),parent])?;
    audit(c, me, &grant.project, "delegate", "授予自己的 AI 项目权限")?;
    Ok(json!({"grant":grant.public()?,"agent_token":token}))
}
pub fn revoke(c: &Connection, me: &Identity, b: &V) -> Api<V> {
    if me.agent.is_some() {
        return Err(DENIED);
    }
    check_fields(b, &["delegation_id"])?;
    let id = id(b, "delegation_id")?;
    let (project, revoked): (String, bool) = c
        .query_row(
            "SELECT project_id,revoked FROM delegations WHERE id=?1 AND member_id=?2",
            params![id, me.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(DENIED)?;
    if !revoked {
        c.execute("UPDATE delegations SET revoked=1 WHERE id=?1", [id])?;
        audit(c, me, &project, "revoke", "撤销自己的 AI 项目权限")?;
    }
    Ok(json!({"ok":true}))
}
