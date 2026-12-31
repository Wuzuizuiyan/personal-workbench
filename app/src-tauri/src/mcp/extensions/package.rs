//! Explicit approval binds the installed directory, API manifest and every
//! executable or data input. Approved bytes are also the ones we evaluate.
use super::super::Local;
use crate::domain::{
    plugins,
    skills::target::{is_link, is_reserved_device},
    validation,
};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use workbench_mcp::Business;

const MANIFEST_MAX: usize = 64 * 1024;
const FILE_MAX: usize = 512 * 1024;
const TOTAL_MAX: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub description: String,
    pub write: bool,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub capability: Option<workbench_core::domain::catalog::Capability>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub keywords: Vec<String>,
    #[serde(default, skip_serializing_if="Vec::is_empty")]
    pub callers: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Definition {
    pub api: u32,
    pub storage_version: Option<i64>,
    #[serde(default)]
    pub imports: Vec<super::contract::Import>,
    #[serde(default)]
    pub controls: Vec<super::contract::Control>,
    guide: String,
    #[serde(default)]
    pub hint: Option<String>,
    pub module: String,
    modules: Vec<String>,
    assets: Vec<String>,
    pub view: Option<String>,
    #[serde(default)]
    pub settings: bool,
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub actions: Vec<Action>,
}
#[derive(Deserialize)]
struct Manifest {
    name: String,
    title: String,
    version: String,
    entry: String,
    extension: Definition,
}
pub(super) struct Package {
    pub id: String,
    pub title: String,
    pub version: String,
    pub fingerprint: String,
    pub definition: Definition,
    pub modules: BTreeMap<String, String>,
    pub assets: BTreeMap<String, String>,
}

#[derive(Clone, Serialize)]
pub struct Preview {
    pub api: u32,
    pub storage_version: Option<i64>,
    pub imports: Vec<super::contract::Import>,
    pub controls: Vec<super::contract::Control>,
    pub id: String,
    pub title: String,
    pub version: String,
    pub fingerprint: String,
    pub enabled: bool,
    pub changed: bool,
    pub settings: bool,
    pub guide: String,
    pub hint: Option<String>,
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub actions: Vec<Action>,
}

pub(super) fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && !is_reserved_device(name)
}

fn file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !is_reserved_device(name)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && name != "manifest.json"
}

fn read_text(dir: &Path, name: &str, limit: usize) -> Result<String> {
    let path = dir.join(name);
    ensure!(
        !is_link(&path) && path.is_file() && path.canonicalize()?.parent() == Some(dir),
        "扩展文件必须是插件目录内的普通文件"
    );
    let mut bytes = Vec::new();
    fs::File::open(&path)?
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "扩展文件过大");
    let content = String::from_utf8(bytes).context("扩展文件须为 UTF-8 文本")?;
    ensure!(!content.contains('\0'), "扩展文件包含空字符");
    Ok(content)
}

fn valid_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
pub(super) fn method_write(name: &str) -> Option<bool> {
    match name {
        "store_get" | "store_list" | "get_receipt" | "call_plugin" => Some(false),
        "store_commit" | "run_plugin" => Some(true),
        "project-skill" | "project-skills" => Some(false),
        _ => workbench_mcp::workspace::is_write(name).or_else(|| Business::<Local>::plugin_method_is_write(name)),
    }
}

fn manifest(root: &Path, id: &str) -> Result<(PathBuf, String, Manifest)> {
    ensure!(identifier(id) && !is_link(root), "扩展目录不符合要求");
    let root = root.canonicalize()?;
    let dir = root.join(id);
    ensure!(
        dir.is_dir() && !is_link(&dir) && dir.canonicalize()? == dir,
        "扩展目录不可用或不在插件根内"
    );
    let raw = read_text(&dir, "manifest.json", MANIFEST_MAX)?;
    let manifest: Manifest = serde_json::from_str(&raw).context("无法解析扩展声明")?;
    Ok((dir, raw, manifest))
}

