//! 完整备份/恢复：一致 SQLite 快照 + Pi 原生/队列 + 工作台管理文件。
//!
//! 容器是单个 JSON 包（数据库/二进制以 Base64 编码），不手写 ZIP；所有长度、SHA-256、
//! 相对路径和格式版本在 manifest 中校验。创建/恢复实际使用 `db::maintenance` 两阶段
//! 门闩；恢复先自动完整备份，再 staging + journal + 整包替换，失败/崩溃可回滚。
//!
//! 安全边界：只读取显式管理根（Pi sessions/queue、skills、plugins、archives），
//! 不跟随根或任何子目录/文件链接/reparse，不打包 auth/密钥/日志/缓存/外部链接目标；
//! 恢复不回写包内旧绝对路径设置，不触碰活动锁文件。

use crate::db::{self, maintenance};
use crate::domain::{plugins, skills};
use crate::export::markdown::export_root;
use crate::pi::{manager, native, paths};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

pub const FORMAT: &str = "workbench-full-backup";
pub const FORMAT_VERSION: u32 = 1;
const MAX_PACKAGE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_FILE_BYTES: u64 = 768 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const MAX_DEPTH: usize = 64;
const LOCK_NAMES: &[&str] = &[".access.lock", ".start.lock", ".maintenance.lock"];
const EXTERNAL_SETTING_KEYS: &[&str] = &[
    "export_dir",
    "skills.dir",
    "plugins.dir",
    "agent.default_repo",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    /// pi | skills | plugins | archives
    pub category: String,
    /// 相对管理根的 `/` 分隔路径；绝不接受绝对路径/`..`
    pub path: String,
    pub length: u64,
    pub sha256: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileManifest {
    pub category: String,
    pub path: String,
    pub length: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootInfo {
    pub category: String,
    pub path: String,
    pub exists: bool,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub kind: String, // full | json
    pub app: String,
    pub created_at: String,
    pub schema_version: i64,
    pub change_revision: i64,
    pub table_counts: BTreeMap<String, usize>,
    pub files: Vec<FileManifest>,
    pub roots: Vec<RootInfo>,
    pub database_sha256: String,
    pub database_length: u64,
    pub total_file_bytes: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupPackage {
    pub manifest: Manifest,
    /// 兼容旧全量 JSON consumers 的顶层字段（新 full 仍保留 manifest）。
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub schema_version: i64,
    #[serde(default)]
    pub exported_at: String,
    pub tables: BTreeMap<String, Vec<Value>>,
    /// SQLite main DB 的一致副本
    pub database_base64: String,
    pub files: Vec<BackupFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupPreview {
    pub path: String,
    pub package_sha256: String,
    pub format: String,
    pub format_version: u32,
    pub kind: String,
    pub schema_version: i64,
    pub current_schema_version: i64,
    pub created_at: String,
    pub table_counts: BTreeMap<String, usize>,
    pub file_counts: BTreeMap<String, usize>,
    pub total_file_bytes: u64,
    pub roots: Vec<RootInfo>,
    pub warnings: Vec<String>,
    pub missing_components: Vec<String>,
    pub external_settings_paths: Vec<String>,
    pub legacy: bool,
    pub can_restore: bool,
    pub requires_full_replace: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupCreated {
    pub path: String,
    pub package_sha256: String,
    pub kind: String,
    pub schema_version: i64,
    pub table_counts: BTreeMap<String, usize>,
    pub file_counts: BTreeMap<String, usize>,
    pub total_file_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreResult {
    pub status: String,
    pub package_sha256: String,
    pub auto_backup_path: String,
    pub restored_tables: usize,
    pub restored_files: usize,
    pub change_revision: i64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupProgress {
    pub phase: String,
    pub message: String,
    pub current: usize,
    pub total: usize,
    pub cancellable: bool,
}

#[derive(Debug, Clone)]
struct RootSet {
    pi_root: PathBuf,
    skills: PathBuf,
    plugins: PathBuf,
    archives: PathBuf,
    /// 当前用户配置的导出位置；只用于恢复后 settings 重绑，不作为完整备份的管理文件输入根。
    export_dir: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
struct RestoreJournal {
    format: String,
    db_path: String,
    rollback_db: String,
    #[serde(default)]
    rollback_db_sha256: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    legacy: bool,
    state: String, // replacing | files | committed
    roots: Vec<JournalRoot>,
}

#[derive(Debug, Serialize, Deserialize)]
struct JournalRoot {
    category: String,
    root: String,
    rollback: String,
    #[serde(default)]
    tree_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn now() -> String {
    db::now_ts()
}

fn progress(phase: &str, message: &str, current: usize, total: usize) {
    set_backup_progress(BackupProgress {
        phase: phase.into(),
        message: message.into(),
        current,
        total,
        cancellable: !matches!(phase, "restore" | "committed"),
    });
}

static BACKUP_PROGRESS: Mutex<Option<BackupProgress>> = Mutex::new(None);

#[cfg(test)]
static FAIL_AFTER_DB_REPLACE: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static FAIL_AFTER_FILES: AtomicBool = AtomicBool::new(false);

pub fn set_backup_progress(p: BackupProgress) {
    if let Ok(mut g) = BACKUP_PROGRESS.lock() {
        *g = Some(p);
    }
}

pub fn current_backup_progress() -> Option<BackupProgress> {
    BACKUP_PROGRESS.lock().ok().and_then(|g| g.clone())
}

pub fn clear_backup_progress() {
    if let Ok(mut g) = BACKUP_PROGRESS.lock() {
        *g = None;
    }
}

fn check_cancel(cancel: Option<&AtomicBool>) -> anyhow::Result<()> {
    if let Some(c) = cancel {
        if c.load(Ordering::Relaxed) {
            return Err(anyhow::anyhow!("备份/恢复等待已取消"));
        }
    }
    Ok(())
}

fn is_reparse(path: &Path) -> anyhow::Result<bool> {
    let md = fs::symlink_metadata(path)
        .map_err(|e| anyhow::anyhow!("读取路径元数据失败（{}）：{e}", path.display()))?;
    if md.file_type().is_symlink() {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_safe_root(root: &Path) -> anyhow::Result<()> {
    if root.exists() && is_reparse(root)? {
        return Err(anyhow::anyhow!(
            "管理根是链接/reparse，拒绝读取/替换：{}",
            root.display()
        ));
    }
    Ok(())
}

fn safe_relative(path: &Path) -> anyhow::Result<String> {
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(s) => {
                let s = s.to_str().ok_or_else(|| anyhow::anyhow!("路径不是 UTF-8"))?;
                if s.is_empty() || s == "." || s == ".." {
                    return Err(anyhow::anyhow!("非法相对路径"));
                }
                if s.contains(':') || s.ends_with('.') || s.ends_with(' ') {
                    return Err(anyhow::anyhow!("Windows 别名/ADS/尾点尾空白不允许：{s}"));
                }
                if s.chars().any(|c| c.is_control()) {
                    return Err(anyhow::anyhow!("路径含控制字符"));
                }
                let lower = s.to_ascii_lowercase();
                let stem = lower.split('.').next().unwrap_or("");
                if matches!(stem, "con" | "prn" | "aux" | "nul")
                    || (stem.len() == 4
                        && (stem.starts_with("com") || stem.starts_with("lpt"))
                        && stem[3..].chars().all(|c| c.is_ascii_digit()))
                {
                    return Err(anyhow::anyhow!("Windows 设备名不允许：{s}"));
                }
                parts.push(s.to_string());
            }
            _ => return Err(anyhow::anyhow!("绝对路径/`..`/前缀不允许：{}", path.display())),
        }
    }
    if parts.is_empty() {
        return Err(anyhow::anyhow!("空相对路径"));
    }
    Ok(parts.join("/"))
}

fn safe_join(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let p = Path::new(rel);
    let normalized = safe_relative(p)?;
    if normalized != rel {
        return Err(anyhow::anyhow!("非规范相对路径：{rel}"));
    }
    ensure_safe_root(root)?;
    if crate::pi::acl::has_reparse_component(root)? {
        return Err(anyhow::anyhow!("管理根祖先含链接/reparse：{}", root.display()));
    }
    let mut cur = root.to_path_buf();
    if let Some(parent) = p.parent() {
        for c in parent.components() {
            if let Component::Normal(s) = c {
                cur.push(s);
                if cur.exists() && is_reparse(&cur)? {
                    return Err(anyhow::anyhow!("目标祖先存在链接/reparse：{}", cur.display()));
                }
            }
        }
    }
    let target = root.join(p);
    if target.exists() && is_reparse(&target)? {
        return Err(anyhow::anyhow!("目标文件是链接/reparse：{}", target.display()));
    }
    Ok(target)
}

fn collect_root_files(
    root: &Path,
    category: &str,
    prefix: &str,
    out: &mut Vec<BackupFile>,
    seen: &mut HashSet<String>,
    total: &mut u64,
) -> anyhow::Result<usize> {
    if !root.exists() {
        return Ok(0);
    }
    ensure_safe_root(root)?;
    let mut count = 0usize;
    fn walk(
        base: &Path,
        dir: &Path,
        category: &str,
        prefix: &str,
        depth: usize,
        out: &mut Vec<BackupFile>,
        seen: &mut HashSet<String>,
        total: &mut u64,
        count: &mut usize,
    ) -> anyhow::Result<()> {
        if depth > MAX_DEPTH {
            return Err(anyhow::anyhow!("管理目录层级过深：{}", dir.display()));
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_lock_name(&name) || is_excluded_name(&name) || is_auth_path(&path) {
                continue;
            }
            if is_reparse(&path)? {
                return Err(anyhow::anyhow!(
                    "管理文件是链接/reparse，拒绝打包：{}",
                    path.display()
                ));
            }
            let md = entry.metadata()?;
            if md.is_dir() {
                walk(base, &path, category, prefix, depth + 1, out, seen, total, count)?;
            } else if md.is_file() {
                let rel0 = safe_relative(path.strip_prefix(base)?)?;
                let rel = if prefix.is_empty() {
                    rel0
                } else {
                    format!("{prefix}/{rel0}")
                };
                let key = format!("{category}:{}", rel.to_ascii_lowercase());
                if !seen.insert(key) {
                    return Err(anyhow::anyhow!("备份内重复路径（大小写不敏感）：{rel}"));
                }
                let len = md.len();
                if len > MAX_FILE_BYTES {
                    return Err(anyhow::anyhow!("单文件过大，拒绝备份：{rel}"));
                }
                *total = total.saturating_add(len);
                if *total > MAX_TOTAL_FILE_BYTES {
                    return Err(anyhow::anyhow!("管理文件总量过大，拒绝备份"));
                }
                let mut bytes = Vec::new();
                File::open(&path)?.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 != len {
                    return Err(anyhow::anyhow!("文件读取长度不稳定：{rel}"));
                }
                out.push(BackupFile {
                    category: category.into(),
                    path: rel,
                    length: len,
                    sha256: sha256_hex(&bytes),
                    data_base64: B64.encode(bytes),
                });
                *count += 1;
                if out.len() > MAX_FILES {
                    return Err(anyhow::anyhow!("管理文件数量过多，拒绝备份"));
                }
            } else {
                return Err(anyhow::anyhow!("不支持的目录项类型：{}", path.display()));
            }
        }
        Ok(())
    }
    walk(root, root, category, prefix, 0, out, seen, total, &mut count)?;
    Ok(count)
}

fn is_lock_name(name: &str) -> bool {
    LOCK_NAMES.contains(&name) || name.to_ascii_lowercase().ends_with(".lock")
}

fn is_excluded_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "logs" | "log" | "cache" | "tmp" | ".cache" | "workbench.log")
        || n.ends_with(".log")
}

fn is_auth_path(path: &Path) -> bool {
    path.components().any(|c| {
        matches!(c, Component::Normal(s) if s.eq_ignore_ascii_case("auth") || s.eq_ignore_ascii_case("auth.json"))
    })
}

struct StartupLocks {
    _owner: maintenance::KernelLock,
    _start: db::access::AccessGuard,
    _access: db::access::AccessGuard,
}

fn acquire_startup_locks(db_path: &Path, owner: &str, reason: &str) -> anyhow::Result<StartupLocks> {
    // 与普通 GUI/MCP 写相同的 owner → start → access 顺序；不查询可能损坏/旧 schema 的 DB。
    let owner_lock = maintenance::acquire_owner_lock(
        &maintenance::lock_path(db_path),
        owner,
        reason,
    )?
    .ok_or_else(|| anyhow::anyhow!("另一个进程正在维护，启动恢复/升级备份被拒绝"))?;
    let start = db::access::start_exclusive(db_path, Duration::from_secs(5), None)?;
    let access = db::access::exclusive(db_path, Duration::from_secs(5), None)?;
    Ok(StartupLocks {
        _owner: owner_lock,
        _start: start,
        _access: access,
    })
}

fn normalized_root(p: &Path) -> anyhow::Result<PathBuf> {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    let mut ancestor = abs.clone();
    let mut rest = Vec::new();
    while !ancestor.exists() {
        let Some(name) = ancestor.file_name().map(|s| s.to_os_string()) else {
            break;
        };
        rest.push(name);
        ancestor = ancestor.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    }
    if ancestor.exists() && crate::pi::acl::has_reparse_component(&ancestor)? {
        return Err(anyhow::anyhow!("路径祖先含链接/reparse：{}", ancestor.display()));
    }
    let mut out = if ancestor.exists() {
        fs::canonicalize(&ancestor)?
    } else {
        ancestor
    };
    for part in rest.into_iter().rev() {
        out.push(part);
    }
    let mut folded = PathBuf::new();
    for c in out.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    #[cfg(windows)]
    {
        return Ok(PathBuf::from(folded.to_string_lossy().to_lowercase()));
    }
    #[cfg(not(windows))]
    Ok(folded)
}

// Team drafts belong to the current local identity. A user-selected parent
// directory must never let backup or restore traverse this separate tree.
fn separate_from_team_private(paths: &[PathBuf], private: &Path) -> anyhow::Result<()> {
    let root = normalized_root(private)?;
    if paths.iter().any(|p| p.starts_with(&root) || root.starts_with(p)) {
        return Err(anyhow::anyhow!("所选目录与本机团队私人记录重叠，请选择独立目录"));
    }
    Ok(())
}

fn validate_output_destination(db_path: &Path, dest: &Path, rs: &RootSet) -> anyhow::Result<()> {
    let d = normalized_root(dest)?;
    if let Some(root) = crate::team::private_root() {
        separate_from_team_private(std::slice::from_ref(&d), &root)?;
    }
    let db = normalized_root(db_path)?;
    if d == db
        || dest.file_name() == db_path.file_name()
        || dest.extension().and_then(|s| s.to_str()) != Some("json")
    {
        return Err(anyhow::anyhow!(
            "备份目标必须是独立 .json，禁止覆盖数据库/native/auth/输入根"
        ));
    }
    for root in [&rs.pi_root, &rs.skills, &rs.plugins, &rs.archives] {
        let r = normalized_root(root)?;
        if d == r || d.starts_with(&r) {
            return Err(anyhow::anyhow!(
                "备份目标位于管理根/native/auth 内：{}",
                root.display()
            ));
        }
    }
    Ok(())
}

fn validate_root_overlap(rs: &RootSet) -> anyhow::Result<()> {
    let roots = [&rs.pi_root, &rs.skills, &rs.plugins, &rs.archives];
    let normalized: Vec<PathBuf> = roots
        .iter()
        .map(|p| normalized_root(p))
        .collect::<Result<_, _>>()?;
    if let Some(private) = crate::team::private_root() {
        separate_from_team_private(&normalized, &private)?;
    }
    for i in 0..normalized.len() {
        for j in i + 1..normalized.len() {
            let a = &normalized[i];
            let b = &normalized[j];
            if a == b || a.starts_with(b) || b.starts_with(a) {
                return Err(anyhow::anyhow!(
                    "管理根重叠，拒绝任何删除/替换：{} 与 {}",
                    roots[i].display(),
                    roots[j].display()
                ));
            }
        }
    }
    Ok(())
}

fn roots(conn: &Connection) -> RootSet {
    RootSet {
        pi_root: paths::pi_root(),
        skills: skills::skills_root(conn),
        plugins: plugins::plugins_root(conn),
        archives: archives_root(),
        export_dir: export_root(conn),
    }
}

/// 讨论存档权威管理根与 settings.export_dir 无关。
pub(crate) fn archives_root() -> PathBuf {
    #[cfg(test)]
    {
        if let Ok(v) = std::env::var("WORKBENCH_ARCHIVE_ROOT") {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
        return std::env::temp_dir()
            .join(format!("workbench-archives-tests-{}", std::process::id()));
    }
    #[cfg(not(test))]
    {
        db::data_root().join("个人工作台").join("archives")
    }
}

fn collect_pi_files(
    conn: &Connection,
    root: &Path,
    out: &mut Vec<BackupFile>,
    seen: &mut HashSet<String>,
    total: &mut u64,
) -> anyhow::Result<Vec<RootInfo>> {
    let mut infos = Vec::new();
    let agents_root = root.join("agents");
    if agents_root.exists() && is_reparse(&agents_root)? {
        return Err(anyhow::anyhow!("Pi agents 根是链接/reparse，拒绝"));
    }
    let mut stmt = conn.prepare(
        "SELECT s.id, s.agent_id, s.native_session_ref
           FROM sessions s JOIN agent_roster a ON a.id=s.agent_id
          WHERE a.kind='pi'",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })?;
    for row in rows {
        let (sid, agent_id, native_ref) = row?;
        let ap = paths::agent_paths(&agent_id)?;
        // 有索引的 native 必须可定位、可解析且 header/session 对得上。
        if let Some(_) = native_ref.as_deref() {
            let read = native::read(&ap, &sid, native_ref.as_deref())?;
            if read.native_file.is_none() {
                return Err(anyhow::anyhow!("会话 {sid} 的 native 文件缺失"));
            }
        }
        let _ = sid;
    }
    for ap in agent_paths_list(conn, root)? {
        for (sub, category) in [("sessions", "pi"), ("queue", "pi")] {
            let dir = ap.agent_root.join(sub);
            if !dir.exists() {
                continue;
            }
            let prefix = format!("agents/{}/{}", ap.agent_id, sub);
            let n = collect_root_files(&dir, category, &prefix, out, seen, total)?;
            infos.push(RootInfo {
                category: format!("{category}:{sub}"),
                path: format!("agents/{}/{}", ap.agent_id, sub),
                exists: true,
                file_count: n,
            });
        }
    }
    Ok(infos)
}

fn agent_paths_list(conn: &Connection, pi_root: &Path) -> anyhow::Result<Vec<paths::AgentPaths>> {
    let mut stmt = conn.prepare("SELECT id FROM agent_roster WHERE kind='pi'")?;
    let ids = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for id in ids {
        let p = paths::agent_paths_at(pi_root, &id)?;
        if p.agent_root.exists() {
            out.push(p);
        }
    }
    Ok(out)
}

fn collect_pi_legacy_files(
    root: &Path,
    out: &mut Vec<BackupFile>,
    seen: &mut HashSet<String>,
    total: &mut u64,
) -> anyhow::Result<Vec<RootInfo>> {
    let mut infos = Vec::new();
    let agents = root.join("agents");
    if !agents.is_dir() {
        return Ok(infos);
    }
    for a in fs::read_dir(&agents)? {
        let a = a?;
        if !a.file_type()?.is_dir() || is_reparse(&a.path())? {
            continue;
        }
        let agent = a.file_name().to_string_lossy().into_owned();
        if paths::validate_agent_id(&agent).is_err() {
            continue;
        }
        for sub in ["sessions", "queue"] {
            let d = a.path().join(sub);
            if !d.is_dir() {
                continue;
            }
            let prefix = format!("agents/{agent}/{sub}");
            let n = collect_root_files(&d, "pi", &prefix, out, seen, total)?;
            infos.push(RootInfo {
                category: format!("pi:{sub}"),
                path: prefix,
                exists: true,
                file_count: n,
            });
        }
    }
    Ok(infos)
}

fn snapshot_locked(
    conn: &Connection,
    kind: &str,
    cancel: Option<&AtomicBool>,
    legacy_schema: bool,
) -> anyhow::Result<BackupPackage> {
    check_cancel(cancel)?;
    let schema_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let change_revision: i64 = conn
        .query_row("SELECT revision FROM change_revision WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let mut table_names = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='table'
              AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            table_names.push(row?);
        }
    }
    let mut tables = BTreeMap::new();
    for table in table_names {
        check_cancel(cancel)?;
        if is_internal_or_sensitive_table(&table) {
            continue;
        }
        tables.insert(table.clone(), dump_table(conn, &table)?);
    }
    let root_set = roots(conn);
    validate_root_overlap(&root_set)?;
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut total_file_bytes = 0u64;
    let mut roots_info = Vec::new();
    if legacy_schema {
        roots_info.extend(collect_pi_legacy_files(
            &root_set.pi_root,
            &mut files,
            &mut seen,
            &mut total_file_bytes,
        )?);
    } else {
        roots_info.extend(collect_pi_files(
            conn,
            &root_set.pi_root,
            &mut files,
            &mut seen,
            &mut total_file_bytes,
        )?);
    }
    for (category, root) in [
        ("skills", &root_set.skills),
        ("plugins", &root_set.plugins),
        ("archives", &root_set.archives),
    ] {
        if kind != "full" {
            break;
        }
        ensure_safe_root(root)?;
        let exists = root.is_dir();
        let n = collect_root_files(root, category, "", &mut files, &mut seen, &mut total_file_bytes)?;
        roots_info.push(RootInfo {
            category: category.into(),
            path: root.display().to_string(),
            exists,
            file_count: n,
        });
    }
    // DB 一致副本由调用方在释放冻结事务后用 VACUUM INTO 生成；这里只做表/文件快照。
    let mut file_meta = Vec::new();
    let mut file_counts: BTreeMap<String, usize> = BTreeMap::new();
    for f in &files {
        file_meta.push(FileManifest {
            category: f.category.clone(),
            path: f.path.clone(),
            length: f.length,
            sha256: f.sha256.clone(),
        });
        *file_counts.entry(f.category.clone()).or_default() += 1;
    }
    let warnings = roots_info
        .iter()
        .filter(|r| !r.exists)
        .map(|r| format!("管理根不存在：{}（{}）", r.category, r.path))
        .collect();
    let manifest = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        kind: kind.into(),
        app: "个人工作台".into(),
        created_at: now(),
        schema_version,
        change_revision,
        table_counts: tables.iter().map(|(k, v)| (k.clone(), v.len())).collect(),
        files: file_meta,
        roots: roots_info,
        database_sha256: String::new(),
        database_length: 0,
        total_file_bytes,
        warnings,
    };
    let exported_at = manifest.created_at.clone();
    let schema_version = manifest.schema_version;
    Ok(BackupPackage {
        app: "个人工作台".into(),
        schema_version,
        exported_at,
        manifest,
        tables,
        database_base64: String::new(),
        files,
    })
}

fn is_internal_or_sensitive_table(table: &str) -> bool {
    // 认证/密钥从不在 DB 业务表：防御性排除表名明显的内部凭据表。
    table == "secrets" || table == "credentials" || table == "auth"
}

fn dump_table(conn: &Connection, table: &str) -> anyhow::Result<Vec<Value>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\""))?;
    let cols: Vec<String> = stmt.column_names().iter().map(|s| (*s).to_string()).collect();
    let rows = stmt
        .query_map([], |r| {
            let mut m = Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => n.into(),
                    rusqlite::types::ValueRef::Real(f) => f.into(),
                    rusqlite::types::ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
                    rusqlite::types::ValueRef::Blob(_) => {
                        return Err(rusqlite::Error::FromSqlConversionFailure(
                            i,
                            rusqlite::types::Type::Blob,
                            format!("{table}.{c} 为 BLOB，JSON 导出不支持").into(),
                        ));
                    }
                };
                m.insert(c.clone(), v);
            }
            Ok(Value::Object(m))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(windows)]
fn verbatim_path(p: &Path) -> PathBuf {
    let s = p.as_os_str().to_string_lossy();
    if s.starts_with(r"\\?\") {
        p.to_path_buf()
    } else if let Some(rest) = s.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{rest}"))
    } else {
        PathBuf::from(format!(r"\\?\{s}"))
    }
}

fn replace_file_atomic(from: &Path, to: &Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        extern "system" {
            fn MoveFileExW(existing: *const u16, new_name: *const u16, flags: u32) -> i32;
        }
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        if !from.exists() {
            return Err(anyhow::anyhow!("原子替换 source 不存在：{}", from.display()));
        }
        let parent = to
            .parent()
            .ok_or_else(|| anyhow::anyhow!("原子替换目标无父目录"))?;
        if !parent.is_dir() {
            return Err(anyhow::anyhow!("原子替换目标父目录不存在：{}", parent.display()));
        }
        if to.exists() && is_reparse(to)? {
            return Err(anyhow::anyhow!("原子替换目标是链接/reparse：{}", to.display()));
        }
        // canonicalize 已存在 source 与已存在目标父目录；保留 canonicalize 返回的
        // \\?\ 前缀供裸 Win32 使用；目标文件名允许尚不存在。
        let source = verbatim_path(&fs::canonicalize(from)?);
        let parent = verbatim_path(&fs::canonicalize(parent)?);
        let name = to
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("原子替换目标无文件名"))?;
        let target = parent.join(name);
        let f: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let t: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let ok = unsafe {
            MoveFileExW(
                f.as_ptr(),
                t.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(anyhow::anyhow!(
                "原子替换失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)?;
        Ok(())
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("输出路径无父目录"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("backup"),
        db::new_id()
    ));
    let mut f = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    replace_file_atomic(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        anyhow::anyhow!("原子写备份失败：{e}")
    })?;
    Ok(())
}

fn stage_path(db_path: &Path, tag: &str) -> anyhow::Result<PathBuf> {
    let parent = db_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    Ok(parent.join(format!(".workbench-{tag}-{}.stage", db::new_id())))
}

fn vacuum_copy(db_path: &Path) -> anyhow::Result<Vec<u8>> {
    let stage = stage_path(db_path, "db")?;
    let dest = stage.to_string_lossy().replace('\'', "''");
    let result = (|| {
        let c = db::raw_connect(db_path)?;
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        c.execute_batch(&format!("VACUUM INTO '{dest}'"))?;
        read_bounded(&stage, MAX_PACKAGE_BYTES)
    })();
    let _ = fs::remove_file(&stage);
    result
}

fn fill_database(pkg: &mut BackupPackage, db_path: &Path) -> anyhow::Result<()> {
    let bytes = vacuum_copy(db_path)?;
    pkg.manifest.database_sha256 = sha256_hex(&bytes);
    pkg.manifest.database_length = bytes.len() as u64;
    pkg.database_base64 = B64.encode(bytes);
    Ok(())
}

/// 限制最终 JSON（包括 Base64 与缩进），超限返回错误，绝不截断后当作成功。
struct PackageWriter<W> {
    out: W,
    hash: Sha256,
    remaining: u64,
}

impl<W: Write> Write for PackageWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(std::io::Error::other("备份包超过大小上限"));
        }
        let n = self.out.write(bytes)?;
        self.hash.update(&bytes[..n]);
        self.remaining -= n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

fn verify_written(path: &Path, len: u64, expected: &str) -> anyhow::Result<()> {
    let file = File::open(path)?;
    let mut hash = Sha256::new();
    let actual = std::io::copy(&mut file.take(len + 1), &mut hash)?;
    if actual != len || format!("{:x}", hash.finalize()) != expected {
        anyhow::bail!("备份包写后回读长度或摘要不一致");
    }
    Ok(())
}

fn write_package(path: &Path, pkg: &BackupPackage, limit: u64) -> anyhow::Result<String> {
    let parent = path.parent().ok_or_else(|| anyhow::anyhow!("输出路径无父目录"))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".backup-{}.tmp", db::new_id()));
    let out = File::create_new(&tmp)?;
    let result = (|| {
        let mut writer = PackageWriter {
            out: std::io::BufWriter::new(out), hash: Sha256::new(), remaining: limit,
        };
        serde_json::to_writer_pretty(&mut writer, pkg)?;
        writer.flush()?;
        writer.out.get_ref().sync_all()?;
        let length = limit - writer.remaining;
        let sha = format!("{:x}", writer.hash.finalize());
        drop(writer.out);
        // 先验证落盘字节与可恢复性，失败时不替换旧包。维护门一直持有到最终回读。
        verify_written(&tmp, length, &sha)?;
        validate_package(pkg, i64::from(db::migrate::LATEST_VERSION))?;
        replace_file_atomic(&tmp, path)?;
        verify_written(path, length, &sha)?;
        Ok(sha)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

/// 创建完整备份/JSON 包；destination 必须是文件路径，写临时文件后原子 rename。
pub fn create_backup(
    db_path: &Path,
    destination: &Path,
    kind: &str,
    owner: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<BackupCreated> {
    if !matches!(kind, "full" | "json") {
        return Err(anyhow::anyhow!("未知备份类型：{kind}"));
    }
    if destination == db_path
        || destination.file_name() == db_path.file_name()
        || destination.extension().and_then(|s| s.to_str()) != Some("json")
    {
        return Err(anyhow::anyhow!(
            "备份目标必须是独立 .json 文件，禁止覆盖数据库/native/auth/输入根"
        ));
    }
    let mut guard = maintenance::MaintenanceGuard::begin(
        db_path,
        owner,
        "full backup",
        timeout,
        cancel,
    )?;
    // 维护门已拿到且 active_work==0：此刻才丢弃空闲 Host 缓存，绝不提前杀运行中 SDK。
    manager::global().stop_all_checked()?;

    let conn = guard
        .conn()
        .ok_or_else(|| anyhow::anyhow!("维护冻结连接缺失"))?;
    let rs = roots(conn);
    validate_root_overlap(&rs)?;
    validate_output_destination(db_path, destination, &rs)?;
    progress("snapshot", "读取一致快照", 0, 0);
    let mut pkg = snapshot_locked(conn, kind, cancel, false)?;
    guard.release_frozen_keep_exclusive();
    fill_database(&mut pkg, db_path)?;
    progress("write", "写入备份包", 0, pkg.files.len());
    let sha = write_package(destination, &pkg, MAX_PACKAGE_BYTES)?;
    guard.release();
    progress("done", "备份完成", pkg.files.len(), pkg.files.len());
    Ok(BackupCreated {
        path: destination.display().to_string(),
        package_sha256: sha,
        kind: kind.into(),
        schema_version: pkg.manifest.schema_version,
        table_counts: pkg.manifest.table_counts.clone(),
        file_counts: pkg
            .files
            .iter()
            .fold(BTreeMap::new(), |mut m, f| {
                *m.entry(f.category.clone()).or_insert(0) += 1;
                m
            }),
        total_file_bytes: pkg.manifest.total_file_bytes,
    })
}

/// 手动全量 JSON 入口：与完整备份共用一致快照/维护门闩，输出到当前 export_root/json。
pub fn export_json(db_path: &Path, cancel: Option<&AtomicBool>) -> anyhow::Result<PathBuf> {
    // 先走普通 guarded 短连接解析 export root；journal 存在时这里 fail-closed。
    let conn = db::connect(db_path)?;
    let dir = export_root(&conn).join("json");
    drop(conn);
    fs::create_dir_all(&dir)?;
    let stamp: String = now().chars().filter(|c| c.is_ascii_digit()).collect();
    let dest = dir.join(format!("workbench-all-{stamp}.json"));
    create_backup(
        db_path,
        &dest,
        "json",
        "manual-json",
        Duration::from_secs(300),
        cancel,
    )?;
    Ok(dest)
}

/// 升级前入口：在 `migrate::run` 之前调用，读取旧 schema 的现有表/文件生成完整包。
/// 输出不覆盖 C7 滚动 db；命名明确 full-pre-upgrade，区别于只含 DB 的旧备份。
pub fn pre_upgrade_backup(db_path: &Path) -> anyhow::Result<PathBuf> {
    let dir = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups");
    fs::create_dir_all(&dir)?;
    let dest = dir.join(format!(
        "workbench-full-pre-upgrade-{}-{}.json",
        now().chars().filter(|c| c.is_ascii_digit()).collect::<String>(), db::new_id()
    ));
    // 旧 schema 可能没有 pi_turns/sessions.native_ref；不能用需要 wait_idle 的新库路径。
    // 与普通写入共用 owner/start/access 门，阻止 GUI/MCP 在旧 schema 快照期间绕过。
    let _locks = acquire_startup_locks(db_path, "pre-upgrade", "旧 schema 升级前完整备份")?;
    if db::access::restore_journal_path(db_path).exists() {
        return Err(anyhow::anyhow!("存在未清理的 restore journal，禁止升级前备份"));
    }
    let conn = db::raw_connect(db_path)?;
    let mut pkg = snapshot_locked(&conn, "full", None, true)?;
    drop(conn);
    fill_database(&mut pkg, db_path)?;
    write_package(&dest, &pkg, MAX_PACKAGE_BYTES)?;
    Ok(dest)
}

/// 只读预览：不获取维护锁、不写任何东西；不信任包内绝对路径/链接。
pub fn preview_backup(db_path: &Path, path: &Path) -> anyhow::Result<BackupPreview> {
    let bytes = read_bounded(path, MAX_PACKAGE_BYTES)?;
    let sha = sha256_hex(&bytes);
    // 普通短 guard：与业务共用 journal/access 规则；一次取 schema+表清单后立即释放。
    let (current_schema, current_columns) = {
        let c = db::connect(db_path)?;
        let schema: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let mut stmt = c.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let tables = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut columns = BTreeMap::new();
        for table in tables {
            let mut ts = c.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
            let cols = ts
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(ts);
            columns.insert(table, cols);
        }
        (schema, columns)
    };
    if bytes.starts_with(b"SQLite format 3\0") {
        return preview_legacy_db(path, &bytes, sha, current_schema);
    }
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|e| anyhow::anyhow!("备份包 JSON 损坏：{e}"))?;
    if v.get("manifest").is_some() {
        let pkg: BackupPackage = serde_json::from_value(v)
            .map_err(|e| anyhow::anyhow!("备份包 manifest 字段不全：{e}"))?;
        validate_package(&pkg, current_schema)?;
        let mut file_counts: BTreeMap<String, usize> = BTreeMap::new();
        for f in &pkg.files {
            *file_counts.entry(f.category.clone()).or_default() += 1;
        }
        let warnings = pkg.manifest.warnings.clone();
        return Ok(BackupPreview {
            path: path.display().to_string(),
            package_sha256: sha,
            format: pkg.manifest.format.clone(),
            format_version: pkg.manifest.format_version,
            kind: pkg.manifest.kind.clone(),
            schema_version: pkg.manifest.schema_version,
            current_schema_version: current_schema,
            created_at: pkg.manifest.created_at.clone(),
            table_counts: pkg.manifest.table_counts.clone(),
            file_counts,
            total_file_bytes: pkg.manifest.total_file_bytes,
            roots: pkg.manifest.roots.clone(),
            warnings,
            missing_components: Vec::new(),
            external_settings_paths: external_settings(&pkg.tables),
            legacy: false,
            can_restore: true,
            requires_full_replace: true,
        });
    }
    // 旧 export/json 格式：只有 tables/schema_version，没有 native/DB/文件。
    if let Some(tables) = v.get("tables").and_then(Value::as_object) {
        let schema = v.get("schema_version").and_then(Value::as_i64).unwrap_or(0);
        if schema > current_schema {
            return Err(anyhow::anyhow!(
                "旧 JSON schema {schema} 高于当前 {current_schema}，拒绝恢复"
            ));
        }
        let mut missing_components = vec![
            "database".into(),
            "pi_native".into(),
            "pi_queue".into(),
            "skills".into(),
            "plugins".into(),
            "archives".into(),
        ];
        for t in current_columns.keys() {
            if !tables.contains_key(t) {
                missing_components.push(format!("table:{t}"));
            }
        }
        let table_counts = validate_legacy_json_shape(&v, &current_columns)?;
        let can_restore = true;
        return Ok(BackupPreview {
            path: path.display().to_string(),
            package_sha256: sha,
            format: "legacy-json".into(),
            format_version: 0,
            kind: "json".into(),
            schema_version: schema,
            current_schema_version: current_schema,
            created_at: v.get("exported_at").and_then(Value::as_str).unwrap_or("").into(),
            table_counts,
            file_counts: BTreeMap::new(),
            total_file_bytes: 0,
            roots: Vec::new(),
            warnings: vec!["旧 JSON 仅含导出的记录，不含数据库文件、旧版会话与队列、Skills、插件或讨论存档。".into()],
            missing_components,
            external_settings_paths: Vec::new(),
            legacy: true,
            can_restore,
            requires_full_replace: true,
        });
    }
    // 旧 .db：只读打开，明确缺 Pi/Skill/插件/存档。
    if bytes.starts_with(b"SQLite format 3\0") {
        let tmp = stage_path(db_path, "preview")?;
        fs::write(&tmp, &bytes)?;
        let c = Connection::open(&tmp)?;
        let schema: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let mut table_counts = BTreeMap::new();
        let mut stmt = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")?;
        let names = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        for t in names {
            let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))?;
            table_counts.insert(t, n as usize);
        }
        drop(stmt);
        drop(c);
        let _ = fs::remove_file(&tmp);
        if schema > current_schema {
            return Err(anyhow::anyhow!("旧 .db schema {schema} 高于当前，拒绝恢复"));
        }
        return Ok(BackupPreview {
            path: path.display().to_string(),
            package_sha256: sha,
            format: "legacy-db".into(),
            format_version: 0,
            kind: "db".into(),
            schema_version: schema,
            current_schema_version: current_schema,
            created_at: "".into(),
            table_counts,
            file_counts: BTreeMap::new(),
            total_file_bytes: 0,
            roots: Vec::new(),
            warnings: vec!["旧 .db 不含旧版会话与队列文件、Skills、插件或讨论存档。".into()],
            missing_components: vec![
                "pi_native".into(),
                "pi_queue".into(),
                "skills".into(),
                "plugins".into(),
                "archives".into(),
            ],
            external_settings_paths: Vec::new(),
            legacy: true,
            can_restore: true,
            requires_full_replace: true,
        });
    }
    Err(anyhow::anyhow!("不是可识别的 JSON 备份或 SQLite 数据库"))
}

fn preview_legacy_db(
    path: &Path,
    bytes: &[u8],
    sha: String,
    current_schema: i64,
) -> anyhow::Result<BackupPreview> {
    let tmp = stage_path(path, "preview")?;
    fs::write(&tmp, bytes)?;
    let c = Connection::open(&tmp)?;
    let schema: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let mut table_counts = BTreeMap::new();
    let names = {
        let mut stmt = c.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };
    for t in names {
        let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get(0))?;
        table_counts.insert(t, n as usize);
    }
    drop(c);
    let _ = fs::remove_file(&tmp);
    if schema > current_schema {
        return Err(anyhow::anyhow!("旧 .db schema {schema} 高于当前，拒绝恢复"));
    }
    Ok(BackupPreview {
        path: path.display().to_string(),
        package_sha256: sha,
        format: "legacy-db".into(),
        format_version: 0,
        kind: "db".into(),
        schema_version: schema,
        current_schema_version: current_schema,
        created_at: "".into(),
        table_counts,
        file_counts: BTreeMap::new(),
        total_file_bytes: 0,
        roots: Vec::new(),
        warnings: vec!["旧 .db 不含旧版会话与队列文件、Skills、插件或讨论存档。".into()],
        missing_components: vec![
            "pi_native".into(),
            "pi_queue".into(),
            "skills".into(),
            "plugins".into(),
            "archives".into(),
        ],
        external_settings_paths: Vec::new(),
        legacy: true,
        can_restore: true,
        requires_full_replace: true,
    })
}

fn read_bounded(path: &Path, max: u64) -> anyhow::Result<Vec<u8>> {
    let md = fs::metadata(path)?;
    if !md.is_file() {
        return Err(anyhow::anyhow!("备份路径不是常规文件"));
    }
    if md.len() > max {
        return Err(anyhow::anyhow!("备份包过大，拒绝读取"));
    }
    let f = File::open(path)?;
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b)?;
    if b.len() as u64 != md.len() {
        anyhow::bail!("备份读取期间文件长度变化");
    }
    if b.len() as u64 > max {
        return Err(anyhow::anyhow!("备份包解压/读取超过上限"));
    }
    Ok(b)
}

