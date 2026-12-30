use super::{Candidate, Status};
use anyhow::{ensure, Context, Result};
use reqwest::{header, redirect, Client, Response, Url};
use serde::Deserialize;
use std::time::Duration;

const API: &str =
    "https://api.github.com/repos/Wuzuizuiyan/personal-workbench/releases?per_page=20";
const REPO: &str = "/Wuzuizuiyan/personal-workbench/releases/download";
pub(super) const SUMS: &str = "SHA256SUMS.txt";

#[derive(Clone)]
pub(super) struct Source {
    pub api: Url,
    pub mock: bool,
}

impl Source {
    pub fn current() -> Result<Self> {
        // Never allow a distribution binary to redirect its trust root.
        #[cfg(any(test, debug_assertions))]
        if let Ok(base) = std::env::var("WORKBENCH_UPDATE_API_BASE") {
            if !base.is_empty() {
                return Self::local(&base);
            }
        }
        Ok(Self {
            api: Url::parse(API)?,
            mock: false,
        })
    }

    #[cfg(any(test, debug_assertions))]
    pub fn local(base: &str) -> Result<Self> {
        let mut api = Url::parse(base)?;
        ensure!(
            matches!(api.scheme(), "http" | "https")
                && matches!(api.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
                && api.username().is_empty()
                && api.password().is_none()
                && api.path() == "/"
                && api.query().is_none()
                && api.fragment().is_none(),
            "模拟更新源只接受回环地址和端口"
        );
        api.set_path(Url::parse(API)?.path());
        api.set_query(Some("per_page=20"));
        Ok(Self { api, mock: true })
    }

    fn allowed(&self, url: &Url) -> bool {
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return false;
        }
        if self.mock {
            return url.origin() == self.api.origin();
        }
        url.scheme() == "https"
            && url.port().is_none()
            && matches!(
                url.host_str(),
                Some(
                    "github.com"
                        | "release-assets.githubusercontent.com"
                        | "objects.githubusercontent.com"
                        | "github-releases.githubusercontent.com"
                )
            )
    }

    // Only the repository's canonical browser_download_url is a trust root.
    // Signed CDN URLs are accepted solely as redirects, never from a cached record.
    pub fn asset(&self, raw: &str, tag: &str, name: &str) -> Result<Url> {
        ensure!(valid_name(name), "更新文件名不合法");
        let url = Url::parse(raw).context("更新地址无效")?;
        ensure!(
            self.allowed(&url)
                && (self.mock
                    || (url.host_str() == Some("github.com")
                        && url.query().is_none()
                        && url.path() == format!("{REPO}/{tag}/{name}"))),
            "更新地址不属于同一 GitHub 发布版本"
        );
        Ok(url)
    }

    pub fn client(&self, download: bool) -> Result<Client> {
        let source = self.clone();
        let policy = redirect::Policy::custom(move |attempt| {
            if download && attempt.previous().len() <= 5 && source.allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("拒绝不受信任或过多的更新重定向")
            }
        });
        let mut builder = Client::builder()
            .user_agent(concat!("personal-workbench/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(if download { 180 } else { 12 }))
            .redirect(policy)
            .referer(false);
        if self.mock {
            builder = builder.no_proxy();
        }
        Ok(builder.build()?)
    }

    pub fn request(&self, etag: &str) -> Result<reqwest::RequestBuilder> {
        let mut req = self
            .client(false)?
            .get(self.api.clone())
            .header(header::ACCEPT, "application/vnd.github+json");
        if !etag.is_empty() {
            req = req.header(header::IF_NONE_MATCH, etag);
        }
        Ok(req)
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    name.len() <= 180
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !name.ends_with('.')
        && !name.contains("..")
        && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

pub(super) fn version(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for component in &mut result {
        let s = parts.next()?;
        if (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *component = s.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

pub(super) fn channel(tag: &str) -> Option<(Option<&str>, &str)> {
    let (id, v) = if let Some(v) = tag.strip_prefix('v') {
        (None, v)
    } else {
        let (id, v) = tag.split_once("-v")?;
        if !matches!(id, "workflow" | "retrospective" | "library") {
            return None;
        }
        (Some(id), v)
    };
    version(v)?;
    Some((id, v))
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

pub(super) fn matches_package(id: Option<&str>, v: &str, name: &str, platform: &str) -> bool {
    valid_name(name)
        && match id {
            Some(id) => name == format!("{id}-{v}.zip"),
            None => match platform {
                "windows" => name.ends_with(".exe"),
                "linux" => name.ends_with(".deb"),
                _ => false,
            },
        }
}

fn select(source: &Source, status: &mut Status, releases: Vec<Release>) {
    status.desktop_update = None;
    status.plugin_updates.clear();
    for r in releases {
        if r.draft || r.prerelease {
            continue;
        }
        let Some((id, v)) = channel(&r.tag_name) else {
            continue;
        };
        let Some(current) = status.installed(id) else {
            continue;
        };
        let Some(installed) = version(current) else {
            continue;
        };
        if version(v) <= Some(installed) {
            continue;
        }
        let Some(sums) = r.assets.iter().find(|a| a.name == SUMS) else {
            continue;
        };
        let Some(file) = r
            .assets
            .iter()
            .find(|a| matches_package(id, v, &a.name, &status.platform))
        else {
            continue;
        };
        if source
            .asset(&sums.browser_download_url, &r.tag_name, SUMS)
            .is_err()
            || source
                .asset(&file.browser_download_url, &r.tag_name, &file.name)
                .is_err()
        {
            continue;
        }
        if status
            .find(id)
            .is_some_and(|best| version(&best.version) >= version(v))
        {
            continue;
        }
        let candidate = Candidate {
            plugin_id: id.map(str::to_owned),
            version: v.to_owned(),
            current_version: current.to_owned(),
            notes: r.body.unwrap_or_default(),
            file_name: file.name.clone(),
            file_url: file.browser_download_url.clone(),
            sums_url: sums.browser_download_url.clone(),
        };
        if let Some(id) = id {
            status
                .plugin_updates
                .retain(|p| p.plugin_id.as_deref() != Some(id));
            status.plugin_updates.push(candidate);
        } else {
            status.desktop_update = Some(candidate);
        }
    }
    status
        .plugin_updates
        .sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id));
}

pub(super) async fn bounded(mut response: Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "GitHub 返回 HTTP {}",
        response.status()
    );
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        ensure!(data.len() + chunk.len() <= limit, "更新响应超过大小限制");
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub(super) async fn apply(
    source: &Source,
    status: &mut Status,
    etag: &str,
    response: Response,
) -> Result<String> {
    let received = response
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        ensure!(!etag.is_empty(), "未发送条件请求，无法使用 304 结果");
        return Ok(received.unwrap_or_else(|| etag.to_owned()));
    }
    let data = bounded(response, 4 * 1024 * 1024).await?;
    let releases = serde_json::from_slice(&data).context("无法解析 GitHub 版本列表")?;
    select(source, status, releases);
    Ok(received.unwrap_or_default())
}
