//! 每 agent 一个受管 Host 的管理器 + 配置/凭据命令所需的窄接口。
//!
//! 单进程内共享（Tauri 命令与 Pi 调度器看到同一个 Node 进程，审批恢复不会另起进程）。
//! 模型配置来自 `agent_roster.config_json`；本模块只读取非密钥字段，绝不回传 key。

use super::host::Host;
use super::paths::AgentPaths;
use super::runtime;
use crate::db;
use crate::domain::model::PiRuntimeStatus;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone)]
pub struct PiConfig {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub api: String,
    pub thinking_level: String,
    pub context_window: i64,
    pub max_tokens: i64,
}

impl PiConfig {
    pub fn from_agent_config(raw: &str) -> anyhow::Result<Self> {
        let v: Value = serde_json::from_str(raw)
            .map_err(|_| crate::domain::validation("Pi agent config_json 不是合法 JSON"))?;
        let get = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let provider = get("provider")
            .ok_or_else(|| crate::domain::validation("Pi 未配置 provider（请在 agent 配置中填写）"))?;
        let model = get("model")
            .ok_or_else(|| crate::domain::validation("Pi 未配置 model"))?;
        let base_url = get("base_url")
            .ok_or_else(|| crate::domain::validation("Pi 未配置 base_url"))?;
        Ok(Self {
            provider: provider.to_string(),
            model: model.to_string(),
            base_url: base_url.to_string(),
            api: get("api").unwrap_or("openai-completions").to_string(),
            thinking_level: get("thinking_level").unwrap_or("off").to_string(),
            context_window: v.get("context_window").and_then(Value::as_i64).unwrap_or(128_000),
            max_tokens: v.get("max_tokens").and_then(Value::as_i64).unwrap_or(8_192),
        })
    }

    fn request(&self) -> Value {
        json!({
            "provider": self.provider,
            "model": self.model,
            "base_url": self.base_url,
            "api": self.api,
            "thinking_level": self.thinking_level,
            "context_window": self.context_window,
            "max_tokens": self.max_tokens,
        })
    }

    fn signature(&self) -> String {
        self.request().to_string()
    }
}

pub struct HostManager {
    resource_dir: Option<PathBuf>,
    root: Option<PathBuf>,
    root_error: Option<String>,
    hosts: Mutex<HashMap<String, Arc<Host>>>,
    starting: Mutex<HashSet<String>>,
    start_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    errors: Mutex<HashMap<String, String>>,
    #[cfg(test)]
    fail_shutdown: Mutex<HashSet<String>>,
}

impl HostManager {
    pub fn new(resource_dir: Option<PathBuf>) -> Self {
        match runtime::resolve_root(resource_dir.as_deref()) {
            Ok(root) => Self {
                resource_dir,
                root: Some(root),
                root_error: None,
                hosts: Mutex::new(HashMap::new()),
                starting: Mutex::new(HashSet::new()),
                start_locks: Mutex::new(HashMap::new()),
                errors: Mutex::new(HashMap::new()),
                #[cfg(test)]
                fail_shutdown: Mutex::new(HashSet::new()),
            },
            Err(e) => Self {
                resource_dir,
                root: None,
                root_error: Some(format!("{e:#}")),
                hosts: Mutex::new(HashMap::new()),
                starting: Mutex::new(HashSet::new()),
                start_locks: Mutex::new(HashMap::new()),
                errors: Mutex::new(HashMap::new()),
                #[cfg(test)]
                fail_shutdown: Mutex::new(HashSet::new()),
            },
        }
    }

    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub fn root_error(&self) -> Option<&str> {
        self.root_error.as_deref()
    }

