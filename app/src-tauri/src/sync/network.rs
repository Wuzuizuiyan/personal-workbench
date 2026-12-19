//! The device credential never enters SQLite or a report. The non-secret endpoint
//! and CA are bound to that credential, so editing a sidecar cannot redirect uploads.
use super::{engine::fingerprint, records::*};
#[cfg(test)]
use crate::domain::secrets::SecretStore;
use crate::{db, domain::secrets};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug)]
pub struct Attention(pub &'static str);
impl std::fmt::Display for Attention {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Attention {}

pub fn check_zone() -> Result<()> {
    if chrono::Local::now().offset().local_minus_utc() != 8 * 3600 {
        return Err(Attention("此工作空间使用北京时间，请核对系统时区后重试").into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Profile {
    address: String,
    ca: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    address: String,
    ca: String,
    code: String,
}

fn normalized(input: &str) -> Result<String> {
    let url = reqwest::Url::parse(input.trim())
        .map_err(|_| anyhow::anyhow!("请填写有效的 HTTPS 地址"))?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "只接受 HTTPS 服务地址及端口"
    );
    Ok(url.origin().ascii_serialization())
}
fn path(db: &Path, b: &Binding) -> Result<PathBuf> {
    let id = uuid::Uuid::parse_str(&b.device)?;
    Ok(db.with_extension(format!("sync-{id}.json")))
}
fn key(db: &Path, b: &Binding) -> Result<String> {
    Ok(format!(
        "sync:{}",
        fingerprint(&(db.canonicalize()?, &b.workspace, &b.epoch, &b.device))?
    ))
}
pub fn identity(db: &Path, b: &Binding) -> Result<(String, String)> {
    let p: Profile = serde_json::from_slice(&fs::read(path(db, b)?)?)?;
    Ok((normalized(&p.address)?, p.name))
}
pub fn forget(db: &Path, b: &Binding) -> Result<()> {
    secrets::store().delete(&key(db, b)?)?;
    let f = path(db, b)?;
    if f.is_file() {
        fs::remove_file(f)?;
    }
    Ok(())
}
pub struct Remote {
    client: reqwest::Client,
    rt: tokio::runtime::Runtime,
    secret: String,
    profile: Profile,
}

impl Remote {
    fn new(profile: Profile, secret: String) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(45));
        if !profile.ca.is_empty() {
            let ca =
                reqwest::Certificate::from_pem(profile.ca.as_bytes()).context("配对证书无效")?;
            builder = builder.tls_certs_only([ca]);
        }
        let client = builder.build().context("无法初始化安全连接")?;
        Ok(Self {
            client,
            rt,
            secret,
            profile,
        })
    }
    pub fn load(db: &Path, b: &Binding) -> Result<Self> {
        let profile: Profile = serde_json::from_slice(
            &fs::read(path(db, b)?).context("本机连接资料不可用，请重新配对")?,
        )?;
        let credential = secrets::store()
            .get(&key(db, b)?)?
            .context("未找到此设备凭据，请重新配对")?;
        let (secret, bound) = credential.split_once('.').context("设备凭据错误")?;
        ensure!(
            bound == fingerprint(&profile)? && profile.address == normalized(&profile.address)?,
            "连接地址或证书已变化，请重新配对"
        );
        Self::new(profile, secret.into())
    }
    fn post(&self, route: &str, auth: &str, payload: Value) -> Result<Value> {
        let bytes = serde_json::to_vec(&payload)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "同步数据超出单次传输上限，已保留本机数据"
        );
        self.rt.block_on(async {
            let mut response = self
                .client
                .post(format!("{}/v1/{route}", self.profile.address))
                .bearer_auth(auth)
                .header("content-type", "application/json")
                .body(bytes)
                .send()
                .await
                .map_err(|e| {
                    anyhow::anyhow!(
                        "连接失败，请检查网络、服务器地址和证书（{}）",
                        if e.is_timeout() {
                            "超时"
                        } else {
                            "未建立安全连接"
                        }
                    )
                })?;
            let status = response.status();
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(Attention("授权已失效或配对码无效，请重新配对").into());
            }
            if status.as_u16() == 422 {
                return Err(Attention(
                    "服务器未接受这批变更，请核对字段、关联与协议版本。数据已保留",
                )
                .into());
            }
            ensure!(
                status.is_success() || status.as_u16() == 409,
                "服务器暂不可用（{}）",
                status.as_u16()
            );
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.context("接收中断，稍后重试")? {
                ensure!(body.len() + chunk.len() <= MAX_BYTES, "服务器响应过大");
                body.extend_from_slice(&chunk);
            }
            let result: Value = serde_json::from_slice(&body).context("服务器返回格式不正确")?;
            ensure!(result.is_object(), "服务器响应无效");
            if result["error"] == "wrong_space" {
                return Err(Attention("工作空间或代次已变更，请重新核对并配对").into());
            }
            ensure!(
                status.is_success()
                    || matches!(result["error"].as_str(), Some("stale" | "recheck")),
                "同步请求被拒绝"
            );
            Ok(result)
        })
    }
    pub fn call(&self, b: &Binding, route: &str, data: Value) -> Result<Value> {
        self.post(route,&self.secret,json!({"version":VERSION,"workspace":b.workspace,"epoch":b.epoch,"device":b.device,"data":data}))
    }
}

