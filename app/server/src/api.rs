//! HTTPS contains only the synchronization surface. No SQL, shell, filesystem
//! paths, backup management or model-facing commands are accepted here.
use crate::{db, records::*, store};
use anyhow::{ensure, Context, Result};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    io::BufReader,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_rustls::{rustls::ServerConfig, TlsAcceptor};

pub const ZONE: &str = "Asia/Shanghai";

fn token(headers: &HeaderMap) -> Result<&str> {
    headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| (32..=128).contains(&v.len()))
        .context("缺少设备身份")
}

fn pair(c: &Connection, headers: &HeaderMap, body: &Value) -> Result<Value> {
    let code = store::digest(token(headers)?);
    let name = body["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.chars().count() <= 64)
        .context("设备名称无效")?;
    let device = body["device"].as_str().context("缺少设备标识")?;
    let secret = body["secret"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("设备凭据无效")?;
    uuid::Uuid::parse_str(device)?;
    if c.execute(
        "DELETE FROM server_codes WHERE digest=?1 AND expires>=unixepoch()",
        [code],
    )? != 1
    {
        return Ok(json!({"error":"denied"}));
    }
    c.execute(
        "INSERT INTO server_devices(id,name,digest,created) VALUES (?1,?2,?3,?4)",
        params![device, name, store::digest(secret), db::now_ts()],
    )?;
    Ok(json!({"device":device,"space":store::state(c)?,"zone":ZONE}))
}

pub fn dispatch(c: &Connection, headers: &HeaderMap, route: &str, body: &Value) -> Result<Value> {
    ensure!(body["version"] == VERSION, "版本不匹配");
    if route == "pair" {
        return pair(c, headers, body);
    }
    let actor: Option<String> = c
        .query_row(
            "SELECT id FROM server_devices WHERE digest=?1 AND revoked=0",
            [store::digest(token(headers)?)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(actor) = actor else {
        return Ok(json!({"error":"denied"}));
    };
    let st = store::state(c)?;
    if body["device"] != actor || body["workspace"] != st.workspace || body["epoch"] != st.epoch {
        return Ok(json!({"error":"wrong_space"}));
    }
    let request = &body["data"];
    match route {
        "status" => Ok(json!({"space":st,"zone":ZONE})),
        "snapshot" => {
            let rows = collect(c, false)?;
            let summary = summary(&rows);
            Ok(json!({"space":st,"summary":summary,"rows":rows}))
        }
        "operations" => store::upload(c, &actor, &serde_json::from_value(request.clone())?),
        "changes" => store::page(
            c,
            request["after"].as_i64().context("缺少游标")?,
            request["until"].as_i64(),
        ),
        "receipt" => Ok(
            json!({"receipt":store::receipt(c,&actor,request["op"].as_str().context("缺少操作标识")?,None)?}),
        ),
        "unpair" => {
            c.execute("UPDATE server_devices SET revoked=1 WHERE id=?1", [actor])?;
            Ok(json!({"revoked":true}))
        }
        _ => Ok(json!({"error":"unknown"})),
    }
}

async fn sync(
    State(path): State<PathBuf>,
    axum::extract::Path(route): axum::extract::Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> impl IntoResponse {
    if token(&headers).is_err() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error":"denied"})));
    }
    // Only fixed labels. Never log user-provided routes, headers or payloads.
    let tag = match route.as_str() {
        "operations" => "push",
        "changes" => "pull",
        "receipt" => "ack",
        "snapshot" => "snapshot",
        "pair" | "unpair" => "binding",
        _ => "other",
    };
    let result = tokio::task::spawn_blocking(move || -> Result<Value> {
        let mut c = db::connect(&path)?;
        let body: Value = serde_json::from_slice(&bytes)?;
        let tx = c.transaction_with_behavior(
            if matches!(route.as_str(), "operations" | "pair" | "unpair") {
                rusqlite::TransactionBehavior::Immediate
            } else {
                rusqlite::TransactionBehavior::Deferred
            },
        )?;
        let result = dispatch(&tx, &headers, &route, &body)?;
        ensure!(
            serde_json::to_vec(&result)?.len() <= MAX_BYTES,
            "数据包过大"
        );
        tx.commit()?;
        Ok(result)
    })
    .await;
    match result {
        Ok(Ok(v)) => {
            let status = match v["error"].as_str() {
                Some("wrong_space" | "stale" | "recheck") => StatusCode::CONFLICT,
                Some("unknown") => StatusCode::NOT_FOUND,
                Some("denied") => StatusCode::FORBIDDEN,
                _ => StatusCode::OK,
            };
            if status == StatusCode::FORBIDDEN {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            (status, Json(v))
        }
        Ok(Err(e)) => {
            // Never include SQL errors, credentials, paths or raw payloads in responses.
            if let Some(sql) = e.downcast_ref::<rusqlite::Error>() {
                let number = sql.sqlite_error().map(|v| v.extended_code).unwrap_or(-1);
                eprintln!("storage_failure endpoint={tag} code={number}");
                if !matches!(
                    sql.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::ConstraintViolation)
                ) {
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({"error":"unavailable"})),
                    );
                }
            }
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":"invalid"})),
            )
        }
        Err(_) => {
            eprintln!("worker_failure endpoint={tag}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"unavailable"})),
            )
        }
    }
}

pub async fn https(path: PathBuf, addr: &str, cert: &Path, key: &Path) -> Result<()> {
    let chain = rustls_pemfile::certs(&mut BufReader::new(std::fs::File::open(cert)?))
        .collect::<std::io::Result<Vec<_>>>()?;
    let key = rustls_pemfile::private_key(&mut BufReader::new(std::fs::File::open(key)?))?
        .context("证书私钥无效")?;
    let cfg = ServerConfig::builder_with_provider(Arc::new(
        tokio_rustls::rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_no_client_auth()
    .with_single_cert(chain, key)?;
    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let listener = TcpListener::bind(addr).await?;
    let app = Router::new()
        .route(
            "/v1/info",
            get(|| async { Json(json!({"version":VERSION,"service":"workbench","zone":ZONE})) }),
        )
        .route("/v1/{route}", post(sync))
        .layer(DefaultBodyLimit::max(MAX_BYTES))
        .with_state(path);
    let permits = Arc::new(tokio::sync::Semaphore::new(16));
    loop {
        let permit = permits.clone().acquire_owned().await?;
        let (tcp, _) = listener.accept().await?;
        let tls = acceptor.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = tokio::time::timeout(Duration::from_secs(90), async move {
                if let Ok(stream) = tls.accept(tcp).await {
                    let mut server = Builder::new(TokioExecutor::new());
                    server.http1().keep_alive(false).max_buf_size(32 * 1024);
                    let _ = server
                        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
                        .await;
                }
            })
            .await;
        });
    }
}
