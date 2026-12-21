//! P2 插件加载器（产品文档 §6.5）：本地插件目录扫描 + 清单解析 + 入口内容只读。
//!
//! 形态（hello-world 最小口径）：
//! - 插件 = `plugins 根目录/{id}/manifest.json` + 入口 HTML；目录名即插件 id。
//! - 清单 v1 字段：`name` / `title`（侧栏与顶栏标题）/ `entry`（入口 HTML，相对插件目录）
//!   必填；`version` / `description` 可选。
//! - 存储决策同 skills.rs：目录扫描即索引，不建表不迁移；清单非法的插件不丢出列表，
//!   以 `error` 字段带回原因（前端不进导航，便于排错）。
//! - 安全口径：仅本地文件，无远程加载；`entry` 拒绝绝对路径与 `..` 穿越，
//!   `read_entry` 二次 canonicalize 校验仍在插件目录内，内容 512KB 上限 + UTF-8 校验。
//!   渲染隔离在前端：入口 HTML 注入 `sandbox` iframe（srcdoc，不透明源）。

use rusqlite::Connection;
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};

use super::model::PluginInfo;

/// 入口文件读取上限（hello-world 口径：插件视图是静态 HTML，远超此值即异常）
const ENTRY_MAX_BYTES: u64 = 512 * 1024;

/// 预置 demo 插件（hello-world）：源文件在仓库根 `plugins/hello-world/`，
/// `include_str!` 编译期嵌入——与 skills 种子同一取舍：插件源文件保持唯一事实源，
/// 缺失即编译失败（响亮失败），构建期耦合仓库布局可接受（发布只从仓库构建）。
const DEMO_DIR: &str = "hello-world";
const DEMO_FILES: &[(&str, &str)] = &[
    (
        "manifest.json",
        include_str!("../../../../plugins/hello-world/manifest.json"),
    ),
    (
        "index.html",
        include_str!("../../../../plugins/hello-world/index.html"),
    ),
];

/// 默认根：统一数据根（`db::data_root`——`WORKBENCH_DATA_DIR` 可覆盖，测试首启前隔离；
/// 未设置时 = 平台文档目录，行为不变）。相对路径绝不按进程 CWD 解析
/// （MCP 进程被 agent 拉起时 CWD 不可控）。
fn default_root() -> PathBuf {
    crate::db::data_root()
}

/// 插件目录：settings `plugins.dir` 可覆盖——相对路径按默认根（文档目录）解析；
/// 默认 `文档/个人工作台/plugins`（与 `skills_root` / `export_root` 同一模式）。
pub fn plugins_root(conn: &Connection) -> PathBuf {
    if let Ok(Some(dir)) = super::settings::get(conn, "plugins.dir") {
        let dir = dir.trim();
        if !dir.is_empty() {
            let p = PathBuf::from(dir);
            return if p.is_absolute() { p } else { default_root().join(p) };
        }
    }
    default_root().join("个人工作台").join("plugins")
}

/// GUI「打开插件目录」的唯一路径来源（2026-10-21）：与 `plugins_root` 同源解析
/// （settings + 统一数据根），再 canonicalize 校验为**已存在的目录**；不接受任意路径。
/// 返回规范化后的实际根，供命令层交给系统 shell 打开。
pub fn open_root(conn: &Connection) -> anyhow::Result<PathBuf> {
    let root = plugins_root(conn);
    if !root.is_dir() {
        return Err(super::validation(format!(
            "插件目录不存在：{}（首次启动或手动创建后再打开）",
            root.display()
        )));
    }
    Ok(root.canonicalize().map_err(|e| {
        anyhow::anyhow!("插件目录不可解析 {}: {e}", root.display())
    })?)
}

/// 清单 v1（`plugins/{id}/manifest.json`）
#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    name: String,
    title: String,
    entry: String,
    #[serde(default = "default_version")]
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    extension: Option<serde_json::Value>,
}

fn default_version() -> String {
    "0.0.0".into()
}

/// 清单校验：name/title/entry 非空；entry 必须是不含 `..` 的相对路径
/// （组件只允许 Normal，拒绝根 / 盘符 / 上级 / 当前目录记号）。
fn validate(m: &Manifest) -> Result<(), String> {
    if m.name.trim().is_empty() {
        return Err("manifest.name 为空".into());
    }
    if m.title.trim().is_empty() {
        return Err("manifest.title 为空".into());
    }
    if m.entry.trim().is_empty() {
        return Err("manifest.entry 为空".into());
    }
    let p = Path::new(m.entry.trim());
    // 同一清单可跨系统复制。Linux 也拒绝盘符和 Windows 风格的越界路径。
    if m.entry.contains(':') || m.entry.trim().starts_with('\\')
        || m.entry.split(['/', '\\']).any(|part| part == "..")
        || !p.components().all(|c| matches!(c, Component::Normal(_))) || p.components().count() == 0 {
        return Err(format!("manifest.entry 非法（须为插件目录内的相对路径）: {}", m.entry));
    }
    Ok(())
}