fn validate_package(pkg: &BackupPackage, current_schema: i64) -> anyhow::Result<()> {
    let m = &pkg.manifest;
    if m.format != FORMAT || m.format_version > FORMAT_VERSION || m.format_version == 0 {
        return Err(anyhow::anyhow!("未知/更高的备份格式，拒绝恢复"));
    }
    if m.kind != "full" && m.kind != "json" {
        return Err(anyhow::anyhow!("未知备份 kind：{}", m.kind));
    }
    if m.database_length > MAX_PACKAGE_BYTES
        || m.total_file_bytes > MAX_TOTAL_FILE_BYTES
        || m.files.len() > MAX_FILES
        || pkg.files.len() > MAX_FILES
    {
        return Err(anyhow::anyhow!("备份包数量/总长度超过上限"));
    }
    let mut declared_total = 0u64;
    for f in &m.files {
        if f.length > MAX_FILE_BYTES {
            return Err(anyhow::anyhow!("manifest 单文件超过上限：{}", f.path));
        }
        declared_total = declared_total.saturating_add(f.length);
        if declared_total > MAX_TOTAL_FILE_BYTES {
            return Err(anyhow::anyhow!("manifest 文件总长度超过上限"));
        }
    }
    if declared_total != m.total_file_bytes {
        return Err(anyhow::anyhow!("manifest 文件总长度不一致"));
    }
    if m.schema_version > current_schema {
        return Err(anyhow::anyhow!(
            "备份 schema {} 高于当前 {}，拒绝恢复",
            m.schema_version,
            current_schema
        ));
    }
    let db = B64.decode(&pkg.database_base64)?;
    if db.len() as u64 != m.database_length || sha256_hex(&db) != m.database_sha256 {
        return Err(anyhow::anyhow!("数据库副本哈希/长度不匹配"));
    }
    // 独立临时文件做 SQLite integrity/FK/表存在性检查；不触碰正式 DB。
    let tmp = std::env::temp_dir().join(format!("workbench-bpkg-{}.db", db::new_id()));
    fs::write(&tmp, &db)?;
    let opened = (|| -> anyhow::Result<()> {
        let c = Connection::open(&tmp)?;
        let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(anyhow::anyhow!("内嵌数据库 integrity_check 失败：{integrity}"));
        }
        let fk_bad: i64 = c.query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_check",
            [],
            |r| r.get(0),
        )?;
        if fk_bad != 0 {
            return Err(anyhow::anyhow!("内嵌数据库外键检查失败：{fk_bad}"));
        }
        let actual_schema: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if actual_schema != m.schema_version {
            return Err(anyhow::anyhow!(
                "内嵌 DB user_version {actual_schema} 与 manifest {} 不一致",
                m.schema_version
            ));
        }
        let mut stmt = c.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let names = stmt.query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        for t in &pkg.tables {
            if !names.iter().any(|n| n == t.0) {
                return Err(anyhow::anyhow!("manifest 表在内嵌 DB 中不存在：{}", t.0));
            }
        }
        for n in &names {
            if !is_internal_or_sensitive_table(n) && !pkg.tables.contains_key(n) {
                return Err(anyhow::anyhow!("内嵌 DB 表未进入 JSON 快照：{n}"));
            }
        }
        // JSON tables 必须与内嵌 DB 权威行逐表等价（键序无关），不能只比表名。
        for (table, json_rows) in &pkg.tables {
            let db_rows = dump_table(&c, table)?;
            let mut db_sorted: Vec<String> = db_rows
                .iter()
                .map(|v| serde_json::to_string(v).unwrap_or_default())
                .collect();
            let mut json_sorted: Vec<String> = json_rows
                .iter()
                .map(|v| serde_json::to_string(v).unwrap_or_default())
                .collect();
            db_sorted.sort();
            json_sorted.sort();
            if db_sorted != json_sorted {
                return Err(anyhow::anyhow!("表 {table} 的 JSON 快照与内嵌 DB 行不一致"));
            }
        }
        Ok(())
    })();
    let _ = fs::remove_file(&tmp);
    opened?;
    if m.files.len() != pkg.files.len() {
        return Err(anyhow::anyhow!("manifest 文件数量与包内文件不一致"));
    }
    let mut seen = HashSet::new();
    let mut meta: BTreeMap<(String, String), &FileManifest> = BTreeMap::new();
    for f in &m.files {
        safe_relative(Path::new(&f.path))?;
        let key = (f.category.clone(), f.path.to_ascii_lowercase());
        if !seen.insert(key.clone()) {
            return Err(anyhow::anyhow!("manifest 重复路径：{}", f.path));
        }
        meta.insert((f.category.clone(), f.path.clone()), f);
    }
    let mut actual_seen = HashSet::new();
    for f in &pkg.files {
        if !matches!(f.category.as_str(), "pi" | "skills" | "plugins" | "archives") {
            return Err(anyhow::anyhow!("未知备份文件类别：{}", f.category));
        }
        let rel = safe_relative(Path::new(&f.path))?;
        let lower = rel.to_ascii_lowercase();
        if lower.split('/').any(|p| p == "auth" || p == "auth.json") {
            return Err(anyhow::anyhow!("备份包不得含 auth：{}", f.path));
        }
        if f.category == "pi" {
            let parts: Vec<&str> = rel.split('/').collect();
            if parts.len() != 4 {
                return Err(anyhow::anyhow!("Pi 文件必须是 sessions/queue 直接文件：{}", f.path));
            }
            if parts[0] != "agents"
                || !matches!(parts[2], "sessions" | "queue")
                || paths::validate_agent_id(parts[1]).is_err()
            {
                return Err(anyhow::anyhow!("Pi 备份路径结构非法：{}", f.path));
            }
        }
        if !actual_seen.insert((f.category.clone(), rel.to_ascii_lowercase())) {
            return Err(anyhow::anyhow!("备份内重复路径：{}", f.path));
        }
        let Some(meta) = meta.get(&(f.category.clone(), f.path.clone())) else {
            return Err(anyhow::anyhow!("文件不在 manifest：{}", f.path));
        };
        if (f.data_base64.len() as u64) > MAX_FILE_BYTES / 3 * 4 + 8 {
            return Err(anyhow::anyhow!("文件 Base64 超过上限：{}", f.path));
        }
        let data = B64.decode(&f.data_base64)?;
        if data.len() as u64 != f.length
            || data.len() as u64 != meta.length
            || sha256_hex(&data) != f.sha256
            || f.sha256 != meta.sha256
        {
            return Err(anyhow::anyhow!("文件哈希/长度不匹配：{}", f.path));
        }
    }
    let mut by_cat: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (cat, rel) in actual_seen {
        by_cat.entry(cat).or_default().push(rel);
    }
    for rels in by_cat.values_mut() {
        rels.sort();
        for w in rels.windows(2) {
            if w[1].starts_with(&(w[0].clone() + "/")) {
                return Err(anyhow::anyhow!("备份内文件/目录前缀冲突：{} / {}", w[0], w[1]));
            }
        }
    }
    if m.table_counts.len() != pkg.tables.len() {
        return Err(anyhow::anyhow!("manifest 表数量与包内表不一致"));
    }
    for (t, rows) in &pkg.tables {
        if m.table_counts.get(t).copied() != Some(rows.len()) {
            return Err(anyhow::anyhow!("表 {t} 行数与 manifest 不一致"));
        }
    }
    if let Some(rows) = pkg.tables.get("sessions") {
        let mut agent_kind = BTreeMap::new();
        if let Some(agents) = pkg.tables.get("agent_roster") {
            for a in agents {
                if let (Some(id), Some(kind)) = (
                    a.get("id").and_then(Value::as_str),
                    a.get("kind").and_then(Value::as_str),
                ) {
                    agent_kind.insert(id.to_string(), kind.to_string());
                }
            }
        }
        for row in rows {
            let Some(sid) = row.get("id").and_then(Value::as_str) else { continue };
            let Some(agent) = row.get("agent_id").and_then(Value::as_str) else { continue };
            let Some(kind) = agent_kind.get(agent) else {
                return Err(anyhow::anyhow!("session {sid} 引用未知 agent {agent}"));
            };
            // 旧 CLI/HTTP 的 native_session_ref 是旧适配器 resume 引用，不属于 Pi 文件。
            if kind != "pi" {
                continue;
            }
            let Some(rel) = row.get("native_session_ref").and_then(Value::as_str) else {
                continue;
            };
            // 只接受索引的精确 agent+ref 映射，禁止按 sid 猜名或跨 agent ends_with。
            let expect = format!("agents/{agent}/sessions/{rel}");
            let f = pkg
                .files
                .iter()
                .find(|f| f.category == "pi" && f.path == expect);
            let Some(f) = f else {
                return Err(anyhow::anyhow!("native 索引文件不在包内：{expect}"));
            };
            let bytes = B64.decode(&f.data_base64)?;
            let tmpdir = std::env::temp_dir().join(format!("workbench-bnative-{}", db::new_id()));
            let target = tmpdir.join(&expect);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&target, &bytes)?;
            let ap = paths::agent_paths_at(&tmpdir, agent)?;
            let parsed = native::read(&ap, sid, Some(rel));
            let _ = fs::remove_dir_all(&tmpdir);
            let parsed = parsed.map_err(|e| anyhow::anyhow!("native 解析失败（{expect}）：{e:#}"))?;
            if parsed.native_file.is_none() {
                return Err(anyhow::anyhow!("native 索引文件不可解析：{expect}"));
            }
        }
    }
    Ok(())
}

