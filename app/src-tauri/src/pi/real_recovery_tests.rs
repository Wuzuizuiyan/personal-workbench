//! 真实恢复 E2E：真实 SQLite + 真实 Pi Host/Node SDK + 本机 HTTP fixture。
//!
//! 这些用例默认 `#[ignore]`，必须逐个独立进程运行。它们不使用 fake Host，
//! 断言实际 SDK/Node 协议、SQLite 台账、native 文件与 H `PiScheduler` 的接线。
//!
//! 运行前必须提供 C 的 runtime 与 fixture（不改 C worktree）：
//! `REAL_RECOVERY_RUNTIME=<closeout-pi>/app/pi-runtime/runtime`
//! `REAL_RECOVERY_FIXTURE=<closeout-pi>/app/pi-runtime/test/helpers/host-http-fixture.mjs`
//!
//! 主环境逐项：
//! `cargo test --lib pi::real_recovery_tests::real_recovery_committed_result_after_node_loss -- --ignored --exact --nocapture --test-threads=1`
//! `cargo test --lib pi::real_recovery_tests::real_recovery_continue_ack_lost_using_real_host -- --ignored --exact --nocapture --test-threads=1`

use crate::domain::{agents, projects, sessions, todos};
use crate::pi::history;
use crate::pi::host::Host;
use crate::pi::manager;
use crate::pi::recovery::{
    self, ACTION_RECOVER_SUCCESS, ContinueTurnAck, RecoverToolResultsAck,
    RecoverToolResultsRequest, RecoveryDecision, RecoveryHost, TurnStateAck,
};
use crate::pi::recovery_host::HostRecovery;
use crate::pi::scheduler::PiScheduler;
use crate::pi::{approvals, tools, turns};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::cell::Cell;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FIXTURE_KEY: &str = "fixture-key";
const FIXTURE_MODEL: &str = "fixture-model";

macro_rules! stage {
    ($name:expr) => {
        eprintln!("[real-recovery] stage: {}", $name);
    };
}

fn runtime_root() -> PathBuf {
    if let Some(v) = std::env::var_os("REAL_RECOVERY_RUNTIME") {
        return PathBuf::from(v);
    }
    let fallback = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("pi-runtime")
        .join("runtime");
    assert!(
        fallback.join("RUNTIME_MANIFEST.json").is_file(),
        "real recovery E2E requires REAL_RECOVERY_RUNTIME pointing at C runtime; fallback missing: {}",
        fallback.display()
    );
    fallback
}

