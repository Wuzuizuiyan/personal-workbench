//! Exercise the served contract, including routing and transaction boundaries.
use rmcp::ServiceExt;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use workbench_server::{db, mcp::WorkbenchMcp, store};

struct Client {
    stream: BufReader<DuplexStream>,
    id: i32,
}

impl Client {
    async fn send(&mut self, message: Value) {
        self.stream
            .get_mut()
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params,"id":self.id}))
            .await;
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(3), self.stream.read_line(&mut line))
            .await
            .expect("RPC timed out")
            .unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], self.id, "{reply}");
        reply
    }
    async fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":args}))
            .await
    }
    async fn start(path: &std::path::Path) -> Self {
        let (client, server) = tokio::io::duplex(65536);
        let service = WorkbenchMcp::new(path.to_path_buf());
        tokio::spawn(async move {
            let running = service.serve(tokio::io::split(server)).await.unwrap();
            let _ = running.waiting().await;
        });
        let mut rpc = Self {
            stream: BufReader::new(client),
            id: 0,
        };
        let reply = rpc
            .request(
                "initialize",
                json!({
                    "protocolVersion":"2025-06-18","capabilities":{},
                    "clientInfo":{"name":"contract","version":"1"}
                }),
            )
            .await;
        assert!(reply["result"].is_object(), "{reply}");
        rpc.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        rpc
    }
}

