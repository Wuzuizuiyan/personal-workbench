//! HTTP 适配器（BYOK 内嵌模型直连，第 1 步 S1）：OpenAI 兼容 `POST {base_url}/chat/completions`。
//!
//! 范围（S1 切片）：**只实现 chat 通道**；`dispatch/poll/fetch_result` 一律返回不可重试的
//! config 错误——第 1 步不开任务通道（任务通道/远端取消留后续步，设计文档 §5.3 预留面）。
//!
//! config_json 键（全部非敏感，roster 一行一份）：
//! | 键 | 必填 | 说明 |
//! |---|---|---|
//! | `base_url` | 是 | 服务根地址（含版本段，如 `https://api.openai.com/v1`）；仅 https，或明文 http 仅限本机端点（localhost / 127.0.0.1 / [::1]，设计约定） |
//! | `model` | 是 | 模型名（请求体 `model`） |
//! | `api_key_ref` | 二选一 | 密钥引用串 `keyring:<agent_id>:<key_name>`（契约主干；S2 起真读 OS 凭据管理器） |
//! | `api_key_env` | 二选一 | 环境变量名（兜底来源；ref 优先、env 兜底） |
//! | `role` | 可选 | 作 system 消息放 messages 首部（临时方案，待拍板项 6） |
//! | `timeout_secs` | 可选 | 默认 120（hub 侧另有 deadline 兜底；两者同值时 hub 先到点） |
//! | `max_attempts` | 可选 | 由 hub（调度循环）消费，适配器不读 |
//!
//! 安全边界（§9）：密钥只在请求头出现，**永不落库/落日志**——错误文本经 [`redact`]
//! 脱敏（密钥字面量 + `sk-` 形态兜底）后才交给 hub 写入 `messages.error`。
//! 密钥解析顺序：`api_key_ref` 优先（S2 落地：读 keyring，取不到 → 不可重试错误并写明
//! 缺哪个 account，**不静默回落**到环境变量），`api_key_env` 为兜底；两者都无 → 清晰
//! config 错误。keyring 命名规范（service/account）见 `domain::secrets` 模块头。

use super::{
    AdapterConfig, AgentAdapter, AgentCard, ChatEnvelope, ChatReply, HarnessError, RunState,
    TaskEnvelope, TaskHandle,
};
use crate::domain::secrets::SERVICE;
// `store()` 在 cfg(test) 下返回内存假实现（具体类型），取密钥方法要把 trait 带进作用域；
// 生产路径的返回类型本身是 `dyn SecretStore`，无需该导入（故仅测试期引入，防 unused 警告）。
#[cfg(test)]
use crate::domain::secrets::SecretStore as _;
use serde::Deserialize;
use std::time::Duration;

/// chat 默认超时（config `timeout_secs` 缺省值；与 V5 §11.1 chat 通道口径一致）。
const DEFAULT_CHAT_TIMEOUT_SECS: u64 = 120;
/// 错误信息里附带的响应体片段上限（服务端长文本不回填全文）。
const BODY_SNIPPET_CHARS: usize = 500;
/// `api_key_ref` 契约前缀（`keyring:<agent_id>:api_key`）。
const KEYRING_REF_PREFIX: &str = "keyring:";

/// 解析后的 HTTP 适配器配置（roster config_json 的一层投影）。
#[derive(Debug, Clone)]
struct ApiConfig {
    base_url: String,
    model: String,
    api_key_ref: Option<String>,
    api_key_env: Option<String>,
    role: Option<String>,
    timeout_secs: u64,
}

fn opt_str(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(Into::into)
}

