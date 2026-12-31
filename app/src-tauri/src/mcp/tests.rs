//! Exercise both concrete routers via the real MCP transport, entirely in memory.
use super::*;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

pub(super) async fn rpc(io: &mut BufReader<DuplexStream>, id: i32, method: &str, params: Value) -> Value {
    let message = rpc_message(io, id, method, params).await;
    assert!(message["result"].is_object(), "{message}");
    message["result"].clone()
}

async fn rpc_message(io: &mut BufReader<DuplexStream>, id: i32, method: &str, params: Value) -> Value {
    let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    io.get_mut()
        .write_all(format!("{msg}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    tokio::time::timeout(std::time::Duration::from_secs(5), io.read_line(&mut line))
        .await
        .expect("MCP request timed out")
        .unwrap();
    let message: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(message["id"], id, "{message}");
    message
}

pub(super) async fn start(srv: WorkbenchMcp) -> (BufReader<DuplexStream>, tokio::task::JoinHandle<()>) {
    let (client, server) = tokio::io::duplex(65536);
    let handle = tokio::spawn(async move {
        let running = srv.serve(tokio::io::split(server)).await.unwrap();
        let _ = running.waiting().await;
    });
    let mut io = BufReader::new(client);
    rpc(
        &mut io,
        1,
        "initialize",
        json!({
            "protocolVersion":"2025-06-18", "capabilities":{},
            "clientInfo":{"name":"desktop-test","version":"1"}
        }),
    )
    .await;
    let ready = json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
    io.get_mut()
        .write_all(format!("{ready}\n").as_bytes())
        .await
        .unwrap();
    (io, handle)
}

pub(super) async fn stop(io: BufReader<DuplexStream>, handle: tokio::task::JoinHandle<()>) {
    drop(io);
    tokio::time::timeout(std::time::Duration::from_secs(5), handle)
        .await
        .expect("MCP did not stop")
        .unwrap();
}

#[test]
fn desktop_catalog_covers_user_operations_but_not_the_review_channel() {
    let data = operations::catalog();
    let rows = data["items"].as_array().unwrap();
    let source = std::fs::read_to_string("src/lib.rs").unwrap();
    let handlers = source.split("generate_handler![").nth(1).unwrap().split(']').next().unwrap();
    let routes = handlers.lines().map(|line| line.split("//").next().unwrap())
        .collect::<Vec<_>>().join("\n");
    let names = routes.split(',').map(str::trim).filter(|s| !s.is_empty())
        .map(|s| s.rsplit("::").next().unwrap()).collect::<Vec<_>>();
    let mut gaps = Vec::new();
    let server = WorkbenchMcp::new(PathBuf::from("unused.db"), None);
    let mut routes_seen = std::collections::BTreeSet::new();
    for row in rows {
        let name = row["action"].as_str().unwrap();
        let tool = row["tool"].as_str().unwrap();
        if !routes_seen.insert((name, tool)) { gaps.push(format!("重复入口 {name}/{tool}")); }
        if server.get_tool(tool).is_none() { gaps.push(format!("未注册工具 {name}/{tool}")); }
        if matches!(tool, "desktop_query" | "desktop_action") {
            let write = tool == "desktop_action";
            let mut p = json!({});
            for arg in row["params"].as_array().unwrap() {
                let arg = arg.as_str().unwrap();
                if !arg.ends_with('?') { p[arg] = json!("sample"); }
            }
            if name == "workspace_sync" { p["action"] = json!(if write {"run"} else {"status"}); }
            if name == "set_setting" { p["key"] = json!("theme"); }
            if operations::validate(name, &p, write).ok() != row["review"].as_bool() {
                gaps.push(format!("必填或审核声明不一致 {name}/{tool}"));
            }
            p["approve"] = json!(true);
            if operations::validate(name, &p, write).is_ok() {
                gaps.push(format!("接受未声明自批参数 {name}/{tool}"));
            }
        }
    }
    for &name in &names {
        // These two authority boundaries belong to the signed-in person.
        // A delegated AI has no access to the user's full team session.
        if matches!(name, "review_mcp_action" | "workspace_team") {
            assert!(!rows.iter().any(|v| v["action"] == name), "暴露本机权限 {name}");
            for write in [true, false] {
                assert!(operations::validate(name, &json!({"action":"status"}), write).is_err());
                assert!(operations::validate(name, &json!({"request":{"action":"snapshot"}}), write).is_err());
            }
            continue;
        }
        if !rows.iter().any(|v| v["action"] == name) { gaps.push(format!("缺少桌面操作 {name}")); }
    }
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
    assert_eq!(names.len(), 117, "桌面命令数变化，请同步核对对照表");
    assert_eq!(names.iter().collect::<std::collections::BTreeSet<_>>().len(), names.len());
    assert!(!rows.iter().any(|v| v["action"] == "review_mcp_action"));
    assert!(operations::validate("set_plugin_extension", &json!({"id":"example","expected":"version","enabled":true}), true).unwrap());
    assert!(operations::validate("set_plugin_extension", &json!({"id":"example","expected":"version","enabled":true}), false).is_err());
    assert!(operations::validate("set_setting", &json!({"key":"ui.launch","value":"off"}), true).unwrap());
    assert!(operations::validate("set_setting", &json!({"key":"ui.minimize_to_tray","value":"1"}), true).is_err());
    assert!(operations::validate("reselect_link_file", &json!({"id":"id","expected_url":"old","target_url":"new","ticket":"fake"}), true).is_err());
    for key in data["review_preferences"].as_array().unwrap() {
        assert!(operations::validate("set_setting", &json!({"key":key,"value":"value"}), true).unwrap());
    }
    assert!(operations::validate("workspace_sync", &json!({"action":"run"}), false).is_err());
    let dir = tempfile::TempDir::new().unwrap();
    let db = dir.path().join("test.db");
    let item = review::submit(&db, "open_plugins_dir", &json!({})).unwrap();
    let id = item["request_id"].as_str().unwrap();
    assert_eq!(review::exchange(&db, None, None).unwrap()["request_id"], id);
    review::exchange(&db, Some(id), Some("declined")).unwrap();
    assert_eq!(review::status(&db, id).unwrap()["status"], "declined");
    assert!(review::exchange(&db, Some(id), Some("running")).is_err());
}

#[tokio::test]
async fn team_desktop_boundaries_reject_bad_input_before_creating_a_request() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    assert!(!operations::validate("team_connection", &json!({}), false).unwrap());
    assert!(operations::validate("team_connection", &json!({}), true).is_err());
    assert!(operations::validate("open_team", &json!({}), false).is_err());
    for name in [
        "team_snapshot",
        "team_material",
        "team_change",
        "workspace_team",
    ] {
        for write in [true, false] {
            assert!(operations::validate(name, &json!({}), write).is_err());
        }
    }
    for server in [
        "https://team.invalid",
        "https://team.invalid:443/",
        "https://192.0.2.1:20443",
        "https://[2001:db8::1]:9443/",
    ] {
        assert!(operations::validate("open_team", &json!({"server":server}), true).unwrap());
    }
    let mut invalid = vec![
        json!({"server":null}),
        json!({"server":42}),
        json!({"server":{"url":"https://team.invalid"}}),
        json!({"approved":true}),
        json!({"login":true,"server":"https://team.invalid"}),
        json!({"epoch":"sample","token":"sample"}),
        json!({"request":{"action":"snapshot"}}),
        json!({"change":{"op":"task_update"}}),
    ];
    for bad in [
        "",
        " ",
        "https:team.invalid",
        "https:///team.invalid",
        "http://127.0.0.1:48736",
        "http://team.invalid",
        "file:///team",
        "https://member@team.invalid",
        "https://@team.invalid",
        "https://team.invalid/oauth",
        "https://team.invalid/..",
        "https://team.invalid/x/../",
        "https://team.invalid//",
        "https://team.invalid?login",
        "https://team.invalid/#login",
        "https://team.invalid\n",
        " https://team.invalid",
        "https://team.invalid\\",
        "https://%74eam.invalid",
        "https://team.invalid:0",
        "https://team.invalid:65536",
        "https://127.1",
        "https://0177.0.0.1",
        "https://team..invalid",
        "https://-bad.invalid",
        "https://ｔeam.invalid",
    ] {
        invalid.push(json!({"server":bad}));
    }
    for params in invalid {
        assert!(operations::validate("team_connection", &params, false).is_err());
        let request = DesktopCallParams {
            action: "open_team".into(),
            params: Some(params.clone()),
        };
        assert!(
            operations::call(db.clone(), request, true).await.is_err(),
            "{params}"
        );
    }
    assert_eq!(review::exchange(&db, None, None).unwrap(), Value::Null);
}

#[tokio::test]
async fn open_team_through_personal_mcp_always_waits_for_a_separate_local_decision() {
    // The test build suppresses GUI launch. Never approve or run an action here.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workbench.db");
    drop(db::open_initialized(&path).unwrap());
    let (mut io, handle) = start(WorkbenchMcp::new(path.clone(), None)).await;
    let mut ids = Vec::new();
    for (n, params) in [json!({"server":"https://team.invalid:9443/"}), json!({})]
        .into_iter()
        .enumerate()
    {
        let seq = 2 + 3 * n as i32;
        let response = rpc(
            &mut io,
            seq,
            "tools/call",
            json!({"name":"desktop_action","arguments":{"action":"open_team","params":params}}),
        )
        .await;
        let pending = &response["structuredContent"]["result"];
        let id = pending["request_id"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(id).is_ok());
        assert_eq!(
            pending,
            &json!({"request_id":id,"status":"awaiting_user","expires_in_seconds":600})
        );
        assert_eq!(
            review::exchange(&path, None, None).unwrap(),
            json!({"request_id":id,"action":"open_team","params":params,"context":null})
        );
        assert!(review::exchange(&path, Some(id), Some("completed")).is_err());
        let status = json!({"name":"desktop_query","arguments":{
            "action":"review_status","params":{"request_id":id}}});
        for (offset, expected) in [(1, "awaiting_user"), (2, "declined")] {
            if expected == "declined" {
                review::exchange(&path, Some(id), Some("declined")).unwrap();
            }
            let read = rpc(&mut io, seq + offset, "tools/call", status.clone()).await;
            assert_eq!(
                read["structuredContent"]["result"],
                json!({"request_id":id,"status":expected})
            );
        }
        assert!(review::exchange(&path, Some(id), Some("running")).is_err());
        ids.push(id.to_owned());
    }
    assert_ne!(ids[0], ids[1]);
    assert_eq!(review::exchange(&path, None, None).unwrap(), Value::Null);
    stop(io, handle).await;
}

#[tokio::test]
async fn reselect_link_file_transport_requires_real_authority_and_returns_saved_materials() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("materials.db");
    let c = db::open_initialized(&path).unwrap();
    let ctx = c.context();
    let project = projects::create(&ctx, "重选资料", "#abcdef", None).unwrap();
    let folder = links::create_folder(&ctx, &project.id, "资料", None).unwrap();
    let old = links::create_link(&ctx, &folder.id, "旧文件", "file:///untrusted.txt", None).unwrap();
    c.execute("INSERT INTO sync_external_links(rid,url) VALUES(?1,?2)", [&old.id,&old.url]).unwrap();
    let local = dir.path().join("重选 #1.txt");
    std::fs::write(&local, "synthetic").unwrap();
    let raw = local.to_str().unwrap().replace('\\', "/");
    let target = format!("file:///{}", raw.trim_start_matches('/'));
    let (mut io, handle) = start(WorkbenchMcp::new(path.clone(), None)).await;
    let read = json!({"name":"desktop_query","arguments":{
        "action":"get_project_materials","params":{"project_id":project.id}}});
    let change = json!({"name":"desktop_action","arguments":{
        "action":"reselect_link_file","params":{"id":old.id,"expected_url":old.url,"target_url":target}}});
    let before = rpc(&mut io, 2, "tools/call", read.clone()).await;
    let link = &before["structuredContent"]["result"]["links"][0];
    assert_eq!(link["text_only"], true);
    assert_eq!(link["url"], old.url);
    let mut forged = change.clone();
    forged["arguments"]["params"]["grant_id"] = json!(db::new_id());
    let denied = rpc_message(&mut io, 3, "tools/call", forged).await;
    assert_eq!(denied["error"]["code"], -32602);
    assert!(review::exchange(&path, None, None).unwrap().is_null());
    let pending = rpc(&mut io, 4, "tools/call", change.clone()).await;
    let receipt = &pending["structuredContent"]["result"];
    assert_eq!(receipt["status"], "awaiting_user");
    assert!(receipt.get("url").is_none());
    let request = receipt["request_id"].as_str().unwrap();
    review::exchange(&path, Some(request), Some("declined")).unwrap();
    let status = rpc(&mut io, 5, "tools/call", json!({"name":"desktop_query","arguments":{
        "action":"review_status","params":{"request_id":request}}})).await;
    assert_eq!(status["structuredContent"]["result"]["status"], "declined");
    let unchanged = rpc(&mut io, 6, "tools/call", read.clone()).await;
    assert_eq!(unchanged["structuredContent"], before["structuredContent"]);

    // The process owns the grant fixture. Neither the RPC request nor the
    // returned material contains a token. The picker is tested in reselect.rs.
    let grant = crate::desktop::grant::issue(&path, "reselect_link_file",
        &json!({"link":old,"target_url":target})).unwrap();
    let saved = rpc(&mut io, 7, "tools/call", change.clone()).await;
    assert_eq!(saved["structuredContent"]["result"], json!({"id":old.id,"url":target}));
    assert!(review::exchange(&path, None, None).unwrap().is_null());
    let after = rpc(&mut io, 8, "tools/call", read).await;
    let new = &after["structuredContent"]["result"]["links"][0];
    assert_eq!(new["text_only"], false);
    assert_eq!(new["url"], target);
    assert_eq!(new["id"], old.id);
    assert!(!after.to_string().contains(&grant));
    assert!(crate::desktop::grant::revoke(&path, "reselect_link_file", &grant).is_err());
    let replay = rpc_message(&mut io, 9, "tools/call", change).await;
    assert_eq!(replay["error"]["code"], -32602);
    let stale = rpc(&mut io, 10, "tools/call", json!({"name":"desktop_action","arguments":{
        "action":"open_link","params":{"id":old.id,"expected_url":old.url}}})).await;
    let stale_id = stale["structuredContent"]["result"]["request_id"].as_str().unwrap();
    assert!(review::exchange(&path, None, None).is_err());
    assert_eq!(review::status(&path, stale_id).unwrap()["status"], "failed");
    stop(io, handle).await;
}

