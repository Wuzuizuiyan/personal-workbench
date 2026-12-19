//! 报告双层模型：
//! - A 层（本模块 `aggregate()` 唯一定义）：实时 SQL 聚合，不落库，永远准确。
//!   前端、MCP、Markdown 导出三方都调用这里——统计口径只允许存在一份。
//! - B 层（report_sections 表）：只 INSERT 不 UPDATE，程序绝不覆盖 AI / 手写内容。
//!
//! 统计口径（修改需同步更新产品文档）：
//! - 完成数（所有周期）：done_at ∈ 区间——「这一天/周/月真正做完了什么」，
//!   与事件流口径一致，避免「昨日排期今日完成」在同屏两处数字打架。
//! - 总数（分母）：start_date ∈ 区间 OR due_date ∈ 区间 OR done_at ∈ 区间，
//!   保证完成数 ≤ 总数，不出现「完成 1/0」。
//! - 随手记 date ∈ 区间；里程碑 done_date ∈ 区间；决定 decided_date ∈ 区间；
//!   板块/项目分布 = done_at ∈ 区间的完成项按 board_id / project_id 分组（同口径）；
//!   环比 = 前一周期同口径。

use super::model::{Report, ReportA, ReportSection, Todo};
use crate::db;
use rusqlite::Connection;

// 统计和查看来源使用同一个条件，期外开工、期内完成的记录同样可以找回。
const DONE_IN_RANGE: &str = "deleted=0 AND done=1 AND done_at >= ?1 AND done_at <= ?2";

struct Bounds {
    from: String,
    to: String,
    from_ts: String,
    to_ts: String,
}

fn bounds(period_type: &str, period_key: &str) -> anyhow::Result<Bounds> {
    if !super::period::valid_period_type(period_type) {
        return Err(super::validation(format!("未知 period_type: {period_type}")));
    }
    let (from_d, to_d) = super::period::period_date_range(period_type, period_key)?;
    let from = from_d.to_string();
    let to = to_d.to_string();
    let from_ts = format!("{from} 00:00:00");
    let to_ts = format!("{to} 23:59:59");
    Ok(Bounds { from, to, from_ts, to_ts })
}

/// 按报告的完成时间回查任务，包括已归档项目，不再按任务开工日过滤。
pub fn list_completions(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<Vec<Todo>> {
    let Bounds { from_ts: start, to_ts: end, .. } = bounds(period_type, period_key)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT * FROM todos WHERE {DONE_IN_RANGE} ORDER BY done_at DESC, id"
    ))?;
    let rows = stmt.query_map(rusqlite::params![start, end], super::todos::row_to_todo)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

struct Completion {
    done: i64,
    total: i64,
    rate: Option<i64>,
}

