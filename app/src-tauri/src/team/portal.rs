//! Only public client metadata is sent to the desktop. The forum application
//! secret, identity token and grant ID are the responsibility of the LAN service.
use super::{err, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use uuid::Uuid;

pub const CALLBACK: &str = "http://127.0.0.1:48736/workbench-team/callback";

pub fn origin(value: &str, forum: bool) -> Result<String> {
    let denied = || err("address", "请填写团队 HTTPS 地址，只包含协议、主机和端口");
    if value.len() > 400 || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(denied());
    }
    let url = Url::parse(value).map_err(|_| denied())?;
    if url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || value.contains('@')
        || value.contains('\\')
        || url.host_str().is_none()
    {
        return Err(denied());
    }
    // Production requires a trusted origin for both the team and the forum.
    // Only isolated loopback fixtures can use HTTP.
    if url.scheme() != "https" {
        let local = cfg!(test)
            && url
                .host_str()
                .and_then(|s| s.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
                .is_some_and(|n| n.is_loopback());
        if url.scheme() != "http" || !local {
            return Err(if forum {
                err("forum", "请让管理员为论坛配置 HTTPS 地址")
            } else {
                denied()
            });
        }
    }
    Ok(url.origin().ascii_serialization())
}

#[derive(Deserialize, Serialize, PartialEq, Eq, Clone)]
pub struct Info {
    pub team_id: String,
    pub team_name: String,
    pub origin: String,
    pub client_id: String,
    pub redirect_uri: String,
}

impl Info {
    pub fn validate(mut self) -> Result<Self> {
        self.origin = origin(&self.origin, true)?;
        if self.redirect_uri != CALLBACK
            || [&self.client_id, &self.team_id, &self.team_name]
                .into_iter()
                .any(|s| s.trim().is_empty() || s.len() > 400 || s.chars().any(char::is_control))
        {
            return Err(err(
                "forum",
                "团队或论坛登录配置不匹配，请核对应用与回调地址",
            ));
        }
        Ok(self)
    }
}

pub fn nonce() -> String {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn authorize(info: &Info, state: &str, verifier: &str) -> Result<String> {
    let mut url = Url::parse(&info.origin).map_err(|_| err("forum", "无法打开论坛地址"))?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    url.set_path("/oauth/authorize");
    url.query_pairs_mut()
        .append_pair("client_id", &info.client_id)
        .append_pair("redirect_uri", CALLBACK)
        .append_pair("response_type", "code")
        .append_pair("scope", "profile")
        .append_pair("state", state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok(url.into())
}

fn parse(request: &str, expected: &str) -> Option<Result<String>> {
    let (line, headers) = request.split_once("\r\n")?;
    let mut start = line.split(' ');
    let method = start.next()?;
    let target = start.next()?;
    let version = start.next()?;
    if method != "GET"
        || !target.starts_with("/workbench-team/callback?")
        || version != "HTTP/1.1"
        || start.next().is_some()
    {
        return None;
    }
    let hosts: Vec<_> = headers
        .lines()
        .filter_map(|s| s.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
        .collect();
    if hosts.len() != 1 || hosts[0].1.trim() != "127.0.0.1:48736" {
        return None;
    }
    let url = Url::parse(CALLBACK).ok()?.join(target).ok()?;
    let mut code = None;
    let mut state = None;
    let mut rejected = false;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" if code.is_none() => code = Some(v.into_owned()),
            "state" if state.is_none() => state = Some(v.into_owned()),
            "code" | "state" => return None,
            "error" => rejected = true,
            _ => {}
        }
    }
    if state.as_deref() != Some(expected) {
        return None;
    }
    if rejected {
        return Some(Err(err("cancelled", "论坛未授权，本次登录已取消")));
    }
    let token = code.filter(|s| {
        !s.is_empty()
            && s.len() <= 512
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
    })?;
    Some(Ok(token))
}

async fn accept(mut stream: TcpStream, state: &str) -> Option<Result<String>> {
    let mut buf = [0u8; 8192];
    let mut used = 0;
    loop {
        let n = stream.read(&mut buf[used..]).await.ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        if buf[..used].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if used == buf.len() {
            return None;
        }
    }
    let parsed = parse(std::str::from_utf8(&buf[..used]).ok()?, state);
    let (status, text) = match &parsed {
        Some(Ok(_)) => ("200 OK", "已收到论坛授权，请回到个人工作台查看登录结果。"),
        Some(Err(_)) => ("200 OK", "已取消授权，可以关闭此页。"),
        None => ("400 Bad Request", "此链接与当前登录不匹配。"),
    };
    let body = format!("HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{text}", text.len());
    let _ = stream.write_all(body.as_bytes()).await;
    parsed
}

pub async fn listen() -> Result<TcpListener> {
    TcpListener::bind("127.0.0.1:48736")
        .await
        .map_err(|_| err("busy", "本机登录回调正被占用，请先结束其他登录"))
}

pub async fn receive(listener: TcpListener, state: &str) -> Result<String> {
    let failed = || err("callback", "未收到有效的论坛授权，请重新登录");
    timeout(Duration::from_secs(150), async {
        loop {
            let (socket, peer) = listener.accept().await.map_err(|_| failed())?;
            if !peer.ip().is_loopback() {
                continue;
            }
            if let Ok(Some(code)) = timeout(Duration::from_secs(2), accept(socket, state)).await {
                return code;
            }
        }
    })
    .await
    .map_err(|_| failed())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_loopback_authorization_can_complete() {
        let request =
            |target: &str| format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:48736\r\n\r\n");
        let good = request("/workbench-team/callback?code=abc&state=expected");
        assert!(matches!(parse(&good, "expected"), Some(Ok(_))));
        for bad in [
            good.replace("expected", "other"),
            good.replace("expected", "expected&state=expected"),
            good.replace("abc", "abc&code=xyz"),
            good.replace("127.0.0.1", "example.com"),
            good.replace("workbench-team", "other"),
        ] {
            assert!(parse(&bad, "expected").is_none());
        }
        assert!(origin("http://192.168.1.2:9000", false).is_err());
        assert!(origin("http://192.168.1.2:9000", true).is_err());
        assert!(origin("https://bad@team.local", false).is_err());
        assert!(origin("https://team.local/callback", false).is_err());
        assert!(origin("https://team.local:9466", false).is_ok());
    }
}
