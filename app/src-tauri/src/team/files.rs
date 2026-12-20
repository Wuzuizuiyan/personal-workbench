//! Uploads are short-lived, user-selected bytes. Neither file paths nor the
//! secret contents of binary files are accepted from the desktop renderer.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    time::Instant,
};

pub(super) const MAX: usize = 4 * 1024 * 1024;
pub(super) struct Upload {
    id: String,
    epoch: String,
    name: String,
    bytes: Vec<u8>,
    created: Instant,
}
fn invalid_file() -> Error {
    err(
        "file",
        "请选择可读取的普通文件，文件名不能包含路径、设备名或特殊控制字符",
    )
}
fn stale() -> Error {
    err("upload", "已选文件已变化或已过期，请重新选择并核对版本")
}
fn corrupted() -> Error {
    err("integrity", "附件与版本记录不符，未保存，请联系发布人核对")
}
pub fn name(v: &str) -> Result<&str> {
    let stem = v.split('.').next().unwrap_or("").trim().to_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|d| d.chars().count() == 1 && "0123456789¹²³".contains(d))
    });
    if v.trim() != v
        || v.is_empty()
        || v.len() > 240
        || v.ends_with('.')
        || reserved
        || v.chars().any(|c| {
            c.is_control()
                || "\\/:*?\"<>|".contains(c)
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return Err(invalid_file());
    }
    Ok(v)
}
fn check_path(path: &Path) -> Result<&str> {
    if !path.is_absolute()
        || crate::pi::acl::has_reparse_component(path).map_err(|_| invalid_file())?
    {
        return Err(invalid_file());
    }
    name(
        path.file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(invalid_file)?,
    )
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn check(data: &Value, id: &str, version: i64) -> Result<Option<Vec<u8>>> {
    let m = &data["material"];
    if m["id"] != id || m["version"] != version || !m["kind"].is_string() {
        return Err(invalid());
    }
    if m["kind"] != "attachment" {
        if data.get("content_base64").is_some() {
            return Err(invalid());
        }
        return Ok(None);
    }
    name(m["filename"].as_str().ok_or_else(corrupted)?)?;
    let data = data["content_base64"]
        .as_str()
        .filter(|s| s.len() <= MAX.div_ceil(3) * 4)
        .ok_or_else(corrupted)?;
    let bytes = STANDARD.decode(data).map_err(|_| corrupted())?;
    if bytes.is_empty()
        || bytes.len() > MAX
        || m["size"] != bytes.len()
        || m["sha256"] != digest(&bytes)
    {
        return Err(corrupted());
    }
    Ok(Some(bytes))
}
impl Client {
    pub(super) fn pick(
        &self,
        epoch: &str,
        retain: &[String],
        choose: impl FnOnce(Option<String>) -> Result<PathBuf>,
    ) -> Result<Value> {
        self.session(epoch)?;
        if retain.len() > 256 || retain.iter().any(|id| Uuid::parse_str(id).is_err()) {
            return Err(stale());
        }
        let path = choose(None)?;
        let filename = check_path(&path)?;
        let file = File::open(&path).map_err(|_| invalid_file())?;
        let metadata = file.metadata().map_err(|_| invalid_file())?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(invalid_file());
        }
        let mut bytes = Vec::new();
        file.take(MAX as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid_file())?;
        if bytes.len() > MAX {
            return Err(err("large", "附件上限为 4 MiB，请另选文件"));
        }
        if bytes.len() as u64 != metadata.len() {
            return Err(stale());
        }
        let id = Uuid::new_v4().to_string();
        let mut vault = self.lock()?;
        Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
        let descriptor =
            json!({"upload_id":id,"filename":filename,"size":bytes.len(),"sha256":digest(&bytes)});
        // Keep only same-session selections still referenced by an
        // unconfirmed write. Do not evict a retry to make room for a new pick.
        let keep = |u: &Upload| {
            u.epoch == epoch
                && retain.contains(&u.id)
                && u.created.elapsed() <= Duration::from_secs(30 * 60)
        };
        let size: usize = vault
            .uploads
            .iter()
            .filter(|u| keep(u))
            .map(|u| u.bytes.len())
            .sum();
        if size + bytes.len() > 32 * 1024 * 1024
            || vault.uploads.iter().filter(|u| keep(u)).count() >= 256
        {
            return Err(err(
                "large",
                "未确认的附件仍在本机暂存。请先核对重试或放弃部分操作，再选择文件",
            ));
        }
        vault.uploads.retain(keep);
        vault.uploads.push(Upload {
            id,
            epoch: epoch.to_owned(),
            name: filename.to_owned(),
            bytes,
            created: Instant::now(),
        });
        Ok(descriptor)
    }
    pub(super) fn attach(&self, epoch: &str, change: &mut Value) -> Result<()> {
        if let Some(id) = change.as_object_mut().and_then(|b| b.remove("upload_id")) {
            let mut vault = self.lock()?;
            Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
            let upload = vault
                .uploads
                .iter()
                .find(|u| {
                    u.epoch == epoch
                        && id == u.id
                        && u.created.elapsed() <= Duration::from_secs(30 * 60)
                })
                .ok_or_else(stale)?;
            change["filename"] = json!(upload.name);
            change["content_base64"] = json!(STANDARD.encode(&upload.bytes));
        }
        Ok(())
    }
    pub(super) async fn material(
        &self,
        epoch: &str,
        id: &str,
        version: i64,
        save: bool,
        choose: impl FnOnce(Option<String>) -> Result<PathBuf>,
    ) -> Result<Value> {
        if Uuid::parse_str(id).is_err() || version <= 0 {
            return Err(err("input", "资料编号或版本不正确"));
        }
        let q = json!({"material_id":id,"version":version});
        let data = self.member(epoch, "material", Some(&q)).await?;
        check(&data, id, version)?;
        let m = &data["material"];
        if !save {
            return Ok(json!({"material":m}));
        }
        if m["kind"] != "attachment" {
            return Err(invalid_file());
        }
        let path = choose(Some(
            m["filename"].as_str().ok_or_else(invalid_file)?.to_owned(),
        ))?;
        check_path(&path)?;
        // A native file dialog may outlive the session. Verify the original
        // server-side version and access again immediately before saving.
        let fresh = self.member(epoch, "material", Some(&q)).await?;
        if fresh["material"] != *m {
            return Err(corrupted());
        }
        let bytes = check(&fresh, id, version)?.ok_or_else(corrupted)?;
        let mut vault = self.lock()?;
        Self::active(&mut vault, Some(epoch))?.ok_or_else(changed)?;
        check_path(&path)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|_| {
                err(
                    "file",
                    "请另选一个未使用的文件名和可写位置，原文件不会被覆盖",
                )
            })?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| err("file", "文件写入中断，请勿使用未写完的副本"))?;
        Ok(json!({"saved":true,"filename":m["filename"],"size":m["size"],"sha256":m["sha256"]}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicitly_retained_picks_preserve_bytes_and_never_cross_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture.bin");
        let mut vault = Vault::temporary();
        let session = Session {
            server: "https://example.invalid".into(),
            token: "sample".into(),
            epoch: Uuid::new_v4().to_string(),
            team_id: "test".into(),
            member_id: "a".into(),
            expires_at: (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        };
        vault.set(Some(session.clone())).unwrap();
        let client = Client {
            vault: Mutex::new(vault),
            attempt: AtomicU64::new(0),
            private_dir: None,
            updates: tokio::sync::Mutex::new(()),
        };
        let select = |bytes: &[u8], keep: &[String]| {
            std::fs::write(&path, bytes).unwrap();
            client
                .pick(&session.epoch, keep, |_| Ok(path.clone()))
                .unwrap()["upload_id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let read = |id: &str| {
            let mut v = json!({"upload_id":id});
            client.attach(&session.epoch, &mut v)?;
            Ok::<_, Error>(v["content_base64"].clone())
        };
        let one = select(b"one", &[]);
        let two = select(b"two", std::slice::from_ref(&one));
        assert_eq!(read(&one).unwrap(), STANDARD.encode(b"one"));
        assert_eq!(read(&two).unwrap(), STANDARD.encode(b"two"));
        select(b"three", std::slice::from_ref(&one));
        assert!(read(&two).is_err());
        assert!(read(&one).is_ok());
        client.forget(&session.epoch).unwrap();
        assert!(client.lock().unwrap().uploads.is_empty());
        assert!(read(&one).is_err());
    }
    #[test]
    fn malformed_metadata_and_mismatched_bytes_are_not_delivered() {
        let mut reply = json!({"material":{"id":"a","version":1,"kind":"attachment","size":2,
            "sha256":digest(&[1,2]),"filename":"trial.bin"},"content_base64":STANDARD.encode([1,2])});
        assert!(check(&reply, "a", 1).is_ok());
        assert!(check(&reply, "a", 2).is_err());
        reply["content_base64"] = json!(STANDARD.encode([1, 3]));
        assert_eq!(check(&reply, "a", 1).unwrap_err().code, "integrity");
        for bad in [
            "../file",
            "C:\\private",
            "name:stream",
            "nul.ini",
            "com1",
            "..",
            "file.",
        ] {
            assert!(name(bad).is_err());
        }
    }
}
