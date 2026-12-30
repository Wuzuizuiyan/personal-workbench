use super::releases::{bounded, valid_name};
use super::{Candidate, Source, SUMS};
use anyhow::{ensure, Context, Result};
use reqwest::{Response, Url};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(serde::Serialize)]
pub struct Saved {
    path: String,
    message: String,
}

pub(super) fn checksum<'a>(text: &'a str, name: &str) -> Result<&'a str> {
    let mut expected = None;
    for line in text.lines() {
        let Some((hash, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let rest = rest.trim();
        if rest.strip_prefix('*').unwrap_or(rest) != name {
            continue;
        }
        ensure!(
            expected.is_none()
                && hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
            "SHA256SUMS.txt 中的校验值无效或重复"
        );
        expected = Some(hash);
    }
    expected.context("SHA256SUMS.txt 中找不到目标文件")
}

// Always use a fresh child directory. A failed transfer (including cancellation)
// must never remove or replace a previous download with the same name.
struct Partial {
    path: PathBuf,
    committed: bool,
}
impl Drop for Partial {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
            if let Some(dir) = self.path.parent() {
                let _ = fs::remove_dir(dir);
            }
        }
    }
}

pub(super) async fn store(
    root: &Path,
    name: &str,
    expected: &str,
    mut response: Response,
) -> Result<PathBuf> {
    ensure!(valid_name(name), "更新文件名不合法");
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "下载更新失败，HTTP {}",
        response.status()
    );
    let announced = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .map(|v| v.to_str()?.parse::<u64>().map_err(anyhow::Error::from))
        .transpose()?;
    const MAX: u64 = 512 * 1024 * 1024;
    ensure!(announced.is_none_or(|n| n <= MAX), "更新包过大");
    fs::create_dir_all(root)?;
    let dir = root.join(format!("workbench-{}", crate::db::new_id()));
    fs::create_dir(&dir)?;
    let dest = dir.join(name);
    let path = dir.join(format!("{name}.part"));
    let file = File::create_new(&path).inspect_err(|_| {
        let _ = fs::remove_dir(&dir);
    })?;
    let mut temp = Partial {
        path,
        committed: false,
    };
    let mut writer = BufWriter::with_capacity(128 * 1024, file);
    let mut digest = Sha256::new();
    let mut size = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("下载中断")?
    {
        size += chunk.len() as u64;
        ensure!(size <= MAX, "更新包过大");
        writer.write_all(&chunk)?;
        digest.update(&chunk);
    }
    ensure!(
        announced.is_none_or(|n| n == size),
        "下载中断，更新包长度不符"
    );
    ensure!(
        size > 0 && format!("{:x}", digest.finalize()) == expected,
        "SHA-256 校验失败，已丢弃下载文件"
    );
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    fs::rename(&temp.path, &dest).context("无法保存校验通过的更新包")?;
    temp.committed = true;
    Ok(dest)
}

// The transport is short lived. Tests can supply in-memory responses without
// creating a listener or running an installer.
pub(super) async fn transfer<F, R>(
    root: &Path,
    name: &str,
    sums: Url,
    file: Url,
    mut get: F,
) -> Result<PathBuf>
where
    F: FnMut(Url) -> R,
    R: std::future::Future<Output = Result<Response>>,
{
    ensure!(valid_name(name), "更新文件名不合法");
    let response = get(sums)
        .await
        .with_context(|| format!("无法下载 {SUMS}"))?;
    let bytes = bounded(response, 256 * 1024).await?;
    let expected = checksum(
        std::str::from_utf8(&bytes).context("无法读取 SHA256SUMS.txt")?,
        name,
    )?;
    let response = get(file).await.context("下载更新包失败")?;
    store(root, name, expected, response).await
}

pub(super) async fn fetch(
    source: &Source,
    update: &Candidate,
    sums: Url,
    file: Url,
) -> Result<Saved> {
    let root = if source.mock {
        std::env::temp_dir().join("workbench-update-test")
    } else {
        dirs::download_dir().context("未找到系统下载目录")?
    };
    let client = source.client(true)?;
    let path = transfer(&root, &update.file_name, sums, file, |url| {
        let request = client.get(url);
        async move { Ok(request.send().await.map_err(reqwest::Error::without_url)?) }
    })
    .await?;
    let message = if update.plugin_id.is_some() {
        "SHA-256 校验通过。请前往插件管理手动导入并审批启用。".to_owned()
    } else if source.mock || cfg!(test) {
        "SHA-256 校验通过。测试模式只保存文件。".to_owned()
    } else {
        install(&path, &update.file_name).with_context(|| {
            format!(
                "校验通过，无法打开安装程序或目录。文件保存在 {}",
                path.display()
            )
        })?
    };
    Ok(Saved {
        path: path.display().to_string(),
        message,
    })
}

#[cfg(windows)]
fn install(path: &Path, _name: &str) -> Result<String> {
    std::process::Command::new(path).spawn()?;
    Ok("SHA-256 校验通过，已启动安装程序。请按安装向导操作。".into())
}

#[cfg(target_os = "linux")]
fn install(path: &Path, name: &str) -> Result<String> {
    let parent = path.parent().context("无法定位下载目录")?;
    let opened = std::process::Command::new("xdg-open").arg(parent).spawn();
    let hint = if opened.is_ok() {
        "已请求打开下载目录。"
    } else {
        "请手动打开下载目录。"
    };
    Ok(format!(
        "SHA-256 校验通过。{hint}在该目录的终端运行 sudo apt install ./{name}"
    ))
}
