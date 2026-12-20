//! This entry is scoped to the current OS user and local workspace.
//! It never travels in personal sync, reports, exports or backups.
use super::{err, Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const SERVICE: &str = "WorkBench.Team.Device.v1";

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Session {
    pub server: String,
    pub team_id: String,
    pub member_id: String,
    pub epoch: String,
    pub expires_at: String,
    pub token: String,
}

pub(super) struct Vault {
    key: String,
    pub(super) uploads: Vec<super::files::Upload>,
    #[cfg(test)]
    memory: Option<Option<Session>>,
}

fn denied() -> Error {
    err(
        "vault",
        "无法访问系统凭据库。请检查当前系统用户，个人工作仍可继续",
    )
}

impl Vault {
    pub fn system(path: &Path) -> Self {
        let key = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
        Self {
            key,
            uploads: Vec::new(),
            #[cfg(test)]
            memory: None,
        }
    }

    #[cfg(test)]
    pub fn temporary() -> Self {
        Self {
            key: String::new(),
            uploads: Vec::new(),
            memory: Some(None),
        }
    }

    fn entry(&self) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, &self.key).map_err(|_| denied())
    }

    pub fn get(&self) -> Result<Option<Session>> {
        #[cfg(test)]
        if let Some(s) = &self.memory {
            return Ok(s.clone());
        }
        match self.entry()?.get_password() {
            Ok(v) => serde_json::from_str(&v).map(Some).map_err(|_| denied()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(denied()),
        }
    }

    pub fn set(&mut self, session: Option<Session>) -> Result<()> {
        self.uploads.clear();
        if session.is_none() {
            if let Some(prior) = self.get()? {
                super::delegations::close(&prior.epoch)?;
            }
        }
        #[cfg(test)]
        if let Some(stored) = &mut self.memory {
            *stored = session;
            return Ok(());
        }
        let entry = self.entry()?;
        if let Some(session) = session {
            entry
                .set_password(&serde_json::to_string(&session).map_err(|_| denied())?)
                .map_err(|_| denied())
        } else {
            match entry.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(_) => Err(denied()),
            }
        }
    }
}