fn external_settings(tables: &BTreeMap<String, Vec<Value>>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(rows) = tables.get("settings") {
        for row in rows {
            let Some(k) = row.get("key").and_then(Value::as_str) else { continue };
            if EXTERNAL_SETTING_KEYS.contains(&k) {
                if let Some(v) = row.get("value").and_then(Value::as_str) {
                    if !v.trim().is_empty() {
                        out.push(format!("{k}={v}"));
                    }
                }
            }
        }
    }
    out
}

fn restore_stage(db_path: &Path, pkg: &BackupPackage) -> anyhow::Result<PathBuf> {
    let stage = stage_path(db_path, "restore-db")?;
    let bytes = B64.decode(&pkg.database_base64)?;
    fs::write(&stage, bytes)?;
    let c = db::raw_connect(&stage)?;
    db::migrate::run(&c)?;
    drop(c);
    Ok(stage)
}

fn validate_legacy_json_shape(
    v: &Value,
    schema: &BTreeMap<String, Vec<String>>,
) -> anyhow::Result<BTreeMap<String, usize>> {
    let tables = v
        .get("tables")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("旧 JSON 缺少 tables 对象"))?;
    let mut counts = BTreeMap::new();
    for (table, rows) in tables {
        let Some(cols) = schema.get(table) else {
            return Err(anyhow::anyhow!("旧 JSON 表不在当前 schema，拒绝静默丢弃：{table}"));
        };
        let Some(rows) = rows.as_array() else {
            return Err(anyhow::anyhow!("旧 JSON 表 {table} 不是数组，拒绝损坏包"));
        };
        for row in rows {
            let Some(obj) = row.as_object() else {
                return Err(anyhow::anyhow!("旧 JSON 表 {table} 含非对象行，拒绝静默跳过"));
            };
            if obj.is_empty() {
                return Err(anyhow::anyhow!("旧 JSON 表 {table} 含空对象行，拒绝损坏包"));
            }
            if let Some(extra) = obj.keys().find(|k| !cols.iter().any(|c| c == *k)) {
                return Err(anyhow::anyhow!(
                    "旧 JSON 表 {table} 含当前 schema 未知列 {extra}，拒绝静默丢弃"
                ));
            }
        }
        counts.insert(table.clone(), rows.len());
    }
    Ok(counts)
}

