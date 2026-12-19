//! Transaction policy for the headless MCP adapter. The common tool
//! declaration drives both the public schema and the SQLite access mode.
use crate::{db, domain::validation, store};
use anyhow::{Context, Result};
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};
use rusqlite::Connection;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

impl Access {
    pub fn for_tool(tool: &Tool) -> Option<Self> {
        let read_only = tool.annotations.as_ref()?.read_only_hint?;
        Some(if read_only { Self::Read } else { Self::Write })
    }

    pub fn describe(tool: &mut Tool) {
        if Self::for_tool(tool) == Some(Self::Write) {
            let schema = Arc::make_mut(&mut tool.input_schema);
            let fields = schema
                .entry("properties")
                .or_insert_with(|| serde_json::json!({}));
            fields["request_id"] = serde_json::json!({
                "type":"string", "minLength":1, "maxLength":120,
                "description":"同一次写入重试时复用，其他写入使用新编号"
            });
        }
    }
}

/// Match resource and tool reads. A single snapshot covers both the
/// readiness check and any subsequent multi-query report.
pub(crate) fn begin_read(c: &Connection) -> Result<()> {
    c.execute_batch("PRAGMA query_only=ON; BEGIN DEFERRED")?;
    store::check_ready(c)
}

struct Write {
    op: String,
    hash: String,
}

pub(crate) struct ToolTx {
    pub conn: Arc<Mutex<Connection>>,
    pub saved: Option<CallToolResult>,
    write: Option<Write>,
}

impl ToolTx {
    pub fn start(path: &Path, req: &mut CallToolRequestParams, access: Access) -> Result<Self> {
        let c = db::connect(path)?;
        let args = req.arguments.get_or_insert_with(Default::default);
        let request_id = args.remove("request_id");
        let (write, saved) = match access {
            Access::Read => {
                begin_read(&c)?;
                (None, None)
            }
            Access::Write => {
                let op = match request_id {
                    Some(id) => id
                        .as_str()
                        .filter(|s| !s.is_empty() && s.chars().count() <= 120)
                        .ok_or_else(|| validation("请求编号无效"))?
                        .to_owned(),
                    None => db::new_id(),
                };
                let hash = store::digest(serde_json::to_vec(&(&req.name, &args))?);
                c.execute_batch("BEGIN IMMEDIATE")?;
                store::check_ready(&c)?;
                let saved = store::receipt(&c, "local-mcp", &op, Some(&hash))?
                    .map(serde_json::from_value)
                    .transpose()?;
                (Some(Write { op, hash }), saved)
            }
        };
        Ok(Self {
            conn: Arc::new(Mutex::new(c)),
            saved,
            write,
        })
    }

    // Failure or cancellation drops the last handle and rolls back. Only
    // successful writes receive a receipt, including idempotent no-ops.
    pub fn finish(self, response: &CallToolResult) -> Result<()> {
        let c = self.conn.lock().ok().context("无法取得事务")?;
        if let Some(write) = self.write {
            store::append(&c, "local-mcp", &write.op)?;
            store::remember(
                &c,
                "local-mcp",
                &write.op,
                &write.hash,
                &serde_json::to_value(response)?,
            )?;
        }
        c.execute_batch("COMMIT")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_snapshot_has_no_write_access_and_sees_one_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("snapshot.db");
        store::initialize(&path, true).unwrap();
        let mut request = CallToolRequestParams::new("list_projects");
        let read = ToolTx::start(&path, &mut request, Access::Read).unwrap();
        let other = db::connect(&path).unwrap();
        other
            .busy_timeout(std::time::Duration::from_millis(100))
            .unwrap();
        other.execute("UPDATE sync_state SET cursor=1", []).unwrap();
        {
            let snapshot = read.conn.lock().unwrap();
            assert_eq!(store::state(&snapshot).unwrap().cursor, 0);
            assert!(snapshot
                .execute("UPDATE sync_state SET cursor=2", [])
                .is_err());
        }
        read.finish(&CallToolResult::success(vec![])).unwrap();
        assert_eq!(store::state(&other).unwrap().cursor, 1);
    }

    #[test]
    fn successful_no_op_has_a_receipt_without_an_empty_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("noop.db");
        store::initialize(&path, true).unwrap();
        let request = || {
            CallToolRequestParams::new("update_project")
                .with_arguments(serde_json::from_str(r#"{"request_id":"same"}"#).unwrap())
        };
        let tx = ToolTx::start(&path, &mut request(), Access::Write).unwrap();
        tx.finish(&CallToolResult::success(vec![])).unwrap();
        let replay = ToolTx::start(&path, &mut request(), Access::Write).unwrap();
        assert!(replay.saved.is_some());
        assert_eq!(
            store::state(&replay.conn.lock().unwrap()).unwrap().cursor,
            0
        );
    }
}
