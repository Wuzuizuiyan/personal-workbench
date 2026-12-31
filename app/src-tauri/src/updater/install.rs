//! Staged, version-pinned local updates. Network fetches finish before taking
//! the maintenance gate. Untrusted archives are never extracted over live files.
use super::{download, value, Candidate, Source, Status};
use crate::{
    db::{self, maintenance::MaintenanceGuard},
    desktop::grant,
    domain::{
        plugins,
        skills::target::{is_link, is_reserved_device},
    },
    mcp::extensions,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const KIND: &str = "install_plugin_update";
const MAX: u64 = 4 * 1024 * 1024;
const EXPIRY: i64 = 24 * 3600;

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
struct Item {
    plugin_id: String,
    current_version: String,
    version: String,
    sha256: String,
    previous: String,
    permissions: Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct Plan {
    request_id: String,
    source: String,
    expires_at: i64,
    items: Vec<Item>,
}

impl Plan {
    fn scope(&self) -> Result<String> {
        Ok(hash(&serde_json::to_vec(self)?))
    }
    fn view(&self, state: &str) -> Result<Value> {
        Ok(
            json!({"request_id":self.request_id,"source":self.source,"expires_at":self.expires_at,
            "status":state,"expected":self.scope()?,"items":self.items}),
        )
    }
}

fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn safe_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id)
}

fn home(db: &Path) -> Result<PathBuf> {
    let p = extensions::grant_dir(db)?.join("updates");
    ensure!(!is_link(&p), "更新目录不能是链接");
    Ok(p)
}
fn folder(db: &Path, id: &str) -> Result<PathBuf> {
    ensure!(safe_id(id), "请核对更新编号");
    let p = home(db)?.join(id);
    ensure!(!is_link(&p), "更新暂存目录不能是链接");
    Ok(p)
}
fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    ensure!(!is_link(path) && path.is_file(), "未找到有效的更新文件");
    let mut data = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "插件更新文件过大");
    Ok(data)
}
fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = File::create_new(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}
fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    ensure!(!path.try_exists()? && !is_link(path), "请勿重复提交");
    let tmp = path.with_extension(db::new_id());
    write(&tmp, data)?;
    fs::rename(tmp, path)?;
    Ok(())
}