#[tokio::test]
async fn expected_snapshots_protect_completion_scheduling_and_project_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wb.db");
    let c = db::open_initialized(&path).unwrap();
    c.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('export_dir',?1)",
              [dir.path().display().to_string()]).unwrap();
    let old = projects::create(&c.context(), "旧名", "#abcdef", None).unwrap();
    projects::update(&c.context(), &old.id, Some("新名"), None, None).unwrap();
    let (mut io, handle) = start(WorkbenchMcp::new(path, None)).await;
    let created = rpc(&mut io, 2, "tools/call", json!({"name":"create_todo","arguments":{"title":"排期"}})).await;
    let stale = &created["structuredContent"];
    let id = &stale["id"];
    let scheduled = rpc(&mut io, 3, "tools/call", json!({"name":"schedule_todo","arguments":{
        "id":id,"date":"2025-01-01","expected":stale}})).await;
    for (seq, name, args) in [
        (4, "schedule_todo", json!({"id":id,"date":"2025-01-02","expected":stale})),
        (5, "unschedule_todo", json!({"id":id,"expected":stale})),
        (6, "complete_todo", json!({"id":id,"expected":stale})),
        (7, "update_project", json!({"id":old.id,"name":"覆盖","expected":old})),
        (8, "search_notes", json!({"limit":501})),
        (9, "search_notes", json!({"limit":0})),
    ] {
        let msg = rpc_message(&mut io, seq, "tools/call", json!({"name":name,"arguments":args})).await;
        assert_eq!(msg["error"]["code"], -32602, "{name}: {msg}");
    }
    assert_eq!(projects::get(&c, &old.id).unwrap().name, "新名");
    let current = rpc(&mut io, 10, "tools/call", json!({"name":"get_todo","arguments":{"id":id}})).await;
    assert_eq!(current["structuredContent"], scheduled["structuredContent"]);
    let done = rpc(&mut io, 11, "tools/call", json!({"name":"complete_todo","arguments":{
        "id":id,"expected":current["structuredContent"]}})).await;
    assert_eq!(done["structuredContent"]["status"], "done");
    let reordered = rpc(&mut io, 12, "tools/call", json!({"name":"update_todo","arguments":{
        "id":id,"expected":done["structuredContent"],"sort_order":321}})).await;
    assert_eq!(reordered["structuredContent"]["sort_order"], 321);
    stop(io, handle).await;
}

