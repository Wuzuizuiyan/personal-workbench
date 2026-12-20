//! The sample is intentionally a plain project counter. No packaged extension
//! is read at compile time; permission files and data live in a fresh temp dir.
use super::*;
use crate::{db, domain::settings};
use std::fs;
use tempfile::TempDir;

const SOURCE: &str = r#"
import {label} from './label.mjs';
export async function invoke(port,assets,op,p) {
  if(op==='view')return '<p>'+label+': '+(await port.call('list_projects',{})).items.length+'</p>';
  if(op==='count')return {label, guide:assets['guide.md'],value:p.value,hash:workbenchSHA256('abc'),
    os:typeof process,fs:typeof require,network:typeof fetch,tauri:typeof __TAURI__};
  if(op==='write')return port.call('create_todo',{title:p.name});
  if(op==='bad')return port.call('create_todo',{title:'must not appear'});
  if(op==='unlisted')return port.call('list_todos',{});
  if(op==='config')return port.read('workbench://status');
  if(op==='loop') {for(let i=0;i<100;i++)await port.call('list_projects',{});}
  if(op==='endless')return new Promise(()=>{});
}
"#;

struct Fixture {
    _temp: TempDir,
    dir: PathBuf,
    host: Local,
    manifest: Value,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("fixture.db");
        let root = temp.path().join("plugins");
        let dir = root.join("counter");
        fs::create_dir_all(&dir).unwrap();
        let conn = db::open_initialized(&db_path).unwrap();
        settings::set(&conn, "plugins.dir", root.to_str().unwrap()).unwrap();
        let output = temp.path().join("exports");
        settings::set(&conn, "export_dir", output.to_str().unwrap()).unwrap();
        settings::set(
            &conn,
            "skills.dir",
            temp.path().join("skills").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(crate::export::markdown::export_root(&conn), output);
        drop(conn);
        let acts = [
            "count", "bad", "write", "view", "unlisted", "config", "loop", "endless",
        ]
        .map(|name| {
            json!({
                "name":name,"write":name=="write","description":"Synthetic test operation"
            })
        });
        let manifest = json!({
            "name":"counter","title":"项目计数","entry":"page.html","version":"1.0",
            "extension":{"api":1,"guide":"guide.md","hint":"先查看已核对的说明","module":"main.mjs",
                "modules":["main.mjs","label.mjs"],"assets":["guide.md","page.html"],
                "view":"view","read":["list_projects"],"write":["create_todo"],"actions":acts}
        });
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        fs::write(dir.join("main.mjs"), SOURCE).unwrap();
        fs::write(dir.join("label.mjs"), "export const label='Projects';").unwrap();
        fs::write(dir.join("guide.md"), "Counter guide").unwrap();
        fs::write(dir.join("page.html"), "<p>Static</p>").unwrap();
        let host = Local {
            db_path,
            session_id: None,
        };
        Self {
            _temp: temp,
            dir,
            host,
            manifest,
        }
    }

    fn preview(&self) -> Result<Preview> {
        inspect(&*self.host.access()?, &self.host.db_path, "counter")
    }
    fn set(&self, hash: &str, enabled: bool) -> Result<()> {
        set_enabled(
            &*self.host.access()?,
            &self.host.db_path,
            "counter",
            hash,
            enabled,
        )
    }
    fn authorize_fixture(&self) {
        self.set(&self.preview().unwrap().fingerprint, true)
            .unwrap()
    }
    async fn call(&self, name: &str, write: bool) -> Result<Value> {
        invoke(
            self.host.clone(),
            "counter".to_owned(),
            name.to_owned(),
            json!({"value":"测试","name":"单项"}),
            write,
        )
        .await
    }
    async fn page(&self) -> Result<String> {
        let state = self.preview()?;
        self.page_for(state.enabled.then_some(state.fingerprint))
            .await
    }
    async fn page_for(&self, expected: Option<String>) -> Result<String> {
        let db = self.host.db_path.clone();
        tokio::task::spawn_blocking(move || desktop_entry(db, "counter", expected.as_deref()))
            .await?
    }
}

#[path = "workspace_tests.rs"]
mod workspace_tests;

