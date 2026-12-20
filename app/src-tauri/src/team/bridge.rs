//! Isolated test-only standard-input bridge. No Tauri, external credentials
//! or persistent personal workspace. Never included in a normal build.
use super::*;
use std::io::{BufRead, Write};

fn emit(value: Value) {
    println!("WB_TEAM {}", value);
    std::io::stdout().flush().unwrap();
}

#[tokio::test]
#[ignore = "controlled by scripts/team-desktop-test.mjs"]
async fn isolated_client() {
    assert_eq!(
        std::env::var("WORKBENCH_TEAM_TEST").as_deref(),
        Ok("local-fixtures")
    );
    let tmp = tempfile::tempdir().unwrap();
    let root = if let Some(path) = std::env::var_os("WORKBENCH_TEAM_TEST_ROOT") {
        let path = std::path::PathBuf::from(path);
        let canonical = path.canonicalize().unwrap();
        assert_eq!(
            canonical.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(canonical
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("wb-team-fixture-"));
        path
    } else {
        tmp.path().to_owned()
    };
    let device = std::env::var("WORKBENCH_TEAM_TEST_DEVICE").unwrap_or_else(|_| "default".into());
    assert!(
        (1..=64).contains(&device.len())
            && device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    );
    let workspace = root.join(device).join("workbench.db");
    let fresh = |stored: Option<Session>| {
        let mut vault = Vault::temporary();
        vault.set(stored).unwrap();
        Client {
            vault: Mutex::new(vault),
            attempt: AtomicU64::new(0),
            private_dir: Some(private::workspace(
                &root.join("WorkBench.Team.Private.v1"),
                &workspace,
            )),
            updates: tokio::sync::Mutex::new(()),
        }
    };
    let mut client = fresh(None);
    emit(json!({"ready":true}));
    for line in std::io::stdin().lock().lines() {
        let mut v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["stop"] == true {
            break;
        }
        if v["restart"] == true {
            let previous = client.lock().unwrap().get().unwrap();
            client = fresh(previous);
            emit(json!({"ok":{"ready":true}}));
            continue;
        }
        if let Some(id) = v["agent_call"].as_str() {
            emit(json!({"ok":agent::rpc(id,&v["rpc"]).await}));
            continue;
        }
        let test_file = v.as_object_mut().and_then(|obj| obj.remove("test_file"));
        let Ok(req) = serde_json::from_value::<Request>(v) else {
            emit(json!({"error":private::input()}));
            continue;
        };
        match &req {
            Request::Inspect { server } | Request::Login { server, .. } => {
                let url = reqwest::Url::parse(server).unwrap();
                assert_eq!(url.host_str(), Some("127.0.0.1"));
            }
            _ => {}
        }
        let result = client
            .dispatch(
                req,
                |url| {
                    emit(json!({"authorize":url}));
                    Ok(())
                },
                |_| {
                    let filename = test_file
                        .as_ref()
                        .and_then(Value::as_str)
                        .ok_or_else(|| err("cancelled", "未选择文件"))?;
                    files::name(filename)?;
                    let p = root.join(filename);
                    if p.parent() != Some(root.as_path()) {
                        return Err(private::input());
                    }
                    Ok(p)
                },
            )
            .await;
        emit(match result {
            Ok(data) => json!({"ok":data}),
            Err(error) => json!({"error":error}),
        });
    }
}
#[test]
#[ignore = "isolated loopback MCP test fixture only"]
fn isolated_mcp() {
    assert_eq!(
        std::env::var("WORKBENCH_TEAM_TEST").as_deref(),
        Ok("local-fixtures")
    );
    let server = std::env::var("WORKBENCH_TEAM_TEST_SERVER").unwrap();
    let parsed = reqwest::Url::parse(&server).unwrap();
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    assert_eq!(portal::origin(&server, false).unwrap(), server);
    let grant = std::env::var("WORKBENCH_TEAM_TEST_GRANT").unwrap();
    let token = std::env::var("WORKBENCH_TEAM_TEST_TOKEN").unwrap();
    assert!(token.len() == 43);
    delegations::synthetic(server, token, grant.clone()).unwrap();
    println!();
    assert_eq!(agent::run(&grant), 0);
}
