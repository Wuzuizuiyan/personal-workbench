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
    snapshot_version: i64,
}

const FIELDS: &str = "SELECT id,project_id,label,scopes_json,expires_at,revoked OR parent_hash IS NULL,snapshot_version FROM delegations";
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
        snapshot_version: r.get(6)?,
    })
}
impl Grant {
    pub fn public(&self) -> Api<V> {
        Ok(
            json!({"id": self.id,"project_id": self.project,"label":self.label,"scopes":self.scopes,
         "expires_at":expiry_timestamp(self.expires)?,
         "revoked": self.revoked || self.expires<=Utc::now().timestamp()}),
        )
    }
    fn allows(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s == name)
    }
    pub fn reads_planning(&self) -> bool {
        self.snapshot_version == 5
    }
    pub fn can_manage(&self, c: &Connection, member: &str) -> Api<bool> {
        if !self.allows("manage") {
            return Ok(false);
        }
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND owner_id=?2)",
            params![self.project, member],
            |r| r.get(0),
        )?)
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
            "task_create" | "task_batch_create" => {
                self.scope("tasks")?;
                self.check_project(&id(b, "project_id")?)?;
            }
            "assign" | "claim" | "task_update" => {
                let own: bool = c
                    .query_row(
                        "SELECT assignee_id IS ?3 FROM tasks WHERE id=?1 AND project_id=?2",
                        params![id(b, "task_id")?, g.project, self.id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(DENIED)?;
                if op != "task_update" {
                    return self.scope("assign");
                }
                // Old progress/complete grants remain restricted to the member's
                // own work. Project-wide edits additionally require tasks.
                if !own {
                    self.scope("tasks")?;
                }
                for key in b.as_object().ok_or(INVALID)?.keys() {
                    match key.as_str() {
                        "op" | "request_id" | "task_id" | "expected_version" => {}
                        "progress" | "result" => self.scope("progress")?,
                        "status" => {
                            self.scope("complete")?;
                            if b["status"] == "doing" {
                                self.scope("tasks")?;
                            } else if !matches!(b["status"].as_str(), Some("done" | "todo")) {
                                return Err(DENIED);
                            }
                        }
                        _ => self.scope("tasks")?,
                    }
                }
            }
            "project_update" | "board_create" | "board_update" | "board_delete"
            | "phase_create" | "phase_update" | "phase_activate" | "milestone_create"
            | "milestone_update" | "milestone_finish" | "milestone_reopen" | "decision_apply" => {
                // Recheck both ownership and target before looking up a receipt,
                // including when a stale client supplies a foreign object ID.
                if !g.can_manage(c, &self.id)? {
                    return Err(DENIED);
                }
                let (table, key) = match op {
                    "board_update" | "board_delete" => ("team_boards", "board_id"),
                    "phase_update" | "phase_activate" => ("phases", "phase_id"),
                    "milestone_update" | "milestone_finish" | "milestone_reopen" => {
                        ("milestones", "milestone_id")
                    }
                    _ => return self.check_project(&id(b, "project_id")?),
                };
                let found: bool = c.query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1 AND project_id=?2)"),
                    params![id(b, key)?, g.project],
                    |r| r.get(0),
                )?;
                if !found {
                    return Err(DENIED);
                }
            }
            "material_update" => {
                self.scope("materials")?;
                let author_id: String = c
                    .query_row(
                        "SELECT author_id FROM materials WHERE id=?1 AND project_id=?2",
                        params![id(b, "material_id")?, g.project],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(DENIED)?;
                if author_id != self.id && !g.can_manage(c, &self.id)? {
                    return Err(DENIED);
                }
            }
            "material_create" | "workflow_use" | "workflow_outcome" => self.scope("materials")?,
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
        "SELECT id,project_id,label,scopes_json,expires_at,revoked,snapshot_version,parent_hash,member_id FROM delegations
        WHERE token_hash=?1 AND revoked=0 AND expires_at>?2 AND parent_hash IS NOT NULL",
        params![digest,Utc::now().timestamp()], |r|Ok((row(r)?, r.get(7)?, r.get(8)?))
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
            "read"
                | "materials"
                | "progress"
                | "complete"
                | "files"
                | "assign"
                | "tasks"
                | "manage"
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
        snapshot_version: 5,
    };
    let token = token()?;
    c.execute("INSERT INTO delegations (id,member_id,project_id,label,scopes_json,expires_at,token_hash,parent_hash,snapshot_version)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![grant.id,me.id,grant.project,grant.label,json!(grant.scopes).to_string(),expires,hash(token.as_bytes()),parent,grant.snapshot_version])?;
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
