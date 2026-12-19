//! Markdown 导出层：存储层的派生能力——只读库 + 调 `report::aggregate()`，
//! 业务层不感知它的存在。定位双重：AI 可读的开放格式 + SQLite 损坏时的最后防线。

use crate::domain::{boards, period, report};
use crate::domain::model::{Milestone, ReportA, Todo};
use chrono::Datelike;
use rusqlite::Connection;

/// 写入完成后交给宿主的报告变更。远端没有桌面导出目录。
pub enum Change<'a> {
    Todo { before: Option<&'a Todo>, after: Option<&'a Todo> },
    Milestone { before: Option<&'a Milestone>, after: Option<&'a Milestone> },
    Date(&'a str),
    Section(&'a str, &'a str),
}

fn board_names(conn: &Connection) -> anyhow::Result<std::collections::HashMap<String, String>> {
    Ok(boards::list(conn, true)?
        .into_iter()
        .map(|b| (b.id, b.name))
        .collect())
}

fn project_names(conn: &Connection) -> anyhow::Result<std::collections::HashMap<String, String>> {
    Ok(crate::domain::projects::list(conn, true)?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect())
}

fn render_a(
    a: &ReportA,
    names: &std::collections::HashMap<String, String>,
    pnames: &std::collections::HashMap<String, String>,
) -> String {
    let mut s = String::from("## A 层统计（程序实时聚合）\n\n");
    let rate = a
        .completion_rate
        .map(|r| format!("{r}%"))
        .unwrap_or_else(|| "—".into());
    s.push_str(&format!(
        "- 待办完成：**{} / {}**（完成率 {}）\n",
        a.todos_done, a.todos_total, rate
    ));
    s.push_str(&format!("- 随手记：{} 条\n", a.notes_count));
    if a.milestones_done > 0 {
        s.push_str(&format!("- 里程碑达成：{} 个\n", a.milestones_done));
    }
    if a.decisions_resolved > 0 {
        s.push_str(&format!("- 决定落定：{} 项\n", a.decisions_resolved));
    }
    if !a.board_distribution.is_empty() {
        let parts: Vec<String> = a
            .board_distribution
            .iter()
            .map(|(bid, n)| {
                format!(
                    "{} ×{}",
                    if bid.is_empty() {
                        "未分板块".to_string()
                    } else {
                        names.get(bid).cloned().unwrap_or_else(|| "未知板块".into())
                    },
                    n
                )
            })
            .collect();
        s.push_str(&format!("- 板块分布：{}\n", parts.join(" · ")));
    }
    // 项目分布：与板块分布同口径（A 层 project_distribution）；
    // NULL 组标签与 GUI 一致（App.projectName：'' → 无项目），悬空 id → 未知项目
    if !a.project_distribution.is_empty() {
        let parts: Vec<String> = a
            .project_distribution
            .iter()
            .map(|(pid, n)| {
                format!(
                    "{} ×{}",
                    if pid.is_empty() {
                        "无项目".to_string()
                    } else {
                        pnames.get(pid).cloned().unwrap_or_else(|| "未知项目".into())
                    },
                    n
                )
            })
            .collect();
        s.push_str(&format!("- 项目分布：{}\n", parts.join(" · ")));
    }
    if let Some((prev_done, prev_rate)) = a.compare_prev {
        let label = match a.period_type.as_str() {
            period::WEEK => "上周",
            period::QUARTER => "上季",
            period::YEAR => "上年",
            _ => "上月",
        };
        let pr = prev_rate.map(|r| format!("{r}%")).unwrap_or_else(|| "—".into());
        s.push_str(&format!("- 环比{label}：完成 {prev_done} 项（完成率 {pr}）\n"));
    }
    s
}

/// 生成单个周期的 Markdown 内容
pub fn render_report(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<String> {
    crate::domain::with_read_snapshot(conn, |conn| render_snapshot(conn, period_type, period_key))
}

fn render_snapshot(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<String> {
    let rep = report::get_report(conn, period_type, period_key)?;
    let names = board_names(conn)?;
    let pnames = project_names(conn)?;
    let title = match period_type {
        period::DAY => {
            let d = period::parse_date(period_key)?;
            let week_cn = ["日", "一", "二", "三", "四", "五", "六"];
            format!(
                "# {} · 周{}",
                period_key,
                week_cn[d.weekday().num_days_from_sunday() as usize]
            )
        }
        period::WEEK => format!("# 周报 {period_key}（{} ~ {}）", rep.layer_a.range_from, rep.layer_a.range_to),
        period::MONTH => format!("# 月报 {period_key}"),
        period::QUARTER => format!("# 季报 {period_key}（{} ~ {}）", rep.layer_a.range_from, rep.layer_a.range_to),
        period::YEAR => format!("# 年报 {period_key}"),
        other => anyhow::bail!("未知 period_type: {other}"),
    };

    let mut md = format!("{title}\n\n");
    md.push_str(&render_a(&rep.layer_a, &names, &pnames));
    md.push_str("\n## B 层（AI / 手写内容，只追加）\n\n");
    if rep.layer_b.is_empty() {
        md.push_str("（暂无）\n");
    } else {
        for s in &rep.layer_b {
            let tag = if s.source == "ai" { "ai" } else { "手写" };
            md.push_str(&format!("> 记录于 {} [{}]\n\n{}\n\n", s.created_at, tag, s.content));
        }
    }

    let mut first = true;
    crate::domain::quick_notes::visit_report_notes(
        conn,
        &rep.layer_a.range_from,
        &rep.layer_a.range_to,
        |n| {
            if first {
                md.push_str("\n## 随手记附录\n\n");
                first = false;
            }
            let time = n.created_at.get(11..16).unwrap_or("");
            md.push_str(&format!("- {} {} {}\n", n.date, time, n.content));
        },
    )?;
    Ok(md)
}

#[cfg(test)]
#[test]
fn appendix_matches_aggregate_even_for_more_than_five_hundred_notes() {
    use crate::domain::quick_notes;
    let c = crate::db::test_conn();
    let ctx = crate::db::context(&c);
    quick_notes::create(&ctx, "2026-10-01", "first entry", None).unwrap();
    for _ in 0..500 {
        quick_notes::create(&ctx, "2026-10-02", "later entry", None).unwrap();
    }
    let removed = quick_notes::create(&ctx, "2026-10-03", "deleted entry", None).unwrap();
    quick_notes::delete(&ctx, &removed.id).unwrap();
    let md = render_report(&c, period::MONTH, "2026-10").unwrap();
    assert!(md.contains("随手记：501 条"));
    assert_eq!(md.matches("first entry").count(), 1);
    assert_eq!(md.matches("later entry").count(), 500);
    assert!(md.find("first entry").unwrap() < md.find("later entry").unwrap());
    assert!(!md.contains("deleted entry"));
    assert!(c.is_autocommit());
    assert!(render_report(&c, period::MONTH, "invalid").is_err());
    assert!(c.is_autocommit());
}
