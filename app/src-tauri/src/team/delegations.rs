//! The member's own credential is never available to the team MCP entry.
//! Only the native desktop can install a specific, server-issued delegation.
use super::*;
use chrono::{DateTime, Utc};

const ENTRY: &str = "WorkBench.Team.Delegation.v1";
const GATE: &str = "WorkBench.Team.DelegationGate.v1";

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Credential {
    pub server: String,
    pub token: String,
    pub id: String,
    pub project_id: String,
    pub member_id: String,
    pub team_id: String,
    pub epoch: String,
    pub expires_at: String,
}
fn denied() -> Error {
    err(
        "delegation",
        "本机未保存这份授权或授权已失效，请由委托人在本机团队页重新核对",
    )
}
#[cfg(not(test))]
fn access(service: &str, key: &str, op: Access<'_>) -> Result<String> {
    let keyring = keyring::Entry::new(service, key).map_err(|_| denied())?;
    match op {
        Access::Set(v) => keyring
            .set_password(v)
            .map(|_| String::new())
            .map_err(|_| denied()),
        Access::Get => match keyring.get_password() {
            Ok(value) => Ok(value),
            Err(keyring::Error::NoEntry) => Ok(String::new()),
            Err(_) => Err(denied()),
        },
        Access::Remove => match keyring.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(String::new()),
            _ => Err(denied()),
        },
    }
}
enum Access<'a> {
    Get,
    Set(&'a str),
    Remove,
}
// A test binary cannot read or change system team delegations.
#[cfg(test)]
fn access(service: &str, key: &str, op: Access<'_>) -> Result<String> {
    use std::{collections::HashMap, sync::LazyLock};
    static MEMORY: LazyLock<Mutex<HashMap<String, String>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut store = MEMORY.lock().map_err(|_| denied())?;
    let k = format!("{service}.{key}");
    match op {
        Access::Set(v) => {
            store.insert(k, v.into());
            Ok(String::new())
        }
        Access::Get => Ok(store.get(&k).cloned().unwrap_or_default()),
        Access::Remove => {
            store.remove(&k);
            Ok(String::new())
        }
    }
}
// A bounded page keeps large sets of delegations below the OS credential
// size limit. The index contains only public IDs. It is never sent to MCP.
const PAGE: usize = 20;
#[derive(Serialize, Deserialize)]
struct Gate {
    member: String,
    pages: usize,
    disabled: bool,
}
fn gate(epoch: &str) -> Result<Option<Gate>> {
    let v = access(GATE, epoch, Access::Get)?;
    if v.is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&v).map(Some).map_err(|_| denied())
}
fn page(epoch: &str, n: usize) -> Result<Vec<String>> {
    let data = access(GATE, &format!("{epoch}.{n}"), Access::Get)?;
    if data.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&data).map_err(|_| denied())
}
fn save_gate(epoch: &str, g: &Gate) -> Result<()> {
    access(
        GATE,
        epoch,
        Access::Set(&serde_json::to_string(g).map_err(|_| denied())?),
    )?;
    Ok(())
}
pub fn close(epoch: &str) -> Result<()> {
    let Some(mut g) = gate(epoch)? else {
        return Ok(());
    };
    // First close access for all running clients. If a storage error occurs
    // we can retry cleanup without reopening the gate, even when offline.
    g.disabled = true;
    save_gate(epoch, &g)?;
    for n in 1..=g.pages {
        for id in page(epoch, n)? {
            let raw = access(ENTRY, &id, Access::Get)?;
            if !raw.is_empty()
                && serde_json::from_str::<Credential>(&raw)
                    .map_err(|_| denied())?
                    .epoch
                    == epoch
            {
                forget(&id)?
            }
        }
        access(GATE, &format!("{epoch}.{n}"), Access::Remove)?;
    }
    access(GATE, epoch, Access::Remove).map(|_| ())
}
fn forget(id: &str) -> Result<()> {
    access(ENTRY, id, Access::Remove).map(|_| ())
}
pub fn verify(c: &Credential) -> Result<()> {
    if !DateTime::parse_from_rfc3339(&c.expires_at).is_ok_and(|t| t > Utc::now())
        || gate(&c.epoch)?.is_none_or(|g| g.disabled || g.member != c.member_id)
        || access(ENTRY, &c.id, Access::Get)? != serde_json::to_string(c).map_err(|_| denied())?
    {
        return Err(denied());
    }
    Ok(())
}
fn remember(c: &Credential) -> Result<()> {
    let mut g = gate(&c.epoch)?.unwrap_or_else(|| Gate {
        member: c.member_id.clone(),
        pages: 0,
        disabled: false,
    });
    if g.disabled || g.member != c.member_id || !access(ENTRY, &c.id, Access::Get)?.is_empty() {
        return Err(denied());
    }
    let mut ids = if g.pages == 0 {
        Vec::new()
    } else {
        page(&c.epoch, g.pages)?
    };
    if g.pages == 0 || ids.len() >= PAGE {
        g.pages = g.pages.checked_add(1).ok_or_else(denied)?;
        save_gate(&c.epoch, &g)?;
        ids.clear();
    }
    ids.push(c.id.clone());
    access(
        GATE,
        &format!("{}.{}", c.epoch, g.pages),
        Access::Set(&json!(ids).to_string()),
    )?;
    access(
        ENTRY,
        &c.id,
        Access::Set(&serde_json::to_string(c).map_err(|_| denied())?),
    )?;
    Ok(())
}
pub fn load(id: &str) -> Result<Credential> {
    Uuid::parse_str(id).map_err(|_| denied())?;
    let c: Credential =
        serde_json::from_str(&access(ENTRY, id, Access::Get)?).map_err(|_| denied())?;
    if c.id != id || portal::origin(&c.server, false)? != c.server {
        return Err(denied());
    }
    if let Err(e) = verify(&c) {
        let _ = forget(id);
        return Err(e);
    }
    Ok(c)
}
pub fn clear_invalid(id: &str) {
    let _ = forget(id);
}
fn config(c: &Credential) -> Result<Value> {
    let command = std::env::current_exe().map_err(|_| denied())?;
    Ok(json!({"command":command,"args":["--team-mcp",c.id]}))
}

