//! 桌面应用写入成功后，同一变更只处理一次受影响的报告。
use super::{managed, period, Change, DIR_BY_TYPE};
use crate::domain::todos;
use rusqlite::Connection;
use std::collections::HashSet;

type Failures = Vec<(String, anyhow::Error)>;

/// 日志出口由宿主提供。派生文件失败不能令已提交的业务操作返回失败。
pub fn refresh(conn: &Connection, change: Change<'_>, mut log: impl FnMut(String)) {
    let failures = match change {
        Change::Todo { before, after } => {
            // 单独加入今天，避免将例行刷新判为直接变动。
            let plan = todos::export_dates(before, after, "");
            for raw in &plan.skipped {
                log(format!("跳过无法解析的日期（原值保留）：{raw}"));
            }
            export_after_dates(conn, &plan.dates)
        }
        Change::Date(day) | Change::Section(period::DAY, day) => {
            export_direct_dates(conn, &[day.to_owned()])
        }
        Change::Milestone { before, after } => {
            let dates: Vec<_> = [before, after]
                .into_iter()
                .flatten()
                .filter(|item| item.done)
                .filter_map(|item| item.done_date.clone())
                .collect();
            export_direct_dates(conn, &dates)
        }
        Change::Section(kind, key) => {
            if let Err(error) = managed::write(conn, kind, key, false) {
                log(format!("联动导出失败 ({kind}/{key}): {error:#}"));
            }
            return;
        }
    };
    for (day, error) in failures {
        log(format!("联动导出失败 ({day}): {error:#}"));
    }
}

pub fn export_after_dates(conn: &Connection, dates: &[String]) -> Failures {
    export_task_dates(conn, dates, &crate::db::today())
}

fn export_direct_dates(conn: &Connection, dates: &[String]) -> Failures {
    visit_periods(dates, |kind, key| {
        managed::write(conn, kind, key, false).map(drop)
    })
}

/// 开工、截止、完成三种日期都可能改变分母。只计算直接后继，不递归。
fn export_task_dates(conn: &Connection, dates: &[String], today: &str) -> Failures {
    let Ok(now) = period::parse_date(today) else {
        return vec![(today.to_owned(), anyhow::anyhow!("无法确定当前日期"))];
    };
    let mut periods = std::collections::BTreeMap::new();
    let mut errors = visit_periods(dates, |kind, key| {
        let (start, end) = period::period_date_range(kind, key)?;
        if start > now {
            return Ok(());
        }
        // 同一周期可能既是前一日期的后继，又是本次直接改动的周期。
        let current = (kind.to_owned(), key.to_owned());
        periods.insert(current, false);
        if kind != period::DAY && end < now {
            if let Some(first) = end.succ_opt() {
                let next = (kind.to_owned(), period::key_of(kind, first)?);
                periods.entry(next).or_insert(true);
            }
        }
        Ok(())
    });
    // 例行刷新不能把只需更新环比的文件升级为允许新建。
    errors.extend(visit_periods(&[today.to_owned()], |kind, key| {
        periods
            .entry((kind.to_owned(), key.to_owned()))
            .or_insert(false);
        Ok(())
    }));
    for ((kind, key), existing_only) in periods {
        if let Err(e) = managed::write(conn, &kind, &key, existing_only) {
            errors.push((format!("{kind}/{key}"), e));
        }
    }
    errors
}

