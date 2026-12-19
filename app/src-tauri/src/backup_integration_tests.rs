//! 独立备份/恢复整链测试（A 独占；不修改生产逻辑）。
#![cfg(test)]

use crate::backup;
use crate::db;
use crate::domain::model::AgentPatch;
use crate::domain::{agents, projects, sessions, todos};
use crate::pi::manager;
use crate::pi::scheduler::PiScheduler;
use crate::pi::{paths, turns};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) struct EnvGuard(Vec<(String, Option<std::ffi::OsString>)>);
pub(crate) fn isolated_sync_roots(root: &Path) -> EnvGuard {
    EnvGuard::set(&[
        ("WORKBENCH_DATA_DIR", root),
        ("WORKBENCH_PI_ROOT", &root.join("pi")),
        ("WORKBENCH_ARCHIVE_ROOT", &root.join("archives")),
    ])
}
impl EnvGuard {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn remember(&mut self, key: &str) {
        if !self.0.iter().any(|(k, _)| k == key) {
            self.0.push((key.to_string(), std::env::var_os(key)));
        }
    }
    fn set_str(&mut self, key: &str, value: &str) {
        self.remember(key);
        std::env::set_var(key, value);
    }
    fn remove(&mut self, key: &str) {
        self.remember(key);
        std::env::remove_var(key);
    }
    fn set(vars: &[(&str, &std::path::Path)]) -> Self {
        let mut g = Self::new();
        for (k, v) in vars {
            g.set_str(k, &v.display().to_string());
        }
        g
    }
}
impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in self.0.drain(..).rev() {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
    }
}

