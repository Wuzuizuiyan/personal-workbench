//! 维护两阶段门闩（备份/恢复）：跨进程内核锁，owner 崩溃由 OS 自动释放，无 TTL。
//!
//! 阶段 A（关闭新轮启动）：
//! 1. 取得维护 owner 锁（崩溃自动释放）；
//! 2. 独占“轮次启动/认领”短门——调度器不能 claim 新轮；
//! 3. 等运行中轮次/工具审批空闲（queued/待派发不算忙），审批/取消仍可进入数据库。
//!
//! 阶段 B（数据访问独占 + 一致冻结）：
//! 4. 独占 `<db>.access.lock`，等待所有 GUI/MCP/Pi/Skill 的 `GuardedConnection` 与
//!    文件操作 guard 退出；新连接 fail-closed；
//! 5. 用 raw owner 连接 `BEGIN IMMEDIATE` 冻结；释放时先回滚/关冻结，再释放独占门。
//!
//! 恢复整包替换可在 `release_frozen_keep_exclusive()` 后关闭 DB 连接、仍持有 access 门，
//! 完成文件替换后再 `release()`；不会出现“关冻结连接就放新连接进来”的窗口。

use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatchInfo {
    pub owner: String,
    pub reason: String,
    pub pid: u32,
    pub acquired_at: String,
}

pub struct KernelLock {
    path: PathBuf,
    file: File,
}

impl KernelLock {
    /// 无共享打开文件：第二个进程会得到 sharing violation；进程退出句柄自动关闭。
    fn acquire(path: &Path) -> anyhow::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(windows)]
        opts.share_mode(0);
        match opts.open(path) {
            Ok(file) => Ok(Some(Self {
                path: path.to_path_buf(),
                file,
            })),
            Err(e) if is_sharing_violation(&e) => Ok(None),
            Err(e) => Err(anyhow::anyhow!(
                "打开维护锁失败（{}）：{e}",
                path.display()
            )),
        }
    }

    fn write_info(&mut self, info: &LatchInfo) -> anyhow::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.set_len(0)?;
        self.file.write_all(serde_json::to_string(info)?.as_bytes())?;
        self.file.flush()?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn is_sharing_violation(e: &std::io::Error) -> bool {
    // ERROR_SHARING_VIOLATION = 32；部分环境以 permission denied(5) 呈现
    matches!(e.raw_os_error(), Some(32) | Some(5))
}

/// 维护锁文件与数据库同目录，确保同一 DB/数据根的两个进程竞争同一内核对象。
pub fn lock_path(db_path: &Path) -> PathBuf {
    db::access::owner_path(db_path)
}

pub fn scheduler_lock_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name("workbench.pi-scheduler.lock")
}

/// 只读判断维护 owner：成功打开 = 没有维护；sharing violation/其他错误按占用处理。
/// 损坏锁文件内容不参与判断，因此不会把真实持锁误判为未锁。
pub fn is_blocked_path(db_path: &Path) -> bool {
    match KernelLock::acquire(&lock_path(db_path)) {
        Ok(Some(_)) => false,
        Ok(None) => true,
        Err(_) => true,
    }
}

/// 公共入口的快速预检（真正边界由 `GuardedConnection` 持有到 drop）。
pub fn ensure_writable(db_path: &Path) -> anyhow::Result<()> {
    if !db::access::probe_writable(db_path) {
        return Err(anyhow::anyhow!(
            "工作台正在维护（备份/恢复），暂时不能写入；请稍后重试"
        ));
    }
    Ok(())
}

/// 直接从当前连接解析 main 数据库文件，避免 domain 层依赖环境变量。
pub fn ensure_writable_conn(conn: &Connection) -> anyhow::Result<()> {
    // 只有成功读出的空文件名才代表内存库。查询失败时保留错误，避免误放行。
    let path: String = conn.query_row(
        "SELECT file FROM pragma_database_list WHERE name='main'",
        [],
        |r| r.get(0),
    )?;
    if path.is_empty() {
        return Ok(());
    }
    ensure_writable(Path::new(&path))
}

/// 长生命周期 owner 锁（scheduler）；持有期间其他进程拿不到。
pub fn acquire_owner_lock(
    path: &Path,
    owner: &str,
    reason: &str,
) -> anyhow::Result<Option<KernelLock>> {
    let Some(mut lock) = KernelLock::acquire(path)? else {
        return Ok(None);
    };
    lock.write_info(&LatchInfo {
        owner: owner.to_string(),
        reason: reason.to_string(),
        pid: std::process::id(),
        acquired_at: db::now_ts(),
    })?;
    Ok(Some(lock))
}