#[tokio::test]
async fn same_day_501_notes_match_the_desktop_without_skips_or_duplicates() {
    use crate::commands::{self, AppState, State};
    use crate::domain::quick_notes::{NoteCursor, NotePage};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let c = db::open_initialized(&path).unwrap();
    let project = projects::create(&c.context(), "同日记录", "#abcdef", None).unwrap();
    c.execute(
        "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<503)
         INSERT INTO quick_notes(id,date,created_at,updated_at,project_id,content)
         SELECT printf('%04d',x), '2025-12-01', '2025-12-01 12:00:00','2025-12-01 12:00:00',
           CASE WHEN x=503 THEN NULL ELSE ?1 END,
           CASE WHEN x=502 THEN '100X' ELSE '100%' END FROM n",
        [&project.id],
    ).unwrap();
    let state = AppState { db_path: path.clone() };
    let mut desktop = Vec::new();
    let mut cursor = None;
    loop {
        let mut rows = commands::search_notes(
            State(&state), Some("100%".into()), None, Some("2025-12-01".into()),
            Some("2025-12-01".into()), Some(project.id.clone()), None,
            Some(NotePage { limit: 100, cursor }),
        ).unwrap();
        let more = rows.len() > 100;
        rows.truncate(100);
        cursor = rows.last().map(|n| NoteCursor {
            id: n.id.clone(), date: n.date.clone(), created_at: n.created_at.clone(),
        });
        desktop.extend(rows);
        assert!(desktop.len() <= 501);
        if !more { break; }
    }
    assert_eq!(desktop.len(), 501);
    assert_eq!(desktop.iter().map(|n| &n.id).collect::<std::collections::BTreeSet<_>>().len(), 501);
    let (mut io, handle) = start(WorkbenchMcp::new(path, None)).await;
    let mut params = json!({"project_id":project.id, "keyword":"100%",
        "from":"2025-12-01", "to":"2025-12-01"});
    let call = |args: &Value| json!({"name":"search_notes","arguments":args});
    let first = rpc(&mut io, 2, "tools/call", call(&params)).await;
    let one = &first["structuredContent"];
    assert_eq!(one["truncated"], true);
    assert_eq!(one["items"].as_array().unwrap().len(), 500);
    assert_eq!(one["next_cursor"]["id"], "0002");
    params["cursor"] = one["next_cursor"].clone();
    let next = rpc(&mut io, 3, "tools/call", call(&params)).await;
    let two = &next["structuredContent"];
    assert_eq!(two["truncated"], false);
    assert_eq!(two.get("next_cursor"), Some(&Value::Null));
    assert_eq!(two["items"].as_array().unwrap().len(), 1);
    assert_eq!(two["items"][0]["id"], "0001");
    let mut combined = one["items"].as_array().unwrap().clone();
    combined.extend_from_slice(two["items"].as_array().unwrap());
    assert_eq!(json!(combined), json!(desktop));
    params["limit"] = json!(1);
    params["cursor"] = Value::Null;
    params["note_id"] = json!("0001");
    let last = rpc(&mut io, 4, "tools/call", call(&params)).await;
    assert_eq!(last["structuredContent"]["items"], two["items"]);
    assert_eq!(last["structuredContent"]["truncated"], false);
    stop(io, handle).await;
}