struct HttpFixture {
    child: Child,
    stdin: ChildStdin,
    base_url: String,
}
impl HttpFixture {
    fn start(agent: &str, todo: &str, project: &str) -> Self {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pi-runtime/runtime");
        let node = runtime.join("node/node.exe");
        let helper = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pi-runtime/test/helpers/host-http-fixture.mjs");
        let mut child = Command::new(&node)
            .arg(&helper)
            .args([
                "--agent-id", agent, "--todo-id", todo, "--project-id", project,
                "--scope", "todos", "--model", "fixture-model", "--slow-delay-ms", "2500",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("spawn http fixture: {e}"));
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let ready: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(ready["type"], "ready", "{ready}");
        Self { child, stdin, base_url: ready["base_url"].as_str().unwrap().to_string() }
    }
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        let _ = self.stdin.write_all(b"{\"type\":\"shutdown\"}\n");
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn v7_old_agents_db(tmp: &Path) -> PathBuf {
    let path = tmp.join("workbench.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    db::migrate::apply_through(&conn, 7).unwrap();
    let now = "2026-10-21 10:00:00";
    conn.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('old-board','旧板块','#123456',0,?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO todos (id,board_id,title,note,created_at,updated_at)
         VALUES ('old-todo','old-board','旧待办','旧内容',?1,?1)",
        [now],
    )
    .unwrap();
    for (id, name, kind) in [
        ("old-cli", "旧 CLI", "cli"),
        ("old-http", "旧 HTTP", "http"),
    ] {
        conn.execute(
            "INSERT INTO agent_roster (id,name,kind,enabled,config_json,created_at,updated_at)
             VALUES (?1,?2,?3,1,'{}',?4,?4)",
            rusqlite::params![id, name, kind, now],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO sessions (id,agent_id,title,created_at,updated_at)
         VALUES ('old-session','old-cli','旧会话',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id,session_id,role,content,created_at,updated_at)
         VALUES ('old-message','old-session','user','旧消息',?1,?1)",
        [now],
    )
    .unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO settings (key,value) VALUES ('theme','dark')",
        [],
    )
    .unwrap();
    for (k, d) in [
        ("skills.dir", "skills"),
        ("plugins.dir", "plugins"),
        ("export_dir", "exports"),
    ] {
        let p = tmp.join(d);
        std::fs::create_dir_all(&p).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![k, p.display().to_string()],
        )
        .unwrap();
    }
    drop(conn);
    path
}

#[test]
#[ignore] // 环境根需显式隔离；主 agent 单独运行
fn v7_old_cli_http_agents_restore_readonly_and_messages_survive() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pi = tmp.path().join("pi");
    let archive = tmp.path().join("archives");
    for d in [&data, &pi, &archive] {
        std::fs::create_dir_all(d).unwrap();
    }
    let _env = EnvGuard::set(&[
        ("WORKBENCH_DATA_DIR", &data),
        ("WORKBENCH_PI_ROOT", &pi),
        ("WORKBENCH_ARCHIVE_ROOT", &archive),
    ]);
    let path = v7_old_agents_db(tmp.path());
    let pkg = backup::pre_upgrade_backup(&path).unwrap();
    let preview = backup::preview_backup(&path, &pkg).unwrap();
    assert_eq!(preview.schema_version, 7);
    assert!(preview.can_restore);

    let c = db::raw_connect(&path).unwrap();
    db::migrate::run(&c).unwrap();
    drop(c);
    let restored = backup::restore_backup(
        &path,
        &pkg,
        &preview.package_sha256,
        "v7-cli-http-test",
        Duration::from_secs(30),
        None,
    )
    .unwrap();
    assert_eq!(restored.status, "restored");

    let c = db::raw_connect(&path).unwrap();
    let (kinds, enabled): (Vec<String>, Vec<i64>) = {
        let mut stmt = c
            .prepare("SELECT kind, enabled FROM agent_roster WHERE id IN ('old-cli','old-http') ORDER BY id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        (rows.iter().map(|x| x.0.clone()).collect(), rows.iter().map(|x| x.1).collect())
    };
    assert_eq!(kinds, vec!["cli".to_string(), "http".to_string()]);
    assert_eq!(enabled, vec![0, 0], "V7 旧 agent 恢复后必须停用/只读");
    let msg: String = c
        .query_row("SELECT content FROM messages WHERE id='old-message'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(msg, "旧消息");
    let grants: i64 = c
        .query_row("SELECT COUNT(*) FROM session_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(grants, 0, "恢复必须清除旧授权");
    let tasks: i64 = c
        .query_row("SELECT COUNT(*) FROM agent_tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tasks, 0, "旧任务不得自动续跑/复活");
    assert!(!path.with_file_name("workbench.restore-journal.json").exists());
}

fn v9_db(tmp: &Path) -> (PathBuf, String, String) {
    let path = tmp.join("workbench.db");
    let conn = db::open_initialized(&path).unwrap();
    let agent = crate::domain::agents::create(
        &conn,
        &crate::domain::agents::NewAgent {
            name: "Pi".into(),
            kind: "pi".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let sid = crate::domain::sessions::create(
        &conn,
        &crate::domain::sessions::NewSession {
            agent_id: agent.id.clone(),
            ..Default::default()
        },
    )
    .unwrap()
    .id;
    (path, agent.id, sid)
}

#[test]
fn native_missing_corrupt_and_wrong_agent_are_backup_fatal() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pi = tmp.path().join("pi");
    let archive = tmp.path().join("archives");
    for d in [&data, &pi, &archive] {
        std::fs::create_dir_all(d).unwrap();
    }
    let _env = EnvGuard::set(&[
        ("WORKBENCH_DATA_DIR", &data),
        ("WORKBENCH_PI_ROOT", &pi),
        ("WORKBENCH_ARCHIVE_ROOT", &archive),
    ]);
    let (path, _agent, sid) = v9_db(tmp.path());
    let dest = tmp.path().join("native.json");
    {
        let c = db::raw_connect(&path).unwrap();
        crate::domain::sessions::set_native_ref(&c, &sid, Some("missing.jsonl")).unwrap();
    }
    let err = backup::create_backup(&path, &dest, "full", "native-test", Duration::from_secs(5), None)
        .unwrap_err();
    assert!(err.to_string().contains("原生"), "{err}");
    assert!(!dest.exists());

    // 正确 header 但后续行坏 JSONL：不能只校验 header 就通过。
    let ap = crate::pi::paths::agent_paths(
        &db::raw_connect(&path)
            .unwrap()
            .query_row("SELECT agent_id FROM sessions WHERE id=?1", [&sid], |r| r.get::<_, String>(0))
            .unwrap(),
    )
    .unwrap();
    ap.ensure_dirs().unwrap();
    let native = ap.session_dir.join("corrupt.jsonl");
    std::fs::write(
        &native,
        format!(
            "{{\"type\":\"session\",\"version\":3,\"id\":\"{sid}\"}}\n{{bad json\n"
        ),
    )
    .unwrap();
    {
        let c = db::raw_connect(&path).unwrap();
        crate::domain::sessions::set_native_ref(&c, &sid, Some("corrupt.jsonl")).unwrap();
    }
    let err = backup::create_backup(&path, &dest, "full", "native-test", Duration::from_secs(5), None)
        .unwrap_err();
    assert!(
        err.to_string().contains("原生") || err.to_string().contains("JSON") || err.to_string().contains("损坏"),
        "{err}"
    );
    assert!(!dest.exists());
    // 合法 header 但 native session id 不属于当前会话（错 agent/session）。
    std::fs::write(
        &native,
        "{\"type\":\"session\",\"version\":3,\"id\":\"someone-else\"}\n",
    )
    .unwrap();
    let err = backup::create_backup(&path, &dest, "full", "native-test", Duration::from_secs(5), None)
        .unwrap_err();
    assert!(
        err.to_string().contains("会话") || err.to_string().contains("id") || err.to_string().contains("原生"),
        "{err}"
    );
    assert!(!dest.exists());
}

fn crash_fixture(tmp: &Path) -> (PathBuf, PathBuf, String, Vec<(PathBuf, Vec<u8>)>, String) {
    let db_path = tmp.join("workbench.db");
    let _ = db::open_initialized(&db_path).unwrap();
    let skills = tmp.join("skills");
    let plugins = tmp.join("plugins");
    let archives = tmp.join("archives");
    let pi = tmp.join("pi");
    for d in [&skills, &skills.join(".history"), &plugins, &archives, &pi] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(skills.join("a.md"), b"pre-restore-skill").unwrap();
    std::fs::write(skills.join(".history/h.md"), b"pre-history").unwrap();
    std::fs::write(plugins.join("p.bin"), b"pre-plugin").unwrap();
    std::fs::write(archives.join("old.md"), b"pre-archive").unwrap();
    let c = db::raw_connect(&db_path).unwrap();
    for (k, v) in [
        ("skills.dir", skills.display().to_string()),
        ("plugins.dir", plugins.display().to_string()),
        ("export_dir", tmp.join("exports").display().to_string()),
    ] {
        c.execute(
            "INSERT OR REPLACE INTO settings (key,value) VALUES (?1,?2)",
            rusqlite::params![k, v],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('current-board','当前','#000000',0,'2026-10-21 10:00:00','2026-10-21 10:00:00')",
        [],
    )
    .unwrap();
    let agent = crate::domain::agents::create(
        &c,
        &crate::domain::agents::NewAgent {
            name: "Crash Native".into(),
            kind: "pi".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let sid = crate::domain::sessions::create(
        &c,
        &crate::domain::sessions::NewSession {
            agent_id: agent.id.clone(),
            ..Default::default()
        },
    )
    .unwrap()
    .id;
    let ap = paths::agent_paths_at(&pi, &agent.id).unwrap();
    ap.ensure_dirs().unwrap();
    let template = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pi/fixtures/sdk-session-v3.jsonl"),
    )
    .unwrap();
    let native_path = ap.session_dir.join(format!("{sid}.jsonl"));
    let native_text = template.replacen("\"id\":\"sdk-fixture\"", &format!("\"id\":\"{sid}\""), 1);
    std::fs::write(&native_path, native_text.as_bytes()).unwrap();
    crate::domain::sessions::set_native_ref(&c, &sid, Some(&format!("{sid}.jsonl"))).unwrap();
    std::fs::write(ap.auth_dir.join("auth.json"), b"secret-auth").unwrap();
    drop(c);
    let pkg = tmp.join("snapshot.json");
    let created = backup::create_backup(&db_path, &pkg, "full", "crash-parent", Duration::from_secs(20), None).unwrap();
    // 恢复前改动：回滚必须回到这个状态，而不是包内状态。
    let native_changed = native_text.replacen("\"type\":\"session\"", "\"type\":\"session\"", 1)
        + "{\"type\":\"custom\",\"customType\":\"workbench.turn\",\"data\":{\"turn_id\":\"changed\"},\"id\":\"changed\",\"parentId\":null,\"timestamp\":1792553354999}\n";
    let changed = [
        (skills.join("a.md"), b"post-backup-pre-restore".to_vec()),
        (skills.join(".history/h.md"), b"post-history".to_vec()),
        (plugins.join("p.bin"), b"post-plugin".to_vec()),
        (archives.join("old.md"), b"post-archive".to_vec()),
        (native_path.clone(), native_changed.into_bytes()),
    ];
    for (p, b) in &changed {
        std::fs::write(p, b).unwrap();
    }
    let c = db::raw_connect(&db_path).unwrap();
    c.execute(
        "INSERT INTO boards (id,name,color,sort_order,created_at,updated_at)
         VALUES ('after-board','恢复前','#111111',0,'2026-10-21 10:00:01','2026-10-21 10:00:01')",
        [],
    )
    .unwrap();
    drop(c);
    let expected: Vec<(PathBuf, Vec<u8>)> = changed.into_iter().collect();
    let auth_hash = crate::pi::turns::sha256_hex("secret-auth");
    (db_path, pkg, created.package_sha256, expected, auth_hash)
}
fn run_crash_child(db: &Path, pkg: &Path, sha: &str, crash: &str) -> std::process::ExitStatus {
    let err_path = db.with_file_name(format!("{crash}.stderr"));
    let err_file = std::fs::File::create(&err_path).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .stderr(std::process::Stdio::from(err_file))
        .args([
            "backup_integration_tests::restore_crash_child",
            "--exact",
            "--nocapture",
            "--ignored",
        ])
        .env("WORKBENCH_BACKUP_CHILD_DB", db)
        .env("WORKBENCH_BACKUP_CHILD_PKG", pkg)
        .env("WORKBENCH_BACKUP_CHILD_SHA", sha)
        .env("WORKBENCH_BACKUP_TEST_CRASH", crash)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("restore crash child 超时（30s）");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore] // 真实子进程 abort；单独运行
fn child_crash_after_files_and_before_sanitize_roll_back_and_unlock() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    for crash in ["after_files", "before_sanitize"] {
        // 每阶段独立 DB/根；避免重复 INSERT 和根路径串用。
        let phase = tmp.path().join(crash);
        std::fs::create_dir_all(&phase).unwrap();
        let pi = phase.join("pi");
        let archives = phase.join("archives");
        std::fs::create_dir_all(&pi).unwrap();
        std::fs::create_dir_all(&archives).unwrap();
        let _env = EnvGuard::set(&[("WORKBENCH_PI_ROOT", &pi), ("WORKBENCH_ARCHIVE_ROOT", &archives)]);
        let (db, pkg, sha, expected, auth_hash) = crash_fixture(&phase);
        let status = run_crash_child(&db, &pkg, &sha, crash);
        assert!(!status.success(), "{crash} child 必须异常退出");
        // 崩溃后先证明 journal 锁住普通访问；此时文件仍可能是新包状态。
        assert!(db::connect(&db).is_err(), "{crash}: journal 存在时普通连接必须 fail-closed");
        backup::recover_pending_restore(&db).unwrap();
        for (p, want) in &expected {
            assert_eq!(&std::fs::read(p).unwrap(), want, "{crash}: recover 后文件未回到恢复前 {}", p.display());
        }
        let agents_root = phase.join("pi/agents");
        let auth_path = std::fs::read_dir(&agents_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path().join("auth/auth.json"))
            .find(|p| p.is_file())
            .expect("native fixture auth file");
        assert_eq!(
            crate::pi::turns::sha256_hex(&String::from_utf8(std::fs::read(auth_path).unwrap()).unwrap()),
            auth_hash,
            "{crash}: auth 必须保持不变"
        );
        assert!(db::connect(&db).is_ok(), "{crash}: 恢复清理后普通连接必须解锁");
        let c = db::connect(&db).unwrap();
        let old: i64 = c.query_row("SELECT COUNT(*) FROM boards WHERE id='after-board'", [], |r| r.get(0)).unwrap();
        assert_eq!(old, 1, "{crash}: DB 必须回到恢复前");
        drop(c);
        assert!(!db.with_file_name("workbench.restore-journal.json").exists());
    }
}

#[test]
fn actual_restore_process_holds_exclusive_until_release() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let phase = tmp.path().join("phase");
    let pi = phase.join("pi");
    let archives = phase.join("archives");
    std::fs::create_dir_all(&phase).unwrap();
    std::fs::create_dir_all(&pi).unwrap();
    std::fs::create_dir_all(&archives).unwrap();
    let _env = EnvGuard::set(&[("WORKBENCH_PI_ROOT", &pi), ("WORKBENCH_ARCHIVE_ROOT", &archives)]);
    let (db, pkg, sha, _expected, _auth) = crash_fixture(&phase);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "backup_integration_tests::restore_phase_child",
            "--exact",
            "--nocapture",
            "--ignored",
        ])
        .env("WORKBENCH_BACKUP_CHILD_DB", &db)
        .env("WORKBENCH_BACKUP_CHILD_PKG", &pkg)
        .env("WORKBENCH_BACKUP_CHILD_SHA", &sha)
        .env("WORKBENCH_BACKUP_TEST_PHASE_DIR", &phase)
        .spawn()
        .unwrap();
    let mut child = child;
    let entered = phase.join("restore-entered");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !entered.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("restore child 未进入 restore-entered");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(db::connect(&db).is_err(), "真实 restore 独占期间普通写必须拒绝");
    std::fs::write(phase.join("restore-release"), b"go").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("restore child release 后 30s 未退出");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "restore child 应在 release 后成功");
    assert!(db::connect(&db).is_ok(), "restore 完成后普通写必须恢复");
}

#[test]
#[ignore]
fn restore_phase_child() {
    let Ok(db) = std::env::var("WORKBENCH_BACKUP_CHILD_DB") else { return };
    let pkg = std::env::var("WORKBENCH_BACKUP_CHILD_PKG").unwrap();
    let sha = std::env::var("WORKBENCH_BACKUP_CHILD_SHA").unwrap();
    backup::restore_backup(
        Path::new(&db),
        Path::new(&pkg),
        &sha,
        "phase-child",
        Duration::from_secs(40),
        None,
    )
    .unwrap();
}
#[test]
#[ignore] // 真实 WAL 子进程 abort；单独运行
fn child_crash_after_new_wal_preserves_journal() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let phase = tmp.path().join("wal");
    let data = phase.join("data");
    let pi = phase.join("pi");
    let archives = phase.join("archives");
    for d in [&phase, &data, &pi, &archives] {
        std::fs::create_dir_all(d).unwrap();
    }
    let _env = EnvGuard::set(&[
        ("WORKBENCH_DATA_DIR", &data),
        ("WORKBENCH_PI_ROOT", &pi),
        ("WORKBENCH_ARCHIVE_ROOT", &archives),
    ]);
    let (db, pkg, sha, expected, auth_hash) = crash_fixture(&phase);
    let status = run_crash_child(&db, &pkg, &sha, "after_new_wal");
    assert!(!status.success(), "after_new_wal child 必须 abort");
    if db::connect(&db).is_ok() {
        let err = std::fs::read_to_string(db.with_file_name("after_new_wal.stderr")).unwrap_or_default();
        panic!("after_new_wal: journal 必须仍在并阻断连接; child stderr={err}");
    }
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let wal_len = std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0);
    assert!(wal_len > 0, "after_new_wal 必须确认非空 WAL 后才 abort: {}", wal.display());
    backup::recover_pending_restore(&db).unwrap();
    for (p, want) in &expected {
        assert_eq!(&std::fs::read(p).unwrap(), want, "after_new_wal 文件未回滚: {}", p.display());
    }
    let agents_root = phase.join("pi/agents");
    let auth_path = std::fs::read_dir(&agents_root).unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("auth/auth.json"))
        .find(|p| p.is_file())
        .expect("auth file");
    assert_eq!(
        crate::pi::turns::sha256_hex(&String::from_utf8(std::fs::read(auth_path).unwrap()).unwrap()),
        auth_hash,
        "after_new_wal auth 必须保持不变"
    );
    assert!(db::connect(&db).is_ok(), "after_new_wal recovery 后普通连接必须解锁");
    let c = db::connect(&db).unwrap();
    let old: i64 = c.query_row("SELECT COUNT(*) FROM boards WHERE id='after-board'", [], |r| r.get(0)).unwrap();
    assert_eq!(old, 1, "after_new_wal DB 必须回到恢复前");
    drop(c);
    assert!(!db.with_file_name("workbench.restore-journal.json").exists());
}
#[test]
#[ignore]
fn restore_crash_child() {
    let Ok(db) = std::env::var("WORKBENCH_BACKUP_CHILD_DB") else { return };
    let pkg = std::env::var("WORKBENCH_BACKUP_CHILD_PKG").unwrap();
    let sha = std::env::var("WORKBENCH_BACKUP_CHILD_SHA").unwrap();
    let _ = backup::restore_backup(
        Path::new(&db),
        Path::new(&pkg),
        &sha,
        "crash-child",
        Duration::from_secs(30),
        None,
    );
    panic!("restore crash child must abort at configured failpoint");
}
#[test]
#[ignore] // 真实 SDK fixture 模板；单独进程/环境
fn native_sdk_template_positive_then_missing_corrupt_wrong_agent_fail() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pi = tmp.path().join("pi");
    let archives = tmp.path().join("archives");
    for d in [&data, &pi, &archives] {
        std::fs::create_dir_all(d).unwrap();
    }
    let _env = EnvGuard::set(&[
        ("WORKBENCH_DATA_DIR", &data),
        ("WORKBENCH_PI_ROOT", &pi),
        ("WORKBENCH_ARCHIVE_ROOT", &archives),
    ]);
    let (path, agent_id, sid) = v9_db(tmp.path());
    let ap = paths::agent_paths_at(&pi, &agent_id).unwrap();
    ap.ensure_dirs().unwrap();
    let template = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pi/fixtures/sdk-session-v3.jsonl"),
    )
    .unwrap();
    let valid = template.replacen("\"id\":\"sdk-fixture\"", &format!("\"id\":\"{sid}\""), 1);
    let native = ap.session_dir.join(format!("{sid}.jsonl"));
    std::fs::write(&native, &valid).unwrap();
    {
        let c = db::raw_connect(&path).unwrap();
        crate::domain::sessions::set_native_ref(&c, &sid, Some(&format!("{sid}.jsonl"))).unwrap();
    }
    let dest = tmp.path().join("native-sdk.json");
    backup::create_backup(&path, &dest, "full", "native-sdk", Duration::from_secs(10), None)
        .expect("真实 SDK fixture 合法 native 必须可备份");
    std::fs::remove_file(&native).unwrap();
    assert!(backup::create_backup(&path, &dest, "full", "native-sdk", Duration::from_secs(10), None).is_err());
    std::fs::write(&native, format!("{valid}{{bad json\n")).unwrap();
    assert!(backup::create_backup(&path, &dest, "full", "native-sdk", Duration::from_secs(10), None).is_err());
    std::fs::write(&native, template.replacen("\"id\":\"sdk-fixture\"", "\"id\":\"wrong-agent\"", 1)).unwrap();
    assert!(backup::create_backup(&path, &dest, "full", "native-sdk", Duration::from_secs(10), None).is_err());
}
#[test]
fn restore_exclusive_is_visible_to_another_process_and_released_after_child() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("workbench.db");
    let _ = db::open_initialized(&path).unwrap();
    let ready = tmp.path().join("restore.ready");
    let release = tmp.path().join("restore.release");
    let exe = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(exe)
        .args([
            "backup_integration_tests::restore_exclusive_child",
            "--exact",
            "--nocapture",
            "--ignored",
        ])
        .env("WORKBENCH_BACKUP_CHILD_DB", &path)
        .env("WORKBENCH_BACKUP_CHILD_READY", &ready)
        .env("WORKBENCH_BACKUP_CHILD_RELEASE", &release)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("restore child 未在 10s 内取得 access 独占");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        db::connect(&path).is_err(),
        "另一进程 restore 独占期间普通写必须被拒绝"
    );
    std::fs::write(&release, b"go").unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "restore child 应正常释放独占");
    assert!(db::connect(&path).is_ok(), "释放后普通写必须恢复");
}

