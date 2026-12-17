//! Windows 登录启动与主窗口唤回。仅 GUI 领取实例，MCP 和命令行工具保持独立。
use anyhow::{bail, ensure, Result};
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE},
};
use winreg::{
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
    RegKey,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "个人工作台";

fn available() -> bool {
    !cfg!(any(test, debug_assertions, feature = "desktop-review"))
        && [
            "WORKBENCH_DATA_DIR",
            "WORKBENCH_DB_PATH",
            "WORKBENCH_REVIEW_ENTRY",
            "WORKBENCH_PI_ROOT",
        ]
        .iter()
        .all(|key| std::env::var_os(key).is_none())
}

fn command(exe: &str, mode: &str) -> Result<Option<String>> {
    let suffix = match mode {
        "off" => return Ok(None),
        "window" => "--login",
        "tray" => "--login --tray",
        _ => bail!("不支持的登录启动方式"),
    };
    let value = format!("\"{exe}\" {suffix}");
    ensure!(
        value.encode_utf16().count() < 260,
        "安装路径过长，无法登记登录启动项"
    );
    Ok(Some(value))
}

fn owner(value: &str, exe: &str) -> &'static str {
    for mode in ["window", "tray"] {
        if let Ok(Some(expected)) = command(exe, mode) {
            if expected.eq_ignore_ascii_case(value) {
                return mode;
            }
        }
    }
    "conflict"
}

fn read(key: &RegKey, exe: &str) -> Result<&'static str> {
    match key.get_value::<String, _>(NAME) {
        Ok(value) => Ok(owner(&value, exe)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok("off"),
        Err(e) => Err(e.into()),
    }
}

pub fn mode() -> Result<&'static str> {
    if !available() {
        return Ok("unavailable");
    }
    match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, KEY_QUERY_VALUE) {
        Ok(key) => read(&key, &std::env::current_exe()?.to_string_lossy()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok("off"),
        Err(e) => Err(e.into()),
    }
}

/// GUI 偏好页传入枚举，路径一律来自当前进程。同名的其他安装不能被覆盖或删除。
pub fn set_mode(mode: &str) -> Result<()> {
    ensure!(available(), "仅正式工作台可以设置登录启动");
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("无法读取程序路径"))?;
    let target = command(exe, mode)?;
    let root = RegKey::predef(HKEY_CURRENT_USER);
    let key = match root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE) {
        Ok(key) => key,
        Err(e) if e.kind() == ErrorKind::NotFound && target.is_none() => return Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => root.create_subkey(RUN)?.0,
        Err(e) => return Err(e.into()),
    };
    match read(&key, exe)? {
        "conflict" => bail!("同名启动项已被其他程序占用，未做更改"),
        current if current == mode => return Ok(()),
        _ => {}
    }
    match target {
        Some(value) => key.set_value(NAME, &value)?,
        None => key.delete_value(NAME)?,
    }
    ensure!(read(&key, exe)? == mode, "登录启动设置未生效");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Launch {
    Manual,
    Window,
    Tray,
}

impl Launch {
    pub fn from_args(mut args: impl Iterator<Item = String>) -> Self {
        if args.next().as_deref() != Some("--login") {
            return Self::Manual;
        }
        match args.next().as_deref() {
            None => Self::Window,
            Some("--tray") if args.next().is_none() => Self::Tray,
            _ => Self::Manual,
        }
    }
}

// 每个 Windows 会话和数据路径独立。自动复位事件会保留初始化期间到达的显示请求。
pub fn claim(path: &Path, launch: Launch) -> io::Result<Option<OwnedHandle>> {
    let hash = Sha256::digest(path.to_string_lossy().to_lowercase().as_bytes());
    let name: Vec<u16> = format!("Local\\PersonalWorkbench-{hash:x}\0")
        .encode_utf16()
        .collect();
    // SAFETY: name 是本次调用期间有效的 NUL 结尾宽字符串。创建成功后唯一所有权交给 OwnedHandle。
    let raw = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if !existing {
        return Ok(Some(handle));
    }
    // 登录任务晚于手动启动时不抢焦点，也不会将已有窗口重新隐藏。
    if launch == Launch::Manual && unsafe { SetEvent(handle.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(None)
}

pub fn listen(handle: OwnedHandle, app: tauri::AppHandle) -> io::Result<()> {
    std::thread::Builder::new()
        .name("show-workbench".into())
        .spawn(move || {
            // SAFETY: 线程持有事件句柄，等待期间不会被关闭。
            while unsafe { WaitForSingleObject(handle.as_raw_handle(), INFINITE) } == WAIT_OBJECT_0
            {
                crate::tray::show_main_window(&app);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_command_is_fixed_and_owned() {
        let exe = r"C:\有 空格\workbench.exe";
        let expected = r#""C:\有 空格\workbench.exe" --login --tray"#;
        assert_eq!(command(exe, "tray").unwrap().as_deref(), Some(expected));
        assert_eq!(owner(expected, exe), "tray");
        assert_eq!(owner(expected, "elsewhere"), "conflict");
        assert_eq!(owner(&format!("{expected} --mcp"), exe), "conflict");
        assert_eq!(command(exe, "off").unwrap(), None);
        assert!(command(exe, "--mcp").is_err());
        assert!(set_mode("tray").is_err());
    }

    #[test]
    fn only_explicit_login_can_hide() {
        let launch = |s: &str| Launch::from_args(s.split_whitespace().map(str::to_owned));
        assert_eq!(launch(""), Launch::Manual);
        assert_eq!(launch("--tray"), Launch::Manual);
        assert_eq!(launch("--login"), Launch::Window);
        assert_eq!(launch("--login --tray"), Launch::Tray);
        assert_eq!(launch("--login --tray x"), Launch::Manual);
    }

    #[test]
    fn manual_reopen_wakes_only_its_own_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let first = claim(dir.path(), Launch::Tray).unwrap().unwrap();
        let other = claim(&dir.path().join("other"), Launch::Manual)
            .unwrap()
            .unwrap();
        let wake =
            |h: &OwnedHandle| unsafe { WaitForSingleObject(h.as_raw_handle(), 0) } == WAIT_OBJECT_0;
        assert!(claim(dir.path(), Launch::Window).unwrap().is_none());
        assert!(!wake(&first));
        assert!(claim(dir.path(), Launch::Manual).unwrap().is_none());
        assert!(wake(&first));
        assert!(!wake(&other));
        assert!(!wake(&first));
    }
}