// Ordering only. A manifest is never evidence of an active grant. Discovery
// must re-open and verify all contents before showing even an entry hint.
pub(super) fn records_runs(root: &Path, id: &str) -> bool {
    manifest(root, id).is_ok_and(|(_, _, m)| {
        m.extension.write.iter().any(|name| name == "start_run")
            && m.extension.write.iter().any(|name| name == "append_run")
    })
}

impl Package {
    pub fn load(root: &Path, id: &str) -> Result<Self> {
        let (dir, raw, manifest) = manifest(root, id)?;
        let def = manifest.extension;
        ensure!(
            def.hint.as_deref().is_none_or(|s| valid_text(s, 720)),
            "入口提示不能超过 720 个字节，须为非空单行文字"
        );
        ensure!(
            manifest.name == id
                && matches!(def.api,1|2)
                && valid_text(&manifest.title, 128)
                && valid_text(&manifest.version, 48),
            "扩展名称须与文件夹一致，使用 API 1 或 2 并填写名称和版本"
        );
        ensure!(
            (1..=24).contains(&def.modules.len())
                && def.modules.contains(&def.module)
                && (1..=24).contains(&def.assets.len())
                && def.assets.contains(&def.guide)
                && def.assets.contains(&manifest.entry)
                && def.guide.ends_with(".md")
                && manifest.entry.ends_with(".html"),
            "须列明入口模块、说明和静态入口"
        );
        ensure!(
            (1..=32).contains(&def.actions.len()),
            "操作数量须为 1 到 32"
        );
        let mut seen = BTreeSet::new();
        for a in &def.actions {
            ensure!(a.keywords.len()<=16 && a.keywords.iter().all(|v|valid_text(v,128)) &&
                a.capability.as_ref().is_none_or(|v|v.dependencies.len()<=16 && serde_json::to_vec(v).is_ok_and(|data|data.len()<=8192)),
                "能力说明或关键词过长");
            ensure!(
                identifier(&a.name) && seen.insert(&a.name) && valid_text(&a.description, 768),
                "扩展操作名重复、无效或缺少说明"
            );
        }
        if let Some(view) = &def.view {
            ensure!(
                def.actions.iter().any(|a| a.name == *view && !a.write),
                "视图必须是只读操作"
            );
        }
        seen.clear();
        for (write, methods) in [(false, &def.read), (true, &def.write)] {
            for name in methods {
                ensure!(
                    method_write(name) == Some(write) && seen.insert(name),
                    "未开放的权限、重复名称或读写类型不符"
                );
            }
        }

        super::contract::validate(id,&def)?;
        let mut modules = BTreeMap::new();
        let mut assets = BTreeMap::new();
        let mut names = BTreeSet::new();
        let mut size = raw.len();
        let mut hash = Sha256::new();
        let mut part = |s: &[u8]| {
            hash.update((s.len() as u64).to_le_bytes());
            hash.update(s);
        };
        part(b"workbench-extension-api-v1");
        part(dir.as_os_str().as_encoded_bytes());
        part(format!("{:?}", fs::metadata(&dir)?.created().ok()).as_bytes());
        part(raw.as_bytes());
        for (module, files) in [(true, &def.modules), (false, &def.assets)] {
            for file in files {
                ensure!(
                    file_name(file)
                        && names.insert(file.to_lowercase())
                        && if module {
                            file.ends_with(".mjs")
                        } else {
                            [".html", ".md", ".json", ".txt", ".css"]
                                .iter()
                                .any(|ext| file.ends_with(ext))
                        },
                    "只接受同目录、无重名的声明模块和文本资料"
                );
                let content = read_text(&dir, file, FILE_MAX)?;
                size += content.len();
                ensure!(size <= TOTAL_MAX, "扩展总大小超过 2 MiB");
                part(file.as_bytes());
                part(content.as_bytes());
                if module {
                    modules.insert(file.clone(), content);
                } else {
                    assets.insert(file.clone(), content);
                }
            }
        }
        let guide = &assets[&def.guide];
        ensure!(
            !guide.trim().is_empty() && guide.len() <= 64 * 1024,
            "扩展说明须为非空、至多 64 KiB 的文本"
        );
        Ok(Self {
            id: id.to_string(),
            title: manifest.title,
            version: manifest.version,
            fingerprint: format!("{:x}", hash.finalize()),
            definition: def,
            modules,
            assets,
        })
    }

