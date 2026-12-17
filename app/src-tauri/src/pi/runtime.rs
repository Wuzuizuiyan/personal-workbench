//! 随包运行时定位与完整性校验：只允许 bundled Node + 锁版 SDK，绝不回退 PATH Node。
//!
//! 信任根：构建时把 `prepare-pi-runtime.mjs` 输出的 manifest sha256 固定进二进制
//! （`WORKBENCH_PI_RUNTIME_MANIFEST_SHA256` 编译期环境变量）；release 缺固定摘要 =
//! 安装损坏，直接拒绝启动。debug/测试允许 `WORKBENCH_PI_MANIFEST_SHA256` 运行时覆盖，
//! 但仍校验 node.exe / SDK entry / package-lock 的实际哈希与版本。

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const NODE_VERSION: &str = "22.22.2";
pub const NODE_ARCH: &str = "win-x64";
pub const NODE_EXE_SHA256: &str =
    "ae1a50511be58e987483fdbc12125407443926d2d394669ade2352776e920dd3";
pub const SDK_NAME: &str = "@earendil-works/pi-coding-agent";
pub const SDK_VERSION: &str = "1.3.0";

#[derive(Debug, Clone)]
pub struct RuntimeLayout {
    pub root: PathBuf,
    pub node_exe: PathBuf,
    pub sdk_entry: PathBuf,
    pub sdk_dir: PathBuf,
}

#[derive(Debug, Deserialize)]
struct ManifestNode {
    version: String,
    arch: String,
    #[serde(default)]
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct ManifestSdk {
    name: String,
    version: String,
    entry: String,
}

#[derive(Debug, Deserialize)]
struct ManifestLock {
    file: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    path: String,
    #[serde(default)]
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    node: ManifestNode,
    sdk: ManifestSdk,
    #[serde(rename = "packageLock")]
    package_lock: ManifestLock,
    #[serde(default)]
    files: Vec<ManifestFile>,
}

/// 运行时根：显式 env（开发/测试）→ dev 构建 app/pi-runtime/runtime → 安装态 Tauri resource_dir。
pub fn resolve_root(resource_dir: Option<&Path>) -> anyhow::Result<PathBuf> {
    // release 不接受运行时 env 替换：只允许安装态 resource_dir（或 debug 构建的 dev runtime）。
    #[cfg(any(debug_assertions, test))]
    if let Ok(v) = std::env::var("WORKBENCH_PI_RUNTIME") {
        let v = v.trim();
        if !v.is_empty() {
            return Ok(PathBuf::from(v));
        }
    }
    #[cfg(debug_assertions)]
    {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        if dev.join("RUNTIME_MANIFEST.json").exists() {
            return Ok(dev);
        }
    }
    let Some(res) = resource_dir else {
        return Err(anyhow::anyhow!(
            "找不到 Pi 运行时：首启资源目录未注册，且开发态 app/pi-runtime/runtime 不存在"
        ));
    };
    for candidate in [
        res.join("pi-runtime").join("runtime"),
        res.join("runtime"),
        res.join("pi-runtime"),
    ] {
        if candidate.join("RUNTIME_MANIFEST.json").exists() {
            return Ok(candidate);
        }
    }
    Err(anyhow::anyhow!(
        "找不到 Pi 运行时（resource_dir={}）；安装包缺少 pi-runtime/runtime，按安装损坏处理",
        res.display()
    ))
}

pub fn sha256_file(path: &Path) -> anyhow::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

fn find_file<'a>(m: &'a Manifest, rel: &str) -> Option<&'a ManifestFile> {
    m.files.iter().find(|f| f.path == rel)
}