#[tokio::test]
async fn served_access_policy_permits_reads_during_a_write_and_replays_only_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    store::initialize(&path, true).unwrap();
    let mut rpc = Client::start(&path).await;
    let reply = rpc.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 37);
    let read_names = [
        "get_todo",
        "get_work_focus",
        "get_day",
        "list_todos",
        "read_report",
        "list_report_completions",
        "list_boards",
        "list_backlog",
        "list_milestones",
        "get_event_stream",
        "get_upcoming",
        "list_decisions",
        "search_notes",
        "list_projects",
        "list_link_folders",
        "list_links",
    ];
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let read = read_names.contains(&name);
        assert_eq!(tool["annotations"]["readOnlyHint"], read, "{name}");
        assert_eq!(
            tool["inputSchema"]["properties"]["request_id"].is_object(),
            !read,
            "{name}"
        );
    }

    let writer = db::connect(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let listed = rpc.call("list_projects", json!({})).await;
    assert_eq!(
        listed["result"]["structuredContent"]["items"],
        json!([]),
        "{listed}"
    );
    writer.execute_batch("ROLLBACK").unwrap();
    let id = "重".repeat(120);
    let args = json!({"request_id":id, "name":"one","color":"#123456"});
    let a = rpc.call("create_project", args.clone()).await;
    assert_eq!(a["result"]["structuredContent"]["name"], "one", "{a}");
    let b = rpc.call("create_project", args.clone()).await;
    assert_eq!(a["result"], b["result"]);
    let mut different = args.clone();
    different["name"] = json!("two");
    let mismatch = rpc.call("create_project", different).await;
    assert_eq!(mismatch["error"]["code"], -32602, "{mismatch}");
    for bad in [json!(""), json!("重".repeat(121)), json!(false)] {
        let mut invalid = args.clone();
        invalid["request_id"] = bad;
        let reply = rpc.call("create_project", invalid).await;
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    assert_eq!(store::state(&writer).unwrap().cursor, 1);
    let receipts: i64 = writer
        .query_row("SELECT count(*) FROM server_receipts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(receipts, 1);
}

#[tokio::test]
async fn list_todos_keeps_scope_order_and_search_with_and_without_a_range() {
    use workbench_server::domain::{boards, projects, todos};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lists.db");
    store::initialize(&path, true).unwrap();
    let c = db::connect(&path).unwrap();
    let ctx = workbench_server::db::context(&c);
    let p = projects::create(&ctx, "scope", "#113355", None).unwrap();
    let board = boards::create(&ctx, "board", "#113355").unwrap();
    let add = |title: &str, day: Option<&str>, in_project: bool, on_board: bool| {
        todos::create(
            &ctx,
            &todos::NewTodo {
                title: title.into(),
                start_date: day.map(str::to_owned),
                project_id: in_project.then(|| p.id.clone()),
                board_id: on_board.then(|| board.id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    };
    let later = add("50%_x later", Some("2026-10-22"), true, true);
    let done = add("50%_x done", Some("2026-10-21"), true, true);
    todos::set_done(&ctx, &done, true, Some("2026-10-21 08:13:00")).unwrap();
    let first = add("50%_x first", Some("2026-10-21"), true, true);
    let unscheduled = add("50%_x backlog", None, true, true);
    add("50AAx", Some("2026-10-21"), true, true);
    add("50%_x unrelated", None, false, true);
    add("50%_x unrelated", None, true, false);
    let removed = add("50%_x removed", Some("2026-10-21"), true, true);
    todos::delete(&ctx, &removed).unwrap();
    let mut rpc = Client::start(&path).await;
    for ranged in [false, true] {
        for backlog in [false, true] {
            let mut args = json!({
                "board_id":board.id, "project_id":p.id,
                "include_backlog":backlog, "keyword":" 50%_x "
            });
            if ranged {
                args["from"] = json!("2026-10-21");
                args["to"] = json!("2026-10-21");
            }
            let reply = rpc.call("list_todos", args.clone()).await;
            let result = &reply["result"]["structuredContent"];
            assert_eq!(result["truncated"], false, "{reply}");
            let ids: Vec<_> = result["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["id"].as_str().unwrap())
                .collect();
            let mut expected = vec![first.as_str(), done.as_str()];
            if backlog {
                expected.insert(0, unscheduled.as_str());
            }
            if !ranged {
                expected.push(later.as_str());
            }
            assert_eq!(ids, expected);
            args["session_id"] = json!("no-session");
            let filtered = rpc.call("list_todos", args).await;
            assert_eq!(filtered["result"]["structuredContent"]["items"], json!([]));
        }
    }
    for args in [json!({"from":"2026-10-21"}), json!({"to":"2026-10-21"})] {
        let err = rpc.call("list_todos", args).await;
        assert_eq!(err["error"]["code"], -32602, "{err}");
    }
}

#[tokio::test]
async fn incomplete_workspaces_refuse_reads_and_failed_writes_leave_no_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    store::initialize(&path, false).unwrap();
    let mut rpc = Client::start(&path).await;
    for (method, params) in [
        ("tools/call", json!({"name":"list_projects","arguments":{}})),
        ("resources/read", json!({"uri":"workbench://status"})),
    ] {
        let reply = rpc.request(method, params).await;
        assert!(reply["error"].is_object(), "{reply}");
    }
    let path = dir.path().join("ready.db");
    store::initialize(&path, true).unwrap();
    let mut rpc = Client::start(&path).await;
    let bad = rpc
        .call(
            "create_project",
            json!({"request_id":"retry","name":"","color":"#123456"}),
        )
        .await;
    assert!(
        bad["error"].is_object() || bad["result"]["isError"] == true,
        "{bad}"
    );
    let c = db::connect(&path).unwrap();
    assert!(store::receipt(&c, "local-mcp", "retry", None)
        .unwrap()
        .is_none());
    assert_eq!(store::state(&c).unwrap().cursor, 0);
    let good = rpc
        .call(
            "create_project",
            json!({"request_id":"retry","name":"corrected","color":"#123456"}),
        )
        .await;
    assert_eq!(
        good["result"]["structuredContent"]["name"], "corrected",
        "{good}"
    );
    assert_eq!(store::state(&c).unwrap().cursor, 1);
}

#[tokio::test]
async fn unknown_skill_returns_a_validation_error_on_the_wire() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    store::initialize(&path, true).unwrap();
    let mut rpc = Client::start(&path).await;
    let result = rpc
        .request(
            "resources/read",
            json!({"uri":"workbench://skill/not-enabled"}),
        )
        .await;
    assert_eq!(result["error"]["code"], -32602, "{result}");
}
