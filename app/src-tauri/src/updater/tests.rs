use super::*;
use download::{checksum, store};
use reqwest::{Response, Url};
use serde_json::{json, Value};
use std::fs;
use tempfile::tempdir;

const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const BASE: &str = "http://127.0.0.1:12345";

fn source() -> Source {
    Source::local(BASE).unwrap()
}
fn response(status: u16, body: impl Into<String>) -> Response {
    tauri::http::Response::builder()
        .status(status)
        .body(body.into())
        .unwrap()
        .into()
}
fn fixture() -> Status {
    Status {
        prepared_updates: vec![],
        auto_check: true,
        last_checked_at: None,
        last_error: None,
        platform: "windows".into(),
        source: source().api.to_string(),
        current_version: DESKTOP.into(),
        desktop_update: None,
        plugin_updates: vec![],
        enabled_plugins: [("workflow", "2.7.0"), ("retrospective", "1.1.3")]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
    }
}
fn release(tag: &str, name: &str) -> Value {
    json!({"tag_name":tag,"body":"修订记录","draft":false,"prerelease":false,
        "assets":[{"name":name,"browser_download_url":format!("{BASE}/{tag}/{name}")},
                  {"name":SUMS,"browser_download_url":format!("{BASE}/{tag}/{SUMS}")}]})
}

#[test]
fn numeric_versions_and_channels_are_strict() {
    assert!(version("1.12.0") > version("1.9.99"));
    assert!(version("2.0.0") > version("1.999.999"));
    for tag in [
        "v",
        "v1.2",
        "v01.2.3",
        "v1.0.1.2",
        "v1.0.+1",
        "v2.0.0-beta",
        "v1.2.3+x",
        "v1.2.3\n",
        "other-v1.2.3",
        "workflow-vv1.2.3",
        "v18446744073709551616.0.0",
    ] {
        assert_eq!(channel(tag), None, "{tag}");
    }
    assert_eq!(channel("v9.0.1"), Some((None, "9.0.1")));
    for id in ["workflow", "retrospective", "library"] {
        let tag = format!("{id}-v1.2.3");
        assert_eq!(channel(&tag), Some((Some(id), "1.2.3")));
    }
}

#[test]
fn throttle_switch_and_internal_keys() {
    let c = db::test_conn();
    assert!(due(&c, 1000).unwrap());
    for key in [LAST, CACHE, ETAG] {
        assert!(settings::set(&c, key, "unsafe").is_err());
        assert!(settings::get_mcp(&c, key).is_err());
    }
    settings::set_internal(&c, LAST, "100").unwrap();
    assert!(!due(&c, 99).unwrap());
    assert!(!due(&c, 86499).unwrap());
    assert!(due(&c, 86500).unwrap());
    settings::set(&c, AUTO, "false").unwrap();
    assert!(!due(&c, 99999).unwrap());
    assert!(settings::set(&c, AUTO, "sometimes").is_err());
    assert!(settings::get_mcp(&c, AUTO).is_err());
}

#[tokio::test]
async fn select_highest_per_platform_only_with_matching_assets_and_sums() {
    let mut state = fixture();
    let mut draft = release("v8.0.0", "draft.exe");
    draft["draft"] = json!(true);
    let mut pre = release("v9.0.0", "pre.exe");
    pre["prerelease"] = json!(true);
    let mut missing = release("v7.0.0", "missing.exe");
    missing["assets"].as_array_mut().unwrap().pop();
    let input = json!([
        draft,
        pre,
        missing,
        release("v1.10.0", "installer.exe"),
        release("v1.9.9", "old.exe"),
        release("v2.0.0", "workbench-2.0.0-amd64.deb"),
        release("workflow-v5.0.0", "malformed.exe"),
        release("retrospective-v6.0.0", "workflow-6.0.0.zip"),
        release("v6.0.0", "../bad.exe")
    ]);
    releases::apply(&source(), &mut state, "", response(200, input.to_string()))
        .await
        .unwrap();
    assert_eq!(state.find(None).unwrap().file_name, "installer.exe");
    assert!(state.plugin_updates.is_empty());
    state.platform = "linux".into();
    releases::apply(&source(), &mut state, "", response(200, input.to_string()))
        .await
        .unwrap();
    assert_eq!(state.find(None).unwrap().version, "2.0.0");
    assert_eq!(state.find(None).unwrap().notes, "修订记录");
}

