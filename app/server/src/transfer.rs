//! Operator-only transfer of a verified backup over a private pipe.
//! No HTTP endpoint or MCP tool exposes storage or credentials.
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use workbench_server::{admin, db};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

const MAX_BYTES: u64 = 256 * 1024 * 1024;
fn private_path(folder: &Path) -> Result<Scratch> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    Ok(Scratch(
        folder.join(format!("transfer-{}.tmp", db::new_id())),
    ))
}

pub fn export(db_path: &Path, folder: &Path) -> Result<()> {
    ensure!(
        !io::stdout().is_terminal(),
        "请仅使用安全的二进制管道接收快照"
    );
    let staged = private_path(folder)?;
    admin::snapshot(db_path, &staged.0)?;
    let mut file = fs::File::open(&staged.0)?;
    let length = file.metadata()?.len();
    ensure!(length <= MAX_BYTES, "快照超过当前异机传输上限");
    let mut dest = io::stdout().lock();
    ensure!(io::copy(&mut file, &mut dest)? == length, "快照传输不完整");
    dest.flush()?;
    Ok(())
}

pub fn restore(dest: &Path) -> Result<()> {
    ensure!(
        !io::stdin().is_terminal() && !dest.exists(),
        "需要管道和全新恢复位置"
    );
    let staged = private_path(dest.parent().context("缺少恢复目录")?)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged.0)?;
    let size = io::copy(&mut io::stdin().lock().take(MAX_BYTES + 1), &mut file)?;
    ensure!((1..=MAX_BYTES).contains(&size), "无效快照长度");
    file.sync_all()?;
    drop(file);
    // Use the same integrity checks, epoch rollover and credential revocation.
    admin::restore(&staged.0, dest)
}