#[tokio::test]
async fn confirmed_scheduling_and_completion_retry_through_the_transport() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wb.db");
    let c = db::open_initialized(&path).unwrap();
    c.execute("INSERT OR REPLACE INTO settings (key,value) VALUES ('export_dir',?1)",
        [dir.path().display().to_string()]).unwrap();
    let (mut io, handle) = start(WorkbenchMcp::new(path, None)).await;
    let t = rpc(&mut io, 2, "tools/call", json!({
        "name":"create_todo","arguments":{"title":"排期","due_date":"2021-01-01"}
    })).await;
    let id = t["structuredContent"]["id"].as_str().unwrap();
    for (i, name, args) in [
        (3, "schedule_todo", json!({"id":id,"date":"2021-01-02","allow_after_due":true})),
        (4, "update_todo", json!({"id":id,"start_date":"2021-01-03","allow_after_due":true})),
        (5, "complete_todo", json!({"id":id,"done_at":"2021-01-04"})),
        (6, "complete_todo", json!({"id":id})),
    ] {
        let out = rpc(&mut io, i, "tools/call", json!({"name":name,"arguments":args})).await;
        let task = &out["structuredContent"];
        assert_eq!(task["due_date"], "2021-01-01", "{out}");
        assert_eq!(task["start_date"], if i == 3 { "2021-01-02" } else { "2021-01-03" });
        if i >= 5 {
            assert_eq!(task["done_at"], "2021-01-04 12:00:00");
        }
    }
    stop(io, handle).await;
}

