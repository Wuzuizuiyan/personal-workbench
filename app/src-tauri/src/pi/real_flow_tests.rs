//! 真实 Rust scheduler → SQLite → 受管 Node/SDK → 本机假 OpenAI 端点的端到端验收。
//!
//! 这些用例默认 `#[ignore]`：必须单独进程、真实 runtime 与允许 spawn 的宿主执行。
//! 不要把它们混进假 Node 协议测试；它们覆盖 scheduler/DB/approval/lease/archive。
//!
//! 主环境建议：
//! `cargo test --lib --test real_flow_tests -- --ignored --exact --nocapture --test-threads=1`
//! 或逐个运行本文件中的 exact 测试名。

use crate::domain::model::{AgentPatch, AgentTask};
use crate::domain::{agent_tasks, agents, projects, sessions, todos};
use crate::pi::manager;
use crate::pi::scheduler::PiScheduler;
use crate::pi::{approvals, cancel, dispatch, grants, history, native, paths, runtime, tools, turns};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

const FIXTURE_KEY: &str = "fixture-key";
const FIXTURE_MODEL: &str = "fixture-model";

macro_rules! stage {
    ($name:expr) => {
        eprintln!("[real-flow] stage: {}", $name);
    };
}

struct EnvGuard {
    old: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    fn new() -> Self {
        Self { old: Vec::new() }
    }
    fn remember(&mut self, key: &str) {
        if self.old.iter().any(|(k, _)| k == key) {
            return;
        }
        self.old.push((key.to_string(), std::env::var_os(key)));
    }
    fn set(&mut self, key: &str, value: &str) {
        self.remember(key);
        std::env::set_var(key, value);
    }
    fn remove(&mut self, key: &str) {
        self.remember(key);
        std::env::remove_var(key);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.old.drain(..) {
            match value {
                Some(v) => std::env::set_var(&key, v),
                None => std::env::remove_var(&key),
            }
        }
    }
}

struct Fixture {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    base_url: String,
}