fn required_str(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<String, HarnessError> {
    opt_str(obj, key).ok_or_else(|| {
        HarnessError::config(format!("config_json 缺少必填键 {key}（非空字符串）"))
    })
}

/// 明文 http 放行的本机端点：localhost / 127.0.0.1 / ::1
/// （`Url::host_str` 对 IPv6 带方括号）。与前端 agent.js `LOCAL_HTTP_HOSTS` 同口径。
fn is_local_http_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

impl ApiConfig {
    fn parse(cfg: &AdapterConfig) -> Result<Self, HarnessError> {
        let obj = cfg
            .as_object()
            .ok_or_else(|| HarnessError::config("config_json 必须是 JSON 对象"))?;
        let base_url = required_str(obj, "base_url")?;
        let model = required_str(obj, "model")?;
        // base_url 形态校验：绝对 URL + 网络面严口径（设计约定，
        // 与前端 agent.js LOCAL_HTTP_HOSTS 两端拉齐）：仅 https，或明文 http 仅限本机端点
        // （localhost / 127.0.0.1 / [::1]）——密钥语境下明文出网一律拒绝
        let url = reqwest::Url::parse(&base_url)
            .map_err(|e| HarnessError::config(format!("base_url 不是合法 URL（{base_url}）：{e}")))?;
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err(HarnessError::config(format!(
                "base_url 只支持 http/https（当前 {}）",
                url.scheme()
            )));
        }
        let host = url.host_str().unwrap_or_default();
        if host.is_empty() {
            return Err(HarnessError::config(format!("base_url 缺少主机名：{base_url}")));
        }
        if url.scheme() == "http" && !is_local_http_host(host) {
            return Err(HarnessError::config(format!(
                "明文 http 只放行本机端点（localhost / 127.0.0.1 / [::1]）：{host} 请改用 https"
            )));
        }
        if url.path().trim_end_matches('/').ends_with("/chat/completions") {
            return Err(HarnessError::config(
                "base_url 应填服务根地址（如 https://api.openai.com/v1），\
                 不要带 /chat/completions（适配器自行拼接）",
            ));
        }
        let timeout_secs = obj
            .get("timeout_secs")
            .and_then(serde_json::Value::as_u64)
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_CHAT_TIMEOUT_SECS);
        Ok(ApiConfig {
            base_url: base_url.trim_end_matches('/').to_string(),
            model,
            api_key_ref: opt_str(obj, "api_key_ref"),
            api_key_env: opt_str(obj, "api_key_env"),
            role: opt_str(obj, "role"),
            timeout_secs,
        })
    }

    /// 端点：`{base_url}/chat/completions`（base_url 的结尾斜杠在 parse 已归一）。
    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    /// 密钥解析（顺序：`api_key_ref` → `api_key_env`）。
    /// ref 形态不合法或取自 keyring 失败 → 显式报不可重试错误；不静默回落到 env，
    /// 防「配了 keyring 却实际走环境变量」的静默分歧。
    fn resolve_api_key(&self) -> Result<String, HarnessError> {
        if let Some(r) = &self.api_key_ref {
            let (agent_id, key_name) = parse_keyring_ref(r)?;
            let found =
                crate::domain::secrets::store().get(&crate::domain::secrets::account_of(&agent_id, &key_name));
            return match found {
                Ok(Some(k)) => Ok(k),
                Ok(None) => Err(HarnessError::config(format!(
                    "OS 凭据管理器中没有密钥（service={SERVICE}，account={agent_id}:{key_name}）；\
                     请在 agent 视图为该 agent 设置 API 密钥"
                ))),
                Err(e) => Err(HarnessError::config(format!("{e:#}"))),
            };
        }
        let Some(env_name) = &self.api_key_env else {
            return Err(HarnessError::config(
                "缺少 API 密钥来源：config_json 需配置 api_key_ref（keyring:<agent_id>:api_key）\
                 或 api_key_env（环境变量名）",
            ));
        };
        match std::env::var(env_name) {
            Ok(v) if !v.trim().is_empty() => Ok(v.trim().to_string()),
            Ok(_) => Err(HarnessError::config(format!("环境变量 {env_name} 为空"))),
            Err(_) => Err(HarnessError::config(format!("环境变量 {env_name} 未设置"))),
        }
    }

    /// 请求体：OpenAI chat.completions 形态；`role` 配置作 system 消息放首部，
    /// 历史 role 直映射（hub 组装的历史只有 user/assistant）。
    fn request_body(&self, envelope: &ChatEnvelope) -> serde_json::Value {
        let mut messages: Vec<serde_json::Value> = Vec::with_capacity(envelope.messages.len() + 1);
        if let Some(role) = &self.role {
            messages.push(serde_json::json!({"role": "system", "content": role}));
        }
        messages.extend(
            envelope
                .messages
                .iter()
                .map(|m| serde_json::json!({"role": m.role, "content": m.content})),
        );
        serde_json::json!({"model": self.model, "messages": messages, "stream": false})
    }
}

/// HTTP 状态码 → 失败分类（接 §6.3 重试闸）：
/// - 400/401/403/404 等确定性失败（入参、鉴权、模型名）→ 不可重试；
/// - 429 限流 / 408 请求超时 / 5xx 服务端错误 → 可重试。
fn status_error(status: u16, detail: &str) -> HarnessError {
    let retryable = matches!(status, 408 | 429) || (500..600).contains(&status);
    let msg = format!("模型服务返回 HTTP {status}：{detail}");
    if retryable {
        HarnessError::retryable(msg)
    } else {
        HarnessError::permanent(msg)
    }
}

/// 响应体片段（截断，供错误文本引用）。
fn snippet(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() {
        return "（空响应体）".into();
    }
    t.chars().take(BODY_SNIPPET_CHARS).collect()
}