/// 分母已经包含所有期内完成任务，条件计数一次取得分子分母。
/// 环比只需要这组值，不读取上一期的分布、随手记、决定和里程碑。
fn completion(conn: &Connection, range: &Bounds) -> anyhow::Result<Completion> {
    let sql = format!(
        "SELECT COUNT(CASE WHEN {DONE_IN_RANGE} THEN 1 END), COUNT(*)
           FROM todos WHERE deleted=0
            AND (start_date BETWEEN ?3 AND ?4 OR due_date BETWEEN ?3 AND ?4
                 OR done_at BETWEEN ?1 AND ?2)"
    );
    let (done, total): (i64, i64) = conn.query_row(
        &sql,
        rusqlite::params![range.from_ts, range.to_ts, range.from, range.to],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(Completion { done, total, rate: (total > 0).then(|| done * 100 / total) })
}

/// A 层实时聚合。环比与当期完成统计共用同一计算。
pub fn aggregate(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
    with_compare: bool,
) -> anyhow::Result<ReportA> {
    let range = bounds(period_type, period_key)?;
    let current = completion(conn, &range)?;
    let Bounds { from, to, from_ts, to_ts } = range;
    // —— 完成项按板块分布 ——
    let dist_sql = format!("SELECT COALESCE(board_id,''), COUNT(*) FROM todos
         WHERE {DONE_IN_RANGE} GROUP BY board_id ORDER BY 2 DESC");
    let mut stmt = conn.prepare(&dist_sql)?;
    let board_distribution: Vec<(String, i64)> = stmt
        .query_map(rusqlite::params![from_ts, to_ts], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<Vec<(String, i64)>, _>>()?;

    // —— 完成项按项目分布（与板块分布完全同口径，仅分组键换为 project_id） ——
    let proj_dist_sql = format!("SELECT COALESCE(project_id,''), COUNT(*) FROM todos
         WHERE {DONE_IN_RANGE} GROUP BY project_id ORDER BY 2 DESC");
    let mut stmt = conn.prepare(&proj_dist_sql)?;
    let project_distribution: Vec<(String, i64)> = stmt
        .query_map(rusqlite::params![from_ts, to_ts], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<Vec<(String, i64)>, _>>()?;

    // —— 随手记 / 里程碑 / 决定 ——
    let notes_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM quick_notes WHERE deleted=0 AND date >= ?1 AND date <= ?2",
        rusqlite::params![from, to],
        |r| r.get(0),
    )?;
    let milestones_done: i64 = conn.query_row(
        "SELECT COUNT(*) FROM milestones WHERE deleted=0 AND done=1
         AND done_date >= ?1 AND done_date <= ?2",
        rusqlite::params![from, to],
        |r| r.get(0),
    )?;
    let decisions_resolved: i64 = conn.query_row(
        "SELECT COUNT(*) FROM decisions WHERE deleted=0 AND status != 'pending'
         AND decided_date >= ?1 AND decided_date <= ?2",
        rusqlite::params![from, to],
        |r| r.get(0),
    )?;

    // 除日报外，只读上一周期的完成数和完成率。
    let compare_prev = if with_compare {
        match super::period::prev_key(period_type, period_key)? {
            Some(prev) => {
                let past = completion(conn, &bounds(period_type, &prev)?)?;
                Some((past.done, past.rate))
            }
            None => None,
        }
    } else {
        None
    };

    Ok(ReportA {
        period_type: period_type.to_string(),
        period_key: period_key.to_string(),
        range_from: from,
        range_to: to,
        todos_done: current.done,
        todos_total: current.total,
        completion_rate: current.rate,
        notes_count,
        milestones_done,
        decisions_resolved,
        board_distribution,
        project_distribution,
        compare_prev,
    })
}

// ==================== B 层：只追加，不覆盖 ====================

/// 写入 B 层：INSERT ONLY。本模块故意不提供任何 update-content 路径。
pub fn append_section(
    conn: &db::Context<'_>,
    period_type: &str,
    period_key: &str,
    content: &str,
    source: &str,
) -> anyhow::Result<ReportSection> {
    if !super::period::valid_period_type(period_type) {
        return Err(super::validation(format!("未知 period_type: {period_type}")));
    }
    super::period::period_date_range(period_type, period_key)?; // 校验 key 合法
    let content = content.trim();
    if content.is_empty() {
        return Err(super::validation("报告内容不能为空"));
    }
    if !matches!(source, "ai" | "human") {
        return Err(super::validation("source 必须是 ai 或 human"));
    }
    let id = db::new_id();
    let now = conn.now_ts();
    conn.execute(
        "INSERT INTO report_sections (id, period_type, period_key, content, source, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        rusqlite::params![id, period_type, period_key, content, source, now],
    )?;
    Ok(conn.query_row(
        "SELECT * FROM report_sections WHERE id=?1",
        [&id],
        row_to_section,
    )?)
}

fn row_to_section(r: &rusqlite::Row) -> rusqlite::Result<ReportSection> {
    Ok(ReportSection {
        id: r.get("id")?,
        period_type: r.get("period_type")?,
        period_key: r.get("period_key")?,
        content: r.get("content")?,
        source: r.get("source")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn sections(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<Vec<ReportSection>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM report_sections
         WHERE deleted=0 AND period_type=?1 AND period_key=?2
         ORDER BY created_at",
    )?;
    let rows = stmt.query_map(rusqlite::params![period_type, period_key], row_to_section)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 完整报告 = A 层 + B 层
pub fn get_report(conn: &Connection, period_type: &str, period_key: &str) -> anyhow::Result<Report> {
    super::with_read_snapshot(conn, |conn| {
        Ok(Report {
            layer_a: aggregate(conn, period_type, period_key, true)?,
            layer_b: sections(conn, period_type, period_key)?,
        })
    })
}

/// 某日全部信息（MCP get_day / 前端日视图）
pub fn get_day(conn: &Connection, date: &str) -> anyhow::Result<super::model::DayBundle> {
    super::with_read_snapshot(conn, |conn| {
        super::period::parse_date(date)?;
        Ok(super::model::DayBundle {
            date: date.to_string(),
            // 日视图口径（S1 起）：start_date = 当日 或（start 为空时）due_date = 当日
            todos: super::todos::list_for_day(conn, date)?,
            notes: super::quick_notes::list_by_date(conn, date)?,
            report: get_report(conn, super::period::DAY, date)?,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{boards, decisions, milestones, quick_notes, todos};

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let b = boards::create(&crate::db::context(&conn), "程序", "#5b8def").unwrap();
        (conn, b.id)
    }

    /// done_at_date 非空时：勾选后把 done_at 改到指定日期（模拟「当天完成」）
    fn add_todo(
        conn: &Connection,
        bid: &str,
        title: &str,
        start: Option<&str>,
        done_at_date: Option<&str>,
    ) {
        let t = todos::create(
            &crate::db::context(conn),
            &todos::NewTodo {
                title: title.into(),
                board_id: Some(bid.into()),
                start_date: start.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap();
        if let Some(d) = done_at_date {
            todos::set_done(&crate::db::context(conn), &t.id, true, None).unwrap();
            conn.execute(
                "UPDATE todos SET done_at=?2 WHERE id=?1",
                rusqlite::params![t.id, format!("{d} 18:00:00")],
            )
            .unwrap();
        }
    }

    #[test]
    fn report_completions_follow_done_at_across_periods() {
        let (conn, bid) = setup();
        add_todo(&conn, &bid, "跨年提前完成", Some("2027-01-03"), Some("2026-12-31"));
        add_todo(&conn, &bid, "未排期开工", None, Some("2026-12-30"));
        add_todo(&conn, &bid, "跨年延期", Some("2026-12-31"), Some("2027-01-01"));
        add_todo(&conn, &bid, "未完", Some("2026-12-30"), None);
        for (kind, key) in [
            ("day", "2026-12-31"), ("week", "2026-W53"), ("month", "2026-12"),
            ("quarter", "2026-Q4"), ("year", "2026"),
        ] {
            let list = list_completions(&conn, kind, key).unwrap();
            let a = aggregate(&conn, kind, key, false).unwrap();
            assert_eq!(list.len() as i64, a.todos_done);
            assert!(list.iter().all(|t| t.done));
            assert!(list.windows(2).all(|w| w[0].done_at >= w[1].done_at));
        }
        let day = list_completions(&conn, "day", "2026-12-31").unwrap();
        assert_eq!(day.len(), 1);
        assert_eq!(day[0].title, "跨年提前完成");
        assert!(list_completions(&conn, "other", "2026").is_err());
    }

    #[test]
    fn previous_completion_uses_the_same_union_of_dates_without_double_counting() {
        let (conn, bid) = setup();
        add_todo(&conn, &bid, "both", Some("2026-12-01"), Some("2026-12-31"));
        add_todo(&conn, &bid, "done only", Some("2026-10-03"), Some("2026-12-01"));
        add_todo(&conn, &bid, "outside", Some("2027-01-01"), None);
        todos::create(&crate::db::context(&conn), &todos::NewTodo {
            title: "due only".into(), due_date: Some("2026-12-31".into()),
            ..Default::default()
        }).unwrap();
        let past = aggregate(&conn, "month", "2026-12", false).unwrap();
        assert_eq!((past.todos_done, past.todos_total, past.completion_rate), (2, 3, Some(66)));
        let now = aggregate(&conn, "month", "2027-01", true).unwrap();
        assert_eq!(now.compare_prev, Some((2, Some(66))));
        assert_eq!((now.todos_done, now.todos_total, now.completion_rate), (0, 1, Some(0)));
    }

    #[test]
    fn daily_aggregation() {
        let (conn, bid) = setup();
        // 当天排期且当天完成
        add_todo(&conn, &bid, "a", Some("2026-10-10"), Some("2026-10-10"));
        // 当天排期未完成
        add_todo(&conn, &bid, "b", Some("2026-10-10"), None);
        // 次日排期、提前一天完成 → 计入 10-10 的完成（done_at 口径）
        add_todo(&conn, &bid, "c", Some("2026-10-11"), Some("2026-10-10"));
        quick_notes::create(&crate::db::context(&conn), "2026-10-10", "随手记", None).unwrap();

        let a = aggregate(&conn, "day", "2026-10-10", true).unwrap();
        assert_eq!(a.todos_done, 2); // a + c
        assert_eq!(a.todos_total, 3); // a、b（start_date）+ c（done_at）
        assert_eq!(a.completion_rate, Some(66));
        assert_eq!(a.notes_count, 1);
        assert_eq!(a.board_distribution, vec![(bid.clone(), 2)]);
        assert!(a.compare_prev.is_none()); // 日报无环比
    }

    #[test]
    fn weekly_aggregation_with_compare() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        // 2026-W41 = 10-05 ~ 10-11；W40 = 09-28 ~ 10-04
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "本周完成".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2026-10-07".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::set_done(&ctx, &t.id, true, None).unwrap();
        // 修正 done_at 到本周区间内
        conn.execute(
            "UPDATE todos SET done_at='2026-10-08 18:00:00' WHERE id=?1",
            [&t.id],
        )
        .unwrap();
        let prev = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "上周完成".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2026-09-30".into()),
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE todos SET done=1, done_at='2026-10-01 10:00:00' WHERE id=?1",
            [&prev.id],
        )
        .unwrap();

        let a = aggregate(&conn, "week", "2026-W41", true).unwrap();
        assert_eq!(a.range_from, "2026-10-05");
        assert_eq!(a.range_to, "2026-10-11");
        assert_eq!(a.todos_done, 1);
        assert_eq!(a.todos_total, 1);
        let (prev_done, prev_rate) = a.compare_prev.unwrap();
        assert_eq!(prev_done, 1);
        assert_eq!(prev_rate, Some(100));
    }

    #[test]
    fn empty_period_rate_is_none() {
        let (conn, _) = setup();
        let a = aggregate(&conn, "month", "2026-10", true).unwrap();
        assert_eq!(a.todos_total, 0);
        assert_eq!(a.completion_rate, None);
        // 季/年报同口径：空区间分母 0 → 完成率 None（而非 0%）
        let q = aggregate(&conn, "quarter", "2026-Q4", true).unwrap();
        assert_eq!(q.todos_total, 0);
        assert_eq!(q.completion_rate, None);
        let y = aggregate(&conn, "year", "2026", true).unwrap();
        assert_eq!(y.todos_total, 0);
        assert_eq!(y.completion_rate, None);
    }

    #[test]
    fn quarterly_aggregation_with_compare() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        // 2026-Q4 = 10-01 ~ 12-31；上一季 2026-Q3 = 07-01 ~ 09-30
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "本季完成".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2026-11-20".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::set_done(&ctx, &t.id, true, None).unwrap();
        conn.execute(
            "UPDATE todos SET done_at='2026-11-25 18:00:00' WHERE id=?1",
            [&t.id],
        )
        .unwrap();
        let prev = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "上季完成".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2026-08-10".into()),
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE todos SET done=1, done_at='2026-08-15 10:00:00' WHERE id=?1",
            [&prev.id],
        )
        .unwrap();

        let a = aggregate(&conn, "quarter", "2026-Q4", true).unwrap();
        assert_eq!(a.range_from, "2026-10-01");
        assert_eq!(a.range_to, "2026-12-31");
        assert_eq!(a.todos_done, 1);
        assert_eq!(a.todos_total, 1);
        let (prev_done, prev_rate) = a.compare_prev.unwrap();
        assert_eq!(prev_done, 1);
        assert_eq!(prev_rate, Some(100));
        // 跨年：Q1 的上一期是上一年 Q4
        assert_eq!(super::super::period::prev_key("quarter", "2026-Q1").unwrap().as_deref(), Some("2025-Q4"));
    }

    #[test]
    fn yearly_aggregation_with_compare() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        // 闰年 2024：2/29 完成计入；上一年 2023 一条用于环比
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "闰日完成".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2024-02-29".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::set_done(&ctx, &t.id, true, None).unwrap();
        conn.execute(
            "UPDATE todos SET done_at='2024-02-29 20:00:00' WHERE id=?1",
            [&t.id],
        )
        .unwrap();
        // 次年任务不应计入 2024
        let next = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "跨年排期".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2025-01-02".into()),
                ..Default::default()
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE todos SET done=1, done_at='2025-01-03 09:00:00' WHERE id=?1",
            [&next.id],
        )
        .unwrap();

        let a = aggregate(&conn, "year", "2024", true).unwrap();
        assert_eq!(a.range_from, "2024-01-01");
        assert_eq!(a.range_to, "2024-12-31");
        assert_eq!(a.todos_done, 1);
        assert_eq!(a.todos_total, 1);
        assert_eq!(a.board_distribution, vec![(bid, 1)]);
        let (prev_done, prev_rate) = a.compare_prev.unwrap();
        assert_eq!(prev_done, 0);
        assert_eq!(prev_rate, None);
    }

    #[test]
    fn project_distribution_same_semantics_as_board() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let p = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap();
        // 项目内 1 条当天完成
        let t1 = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "项目任务".into(),
                board_id: Some(bid.clone()),
                project_id: Some(p.id.clone()),
                start_date: Some("2026-10-10".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::set_done(&ctx, &t1.id, true, None).unwrap();
        conn.execute(
            "UPDATE todos SET done_at='2026-10-10 18:00:00' WHERE id=?1",
            [&t1.id],
        )
        .unwrap();
        // 无项目 1 条当天完成（NULL 组）
        let t2 = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "游离任务".into(),
                board_id: Some(bid.clone()),
                start_date: Some("2026-10-10".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::set_done(&ctx, &t2.id, true, None).unwrap();
        conn.execute(
            "UPDATE todos SET done_at='2026-10-10 20:00:00' WHERE id=?1",
            [&t2.id],
        )
        .unwrap();
        // 项目内未完成：不计入分布
        let t3 = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "未完成项目任务".into(),
                board_id: Some(bid.clone()),
                project_id: Some(p.id.clone()),
                start_date: Some("2026-10-10".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let _ = t3;

        let a = aggregate(&conn, "day", "2026-10-10", true).unwrap();
        assert_eq!(a.todos_done, 2);
        // 与 board_distribution 同口径：done_at ∈ 区间，NULL 组用空串表示
        assert_eq!(a.project_distribution, vec![(p.id.clone(), 1), (String::new(), 1)]);
        // board 版不受 project 维度影响
        assert_eq!(a.board_distribution, vec![(bid, 2)]);
        // 区间内无完成项 → 空分布
        let b = aggregate(&conn, "day", "2026-10-11", true).unwrap();
        assert!(b.project_distribution.is_empty());
    }

    #[test]
    fn b_layer_append_only() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        append_section(&ctx, "day", "2026-10-10", "第一段", "ai").unwrap();
        append_section(&ctx, "day", "2026-10-10", "第二段", "human").unwrap();
        let ss = sections(&conn, "day", "2026-10-10").unwrap();
        assert_eq!(ss.len(), 2);
        assert_eq!(ss[0].content, "第一段");
        assert_eq!(ss[1].source, "human");
        assert!(append_section(&ctx, "day", "2026-10-10", " ", "ai").is_err());
        assert!(append_section(&ctx, "day", "bad-key", "x", "ai").is_err());
        assert!(append_section(&ctx, "decade", "2026", "x", "ai").is_err());
        // 季/年报 B 层同一路径：只追加、写读一致
        append_section(&ctx, "quarter", "2026-Q4", "Q4 总结", "ai").unwrap();
        append_section(&ctx, "year", "2026", "年度总结", "human").unwrap();
        assert_eq!(sections(&conn, "quarter", "2026-Q4").unwrap()[0].content, "Q4 总结");
        assert_eq!(sections(&conn, "year", "2026").unwrap()[0].source, "human");
        assert!(append_section(&ctx, "quarter", "2026-Q5", "x", "ai").is_err());
        assert!(append_section(&ctx, "year", "2026-13", "x", "ai").is_err());
    }

    #[test]
    fn events_counted_in_range() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let m = milestones::create(
            &ctx,
            &milestones::NewMilestone {
                board_id: bid.clone(),
                title: "里程碑".into(),
                target_date: None,
                ..Default::default()
            },
        )
        .unwrap();
        milestones::set_done(&ctx, &m.id, true).unwrap();
        conn.execute(
            "UPDATE milestones SET done_date='2026-10-10' WHERE id=?1",
            [&m.id],
        )
        .unwrap();
        let d = decisions::create(
            &ctx,
            &decisions::NewDecision { title: "决定".into(), ..Default::default() },
        )
        .unwrap();
        decisions::resolve(&ctx, &d.id, "结论", false).unwrap();
        conn.execute(
            "UPDATE decisions SET decided_date='2026-10-10' WHERE id=?1",
            [&d.id],
        )
        .unwrap();

        let a = aggregate(&conn, "day", "2026-10-10", true).unwrap();
        assert_eq!(a.milestones_done, 1);
        assert_eq!(a.decisions_resolved, 1);
        let w = aggregate(&conn, "week", "2026-W41", true).unwrap();
        assert_eq!(w.milestones_done, 1);
    }

    /// 日视图列表（get_day → list_for_day）认 due——start 空 + due 当日
    /// 与 start/due 同落当日的待办都在；A 层分母口径（start OR due OR done_at）**不动**。
    #[test]
    fn day_bundle_recognizes_due_when_start_missing() {
        let (conn, bid) = setup();
        let mk = |title: &str, start: Option<&str>, due: Option<&str>| {
            todos::create(
                &crate::db::context(&conn),
                &todos::NewTodo {
                    title: title.into(),
                    board_id: Some(bid.clone()),
                    start_date: start.map(str::to_string),
                    due_date: due.map(str::to_string),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let only_due = mk("只 DDL", None, Some("2026-10-16"));
        let start_same = mk("排期当日", Some("2026-10-16"), None);
        let both_same = mk("排期与 DDL 同当日", Some("2026-10-16"), Some("2026-10-16"));

        let day = get_day(&conn, "2026-10-16").unwrap();
        let mut titles: Vec<&str> = day.todos.iter().map(|t| t.title.as_str()).collect();
        titles.sort_unstable(); // 只比集合，不比顺序（排序口径 = done, sort_order, created_at，由 todos 测试守）
        assert_eq!(titles, vec!["只 DDL", "排期与 DDL 同当日", "排期当日"]);
        assert!(day.todos.iter().any(|t| t.id == only_due.id && t.start_date.is_none()));
        assert_eq!(day.todos.iter().filter(|t| t.id == both_same.id).count(), 1);
        assert!(day.todos.iter().any(|t| t.id == start_same.id));
        // A 层分母口径不变：仍按 start OR due OR done_at 数三条
        assert_eq!(day.report.layer_a.todos_total, 3);
        assert_eq!(day.report.layer_a.todos_done, 0);
        // 无 DDL 的 backlog 不进任何一天
        let backlog = mk("真 backlog", None, None);
        assert!(get_day(&conn, "2026-10-16").unwrap().todos.iter().all(|t| t.id != backlog.id));
    }
}
