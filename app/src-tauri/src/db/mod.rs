//! 存储层：连接管理、迁移、种子数据。
//! 所有访问走短连接（WAL 下多进程安全），统一 PRAGMA 在 `connect()` 内设置。

pub mod access;
pub mod backup;
pub mod maintenance;
pub mod revision;
pub mod seed;

use rusqlite::Connection;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

/// 统一数据根（测试隔离，2026-10-21）：
/// - 环境变量 `WORKBENCH_DATA_DIR` 非空时作为全部可写派生目录的根（DB / skills / plugins / 导出）。
///   测试只需在**首次启动前**设置该变量，即可避免先污染真实文档目录再改 settings。
/// - 未设置时保持原行为：平台文档目录（不可得时回退 DB 同级目录，不按进程 CWD）。
pub fn data_root() -> PathBuf {
    data_root_from(std::env::var("WORKBENCH_DATA_DIR").ok().as_deref())
}

/// `data_root` 的纯函数内核（便于单测隔离分支）：空 / 纯空白环境值视为未设置。
pub fn data_root_from(env_value: Option<&str>) -> PathBuf {
    if let Some(v) = env_value {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    dirs::document_dir().unwrap_or_else(|| {
        db_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    })
}

/// 解析数据库文件路径：
/// 1. 环境变量 WORKBENCH_DB_PATH（测试 / 多实例覆盖，优先级最高）
/// 2. 环境变量 WORKBENCH_DATA_DIR 非空 → {root}/workbench.db
/// 3. {data_dir}/com.workbench.app/workbench.db
/// 从连接读主库文件路径（内存库返回 None）；Host native lease 用它显式绑定 DB。
pub(crate) fn conn_path(conn: &Connection) -> Option<PathBuf> {
    conn.query_row(
        "SELECT file FROM pragma_database_list WHERE name='main'",
        [],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .filter(|p| !p.trim().is_empty())
    .map(PathBuf::from)
}
pub fn db_path() -> PathBuf {
    if let Ok(p) = std::env::var("WORKBENCH_DB_PATH") {
        return PathBuf::from(p);
    }
    if let Ok(root) = std::env::var("WORKBENCH_DATA_DIR") {
        let root = root.trim();
        if !root.is_empty() {
            return PathBuf::from(root).join("workbench.db");
        }
    }
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("com.workbench.app").join("workbench.db")
}

/// 带数据访问门闩的连接：guard 与连接同生命周期，drop 连接才释放共享门。
/// 维护独占期间 `connect` 直接 fail-closed；不会在“检查后、写入前”留 TOCTOU。
pub struct GuardedConnection {
    conn: Connection,
    _gate: Option<access::AccessGuard>,
}

impl GuardedConnection {
    /// 操作上下文借用连接，不能比数据访问门存活更久。
    pub fn context(&self) -> workbench_core::db::Context<'_> {
        context(self)
    }
}

impl Deref for GuardedConnection {
    type Target = Connection;
    fn deref(&self) -> &Self::Target {
        &self.conn
    }
}
impl DerefMut for GuardedConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.conn
    }
}

/// 内部/维护 owner 的 raw 连接：跳过数据访问门。调用方必须自己持有独占门。
pub(crate) fn raw_connect(path: &std::path::Path) -> anyhow::Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA busy_timeout=5000;
         PRAGMA journal_mode=WAL;
         PRAGMA foreign_keys=ON;
         PRAGMA synchronous=FULL;",
    )?;
    Ok(conn)
}

/// 打开一个受门闩保护的短连接并设置统一 PRAGMA。
/// WAL：GUI 与 --mcp 进程并发读写同一库；busy_timeout 兜底写锁等待。
pub fn connect(path: &std::path::Path) -> anyhow::Result<GuardedConnection> {
    let gate = access::shared(path)?;
    let conn = raw_connect(path)?;
    Ok(GuardedConnection {
        conn,
        _gate: Some(gate),
    })
}

