//! C7 SQLite 滚动备份：VACUUM INTO 到 db 同级 backups/ 目录，命名
//! workbench-YYYYMMDD-HHMMSS.db，轮换保留最新 5 份（只认该命名模式，用户手放文件不动）。
//! - 启动自动备份仅 GUI 进程（lib.rs setup 迁移完成后起后台线程跑 run_auto_backup；
//!   --mcp 模式不触发，避免双进程同时 VACUUM）；开关 settings.backup.enabled（默认开）。
//! - 备份/轮换任何失败只记 workbench.log，绝不阻断启动（run_auto_backup 内部全兜底）。
//! - WAL 并发：VACUUM INTO 在 WAL 模式下照常可用，与 GUI/MCP 短连接的读写并发
//!   由 connect() 的 busy_timeout 兜底等待。

use rusqlite::Connection;
use std::path::{Path, PathBuf};

use crate::log_line;

/// 轮换保留份数（v3.1-plan S3：保留最新 5 份）
pub const KEEP: usize = 5;

/// 备份目录：db 文件同级 backups/
pub fn backup_dir(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

/// 备份文件名：workbench-YYYYMMDD-HHMMSS.db（与 export/json.rs 同一时间戳口径）
fn timestamp() -> String {
    crate::db::now_ts().chars().filter(|c| c.is_ascii_digit()).collect()
}

/// 是否本工具产出的可轮换备份文件：严格 `workbench-YYYYMMDD-HHMMSS.db`，
/// 同秒撞名只允许 `-<数字>` 后缀。`workbench-personal.db` 等用户文件绝不被轮换删除。
fn is_backup_file_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("workbench-").and_then(|s| s.strip_suffix(".db")) else {
        return false;
    };
    let mut parts = rest.split('-');
    let Some(first) = parts.next() else { return false };
    // 实际写入格式 `workbench-YYYYMMDDHHMMSS.db`；兼容旧文档口径的
    // `YYYYMMDD-HHMMSS.db`（以及同秒 `-N` 后缀），但绝不宽泛匹配任意 workbench-*。
    if first.len() == 14 && first.chars().all(|c| c.is_ascii_digit()) {
        return match (parts.next(), parts.next()) {
            (None, None) => true,
            (Some(suffix), None) => !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()),
            _ => false,
        };
    }
    if first.len() != 8 || !first.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let Some(time) = parts.next() else { return false };
    if time.len() != 6 || !time.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, None) => true,
        (Some(suffix), None) => !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// settings.backup.enabled：缺省开；"0" / "false"（忽略大小写与空白）视为关。
pub fn backup_enabled(conn: &Connection) -> bool {
    crate::domain::settings::get(conn, "backup.enabled")
        .ok()
        .flatten()
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v == "0" || v == "false")
        })
        .unwrap_or(true)
}

/// 备份 + 轮换，返回备份文件完整路径。备份本体与命令层共用此实现。
pub fn backup_with_rotation(conn: &Connection, db_path: &Path) -> anyhow::Result<PathBuf> {
    let dir = backup_dir(db_path);
    std::fs::create_dir_all(&dir)?;
    // 同秒连点/连启会撞名：-1、-2… 递增后缀避让（VACUUM INTO 遇到已存在目标会失败）
    let mut target = dir.join(format!("workbench-{}.db", timestamp()));
    let mut n = 0;
    while target.exists() {
        n += 1;
        target = dir.join(format!("workbench-{}-{}.db", timestamp(), n));
    }
    // VACUUM INTO 不接受参数绑定，路径按 SQL 字面量规则转义单引号
    let dest = target.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{dest}'"))?;
    rotate(&dir, KEEP)?;
    Ok(target)
}

/// 滚动删除：只处理 backups/ 下符合 workbench-*.db 命名的常规文件，
/// 文件名内嵌时间戳，字典序即时间序，保留最新 keep 份，其余删除。
fn rotate(dir: &Path, keep: usize) -> anyhow::Result<()> {
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            is_backup_file_name(&name).then_some(name)
        })
        .collect();
    names.sort_unstable_by(|a, b| b.cmp(a)); // 新 → 旧
    for old in names.iter().skip(keep) {
        std::fs::remove_file(dir.join(old))?;
    }
    Ok(())
}