pub fn pair(db_path: &Path, address: &str, ticket: &str, name: &str) -> Result<Binding> {
    check_zone()?;
    let address = normalized(address)?;
    let ticket = ticket.trim();
    ensure!(ticket.len() <= 32768, "配对信息过长");
    let (ca, code) = if let Some(s) = ticket.strip_prefix("WB1.") {
        let info: Ticket =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(s).context("配对信息无效")?)
                .context("配对信息格式错误")?;
        ensure!(
            normalized(&info.address)? == address,
            "地址与配对凭据不匹配"
        );
        (info.ca, info.code)
    } else {
        (String::new(), ticket.to_owned())
    };
    ensure!(
        code.len() == 64 && code.bytes().all(|b| b.is_ascii_hexdigit()),
        "配对码格式错误"
    );
    ensure!(
        !name.trim().is_empty() && name.chars().count() <= 64,
        "请填写设备名称（最多 64 字）"
    );
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let remote = Remote::new(
        Profile {
            address,
            ca,
            name: name.trim().to_owned(),
        },
        secret,
    )?;
    let device = db::new_id();
    let res = remote.post(
        "pair",
        &code,
        json!({"version":VERSION,"name":name,"secret":remote.secret,"device":device}),
    )?;
    ensure!(
        res["zone"] == "Asia/Shanghai" && res["device"] == device,
        "服务端响应与配对设备不符"
    );
    let space: Binding = serde_json::from_value(res["space"].clone())?;
    let binding = Binding {
        workspace: space.workspace,
        epoch: space.epoch,
        device,
        phase: "preview".into(),
        cursor: 0,
    };
    let store = || -> Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path(db_path, &binding)?)?;
        f.write_all(&serde_json::to_vec(&remote.profile)?)?;
        f.sync_all()?;
        secrets::store().set(
            &key(db_path, &binding)?,
            &format!("{}.{}", remote.secret, fingerprint(&remote.profile)?),
        )?;
        let c = db::connect(db_path)?;
        c.execute("INSERT INTO sync_state(id,workspace,epoch,device,phase,capture) VALUES(1,?1,?2,?3,'preview',0)",
            rusqlite::params![binding.workspace,binding.epoch,binding.device])?;
        Ok(())
    };
    if let Err(e) = store() {
        let _ = remote.call(&binding, "unpair", Value::Null);
        let _ = forget(db_path, &binding);
        return Err(e);
    }
    Ok(binding)
}