// 首次建库并发切换 WAL 时会短暂报 READONLY。普通业务写入不重试只读错误。
fn retry_initialization<T>(mut open: impl FnMut() -> anyhow::Result<T>) -> anyhow::Result<T> {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked, ReadOnly};
    use std::time::{Duration, Instant};

    let start = Instant::now();
    for _ in 1..20 {
        let error = match open() {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let code = error
            .downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code());
        if !matches!(code, Some(DatabaseBusy | DatabaseLocked | ReadOnly))
            || start.elapsed() >= Duration::from_secs(2)
        {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    open()
}

/// 打开连接并确保迁移与默认种子完成（GUI / MCP / CLI 共用入口）。
/// 多进程同时首次初始化同一新库时存在竞态（WAL 日志模式切换期的写锁），
/// 对初始化步骤做有限重试（WAL 并发读写本身由 busy_timeout 兜底）。
pub fn open_initialized(path: &std::path::Path) -> anyhow::Result<GuardedConnection> {
    // 恢复和成包是有副作用的维护动作，不进入重试闭包。
    crate::backup::recover_pending_restore(path)?;
    if path.is_file() {
        crate::updater::recover(path)?;
    }
    let (probe, current) = retry_initialization(|| {
        let probe = connect(path)?;
        let current: u32 = probe.pragma_query_value(None, "user_version", |r| r.get(0))?;
        Ok((probe, current))
    })?;
    let mut initial = if current > 0 && current < migrate::LATEST_VERSION {
        drop(probe);
        crate::backup::pre_upgrade_backup(path)?;
        None
    } else {
        Some(probe)
    };
    retry_initialization(|| {
        let conn = match initial.take() {
            Some(conn) => conn,
            None => connect(path)?,
        };
        migrate::run(&conn)?;
        seed::ensure_default_boards(&conn)?;
        Ok(conn)
    })
}

pub use workbench_core::db::{migrate, new_id, normalize_timestamp};
use workbench_core::db::Clock;

const CLOCK: Clock = Clock::Local;

pub fn context(c: &Connection) -> workbench_core::db::Context<'_> {
    workbench_core::db::Context::new(c, CLOCK)
        .with_session_check(|tx, id| crate::domain::sessions::get(tx, id).map(drop))
}

pub fn business_now() -> chrono::NaiveDateTime {
    CLOCK.now()
}

pub fn today() -> String {
    CLOCK.today()
}

pub fn now_ts() -> String {
    CLOCK.now_ts()
}

/// 测试专用连接：内存库 + 迁移 + `PRAGMA foreign_keys=ON`。
/// 与生产 `connect()` 同一外键口径——测试才能暴露 FK 违规（旧样板直开内存库不带 FK，
/// 约束形同虚设）；领域 / 导出层测试统一用它替代重复的 open_in_memory 样板。
/// migrate.rs 的测试除外（它测的就是迁移本身，需手工构造中间版本态）。
#[cfg(test)]
pub fn test_conn_guarded() -> GuardedConnection {
    GuardedConnection { conn: test_conn(), _gate: None }
}