/// 扫描一个插件目录：读 manifest.json + 校验，任何失败收敛为 `PluginInfo.error`
/// （单个坏插件不让整张清单陪葬，同 skills 索引 C1 口径）。
fn scan_dir(root: &Path, id: &str) -> PluginInfo {
    let dir = root.join(id);
    let mut info = PluginInfo {
        id: id.into(),
        name: id.into(),
        version: String::new(),
        title: id.into(),
        entry: String::new(),
        description: String::new(),
        dir: dir.to_string_lossy().to_string(),
        has_extension: false,
        error: None,
    };
    let fail = |mut i: PluginInfo, msg: String| {
        i.error = Some(msg);
        i
    };
    let manifest_path = dir.join("manifest.json");
    // Discovery runs before an optional extension has its stricter caps.
    // Don't load an unbounded file into every catalog refresh.
    let mut src = String::new();
    if !manifest_path.is_file() {
        return fail(info, "manifest.json 不存在或不是普通文件".into());
    }
    match std::fs::File::open(&manifest_path).and_then(|file| {
        use std::io::Read;
        file.take(ENTRY_MAX_BYTES + 1).read_to_string(&mut src)
    }) {
        Ok(n) if n as u64 > ENTRY_MAX_BYTES => {
            return fail(info, "manifest.json 超过 512 KiB".into());
        }
        Ok(_) => {}
        Err(e) => return fail(info, format!("manifest.json 不可读: {e}")),
    }
    let m: Manifest = match serde_json::from_str(&src) {
        Ok(m) => m,
        Err(e) => return fail(info, format!("manifest.json 解析失败: {e}")),
    };
    if let Err(msg) = validate(&m) {
        return fail(info, msg);
    }
    if !dir.join(m.entry.trim()).is_file() {
        return fail(info, format!("入口文件不存在: {}", m.entry.trim()));
    }
    info.has_extension = m.extension.is_some();
    info.name = m.name.trim().to_string();
    info.title = m.title.trim().to_string();
    info.entry = m.entry.trim().to_string();
    info.version = m.version.trim().to_string();
    info.description = m.description.trim().to_string();
    info
}

/// 目录扫描 = 插件索引（不建表）：plugins 根目录下一层非隐藏子目录即候选插件。
/// 目录不存在（未种子 / 用户未用）不是错误——返回空列表。按 id 字典序稳定输出。
pub fn list(conn: &Connection) -> anyhow::Result<Vec<PluginInfo>> {
    let root = plugins_root(conn);
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&root)? {
        let path = entry?.path();
        if !path.is_dir() {
            continue;
        }
        let Some(id) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if id.starts_with('.') {
            continue; // 隐藏目录
        }
        out.push(scan_dir(&root, id));
    }
    out.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()));
    Ok(out)
}

/// 读取插件入口 HTML（只读）。id 必须命中本次扫描结果（不接受任意路径），
/// 且入口经 canonicalize 二次校验仍在该插件目录内（清单组件校验之外的兜底）。
pub fn read_entry(conn: &Connection, id: &str) -> anyhow::Result<String> {
    let p = list(conn)?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| super::validation(format!("未知插件: {id}")))?;
    if let Some(e) = &p.error {
        return Err(super::validation(format!("插件 {id} 清单非法：{e}")));
    }
    let dir = PathBuf::from(&p.dir);
    let canon_dir = dir
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("插件目录不可解析 {}: {e}", dir.display()))?;
    let canon_entry = dir
        .join(&p.entry)
        .canonicalize()
        .map_err(|e| anyhow::anyhow!("插件入口不可解析 {}/{}: {e}", p.dir, p.entry))?;
    if !canon_entry.starts_with(&canon_dir) {
        return Err(super::validation(format!("插件 {id} 入口越出插件目录")));
    }
    let f = std::fs::File::open(&canon_entry)?;
    let mut limited = std::io::Read::take(f, ENTRY_MAX_BYTES + 1);
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut limited, &mut buf)?;
    if buf.len() as u64 > ENTRY_MAX_BYTES {
        return Err(super::validation(format!(
            "插件 {id} 入口超过 {}KB 上限",
            ENTRY_MAX_BYTES / 1024
        )));
    }
    String::from_utf8(buf).map_err(|_| super::validation(format!("插件 {id} 入口不是有效 UTF-8")))
}