/// 校验运行时。`full=true` 时逐文件核对 manifest（安装态/打包验收）；
/// 常规启动只核对核心哈希（node.exe / SDK entry / package-lock / 版本）。
pub fn verify(root: &Path, full: bool) -> anyhow::Result<RuntimeLayout> {
    let manifest_path = root.join("RUNTIME_MANIFEST.json");
    if !manifest_path.is_file() {
        return Err(anyhow::anyhow!(
            "Pi 运行时缺少 RUNTIME_MANIFEST.json（{}）",
            manifest_path.display()
        ));
    }
    let manifest_sha = sha256_file(&manifest_path)?;
    let pinned = option_env!("WORKBENCH_PI_RUNTIME_MANIFEST_SHA256")
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(expected) = pinned {
        if manifest_sha != expected {
            return Err(anyhow::anyhow!(
                "RUNTIME_MANIFEST.json 哈希与构建固定值不符（{} != {}）",
                manifest_sha,
                expected
            ));
        }
    } else {
        #[cfg(not(debug_assertions))]
        return Err(anyhow::anyhow!(
            "release 构建未固定 Pi runtime manifest 摘要，拒绝启动（安装损坏）"
        ));
        #[cfg(debug_assertions)]
        if let Ok(expected) = std::env::var("WORKBENCH_PI_MANIFEST_SHA256") {
            let expected = expected.trim();
            if !expected.is_empty() && expected != manifest_sha {
                return Err(anyhow::anyhow!(
                    "RUNTIME_MANIFEST.json 哈希与 WORKBENCH_PI_MANIFEST_SHA256 不符"
                ));
            }
        }
    }

    let raw = std::fs::read_to_string(&manifest_path)?;
    let manifest: Manifest = serde_json::from_str(&raw)
        .map_err(|e| anyhow::anyhow!("RUNTIME_MANIFEST.json 解析失败: {e}"))?;
    if manifest.node.version != NODE_VERSION || manifest.node.arch != NODE_ARCH {
        return Err(anyhow::anyhow!(
            "随包 Node 版本/架构不符：{} {}（期望 {} {}）",
            manifest.node.version,
            manifest.node.arch,
            NODE_VERSION,
            NODE_ARCH
        ));
    }
    if manifest.sdk.name != SDK_NAME || manifest.sdk.version != SDK_VERSION {
        return Err(anyhow::anyhow!(
            "随包 SDK 不符：{}@{}（期望 {}@{}）",
            manifest.sdk.name,
            manifest.sdk.version,
            SDK_NAME,
            SDK_VERSION
        ));
    }
    if manifest.sdk.entry.trim().is_empty() || manifest.sdk.entry.contains("..") {
        return Err(anyhow::anyhow!("RUNTIME_MANIFEST sdk.entry 非法"));
    }

    let node_exe = root.join("node").join("node.exe");
    if !node_exe.is_file() {
        return Err(anyhow::anyhow!("随包 node.exe 缺失：{}", node_exe.display()));
    }
    let sdk_entry = root.join(&manifest.sdk.entry);
    if !sdk_entry.is_file() {
        return Err(anyhow::anyhow!("SDK 入口缺失：{}", sdk_entry.display()));
    }
    let lock_path = root.join(&manifest.package_lock.file);
    if !lock_path.is_file() {
        return Err(anyhow::anyhow!("SDK package-lock 缺失：{}", lock_path.display()));
    }

    // 核心哈希：manifest 记录 vs 实际文件
    let node_actual = sha256_file(&node_exe)?;
    let node_record = find_file(&manifest, "node/node.exe")
        .ok_or_else(|| anyhow::anyhow!("manifest 未记录 node/node.exe"))?;
    if node_actual != node_record.sha256 {
        return Err(anyhow::anyhow!("随包 node.exe 哈希与 manifest 不符"));
    }
    if !manifest.node.sha256.is_empty() && node_actual != manifest.node.sha256 {
        return Err(anyhow::anyhow!("随包 node.exe 哈希与锁定值不符"));
    }
    #[cfg(not(debug_assertions))]
    if node_actual != NODE_EXE_SHA256 {
        return Err(anyhow::anyhow!("随包 node.exe 不是锁定的官方 Node 22.22.2"));
    }

    let entry_rel = manifest.sdk.entry.clone();
    let entry_actual = sha256_file(&sdk_entry)?;
    let entry_record = find_file(&manifest, &entry_rel)
        .ok_or_else(|| anyhow::anyhow!("manifest 未记录 SDK 入口 {entry_rel}"))?;
    if entry_actual != entry_record.sha256 {
        return Err(anyhow::anyhow!("SDK 入口哈希与 manifest 不符"));
    }
    let lock_actual = sha256_file(&lock_path)?;
    if lock_actual != manifest.package_lock.sha256 {
        return Err(anyhow::anyhow!("SDK package-lock 哈希与 manifest 不符"));
    }
    // 锁版 SDK 的真实包在 sdk/node_modules/<name>/package.json；sdk/package.json 是工作台
    // 运行时包装（worked-pi-runtime），不能代表 SDK 版本。
    let sdk_pkg = root
        .join("sdk")
        .join("node_modules")
        .join(SDK_NAME)
        .join("package.json");
    if sdk_pkg.is_file() {
        let pkg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&sdk_pkg)?)?;
        if pkg.get("version").and_then(|v| v.as_str()) != Some(SDK_VERSION) {
            return Err(anyhow::anyhow!("随包 SDK package.json 版本不符"));
        }
    } else {
        return Err(anyhow::anyhow!(
            "随包 SDK package.json 缺失：{}",
            sdk_pkg.display()
        ));
    }
    if !root.join("sdk").join("THIRD_PARTY_NOTICES.md").is_file() {
        return Err(anyhow::anyhow!("随包 SDK 第三方许可证声明缺失"));
    }

    if full {
        verify_all_files(root, &manifest)?;
    }

    Ok(RuntimeLayout {
        root: root.to_path_buf(),
        node_exe,
        sdk_entry,
        sdk_dir: root.join("sdk"),
    })
}

fn safe_manifest_rel(rel: &str) -> bool {
    if rel.is_empty() || rel.contains('\0') || rel.contains('\\') {
        return false;
    }
    let p = Path::new(rel);
    !p.is_absolute()
        && p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
        && !rel.split('/').any(|s| s.is_empty() || s == "." || s == "..")
}