pub fn test_conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::run(&conn).unwrap();
    conn
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R6：无歧义写法归一为规范形；歧义/自然语言/时区一律不猜（None）
    #[test]
    fn normalize_timestamp_only_unambiguous() {
        // 规范形与日期简写
        assert_eq!(normalize_timestamp("2026-10-05").as_deref(), Some("2026-10-05 12:00:00"));
        assert_eq!(normalize_timestamp("2026-1-5").as_deref(), Some("2026-01-05 12:00:00"));
        assert_eq!(normalize_timestamp("2026/10/5").as_deref(), Some("2026-10-05 12:00:00"));
        assert_eq!(normalize_timestamp("2026.1.5").as_deref(), Some("2026-01-05 12:00:00"));
        assert_eq!(normalize_timestamp("2026年1月5日").as_deref(), Some("2026-01-05 12:00:00"));
        assert_eq!(normalize_timestamp("20261005").as_deref(), Some("2026-10-05 12:00:00"));
        // 时间部分：空格 / T / 秒可省略 / 单位数小时
        assert_eq!(
            normalize_timestamp("2026-10-05 14:30").as_deref(),
            Some("2026-10-05 14:30:00")
        );
        assert_eq!(
            normalize_timestamp("2026-10-05T9:05:07").as_deref(),
            Some("2026-10-05 09:05:07")
        );
        assert_eq!(
            normalize_timestamp("  2026/1/5 8:00:00  ").as_deref(),
            Some("2026-01-05 08:00:00")
        );
        // 歧义 / 不可解析：不猜
        for bad in [
            "10/05/2026",
            "05.10.2026",
            "2026-13-01",
            "2026-02-30",
            "2026-10-05T14:30:00Z",
            "2026-10-05 14:30:00+08:00",
            "2026-10-05 14:30:00.123",
            "昨天下午",
            "2026-10",
            "2026-10-05 25:00:00",
            "",
        ] {
            assert!(normalize_timestamp(bad).is_none(), "{bad} 不应被猜测解析");
        }
    }

    /// 隔离：非空 WORKBENCH_DATA_DIR 原样作为统一根；空 / 纯空白 = 未设置（回落平台默认）。
    #[test]
    fn data_root_from_env_value() {
        let tmp = std::env::temp_dir().join("wb-data-root-unit");
        assert_eq!(data_root_from(Some(tmp.to_string_lossy().as_ref())), tmp);
        for blank in [None, Some(""), Some("   ")] {
            let got = data_root_from(blank);
            assert!(!got.as_os_str().is_empty(), "空白值应回落默认根");
            assert_ne!(got, PathBuf::from("."), "默认根不得是进程 CWD 占位");
        }
    }

    struct EnvRestore {
        key: &'static str,
        old: Option<std::ffi::OsString>,
    }
    impl EnvRestore {
        fn set(key: &'static str, value: &std::path::Path) -> Self {
            let old = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, old }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.old {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }

    fn isolate_roots(tmp: &tempfile::TempDir) -> Vec<EnvRestore> {
        let data = tmp.path().join("data");
        let pi = tmp.path().join("pi");
        let archive = tmp.path().join("archive");
        for dir in [&data, &pi, &archive] {
            std::fs::create_dir_all(dir).unwrap();
        }
        vec![
            EnvRestore::set("WORKBENCH_DATA_DIR", &data),
            EnvRestore::set("WORKBENCH_PI_ROOT", &pi),
            EnvRestore::set("WORKBENCH_ARCHIVE_ROOT", &archive),
        ]
    }

    fn make_v7(path: &std::path::Path) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrate::apply_through(&conn, 7).unwrap();
        let now = "2026-10-21 10:00:00";
        conn.execute(
            "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at) \
             VALUES ('preup-board','升级前板块','#123456',0,?1,?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO todos (id,board_id,title,note,created_at,updated_at) \
             VALUES ('preup-todo','preup-board','升级前待办','必须进升级前包',?1,?1)",
            [now],
        )
        .unwrap();
    }

    fn preupgrade_files(db: &std::path::Path) -> Vec<std::path::PathBuf> {
        let dir = db.parent().unwrap().join("backups");
        let Ok(rd) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut out: Vec<_> = rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.starts_with("workbench-full-pre-upgrade-"))
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn initialization_retries_transient_readonly_but_propagates_other_errors() {
        let mut attempts = 0;
        let result = retry_initialization(|| {
            attempts += 1;
            if attempts == 1 {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                    None,
                ).into());
            }
            Ok(42)
        });
        assert_eq!((attempts, result.unwrap()), (2, 42));
        let failure: anyhow::Result<()> = retry_initialization(|| {
            attempts += 1;
            anyhow::bail!("迁移内容有误")
        });
        assert!(failure.is_err());
        assert_eq!(attempts, 3);
    }

    #[test]
    fn concurrent_first_open_and_board_creation_keep_both_positions() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("new.db");
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for name in ["A", "B"] {
                let (path, start) = (&path, &start);
                scope.spawn(move || {
                    start.wait();
                    let conn = open_initialized(path).unwrap();
                    crate::domain::boards::create(&conn.context(), name, "#123456").unwrap();
                });
            }
        });
        let conn = connect(&path).unwrap();
        let rows = crate::domain::boards::list(&conn, true).unwrap();
        assert_eq!(rows.iter().map(|b| b.sort_order).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn open_initialized_backs_up_v7_before_upgrade_once() {
        let _env_lock = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let _env = isolate_roots(&tmp);
        let db_path = tmp.path().join("workbench.db");
        make_v7(&db_path);

        drop(open_initialized(&db_path).unwrap());
        let version = {
            let c = raw_connect(&db_path).unwrap();
            c.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap()
        };
        assert_eq!(version, migrate::LATEST_VERSION);
        assert_eq!(version, 16, "当前迁移应为 V16");

        let backups = preupgrade_files(&db_path);
        assert_eq!(backups.len(), 1, "旧 schema 升级前应生成一个完整包");
        let preview = crate::backup::preview_backup(&db_path, &backups[0]).unwrap();
        assert_eq!(preview.schema_version, 7, "升级前包必须保留 V7 快照");
        assert!(preview.can_restore);
        assert!(preview.table_counts.contains_key("todos"));
        assert!(backups[0].file_name().unwrap().to_string_lossy().ends_with(".json"));

        // 已是最新版本重开不得重复生成升级前包。
        drop(open_initialized(&db_path).unwrap());
        assert_eq!(preupgrade_files(&db_path).len(), 1, "重开不得重复备份");

        // 新空库不生成升级前完整包（独立目录，避免读到上面的 V7 备份）。
        let empty_dir = tmp.path().join("empty");
        std::fs::create_dir_all(&empty_dir).unwrap();
        let empty = empty_dir.join("workbench.db");
        drop(open_initialized(&empty).unwrap());
        assert!(preupgrade_files(&empty).is_empty(), "新库不做无用升级备份");
    }

    #[test]
    fn open_initialized_rejects_unrecoverable_restore_journal() {
        let _env_lock = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let _env = isolate_roots(&tmp);
        let db_path = tmp.path().join("workbench.db");
        make_v7(&db_path);
        let journal = access::restore_journal_path(&db_path);
        std::fs::write(&journal, b"{not-a-valid-journal").unwrap();

        let err = match open_initialized(&db_path) {
            Ok(_) => panic!("存在不可恢复 journal 时 open_initialized 必须拒绝"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("journal") || err.to_string().contains("恢复"),
            "拒绝原因应指向未清理恢复 journal：{err}"
        );
        let c = raw_connect(&db_path).unwrap();
        let version: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 7, "恢复 journal 失败时不得继续迁移");
    }

    #[test]
    fn open_initialized_respects_exclusive_gate_before_creating_new_db() {
        let _env_lock = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let _env = isolate_roots(&tmp);
        let db_path = tmp.path().join("new.db");
        let hold = access::exclusive(&db_path, std::time::Duration::from_millis(100), None).unwrap();
        assert!(!db_path.exists());
        assert!(
            open_initialized(&db_path).is_err(),
            "维护独占期间普通打开必须被 access 阻断"
        );
        assert!(!db_path.exists(), "阻断发生在任何 raw 创建/PRAGMA 之前");
        drop(hold);

        // 释放独占后，fresh 打开仍按原重试路径正常初始化。
        drop(open_initialized(&db_path).unwrap());
        assert!(db_path.exists());
    }
}
