//! Markdown 导出层：存储层的派生能力——只读库 + 调 `report::aggregate()`，
//! 业务层不感知它的存在。定位双重：AI 可读的开放格式 + SQLite 损坏时的最后防线。

use crate::domain::{boards, period, report};
use crate::domain::model::ReportA;
use chrono::Datelike;
use rusqlite::Connection;
use std::path::PathBuf;

const DIR_BY_TYPE: &[(&str, &str)] = &[
    (period::DAY, "daily"),
    (period::WEEK, "weekly"),
    (period::MONTH, "monthly"),
    (period::QUARTER, "quarterly"),
    (period::YEAR, "yearly"),
];

/// 导出根目录：settings.export_dir 可覆盖；默认 `{统一数据根}/个人工作台`——
/// `WORKBENCH_DATA_DIR` 在首启前设置即可把导出（含 JSON）隔离到临时目录；
/// 未设置时 = 平台文档目录（原行为不变）。
pub fn export_root(conn: &Connection) -> PathBuf {
    if let Ok(Some(dir)) = crate::domain::settings::get(conn, "export_dir") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    crate::db::data_root().join("个人工作台")
}

fn subdir(period_type: &str) -> anyhow::Result<&'static str> {
    DIR_BY_TYPE
        .iter()
        .find(|(t, _)| *t == period_type)
        .map(|(_, d)| *d)
        .ok_or_else(|| anyhow::anyhow!("未知 period_type: {period_type}"))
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

    // 随手记附录（日报/周报/月报均附）
    let notes = crate::domain::quick_notes::search(
        conn,
        None,
        None,
        Some(&rep.layer_a.range_from),
        Some(&rep.layer_a.range_to),
        None,
    )?;
    if !notes.is_empty() {
        md.push_str("\n## 随手记附录\n\n");
        for n in notes.iter().rev() {
            let time = n.created_at.get(11..16).unwrap_or("");
            md.push_str(&format!("- {} {} {}\n", n.date, time, n.content));
        }
    }
    Ok(md)
}

/// 导出单个周期到文件，返回文件路径
pub fn export_period(
    conn: &Connection,
    period_type: &str,
    period_key: &str,
) -> anyhow::Result<PathBuf> {
    let md = render_report(conn, period_type, period_key)?;
    let dir = export_root(conn).join("reports").join(subdir(period_type)?);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{period_key}.md"));
    std::fs::write(&path, md)?;
    Ok(path)
}

/// 导出某日及其所在周、月三个文件（`export_today` / 提醒兜底专用；不含季/年）
pub fn export_chain_for_date(conn: &Connection, date: &str) -> anyhow::Result<Vec<PathBuf>> {
    let d = period::parse_date(date)?;
    let mut out = vec![export_period(conn, period::DAY, date)?];
    out.push(export_period(conn, period::WEEK, &period::key_of(period::WEEK, d)?)?);
    out.push(export_period(conn, period::MONTH, &period::key_of(period::MONTH, d)?)?);
    Ok(out)
}

/// 写操作联动专用：某日的日/周/月/**季/年**五个文件（2026-10-21 R7 扩展）。
/// 变更、撤销、删除都调用同一入口；季/年不再需要测试或用户手动补导出。
fn export_all_periods_for_date(conn: &Connection, date: &str) -> anyhow::Result<Vec<PathBuf>> {
    let d = period::parse_date(date)?;
    let mut out = export_chain_for_date(conn, date)?;
    out.push(export_period(conn, period::QUARTER, &period::key_of(period::QUARTER, d)?)?);
    out.push(export_period(conn, period::YEAR, &period::key_of(period::YEAR, d)?)?);
    Ok(out)
}