// Local package integration. Use runtime files from the independent distribution,
// never the user's installed extension or their grants.
#[tokio::test]
#[ignore = "requires a local copy of the optional workflow plugin"]
async fn settings_reach_the_next_external_call() -> Result<()> {
    let f = Fixture::new();
    let version = f.install("workflow")?;
    let db = f.host.db_path.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<_> {
        let panel = configure(db.clone(), "workflow", &version, None, json!({}))?;
        let rev = panel["revision"].as_str().unwrap().to_string();
        let request = json!({"id":"default","values":{"profile":"design"}});
        let changed = configure(db.clone(), "workflow", &version, Some(rev), request)?;
        assert_eq!(changed["panel"]["tabs"][0]["groups"][0]["title"], "策划设计");
        let current = configure(db.clone(), "workflow", &version, None, json!({}))?;
        assert_eq!(current, changed);
        desktop_entry(db, "workflow", Some(&version))
    }).await??;
    assert!(result.contains("工作进展"));
    let fetched = invoke(f.host, "workflow".to_owned(), "list".to_owned(), json!({}), false).await?;
    assert_eq!(fetched, json!([]));
    Ok(())
}

#[tokio::test]
async fn directory_alone_is_inert_and_authorization_is_bound_to_inputs() {
    let f = Fixture::new();
    let initial = f.preview().unwrap();
    assert!(!initial.enabled);
    assert_eq!(f.page().await.unwrap(), "<p>Static</p>");
    assert!(f.call("count", false).await.is_err());
    assert_eq!(catalog(&f.host, None).unwrap()["items"], json!([]));
    fs::write(f.dir.join("guide.md"), "Changed guide").unwrap();
    assert!(f.set(&initial.fingerprint, true).is_err());
    f.authorize_fixture();
    let result = f.call("count", false).await.unwrap();
    assert_eq!(result["label"], "Projects");
    assert_eq!(result["value"], "测试");
    assert_eq!(result["guide"], "Changed guide");
    assert_eq!(
        result["hash"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    for name in ["os", "network", "fs", "tauri"] {
        assert_eq!(result[name], "undefined");
    }
    assert!(f.page().await.unwrap().starts_with("<p>Projects: "));
    assert_eq!(f.page_for(None).await.unwrap(), "<p>Static</p>");
    assert!(f.page_for(Some(initial.fingerprint)).await.is_err());
    let db = &f.host.db_path;
    let c = f.host.access().unwrap();
    assert!(index(&c, db).contains("workbench://plugin/counter"));
    assert!(guide(&c, db, "counter").unwrap().contains("Changed guide"));
    assert_eq!(
        catalog(&f.host, None).unwrap()["items"][0]["plugin_id"],
        "counter"
    );
    assert!(catalog(&f.host, None).unwrap()["items"][0]
        .get("guide")
        .is_none());
    assert_eq!(
        catalog(&f.host, Some("counter")).unwrap()["items"][0]["guide"],
        "Changed guide"
    );
    drop(c);
    for name in [
        "label.mjs",
        "page.html",
        "guide.md",
        "main.mjs",
        "manifest.json",
    ] {
        let path = f.dir.join(name);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{text}\n")).unwrap();
        assert!(f.preview().unwrap().changed);
        assert!(f.call("count", false).await.is_err());
        assert_eq!(catalog(&f.host, None).unwrap()["items"], json!([]));
        f.authorize_fixture();
    }
    f.set("", false).unwrap();
    assert!(f.call("write", true).await.is_err());
    assert_eq!(catalog(&f.host, None).unwrap()["items"], json!([]));
    assert!(f.page().await.unwrap().contains("Static"));
}

#[tokio::test]
async fn undeclared_capabilities_and_wrong_modes_are_rejected() {
    let f = Fixture::new();
    f.authorize_fixture();
    for (name, write) in [
        ("write", false),
        ("count", true),
        ("missing", true),
        ("bad", false),
        ("unlisted", false),
        ("config", false),
        ("loop", false),
        ("endless", false),
    ] {
        assert!(f.call(name, write).await.is_err(), "{name}");
    }
    let api = workbench_mcp::Business {
        host: f.host.clone(),
    };
    let rows = || api.plugin_call("list_todos", json!({"include_backlog":true}), false);
    assert_eq!(rows().await.unwrap()["items"], json!([]));
    let t = f.call("write", true).await.unwrap();
    assert_eq!(t["title"], "单项");
    assert_eq!(
        fs::read_dir(f._temp.path().join("exports/reports"))
            .unwrap()
            .count(),
        5
    );
    assert_eq!(rows().await.unwrap()["items"].as_array().unwrap().len(), 1);
    assert!(api
        .plugin_call("create_todo", json!({"title":"拒绝"}), false)
        .await
        .is_err());
    assert!(api
        .plugin_call("set_setting", json!({}), true)
        .await
        .is_err());
    fs::write(
        f.dir.join("main.mjs"),
        "import 'node:fs'; export function invoke(){return 1}",
    )
    .unwrap();
    f.authorize_fixture();
    assert!(f.call("count", false).await.is_err());
    fs::remove_file(f.dir.join("manifest.json")).unwrap();
    assert_eq!(catalog(&f.host, None).unwrap()["items"], json!([]));
    assert!(f.call("count", false).await.is_err());
    f.set("", false).unwrap();
}

#[test]
fn rejects_unlisted_paths_and_prohibited_capabilities() {
    let f = Fixture::new();
    for (field, bad) in [
        ("api", json!(5)),
        ("hint", json!("一行\n第二行")),
        ("hint", json!("a".repeat(721))),
        ("read", json!(["set_setting"])),
        ("write", json!(["list_todos"])),
        ("read", json!(["create_todo"])),
        ("read", json!(["plugin_action"])),
        ("view", json!("write")),
        ("assets", json!(["page.html", "../guide.md"])),
        ("modules", json!(["main.mjs", "..\\test.mjs"])),
        ("modules", json!(["main.mjs", "main.mjs"])),
        ("modules", json!(["main.mjs", "main.mjs:stream"])),
        ("assets", json!(["page.html", "guide.md", "CON.txt"])),
    ] {
        let mut m = f.manifest.clone();
        m["extension"][field] = bad;
        fs::write(f.dir.join("manifest.json"), m.to_string()).unwrap();
        assert!(f.preview().is_err(), "{field}");
    }
    for name in [
        "..",
        "A",
        "../counter",
        "a\\counter",
        "con",
        "",
        ":",
        "a%2fb",
    ] {
        assert!(!package::identifier(name));
    }
}

#[tokio::test]
async fn busy_page_is_interrupted_and_can_be_revoked() {
    let f = Fixture::new();
    fs::write(
        f.dir.join("main.mjs"),
        "export function invoke(){while(true){}}",
    )
    .unwrap();
    f.authorize_fixture();
    assert!(f.page().await.is_err());
    f.set("", false).unwrap();
    assert_eq!(f.page().await.unwrap(), "<p>Static</p>");
}

#[tokio::test]
async fn connected_client_sees_current_grants_without_changing_business_json() {
    use crate::mcp::{
        tests::{rpc, start, stop},
        WorkbenchMcp,
    };
    let f = Fixture::new();
    let (mut io, handle) = start(WorkbenchMcp::new(f.host.db_path.clone(), None)).await;
    let mut id = 1;
    let mut next = || {
        id += 1;
        id
    };
    for stage in ["initial", "enabled", "revoked"] {
        if stage == "enabled" {
            f.authorize_fixture();
        } else if stage == "revoked" {
            f.set("", false).unwrap();
        }
        let enabled = stage == "enabled";
        let catalog = rpc(
            &mut io,
            next(),
            "tools/call",
            json!({"name":"list_plugin_extensions","arguments":{}}),
        )
        .await;
        let items = catalog["structuredContent"]["result"]["items"]
            .as_array()
            .unwrap();
        assert_eq!(items.len(), usize::from(enabled));
        let index = rpc(
            &mut io,
            next(),
            "resources/read",
            json!({"uri":"workbench://status"}),
        )
        .await;
        assert_eq!(
            index["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("workbench://plugin/counter"),
            enabled
        );
        let day = rpc(
            &mut io,
            next(),
            "tools/call",
            json!({"name":"get_day","arguments":{"date":"2026-01-01"}}),
        )
        .await;
        let blocks = day["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 1 + usize::from(enabled));
        let business: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(day["structuredContent"], business);
        if enabled {
            assert!(blocks[1]["resource"]["text"]
                .as_str()
                .unwrap()
                .contains("先查看已核对的说明"));
            let value = rpc(
                &mut io,
                next(),
                "tools/call",
                json!({"name":"plugin_query","arguments":{
                    "plugin_id":"counter","action":"count","params":{"value":"跨会话"}
                }}),
            )
            .await;
            assert_eq!(value["structuredContent"]["result"]["value"], "跨会话");
        }
    }
    stop(io, handle).await;
}
