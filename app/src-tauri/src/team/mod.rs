//! A team session has a separate identity, lifetime and transport. The member
//! token and OAuth verifier never go through the webview or the personal DB.
mod agent;
#[cfg(test)]
mod bridge;
mod delegations;
mod files;
mod network;
pub use agent::run as run_stdio;
mod personal;
mod portal;
mod private;
#[cfg(test)]
mod private_tests;
mod vault;

use network::send;
use portal::Info;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, MutexGuard,
    },
    time::Duration,
};
use uuid::Uuid;
use vault::{Session, Vault};

pub(crate) fn private_root() -> Option<std::path::PathBuf> {
    dirs::data_local_dir().map(|p| p.join("WorkBench.Team.Private.v1"))
}

/// The personal MCP process can report a local expiry only. Do not construct
/// the desktop client here: active() would clear expired sessions and grants.
pub(crate) fn local_connection(db_path: &Path) -> Value {
    connection_status(&Vault::system(db_path))
}

fn connection_status(vault: &Vault) -> Value {
    let unavailable = || {
        json!({"status":"unavailable","signed_in":null,"expires_at":null,
            "server_verified":false,"next":"无法核实本机登录，请本人在工作台的团队页检查系统凭据和登录状态。"})
    };
    let session = match vault.get() {
        Err(_) => return unavailable(),
        Ok(None) => {
            return json!({"status":"signed_out","signed_in":false,"expires_at":null,
                "server_verified":false,"next":"可申请 open_team，由本人核对团队地址并前往论坛登录。"})
        }
        Ok(Some(s)) => s,
    };
    let Ok(expiry) = chrono::DateTime::parse_from_rfc3339(&session.expires_at) else {
        return unavailable();
    };
    if Uuid::parse_str(&session.epoch).is_err()
        || portal::origin(&session.server, false).is_err()
        || [&session.token, &session.member_id, &session.team_id]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control))
    {
        return unavailable();
    }
    let expiry = expiry.with_timezone(&chrono::Utc);
    if expiry.to_rfc3339_opts(chrono::SecondsFormat::Millis, true) == "9999-12-31T00:00:00.000Z" {
        return json!({"status":"signed_in","signed_in":true,"expires_at":null,
            "server_verified":false,"next":"本机登录无固定期限。可申请 open_team，由本人联网核实。AI 访问还需本人按项目授权并单独连接 --team-mcp。"});
    }
    let active = expiry > chrono::Utc::now();
    let (status, next) = if active {
        ("signed_in", "本机登录尚未到期。可申请 open_team，由本人在团队页联网核实。AI 访问还需本人按项目授权并单独连接 --team-mcp。")
    } else {
        (
            "expired",
            "本机登录已过期。可申请 open_team，由本人重新登录论坛。",
        )
    };
    json!({"status":status,"signed_in":active,"expires_at":expiry.to_rfc3339(),
        "server_verified":false,"next":next})
}