#[tokio::test]
async fn one_desktop_release_serves_both_platforms_with_one_checksum_list() {
    let win = "workbench-0.9.0-x64-setup.exe";
    let deb = "workbench-0.9.0-amd64.deb";
    let other = "1".repeat(64);
    let sums = format!("{HASH}  {win}\n{other}  {deb}\n");
    let mut row = release("v0.9.0", win);
    row["assets"].as_array_mut().unwrap().push(json!({
        "name":deb,"browser_download_url":format!("{BASE}/v0.9.0/{deb}")
    }));
    let body = json!([row]).to_string();
    for (platform, name, hash) in [("windows", win, HASH), ("linux", deb, other.as_str())] {
        let mut state = fixture();
        state.current_version = "0.8.1".into();
        state.platform = platform.into();
        releases::apply(&source(), &mut state, "", response(200, body.clone()))
            .await
            .unwrap();
        let selected = state.find(None).unwrap();
        assert_eq!(selected.file_name, name);
        assert_eq!(selected.sums_url, format!("{BASE}/v0.9.0/{SUMS}"));
        assert_eq!(checksum(&sums, name).unwrap(), hash);
    }
}

#[tokio::test]
async fn plugins_require_enabled_newer_exact_zip_and_separate_channel() {
    let mut state = fixture();
    let input = json!([
        release("workflow-v2.7.0", "workflow-2.7.0.zip"),
        release("library-v2.0.0", "library-2.0.0.zip"),
        release("retrospective-v1.1.4", "retrospective-1.1.4.zip"),
        release("workflow-v2.8.0", "workflow-2.9.0.zip"),
        release("v0.0.1", "obsolete.exe")
    ]);
    releases::apply(&source(), &mut state, "", response(200, input.to_string()))
        .await
        .unwrap();
    assert_eq!(state.plugin_updates.len(), 1);
    assert_eq!(state.find(Some("retrospective")).unwrap().version, "1.1.4");
    assert!(state.desktop_update.is_none());
    state
        .enabled_plugins
        .insert("library".into(), "1.0.0".into());
    state
        .enabled_plugins
        .insert("workflow".into(), "2.6.0".into());
    releases::apply(&source(), &mut state, "", response(200, input.to_string()))
        .await
        .unwrap();
    assert_eq!(state.plugin_updates.len(), 3);
}

#[tokio::test]
async fn conditional_get_and_304_preserve_body_and_etag() {
    let mut state = fixture();
    let source = source();
    let first = tauri::http::Response::builder()
        .header("etag", "W/\"abc\"")
        .body(json!([release("v1.0.0", "install.exe")]).to_string())
        .unwrap();
    let tag = releases::apply(&source, &mut state, "", first.into())
        .await
        .unwrap();
    let req = source.request(&tag).unwrap().build().unwrap();
    assert_eq!(
        req.url().as_str(),
        format!("{BASE}/repos/Wuzuizuiyan/personal-workbench/releases?per_page=20")
    );
    assert_eq!(req.headers()["if-none-match"], "W/\"abc\"");
    assert!(!req.headers().contains_key("authorization"));
    let before = serde_json::to_value(&state).unwrap();
    let saved = releases::apply(&source, &mut state, &tag, response(304, "not JSON"))
        .await
        .unwrap();
    assert_eq!(tag, saved);
    for code in [304, 403, 500, 200] {
        assert!(
            releases::apply(&source, &mut state, "", response(code, "bad"))
                .await
                .is_err()
        );
    }
    assert_eq!(before, serde_json::to_value(&state).unwrap());
    assert!(
        releases::apply(&source, &mut state, &tag, response(200, "[]"))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(state.desktop_update.is_none());
}

#[test]
fn reject_unsafe_names_and_wrong_origins_even_after_restore() {
    for name in [
        "../escape.exe",
        "a/b.exe",
        r"..\escape.exe",
        r"C:\app.exe",
        "x:alt.exe",
        "..",
        "/tmp/b.deb",
        "-x.deb",
        "x%2Fy.exe",
        "COM1.zip",
        "con.exe",
        "nul.txt",
        "x.exe.",
        "x;rm.deb",
    ] {
        assert!(!releases::valid_name(name), "{name}");
    }
    let real = Source {
        mock: false,
        api: Url::parse("https://api.github.com/").unwrap(),
    };
    let prefix = "https://github.com/Wuzuizuiyan/personal-workbench/releases/download";
    let good = format!("{prefix}/v1.0.0/app.exe");
    assert!(real.asset(&good, "v1.0.0", "app.exe").is_ok());
    for bad in [
        good.replace("https:", "http:"),
        good.replace("github.com", "github.com.evil"),
        good.replace("github.com", "alice@github.com"),
        good.replace("v1.0.0", "v2.0.0"),
        good.replace("Wuzuizuiyan", "other"),
        good.replace("github.com", "github.com:8080"),
    ] {
        assert!(real.asset(&bad, "v1.0.0", "app.exe").is_err());
    }
    assert!(Source::local("http://example.org").is_err());
    assert!(source()
        .asset("http://127.0.0.1:12346/app.exe", "v1.0.0", "app.exe")
        .is_err());
    assert!(source().asset(&good, "v1.0.0", "app.exe").is_err());
}

#[test]
fn sums_require_exact_name_unique_lowercase_hash() {
    let sums = format!("{HASH}  other.zip\r\n{HASH} *a.zip\r\n");
    assert_eq!(checksum(&sums, "a.zip").unwrap(), HASH);
    assert_eq!(checksum(&sums, "other.zip").unwrap(), HASH);
    for s in [
        format!("{HASH}  path/a.zip"),
        format!("{HASH}  a.zip.bak"),
        format!("{}  a.zip", HASH.to_uppercase()),
        format!("{}  a.zip", &HASH[..63]),
        sums.repeat(2),
        format!("{}  a.zip", "z".repeat(64)),
    ] {
        assert!(checksum(&s, "a.zip").is_err());
    }
}

#[tokio::test]
async fn verify_before_publish_and_clean_on_failure() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let name = "installer.exe";
    let old = root.join(name);
    fs::write(&old, "previous").unwrap();
    for (code, body) in [(200, "abc!"), (200, ""), (206, "ab"), (404, "abc")] {
        let result = store(root, name, HASH, response(code, body)).await;
        assert!(result.is_err());
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&old).unwrap(), "previous");
    }
    assert!(store(root, "../a.exe", HASH, response(200, "abc"))
        .await
        .is_err());
    let file = store(root, name, HASH, response(200, "abc")).await.unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"abc");
    assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
}

