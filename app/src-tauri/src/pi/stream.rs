//! 流式预览（非持久）：只保存在宿主进程内存，绝不冒充原生完整原文。
//!
//! 单个 Mutex 同时保护「预览表 + 终态墓碑」，delta/cancel/finish 原子化：
//! - 取消/终态后迟到 delta 直接丢弃，不会在 clear 与插墓碑之间复活；
//! - 预览有字符/字节上限，超出只截断**内存显示副本**并标记 `truncated`；
//!   完整原文仍由 SDK 原生 JSONL 保存，导出/转待办不读这里。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, Emitter};

const MAX_PREVIEW_CHARS: usize = 100_000;
const MAX_PREVIEW_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, serde::Serialize)]
pub struct StreamPreview {
    pub session_id: String,
    pub turn_id: String,
    pub content: String,
    pub updated_at: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Default)]
struct State {
    previews: HashMap<String, StreamPreview>,
    tombstoned: HashSet<String>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

pub fn init(app: AppHandle) {
    let _ = APP.set(app);
}

fn truncate_preview(p: &mut StreamPreview) {
    if p.content.chars().count() <= MAX_PREVIEW_CHARS && p.content.len() <= MAX_PREVIEW_BYTES {
        return;
    }
    let mut out = String::new();
    let mut bytes = 0usize;
    for ch in p.content.chars().take(MAX_PREVIEW_CHARS) {
        let n = ch.len_utf8();
        if bytes + n > MAX_PREVIEW_BYTES {
            break;
        }
        bytes += n;
        out.push(ch);
    }
    p.content = out;
    p.truncated = true;
}

pub fn delta(session_id: &str, turn_id: &str, text: &str) {
    let preview = {
        let Ok(mut g) = state().lock() else { return };
        if g.tombstoned.contains(turn_id) {
            return;
        }
        let e = g
            .previews
            .entry(turn_id.to_string())
            .or_insert_with(|| StreamPreview {
                session_id: session_id.to_string(),
                turn_id: turn_id.to_string(),
                content: String::new(),
                updated_at: crate::db::now_ts(),
                truncated: false,
            });
        e.content.push_str(text);
        e.updated_at = crate::db::now_ts();
        truncate_preview(e);
        e.clone()
    };
    if let Some(app) = APP.get() {
        let _ = app.emit("pi:stream", &preview);
    }
}

/// 正常完成/错误/中断：清预览并立终态墓碑；之后迟到 delta 不得复活。
pub fn finish(turn_id: &str) {
    let Ok(mut g) = state().lock() else { return };
    g.previews.remove(turn_id);
    g.tombstoned.insert(turn_id.to_string());
}

/// 仅清预览，不撤销已有墓碑；用于归档等显式清理。
pub fn clear(turn_id: &str) {
    if let Ok(mut g) = state().lock() {
        g.previews.remove(turn_id);
    }
}

/// 取消：同一锁内清预览 + 立墓碑。
pub fn cancel(turn_id: &str) {
    if let Ok(mut g) = state().lock() {
        g.previews.remove(turn_id);
        g.tombstoned.insert(turn_id.to_string());
    }
}

pub fn snapshot(session_id: &str) -> Vec<StreamPreview> {
    let Ok(g) = state().lock() else {
        return vec![];
    };
    let mut v: Vec<_> = g
        .previews
        .values()
        .filter(|p| p.session_id == session_id && !p.content.is_empty())
        .cloned()
        .collect();
    v.sort_by(|a, b| a.updated_at.cmp(&b.updated_at).then_with(|| a.turn_id.cmp(&b.turn_id)));
    v
}

pub fn all() -> Vec<StreamPreview> {
    let Ok(g) = state().lock() else {
        return vec![];
    };
    g.previews.values().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn preview_is_not_persistent_and_clears() {
        delta("s1", "t1", "你");
        delta("s1", "t1", "好");
        let v = snapshot("s1");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].content, "你好");
        assert_eq!(v[0].truncated, false);
        finish("t1");
        assert!(snapshot("s1").is_empty());
        delta("s1", "t1", "迟到");
        assert!(snapshot("s1").is_empty(), "终态后不得复活");
    }

    #[test]
    fn cancel_and_delta_are_atomic_under_barrier() {
        for i in 0..50 {
            let turn = format!("race-{i}");
            let barrier = Arc::new(Barrier::new(2));
            let a = {
                let b = barrier.clone();
                let t = turn.clone();
                std::thread::spawn(move || {
                    b.wait();
                    delta("s", &t, "迟到内容");
                })
            };
            let b = {
                let b = barrier.clone();
                let t = turn.clone();
                std::thread::spawn(move || {
                    b.wait();
                    cancel(&t);
                })
            };
            a.join().unwrap();
            b.join().unwrap();
            assert!(
                snapshot("s").iter().all(|p| p.turn_id != turn),
                "取消与 delta 竞态后不得留下预览"
            );
        }
    }

    #[test]
    fn preview_memory_is_bounded_but_native_is_source_of_truth() {
        let text = "汉".repeat(MAX_PREVIEW_CHARS + 100);
        delta("s", "big", &text);
        let v = &snapshot("s")[0];
        assert!(v.truncated);
        assert!(v.content.chars().count() <= MAX_PREVIEW_CHARS);
        assert!(v.content.len() <= MAX_PREVIEW_BYTES);
    }
}