fn restore_legacy_json(db_path: &Path, v: &Value) -> anyhow::Result<PathBuf> {
    let stage = stage_path(db_path, "restore-json-db")?;
    let c = db::raw_connect(&stage)?;
    db::migrate::run(&c)?;
    let mut schema = BTreeMap::new();
    {
        let mut stmt = c.prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let names = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        for table in names {
            let mut ts = c.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
            let cols = ts
                .query_map([], |r| r.get::<_, String>(1))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(ts);
            schema.insert(table, cols);
        }
    }
    validate_legacy_json_shape(v, &schema)?;
    c.execute_batch("PRAGMA foreign_keys=OFF;")?;
    // Only this fresh, private staging database is empty. Install V12 after
    // loading: OR REPLACE on a unique source would silently erase history.
    let import = c.unchecked_transaction()?;
    import.execute_batch("DROP INDEX idx_decisions_live_source;")?;
    if let Some(tables) = v.get("tables").and_then(Value::as_object) {
        for (table, rows) in tables {
            if !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(anyhow::anyhow!("旧 JSON 非法表名：{table}"));
            }
            let Some(rows) = rows.as_array() else {
                return Err(anyhow::anyhow!("旧 JSON 表 {table} 不是数组，拒绝损坏包"));
            };
            let cols: Vec<String> = {
                let mut stmt = c.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);
                rows
            };
            if cols.is_empty() {
                return Err(anyhow::anyhow!("旧 JSON 表不在当前 schema，拒绝静默丢弃：{table}"));
            }
            for row in rows {
                let Some(obj) = row.as_object() else {
                    return Err(anyhow::anyhow!("旧 JSON 表 {table} 含非对象行，拒绝静默跳过"));
                };
                if let Some(extra) = obj.keys().find(|k| !cols.iter().any(|c| c == *k)) {
                    return Err(anyhow::anyhow!(
                        "旧 JSON 表 {table} 含当前 schema 未知列 {extra}，拒绝静默丢弃"
                    ));
                }
                let present: Vec<&String> = cols.iter().filter(|c| obj.contains_key(*c)).collect();
                if present.is_empty() {
                    return Err(anyhow::anyhow!("旧 JSON 表 {table} 含空对象行，拒绝损坏包"));
                }
                let names = present.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(",");
                let marks = (1..=present.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
                let vals: Vec<rusqlite::types::Value> = present
                    .iter()
                    .map(|c| json_to_sql(&obj[*c]))
                    .collect();
                // Never silently replace a decision or a revision of its local evidence.
                let insert = if matches!(table.as_str(), "decisions" | "decision_followups") {
                    "INSERT"
                } else {
                    "INSERT OR REPLACE"
                };
                import.execute(
                    &format!("{insert} INTO \"{table}\" ({names}) VALUES ({marks})"),
                    rusqlite::params_from_iter(vals),
                )?;
            }
        }
    }
    db::migrate::install_decision_source_guard(&import)?;
    import.commit()?;
    // 旧 JSON 可能在 migrate 到 V9 之后才 INSERT agent_roster，不经过 V8 回填；
    // 必须在这里显式执行旧通道停用语义，避免非 pi 旧 agent 被恢复成 enabled。
    c.execute(
        "UPDATE agent_roster SET enabled=0 WHERE deleted=0 AND kind != 'pi'",
        [],
    )?;
    drop(c);
    Ok(stage)
}

fn json_to_sql(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => n
            .as_i64()
            .map(rusqlite::types::Value::Integer)
            .or_else(|| n.as_f64().map(rusqlite::types::Value::Real))
            .unwrap_or(rusqlite::types::Value::Null),
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        Value::Array(_) | Value::Object(_) => {
            rusqlite::types::Value::Text(serde_json::to_string(v).unwrap_or_default())
        }
    }
}