#[tokio::test]
async fn project_index_links_roundtrip_through_the_transport() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("wb.db");
    let db = db::open_initialized(&path).unwrap();
    let root = dir.path().join("skills");
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)",
        [root.display().to_string()],
    )
    .unwrap();
    let project = projects::create(&db.context(), "星屑 #100%", "#315470", None).unwrap();
    let stem = "规则 #100% (保留%20)";
    let project_dir = root.join("projects").join(&project.name);
    std::fs::create_dir_all(&project_dir).unwrap();
    for (folder, scope) in [(&root, "global"), (&project_dir, project.name.as_str())] {
        let body = format!(
            "# Skill：{stem}\n\n> name: {stem}\n> class: 参考类\n> scope: {scope}\n> version: v1.0\n> status: active\n> updated: 2026-12-20\n> inject: never\n\n## 用途\n\n正文 {scope}\n"
        );
        std::fs::write(folder.join(format!("{stem}.md")), body).unwrap();
    }
    drop(db);

    let (mut io, handle) = start(WorkbenchMcp::new(path, None)).await;
    let index = rpc(
        &mut io,
        2,
        "resources/read",
        json!({"uri":format!("workbench://project-skills/{}", project.id)}),
    )
    .await;
    let md = index["contents"][0]["text"].as_str().unwrap();
    let links: Vec<_> = md
        .split('`')
        .filter(|s| s.starts_with("workbench://"))
        .collect();
    assert_eq!(links.len(), 2, "{md}");
    let mut scopes = Vec::new();
    for (i, uri) in links.iter().enumerate() {
        let expected = if uri.starts_with("workbench://project-skill/") {
            assert!(
                uri.starts_with(&format!("workbench://project-skill/{}/", project.id)),
                "{uri}"
            );
            project.name.as_str()
        } else {
            assert!(uri.starts_with("workbench://skill/"), "{uri}");
            "global"
        };
        assert!(uri.contains("%2520"), "{uri}");
        let body = rpc(&mut io, i as i32 + 3, "resources/read", json!({"uri":uri})).await;
        let text = body["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains(&format!("正文 {expected}")), "{text}");
        scopes.push(expected);
    }
    assert!(scopes.contains(&"global") && scopes.contains(&project.name.as_str()));
    stop(io, handle).await;
}