/// A reviewed address must be the literal HTTPS origin shown to the user.
/// Reject implicit scheme fixes, escaped hosts, shortened IPs and paths that
/// a URL parser might silently collapse to the root. No DNS lookup here.
pub(crate) fn is_review_origin(server: &str) -> bool {
    let Ok(origin) = portal::origin(server, false) else {
        return false;
    };
    let Some(authority) = origin.strip_prefix("https://") else {
        return false;
    };
    let raw = server.strip_suffix('/').unwrap_or(server);
    if authority.ends_with(":0")
        || !(raw.eq_ignore_ascii_case(&origin)
            || raw.eq_ignore_ascii_case(&format!("{origin}:443")))
    {
        return false;
    }
    if authority.starts_with('[') {
        return true; // The URL parser has validated the bracketed IPv6 address.
    }
    let host = authority.split(':').next().unwrap_or_default();
    host.len() <= 253
        && host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[derive(Serialize, Debug)]
pub struct Error {
    pub code: &'static str,
    pub message: &'static str,
}
type Result<T> = std::result::Result<T, Error>;
pub fn err(code: &'static str, message: &'static str) -> Error {
    Error { code, message }
}
fn changed() -> Error {
    err("account", "当前账号已变更，请重新打开团队")
}
fn invalid() -> Error {
    err("response", "团队服务返回的数据不匹配，已停止本次操作")
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status,
    Inspect {
        server: String,
    },
    Login {
        server: String,
        expected: Info,
    },
    Cancel,
    Logout {
        epoch: String,
    },
    Snapshot {
        epoch: String,
    },
    Change {
        epoch: String,
        change: Value,
    },
    PickAttachment {
        epoch: String,
        #[serde(default)]
        retain_uploads: Vec<String>,
    },
    Material {
        epoch: String,
        material_id: String,
        version: i64,
    },
    SaveAttachment {
        epoch: String,
        material_id: String,
        version: i64,
    },
    Delegate {
        epoch: String,
        project_id: String,
        label: String,
        scopes: Vec<String>,
    },
    Revoke {
        epoch: String,
        delegation_id: String,
    },
    DelegationSetup {
        epoch: String,
        delegation_id: String,
    },
    Personal {
        epoch: String,
    },
    SavePersonal {
        epoch: String,
        project_id: String,
        task_id: String,
        expected_version: i64,
        private: Value,
    },
    MarkPersonal {
        epoch: String,
        project_id: String,
        task_id: String,
        expected_version: i64,
        status: String,
        request_id: String,
    },
    RetryPersonal {
        epoch: String,
        project_id: String,
        task_id: String,
        request_id: String,
    },
    DiscardPersonal {
        epoch: String,
        project_id: String,
        task_id: String,
        request_id: String,
    },
}

pub struct Client {
    vault: Mutex<Vault>,
    attempt: AtomicU64,
    private_dir: Option<std::path::PathBuf>,
    updates: tokio::sync::Mutex<()>,
}

impl Client {
    pub fn system(db_path: &Path) -> Self {
        Self {
            vault: Mutex::new(Vault::system(db_path)),
            attempt: AtomicU64::new(0),
            private_dir: private::root(db_path),
            updates: tokio::sync::Mutex::new(()),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Vault>> {
        self.vault
            .lock()
            .map_err(|_| err("vault", "请重新启动工作台后再登录"))
    }

    fn active(vault: &mut Vault, epoch: Option<&str>) -> Result<Option<Session>> {
        let Some(s) = vault.get()? else {
            return Ok(None);
        };
        if epoch.is_some_and(|e| e != s.epoch) {
            return Err(changed());
        }
        if !chrono::DateTime::parse_from_rfc3339(&s.expires_at)
            .is_ok_and(|v| v > chrono::Utc::now())
        {
            vault.set(None)?;
            if epoch.is_some() {
                return Err(err("expired", "登录已过期，请重新登录论坛"));
            }
            return Ok(None);
        }
        Ok(Some(s))
    }

    fn session(&self, epoch: &str) -> Result<Session> {
        Self::active(&mut *self.lock()?, Some(epoch))?.ok_or_else(changed)
    }

    fn forget(&self, epoch: &str) -> Result<()> {
        let mut vault = self.lock()?;
        if !vault.get()?.is_some_and(|s| s.epoch == epoch) {
            return Err(changed());
        }
        vault.set(None)
    }

    fn describe(session: Option<Session>) -> Value {
        if let Some(s) = session {
            json!({"signed_in":true,"epoch":s.epoch,"team_id":s.team_id,"member_id":s.member_id,
                "server":s.server,"expires_at":s.expires_at})
        } else {
            json!({"signed_in":false})
        }
    }

    async fn inspect(server: &str) -> Result<Info> {
        let data = send(server, "forum", None, None).await?;
        serde_json::from_value::<Info>(data)
            .map_err(|_| invalid())?
            .validate()
    }

    async fn member(&self, epoch: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let s = self.session(epoch)?;
        let response = send(&s.server, path, Some(&s.token), body).await;
        // A late response to a previous identity must neither populate a
        // different account's UI nor erase the next account's credential.
        self.session(epoch)?;
        match response {
            Ok(data) => {
                if path == "snapshot"
                    && (data["team_id"] != s.team_id
                        || data["me"]["id"] != s.member_id
                        || ["members", "projects", "tasks", "events"]
                            .iter()
                            .any(|k| !data[*k].is_array()))
                {
                    self.forget(epoch)?;
                    return Err(invalid());
                }
                Ok(data)
            }
            Err(e) => {
                if e.code == "expired"
                    || (matches!(path, "snapshot" | "receipt") && e.code == "forbidden")
                {
                    self.forget(epoch)?;
                }
                Err(e)
            }
        }
    }

    async fn login(
        &self,
        server: String,
        expected: Info,
        open: impl FnOnce(String) -> Result<()>,
    ) -> Result<Value> {
        let server = portal::origin(server.trim(), false)?;
        if Self::active(&mut *self.lock()?, None)?.is_some() {
            return Err(err("account", "请先退出当前团队账号"));
        }
        let id = self.attempt.fetch_add(1, Ordering::SeqCst) + 1;
        let info = Self::inspect(&server).await?;
        if info != expected {
            return Err(err("changed", "论坛或团队信息已变化，请重新核对"));
        }
        let state = portal::nonce();
        let verifier = portal::nonce();
        let url = portal::authorize(&info, &state, &verifier)?;
        let listener = portal::listen().await?;
        let cancelled = || err("cancelled", "登录已取消");
        if self.attempt.load(Ordering::SeqCst) != id {
            return Err(cancelled());
        }
        open(url)?;
        let watch = async {
            while self.attempt.load(Ordering::SeqCst) == id {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        };
        let code = tokio::select! {
            result=portal::receive(listener,&state)=>result?,
            _=watch=>return Err(cancelled())
        };
        let data = send(
            &server,
            "login",
            None,
            Some(&json!({"code":code,"verifier":verifier})),
        )
        .await?;
        let field = |v: &Value| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
                .map(str::to_owned)
                .ok_or_else(invalid)
        };
        let token = field(&data["session_token"])?;
        let s = Session {
            server,
            team_id: field(&data["team_id"])?,
            member_id: field(&data["member"]["id"])?,
            epoch: Uuid::new_v4().to_string(),
            expires_at: field(&data["expires_at"])?,
            token,
        };
        let store = || {
            let mut vault = self.lock()?;
            if self.attempt.load(Ordering::SeqCst) != id {
                return Err(cancelled());
            }
            if s.team_id != info.team_id || Self::active(&mut vault, None)?.is_some() {
                return Err(changed());
            }
            if !chrono::DateTime::parse_from_rfc3339(&s.expires_at)
                .is_ok_and(|v| v > chrono::Utc::now())
            {
                return Err(invalid());
            }
            vault.set(Some(s.clone()))
        };
        if let Err(e) = store() {
            let _ = send(&s.server, "logout", Some(&s.token), Some(&json!({}))).await;
            return Err(e);
        }
        Ok(Self::describe(Some(s)))
    }

    pub async fn dispatch(
        &self,
        request: Request,
        open: impl FnOnce(String) -> Result<()>,
        choose: impl FnOnce(Option<String>) -> Result<std::path::PathBuf>,
    ) -> Result<Value> {
        match request {
            Request::Status => Ok(Self::describe(Self::active(&mut *self.lock()?, None)?)),
            Request::Inspect { server } => {
                let base = portal::origin(server.trim(), false)?;
                Ok(json!(Self::inspect(&base).await?))
            }
            Request::Login { server, expected } => self.login(server, expected, open).await,
            Request::Cancel => {
                self.attempt.fetch_add(1, Ordering::SeqCst);
                Ok(json!({"cancelled":true}))
            }
            Request::Logout { epoch } => {
                self.attempt.fetch_add(1, Ordering::SeqCst);
                let s = self.session(&epoch)?;
                self.forget(&epoch)?;
                let revoked = send(&s.server, "logout", Some(&s.token), Some(&json!({})))
                    .await
                    .is_ok_and(|v| v["ok"] == true);
                Ok(json!({"signed_in":false,"remote_revoked":revoked}))
            }
            Request::Snapshot { epoch } => {
                let _guard = self.updates.lock().await;
                self.refresh_personal(&epoch).await
            }
            Request::PickAttachment {
                epoch,
                retain_uploads,
            } => self.pick(&epoch, &retain_uploads, choose),
            Request::Material {
                epoch,
                material_id,
                version,
            } => {
                self.material(&epoch, &material_id, version, false, choose)
                    .await
            }
            Request::SaveAttachment {
                epoch,
                material_id,
                version,
            } => {
                self.material(&epoch, &material_id, version, true, choose)
                    .await
            }
            Request::Delegate {
                epoch,
                project_id,
                label,
                scopes,
            } => {
                let _guard = self.updates.lock().await;
                self.delegate(&epoch, project_id, label, scopes).await
            }
            Request::Revoke {
                epoch,
                delegation_id,
            } => self.revoke(&epoch, &delegation_id).await,
            Request::DelegationSetup {
                epoch,
                delegation_id,
            } => self.setup(&epoch, &delegation_id),
            Request::Personal { epoch } => self.local(&epoch, private::view),
            Request::SavePersonal {
                epoch,
                project_id,
                task_id,
                expected_version,
                private,
            } => self.local(&epoch, |tx, s| {
                private::save(tx, s, &project_id, &task_id, expected_version, private)
            }),
            Request::MarkPersonal {
                epoch,
                project_id,
                task_id,
                expected_version,
                status,
                request_id,
            } => {
                let _guard = self.updates.lock().await;
                let s = self.session(&epoch)?;
                let q = private::Change {
                    id: request_id,
                    project: project_id,
                    task: task_id,
                    version: expected_version,
                    status,
                    epoch: private::epoch(&s),
                    state: "pending".into(),
                };
                if self.local(&epoch, |tx, s| private::enqueue(tx, s, &q))? {
                    self.deliver(&epoch, &q).await?;
                }
                self.local(&epoch, private::view)
            }
            Request::RetryPersonal {
                epoch,
                project_id,
                task_id,
                request_id,
            } => {
                let _guard = self.updates.lock().await;
                self.retry_personal(&epoch, &project_id, &task_id, &request_id)
                    .await
            }
            Request::DiscardPersonal {
                epoch,
                project_id,
                task_id,
                request_id,
            } => {
                let _guard = self.updates.lock().await;
                self.local(&epoch, |tx, s| {
                    private::discard(tx, s, &project_id, &task_id, &request_id)
                })
            }
            Request::Change { epoch, mut change } => {
                let _guard = self.updates.lock().await;
                personal::public_change(&change)?;
                self.attach(&epoch, &mut change)?;
                let result = self.member(&epoch, "change", Some(&change)).await;
                if result.as_ref().is_err_and(|e| e.code == "forbidden") {
                    // Project edits and changes to someone else's materials can
                    // fail while the member still has team read access.
                    if matches!(
                        change["op"].as_str(),
                        Some(
                            "project_update"
                                | "board_create"
                                | "board_update"
                                | "board_delete"
                                | "phase_create"
                                | "phase_update"
                                | "phase_activate"
                                | "milestone_create"
                                | "milestone_update"
                                | "milestone_finish"
                                | "milestone_reopen"
                                | "material_update"
                                | "workflow_outcome"
                                | "decision_apply"
                        )
                    ) {
                        match self.member(&epoch, "snapshot", None).await {
                            Ok(_) => return result,
                            Err(e) if e.code == "forbidden" => {}
                            Err(e) => return Err(e),
                        }
                    } else {
                        self.forget(&epoch)?;
                    }
                    return Err(err("expired", "当前账号已不能访问团队，请重新核对身份"));
                }
                result
            }
        }
    }
}
