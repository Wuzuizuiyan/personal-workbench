//! 文件归属以首次生成时记录的原始字节摘要为准，不通过标题或 Markdown 格式猜测。
use super::{export_root, period, render_report, subdir};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(io::Error::other("报告或生成记录不是普通文件")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn digest(file: &mut File) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn create(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut out = File::create_new(path)?;
    out.write_all(data)?;
    out.sync_all()
}

/// 同目录替换。写入失败保留旧文件，内容和摘要之间中断则下次拒绝覆盖。
fn replace(path: &Path, data: &[u8], expected: Option<&str>) -> io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", crate::db::new_id()));
    let result = create(&tmp, data).and_then(|()| {
        // 临时文件落盘期间编辑器可能以重命名方式保存，替换前按路径再核对一次。
        if let Some(previous) = expected {
            if !regular(path)? || digest(&mut File::open(path)?)? != previous {
                return Err(io::Error::other("报告已变化，已取消替换"));
            }
        }
        fs::rename(&tmp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// 仅环比受影响时不补建。None 表示跳过，显式导出时由命令向用户提示。
pub(super) fn write(
    conn: &Connection,
    kind: &str,
    key: &str,
    existing_only: bool,
) -> anyhow::Result<Option<PathBuf>> {
    period::period_date_range(kind, key)?;
    let root = export_root(conn);
    let reports = root.join("reports");
    let dir = reports.join(subdir(kind)?);
    let path = dir.join(format!("{key}.md"));
    let state = root.join(".workbench-reports");
    let stamp = state.join(format!("{kind}-{key}.sha256"));
    if existing_only && !regular(&path)? {
        return Ok(None);
    }
    fs::create_dir_all(&state)?;
    // GUI 和本机 MCP 共用此锁。取得锁之后才读库，避免迟到的旧快照覆盖新报告。
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.join("export.lock"))?;
    lock.lock()?;
    let existed = regular(&path)?;
    if !existed && existing_only {
        return Ok(None);
    }
    let md = render_report(conn, kind, key)?;
    let hash = format!("{:x}", Sha256::digest(md.as_bytes()));
    if existed {
        if !regular(&stamp)? || fs::metadata(&stamp)?.len() != 64 {
            return Ok(None);
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0x1 | 0x4); // 允许读和原子替换，拒绝并发写。
        }
        let mut old = options.open(&path)?;
        let previous = digest(&mut old)?;
        if fs::read(&stamp)? != previous.as_bytes() {
            return Ok(None);
        }
        if previous == hash {
            return Ok(Some(path));
        }
        replace(&path, md.as_bytes(), Some(&previous))?;
    } else {
        fs::create_dir_all(&dir)?;
        create(&path, md.as_bytes())?;
    }
    replace(&stamp, hash.as_bytes(), None)?;
    Ok(Some(path))
}