async fn create_via_mcp(srv: WorkbenchMcp, title: &str) -> model::Todo {
    let (mut io, handle) = start(srv).await;
    let all = rpc(&mut io, 2, "tools/list", json!({})).await;
    assert_eq!(all["tools"].as_array().unwrap().len(), 49);
    let local = rpc(
        &mut io,
        3,
        "tools/call",
        json!({
            "name":"get_setting", "arguments":{"key":"export_dir"}
        }),
    )
    .await;
    assert!(local["structuredContent"]["value"]
        .as_str()
        .unwrap()
        .ends_with("exports"));
    let shared = rpc(
        &mut io,
        4,
        "tools/call",
        json!({
            "name":"create_todo", "arguments":{"title":title}
        }),
    )
    .await;
    let status = rpc(
        &mut io,
        5,
        "resources/read",
        json!({"uri":"workbench://status"}),
    )
    .await;
    assert!(status["contents"][0]["text"]
        .as_str()
        .unwrap()
        .contains("工作台概览"));
    stop(io, handle).await;
    serde_json::from_value(shared["structuredContent"].clone()).unwrap()
}

#[tokio::test]
async fn status_recovers_live_run_without_activating_a_plugin() -> anyhow::Result<()> {
    use workbench_core::domain::{projects, runs, todos};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("status.db");
    let c = db::open_initialized(&path)?;
    let ctx = db::context(&c);
    let project = projects::create(&ctx, "项目", "#123456", None)?;
    let task = || -> anyhow::Result<_> {
        let t = todos::create(&ctx, &todos::NewTodo {
            title: "同名任务".into(),
            project_id: Some(project.id.clone()),
            note: Some("旧备注待审".into()),
            ..Default::default()
        })?;
        todos::set_status(&ctx, &t.id, "doing")
    };
    let manual = task()?;
    let active = task()?;
    let (mut io, handle) = start(WorkbenchMcp::new(path, None)).await;
    let status = json!({"uri":"workbench://status"});
    let first = rpc(&mut io, 2, "resources/read", status.clone()).await;
    let md = first["contents"][0]["text"].as_str().unwrap();
    assert!(md.contains(&manual.id) && !md.contains("未接入"));

    let register = |id: &str, provider: &str, state: &str| -> anyhow::Result<_> {
        runs::start(&ctx, provider, serde_json::from_value(json!({
            "project_id":project.id,"todo_id":id,
            "origin":{"goal":"目标","authorization":"旧授权","parameters":{"private":"不应出现"}},
            "event":{"kind":"start","state":state,"actor":"甲","summary":"开始",
                "details":{"next":"token=不应出现"}}
        }))?)
    };
    let old = register(&active.id, "plugin/peer", "cancelled")?;
    let live = register(&active.id, "plugin/peer", "running")?;
    runs::append(&ctx, "plugin/peer", serde_json::from_value(json!({
        "run_id":live.run_id,"expected_revision":1,
        "event":{"kind":"progress","state":"waiting","actor":"乙","summary":"不应出现",
            "details":{"current_authorization":"已批准计划","next":"核对接入","data":"不应出现"}}
    }))?)?;
    let direct = task()?;
    let external = register(&direct.id, "client", "running")?;
    let read = rpc(&mut io, 3, "resources/read", status.clone()).await;
    let md = read["contents"][0]["text"].as_str().unwrap();
    let section = md.split("## 执行接续").nth(1).unwrap();
    let row = section.lines().find(|s| s.contains(&live.run_id)).unwrap();
    for part in [&project.id[..], &active.id, "plugin/peer", "等待中", "第 2 版", "已批准计划", "核对接入"] {
        assert!(row.contains(part), "{row}");
    }
    assert!(!row.contains("旧授权"));
    assert!(section.lines().any(|s| s.contains(&external.run_id) && s.contains("未接入")));
    for hidden in [&manual.id[..], &old.run_id, "旧备注待审", "不应出现"] {
        assert!(!section.contains(hidden), "{section}");
    }
    assert_eq!(todos::get(&c, &active.id)?, active);
    todos::set_done(&ctx, &active.id, true, None)?;
    let done = rpc(&mut io, 4, "resources/read", status.clone()).await;
    let md = done["contents"][0]["text"].as_str().unwrap();
    assert!(md.contains("待办已完成，执行未结束") && !md.contains("核对接入"));

    // The prior plugin execution for this client is just outside the first page.
    register(&direct.id, "plugin/peer", "waiting")?;
    for _ in 0..49 {
        register(&active.id, "plugin/peer", "running")?;
    }
    let latest = register(&direct.id, "client", "running")?;
    let limited = rpc(&mut io, 5, "resources/read", status.clone()).await;
    let md = limited["contents"][0]["text"].as_str().unwrap();
    assert!(md.contains(&latest.run_id) && md.contains("插件接入未知"));
    assert!(md.contains("多次执行在办") && md.contains("list_runs") && !md.contains("未接入"));
    projects::set_archived(&ctx, &project.id, true)?;
    let closed = rpc(&mut io, 6, "resources/read", status).await;
    assert!(!closed["contents"][0]["text"].as_str().unwrap().contains("## 执行接续"));
    stop(io, handle).await;
    Ok(())
}

