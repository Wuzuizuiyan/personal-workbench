use crate::{db, store};
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, DatabaseName, OpenFlags};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

/// A service-owned leaf under an operator-provisioned volume. The business
/// account only needs the socket, never the data directory.
fn private_dir(dir: &Path) -> Result<()> {
    if !dir.as_os_str().is_empty() {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(dir)?;
    }
    Ok(())
}

pub fn init(db: &Path, empty: bool) -> Result<()> {
    private_dir(db.parent().context("需要持久目录")?)?;
    store::initialize(db, empty)
}

fn verify(path: &Path) -> Result<()> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure!(
        c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
        "完整性检查失败"
    );
    ensure!(
        !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |r| r.get::<_, bool>(0)
        )?,
        "存在无效引用"
    );
    let st = store::state(&c)?;
    let seq = c.query_row("SELECT COALESCE(max(seq),0) FROM server_log", [], |r| {
        r.get::<_, i64>(0)
    })?;
    ensure!(seq == st.cursor, "日志版本不一致");
    Ok(())
}
pub fn snapshot(db: &Path, dest: &Path) -> Result<()> {
    ensure!(!dest.exists(), "快照已存在");
    let staged = dest.with_extension(format!("{}.part", db::new_id()));
    db::connect(db)?.backup(DatabaseName::Main, &staged, None)?;
    let copy = Connection::open(&staged)?;
    // Snapshots must be self-contained and never carry live enrollment codes.
    copy.execute_batch("PRAGMA journal_mode=DELETE; DELETE FROM server_codes;")?;
    drop(copy);
    verify(&staged)?;
    fs::rename(staged, dest)?;
    Ok(())
}
pub fn rotate(db: &Path, dir: &Path) -> Result<()> {
    private_dir(dir)?;
    // The first scheduled backup should contain the enrolled workspace.
    if store::state(&db::connect(db)?)?.phase != "ready" {
        return Ok(());
    }
    let now = db::business_now();
    for (prefix, fmt, keep) in [("daily-", "%Y-%m-%d", 7), ("weekly-", "%G-W%V", 4)] {
        let dest = dir.join(format!("{prefix}{}.db", now.format(fmt)));
        if dest.exists() {
            let copy = Connection::open_with_flags(&dest, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            if store::state(&copy)?.phase == "empty" {
                drop(copy);
                let saved = dir.join(format!("pre-enrollment-{}.db", db::new_id()));
                fs::rename(&dest, saved)?;
            }
        }
        if !dest.exists() {
            snapshot(db, &dest)?;
            let mut backups = vec![];
            for f in fs::read_dir(dir)? {
                let f = f?;
                let name = f.file_name().to_string_lossy().into_owned();
                if f.file_type()?.is_file()
                    && name.starts_with(prefix)
                    && name.ends_with(".db")
                    && name.len() == dest.file_name().unwrap().len()
                    && name[prefix.len()..name.len() - 3]
                        .chars()
                        .all(|x| x.is_ascii_digit() || x == '-' || x == 'W')
                {
                    backups.push(f.path());
                }
            }
            backups.sort();
            for file in backups.iter().rev().skip(keep) {
                fs::remove_file(file)?;
            }
        }
    }
    Ok(())
}

// Restore is deliberately to an unused path. No in-place destructive CLI restore.
pub fn restore(source: &Path, dest: &Path) -> Result<()> {
    ensure!(!dest.exists(), "恢复需要空目录");
    private_dir(dest.parent().context("需要恢复目录")?)?;
    verify(source)?;
    let staging = dest.with_extension(format!("{}.restore", db::new_id()));
    fs::copy(source, &staging)?;
    let c = db::connect(&staging)?;
    migrate_server(&c)?;
    c.execute_batch(
        "BEGIN IMMEDIATE; DELETE FROM server_codes; DELETE FROM server_devices;
        DELETE FROM server_receipts;",
    )?;
    c.execute("UPDATE sync_state SET epoch=?1 WHERE id=1", [db::new_id()])?;
    c.execute_batch("COMMIT; PRAGMA wal_checkpoint(TRUNCATE);")?;
    drop(c);
    verify(&staging)?;
    fs::rename(staging, dest)?;
    Ok(())
}
fn migrate_server(c: &Connection) -> Result<()> {
    db::migrate::run(c)?;
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('server_log') WHERE name='received_at')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        c.execute_batch("ALTER TABLE server_log ADD COLUMN received_at INTEGER;")?;
    }
    Ok(())
}
pub fn prepare(path: &Path, backups: &Path) -> Result<()> {
    let c = db::connect(path)?;
    let version: i64 = c.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version < i64::from(db::migrate::LATEST_VERSION) {
        private_dir(backups)?;
        snapshot(
            path,
            &backups.join(format!("pre-upgrade-{}.db", db::new_id())),
        )?;
    }
    migrate_server(&c)?;
    c.execute_batch("PRAGMA journal_mode=WAL;")?;
    verify(path)?;
    Ok(())
}
pub fn issue(path: &Path) -> Result<String> {
    let c = db::connect(path)?;
    let code = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    c.execute("DELETE FROM server_codes WHERE expires<unixepoch()", [])?;
    c.execute(
        "INSERT INTO server_codes(digest,expires) VALUES(?1,unixepoch()+600)",
        [store::digest(&code)],
    )?;
    Ok(code)
}
pub fn devices(path: &Path) -> Result<()> {
    let c = db::connect(path)?;
    let mut q = c.prepare("SELECT id,name,created,revoked FROM server_devices ORDER BY created")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        println!(
            "{}",
            serde_json::json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
                  "created":r.get::<_,String>(2)?,"revoked":r.get::<_,bool>(3)?})
        );
    }
    Ok(())
}
pub fn revoke(path: &Path, id: &str) -> Result<()> {
    let c = db::connect(path)?;
    ensure!(
        c.execute("UPDATE server_devices SET revoked=1 WHERE id=?1", [id])? == 1,
        "没有匹配的设备"
    );
    Ok(())
}

pub fn configured(key: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os(key)
            .filter(|s| !s.is_empty())
            .context(key.to_string())?,
    ))
}
