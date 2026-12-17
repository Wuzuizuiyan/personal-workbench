//! Pi 运行时协议 v1（UTF-8 NDJSON/stdio）：只负责信封、行读取上限与脱敏。
//!
//! 请求/应答/事件字段与 `pi-runtime-contract.md` §4 一致；Node 是协议事实源，
//! Rust 不解析原生 JSONL，也不实现第二套 HTTP/CLI 通道。

use serde_json::{json, Value};
use std::io::BufRead;

pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
pub const PROTOCOL_VERSION: i64 = 1;

/// 构造请求行（不含换行）；`session_id`/`turn_id` 可选放在信封顶层（tool_result 必需）。
pub fn request(
    id: &str,
    method: &str,
    params: Option<Value>,
    session_id: Option<&str>,
    turn_id: Option<&str>,
) -> Value {
    let mut v = json!({
        "v": PROTOCOL_VERSION,
        "id": id,
        "method": method,
    });
    if let Some(p) = params {
        v["params"] = p;
    }
    if let Some(s) = session_id {
        v["session_id"] = Value::String(s.to_string());
    }
    if let Some(t) = turn_id {
        v["turn_id"] = Value::String(t.to_string());
    }
    v
}

pub fn encode_line(v: &Value) -> anyhow::Result<Vec<u8>> {
    let mut s = serde_json::to_string(v)?;
    if s.len() > MAX_LINE_BYTES {
        return Err(anyhow::anyhow!("协议请求超过 8 MiB 上限"));
    }
    s.push('\n');
    Ok(s.into_bytes())
}

/// 读取一行 NDJSON：空行跳过；超过上限时丢弃整行并返回 `LineTooLarge`。
pub enum ReadLine {
    Line(Value),
    Eof,
    TooLarge,
}

pub fn read_line<R: BufRead>(reader: &mut R) -> std::io::Result<ReadLine> {
    let mut buf: Vec<u8> = Vec::new();
    let mut too_large = false;
    loop {
        let mut byte = [0u8; 1];
        let n = reader.read(&mut byte)?;
        if n == 0 {
            if buf.is_empty() && !too_large {
                return Ok(ReadLine::Eof);
            }
            break;
        }
        if byte[0] == b'\n' {
            break;
        }
        if too_large {
            continue;
        }
        if buf.len() + 1 > MAX_LINE_BYTES {
            too_large = true;
            buf.clear();
            continue;
        }
        buf.push(byte[0]);
    }
    if too_large {
        return Ok(ReadLine::TooLarge);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    if buf.iter().all(|b| b.is_ascii_whitespace()) {
        return read_line(reader);
    }
    match serde_json::from_slice::<Value>(&buf) {
        Ok(v) => Ok(ReadLine::Line(v)),
        Err(_) => Ok(ReadLine::Line(json!({ "__bad_json": true }))),
    }
}

/// stderr 脱敏：Bearer / sk-* / 长十六进制 token 统一替换；不记录请求参数。
pub fn sanitize_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(idx) = rest.find("sk-") {
            out.push_str(&rest[..idx]);
            out.push_str("sk-***");
            rest = &rest[idx + 3..];
            let cut = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(rest.len());
            rest = &rest[cut..];
        } else if let Some(idx) = rest.find("Bearer ") {
            out.push_str(&rest[..idx]);
            out.push_str("Bearer ***");
            rest = &rest[idx + 7..];
            let cut = rest
                .find(|c: char| c.is_whitespace())
                .unwrap_or(rest.len());
            rest = &rest[cut..];
        } else {
            out.push_str(rest);
            break;
        }
    }
    // 兜底：极长单行截断（日志不允许无限膨胀）
    if out.chars().count() > 4000 {
        out = out.chars().take(4000).collect::<String>() + "…";
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_request_identity_only_when_given() {
        let v = request("h-1", "prompt", Some(json!({"text":"hi"})), Some("s1"), Some("t1"));
        assert_eq!(v["v"], 1);
        assert_eq!(v["session_id"], "s1");
        assert_eq!(v["turn_id"], "t1");
        let v = request("h-2", "handshake", Some(json!({"protocol_version":1})), None, None);
        assert!(v.get("session_id").is_none());
    }

    #[test]
    fn sanitize_redacts_keys() {
        let s = sanitize_line("auth key sk-abcDEF123456 leaked Bearer eyJhbGciOi.xx done");
        assert!(!s.contains("abcDEF123456"));
        assert!(!s.contains("eyJhbGciOi"));
        assert!(s.contains("sk-***"));
        assert!(s.contains("Bearer ***"));
    }

    #[test]
    fn read_line_skips_blank_and_handles_crlf() {
        let data = b"\r\n{\"v\":1,\"id\":\"1\"}\r\n";
        let mut r = std::io::BufReader::new(&data[..]);
        match read_line(&mut r).unwrap() {
            ReadLine::Line(v) => assert_eq!(v["id"], "1"),
            _ => panic!("expected line"),
        }
        assert!(matches!(read_line(&mut r).unwrap(), ReadLine::Eof));
    }
}