// Only generated directories are removed. Never recursively remove an old
// plugin: it may contain files not part of the released package.
struct Scratch(PathBuf);
impl Scratch {
    fn create(parent: &Path) -> Result<Self> {
        let tmp = parent.join(format!(".wb-stage-{}", db::new_id()));
        fs::create_dir(&tmp)?;
        Ok(Self(tmp))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if !is_link(&self.0) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

type ArchiveFiles = BTreeMap<String, String>;

fn unpack(root: &Path, id: &str, bytes: &[u8]) -> Result<ArchiveFiles> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("无法打开插件 ZIP")?;
    ensure!((1..=80).contains(&archive.len()), "插件包文件数无效");
    let dir = root.join(id);
    fs::create_dir(&dir)?;
    let mut names = BTreeSet::new();
    let mut files = ArchiveFiles::new();
    let mut total = 0usize;
    for i in 0..archive.len() {
        let f = archive.by_index(i)?;
        let raw = std::str::from_utf8(f.name_raw()).context("插件文件名必须使用 UTF-8")?;
        let name = raw
            .strip_prefix(&format!("{id}/"))
            .context("插件目录与目标不一致")?
            .to_owned();
        if name.is_empty() && f.is_dir() {
            continue;
        }
        ensure!(
            !name.is_empty()
                && name.len() <= 128
                && !name.starts_with('.')
                && !name.ends_with('.')
                && name
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-'))
                && !is_reserved_device(&name)
                && names.insert(name.to_lowercase())
                && f.is_file()
                && f.unix_mode()
                    .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
                && f.size() <= 512 * 1024,
            "插件 ZIP 包含重名、无效路径、链接或过大文件"
        );
        let mut content = Vec::new();
        f.take(512 * 1024 + 1).read_to_end(&mut content)?;
        total += content.len();
        ensure!(
            content.len() <= 512 * 1024 && total <= MAX as usize,
            "解压后插件过大"
        );
        write(&dir.join(&name), &content)?;
        files.insert(name, hash(&content));
    }
    Ok(files)
}

// Fingerprints include the final path and directory identity. Check every
// byte of that new identity against the reviewed archive before enabling it.
fn check_files(root: &Path, id: &str, expected: &ArchiveFiles) -> Result<()> {
    let dir = root.join(id);
    ensure!(
        !is_link(&dir) && fs::read_dir(&dir)?.count() == expected.len(),
        "{id} 的文件清单已变化"
    );
    for (name, digest) in expected {
        ensure!(
            hash(&read(&dir.join(name), 512 * 1024)?) == *digest,
            "{id} 文件已变化，请重新核对"
        );
    }
    Ok(())
}

fn inspect(root: &Path, db: &Path, id: &str, version: &str) -> Result<Value> {
    let p = extensions::inspect_staged(root, db, id)?;
    ensure!(p.version == version, "{id} 清单版本与更新版本不符");
    let callers: Vec<_> = p
        .actions
        .iter()
        .filter(|a| !a.callers.is_empty())
        .map(|a| json!({"action":a.name,"callers":a.callers,"write":a.write}))
        .collect();
    Ok(
        json!({"read":p.read,"write":p.write,"imports":p.imports,"callers":callers,
        "settings":p.settings,"api":p.api,"storage_version":p.storage_version}),
    )
}

fn dependencies(rights: &Value) -> Result<Vec<(String, String)>> {
    rights["imports"]
        .as_array()
        .context("缺少配套声明")?
        .iter()
        .map(|i| Ok((value(i, "plugin_id")?, value(i, "version")?)))
        .collect()
}

fn validate_pair(plan: &Plan, enabled: &BTreeMap<String, String>) -> Result<()> {
    let mut versions = enabled.clone();
    for item in &plan.items {
        versions.insert(item.plugin_id.clone(), item.version.clone());
    }
    for item in &plan.items {
        for (id, v) in dependencies(&item.permissions)? {
            if let Some(target) = versions.get(&id) {
                ensure!(
                    target == &v,
                    "{} 要求配套 {id} {v}，无法只升级其中一项",
                    item.plugin_id
                );
            }
        }
        let imports = item.permissions["imports"]
            .as_array()
            .context("缺少配套声明")?;
        for import in imports {
            if let Some(peer) = plan
                .items
                .iter()
                .find(|i| i.plugin_id == import["plugin_id"])
            {
                let callers = peer.permissions["callers"]
                    .as_array()
                    .context("缺少调用者说明")?;
                ensure!(
                    callers
                        .iter()
                        .any(|entry| entry["action"] == import["action"]
                            && entry["write"] == import["write"]
                            && entry["callers"]
                                .as_array()
                                .is_some_and(|ids| ids.iter().any(|id| id == &item.plugin_id))),
                    "{} 未向 {} 开放所需调用，请核对配套版本",
                    peer.plugin_id,
                    item.plugin_id
                );
            }
        }
    }
    Ok(())
}

// Match dependencies exclusively against already enabled local plugins. A
// declaration cannot request the installation of an unrelated optional package.
fn next(status: &Status, plan: &Plan) -> Result<Option<String>> {
    for item in &plan.items {
        for (id, v) in dependencies(&item.permissions)? {
            if status.enabled_plugins.get(&id).is_some_and(|s| s != &v)
                && !plan.items.iter().any(|x| x.plugin_id == id)
            {
                ensure!(
                    status.find(Some(&id)).is_some_and(|p| p.version == v),
                    "还没有可用的配套 {id} {v}，已保留原版"
                );
                return Ok(Some(id));
            }
        }
    }
    validate_pair(plan, &status.enabled_plugins)?;
    Ok(None)
}

fn check_candidate(candidate: &Candidate, version: &str, file: &str) -> Result<()> {
    ensure!(
        candidate.version == version && candidate.file_name == file,
        "更新已变化，请重新检查"
    );
    Ok(())
}

pub(super) async fn prepare(
    db: PathBuf,
    id: String,
    version: String,
    file: String,
) -> Result<Value> {
    let _guard = super::DOWNLOAD
        .try_lock()
        .context("正在下载更新，请稍后重试")?;
    let status = super::status(db.clone(), None).await?;
    let source = Source::current()?;
    check_candidate(
        status.find(Some(&id)).context("当前插件没有可用更新")?,
        &version,
        &file,
    )?;
    // A client may always start with "prepare". Never discard a matching
    // preauthorization or ask for another review of that exact operation.
    if let Some(active) = status.prepared_updates.iter().find(|p| {
        p["status"] == "authorized"
            && p["items"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["plugin_id"] == id && item["version"] == version)
            })
    }) {
        return Ok(active.clone());
    }
    let mut plan = Plan {
        request_id: db::new_id(),
        source: source.api.to_string(),
        expires_at: now() + EXPIRY,
        items: vec![],
    };
    let root = home(&db)?;
    fs::create_dir_all(&root)?;
    let tmp = Scratch::create(&root)?;
    let mut current = Some(id);
    while let Some(id) = current {
        let item = status.find(Some(&id)).context("缺少配套更新")?;
        let (sums, url) =
            item.validate(&source, Some(&id), &item.current_version, &status.platform)?;
        let saved = download::fetch(&source, item, sums, url, false).await?;
        let (base, path, v, old) = (
            tmp.0.clone(),
            db.clone(),
            item.version.clone(),
            item.current_version.clone(),
        );
        let prepared = tokio::task::spawn_blocking(move || -> Result<Item> {
            let bytes = read(Path::new(&saved.path), MAX)?;
            ensure!(hash(&bytes) == saved.sha256, "{id} 已下载的插件包发生变化");
            let stage = Scratch::create(&base)?;
            let files = unpack(&stage.0, &id, &bytes)?;
            let permissions = inspect(&stage.0, &path, &id, &v)?;
            check_files(&stage.0, &id, &files)?;
            let c = db::connect(&path)?;
            let original = extensions::inspect(&c, &path, &id)?;
            ensure!(
                original.enabled && original.version == old,
                "{id} 原版本或授权已变化"
            );
            write(&base.join(format!("{id}.zip")), &bytes)?;
            Ok(Item {
                plugin_id: id,
                current_version: old,
                version: v,
                sha256: saved.sha256,
                previous: original.fingerprint,
                permissions,
            })
        })
        .await??;
        plan.items.push(prepared);
        current = next(&status, &plan)?;
    }
    write(&tmp.0.join("plan.json"), &serde_json::to_vec(&plan)?)?;
    fs::rename(&tmp.0, folder(&db, &plan.request_id)?)?;
    plan.view("ready")
}