    pub fn status(&self, conn: &Connection, agent_id: &str) -> PiRuntimeStatus {
        let agent = match crate::domain::agents::get(conn, agent_id) {
            Ok(a) => a,
            Err(e) => {
                return PiRuntimeStatus {
                    available: false,
                    configured: false,
                    credential_configured: false,
                    initializing: false,
                    error: Some(format!("{e:#}")),
                }
            }
        };
        let (available, mut error) = runtime::availability(self.root());
        if available && agent.kind != "pi" {
            return PiRuntimeStatus {
                available: false,
                configured: false,
                credential_configured: false,
                initializing: false,
                error: Some("旧 agent 通道已退出（只读历史）".into()),
            };
        }
        let configured = PiConfig::from_agent_config(&agent.config_json).is_ok();
        if available && !configured {
            error = Some("Pi 未配置 provider/model/base_url".into());
        }
        let credential_configured = if configured {
            self.credential_configured(&agent)
        } else {
            false
        };
        let initializing = self
            .starting
            .lock()
            .map(|g| g.contains(agent_id))
            .unwrap_or(false);
        if !initializing {
            if let Ok(g) = self.errors.lock() {
                if let Some(e) = g.get(agent_id) {
                    error = Some(e.clone());
                }
            }
        }
        PiRuntimeStatus {
            available,
            configured,
            credential_configured,
            initializing,
            error: if initializing {
                Some("Pi 运行时正在初始化".into())
            } else {
                error
            },
        }
    }

    fn auth_file(&self, agent_id: &str) -> anyhow::Result<PathBuf> {
        Ok(super::paths::agent_paths(agent_id)?.auth_dir.join("auth.json"))
    }

