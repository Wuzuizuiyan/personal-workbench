//! One-use local grants. Only a trusted desktop command may issue one.
//! Never store the user's scope, file names or permissions in the ticket.
use crate::{db, domain::skills::target::is_link};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) const TTL: u64 = 600;

fn dir(db: &Path) -> Result<PathBuf> {
    let mut p = db.canonicalize()?.into_os_string();
    p.push(".action-grants");
    let p = PathBuf::from(p);
    ensure!(!is_link(&p), "本机许可目录不能是链接");
    Ok(p)
}

fn path(db: &Path, kind: &str, id: &str) -> Result<PathBuf> {
    ensure!(
        !kind.is_empty()
            && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            && uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id),
        "无效的本机许可编号"
    );
    let p = dir(db)?.join(format!("{kind}-{id}"));
    ensure!(!is_link(&p), "本机许可不能是链接");
    Ok(p)
}

fn digest(scope: &Value) -> Result<Vec<u8>> {
    Ok(Sha256::digest(serde_json::to_vec(scope)?).to_vec())
}

pub(crate) fn issue(db: &Path, kind: &str, scope: &Value) -> Result<String> {
    let root = dir(db)?;
    fs::create_dir_all(&root)?;
    for entry in fs::read_dir(&root)?.flatten().take(256) {
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix(&format!("{kind}-")))
        {
            if let Ok(file) = path(db, kind, id) {
                if file.is_file()
                    && entry
                        .metadata()?
                        .modified()?
                        .elapsed()
                        .is_ok_and(|v| v.as_secs() >= TTL)
                {
                    let _ = fs::remove_file(file);
                }
            }
        }
    }
    let id = db::new_id();
    let mut file = File::create_new(path(db, kind, &id)?)?;
    file.write_all(&digest(scope)?)?;
    file.sync_all()?;
    Ok(id)
}

pub(crate) fn revoke(db: &Path, kind: &str, id: &str) -> Result<()> {
    fs::remove_file(path(db, kind, id)?).context("本机许可已撤销、已使用或不存在")
}

/// Match only the exact, already approved operation. The agent never receives
/// a token or a list of grants. Absence means the usual review is required.
pub(crate) fn consume_matching(db: &Path, kind: &str, scope: &Value) -> Result<bool> {
    let root = dir(db)?;
    if !root.try_exists()? {
        return Ok(false);
    }
    let expected = digest(scope)?;
    let prefix = format!("{kind}-");
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_prefix(&prefix)) else {
            continue;
        };
        let file = path(db, kind, id)?;
        if !file.is_file() || file.metadata()?.modified()?.elapsed()? >= Duration::from_secs(TTL) {
            continue;
        }
        let mut data = Vec::new();
        File::open(file)?.take(33).read_to_end(&mut data)?;
        if data == expected {
            consume(db, kind, id, scope)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn consume(db: &Path, kind: &str, id: &str, scope: &Value) -> Result<()> {
    let p = path(db, kind, id)?;
    let file = File::open(&p).context("本机许可已撤销、已使用或不存在")?;
    ensure!(
        file.metadata()?.modified()?.elapsed()? < Duration::from_secs(TTL),
        "本机许可已过期"
    );
    let mut data = Vec::new();
    file.take(33).read_to_end(&mut data)?;
    ensure!(data == digest(scope)?, "操作与本人批准的范围不一致");
    // Deletion is the single winner in racing revoke/consume calls.
    revoke(db, kind, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_grant_is_bound_to_operation_database_and_exact_scope() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = &temp.path().join("db");
        let other = &temp.path().join("other");
        File::create_new(db)?;
        File::create_new(other)?;
        let v = serde_json::json!({"item":"one","version":1});
        let key = "update";
        assert!(!consume_matching(db, key, &v)?);
        issue(db, key, &v)?;
        assert!(!consume_matching(db, "other", &v)?);
        assert!(!consume_matching(db, key, &Value::Null)?);
        assert!(consume_matching(db, key, &v)?);
        assert!(!consume_matching(db, key, &v)?);
        let id = issue(db, key, &v)?;
        assert!(consume(other, key, &id, &v).is_err());
        assert!(consume(db, "wrong", &id, &v).is_err());
        assert!(consume(db, key, &id, &Value::Null).is_err());
        consume(db, key, &id, &v)?;
        assert!(consume(db, key, &id, &v).is_err());
        let id = issue(db, key, &v)?;
        revoke(db, key, &id)?;
        assert!(consume(db, key, &id, &v).is_err());
        let id = issue(db, key, &v)?;
        File::options()
            .write(true)
            .open(path(db, key, &id)?)?
            .set_modified(std::time::SystemTime::UNIX_EPOCH)?;
        assert!(!consume_matching(db, key, &v)?);
        assert!(consume(db, key, &id, &v).is_err());
        Ok(())
    }
}