#[cfg(test)]
fn test_restore_enter_hook() -> anyhow::Result<()> {
    let Ok(dir) = std::env::var("WORKBENCH_BACKUP_TEST_PHASE_DIR") else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    if !dir.is_dir() {
        return Err(anyhow::anyhow!("WORKBENCH_BACKUP_TEST_PHASE_DIR 不存在"));
    }
    fs::write(dir.join("restore-entered"), b"entered")?;
    let release = dir.join("restore-release");
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !release.exists() {
        if std::time::Instant::now() >= deadline {
            return Err(anyhow::anyhow!("等待 restore-release 超时"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
fn test_crash_after_new_wal(db_path: &Path) -> anyhow::Result<()> {
    if std::env::var("WORKBENCH_BACKUP_TEST_CRASH").as_deref() != Ok("after_new_wal") {
        return Ok(());
    }
    let c = Connection::open(db_path)?;
    let mode: String = c.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(anyhow::anyhow!("新库未能进入 WAL 模式：{mode}"));
    }
    c.execute_batch("PRAGMA wal_autocheckpoint=0;")?;
    c.execute(
        "INSERT OR REPLACE INTO settings (key,value) VALUES ('backup.test.wal','written')",
        [],
    )?;
    let wal = PathBuf::from(format!("{}-wal", db_path.display()));
    let md = fs::metadata(&wal)?;
    if md.len() == 0 {
        return Err(anyhow::anyhow!("新 WAL 存在但为空，拒绝假装验证"));
    }
    std::process::abort();
}

/// 恢复：确认包身份后，自动完整备份 → 维护 → staging → DB+文件整包替换 → 收口。
pub fn restore_backup(
    db_path: &Path,
    package_path: &Path,
    expected_sha: &str,
    owner: &str,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<RestoreResult> {
    let bytes = read_bounded(package_path, MAX_PACKAGE_BYTES)?;
    let sha = sha256_hex(&bytes);
    if sha != expected_sha {
        return Err(anyhow::anyhow!("备份包身份不匹配（预览后文件被替换），拒绝恢复"));
    }
    let preview = preview_backup(db_path, package_path)?;
    if preview.package_sha256 != sha {
        return Err(anyhow::anyhow!("备份包在预览期间被替换，拒绝恢复"));
    }
    if !preview.can_restore {
        return Err(anyhow::anyhow!("备份预览不可恢复"));
    }
    check_cancel(cancel)?;
    let mut guard =
        maintenance::MaintenanceGuard::begin(db_path, owner, "full restore", timeout, cancel)?;
    // 先等 idle 再停空闲 Host；cancel 等待期间不改变当前任务。
    manager::global().stop_all_checked()?;
    #[cfg(test)]
    test_restore_enter_hook()?;
    // 恢复前完整备份当前状态（在维护冻结连接上快照，含 native/管理文件）。
    let auto_dir = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups");
    fs::create_dir_all(&auto_dir)?;
    let auto_path = auto_dir.join(format!("workbench-full-pre-restore-{}.json", db::new_id()));
    let auto_sha = {
        let conn = guard
            .conn()
            .ok_or_else(|| anyhow::anyhow!("维护冻结连接缺失"))?;
        progress("auto-backup", "恢复前完整备份当前状态", 0, 0);
        let mut current = snapshot_locked(conn, "full", cancel, false)?;
        guard.release_frozen_keep_exclusive();
        fill_database(&mut current, db_path)?;
        write_package(&auto_path, &current, MAX_PACKAGE_BYTES)?
    };
    // staging 验证（仍持有 access 门，外部写入被挡）。
    let (stage_db, stage_files, imported_tables) = if preview.format == "legacy-json" {
        let v: Value = serde_json::from_slice(&bytes)?;
        let db = restore_legacy_json(db_path, &v)?;
        (db, Vec::new(), 0usize)
    } else if preview.format == "legacy-db" {
        let db = stage_path(db_path, "restore-db")?;
        fs::write(&db, &bytes)?;
        let c = db::raw_connect(&db)?;
        db::migrate::run(&c)?;
        drop(c);
        (db, Vec::new(), 0usize)
    } else {
        let pkg: BackupPackage = serde_json::from_value(
            serde_json::from_slice::<Value>(&bytes).map_err(|e| anyhow::anyhow!("包 JSON 损坏：{e}"))?,
        )?;
        validate_package(&pkg, preview.current_schema_version)?;
        let db = restore_stage(db_path, &pkg)?;
        let mut staged = Vec::new();
        for f in &pkg.files {
            let data = B64.decode(&f.data_base64)?;
            let rel = safe_relative(Path::new(&f.path))?;
            let p = stage_path(db_path, &format!("file-{}-{}", f.category, db::new_id()))?;
            fs::write(&p, &data)?;
            staged.push((f.category.clone(), rel, p));
        }
        (db, staged, pkg.tables.len())
    };
    // 当前管理根；先记录，再从 journal 可回滚。
    let cur_conn = db::raw_connect(db_path)?;
    let root_set = roots(&cur_conn);
    validate_root_overlap(&root_set)?;
    let pre_revision: i64 = cur_conn
        .query_row("SELECT revision FROM change_revision WHERE id=1", [], |r| r.get(0))
        .unwrap_or(0);
    drop(cur_conn);
    let journal_path = journal_path(db_path);
    let rollback_db = stage_path(db_path, "rollback-db")?;
    {
        let saved = read_bounded(&auto_path, MAX_PACKAGE_BYTES)?;
        if sha256_hex(&saved) != auto_sha {
            anyhow::bail!("恢复前备份已变化，停止恢复");
        }
        let auto_pkg: BackupPackage = serde_json::from_slice(&saved)?;
        fs::write(&rollback_db, B64.decode(&auto_pkg.database_base64)?)?;
        OpenOptions::new().write(true).open(&rollback_db)?.sync_all()?;
    }
    let mut journal_roots = Vec::new();
    let mut roots_to_backup: Vec<(&str, &PathBuf)> = Vec::new();
    if preview.format == FORMAT {
        roots_to_backup = vec![("pi", &root_set.pi_root)];
        if preview.kind == "full" {
            roots_to_backup.push(("skills", &root_set.skills));
            roots_to_backup.push(("plugins", &root_set.plugins));
            roots_to_backup.push(("archives", &root_set.archives));
        }
    }
    for (category, root) in roots_to_backup {
        let rollback = stage_path(db_path, &format!("rollback-{category}"))?;
        copy_tree_files(root, &rollback, &[])?;
        journal_roots.push(JournalRoot {
            category: category.into(),
            root: root.display().to_string(),
            rollback: rollback.display().to_string(),
            tree_sha256: tree_sha256(&rollback)?,
        });
    }
    let mut journal = RestoreJournal {
        format: FORMAT.into(),
        db_path: db_path.display().to_string(),
        rollback_db: rollback_db.display().to_string(),
        rollback_db_sha256: sha256_hex(&fs::read(&rollback_db)?),
        kind: preview.kind.clone(),
        legacy: preview.legacy,
        state: "replacing".into(),
        roots: journal_roots,
    };
    write_atomic(
        &journal_path,
        &serde_json::to_vec_pretty(&journal)?,
    )?;
    guard.release_frozen_keep_exclusive();
    let result = (|| -> anyhow::Result<()> {
        // checkpoint 后替换 DB；保留父目录和所有锁文件路径对象。
        {
            let c = db::raw_connect(db_path)?;
            let _ = c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
        let wal = PathBuf::from(format!("{}-wal", db_path.display()));
        let shm = PathBuf::from(format!("{}-shm", db_path.display()));
        remove_if_exists(&wal)?;
        remove_if_exists(&shm)?;
        let new_db = stage_path(db_path, "new-db")?;
        fs::copy(&stage_db, &new_db)
            .map_err(|e| anyhow::anyhow!("复制 staging DB 失败：{e}"))?;
        replace_file_atomic(&new_db, db_path)?;
        #[cfg(test)]
        if std::env::var("WORKBENCH_BACKUP_TEST_CRASH").as_deref() == Ok("after_db") {
            std::process::abort();
        }
        #[cfg(test)]
        test_crash_after_new_wal(db_path)?;
        #[cfg(test)]
        if FAIL_AFTER_DB_REPLACE.swap(false, Ordering::SeqCst) {
            return Err(anyhow::anyhow!("test failpoint after DB replace"));
        }
        journal.state = "files".into();
        write_atomic(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;
        // 管理文件替换；只清理由本包覆盖的根内容，auth/锁文件始终跳过。
        let staged_by_cat: BTreeMap<String, Vec<&(String, String, PathBuf)>> = {
            let mut m: BTreeMap<String, Vec<&(String, String, PathBuf)>> = BTreeMap::new();
            for s in &stage_files {
                m.entry(s.0.clone()).or_default().push(s);
            }
            m
        };
        if preview.format == FORMAT && preview.kind == "full" {
            for cat in ["skills", "plugins", "archives"] {
                let root = match cat {
                    "skills" => &root_set.skills,
                    "plugins" => &root_set.plugins,
                    _ => &root_set.archives,
                };
                ensure_safe_root(root)?;
                let wanted: HashSet<String> = staged_by_cat
                    .get(cat)
                    .map(|v| v.iter().map(|s| s.1.to_ascii_lowercase()).collect())
                    .unwrap_or_default();
                remove_unwanted_files(root, root, &wanted, &mut 0)?;
                if let Some(items) = staged_by_cat.get(cat) {
                    for (_, rel, p) in items {
                        let dst = safe_join(root, rel)?;
                        if let Some(parent) = dst.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::copy(p, &dst)
                            .map_err(|e| anyhow::anyhow!("写入恢复文件 {} 失败：{e}", dst.display()))?;
                    }
                }
            }
            // Pi 文件按 package 布局覆盖；auth 不在包内，绝不动。
            // 对 pi 根只处理 agents 下的 sessions/queue，避免碰到 auth/锁。
        }
        if preview.format == FORMAT {
            let pi_files: Vec<&(String, String, PathBuf)> = stage_files
                .iter()
                .filter(|s| s.0 == "pi")
                .collect();
            replace_pi_files(&root_set.pi_root, &pi_files)?;
        }
        #[cfg(test)]
        if FAIL_AFTER_FILES.swap(false, Ordering::SeqCst) {
            return Err(anyhow::anyhow!("test failpoint after managed files switch"));
        }
        #[cfg(test)]
        if std::env::var("WORKBENCH_BACKUP_TEST_CRASH").as_deref() == Ok("after_files") {
            std::process::abort();
        }
        if preview.format == FORMAT {
            for (cat, rel, _) in &stage_files {
                let root = match cat.as_str() {
                    "pi" => &root_set.pi_root,
                    "skills" => &root_set.skills,
                    "plugins" => &root_set.plugins,
                    "archives" => &root_set.archives,
                    _ => return Err(anyhow::anyhow!("未知恢复类别：{cat}")),
                };
                let dst = safe_join(root, rel)?;
                if !dst.is_file() {
                    return Err(anyhow::anyhow!("恢复文件未落到目标根：{rel}"));
                }
            }
        }
        // 收口：迁移、外部路径解绑、撤权、中断待执行、revision 前进。
        let c = db::raw_connect(db_path)?;
        db::migrate::run(&c)?;
        let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(anyhow::anyhow!("恢复后数据库 integrity_check 失败：{integrity}"));
        }
        let fk_bad: i64 = c.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
        if fk_bad != 0 {
            return Err(anyhow::anyhow!("恢复后外键检查失败：{fk_bad}"));
        }
        #[cfg(test)]
        if std::env::var("WORKBENCH_BACKUP_TEST_CRASH").as_deref() == Ok("before_sanitize") {
            std::process::abort();
        }
        sanitize_settings(&c, &root_set)?;
        // A restored image is never allowed to resume another installation's connection.
        // Preserve unsent data and conflicts for review, without a usable device binding.
        c.execute_batch("DELETE FROM sync_state;")?;
        revoke_and_interrupt(&c, pre_revision)?;
        drop(c);
        // 只有 DB/文件/卫生/撤权/revision 全部成功后才允许 committed；此前崩溃走回滚。
        journal.state = "committed".into();
        write_atomic(&journal_path, &serde_json::to_vec_pretty(&journal)?)?;
        Ok(())
    })();
    if let Err(e) = result {
        let rollback = rollback_from_journal(db_path, &journal_path);
        if rollback.is_err() {
            // 回滚材料是最后恢复手段：保留 journal/DB/根备份，绝不清理或谎报已恢复。
            guard.release();
            return Err(anyhow::anyhow!(
                "恢复失败且回滚失败；journal/回滚材料已保留，需人工或启动恢复：{e:#}; rollback={:?}",
                rollback.err()
            ));
        }
        cleanup_stage(&stage_db);
        for (_, _, p) in &stage_files {
            cleanup_stage(p);
        }
        cleanup_stage(&rollback_db);
        guard.release();
        return Err(anyhow::anyhow!("恢复失败，已回滚当前状态：{e:#}"));
    }
    // 先确认 Host 停止；失败时 committed journal/回滚材料仍在，不谎称已保留却先删。
    if let Err(e) = manager::global().stop_all_checked() {
        guard.release();
        return Err(anyhow::anyhow!(
            "恢复已提交，但 Pi Host 缓存停止未确认；committed journal/回滚材料已保留：{e:#}"
        ));
    }
    fs::remove_file(&journal_path)
        .map_err(|e| anyhow::anyhow!("恢复已提交但清理 journal 失败，需启动重试：{e}"))?;
    cleanup_stage(&stage_db);
    for (_, _, p) in &stage_files {
        cleanup_stage(p);
    }
    cleanup_stage(&rollback_db);
    guard.release();
    progress("done", "恢复完成", 0, 0);
    let c = db::raw_connect(db_path)?;
    let rev: i64 = c
        .query_row("SELECT revision FROM change_revision WHERE id=1", [], |r| r.get(0))
        .unwrap_or(0);
    drop(c);
    Ok(RestoreResult {
        status: "restored".into(),
        package_sha256: sha,
        auto_backup_path: auto_path.display().to_string(),
        restored_tables: imported_tables,
        restored_files: stage_files.len(),
        change_revision: rev,
        warnings: preview.warnings,
    })
}

fn replace_pi_files(root: &Path, files: &[&(String, String, PathBuf)]) -> anyhow::Result<()> {
    if !root.exists() {
        fs::create_dir_all(root.join("agents"))?;
    }
    ensure_safe_root(root)?;
    let wanted: HashSet<String> = files
        .iter()
        .map(|(_, rel, _)| rel.to_ascii_lowercase())
        .collect();
    let agents = root.join("agents");
    if agents.is_dir() {
        for a in fs::read_dir(&agents)? {
            let a = a?;
            if !a.file_type()?.is_dir() || is_reparse(&a.path())? {
                continue;
            }
            for sub in ["sessions", "queue"] {
                let d = a.path().join(sub);
                if d.is_dir() {
                    remove_unwanted_files(root, &d, &wanted, &mut 0)?;
                }
            }
        }
    }
    // 只替换 package 中出现的 agents/*/{sessions,queue} 文件；不删 auth。
    for (_, rel, src) in files {
        if !rel.starts_with("agents/")
            || !(rel.contains("/sessions/") || rel.contains("/queue/"))
        {
            return Err(anyhow::anyhow!("Pi 备份路径越界：{rel}"));
        }
        let dst = safe_join(root, rel)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, &dst)?;
    }
    Ok(())
}

fn remove_unwanted_files(
    base: &Path,
    dir: &Path,
    wanted: &HashSet<String>,
    _count: &mut usize,
) -> anyhow::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    ensure_safe_root(dir)?;
    for e in fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if is_lock_name(&name) || is_excluded_name(&name) || is_auth_path(&p) {
            continue;
        }
        if is_reparse(&p)? {
            return Err(anyhow::anyhow!("管理文件是链接/reparse，拒绝替换：{}", p.display()));
        }
        if p.is_dir() {
            remove_unwanted_files(base, &p, wanted, _count)?;
            if fs::read_dir(&p)?.next().is_none() {
                let _ = fs::remove_dir(&p);
            }
        } else {
            let rel = safe_relative(p.strip_prefix(base)?)?;
            if !wanted.contains(&rel.to_ascii_lowercase()) {
                fs::remove_file(&p)?;
            }
        }
    }
    Ok(())
}

fn copy_tree_files(src: &Path, dst: &Path, skip: &[&str]) -> anyhow::Result<()> {
    if !src.exists() {
        fs::create_dir_all(dst)?;
        return Ok(());
    }
    ensure_safe_root(src)?;
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if skip.contains(&name.as_str()) || is_lock_name(&name) || is_excluded_name(&name) || is_auth_path(&p) {
            continue;
        }
        if is_reparse(&p)? {
            return Err(anyhow::anyhow!("回滚目录包含链接/reparse：{}", p.display()));
        }
        let target = dst.join(&name);
        if p.is_dir() {
            copy_tree_files(&p, &target, skip)?;
        } else if p.is_file() {
            fs::copy(&p, &target)
                .map_err(|e| anyhow::anyhow!("复制回滚树 {} 失败：{e}", target.display()))?;
            OpenOptions::new()
                .write(true)
                .open(&target)
                .and_then(|f| f.sync_all())
                .map_err(|e| anyhow::anyhow!("刷盘回滚树 {} 失败：{e}", target.display()))?;
        }
    }
    Ok(())
}

fn journal_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name("workbench.restore-journal.json")
}

fn tree_sha256(root: &Path) -> anyhow::Result<String> {
    fn walk(
        base: &Path,
        dir: &Path,
        depth: usize,
        count: &mut usize,
        total: &mut u64,
        out: &mut Vec<Value>,
    ) -> anyhow::Result<()> {
        if depth > MAX_DEPTH {
            return Err(anyhow::anyhow!("回滚树层级过深"));
        }
        for e in fs::read_dir(dir)? {
            let e = e?;
            let p = e.path();
            let n = e.file_name().to_string_lossy().into_owned();
            if is_lock_name(&n) || is_excluded_name(&n) || is_auth_path(&p) {
                continue;
            }
            if is_reparse(&p)? {
                return Err(anyhow::anyhow!("回滚材料含链接/reparse，拒绝：{}", p.display()));
            }
            if p.is_dir() {
                walk(base, &p, depth + 1, count, total, out)?;
            } else if p.is_file() {
                let rel = safe_relative(p.strip_prefix(base)?)?;
                let md = fs::symlink_metadata(&p)?;
                if md.len() > MAX_FILE_BYTES {
                    return Err(anyhow::anyhow!("回滚文件超过单文件上限：{rel}"));
                }
                let bytes = read_bounded(&p, MAX_FILE_BYTES)?;
                *count += 1;
                *total = total.saturating_add(bytes.len() as u64);
                if *count > MAX_FILES || *total > MAX_TOTAL_FILE_BYTES {
                    return Err(anyhow::anyhow!("回滚树超过数量/容量上限"));
                }
                out.push(serde_json::json!({"path": rel, "len": bytes.len(), "sha": sha256_hex(&bytes)}));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    if root.exists() {
        let mut count = 0usize;
        let mut total = 0u64;
        walk(root, root, 0, &mut count, &mut total, &mut out)?;
    }
    out.sort_by_key(|v| v.get("path").and_then(Value::as_str).unwrap_or("").to_string());
    Ok(sha256_hex(serde_json::to_vec(&out)?.as_slice()))
}

fn restore_pi_scoped(root: &Path, rollback: &Path) -> anyhow::Result<()> {
    // 只恢复 agents/*/sessions|queue；auth、lease/lock 与应用配置绝不进入回滚面。
    let agents = root.join("agents");
    if agents.is_dir() {
        for a in fs::read_dir(&agents)? {
            let a = a?;
            if !a.file_type()?.is_dir() || is_reparse(&a.path())? {
                continue;
            }
            for sub in ["sessions", "queue"] {
                let d = a.path().join(sub);
                if d.is_dir() {
                    remove_unwanted_files(root, &d, &HashSet::new(), &mut 0)?;
                }
            }
        }
    }
    let rb_agents = rollback.join("agents");
    if rb_agents.is_dir() {
        for a in fs::read_dir(&rb_agents)? {
            let a = a?;
            if !a.file_type()?.is_dir() || is_reparse(&a.path())? {
                continue;
            }
            for sub in ["sessions", "queue"] {
                let src = a.path().join(sub);
                if src.is_dir() {
                    copy_tree_files(&src, &agents.join(a.file_name()).join(sub), &[])?;
                }
            }
        }
    }
    Ok(())
}

fn read_restore_journal(db_path: &Path, path: &Path) -> anyhow::Result<RestoreJournal> {
    let data = read_bounded(path, 256 * 1024)?;
    let j: RestoreJournal = serde_json::from_slice(&data)
        .map_err(|e| anyhow::anyhow!("restore journal 损坏：{e}"))?;
    if j.format != FORMAT || Path::new(&j.db_path) != db_path {
        return Err(anyhow::anyhow!("restore journal format/DB 身份不匹配"));
    }
    if !matches!(j.kind.as_str(), "full" | "json" | "db") {
        return Err(anyhow::anyhow!("restore journal kind 非法：{}", j.kind));
    }
    let mut cats = HashSet::new();
    for r in &j.roots {
        if !cats.insert(r.category.clone()) {
            return Err(anyhow::anyhow!("restore journal 根类别重复：{}", r.category));
        }
    }
    if j.legacy {
        if !j.roots.is_empty() {
            return Err(anyhow::anyhow!("legacy journal 不得覆盖管理文件根"));
        }
    } else {
        let expected: HashSet<&str> = if j.kind == "full" {
            ["pi", "skills", "plugins", "archives"].into_iter().collect()
        } else {
            ["pi"].into_iter().collect()
        };
        if cats.len() != expected.len() || !cats.iter().all(|c| expected.contains(c.as_str())) {
            return Err(anyhow::anyhow!("restore journal 根类别集合不完整/非法"));
        }
    }
    Ok(j)
}

fn remove_if_exists(path: &Path) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("删除 WAL/SHM 失败（{}）：{e}", path.display())),
    }
}

fn rollback_from_journal(db_path: &Path, journal: &Path) -> anyhow::Result<()> {
    let j = read_restore_journal(db_path, journal)?;
    if Path::new(&j.db_path) != db_path {
        return Err(anyhow::anyhow!("journal 不属于当前数据库，拒绝回滚"));
    }
    if j.state == "committed" {
        return Ok(());
    }
    let base = db_path.parent().unwrap_or_else(|| Path::new("."));
    let rb = PathBuf::from(&j.rollback_db);
    if rb.parent() != Some(base)
        || !rb
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with(".workbench-rollback-db-"))
        || is_reparse(&rb)?
    {
        return Err(anyhow::anyhow!("journal 回滚数据库路径不安全，拒绝"));
    }
    if j.rollback_db_sha256.is_empty()
        || sha256_hex(&read_bounded(&rb, MAX_PACKAGE_BYTES)?) != j.rollback_db_sha256
    {
        return Err(anyhow::anyhow!("journal 回滚数据库哈希缺失或不匹配，拒绝"));
    }
    // 回滚根必须由回滚 DB 的恢复前 settings + 固定 pi_root 推导，不能信任 journal 任意路径。
    let rb_conn = Connection::open_with_flags(&rb, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let expected_roots = roots(&rb_conn);
    validate_root_overlap(&expected_roots)?;
    drop(rb_conn);
    let expected = [
        ("pi", &expected_roots.pi_root),
        ("skills", &expected_roots.skills),
        ("plugins", &expected_roots.plugins),
        ("archives", &expected_roots.archives),
    ];
    // 先验证全部回滚材料，再动当前 DB/文件；缺任一材料立即失败并保留 journal。
    for r in &j.roots {
        let Some((_, expected_path)) = expected.iter().find(|(c, _)| *c == r.category) else {
            return Err(anyhow::anyhow!("journal 未知管理根类别：{}", r.category));
        };
        if Path::new(&r.root) != expected_path.as_path() {
            return Err(anyhow::anyhow!(
                "journal 根 {} 与回滚 DB 配置不一致，拒绝：{}",
                r.category,
                r.root
            ));
        }
        let rr = PathBuf::from(&r.rollback);
        let root = PathBuf::from(&r.root);
        if !root.is_absolute() || (root.exists() && is_reparse(&root)?) {
            return Err(anyhow::anyhow!("journal 管理根不安全，拒绝：{}", root.display()));
        }
        if rr.parent() != Some(base)
            || !rr
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".workbench-rollback-"))
        {
            return Err(anyhow::anyhow!("journal 根回滚路径不安全，拒绝：{}", rr.display()));
        }
        if r.tree_sha256.is_empty() || !rr.exists() {
            return Err(anyhow::anyhow!("journal 缺回滚根材料：{}", r.category));
        }
        if tree_sha256(&rr)? != r.tree_sha256 {
            return Err(anyhow::anyhow!("journal 回滚根哈希不匹配：{}", r.category));
        }
    }
    if !rb.is_file() {
        return Err(anyhow::anyhow!("journal rollback DB 缺失"));
    }
    // 先只读校验 rollback DB，再替换当前主库。
    {
        let c = Connection::open_with_flags(&rb, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let ok: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        let fk: i64 = c.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
        drop(c);
        if ok != "ok" || fk != 0 {
            return Err(anyhow::anyhow!("rollback DB 校验失败：integrity={ok}, fk={fk}"));
        }
    }
    let rb_stage = db_path.with_file_name(format!(".workbench-rollback-new-{}.db", db::new_id()));
    fs::copy(&rb, &rb_stage)
        .map_err(|e| anyhow::anyhow!("准备回滚数据库失败：{e}"))?;
    if sha256_hex(&read_bounded(&rb_stage, MAX_PACKAGE_BYTES)?) != j.rollback_db_sha256 {
        let _ = fs::remove_file(&rb_stage);
        return Err(anyhow::anyhow!("回滚数据库暂存哈希不匹配"));
    }
    remove_if_exists(&PathBuf::from(format!("{}-wal", db_path.display())))?;
    remove_if_exists(&PathBuf::from(format!("{}-shm", db_path.display())))?;
    replace_file_atomic(&rb_stage, db_path)
        .map_err(|e| anyhow::anyhow!("替换回滚数据库失败：{e}"))?;
    let check = Connection::open(db_path)?;
    let ok: String = check.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    let fk: i64 = check.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
    drop(check);
    if ok != "ok" || fk != 0 {
        return Err(anyhow::anyhow!("回滚后数据库校验失败：integrity={ok}, fk={fk}"));
    }
    for r in &j.roots {
        let root = PathBuf::from(&r.root);
        let rb = PathBuf::from(&r.rollback);
        if !root.is_absolute() || root.exists() && is_reparse(&root)? {
            return Err(anyhow::anyhow!("journal 管理根不安全，拒绝：{}", root.display()));
        }
        if rb.parent() != Some(base)
            || !rb
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".workbench-rollback-"))
        {
            return Err(anyhow::anyhow!("journal 根回滚路径不安全，拒绝"));
        }
        if rb.exists() {
            if r.category == "pi" {
                restore_pi_scoped(&root, &rb)?;
            } else {
                remove_unwanted_files(&root, &root, &HashSet::new(), &mut 0)
                    .map_err(|e| anyhow::anyhow!("回滚清理 {} 失败：{e:#}", root.display()))?;
                copy_tree_files(&rb, &root, &[])
                    .map_err(|e| anyhow::anyhow!("回滚文件 {} 失败：{e:#}", root.display()))?;
            }
        }
    }
    fs::remove_file(journal)
        .map_err(|e| anyhow::anyhow!("回滚成功但清理 journal 失败，保留材料待重试：{e}"))?;
    Ok(())
}

