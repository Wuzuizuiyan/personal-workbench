//! Pi 原生 JSONL 只读解析器（只读历史/导出/转待办用）。
//!
//! 与 SDK `SessionManager` 的当前格式对齐（`CURRENT_SESSION_VERSION = 3`）：
//! - 首行 `type:"session"` 头，含 `id`；后续每条 entry 有 `id/parentId`，从最后一条
//!   （leaf）沿 parentId 回溯出 active branch；
//! - 支持 compaction（`firstKeptEntryId`）与 context_edit；旧 v1 无 id/parentId 时
//!   按文件顺序补 id；
//! - 不启动 Node、不读凭据、不依赖 agent enabled，因此停用/清 key/备份恢复后仍可看历史。
//!
//! 损坏/缺失/头 id 不一致显式报错，不静默跳过。

use crate::domain::model::PiMessage;
use crate::pi::paths::AgentPaths;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct NativeRead {
    pub native_file: Option<String>,
    pub messages: Vec<PiMessage>,
}

fn safe_rel(rel: &str) -> anyhow::Result<()> {
    let p = Path::new(rel);
    if p.components().count() != 1
        || rel.contains('/')
        || rel.contains('\\')
        || rel == "."
        || rel == ".."
        || !rel.ends_with(".jsonl")
    {
        return Err(crate::domain::validation(format!(
            "原生会话引用必须是 session 根目录直接 .jsonl 文件: {rel}"
        )));
    }
    Ok(())
}

fn under_root(paths: &AgentPaths, p: &Path) -> anyhow::Result<()> {
    let root = std::fs::canonicalize(&paths.session_dir)?;
    let parent = p
        .parent()
        .ok_or_else(|| crate::domain::validation("原生会话路径无父目录"))?;
    let parent = std::fs::canonicalize(parent)?;
    if parent != root {
        return Err(crate::domain::validation(
            "原生会话文件越出 session 根目录，拒绝读取",
        ));
    }
    if crate::pi::acl::has_reparse_component(p)? {
        return Err(crate::domain::validation("原生会话文件是链接/重解析点，拒绝读取"));
    }
    Ok(())
}

/// 找 native 文件：优先索引 `native_ref`；否则按 `<timestamp>_<session_id>.jsonl` 唯一匹配。
pub fn locate(
    paths: &AgentPaths,
    session_id: &str,
    native_ref: Option<&str>,
) -> anyhow::Result<Option<PathBuf>> {
    if let Some(rel) = native_ref {
        safe_rel(rel)?;
        let p = paths.session_dir.join(rel);
        if !p.is_file() {
            return Err(anyhow::anyhow!(
                "原生会话文件缺失：{}（索引 ref={rel}）",
                p.display()
            ));
        }
        under_root(paths, &p)?;
        return Ok(Some(p));
    }
    if !paths.session_dir.is_dir() {
        return Ok(None);
    }
    let suffix = format!("_{session_id}.jsonl");
    let mut hits = Vec::new();
    for e in std::fs::read_dir(&paths.session_dir)? {
        let p = e?.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.ends_with(&suffix) && p.is_file() {
            if crate::pi::acl::has_reparse_component(&p)? {
                return Err(crate::domain::validation(
                    "原生会话文件是链接/重解析点，拒绝读取",
                ));
            }
            hits.push(p);
        }
    }
    match hits.len() {
        0 => Ok(None),
        1 => {
            under_root(paths, &hits[0])?;
            Ok(Some(hits.remove(0)))
        }
        _ => Err(anyhow::anyhow!(
            "同一会话存在多个原生文件，索引缺失无法确定权威文件（{} 个）",
            hits.len()
        )),
    }
}

fn ts(raw: Option<&str>) -> String {
    raw.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(crate::db::now_ts)
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                match item.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = item.get("text").and_then(Value::as_str) {
                            out.push(t.to_string());
                        }
                    }
                    Some("image") => out.push("[图片]".into()),
                    Some("thinking") => {}
                    Some("toolCall") => {
                        let name = item.get("name").and_then(Value::as_str).unwrap_or("tool");
                        out.push(format!("[工具调用: {name}]"));
                    }
                    _ => {}
                }
            }
            out.join("\n")
        }
        _ => String::new(),
    }
}

