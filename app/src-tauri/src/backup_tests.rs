//! 备份恢复专项测试：真实迁移到 V7、子进程强杀后的启动回滚。
#![cfg(test)]

use crate::backup;
use crate::db;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn v7_db(tmp: &tempfile::TempDir) -> PathBuf {
    let path = tmp.path().join("workbench.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    db::migrate::apply_through(&conn, 7).unwrap();
    let now = "2026-10-21 10:00:00";
    conn.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('old-board','旧板块','#123456',0,?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO todos (id,board_id,title,note,created_at,updated_at)
         VALUES ('old-todo','old-board','旧待办','旧内容',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_roster (id,name,kind,enabled,config_json,created_at,updated_at)
         VALUES ('old-agent','旧 Pi','pi',1,'{}',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions (id,agent_id,title,created_at,updated_at)
         VALUES ('old-session','old-agent','旧会话',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id,session_id,role,content,created_at,updated_at)
         VALUES ('old-message','old-session','user','旧消息',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_roster (id,name,kind,enabled,config_json,created_at,updated_at)
         VALUES ('old-cli','旧 CLI','cli',0,'{}',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions (id,agent_id,title,native_session_ref,created_at,updated_at)
         VALUES ('old-cli-session','old-cli','旧 CLI 会话','kimi-resume-abc',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO settings (key,value) VALUES ('theme','dark')",
        [],
    )
    .unwrap();
    for (k, v) in [
        ("skills.dir", tmp.path().join("skills").display().to_string()),
        ("plugins.dir", tmp.path().join("plugins").display().to_string()),
        ("export_dir", tmp.path().join("exports").display().to_string()),
    ] {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![k, v],
        )
        .unwrap();
    }
    for d in ["skills", "plugins", "exports"] {
        std::fs::create_dir_all(tmp.path().join(d)).unwrap();
    }
    drop(conn);
    path
}

#[test]
fn real_v7_backup_then_v9_restore_existing_content() {
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let path = v7_db(&tmp);
    let pkg = backup::pre_upgrade_backup(&path).unwrap();
    let p = backup::preview_backup(&path, &pkg).unwrap();
    assert_eq!(p.schema_version, 7);
    assert!(p.can_restore);
    assert!(p.table_counts.contains_key("messages"));
    let c = db::raw_connect(&path).unwrap();
    db::migrate::run(&c).unwrap();
    let ver: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(ver, i64::from(crate::db::migrate::LATEST_VERSION));
    drop(c);
    let r = backup::restore_backup(
        &path,
        &pkg,
        &p.package_sha256,
        "v7-test",
        Duration::from_secs(20),
        None,
    )
    .unwrap();
    assert_eq!(r.status, "restored");
    let c = db::raw_connect(&path).unwrap();
    let title: String = c
        .query_row("SELECT title FROM todos WHERE id='old-todo'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(title, "旧待办");
    let msg: String = c
        .query_row("SELECT content FROM messages WHERE id='old-message'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(msg, "旧消息");
    let theme: String = c
        .query_row("SELECT value FROM settings WHERE key='theme'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(theme, "dark");
    let legacy_ref: String = c
        .query_row(
            "SELECT native_session_ref FROM sessions WHERE id='old-cli-session'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_ref, "kimi-resume-abc");
    assert!(!path.with_file_name("workbench.restore-journal.json").exists());
}

#[test]
fn old_uncooperative_writer_blocks_consistent_snapshot() {
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let path = v7_db(&tmp);
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    writer
        .execute("UPDATE settings SET value='dirty' WHERE key='theme'", [])
        .unwrap();
    let err = backup::pre_upgrade_backup(&path).unwrap_err();
    assert!(
        err.to_string().contains("locked") || err.to_string().contains("忙") || err.to_string().contains("database"),
        "旧写进程必须让 VACUUM 明确失败: {err}"
    );
    writer.execute_batch("ROLLBACK;").unwrap();
    drop(writer);
}

// 与并行运行的 Pi 文件测试共用 TEST_ENV_LOCK。临时目录销毁前恢复进程环境。
struct RootOverride(&'static str, Option<std::ffi::OsString>);

impl RootOverride {
    fn new(key: &'static str, path: &std::path::Path) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, path);
        Self(key, previous)
    }
}

impl Drop for RootOverride {
    fn drop(&mut self) {
        match self.1.take() {
            Some(value) => std::env::set_var(self.0, value),
            None => std::env::remove_var(self.0),
        }
    }
}

#[test]
fn legacy_db_child_crash_after_db_replace_can_recover() {
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let pi_root = tmp.path().join("pi");
    let archive_root = tmp.path().join("archives");
    std::fs::create_dir_all(&pi_root).unwrap();
    std::fs::create_dir_all(&archive_root).unwrap();
    let _pi_env = RootOverride::new("WORKBENCH_PI_ROOT", &pi_root);
    let _archive_env = RootOverride::new("WORKBENCH_ARCHIVE_ROOT", &archive_root);
    let old = v7_db(&tmp);
    let old_sha = format!("{:x}", Sha256::digest(std::fs::read(&old).unwrap()));
    let db_path = tmp.path().join("current.db");
    let _ = db::open_initialized(&db_path).unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    for (k, v) in [
        ("skills.dir", tmp.path().join("skills").display().to_string()),
        ("plugins.dir", tmp.path().join("plugins").display().to_string()),
        ("export_dir", tmp.path().join("exports").display().to_string()),
    ] {
        c.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![k, v],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('must-survive','必须保留','#222222',0,'2026-10-21 10:00:00','2026-10-21 10:00:00')",
        [],
    )
    .unwrap();
    drop(c);
    let exe = std::env::current_exe().unwrap();
    let status = std::process::Command::new(exe)
        .args([
            "--ignored",
            "--exact",
            "backup_tests::child_restore_crash_after_db_replace",
            "--nocapture",
        ])
        .env("WORKBENCH_BACKUP_CHILD_DB", &db_path)
        .env("WORKBENCH_BACKUP_CHILD_PKG", &old)
        .env("WORKBENCH_BACKUP_CHILD_SHA", &old_sha)
        .env("WORKBENCH_BACKUP_TEST_CRASH", "after_db")
        .status()
        .unwrap();
    assert!(!status.success());
    assert!(db::connect(&db_path).is_err(), "legacy db journal 必须 fail-closed");
    backup::recover_pending_restore(&db_path).unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    let survive: i64 = c
        .query_row("SELECT COUNT(*) FROM boards WHERE id='must-survive'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(survive, 1, "legacy .db 崩溃必须回滚恢复前 DB");
}

#[test]
#[ignore]
fn child_restore_crash_after_db_replace() {
    let Ok(db_path) = std::env::var("WORKBENCH_BACKUP_CHILD_DB") else {
        return;
    };
    let Ok(pkg) = std::env::var("WORKBENCH_BACKUP_CHILD_PKG") else {
        return;
    };
    let Ok(sha) = std::env::var("WORKBENCH_BACKUP_CHILD_SHA") else {
        return;
    };
    let _ = backup::restore_backup(
        std::path::Path::new(&db_path),
        std::path::Path::new(&pkg),
        &sha,
        "child-crash",
        Duration::from_secs(30),
        None,
    );
    panic!("child restore must be killed by test failpoint");
}

#[test]
fn child_crash_after_db_replace_rolls_back_on_startup() {
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let pi_root = tmp.path().join("pi");
    std::fs::create_dir_all(&pi_root).unwrap();
    let _pi_env = RootOverride::new("WORKBENCH_PI_ROOT", &pi_root);
    let archive_root = tmp.path().join("archives");
    std::fs::create_dir_all(&archive_root).unwrap();
    let _archive_env = RootOverride::new("WORKBENCH_ARCHIVE_ROOT", &archive_root);
    let db_path = tmp.path().join("workbench.db");
    let _ = db::open_initialized(&db_path).unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    c.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('current-board','当前板块','#000000',0,'2026-10-21 10:00:00','2026-10-21 10:00:00')",
        [],
    )
    .unwrap();
    for (k, v) in [
        ("skills.dir", tmp.path().join("skills").display().to_string()),
        ("plugins.dir", tmp.path().join("plugins").display().to_string()),
        ("export_dir", tmp.path().join("exports").display().to_string()),
    ] {
        c.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![k, v],
        )
        .unwrap();
        std::fs::create_dir_all(tmp.path().join(k.split('.').next().unwrap())).unwrap();
    }
    std::fs::create_dir_all(tmp.path().join("exports")).unwrap();
    drop(c);
    let pkg = tmp.path().join("snapshot.json");
    let created = backup::create_backup(
        &db_path,
        &pkg,
        "full",
        "child-parent",
        Duration::from_secs(10),
        None,
    )
    .unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    c.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('after-board','恢复前新增','#111111',0,'2026-10-21 10:00:01','2026-10-21 10:00:01')",
        [],
    )
    .unwrap();
    drop(c);

    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(exe)
        .args([
            "--ignored",
            "--exact",
            "backup_tests::child_restore_crash_after_db_replace",
            "--nocapture",
        ])
        .env("WORKBENCH_BACKUP_CHILD_DB", &db_path)
        .env("WORKBENCH_BACKUP_CHILD_PKG", &pkg)
        .env("WORKBENCH_BACKUP_CHILD_SHA", &created.package_sha256)
        .env("WORKBENCH_BACKUP_TEST_CRASH", "after_db")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.wait();
    assert!(status.is_some(), "child 超时未退出");
    assert!(!status.unwrap().success(), "child 必须在 DB 替换后异常退出");
    assert!(
        db::connect(&db_path).is_err(),
        "journal 存在时普通连接必须 fail-closed"
    );

    backup::recover_pending_restore(&db_path).unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    let after: i64 = c
        .query_row("SELECT COUNT(*) FROM boards WHERE id='after-board'", [], |r| r.get(0))
        .unwrap();
    let old: i64 = c
        .query_row("SELECT COUNT(*) FROM boards WHERE id='current-board'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, 1, "启动恢复必须回滚到恢复前 DB");
    assert_eq!(old, 1);
    assert!(!db_path.with_file_name("workbench.restore-journal.json").exists());
}
