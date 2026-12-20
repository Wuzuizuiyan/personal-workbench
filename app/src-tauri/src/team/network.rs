use super::{err, Error, Result};
use reqwest::{Client as HttpClient, StatusCode};
use serde_json::Value;
use std::time::Duration;

fn offline() -> Error {
    err("offline", "未能连接团队服务，请核对局域网、地址和证书")
}

pub(super) fn network() -> Result<HttpClient> {
    HttpClient::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|_| offline())
}

pub(super) async fn send(
    server: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Result<Value> {
    // Neither the browser nor a plugin chooses the HTTP method or API path.
    let url = format!("{server}/v1/{path}");
    let network = network()?;
    let mut req = if let Some(data) = body {
        network.post(url).json(data)
    } else {
        network.get(url)
    };
    if let Some(token) = token {
        req = req.bearer_auth(token);
    }
    let mut response = req.send().await.map_err(|_| offline())?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| offline())? {
        if bytes.len() + part.len() > 12 * 1024 * 1024 {
            return Err(err("large", "团队内容过大，未载入，请联系服务管理员"));
        }
        bytes.extend_from_slice(&part);
    }
    if !status.is_success() {
        return Err(match status {
            StatusCode::UNAUTHORIZED => err("expired", "授权已失效，请重新登录论坛"),
            StatusCode::FORBIDDEN => {
                err("forbidden", "本次操作未获授权，请核对团队身份与项目负责人")
            }
            StatusCode::CONFLICT => err("conflict", "另一位成员已更新，请核对最新归属和进度"),
            StatusCode::PAYLOAD_TOO_LARGE => err("large", "附件不能超过 4 MiB，请另选文件"),
            StatusCode::SERVICE_UNAVAILABLE
                if serde_json::from_slice::<Value>(&bytes)
                    .is_ok_and(|v| v["code"] == "integrity") =>
            {
                err("integrity", "附件内容校验失败，请联系发布人核对版本")
            }
            StatusCode::NOT_FOUND => err("missing", "找不到对应的团队资料，请刷新项目"),
            StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                if path == "login" {
                    err("signin", "论坛未完成授权，请重新登录")
                } else {
                    err("input", "未能保存，请检查必填项、日期和前置工作")
                }
            }
            StatusCode::SERVICE_UNAVAILABLE => {
                err("unavailable", "暂时无法核对论坛身份，请稍后重试")
            }
            _ if status.is_server_error() => offline(),
            _ => err("response", "团队服务未接受请求，请核对服务地址和版本"),
        });
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| err("response", "团队服务返回的资料不完整，请核对服务地址"))
}