    /// 只检查 auth.json 是否存在当前 provider 的 key；不返回、不记录 key。
    pub fn credential_configured(&self, agent: &crate::domain::model::Agent) -> bool {
        let Ok(cfg) = PiConfig::from_agent_config(&agent.config_json) else {
            return false;
        };
        let Ok(path) = self.auth_file(&agent.id) else {
            return false;
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        v.get(&cfg.provider)
            .and_then(|x| x.get("key"))
            .and_then(Value::as_str)
            .map(|k| !k.trim().is_empty())
            .unwrap_or(false)
    }

    fn configure_host(host: &Arc<Host>, cfg: &PiConfig) -> anyhow::Result<()> {
        host.call(
            "configure",
            Some(cfg.request()),
            None,
            None,
            std::time::Duration::from_secs(20),
        )?;
        *host.configured_sig.lock().unwrap() = Some(cfg.signature());
        Ok(())
    }

    fn agent_start_lock(&self, agent_id: &str) -> Arc<Mutex<()>> {
        let mut g = self.start_locks.lock().unwrap();
        g.entry(agent_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    /// 取或启动 agent 的 Host。每 agent 串行启动（不会并发启动两个会写同 auth 的 Node）；
    /// 每次调用都核对 DB 的 enabled 与 provider/model/base_url；繁忙时当前轮保留旧配置，
    /// 下一轮空闲自动 reconfigure。
    pub fn ensure(&self, conn: &Connection, agent_id: &str) -> anyhow::Result<Arc<Host>> {
        let lk = self.agent_start_lock(agent_id);
        let _started = lk
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi agent 启动锁中毒"))?;

        // 拿到锁后重新读库，避免用过期 enabled/config 启动。
        let agent = crate::domain::agents::get(conn, agent_id)?;
        if agent.kind != "pi" {
            return Err(crate::domain::validation("旧 agent 通道已退出，不能启动"));
        }
        if !agent.enabled {
            self.stop_agent(agent_id);
            return Err(crate::domain::validation("agent 已停用，不能启动"));
        }
        let cfg = PiConfig::from_agent_config(&agent.config_json)?;
        let sig = cfg.signature();

        if let Some(host) = self.get(agent_id) {
            let stop_error = self
                .errors
                .lock()
                .ok()
                .and_then(|g| g.get(agent_id).cloned())
                .is_some_and(|e| e.contains("停止未确认"));
            if !host.is_alive() || stop_error {
                // dead/hung Host 不能继续复用；先再次尝试 kill/退出，失败则明确报错。
                self.stop_agent(agent_id);
                if let Some(h) = self.get(agent_id) {
                    if !h.is_alive() || self.errors.lock().ok().and_then(|g| g.get(agent_id).cloned()).is_some_and(|e| e.contains("停止未确认")) {
                        return Err(anyhow::anyhow!(
                            "Pi Host 停止未确认，拒绝复用；请重试或重启"
                        ));
                    }
                }
            }
        }
        if let Some(host) = self.get(agent_id) {
            let current = host.configured_sig.lock().ok().and_then(|g| g.clone());
            if current.as_deref() != Some(sig.as_str()) {
                if host.has_active_turns() {
                    // 明确采用当前轮快照：不中断模型；下一个新轮次会再次走到这里并切换。
                    crate::log_line(&format!(
                        "[pi] agent {agent_id} 配置在运行中变更；当前轮沿用旧配置，后续轮次切换"
                    ));
                } else {
                    if let Err(e) = Self::configure_host(&host, &cfg) {
                        if let Ok(mut g) = self.errors.lock() {
                            g.insert(agent_id.to_string(), format!("{e:#}"));
                        }
                        return Err(e);
                    }
                }
            }
            return Ok(host);
        }

        {
            let mut g = self.starting.lock().unwrap();
            g.insert(agent_id.to_string());
        }
        let result = (|| -> anyhow::Result<Arc<Host>> {
            let root = self.root().ok_or_else(|| {
                anyhow::anyhow!("Pi 运行时不可用: {}", self.root_error().unwrap_or("未知"))
            })?;
            // 正式启动校验 manifest 下全部文件（同进程成功后缓存）。
            let layout = runtime::verify_cached(root, true)?;
            let paths = super::paths::agent_paths(&agent.id)?;
            let db_path = crate::db::conn_path(conn).unwrap_or_else(crate::db::db_path);
            let host = Host::start_with_db(layout, paths, db_path)?;
            Self::configure_host(&host, &cfg)?;
            Ok(host)
        })();
        if let Ok(mut g) = self.starting.lock() {
            g.remove(agent_id);
        }
        match &result {
            Ok(_) => {
                if let Ok(mut g) = self.errors.lock() {
                    g.remove(agent_id);
                }
            }
            Err(e) => {
                if let Ok(mut g) = self.errors.lock() {
                    g.insert(agent_id.to_string(), format!("{e:#}"));
                }
            }
        }
        let host = result?;
        let mut g = self
            .hosts
            .lock()
            .map_err(|_| anyhow::anyhow!("Pi host 表锁中毒"))?;
        if let Some(existing) = g.get(agent_id) {
            let existing = existing.clone();
            drop(g);
            let _ = host.clone().shutdown();
            return Ok(existing);
        }
        g.insert(agent_id.to_string(), host.clone());
        Ok(host)
    }

    pub fn active_hosts(&self) -> Vec<Arc<Host>> {
        self.hosts
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn get(&self, agent_id: &str) -> Option<Arc<Host>> {
        self.hosts.lock().ok()?.get(agent_id).cloned()
    }

    pub fn set_credential(
        &self,
        conn: &Connection,
        agent_id: &str,
        api_key: &str,
    ) -> anyhow::Result<()> {
        let key = api_key.trim();
        if key.is_empty() || key.chars().any(|c| c.is_control()) || key.len() > 4096 {
            return Err(crate::domain::validation("API key 为空、含控制字符或超长"));
        }
        let agent = crate::domain::agents::get(conn, agent_id)?;
        let cfg = PiConfig::from_agent_config(&agent.config_json)?;
        let host = self.ensure(conn, agent_id)?;
        host.call(
            "set_credential",
            Some(json!({"provider": cfg.provider, "api_key": key})),
            None,
            None,
            std::time::Duration::from_secs(15),
        )?;
        // 凭据文件不是 DB 业务表：显式递增 revision（不含 key），其他窗口轮询能感知。
        let _ = crate::pi::revision::bump(conn)?;
        Ok(())
    }

    pub fn clear_credential(&self, conn: &Connection, agent_id: &str) -> anyhow::Result<()> {
        let agent = crate::domain::agents::get(conn, agent_id)?;
        let cfg = PiConfig::from_agent_config(&agent.config_json)?;
        // 未启动且文件不存在 → 幂等成功；否则启动受管进程走 Node 的原生原子清除
        let file = self.auth_file(agent_id)?;
        if self.get(agent_id).is_none() && !file.exists() {
            return Ok(());
        }
        let host = self.ensure(conn, agent_id)?;
        host.call(
            "clear_credential",
            Some(json!({"provider": cfg.provider})),
            None,
            None,
            std::time::Duration::from_secs(10),
        )?;
        let _ = crate::pi::revision::bump(conn)?;
        Ok(())
    }

    pub fn stop_agent(&self, agent_id: &str) {
        let host = self.hosts.lock().ok().and_then(|mut g| g.remove(agent_id));
        if let Some(h) = host {
            if let Err(e) = h.clone().shutdown() {
                crate::log_line(&format!(
                    "[pi] agent {agent_id} 停止未确认，保留 Host/lease: {e:#}"
                ));
                if let Ok(mut g) = self.errors.lock() {
                    g.insert(agent_id.to_string(), format!("停止未确认: {e:#}"));
                }
                if let Ok(mut g) = self.hosts.lock() {
                    g.insert(agent_id.to_string(), h);
                }
            } else if let Ok(mut g) = self.errors.lock() {
                g.remove(agent_id);
            }
        }
    }

    /// 兼容旧调用：尽力停止（保持原签名/语义）；备份必须用 `stop_all_checked`。
    pub fn stop_all(&self) {
        let hosts: Vec<_> = {
            let Ok(mut g) = self.hosts.lock() else { return };
            g.drain().map(|(_, v)| v).collect()
        };
        for h in hosts {
            if let Err(e) = h.clone().shutdown() {
                crate::log_line(&format!(
                    "[pi] agent {} 停止未确认，保留 Host/lease: {e:#}",
                    h.agent_id
                ));
                if let Ok(mut g) = self.errors.lock() {
                    g.insert(h.agent_id.clone(), format!("停止未确认: {e:#}"));
                }
                if let Ok(mut g) = self.hosts.lock() {
                    g.insert(h.agent_id.clone(), h);
                }
            }
        }
    }

    /// 备份等已在维护 idle + access 独占下的调用：全部 Host 必须确认退出。
    ///
    /// 先在移除任何 Host 前拒绝仍有 active turn 的 Host（本接口不绕过运行态约束）；
    /// 任一 shutdown 失败则保留该 Host/native lease、写入 errors 并聚合返回错误，
    /// 不把错误清零冒充成功。
    pub fn stop_all_checked(&self) -> anyhow::Result<()> {
        let hosts: Vec<(String, Arc<Host>)> = {
            let g = self
                .hosts
                .lock()
                .map_err(|_| anyhow::anyhow!("Pi host 表锁中毒"))?;
            g.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        let active: Vec<String> = hosts
            .iter()
            .filter(|(_, h)| h.has_active_turns())
            .map(|(id, _)| id.clone())
            .collect();
        if !active.is_empty() {
            return Err(anyhow::anyhow!(
                "StopAllRefused: 仍有活动轮次/未确认 idle 的 Host：{}",
                active.join(", ")
            ));
        }

        let mut failures = Vec::new();
        for (agent_id, host) in hosts {
            {
                let Ok(mut g) = self.hosts.lock() else {
                    failures.push(format!("{agent_id}: host 表锁中毒"));
                    continue;
                };
                g.remove(&agent_id);
            }
            #[cfg(test)]
            let injected_fail = self
                .fail_shutdown
                .lock()
                .map(|mut g| g.remove(&agent_id))
                .unwrap_or(false);
            #[cfg(not(test))]
            let injected_fail = false;

            let result = if injected_fail {
                Err(anyhow::anyhow!("测试注入：shutdown 未确认"))
            } else {
                host.clone().shutdown()
            };
            match result {
                Ok(()) => {
                    if let Ok(mut g) = self.errors.lock() {
                        g.remove(&agent_id);
                    }
                }
                Err(e) => {
                    crate::log_line(&format!(
                        "[pi] agent {agent_id} 停止未确认，保留 Host/lease: {e:#}"
                    ));
                    if let Ok(mut g) = self.errors.lock() {
                        g.insert(agent_id.clone(), format!("停止未确认: {e:#}"));
                    }
                    if let Ok(mut g) = self.hosts.lock() {
                        g.insert(agent_id.clone(), host);
                    }
                    failures.push(format!("{agent_id}: {e:#}"));
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(anyhow::anyhow!(
                "StopAllIncomplete: {} 个 Host 未确认停止：{}",
                failures.len(),
                failures.join("；")
            ))
        }
    }

    /// 选择 host 的运行时路径（诊断/测试用）。
    pub fn runtime_root_string(&self) -> Option<String> {
        self.root().map(|p| p.display().to_string())
    }

    /// 每个 agent 的独立目录（凭据/会话/队列）。
    pub fn agent_paths(&self, agent_id: &str) -> anyhow::Result<AgentPaths> {
        super::paths::agent_paths(agent_id)
    }

    pub fn resource_dir(&self) -> Option<&Path> {
        self.resource_dir.as_deref()
    }
}

static GLOBAL: OnceLock<HostManager> = OnceLock::new();

/// GUI setup 调用一次：注册 resource_dir（安装态）并创建全局管理器。
pub fn init(resource_dir: Option<PathBuf>) -> &'static HostManager {
    GLOBAL.get_or_init(|| HostManager::new(resource_dir))
}

/// 全局管理器；未 init 时按「无 resource_dir」初始化（测试/非 GUI 调用）。
pub fn global() -> &'static HostManager {
    GLOBAL.get_or_init(|| HostManager::new(None))
}

/// 连接数据库（短连接）——命令层已持有 AppState，这里供调度器/测试使用。
pub fn with_conn<T>(db_path: &Path, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
    let conn = db::connect(db_path)?;
    f(&conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct EnvGuard(Vec<(String, Option<std::ffi::OsString>)>);
    impl EnvGuard {
        fn fake() -> Self {
            let vars = [
                ("WORKBENCH_PI_TEST_SKIP_ACL", "1"),
                ("WORKBENCH_PI_TEST_FAKE_PROCESS", "1"),
            ];
            let mut old = Vec::new();
            for (k, v) in vars {
                old.push((k.to_string(), std::env::var_os(k)));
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

    fn fake_host(tmp: &std::path::Path, agent_id: &str) -> Arc<Host> {
        let paths = crate::pi::paths::agent_paths_at(tmp, agent_id).unwrap();
        Host::start_with_db(
            crate::pi::host::fake_layout(tmp),
            paths,
            tmp.join(format!("{agent_id}.db")),
        )
        .unwrap()
    }

    #[test]
    fn stop_all_checked_empty_is_ok() {
        let m = HostManager::new(None);
        m.stop_all_checked().unwrap();
    }

    #[test]
    fn stop_all_checked_refuses_active_and_retains_host() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::fake();
        let tmp = tempfile::TempDir::new().unwrap();
        let m = HostManager::new(None);
        let host = fake_host(tmp.path(), "active");
        host.begin_turn("s", "t").unwrap();
        m.hosts.lock().unwrap().insert("active".into(), host.clone());
        let err = m.stop_all_checked().unwrap_err().to_string();
        assert!(err.contains("StopAllRefused"), "{err}");
        assert!(m.get("active").is_some(), "活动 Host 必须保留");
        host.end_turn("s", "t");
        m.stop_all_checked().unwrap();
    }

    #[test]
    fn stop_all_checked_mixed_failure_retains_and_then_clears() {
        let _lock = crate::pi::TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::fake();
        let tmp = tempfile::TempDir::new().unwrap();
        let m = HostManager::new(None);
        let bad = fake_host(tmp.path(), "bad");
        let good = fake_host(tmp.path(), "good");
        m.hosts.lock().unwrap().insert("bad".into(), bad.clone());
        m.hosts.lock().unwrap().insert("good".into(), good.clone());
        m.fail_shutdown.lock().unwrap().insert("bad".into());
        let err = m.stop_all_checked().unwrap_err().to_string();
        assert!(err.contains("StopAllIncomplete"), "{err}");
        assert!(m.get("bad").is_some(), "失败 Host 必须保留");
        assert!(m.get("good").is_none(), "成功 Host 必须移走");
        assert!(m.errors.lock().unwrap().contains_key("bad"));
        // 注入是一次性的：再次检查必须真正 shutdown 成功并清空。
        m.stop_all_checked().unwrap();
        assert!(m.hosts.lock().unwrap().is_empty());
        assert!(m.errors.lock().unwrap().is_empty());
    }
    #[test]
    fn config_requires_provider_model_base_url() {
        assert!(PiConfig::from_agent_config("{}").is_err());
        assert!(PiConfig::from_agent_config(r#"{"provider":"deepseek","model":"m"}"#).is_err());
        let cfg = PiConfig::from_agent_config(
            r#"{"provider":"deepseek","model":"deepseek-flash","base_url":"https://api.deepseek.com/v1"}"#,
        )
        .unwrap();
        assert_eq!(cfg.api, "openai-completions");
        assert_eq!(cfg.thinking_level, "off");
        assert_eq!(cfg.context_window, 128000);
    }
}