/// 按首次出现顺序遍历。开工、截止、完成日可能共享同一个周期。
/// 一份文件写入失败时，保留该错误并继续其余周期。
fn visit_periods(
    dates: &[String],
    mut write: impl FnMut(&str, &str) -> anyhow::Result<()>,
) -> Failures {
    let mut seen = HashSet::new();
    let mut days = HashSet::new();
    let mut errors = Vec::new();
    for day in dates
        .iter()
        .filter(|day| !day.is_empty() && days.insert(day.as_str()))
    {
        let date = match period::parse_date(day) {
            Ok(date) => date,
            Err(error) => {
                errors.push((day.clone(), error));
                continue;
            }
        };
        for &(kind, _) in DIR_BY_TYPE {
            let result = period::key_of(kind, date).and_then(|key| {
                if seen.insert((kind, key.clone())) {
                    write(kind, &key)
                } else {
                    Ok(())
                }
            });
            if let Err(error) = result {
                errors.push((day.clone(), error.context(format!("周期 {kind}"))));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_next_period_is_not_created_even_if_it_contains_today() {
        let c = crate::db::test_conn();
        let tmp = tempfile::tempdir().unwrap();
        c.execute(
            "INSERT INTO settings (key,value) VALUES ('export_dir',?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        assert!(export_task_dates(&c, &["2020-12-31".into()], "2021-01-04").is_empty());
        let root = tmp.path().join("reports");
        for p in [
            "weekly/2021-W01.md",
            "monthly/2021-01.md",
            "quarterly/2021-Q1.md",
            "yearly/2021.md",
        ] {
            assert!(!root.join(p).exists());
        }
        assert!(root.join("daily/2021-01-04.md").exists());
    }

    #[test]
    fn next_reports_use_live_comparisons_and_protect_untrusted_bytes() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let tmp = tempfile::tempdir().unwrap();
        conn.execute(
            "INSERT INTO settings (key,value) VALUES ('export_dir',?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        let next = [
            ("week", "2021-W01"),
            ("month", "2021-01"),
            ("quarter", "2021-Q1"),
            ("year", "2021"),
        ];
        let paths = next.map(|(kind, key)| super::super::export_period(&conn, kind, key).unwrap());
        let task = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "跨年".into(),
                start_date: Some("2020-12-31".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let done = todos::set_done(&ctx, &task.id, true, Some("2020-12-31")).unwrap();
        let apply =
            |before, after| refresh(&conn, Change::Todo { before, after }, |e| panic!("{e}"));
        apply(Some(&task), Some(&done));
        for ((kind, key), path) in next.into_iter().zip(&paths) {
            let md = std::fs::read_to_string(path).unwrap();
            assert!(md.contains("完成 1 项（完成率 100%）"), "{md}");
            assert_eq!(md, super::super::render_report(&conn, kind, key).unwrap());
        }
        let reopened = todos::set_done(&ctx, &task.id, false, None).unwrap();
        apply(Some(&done), Some(&reopened));
        assert!(std::fs::read_to_string(&paths[3]).unwrap().contains("完成 0 项（完成率 0%）"));
        let moved = todos::schedule(&ctx, &task.id, Some("2018-11-01")).unwrap();
        apply(Some(&reopened), Some(&moved));
        assert!(std::fs::read_to_string(&paths[3]).unwrap().contains("完成 0 项（完成率 —）"));
        let done = todos::set_done(&ctx, &task.id, true, Some("2020-12-31")).unwrap();
        apply(Some(&moved), Some(&done));
        let mut manual = std::fs::read(&paths[0]).unwrap();
        manual.extend_from_slice(b"\r\nmanual\xff");
        std::fs::write(&paths[0], &manual).unwrap();
        std::fs::remove_file(&paths[1]).unwrap();
        std::fs::remove_file(tmp.path().join(".workbench-reports/quarter-2021-Q1.sha256")).unwrap();
        let unknown = std::fs::read(&paths[2]).unwrap();
        todos::delete(&ctx, &task.id).unwrap();
        apply(Some(&done), None);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), manual);
        assert!(!paths[1].exists());
        assert_eq!(std::fs::read(&paths[2]).unwrap(), unknown);
        assert!(std::fs::read_to_string(&paths[3])
            .unwrap()
            .contains("完成 0 项"));
        let restored = todos::restore(&ctx, &task.id).unwrap();
        apply(None, Some(&restored));
        assert!(std::fs::read_to_string(&paths[3])
            .unwrap()
            .contains("完成 1 项"));
        assert!(export_task_dates(&conn, &["2099-03-01".into()], "2021-02-01").is_empty());
        assert!(!tmp.path().join("reports/yearly/2099.md").exists());
    }

    #[test]
    fn same_week_writes_each_shared_period_once_even_after_an_error() {
        let mut written = vec![];
        let days = ["2026-10-05", "", "bad", "2026-10-06", "2026-10-05", "bad"].map(String::from);
        let errors = visit_periods(&days, |kind, key| {
            written.push(format!("{kind}/{key}"));
            if kind == period::WEEK {
                anyhow::bail!("weekly unavailable");
            }
            Ok(())
        });
        assert_eq!(
            written,
            [
                "day/2026-10-05",
                "week/2026-W41",
                "month/2026-10",
                "quarter/2026-Q4",
                "year/2026",
                "day/2026-10-06",
            ]
        );
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].0, days[0]);
        assert!(format!("{:#}", errors[0].1).contains("weekly unavailable"));
        assert_eq!(errors[1].0, "bad");
    }

    #[test]
    fn completed_milestone_disappears_and_returns_in_exported_reports() {
        use crate::domain::{boards, milestones};
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let tmp = tempfile::tempdir().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('export_dir', ?1)",
            [tmp.path().display().to_string()],
        )
        .unwrap();
        let board = boards::create(&ctx, "b", "#5b8def").unwrap();
        let item = milestones::create(
            &ctx,
            &milestones::NewMilestone {
                board_id: board.id,
                title: "v1".into(),
                target_date: None,
                phase: None,
            },
        )
        .unwrap();
        let (previous, done) = milestones::set_done_with_previous(&ctx, &item.id, true).unwrap();
        let path = tmp
            .path()
            .join("reports/daily")
            .join(format!("{}.md", done.done_date.as_deref().unwrap()));
        let write = |before, after| {
            refresh(&conn, Change::Milestone { before, after }, |s| {
                panic!("{s}")
            })
        };
        let report = || std::fs::read_to_string(&path).unwrap();
        write(Some(&previous), Some(&done));
        assert!(report().contains("里程碑达成：1 个"));
        let removed = milestones::delete_returning(&ctx, &item.id).unwrap();
        write(Some(&removed), None);
        assert!(!report().contains("里程碑达成"));
        let restored = milestones::restore(&ctx, &item.id).unwrap();
        write(None, Some(&restored));
        assert!(report().contains("里程碑达成：1 个"));
        let (old, reopened) = milestones::set_done_with_previous(&ctx, &item.id, false).unwrap();
        write(Some(&old), Some(&reopened));
        assert!(!report().contains("里程碑达成"));
    }

    #[test]
    fn iso_week_is_shared_across_two_different_years() {
        let mut written = Vec::new();
        let errors = visit_periods(&["2025-12-31".into(), "2026-01-01".into()], |kind, key| {
            written.push(format!("{kind}/{key}"));
            Ok(())
        });
        assert!(errors.is_empty());
        assert_eq!(written.len(), 9);
        assert_eq!(written.iter().filter(|k| k.starts_with("week/")).count(), 1);
        assert!(written.contains(&"week/2026-W01".to_string()));
        assert!(written.contains(&"year/2025".to_string()));
        assert!(written.contains(&"year/2026".to_string()));
    }
}