/// 启动时调用：未完成 restore journal 回滚，已 committed 仅清理。
pub fn recover_pending_restore(db_path: &Path) -> anyhow::Result<()> {
    let j = journal_path(db_path);
    if !j.exists() {
        return Ok(());
    }
    // 与普通 GUI/MCP 写共用 owner/start/access 门；startup 无法等 DB idle，但新连接会被挡住。
    let _locks = acquire_startup_locks(db_path, "startup-recover", "未完成恢复回滚")?;
    // 等锁期间另一个启动恢复可能已清理；重新检查，不把已清理当损坏。
    if !j.exists() {
        return Ok(());
    }
    let journal = read_restore_journal(db_path, &j)?;
    if journal.state == "committed" {
        fs::remove_file(&j)
            .map_err(|e| anyhow::anyhow!("清理 committed journal 失败：{e}"))?;
        return Ok(());
    }
    rollback_from_journal(db_path, &j)
}

fn sanitize_settings(conn: &Connection, target: &RootSet) -> anyhow::Result<()> {
    // 恢复文件写入的是“当前实际目标根”；settings 必须绑定同一目标根，不能先写自定义根
    // 再删除 settings 导致应用之后读默认根。旧包绝对路径被当前目标覆盖。
    conn.execute("DELETE FROM settings WHERE key='agent.default_repo'", [])?;
    let export_target = target.export_dir.display().to_string();
    for (key, value) in [
        ("skills.dir", target.skills.display().to_string()),
        ("plugins.dir", target.plugins.display().to_string()),
        ("export_dir", export_target),
    ] {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![key, value],
        )?;
    }
    Ok(())
}