pub struct MaintenanceGuard {
    // 声明顺序即 Drop 顺序：先关冻结连接，再放数据访问门，再放启动门，最后 owner。
    frozen: Option<Connection>,
    _access: db::access::AccessGuard,
    _start: db::access::AccessGuard,
    owner: KernelLock,
    db_path: PathBuf,
}

impl MaintenanceGuard {
    /// 两阶段：owner → 关闭新轮启动 → 等运行中空闲 → 数据独占门 → raw BEGIN IMMEDIATE。
    pub fn begin(
        db_path: &Path,
        owner: &str,
        reason: &str,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> anyhow::Result<Self> {
        let info = LatchInfo {
            owner: owner.to_string(),
            reason: reason.to_string(),
            pid: std::process::id(),
            acquired_at: db::now_ts(),
        };
        let Some(mut owner_lock) = KernelLock::acquire(&lock_path(db_path))? else {
            return Err(anyhow::anyhow!(
                "另一个进程正在维护（备份/恢复），请稍后重试"
            ));
        };
        owner_lock.write_info(&info)?;
        // 未清理 restore journal 时禁止通用维护入口绕过；只能 startup recovery 清理。
        if db::access::restore_journal_path(db_path).exists() {
            return Err(anyhow::anyhow!(
                "存在未清理的 restore journal，普通维护入口已关闭；请先执行启动恢复"
            ));
        }

        // A：先关新轮启动，已有轮次仍可读写 DB、审批/取消仍可达。
        let start = db::access::start_exclusive(db_path, timeout, cancel)?;
        let wait_conn = db::raw_connect(db_path)?;
        let wait_result = wait_idle(&wait_conn, timeout, cancel);
        drop(wait_conn);
        wait_result?;

        // B：独占所有实际数据连接/文件操作 guard；新连接此时 fail-closed。
        let access = db::access::exclusive(db_path, timeout, cancel)?;
        let frozen = db::raw_connect(db_path)?;
        frozen.execute_batch("BEGIN IMMEDIATE")?;
        Ok(Self {
            owner: owner_lock,
            _start: start,
            _access: access,
            db_path: db_path.to_path_buf(),
            frozen: Some(frozen),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn conn(&self) -> Option<&Connection> {
        self.frozen.as_ref()
    }

    /// 恢复整包替换：关闭冻结连接，但仍持有 start/access/owner 独占门。
    pub fn release_frozen_keep_exclusive(&mut self) {
        if let Some(c) = self.frozen.take() {
            let _ = c.execute_batch("ROLLBACK");
        }
    }

    /// 释放：先回滚/关闭冻结，再依次释放 access/start/owner。
    pub fn release(mut self) {
        self.release_frozen_keep_exclusive();
        let _ = self.owner.file.set_len(0);
        // 其余字段随 self drop：access → start → owner。
    }
}

impl Drop for MaintenanceGuard {
    fn drop(&mut self) {
        if let Some(c) = self.frozen.take() {
            let _ = c.execute_batch("ROLLBACK");
        }
    }
}

/// 活动工作：只把“正在执行/等工具审批”算忙。
/// queued 与待派发审批（任务还没开始）不阻塞维护，避免维护锁自己把队列变成永动机。
pub fn active_work(conn: &Connection) -> anyhow::Result<i64> {
    let mut n = 0i64;
    n += conn.query_row(
        "SELECT COUNT(*) FROM pi_turns
          WHERE status IN ('running','awaiting_approval') AND deleted=0",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    n += conn.query_row(
        "SELECT COUNT(*) FROM agent_tasks WHERE status='running' AND deleted=0",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    n += conn.query_row(
        "SELECT COUNT(*) FROM messages
          WHERE status IN ('pending','running') AND deleted=0",
        [],
        |r| r.get::<_, i64>(0),
    )?;
    Ok(n)
}

#[cfg(test)]
fn test_wait_signal(name: &str) {
    if let Ok(dir) = std::env::var("WORKBENCH_BACKUP_TEST_WAIT_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            let _ = std::fs::write(dir.join(name), b"signal");
        }
    }
}

pub fn wait_idle(
    conn: &Connection,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + timeout;
    #[cfg(test)]
    let mut observed_busy = false;
    loop {
        if let Some(c) = cancel {
            if c.load(Ordering::Relaxed) {
                #[cfg(test)]
                if observed_busy {
                    test_wait_signal("backup-cancelled");
                }
                return Err(anyhow::anyhow!("维护等待已取消"));
            }
        }
        let busy = active_work(conn)?;
        if busy == 0 {
            return Ok(());
        }
        #[cfg(test)]
        if !observed_busy {
            observed_busy = true;
            test_wait_signal("backup-waiting");
        }
        if Instant::now() >= deadline {
            return Err(anyhow::anyhow!("等待运行中任务空闲超时（可取消后重试）"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 最小维护窗口：取锁/等 idle/冻结 → 执行 → 释放。
pub fn with_latch<T>(
    db_path: &Path,
    owner: &str,
    reason: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    f: impl FnOnce(&Connection) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let guard = MaintenanceGuard::begin(db_path, owner, reason, timeout, cancel)?;
    let conn = guard
        .conn()
        .ok_or_else(|| anyhow::anyhow!("维护冻结连接缺失"))?;
    let result = f(conn);
    guard.release();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_probe_requires_a_readable_main_database() {
        let c = Connection::open_in_memory().unwrap();
        ensure_writable_conn(&c).unwrap();
        // 同名的临时表模拟目录读取失败，不能被当成内存库。
        c.execute_batch("CREATE TEMP TABLE pragma_database_list (name TEXT)").unwrap();
        assert!(ensure_writable_conn(&c).is_err());
    }

    fn file_db() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("workbench.db");
        let conn = db::open_initialized(&path).unwrap();
        drop(conn);
        (tmp, path)
    }

    struct WaitSignalEnv(Option<std::ffi::OsString>);
    impl WaitSignalEnv {
        fn set(dir: &Path) -> Self {
            let old = std::env::var_os("WORKBENCH_BACKUP_TEST_WAIT_DIR");
            std::env::set_var("WORKBENCH_BACKUP_TEST_WAIT_DIR", dir);
            Self(old)
        }
    }
    impl Drop for WaitSignalEnv {
        fn drop(&mut self) {
            match self.0.take() {
                Some(v) => std::env::set_var("WORKBENCH_BACKUP_TEST_WAIT_DIR", v),
                None => std::env::remove_var("WORKBENCH_BACKUP_TEST_WAIT_DIR"),
            }
        }
    }

    #[test]
    fn kernel_lock_no_ttl_and_corrupt_metadata_does_not_unlock() {
        let (_tmp, path) = file_db();
        let guard = MaintenanceGuard::begin(
            &path,
            "owner-1",
            "backup",
            Duration::from_secs(5),
            None,
        )
        .unwrap();
        assert!(is_blocked_path(&path));
        // 锁判断只看内核句柄，不解析可损坏的 DB/文件 JSON；持锁期间始终拒绝。
        std::thread::sleep(Duration::from_millis(250));
        assert!(is_blocked_path(&path));
        guard.release();
        assert!(!is_blocked_path(&path));
    }

    #[test]
    fn restore_journal_blocks_maintenance_begin_until_cleanup() {
        let (_tmp, path) = file_db();
        let journal = db::access::restore_journal_path(&path);
        std::fs::write(&journal, br#"{"format":"x","state":"files"}"#).unwrap();
        let err = match MaintenanceGuard::begin(
            &path,
            "journal-test",
            "backup",
            Duration::from_millis(300),
            None,
        ) {
            Ok(_) => panic!("journal 存在时不得开始维护"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("journal"), "{err}");
        std::fs::remove_file(&journal).unwrap();
        let guard = MaintenanceGuard::begin(
            &path,
            "journal-test",
            "backup",
            Duration::from_secs(2),
            None,
        )
        .unwrap();
        guard.release();
    }

    #[test]
    fn queued_does_not_block_idle_but_running_does_and_cancel_works() {
        let (_tmp, path) = file_db();
        let conn = db::connect(&path).unwrap();
        let agent = crate::domain::agents::create(
            &conn,
            &crate::domain::agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession {
                agent_id: agent.id,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let q = crate::pi::turns::enqueue(&conn, &sid, "queued", "chat", None).unwrap();
        // queued 不计忙：维护可立即通过
        wait_idle(&conn, Duration::from_millis(100), None).unwrap();
        // running 计忙：有运行中轮次时等待超时
        crate::pi::turns::claim(&conn, &q.id).unwrap();
        assert!(wait_idle(&conn, Duration::from_millis(150), None).is_err());
        let cancel = AtomicBool::new(true);
        assert!(wait_idle(&conn, Duration::from_secs(5), Some(&cancel))
            .unwrap_err()
            .to_string()
            .contains("取消"));
        crate::pi::turns::finish(
            &conn,
            &q.id,
            crate::pi::turns::INTERRUPTED,
            Some("test"),
        )
        .unwrap();
        wait_idle(&conn, Duration::from_secs(1), None).unwrap();
    }

    #[test]
    fn write_entry_rejected_while_maintenance_held_and_db_frozen() {
        let (_tmp, path) = file_db();
        let guard = MaintenanceGuard::begin(
            &path,
            "owner-2",
            "backup",
            Duration::from_secs(5),
            None,
        )
        .unwrap();
        assert!(ensure_writable(&path).is_err());
        assert!(db::connect(&path).is_err(), "维护独占期间新连接必须 fail-closed");
        // 另一个 raw owner 连接验证 DB 冻结（生产入口不会拿到 raw）
        let other = db::raw_connect(&path).unwrap();
        other.execute_batch("PRAGMA busy_timeout=150;").unwrap();
        let err = other.execute(
            "INSERT INTO settings (key, value) VALUES ('maintenance.test','x')",
            [],
        );
        assert!(err.is_err(), "维护冻结期间写入必须失败");
        guard.release();
        ensure_writable(&path).unwrap();
    }

    /// 双进程：子进程尝试获取同一维护锁，父进程持有期间必须失败。
    #[test]
    fn maintenance_lock_is_cross_process() {
        let (_tmp, path) = file_db();
        let guard = MaintenanceGuard::begin(
            &path,
            "owner-parent",
            "backup",
            Duration::from_secs(5),
            None,
        )
        .unwrap();
        let status = child_probe(&path);
        assert!(!status.success(), "父进程持锁时子进程必须拿不到维护锁");
        guard.release();
        let status = child_probe(&path);
        assert!(status.success(), "父进程释放后子进程应能取得锁");
    }

    fn child_test(name: &str) -> std::process::Command {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.creation_flags(CREATE_NO_WINDOW)
            .arg(format!("{module}::{name}"))
            .args(["--exact", "--nocapture"]);
        cmd
    }

    fn child_probe(path: &Path) -> std::process::ExitStatus {
        child_test("maintenance_child_probe")
            .env("WORKBENCH_MAINT_CHILD_DB", path)
            .status()
            .unwrap()
    }

    #[test]
    fn open_data_guard_prevents_snapshot_and_new_access_is_blocked_after_freeze() {
        let (_tmp, path) = file_db();
        let live = db::connect(&path).unwrap(); // 模拟一个未退出的 GUI/MCP 操作
        let err = MaintenanceGuard::begin(
            &path,
            "owner-guard",
            "backup",
            Duration::from_millis(250),
            None,
        )
        .err()
        .expect("已有连接 guard 时维护不得提前完成");
        assert!(err.to_string().contains("超时") || err.to_string().contains("等待"), "{err}");
        drop(live);
        let guard = MaintenanceGuard::begin(
            &path,
            "owner-guard",
            "backup",
            Duration::from_secs(3),
            None,
        )
        .unwrap();
        assert!(db::connect(&path).is_err(), "冻结后新读/写必须 fail-closed");
        guard.release();
    }

    #[test]
    fn release_frozen_still_holds_exclusive_for_file_replacement() {
        let (_tmp, path) = file_db();
        let mut guard = MaintenanceGuard::begin(
            &path,
            "owner-restore",
            "restore",
            Duration::from_secs(3),
            None,
        )
        .unwrap();
        guard.release_frozen_keep_exclusive();
        assert!(db::connect(&path).is_err(), "关冻结连接后仍不得放开 access 门");
        guard.release();
        assert!(db::connect(&path).is_ok());
    }

    #[test]
    fn awaiting_approval_can_be_cancelled_while_maintenance_waits() {
        let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_tmp, path) = file_db();
        let wait_dir = _tmp.path().join("maintenance-wait");
        std::fs::create_dir_all(&wait_dir).unwrap();
        let _wait_env = WaitSignalEnv::set(&wait_dir);
        let (sid, tid) = {
            let conn = db::connect(&path).unwrap();
            let agent = crate::domain::agents::create(
                &conn,
                &crate::domain::agents::NewAgent {
                    name: "Pi".into(),
                    kind: "pi".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            let sid = crate::domain::sessions::create(
                &conn,
                &crate::domain::sessions::NewSession {
                    agent_id: agent.id,
                    ..Default::default()
                },
            )
            .unwrap()
            .id;
            let t = crate::pi::turns::enqueue(&conn, &sid, "等审批", "chat", None).unwrap();
            crate::pi::turns::claim(&conn, &t.id).unwrap();
            assert!(crate::pi::turns::mark_awaiting(&conn, &t.id, "call-1").unwrap());
            (sid, t.id)
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let p = path.clone();
        let join = std::thread::spawn(move || {
            let result = MaintenanceGuard::begin(
                &p,
                "owner-wait",
                "backup",
                Duration::from_secs(5),
                None,
            )
            .map(|g| {
                g.release();
            })
            .map_err(|e| e.to_string());
            tx.send(result).unwrap();
        });
        // wait_idle 已在 owner/start 之后、确认有 active work 时写信号；
        // 不能用 is_blocked_path 当同步点——它本身会抢 owner 锁，和 begin 竞争。
        let signal = wait_dir.join("backup-waiting");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut early = None;
        while Instant::now() < deadline {
            if let Ok(result) = rx.try_recv() {
                early = Some(result);
                break;
            }
            if signal.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if let Some(Err(e)) = early {
            panic!("维护等待返回真实错误: {e}");
        }
        assert!(signal.exists(), "维护未进入等待信号: {}", signal.display());
        // 阶段 A owner 已持有后，审批取消入口仍必须能拿到普通连接。
        let c = db::connect(&path).expect("维护等待期间审批/取消连接必须可达");
        assert!(crate::pi::turns::finish(
            &c,
            &tid,
            crate::pi::turns::ABORTED,
            Some("cancel while maintenance waits"),
        )
        .unwrap());
        drop(c);
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => panic!("维护等待返回真实错误: {e}"),
            Err(e) => panic!("维护线程未在 5s 内返回: {e:?}"),
        }
        join.join().unwrap();
        let _ = sid;
    }

    #[test]
    fn maintenance_data_guard_child() {
        let Ok(path) = std::env::var("WORKBENCH_MAINT_HOLD_DB") else {
            return;
        };
        let ready = PathBuf::from(std::env::var("WORKBENCH_MAINT_READY").unwrap());
        let guard = db::connect(Path::new(&path)).unwrap();
        std::fs::write(ready, b"ready").unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        drop(guard);
    }

    #[test]
    fn cross_process_open_guard_blocks_maintenance_until_process_exits() {
        let (_tmp, path) = file_db();
        let ready = path.with_file_name("guard.ready");
        let mut child = child_test("maintenance_data_guard_child")
            .env("WORKBENCH_MAINT_HOLD_DB", &path)
            .env("WORKBENCH_MAINT_READY", &ready)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready.exists(), "子进程未打开数据 guard");
        let err = MaintenanceGuard::begin(
            &path,
            "parent",
            "backup",
            Duration::from_millis(250),
            None,
        )
        .err()
        .expect("另一进程持有数据 guard 时维护不得完成");
        assert!(
            err.to_string().contains("超时") || err.to_string().contains("等待"),
            "{err}"
        );
        assert!(child.wait().unwrap().success());
        let guard = MaintenanceGuard::begin(
            &path,
            "parent",
            "backup",
            Duration::from_secs(3),
            None,
        )
        .unwrap();
        guard.release();
    }

    #[test]
    fn maintenance_child_probe() {
        let Ok(path) = std::env::var("WORKBENCH_MAINT_CHILD_DB") else {
            return;
        };
        let path = PathBuf::from(path);
        let Some(lock) = acquire_owner_lock(&lock_path(&path), "child", "probe").unwrap() else {
            std::process::exit(2);
        };
        drop(lock);
    }

    #[test]
    fn scheduler_owner_lock_is_exclusive_and_released_on_drop() {
        let (_tmp, path) = file_db();
        let p = scheduler_lock_path(&path);
        let first = acquire_owner_lock(&p, "owner-1", "scheduler")
            .unwrap()
            .expect("first owner");
        assert!(
            acquire_owner_lock(&p, "owner-2", "scheduler")
                .unwrap()
                .is_none(),
            "同一数据根只能有一个 scheduler worker"
        );
        drop(first);
        assert!(
            acquire_owner_lock(&p, "owner-2", "scheduler")
                .unwrap()
                .is_some(),
            "owner 退出后 OS 必须释放锁"
        );
    }
}
