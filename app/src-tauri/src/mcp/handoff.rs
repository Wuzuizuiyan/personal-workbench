//! Desktop status uses the public run summary, never a provider's private payload.
use rusqlite::Connection;
use std::collections::HashSet;
use workbench_core::domain::runs;

// Never shorten an authorization into a different claim or let free text add
// Markdown blocks. Keep long, multiline and credential-like text in read_run.
fn brief(value: &str) -> &str {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if value.is_empty()
        || value.chars().count() > 80
        || value.chars().any(char::is_control)
        || value.contains(['`', '\\', '@', '\u{2028}', '\u{2029}'])
        || [
            "token", "secret", "password", "bearer ", "key=", "://", "密钥", "密码", "令牌",
        ]
        .iter()
        .any(|s| lower.contains(s))
    {
        return "见原记录";
    }
    value
}

pub(super) fn append(conn: &Connection, md: &mut String) {
    // Active excludes archived projects and stale task/project bindings.
    let Ok(page) = runs::list(
        conn,
        &runs::Filter {
            active: true,
            limit: Some(50),
            ..Default::default()
        },
    ) else {
        md.push_str("\n执行接续未知，未能读取本机执行记录。请先核对原执行。\n");
        return;
    };
    let mut seen = HashSet::new();
    let mut more = page.truncated;
    for (i, run) in page.items.iter().enumerate() {
        let Some(todo) = run.todo_id.as_deref() else {
            continue;
        };
        if !seen.insert((&run.project_id, todo)) || seen.len() > 5 {
            more = true;
            continue;
        }
        if seen.len() == 1 {
            md.push_str("\n## 执行接续\n\n本机登记摘要。按执行编号用 `desktop_query` 的 `read_run` 核对原约定与最新事件，勿以旧备注或摘要代替授权。\n\n");
        }
        let another = page.items[i + 1..]
            .iter()
            .any(|r| r.project_id == run.project_id && r.todo_id == run.todo_id);
        let source = match run.provider.as_str() {
            _ if another => "多次执行在办，先核对提供方",
            "client" if page.truncated => "客户端已登记，插件接入未知",
            "client" => "客户端已登记，当前未接入插件执行",
            _ => "已登记",
        };
        let state = match run.task_status.as_deref() {
            Some("done") => "待办已完成，执行未结束",
            Some("doing") if run.state == "waiting" => "等待中",
            Some("doing") => "进行中",
            _ => "待办在待做列，执行未结束",
        };
        let next = if another || run.task_status.as_deref() != Some("doing") {
            "先核对执行状态"
        } else {
            brief(&run.next)
        };
        md.push_str(&format!(
            "- {state} · {source} · 提供方 `{}` · 项目 `{}` · 待办 `{todo}` · 执行 `{}` 第 {} 版 · 登记授权 `{}` · 下一步 `{next}`\n",
            run.provider, run.project_id, run.run_id, run.revision, brief(&run.authorization)
        ));
    }
    if more {
        md.push_str("\n仅列部分最近执行。用 `list_runs` 按项目和待办核对其余在办记录。\n");
    }
    md.push_str("\n未上报的外部行动未知，普通待办无需接入。\n");
}