#[test]
#[ignore]
fn restore_exclusive_child() {
    let Ok(db) = std::env::var("WORKBENCH_BACKUP_CHILD_DB") else {
        return;
    };
    let ready = PathBuf::from(std::env::var("WORKBENCH_BACKUP_CHILD_READY").unwrap());
    let release = PathBuf::from(std::env::var("WORKBENCH_BACKUP_CHILD_RELEASE").unwrap());
    let _gate = db::access::exclusive(Path::new(&db), Duration::from_secs(5), None).unwrap();
    std::fs::write(&ready, b"ready").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !release.exists() {
        if Instant::now() >= deadline {
            panic!("parent 未在 20s 内释放 restore child");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}










#[test]
#[ignore] // 真实 Scheduler→SDK→HTTP fixture；单独进程运行
fn real_sdk_busy_turn_backup_waits_then_succeeds() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pi = tmp.path().join("pi");
    let skills = tmp.path().join("skills");
    let plugins = tmp.path().join("plugins");
    let archives = tmp.path().join("archives");
    for d in [&data, &pi, &skills, &plugins, &archives] {
        std::fs::create_dir_all(d).unwrap();
    }
    let db_path = tmp.path().join("workbench.db");
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pi-runtime/runtime");
    let mut env = EnvGuard::new();
    env.set_str("WORKBENCH_DATA_DIR", &data.display().to_string());
    env.set_str("WORKBENCH_DB_PATH", &db_path.display().to_string());
    env.set_str("WORKBENCH_PI_ROOT", &pi.display().to_string());
    env.set_str("WORKBENCH_PI_RUNTIME", &runtime.display().to_string());
    env.set_str("WORKBENCH_ARCHIVE_ROOT", &archives.display().to_string());
    env.set_str("WORKBENCH_PI_TEST_SKIP_ACL", "1");
    env.set_str("WORKBENCH_PI_TURN_TIMEOUT_SECS", "30");
    env.set_str("PI_OFFLINE", "1");
    env.remove("WORKBENCH_PI_TEST_FAKE_PROCESS");
    let _ = manager::init(None);
    manager::global().stop_all();
    let _ = db::open_initialized(&db_path).unwrap();
    let conn = db::raw_connect(&db_path).unwrap();
    let ctx = crate::db::context(&conn);
    let project = projects::create(&ctx, "Backup real", "#123456", None).unwrap();
    let todo = todos::create(
        &ctx,
        &todos::NewTodo { title: "Backup real todo".into(), project_id: Some(project.id.clone()), ..Default::default() },
    )
    .unwrap();
    let agent = agents::create(
        &conn,
        &agents::NewAgent {
            name: "Backup Real Agent".into(),
            kind: "pi".into(),
            config_json: Some(r#"{"provider":"fake","model":"fixture-model","base_url":"http://127.0.0.1:1/v1","api":"openai-completions","thinking_level":"off"}"#.into()),
            enabled: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let fixture = HttpFixture::start(&agent.id, &todo.id, &project.id);
    agents::update(
        &conn,
        &agent.id,
        &AgentPatch {
            config_json: Some(json!({
                "provider":"fake","model":"fixture-model","base_url":fixture.base_url,
                "api":"openai-completions","thinking_level":"off"
            }).to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    manager::global().set_credential(&conn, &agent.id, "fixture-key").unwrap();
    let sid = sessions::create(
        &conn,
        &sessions::NewSession { agent_id: agent.id.clone(), project_id: Some(project.id.clone()), ..Default::default() },
    )
    .unwrap().id;
    let turn = turns::enqueue(&conn, &sid, "[fixture:slow:backup-wait] 慢轮", "chat", None).unwrap();

    let db2 = db_path.clone();
    let turn_id = turn.id.clone();
    let sched_thread = std::thread::spawn(move || {
        let c = db::raw_connect(&db2).unwrap();
        let sched = PiScheduler::new(db2.clone());
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let t = turns::get(&c, &turn_id).unwrap();
            if matches!(t.status.as_str(), "completed" | "failed" | "error" | "aborted" | "interrupted") {
                return t;
            }
            assert!(Instant::now() < deadline, "real SDK turn timeout: {}", t.status);
            let _ = sched.run_once(&c);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let c = db::raw_connect(&db_path).unwrap();
        let st: String = c.query_row("SELECT status FROM pi_turns WHERE id=?1", [&turn.id], |r| r.get(0)).unwrap();
        if st == "running" { break; }
        assert!(Instant::now() < deadline, "turn 未进入 running: {st}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let dest = tmp.path().join("busy-backup.json");
    let bdb = db_path.clone();
    let bdest = dest.clone();
    let backup_thread = std::thread::spawn(move || {
        backup::create_backup(&bdb, &bdest, "full", "real-busy", Duration::from_secs(15), None)
    });
    let backup = backup_thread.join().unwrap();
    let settled = sched_thread.join().unwrap();
    assert_eq!(settled.status, turns::COMPLETED, "backup wait 不得杀轮次: {settled:?}");
    assert!(backup.is_ok(), "idle 后备份应成功: {backup:?}");
    assert!(dest.is_file());
    let c = db::raw_connect(&db_path).unwrap();
    assert_eq!(c.query_row("SELECT COUNT(*) FROM pi_turns WHERE status='running'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let _ = manager::global().stop_all_checked();
    drop(fixture);
}






#[test]
#[ignore] // 真实 SDK wait/cancel + 第二轮 queued；单独进程运行
fn real_sdk_cancel_wait_does_not_kill_turn_and_second_stays_queued() {
    let _serial = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env_lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let pi = tmp.path().join("pi");
    let skills = tmp.path().join("skills");
    let plugins = tmp.path().join("plugins");
    let archives = tmp.path().join("archives");
    let wait_dir = tmp.path().join("wait");
    for d in [&data, &pi, &skills, &plugins, &archives, &wait_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let db_path = tmp.path().join("workbench.db");
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pi-runtime/runtime");
    let mut env = EnvGuard::new();
    env.set_str("WORKBENCH_DATA_DIR", &data.display().to_string());
    env.set_str("WORKBENCH_DB_PATH", &db_path.display().to_string());
    env.set_str("WORKBENCH_PI_ROOT", &pi.display().to_string());
    env.set_str("WORKBENCH_PI_RUNTIME", &runtime.display().to_string());
    env.set_str("WORKBENCH_ARCHIVE_ROOT", &archives.display().to_string());
    env.set_str("WORKBENCH_PI_TEST_SKIP_ACL", "1");
    env.set_str("WORKBENCH_PI_TURN_TIMEOUT_SECS", "30");
    env.set_str("WORKBENCH_BACKUP_TEST_WAIT_DIR", &wait_dir.display().to_string());
    env.set_str("PI_OFFLINE", "1");
    env.remove("WORKBENCH_PI_TEST_FAKE_PROCESS");
    let _ = manager::init(None);
    manager::global().stop_all();
    let _ = db::open_initialized(&db_path).unwrap();
    let conn = db::raw_connect(&db_path).unwrap();
    let ctx = crate::db::context(&conn);
    let project = projects::create(&ctx, "Backup real cancel", "#123456", None).unwrap();
    let todo = todos::create(&ctx, &todos::NewTodo { title: "cancel todo".into(), project_id: Some(project.id.clone()), ..Default::default() }).unwrap();
    let agent = agents::create(&conn, &agents::NewAgent { name: "Cancel Agent".into(), kind: "pi".into(), config_json: Some(r#"{"provider":"fake","model":"fixture-model","base_url":"http://127.0.0.1:1/v1","api":"openai-completions","thinking_level":"off"}"#.into()), enabled: Some(true), ..Default::default() }).unwrap();
    let fixture = HttpFixture::start(&agent.id, &todo.id, &project.id);
    agents::update(&conn, &agent.id, &AgentPatch { config_json: Some(json!({"provider":"fake","model":"fixture-model","base_url":fixture.base_url,"api":"openai-completions","thinking_level":"off"}).to_string()), ..Default::default() }).unwrap();
    manager::global().set_credential(&conn, &agent.id, "fixture-key").unwrap();
    let sid = sessions::create(&conn, &sessions::NewSession { agent_id: agent.id.clone(), project_id: Some(project.id.clone()), ..Default::default() }).unwrap().id;
    let turn = turns::enqueue(&conn, &sid, "[fixture:slow:cancel-wait] 慢轮", "chat", None).unwrap();
    let db2 = db_path.clone();
    let tid = turn.id.clone();
    let sched = std::thread::spawn(move || {
        let c = db::raw_connect(&db2).unwrap();
        let s = PiScheduler::new(db2.clone());
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let t = turns::get(&c, &tid).unwrap();
            if matches!(t.status.as_str(), "completed" | "failed" | "error" | "aborted" | "interrupted") { return t; }
            assert!(Instant::now() < deadline, "turn timeout {}", t.status);
            let _ = s.run_once(&c);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    // 等首轮 running。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let st: String = db::raw_connect(&db_path).unwrap().query_row("SELECT status FROM pi_turns WHERE id=?1", [&turn.id], |r| r.get(0)).unwrap();
        if st == "running" { break; }
        assert!(Instant::now() < deadline, "turn not running: {st}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    let bdb = db_path.clone();
    let dest = tmp.path().join("cancel.json");
    let bdest = dest.clone();
    let backup = std::thread::spawn(move || backup::create_backup(&bdb, &bdest, "full", "cancel-wait", Duration::from_secs(20), Some(&c2)));
    let waiting = wait_dir.join("backup-waiting");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !waiting.exists() {
        assert!(Instant::now() < deadline, "backup 未进入 wait_idle");
        std::thread::sleep(Duration::from_millis(20));
    }
    // 等待期间排第二轮：必须 queued，不能启动。
    let second = turns::enqueue(&conn, &sid, "第二轮", "chat", None).unwrap();
    assert_eq!(turns::get(&conn, &second.id).unwrap().status, "queued");
    cancel.store(true, Ordering::SeqCst);
    let cancelled = wait_dir.join("backup-cancelled");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cancelled.exists() {
        assert!(Instant::now() < deadline, "backup 未确认 cancel");
        std::thread::sleep(Duration::from_millis(20));
    }
    let backup_result = backup.join().unwrap();
    let settled = sched.join().unwrap();
    assert!(backup_result.is_err(), "cancel 必须返回 Err");
    assert!(!dest.exists());
    assert_eq!(settled.status, turns::COMPLETED, "cancel wait 不得杀轮次: {settled:?}");
    assert_eq!(turns::get(&conn, &second.id).unwrap().status, "queued", "等待期间第二轮不得启动");
    let _ = manager::global().stop_all_checked();
    drop(fixture);
}