fn entry_message(entry: &Value) -> Option<PiMessage> {
    let id = entry.get("id")?.as_str()?.to_string();
    let created_at = ts(entry.get("timestamp").and_then(Value::as_str));
    match entry.get("type").and_then(Value::as_str)? {
        "message" => {
            let msg = entry.get("message")?;
            let role = msg.get("role").and_then(Value::as_str)?;
            let role = match role {
                "toolResult" => "tool",
                "custom" => "custom",
                other => other,
            };
            let mut content = text_of(msg.get("content").unwrap_or(&Value::Null));
            if role == "tool" {
                if let Some(name) = msg.get("toolName").and_then(Value::as_str) {
                    content = format!("[{name}]\n{content}");
                }
            }
            if content.trim().is_empty() && role == "assistant" {
                content = String::new();
            }
            Some(PiMessage {
                id,
                role: role.to_string(),
                content,
                created_at,
                turn_id: None,
                state: "done".into(),
            })
        }
        "custom_message" => Some(PiMessage {
            id,
            role: "custom".into(),
            content: text_of(entry.get("content").unwrap_or(&Value::Null)),
            created_at,
            turn_id: None,
            state: "done".into(),
        }),
        "compaction" => Some(PiMessage {
            id,
            role: "system".into(),
            content: format!(
                "[上下文压缩摘要]\n{}",
                entry.get("summary").and_then(Value::as_str).unwrap_or("")
            ),
            created_at,
            turn_id: None,
            state: "done".into(),
        }),
        "branch_summary" => Some(PiMessage {
            id,
            role: "system".into(),
            content: format!(
                "[分支摘要]\n{}",
                entry.get("summary").and_then(Value::as_str).unwrap_or("")
            ),
            created_at,
            turn_id: None,
            state: "done".into(),
        }),
        _ => None,
    }
}

