//! Local Markdown files. The renderer itself is shared with the server.
use crate::domain::period;
use rusqlite::Connection;
use std::path::PathBuf;
pub use workbench_core::markdown::{render_report, Change};

mod refresh;
pub use refresh::{export_after_dates, refresh};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{boards, quick_notes, report};

    #[test]
    fn render_daily_markdown() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        boards::create(&ctx, "程序", "#5b8def").unwrap();
        quick_notes::create(&ctx, "2026-10-10", "测试随手记", None).unwrap();
        report::append_section(&ctx, "day", "2026-10-10", "今日总结", "ai").unwrap();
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
        let ctx = crate::db::context(&conn);
        let today = crate::db::today();
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let mk = |title: &str, project_id: Option<String>| {
            let t = crate::domain::todos::create(
                &ctx,
                &crate::domain::todos::NewTodo {
                    title: title.into(),
                    start_date: Some(today.clone()),
                    project_id,
                    ..Default::default()
                },
            )
            .unwrap();
            crate::domain::todos::set_done(&ctx, &t.id, true, None).unwrap();
            t.id
        };
        mk("挂项目任务", Some(pid));
        mk("无项目任务", None);
        // 悬空引用：旧数据挂在已软删的项目上（id 不在 projects 有效名单 → 未知项目）
        let dead = crate::domain::projects::create(&ctx, "已归档的旧项目", "#888888", None).unwrap().id;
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
        let ctx = crate::db::context(&conn);
        report::append_section(&ctx, "quarter", "2026-Q4", "本季总结", "ai").unwrap();
        let md = render_report(&conn, period::QUARTER, "2026-Q4").unwrap();
        assert!(md.contains("# 季报 2026-Q4（2026-10-01 ~ 2026-12-31）"), "季报标题缺失：\n{md}");
        assert!(md.contains("本季总结"));
        assert!(md.contains("- 环比上季："), "季报环比标签缺失：\n{md}");

        report::append_section(&ctx, "year", "2024", "年度总结", "human").unwrap();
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
        let ctx = crate::db::context(&conn);
        let tmp = tempfile::TempDir::new().unwrap();
        let export_root = tmp.path().join("exports");
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            rusqlite::params![export_root.display().to_string()],
        )
        .unwrap();
        let root = export_root.join("reports");

        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "历史完成时间迁移".into(),
                start_date: Some("2025-12-05".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let old = todos::set_done(&ctx, &t.id, true, Some("2025-12-05 14:30:00")).unwrap();

        // 旧周期：只调用生产联动入口 export_after_dates，五个周期文件全部实际落盘且完成数=1
        let d_old = period::parse_date("2025-12-05").unwrap();
        let w_old = period::key_of(period::WEEK, d_old).unwrap();
        let plan_old = todos::export_dates(None, Some(&old), &crate::db::today());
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
        let new = todos::set_done(&ctx, &t.id, true, Some("2026-01-06 09:00:00")).unwrap();
        let d_new = period::parse_date("2026-01-06").unwrap();
        let w_new = period::key_of(period::WEEK, d_new).unwrap();
        let plan = todos::export_dates(Some(&dirty_before), Some(&new), &crate::db::today());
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
