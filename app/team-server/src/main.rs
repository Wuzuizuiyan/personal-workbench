//! A single forum-backed team. No personal database, sync or desktop authority.
mod db;
mod decisions;
mod delegation;
mod forum;
mod materials;
mod planning;
mod projects;
#[cfg(test)]
mod tests;
use anyhow::{ensure, Context};
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, SecondsFormat, Utc};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    env, fs::File, io::BufReader, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{rustls, TlsAcceptor};
use uuid::Uuid;

type Api<T> = Result<T, Fault>;
type Input = Result<Json<V>, JsonRejection>;
type App = Arc<Service>;
#[derive(Debug, Copy, Clone)]
struct Fault(u16, &'static str, &'static str);
const AUTH: Fault = Fault(401, "unauthorized", "登录已过期或论坛授权无效，请重新登录");
const DENIED: Fault = Fault(403, "forbidden", "当前账号无权执行这项操作");
const CONFLICT: Fault = Fault(409, "conflict", "记录已变化或请求号已使用，请刷新后核对");
const INVALID: Fault = Fault(422, "invalid_input", "请核对请求参数、字段和内容");
const INTERNAL: Fault = Fault(503, "service_unavailable", "团队服务暂时无法完成操作");
impl From<rusqlite::Error> for Fault {
    fn from(_: rusqlite::Error) -> Self {
        INTERNAL
    }
}
impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        (
            StatusCode::from_u16(self.0).unwrap(),
            Json(json!({"code":self.1,"message":self.2})),
        )
            .into_response()
    }
}
fn uuid() -> String {
    Uuid::new_v4().to_string()
}
fn timestamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}
// V1 desktops require an RFC 3339 value for both member and agent credentials.
// Keep the wire marker inside year 9999 even when rendered in UTC+8.
const NO_EXPIRY: i64 = i64::MAX;
fn expiry_timestamp(expires: i64) -> Api<String> {
    if expires == NO_EXPIRY {
        return Ok("9999-12-31T00:00:00.000Z".into());
    }
    Ok(timestamp(
        DateTime::from_timestamp(expires, 0).ok_or(INTERNAL)?,
    ))
}
fn hash(raw: &[u8]) -> Vec<u8> {
    Sha256::digest(raw).to_vec()
}
fn env_value(key: &str) -> anyhow::Result<String> {
    let value = env::var(key).map_err(|_| anyhow::anyhow!("缺少或无法读取 {key}"))?;
    ensure!(
        !value.trim().is_empty() && !value.chars().any(char::is_control),
        "{key} 无效"
    );
    Ok(value)
}
fn check_fields(body: &V, keys: &[&str]) -> Api<()> {
    let fields = body.as_object().ok_or(INVALID)?;
    if fields.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(INVALID);
    }
    Ok(())
}
fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
}
fn id(body: &V, key: &str) -> Api<String> {
    body[key]
        .as_str()
        .filter(|s| identifier(s))
        .map(str::to_owned)
        .ok_or(INVALID)
}

struct Service {
    forum: forum::Portal,
    db: PathBuf,
    team_id: String,
    team_name: String,
}
async fn info(State(s): State<App>) -> Json<V> {
    Json(
        json!({"team_id":s.team_id,"team_name":s.team_name,"origin":s.forum.origin,
 "client_id":s.forum.client,"redirect_uri":forum::CALLBACK}),
    )
}
fn token() -> Api<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| INTERNAL)?;
    Ok(B64.encode(bytes))
}
async fn login(State(s): State<App>, input: Input) -> Api<Json<V>> {
    let body = payload(input)?;
    check_fields(&body, &["code", "verifier"])?;
    let p = s.forum.exchange(&body).await?;
    let token = token()?;
    let digest = hash(token.as_bytes());
    let until = expiry_timestamp(NO_EXPIRY)?;
    let member = db::run(&s, move |c| {
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM sessions WHERE expires_at<=?1",
            [Utc::now().timestamp()],
        )?;
        tx.execute(
            "INSERT INTO members(id,forum_sub,name,username) VALUES(?1,?2,?3,?4)
     ON CONFLICT(forum_sub) DO UPDATE SET name=excluded.name,username=excluded.username",
            params![uuid(), p.sub, p.name, p.username],
        )?;
        let m: String =
            tx.query_row("SELECT id FROM members WHERE forum_sub=?1", [p.sub], |r| {
                r.get(0)
            })?;
        tx.execute(
            "INSERT INTO sessions(token_hash,member_id,grant_id,expires_at) VALUES(?1,?2,?3,?4)",
            params![digest, m, p.grant, NO_EXPIRY],
        )?;
        tx.commit()?;
        Ok(json!({"id":m,"name":p.name,"username":p.username}))
    })
    .await?;
    Ok(Json(
        json!({"session_token":token,"team_id":s.team_id,"member":member,"expires_at":until}),
    ))
}
fn bearer(h: &HeaderMap) -> Api<Vec<u8>> {
    if h.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return Err(AUTH);
    }
    let value = h
        .get(header::AUTHORIZATION)
        .and_then(|x| x.to_str().ok())
        .ok_or(AUTH)?;
    let token = value
        .strip_prefix("Bearer ")
        .filter(|s| s.len() == 43 && identifier(s))
        .ok_or(AUTH)?;
    Ok(hash(token.as_bytes()))
}
async fn logout(State(s): State<App>, h: HeaderMap) -> Api<Json<V>> {
    let digest = bearer(&h)?;
    db::run(&s, move |c| {
        if c.execute("DELETE FROM sessions WHERE token_hash=?1", [digest])? == 0 {
            return Err(AUTH);
        }
        Ok(())
    })
    .await?;
    Ok(Json(json!({"ok":true})))
}
enum MemberAction {
    Snapshot,
    Change(V),
    Receipt(V),
    Material(V),
    Delegate(V),
    Revoke(V),
}