/// V5 S7：MCP 侧会话来源回填——带会话上下文（env 继承而来）的实例 create_todo
/// 回填 todos.session_id；无上下文恒 NULL（普通 MCP 行为不变）；工具参数面不变。
#[tokio::test]
async fn create_todo_backfills_session_context() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("wb.db");
    let c = db::open_initialized(&path).unwrap();
    // 导出目录必须显式指到临时目录，否则联动导出会写默认「文档/个人工作台」
    c.execute(
        "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
        rusqlite::params![tmp.path().join("exports").display().to_string()],
    )
    .unwrap();
    let agent = crate::domain::agents::create_legacy_for_test(
        &c,
        &crate::domain::agents::NewAgent {
            name: "Example".into(),
            kind: "cli".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let sid = crate::domain::sessions::create(
        &c,
        &crate::domain::sessions::NewSession {
            agent_id: agent.id,
            ..Default::default()
        },
    )
    .unwrap()
    .id;
    drop(c);

    // 会话上下文（生产路径 = run_stdio 从 WORKBENCH_SESSION_ID 解析并校验）
    let srv = WorkbenchMcp::new(path.clone(), Some(sid.clone()));
    let t = create_via_mcp(srv, "会话里自建的事项").await;
    assert_eq!(
        t.session_id.as_deref(),
        Some(sid.as_str()),
        "create_todo 回填来源会话"
    );

    // 无上下文：普通 MCP 调用不标来源
    let srv2 = WorkbenchMcp::new(path.clone(), None);
    let plain = create_via_mcp(srv2, "普通待办").await;
    assert!(plain.session_id.is_none());

    // 反查查询面（idx_todos_session）：仅会话内自建的待办在列
    let c = db::connect(&path).unwrap();
    let rows = crate::domain::todos::list_by_session(&c, &sid).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, t.id);
}