fn load(db: &Path, id: &str) -> Result<Plan> {
    let plan: Plan = serde_json::from_slice(&read(&folder(db, id)?.join("plan.json"), MAX)?)?;
    ensure!(
        plan.request_id == id
            && plan.source == Source::current()?.api.as_str()
            && (1..=3).contains(&plan.items.len()),
        "更新计划来源或内容已变化"
    );
    let mut ids = BTreeSet::new();
    for i in &plan.items {
        ensure!(
            matches!(
                i.plugin_id.as_str(),
                "workflow" | "retrospective" | "library"
            ) && ids.insert(&i.plugin_id)
                && super::version(&i.current_version).is_some()
                && super::version(&i.version) > super::version(&i.current_version),
            "插件或版本不在允许范围"
        );
    }
    Ok(plan)
}

fn receipt(db: &Path, plan: &Plan) -> Result<Option<Value>> {
    let p = folder(db, &plan.request_id)?.join("receipt.json");
    if !p.try_exists()? {
        return Ok(None);
    }
    let stored: Value = serde_json::from_slice(&read(&p, MAX)?)?;
    ensure!(stored["expected"] == plan.scope()?, "回执与更新计划不符");
    Ok(Some(stored))
}

fn phase(dir: &Path, plan: &Plan) -> Result<&'static str> {
    if dir.join("failed.json").try_exists()? || dir.join("consumed").try_exists()? {
        return Ok("failed");
    }
    if dir.join("revoked").try_exists()? {
        return Ok("revoked");
    }
    if now() >= plan.expires_at {
        return Ok("expired");
    }
    let ticket = dir.join("ticket");
    if ticket.try_exists()? {
        if ticket.metadata()?.modified()?.elapsed()?.as_secs() >= grant::TTL {
            return Ok("expired");
        }
        return Ok("authorized");
    }
    Ok("ready")
}

