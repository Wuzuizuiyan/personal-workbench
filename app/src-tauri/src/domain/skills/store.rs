//! Skill 修订落盘事务：OS 文件锁 + 不可覆盖历史 + journal 恢复 + 幂等完成待办。
//!
//! 文件更新顺序：
//! 1. 预览指纹校验（只认 todo_id + 库内 note；前端内容/路径不参与）；
//! 2. 跨进程 OS 文件锁（`skills/.skill-review.lock`，`File::try_lock`，进程退出由内核释放；
//!    **不删除锁路径**，不靠 mtime 猜活进程）；
//! 3. 锁内恢复未完成 journal；恢复存在任何冲突/损坏 → 拒绝本次 apply（不越过未确认事务）；
//! 4. `BEGIN IMMEDIATE` 事务内重读 todo/提案、预览、base/版本审核并落盘，防止 MCP
//!    在「读提案 → 收口」之间改 note 而误勾新提案；
//! 5. 旧版全文写入 `.history` 下唯一新文件（create_new，绝不覆盖；文件名标**旧版 version**）；
//! 6. 同目录临时文件 + rename 原子替换目标；
//! 7. 文件事务完成后才 `complete_todo`（`todos::set_done` 自身不嵌套事务）；
//! 8. 提交成功后才清理 journal；失败/崩溃保留 journal 供恢复。
//!
//! journal 只恢复「合法且已获批准」的完整事务：校验 schema/阶段/目标/hash/旧新版本/
//! 历史路径/历史内容，以及 journal 记录的**批准指纹**仍等于当前 todo.note 的指纹。
//! 任一项不满足即报告 GUI 可见的 conflict，并保留原文件与 journal，绝不凭任意内容前滚。

use super::proposal;
use super::sha256::sha256_hex;
use super::target::{self, ABSENT_SHA};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const JOURNAL_SCHEMA: u32 = 1;
const LOCK_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize)]
pub struct SkillApplyOutcome {
    pub todo_id: String,
    pub target: String,
    pub version: String,
    pub applied: bool,
    pub already_applied: bool,
    pub history_path: Option<String>,
    pub fingerprint: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillRecoveryReport {
    pub todo_id: String,
    pub target: String,
    /// completed | rolled_forward | conflict
    pub action: String,
    pub detail: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[allow(dead_code)] // created_at 等审计载荷随 journal 保留
struct Journal {
    schema: u32,
    todo_id: String,
    target: String,
    /// 新版（目标 content 头部的 version）
    version: String,
    /// 旧版（历史文件名使用；新建文件为 None）
    old_version: Option<String>,
    /// apply 预览时用户批准并提交的 fingerprint
    fingerprint: String,
    base_sha256: String,
    old_sha256: String,
    new_sha256: String,
    content: String,
    history: Option<String>,
    /// prepared | history | replaced
    stage: String,
    created_at: String,
}

/// 测试注入的故障点（生产调用恒 None）；用于验证「替换前/后故障恢复」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum FailPoint {
    AfterHistory,
    AfterReplace,
}

/// 跨进程 OS 文件锁：`File::try_lock` 的锁随句柄/进程释放，**不删除锁文件**。
/// 这样暂停/慢 IO 的活进程不会被 mtime 误判，异常退出由内核自动释放。
struct SkillLock {
    file: File,
}

impl SkillLock {
    fn acquire(root: &Path) -> anyhow::Result<Self> {
        Self::acquire_with_timeout(root, LOCK_WAIT)
    }