#[cfg(test)]
pub fn synthetic(server: String, token: String, id: String) -> Result<()> {
    let c = Credential {
        server,
        token,
        id,
        member_id: "test".into(),
        project_id: String::new(),
        team_id: String::new(),
        epoch: Uuid::new_v4().to_string(),
        expires_at: (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
    };
    remember(&c)
}
impl Client {
    pub(super) async fn delegate(
        &self,
        epoch: &str,
        project: String,
        label: String,
        scopes: Vec<String>,
    ) -> Result<Value> {
        let s = self.session(epoch)?;
        let body = json!({"project_id":project,"label":label,"scopes":scopes});
        let response = self.member(epoch, "delegate", Some(&body)).await?;
        let grant = &response["grant"];
        let id = grant["id"]
            .as_str()
            .filter(|v| Uuid::parse_str(v).is_ok())
            .ok_or_else(invalid)?
            .to_owned();
        // Keep the local session lock until both entries are installed. A
        // simultaneous logout can only remove the gate, never recreate it.
        let store = || {
            let mut vault = self.lock()?;
            Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
            let token = response["agent_token"]
                .as_str()
                .filter(|t| {
                    t.len() == 43
                        && t.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })
                .ok_or_else(invalid)?;
            let expires_at = grant["expires_at"].as_str().ok_or_else(invalid)?;
            let valid = DateTime::parse_from_rfc3339(expires_at).map_err(|_| invalid())?;
            if grant["project_id"] != project
                || grant["scopes"] != body["scopes"]
                || grant["revoked"] != false
                || valid <= Utc::now()
                || valid > DateTime::parse_from_rfc3339(&s.expires_at).map_err(|_| invalid())?
            {
                return Err(invalid());
            }
            let c = Credential {
                server: s.server.clone(),
                token: token.into(),
                id: id.clone(),
                project_id: project,
                member_id: s.member_id.clone(),
                team_id: s.team_id.clone(),
                epoch: epoch.into(),
                expires_at: expires_at.into(),
            };
            let mut out = config(&c)?;
            out["grant"] = json!({"id":c.id,"project_id":c.project_id,"label":grant["label"],"scopes":grant["scopes"],"expires_at":c.expires_at,"revoked":false});
            remember(&c)?;
            Ok(out)
        };
        match store() {
            Ok(v) => Ok(v),
            Err(e) => {
                let revoked = send(
                    &s.server,
                    "revoke",
                    Some(&s.token),
                    Some(&json!({"delegation_id":id})),
                )
                .await;
                if revoked.is_err() {
                    return Err(err(
                        "delegation",
                        "本机授权未保存，远端撤销尚未确认，请在授权清单中核对并撤销",
                    ));
                }
                Err(e)
            }
        }
    }
    pub(super) fn setup(&self, epoch: &str, id: &str) -> Result<Value> {
        let s = self.session(epoch)?;
        let c = load(id)?;
        if c.epoch != epoch
            || c.team_id != s.team_id
            || c.server != s.server
            || c.member_id != s.member_id
        {
            return Err(denied());
        }
        config(&c)
    }
    pub(super) async fn revoke(&self, epoch: &str, id: &str) -> Result<Value> {
        Uuid::parse_str(id).map_err(|_| denied())?;
        let s = self.session(epoch)?;
        if let Ok(c) = load(id) {
            if c.server == s.server && c.team_id == s.team_id && c.member_id == s.member_id {
                forget(id)?
            }
        }
        let result = self
            .member(epoch, "revoke", Some(&json!({"delegation_id":id})))
            .await?;
        if result["ok"] != true {
            return Err(invalid());
        }
        Ok(json!({"ok":true}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_logout_removes_all_local_entries_but_leaves_other_devices_alone() {
        let make = |epoch: &str| Credential {
            server: "https://team.invalid".into(),
            id: Uuid::new_v4().to_string(),
            token: "fabricated".into(),
            project_id: "project".into(),
            team_id: "team".into(),
            member_id: "colleague".into(),
            epoch: epoch.to_string(),
            expires_at: (Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        };
        let epoch = Uuid::new_v4().to_string();
        let grants: Vec<_> = (0..PAGE + 3).map(|_| make(&epoch)).collect();
        for grant in &grants {
            remember(grant).unwrap();
            verify(grant).unwrap();
        }
        let other = make(&Uuid::new_v4().to_string());
        remember(&other).unwrap();
        forget(&grants[1].id).unwrap();
        assert!(verify(&grants[1]).is_err());
        close(&epoch).unwrap();
        for grant in grants {
            assert!(access(ENTRY, &grant.id, Access::Get).unwrap().is_empty());
            assert!(verify(&grant).is_err());
        }
        assert!(gate(&epoch).unwrap().is_none());
        verify(&other).unwrap();
        close(&other.epoch).unwrap();
    }
}