fn revoke_and_interrupt(conn: &Connection, pre_revision: i64) -> anyhow::Result<()> {
    let now = db::now_ts();
    conn.execute(
        "UPDATE session_grants SET active=0, revoked_at=?1, updated_at=?1 WHERE active=1",
        [&now],
    )?;
    conn.execute(
        "UPDATE approval_requests SET status='superseded', resolved_at=?1 WHERE status='pending'",
        [&now],
    )?;
    conn.execute(
        "UPDATE pi_turns SET status='interrupted', error='restore: requires manual continue',
            updated_at=?1 WHERE status IN ('queued','running','awaiting_approval')",
        [&now],
    )?;
    conn.execute(
        "UPDATE agent_tasks SET status='interrupted', error='restore: requires manual redispatch',
            updated_at=?1 WHERE status IN ('queued','running','awaiting_approval')",
        [&now],
    )?;
    conn.execute(
        "UPDATE tool_executions SET status='failed', error='restore: requires manual verification',
            updated_at=?1 WHERE status IN ('running','awaiting_approval')",
        [&now],
    )?;
    let package_rev: i64 = conn
        .query_row("SELECT revision FROM change_revision WHERE id=1", [], |r| r.get(0))
        .unwrap_or(0);
    let next = pre_revision.max(package_rev).saturating_add(1);
    conn.execute(
        "UPDATE change_revision SET revision=?1 WHERE id=1",
        [next],
    )?;
    Ok(())
}

