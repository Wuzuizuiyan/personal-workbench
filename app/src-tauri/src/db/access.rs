//! 跨进程数据访问门（Windows 文件共享语义，Linux 文件共享锁与独占锁）。
//!
//! - 普通连接：共享打开 `<db>.access.lock`（读/写/删除共享），guard 与 `Connection` 同生命周期；
//! - 维护：独占打开同一文件（share=0），必须等所有普通连接 drop 才能成功；
//! - 维护持有时，新普通连接立即失败（fail-closed），不会留下 TOCTOU 空窗。
//!
//! 另有两个短门：`.start.lock`（维护关闭“新轮启动/认领”）与 `.maintenance.lock`
//! （维护 owner + 崩溃自动释放），均由 `maintenance` 使用。

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

#[cfg(windows)]
const SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
/// restore journal 只允许有界读取；超过即 fail-closed，绝不整文件无界读入。
const MAX_RESTORE_JOURNAL_BYTES: u64 = 256 * 1024;

#[cfg(windows)]
const ERROR_SHARING_VIOLATION: i32 = 32;

pub fn access_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.access.lock", db_path.display()))
}

pub fn start_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.start.lock", db_path.display()))
}

pub fn owner_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.maintenance.lock", db_path.display()))
}

pub struct AccessGuard {
    _file: File,
}

pub(super) fn is_sharing_violation(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    { e.kind() == std::io::ErrorKind::WouldBlock }
    #[cfg(windows)]
    { e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) }
}

fn open_shared(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(windows)]
    opts.share_mode(SHARE_READ_WRITE_DELETE);
    let file = opts.open(path)?;
    #[cfg(unix)]
    file.try_lock_shared()?;
    Ok(file)
}

pub(super) fn open_exclusive(path: &Path) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(windows)]
    opts.share_mode(0);
    let file = opts.open(path)?;
    #[cfg(unix)]
    file.try_lock()?;
    Ok(file)
}

/// 与 backup::journal_path 同一约定：DB 同目录固定文件名。
pub fn restore_journal_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name("workbench.restore-journal.json")
}

/// 在已持有 `.access.lock` 共享/启动门后检查 restore journal。
/// 存在即拒绝普通访问，直到 startup recovery 清除；committed 也不在此放行。
fn reject_if_restore_journal(db_path: &Path) -> anyhow::Result<()> {
    use std::io::Read;
    let path = restore_journal_path(db_path);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(anyhow::anyhow!("检查 restore journal 失败: {e}")),
    };
    if !meta.file_type().is_file() {
        return Err(anyhow::anyhow!(
            "restore journal 不是普通文件，拒绝数据访问: {}",
            path.display()
        ));
    }
    if meta.len() > MAX_RESTORE_JOURNAL_BYTES {
        return Err(anyhow::anyhow!(
            "restore journal 超过 {} 字节上限，拒绝数据访问: {}",
            MAX_RESTORE_JOURNAL_BYTES,
            path.display()
        ));
    }
    let f = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(anyhow::anyhow!("读取 restore journal 失败: {e}")),
    };
    let mut buf = Vec::new();
    f.take(MAX_RESTORE_JOURNAL_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| anyhow::anyhow!("读取 restore journal 失败: {e}"))?;
    if buf.len() as u64 > MAX_RESTORE_JOURNAL_BYTES {
        return Err(anyhow::anyhow!(
            "restore journal 读取超限，拒绝数据访问: {}",
            path.display()
        ));
    }
    serde_json::from_slice::<serde_json::Value>(&buf)
        .map_err(|e| anyhow::anyhow!("restore journal 损坏/不完整，拒绝数据访问: {e}"))?;
    Err(anyhow::anyhow!(
        "存在未清理的 restore journal，数据访问关闭；请先执行启动恢复: {}",
        path.display()
    ))
}
/// 普通数据访问：持有到 Connection drop；维护独占期间返回明确错误。
pub fn shared(db_path: &Path) -> anyhow::Result<AccessGuard> {
    match open_shared(&access_path(db_path)) {
        Ok(file) => {
            reject_if_restore_journal(db_path)?;
            Ok(AccessGuard { _file: file })
        }
        Err(e) if is_sharing_violation(&e) => Err(anyhow::anyhow!(
            "工作台正在维护（备份/恢复），数据访问暂时关闭"
        )),
        Err(e) => Err(anyhow::anyhow!("打开数据访问门失败: {e}")),
    }
}

