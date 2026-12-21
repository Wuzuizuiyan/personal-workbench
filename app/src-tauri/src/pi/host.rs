//! 受管 Node 子进程：stdio 协议、握手、事件读取、stderr 脱敏、退出/杀进程。
//!
//! - 只用 `<runtime>/node/node.exe <runtime>/sdk/src/main.mjs`，绝不 PATH 回退；
//! - `CREATE_NO_WINDOW`，stdin/stdout/stderr 全管道；stdout 只解析协议行；
//! - env 白名单（系统变量），不注入任何 provider key，显式 `PI_OFFLINE=1`；
//! - 启动前 auth-dir ACL 必须已由宿主收紧并复核，才传 `--auth-dir-acl-ready`。
//!
//! 并发模型：stdout 单读者线程把「应答」按 id 投递到 pending 表、把「事件」投递到事件队列；
//! 调度器等事件、GUI 历史查询等应答互不抢读，取消命令可直接写 abort 而不需要读锁。

use super::acl;
use super::paths::AgentPaths;
use super::protocol::{self, ReadLine};
use super::runtime::RuntimeLayout;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct Shared {
    pending: Mutex<HashMap<String, Value>>,
    pending_cv: Condvar,
    // 事件按 session_id 分桶；不同会话/被挂起的会话事件不会互相挤掉。
    events: Mutex<HashMap<String, VecDeque<Value>>>,
    events_cv: Condvar,
    closed: Mutex<Option<String>>,
}

struct Inner {
    child: Child,
    stdin: ChildStdin,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
}

static SHUTDOWN_QUARANTINE: std::sync::OnceLock<Mutex<Vec<Arc<Host>>>> =
    std::sync::OnceLock::new();

pub struct Host {
    pub agent_id: String,
    pub layout: RuntimeLayout,
    pub paths: AgentPaths,
    inner: Mutex<Inner>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
    pub configured_sig: Mutex<Option<String>>,
    /// turn_id -> session_id；同一 agent Host 可同时有多个 awaiting session。
    active_turns: Mutex<HashMap<String, String>>,
    db_path: std::path::PathBuf,
    /// turn_id -> 跨进程 native 写保护；按轮独立，绝不由别的 session end 清空。
    native_leases: Mutex<HashMap<String, crate::db::access::AccessGuard>>,
}

impl Shared {
    fn close(&self, reason: &str) {
        if let Ok(mut g) = self.closed.lock() {
            if g.is_none() {
                *g = Some(reason.to_string());
            }
        }
        self.pending_cv.notify_all();
        self.events_cv.notify_all();
    }
    fn closed_reason(&self) -> Option<String> {
        self.closed.lock().ok().and_then(|g| g.clone())
    }
    fn push_event(&self, v: Value) -> bool {
        let key = v
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Ok(mut map) = self.events.lock() else { return false };
        let q = map.entry(key).or_default();
        // 不静默丢真实事件：超过硬上限视为运行时异常，显式关闭连接而不是吞调用。
        if q.len() >= 100_000 {
            drop(map);
            self.close("Pi 事件积压超过 100000 条，宿主拒绝静默丢弃");
            return false;
        }
        q.push_back(v);
        drop(map);
        self.events_cv.notify_all();
        true
    }
}

impl Host {
    /// 启动并握手。失败时清理子进程并返回带 stderr 摘要的明确错误。
    pub fn start(layout: RuntimeLayout, paths: AgentPaths) -> anyhow::Result<Arc<Host>> {
        Self::start_with_db(layout, paths, crate::db::db_path())
    }

