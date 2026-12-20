//! Main-window forms. Settings are separate from the approved package. The
//! extension describes its form via a read-only port and has no native bridge.
use super::{enabled, package, runtime, Local};
use crate::domain::skills::target::is_link;
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use workbench_mcp::Host;

const MAX: usize = 192 * 1024;
static WRITER: Mutex<()> = Mutex::new(());

fn path(db: &Path, id: &str) -> Result<PathBuf> {
    ensure!(package::identifier(id), "配置标识无效");
    let file = package::grant_dir(db)?.join(format!("options-{id}.json"));
    ensure!(!is_link(&file), "本机配置路径不可用");
    Ok(file)
}

pub(super) fn read(db: &Path, id: &str) -> Result<Value> {
    let file = path(db, id)?;
    if !file.try_exists()? {
        return Ok(json!({}));
    }
    ensure!(file.is_file(), "配置应为普通文件");
    let mut buf = Vec::new();
    fs::File::open(file)?
        .take(MAX as u64 + 1)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= MAX, "配置超过限制");
    let value: Value = serde_json::from_slice(&buf)?;
    ensure!(value.is_object(), "配置格式无效");
    Ok(value)
}

pub(crate) fn configure(
    db_path: PathBuf,
    id: &str,
    expected: &str,
    revision: Option<String>,
    request: Value,
) -> Result<Value> {
    let host = Local {
        db_path,
        session_id: None,
    };
    let checked = || -> Result<_> {
        let conn = host.access()?;
        let p = enabled(&conn, &host.db_path, id)?;
        ensure!(
            p.definition.settings && p.fingerprint == expected,
            "插件已更改或不提供设置，请重新加载"
        );
        Ok(p)
    };
    let p = checked()?;
    let before = read(&host.db_path, id)?;
    let version = |v: &Value| format!("{:x}", Sha256::digest(v.to_string().as_bytes()));
    let saving = request.get("values").is_some();
    let reply = runtime::run(host.clone(), p, "@settings", request, false, before.clone(), None)?;
    ensure!(
        reply["panel"].is_object() && reply.to_string().len() <= 1024 * 1024,
        "插件未提供有效的配置页面"
    );
    let next = if saving {
        let after = &reply["save"];
        let bytes = serde_json::to_vec(after)?;
        ensure!(
            after.is_object() && bytes.len() <= MAX,
            "配置无效或内容过长"
        );
        let _guard = WRITER
            .lock()
            .map_err(|_| anyhow::anyhow!("本机配置暂时不可用"))?;
        checked()?;
        ensure!(
            revision == Some(version(&before)) && read(&host.db_path, id)? == before,
            "配置已更新，请重新加载后再改"
        );
        let file = path(&host.db_path, id)?;
        let tmp = file.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut out = fs::File::create_new(&tmp)?;
        let result = (|| -> std::io::Result<()> {
            out.write_all(&bytes)?;
            out.sync_all()?;
            drop(out);
            fs::rename(&tmp, &file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
        version(after)
    } else {
        version(&before)
    };
    Ok(json!({"panel":reply["panel"],"revision":next}))
}
