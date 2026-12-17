//! 假 Pi 运行时（仅 cfg(test)）：当前测试二进制以 `PI_FAKE_CHILD=1` 启动时扮演 Node。
//!
//! 只用于隔离协议/调度/审批测试；不假装真实 SDK 端到端。真实 SDK 由主 agent
//! 同步 `app/pi-runtime` 后再跑受管进程联测。

#[cfg(test)]
mod tests {
    use crate::pi::protocol::{self, ReadLine};
    use serde_json::{json, Value};
    use std::io::{BufReader, Write};

    fn write_line(v: &Value) {
        let mut out = std::io::stdout().lock();
        let line = serde_json::to_string(v).unwrap();
        let _ = out.write_all(line.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
    }

    fn error(id: &Value, code: &str, message: &str) -> Value {
        json!({"v":1,"id":id,"ok":false,"error":{"code":code,"message":message}})
    }

    fn ok(id: &Value, result: Value) -> Value {
        json!({"v":1,"id":id,"ok":true,"result":result})
    }

    fn ev(event: &str, session: Option<&str>, turn: Option<&str>, extra: Value) -> Value {
        let mut v = json!({"v":1,"event":event,"session_id":session,"turn_id":turn});
        if let Value::Object(m) = extra {
            for (k, val) in m {
                v[k] = val;
            }
        }
        v
    }

    #[test]
    fn fake_child() {
        if std::env::var("PI_FAKE_CHILD").as_deref() != Ok("1") {
            return;
        }
        let record = std::env::var("PI_FAKE_RECORD").ok();
        let tools: Vec<String> = std::env::var("PI_FAKE_TOOL")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let abort_delay_ms: u64 = std::env::var("PI_FAKE_ABORT_DELAY_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let delay_ms: u64 = std::env::var("PI_FAKE_DELAY_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let cred_ok = std::env::var("PI_FAKE_CRED").as_deref() != Ok("0");
        let missing = std::env::var("PI_FAKE_MISSING").as_deref() == Ok("1");
        let history: Value = std::env::var("PI_FAKE_HISTORY")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| {
                json!([
                    {"id":"e1","role":"user","text":"你好","images":0,"timestamp":1},
                    {"id":"e2","role":"assistant","text":"你好，我是 Pi","tool_calls":[],"stop_reason":"stop","error_message":null,"timestamp":2}
                ])
            });
        let reorder = std::env::var("PI_FAKE_REORDER").as_deref() == Ok("1");
        let mut deferred_history: Option<(Value, Option<String>)> = None;
        let mut pending: Option<(String, String, Vec<String>, usize)> = None;
        let mut reader = BufReader::new(std::io::stdin());
        loop {
            let line = match protocol::read_line(&mut reader) {
                Ok(ReadLine::Line(v)) => v,
                Ok(ReadLine::Eof) => break,
                Ok(ReadLine::TooLarge) => break,
                Err(_) => break,
            };
            if let Some(path) = &record {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                {
                    let _ = writeln!(f, "{}", serde_json::to_string(&line).unwrap());
                }
            }
            let id = line.get("id").cloned().unwrap_or(Value::Null);
            let method = line.get("method").and_then(Value::as_str).unwrap_or("");
            let params = line.get("params").cloned().unwrap_or_else(|| json!({}));
            let sid = line.get("session_id").and_then(Value::as_str);
            let tid = line.get("turn_id").and_then(Value::as_str);
            match method {
                "handshake" => write_line(&ok(
                    &id,
                    json!({
                        "protocol":1,
                        "sdk":{"name":"@earendil-works/pi-coding-agent","version":"1.3.0"},
                        "runtime":{"node":"v22.22.2","platform":"win32","arch":"x64"},
                        "methods":["handshake","configure","set_credential","credential_status","clear_credential",
                                   "create_session","open_session","history","prompt","abort","close","shutdown","tool_result"],
                        "tools":["workbench_query","workbench_read_resource","workbench_delete_todo","workbench_dispatch_task"]
                    }),
                )),
                "configure" => write_line(&ok(
                    &id,
                    json!({"configured":true,"provider":params["provider"],"model":params["model"],
                           "credential_configured":cred_ok}),
                )),
                "set_credential" => write_line(&ok(
                    &id,
                    json!({"provider":params["provider"],"configured":true,"type":"api_key","source":"auth_file"}),
                )),
                "credential_status" => {
                    let resp = ok(&id, json!({"provider":params["provider"],"configured":cred_ok,"type":if cred_ok {Value::String("api_key".into())} else {Value::Null},"source":"auth_file"}));
                    if let Some((hid, hsid)) = deferred_history.take() {
                        // 先回后到的 credential_status，再回先到的 history：验证按 id 路由而非读顺序。
                        write_line(&resp);
                        write_line(&ok(&hid, json!({"session_id":hsid,"native_session_id":hsid,"native_file":"x.jsonl","total":0,"offset":0,"limit":200,"has_more":false,"messages":[]})));
                    } else {
                        write_line(&resp);
                    }
                }
                "clear_credential" => write_line(&ok(
                    &id,
                    json!({"provider":params["provider"],"configured":false,"type":Value::Null,"source":"auth_file"}),
                )),
                "create_session" | "open_session" => {
                    if missing {
                        write_line(&error(&id, "session_not_found", "native file missing"));
                        continue;
                    }
                    let sid = params.get("session_id").and_then(Value::as_str).unwrap_or("s");
                    write_line(&ok(
                        &id,
                        json!({"session_id":sid,"native_session_id":sid,
                               "native_file":format!("2026-10-21T00-00-00-000Z_{sid}.jsonl"),
                               "model":{"provider":"deepseek","id":"deepseek-flash"},
                               "tools":[],"mode":if method=="create_session" {"create"} else {"open"},
                               "busy":false,"warnings":[],"already_open":method=="open_session"}),
                    ));
                }
                "history" => {
                    if reorder {
                        deferred_history = Some((id.clone(), sid.map(str::to_string)));
                        continue;
                    }
                    let total = history.as_array().map(|a| a.len()).unwrap_or(0);
                    write_line(&ok(
                        &id,
                        json!({"session_id":sid,"native_session_id":sid,
                               "native_file":"x.jsonl","total":total,"offset":0,"limit":200,
                               "has_more":false,"messages":history}),
                    ));
                }
                "prompt" => {
                    if !cred_ok {
                        write_line(&error(&id, "credential_required", "no local credential"));
                        continue;
                    }
                    let sid = sid.unwrap_or("s").to_string();
                    let tid = tid.unwrap_or("t").to_string();
                    write_line(&ok(
                        &id,
                        json!({"accepted":true,"session_id":sid,"turn_id":tid}),
                    ));
                    if delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                    }
                    write_line(&ev("turn_started", Some(&sid), Some(&tid), json!({"prompt_chars":1})));
                    write_line(&ev("text_delta", Some(&sid), Some(&tid), json!({"delta":"回应"})));
                    if !tools.is_empty() {
                        let calls: Vec<String> = (0..tools.len()).map(|i| format!("call-{}", i + 1)).collect();
                        pending = Some((sid.clone(), tid.clone(), calls.clone(), 0));
                        for (i, tool) in tools.iter().enumerate() {
                            let call = calls[i].clone();
                            let args = if tool.contains("delete") {
                                json!({"id": format!("todo-{}", i + 1)})
                            } else if tool.contains("dispatch") {
                                json!({"agent_id":"target-1","prompt":format!("任务 {i}"),"scopes":[]})
                            } else {
                                json!({"query": "today"})
                            };
                            write_line(&ev(
                                "tool_request",
                                Some(&sid),
                                Some(&tid),
                                json!({"call_id":call,"name":tool,"args":args}),
                            ));
                        }
                    } else {
                        write_line(&ev(
                            "settled",
                            Some(&sid),
                            Some(&tid),
                            json!({"status":"completed","stop_reason":"stop","duration_ms":1,"error":null}),
                        ));
                    }
                }
                "tool_result" => {
                    let call = params.get("call_id").and_then(Value::as_str).unwrap_or("");
                    let Some((s, t, calls, done)) = pending.as_mut() else {
                        write_line(&error(&id, "stale_tool_result", "no matching pending call"));
                        continue;
                    };
                    if Some(s.as_str()) != sid || Some(t.as_str()) != tid || !calls.iter().any(|c| c == call) {
                        write_line(&error(&id, "stale_tool_result", "no matching pending call"));
                        continue;
                    }
                    *done += 1;
                    let all_done = *done >= calls.len();
                    let (ss, tt) = (s.clone(), t.clone());
                    write_line(&ok(
                        &id,
                        json!({"applied":true,"session_id":sid,"turn_id":tid,"call_id":call}),
                    ));
                    write_line(&ev(
                        "tool_finished",
                        Some(&ss),
                        Some(&tt),
                        json!({"call_id":call,"name":"","is_error":false,"duration_ms":1}),
                    ));
                    if all_done {
                        pending = None;
                        write_line(&ev(
                            "settled",
                            Some(&ss),
                            Some(&tt),
                            json!({"status":"completed","stop_reason":"stop","duration_ms":2,"error":null}),
                        ));
                    }
                }
                "abort" => {
                    if abort_delay_ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(abort_delay_ms));
                    }
                    write_line(&ok(
                        &id,
                        json!({"aborted":pending.is_some(),"idle":true,"active":pending.is_some(),"status":if pending.is_some(){"aborted"}else{"idle"},"session_id":sid,"turn_id":tid}),
                    ));
                    if let Some((hid, hsid)) = deferred_history.take() {
                        write_line(&ok(&hid, json!({"session_id":hsid,"native_session_id":hsid,"native_file":"x.jsonl","total":0,"offset":0,"limit":200,"has_more":false,"messages":[]})));
                    }
                    if let Some((s, t, _, _)) = pending.take() {
                        write_line(&ev(
                            "settled",
                            Some(&s),
                            Some(&t),
                            json!({"status":"aborted","stop_reason":"abort","duration_ms":1,"error":null}),
                        ));
                    }
                }
                "close" => write_line(&ok(
                    &id,
                    json!({"closed":true,"session_id":params["session_id"],"aborted":false}),
                )),
                "shutdown" => {
                    write_line(&ok(&id, json!({"shutdown":true})));
                    break;
                }
                _ => write_line(&error(&id, "unknown_method", method)),
            }
        }
    }
}