/// demo 插件种子（对齐 skills「补齐缺失、永不覆盖」语义，`create_new` 命中
/// AlreadyExists 即跳过）：hello-world 落到插件目录，作为加载器自检与验收信号。
/// 返回本次写入的文件数；写坏的半截文件删除以便下次补齐。
pub fn ensure_seeded(conn: &Connection) -> anyhow::Result<usize> {
    let dir = plugins_root(conn).join(DEMO_DIR);
    std::fs::create_dir_all(&dir)?;
    let mut written = 0usize;
    for (name, content) in DEMO_FILES {
        let path = dir.join(name);
        match std::fs::OpenOptions::new().create_new(true).write(true).open(&path) {
            Ok(mut f) => {
                use std::io::Write;
                if let Err(e) = f.write_all(content.as_bytes()) {
                    eprintln!("[plugins] demo 种子写入失败 {}: {e}", path.display());
                    drop(f);
                    let _ = std::fs::remove_file(&path); // 半截文件删掉，下次首启重新补齐
                    continue;
                }
                written += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!("[plugins] demo 种子创建失败 {}: {e}", path.display());
                continue;
            }
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 临时插件目录 + settings 覆盖（不碰开发机真实文档目录）
    fn setup() -> (Connection, TempDir) {
        let conn = crate::db::test_conn();
        let tmp = TempDir::new().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('plugins.dir', ?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        (conn, tmp)
    }

    fn write_plugin(root: &Path, id: &str, manifest: &str, entry: Option<&str>) {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest).unwrap();
        if let Some(html) = entry {
            std::fs::write(dir.join("index.html"), html).unwrap();
        }
    }

    const GOOD_MANIFEST: &str = r#"{
        "name": "hello-world", "version": "0.1.0",
        "title": "Hello World", "entry": "index.html", "description": "demo"
    }"#;

    /// 发现与解析：合法插件进列表（字段齐备、error 为空）；缺 manifest 的目录、
    /// 隐藏目录、普通文件不进；清单坏 JSON / 校验失败 / 入口缺失以 error 带回不丢
    #[test]
    fn list_discovers_and_isolates_bad_plugins() {
        let (conn, tmp) = setup();
        let root = tmp.path();
        write_plugin(root, "hello-world", GOOD_MANIFEST, Some("<p>hi</p>"));
        write_plugin(root, "broken-json", "{ not json", None);
        write_plugin(root, "no-entry", GOOD_MANIFEST, None); // 入口文件缺失
        std::fs::create_dir_all(root.join("empty-dir")).unwrap(); // 无 manifest
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("regular.txt"), "不是插件").unwrap();

        let list = list(&conn).unwrap();
        assert_eq!(list.len(), 4, "隐藏目录与普通文件不进列表: {list:?}");
        let good = list.iter().find(|p| p.id == "hello-world").unwrap();
        assert_eq!(good.error, None);
        assert_eq!(good.name, "hello-world");
        assert_eq!(good.title, "Hello World");
        assert_eq!(good.version, "0.1.0");
        assert_eq!(good.entry, "index.html");
        assert_eq!(good.description, "demo");
        assert!(list.iter().find(|p| p.id == "broken-json").unwrap().error.is_some());
        assert!(list.iter().find(|p| p.id == "no-entry").unwrap().error.is_some());
        assert!(list.iter().find(|p| p.id == "empty-dir").unwrap().error.is_some());
        // 排序稳定：按 id 小写字典序
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["broken-json", "empty-dir", "hello-world", "no-entry"]);
    }

    /// 清单校验：必填字段空 / entry 绝对路径 / `..` 穿越都被拒（error 带回）
    #[test]
    fn manifest_validation() {
        let (conn, tmp) = setup();
        let root = tmp.path();
        write_plugin(root, "large", &" ".repeat(ENTRY_MAX_BYTES as usize + 1), None);
        assert!(scan_dir(root, "large").error.unwrap().contains("512 KiB"));
        write_plugin(root, "no-title", r#"{"name":"x","entry":"index.html"}"#, None);
        write_plugin(root, "dotdot", r#"{"name":"x","title":"X","entry":"../evil.html"}"#, None);
        write_plugin(root, "abs", r#"{"name":"x","title":"X","entry":"C:/evil.html"}"#, None);
        write_plugin(root, "mixed", r#"{"name":"x","title":"X","entry":"sub/..\\\\evil.html"}"#, None);
        let list = list(&conn).unwrap();
        assert!(list.iter().find(|p| p.id == "mixed").unwrap().error.as_deref().unwrap().contains("相对路径"));
        for id in ["no-title", "dotdot", "abs"] {
            let p = list.iter().find(|p| p.id == id).unwrap();
            assert!(p.error.is_some(), "{id} 应校验失败");
        }
        // title 缺失字段本身即 JSON 反序列化失败（无 default），也是 error 带回
        let p = list.iter().find(|p| p.id == "no-title").unwrap();
        assert!(p.error.as_deref().unwrap().contains("解析失败"), "{:?}", p.error);
        assert!(list.iter().find(|p| p.id == "dotdot").unwrap().error.as_deref().unwrap().contains("相对路径"));
        assert!(list.iter().find(|p| p.id == "abs").unwrap().error.as_deref().unwrap().contains("相对路径"));
    }

    /// 入口读取：往返一致；未知插件 / 清单非法插件为校验类错误
    #[test]
    fn read_entry_roundtrip_and_errors() {
        let (conn, tmp) = setup();
        write_plugin(tmp.path(), "hello-world", GOOD_MANIFEST, Some("<p>你好</p>"));
        write_plugin(tmp.path(), "broken", "{ not json", None);

        assert_eq!(read_entry(&conn, "hello-world").unwrap(), "<p>你好</p>");
        let e = read_entry(&conn, "no-such").unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");
        assert!(e.to_string().contains("未知插件"), "{e}");
        let e = read_entry(&conn, "broken").unwrap_err();
        assert!(e.to_string().contains("清单非法"), "{e}");
    }

    /// 子目录入口（entry 允许 plugins/{id}/web/index.html 形态，仍限目录内）
    #[test]
    fn read_entry_allows_subdir_within_plugin() {
        let (conn, tmp) = setup();
        let dir = tmp.path().join("nested");
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"name":"nested","title":"N","entry":"web/index.html"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("web/index.html"), "<p>nested</p>").unwrap();
        assert_eq!(read_entry(&conn, "nested").unwrap(), "<p>nested</p>");
    }

    /// demo 种子：缺目录写入 2 个文件；已有文件不覆盖；缺哪个补哪个
    #[test]
    fn seed_fills_missing_and_never_overwrites() {
        let (conn, tmp) = setup();
        assert_eq!(ensure_seeded(&conn).unwrap(), DEMO_FILES.len());
        for (name, _) in DEMO_FILES {
            assert!(tmp.path().join(DEMO_DIR).join(name).exists());
        }
        assert_eq!(ensure_seeded(&conn).unwrap(), 0); // 幂等
        // 种子落下的插件即刻可发现、可读取（验收链路闭环）
        let p = list(&conn).unwrap().into_iter().find(|p| p.id == DEMO_DIR).unwrap();
        assert_eq!(p.error, None);
        assert_eq!(p.title, "Hello World");
        assert!(read_entry(&conn, DEMO_DIR).unwrap().contains("Hello"));
        // 用户改过的文件不被覆盖
        let mpath = tmp.path().join(DEMO_DIR).join("manifest.json");
        std::fs::write(&mpath, "用户改过的内容").unwrap();
        std::fs::remove_file(tmp.path().join(DEMO_DIR).join("index.html")).unwrap();
        assert_eq!(ensure_seeded(&conn).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&mpath).unwrap(), "用户改过的内容");
    }

    /// GUI「打开插件目录」：只返回解析后的实际根并 canonicalize；目录不存在为校验类错误
    #[test]
    fn open_root_uses_resolved_existing_dir_only() {
        let (conn, tmp) = setup();
        // 目录尚不存在 → 校验类错误（不创建、不打开任意路径）
        let missing = tmp.path().join("not-created-yet");
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('plugins.dir', ?1)",
            [missing.display().to_string()],
        )
        .unwrap();
        let e = open_root(&conn).unwrap_err();
        assert!(e.downcast_ref::<super::super::ValidationError>().is_some(), "{e}");
        assert!(e.to_string().contains("插件目录不存在"), "{e}");
        // 创建后返回 canonicalize 后的实际根
        std::fs::create_dir_all(&missing).unwrap();
        let got = open_root(&conn).unwrap();
        assert_eq!(got, missing.canonicalize().unwrap());
        // 不接受任意路径：解析源仍是 settings（换 settings 才换根）
        let other = tempfile::TempDir::new().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('plugins.dir', ?1)",
            [other.path().display().to_string()],
        )
        .unwrap();
        assert_eq!(open_root(&conn).unwrap(), other.path().canonicalize().unwrap());
    }

    /// 相对 plugins.dir 按默认根（文档目录）解析而非进程 CWD；绝对路径原样生效
    #[test]
    fn relative_plugins_dir_resolves_against_default_root() {
        let conn = crate::db::test_conn();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('plugins.dir', 'wb-plugins-rel')",
            [],
        )
        .unwrap();
        let got = plugins_root(&conn);
        assert!(got.is_absolute(), "相对路径不得按 CWD 原样返回: {}", got.display());
        assert!(got.ends_with("wb-plugins-rel"), "{}", got.display());
        assert!(
            got.starts_with(crate::db::data_root()),
            "应相对统一数据根解析: {}",
            got.display()
        );
        let abs = std::env::temp_dir().join("wb-plugins-abs");
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('plugins.dir', ?1)",
            [abs.display().to_string()],
        )
        .unwrap();
        assert_eq!(plugins_root(&conn), abs);
    }
}
