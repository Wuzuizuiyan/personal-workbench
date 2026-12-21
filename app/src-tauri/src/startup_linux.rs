//! Linux 桌面单实例。抽象套接字随最后一个句柄释放，不在磁盘留下旧锁。
use sha2::{Digest, Sha256};
use std::io;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::Path;

pub fn mode() -> anyhow::Result<&'static str> {
    Ok("unavailable")
}

pub fn set_mode(_: &str) -> anyhow::Result<()> {
    anyhow::bail!("请在 Linux 桌面环境中管理登录启动")
}

#[derive(Clone, Copy, PartialEq)]
pub enum Launch {
    Manual,
    Tray,
}

impl Launch {
    // 即便从旧快捷方式传入 --tray，也不能让窗口在无托盘桌面上丢失。
    pub fn from_args(_: impl Iterator<Item = String>) -> Self {
        Self::Manual
    }
}

pub fn claim(path: &Path, _: Launch) -> io::Result<Option<UnixDatagram>> {
    let uid = std::fs::metadata("/proc/self")?.uid();
    let path = std::path::absolute(path)?;
    let hash = Sha256::digest(path.as_os_str().as_encoded_bytes());
    let address = SocketAddr::from_abstract_name(format!("com.workbench.app-{uid}-{hash:x}"))?;
    match UnixDatagram::bind_addr(&address) {
        Ok(socket) => Ok(Some(socket)),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            let sender = UnixDatagram::unbound()?;
            sender.set_nonblocking(true)?;
            sender.send_to_addr(b"show", &address)?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub fn listen(socket: UnixDatagram, app: tauri::AppHandle) -> io::Result<()> {
    std::thread::Builder::new()
        .name("show-workbench".into())
        .spawn(move || {
            let mut message = [0u8; 5];
            while let Ok(n) = socket.recv(&mut message) {
                if &message[..n] == b"show" {
                    crate::tray::show_main_window(&app);
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_and_reclaim_only_the_same_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("工作台.db");
        let first = claim(&path, Launch::Manual).unwrap().unwrap();
        let other = claim(&dir.path().join("other"), Launch::Manual).unwrap().unwrap();
        assert!(claim(&path, Launch::Manual).unwrap().is_none());
        let mut bytes = [0; 5];
        first.set_nonblocking(true).unwrap();
        other.set_nonblocking(true).unwrap();
        assert_eq!(first.recv(&mut bytes).unwrap(), 4);
        assert_eq!(&bytes[..4], b"show");
        assert_eq!(other.recv(&mut bytes).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(first);
        assert!(claim(&path, Launch::Manual).unwrap().is_some());
        assert!(Launch::from_args(["--login", "--tray"].into_iter().map(String::from)) == Launch::Manual);
    }
}