pub(super) fn pending(db: &Path) -> Vec<Value> {
    let Ok(root) = home(db) else { return vec![] };
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    let mut out: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.to_owned();
            if !safe_id(&id) || is_link(&e.path()) || e.path().join("receipt.json").exists() {
                return None;
            }
            let plan = load(db, &id).ok()?;
            let state = phase(&e.path(), &plan).ok()?;
            matches!(state, "ready" | "authorized")
                .then(|| plan.view(state).ok())
                .flatten()
        })
        .collect();
    out.sort_by_key(|p| {
        (
            p["status"] != "authorized",
            std::cmp::Reverse(p["expires_at"].as_i64()),
        )
    });
    out.truncate(8);
    out
}

pub(super) enum Action {
    Read,
    Grant,
    Revoke,
    Window,
    Delegated,
    Request,
}

pub(super) async fn operation(db: PathBuf, p: Value, action: Action) -> Result<Value> {
    tokio::task::spawn_blocking(move || run(&db, &p, action)).await?
}

fn run(db: &Path, p: &Value, action: Action) -> Result<Value> {
    let id = value(p, "request_id")?;
    let dir = folder(db, &id)?;
    let _read = if matches!(action, Action::Read) {
        Some(db::connect(db)?)
    } else {
        None
    };
    // Serialize consent and cancellation with the switch across processes.
    let _guard = if matches!(action, Action::Grant | Action::Revoke) {
        Some(gate(db)?)
    } else {
        None
    };
    let plan = load(db, &id)?;
    if matches!(action, Action::Read) {
        if let Some(r) = receipt(db, &plan)? {
            return Ok(r);
        }
        let state = phase(&dir, &plan)?;
        let mut result = plan.view(state)?;
        if state == "failed" {
            result["error"] = read(&dir.join("failed.json"), 65536)
                .ok()
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_else(|| json!("更新中断，请核对当前版本并重新准备"));
        }
        result["can_prepare_again"] = json!(matches!(state, "failed" | "revoked" | "expired"));
        return Ok(result);
    }
    ensure!(
        value(p, "expected")? == plan.scope()?,
        "计划已变化，请重新查看配套和权限"
    );
    if let Some(r) = receipt(db, &plan)? {
        return Ok(r);
    }
    let state = phase(&dir, &plan)?;
    ensure!(
        matches!(state, "ready" | "authorized"),
        "更新未成功、已过期或已撤销，请重新准备"
    );
    let ticket = dir.join("ticket");
    let scope = serde_json::to_value(&plan)?;
    match action {
        Action::Grant => {
            ensure!(state == "ready", "该次更新已授权");
            let c = _guard
                .as_ref()
                .and_then(|g| g.conn())
                .context("无法读取插件版本")?;
            for item in &plan.items {
                let id = &item.plugin_id;
                let old = extensions::inspect(c, db, id)?;
                ensure!(
                    old.enabled
                        && old.fingerprint == item.previous
                        && hash(&read(&dir.join(format!("{id}.zip")), MAX)?) == item.sha256,
                    "{id} 原版或暂存包已变化，请重新准备"
                );
            }
            let key = grant::issue(db, KIND, &scope)?;
            atomic(&ticket, key.as_bytes())?;
            plan.view("authorized")
        }
        Action::Revoke => {
            if state == "authorized" {
                grant::revoke(db, KIND, &String::from_utf8(read(&ticket, 64)?)?)?;
            }
            atomic(&dir.join("revoked"), b"")?;
            plan.view("revoked")
        }
        Action::Request if state == "ready" => {
            crate::mcp::review::submit(db, "request_plugin_update", p)
        }
        Action::Window | Action::Delegated | Action::Request => {
            ensure!(
                matches!(action, Action::Window) || state == "authorized",
                "尚未授权，请使用 request_plugin_update 一次核对所有配套插件"
            );
            install(db, &plan, !matches!(action, Action::Window))
        }
        Action::Read => unreachable!(),
    }
}