fn fixture_helper(runtime: &Path) -> PathBuf {
    if let Some(v) = std::env::var_os("REAL_RECOVERY_FIXTURE") {
        return PathBuf::from(v);
    }
    let fallback = runtime
        .parent()
        .expect("runtime parent")
        .join("test")
        .join("helpers")
        .join("host-http-fixture.mjs");
    assert!(
        fallback.is_file(),
        "real recovery E2E requires REAL_RECOVERY_FIXTURE; fallback missing: {}",
        fallback.display()
    );
    fallback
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
    fn start(runtime: &Path, helper: &Path, agent_id: &str, todo_id: &str, project_id: &str) -> Self {
        let node = runtime.join("node").join("node.exe");
        assert!(node.is_file(), "missing bundled node: {}", node.display());
        assert!(helper.is_file(), "missing HTTP fixture: {}", helper.display());
        let mut child = Command::new(&node)
            .arg(helper)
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
                "--delay-ms",
                "350",
                "--slow-delay-ms",
                "1200",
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
        Self {
            child,
            stdin,
            stdout,
            base_url,
        }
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
        // 只停止本测试 spawn 的 fixture 子 PID；按本进程句柄，不按全机进程名。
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
        stage!("RealEnv::new begin");
        let runtime = runtime_root();
        let helper = fixture_helper(&runtime);
        let mut env = EnvGuard::new();
        let tmp = tempfile::TempDir::new().unwrap();
        let data = tmp.path().join("data");
        let db_path = tmp.path().join(format!("{tag}.db"));
        let pi_root = tmp.path().join("pi");
        assert!(
            runtime.join("RUNTIME_MANIFEST.json").is_file(),
            "runtime missing: {}; set REAL_RECOVERY_RUNTIME to C runtime",
            runtime.display()
        );
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&pi_root).unwrap();
        env.set("WORKBENCH_DATA_DIR", &data.display().to_string());
        env.set("WORKBENCH_DB_PATH", &db_path.display().to_string());
        env.set("WORKBENCH_PI_ROOT", &pi_root.display().to_string());
        env.set("WORKBENCH_PI_RUNTIME", &runtime.display().to_string());
        env.set("WORKBENCH_PI_TEST_SKIP_ACL", "1");
        env.set("WORKBENCH_PI_TURN_TIMEOUT_SECS", "45");
        env.set("PI_OFFLINE", "1");
        env.remove("WORKBENCH_PI_TEST_FAKE_PROCESS");
        env.remove("PI_FAKE_TOOL");
        env.remove("PI_FAKE_RECORD");
        env.remove("PI_FAKE_MISSING");
        env.remove("PI_FAKE_REORDER");
        env.remove("PI_FAKE_ABORT_DELAY_MS");
        env.remove("WORKBENCH_PI_TEST_ABORT_FAIL");

        stage!("manager init/stop");
        let _ = manager::init(None);
        manager::global().stop_all();

        stage!("open initialized db");
        {
            let c = crate::db::open_initialized(&db_path).unwrap();
            drop(c);
        }
        let conn = crate::db::raw_connect(&db_path).unwrap();
        let ctx = crate::db::context(&conn);

        stage!("seed project/todo/agent");
        let project = projects::create(&ctx, &format!("Recovery {tag}"), "#123456", None).unwrap();
        let todo = todos::create(
            &ctx,
            &todos::NewTodo {
                title: format!("Recovery todo {tag}"),
                project_id: Some(project.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let agent = agents::create(
            &conn,
            &agents::NewAgent {
                name: format!("Recovery Agent {tag}"),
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
        stage!("spawn HTTP fixture");
        let fixture = Fixture::start(&runtime, &helper, &agent.id, &todo.id, &project.id);
        stage!("fixture ready; configure credential");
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
            &crate::domain::model::AgentPatch {
                config_json: Some(config.to_string()),
                ..Default::default()
            },
        )
        .unwrap();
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
        manager::global().stop_all();
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
}

fn enqueue(conn: &Connection, sid: &str, prompt: &str) -> String {
    turns::enqueue(conn, sid, prompt, "chat", None).unwrap().id
}

fn pending_tool_approval(conn: &Connection, sid: &str) -> approvals::Approval {
    approvals::list(conn, Some(sid))
        .unwrap()
        .into_iter()
        .find(|a| a.kind == "tool" && a.status == approvals::PENDING)
        .unwrap_or_else(|| panic!("no pending tool approval for {sid}"))
}

fn approve_tool(conn: &Connection, approval_id: &str) {
    crate::domain::with_immediate_tx(conn, |tx| {
        if !approvals::cas_resolve(tx, approval_id, true)? {
            return Err(crate::domain::validation("approval was already resolved"));
        }
        let approval = approvals::get(tx, approval_id)?;
        tools::execute_approved(tx, &approval)?;
        Ok(())
    })
    .unwrap();
}

/// 真实 Host 启动后必须显式 open_session 原 native；`manager.ensure` 只完成
/// configure/credential，不打开会话。Rust scheduler 的 ensure_native_session
/// 是私有实现，这里用同一真实协议参数复刻测试侧打开动作。
fn open_native_session(conn: &Connection, host: &Host, session_id: &str) -> anyhow::Result<()> {
    let session = sessions::get(conn, session_id)?;
    let agent = agents::get(conn, &session.agent_id)?;
    let system_prompt =
        tools::system_prompt(conn, &agent.name, session.project_id.as_deref())?;
    let tools: Vec<&str> = tools::TOOLS.to_vec();
    let opened = host.call(
        "open_session",
        Some(json!({
            "session_id": session_id,
            "tools": tools,
            "system_prompt": system_prompt,
        })),
        None,
        None,
        Duration::from_secs(30),
    )?;
    if let Some(file) = opened.get("native_file").and_then(Value::as_str) {
        sessions::set_native_ref(conn, session_id, Some(file))?;
    }
    Ok(())
}

fn run_once_until(
    conn: &Connection,
    sched: &PiScheduler,
    turn_id: &str,
    terminal: &[&str],
) -> turns::PiTurn {
    run_until_status(conn, sched, turn_id, terminal)
}

fn run_until_status(
    conn: &Connection,
    sched: &PiScheduler,
    turn_id: &str,
    wanted: &[&str],
) -> turns::PiTurn {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let turn = turns::get(conn, turn_id).unwrap();
        if wanted.contains(&turn.status.as_str()) {
            return turn;
        }
        assert!(
            !matches!(turn.status.as_str(), turns::ABORTED | turns::ERROR),
            "turn {turn_id} reached unexpected {} error={:?}",
            turn.status,
            turn.error
        );
        if Instant::now() > deadline {
            panic!("turn {turn_id} timeout at status {}", turn.status);
        }
        let progressed = sched.run_once(conn).unwrap();
        if !progressed {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// 产生真实已提交业务写 + succeeded 台账，但故意杀掉受管 Node，不让 tool_result 回传。
fn committed_delete_without_tool_result(tag: &str) -> (RealEnv, String, String, String) {
    let env = RealEnv::new(tag);
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());
    let prompt = format!("[fixture:delete-needs-approval:{tag}] 删除夹具待办");
    let turn_id = enqueue(&env.conn, &sid, &prompt);
    assert!(sched.run_once(&env.conn).unwrap());
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::AWAITING_APPROVAL
    );
    let approval = pending_tool_approval(&env.conn, &sid);
    approve_tool(&env.conn, &approval.id);

    let (call_id, status): (String, String) = env
        .conn
        .query_row(
            "SELECT call_id, status FROM tool_executions WHERE turn_id=?1",
            [&turn_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "succeeded", "business/ledger must already be committed");
    let deleted: i64 = env
        .conn
        .query_row("SELECT deleted FROM todos WHERE id=?1", [&env.todo_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(deleted, 1, "approved delete must have committed exactly once");

    // 真实受管子进程；杀 PID 并移除 Manager 句柄，模拟宿主进程消失。
    let host = manager::global()
        .get(&env.agent_id)
        .expect("managed host before loss");
    host.kill().unwrap();
    manager::global().stop_agent(&env.agent_id);
    assert!(
        manager::global().get(&env.agent_id).is_none(),
        "dead host handle must be removed before restart; manager still holds it"
    );

    // 通过真实 startup 收敛语义标 interrupted；新 Host 由后续调度重新打开 native。
    turns::interrupt_running(&env.conn, "real recovery test restart").unwrap();
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::INTERRUPTED,
        "startup must interrupt the awaiting turn"
    );
    (env, sid, turn_id, call_id)
}

#[test]
#[ignore]
fn real_recovery_committed_result_after_node_loss() {
    let _lock = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    stage!("produce real tool_request, commit business+ledger, kill Node before tool_result");
    let (mut env, sid, turn_id, call_id) = committed_delete_without_tool_result("committed-loss");
    let before_turns: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM pi_turns", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before_turns, 1);

    stage!("real GUI preview -> enqueue (no GUI continue)");
    let preview = recovery::preview_turn(&env.conn, &sid, &turn_id).unwrap_or_else(|e| {
        panic!(
            "H preview failed for committed/succeeded result without native toolResult: {e:#}; \
             this is the production gap the real E2E must expose"
        )
    });
    assert!(
        preview.can_confirm,
        "H integration gap: committed succeeded result without native toolResult is not confirmable; conflicts={:?}",
        preview.conflicts
    );
    let decision = RecoveryDecision {
        call_id: call_id.clone(),
        action: ACTION_RECOVER_SUCCESS.into(),
    };
    let enq = recovery::enqueue_recovery(
        &env.conn,
        &sid,
        &turn_id,
        &preview.preview_fingerprint,
        &[decision],
    )
    .unwrap_or_else(|e| panic!("H enqueue recovery failed: {e:#}"));
    assert_eq!(enq.status, "queued", "{enq:?}");

    stage!("H PiScheduler.run_once must drive recovery; GUI must not continue");
    let sched = PiScheduler::new(env.db_path.clone());
    let final_turn = run_once_until(&env.conn, &sched, &turn_id, &[turns::COMPLETED]);
    assert_eq!(final_turn.status, turns::COMPLETED, "{:?}", final_turn.error);

    stage!("assert one business write, one same turn/user, receipt resolved, final answer");
    let todos_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0))
        .unwrap();
    let deleted_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM todos WHERE deleted=1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(todos_count, 1, "recovery must not create/delete a second todo");
    assert_eq!(deleted_count, 1);

    let turns_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM pi_turns", [], |r| r.get(0))
        .unwrap();
    assert_eq!(turns_count, 1, "recovery must not add a user turn");
    let h = history::history(&env.conn, &sid).unwrap();
    let user_messages = h
        .messages
        .iter()
        .filter(|m| m.role == "user" && m.turn_id.as_deref() == Some(turn_id.as_str()))
        .count();
    assert_eq!(user_messages, 1, "recovery must not resend/add the user message: {h:?}");
    assert!(
        h.messages
            .iter()
            .any(|m| m.role == "assistant" && m.content.contains("未自行声明工具操作成功")),
        "final assistant answer missing after real continue: {h:?}"
    );

    let exec_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_executions WHERE turn_id=?1",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(exec_count, 1, "recovery must not repeat the tool write");
    let recovered: Option<String> = env
        .conn
        .query_row(
            "SELECT recovered_at FROM tool_executions WHERE call_id=?1",
            [&call_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(recovered.is_some(), "execution must be marked recovered");
    let batch_state: String = env
        .conn
        .query_row(
            "SELECT state FROM tool_recovery_batches WHERE turn_id=?1 ORDER BY created_at DESC LIMIT 1",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(batch_state, "resolved");
    assert_eq!(
        crate::pi::executions::unrecovered_for_session(&env.conn, &sid).unwrap(),
        0
    );

    let state = env.fixture.query();
    assert_eq!(state["requests"], 2, "expected initial tool request + one continue, no duplicate turn: {state}");
    assert_eq!(state["aborted"], 0, "{state}");

    stage!("late cancel must not resurrect a completed turn");
    assert!(!turns::cancel(&env.conn, &sid, &turn_id, "late cancel").unwrap());
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::COMPLETED
    );
}

/// 真实 `HostRecovery` 外层适配：真实 `continue_turn` 已返回后，故意向 domain
/// 返回 transport error，模拟“请求已送达、应答丢失”。不修改 Node/生产 Host。
struct LossyRealRecovery<'a> {
    host: &'a Host,
    lose_continue: Cell<bool>,
}

impl RecoveryHost for LossyRealRecovery<'_> {
    fn get_turn_state(&self, session_id: &str, turn_id: &str) -> anyhow::Result<TurnStateAck> {
        HostRecovery { host: self.host }.get_turn_state(session_id, turn_id)
    }

    fn recover_tool_results(
        &self,
        request: &RecoverToolResultsRequest,
    ) -> anyhow::Result<RecoverToolResultsAck> {
        HostRecovery { host: self.host }.recover_tool_results(request)
    }

    fn continue_turn(
        &self,
        session_id: &str,
        turn_id: &str,
        resume: bool,
    ) -> anyhow::Result<ContinueTurnAck> {
        let ack = HostRecovery { host: self.host }.continue_turn(session_id, turn_id, resume)?;
        if self.lose_continue.replace(false) {
            return Err(anyhow::anyhow!(
                "simulated transport loss after real continue_turn was accepted"
            ));
        }
        Ok(ack)
    }
}

#[test]
#[ignore]
fn real_recovery_continue_ack_lost_using_real_host() {
    let _lock = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    stage!("real committed result, Node stopped, reopen native");
    let (mut env, sid, turn_id, call_id) = committed_delete_without_tool_result("ack-loss");

    let preview = recovery::preview_turn(&env.conn, &sid, &turn_id).unwrap();
    assert!(
        preview.can_confirm,
        "H integration gap: committed succeeded result not confirmable: {:?}",
        preview.conflicts
    );
    let decision = RecoveryDecision {
        call_id: call_id.clone(),
        action: ACTION_RECOVER_SUCCESS.into(),
    };
    let enq = recovery::enqueue_recovery(
        &env.conn,
        &sid,
        &turn_id,
        &preview.preview_fingerprint,
        &[decision.clone()],
    )
    .unwrap();

    stage!("real HostRecovery + real continue, then lossy transport error");
    let host: Arc<Host> = manager::global()
        .ensure(&env.conn, &env.agent_id)
        .expect("real managed host after restart");
    // manager.ensure 只完成 configure/credential；必须先打开原 native，
    // HostRecovery.recover_tool_results 才能按真实协议写回。
    open_native_session(&env.conn, &host, &sid)
        .unwrap_or_else(|e| panic!("real open_session original native failed: {e:#}"));
    let lossy = LossyRealRecovery {
        host: &host,
        lose_continue: Cell::new(true),
    };
    let first = recovery::drive_recovery(
        &env.conn,
        enq.batch_id.as_deref().unwrap(),
        "lossy-owner",
        &lossy,
    );
    assert!(
        first.is_err(),
        "simulated ack loss must be surfaced, got {first:?}"
    );

    let batch_state: String = env
        .conn
        .query_row(
            "SELECT state FROM tool_recovery_batches WHERE id=?1",
            [enq.batch_id.as_deref().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(batch_state, "delivered");
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::INTERRUPTED,
        "domain currently restores turn on transport error"
    );

    stage!("Node may still be active while DB says interrupted; do not treat DB as idle");
    let state_after_loss = HostRecovery { host: &host }
        .get_turn_state(&sid, &turn_id)
        .unwrap_or_else(|e| panic!("real get_turn_state after ack loss failed: {e:#}"));
    assert!(
        matches!(state_after_loss.status.as_str(), "continuing" | "completed"),
        "unexpected state after accepted continue: {state_after_loss:?}"
    );

    stage!("wait for real SDK settle, then retry with a new owner; no second continue");
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut settled = None;
    while Instant::now() < deadline {
        let s = HostRecovery { host: &host }
            .get_turn_state(&sid, &turn_id)
            .unwrap();
        if s.status == "completed" || s.status == "aborted" || s.status == "error" {
            settled = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let settled = settled.unwrap_or_else(|| panic!("real SDK turn did not settle after ack loss"));

    let retry = recovery::drive_recovery(
        &env.conn,
        enq.batch_id.as_deref().unwrap(),
        "restart-owner",
        &HostRecovery { host: &host },
    )
    .unwrap_or_else(|e| panic!("retry after real settle failed: {e:#}"));
    assert_eq!(retry.state, "resolved", "{retry:?}");
    assert!(
        matches!(settled.status.as_str(), "completed"),
        "test expects successful fixture settle, got {settled:?}"
    );

    let batch_state: String = env
        .conn
        .query_row(
            "SELECT state FROM tool_recovery_batches WHERE id=?1",
            [enq.batch_id.as_deref().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(batch_state, "resolved", "batch must not stay delivered forever");
    assert_eq!(
        crate::pi::executions::unrecovered_for_session(&env.conn, &sid).unwrap(),
        0
    );
    let recovered: Option<String> = env
        .conn
        .query_row(
            "SELECT recovered_at FROM tool_executions WHERE call_id=?1",
            [&call_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(recovered.is_some());
    let deleted: i64 = env
        .conn
        .query_row("SELECT deleted FROM todos WHERE id=?1", [&env.todo_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(deleted, 1, "tool business write must not repeat");
    let exec_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_executions WHERE turn_id=?1",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(exec_count, 1);

    let state = env.fixture.query();
    assert_eq!(
        state["requests"], 2,
        "ack loss must not create a duplicate model turn: {state}"
    );
    assert_eq!(state["aborted"], 0, "{state}");
}

/// 真实“先派发 → 恢复续跑产生新 delete → 再提交后崩溃 → 新预览/新决策 → 同 turn 完成”。
#[test]
#[ignore]
fn real_recovery_second_new_call_requires_new_confirmation() {
    let _lock = crate::pi::TEST_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    stage!("continue-newtool: first dispatch approval and committed ledger without tool result");
    let mut env = RealEnv::new("continue-newtool");
    let sid = env.session();
    let sched = PiScheduler::new(env.db_path.clone());
    let prompt = "[fixture:continue-newtool:continue-1] 先派发再删除";
    let turn_id = enqueue(&env.conn, &sid, prompt);
    assert!(sched.run_once(&env.conn).unwrap());
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::AWAITING_APPROVAL
    );
    let first_approval = pending_tool_approval(&env.conn, &sid);
    assert_eq!(
        first_approval.tool_name.as_deref(),
        Some("workbench_dispatch_task")
    );
    approve_tool(&env.conn, &first_approval.id);
    let first_call: String = env
        .conn
        .query_row(
            "SELECT call_id FROM tool_executions WHERE turn_id=?1 AND tool_name='workbench_dispatch_task'",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    let task_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM agent_tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(task_count, 1, "first dispatch must create exactly one task");

    // 关闭 Node，模拟第一次业务已提交但 tool_result 未回传。
    let host = manager::global().get(&env.agent_id).expect("host");
    host.kill().unwrap();
    manager::global().stop_agent(&env.agent_id);
    turns::interrupt_running(&env.conn, "continue-newtool first restart").unwrap();

    stage!("recover first call, continue, expect second delete approval");
    let p1 = recovery::preview_turn(&env.conn, &sid, &turn_id).unwrap();
    assert!(p1.can_confirm, "{:?}", p1.conflicts);
    assert_eq!(p1.pending_call_ids, vec![first_call.clone()]);
    let enq1 = recovery::enqueue_recovery(
        &env.conn,
        &sid,
        &turn_id,
        &p1.preview_fingerprint,
        &[RecoveryDecision {
            call_id: first_call.clone(),
            action: ACTION_RECOVER_SUCCESS.into(),
        }],
    )
    .unwrap();
    let sched2 = PiScheduler::new(env.db_path.clone());
    let awaiting = run_until_status(&env.conn, &sched2, &turn_id, &[turns::AWAITING_APPROVAL]);
    assert_eq!(awaiting.status, turns::AWAITING_APPROVAL, "{:?}", awaiting.error);
    let second_approval = pending_tool_approval(&env.conn, &sid);
    assert_eq!(
        second_approval.tool_name.as_deref(),
        Some("workbench_delete_todo")
    );
    let second_call: String = env
        .conn
        .query_row(
            "SELECT call_id FROM tool_executions WHERE turn_id=?1 AND tool_name='workbench_delete_todo'",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    approve_tool(&env.conn, &second_approval.id);
    let deleted: i64 = env
        .conn
        .query_row("SELECT deleted FROM todos WHERE id=?1", [&env.todo_id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(deleted, 1);

    stage!("second business commit without tool result; restart and require new confirmation");
    let host = manager::global().get(&env.agent_id).expect("host");
    host.kill().unwrap();
    manager::global().stop_agent(&env.agent_id);
    turns::interrupt_running(&env.conn, "continue-newtool second restart").unwrap();

    let p2 = recovery::preview_turn(&env.conn, &sid, &turn_id).unwrap();
    assert!(p2.can_confirm, "{:?}", p2.conflicts);
    assert_eq!(p2.pending_call_ids, vec![second_call.clone()]);
    assert!(
        p2.calls.iter().any(|c| c.call_id == first_call && c.resolved),
        "first call must remain resolved, not re-sent: {p2:?}"
    );

    // 旧第一轮批准不能覆盖第二轮新 call。
    let old = recovery::enqueue_recovery(
        &env.conn,
        &sid,
        &turn_id,
        &p1.preview_fingerprint,
        &[RecoveryDecision {
            call_id: second_call.clone(),
            action: ACTION_RECOVER_SUCCESS.into(),
        }],
    );
    assert!(old.is_err(), "old fingerprint must not approve new call");

    let enq2 = recovery::enqueue_recovery(
        &env.conn,
        &sid,
        &turn_id,
        &p2.preview_fingerprint,
        &[RecoveryDecision {
            call_id: second_call.clone(),
            action: ACTION_RECOVER_SUCCESS.into(),
        }],
    )
    .unwrap();
    assert_ne!(enq1.batch_id, enq2.batch_id, "new call must get a new batch");
    let sched3 = PiScheduler::new(env.db_path.clone());
    let final_turn = run_once_until(&env.conn, &sched3, &turn_id, &[turns::COMPLETED]);
    assert_eq!(final_turn.status, turns::COMPLETED, "{:?}", final_turn.error);

    stage!("assert source turn/user unique, task session independent, global writes unique");
    let source_turns: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM pi_turns WHERE session_id=?1 AND deleted=0",
            [&sid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source_turns, 1, "source session must keep exactly one turn");
    let global_turns: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM pi_turns WHERE deleted=0", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        global_turns, 2,
        "only the separate dispatched task session may add a turn"
    );

    let h = history::history(&env.conn, &sid).unwrap();
    let source_user_messages = h
        .messages
        .iter()
        .filter(|m| m.role == "user")
        .count();
    assert_eq!(
        source_user_messages, 1,
        "source session must not resend/add a user message: {h:?}"
    );
    let user_messages = h
        .messages
        .iter()
        .filter(|m| m.role == "user" && m.turn_id.as_deref() == Some(turn_id.as_str()))
        .count();
    assert_eq!(user_messages, 1, "{h:?}");

    let todos_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM todos", [], |r| r.get(0))
        .unwrap();
    let deleted_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM todos WHERE deleted=1", [], |r| r.get(0))
        .unwrap();
    assert_eq!((todos_count, deleted_count), (1, 1));

    let (task_id, task_session): (String, Option<String>) = env
        .conn
        .query_row(
            "SELECT id, execution_session_id FROM agent_tasks",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let task_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM agent_tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(task_count, 1, "dispatch must create exactly one task");
    let task_session = task_session.expect("dispatched task execution session");
    assert_ne!(task_session, sid, "task session must be independent of source");
    let task_session_row = sessions::get(&env.conn, &task_session).unwrap();
    assert_eq!(task_session_row.agent_id, env.agent_id);
    let task_turns: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM pi_turns WHERE session_id=?1 AND deleted=0",
            [&task_session],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(task_turns, 1, "dispatched task session must own its one turn");
    let task_bound: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_tasks WHERE id=?1 AND execution_session_id=?2",
            rusqlite::params![task_id, task_session],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(task_bound, 1, "task id/session must be unique");

    let source_exec_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_executions WHERE turn_id=?1",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    let global_exec_count: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM tool_executions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        (source_exec_count, global_exec_count),
        (2, 2),
        "two distinct calls, no duplicate write in any session"
    );
    let recovered_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_executions WHERE recovered_at IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recovered_count, 2);
    let batch_count: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_recovery_batches WHERE turn_id=?1 AND state='resolved'",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(batch_count, 2);
    let source_batches: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_recovery_batches WHERE turn_id=?1",
            [&turn_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source_batches, 2);
    let global_batches: i64 = env
        .conn
        .query_row("SELECT COUNT(*) FROM tool_recovery_batches", [], |r| r.get(0))
        .unwrap();
    let global_resolved_batches: i64 = env
        .conn
        .query_row(
            "SELECT COUNT(*) FROM tool_recovery_batches WHERE state='resolved'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        (global_batches, global_resolved_batches),
        (2, 2),
        "no duplicate recovery batches in any session"
    );
    let state = env.fixture.query();
    assert_eq!(
        state["requests"], 3,
        "first prompt + continue-new-call + final continue only: {state}"
    );
    assert_eq!(state["aborted"], 0, "{state}");
    assert!(!turns::cancel(&env.conn, &sid, &turn_id, "late").unwrap());
    assert_eq!(
        turns::get(&env.conn, &turn_id).unwrap().status,
        turns::COMPLETED
    );
}
