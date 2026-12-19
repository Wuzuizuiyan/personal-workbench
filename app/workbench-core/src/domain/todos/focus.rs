//! 全景与日历的只读投影。开工与截止分列，绝不把事件数相加当作任务数。
//! 视图和 MCP 共用同一条读语句，避免并发改状态时一次返回两个版本的同一任务。
use super::{row_to_todo, Todo};
use crate::{db, domain::{period, validation}};
use rusqlite::params;
use serde::Serialize;

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct WorkFocus {
    /// 本地日期，日期窗口包含首尾两天。
    pub date: String,
    pub through: String,
    /// 开工日优先。没有开工日时沿用截止日，和 get_day 的日期规则一致。
    pub scheduled: Vec<Todo>,
    /// 未完成，按真实截止日从早到晚。include_overdue 决定是否包括窗口之前。
    pub deadlines: Vec<Todo>,
    /// 进行中，按最近更新时间降序。只查看不会更新 updated_at。
    pub doing: Vec<Todo>,
    /// 最近一个完成事项，按 done_at 取值，不用更新时间推测完成日期。
    pub recent_done: Option<Todo>,
}

pub fn read(
    conn: &db::Context<'_>,
    date: Option<&str>,
    days: Option<i64>,
    include_overdue: Option<bool>,
    project_id: Option<&str>,
) -> anyhow::Result<WorkFocus> {
    let date = date.map(str::to_owned).unwrap_or_else(|| conn.today());
    let days = days.unwrap_or(14);
    if !(1..=62).contains(&days) {
        return Err(validation("日期窗口应为 1 到 62 天"));
    }
    let through = period::parse_date(&date)?
        .checked_add_signed(chrono::Duration::days(days - 1))
        .ok_or_else(|| validation("截止日期超出范围"))?
        .to_string();
    if date.len() != 10 || through.len() != 10 {
        return Err(validation("日期窗口需要四位年份"));
    }
    let overdue = include_overdue.unwrap_or(true);
    // 归档项目不占用首页。未分项目、只设截止日期、未排期但正在做的任务均可见。
    let mut query = conn.prepare(
        "WITH visible AS (
            SELECT t.* FROM todos t
             WHERE t.deleted = 0 AND (?1 IS NULL OR t.project_id = ?1)
               AND (t.project_id IS NULL OR EXISTS (
                   SELECT 1 FROM projects p WHERE p.id = t.project_id
                     AND p.archived = 0 AND p.deleted = 0))
        )
        SELECT * FROM visible
         WHERE COALESCE(start_date, due_date) = ?2
            OR (done = 0 AND (status = 'doing'
                OR (due_date <= ?3 AND (?4 OR due_date >= ?2))))
            OR id = (SELECT id FROM visible WHERE done = 1 AND done_at IS NOT NULL
                     ORDER BY done_at DESC, id LIMIT 1)
         ORDER BY done, sort_order, created_at, id",
    )?;
    let rows = query.query_map(params![project_id, date, through, overdue], row_to_todo)?;
    let mut result = WorkFocus {
        date,
        through,
        scheduled: Vec::new(),
        deadlines: Vec::new(),
        doing: Vec::new(),
        recent_done: None,
    };
    for row in rows {
        let todo = row?;
        if todo.start_date.as_ref().or(todo.due_date.as_ref()) == Some(&result.date) {
            result.scheduled.push(todo.clone());
        }
        if todo.done {
            if todo.done_at.is_some()
                && result
                    .recent_done
                    .as_ref()
                    .is_none_or(|old| todo.done_at > old.done_at)
            {
                result.recent_done = Some(todo);
            }
            continue;
        }
        if todo
            .due_date
            .as_ref()
            .is_some_and(|d| d <= &result.through && (overdue || d >= &result.date))
        {
            result.deadlines.push(todo.clone());
        }
        if todo.status == "doing" {
            result.doing.push(todo);
        }
    }
    result.deadlines.sort_by(|a, b| a.due_date.cmp(&b.due_date));
    result.doing.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use crate::domain::{projects, todos};

    fn add(c: &Connection, start: Option<&str>, due: Option<&str>, project: Option<&str>) -> Todo {
        todos::create(
            &crate::db::context(c),
            &todos::NewTodo {
                title: "提交试用包".into(),
                start_date: start.map(str::to_string),
                due_date: due.map(str::to_string),
                project_id: project.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn cross_day_window_preserves_identity_and_due_only() {
        let c = crate::db::test_conn();
        let ctx = crate::db::context(&c);
        let a = add(&c, Some("2026-12-16"), Some("2026-12-18"), None);
        let b = add(&c, Some("2026-12-16"), Some("2026-12-22"), None);
        let due_only = add(&c, None, Some("2026-12-18"), None);
        let late = add(&c, None, Some("2026-12-15"), None);
        let x = read(&ctx, Some("2026-12-16"), Some(3), None, None).unwrap();
        assert_eq!(x.through, "2026-12-18");
        assert_eq!(x.scheduled.len(), 2);
        assert_eq!(x.deadlines.len(), 3);
        assert_eq!(x.deadlines[0].id, late.id);
        assert!(x.deadlines.iter().any(|t| t.id == a.id));
        assert!(!x.deadlines.iter().any(|t| t.id == b.id));
        let y = read(&ctx, Some("2026-12-18"), Some(1), Some(false), None).unwrap();
        assert_eq!(y.scheduled.len(), 1);
        assert_eq!(y.scheduled[0].id, due_only.id);
        assert_eq!(y.deadlines.len(), 2);
        assert!(y.deadlines.iter().any(|t| t.id == a.id));
        todos::set_done(&ctx, &a.id, true, None).unwrap();
        todos::delete(&ctx, &due_only.id).unwrap();
        let z = read(&ctx, Some("2026-12-18"), Some(1), Some(false), None).unwrap();
        assert!(z.deadlines.is_empty() && z.scheduled.is_empty());
        assert_eq!(z.recent_done.unwrap().id, a.id);
    }

    #[test]
    fn resume_ignores_browsing_archived_and_completed() {
        let c = crate::db::test_conn();
        let ctx = crate::db::context(&c);
        let p = projects::create(&ctx, "桌面", "#112233", None).unwrap();
        let a = add(&c, None, None, Some(&p.id));
        let b = add(&c, None, None, None);
        todos::set_status(&ctx, &a.id, "doing").unwrap();
        todos::set_status(&ctx, &b.id, "doing").unwrap();
        c.execute(
            "UPDATE todos SET updated_at='2025-10-04 12:00:00' WHERE id=?1",
            [&a.id],
        )
        .unwrap();
        todos::get(&c, &a.id).unwrap();
        let current = || read(&ctx, None, None, None, None).unwrap();
        assert_eq!(current().doing[0].id, b.id);
        let single = read(&ctx, None, None, None, Some(&p.id)).unwrap();
        assert_eq!(single.doing.len(), 1);
        assert_eq!(single.doing[0].id, a.id);
        todos::set_status(&ctx, &b.id, "done").unwrap();
        assert_eq!(current().doing[0].id, a.id);
        projects::set_archived(&ctx, &p.id, true).unwrap();
        assert!(current().doing.is_empty());
        assert_eq!(current().recent_done.unwrap().id, b.id);
    }

    #[test]
    fn validates_window_and_leap_day() {
        let c = crate::db::test_conn();
        let ctx = crate::db::context(&c);
        for (d, len) in [
            ("2026-02-29", 1),
            ("2026-01-01", 0),
            ("2026-01-01", 63),
            ("9999-12-31", 2),
        ] {
            assert!(read(&ctx, Some(d), Some(len), None, None).is_err());
        }
        assert_eq!(
            read(&ctx, Some("2028-02-28"), Some(2), None, None)
                .unwrap()
                .through,
            "2028-02-29"
        );
    }
}
