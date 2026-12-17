//! agent harness 适配器层：工作台（hub）连向各家 agent 的唯一扩展点（设计文档 §5）。
//! roster 一行 = 一份 config_json = 一个适配器实例；hub 按 kind 分发，无需注册代码。
//!
//! 安全边界（§9）：hub 信任 roster 配置，不信任任何 agent 的返回内容——
//! `fetch_result` 的产出是纯文本数据，任何环节不得解析执行为指令。

use serde::{Deserialize, Serialize};

/// 适配器配置：agent_roster.config_json 的解析结果（必须是 JSON 对象，roster 层已校验）。
pub type AdapterConfig = serde_json::Value;

/// 错误收敛：所有适配器失败走 HarnessError，retryable 决定是否计入重试（§6.3）。
/// config / 校验类错误不可重试（重跑同样失败），瞬时 IO 与进程类错误可重试。
#[derive(Debug, Clone, thiserror::Error)]
#[error("{msg}")]
pub struct HarnessError {
    pub msg: String,
    pub retryable: bool,
}

impl HarnessError {
    /// 配置/校验错误：重试无意义（retryable=false）。
    pub fn config(msg: impl Into<String>) -> Self {
        HarnessError { msg: msg.into(), retryable: false }
    }
    /// 瞬时失败：可重试（retryable=true）。
    pub fn retryable(msg: impl Into<String>) -> Self {
        HarnessError { msg: msg.into(), retryable: true }
    }
    /// 确定性失败：不可重试（retryable=false）。
    pub fn permanent(msg: impl Into<String>) -> Self {
        HarnessError { msg: msg.into(), retryable: false }
    }
}

/// A2A Agent Card 映射（§2.2）：agent 的身份与能力声明，缓存进 roster.card_json。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCard {
    pub name: String,
    pub description: String,
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// 轮询结果：适配器只报 Running/Done/Failed——timeout 是调度策略由 hub 判定（§5.1）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunState {
    Running,
    Done,
    Failed(String),
}

/// 派发信封（A2A Task 映射）：库内任务 id + 完整 prompt 快照 + 本次超时（hub 另有兜底）。
/// work_dir / work_dir_branch（V5 S6）：hub 据 agent_tasks.session_id 下发的会话
/// worktree——Some = cwd 直落该目录、不另建任务 worktree；None 保持 V3 每任务一个
/// worktree 行为（字段 additive，既有构造点用 ..Default::default() 不受影响）。
/// session_id（V5 S7）：任务所属工作台会话——Some 时适配器给子进程注入
/// `WORKBENCH_SESSION_ID` 环境变量（供子进程拉起的 --mcp 进程回填 todos.session_id），
/// 会话外任务 None（并显式清除该变量，防外层环境残留串源）。
#[derive(Debug, Clone, Default)]
pub struct TaskEnvelope {
    pub task_id: String,
    pub prompt: String,
    pub timeout_secs: u64,
    pub work_dir: Option<String>,
    pub work_dir_branch: Option<String>,
    pub session_id: Option<String>,
}

// —— 会话通道（V5，§11.1）：chat 信封与回复。接口面类型同 TaskEnvelope 惯例，不进 model.rs ——

/// 消息历史的一条（hub 从 messages 表组装，适配器不读库——星型 hub 纪律）。
#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: String,    // user | assistant（system 预留）
    pub content: String,
}

/// 一轮的派发信封：库内 session id + 全量消息历史 + 本轮超时（配置下发，hub 另有兜底）。
#[derive(Debug, Clone)]
pub struct ChatEnvelope {
    pub session_id: String,
    pub messages: Vec<ChatMessage>,
    pub timeout_secs: u64,
}

/// 一轮的回复。text 为适配器返回原文；64KB 尾部截断在 hub 写入点统一执行（§6），适配器不管。
#[derive(Debug, Clone)]
pub struct ChatReply {
    pub text: String,
}

/// 不透明句柄：CLI=PID 上下文、MCP=外部 task id、HTTP=job url。
/// hub 把它原样存进任务上下文（run_log 旁），适配器各自解析，hub 不理解其内部结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskHandle(pub String);

#[async_trait::async_trait]
pub trait AgentAdapter: Send + Sync {
    /// 返回 kind，与 agent_roster.kind 对应（"cli" | "http" | "mcp"）
    fn kind(&self) -> &'static str;

    /// 拉取/刷新 Agent Card（A2A Agent Card 映射）；本地 CLI 为静态卡片
    async fn card(&self, cfg: &AdapterConfig) -> Result<AgentCard, HarnessError>;

    /// 派发：把 prompt 交给 agent，返回任务句柄（外部任务 ID / PID / URL）
    async fn dispatch(&self, cfg: &AdapterConfig, task: &TaskEnvelope)
        -> Result<TaskHandle, HarnessError>;

    /// 轮询任务状态；hub 据返回值推进状态机（§6.1）
    async fn poll(&self, cfg: &AdapterConfig, handle: &TaskHandle)
        -> Result<RunState, HarnessError>;

    /// 取回结果正文（agent 结果正文入库的唯一入口，写入 result_text）
    async fn fetch_result(&self, cfg: &AdapterConfig, handle: &TaskHandle)
        -> Result<String, HarnessError>;

    /// hub 判定超时/取消后的清理（CLI=杀进程树；HTTP/MCP 的远端取消留各自实现）。
    /// 默认空实现——设计文档 §5.1 四方法之外的新增点，签名不影响既有适配器。
    async fn kill(&self, _handle: &TaskHandle) -> Result<(), HarnessError> {
        Ok(())
    }

    /// 会话通道：接收消息历史，返回一条回复（V5 新增，§11.1；单发同步调用，
    /// trait 内不轮询——出队/超时/重试/kill 由调度循环包裹，纪律同 §5.1）。
    /// 默认实现报不可重试错误；MCP/HTTP 适配器未来实现时自带（§11.5）。
    async fn chat(
        &self,
        _cfg: &AdapterConfig,
        _envelope: &ChatEnvelope,
    ) -> Result<ChatReply, HarnessError> {
        Err(HarnessError::config("该适配器未实现 chat 通道"))
    }

    /// dispatch 的非致命信息出口（默认丢弃）：CLI 适配器在白名单裸名直启失败、回落
    /// `cmd /c` 时经此把一行提示交给 hub 追加进 run_log。单 worker 串行下由调度循环在
    /// dispatch 前按任务设置；将来多 worker 须改为随 dispatch 调用传入。
    fn set_run_log_sink(&self, _sink: std::sync::Arc<dyn Fn(&str) + Send + Sync>) {}
}

pub mod cli;
pub mod http_api;
pub mod scheduler;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_error_retryable_flags() {
        assert!(!HarnessError::config("bad cfg").retryable);
        assert!(HarnessError::retryable("io blip").retryable);
        assert!(!HarnessError::permanent("exit 3").retryable);
        assert_eq!(HarnessError::config("x").to_string(), "x");
    }

    #[test]
    fn run_state_shape() {
        assert_eq!(RunState::Done, RunState::Done);
        assert_ne!(RunState::Running, RunState::Done);
        assert_eq!(RunState::Failed("e".into()), RunState::Failed("e".into()));
    }
}
