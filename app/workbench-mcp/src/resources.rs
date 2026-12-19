//! Templates and URI routing are common. Skill visibility comes from the host.
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rmcp::model::*;
use rusqlite::Connection;
use workbench_core::{db::Context, domain::*, markdown};

// A skill URI names a logical entry, never a filesystem path. Build and
// parse its two dynamic segments here so the index and both hosts agree.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub fn skill_uri(project_id: Option<&str>, stem: &str) -> String {
    let name = utf8_percent_encode(stem, SEGMENT);
    match project_id {
        None => format!("workbench://skill/{name}"),
        Some(id) => format!(
            "workbench://project-skill/{}/{name}",
            utf8_percent_encode(id, SEGMENT)
        ),
    }
}

fn decode_segment(raw: &str) -> anyhow::Result<std::borrow::Cow<'_, str>> {
    let decoded = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| validation("资源名称不是有效的 UTF-8"))?;
    if matches!(decoded.as_ref(), "" | "." | "..") || decoded.contains(['/', '\\', '\0']) {
        return Err(validation("资源名称必须是单个路径段"));
    }
    Ok(decoded)
}

pub trait SkillSource {
    fn index(&self, c: &Connection, project: Option<&str>) -> anyhow::Result<String>;
    fn read(&self, c: &Connection, project: Option<&str>, name: &str) -> anyhow::Result<String>;
}

pub fn templates() -> ListResourceTemplatesResult {
    ListResourceTemplatesResult {
        resource_templates: vec![
            ResourceTemplate::new("workbench://calendar/{date}", "calendar-day")
                .with_description("某日日历信息（待办/随手记/日报），date=YYYY-MM-DD")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://report/{period_type}/{key}", "report")
                .with_description("报告 Markdown（day=YYYY-MM-DD / week=YYYY-Www / month=YYYY-MM / quarter=YYYY-Qn / year=YYYY）")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://skills", "skill-index")
                .with_description("skill 索引：全部 skill 的元信息表（名称/类/scope/版本/状态/inject）")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://skill/{name}", "skill")
                .with_description("单个 skill 全文直读（name = 文件 stem，如 讨论存档；未知 name 报错）")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://project-skills/{project_id}", "project-skill-index")
                .with_description("项目 Skill 送达索引（project_id = 项目 UUID；未知/重名项目报错）")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://project-skill/{project_id}/{name}", "project-skill")
                .with_description("项目 Skill 全文（project_id + name；仅该项目 scope）")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("workbench://status", "status")
                .with_description("工作台概览：当前项目 / 进行中的待办（doing）/ 今日日历 / 最近 7 天事件流摘要 / 板块进度与悬置决定计数")
                .with_mime_type("text/markdown"),
        ],
        ..Default::default()
    }
}

pub fn response(uri: String, md: String) -> ReadResourceResponse {
    ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
        uri,
        mime_type: Some("text/markdown".into()),
        text: md,
        meta: None,
    }])
    .into()
}