    fn acquire_with_timeout(root: &Path, wait: Duration) -> anyhow::Result<Self> {
        if !root.exists() {
            std::fs::create_dir_all(root)?;
        }
        target::check_root(root)?;
        let path = root.join(".skill-review.lock");
        if target::is_link(&path) {
            return Err(super::super::validation(format!(
                "skill 锁路径是符号链接/junction，拒绝使用：{}",
                path.display()
            )));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&path)?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::WouldBlock) => {
                    if started.elapsed() >= wait {
                        return Err(super::super::validation(format!(
                            "skill 修订被另一进程占用（锁 {}）；请稍后重试",
                            path.display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }
}

impl Drop for SkillLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
        // 不删除锁路径：别的进程可能正打开同一文件等待/持有锁
    }
}

fn ensure_secure_dir(root: &Path, dir: &Path) -> anyhow::Result<()> {
    target::check_root(root)?;
    let rel = dir
        .strip_prefix(root)
        .map_err(|_| super::super::validation(format!("目录越出 skills 根：{}", dir.display())))?;
    let mut cur = root.to_path_buf();
    for part in rel.components() {
        let std::path::Component::Normal(part) = part else {
            return Err(super::super::validation(format!(
                "事务目录含非法路径段：{}",
                dir.display()
            )));
        };
        cur.push(part);
        if target::is_link(&cur) {
            return Err(super::super::validation(format!(
                "事务目录含符号链接/junction，拒绝跟随：{}",
                cur.display()
            )));
        }
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if !md.is_dir() {
                    return Err(super::super::validation(format!(
                        "事务目录路径段不是目录：{}",
                        cur.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::create_dir(&cur) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            },
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn history_dir(root: &Path) -> PathBuf {
    root.join(".history")
}

fn journal_dir(root: &Path) -> PathBuf {
    history_dir(root).join(".journal")
}

fn safe_file_token(todo_id: &str) -> String {
    let ok = !todo_id.is_empty()
        && todo_id.len() <= 80
        && todo_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        todo_id.to_string()
    } else {
        sha256_hex(todo_id.as_bytes())[..16].to_string()
    }
}

fn journal_path(root: &Path, todo_id: &str) -> PathBuf {
    journal_dir(root).join(format!("{}.json", safe_file_token(todo_id)))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn write_journal(root: &Path, j: &Journal) -> anyhow::Result<()> {
    let dir = journal_dir(root);
    ensure_secure_dir(root, &dir)?;
    let path = journal_path(root, &j.todo_id);
    let tmp = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let bytes = serde_json::to_vec_pretty(j)?;
    {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

fn remove_journal(root: &Path, todo_id: &str) {
    let path = journal_path(root, todo_id);
    if target::is_link(&history_dir(root)) || target::is_link(&journal_dir(root)) {
        eprintln!("[skills] journal 目录是链接，拒绝清理：{}", path.display());
        return;
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("[skills] journal 清理失败 {}: {e}", path.display()),
    }
}

enum JournalLoad {
    Valid(PathBuf, Journal),
    Invalid { path: PathBuf, detail: String },
    Blocked { detail: String },
}

/// 读取 journal 目录：**不静默忽略**任何损坏/未知文件。
/// 同时检查 `.history` 与 `.history/.journal` 两级是否链接（只查最末 dir 会漏 .history junction）。
fn load_journals(root: &Path) -> Vec<JournalLoad> {
    let history = history_dir(root);
    let dir = journal_dir(root);
    if target::is_link(&history) {
        return vec![JournalLoad::Blocked {
            detail: format!(
                ".history 是符号链接/junction，拒绝读取/恢复：{}",
                history.display()
            ),
        }];
    }
    match std::fs::symlink_metadata(&history) {
        Ok(md) if !md.is_dir() => {
            return vec![JournalLoad::Blocked {
                detail: format!(".history 不是目录：{}", history.display()),
            }]
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            return vec![JournalLoad::Blocked {
                detail: format!("无法读取 .history：{e}"),
            }]
        }
    }
    if target::is_link(&dir) {
        return vec![JournalLoad::Blocked {
            detail: format!(".history/.journal 是链接，拒绝读取/恢复：{}", dir.display()),
        }];
    }
    match std::fs::symlink_metadata(&dir) {
        Ok(md) if !md.is_dir() => {
            return vec![JournalLoad::Blocked {
                detail: format!(".history/.journal 不是目录：{}", dir.display()),
            }]
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            return vec![JournalLoad::Blocked {
                detail: format!("无法读取 .history/.journal：{e}"),
            }]
        }
    }

    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) => {
            return vec![JournalLoad::Blocked {
                detail: format!("无法列 journal 目录：{e}"),
            }]
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                out.push(JournalLoad::Invalid {
                    path: dir.clone(),
                    detail: format!("读取 journal 目录项失败：{e}"),
                });
                continue;
            }
        };
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("?")
            .to_string();
        if name.starts_with('.') && name.ends_with(".tmp") {
            continue; // 本模块的临时文件；不是 journal
        }
        if target::is_link(&path) {
            out.push(JournalLoad::Invalid {
                path,
                detail: "journal 是符号链接/junction，拒绝读取".into(),
            });
            continue;
        }
        if path.is_dir() || path.extension().and_then(|e| e.to_str()) != Some("json") {
            out.push(JournalLoad::Invalid {
                path,
                detail: "journal 目录含未知非 .json 条目，拒绝忽略".into(),
            });
            continue;
        }
        let parsed: anyhow::Result<Journal> = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|s| serde_json::from_str::<Journal>(&s).map_err(anyhow::Error::from));
        match parsed {
            Ok(j) if j.schema == JOURNAL_SCHEMA => out.push(JournalLoad::Valid(path, j)),
            Ok(j) => out.push(JournalLoad::Invalid {
                path,
                detail: format!("未知 journal schema：{}", j.schema),
            }),
            Err(e) => out.push(JournalLoad::Invalid {
                path,
                detail: format!("journal 不可解析：{e}"),
            }),
        }
    }
    out
}

fn plan_history_path(t: &target::SkillTarget, old_version: &str) -> String {
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let rand = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let file = format!("{old_version}-{ts}-{rand}.md");
    match t.project_name.as_deref() {
        Some(project) => format!(".history/projects/{project}/{}/{file}", t.stem),
        None => format!(".history/{}/{file}", t.stem),
    }
}

fn validate_history_rel(rel: &str) -> anyhow::Result<()> {
    if !rel.starts_with(".history/") {
        return Err(super::super::validation(format!(
            "journal 历史路径非法：{rel}"
        )));
    }
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
            return Err(super::super::validation(format!(
                "journal 历史路径含非法段：{rel}"
            )));
        }
    }
    Ok(())
}

/// 只读检查历史相对路径的完整祖先链（含 `.history/projects/{项目}`），不创建目录。
fn secure_history_path(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    validate_history_rel(rel)?;
    let parts: Vec<&str> = rel.split('/').collect();
    let mut cur = root.to_path_buf();
    for (i, &part) in parts.iter().enumerate() {
        cur.push(part);
        if target::is_link(&cur) {
            return Err(super::super::validation(format!(
                "历史路径含符号链接/junction，拒绝读写：{rel}"
            )));
        }
        match std::fs::symlink_metadata(&cur) {
            Ok(md) => {
                if i + 1 < parts.len() && !md.is_dir() {
                    return Err(super::super::validation(format!(
                        "历史路径祖先不是目录，拒绝读写：{rel}"
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(cur)
}

/// 旧版全文写入 `.history` 唯一新文件（create_new）；返回相对路径。绝不覆盖已有历史。
/// `old_version` 是**旧版**版本号（不是本次新内容版本）。
fn create_history(
    root: &Path,
    t: &target::SkillTarget,
    old_version: &str,
    old_text: &str,
    planned: Option<&str>,
) -> anyhow::Result<String> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(p) = planned {
        candidates.push(p.to_string());
    }
    candidates.extend((0..31).map(|_| plan_history_path(t, old_version)));
    for rel in candidates {
        let path = root.join(&rel);
        ensure_secure_dir(root, path.parent().unwrap())?;
        if target::is_link(&path) {
            return Err(super::super::validation(format!(
                "历史路径是符号链接/junction，拒绝写入：{rel}"
            )));
        }
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(old_text.as_bytes())?;
                f.sync_all()?;
                return Ok(rel);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(super::super::validation(
        "无法创建唯一历史文件（32 次命名冲突），已中止且未动原文件",
    ))
}

fn write_history_exact(root: &Path, rel: &str, old_text: &str) -> anyhow::Result<()> {
    let path = secure_history_path(root, rel)?;
    ensure_secure_dir(root, path.parent().unwrap())?;
    if target::is_link(&path) {
        return Err(super::super::validation(format!(
            "历史路径是符号链接/junction，拒绝读写：{rel}"
        )));
    }
    if path.exists() {
        let existing = std::fs::read_to_string(&path)?;
        if existing != old_text {
            return Err(super::super::validation(format!(
                "历史文件与旧版内容不一致，拒绝覆盖：{rel}"
            )));
        }
        return Ok(());
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    f.write_all(old_text.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

fn atomic_replace(root: &Path, t: &target::SkillTarget, content: &str) -> anyhow::Result<()> {
    let parent = t.absolute.parent().ok_or_else(|| {
        super::super::validation(format!("目标没有父目录：{}", t.absolute.display()))
    })?;
    ensure_secure_dir(root, parent)?;
    let tmp = parent.join(format!(
        ".{}.wb-tmp-{}",
        t.stem.chars().take(40).collect::<String>(),
        uuid::Uuid::new_v4().simple()
    ));
    {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, &t.absolute) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// 在已有（或新开）写事务内核对 note 指纹后完成待办；不启动嵌套事务。
fn complete_if_matching(
    conn: &Connection,
    todo_id: &str,
    expected_fingerprint: &str,
) -> anyhow::Result<bool> {
    let todo = super::super::todos::get(conn, todo_id)?;
    let p = proposal::parse_note(&todo.note)?;
    if proposal::fingerprint(&todo.id, &p) != expected_fingerprint {
        return Err(super::super::validation(
            "待办 note 在批准后已被修改，拒绝完成该提案",
        ));
    }
    if todo.done {
        return Ok(false);
    }
    super::super::todos::set_done(&crate::db::context(conn), todo_id, true, None)?;
    Ok(true)
}

/// BEGIN IMMEDIATE + 闭包 + COMMIT/ROLLBACK。闭包内不得再 BEGIN。
fn with_immediate_tx<T>(
    conn: &Connection,
    f: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f() {
        Ok(v) => match conn.execute_batch("COMMIT") {
            Ok(()) => Ok(v),
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e.into())
            }
        },
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn applied_outcome(
    todo_id: &str,
    target: &str,
    version: &str,
    fingerprint: &str,
    applied: bool,
    already: bool,
    history_path: Option<String>,
    message: String,
) -> SkillApplyOutcome {
    SkillApplyOutcome {
        todo_id: todo_id.to_string(),
        target: target.to_string(),
        version: version.to_string(),
        applied,
        already_applied: already,
        history_path,
        fingerprint: fingerprint.to_string(),
        message,
    }
}

/// GUI 审批唯一落盘入口：只收 `todo_id + 预览 fingerprint`。
pub fn apply(
    conn: &Connection,
    todo_id: &str,
    fingerprint: &str,
) -> anyhow::Result<SkillApplyOutcome> {
    crate::db::maintenance::ensure_writable_conn(conn)?;
    apply_inner(conn, todo_id, fingerprint, None)
}

fn apply_inner(
    conn: &Connection,
    todo_id: &str,
    fingerprint: &str,
    fail: Option<FailPoint>,
) -> anyhow::Result<SkillApplyOutcome> {
    // 1. 先按库内 note 校验指纹——指纹不符不得产生任何副作用（包括恢复他人 journal）
    let todo = super::super::todos::get(conn, todo_id)?;
    let p = proposal::parse_note(&todo.note)?;
    if proposal::fingerprint(&todo.id, &p) != fingerprint {
        return Err(super::super::validation(
            "预览指纹不匹配（提案可能已被修改）；请重新预览后再批准",
        ));
    }

    let root = super::skills_root(conn);
    let _lock = SkillLock::acquire(&root)?;

    // 2. 恢复未完成事务；任何冲突/损坏都要中止，不能 eprintln 后继续写
    let reports = recover_locked(conn, &root)?;
    if let Some(conflict) = reports.iter().find(|r| r.action == "conflict") {
        return Err(super::super::validation(format!(
            "存在未确认的 skill 事务，拒绝本次应用（请先在 GUI 查看恢复冲突）：{}",
            conflict.detail
        )));
    }

    // 3. 写事务内重读 todo/预览/落盘/完成；MCP 无法在批准与收口之间改 note
    let outcome = with_immediate_tx(conn, || {
        apply_locked(conn, &root, todo_id, fingerprint, fail)
    })?;
    // 4. 只有 DB 提交成功后才清理 journal
    remove_journal(&root, todo_id);
    Ok(outcome)
}

/// 必须在 `BEGIN IMMEDIATE` 内调用。
fn apply_locked(
    conn: &Connection,
    root: &Path,
    todo_id: &str,
    fingerprint: &str,
    fail: Option<FailPoint>,
) -> anyhow::Result<SkillApplyOutcome> {
    let todo = super::super::todos::get(conn, todo_id)?;
    let p = proposal::parse_note(&todo.note)?;
    if proposal::fingerprint(&todo.id, &p) != fingerprint {
        return Err(super::super::validation(
            "预览指纹已失效（提案在预览后被修改）；请重新预览",
        ));
    }
    let pv = proposal::preview(conn, todo_id)?;
    if pv.fingerprint != fingerprint {
        return Err(super::super::validation("预览指纹校验失败；请重新预览"));
    }
    let t = target::validate_target(conn, &pv.target)?;
    let snap = target::snapshot(&t)?;
    let new_sha = sha256_hex(pv.new_text.as_bytes());

    if todo.done {
        if snap.text.as_deref() == Some(pv.new_text.as_str()) {
            return Ok(applied_outcome(
                &todo.id,
                &t.relative,
                &pv.version,
                fingerprint,
                false,
                true,
                None,
                "待办已完成且目标已是提案内容；幂等返回，未写新历史".into(),
            ));
        }
        return Err(super::super::validation(
            "待办已完成，但目标内容与提案不一致；拒绝再次应用",
        ));
    }

    // 目标已是新内容 = 上次替换后未收口（或并发批准）：只补完成，不重复历史
    if snap.text.as_deref() == Some(pv.new_text.as_str()) {
        match complete_if_matching(conn, &todo.id, fingerprint) {
            Ok(_) => {
                return Ok(applied_outcome(
                    &todo.id,
                    &t.relative,
                    &pv.version,
                    fingerprint,
                    false,
                    true,
                    None,
                    "目标已是提案内容；仅补完成待办，未重复写入历史".into(),
                ));
            }
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "目标已是提案内容，但待办完成失败（journal 保留，可重试）：{e:#}"
                ));
            }
        }
    }

    if !pv.can_apply {
        return Err(super::super::validation(format!(
            "提案不可应用：{}",
            pv.conflicts.join("；")
        )));
    }
    if snap.sha256 != pv.base_sha256 {
        return Err(super::super::validation(format!(
            "base 冲突：目标内容在预览后发生变化（base {}，当前 {}）；请重新预览",
            pv.base_sha256, snap.sha256
        )));
    }
    let content_meta = target::validate_content(&t, &pv.new_text)?;
    if pv.version != content_meta.version {
        return Err(super::super::validation(format!(
            "提案 version「{}」与内容头部 version「{}」不一致",
            pv.version, content_meta.version
        )));
    }
    let old_version = snap.meta.as_ref().map(|m| m.version.clone());
    if snap.text.is_some()
        && old_version
            .as_deref()
            .map(|v| !target::is_valid_version(v))
            .unwrap_or(true)
    {
        return Err(super::super::validation(
            "目标旧版缺少有效 version，拒绝修订（请先人工修复旧文件头部）",
        ));
    }
    if let Some(old) = old_version.as_deref() {
        if !target::version_is_newer(&content_meta.version, old) {
            return Err(super::super::validation(format!(
                "版本未递增：当前 {old} → 提案 {}",
                content_meta.version
            )));
        }
    }

    let old_text = snap.text.clone();
    let planned_history = match (old_text.as_ref(), old_version.as_deref()) {
        (Some(_), Some(old)) => Some(plan_history_path(&t, old)),
        _ => None,
    };
    let mut j = Journal {
        schema: JOURNAL_SCHEMA,
        todo_id: todo.id.clone(),
        target: t.relative.clone(),
        version: content_meta.version.clone(),
        old_version,
        fingerprint: fingerprint.to_string(),
        base_sha256: pv.base_sha256.clone(),
        old_sha256: snap.sha256.clone(),
        new_sha256: new_sha.clone(),
        content: pv.new_text.clone(),
        history: planned_history.clone(),
        stage: "prepared".into(),
        created_at: crate::db::now_ts(),
    };
    write_journal(root, &j)?;

    let mut history_rel = None;
    if let Some(old) = old_text.as_deref() {
        let old_ver = j.old_version.clone().unwrap_or_else(|| "v0".into());
        let rel = create_history(root, &t, &old_ver, old, planned_history.as_deref())?;
        history_rel = Some(rel.clone());
        j.history = Some(rel);
        j.stage = "history".into();
        write_journal(root, &j)?;
    }

    if fail == Some(FailPoint::AfterHistory) {
        return Err(anyhow::anyhow!(
            "测试故障注入：历史已写、目标未替换（journal 保留）"
        ));
    }

    atomic_replace(root, &t, &pv.new_text)?;
    j.stage = "replaced".into();
    write_journal(root, &j)?;

    if fail == Some(FailPoint::AfterReplace) {
        return Err(anyhow::anyhow!(
            "测试故障注入：目标已替换、待办未完成（journal 保留）"
        ));
    }

    // 同一 BEGIN IMMEDIATE 事务内再核对 note 指纹后完成；todos::set_done 不嵌套事务
    complete_if_matching(conn, &todo.id, fingerprint)?;
    Ok(applied_outcome(
        &todo.id,
        &t.relative,
        &content_meta.version,
        fingerprint,
        true,
        false,
        history_rel,
        "已应用修订：旧版入 .history，目标原子替换，待办已完成".into(),
    ))
}

/// 恢复所有未完成 journal；返回逐条报告（含冲突）。可安全重复调用。
pub fn recover(conn: &Connection) -> anyhow::Result<Vec<SkillRecoveryReport>> {
    crate::db::maintenance::ensure_writable_conn(conn)?;
    let root = super::skills_root(conn);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let _lock = SkillLock::acquire(&root)?;
    recover_locked(conn, &root)
}

fn conflict_report(todo_id: &str, target: &str, detail: impl Into<String>) -> SkillRecoveryReport {
    SkillRecoveryReport {
        todo_id: todo_id.to_string(),
        target: target.to_string(),
        action: "conflict".into(),
        detail: detail.into(),
    }
}

fn recover_locked(conn: &Connection, root: &Path) -> anyhow::Result<Vec<SkillRecoveryReport>> {
    let loaded = load_journals(root);
    let mut reports = Vec::new();
    // 先拒绝一切未知/损坏 journal：存在未确认事务时不得先恢复其它 journal
    let mut blocked = false;
    for item in &loaded {
        match item {
            JournalLoad::Blocked { detail } => {
                blocked = true;
                reports.push(conflict_report("-", "-", detail.clone()));
            }
            JournalLoad::Invalid { path, detail } => {
                blocked = true;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("?")
                    .to_string();
                reports.push(conflict_report(&name, "-", detail.clone()));
            }
            JournalLoad::Valid(_, _) => {}
        }
    }
    if blocked {
        return Ok(reports);
    }
    for item in loaded {
        let JournalLoad::Valid(path, j) = item else {
            continue;
        };
        let todo_id = j.todo_id.clone();
        let target = j.target.clone();
        match recover_one(conn, root, &j) {
            Ok((action, detail)) => {
                let _ = std::fs::remove_file(&path);
                reports.push(SkillRecoveryReport {
                    todo_id,
                    target,
                    action,
                    detail,
                });
            }
            Err(e) => reports.push(conflict_report(&todo_id, &target, format!("{e:#}"))),
        }
    }
    Ok(reports)
}

/// 已替换状态收口前再核对历史文件，防止校验后被外部篡改/删除。
fn verify_history_file(root: &Path, j: &Journal) -> anyhow::Result<()> {
    if j.old_sha256 == ABSENT_SHA {
        if j.history.is_some() {
            return Err(super::super::validation(
                "新建文件的 journal 不应有历史路径",
            ));
        }
        return Ok(());
    }
    let rel = j
        .history
        .as_deref()
        .ok_or_else(|| super::super::validation("journal 缺少历史路径"))?;
    let path = secure_history_path(root, rel)?;
    if target::is_link(&path) {
        return Err(super::super::validation(format!(
            "历史文件是链接，拒绝收口：{rel}"
        )));
    }
    if !path.exists() {
        return Err(super::super::validation(format!(
            "目标已替换但历史文件缺失，拒绝收口：{rel}"
        )));
    }
    let text = std::fs::read_to_string(&path)?;
    if sha256_hex(text.as_bytes()) != j.old_sha256 {
        return Err(super::super::validation(format!(
            "历史文件 hash 与 old_sha256 不一致，拒绝收口：{rel}"
        )));
    }
    Ok(())
}

/// 恢复单条合法 journal；任何校验失败/写入失败 → Err（保留 journal 与原文件）。
fn recover_one(conn: &Connection, root: &Path, j: &Journal) -> anyhow::Result<(String, String)> {
    let valid = validate_journal(conn, root, j)?;
    if valid.new_state {
        with_immediate_tx(conn, || {
            let todo = super::super::todos::get(conn, &j.todo_id)?;
            let p = proposal::parse_note(&todo.note)?;
            if proposal::fingerprint(&todo.id, &p) != j.fingerprint {
                return Err(super::super::validation(
                    "journal 批准指纹与当前 note 不一致，拒绝收口",
                ));
            }
            let snap = target::snapshot(&valid.target)?;
            if snap.sha256 != j.new_sha256 {
                return Err(super::super::validation(
                    "目标在恢复期间变化，拒绝凭 journal 收口",
                ));
            }
            target::validate_content(&valid.target, &j.content)?;
            if sha256_hex(j.content.as_bytes()) != j.new_sha256 {
                return Err(super::super::validation(
                    "journal 内容 hash 不匹配，拒绝收口",
                ));
            }
            verify_history_file(root, j)?;
            if !todo.done {
                super::super::todos::set_done(&crate::db::context(conn), &j.todo_id, true, None)?;
            }
            Ok(())
        })?;
        return Ok((
            "completed".into(),
            "目标已是新内容；已补完成待办，未重复历史".into(),
        ));
    }

    if valid.todo_done {
        return Err(super::super::validation(
            "待办已完成但目标尚未替换；拒绝前滚已批准事务",
        ));
    }

    with_immediate_tx(conn, || {
        let todo = super::super::todos::get(conn, &j.todo_id)?;
        let p = proposal::parse_note(&todo.note)?;
        if proposal::fingerprint(&todo.id, &p) != j.fingerprint {
            return Err(super::super::validation(
                "journal 批准指纹与当前 note 不一致，拒绝前滚",
            ));
        }
        if todo.done {
            return Err(super::super::validation("待办已完成，拒绝前滚"));
        }
        let snap = target::snapshot(&valid.target)?;
        if snap.sha256 != j.old_sha256 {
            return Err(super::super::validation(
                "目标在恢复期间变化，拒绝凭 journal 前滚",
            ));
        }
        if j.old_sha256 != ABSENT_SHA {
            let old = snap
                .text
                .as_deref()
                .ok_or_else(|| super::super::validation("旧内容缺失，拒绝前滚"))?;
            let rel = j
                .history
                .as_deref()
                .ok_or_else(|| super::super::validation("journal 缺少历史路径，拒绝前滚"))?;
            write_history_exact(root, rel, old)?;
        }
        target::validate_content(&valid.target, &j.content)?;
        if sha256_hex(j.content.as_bytes()) != j.new_sha256 {
            return Err(super::super::validation(
                "journal 内容 hash 不匹配，拒绝前滚",
            ));
        }
        atomic_replace(root, &valid.target, &j.content)?;
        super::super::todos::set_done(&crate::db::context(conn), &j.todo_id, true, None)?;
        Ok(())
    })?;
    Ok((
        "rolled_forward".into(),
        "按已批准 journal 前滚到新内容并完成待办；历史未重复".into(),
    ))
}

struct ValidatedJournal {
    target: target::SkillTarget,
    new_state: bool,
    todo_done: bool,
}

fn validate_journal(
    conn: &Connection,
    root: &Path,
    j: &Journal,
) -> anyhow::Result<ValidatedJournal> {
    if j.schema != JOURNAL_SCHEMA {
        return Err(super::super::validation(format!(
            "未知 journal schema：{}",
            j.schema
        )));
    }
    if !matches!(j.stage.as_str(), "prepared" | "history" | "replaced") {
        return Err(super::super::validation(format!(
            "journal 阶段非法：{}",
            j.stage
        )));
    }
    if !is_sha256(&j.fingerprint) {
        return Err(super::super::validation("journal 缺少有效批准指纹"));
    }
    if !is_sha256(&j.new_sha256) {
        return Err(super::super::validation("journal new_sha256 非法"));
    }
    if j.old_sha256 != ABSENT_SHA && !is_sha256(&j.old_sha256) {
        return Err(super::super::validation("journal old_sha256 非法"));
    }
    if j.base_sha256 != ABSENT_SHA && !is_sha256(&j.base_sha256) {
        return Err(super::super::validation("journal base_sha256 非法"));
    }
    if j.base_sha256 != j.old_sha256 {
        return Err(super::super::validation(
            "journal base_sha256 与 old_sha256 不一致（批准基线被篡改）",
        ));
    }
    if j.todo_id.trim().is_empty() {
        return Err(super::super::validation("journal todo_id 为空"));
    }
    let todo = super::super::todos::get(conn, &j.todo_id)
        .map_err(|e| super::super::validation(format!("journal 关联待办不可用：{e}")))?;
    let p = proposal::parse_note(&todo.note)?;
    if proposal::fingerprint(&todo.id, &p) != j.fingerprint {
        return Err(super::super::validation(
            "journal 批准指纹与当前 todo.note 不一致（提案已被修改）",
        ));
    }
    let proposal_target = target::normalize_relative(&p.target)?;
    if proposal_target != j.target
        || p.version != j.version
        || p.content != j.content
        || p.base_sha256 != j.base_sha256
    {
        return Err(super::super::validation(
            "journal 与当前 todo.note 的批准内容/版本/目标不一致",
        ));
    }
    let t = target::validate_target(conn, &j.target)?;
    if t.relative != j.target {
        return Err(super::super::validation("journal 目标不是规范相对路径"));
    }
    let content_meta = target::validate_content(&t, &j.content)?;
    if content_meta.version != j.version {
        return Err(super::super::validation(format!(
            "journal version「{}」与内容头部「{}」不一致",
            j.version, content_meta.version
        )));
    }
    if sha256_hex(j.content.as_bytes()) != j.new_sha256 {
        return Err(super::super::validation("journal 内容与 new_sha256 不一致"));
    }
    let snap = target::snapshot(&t)?;
    let new_state = snap.sha256 == j.new_sha256;
    let old_state = snap.sha256 == j.old_sha256;
    if !new_state && !old_state {
        return Err(super::super::validation(format!(
            "目标内容与 journal 新旧版本都不匹配（当前 {}）",
            snap.sha256
        )));
    }

    if j.old_sha256 == ABSENT_SHA {
        if j.old_version.is_some() {
            return Err(super::super::validation(
                "journal old_sha256=absent 但记录了 old_version",
            ));
        }
        if j.history.is_some() {
            return Err(super::super::validation(
                "journal old_sha256=absent 但记录了历史路径",
            ));
        }
    } else {
        let Some(old_version) = j.old_version.as_deref() else {
            return Err(super::super::validation("journal 缺少旧版 version"));
        };
        if !target::is_valid_version(old_version) {
            return Err(super::super::validation(format!(
                "journal 旧版 version 非法：{old_version}"
            )));
        }
        let Some(rel) = j.history.as_deref() else {
            return Err(super::super::validation("journal 缺少历史路径"));
        };
        validate_history_rel(rel)?;
        if old_state {
            let old_meta = snap
                .meta
                .as_ref()
                .ok_or_else(|| super::super::validation("旧目标缺少元信息"))?;
            if old_meta.version != old_version {
                return Err(super::super::validation(format!(
                    "journal 旧版 version「{old_version}」与目标头部「{}」不一致",
                    old_meta.version
                )));
            }
            if !target::version_is_newer(&j.version, old_version) {
                return Err(super::super::validation(format!(
                    "journal 新版本未递增：{old_version} → {}",
                    j.version
                )));
            }
        }
        let hpath = secure_history_path(root, rel)?;
        if target::is_link(&hpath) {
            return Err(super::super::validation(format!(
                "journal 历史文件是链接，拒绝恢复：{rel}"
            )));
        }
        if hpath.exists() {
            let text = std::fs::read_to_string(&hpath)?;
            if sha256_hex(text.as_bytes()) != j.old_sha256 {
                return Err(super::super::validation(format!(
                    "journal 历史文件内容 hash 与 old_sha256 不一致：{rel}"
                )));
            }
        } else if new_state {
            return Err(super::super::validation(format!(
                "目标已替换但历史文件缺失，拒绝收口：{rel}"
            )));
        }
    }

    if new_state {
        let Some(meta) = snap.meta.as_ref() else {
            return Err(super::super::validation("目标缺失元信息"));
        };
        if meta.version != j.version {
            return Err(super::super::validation(format!(
                "目标头部 version「{}」与 journal「{}」不一致",
                meta.version, j.version
            )));
        }
    }
    if todo.done && old_state {
        return Err(super::super::validation(
            "待办已完成但目标仍是旧版；拒绝前滚",
        ));
    }

    Ok(ValidatedJournal {
        target: t,
        new_state,
        todo_done: todo.done,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::{Command, Stdio};
    use tempfile::TempDir;

    fn setup() -> (Connection, TempDir, PathBuf) {
        let conn = crate::db::test_conn();
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
            [root.display().to_string()],
        )
        .unwrap();
        (conn, tmp, root)
    }

    fn body(version: &str, tail: &str) -> String {
        format!(
            "# Skill：工作台速览\n\n> name: 工作台速览\n> class: 流程类\n> scope: global\n> version: {version}\n> status: active\n> updated: 2026-10-21\n> inject: always\n\n## 用途\n\n速览。\n\n## 边界\n\n{tail}\n"
        )
    }

    fn seed(root: &Path, text: &str) {
        fs::write(root.join("工作台速览.md"), text).unwrap();
    }

    fn history_count(root: &Path) -> usize {
        let mut n = 0;
        let dir = root.join(".history");
        if !dir.exists() {
            return 0;
        }
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    n += 1;
                }
            }
        }
        n
    }

    fn prepare(conn: &Connection, root: &Path, old: &str) -> (String, String) {
        seed(root, old);
        let todo = proposal::create(
            conn,
            "v0.2",
            "工作台速览.md",
            &body("v0.2", "新边界"),
            "补充边界",
        )
        .unwrap();
        let pv = proposal::preview(conn, &todo.id).unwrap();
        (todo.id, pv.fingerprint)
    }

    #[test]
    fn apply_writes_history_atomically_and_is_idempotent() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let out = apply(&conn, &id, &fp).unwrap();
        assert!(out.applied);
        assert!(!out.already_applied);
        assert_eq!(out.version, "v0.2");
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            body("v0.2", "新边界")
        );
        assert_eq!(history_count(&root), 1);
        let hp = out.history_path.as_deref().unwrap();
        assert!(hp.contains("v0.1-"), "历史文件名应标旧版：{hp}");
        assert!(!hp.contains("v0.2-"), "历史文件名不得标新版：{hp}");
        assert!(root.join(hp).exists());
        assert!(super::super::super::todos::get(&conn, &id).unwrap().done);
        assert!(!journal_path(&root, &id).exists());

        let again = apply(&conn, &id, &fp).unwrap();
        assert!(!again.applied);
        assert!(again.already_applied);
        assert_eq!(history_count(&root), 1);
        assert!(again.history_path.is_none());
    }

    #[test]
    fn wrong_fingerprint_has_no_side_effect() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, _fp) = prepare(&conn, &root, &old);
        assert!(apply(&conn, &id, "0".repeat(64).as_str()).is_err());
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 0);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
    }

    #[test]
    fn edited_proposal_note_invalidates_old_fingerprint() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let mut p =
            proposal::parse_note(&super::super::super::todos::get(&conn, &id).unwrap().note)
                .unwrap();
        p.content = body("v0.2", "预览后又被改");
        p.reason = "提案被改".into();
        super::super::super::todos::update(
            &crate::db::context(&conn),
            &id,
            &super::super::super::model::TodoPatch {
                note: Some(proposal::build_note(&p).unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let err = apply(&conn, &id, &fp).unwrap_err().to_string();
        assert!(err.contains("指纹"), "{err}");
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 0);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
    }

    #[test]
    fn malicious_note_target_cannot_escape_skills_root() {
        let (conn, tmp, root) = setup();
        let raw = serde_json::json!({
            "version": "v0.2",
            "target": "../escape.md",
            "base_sha256": ABSENT_SHA,
            "content": body("v0.2", "逃逸"),
            "reason": "恶意目标"
        })
        .to_string();
        let todo = super::super::super::todos::create(
            &crate::db::context(&conn),
            &super::super::super::todos::NewTodo {
                title: "Skill 修订：逃逸".into(),
                note: Some(raw.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let bogus = proposal::SkillProposal {
            version: "v0.2".into(),
            target: "../escape.md".into(),
            base_sha256: ABSENT_SHA.into(),
            content: body("v0.2", "逃逸"),
            reason: "恶意目标".into(),
        };
        let fp = proposal::fingerprint(&todo.id, &bogus);
        assert!(proposal::parse_note(&raw).is_err());
        assert!(proposal::preview(&conn, &todo.id).is_err());
        assert!(apply(&conn, &todo.id, &fp).is_err());
        assert!(!tmp.path().join("escape.md").exists(), "不得写出 skills 根");
        assert!(
            !super::super::super::todos::get(&conn, &todo.id)
                .unwrap()
                .done
        );
        assert_eq!(history_count(&root), 0);
    }

    #[test]
    fn base_conflict_refuses_without_history_or_overwrite() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let changed = body("v0.1", "外部改动");
        seed(&root, &changed);
        let err = apply(&conn, &id, &fp).unwrap_err().to_string();
        assert!(
            err.contains("不可应用") || err.contains("base 冲突"),
            "{err}"
        );
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            changed
        );
        assert_eq!(history_count(&root), 0);
    }

    #[test]
    fn completed_todo_without_new_content_is_rejected() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        super::super::super::todos::set_done(&crate::db::context(&conn), &id, true, None).unwrap();
        let err = apply(&conn, &id, &fp).unwrap_err().to_string();
        assert!(err.contains("已完成"), "{err}");
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 0);
    }

    #[test]
    fn soft_deleted_todo_is_rejected() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        super::super::super::todos::delete(&crate::db::context(&conn), &id).unwrap();
        assert!(apply(&conn, &id, &fp).is_err());
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 0);
    }

    #[test]
    fn recovery_after_history_failure_rolls_forward_once() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let err = apply_inner(&conn, &id, &fp, Some(FailPoint::AfterHistory)).unwrap_err();
        assert!(err.to_string().contains("故障注入"));
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 1);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
        assert!(journal_path(&root, &id).exists());

        let reports = recover(&conn).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].action, "rolled_forward");
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            body("v0.2", "新边界")
        );
        assert!(super::super::super::todos::get(&conn, &id).unwrap().done);
        assert_eq!(history_count(&root), 1, "恢复不得重复历史");
        assert!(recover(&conn).unwrap().is_empty(), "journal 已收口");
    }

    #[test]
    fn recovery_after_replace_completes_without_new_history() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        assert!(apply_inner(&conn, &id, &fp, Some(FailPoint::AfterReplace)).is_err());
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            body("v0.2", "新边界")
        );
        assert_eq!(history_count(&root), 1);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
        let reports = recover(&conn).unwrap();
        assert_eq!(reports[0].action, "completed");
        assert!(super::super::super::todos::get(&conn, &id).unwrap().done);
        assert_eq!(history_count(&root), 1);
        let again = apply(&conn, &id, &fp).unwrap();
        assert!(again.already_applied);
        assert_eq!(history_count(&root), 1);
    }

    #[test]
    fn db_completion_failure_retry_does_not_duplicate_history() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        conn.execute_batch(
            "CREATE TRIGGER wb_test_block_done BEFORE UPDATE OF done ON todos
             BEGIN SELECT RAISE(ABORT, 'test block'); END;",
        )
        .unwrap();
        let err = apply(&conn, &id, &fp).unwrap_err().to_string();
        assert!(
            err.contains("待办完成失败") || err.contains("test block"),
            "{err}"
        );
        conn.execute_batch("DROP TRIGGER wb_test_block_done;")
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            body("v0.2", "新边界")
        );
        assert_eq!(history_count(&root), 1);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
        assert!(journal_path(&root, &id).exists());

        let retry = apply(&conn, &id, &fp).unwrap();
        assert!(retry.already_applied);
        assert!(super::super::super::todos::get(&conn, &id).unwrap().done);
        assert_eq!(history_count(&root), 1);
        assert!(!journal_path(&root, &id).exists());
    }

    #[test]
    fn history_files_are_never_overwritten_and_label_old_versions() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let out1 = apply(&conn, &id, &fp).unwrap();
        assert!(out1.history_path.as_deref().unwrap().contains("v0.1-"));
        let old2 = body("v0.2", "新边界");
        let todo2 = proposal::create(
            &conn,
            "v0.3",
            "工作台速览.md",
            &body("v0.3", "再改"),
            "继续",
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            old2
        );
        let fp2 = proposal::preview(&conn, &todo2.id).unwrap().fingerprint;
        let out2 = apply(&conn, &todo2.id, &fp2).unwrap();
        assert!(out2.history_path.as_deref().unwrap().contains("v0.2-"));
        assert_eq!(history_count(&root), 2);
        let mut bodies = Vec::new();
        let mut stack = vec![root.join(".history")];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    bodies.push(fs::read_to_string(p).unwrap());
                }
            }
        }
        assert!(bodies.iter().any(|b| b == &old));
        assert!(bodies.iter().any(|b| b == &old2));
    }

    #[test]
    fn corrupt_journal_is_reported_and_blocks_apply() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        let jd = journal_dir(&root);
        fs::create_dir_all(&jd).unwrap();
        fs::write(jd.join("broken.json"), "{not json").unwrap();
        let reports = recover(&conn).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].action, "conflict");
        assert!(reports[0].detail.contains("不可解析"), "{:?}", reports[0]);
        assert!(jd.join("broken.json").exists(), "损坏 journal 不得清理");
        let err = apply(&conn, &id, &fp).unwrap_err().to_string();
        assert!(err.contains("未确认的 skill 事务"), "{err}");
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert_eq!(history_count(&root), 0);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
    }

    #[test]
    fn recovery_rejects_note_changed_after_replace() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        assert!(apply_inner(&conn, &id, &fp, Some(FailPoint::AfterReplace)).is_err());
        let mut p =
            proposal::parse_note(&super::super::super::todos::get(&conn, &id).unwrap().note)
                .unwrap();
        p.content = body("v0.2", "批准后被改的新提案");
        p.reason = "新提案".into();
        super::super::super::todos::update(
            &crate::db::context(&conn),
            &id,
            &super::super::super::model::TodoPatch {
                note: Some(proposal::build_note(&p).unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let reports = recover(&conn).unwrap();
        assert_eq!(reports[0].action, "conflict");
        assert!(reports[0].detail.contains("指纹"), "{:?}", reports[0]);
        assert_eq!(
            fs::read_to_string(root.join("工作台速览.md")).unwrap(),
            body("v0.2", "新边界"),
            "已替换的已批准内容不被新提案覆盖"
        );
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
        assert!(journal_path(&root, &id).exists());
    }

    #[test]
    fn recovery_rejects_unknown_journal_schema() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        assert!(apply_inner(&conn, &id, &fp, Some(FailPoint::AfterReplace)).is_err());
        let jp = journal_path(&root, &id);
        let mut v: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&jp).unwrap()).unwrap();
        v["schema"] = serde_json::json!(999);
        fs::write(&jp, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        let reports = recover(&conn).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].action, "conflict");
        assert!(reports[0].detail.contains("schema"), "{:?}", reports[0]);
        assert!(jp.exists(), "未知 schema journal 不得清理");
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
    }

    #[test]
    fn recovery_rejects_tampered_history_without_touching_target() {
        let (conn, _tmp, root) = setup();
        let old = body("v0.1", "旧边界");
        let (id, fp) = prepare(&conn, &root, &old);
        assert!(apply_inner(&conn, &id, &fp, Some(FailPoint::AfterHistory)).is_err());
        let mut hist = Vec::new();
        let mut stack = vec![root.join(".history")];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    hist.push(p);
                }
            }
        }
        assert_eq!(hist.len(), 1);
        fs::write(&hist[0], "损坏的历史").unwrap();
        let reports = recover(&conn).unwrap();
        assert_eq!(reports[0].action, "conflict");
        assert!(reports[0].detail.contains("历史"), "{:?}", reports[0]);
        assert_eq!(fs::read_to_string(root.join("工作台速览.md")).unwrap(), old);
        assert!(!super::super::super::todos::get(&conn, &id).unwrap().done);
        assert!(journal_path(&root, &id).exists());
    }

    #[test]
    fn immediate_transaction_blocks_concurrent_note_update() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("workbench.db");
        let conn1 = crate::db::connect(&db_path).unwrap();
        crate::db::migrate::run(&conn1).unwrap();
        let todo = super::super::super::todos::create(
            &crate::db::context(&conn1),
            &super::super::super::todos::NewTodo {
                title: "事务测试".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let result = with_immediate_tx(&conn1, || {
            let conn2 = crate::db::connect(&db_path).unwrap();
            conn2.busy_timeout(Duration::from_millis(50)).unwrap();
            let r = conn2.execute("UPDATE todos SET note='外部修改' WHERE id=?1", [&todo.id]);
            assert!(r.is_err(), "BEGIN IMMEDIATE 期间外部写必须被阻塞: {r:?}");
            Ok(())
        });
        assert!(result.is_ok());
        let conn3 = crate::db::connect(&db_path).unwrap();
        conn3
            .execute("UPDATE todos SET note='提交后修改' WHERE id=?1", [&todo.id])
            .unwrap();
    }

    #[test]
    fn child_lock_holder() {
        let Some(root) = std::env::var_os("WB_SKILL_LOCK_CHILD_ROOT") else {
            return;
        };
        let marker = PathBuf::from(std::env::var_os("WB_SKILL_LOCK_CHILD_MARKER").unwrap());
        let root_path = PathBuf::from(&root);
        let _lock = SkillLock::acquire_with_timeout(&root_path, Duration::from_secs(5)).unwrap();
        fs::write(&marker, "locked").unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }

    struct ChildGuard(Option<std::process::Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// 真跨进程：子进程持有 OS 文件锁，父进程必须失败；kill 后内核释放，父进程可获取。
    #[test]
    fn cross_process_lock_is_exclusive_and_released_on_kill() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().to_path_buf();
        fs::create_dir_all(&root).unwrap();
        let marker = root.join("child.locked");
        let exe = std::env::current_exe().unwrap();
        let child = Command::new(exe)
            .arg("child_lock_holder")
            .env("WB_SKILL_LOCK_CHILD_ROOT", &root)
            .env("WB_SKILL_LOCK_CHILD_MARKER", &marker)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut guard = ChildGuard(Some(child));
        let mut locked = false;
        for _ in 0..400 {
            if marker.exists() {
                locked = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(locked, "子进程未在期限内持有锁（可能启动失败）");
        let err = SkillLock::acquire_with_timeout(&root, Duration::from_millis(300))
            .err()
            .expect("子进程持锁时父进程必须失败");
        assert!(err.to_string().contains("占用"), "{err}");
        if let Some(mut c) = guard.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let mut acquired = false;
        for _ in 0..100 {
            if let Ok(lock) = SkillLock::acquire_with_timeout(&root, Duration::from_millis(50)) {
                drop(lock);
                acquired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(acquired, "异常退出后 OS 应释放文件锁");
    }

    #[cfg(windows)]
    #[test]
    fn history_junction_blocks_recovery_or_reports_skip() {
        let (conn, tmp, root) = setup();
        let outside = tmp.path().join("outside-history");
        fs::create_dir_all(&outside).unwrap();
        let history = root.join(".history");
        let outside_arg = outside.to_string_lossy().to_string();
        let history_arg = history.to_string_lossy().to_string();
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                history_arg.as_str(),
                outside_arg.as_str(),
            ])
            .status();
        match status {
            Ok(s) if s.success() => {
                let reports = recover(&conn).unwrap();
                assert_eq!(reports.len(), 1);
                assert_eq!(reports[0].action, "conflict");
                assert!(reports[0].detail.contains(".history"), "{:?}", reports[0]);
            }
            Ok(s) => eprintln!("[SKIP] mklink /J 失败（exit={s}），.history junction 未覆盖"),
            Err(e) => eprintln!("[SKIP] 无法执行 mklink /J（{e}），.history junction 未覆盖"),
        }
    }
}