    /// 显式接收数据库路径：native lease 与维护访问门必须针对同一 DB。
    pub fn start_with_db(
        layout: RuntimeLayout,
        paths: AgentPaths,
        db_path: std::path::PathBuf,
    ) -> anyhow::Result<Arc<Host>> {
        paths.ensure_dirs()?;
        acl::ensure_secure_auth_dir(&paths.auth_dir)?;
        acl::verify_auth_file(&paths.auth_dir, &paths.auth_dir.join("auth.json"))?;

        let mut cmd = build_command(&layout, &paths)?;
        let mut child = cmd.spawn().map_err(|e| {
            anyhow::anyhow!(
                "启动随包 Pi 运行时失败（{}）：{e}",
                layout.node_exe.display()
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi 子进程 stdin 不可用"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi 子进程 stdout 不可用"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow::anyhow!("Pi 子进程 stderr 不可用"))?;

        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            pending_cv: Condvar::new(),
            events: Mutex::new(HashMap::new()),
            events_cv: Condvar::new(),
            closed: Mutex::new(None),
        });
        let sh = shared.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match protocol::read_line(&mut reader) {
                    Ok(ReadLine::Line(v)) => {
                        if v.get("event").is_some() {
                            if !sh.push_event(v) {
                                break;
                            }
                        } else if let Some(id) = v.get("id").and_then(Value::as_str) {
                            if let Ok(mut p) = sh.pending.lock() {
                                // 不按数量清表：应答只按 id 精确取走，避免吞真实请求。
                                p.insert(id.to_string(), v);
                            }
                            sh.pending_cv.notify_all();
                        }
                    }
                    Ok(ReadLine::TooLarge) => {
                        crate::log_line("[pi] 协议行超过 8 MiB，已丢弃");
                    }
                    Ok(ReadLine::Eof) => {
                        sh.close("Pi 子进程已退出（stdout EOF）");
                        break;
                    }
                    Err(e) => {
                        sh.close(&format!("读取 Pi 协议失败: {e}"));
                        break;
                    }
                }
            }
        });

        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let tail2 = tail.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                let safe = protocol::sanitize_line(&line);
                if !safe.trim().is_empty() {
                    crate::log_line(&format!("[pi stderr] {safe}"));
                }
                if let Ok(mut g) = tail2.lock() {
                    if g.len() >= 20 {
                        g.pop_front();
                    }
                    g.push_back(safe);
                }
            }
        });

        let host = Arc::new(Host {
            agent_id: paths.agent_id.clone(),
            layout,
            paths,
            inner: Mutex::new(Inner {
                child,
                stdin,
                stderr_tail: tail,
            }),
            shared,
            next_id: AtomicU64::new(1),
            configured_sig: Mutex::new(None),
            active_turns: Mutex::new(HashMap::new()),
            db_path,
            native_leases: Mutex::new(HashMap::new()),
        });
        let hs = host
            .call(
                "handshake",
                Some(json!({"protocol_version": protocol::PROTOCOL_VERSION})),
                None,
                None,
                Duration::from_secs(20),
            )
            .map_err(|e| {
                let tail = host.stderr_tail();
                let _ = host.kill();
                anyhow::anyhow!("Pi 运行时握手失败: {e:#}{tail}")
            })?;
        if hs.get("protocol").and_then(Value::as_i64) != Some(protocol::PROTOCOL_VERSION) {
            let _ = host.kill();
            return Err(anyhow::anyhow!("Pi 运行时协议版本不符"));
        }
        if hs.pointer("/sdk/version").and_then(Value::as_str)
            != Some(super::runtime::SDK_VERSION)
        {
            let _ = host.kill();
            return Err(anyhow::anyhow!("Pi SDK 版本与宿主锁定值不符"));
        }
        Ok(host)
    }

    fn stderr_tail(&self) -> String {
        let Ok(inner) = self.inner.lock() else {
            return String::new();
        };
        let Ok(tail) = inner.stderr_tail.lock() else {
            return String::new();
        };
        if tail.is_empty() {
            String::new()
        } else {
            format!(
                "\nstderr(尾部): {}",
                tail.iter().cloned().collect::<Vec<_>>().join(" | ")
            )
        }
    }

    fn alloc_id(&self) -> String {
        format!("host-{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    /// 发送请求并等待同 id 应答；应答由单读者线程投递，不与其他调用抢读事件。
    pub fn call(
        &self,
        method: &str,
        params: Option<Value>,
        session_id: Option<&str>,
        turn_id: Option<&str>,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let id = self.alloc_id();
        let req = protocol::request(&id, method, params, session_id, turn_id);
        self.write(&req)?;
        self.wait_response(&id, timeout)
    }

    pub fn write(&self, req: &Value) -> anyhow::Result<()> {
        let bytes = protocol::encode_line(req)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi 子进程状态锁中毒"))?;
        inner
            .stdin
            .write_all(&bytes)
            .and_then(|_| inner.stdin.flush())
            .map_err(|e| anyhow::anyhow!("写入 Pi 协议失败（子进程可能已退出）: {e}"))
    }

    pub fn wait_response(&self, id: &str, timeout: Duration) -> anyhow::Result<Value> {
        let deadline = Instant::now() + timeout;
        let mut pending = self
            .shared
            .pending
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi 应答表锁中毒"))?;
        loop {
            if let Some(v) = pending.remove(id) {
                return response_result(v, id);
            }
            if let Some(reason) = self.shared.closed_reason() {
                return Err(anyhow::anyhow!("{reason}{}", self.stderr_tail()));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(anyhow::anyhow!("Pi 协议应答超时"));
            }
            let (g, _) = self
                .shared
                .pending_cv
                .wait_timeout(pending, deadline.saturating_duration_since(now))
                .map_err(|_| anyhow::anyhow!("Pi 应答表锁中毒"))?;
            pending = g;
        }
    }

    /// 取指定会话的下一事件（阻塞至 timeout）。其他会话事件保留在自己的桶里，不丢。
    /// 普通轮询超时返回 Ok(None)，只有进程关闭/真实错误才返回 Err。
    pub fn next_event(&self, session_id: &str, timeout: Duration) -> anyhow::Result<Option<Value>> {
        let deadline = Instant::now() + timeout;
        let mut events = self
            .shared
            .events
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi 事件表锁中毒"))?;
        loop {
            if let Some(q) = events.get_mut(session_id) {
                if let Some(v) = q.pop_front() {
                    return Ok(Some(v));
                }
            }
            if let Some(reason) = self.shared.closed_reason() {
                return Err(anyhow::anyhow!("{reason}{}", self.stderr_tail()));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let (g, _) = self
                .shared
                .events_cv
                .wait_timeout(events, deadline.saturating_duration_since(now))
                .map_err(|_| anyhow::anyhow!("Pi 事件表锁中毒"))?;
            events = g;
        }
    }

    pub fn begin_turn(&self, session_id: &str, turn_id: &str) -> anyhow::Result<()> {
        // 每个 (session,turn) 独立 lease；同 agent 的 awaiting A 不会被 B 完成清掉。
        let gate = crate::db::access::shared(&self.db_path)?;
        let mut leases = self
            .native_leases
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi native lease 锁中毒"))?;
        leases.insert(turn_id.to_string(), gate);
        drop(leases);
        self.active_turns
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi active turn 锁中毒"))?
            .insert(turn_id.to_string(), session_id.to_string());
        Ok(())
    }

    pub fn end_turn(&self, session_id: &str, turn_id: &str) {
        let matches = self
            .active_turns
            .lock()
            .map(|g| g.get(turn_id).map(|s| s == session_id).unwrap_or(false))
            .unwrap_or(false);
        if !matches {
            return;
        }
        if let Ok(mut g) = self.active_turns.lock() {
            g.remove(turn_id);
        }
        if let Ok(mut g) = self.native_leases.lock() {
            g.remove(turn_id);
        }
    }

    pub fn end_all_turns(&self) {
        if let Ok(mut g) = self.active_turns.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.native_leases.lock() {
            g.clear();
        }
    }

    pub fn active_turns(&self) -> Vec<(String, String)> {
        self.active_turns
            .lock()
            .map(|g| {
                g.iter()
                    .map(|(tid, sid)| (sid.clone(), tid.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn is_alive(&self) -> bool {
        self.shared.closed_reason().is_none()
    }
    pub fn has_active_turns(&self) -> bool {
        self.active_turns
            .lock()
            .map(|g| !g.is_empty())
            .unwrap_or(true)
    }

    /// 统一停止确认：不能把管道写入/任意 ok 当 SDK 已停。
    /// 必须 sid/tid 一致，且 aborted=true 或明确的 terminal/idle 终态。
    pub fn abort_turn_confirmed(
        &self,
        session_id: &str,
        turn_id: &str,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let v = self.call(
            "abort",
            Some(json!({})),
            Some(session_id),
            Some(turn_id),
            timeout,
        )?;
        let got_sid = v.get("session_id").and_then(Value::as_str).unwrap_or("");
        let got_tid = v.get("turn_id").and_then(Value::as_str).unwrap_or("");
        if got_sid != session_id || got_tid != turn_id {
            return Err(anyhow::anyhow!(
                "abort 响应身份不一致：期望 {session_id}/{turn_id}，实际 {got_sid}/{got_tid}"
            ));
        }
        if v.get("idle").and_then(Value::as_bool) != Some(true) {
            return Err(anyhow::anyhow!(
                "abort 未确认 SDK idle（C 正式回包必须 idle:true）；不释放 native lease"
            ));
        }
        Ok(v)
    }
    pub fn shutdown(self: Arc<Self>) -> anyhow::Result<()> {
        let _ = self.call(
            "shutdown",
            Some(json!({})),
            None,
            None,
            Duration::from_secs(5),
        );
        if self.wait_exit(Duration::from_secs(5)).is_err() {
            // 协议停止无响应：kill 并等待真实退出；未确认退出不得释放 native lease。
            if let Ok(mut inner) = self.inner.lock() {
                let _ = inner.child.kill();
            }
            if let Err(e) = self.wait_exit(Duration::from_secs(5)) {
                // 失败时把 Host 自身留在 quarantine，保证 lease/子进程不被 Arc drop 释放。
                crate::log_line(&format!(
                    "[pi-host] {} 停止未确认，保留 native lease: {e:#}",
                    self.agent_id
                ));
                if let Some(mut q) = SHUTDOWN_QUARANTINE.get_or_init(|| Mutex::new(Vec::new())).lock().ok() {
                    q.push(self.clone());
                }
                return Err(anyhow::anyhow!("Pi 子进程 kill/退出未确认: {e:#}"));
            }
        }
        self.end_all_turns();
        if let Some(q) = SHUTDOWN_QUARANTINE.get() {
            if let Ok(mut q) = q.lock() {
                q.retain(|h| !Arc::ptr_eq(h, &self));
            }
        }
        Ok(())
    }

    fn wait_exit(&self, timeout: Duration) -> anyhow::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut inner = self
                    .inner
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Pi 子进程状态锁中毒"))?;
                match inner.child.try_wait() {
                    Ok(Some(_)) => return Ok(()),
                    Ok(None) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if Instant::now() >= deadline {
                return Err(anyhow::anyhow!("Pi 子进程退出超时"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 强制结束（宿主退出/超时兜底）：先 taskkill 子进程树，再 kill 兜底。
    pub fn kill(&self) -> anyhow::Result<()> {
        #[cfg(windows)]
        let pid = {
            let mut inner = self
                .inner
                .lock()
                .map_err(|_| anyhow::anyhow!("Pi 子进程状态锁中毒"))?;
            if inner.child.try_wait()?.is_some() {
                return Ok(());
            }
            inner.child.id()
        };
        #[cfg(windows)]
        {
            let mut c = Command::new("taskkill");
            c.args(["/PID", &pid.to_string(), "/T", "/F"]);
            c.creation_flags(CREATE_NO_WINDOW);
            let _ = c.status();
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi 子进程状态锁中毒"))?;
        let _ = inner.child.kill();
        let _ = inner.child.wait();
        self.shared.close("Pi 子进程被宿主终止");
        Ok(())
    }
}

fn response_result(v: Value, id: &str) -> anyhow::Result<Value> {
    if v.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(v.get("result").cloned().unwrap_or(Value::Null));
    }
    let err = v.get("error").cloned().unwrap_or(Value::Null);
    let code = err.get("code").and_then(Value::as_str).unwrap_or("unknown");
    let message = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Pi 运行时返回失败");
    Err(anyhow::anyhow!("{code}: {message} (id={id})"))
}

/// Windows verbatim (`\\?\`) paths come from `std::fs::canonicalize` (Tauri's
/// `resource_dir` caches one). Node 22.22.2's CommonJS main-path resolver
/// rejects a verbatim path with `lstat 'F:'`/`EISDIR`, while its Win32 file APIs
/// accept the equivalent normal path even beyond MAX_PATH. Strip the prefix only
/// at the Node process boundary; manifest/hash validation keeps the canonical
/// path unchanged.
#[cfg(windows)]
fn node_native_path(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if !wide.starts_with(&VERBATIM) {
        return path.to_path_buf();
    }
    // VerbatimUNC: \\?\UNC\server\share\... -> \\server\share\...
    const UNC: [u16; 4] = [b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16];
    if wide.get(4..8) == Some(&UNC) {
        let mut out = vec![b'\\' as u16, b'\\' as u16];
        out.extend_from_slice(&wide[8..]);
        return PathBuf::from(OsString::from_wide(&out));
    }
    // VerbatimDisk: \\?\C:\... -> C:\...
    let is_drive = wide.get(4).copied().is_some_and(|c| {
        (b'A' as u16..=b'Z' as u16).contains(&c) || (b'a' as u16..=b'z' as u16).contains(&c)
    });
    if is_drive && wide.get(5) == Some(&(b':' as u16)) {
        return PathBuf::from(OsString::from_wide(&wide[4..]));
    }
    // Volume GUID and all other prefix forms remain untouched.
    path.to_path_buf()
}

#[cfg(not(windows))]
fn node_native_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// CreateProcess rejects a cwd beyond MAX_PATH. Keep the native SDK directory
/// when it fits; for an over-long path walk its existing ancestors (same drive
/// and resource tree) and use the first one below MAX_PATH. Node still receives
/// the native long argv[1]/auth/session paths. If no ancestor fits, return the
/// native path unchanged and let CreateProcess fail explicitly.
#[cfg(windows)]
fn node_cwd_path(path: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStrExt;
    let native = node_native_path(path);
    let mut candidate: &Path = &native;
    loop {
        if candidate.as_os_str().encode_wide().count() < 260 && candidate.is_dir() {
            return candidate.to_path_buf();
        }
        match candidate.parent() {
            Some(parent) if parent != candidate => candidate = parent,
            _ => break,
        }
    }
    native
}

#[cfg(not(windows))]
fn node_cwd_path(path: &Path) -> PathBuf {
    path.to_path_buf()
}

fn build_command(layout: &RuntimeLayout, paths: &AgentPaths) -> anyhow::Result<Command> {
    // 测试假进程：用当前测试二进制扮演 Node（仅 cfg(test) + 显式 env；生产编译无此分支）。
    #[cfg(test)]
    if std::env::var("WORKBENCH_PI_TEST_FAKE_PROCESS").as_deref() == Ok("1") {
        let exe = std::env::current_exe()?;
        let mut c = Command::new(exe);
        c.args([
            "pi::fake_process::tests::fake_child",
            "--exact",
            "--nocapture",
            "--",
            "--auth-dir",
            &paths.auth_dir.display().to_string(),
            "--session-dir",
            &paths.session_dir.display().to_string(),
            "--auth-dir-acl-ready",
            "--require-bundled-node",
        ]);
        c.env("PI_FAKE_CHILD", "1");
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        c.creation_flags(CREATE_NO_WINDOW);
        return Ok(c);
    }
    if !layout.node_exe.is_file() {
        return Err(anyhow::anyhow!(
            "随包 node.exe 缺失：{}",
            layout.node_exe.display()
        ));
    }
    // Node must receive native (non-verbatim) paths; validation above still uses
    // the canonical layout, including all manifest/hash/long-path checks.
    let node_exe = node_native_path(&layout.node_exe);
    let sdk_entry = node_native_path(&layout.sdk_entry);
    let sdk_dir = node_cwd_path(&layout.sdk_dir);
    let auth_dir = node_native_path(&paths.auth_dir);
    let session_dir = node_native_path(&paths.session_dir);
    let mut c = Command::new(&node_exe);
    c.arg(&sdk_entry)
        .arg("--auth-dir")
        .arg(&auth_dir)
        .arg("--session-dir")
        .arg(&session_dir)
        .arg("--auth-dir-acl-ready")
        .arg("--require-bundled-node");
    c.current_dir(&sdk_dir);
    c.env_clear();
    for key in [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ] {
        if let Ok(v) = std::env::var(key) {
            c.env(key, v);
        }
    }
    if let Ok(sysroot) = std::env::var("SystemRoot") {
        c.env("PATH", format!("{sysroot}\\System32"));
    }
    c.env("PI_OFFLINE", "1");
    // PI_CODING_AGENT_DIR is consumed by the SDK's own fs calls; it must not
    // carry the Tauri canonicalize verbatim prefix either.
    c.env("PI_CODING_AGENT_DIR", &auth_dir);
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    Ok(c)
}

#[cfg(test)]
pub use test_support::*;

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvGuard(Vec<(String, Option<std::ffi::OsString>)>);
    impl EnvGuard {
        fn set(vars: &[(&str, &str)]) -> Self {
            let mut old = Vec::new();
            for (k, v) in vars {
                old.push(((*k).to_string(), std::env::var_os(k)));
                std::env::set_var(k, v);
            }
            Self(old)
        }
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in self.0.drain(..) {
                match v {
                    Some(v) => std::env::set_var(&k, v),
                    None => std::env::remove_var(&k),
                }
            }
        }
    }


    /// 真实随包 Node + SDK 的宿主握手/配置冒烟（不联网、不建会话、不写凭据）：
    /// 仅当工作区已同步 runtime 时运行；默认忽略，手动 `--ignored` 执行。
    #[test]
    #[ignore]
    fn real_runtime_handshake_smoke() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        if !root.join("RUNTIME_MANIFEST.json").is_file() {
            return;
        }
        let _env_vars = EnvGuard::set(&[("WORKBENCH_PI_TEST_SKIP_ACL", "1")]);
        let layout = super::super::runtime::verify(&root, false).unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "real-smoke").unwrap();
        let host = Host::start_with_db(layout, paths, tmp.path().join("workbench.db")).unwrap();
        let hs = host
            .call(
                "handshake",
                Some(json!({"protocol_version": 1})),
                None,
                None,
                Duration::from_secs(20),
            )
            .unwrap();
        assert_eq!(hs["protocol"], 1);
        assert_eq!(hs["sdk"]["version"], super::super::runtime::SDK_VERSION);
        assert_eq!(hs["runtime"]["node"], "v22.22.2");
        let cfg = host
            .call(
                "configure",
                Some(json!({
                    "provider": "deepseek",
                    "model": "deepseek-flash",
                    "base_url": "https://api.deepseek.com/v1",
                    "api": "openai-completions",
                    "thinking_level": "off"
                })),
                None,
                None,
                Duration::from_secs(20),
            )
            .unwrap();
        assert_eq!(cfg["configured"], true);
        let _ = host.clone().shutdown();
    }

    fn wait_for_fake_method(path: &std::path::Path, method: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(path) {
                if text.lines().any(|line| {
                    serde_json::from_str::<Value>(line)
                        .ok()
                        .and_then(|v| v.get("method").and_then(Value::as_str).map(|m| m == method))
                        .unwrap_or(false)
                }) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn responses_are_routed_by_id_even_when_out_of_order() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "reorder").unwrap();
        let record = tmp.path().join("fake-requests.jsonl");
        let record_str = record.to_string_lossy().to_string();
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
            ("PI_FAKE_REORDER", "1"),
            ("PI_FAKE_RECORD", &record_str),
        ]);
        let host = Host::start(test_support::fake_layout(tmp.path()), paths).unwrap();
        let h2 = host.clone();
        let slow = std::thread::spawn(move || {
            h2.call(
                "history",
                Some(json!({"session_id":"s","offset":0,"limit":10})),
                Some("s"),
                None,
                Duration::from_secs(5),
            )
            .unwrap()
        });
        if !wait_for_fake_method(&record, "history", Duration::from_secs(3)) {
            let _ = host.clone().shutdown();
            let _ = slow.join();
            panic!("history 请求未在 3s 内被 fake child 读取");
        }
        let cred = host
            .call(
                "credential_status",
                Some(json!({"provider":"fake"})),
                None,
                None,
                Duration::from_secs(5),
            )
            .unwrap();
        let hist = slow.join().unwrap();
        assert_eq!(cred["configured"], true);
        assert_eq!(hist["session_id"], "s");
        let _ = host.clone().shutdown();
    }

    #[test]
    fn abort_can_run_while_history_response_is_pending() {
        let _env = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "abort-race").unwrap();
        let record = tmp.path().join("fake-requests.jsonl");
        let record_str = record.to_string_lossy().to_string();
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
            ("PI_FAKE_REORDER", "1"),
            ("PI_FAKE_RECORD", &record_str),
        ]);
        let host = Host::start(test_support::fake_layout(tmp.path()), paths).unwrap();
        let h2 = host.clone();
        let slow = std::thread::spawn(move || {
            h2.call(
                "history",
                Some(json!({"session_id":"s","offset":0,"limit":10})),
                Some("s"),
                None,
                Duration::from_secs(5),
            )
            .unwrap()
        });
        if !wait_for_fake_method(&record, "history", Duration::from_secs(3)) {
            let _ = host.clone().shutdown();
            let _ = slow.join();
            panic!("history 请求未在 3s 内被 fake child 读取");
        }
        let aborted = host
            .call(
                "abort",
                Some(json!({})),
                Some("s"),
                Some("t"),
                Duration::from_secs(5),
            )
            .unwrap();
        assert_eq!(aborted["session_id"], "s");
        let hist = slow.join().unwrap();
        assert_eq!(hist["session_id"], "s");
        let _ = host.clone().shutdown();
    }

    #[test]
    fn native_lease_blocks_maintenance_until_turn_end() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
        ]);
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "lease").unwrap();
        let db = tmp.path().join("workbench.db");
        let host = Host::start_with_db(test_support::fake_layout(tmp.path()), paths, db.clone()).unwrap();
        host.begin_turn("s", "t").unwrap();
        let err = crate::db::access::exclusive(&db, Duration::from_millis(120), None)
            .err()
            .expect("active native lease 必须阻止维护独占");
        assert!(err.to_string().contains("超时"), "{err}");
        host.end_turn("s", "t");
        let gate = crate::db::access::exclusive(&db, Duration::from_secs(2), None).unwrap();
        drop(gate);
        let _ = host.clone().shutdown();
    }

    #[test]
    fn abort_confirmed_accepts_explicit_idle_for_requested_turn() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
        ]);
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "idle").unwrap();
        let host = Host::start_with_db(test_support::fake_layout(tmp.path()), paths, tmp.path().join("db")).unwrap();
        let v = host.abort_turn_confirmed("s", "t", Duration::from_secs(3)).unwrap();
        assert_eq!(v["idle"], true);
        assert_eq!(v["turn_id"], "t");
        let _ = host.clone().shutdown();
    }
    #[test]
    fn per_turn_lease_does_not_release_other_session_awaiting() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
        ]);
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "lease-two").unwrap();
        let db = tmp.path().join("workbench.db");
        let host = Host::start_with_db(test_support::fake_layout(tmp.path()), paths, db.clone()).unwrap();
        host.begin_turn("session-a", "turn-a").unwrap();
        host.begin_turn("session-b", "turn-b").unwrap();
        // B 完成只释放 B，A 仍在等审批，维护仍不能拿独占。
        host.end_turn("session-b", "turn-b");
        assert_eq!(host.active_turns(), vec![("session-a".to_string(), "turn-a".to_string())]);
        assert!(crate::db::access::exclusive(&db, Duration::from_millis(120), None).is_err());
        host.end_turn("session-a", "turn-a");
        let gate = crate::db::access::exclusive(&db, Duration::from_secs(2), None).unwrap();
        drop(gate);
        let _ = host.clone().shutdown();
    }
    #[test]
    fn maintenance_waits_for_delayed_abort_ack_not_pipe_write() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env_vars = EnvGuard::set(&[
            ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
            ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
            ("PI_FAKE_ABORT_DELAY_MS", "350"),
        ]);
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "lease-delay").unwrap();
        let db = tmp.path().join("workbench.db");
        let host = Host::start_with_db(test_support::fake_layout(tmp.path()), paths, db.clone()).unwrap();
        host.begin_turn("s", "t").unwrap();
        let acquired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let a2 = acquired.clone();
        let db2 = db.clone();
        let maint = std::thread::spawn(move || {
            let gate = crate::db::access::exclusive(&db2, Duration::from_secs(3), None).unwrap();
            a2.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(gate);
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!acquired.load(std::sync::atomic::Ordering::SeqCst), "管道写入前不得拿快照");
        let h2 = host.clone();
        let abort = std::thread::spawn(move || {
            h2.call(
                "abort",
                Some(json!({})),
                Some("s"),
                Some("t"),
                Duration::from_secs(3),
            )
            .unwrap()
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!acquired.load(std::sync::atomic::Ordering::SeqCst), "abort ack 前不得拿快照");
        abort.join().unwrap();
        host.end_turn("s", "t");
        maint.join().unwrap();
        assert!(acquired.load(std::sync::atomic::Ordering::SeqCst));
        let _ = host.clone().shutdown();
    }
    #[test]
    fn event_overflows_are_explicit_and_session_isolated() {
        let shared = Shared {
            pending: Mutex::new(HashMap::new()),
            pending_cv: Condvar::new(),
            events: Mutex::new(HashMap::new()),
            events_cv: Condvar::new(),
            closed: Mutex::new(None),
        };
        assert!(shared.push_event(json!({"session_id":"a","event":"turn_started"})));
        assert!(shared.push_event(json!({"session_id":"b","event":"turn_started"})));
        let a_len = shared.events.lock().unwrap().get("a").unwrap().len();
        let b_len = shared.events.lock().unwrap().get("b").unwrap().len();
        assert_eq!((a_len, b_len), (1, 1), "不同会话事件不得混桶");
        for _ in 0..100_000 {
            let _ = shared.push_event(json!({"session_id":"a","event":"text_delta"}));
        }
        assert!(shared.closed_reason().is_some(), "溢出必须显式终止而不是静默丢");
    }

    /// 本机假 OpenAI 端点（仅 loopback）：验证真实 Node/SDK → Rust Host → 工具回传 →
    /// 同一会话连续提问/重启历史。不含任何真实密钥/外网/个人会话。
    fn start_fake_openai() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut data = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                    if data.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let headers = String::from_utf8_lossy(&data[..pos]).to_string();
                let len = headers
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let body_start = pos + 4;
                while data.len() < body_start + len {
                    let n = s.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                }
                let body = String::from_utf8_lossy(&data[body_start..]).to_string();
                let has_tool_result = body.contains("\"role\":\"tool\"");
                let has_tools = body.contains("\"tools\"");
                let mut out = String::new();
                let push = |out: &mut String, delta: serde_json::Value, finish: Option<&str>| {
                    let chunk = json!({
                        "id":"chatcmpl-fake","object":"chat.completion.chunk",
                        "created":1,"model":"fake-model",
                        "choices":[{"index":0,"delta":delta,"finish_reason":finish}]
                    });
                    out.push_str(&format!("data: {}\n\n", chunk));
                };
                if has_tools && !has_tool_result {
                    push(
                        &mut out,
                        json!({"role":"assistant","tool_calls":[{
                            "index":0,"id":"call_real_1","type":"function",
                            "function":{"name":"workbench_query","arguments":"{\"query\":\"today\",\"kind\":\"todos\"}"}
                        }]}),
                        None,
                    );
                    push(&mut out, json!({}), Some("tool_calls"));
                } else {
                    push(&mut out, json!({"role":"assistant","content":"已根据宿主返回的业务结果完成查询。"}), None);
                    push(&mut out, json!({}), Some("stop"));
                }
                out.push_str("data: [DONE]\n\n");
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n{out}"
                    )
                    .as_bytes(),
                );
                let _ = s.flush();
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    fn next_event_of(host: &Arc<Host>, sid: &str) -> Value {
        loop {
            let ev = host
                .next_event(sid, Duration::from_secs(20))
                .unwrap()
                .unwrap_or_else(|| panic!("等待事件超时: {sid}"));
            if ev.get("event").is_some() {
                return ev;
            }
        }
    }

    #[test]
    #[ignore]
    fn real_runtime_fake_openai_tool_and_consecutive_flow() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        if !root.join("RUNTIME_MANIFEST.json").is_file() {
            return;
        }
        let _env_vars = EnvGuard::set(&[("WORKBENCH_PI_TEST_SKIP_ACL", "1")]);
        let layout = super::super::runtime::verify(&root, true).unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        let paths = super::super::paths::agent_paths_at(tmp.path(), "real-flow").unwrap();
        let base = start_fake_openai();
        let host = Host::start_with_db(layout.clone(), paths.clone(), tmp.path().join("workbench.db")).unwrap();
        host.call(
            "handshake",
            Some(json!({"protocol_version":1})),
            None,
            None,
            Duration::from_secs(20),
        )
        .unwrap();
        let cfg = json!({
            "provider":"fake","model":"fake-model","base_url":base,
            "api":"openai-completions","thinking_level":"off"
        });
        host.call("configure", Some(cfg.clone()), None, None, Duration::from_secs(20))
            .unwrap();
        host.call(
            "set_credential",
            Some(json!({"provider":"fake","api_key":"sk-test-real-flow"})),
            None,
            None,
            Duration::from_secs(20),
        )
        .unwrap();
        let created = host
            .call(
                "create_session",
                Some(json!({"session_id":"real-flow","tools":["workbench_query"],"system_prompt":"测试"})),
                None,
                None,
                Duration::from_secs(20),
            )
            .unwrap();
        let sid = "real-flow";
        host.begin_turn(sid, "t1").unwrap();
        host.call(
            "prompt",
            Some(json!({"text":"查询今天待办"})),
            Some(sid),
            Some("t1"),
            Duration::from_secs(20),
        )
        .unwrap();
        let req = loop {
            let ev = next_event_of(&host, sid);
            if ev["event"] == "tool_request" {
                break ev;
            }
        };
        assert_eq!(req["name"], "workbench_query");
        let call_id = req["call_id"].as_str().unwrap().to_string();
        host.call(
            "tool_result",
            Some(json!({"call_id":call_id,"text":"今天有 2 条待办","is_error":false,"details":null})),
            Some(sid),
            Some("t1"),
            Duration::from_secs(20),
        )
        .unwrap();
        let settled = loop {
            let ev = next_event_of(&host, sid);
            if ev["event"] == "settled" {
                break ev;
            }
        };
        assert_eq!(settled["status"], "completed", "{settled}");
        host.end_turn(sid, "t1");

        host.begin_turn(sid, "t2").unwrap();
        host.call(
            "prompt",
            Some(json!({"text":"再问一次"})),
            Some(sid),
            Some("t2"),
            Duration::from_secs(20),
        )
        .unwrap();
        let settled2 = loop {
            let ev = next_event_of(&host, sid);
            if ev["event"] == "settled" {
                break ev;
            }
        };
        assert_eq!(settled2["status"], "completed", "{settled2}");
        host.end_turn(sid, "t2");

        // 真实 SDK 已写原生 JSONL：离线读取可独立复核。
        let native_file = created["native_file"].as_str().unwrap();
        let offline = super::super::native::read(&paths, sid, Some(native_file)).unwrap();
        assert!(offline.messages.iter().any(|m| m.content.contains("查询今天待办")));

        let _ = host.clone().shutdown();
        // 重启：不再依赖模型/凭据即可读取原生历史（Host open_session + Rust offline reader）。
        let host2 = Host::start(layout, paths.clone()).unwrap();
        host2.call("configure", Some(cfg), None, None, Duration::from_secs(20))
            .unwrap();
        host2
            .call("set_credential", Some(json!({"provider":"fake","api_key":"sk-test-real-flow"})), None, None, Duration::from_secs(20))
            .unwrap();
        let opened = host2
            .call(
                "open_session",
                Some(json!({"session_id":sid,"tools":["workbench_query"],"system_prompt":"测试"})),
                None,
                None,
                Duration::from_secs(20),
            )
            .unwrap();
        assert_eq!(opened["session_id"], sid);
        let _ = host2.clone().shutdown();
    }

    #[cfg(windows)]
    #[test]
    fn node_native_path_strips_only_verbatim_disk_and_unc() {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        assert_eq!(
            node_native_path(Path::new(r"\\?\F:\work\sdk\src\main.mjs")),
            PathBuf::from(r"F:\work\sdk\src\main.mjs")
        );
        assert_eq!(
            node_native_path(Path::new(r"\\?\UNC\server\share\sdk\main.mjs")),
            PathBuf::from(r"\\server\share\sdk\main.mjs")
        );
        let volume = Path::new(r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\x");
        assert_eq!(node_native_path(volume), volume);

        // Preserve an unpaired UTF-16 code unit; do not route through lossy UTF-8.
        let mut units: Vec<u16> = r"\\?\F:\".encode_utf16().collect();
        units.push(0xD800);
        units.push(b'a' as u16);
        let unpaired = PathBuf::from(OsString::from_wide(&units));
        let converted: Vec<u16> = node_native_path(&unpaired)
            .as_os_str()
            .encode_wide()
            .collect();
        assert_eq!(converted.first(), Some(&(b'F' as u16)));
        assert!(converted.contains(&0xD800), "unpaired UTF-16 unit changed");
    }

    #[cfg(windows)]
    fn create_long_dir(path: &Path) {
        let extended = format!(r"\\?\{}", path.display());
        std::fs::create_dir_all(extended).unwrap();
    }

    #[cfg(windows)]
    fn write_long_file(path: &Path, bytes: &[u8]) {
        let extended = format!(r"\\?\{}", path.display());
        std::fs::write(extended, bytes).unwrap();
    }

    #[cfg(windows)]
    fn run_build_command_case(
        node: &Path,
        root: &Path,
        long: bool,
    ) -> (RuntimeLayout, AgentPaths, Value) {
        if long {
            create_long_dir(root);
        } else {
            std::fs::create_dir_all(root).unwrap();
        }
        let auth = root.join("auth");
        let session = root.join("session");
        if long {
            create_long_dir(&auth);
            create_long_dir(&session);
        } else {
            std::fs::create_dir_all(&auth).unwrap();
            std::fs::create_dir_all(&session).unwrap();
        }
        let probe = root.join("probe.mjs");
        let script = b"console.log(JSON.stringify({sentinel:'NODE_BUILD_COMMAND_OK',cwd:process.cwd(),entry:process.argv[1],coding:process.env.PI_CODING_AGENT_DIR}))\n";
        if long {
            write_long_file(&probe, script);
        } else {
            std::fs::write(&probe, script).unwrap();
        }
        let layout = RuntimeLayout {
            root: std::fs::canonicalize(root).unwrap(),
            node_exe: std::fs::canonicalize(node).unwrap(),
            sdk_entry: std::fs::canonicalize(&probe).unwrap(),
            sdk_dir: std::fs::canonicalize(root).unwrap(),
        };
        let paths = AgentPaths {
            agent_id: "test".into(),
            agent_root: layout.root.clone(),
            auth_dir: std::fs::canonicalize(&auth).unwrap(),
            session_dir: std::fs::canonicalize(&session).unwrap(),
            queue_dir: root.join("queue"),
        };
        assert!(layout.node_exe.to_string_lossy().starts_with(r"\\?\"));
        assert!(layout.sdk_entry.to_string_lossy().starts_with(r"\\?\"));
        assert!(paths.auth_dir.to_string_lossy().starts_with(r"\\?\"));

        let mut command = build_command(&layout, &paths).unwrap();
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "production build_command failed: {}\n{}",
            layout.sdk_entry.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let value: Value = serde_json::from_str(text.trim()).unwrap();
        (layout, paths, value)
    }

    /// Real bundled Node regression for the installed-release path: Tauri's
    /// canonicalized resource_dir is verbatim. This runs the production
    /// `build_command` (not a hand-built `Command`) first with canonical short
    /// cwd/entry, then with an over-260-char Chinese+space path; verifies cwd,
    /// argv entry and PI_CODING_AGENT_DIR reach Node in usable native form.
    #[cfg(windows)]
    #[test]
    #[ignore = "requires bundled Node runtime; run with --ignored"]
    fn bundled_node_accepts_canonicalized_build_command_paths() {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("pi-runtime")
            .join("runtime");
        let node = runtime.join("node").join("node.exe");
        assert!(
            node.is_file(),
            "bundled Node runtime missing; this ignored acceptance test must fail loudly: {}",
            node.display()
        );

        let tmp = tempfile::TempDir::new().unwrap();

        // Short canonical case first: must use sdk_dir itself as cwd.
        let short_root = tmp.path().join("short");
        let (short_layout, _short_paths, short_value) =
            run_build_command_case(&node, &short_root, false);
        assert_eq!(short_value["sentinel"], "NODE_BUILD_COMMAND_OK");
        let short_cwd = short_value["cwd"].as_str().unwrap();
        let short_entry = short_value["entry"].as_str().unwrap();
        let short_coding = short_value["coding"].as_str().unwrap();
        assert_eq!(Path::new(short_cwd), node_native_path(&short_layout.sdk_dir));
        assert_eq!(Path::new(short_entry), node_native_path(&short_layout.sdk_entry));
        assert_eq!(
            Path::new(short_coding),
            node_native_path(&_short_paths.auth_dir)
        );

        // Long Chinese/space path: entry/auth/env stay native long; cwd is the
        // nearest existing ancestor under the limit (same drive/resource tree).
        let mut long_root = tmp.path().to_path_buf();
        long_root.push("长路径 空格");
        for i in 0..7 {
            long_root.push(format!("段{i:02}-{}", "x".repeat(32)));
        }
        assert!(long_root.to_string_lossy().len() > 260);
        let (long_layout, long_paths, value) =
            run_build_command_case(&node, &long_root, true);
        assert_eq!(value["sentinel"], "NODE_BUILD_COMMAND_OK");
        let cwd = value["cwd"].as_str().unwrap();
        let entry = value["entry"].as_str().unwrap();
        let coding = value["coding"].as_str().unwrap();
        let native_sdk = node_native_path(&long_layout.sdk_dir);
        assert!(!cwd.starts_with(r"\\?\"), "cwd still verbatim: {cwd}");
        assert!(Path::new(cwd).is_dir(), "cwd is not an accessible directory: {cwd}");
        assert_eq!(Path::new(cwd), node_cwd_path(&long_layout.sdk_dir));
        assert!(Path::new(&native_sdk).starts_with(cwd), "cwd is not an ancestor: {cwd}");
        assert!(!entry.starts_with(r"\\?\"), "entry still verbatim: {entry}");
        assert!(!coding.starts_with(r"\\?\"), "coding dir still verbatim: {coding}");
        assert_eq!(Path::new(coding), node_native_path(&long_paths.auth_dir));
        assert_eq!(Path::new(entry), node_native_path(&long_layout.sdk_entry));
    }
}

#[cfg(test)]
mod test_support {
    use super::*;

    /// 测试辅助：给定运行时布局与路径启动假进程 host。
    pub fn start_fake(layout: RuntimeLayout, paths: AgentPaths) -> anyhow::Result<Arc<Host>> {
        Host::start(layout, paths)
    }

    pub fn fake_layout(root: &Path) -> RuntimeLayout {
        RuntimeLayout {
            root: root.to_path_buf(),
            node_exe: root.join("node.exe"),
            sdk_entry: root.join("main.mjs"),
            sdk_dir: root.to_path_buf(),
        }
    }
}