impl Fixture {
    fn start(agent_id: &str, todo_id: &str, project_id: &str) -> Self {
        let runtime_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        let node = runtime_root.join("node").join("node.exe");
        let helper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("test")
            .join("helpers")
            .join("host-http-fixture.mjs");
        assert!(node.is_file(), "missing bundled node: {}", node.display());
        assert!(helper.is_file(), "missing HTTP fixture: {}", helper.display());
        let mut child = Command::new(&node)
            .arg(&helper)
            .args([
                "--agent-id",
                agent_id,
                "--todo-id",
                todo_id,
                "--project-id",
                project_id,
                "--scope",
                "todos",
                "--model",
                FIXTURE_MODEL,
                "--slow-delay-ms",
                "2500",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("cannot spawn local HTTP fixture: {e}"));
        let stdin = child.stdin.take().expect("fixture stdin");
        let stdout = child.stdout.take().expect("fixture stdout");
        let mut stdout = BufReader::new(stdout);
        let mut line = String::new();
        stdout.read_line(&mut line).expect("fixture ready line");
        let ready: Value = serde_json::from_str(line.trim()).expect("fixture ready JSON");
        assert_eq!(ready["type"], "ready", "{ready}");
        let base_url = ready["base_url"]
            .as_str()
            .expect("fixture base_url")
            .to_string();
        Self { child, stdin, stdout, base_url }
    }

    fn query(&mut self) -> Value {
        self.stdin
            .write_all(b"{\"type\":\"query\"}\n")
            .expect("fixture query write");
        self.stdin.flush().expect("fixture query flush");
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).expect("fixture query line");
            assert!(n > 0, "fixture exited before query response");
            let value: Value = serde_json::from_str(line.trim()).expect("fixture query JSON");
            if value["type"] == "state" {
                return value;
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 只停止本测试 spawn 的子 PID；按本进程句柄，不按全机进程名。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct RealEnv {
    conn: Connection,
    db_path: PathBuf,
    agent_id: String,
    project_id: String,
    todo_id: String,
    fixture: Fixture,
    _env: EnvGuard,
    // 最后 drop：SQLite 连接与子进程先释放，再删临时目录。
    _tmp: tempfile::TempDir,
}

impl RealEnv {
    fn new(tag: &str) -> Self {
        let mut env = EnvGuard::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let db_path = tmp.path().join(format!("{tag}.db"));
        let pi_root = tmp.path().join("pi");
        let runtime_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        assert!(
            runtime_root.join("RUNTIME_MANIFEST.json").is_file(),
            "runtime missing: {}; sync/verify C pi-runtime first",
            runtime_root.display()
        );
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&pi_root).unwrap();
        env.set("WORKBENCH_DATA_DIR", &data.display().to_string());
        env.set("WORKBENCH_DB_PATH", &db_path.display().to_string());
        env.set("WORKBENCH_PI_ROOT", &pi_root.display().to_string());
        env.set("WORKBENCH_PI_RUNTIME", &runtime_root.display().to_string());
        env.set("WORKBENCH_PI_TEST_SKIP_ACL", "1");
        env.set("WORKBENCH_PI_TURN_TIMEOUT_SECS", "30");
        env.set("PI_OFFLINE", "1");
        env.remove("WORKBENCH_PI_TEST_FAKE_PROCESS");
        env.remove("PI_FAKE_TOOL");
        env.remove("PI_FAKE_RECORD");
        env.remove("PI_FAKE_MISSING");
        env.remove("PI_FAKE_REORDER");
        env.remove("PI_FAKE_ABORT_DELAY_MS");
        env.remove("WORKBENCH_PI_TEST_ABORT_FAIL");

        let _ = manager::init(None);
        manager::global().stop_all();

        // 先用正常连接跑迁移/seed，再使用无维护 gate 的 raw 连接驱动测试；
        // maintenance exclusive 用例必须能真正拿到独占。
        {
            let c = crate::db::open_initialized(&db_path).unwrap();
            drop(c);
        }
        let conn = crate::db::raw_connect(&db_path).unwrap();
        let ctx = crate::db::context(&conn);

        stage!("create project/todo/agent in real SQLite");
        let project = projects::create(&ctx, &format!("Fixture {tag}"), "#123456", None).unwrap();
        let todo = todos::create(
            &ctx,
            &todos::NewTodo {
                title: format!("Fixture todo {tag}"),
                project_id: Some(project.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let agent = agents::create(
            &conn,
            &agents::NewAgent {
                name: format!("Fixture Agent {tag}"),
                kind: "pi".into(),
                config_json: Some(
                    r#"{"provider":"fake","model":"fixture-model","base_url":"http://127.0.0.1:1/v1","api":"openai-completions","thinking_level":"off"}"#
                        .into(),
                ),
                enabled: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

        stage!("start local HTTP fixture");
        let fixture = Fixture::start(&agent.id, &todo.id, &project.id);
        let config = json!({
            "provider": "fake",
            "model": FIXTURE_MODEL,
            "base_url": fixture.base_url,
            "api": "openai-completions",
            "thinking_level": "off"
        });
        agents::update(
            &conn,
            &agent.id,
            &AgentPatch {
                config_json: Some(config.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        stage!("manager.set_credential -> real Node configure/set_credential");
        manager::global()
            .set_credential(&conn, &agent.id, FIXTURE_KEY)
            .unwrap();

        Self {
            conn,
            db_path,
            agent_id: agent.id,
            project_id: project.id,
            todo_id: todo.id,
            fixture,
            _env: env,
            _tmp: tmp,
        }
    }

    fn session(&self) -> String {
        sessions::create(
            &self.conn,
            &sessions::NewSession {
                agent_id: self.agent_id.clone(),
                project_id: Some(self.project_id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    }
}

impl Drop for RealEnv {
    fn drop(&mut self) {
        // 只停本测试经 manager 启动的 host；host drop 自己终止其子 PID。
        manager::global().stop_all();
        // 防止 SQLite 连接未释放导致 TempDir 清理失败。
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

fn run_once_until(conn: &Connection, sched: &PiScheduler, turn_id: &str, terminal: &[&str]) -> turns::PiTurn {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let t = turns::get(conn, turn_id).unwrap();
        if terminal.contains(&t.status.as_str()) {
            return t;
        }
        assert!(
            matches!(t.status.as_str(), turns::QUEUED | turns::RUNNING | turns::AWAITING_APPROVAL),
            "turn {turn_id} unexpected status {} (error={:?})",
            t.status,
            t.error
        );
        if Instant::now() > deadline {
            panic!("turn {turn_id} timeout at status {}", t.status);
        }
        let progressed = sched.run_once(conn).unwrap();
        if !progressed {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn run_task_until_done(conn: &Connection, sched: &PiScheduler, task_id: &str) -> AgentTask {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let task = agent_tasks::get(conn, task_id).unwrap();
        if matches!(task.status.as_str(), "done" | "failed" | "timeout" | "cancelled" | "interrupted") {
            return task;
        }
        if Instant::now() > deadline {
            panic!("task {task_id} timeout at status {}", task.status);
        }
        let progressed = sched.run_once(conn).unwrap();
        if !progressed {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn approve_tool(conn: &Connection, approval_id: &str) {
    crate::domain::with_immediate_tx(conn, |tx| {
        if !approvals::cas_resolve(tx, approval_id, true)? {
            return Err(crate::domain::validation("approval was already resolved"));
        }
        let a = approvals::get(tx, approval_id)?;
        tools::execute_approved(tx, &a)?;
        Ok(())
    })
    .unwrap();
}

fn pending_tool_approval(conn: &Connection, session_id: &str) -> approvals::Approval {
    approvals::list(conn, Some(session_id))
        .unwrap()
        .into_iter()
        .find(|a| a.kind == "tool" && a.status == approvals::PENDING)
        .unwrap_or_else(|| panic!("no pending tool approval for {session_id}"))
}

fn enqueue(conn: &Connection, session_id: &str, text: &str, kind: &str) -> String {
    turns::enqueue(conn, session_id, text, kind, None).unwrap().id
}

#[test]
#[ignore]
fn real_scheduler_query_and_consecutive_turns() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut env = RealEnv::new("query");
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());

    // R11：第二问必须在第一轮尚未完成时已经入队，才能覆盖连续输入串线。
    stage!("enqueue both inputs before turn 1 starts");
    let t1 = enqueue(&env.conn, &sid, "[fixture:query:q1] 第一问：今天待办", "chat");
    let t2 = enqueue(&env.conn, &sid, "[fixture:query:q2] 第二问：再查一次", "chat");

    stage!("consecutive turn 1: real SDK query");
    let t1 = run_once_until(&env.conn, &sched, &t1, &[turns::COMPLETED]);
    assert_eq!(t1.status, turns::COMPLETED, "{:?}", t1.error);

    stage!("consecutive turn 2: same session, second question");
    let t2 = run_once_until(&env.conn, &sched, &t2, &[turns::COMPLETED]);
    assert_eq!(t2.status, turns::COMPLETED, "{:?}", t2.error);

    let state = env.fixture.query();
    // 每轮 query 工具调用 + 收到 tool result 后 final，各 2 次 HTTP；两轮共 4 次，不是重复轮。
    assert_eq!(state["requests"], 4, "{state}");
    let texts = state["request_user_texts"].as_array().expect("request_user_texts");
    let group = |case: &str| -> Vec<&Value> {
        texts
            .iter()
            .filter(|entry| entry["case"].as_str() == Some(case))
            .collect()
    };
    let q1 = group("query:q1");
    let q2 = group("query:q2");
    assert_eq!(q1.len(), 2, "first turn must have tool + final requests: {state}");
    assert_eq!(q2.len(), 2, "second turn must have tool + final requests: {state}");
    assert!(q1.iter().all(|entry| {
        entry["user_texts"].as_array().unwrap().iter().all(|v| {
            let s = v.as_str().unwrap_or("");
            !s.contains("第二问")
        })
    }), "first turn leaked second question: {state}");
    assert!(q2.iter().all(|entry| {
        entry["user_texts"].as_array().unwrap().iter().any(|v| {
            v.as_str().unwrap_or("").contains("第二问")
        })
    }), "second turn did not carry second question: {state}");
    assert_eq!(state["aborted"], 0);
    assert_eq!(state["auth_failures"], 0);

    let session = sessions::get(&env.conn, &sid).unwrap();
    let native_ref = session.native_session_ref.expect("native ref");
    let agent_paths = paths::agent_paths(&env.agent_id).unwrap();
    let h = native::read(&agent_paths, &sid, Some(native_ref.as_str())).unwrap();
    assert_eq!(
        h.messages.iter().filter(|m| m.role == "user").count(),
        2,
        "native user messages must remain exactly two: {h:?}"
    );
}

/// 普通写按真实会话授权面板契约：未授权拒绝并提示；GUI 授权 scope 后通过；
/// 撤权后再次拒绝。不要求普通 write 自动生成逐次审批卡（审批只用于 delete/dispatch）。
#[test]
#[ignore]
fn real_scheduler_ordinary_write_uses_session_grant_and_revoke() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = RealEnv::new("ordinary-grant");
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());
    let before: i64 = env.conn.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0)).unwrap();

    stage!("ordinary create without session grant: reject, no approval card, no todo");
    let t1 = enqueue(&env.conn, &sid, "[fixture:ordinary-create:create1] 创建一条待办", "chat");
    let t1 = run_once_until(&env.conn, &sched, &t1, &[turns::COMPLETED]);
    assert_eq!(t1.status, turns::COMPLETED, "{:?}", t1.error);
    assert!(approvals::pending_for_session(&env.conn, &sid).unwrap().is_empty(), "ordinary write must not create approval card");
    let after_denied: i64 = env.conn.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0)).unwrap();
    assert_eq!(after_denied, before, "unauthorized create must not write todo");
    let native = native::read(
        &paths::agent_paths(&env.agent_id).unwrap(),
        &sid,
        sessions::get(&env.conn, &sid).unwrap().native_session_ref.as_deref(),
    )
    .unwrap();
    assert!(
        native.messages.iter().filter(|m| m.role == "tool").any(|m| m.content.contains("未授予")),
        "unauthorized write must return explicit session-grant hint: {native:?}"
    );

    stage!("GUI grants todos scope; ordinary create succeeds");
    grants::set_scopes(&env.conn, &sid, &["todos".into()], "gui", None).unwrap();
    let t2 = enqueue(&env.conn, &sid, "[fixture:ordinary-create:create2] 再创建一条", "chat");
    let t2 = run_once_until(&env.conn, &sched, &t2, &[turns::COMPLETED]);
    assert_eq!(t2.status, turns::COMPLETED, "{:?}", t2.error);
    let after_grant: i64 = env.conn.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0)).unwrap();
    assert_eq!(after_grant, before + 1, "authorized create must add exactly one todo");
    assert!(approvals::pending_for_session(&env.conn, &sid).unwrap().is_empty());

    stage!("revoke todos scope; ordinary create is rejected again");
    grants::revoke_all(&env.conn, &sid).unwrap();
    let t3 = enqueue(&env.conn, &sid, "[fixture:ordinary-create:create3] 再创建一条", "chat");
    let t3 = run_once_until(&env.conn, &sched, &t3, &[turns::COMPLETED]);
    assert_eq!(t3.status, turns::COMPLETED, "{:?}", t3.error);
    let after_revoke: i64 = env.conn.query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0)).unwrap();
    assert_eq!(after_revoke, after_grant, "revoked session must reject ordinary write");
    assert!(approvals::pending_for_session(&env.conn, &sid).unwrap().is_empty());
}

#[test]
#[ignore]
fn real_scheduler_dispatch_approval_grants_and_revokes_scope() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = RealEnv::new("dispatch");
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());

    stage!("dispatch needs explicit approval");
    let t = enqueue(&env.conn, &sid, "[fixture:dispatch-needs-approval:dispatch1] 派发任务", "chat");
    assert!(sched.run_once(&env.conn).unwrap());
    let turn = turns::get(&env.conn, &t).unwrap();
    assert_eq!(turn.status, turns::AWAITING_APPROVAL, "{:?}", turn.error);
    let approval = pending_tool_approval(&env.conn, &sid);
    assert_eq!(approval.tool_name.as_deref(), Some("workbench_dispatch_task"));

    stage!("approve dispatch; source turn resumes");
    approve_tool(&env.conn, &approval.id);
    let source = run_once_until(&env.conn, &sched, &t, &[turns::COMPLETED]);
    assert_eq!(source.status, turns::COMPLETED, "{:?}", source.error);
    let tasks = agent_tasks::list(&env.conn, None, Some(&env.todo_id)).unwrap();
    let active: Vec<_> = tasks.iter().filter(|x| matches!(x.status.as_str(), "queued" | "running" | "awaiting_approval")).collect();
    assert_eq!(active.len(), 1, "one active task expected: {tasks:?}");
    let task = active[0].clone();
    let exec_sid = task.execution_session_id.clone().expect("execution session");
    assert_eq!(
        grants::active_scopes(&env.conn, &exec_sid).unwrap(),
        vec!["todos".to_string()],
        "task execution session must get exactly the approved scope"
    );
    let duplicate = dispatch::request_approval(
        &env.conn,
        &dispatch::DispatchRequest {
            agent_id: env.agent_id.clone(),
            prompt: "duplicate dispatch".into(),
            todo_id: Some(env.todo_id.clone()),
            source_session_id: None,
            project_id: Some(env.project_id.clone()),
            scopes: vec!["todos".into()],
        },
        dispatch::SOURCE_MCP,
    );
    assert!(duplicate.is_err(), "duplicate dispatch for same todo must be rejected while active");

    stage!("run task; grant must be revoked at terminal");
    let done = run_task_until_done(&env.conn, &sched, &task.id);
    assert!(matches!(done.status.as_str(), "done" | "failed" | "timeout"), "{done:?}");
    assert!(
        grants::active_scopes(&env.conn, &exec_sid).unwrap().is_empty(),
        "task grant must be revoked after terminal: {done:?}"
    );
}

#[test]
#[ignore]
fn real_scheduler_cross_connection_cancel_and_late_result() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = RealEnv::new("cancel");
    let sid_a = env.session();
    let sid_b = env.session();
    let sched = PiScheduler::new(env.db_path.clone());

    stage!("A awaits delete approval; B query completes while worker released");
    let t_a = enqueue(&env.conn, &sid_a, "[fixture:delete-needs-approval:del1] 删除夹具待办", "chat");
    assert!(sched.run_once(&env.conn).unwrap());
    assert_eq!(turns::get(&env.conn, &t_a).unwrap().status, turns::AWAITING_APPROVAL);
    let approval = pending_tool_approval(&env.conn, &sid_a);
    let t_b = enqueue(&env.conn, &sid_b, "[fixture:query:b1] B 查询", "chat");
    let t_b = run_once_until(&env.conn, &sched, &t_b, &[turns::COMPLETED]);
    assert_eq!(t_b.status, turns::COMPLETED);
    assert_eq!(turns::get(&env.conn, &t_a).unwrap().status, turns::AWAITING_APPROVAL);

    stage!("cross-connection cancel A through shared cancel domain");
    let conn2 = crate::db::raw_connect(&env.db_path).unwrap();
    cancel::cancel_turn(&conn2, &sid_a, &t_a, "cross-connection test cancel").unwrap();
    assert_eq!(turns::get(&conn2, &t_a).unwrap().status, turns::ABORTED);
    assert_eq!(t_b.status, turns::COMPLETED, "B must be unaffected");
    sched.run_once(&env.conn).unwrap();
    let host = manager::global().get(&env.agent_id).expect("agent host");
    assert!(host.active_turns().is_empty(), "A abort must release its native lease; active={:?}", host.active_turns());

    stage!("late tool_result cannot change DB terminal");
    let call_id: String = env
        .conn
        .query_row(
            "SELECT call_id FROM tool_executions WHERE approval_id=?1 ORDER BY rowid DESC LIMIT 1",
            [&approval.id],
            |r| r.get(0),
        )
        .unwrap();
    let late = host.call(
        "tool_result",
        Some(json!({"call_id": call_id, "text": "late", "is_error": false, "details": null})),
        Some(&sid_a),
        Some(&t_a),
        Duration::from_secs(5),
    );
    assert!(late.is_err(), "late tool_result must be rejected after abort: {late:?}");
    assert_eq!(turns::get(&env.conn, &t_a).unwrap().status, turns::ABORTED);

    stage!("maintenance exclusive snapshot sees stable native hash");
    let session = sessions::get(&env.conn, &sid_a).unwrap();
    let native_ref = session.native_session_ref.expect("native ref for A");
    let native_file = paths::agent_paths(&env.agent_id).unwrap().session_dir.join(native_ref);
    assert!(native_file.is_file(), "native file missing: {}", native_file.display());
    let gate = crate::db::access::exclusive(&env.db_path, Duration::from_secs(5), None).unwrap();
    let h1 = runtime::sha256_file(&native_file).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let h2 = runtime::sha256_file(&native_file).unwrap();
    drop(gate);
    assert_eq!(h1, h2, "native file changed during maintenance exclusive");
}

#[test]
#[ignore]
fn real_scheduler_cancel_a_does_not_clear_slow_b_lease() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = RealEnv::new("cancel-slow");
    let sid_a = env.session();
    let sid_b = env.session();
    let sched = PiScheduler::new(env.db_path.clone());

    stage!("A awaiting approval");
    let t_a = enqueue(&env.conn, &sid_a, "[fixture:delete-needs-approval:slow-a] 删除", "chat");
    assert!(sched.run_once(&env.conn).unwrap());
    assert_eq!(turns::get(&env.conn, &t_a).unwrap().status, turns::AWAITING_APPROVAL);
    let _approval = pending_tool_approval(&env.conn, &sid_a);

    stage!("B slow network in scheduler worker");
    let t_b = enqueue(&env.conn, &sid_b, "[fixture:slow:slow-b] 慢网络", "chat");
    let db_path = env.db_path.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_worker = stop.clone();
    let worker = std::thread::spawn(move || {
        let conn = crate::db::raw_connect(&db_path).unwrap();
        let sched = PiScheduler::new(db_path);
        while !stop_worker.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = sched.run_once(&conn);
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if turns::get(&env.conn, &t_b).unwrap().status == turns::RUNNING {
            break;
        }
        assert!(Instant::now() < deadline, "B did not enter running");
        std::thread::sleep(Duration::from_millis(20));
    }

    stage!("cancel A while B slow; B lease must survive");
    let conn2 = crate::db::raw_connect(&env.db_path).unwrap();
    cancel::cancel_turn(&conn2, &sid_a, &t_a, "cancel A while B slow").unwrap();
    assert_eq!(turns::get(&conn2, &t_b).unwrap().status, turns::RUNNING);
    let host = manager::global().get(&env.agent_id).expect("host");
    let active = host.active_turns();
    assert!(
        active.iter().any(|(sid, tid)| sid == &sid_b && tid == &t_b),
        "B lease was cleared by cancel A: {active:?}"
    );

    // 等 B 的慢响应完成；worker 再收敛 A。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = turns::get(&env.conn, &t_b).unwrap().status;
        if status == turns::COMPLETED {
            break;
        }
        assert!(Instant::now() < deadline, "B slow turn timeout at {status}");
        std::thread::sleep(Duration::from_millis(30));
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    worker.join().unwrap();
    // B 完成；A 的 DB 终态已取消，worker 的下一 tick 或本 tick 应已 abort/释放。
    let deadline = Instant::now() + Duration::from_secs(5);
    while host
        .active_turns()
        .iter()
        .any(|(sid, tid)| sid == &sid_a && tid == &t_a)
    {
        assert!(Instant::now() < deadline, "A lease did not release");
        let _ = sched.run_once(&env.conn);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(turns::get(&env.conn, &t_b).unwrap().status, turns::COMPLETED);
    assert_eq!(turns::get(&env.conn, &t_a).unwrap().status, turns::ABORTED);
}

#[test]
#[ignore]
fn real_scheduler_archive_awaiting_session_once_and_revoke() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = RealEnv::new("archive");
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());
    grants::set_scopes(&env.conn, &sid, &["todos".into()], "gui", None).unwrap();

    stage!("awaiting delete + queued follow-up");
    let active = enqueue(&env.conn, &sid, "[fixture:delete-needs-approval:archive1] 删除夹具待办", "chat");
    assert!(sched.run_once(&env.conn).unwrap());
    assert_eq!(turns::get(&env.conn, &active).unwrap().status, turns::AWAITING_APPROVAL);
    let queued = enqueue(&env.conn, &sid, "[fixture:query:archiveq] 排队问题", "chat");
    assert_eq!(turns::get(&env.conn, &queued).unwrap().status, turns::QUEUED);

    stage!("archive_session(stop_confirmed=true): abort/revoke/queued cancel/summary once");
    let archived = history::archive_session(&env.conn, &sid, true).unwrap();
    assert_eq!(archived.status, "archived");
    assert_eq!(turns::get(&env.conn, &active).unwrap().status, turns::ABORTED);
    assert_eq!(turns::get(&env.conn, &queued).unwrap().status, turns::ABORTED);
    assert!(approvals::pending_for_session(&env.conn, &sid).unwrap().is_empty());
    assert!(grants::active_scopes(&env.conn, &sid).unwrap().is_empty());
    let summary_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM report_sections WHERE id=?1",
            [format!("pi-archive-{sid}")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(summary_count, 1, "archive summary must be appended exactly once");
    let h = history::history(&env.conn, &sid).unwrap();
    assert!(h.messages.iter().any(|m| m.content.contains("删除夹具待办")), "{h:?}");
    let archived_again = history::archive_session(&env.conn, &sid, true).unwrap();
    assert_eq!(archived_again.status, "archived");
    let summary_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM report_sections WHERE id=?1",
            [format!("pi-archive-{sid}")],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(summary_count, 1, "repeat archive must not append a second summary");
}

#[test]
#[ignore]
fn real_scheduler_restart_interrupts_running_and_queued_without_replay() {
    let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::TempDir::new().unwrap();
    let mut env = EnvGuard::new();
    env.set("WORKBENCH_DATA_DIR", &tmp.path().join("data").display().to_string());
    env.set("WORKBENCH_DB_PATH", &tmp.path().join("restart.db").display().to_string());
    env.set("WORKBENCH_PI_ROOT", &tmp.path().join("pi").display().to_string());
    let db_path = tmp.path().join("restart.db");
    {
        let c = crate::db::open_initialized(&db_path).unwrap();
        drop(c);
    }
    let conn = crate::db::raw_connect(&db_path).unwrap();
    let agent = agents::create(
        &conn,
        &agents::NewAgent {
            name: "Restart Agent".into(),
            kind: "pi".into(),
            config_json: Some(r#"{"provider":"fake","model":"fixture-model","base_url":"http://127.0.0.1:1/v1"}"#.into()),
            enabled: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let sid = sessions::create(
        &conn,
        &sessions::NewSession {
            agent_id: agent.id,
            ..Default::default()
        },
    )
    .unwrap()
    .id;

    stage!("one completed turn, one claimed running and one queued");
    let completed = enqueue(&conn, &sid, "restart completed", "chat");
    assert!(turns::claim(&conn, &completed).unwrap());
    assert!(turns::finish(&conn, &completed, turns::COMPLETED, None).unwrap());
    let running = enqueue(&conn, &sid, "restart running", "chat");
    assert!(turns::claim(&conn, &running).unwrap());
    let queued = enqueue(&conn, &sid, "restart queued", "chat");
    assert_eq!(turns::get(&conn, &queued).unwrap().status, turns::QUEUED);

    stage!("startup owner interrupts active/queued, keeps completed, no model replay");
    let sched = PiScheduler::new(db_path.clone());
    let stop = sched.stop_flag();
    let handle = sched.start().unwrap();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    handle.join().unwrap();
    assert_eq!(turns::get(&conn, &running).unwrap().status, turns::INTERRUPTED);
    assert_eq!(turns::get(&conn, &queued).unwrap().status, turns::INTERRUPTED);
    assert_eq!(turns::get(&conn, &completed).unwrap().status, turns::COMPLETED);
}