#[tokio::test]
async fn saved_status_survives_restart_but_not_revoked_plugin_or_changed_source() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut status = fixture();
    status.platform = std::env::consts::OS.into();
    let data = json!([release("workflow-v2.8.0", "workflow-2.8.0.zip")]);
    releases::apply(&source(), &mut status, "", response(200, data.to_string()))
        .await
        .unwrap();
    assert_eq!(status.plugin_updates.len(), 1);
    {
        let conn = db::open_initialized(&path).unwrap();
        save(&conn, &mut status, "tag", 1000).unwrap();
    }
    let conn = db::connect(&path).unwrap();
    let (mut loaded, etag) = load(&conn, &path, &source()).unwrap();
    assert_eq!(loaded.last_checked_at, Some(1000));
    assert!(
        loaded.enabled_plugins.is_empty() && loaded.plugin_updates.is_empty() && etag.is_empty()
    );
    loaded.last_error = Some("离线".into());
    save(&conn, &mut loaded, "valid", 2000).unwrap();
    let (loaded, etag) = load(&conn, &path, &source()).unwrap();
    assert_eq!(loaded.last_error.as_deref(), Some("离线"));
    assert_eq!(etag, "valid");
    assert!(load(
        &conn,
        &path,
        &Source::local("http://localhost:4567").unwrap()
    )
    .unwrap()
    .1
    .is_empty());
}

#[test]
fn plugin_versions_require_installed_and_unchanged_local_consent() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("consent.db");
    let c = db::open_initialized(&path).unwrap();
    let plugins = dir.path().join("plugins");
    let root = plugins.join("workflow");
    fs::create_dir_all(&root).unwrap();
    settings::set(&c, "plugins.dir", plugins.to_str().unwrap()).unwrap();
    let manifest = json!({
        "name":"workflow","title":"模拟插件","version":"2.7.0","entry":"index.html",
        "extension":{"api":1,"guide":"guide.md","module":"test.mjs",
          "modules":["test.mjs"],"assets":["guide.md","index.html"],
          "read":[],"write":[],"actions":[{"name":"example","description":"只读","write":false}]}
    });
    fs::write(root.join("manifest.json"), manifest.to_string()).unwrap();
    fs::write(root.join("index.html"), "<p>fixture</p>").unwrap();
    fs::write(root.join("guide.md"), "说明").unwrap();
    fs::write(root.join("test.mjs"), "export const fixture=1;").unwrap();
    let inventory = || load(&c, &path, &source()).unwrap().0.enabled_plugins;
    assert!(inventory().is_empty());
    let hash = extensions::inspect(&c, &path, "workflow")
        .unwrap()
        .fingerprint;
    extensions::set_enabled(&c, &path, "workflow", &hash, true).unwrap();
    assert_eq!(inventory()["workflow"], "2.7.0");
    fs::write(root.join("test.mjs"), "export const fixture=2;").unwrap();
    assert!(inventory().is_empty());
    extensions::set_enabled(&c, &path, "workflow", &hash, false).unwrap();
    fs::write(root.join("test.mjs"), "export const fixture=1;").unwrap();
    assert!(inventory().is_empty());
}