/// 写操作后联动导出（GUI 命令与 MCP 写工具共用的唯一实现）：
/// 去空、去重（保持首次出现顺序），逐日走日/周/月/季/年五文件链路；
/// 单日失败不阻断其余日期，失败列表交调用方按各自口径记日志
/// （GUI → workbench.log，MCP → stderr）。
pub fn export_after_dates(conn: &Connection, dates: &[String]) -> Vec<(String, anyhow::Error)> {
    let mut uniq: Vec<&str> = vec![];
    for d in dates {
        if !d.is_empty() && !uniq.contains(&d.as_str()) {
            uniq.push(d);
        }
    }
    let mut failures = vec![];
    for d in uniq {
        if let Err(e) = export_all_periods_for_date(conn, d) {
            failures.push((d.to_string(), e));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::quick_notes;

    #[test]
    fn render_daily_markdown() {
        let conn = crate::db::test_conn();
        boards::create(&conn, "程序", "#5b8def").unwrap();
        quick_notes::create(&conn, "2026-10-10", "测试随手记", None).unwrap();
        report::append_section(&conn, "day", "2026-10-10", "今日总结", "ai").unwrap();
        let md = render_report(&conn, period::DAY, "2026-10-10").unwrap();
        assert!(md.contains("# 2026-10-10 · 周六"));
        assert!(md.contains("## A 层统计"));
        assert!(md.contains("今日总结"));
        assert!(md.contains("测试随手记"));
    }

    /// A3：导出含项目分布，NULL 组与 GUI 同标签（无项目），悬空 id 标「未知项目」
    #[test]
    fn render_project_distribution() {
        let conn = crate::db::test_conn();
        let today = crate::db::today();
        let pid = crate::domain::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, project_id: Option<String>| {
            let t = crate::domain::todos::create(
                &conn,
                &crate::domain::todos::NewTodo {
                    title: title.into(),
                    start_date: Some(today.clone()),
                    project_id,
                    ..Default::default()
                },
            )
            .unwrap();
            crate::domain::todos::set_done(&conn, &t.id, true, None).unwrap();
            t.id
        };
        mk("挂项目任务", Some(pid));
        mk("无项目任务", None);
        // 悬空引用：旧数据挂在已软删的项目上（id 不在 projects 有效名单 → 未知项目）
        let dead = crate::domain::projects::create(&conn, "已归档的旧项目", "#888888", None).unwrap().id;
        let t3 = mk("悬空项目任务", Some(dead.clone()));
        conn.execute(
            "UPDATE projects SET deleted=1 WHERE id=?1",
            rusqlite::params![dead],
        )
        .unwrap();
        let _ = t3;
        let md = render_report(&conn, period::DAY, &today).unwrap();
        assert!(md.contains("- 项目分布："), "缺项目分布块：\n{md}");
        assert!(md.contains("星屑旅人 ×1"), "项目名映射失败：\n{md}");
        assert!(md.contains("无项目 ×1"), "NULL 组标签应与 GUI 一致（无项目）：\n{md}");
        assert!(md.contains("未知项目 ×1"), "悬空 id 应标未知项目：\n{md}");
    }

    /// P2 首项：季/年报导出（标题 + B 层 + 环比标签 + 子目录）
    #[test]
    fn render_quarter_and_year_markdown() {
        let conn = crate::db::test_conn();
        report::append_section(&conn, "quarter", "2026-Q4", "本季总结", "ai").unwrap();
        let md = render_report(&conn, period::QUARTER, "2026-Q4").unwrap();
        assert!(md.contains("# 季报 2026-Q4（2026-10-01 ~ 2026-12-31）"), "季报标题缺失：\n{md}");
        assert!(md.contains("本季总结"));
        assert!(md.contains("- 环比上季："), "季报环比标签缺失：\n{md}");

        report::append_section(&conn, "year", "2024", "年度总结", "human").unwrap();
        let md = render_report(&conn, period::YEAR, "2024").unwrap();
        assert!(md.contains("# 年报 2024"), "年报标题缺失：\n{md}");
        assert!(md.contains("年度总结"));
        assert!(md.contains("- 环比上年："), "年报环比标签缺失：\n{md}");

        assert_eq!(subdir(period::QUARTER).unwrap(), "quarterly");
        assert_eq!(subdir(period::YEAR).unwrap(), "yearly");
    }

    /// R6/R7 文件级回归：历史 done_at 从 2025-12-05 改到 2026-01-06 后，**只调用生产联动
    /// `export_after_dates`**，旧/新两套日/周/月/季/年文件都必须实际重导出且 A 层内容随
    /// 旧/新周期正确变化。同时模拟异常旧 done_at，验证它只进 skipped、不会短路有效周期与今天。
    #[test]
    fn historical_done_at_change_refreshes_all_period_files() {
        use crate::domain::todos;
        let conn = crate::db::test_conn();
        let tmp = tempfile::TempDir::new().unwrap();
        let export_root = tmp.path().join("exports");
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            rusqlite::params![export_root.display().to_string()],
        )
        .unwrap();
        let root = export_root.join("reports");

        let t = todos::create(
            &conn,
            &todos::NewTodo {
                title: "历史完成时间迁移".into(),
                start_date: Some("2025-12-05".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let old = todos::set_done(&conn, &t.id, true, Some("2025-12-05 14:30:00")).unwrap();

        // 旧周期：只调用生产联动入口 export_after_dates，五个周期文件全部实际落盘且完成数=1
        let d_old = period::parse_date("2025-12-05").unwrap();
        let w_old = period::key_of(period::WEEK, d_old).unwrap();
        let plan_old = todos::export_dates(None, Some(&old));
        assert!(plan_old.skipped.is_empty(), "{plan_old:?}");
        assert!(export_after_dates(&conn, &plan_old.dates).is_empty());
        let old_files = [
            root.join("daily").join("2025-12-05.md"),
            root.join("weekly").join(format!("{w_old}.md")),
            root.join("monthly").join("2025-12.md"),
            root.join("quarterly").join("2025-Q4.md"),
            root.join("yearly").join("2025.md"),
        ];
        for f in &old_files {
            let md = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("缺 {}: {e}", f.display()));
            assert!(md.contains("**1 / 1**"), "旧周期应完成 1 / 1（{}）：\n{md}", f.display());
        }

        // 改完成时间到新周期；before 模拟一条不可解析的历史 done_at
        let mut dirty_before = old.clone();
        dirty_before.done_at = Some("昨天下午".into());
        let new = todos::set_done(&conn, &t.id, true, Some("2026-01-06 09:00:00")).unwrap();
        let d_new = period::parse_date("2026-01-06").unwrap();
        let w_new = period::key_of(period::WEEK, d_new).unwrap();
        let plan = todos::export_dates(Some(&dirty_before), Some(&new));
        assert!(plan.skipped.iter().any(|s| s.contains("done_at=昨天下午")), "{plan:?}");
        assert!(plan.dates.iter().any(|d| d == "2026-01-06"), "{plan:?}");
        assert!(plan.dates.iter().any(|d| d == &crate::db::today()), "{plan:?}");
        assert!(!plan.dates.iter().any(|d| d.contains("昨天")), "{plan:?}");
        // 新周期导出同样只调用生产联动入口：旧/新日、周、月、季、年五类文件全部刷新
        assert!(export_after_dates(&conn, &plan.dates).is_empty());

        let old_files = [
            root.join("daily").join("2025-12-05.md"),
            root.join("weekly").join(format!("{w_old}.md")),
            root.join("monthly").join("2025-12.md"),
            root.join("quarterly").join("2025-Q4.md"),
            root.join("yearly").join("2025.md"),
        ];
        for f in &old_files {
            let md = std::fs::read_to_string(f).unwrap();
            assert!(md.contains("**0 / 1**"), "旧周期完成后应 0 / 1（{}）：\n{md}", f.display());
        }
        let new_files = [
            root.join("daily").join("2026-01-06.md"),
            root.join("weekly").join(format!("{w_new}.md")),
            root.join("monthly").join("2026-01.md"),
            root.join("quarterly").join("2026-Q1.md"),
            root.join("yearly").join("2026.md"),
        ];
        for f in &new_files {
            let md = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("缺 {}: {e}", f.display()));
            assert!(md.contains("**1 / 1**"), "新周期应完成 1 / 1（{}）：\n{md}", f.display());
        }
    }
}