fn is_link_or_reparse(p: &Path) -> bool {
    let Ok(md) = std::fs::symlink_metadata(p) else {
        return true;
    };
    if md.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

fn walk_files(root: &Path, rel: &str, out: &mut Vec<String>) -> anyhow::Result<()> {
    let dir = if rel.is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    for e in std::fs::read_dir(&dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let p = e.path();
        if is_link_or_reparse(&p) {
            return Err(anyhow::anyhow!(
                "运行时包含链接/重解析点，拒绝启动：{child_rel}"
            ));
        }
        let ft = e.file_type()?;
        if ft.is_dir() {
            walk_files(root, &child_rel, out)?;
        } else if ft.is_file() {
            out.push(child_rel);
        } else {
            return Err(anyhow::anyhow!(
                "运行时包含非普通文件，拒绝启动：{child_rel}"
            ));
        }
    }
    Ok(())
}

/// 正式启动：在可信 manifest 下校验**全部文件**（不只看 Node/入口），并拒绝
/// 重复 path、路径逃逸、符号链接/junction、缺失或多余文件。
fn verify_all_files(root: &Path, manifest: &Manifest) -> anyhow::Result<()> {
    let mut expected = std::collections::HashSet::<String>::new();
    for f in &manifest.files {
        let rel = f.path.trim();
        if !safe_manifest_rel(rel) {
            return Err(anyhow::anyhow!("manifest 含非法/逃逸路径：{}", f.path));
        }
        if !expected.insert(rel.to_string()) {
            return Err(anyhow::anyhow!("manifest 重复 path：{rel}"));
        }
        let p = root.join(rel);
        if !p.is_file() {
            return Err(anyhow::anyhow!("运行时文件缺失：{rel}"));
        }
        if is_link_or_reparse(&p) {
            return Err(anyhow::anyhow!("运行时文件是链接/重解析点：{rel}"));
        }
        if p.metadata()?.len() != f.size {
            return Err(anyhow::anyhow!("运行时文件大小不符：{rel}"));
        }
        if sha256_file(&p)? != f.sha256 {
            return Err(anyhow::anyhow!("运行时文件哈希不符：{rel}"));
        }
    }
    let mut actual = Vec::new();
    walk_files(root, "", &mut actual)?;
    actual.retain(|p| p != "RUNTIME_MANIFEST.json");
    for rel in actual {
        if !expected.remove(&rel) {
            return Err(anyhow::anyhow!("运行时包含 manifest 外文件：{rel}"));
        }
    }
    if !expected.is_empty() {
        let mut missing: Vec<_> = expected.into_iter().collect();
        missing.sort();
        return Err(anyhow::anyhow!(
            "运行时文件未落盘：{}",
            missing.join(", ")
        ));
    }
    Ok(())
}

static VERIFIED: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, (bool, RuntimeLayout)>>,
> = std::sync::OnceLock::new();

fn cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, (bool, RuntimeLayout)>> {
    VERIFIED.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 同进程已校验过的不可变运行时可复用；首次启动执行 full 校验。
pub fn verify_cached(root: &Path, full: bool) -> anyhow::Result<RuntimeLayout> {
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Ok(g) = cache().lock() {
        if let Some((was_full, l)) = g.get(&key) {
            if *was_full || !full {
                return Ok(l.clone());
            }
        }
    }
    let layout = verify(root, full)?;
    if let Ok(mut g) = cache().lock() {
        g.insert(key, (full, layout.clone()));
    }
    Ok(layout)
}
/// 快速可用性状态（不启动进程、不泄露密钥）。
pub fn availability(root: Option<&Path>) -> (bool, Option<String>) {
    let Some(root) = root else {
        return (false, Some("未找到 Pi 运行时".into()));
    };
    // 状态查询走缓存/核心校验，避免每 2 秒重 hash 15k 文件；真实启动用 full。
    match verify_cached(root, false) {
        Ok(_) => (true, None),
        Err(e) => (false, Some(format!("{e:#}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_manifest_is_explicit_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let err = verify(tmp.path(), false).unwrap_err().to_string();
        assert!(err.contains("RUNTIME_MANIFEST"), "{err}");
    }

    #[test]
    fn sha256_is_stable() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("x");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            sha256_file(&p).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// 若工作区已同步验收后的 SDK runtime（主 agent 同步产物，不提交），核对真实
    /// RUNTIME_MANIFEST 核心哈希与 SDK 版本；未同步时跳过。这证明 Rust 校验能接受
    /// 真实 manifest，但不声称真实模型端点端到端已跑。
    #[test]
    fn bundled_runtime_manifest_core_verifies_when_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        if !root.join("RUNTIME_MANIFEST.json").is_file() {
            return;
        }
        let layout = verify(&root, false).expect("真实 runtime manifest 核心校验应通过");
        assert_eq!(layout.sdk_entry.file_name().and_then(|s| s.to_str()), Some("main.mjs"));
        assert_eq!(layout.node_exe.file_name().and_then(|s| s.to_str()), Some("node.exe"));
    }
}