fn journal(db: &Path) -> Result<PathBuf> {
    Ok(home(db)?.join("pending.json"))
}
fn recover_dir(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(safe_id(id), "更新编号无效");
    let backup = root
        .parent()
        .context("插件根目录不能位于磁盘根")?
        .join(format!(".workbench-before-{id}"));
    ensure!(!is_link(&backup), "旧版目录不能是链接");
    Ok(backup)
}

fn rollback(c: &rusqlite::Connection, db: &Path, root: &Path, plan: &Plan) -> Result<()> {
    let backup = recover_dir(root, &plan.request_id)?;
    for item in &plan.items {
        let id = &item.plugin_id;
        let old = backup.join(id);
        let live = root.join(id);
        ensure!(!is_link(&old) && !is_link(&live), "插件目录不能是链接");
        if old.try_exists()? {
            let prior = extensions::inspect_staged(&backup, db, id)?;
            ensure!(prior.version == item.current_version, "旧版备份不匹配");
            if live.try_exists()? {
                fs::rename(&live, backup.join(format!("failed-{id}")))?;
            }
            fs::rename(&old, &live)?;
        }
        let original = extensions::inspect(c, db, id)?;
        ensure!(
            original.fingerprint == item.previous,
            "{id} 旧版已改变，未恢复授权"
        );
        if !original.enabled {
            let prior = folder(db, &plan.request_id)?.join(format!("previous-{id}"));
            ensure!(
                read(&prior, 64)? == item.previous.as_bytes(),
                "{id} 旧版授权记录不匹配"
            );
            fs::rename(&prior, extensions::grant_path(db, id)?)?;
            ensure!(
                extensions::inspect(c, db, id)?.enabled,
                "{id} 旧版授权未能恢复"
            );
        }
    }
    fs::remove_file(journal(db)?)?;
    Ok(())
}

fn root_of(c: &rusqlite::Connection) -> Result<PathBuf> {
    let root = plugins::plugins_root(c);
    ensure!(!is_link(&root) && root.is_dir(), "插件根目录无效");
    Ok(root.canonicalize()?)
}

fn gate(db: &Path) -> Result<MaintenanceGuard> {
    MaintenanceGuard::begin(
        db,
        "plugin-update",
        "成对更新插件",
        Duration::from_secs(8),
        None,
    )
}

pub(crate) fn recover(db: &Path) -> Result<()> {
    let path = journal(db)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let guard = gate(db)?;
    if !path.try_exists()? {
        return Ok(());
    }
    let pending: Value = serde_json::from_slice(&read(&path, 4096)?)?;
    let plan = load(db, &value(&pending, "request_id")?)?;
    let conn = guard.conn().context("未取得更新锁")?;
    let root = root_of(conn)?;
    ensure!(
        pending["root"] == hash(root.as_os_str().as_encoded_bytes())
            && pending["expected"] == plan.scope()?,
        "更新记录不匹配，请保留旧版目录"
    );
    if receipt(db, &plan)?.is_some() {
        fs::remove_file(path)?;
    } else {
        rollback(conn, db, &root, &plan)?;
        let _ = atomic(
            &folder(db, &plan.request_id)?.join("failed.json"),
            &serde_json::to_vec("上次更新中断，已恢复旧版，请重新准备")?,
        );
    }
    Ok(())
}

fn install(db: &Path, plan: &Plan, delegated: bool) -> Result<Value> {
    let dir = folder(db, &plan.request_id)?;
    let guard = gate(db)?;
    if let Some(r) = receipt(db, plan)? {
        return Ok(r);
    }
    ensure!(
        !journal(db)?.try_exists()?,
        "上次更新尚未恢复，请重新启动工作台"
    );
    let c = guard.conn().context("未取得更新锁")?;
    let result = switch(c, db, plan, delegated, &dir);
    if let Err(e) = &result {
        let _ = atomic(
            &dir.join("failed.json"),
            &serde_json::to_vec(&format!("{e:#}"))?,
        );
    }
    result
}

