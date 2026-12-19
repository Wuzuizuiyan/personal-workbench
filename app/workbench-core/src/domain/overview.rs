use crate::db;

/// `workbench://status` 渲染：概览——当前项目 / 进行中任务 / 今日日历 / 最近 7 天事件流摘要。
/// 数据来自 projects、todos::focus、report::get_day、event_stream 和 todos::list_due_on。
pub fn render_status(conn: &db::Context<'_>) -> anyhow::Result<String> {
    let today = conn.today();
    let mut md = format!(
        "# 工作台概览\n\n> 生成时间：{} · skill 索引：`workbench://skills`\n\n",
        conn.now_ts()
    );

    // 当前项目（不含已归档）
    let projects = super::projects::list(conn, false)?;
    md.push_str(&format!("## 当前项目（{}）\n\n", projects.len()));
    if projects.is_empty() {
        md.push_str("- （无进行中的项目）\n");
    }
    for p in &projects {
        let desc = p.description.lines().next().unwrap_or("").trim();
        md.push_str(&format!(
            "- {}{}\n",
            p.name,
            if desc.is_empty() {
                String::new()
            } else {
                format!(" — {desc}")
            }
        ));
    }

    // 同首页「接着上次做」，包含未排期的进行中待办，排除归档项目。历史助理队列不代表正在工作。
    let active = super::todos::focus::read(conn, Some(&today), Some(1), Some(false), None)?.doing;
    md.push_str(&format!("\n## 进行中任务（{}）\n\n", active.len()));
    if active.is_empty() {
        md.push_str("- （无进行中任务）\n");
    }
    for t in active {
        let project = t
            .project_id
            .as_ref()
            .and_then(|id| projects.iter().find(|p| &p.id == id))
            .map(|p| p.name.as_str())
            .unwrap_or("未分项目");
        md.push_str(&format!(
            "- {} · {} · `{}`\n",
            t.title.replace(['\r', '\n'], " "),
            project.replace(['\r', '\n'], " "),
            t.id
        ));
    }

    // 今日日历摘要：复用 report::get_day（与日历 resource 同一读函数）与 todos::list_due_on（今日 DDL 口径）
    let day = super::report::get_day(conn, &today)?;
    let done = day.todos.iter().filter(|t| t.done).count();
    let ddl = super::todos::list_due_on(conn, &today)?;
    md.push_str(&format!("\n## 今日（{today}）\n\n"));
    md.push_str(&format!("- 待办：完成 {done} / {}\n", day.todos.len()));
    md.push_str(&format!(
        "- 今日 DDL：{}\n",
        if ddl.is_empty() {
            "无".to_string()
        } else {
            format!(
                "{} 项未完成 — {}",
                ddl.len(),
                ddl.iter()
                    .map(|t| t.title.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            )
        }
    ));
    md.push_str(&format!("- 随手记：{} 条\n", day.notes.len()));
    md.push_str(&format!("- 日报 B 层：{} 条\n", day.report.layer_b.len()));

    // 最近事件流摘要：按日计数（复用 event_stream::events，口径与全景一致）
    const STREAM_DAYS: i64 = 7;
    let stream = super::event_stream::events(conn, STREAM_DAYS)?;
    let kinds = [
        ("done_todo", "完成待办"),
        ("note", "随手记"),
        ("milestone", "里程碑"),
        ("decision", "决定"),
        ("ai_report", "AI 日报"),
        ("ddl", "DDL 提示"),
    ];
    md.push_str(&format!("\n## 最近 {STREAM_DAYS} 天事件流\n\n"));
    let mut any = false;
    for g in &stream {
        let parts: Vec<String> = kinds
            .iter()
            .filter_map(|(k, label)| {
                let n = g.events.iter().filter(|e| e.kind == *k).count();
                (n > 0).then(|| format!("{label} {n}"))
            })
            .collect();
        if parts.is_empty() {
            continue;
        }
        any = true;
        md.push_str(&format!("- {}：{}\n", g.date, parts.join(" · ")));
    }
    if !any {
        md.push_str(&format!("- （最近 {STREAM_DAYS} 天无事件）\n"));
    }
    Ok(md)
}
