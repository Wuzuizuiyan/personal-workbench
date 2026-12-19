//! 桌面应用写入成功后，同一变更只处理一次受影响的报告。
use super::{export_period, period, Change, DIR_BY_TYPE};
use crate::domain::todos;
use rusqlite::Connection;
use std::collections::HashSet;

type Failures = Vec<(String, anyhow::Error)>;

/// 日志出口由宿主提供。派生文件失败不能令已提交的业务操作返回失败。
pub fn refresh(conn: &Connection, change: Change<'_>, mut log: impl FnMut(String)) {
    let failures = match change {
        Change::Todo { before, after } => {
            let plan = todos::export_dates(before, after, &crate::db::today());
            for raw in &plan.skipped {
                log(format!("跳过无法解析的日期（原值保留）：{raw}"));
            }
            export_after_dates(conn, &plan.dates)
        }
        Change::Date(day) | Change::Section(period::DAY, day) => {
            export_after_dates(conn, &[day.to_owned()])
        }
        Change::Milestone { before, after } => {
            let dates: Vec<_> = [before, after]
                .into_iter()
                .flatten()
                .filter(|item| item.done)
                .filter_map(|item| item.done_date.clone())
                .collect();
            export_after_dates(conn, &dates)
        }
        Change::Section(kind, key) => {
            if let Err(error) = export_period(conn, kind, key) {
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
    visit_periods(dates, |kind, key| export_period(conn, kind, key).map(drop))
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