fn cleanup_stage(p: &Path) {
    if p.is_dir() {
        let _ = fs::remove_dir_all(p);
    } else {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{boards, todos};
    use serde_json::json;

    fn temp_db() -> (tempfile::TempDir, PathBuf, Connection) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("workbench.db");
        let _ = db::open_initialized(&path).unwrap();
        let conn = db::raw_connect(&path).unwrap();
        (tmp, path, conn)
    }

    #[test]
    fn team_private_tree_cannot_become_a_managed_root_or_restore_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("local").join("WorkBench.Team.Private.v1");
        let leaf = root.join("workspace");
        fs::create_dir_all(&leaf).unwrap();
        fs::write(leaf.join("sample.sqlite3"), b"synthetic-only").unwrap();
        for path in [&dir.path().join("local"), &root, &leaf, &leaf.join("new-child")] {
            let normalized = normalized_root(path).unwrap();
            assert!(separate_from_team_private(&[normalized], &root).is_err());
        }
        let separate = normalized_root(&dir.path().join("local/WorkBench.Team.Private.v1-test")).unwrap();
        separate_from_team_private(&[separate], &root).unwrap();
    }

    #[test]
    fn full_package_roundtrip_tables_and_managed_files() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let b = boards::create(&crate::db::context(&conn), "备份板块", "#112233").unwrap();
        todos::create(&crate::db::context(&conn), &todos::NewTodo { title: "备份待办".into(), board_id: Some(b.id), ..Default::default() }).unwrap();
        let dir = tmp.path().join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x.md"), b"# skill").unwrap();
        let plugins = tmp.path().join("plugins");
        let _ = fs::remove_dir_all(archives_root());
        let archives = archives_root().join("p").join("2026").join("10");
        let exports = tmp.path().join("exports");
        fs::create_dir_all(&plugins).unwrap();
        fs::create_dir_all(&archives).unwrap();
        fs::write(plugins.join("hello.bin"), [0u8, 1, 2, 255]).unwrap();
        fs::write(archives.join("讨论.md"), b"archive").unwrap();
        assert!(
            !archives.starts_with(&exports),
            "archives 必须独立于自定义 export_dir"
        );
        for (k, v) in [
            ("skills.dir", dir.display().to_string()),
            ("plugins.dir", plugins.display().to_string()),
            ("export_dir", exports.display().to_string()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
        let dest = tmp.path().join("out.json");
        let created = create_backup(&path, &dest, "full", "test", Duration::from_secs(5), None)
            .unwrap();
        assert!(dest.is_file());
        assert!(created.table_counts.contains_key("todos"));
        let raw: Value = serde_json::from_slice(&fs::read(&dest).unwrap()).unwrap();
        assert_eq!(raw["app"], "个人工作台");
        assert_eq!(raw["schema_version"], created.schema_version);
        assert!(raw["exported_at"].is_string());
        assert!(raw["tables"]["todos"].is_array());
        let p = preview_backup(&path, &dest).unwrap();
        assert!(p.can_restore);
        assert_eq!(p.package_sha256, created.package_sha256);
        assert_eq!(p.file_counts.get("plugins"), Some(&1));
        assert_eq!(p.file_counts.get("archives"), Some(&1));
        assert!(p.external_settings_paths.iter().any(|s| s.starts_with("skills.dir=")));
    }

    #[test]
    fn restore_roundtrip_replaces_db_and_managed_files_and_bumps_revision() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let board = boards::create(&crate::db::context(&conn), "恢复前板块", "#111111").unwrap();
        let skills = tmp.path().join("managed-skills");
        let plugins = tmp.path().join("managed-plugins");
        let exports = tmp.path().join("managed-exports");
        fs::create_dir_all(&skills).unwrap();
        fs::create_dir_all(&plugins).unwrap();
        fs::create_dir_all(&exports).unwrap();
        fs::write(skills.join("keep.md"), b"old-skill").unwrap();
        fs::write(plugins.join("bin.dat"), [9u8, 8, 7, 0, 255]).unwrap();
        let _ = fs::remove_dir_all(archives_root());
        let archive_dir = archives_root().join("项目").join("2026").join("10");
        fs::create_dir_all(&archive_dir).unwrap();
        fs::write(archive_dir.join("讨论.md"), b"archive-body").unwrap();
        for (k, v) in [
            ("skills.dir", skills.display().to_string()),
            ("plugins.dir", plugins.display().to_string()),
            ("export_dir", exports.display().to_string()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
        let package = tmp.path().join("snapshot.json");
        let created = create_backup(&path, &package, "full", "test", Duration::from_secs(10), None)
            .unwrap();
        // 变更当前状态后恢复，必须回到包内状态。
        boards::create(&crate::db::context(&conn), "恢复后新增", "#222222").unwrap();
        fs::write(skills.join("keep.md"), b"changed").unwrap();
        fs::write(skills.join("extra.md"), b"extra").unwrap();
        drop(conn);
        let r = restore_backup(
            &path,
            &package,
            &created.package_sha256,
            "test-restore",
            Duration::from_secs(20),
            None,
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(r.status, "restored");
        assert!(Path::new(&r.auto_backup_path).is_file());
        let c = db::raw_connect(&path).unwrap();
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM boards WHERE id=?1", [&board.id], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let extra: i64 = c
            .query_row("SELECT COUNT(*) FROM boards WHERE name='恢复后新增'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(extra, 0, "整包替换不得合并恢复后新增数据");
        let ext: i64 = c
            .query_row("SELECT COUNT(*) FROM settings WHERE key IN ('skills.dir','plugins.dir','export_dir')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ext, 3, "恢复必须把设置绑定到实际写入目标根");
        let bound: String = c
            .query_row("SELECT value FROM settings WHERE key='skills.dir'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(Path::new(&bound), skills);
        let export_bound: String = c
            .query_row("SELECT value FROM settings WHERE key='export_dir'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(Path::new(&export_bound), exports);
        drop(c);
        assert_eq!(fs::read(skills.join("keep.md")).unwrap(), b"old-skill");
        assert!(!skills.join("extra.md").exists());
        assert_eq!(fs::read(plugins.join("bin.dat")).unwrap(), [9u8, 8, 7, 0, 255]);
        assert_eq!(fs::read(archive_dir.join("讨论.md")).unwrap(), b"archive-body");
        assert!(r.change_revision >= 1);
    }

    #[test]
    fn followup_restore_keeps_exact_action_and_rejects_repeated_revisions() {
        use crate::domain::decisions;
        let (_tmp, path, conn) = temp_db();
        let ctx = crate::db::context(&conn);
        let d = decisions::create(&ctx, &decisions::NewDecision {
            title: "方案如何落实".into(), ..Default::default()
        }).unwrap();
        let resolve = |c: &Connection| decisions::submit(&crate::db::context(c), &d.id, decisions::DecisionAction {
            resolution: Some("采用方案一".into()),
            followup: Some(decisions::FollowupInput::Task { todo_id: None }),
            spawn_todo: Some(true), todo_title: Some("测试方案一".into()), ..Default::default()
        }, decisions::EntryPoint::Mcp).unwrap();
        let original = resolve(&conn).spawned_todo_id.unwrap();
        let mut backup = json!({"schema_version":db::migrate::LATEST_VERSION,"tables":{}});
        for table in ["decisions", "decision_followups", "todos", "sync_derived"] {
            backup["tables"][table] = json!(dump_table(&conn, table).unwrap());
        }
        let restored = db::raw_connect(&restore_legacy_json(&path, &backup).unwrap()).unwrap();
        assert_eq!(resolve(&restored).spawned_todo_id, Some(original));
        assert_eq!(todos::list_backlog(&restored, None, None).unwrap().len(), 1);
        let revisions = backup["tables"]["decision_followups"].as_array_mut().unwrap();
        revisions.push(revisions[0].clone());
        assert!(restore_legacy_json(&path, &backup).is_err());
    }

    #[test]
    fn legacy_json_preserves_both_note_decisions_and_guards_future_inserts() {
        let (_tmp, path, _conn) = temp_db();
        let decision = |id: &str, outcome: &str| serde_json::json!({
            "id":id,"title":"kept","status":"decided","source_note_id":"note","resolution":outcome,
            "created_date":"2026-10-01","created_at":"t","updated_at":"t"
        });
        let v = serde_json::json!({
            "schema_version": 1,
            "tables": {
                "quick_notes":[{"id":"note","date":"2026-10-01","content":"one","created_at":"t","updated_at":"t"}],
                "decisions":[decision("a","alpha"),decision("b","beta")]
            }
        });
        let stage = restore_legacy_json(&path, &v).unwrap();
        let c = db::raw_connect(&stage).unwrap();
        let mut stmt = c.prepare("SELECT resolution FROM decisions ORDER BY id").unwrap();
        let outcomes = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap()
            .collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(outcomes, ["alpha", "beta"]);
        assert!(c.execute(
            "INSERT INTO decisions(id,title,source_note_id,created_date,created_at,updated_at)
             VALUES('c','other','note','d','t','t')", []
        ).is_err());
    }

    #[test]
    fn legacy_json_restore_imports_present_tables_and_reports_missing_pi() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let skills = tmp.path().join("legacy-skills");
        let plugins = tmp.path().join("legacy-plugins");
        let exports = tmp.path().join("legacy-exports");
        for d in [&skills, &plugins, &exports] {
            fs::create_dir_all(d).unwrap();
        }
        for (k, v) in [
            ("skills.dir", skills.display().to_string()),
            ("plugins.dir", plugins.display().to_string()),
            ("export_dir", exports.display().to_string()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
        drop(conn);
        let v = serde_json::json!({
            "schema_version": 1,
            "exported_at": "2026-01-01 00:00:00",
            "tables": {"settings": [{"key":"theme","value":"dark"}]}
        });
        let p = tmp.path().join("legacy.json");
        fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        let preview = preview_backup(&path, &p).unwrap();
        assert!(preview.legacy);
        assert!(preview.missing_components.iter().any(|m| m.starts_with("table:")));
        let r = restore_backup(&path, &p, &preview.package_sha256, "legacy", Duration::from_secs(20), None).unwrap();
        assert_eq!(r.status, "restored");
        let c = db::raw_connect(&path).unwrap();
        let theme: String = c.query_row("SELECT value FROM settings WHERE key='theme'", [], |r| r.get(0)).unwrap();
        assert_eq!(theme, "dark");
        drop(c);
        assert!(!journal_path(&path).exists());
    }

    #[test]
    fn restore_failure_after_db_replace_rolls_back_db_and_files() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let b = boards::create(&crate::db::context(&conn), "保留", "#111111").unwrap();
        let skills = tmp.path().join("rb-skills");
        let plugins = tmp.path().join("rb-plugins");
        let exports = tmp.path().join("rb-exports");
        fs::create_dir_all(&skills).unwrap();
        fs::create_dir_all(&plugins).unwrap();
        fs::create_dir_all(&exports).unwrap();
        fs::write(skills.join("a.md"), b"old").unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES ('skills.dir', ?1)",
            [skills.display().to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES ('plugins.dir', ?1)",
            [plugins.display().to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES ('export_dir', ?1)",
            [exports.display().to_string()],
        )
        .unwrap();
        let pkg = tmp.path().join("rb.json");
        let created = create_backup(&path, &pkg, "full", "test", Duration::from_secs(10), None).unwrap();
        boards::create(&crate::db::context(&conn), "当前新增", "#222222").unwrap();
        fs::write(skills.join("a.md"), b"new").unwrap();
        drop(conn);
        FAIL_AFTER_DB_REPLACE.store(true, Ordering::SeqCst);
        let err = restore_backup(&path, &pkg, &created.package_sha256, "test", Duration::from_secs(20), None)
            .unwrap_err();
        assert!(err.to_string().contains("回滚"));
        let c = db::raw_connect(&path).unwrap();
        let now: i64 = c.query_row("SELECT COUNT(*) FROM boards WHERE name='当前新增'", [], |r| r.get(0)).unwrap();
        assert_eq!(now, 1, "失败必须恢复恢复前 DB");
        let old: i64 = c.query_row("SELECT COUNT(*) FROM boards WHERE id=?1", [&b.id], |r| r.get(0)).unwrap();
        assert_eq!(old, 1);
        drop(c);
        assert_eq!(fs::read(skills.join("a.md")).unwrap(), b"new");
        assert!(!journal_path(&path).exists());
    }

    #[test]
    fn path_alias_parent_and_nonexistent_root_overlap_are_rejected() {
        let _serial = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let rs = RootSet {
            pi_root: root.join("pi"),
            skills: root.join("skills"),
            plugins: root.join("plugins"),
            archives: root.join("archives"),
            export_dir: root.join("exports"),
        };
        validate_root_overlap(&rs).unwrap();
        let bad = RootSet {
            pi_root: root.join("pi"),
            skills: root.join("pi").join("nested"),
            plugins: root.join("plugins"),
            archives: root.join("archives"),
            export_dir: root.join("exports"),
        };
        assert!(validate_root_overlap(&bad).is_err());
        let dest = root
            .join("skills")
            .join("..")
            .join("plugins")
            .join("evil.json");
        assert!(validate_output_destination(&root.join("workbench.db"), &dest, &rs).is_err());
        #[cfg(windows)]
        {
            let case = RootSet {
                pi_root: root.join("PI"),
                skills: root.join("skills"),
                plugins: root.join("SKILLS").join("nested"),
                archives: root.join("archives"),
                export_dir: root.join("exports"),
            };
            assert!(validate_root_overlap(&case).is_err(), "Windows 大小写 alias 必须拒绝");
            let target = root.join("junction-target");
            std::fs::create_dir_all(&target).unwrap();
            let junction = root.join("junction-link");
            if std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction)
                .arg(&target)
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                assert!(normalized_root(&junction).is_err(), "junction 必须被祖先 reparse 拒绝");
                let _ = std::fs::remove_dir(&junction);
            }
        }
    }

    #[test]
    fn auth_is_excluded_but_native_session_is_packaged() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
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
                agent_id: agent.id.clone(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        let ap = paths::agent_paths(&agent.id).unwrap();
        ap.ensure_dirs().unwrap();
        fs::write(ap.auth_dir.join("auth.json"), b"{\"key\":\"secret\"}").unwrap();
        let native = serde_json::json!({"type":"session","version":3,"id":sid});
        fs::write(
            ap.session_dir.join(format!("{}.jsonl", sid)),
            serde_json::to_vec(&native).unwrap(),
        )
        .unwrap();
        crate::domain::sessions::set_native_ref(&conn, &sid, Some(&format!("{sid}.jsonl"))).unwrap();
        let dest = tmp.path().join("auth-excluded.json");
        create_backup(&path, &dest, "full", "test", Duration::from_secs(5), None).unwrap();
        let bytes = fs::read(&dest).unwrap();
        let pkg: BackupPackage = serde_json::from_slice(&bytes).unwrap();
        assert!(pkg.files.iter().any(|f| f.category == "pi" && f.path.contains(&sid)));
        assert!(
            pkg.files.iter().all(|f| !f.path.to_ascii_lowercase().contains("/auth/")),
            "auth must never be in backup"
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("secret"));
    }

    #[test]
    fn missing_or_mismatched_native_index_fails_loudly() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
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
                agent_id: agent.id.clone(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        crate::domain::sessions::set_native_ref(&conn, &sid, Some("missing.jsonl")).unwrap();
        let dest = tmp.path().join("missing-native.json");
        let err = create_backup(&path, &dest, "full", "test", Duration::from_secs(5), None)
            .unwrap_err();
        assert!(err.to_string().contains("原生会话"));
        assert!(!dest.exists());
        // 原生文件存在但 header id 与索引/会话不一致，也必须失败。
        let ap = paths::agent_paths(&agent.id).unwrap();
        ap.ensure_dirs().unwrap();
        fs::write(
            ap.session_dir.join("bad.jsonl"),
            b"{\"type\":\"session\",\"version\":3,\"id\":\"other-session\"}\n",
        )
        .unwrap();
        crate::domain::sessions::set_native_ref(&conn, &sid, Some("bad.jsonl")).unwrap();
        let err = create_backup(&path, &dest, "full", "test", Duration::from_secs(5), None)
            .unwrap_err();
        assert!(err.to_string().contains("会话") || err.to_string().contains("id"));
        assert!(!dest.exists());
    }

    #[test]
    fn restore_failure_after_file_switch_rolls_back() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let skills = tmp.path().join("file-rb-skills");
        let plugins = tmp.path().join("file-rb-plugins");
        let exports = tmp.path().join("file-rb-exports");
        for d in [&skills, &plugins, &exports] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(skills.join("a.md"), b"old").unwrap();
        for (k, v) in [
            ("skills.dir", skills.display().to_string()),
            ("plugins.dir", plugins.display().to_string()),
            ("export_dir", exports.display().to_string()),
        ] {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
        let pkg = tmp.path().join("file-rb.json");
        let created = create_backup(&path, &pkg, "full", "test", Duration::from_secs(10), None).unwrap();
        fs::write(skills.join("a.md"), b"new").unwrap();
        drop(conn);
        FAIL_AFTER_FILES.store(true, Ordering::SeqCst);
        assert!(restore_backup(&path, &pkg, &created.package_sha256, "test", Duration::from_secs(20), None).is_err());
        assert_eq!(fs::read(skills.join("a.md")).unwrap(), b"new");
        assert!(!journal_path(&path).exists());
    }

    #[test]
    fn package_limit_and_readback_fail_closed_without_clobbering_destination() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        drop(conn);
        let file = pre_upgrade_backup(&path).unwrap();
        let bytes = read_bounded(&file, MAX_PACKAGE_BYTES).unwrap();
        let mut pkg: BackupPackage = serde_json::from_slice(&bytes).unwrap();
        let output = tmp.path().join("checked.json");
        fs::write(&output, b"previous").unwrap();
        let len = bytes.len() as u64;
        assert!(write_package(&output, &pkg, len - 1).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"previous");
        let sha = write_package(&output, &pkg, len).unwrap();
        assert_eq!(sha, sha256_hex(&bytes));
        let mut altered = bytes.clone();
        altered[0] ^= 1;
        fs::write(&output, &altered).unwrap();
        assert!(verify_written(&output, len, &sha).is_err());
        fs::write(&output, &bytes[1..]).unwrap();
        assert!(verify_written(&output, len, &sha).is_err());
        pkg.manifest.database_sha256.clear();
        assert!(write_package(&output, &pkg, MAX_PACKAGE_BYTES).is_err());
        assert_eq!(fs::read(&output).unwrap(), &bytes[1..]);
        assert!(!fs::read_dir(tmp.path()).unwrap().flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".backup-")));
    }

    #[test]
    fn pre_upgrade_backup_uses_legacy_snapshot_and_writes_package() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_tmp, path, conn) = temp_db();
        boards::create(&crate::db::context(&conn), "升级前", "#123456").unwrap();
        drop(conn);
        let p = pre_upgrade_backup(&path).unwrap();
        assert!(p.is_file());
        let preview = preview_backup(&path, &p).unwrap();
        assert!(preview.can_restore);
        assert!(preview.table_counts.contains_key("boards"));
    }

    #[test]
    fn waiting_for_active_turn_does_not_cancel_or_mark_it() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        let agent = crate::domain::agents::create(
            &conn,
            &crate::domain::agents::NewAgent { name: "Pi".into(), kind: "pi".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;
        let turn = crate::pi::turns::enqueue(&conn, &sid, "active", "chat", None).unwrap();
        crate::pi::turns::claim(&conn, &turn.id).unwrap();
        drop(conn);
        let cancel = AtomicBool::new(true);
        let dest = tmp.path().join("must-not-exist.json");
        let err = create_backup(&path, &dest, "full", "test", Duration::from_millis(300), Some(&cancel))
            .unwrap_err();
        assert!(err.to_string().contains("取消") || err.to_string().contains("空闲"));
        assert!(!dest.exists());
        let c = db::raw_connect(&path).unwrap();
        let status: String = c
            .query_row("SELECT status FROM pi_turns WHERE id=?1", [&turn.id], |r| r.get(0))
            .unwrap();
        assert_eq!(status, crate::pi::turns::RUNNING);
        drop(c);
    }

    #[test]
    fn cancelled_wait_does_not_write_package() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        drop(conn);
        let dest = tmp.path().join("cancelled.json");
        let cancel = AtomicBool::new(true);
        assert!(create_backup(&path, &dest, "full", "test", Duration::from_secs(2), Some(&cancel)).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn long_path_create_preview_restore_uses_atomic_replace() {
        let _serial = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let mut dir = tmp.path().to_path_buf();
        for _ in 0..8 {
            dir.push("long-segment-0123456789-abcdef");
        }
        fs::create_dir_all(&dir).unwrap();
        assert!(dir.to_string_lossy().len() > 260, "test root must exceed MAX_PATH");
        let path = tmp.path().join("workbench.db");
        let _ = db::open_initialized(&path).unwrap();
        let c = db::raw_connect(&path).unwrap();
        c.execute(
            "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
             VALUES ('long-board','长路径板块','#123456',0,'2026-10-21 10:00:00','2026-10-21 10:00:00')",
            [],
        )
        .unwrap();
        for (k, v) in [
            ("skills.dir", dir.join("skills").display().to_string()),
            ("plugins.dir", dir.join("plugins").display().to_string()),
            ("export_dir", dir.join("exports").display().to_string()),
        ] {
            c.execute(
                "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
        for d in ["skills", "plugins", "exports"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        drop(c);
        let pkg = dir.join("long-backup.json");
        let created = create_backup(&path, &pkg, "full", "long", Duration::from_secs(15), None)
            .unwrap_or_else(|e| panic!("long-path create failed: {e:?}"));
        assert!(preview_backup(&path, &pkg).unwrap().can_restore);
        let c = db::raw_connect(&path).unwrap();
        c.execute(
            "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
             VALUES ('after-long','恢复前新增','#222222',0,'2026-10-21 10:00:01','2026-10-21 10:00:01')",
            [],
        )
        .unwrap();
        drop(c);
        restore_backup(&path, &pkg, &created.package_sha256, "long", Duration::from_secs(20), None)
            .unwrap_or_else(|e| panic!("long-path restore failed: {e:?}"));
        let c = db::raw_connect(&path).unwrap();
        let after: i64 = c
            .query_row("SELECT COUNT(*) FROM boards WHERE id='after-long'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, 0, "长路径整包恢复必须完成");
    }

    #[test]
    fn legacy_json_preview_rejects_bad_shape_before_restore() {
        let _serial = crate::pi::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (_tmp, path, conn) = temp_db();
        drop(conn);
        for bad in [
            serde_json::json!({"schema_version":1,"tables":{"settings":{}}}),
            serde_json::json!({"schema_version":1,"tables":{"settings":[{}]}}),
            serde_json::json!({"schema_version":1,"tables":{"settings":[{"unknown":1}]}}),
            serde_json::json!({"schema_version":1,"tables":{"unknown_table":[]}}),
        ] {
            let p = path.with_file_name(format!("bad-{}.json", db::new_id()));
            fs::write(&p, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(preview_backup(&path, &p).is_err(), "损坏旧包必须在确认前拒绝");
        }
        let good = serde_json::json!({
            "schema_version": 1,
            "tables": {"settings": [{"key":"theme","value":"dark"}]}
        });
        let p = path.with_file_name("good-legacy.json");
        fs::write(&p, serde_json::to_vec(&good).unwrap()).unwrap();
        let preview = preview_backup(&path, &p).unwrap();
        assert!(preview.legacy);
        assert!(preview.can_restore);
        assert!(preview.table_counts.contains_key("settings"));
        assert!(preview.missing_components.iter().any(|m| m.starts_with("table:")));
    }

    #[test]
    fn legacy_json_preview_lists_missing_components() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        drop(conn);
        let v = json!({"schema_version": 1, "tables": {"todos": []}});
        let p = tmp.path().join("old.json");
        fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        let preview = preview_backup(&path, &p).unwrap();
        assert!(preview.legacy);
        assert!(preview.missing_components.contains(&"pi_native".into()));
        assert!(preview.missing_components.contains(&"database".into()));
    }

    #[test]
    fn unsafe_paths_and_corrupt_manifest_rejected() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, _) = temp_db();
        let mut v = json!({
            "manifest": {
                "format": FORMAT, "format_version": 1, "kind": "full", "app": "x",
                "created_at": "", "schema_version": 1, "change_revision": 1,
                "table_counts": {}, "files": [], "roots": [],
                "database_sha256": "", "database_length": 0, "total_file_bytes": 0,
                "warnings": []
            },
            "tables": {}, "database_base64": "", "files": []
        });
        let p = tmp.path().join("bad.json");
        fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(preview_backup(&path, &p).is_err());
        v["manifest"]["files"] = json!([{"category":"skills","path":"../x","length":0,"sha256":"x"}]);
        fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(preview_backup(&path, &p).is_err());
    }

    #[test]
    fn auto_backup_and_restore_journal_recovery_smoke() {
        let _serial = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, path, conn) = temp_db();
        drop(conn);
        let auto = tmp.path().join("backups").join("pre.json");
        let created = create_backup(&path, &auto, "full", "test", Duration::from_secs(5), None).unwrap();
        assert!(created.path.ends_with("pre.json"));
        assert!(!journal_path(&path).exists());
        recover_pending_restore(&path).unwrap();
    }
}
