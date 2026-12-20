//! Shared MCP contract. Hosts own connection lifetime, authorization,
//! transport and commit policy. Neither host is selected by a build flag.
pub mod params;
pub mod resources;
mod tools;
pub mod workspace;

use rmcp::ErrorData as McpError;
use rusqlite::Connection;
use workbench_core::{db::Context, domain::ValidationError, markdown::Change};

/// Keep the host guard alive through validation, execution and any local
/// report refresh. The server only supplies an already opened transaction.
pub trait Host: Send + Sync + 'static {
    type Access<'a>: std::ops::Deref<Target = Connection>
    where
        Self: 'a;

    fn access(&self) -> Result<Self::Access<'_>, McpError>;
    fn context<'a>(&self, conn: &'a Connection) -> Context<'a>;

    fn session_id(&self) -> Option<String> {
        None
    }

    fn refresh(&self, _conn: &Connection, _change: Change<'_>) {}
}

#[derive(Debug, Clone)]
pub struct Business<H> {
    pub host: H,
}

/// 错误码分流（C9）：领域校验类错误（`ValidationError` 标记，AI 可修正参数重试）→
/// `invalid_params`（-32602）；其余真内部错（DB/IO/时间换算等）→ `internal_error`（-32603）。
/// 消息文本两侧完全一致（Display 原样透传）。
pub fn err(e: anyhow::Error) -> McpError {
    match e.downcast_ref::<ValidationError>() {
        Some(v) => McpError::invalid_params(v.message().to_string(), None),
        None => McpError::internal_error(e.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use workbench_core::domain;

    /// C9：错误码分流——领域校验类（ValidationError 标记）→ invalid_params(-32602)，
    /// 消息文本与领域原样一致；其余 → internal_error(-32603)。
    #[test]
    fn err_splits_validation_and_internal() {
        let v = err(domain::validation("待办标题不能为空"));
        assert_eq!(v.code.0, -32602);
        assert_eq!(v.message.as_ref(), "待办标题不能为空");

        let internal = err(anyhow::anyhow!("disk full"));
        assert_eq!(internal.code.0, -32603);
        assert_eq!(internal.message.as_ref(), "disk full");
    }
}