/// workbench:// 各 resource 模板的只读渲染（未知 URI 返回校验类错误）
pub fn render(c: &Context<'_>, uri: &str, skills: &impl SkillSource) -> anyhow::Result<String> {
    let path = uri
        .strip_prefix("workbench://")
        .ok_or_else(|| validation(format!("未知 resource URI: {uri}")))?;
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["calendar", date] => with_read_snapshot(c, |conn| {
            period::parse_date(date)?;
            let mut md = markdown::render_report(conn, period::DAY, date)?;
            md.push_str("\n## 待办清单\n\n");
            for t in todos::list_for_day(conn, date)? {
                let mark = if t.done { "[x]" } else { "[ ]" };
                let ddl = if t.due_date.as_deref() == Some(date) && !t.done {
                    "（今日 DDL）"
                } else {
                    ""
                };
                md.push_str(&format!("- {mark} {}{}\n", t.title, ddl));
            }
            Ok(md)
        }),
        ["report", period_type, key] => markdown::render_report(c, period_type, key),
        ["skills"] => skills.index(c, None),
        ["skill", name] => skills.read(c, None, &decode_segment(name)?),
        ["project-skills", project_id] => skills.index(c, Some(&decode_segment(project_id)?)),
        ["project-skill", project_id, name] => skills.read(
            c,
            Some(&decode_segment(project_id)?),
            &decode_segment(name)?,
        ),
        ["status"] => with_read_snapshot(c, |conn| {
            let mut md = overview::render_status(c)?;
            // G11：板块进度 / 悬置决定计数（resource 面扩行、不加工具；数据全来自既有 domain 读函数）
            let bs = boards::list_with_progress(conn)?;
            let progress = if bs.is_empty() {
                "（无板块）".to_string()
            } else {
                bs.iter()
                    .map(|b| {
                        format!(
                            "{} {}%{}",
                            b.board.name,
                            b.pct,
                            if b.manual { "（手动）" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            };
            let pending = decisions::list(conn, Some(decisions::PENDING), None, None)?
                .items
                .len();
            md.push_str(&format!(
                "\n## 板块进度与悬置决定\n\n- 板块进度：{progress}\n- 悬置决定：{pending} 项\n"
            ));
            Ok(md)
        }),
        _ => Err(validation(format!("未知 resource URI: {uri}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use workbench_core::db::{migrate, Clock};

    struct Scopes;

    impl SkillSource for Scopes {
        fn index(&self, _: &Connection, project: Option<&str>) -> anyhow::Result<String> {
            Ok(project.unwrap_or("global").into())
        }

        fn read(
            &self,
            c: &Connection,
            project: Option<&str>,
            name: &str,
        ) -> anyhow::Result<String> {
            Ok(format!("{}/{}", self.index(c, project)?, name))
        }
    }

    #[test]
    fn resources_preserve_scope_and_reject_unknown_paths() {
        let db = Connection::open_in_memory().unwrap();
        migrate::run(&db).unwrap();
        let ctx = Context::new(&db, Clock::UtcPlusEight);
        assert_eq!(templates().resource_templates.len(), 7);
        for (uri, result) in [
            ("skills", "global"),
            ("skill/start", "global/start"),
            ("project-skills/p", "p"),
            ("project-skill/p/start", "p/start"),
        ] {
            assert_eq!(
                render(&ctx, &format!("workbench://{uri}"), &Scopes).unwrap(),
                result
            );
        }
        for uri in [
            "workbench://status",
            "workbench://calendar/2026-01-01",
            "workbench://report/day/2026-01-01",
        ] {
            assert!(!render(&ctx, uri, &Scopes).unwrap().is_empty());
        }
        for uri in [
            "other://status",
            "workbench://skill/a/b",
            "workbench://project-skill/p",
        ] {
            let error = render(&ctx, uri, &Scopes).unwrap_err();
            assert!(error.is::<ValidationError>(), "{uri}: {error}");
        }
    }

    #[test]
    fn business_resources_share_one_snapshot_in_both_hosts() {
        use std::cell::RefCell;

        thread_local! {
            static TRACE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        }
        let mut db = Connection::open_in_memory().unwrap();
        migrate::run(&db).unwrap();
        db.trace(Some(|sql| {
            let operation = sql.split_whitespace().next().unwrap_or("").to_uppercase();
            TRACE.with(|trace| trace.borrow_mut().push(operation));
        }));
        let ctx = Context::new(&db, Clock::UtcPlusEight);
        for uri in [
            "workbench://calendar/2026-01-01",
            "workbench://status",
            "workbench://report/day/2026-01-01",
        ] {
            TRACE.with(|trace| trace.borrow_mut().clear());
            render(&ctx, uri, &Scopes).unwrap();
            let statements = TRACE.with(|trace| trace.take());
            assert_eq!(statements.first().unwrap(), "BEGIN", "{uri}");
            assert_eq!(statements.last().unwrap(), "COMMIT", "{uri}");
            assert_eq!(
                statements.iter().filter(|s| *s == "BEGIN").count(),
                1,
                "{uri}"
            );
            assert!(db.is_autocommit());

            let outer = db.unchecked_transaction().unwrap();
            TRACE.with(|trace| trace.borrow_mut().clear());
            render(&ctx, uri, &Scopes).unwrap();
            let statements = TRACE.with(|trace| trace.take());
            assert!(!statements
                .iter()
                .any(|s| matches!(s.as_str(), "BEGIN" | "COMMIT" | "ROLLBACK")));
            outer.rollback().unwrap();
        }
        let error = render(&ctx, "workbench://calendar/invalid", &Scopes).unwrap_err();
        assert!(error.is::<ValidationError>());
        assert!(db.is_autocommit());
    }

    #[test]
    fn uri_segments_roundtrip_exactly_once_without_changing_scope() {
        let db = Connection::open_in_memory().unwrap();
        let ctx = Context::new(&db, Clock::UtcPlusEight);
        let name = "中文 #100% (保留%20)";
        for scope in [None, Some("global"), Some("项目 1")] {
            let uri = skill_uri(scope, name);
            assert!(uri.contains("%2520"));
            assert_eq!(
                uri.starts_with("workbench://project-skill/"),
                scope.is_some()
            );
            assert_eq!(
                render(&ctx, &uri, &Scopes).unwrap(),
                format!("{}/{name}", scope.unwrap_or("global"))
            );
        }
        assert_eq!(
            render(&ctx, "workbench://skill/直接读取", &Scopes).unwrap(),
            "global/直接读取"
        );
        assert_eq!(
            render(&ctx, "workbench://skill/a%252Fb", &Scopes).unwrap(),
            "global/a%2Fb"
        );
        for path in [
            "skill/",
            "skill/a%2Fb",
            "skill/a%5Cb",
            "skill/%ff",
            "skill/%00",
            "project-skills/%2E%2E",
            "project-skill/p%2Fq/name",
        ] {
            let uri = format!("workbench://{path}");
            let error = render(&ctx, &uri, &Scopes).unwrap_err();
            assert!(error.is::<ValidationError>(), "{uri}: {error}");
        }
    }
}