#[tokio::test]
async fn cache_never_authorizes_a_different_version_or_target() {
    let mut state = fixture();
    let input = json!([release("v1.0.0", "installer.exe")]);
    releases::apply(&source(), &mut state, "", response(200, input.to_string()))
        .await
        .unwrap();
    let p = state.desktop_update.as_mut().unwrap();
    assert!(p.validate(&source(), None, DESKTOP, "windows").is_ok());
    assert!(p.validate(&source(), None, "1.0.0", "windows").is_err());
    assert!(p
        .validate(&source(), Some("workflow"), DESKTOP, "windows")
        .is_err());
    assert!(p.validate(&source(), None, DESKTOP, "linux").is_err());
    p.sums_url = "http://localhost:12345/SHA256SUMS.txt".into();
    assert!(p.validate(&source(), None, DESKTOP, "windows").is_err());
}

#[tokio::test]
async fn transfer_requires_manifest_before_payload_and_cleans_up_interrupted_body() {
    let dir = tempdir().unwrap();
    let sums = Url::parse(&format!("{BASE}/{SUMS}")).unwrap();
    let file = Url::parse(&format!("{BASE}/test.zip")).unwrap();
    let mut calls = vec![];
    for (manifest, ok) in [
        ("broken".to_owned(), false),
        (format!("{HASH}  test.zip"), true),
    ] {
        calls.clear();
        let result =
            download::transfer(dir.path(), "test.zip", sums.clone(), file.clone(), |url| {
                let body = if url == sums {
                    manifest.clone()
                } else {
                    "abc".into()
                };
                calls.push(url);
                std::future::ready(Ok(response(200, body)))
            })
            .await;
        if ok {
            assert_eq!(calls, [sums.clone(), file.clone()]);
            assert_eq!(fs::read(result.unwrap()).unwrap(), b"abc");
        } else {
            assert!(result.is_err());
            assert_eq!(calls, [sums.clone()]);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
    let broken = tauri::http::Response::builder()
        .header("content-length", "4")
        .body("abc")
        .unwrap();
    let err = store(dir.path(), "test.zip", HASH, broken.into())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("下载中断"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn previous_download_requires_a_fresh_checksum_and_unchanged_bytes() {
    let dir = tempdir().unwrap();
    let sums = Url::parse(&format!("{BASE}/{SUMS}")).unwrap();
    let file = Url::parse(&format!("{BASE}/test.zip")).unwrap();
    let old = store(dir.path(), "test.zip", HASH, response(200, "abc"))
        .await
        .unwrap();
    for changed in [false, true] {
        if changed {
            fs::write(&old, "modified").unwrap();
        }
        let mut calls = vec![];
        let (chosen, digest) = download::transfer_checked(
            dir.path(),
            "test.zip",
            sums.clone(),
            file.clone(),
            |url| {
                let body = if url == sums {
                    format!("{HASH}  test.zip")
                } else {
                    "abc".to_owned()
                };
                calls.push(url);
                std::future::ready(Ok(response(200, body)))
            },
            true,
        )
        .await
        .unwrap();
        assert_eq!(calls.len(), if changed { 2 } else { 1 });
        assert_eq!(chosen != old, changed);
        assert_eq!(digest, HASH);
        assert_eq!(fs::read(chosen).unwrap(), b"abc");
    }
}

#[tokio::test]
async fn overlapping_checks_do_not_start_a_second_request() {
    let _guard = CHECK.lock().await;
    assert!(refresh(PathBuf::new(), false).await.unwrap().is_none());
    assert!(refresh(PathBuf::new(), true)
        .await
        .unwrap_err()
        .to_string()
        .contains("正在检查"));
}