/// 启动自动备份入口（GUI setup 后台线程调用）：开关关闭则跳过；
/// 打开连接、备份、轮换任何一步失败都只记 workbench.log，绝不向上传播。
pub fn run_auto_backup(db_path: &Path) {
    let conn = match crate::db::connect(db_path) {
        Ok(c) => c,
        Err(e) => {
            log_line(&format!("[backup] 打开数据库失败，跳过启动备份: {e:#}"));
            return;
        }
    };
    if !backup_enabled(&conn) {
        log_line("[backup] backup.enabled 已关闭，跳过启动备份");
        return;
    }
    match backup_with_rotation(&conn, db_path) {
        Ok(p) => log_line(&format!("[backup] 启动备份完成: {}", p.display())),
        Err(e) => log_line(&format!("[backup] 启动备份失败（不影响使用）: {e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 临时目录里的真实文件库（db::connect 全 PRAGMA，与生产同路径）
    fn file_db(tmp: &tempfile::TempDir) -> PathBuf {
        tmp.path().join("workbench.db")
    }

    fn open_db(path: &Path) -> crate::db::GuardedConnection {
        crate::db::open_initialized(path).unwrap()
    }

    fn backup_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| is_backup_file_name(n))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn backup_creates_openable_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('backup.marker', 'C7')",
            [],
        )
        .unwrap();

        let path = backup_with_rotation(&conn, &db).unwrap();
        assert!(path.exists());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("workbench-") && name.ends_with(".db"),
            "命名不符合 workbench-YYYYMMDD-HHMMSS.db: {name}"
        );
        assert_eq!(path.parent().unwrap(), backup_dir(&db));

        // 备份可直接打开查询，数据完整（裸开，不附加任何 PRAGMA，保持备份文件原样）
        let bak = Connection::open(&path).unwrap();
        let v: String = bak
            .query_row(
                "SELECT value FROM settings WHERE key='backup.marker'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(v, "C7");
    }

    #[test]
    fn rotation_keeps_latest_five() {
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        for _ in 0..6 {
            backup_with_rotation(&conn, &db).unwrap();
        }
        let dir = backup_dir(&db);
        let names = backup_files(&dir);
        assert_eq!(names.len(), KEEP, "6 次备份后应恰剩 {KEEP} 份: {names:?}");
    }

    #[test]
    fn rotation_ignores_foreign_files() {
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        let dir = backup_dir(&db);
        std::fs::create_dir_all(&dir).unwrap();
        // 用户手放的杂物：同后缀但非本工具命名、同前缀但非 .db、同名目录
        std::fs::write(dir.join("my-notes.db"), b"x").unwrap();
        std::fs::write(dir.join("workbench-readme.txt"), b"x").unwrap();
        std::fs::write(dir.join("workbench-personal.db"), b"x").unwrap();
        std::fs::write(dir.join("workbench-20261021.db"), b"x").unwrap();
        std::fs::create_dir(dir.join("workbench-old.db")).unwrap();

        for _ in 0..6 {
            backup_with_rotation(&conn, &db).unwrap();
        }
        assert!(dir.join("my-notes.db").exists());
        assert!(dir.join("workbench-readme.txt").exists());
        assert!(dir.join("workbench-personal.db").exists());
        assert!(dir.join("workbench-20261021.db").exists());
        assert!(dir.join("workbench-old.db").is_dir());
        assert_eq!(backup_files(&dir).len(), KEEP);
    }

    #[test]
    fn backup_enabled_parsing() {
        let conn = crate::db::test_conn();
        assert!(backup_enabled(&conn), "缺省开");
        for on in ["1", "true", "on", ""] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup.enabled', ?1)",
                [on],
            )
            .unwrap();
            assert!(backup_enabled(&conn), "{on:?} 视为开");
        }
        for off in ["0", "false", "FALSE", " 0 "] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup.enabled', ?1)",
                [off],
            )
            .unwrap();
            assert!(!backup_enabled(&conn), "{off:?} 视为关");
        }
    }

    #[test]
    fn auto_backup_skips_when_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup.enabled', '0')",
            [],
        )
        .unwrap();
        drop(conn);

        run_auto_backup(&db);
        assert!(!backup_dir(&db).exists(), "关闭后不应生成 backups/ 目录");

        // 开启（缺省）→ 生成备份
        let conn = crate::db::connect(&db).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup.enabled', '1')",
            [],
        )
        .unwrap();
        drop(conn);
        run_auto_backup(&db);
        assert_eq!(backup_files(&backup_dir(&db)).len(), 1);
    }

    #[test]
    fn backup_with_live_concurrent_connection() {
        // 模拟 GUI 常驻连接存活（MCP 短连接经 busy_timeout 等待的场景由
        // busy_timeout + WAL 保证）：另起长连接不关，备份照常成功
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        let other = crate::db::connect(&db).unwrap();
        other
            .execute(
                "INSERT INTO settings (key, value) VALUES ('concurrent', 'alive')",
                [],
            )
            .unwrap();
        let path = backup_with_rotation(&conn, &db).unwrap();
        let bak = Connection::open(&path).unwrap();
        let v: String = bak
            .query_row("SELECT value FROM settings WHERE key='concurrent'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "alive");
    }

    #[test]
    fn same_second_backups_do_not_collide() {
        let tmp = tempfile::tempdir().unwrap();
        let db = file_db(&tmp);
        let conn = open_db(&db);
        let p1 = backup_with_rotation(&conn, &db).unwrap();
        let p2 = backup_with_rotation(&conn, &db).unwrap();
        assert_ne!(p1, p2, "同秒第二次备份应避让撞名");
        assert!(p2.file_name().unwrap().to_string_lossy().contains('-'));
    }
}