/// 结构化输出回归（2026-10-14）：tools/list 的全部工具 outputSchema 顶层 `type` 必须是
/// `object`——rmcp 按返回类型 `Json<T>` 自动生成 outputSchema，裸 `Vec<T>` / `Option<T>`
/// 会生成顶层 array / ["string","null"]，被严格客户端判 invalid 致整 server
/// unavailable（历史根因）；列表返回一律经 `Items<T>` / `SettingValue` 包装。
#[test]
fn tool_output_schemas_are_object() {
    let srv = WorkbenchMcp::new(PathBuf::from("unused.db"), None);
    let tools = srv.routes.list_all();
    assert!(tools.windows(2).all(|p| p[0].name < p[1].name));
    assert!(tools.iter().all(|tool| srv.get_tool(&tool.name).is_some()));
    assert_eq!(tools.len(), 49, "工具面变化时同步本断言与 mcp-api.md");
    for name in [
        "dispatch_task",
        "assign_todo_agent",
        "dispatch_business_task",
    ] {
        assert!(
            !tools.iter().any(|t| t.name == name),
            "不能再向内置助理派发：{name}"
        );
    }
    for name in [
        "list_agents",
        "list_agent_tasks",
        "get_agent_task",
        "cancel_task",
        "get_work_focus",
        "create_full_backup",
        "list_desktop_operations",
        "desktop_query",
        "desktop_action",
        "list_plugin_extensions",
        "plugin_query",
        "plugin_action",
        "create_decision",
        "resolve_decision",
        "create_todo",
        "write_report_section",
    ] {
        assert!(
            tools.iter().any(|t| t.name == name),
            "缺少工作台接口：{name}"
        );
    }
    assert!(
        tools
            .iter()
            .all(|t| !t.name.contains("approve") && !t.name.contains("grant")
                && t.name != "set_plugin_extension"),
        "MCP 不得暴露批准或授权接口"
    );
    for t in &tools {
        let schema = t
            .output_schema
            .as_ref()
            .unwrap_or_else(|| panic!("工具 {} 缺 outputSchema", t.name));
        assert_eq!(
            schema.get("type").and_then(|v| v.as_str()),
            Some("object"),
            "工具 {} 的 outputSchema 顶层 type 非 object：{}",
            t.name,
            serde_json::to_string(schema).unwrap()
        );
    }
}