fn switch(
    c: &rusqlite::Connection,
    db: &Path,
    plan: &Plan,
    delegated: bool,
    dir: &Path,
) -> Result<Value> {
    let root = root_of(c)?;
    let enabled = extensions::enabled_versions(c, db);
    validate_pair(plan, &enabled)?;
    let backup = recover_dir(&root, &plan.request_id)?;
    let stage = Scratch::create(backup.parent().context("无法创建暂存目录")?)?;
    let mut files = BTreeMap::new();
    for item in &plan.items {
        let id = &item.plugin_id;
        let old = extensions::inspect(c, db, id)?;
        ensure!(
            old.enabled && old.fingerprint == item.previous && old.version == item.current_version,
            "{id} 已变化或停用，请重新核对"
        );
        let blob = read(&dir.join(format!("{id}.zip")), MAX)?;
        ensure!(hash(&blob) == item.sha256, "{id} 暂存包已变化，请重新下载");
        files.insert(id, unpack(&stage.0, id, &blob)?);
        ensure!(
            inspect(&stage.0, db, id, &item.version)? == item.permissions,
            "{id} 权限已变化"
        );
    }
    let state = phase(dir, plan)?;
    ensure!(
        state == "authorized" || (!delegated && state == "ready"),
        "更新许可已失效"
    );
    if state == "authorized" {
        let key = String::from_utf8(read(&dir.join("ticket"), 64)?)?;
        grant::consume(db, KIND, &key, &serde_json::to_value(plan)?)?;
        atomic(&dir.join("consumed"), b"")?;
    }
    fs::create_dir(&backup)?;
    let marker = journal(db)?;
    atomic(
        &marker,
        &serde_json::to_vec(&json!({"request_id":plan.request_id,
        "expected":plan.scope()?,"root":hash(root.as_os_str().as_encoded_bytes())}))?,
    )?;
    let apply = || -> Result<Value> {
        for item in &plan.items {
            let id = &item.plugin_id;
            fs::rename(root.join(id), backup.join(id))
                .with_context(|| format!("无法保留 {id} 旧版"))?;
            fs::rename(stage.0.join(id), root.join(id))
                .with_context(|| format!("无法切换 {id}"))?;
        }
        for item in &plan.items {
            let id = &item.plugin_id;
            let expected = extensions::inspect(c, db, id)?;
            ensure!(expected.version == item.version, "插件版本不符");
            check_files(&root, id, &files[id])?;
            // Keep the original consent on the same filesystem. Rollback is
            // a rename even when writing a new grant ran out of disk space.
            let previous = dir.join(format!("previous-{id}"));
            ensure!(
                !previous.try_exists()? && !is_link(&previous),
                "{id} 无法保存旧版授权"
            );
            let current = extensions::grant_path(db, id)?;
            ensure!(
                read(&current, 64)? == item.previous.as_bytes(),
                "{id} 原版授权已变化"
            );
            fs::rename(current, previous).with_context(|| format!("{id} 旧版授权无法备份"))?;
            extensions::set_enabled(c, db, id, &expected.fingerprint, true)?;
        }
        let versions = extensions::enabled_versions(c, db);
        for item in &plan.items {
            ensure!(
                versions.get(&item.plugin_id) == Some(&item.version),
                "{} 未能启用",
                item.plugin_id
            );
        }
        let mut result = plan.view("installed")?;
        result["installed_at"] = json!(now());
        result["via"] = json!(if delegated { "delegated" } else { "window" });
        result["enabled_plugins"] = json!(versions);
        atomic(&dir.join("receipt.json"), &serde_json::to_vec(&result)?)?;
        Ok(result)
    };
    match apply() {
        Ok(result) => {
            // The receipt is the commit point. Recovery only removes the marker.
            let _ = fs::remove_file(marker);
            for item in &plan.items {
                let _ = fs::remove_file(dir.join(format!("{}.zip", item.plugin_id)));
                let _ = fs::remove_file(dir.join(format!("previous-{}", item.plugin_id)));
            }
            Ok(result)
        }
        Err(e) => {
            rollback(c, db, &root, plan)
                .with_context(|| format!("更新中断（{e:#}），请重启恢复"))?;
            bail!("更新失败，已恢复旧版。{e:#}")
        }
    }
}