/// 读 active branch（compaction-aware）。`file=None` 时返回空持久消息，由调用方决定是否
/// 因「有已完成轮次却无文件」报错。
pub fn read(
    paths: &AgentPaths,
    session_id: &str,
    native_ref: Option<&str>,
) -> anyhow::Result<NativeRead> {
    let Some(path) = locate(paths, session_id, native_ref)? else {
        return Ok(NativeRead {
            native_file: None,
            messages: vec![],
        });
    };
    let rel = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string);
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("读取原生会话失败（{}）：{e}", path.display()))?;
    let mut entries: Vec<Value> = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| {
            anyhow::anyhow!(
                "原生会话 JSON 损坏（{} 第 {} 行）：{e}",
                path.display(),
                i + 1
            )
        })?;
        entries.push(v);
    }
    let Some(header) = entries.first() else {
        return Err(anyhow::anyhow!(
            "原生会话文件为空/无 session 头：{}",
            path.display()
        ));
    };
    if header.get("type").and_then(Value::as_str) != Some("session") {
        return Err(anyhow::anyhow!(
            "原生会话首行不是 session 头：{}",
            path.display()
        ));
    }
    let header_id = header.get("id").and_then(Value::as_str).unwrap_or("");
    if header_id != session_id {
        return Err(anyhow::anyhow!(
            "原生会话头 id 与索引不一致（{} != {}）",
            header_id,
            session_id
        ));
    }
    let version = header.get("version").and_then(Value::as_i64).unwrap_or(1);
    if !(1..=3).contains(&version) {
        return Err(anyhow::anyhow!("不支持的原生会话版本: {version}"));
    }
    let mut body: Vec<Value> = entries.split_off(1);
    if version < 2 {
        let mut prev: Option<String> = None;
        for (i, e) in body.iter_mut().enumerate() {
            let id = format!("v1-{i}");
            e["id"] = Value::String(id.clone());
            e["parentId"] = prev
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null);
            prev = Some(id);
        }
    }
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for (i, e) in body.iter().enumerate() {
        let id = e
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("原生 entry 缺少 id（第 {} 条）", i + 2))?;
        if by_id.insert(id.to_string(), i).is_some() {
            return Err(anyhow::anyhow!("原生 entry id 重复: {id}"));
        }
    }
    let Some(last) = body.last() else {
        return Ok(NativeRead {
            native_file: rel,
            messages: vec![],
        });
    };
    let mut path_idx = Vec::new();
    let mut cur = last
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if !seen.insert(id.clone()) {
            return Err(anyhow::anyhow!("原生会话 parent 链成环: {id}"));
        }
        let Some(&idx) = by_id.get(&id) else {
            return Err(anyhow::anyhow!(
                "原生会话 parent 链断裂：找不到 entry {id}"
            ));
        };
        path_idx.push(idx);
        cur = body[idx]
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    path_idx.reverse();
    let branch: Vec<Value> = path_idx.iter().map(|i| body[*i].clone()).collect();
    // 历史/导出保留当前分支真实保存的完整顺序；`compaction` 只作为单独记录，
    // 绝不按模型上下文语义裁掉压缩前原文。turn 身份只认宿主写入的 custom marker。
    let mut messages = Vec::new();
    let mut current_turn: Option<String> = None;
    for e in &branch {
        if e.get("type").and_then(Value::as_str) == Some("custom")
            && e.get("customType").and_then(Value::as_str) == Some("workbench.turn")
        {
            current_turn = e
                .get("data")
                .and_then(|d| d.get("turn_id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            continue;
        }
        let Some(mut m) = entry_message(e) else { continue };
        m.turn_id = current_turn.clone();
        messages.push(m);
    }
    Ok(NativeRead {
        native_file: rel,
        messages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn paths(tmp: &Path) -> AgentPaths {
        let p = crate::pi::paths::agent_paths_at(tmp, "agent").unwrap();
        p.ensure_dirs().unwrap();
        p
    }

    fn write_session(paths: &AgentPaths, id: &str, lines: &[Value]) -> PathBuf {
        let file = paths.session_dir.join(format!("2026-10-21T00-00-00-000Z_{id}.jsonl"));
        let mut text = String::new();
        for l in lines {
            text.push_str(&serde_json::to_string(l).unwrap());
            text.push('\n');
        }
        std::fs::write(&file, text).unwrap();
        file
    }

    #[test]
    fn full_branch_keeps_pre_compaction_and_uses_custom_turn_markers() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        let id = "sess-1";
        let lines = vec![
            json!({"type":"session","version":3,"id":id,"timestamp":"2026-10-21T00:00:00Z"}),
            json!({"type":"custom","id":"m1","parentId":null,"customType":"workbench.turn","data":{"turn_id":"t1"}}),
            json!({"type":"message","id":"u1","parentId":"m1","timestamp":"2026-10-21T00:00:01Z",
                   "message":{"role":"user","content":"第一问"}}),
            json!({"type":"message","id":"a1","parentId":"u1","timestamp":"2026-10-21T00:00:02Z",
                   "message":{"role":"assistant","content":[{"type":"text","text":"第一答"}]}}),
            json!({"type":"compaction","id":"c1","parentId":"a1","timestamp":"2026-10-21T00:00:03Z",
                   "summary":"压缩","firstKeptEntryId":"u1","tokensBefore":10}),
            json!({"type":"custom","id":"m2","parentId":"c1","customType":"workbench.turn","data":{"turn_id":"t2"}}),
            json!({"type":"message","id":"u2","parentId":"m2","timestamp":"2026-10-21T00:00:04Z",
                   "message":{"role":"user","content":"第二问"}}),
            json!({"type":"message","id":"a2","parentId":"u2","timestamp":"2026-10-21T00:00:05Z",
                   "message":{"role":"assistant","content":[{"type":"text","text":"第二答"}]}}),
        ];
        let file = write_session(&p, id, &lines);
        let r = read(&p, id, file.file_name().unwrap().to_str()).unwrap();
        let texts: Vec<String> = r.messages.iter().map(|m| m.content.clone()).collect();
        assert!(texts.iter().any(|t| t.contains("第一问")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("第一答")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("压缩")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("第二问")));
        assert_eq!(
            r.messages.iter().find(|m| m.id == "u1").unwrap().turn_id.as_deref(),
            Some("t1")
        );
        assert_eq!(
            r.messages.iter().find(|m| m.id == "u2").unwrap().turn_id.as_deref(),
            Some("t2")
        );
    }

    #[test]
    fn old_file_without_marker_keeps_turn_id_none() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        let id = "sess-old";
        let file = write_session(
            &p,
            id,
            &[
                json!({"type":"session","version":3,"id":id,"timestamp":"2026-10-21T00:00:00Z"}),
                json!({"type":"message","id":"u","parentId":null,"timestamp":"2026-10-21T00:00:01Z",
                       "message":{"role":"user","content":"旧问题"}}),
                json!({"type":"message","id":"a","parentId":"u","timestamp":"2026-10-21T00:00:02Z",
                       "message":{"role":"assistant","content":[{"type":"text","text":"旧回答"}]}}),
            ],
        );
        let r = read(&p, id, file.file_name().unwrap().to_str()).unwrap();
        assert_eq!(r.messages.len(), 2);
        assert!(r.messages.iter().all(|m| m.turn_id.is_none()));
    }

    #[test]
    fn reads_real_sdk_generated_v3_fixture() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        let id = "sdk-fixture";
        let name = format!("2026-10-21T02-45-02-551Z_{id}.jsonl");
        std::fs::write(
            p.session_dir.join(&name),
            include_str!("fixtures/sdk-session-v3.jsonl"),
        )
        .unwrap();
        let r = read(&p, id, Some(&name)).unwrap();
        assert_eq!(r.messages.len(), 2);
        assert_eq!(r.messages[0].id, "bad04dcf");
        assert!(r.messages[0].content.contains("今天待办"));
        assert!(r.messages[1].content.contains("2 条待办"));
    }

    #[test]
    fn reads_real_sdk_turn_fixture_with_same_text_by_marker() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        let id = "sdk-turn-fixture";
        let name = format!("2026-10-21T03-29-14-898Z_{id}.jsonl");
        std::fs::write(
            p.session_dir.join(&name),
            include_str!("fixtures/sdk-session-with-turns.jsonl"),
        )
        .unwrap();
        let r = read(&p, id, Some(&name)).unwrap();
        assert_eq!(r.messages.len(), 4);
        assert_eq!(r.messages[0].turn_id.as_deref(), Some("t1"));
        assert_eq!(r.messages[1].turn_id.as_deref(), Some("t1"));
        assert_eq!(r.messages[2].turn_id.as_deref(), Some("t2"));
        assert_eq!(r.messages[3].turn_id.as_deref(), Some("t2"));
        assert_eq!(r.messages[0].content, r.messages[2].content);
    }

    #[test]
    fn damaged_and_id_mismatch_are_explicit_errors() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        let file = write_session(
            &p,
            "sess-2",
            &[json!({"type":"session","version":3,"id":"other"})],
        );
        let e = read(&p, "sess-2", file.file_name().unwrap().to_str()).unwrap_err();
        assert!(e.to_string().contains("头 id 与索引不一致"));
        let bad = p.session_dir.join("bad_sess-3.jsonl");
        std::fs::write(&bad, "{not-json\n").unwrap();
        assert!(read(&p, "sess-3", bad.file_name().unwrap().to_str()).is_err());
    }

    #[test]
    fn no_file_is_legal_empty_but_missing_indexed_file_is_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = paths(tmp.path());
        assert!(read(&p, "sess-none", None).unwrap().messages.is_empty());
        assert!(read(&p, "sess-none", Some("missing.jsonl")).is_err());
    }
}
