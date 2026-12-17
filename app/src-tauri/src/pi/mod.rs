//! Pi 受管宿主（V8）：运行时校验、子进程协议、单许可调度、审批/授权、历史与维护门闩。
//!
//! Rust 是业务权限与状态的唯一权威；Node 只管理 SDK/原生会话/模型请求。
//! 旧 CLI/HTTP 执行器不再注册到生产调度（旧行只读留档）。

pub mod acl;
pub mod approvals;
pub mod cancel;
pub mod commands;
pub mod dispatch;
pub mod executions;
pub mod grants;
pub mod history;
pub mod host;
pub mod maintenance;
pub mod manager;
pub mod native;
pub mod paths;
pub mod protocol;
pub mod recovery;
pub mod recovery_host;
pub mod revision;
pub mod runtime;
pub mod scheduler;
pub mod stream;
pub mod tools;
pub mod turns;

#[cfg(test)]
pub mod fake_process;

/// 进程环境变量/全局 host 测试串行锁（测试 only）。
#[cfg(test)]
pub static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 工具执行/审批身份：会话、轮次、agent 全部来自宿主记录。
pub fn default_turn_timeout_secs() -> u64 {
    300
}

#[cfg(test)]
pub mod real_flow_tests;

#[cfg(test)]
pub mod real_recovery_tests;
