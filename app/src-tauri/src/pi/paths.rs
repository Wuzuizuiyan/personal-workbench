//! Pi 管理目录布局（每 agent 独立）：
//!
//! ```text
//! <data_root>/pi/agents/<agent_id>/
//!   auth/       # auth.json（仅本 agent；宿主收紧 ACL）
//!   sessions/   # Pi 原生 *.jsonl（正文权威）
//!   queue/      # 未发送轮次输入文件（<turn_id>.txt）
//! ```
//!
//! - 根可被 `WORKBENCH_PI_ROOT` 覆盖（隔离测试/便携安装）；生产默认 `db::data_root()/pi`。
//! - agent_id 只接受安全字符（UUID / 简单 id），拒绝路径分隔符与 `.`/`..`。
//! - auth 与 sessions 互不包含；queue 只放输入引用，正文不进 SQLite。

#[cfg(not(test))]
use crate::db;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AgentPaths {
    pub agent_id: String,
    pub agent_root: PathBuf,
    pub auth_dir: PathBuf,
    pub session_dir: PathBuf,
    pub queue_dir: PathBuf,
}

/// agent id 安全校验（与协议 session id 同口径的宽松版）：非空、≤128、无分隔符/控制字。
pub fn validate_agent_id(id: &str) -> anyhow::Result<()> {
    if id.is_empty() || id.len() > 128 {
        return Err(crate::domain::validation("agent id 长度非法"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(crate::domain::validation(format!("agent id 含非法字符: {id}")));
    }
    if id == "." || id == ".." || id.starts_with('.') || id.ends_with('.') {
        return Err(crate::domain::validation(format!("agent id 非法: {id}")));
    }
    Ok(())
}

/// Pi 管理根（所有 agent 的父目录）。
pub fn pi_root() -> PathBuf {
    if let Ok(v) = std::env::var("WORKBENCH_PI_ROOT") {
        let v = v.trim();
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    // 测试默认落系统临时目录（不写用户文档目录；DSH 沙箱下文档目录可能不可写）。
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!("workbench-pi-tests-{}", std::process::id()));
    }
    #[cfg(not(test))]
    db::data_root().join("pi")
}

pub fn agent_paths(agent_id: &str) -> anyhow::Result<AgentPaths> {
    agent_paths_at(&pi_root(), agent_id)
}

/// 显式根（测试/未来便携安装用）：不在内部读全局 env。
pub fn agent_paths_at(root: &Path, agent_id: &str) -> anyhow::Result<AgentPaths> {
    validate_agent_id(agent_id)?;
    let agent_root = root.join("agents").join(agent_id);
    Ok(AgentPaths {
        agent_id: agent_id.to_string(),
        auth_dir: agent_root.join("auth"),
        session_dir: agent_root.join("sessions"),
        queue_dir: agent_root.join("queue"),
        agent_root,
    })
}

impl AgentPaths {
    /// 建目录（auth/session/queue）。只创建目录，不写凭据；ACL 由 acl 模块收紧。
    pub fn ensure_dirs(&self) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.agent_root)?;
        #[cfg(unix)]
        crate::pi::acl::ensure_secure_auth_dir(&self.auth_dir)?;
        #[cfg(windows)]
        std::fs::create_dir_all(&self.auth_dir)?;
        std::fs::create_dir_all(&self.session_dir)?;
        std::fs::create_dir_all(&self.queue_dir)?;
        Ok(())
    }

    pub fn queue_file(&self, turn_id: &str) -> PathBuf {
        self.queue_dir.join(format!("{turn_id}.txt"))
    }

    /// 写队列输入文件（同目录临时文件 + rename，避免半截正文被发送）。
    pub fn write_queue_input(&self, turn_id: &str, text: &str) -> anyhow::Result<String> {
        validate_turn_id(turn_id)?;
        std::fs::create_dir_all(&self.queue_dir)?;
        let rel = format!("{turn_id}.txt");
        let final_path = self.queue_dir.join(&rel);
        let tmp = self.queue_dir.join(format!(".{turn_id}.tmp"));
        std::fs::write(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &final_path)?;
        Ok(rel)
    }

    pub fn read_queue_input(&self, rel: &str) -> anyhow::Result<String> {
        let name = Path::new(rel)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| crate::domain::validation("队列输入引用非法"))?;
        if name != rel || !name.ends_with(".txt") {
            return Err(crate::domain::validation(format!(
                "队列输入引用必须是 queue 目录直接子文件: {rel}"
            )));
        }
        Ok(std::fs::read_to_string(self.queue_dir.join(name))?)
    }
}

/// 轮次 id 安全校验（宿主生成 UUID；也允许测试用简单串）。
pub fn validate_turn_id(id: &str) -> anyhow::Result<()> {
    if id.is_empty() || id.len() > 128 {
        return Err(crate::domain::validation("turn id 长度非法"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(crate::domain::validation(format!("turn id 含非法字符: {id}")));
    }
    if id == "." || id == ".." {
        return Err(crate::domain::validation("turn id 非法"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_ids() {
        for bad in ["", "..", ".", "a/b", "a\\b", "a b", ".hidden", "x."] {
            assert!(validate_agent_id(bad).is_err(), "agent id {bad:?}");
        }
        for ok in ["pi", "0b7c", "a_b-c.d"] {
            assert!(validate_agent_id(ok).is_ok(), "agent id {ok:?}");
        }
        for bad in ["", "..", "a/b", "a\\b", "a b"] {
            assert!(validate_turn_id(bad).is_err(), "turn id {bad:?}");
        }
    }

    #[test]
    fn queue_roundtrip_and_path_escape_rejected() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = agent_paths_at(tmp.path(), "agent-1").unwrap();
        p.ensure_dirs().unwrap();
        let rel = p.write_queue_input("turn-1", "你好").unwrap();
        assert_eq!(rel, "turn-1.txt");
        assert_eq!(p.read_queue_input(&rel).unwrap(), "你好");
        assert!(p.read_queue_input("../escape.txt").is_err());
        assert!(p.read_queue_input("sub/turn.txt").is_err());
    }
}