/// 维护数据独占门：等待所有共享 guard 退出；超时/取消 fail-closed。
pub fn exclusive(
    db_path: &Path,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<AccessGuard> {
    let path = access_path(db_path);
    let deadline = Instant::now() + timeout;
    loop {
        if cancel
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            .unwrap_or(false)
        {
            return Err(anyhow::anyhow!("维护等待数据访问门已取消"));
        }
        match open_exclusive(&path) {
            Ok(file) => return Ok(AccessGuard { _file: file }),
            Err(e) if is_sharing_violation(&e) => {
                if Instant::now() >= deadline {
                    return Err(anyhow::anyhow!(
                        "等待所有数据连接/文件操作退出超时（仍有句柄未释放）"
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(anyhow::anyhow!("取得维护数据独占门失败: {e}")),
        }
    }
}

/// 调度器“开始/认领”短门：维护独占时返回 None，调度器不得启动新轮。
pub fn try_start_shared(db_path: &Path) -> anyhow::Result<Option<AccessGuard>> {
    match open_shared(&start_path(db_path)) {
        Ok(file) => {
            reject_if_restore_journal(db_path)?;
            Ok(Some(AccessGuard { _file: file }))
        }
        Err(e) if is_sharing_violation(&e) => Ok(None),
        Err(e) => Err(anyhow::anyhow!("打开轮次启动门失败: {e}")),
    }
}

/// 维护关闭新轮启动门（独占；等待正在认领的短 guard 退出）。
pub fn start_exclusive(
    db_path: &Path,
    timeout: Duration,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<AccessGuard> {
    let path = start_path(db_path);
    let deadline = Instant::now() + timeout;
    loop {
        if cancel
            .map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            .unwrap_or(false)
        {
            return Err(anyhow::anyhow!("维护等待新轮启动门已取消"));
        }
        match open_exclusive(&path) {
            Ok(file) => return Ok(AccessGuard { _file: file }),
            Err(e) if is_sharing_violation(&e) => {
                if Instant::now() >= deadline {
                    return Err(anyhow::anyhow!("等待新轮启动/认领结束超时"));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(anyhow::anyhow!("关闭新轮启动门失败: {e}")),
        }
    }
}

/// 仅用于 `ensure_writable` 的瞬时探测（真实写入必须依赖 Connection 的 guard）。
pub fn probe_writable(db_path: &Path) -> bool {
    shared(db_path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_blocks_exclusive_until_drop() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("workbench.db");
        let a = shared(&db).unwrap();
        let err = exclusive(&db, Duration::from_millis(120), None)
            .err()
            .expect("共享 guard 未释放时维护必须超时");
        assert!(err.to_string().contains("超时"), "{err}");
        drop(a);
        let excl = exclusive(&db, Duration::from_secs(2), None).unwrap();
        assert!(shared(&db).is_err(), "维护独占期间新连接必须 fail-closed");
        drop(excl);
        assert!(shared(&db).is_ok());
    }

    fn write_journal(db: &Path, body: &[u8]) {
        std::fs::write(restore_journal_path(db), body).unwrap();
    }

    #[test]
    fn restore_journal_blocks_shared_start_and_probe_until_removed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("workbench.db");
        write_journal(&db, br#"{"format":"wb-restore-v1","state":"files"}"#);
        assert!(shared(&db).is_err(), "journal 存在时普通连接必须拒绝");
        assert!(try_start_shared(&db).is_err(), "启动门不得绕过 journal 闸门");
        assert!(!probe_writable(&db), "probe 不得绕过 journal 闸门");
        // committed 也不自行放行，必须等 startup recovery 清理。
        write_journal(&db, br#"{"format":"wb-restore-v1","state":"committed"}"#);
        assert!(shared(&db).is_err());

        // exclusive 仍可取得，供恢复进程处理 journal。
        let guard = exclusive(&db, Duration::from_secs(2), None).unwrap();
        std::fs::remove_file(restore_journal_path(&db)).unwrap();
        drop(guard);
        assert!(shared(&db).is_ok());
        assert!(try_start_shared(&db).unwrap().is_some());
        assert!(probe_writable(&db));
    }

    #[test]
    fn corrupt_and_oversize_restore_journal_fail_closed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("workbench.db");
        write_journal(&db, b"not-json");
        let err = shared(&db).err().expect("journal 必须拒绝").to_string();
        assert!(err.contains("损坏") || err.contains("不完整"), "{err}");

        write_journal(&db, &vec![b'x'; (MAX_RESTORE_JOURNAL_BYTES + 1) as usize]);
        let err = shared(&db).err().expect("journal 必须拒绝").to_string();
        assert!(err.contains("上限") || err.contains("超限"), "{err}");
        // 仍可 exclusive 清理/恢复。
        let g = exclusive(&db, Duration::from_secs(2), None).unwrap();
        std::fs::remove_file(restore_journal_path(&db)).unwrap();
        drop(g);
        assert!(shared(&db).is_ok());
    }

    #[test]
    fn restore_journal_child_after_lock_release_is_rejected() {
        let Ok(db) = std::env::var("WORKBENCH_ACCESS_CHILD_DB") else {
            return;
        };
        let db = PathBuf::from(db);
        assert!(shared(&db).is_err(), "独立进程必须仍被 journal 拒绝");
        assert!(try_start_shared(&db).is_err());
        assert!(!probe_writable(&db));
    }

    #[test]
    fn restore_journal_blocks_independent_process_after_lock_release() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("workbench.db");
        write_journal(&db, br#"{"format":"wb-restore-v1","state":"replacing"}"#);
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(&exe)
            .args([
                "db::access::tests::restore_journal_child_after_lock_release_is_rejected",
                "--exact",
                "--nocapture",
            ])
            .env("WORKBENCH_ACCESS_CHILD_DB", &db)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "独立子进程应确认 journal 拒绝普通写/启动");
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("独立子进程超时（有界 10s）");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let g = exclusive(&db, Duration::from_secs(2), None).unwrap();
        std::fs::remove_file(restore_journal_path(&db)).unwrap();
        drop(g);
        assert!(shared(&db).is_ok());
    }
    #[test]
    fn start_gate_blocks_new_claims() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("workbench.db");
        let g = start_exclusive(&db, Duration::from_secs(1), None).unwrap();
        assert!(try_start_shared(&db).unwrap().is_none());
        drop(g);
        assert!(try_start_shared(&db).unwrap().is_some());
    }
}