/// 落库前脱敏：先消字面量密钥，再按常见密钥前缀扫一遍（服务端 401 常回显密钥：
/// `Incorrect API key provided: sk-...`——用户把密钥写进别处也能兜住）。
fn redact(text: &str, secret: Option<&str>) -> String {
    let mut out = text.to_string();
    if let Some(s) = secret.filter(|s| !s.is_empty()) {
        out = out.replace(s, "[redacted]");
    }
    redact_prefixed_tokens(&out, "sk-")
}

/// 把 `sk-` 起头的连续 token（字母数字/`-`/`_`，长度 > 前缀+8）替换为 [redacted]。
fn redact_prefixed_tokens(text: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(prefix) {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(tail.len());
        let token = &tail[..end];
        if token.len() > prefix.len() + 8 {
            out.push_str("[redacted]");
        } else {
            out.push_str(token);
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// OpenAI chat.completions 响应（只取首条 choice 的文本）。
#[derive(Deserialize)]
struct ChatCompletion {
    #[serde(default)]
    choices: Vec<ApiChoice>,
}

#[derive(Deserialize)]
struct ApiChoice {
    message: ApiMessage,
}

#[derive(Deserialize)]
struct ApiMessage {
    #[serde(default)]
    content: Option<String>,
}

fn parse_reply(text: &str) -> Result<ChatReply, HarnessError> {
    let parsed: ChatCompletion = serde_json::from_str(text).map_err(|e| {
        HarnessError::permanent(format!(
            "响应不是合法的 OpenAI chat.completions JSON：{e}；正文片段: {}",
            snippet(text)
        ))
    })?;
    let Some(first) = parsed.choices.into_iter().next() else {
        return Err(HarnessError::permanent(format!(
            "响应 choices 为空；正文片段: {}",
            snippet(text)
        )));
    };
    let content = first.message.content.unwrap_or_default();
    if content.trim().is_empty() {
        return Err(HarnessError::permanent(
            "响应 message.content 为空（第 1 步只支持纯文本回复）",
        ));
    }
    Ok(ChatReply { text: content })
}

/// 解析 `api_key_ref`（契约形态 `keyring:<agent_id>:<key_name>`）→ (agent_id, key_name)。
/// S2 起 ref 是 keyring 读取的唯一定位依据（service 由 `domain::secrets` 固定）。
fn parse_keyring_ref(r: &str) -> Result<(String, String), HarnessError> {
    let Some(rest) = r.strip_prefix(KEYRING_REF_PREFIX) else {
        return Err(HarnessError::config(format!(
            "api_key_ref 形态不合法（应为 {KEYRING_REF_PREFIX}<agent_id>:<key_name>，如 \
             {KEYRING_REF_PREFIX}abc123:api_key）"
        )));
    };
    match rest.split_once(':') {
        Some((agent_id, key_name)) if !agent_id.is_empty() && !key_name.is_empty() => {
            Ok((agent_id.to_string(), key_name.to_string()))
        }
        _ => Err(HarnessError::config(format!(
            "api_key_ref 缺少 agent_id 或 key_name（应为 {KEYRING_REF_PREFIX}<agent_id>:<key_name>）"
        ))),
    }
}

/// HTTP 适配器：每个 roster kind=`http` 一行共用本实例（无内部状态，配置逐调用下发）。
pub struct HttpAdapter;

impl HttpAdapter {
    pub fn new() -> Self {
        HttpAdapter
    }
}

impl Default for HttpAdapter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl AgentAdapter for HttpAdapter {
    fn kind(&self) -> &'static str {
        "http"
    }

    /// 静态卡片（config 投影，不发网络请求）。
    async fn card(&self, cfg: &AdapterConfig) -> Result<AgentCard, HarnessError> {
        let c = ApiConfig::parse(cfg)?;
        Ok(AgentCard {
            name: c.model.clone(),
            description: format!(
                "HTTP 直连模型（OpenAI 兼容 chat.completions，{}）",
                c.base_url
            ),
            capabilities: vec!["text-in".into(), "text-out".into()],
            url: Some(c.endpoint()),
        })
    }

    /// S1 不开任务通道：任务类方法一律不可重试（重跑同样失败）。
    async fn dispatch(
        &self,
        _cfg: &AdapterConfig,
        _task: &TaskEnvelope,
    ) -> Result<TaskHandle, HarnessError> {
        Err(HarnessError::config(
            "http 适配器第 1 步只开 chat 通道（dispatch 未实现）",
        ))
    }

    async fn poll(
        &self,
        _cfg: &AdapterConfig,
        _handle: &TaskHandle,
    ) -> Result<RunState, HarnessError> {
        Err(HarnessError::config(
            "http 适配器第 1 步只开 chat 通道（poll 未实现）",
        ))
    }

    async fn fetch_result(
        &self,
        _cfg: &AdapterConfig,
        _handle: &TaskHandle,
    ) -> Result<String, HarnessError> {
        Err(HarnessError::config(
            "http 适配器第 1 步只开 chat 通道（fetch_result 未实现）",
        ))
    }

    /// 会话通道 = 单发同步调用（出队/超时/重试由调度循环包裹，纪律同 §5.1）：
    /// 全量历史映射为 OpenAI messages（role 直映射 + 可选 system 首部）→ 一次性请求 → 首条文本。
    async fn chat(
        &self,
        cfg: &AdapterConfig,
        envelope: &ChatEnvelope,
    ) -> Result<ChatReply, HarnessError> {
        let c = ApiConfig::parse(cfg)?;
        let api_key = c.resolve_api_key()?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(c.timeout_secs))
            .build()
            .map_err(|e| HarnessError::config(format!("HTTP 客户端构建失败：{e}")))?;
        let url = c.endpoint();
        // 网络类错误（连接失败/DNS/TLS/传输中断/超时）＝瞬时，交重试闸
        let resp = client
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {api_key}"))
            .json(&c.request_body(envelope))
            .send()
            .await
            .map_err(|e| {
                HarnessError::retryable(format!(
                    "请求 {url} 失败（网络错误）：{}",
                    redact(&e.to_string(), Some(&api_key))
                ))
            })?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| {
            HarnessError::retryable(format!(
                "读取响应体失败：{}",
                redact(&e.to_string(), Some(&api_key))
            ))
        })?;
        if !(200..300).contains(&status) {
            return Err(status_error(status, &redact(&snippet(&text), Some(&api_key))));
        }
        parse_reply(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ChatMessage;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    /// 假端点收到的一条请求（断言用）。
    struct RawRequest {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl RawRequest {
        fn header(&self, name: &str) -> Option<String> {
            self.headers
                .iter()
                .find(|(k, _)| k == &name.to_ascii_lowercase())
                .map(|(_, v)| v.clone())
        }
        fn json(&self) -> serde_json::Value {
            serde_json::from_str(&self.body).expect("请求体应是 JSON")
        }
    }

    /// 读一条完整 HTTP/1.1 请求：header 读到 CRLFCRLF，body 按 Content-Length 补齐。
    async fn read_request(stream: &mut TcpStream) -> RawRequest {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 1024];
        let head_end = loop {
            let n = stream.read(&mut chunk).await.expect("读请求头失败");
            assert!(n > 0, "连接在读到请求头前关闭");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let content_length = head
            .lines()
            .find_map(|l| {
                let lower = l.to_ascii_lowercase();
                lower.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))
            })
            .unwrap_or(0);
        while buf.len() < head_end + content_length {
            let n = stream.read(&mut chunk).await.expect("读请求体失败");
            assert!(n > 0, "连接在读到完整请求体前关闭");
            buf.extend_from_slice(&chunk[..n]);
        }
        let mut lines = head.lines();
        let mut start = lines.next().unwrap_or_default().split_whitespace();
        let method = start.next().unwrap_or_default().to_string();
        let path = start.next().unwrap_or_default().to_string();
        let headers = lines
            .take_while(|l| !l.trim().is_empty())
            .filter_map(|l| {
                l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
            })
            .collect();
        RawRequest {
            method,
            path,
            headers,
            body: String::from_utf8_lossy(&buf[head_end..head_end + content_length]).to_string(),
        }
    }

    /// 假端点：按序服务 responses（每连接一条，响应带 Connection: close）——
    /// 返回 base_url 与「全部服务完后可取请求记录」的 JoinHandle。
    async fn spawn_fake_endpoint(
        responses: Vec<(u16, &'static str)>,
    ) -> (String, tokio::task::JoinHandle<Vec<RawRequest>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("绑定假端点失败");
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().await.expect("接受连接失败");
                seen.push(read_request(&mut stream).await);
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await.expect("写响应失败");
                stream.shutdown().await.ok();
            }
            seen
        });
        (format!("http://{addr}"), server)
    }

    /// 测试配置：假端点 + 环境变量供 key（S1 唯一可用来源）。
    fn env_cfg(base_url: &str, env_name: &str, extra: &[(&str, serde_json::Value)]) -> AdapterConfig {
        let mut cfg = serde_json::json!({
            "base_url": base_url,
            "model": "test-model",
            "api_key_env": env_name,
        });
        for (k, v) in extra {
            cfg[k] = v.clone();
        }
        cfg
    }

    fn envelope(messages: Vec<(&str, &str)>) -> ChatEnvelope {
        ChatEnvelope {
            session_id: "sess-1".into(),
            messages: messages
                .into_iter()
                .map(|(role, content)| ChatMessage { role: role.into(), content: content.into() })
                .collect(),
            timeout_secs: 30,
        }
    }

    async fn server_requests(server: tokio::task::JoinHandle<Vec<RawRequest>>) -> Vec<RawRequest> {
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("假端点应在超时前结束")
            .expect("假端点任务 panic")
    }

    fn messages_of(body: &serde_json::Value) -> Vec<(String, String)> {
        body["messages"]
            .as_array()
            .expect("messages 应是数组")
            .iter()
            .map(|m| {
                (
                    m["role"].as_str().expect("role 是字符串").to_string(),
                    m["content"].as_str().expect("content 是字符串").to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn kind_is_http() {
        assert_eq!(HttpAdapter::new().kind(), "http");
    }

    /// 请求形态全断言：method/path/Authorization/body（system 首部 + 历史顺序）+ 200 解析文本。
    #[tokio::test]
    async fn chat_posts_openai_request_and_parses_reply() {
        let (base, server) = spawn_fake_endpoint(vec![(
            200,
            r#"{"choices":[{"message":{"role":"assistant","content":"你好，这是回复"}}]}"#,
        )])
        .await;
        std::env::set_var("WB_TEST_HTTP_KEY_HAPPY", "sk-happy-0123456789");
        let cfg = env_cfg(
            &format!("{base}/v1"),
            "WB_TEST_HTTP_KEY_HAPPY",
            &[("role", serde_json::json!("你是工作台助手，回答简短。"))],
        );
        let env = envelope(vec![
            ("user", "第一问"),
            ("assistant", "第一答"),
            ("user", "第二问"),
        ]);

        let reply = HttpAdapter::new().chat(&cfg, &env).await.unwrap();
        assert_eq!(reply.text, "你好，这是回复");

        let seen = server_requests(server).await;
        assert_eq!(seen.len(), 1);
        let req = &seen[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/v1/chat/completions");
        assert_eq!(
            req.header("authorization").as_deref(),
            Some("Bearer sk-happy-0123456789")
        );
        let body = req.json();
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], false);
        assert_eq!(
            messages_of(&body),
            vec![
                ("system".to_string(), "你是工作台助手，回答简短。".to_string()),
                ("user".to_string(), "第一问".to_string()),
                ("assistant".to_string(), "第一答".to_string()),
                ("user".to_string(), "第二问".to_string()),
            ]
        );
    }

    /// 无 role 配置：不带 system 消息，历史原样直映射。
    #[tokio::test]
    async fn chat_without_role_has_no_system_message() {
        let (base, server) =
            spawn_fake_endpoint(vec![(200, r#"{"choices":[{"message":{"content":"ok"}}]}"#)]).await;
        std::env::set_var("WB_TEST_HTTP_KEY_NOROLE", "sk-norole-0123456789");
        let cfg = env_cfg(&base, "WB_TEST_HTTP_KEY_NOROLE", &[]);
        let env = envelope(vec![("user", "只有一轮")]);

        assert_eq!(HttpAdapter::new().chat(&cfg, &env).await.unwrap().text, "ok");
        let seen = server_requests(server).await;
        assert_eq!(seen[0].path, "/chat/completions", "base_url 无路径段时不重复补斜杠");
        assert_eq!(
            messages_of(&seen[0].json()),
            vec![("user".to_string(), "只有一轮".to_string())]
        );
    }

    /// 401：不可重试 + 错误文本脱敏（服务端回显密钥不得落库）。
    #[tokio::test]
    async fn chat_401_is_not_retryable_and_redacts_key() {
        let (base, server) = spawn_fake_endpoint(vec![(
            401,
            r#"{"error":{"message":"Incorrect API key provided: sk-leak-me-000111"}}"#,
        )])
        .await;
        std::env::set_var("WB_TEST_HTTP_KEY_401", "sk-leak-me-000111");
        let cfg = env_cfg(&base, "WB_TEST_HTTP_KEY_401", &[]);

        let err = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "hi")]))
            .await
            .unwrap_err();
        assert!(!err.retryable, "401 不可重试");
        assert!(err.msg.contains("HTTP 401"), "错误应带状态码: {}", err.msg);
        assert!(
            !err.msg.contains("sk-leak-me-000111"),
            "密钥不得出现在错误文本: {}",
            err.msg
        );
        assert!(err.msg.contains("[redacted]"), "应留脱敏标记: {}", err.msg);
        // 请求确已发出（假端点收到一条），且响应体里的密钥没被带出去
        assert_eq!(server_requests(server).await.len(), 1);
    }

    /// 状态码映射表：400/401/403/404 不可重试；408/429/500/502/503 可重试——映射函数逐码
    /// 断言 + 5xx 端到端接线（假端点回 500）。
    #[tokio::test]
    async fn status_mapping_matches_retry_gate() {
        let cases: [(u16, bool); 9] = [
            (400, false),
            (401, false),
            (403, false),
            (404, false),
            (408, true),
            (429, true),
            (500, true),
            (502, true),
            (503, true),
        ];
        for (status, retryable) in cases {
            let e = status_error(status, "detail");
            assert_eq!(e.retryable, retryable, "HTTP {status} 重试判定");
            assert!(e.msg.contains(&status.to_string()));
        }

        let (base, server) = spawn_fake_endpoint(vec![(500, r#"{"error":"x"}"#)]).await;
        std::env::set_var("WB_TEST_HTTP_KEY_MAP", "sk-map-0123456789");
        let cfg = env_cfg(&base, "WB_TEST_HTTP_KEY_MAP", &[]);
        let err = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "hi")]))
            .await
            .unwrap_err();
        assert!(err.retryable, "500 端到端可重试: {}", err.msg);
        assert_eq!(server_requests(server).await.len(), 1);
    }

    /// 429 端到端：可重试（接既有重试闸）；错误文本带状态码。
    #[tokio::test]
    async fn chat_429_is_retryable() {
        let (base, server) =
            spawn_fake_endpoint(vec![(429, r#"{"error":{"message":"rate limited"}}"#)]).await;
        std::env::set_var("WB_TEST_HTTP_KEY_429", "sk-429-0123456789");
        let cfg = env_cfg(&base, "WB_TEST_HTTP_KEY_429", &[]);

        let err = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "hi")]))
            .await
            .unwrap_err();
        assert!(err.retryable, "429 可重试: {}", err.msg);
        assert!(err.msg.contains("HTTP 429"));
        assert_eq!(server_requests(server).await.len(), 1);
    }

    /// 连接失败（端点未监听）＝网络错误 → 可重试。
    #[tokio::test]
    async fn network_error_is_retryable() {
        // 绑定后立即丢弃：拿到一个确定无人监听的端口
        let addr = {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap()
        };
        std::env::set_var("WB_TEST_HTTP_KEY_NET", "sk-net-0123456789");
        let cfg = env_cfg(
            &format!("http://{addr}"),
            "WB_TEST_HTTP_KEY_NET",
            // 显式小超时：万一连接被静默丢弃（防火墙），测试也在 5s 内收敛
            &[("timeout_secs", serde_json::json!(5))],
        );

        let err = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "hi")]))
            .await
            .unwrap_err();
        assert!(err.retryable, "网络错误可重试: {}", err.msg);
        assert!(!err.msg.contains("sk-net-0123456789"), "脱敏: {}", err.msg);
    }

    /// config 缺失/形态错：清晰不可重试错误 + timeout 默认 120。
    #[tokio::test]
    async fn config_errors_are_clear_and_not_retryable() {
        let cases: [(serde_json::Value, &str); 5] = [
            (serde_json::json!({"model": "m"}), "base_url"),
            (serde_json::json!({"base_url": "http://x/v1"}), "model"),
            (serde_json::json!({"base_url": "不是URL", "model": "m"}), "base_url"),
            (serde_json::json!({"base_url": "ftp://x/v1", "model": "m"}), "http"),
            (
                serde_json::json!({"base_url": "https://x/v1/chat/completions", "model": "m"}),
                "chat/completions",
            ),
        ];
        for (cfg, needle) in cases {
            let e = ApiConfig::parse(&cfg).expect_err("应报配置错误");
            assert!(!e.retryable, "配置错误不可重试: {}", e.msg);
            assert!(e.msg.contains(needle), "错误应含「{needle}」: {}", e.msg);
        }
        // 默认超时 120（缺省）与显式覆盖（本机 http 端点，过严口径校验）
        let default_cfg = serde_json::json!({"base_url": "http://127.0.0.1:1/v1", "model": "m"});
        assert_eq!(ApiConfig::parse(&default_cfg).unwrap().timeout_secs, 120);
        let custom = serde_json::json!({
            "base_url": "http://127.0.0.1:1/v1", "model": "m", "timeout_secs": 30
        });
        assert_eq!(ApiConfig::parse(&custom).unwrap().timeout_secs, 30);
    }

    /// 网络面严口径（设计约定，与前端 agent.js 两端拉齐）：
    /// 仅 https，或明文 http 限本机端点（localhost / 127.0.0.1 / [::1]）；其余明文 http 拒绝。
    #[test]
    fn base_url_network_surface_is_strict() {
        for ok in [
            "https://api.example.com/v1",
            "http://localhost:11434/v1",
            "http://127.0.0.1:8080/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(
                ApiConfig::parse(&serde_json::json!({"base_url": ok, "model": "m"})).is_ok(),
                "{ok} 应放行"
            );
        }
        for bad in [
            "http://example.com/v1",
            "http://192.0.2.10:8000/v1",
            "http://model-gw.local/v1",
        ] {
            let e = ApiConfig::parse(&serde_json::json!({"base_url": bad, "model": "m"}))
                .expect_err("非本机明文 http 应拒绝");
            assert!(!e.retryable, "配置错误不可重试: {}", e.msg);
            assert!(e.msg.contains("明文 http"), "{bad}: {}", e.msg);
            assert!(e.msg.contains("请改用 https"), "{bad}: {}", e.msg);
        }
    }

    /// 密钥解析：ref 优先（S2 真读 keyring，读不到即失败且不回落 env）、env 兜底、都无则清晰报错。
    #[tokio::test]
    async fn api_key_resolution_order() {
        let adapter = HttpAdapter::new();
        std::env::set_var("WB_TEST_HTTP_KEY_ORDER", "sk-order-0123456789");

        // ref 指向未配置的 agent → 不可重试错误，即使 env 同时配了也不回落（点名缺哪个 account）
        let cfg = serde_json::json!({
            "base_url": "http://127.0.0.1:1/v1", "model": "m",
            "api_key_ref": "keyring:no-such-agent:api_key",
            "api_key_env": "WB_TEST_HTTP_KEY_ORDER",
        });
        let e = adapter.chat(&cfg, &envelope(vec![("user", "hi")])).await.unwrap_err();
        assert!(!e.retryable, "keyring 缺条目应不可重试: {}", e.msg);
        assert!(e.msg.contains("no-such-agent:api_key"), "错误应点名 account: {}", e.msg);

        // ref 形态错（非 keyring: 前缀）→ 不可重试
        let cfg = serde_json::json!({
            "base_url": "http://127.0.0.1:1/v1", "model": "m",
            "api_key_ref": "vault:agent-1:api_key",
        });
        let e = adapter.chat(&cfg, &envelope(vec![("user", "hi")])).await.unwrap_err();
        assert!(!e.retryable);
        assert!(e.msg.contains("api_key_ref"), "{}", e.msg);

        // ref 缺段（keyring:<agent_id> 无 key_name）→ 不可重试
        let cfg = serde_json::json!({
            "base_url": "http://127.0.0.1:1/v1", "model": "m",
            "api_key_ref": "keyring:agent-1",
        });
        let e = adapter.chat(&cfg, &envelope(vec![("user", "hi")])).await.unwrap_err();
        assert!(!e.retryable);
        assert!(e.msg.contains("key_name"), "{}", e.msg);

        // env 变量未设置 → 不可重试且点名变量
        let cfg = serde_json::json!({
            "base_url": "http://127.0.0.1:1/v1", "model": "m",
            "api_key_env": "WB_TEST_HTTP_KEY_DEFINITELY_MISSING",
        });
        let e = adapter.chat(&cfg, &envelope(vec![("user", "hi")])).await.unwrap_err();
        assert!(!e.retryable);
        assert!(e.msg.contains("WB_TEST_HTTP_KEY_DEFINITELY_MISSING"), "{}", e.msg);

        // 都无 → 清晰提示两种来源
        let cfg = serde_json::json!({"base_url": "http://127.0.0.1:1/v1", "model": "m"});
        let e = adapter.chat(&cfg, &envelope(vec![("user", "hi")])).await.unwrap_err();
        assert!(!e.retryable);
        assert!(e.msg.contains("api_key_ref") && e.msg.contains("api_key_env"), "{}", e.msg);
    }

    /// `api_key_ref` 形态解析（纯函数，不触 keyring）：合法 / 前缀错 / 缺段 / 空段。
    #[test]
    fn keyring_ref_parsing() {
        let (agent, key) = parse_keyring_ref("keyring:agt-1:api_key").unwrap();
        assert_eq!(agent, "agt-1");
        assert_eq!(key, "api_key");
        // key_name 不限定为 api_key（引用串协议是 `<agent>:<key>`，将来可扩别的条目）
        assert_eq!(parse_keyring_ref("keyring:a:token").unwrap().1, "token");

        for bad in ["vault:a:api_key", "keyring:", "keyring:a", "keyring::api_key", "keyring:a:"] {
            let e = parse_keyring_ref(bad).expect_err("应报形态错误");
            assert!(!e.retryable, "{bad} 不可重试: {}", e.msg);
            assert!(e.msg.contains("api_key_ref"), "{bad}: {}", e.msg);
        }
    }

    /// keyring 读取链路（内存假存储驱动）：配好条目 → 取到并写进 Authorization；
    /// 条目清除 → 下次调用即不可重试失败（贴合真实「配了/没配」两态）。
    #[tokio::test]
    async fn chat_reads_api_key_from_keyring_ref() {
        let (base, server) = spawn_fake_endpoint(vec![(
            200,
            r#"{"choices":[{"message":{"content":"来自 keyring 的回复"}}]}"#,
        )])
        .await;
        let agent_id = "test-agent-s2";
        crate::domain::secrets::set_api_key(agent_id, "sk-from-keyring-0123456789").unwrap();
        let cfg = serde_json::json!({
            "base_url": format!("{base}/v1"),
            "model": "test-model",
            "api_key_ref": format!("keyring:{agent_id}:api_key"),
        });

        let reply = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "你好")]))
            .await
            .unwrap();
        assert_eq!(reply.text, "来自 keyring 的回复");

        let seen = server_requests(server).await;
        assert_eq!(
            seen[0].header("authorization").as_deref(),
            Some("Bearer sk-from-keyring-0123456789")
        );

        // 清除后同配置 → 不可重试的「没有密钥」错误（不回落、不发出请求）
        crate::domain::secrets::clear_api_key(agent_id).unwrap();
        let e = HttpAdapter::new()
            .chat(&cfg, &envelope(vec![("user", "你好")]))
            .await
            .unwrap_err();
        assert!(!e.retryable, "{}", e.msg);
        assert!(e.msg.contains(agent_id), "错误应点名 agent: {}", e.msg);
        assert!(!e.msg.contains("sk-"), "错误文本不得回显密钥: {}", e.msg);
    }

    /// 任务通道未开：dispatch/poll/fetch_result 一律不可重试 config 错误。
    #[tokio::test]
    async fn task_channel_methods_are_config_errors() {
        let adapter = HttpAdapter::new();
        let cfg = serde_json::json!({"base_url": "http://x/v1", "model": "m"});
        let handle = TaskHandle("h".into());
        let task = TaskEnvelope::default();

        let e = adapter.dispatch(&cfg, &task).await.unwrap_err();
        assert!(!e.retryable && e.msg.contains("chat"), "{}", e.msg);
        let e = adapter.poll(&cfg, &handle).await.unwrap_err();
        assert!(!e.retryable && e.msg.contains("chat"), "{}", e.msg);
        let e = adapter.fetch_result(&cfg, &handle).await.unwrap_err();
        assert!(!e.retryable && e.msg.contains("chat"), "{}", e.msg);
    }

    /// 卡片：静态投影（模型名 + 端点），不发网络请求。
    #[tokio::test]
    async fn card_is_static_from_config() {
        let cfg = serde_json::json!({
            "base_url": "https://api.example.com/v1/", "model": "my-model"
        });
        let card = HttpAdapter::new().card(&cfg).await.unwrap();
        assert_eq!(card.name, "my-model");
        assert_eq!(card.url.as_deref(), Some("https://api.example.com/v1/chat/completions"));
        assert!(card.description.contains("api.example.com"));
    }

    /// 响应解析：非法 JSON / choices 空 / content 空 → 不可重试。
    #[test]
    fn parse_reply_rejects_malformed() {
        for bad in ["不是 JSON", "{}", r#"{"choices":[]}"#, r#"{"choices":[{"message":{}}]}"#] {
            let e = parse_reply(bad).expect_err("应报解析错误");
            assert!(!e.retryable, "{}", e.msg);
        }
        assert_eq!(
            parse_reply(r#"{"choices":[{"message":{"content":"正文"}}]}"#).unwrap().text,
            "正文"
        );
    }

    /// 脱敏工具：字面量密钥与 sk- 形态 token 都要消掉，正常文本不受影响。
    #[test]
    fn redact_masks_secret_and_sk_tokens() {
        assert_eq!(redact("key=abc123", Some("abc123")), "key=[redacted]");
        assert_eq!(
            redact("Incorrect API key provided: sk-abcdefghijkl", None),
            "Incorrect API key provided: [redacted]"
        );
        // 短 token（像普通词）不动，避免误伤
        assert_eq!(redact("见 sk-1 说明", None), "见 sk-1 说明");
        assert_eq!(redact("普通错误", Some("")), "普通错误");
    }
}
