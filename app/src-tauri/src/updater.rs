//! GUI only. The reminder tick checks two settings. Network and plugin inspection
//! run only when due or explicitly requested. No DB guard spans a network await.
mod download;
mod releases;
#[cfg(test)]
mod tests;

use crate::{db, domain::settings, mcp::extensions};
use anyhow::{ensure, Context, Result};
use releases::{channel, matches_package, version, Source, SUMS};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use tauri::Emitter;
use tokio::sync::Mutex;

pub use download::Saved;
const AUTO: &str = "update.auto_check";
const LAST: &str = "update.last_checked_at";
const ETAG: &str = "update.etag";
const CACHE: &str = "update.cached_result";
const DESKTOP: &str = env!("CARGO_PKG_VERSION");
static CHECK: Mutex<()> = Mutex::const_new(());
static DOWNLOAD: Mutex<()> = Mutex::const_new(());

#[derive(Serialize, Deserialize, Debug)]
struct Candidate {
    plugin_id: Option<String>,
    current_version: String,
    version: String,
    notes: String,
    file_name: String,
    file_url: String,
    sums_url: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Status {
    auto_check: bool,
    last_checked_at: Option<i64>,
    last_error: Option<String>,
    current_version: String,
    platform: String,
    enabled_plugins: BTreeMap<String, String>,
    desktop_update: Option<Candidate>,
    plugin_updates: Vec<Candidate>,
    source: String,
}

impl Status {
    fn installed(&self, id: Option<&str>) -> Option<&str> {
        match id {
            None => Some(&self.current_version),
            Some(key) => self.enabled_plugins.get(key).map(String::as_str),
        }
    }
    fn find(&self, id: Option<&str>) -> Option<&Candidate> {
        match id {
            None => self.desktop_update.as_ref(),
            Some(_) => self
                .plugin_updates
                .iter()
                .find(|p| p.plugin_id.as_deref() == id),
        }
    }
}

impl Candidate {
    // A restored backup or old cache is data, not permission to choose an
    // arbitrary URL, version, output path or executable.
    fn validate(
        &self,
        source: &Source,
        id: Option<&str>,
        installed: &str,
        platform: &str,
    ) -> Result<(reqwest::Url, reqwest::Url)> {
        let v = &self.version;
        let tag = id.map_or_else(|| format!("v{v}"), |id| format!("{id}-v{v}"));
        ensure!(
            channel(&tag) == Some((id, v.as_str()))
                && self.plugin_id.as_deref() == id
                && installed == self.current_version
                && version(installed).is_some()
                && version(v) > version(installed)
                && matches_package(id, v, &self.file_name, platform),
            "更新版本已变化，请重新检查"
        );
        Ok((
            source.asset(&self.sums_url, &tag, SUMS)?,
            source.asset(&self.file_url, &tag, &self.file_name)?,
        ))
    }
}

fn auto(conn: &Connection) -> Result<bool> {
    Ok(settings::get(conn, AUTO)?
        .is_none_or(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true")))
}
fn last(conn: &Connection) -> Result<Option<i64>> {
    Ok(settings::get(conn, LAST)?.and_then(|v| v.parse().ok()))
}

pub(crate) fn due(conn: &Connection, now: i64) -> Result<bool> {
    Ok(auto(conn)? && last(conn)?.is_none_or(|t| now.saturating_sub(t) >= 86400))
}

fn load(conn: &Connection, path: &Path, source: &Source) -> Result<(Status, String)> {
    let enabled = extensions::enabled_versions(conn, path);
    let cache = settings::get(conn, CACHE)?
        .and_then(|s| serde_json::from_str::<Status>(&s).ok())
        .filter(|s| s.source == source.api.as_str() && s.platform == std::env::consts::OS);
    let mut etag = String::new();
    let mut status = cache.unwrap_or_else(|| Status {
        auto_check: true,
        last_checked_at: None,
        last_error: None,
        current_version: String::new(),
        enabled_plugins: BTreeMap::new(),
        platform: std::env::consts::OS.into(),
        source: source.api.to_string(),
        desktop_update: None,
        plugin_updates: vec![],
    });
    // A 304 is only useful for the exact inventory used to filter the response.
    if status.current_version == DESKTOP && status.enabled_plugins == enabled {
        etag = settings::get(conn, ETAG)?.unwrap_or_default();
    }
    status.auto_check = auto(conn)?;
    status.last_checked_at = last(conn)?;
    status.current_version = DESKTOP.into();
    status.enabled_plugins = enabled;
    let platform = &status.platform;
    let before = status.plugin_updates.len();
    status.plugin_updates.retain(|p| {
        p.plugin_id
            .as_ref()
            .and_then(|id| status.enabled_plugins.get(id))
            .is_some_and(|v| {
                p.validate(source, p.plugin_id.as_deref(), v, platform)
                    .is_ok()
            })
    });
    if before != status.plugin_updates.len() {
        etag.clear();
    }
    if status
        .desktop_update
        .as_ref()
        .is_some_and(|p| p.validate(source, None, DESKTOP, platform).is_err())
    {
        status.desktop_update = None;
        etag.clear();
    }
    Ok((status, etag))
}

fn save(conn: &Connection, status: &mut Status, etag: &str, now: i64) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    status.auto_check = auto(&tx)?;
    status.last_checked_at = Some(now);
    settings::set_internal(&tx, LAST, &now.to_string())?;
    settings::set_internal(&tx, ETAG, etag)?;
    settings::set_internal(&tx, CACHE, &serde_json::to_string(status)?)?;
    tx.commit()?;
    Ok(())
}

pub(crate) async fn status(path: PathBuf, enabled: Option<bool>) -> Result<Status> {
    tokio::task::spawn_blocking(move || {
        let conn = db::connect(&path)?;
        if let Some(on) = enabled {
            settings::set(&conn, AUTO, if on { "true" } else { "false" })?;
        }
        Ok(load(&conn, &path, &Source::current()?)?.0)
    })
    .await?
}

pub(crate) async fn check(
    app: &tauri::AppHandle,
    path: PathBuf,
    manual: bool,
) -> Result<Option<Status>> {
    let result = refresh(path, manual).await?;
    if result.is_some() {
        let _ = app.emit("workbench:updates", ());
    }
    Ok(result)
}

async fn refresh(path: PathBuf, manual: bool) -> Result<Option<Status>> {
    let Ok(_guard) = CHECK.try_lock() else {
        ensure!(!manual, "正在检查更新，请稍后查看");
        return Ok(None);
    };
    let source = Source::current()?;
    let input = source.clone();
    let db_path = path.clone();
    let pending = tokio::task::spawn_blocking(move || -> Result<_> {
        let conn = db::connect(&db_path)?;
        if !manual && !due(&conn, chrono::Utc::now().timestamp())? {
            return Ok(None);
        }
        Ok(Some(load(&conn, &db_path, &input)?))
    })
    .await??;
    let Some((mut status, mut etag)) = pending else {
        return Ok(None);
    };
    let result = async {
        let response = source
            .request(&etag)?
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        releases::apply(&source, &mut status, &etag, response).await
    }
    .await;
    match result {
        Ok(next) => {
            status.last_error = None;
            etag = next;
        }
        Err(e) => status.last_error = Some(format!("检查更新失败，保留上次结果。{e}")),
    }
    // Failures count as attempts too. Manual checks bypass the time limit.
    let status = tokio::task::spawn_blocking(move || -> Result<_> {
        let conn = db::connect(&path)?;
        save(&conn, &mut status, &etag, chrono::Utc::now().timestamp())?;
        Ok(status)
    })
    .await??;
    Ok(Some(status))
}

pub(crate) async fn download(
    path: PathBuf,
    plugin_id: Option<String>,
    expected: String,
    file_name: String,
) -> Result<Saved> {
    let _guard = DOWNLOAD
        .try_lock()
        .map_err(|_| anyhow::anyhow!("正在下载更新，请稍后重试"))?;
    let source = Source::current()?;
    let status = status(path, None).await?;
    let id = plugin_id.as_deref();
    let update = status.find(id).context("没有可下载的更新，请重新检查")?;
    ensure!(
        update.version == expected && update.file_name == file_name,
        "待下载的版本已变化，请重新确认"
    );
    let installed = status.installed(id).context("请先核对本机启用版本")?;
    let (sums, file) = update.validate(&source, id, installed, std::env::consts::OS)?;
    download::fetch(&source, update, sums, file).await
}