// Verify at the forum before opening a transaction. Re-read the session under
// that transaction so a logout during verification still prevents the write.
async fn authorized(s: App, h: HeaderMap, agent: bool, action: MemberAction) -> Api<Json<V>> {
    let digest = bearer(&h)?;
    let key = digest.clone();
    let prior = db::run(&s, move |c| delegation::session(c, &key, agent)).await?;
    if !s.forum.active(&prior.sub, &prior.grant).await? {
        db::run(&s, move |c| {
            c.execute(
                "DELETE FROM sessions WHERE member_id=?1 AND grant_id=?2",
                params![prior.id, prior.grant],
            )?;
            Ok(())
        })
        .await?;
        return Err(AUTH);
    }
    let service = s.clone();
    db::run(&s, move |c| {
        let tx = c.transaction_with_behavior(
            if matches!(
                action,
                MemberAction::Change(_) | MemberAction::Delegate(_) | MemberAction::Revoke(_)
            ) {
                TransactionBehavior::Immediate
            } else {
                TransactionBehavior::Deferred
            },
        )?;
        let me = delegation::session(&tx, &digest, agent)?;
        if prior.id != me.id
            || prior.grant != me.grant
            || prior.sub != me.sub
            || prior.agent != me.agent
        {
            return Err(AUTH);
        }
        let result = match action {
            MemberAction::Change(body) => {
                projects::change(&tx, &me, &body, service.forum.allowed.as_ref())?
            }
            MemberAction::Receipt(body) => match projects::receipt(&tx, &me, &body)? {
                Some(response) => json!({"found":true,"receipt":response}),
                None => json!({"found":false}),
            },
            MemberAction::Material(body) => materials::get(&tx, &me, &body)?,
            MemberAction::Delegate(body) => delegation::issue(&tx, &me, &digest, &body)?,
            MemberAction::Revoke(body) => delegation::revoke(&tx, &me, &body)?,
            MemberAction::Snapshot => {
                projects::snapshot(&tx, &service.team_id, &service.team_name, &me)?
            }
        };
        tx.commit()?;
        Ok(Json(result))
    })
    .await
}
async fn snapshot(State(s): State<App>, h: HeaderMap) -> Api<Json<V>> {
    authorized(s, h, false, MemberAction::Snapshot).await
}
async fn change(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    let body = payload(input)?;
    authorized(s, h, false, MemberAction::Change(body)).await
}
async fn receipt(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    let body = payload(input)?;
    authorized(s, h, false, MemberAction::Receipt(body)).await
}
async fn agent_snapshot(State(s): State<App>, h: HeaderMap) -> Api<Json<V>> {
    authorized(s, h, true, MemberAction::Snapshot).await
}
fn payload(input: Input) -> Api<V> {
    input.map(|Json(b)| b).map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            materials::TOO_LARGE
        } else {
            INVALID
        }
    })
}
async fn agent_change(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    authorized(s, h, true, MemberAction::Change(payload(input)?)).await
}
async fn material(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    authorized(s, h, false, MemberAction::Material(payload(input)?)).await
}
async fn agent_material(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    authorized(s, h, true, MemberAction::Material(payload(input)?)).await
}
async fn delegate(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    authorized(s, h, false, MemberAction::Delegate(payload(input)?)).await
}
async fn revoke(State(s): State<App>, h: HeaderMap, input: Input) -> Api<Json<V>> {
    authorized(s, h, false, MemberAction::Revoke(payload(input)?)).await
}
async fn sensitive(req: axum::extract::Request, next: Next) -> Response {
    let mut reply = if req.headers().contains_key(header::COOKIE) || req.uri().query().is_some() {
        INVALID.into_response()
    } else {
        next.run(req).await
    };
    reply
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    reply
}
fn router(s: App) -> Router {
    Router::new()
        .route("/v1/forum", get(info))
        .route("/v1/login", post(login))
        .route("/v1/snapshot", get(snapshot))
        .route(
            "/v1/change",
            post(change).layer(DefaultBodyLimit::max(6 * 1024 * 1024)),
        )
        .route(
            "/v1/receipt",
            post(receipt).layer(DefaultBodyLimit::max(6 * 1024 * 1024)),
        )
        .route("/v1/material", post(material))
        .route("/v1/delegate", post(delegate))
        .route("/v1/revoke", post(revoke))
        .route("/v1/agent/snapshot", get(agent_snapshot))
        .route("/v1/agent/material", post(agent_material))
        .route(
            "/v1/agent/change",
            post(agent_change).layer(DefaultBodyLimit::max(6 * 1024 * 1024)),
        )
        .route("/v1/logout", post(logout))
        .fallback(|| async { Fault(404, "not_found", "未找到接口") })
        .method_not_allowed_fallback(|| async {
            Fault(405, "wrong_method", "请求方法不适用")
        })
        .layer(DefaultBodyLimit::max(96 * 1024))
        .layer(middleware::from_fn(sensitive))
        .with_state(s)
}
fn tls(bind: SocketAddr) -> anyhow::Result<Option<TlsAcceptor>> {
    let cert = env::var_os("WORKBENCH_TEAM_CERT");
    let key = env::var_os("WORKBENCH_TEAM_KEY");
    if cert.is_none() && key.is_none() && bind.ip().is_loopback() {
        return Ok(None);
    }
    let cert = cert.context("需要 WORKBENCH_TEAM_CERT")?;
    let key = key.context("需要 WORKBENCH_TEAM_KEY")?;
    let load = || -> anyhow::Result<_> {
        let certs = rustls_pemfile::certs(&mut BufReader::new(File::open(cert)?))
            .collect::<std::io::Result<Vec<_>>>()?;
        let key =
            rustls_pemfile::private_key(&mut BufReader::new(File::open(key)?))?.context("key")?;
        // Same provider as app/server. The offline build has ring only.
        #[expect(
            deprecated,
            reason = "rustls 0.23 ring lacks post-quantum groups; see team-service.md"
        )]
        let provider = rustls::crypto::ring::default_provider();
        Ok(
            rustls::ServerConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()?
                .with_no_client_auth()
                .with_single_cert(certs, key)?,
        )
    };
    Ok(Some(TlsAcceptor::from(Arc::new(
        load().map_err(|_| anyhow::anyhow!("证书或密钥不可用"))?,
    ))))
}
async fn serve<T: AsyncRead + AsyncWrite + Send + Unpin + 'static>(stream: T, app: Router) {
    let _ = Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
        .await;
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let bind: SocketAddr = match env::var_os("WORKBENCH_TEAM_BIND") {
        Some(_) => env_value("WORKBENCH_TEAM_BIND")?
            .parse()
            .context("绑定地址无效")?,
        None => "127.0.0.1:9466".parse()?,
    };
    let tls = tls(bind)?;
    let forum = forum::Portal::load(bind.ip().is_loopback())?;
    ensure!(
        tls.is_some() || forum.origin.starts_with("http://"),
        "回环明文仅供隔离论坛测试，正式身份需要 HTTPS 服务"
    );
    let team_name = env_value("WORKBENCH_TEAM_NAME")?;
    ensure!(team_name.chars().count() <= 100, "团队名称过长");
    let db = PathBuf::from(env_value("WORKBENCH_TEAM_DB")?);
    let team_id = db::init(&db, &forum.origin, &forum.client)
        .map_err(|_| anyhow::anyhow!("独立团队库不可用，核对路径、版本及论坛绑定"))?;
    let app = router(Arc::new(Service {
        forum,
        db,
        team_id,
        team_name,
    }));
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!(
        "workbench-team-server {}://{}",
        if tls.is_some() { "https" } else { "http" },
        listener.local_addr()?
    );
    let slots = Arc::new(tokio::sync::Semaphore::new(96));
    loop {
        let permit = slots.clone().acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let app = app.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tokio::time::timeout(Duration::from_secs(90), async move {
                if let Some(tls) = tls {
                    if let Ok(Ok(stream)) =
                        tokio::time::timeout(Duration::from_secs(6), tls.accept(stream)).await
                    {
                        serve(stream, app).await
                    }
                } else {
                    serve(stream, app).await
                }
            })
            .await;
        });
    }
}