    pub fn guide(&self) -> &str {
        &self.assets[&self.definition.guide]
    }

    pub fn preview(&self, db: &Path) -> Result<Preview> {
        let saved = approval(db, &self.id)?;
        let enabled = saved.as_deref() == Some(&self.fingerprint);
        Ok(Preview {
            api:self.definition.api,
            storage_version:self.definition.storage_version,
            imports:self.definition.imports.clone(),
            controls:self.definition.controls.clone(),
            id: self.id.clone(),
            title: self.title.clone(),
            version: self.version.clone(),
            enabled,
            settings: self.definition.settings,
            changed: saved.is_some() && !enabled,
            fingerprint: self.fingerprint.clone(),
            guide: self.guide().to_string(),
            hint: self.definition.hint.clone(),
            read: self.definition.read.clone(),
            write: self.definition.write.clone(),
            actions: self.definition.actions.clone(),
        })
    }
}

// Per-database local consent is outside settings, plugin contents, workspace
// sync and managed backup roots. An MCP tool cannot write these files.
pub(crate) fn grant_dir(db: &Path) -> Result<PathBuf> {
    let db = db.canonicalize()?;
    let mut name = db.into_os_string();
    name.push(".plugin-consent");
    let dir = PathBuf::from(name);
    ensure!(!is_link(&dir), "授权目录不可用");
    Ok(dir)
}

pub(crate) fn grant_path(db: &Path, id: &str) -> Result<PathBuf> {
    ensure!(identifier(id), "扩展标识无效");
    let path = grant_dir(db)?.join(format!("approved-{id}"));
    ensure!(!is_link(&path), "授权记录不可用");
    Ok(path)
}

pub(super) fn approved_ids(db: &Path) -> Result<Vec<String>> {
    let parent = grant_dir(db)?;
    if !parent.try_exists()? {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(parent)? {
        let file = entry?.file_name();
        if let Some(id) = file
            .to_str()
            .and_then(|name| name.strip_prefix("approved-"))
            .filter(|id| identifier(id))
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    Ok(ids)
}

pub(super) fn approval(db: &Path, id: &str) -> Result<Option<String>> {
    let path = grant_path(db, id)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_file(), "扩展授权不是普通文件");
    let mut saved = String::new();
    fs::File::open(path)?.take(65).read_to_string(&mut saved)?;
    Ok(Some(saved))
}

pub(crate) fn inspect(conn: &Connection, db: &Path, id: &str) -> Result<Preview> {
    Package::load(&plugins::plugins_root(conn), id)?.preview(db)
}

// Called only by the trusted desktop command, after the user reviewed the
// fingerprint. Disable works even after removal or a broken update.
pub(crate) fn set_enabled(
    conn: &Connection,
    db: &Path,
    id: &str,
    expected: &str,
    enabled: bool,
) -> Result<()> {
    let path = grant_path(db, id)?;
    if !enabled {
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    let package = Package::load(&plugins::plugins_root(conn), id)?;
    ensure!(
        package.fingerprint == expected,
        "扩展已变化，请重新查看权限与说明"
    );
    let parent = path.parent().context("扩展授权目录无效")?;
    if !parent.try_exists()? {
        fs::create_dir(parent)?;
    }
    ensure!(!is_link(parent), "授权目录不可用");
    if path.try_exists()? {
        fs::remove_file(&path)?;
    }
    let mut f = fs::File::create_new(path)?;
    f.write_all(package.fingerprint.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

pub(super) fn enabled(conn: &Connection, db: &Path, id: &str) -> Result<Package> {
    let fingerprint = approval(db, id)?.ok_or_else(|| validation("此扩展未在本机启用"))?;
    let package = Package::load(&plugins::plugins_root(conn), id)
        .map_err(|_| validation("扩展已移走或内容无效，请在工作台核对"))?;
    if fingerprint != package.fingerprint {
        return Err(validation("扩展内容已变，请在工作台重新核对并启用"));
    }
    Ok(package)
}
