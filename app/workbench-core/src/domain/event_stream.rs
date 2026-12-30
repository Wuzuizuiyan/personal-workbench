//! 全景事件流：按日分组合并 5 类事件（完成待办 / 随手记 / 里程碑 / 决定 / AI 日报），
//! 外加「今日 DDL」提示事件。只读视图，编辑回到日视图/待办。

use super::model::{DayEvents, StreamEvent};
use crate::db;

/// 最近 days 天的事件流（含今天），按日倒序。
pub fn events(conn: &db::Context<'_>, days: i64) -> anyhow::Result<Vec<DayEvents>> {
    let days = days.clamp(1, 90);
    let today = super::period::parse_date(&conn.today())?;
    let from = today - chrono::Duration::days(days - 1);
    let from_s = from.to_string();
    let today_s = today.to_string();

    let mut by_date: std::collections::BTreeMap<String, Vec<StreamEvent>> =
        std::collections::BTreeMap::new();

    // 今日 DDL（未完成）
    {
        let mut stmt = conn.prepare(
            "SELECT title, board_id FROM todos
             WHERE deleted=0 AND done=0 AND due_date=?1 ORDER BY sort_order, created_at",
        )?;
        let rows = stmt.query_map([&today_s], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        for r in rows {
            let (title, bid) = r?;
            by_date.entry(today_s.clone()).or_default().push(StreamEvent {
                kind: "ddl".into(),
                board_id: bid,
                text: format!("今日 DDL：{title}"),
                meta: "到期将由常驻托盘提醒".into(),
                block: None,
            });
        }
    }

    // 里程碑达成
    {
        let mut stmt = conn.prepare(
            "SELECT done_date, title, board_id FROM milestones
             WHERE deleted=0 AND done=1 AND done_date >= ?1 AND done_date <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_s, today_s], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for r in rows {
            let (date, title, bid) = r?;
            by_date.entry(date).or_default().push(StreamEvent {
                kind: "milestone".into(),
                board_id: bid,
                text: format!("里程碑达成：{title}"),
                meta: String::new(),
                block: None,
            });
        }
    }

    // 完成待办（按 done_at 的日期分组）
    {
        let mut stmt = conn.prepare(
            "SELECT substr(done_at,1,10), title, board_id, substr(done_at,12,5) FROM todos
             WHERE deleted=0 AND done=1 AND done_at IS NOT NULL
               AND substr(done_at,1,10) >= ?1 AND substr(done_at,1,10) <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_s, today_s], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for r in rows {
            let (date, title, bid, time) = r?;
            by_date.entry(date).or_default().push(StreamEvent {
                kind: "done_todo".into(),
                board_id: bid,
                text: format!("完成「{title}」"),
                meta: time,
                block: None,
            });
        }
    }

    // 随手记
    {
        let mut stmt = conn.prepare(
            "SELECT date, content, board_id, substr(created_at,12,5) FROM quick_notes
             WHERE deleted=0 AND date >= ?1 AND date <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_s, today_s], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for r in rows {
            let (date, content, bid, time) = r?;
            by_date.entry(date).or_default().push(StreamEvent {
                kind: "note".into(),
                board_id: bid,
                text: format!("随手记：{content}"),
                meta: time,
                block: None,
            });
        }
    }

    // 决定达成（含已放弃）
    {
        let mut stmt = conn.prepare(
            "SELECT decided_date, title, board_id, status, resolution FROM decisions
             WHERE deleted=0 AND status != 'pending'
               AND decided_date >= ?1 AND decided_date <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_s, today_s], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for r in rows {
            let (date, title, bid, status, resolution) = r?;
            by_date.entry(date).or_default().push(StreamEvent {
                kind: "decision".into(),
                board_id: bid,
                text: format!(
                    "{}：{title}",
                    if status == "dropped" { "决定放弃" } else { "决定" }
                ),
                meta: resolution.unwrap_or_default(),
                block: None,
            });
        }
    }

    // AI 日报摘要（B 层摘录）
    {
        let mut stmt = conn.prepare(
            "SELECT period_key, content, substr(created_at,12,5) FROM report_sections
             WHERE deleted=0 AND period_type='day'
               AND period_key >= ?1 AND period_key <= ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![from_s, today_s], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for r in rows {
            let (date, content, time) = r?;
            by_date.entry(date).or_default().push(StreamEvent {
                kind: "ai_report".into(),
                board_id: None,
                text: "AI 日报摘要".into(),
                meta: format!("via MCP · B 层内容 · {time}"),
                block: Some(content),
            });
        }
    }

    Ok(by_date
        .into_iter()
        .rev()
        .map(|(date, events)| DayEvents { date, events })
        .collect())
}

/// 全景摘要。`project_id` 生效时「悬而未决」只含该项目——与 GUI 待决定列表 / 红点、
/// MCP `list_decisions` 同口径（同一 `decisions::list(pending, project_id)` 调用，
/// 排序沿用 pending 最陈旧在前）。
pub fn pano_summary(
    conn: &db::Context<'_>,
    project_id: Option<&str>,
) -> anyhow::Result<super::model::PanoSummary> {
    let today = conn.today();
    let todos = super::todos::list_by_date(conn, &today)?;
    let today_done = todos.iter().filter(|t| t.done).count() as i64;
    let today_total = todos.len() as i64;
    // 今日 DDL 口径与事件流 / 提醒调度一致：due_date=今天且未完成（含早前排期今日到期）
    let today_ddl = super::todos::list_due_on(conn, &today)?.into_iter().next();
    let today_notes = super::quick_notes::list_by_date(conn, &today)?.len() as i64;
    let pending = super::decisions::list(conn, Some(super::decisions::PENDING), project_id, None)?.items;
    Ok(super::model::PanoSummary {
        boards: super::boards::list_with_progress(conn)?,
        pending_decisions: pending,
        today_done,
        today_total,
        today_ddl,
        today_notes,
    })
}

/// 全景时间条（gantt）：窗口固定 42 天 = D(-7) → D(+34)（含两端）。
/// - 行 = 窗口内命中的未完成待办（`start_date` / `due_date` 落窗，或跨度整窗覆盖
///   `start < 窗首 AND due > 窗尾`）＋ 窗口内完成的待办
///   （`done_at` 落窗，长完成项的起止可出窗——前端按窗口裁剪绘制）；
/// - 跨度 = start → due：单侧缺失以另一侧补（单日退化），两侧皆无（仅已完成项）回退完成日，
///   start > due 时交换；
/// - 按板块分组（板块 sort_order 序，未分板块殿后）；里程碑 = `target_date` 落窗内（含 done 态）；
/// - `project_id` 生效时只留该项目的行；里程碑只随「有该项目行的板块」出现
///   （里程碑本体无项目列，板块外无法归属项目，宁缺勿串）。
pub fn pano_gantt(
    conn: &db::Context<'_>,
    project_id: Option<&str>,
) -> anyhow::Result<super::model::PanoGantt> {
    use super::model::{PanoGantt, PanoGanttGroup, PanoGanttMilestone, PanoGanttRow};
    use std::collections::{BTreeMap, HashMap, HashSet};

    let today = super::period::parse_date(&conn.today())?;
    let from = (today - chrono::Duration::days(7)).to_string();
    let to = (today + chrono::Duration::days(34)).to_string();

    // 分组键 =（板块 sort_order 名次，board_id）；未分板块 / 未知名次殿后
    let rank: HashMap<String, usize> = super::boards::list(conn, true)?
        .into_iter()
        .enumerate()
        .map(|(i, b)| (b.id, i))
        .collect();
    let key_of = |bid: &Option<String>| match bid {
        Some(id) => (*rank.get(id).unwrap_or(&usize::MAX), id.clone()),
        None => (usize::MAX, String::new()),
    };
    type GroupAcc = (Vec<PanoGanttRow>, Vec<PanoGanttMilestone>);
    let mut acc: BTreeMap<(usize, String), GroupAcc> = BTreeMap::new();

    // 行：C4——未完成项按区间相交取（端点落窗，或跨度整窗覆盖 start < 窗首 且 due > 窗尾）。
    // 只认端点时「起止都在窗外、跨度盖住整窗」的在办项整行消失，与前端 clampIdx 贴边绘制不自洽；
    // 单侧 NULL 的退化规则不变（NULL 比较不成立，仍靠另一侧端点落窗）。
    let mut sql = String::from(
        "SELECT id, board_id, title, start_date, due_date, done, substr(done_at,1,10) FROM todos
         WHERE deleted=0 AND (
           (done=0 AND ((start_date >= ?1 AND start_date <= ?2) OR (due_date >= ?1 AND due_date <= ?2)
                        OR (start_date < ?1 AND due_date > ?2)))
           OR (done=1 AND done_at IS NOT NULL AND substr(done_at,1,10) >= ?1 AND substr(done_at,1,10) <= ?2)
         )",
    );
    let mut params: Vec<Box<dyn rusqlite::ToSql>> =
        vec![Box::new(from.clone()), Box::new(to.clone())];
    if let Some(pid) = project_id {
        sql.push_str(" AND project_id = ?3");
        params.push(Box::new(pid.to_string()));
    }
    sql.push_str(
        " ORDER BY COALESCE(start_date, due_date, substr(done_at,1,10)), done, sort_order, created_at",
    );

    let mut project_boards: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let mut rows = stmt.query(refs.as_slice())?;
        while let Some(r) = rows.next()? {
            let bid: Option<String> = r.get(1)?;
            let start_raw: Option<String> = r.get(3)?;
            let due_raw: Option<String> = r.get(4)?;
            let done_date: Option<String> = r.get(6)?;
            let ddl = due_raw.is_some();
            // 单日退化：缺侧补另一侧；两侧皆无（仅已完成项）回退完成日
            let start = match start_raw.clone().or_else(|| due_raw.clone()).or_else(|| done_date.clone()) {
                Some(s) => s,
                None => continue, // 查询条件下不可达；防御未来口径漂移
            };
            let due = due_raw.or(start_raw).unwrap_or_else(|| start.clone());
            let (start, due) = if start <= due { (start, due) } else { (due, start) };
            if let Some(b) = &bid {
                project_boards.insert(b.clone());
            }
            acc.entry(key_of(&bid)).or_default().0.push(PanoGanttRow {
                id: r.get(0)?,
                title: r.get(2)?,
                start,
                due,
                ddl,
                done: r.get::<_, i64>(5)? != 0,
                done_date,
            });
        }
    }

    // 里程碑（target_date 落窗；含 done 态）
    {
        let mut stmt = conn.prepare(
            "SELECT id, board_id, title, target_date, done FROM milestones
             WHERE deleted=0 AND target_date >= ?1 AND target_date <= ?2
             ORDER BY target_date, sort_order, created_at",
        )?;
        let mut rows = stmt.query(rusqlite::params![from, to])?;
        while let Some(r) = rows.next()? {
            let bid: String = r.get(1)?;
            if project_id.is_some() && !project_boards.contains(&bid) {
                continue;
            }
            let bid = Some(bid);
            acc.entry(key_of(&bid)).or_default().1.push(PanoGanttMilestone {
                id: r.get(0)?,
                title: r.get(2)?,
                target: r.get(3)?,
                done: r.get::<_, i64>(4)? != 0,
            });
        }
    }

    let groups = acc
        .into_iter()
        .map(|((_, bid), (rows, milestones))| PanoGanttGroup {
            board_id: if bid.is_empty() { None } else { Some(bid) },
            milestones,
            rows,
        })
        .collect();
    Ok(PanoGantt { from, to, groups })
}

/// 全景宏观里程碑（第三种模式 `macro`，D2 S1）：方向（板块）泳道 × 里程碑节点。
/// 里程碑统计口径
/// - 方向 = 板块序（`boards::list(conn, true)`，与时间条 gantt 的板块序同源）；**每条泳道都出现**
///   （含 0 里程碑者——「空转方向」可见）；
/// - 里程碑 = 全量 `deleted=0`（含 done）一次查询内存归组，**不做窗口过滤**——窗口只决定标尺，
///   守恒：任何一条非删除里程碑都有归宿（方向内排序：未定档最后；其余 `target_date` 升序，
///   同日期按 `sort_order, created_at`）；
/// - `state` 单点判定（前端不重算）：`done` / `undated`（target NULL）/ `planned`（target ≥ 今天）/
///   `overdue`（target < 今天；**target = 今天算「计划中」**）；`phase` 不参与判定（正交）；
/// - 窗口 = 默认 12 月档：本月首日 − 2 月 → +9 月的月末；
/// - **不消费项目过滤**（里程碑无 `project_id`，全量口径由来源行标注）。
pub fn pano_macro(conn: &db::Context<'_>) -> anyhow::Result<super::model::PanoMacro> {
    use super::model::{PanoMacro, PanoMacroLane, PanoMacroMilestone};
    use std::collections::BTreeMap;

    let today = conn.today();
    let (from, to) = macro_window(&today)?;

    // 里程碑一次查询内存归组（方向数 20 也无 N+1；对比 boards.rs::list_with_progress 的 N+1 教训）。
    // ORDER BY 即 §4.2 口径：未定档最后（`target_date IS NULL` 0/1），其余 target 升序、同日期按 sort_order/created_at。
    let mut by_board: BTreeMap<String, Vec<PanoMacroMilestone>> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, board_id, title, target_date, done, done_date, phase FROM milestones
             WHERE deleted=0
             ORDER BY target_date IS NULL, target_date, sort_order, created_at",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let board_id: String = r.get(1)?;
            let target: Option<String> = r.get(3)?;
            let done = r.get::<_, i64>(4)? != 0;
            let state = macro_state(done, target.as_deref(), &today);
            by_board.entry(board_id).or_default().push(PanoMacroMilestone {
                id: r.get(0)?,
                title: r.get(2)?,
                target,
                done,
                done_date: r.get(5)?,
                state,
                phase: r.get(6)?,
            });
        }
    }

    // 方向序 = 板块 sort_order 序（boards::list 已排序）；含 0 里程碑泳道。
    let mut lanes: Vec<PanoMacroLane> = Vec::new();
    for b in super::boards::list(conn, true)? {
        let milestones = by_board.remove(&b.id).unwrap_or_default();
        lanes.push(PanoMacroLane { board_id: b.id, milestones });
    }
    // `by_board` 剩下的 = 板块已软删但里程碑未删的行：补一条泳道——守恒（§5 B-4「不丢节点」）优先。
    for (board_id, milestones) in by_board {
        lanes.push(PanoMacroLane { board_id, milestones });
    }
    Ok(PanoMacro { from, to, lanes })
}

/// 宏观窗口（默认 12 月档）：`from` = 本月首日 − 2 月、`to` = `from` + 11 月的月末
/// （含 2 个月历史窗，让「刚达成的节点」可见）。
fn macro_window(day: &str) -> anyhow::Result<(String, String)> {
    use chrono::Datelike;
    let today = super::period::parse_date(day)?;
    let (fy, fm) = shift_month(today.year(), today.month(), -2);
    let from = chrono::NaiveDate::from_ymd_opt(fy, fm, 1).expect("月初日期必合法");
    let (ty, tm) = shift_month(fy, fm, 12); // 下一月首日 − 1 天 = 第 12 个月的月末
    let to = chrono::NaiveDate::from_ymd_opt(ty, tm, 1).expect("月初日期必合法")
        - chrono::Duration::days(1);
    Ok((from.to_string(), to.to_string()))
}

/// 年月平移（`delta` 可负），供窗口计算使用。
fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let idx = year * 12 + (month as i32 - 1) + delta;
    (idx.div_euclid(12), (idx.rem_euclid(12) + 1) as u32)
}

/// 宏观状态单点判定（§4.3）：done → `done`；target NULL → `undated`；target ≥ 今天 → `planned`；
/// target < 今天 → `overdue`（**target = 今天且未完成算「计划中」**）。
fn macro_state(done: bool, target: Option<&str>, today: &str) -> String {
    if done {
        return "done".to_string();
    }
    match target {
        None => "undated".to_string(),
        Some(t) if t >= today => "planned".to_string(),
        Some(_) => "overdue".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::PanoGanttRow;
    use crate::domain::{boards, decisions, milestones, projects, quick_notes, todos};

    #[test]
    fn stream_groups_by_day() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let today = db::today();
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "任务".into(),
                board_id: Some(b.id.clone()),
                start_date: Some(today.clone()),
                due_date: Some(today.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        quick_notes::create(&ctx, &today, "想法", Some(&b.id)).unwrap();

        let stream = events(&ctx, 7).unwrap();
        let today_group = stream.iter().find(|g| g.date == today).unwrap();
        let kinds: Vec<&str> = today_group.events.iter().map(|e| e.kind.as_str()).collect();
        assert!(kinds.contains(&"ddl"));
        assert!(kinds.contains(&"note"));
        // 完成待办后事件出现
        todos::set_done(&ctx, &t.id, true, None).unwrap();
        let stream = events(&ctx, 7).unwrap();
        let today_group = stream.iter().find(|g| g.date == today).unwrap();
        assert!(today_group.events.iter().any(|e| e.kind == "done_todo"));
        assert!(!today_group.events.iter().any(|e| e.kind == "ddl")); // 已完成不再提示 DDL
    }

    /// 全景时间条：窗口边界——D(-7)/D(+34)（含两端）命中，出窗排除；backlog 排除；
    /// start 出窗、due 落窗的跨窗项照常命中；两端都出窗但跨度盖住整窗的未完成项也成行（C4）
    #[test]
    fn gantt_window_boundaries() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            todos::create(
                &ctx,
                &todos::NewTodo {
                    title: title.into(),
                    board_id: Some(b.id.clone()),
                    start_date: start,
                    due_date: due,
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let in_left = mk("左界", Some(d(-7)), None);
        let out_left = mk("左界外", Some(d(-8)), None);
        let in_right = mk("右界", None, Some(d(34)));
        let out_right = mk("右界外", None, Some(d(35)));
        let cross = mk("跨窗", Some(d(-20)), Some(d(3)));
        let cover = mk("整窗覆盖", Some(d(-30)), Some(d(60)));
        let backlog = mk("backlog", None, None);

        let g = pano_gantt(&ctx, None).unwrap();
        assert_eq!(g.from, d(-7));
        assert_eq!(g.to, d(34));
        let ids: Vec<&str> = g
            .groups
            .iter()
            .flat_map(|grp| grp.rows.iter().map(|r| r.id.as_str()))
            .collect();
        assert!(ids.contains(&in_left.as_str()));
        assert!(ids.contains(&in_right.as_str()));
        assert!(ids.contains(&cross.as_str()));
        assert!(ids.contains(&cover.as_str())); // C4：两端都出窗、跨度盖住整窗仍成行
        assert!(!ids.contains(&out_left.as_str()));
        assert!(!ids.contains(&out_right.as_str()));
        assert!(!ids.contains(&backlog.as_str()));
    }

    /// 全景时间条：单日退化（只有一侧日期 → start == due；ddl 只认原 due）与倒挂交换
    #[test]
    fn gantt_single_day_degradation_and_swap() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            todos::create_confirmed(
                &ctx,
                &todos::NewTodo {
                    title: title.into(),
                    board_id: Some(b.id.clone()),
                    start_date: start,
                    due_date: due,
                    ..Default::default()
                },
                true, // 倒挂样本已明确确认
            )
            .unwrap()
            .id
        };
        let only_due = mk("只有 due", None, Some(d(5)));
        let only_start = mk("只有 start", Some(d(2)), None);
        let reversed = mk("倒挂", Some(d(9)), Some(d(1)));
        let full = mk("完整", Some(d(1)), Some(d(10)));

        let g = pano_gantt(&ctx, None).unwrap();
        let find = |id: &str| -> PanoGanttRow {
            g.groups
                .iter()
                .flat_map(|grp| grp.rows.iter())
                .find(|r| r.id == id)
                .unwrap()
                .clone()
        };
        let r = find(&only_due);
        assert_eq!((r.start.as_str(), r.due.as_str()), (d(5).as_str(), d(5).as_str()));
        assert!(r.ddl); // 原 due 非空 = 硬性截止
        let r = find(&only_start);
        assert_eq!((r.start.as_str(), r.due.as_str()), (d(2).as_str(), d(2).as_str()));
        assert!(!r.ddl); // 退化出的 due 不算 DDL
        let r = find(&reversed);
        assert_eq!((r.start.as_str(), r.due.as_str()), (d(1).as_str(), d(9).as_str()));
        let r = find(&full);
        assert_eq!((r.start.as_str(), r.due.as_str()), (d(1).as_str(), d(10).as_str()));
    }

    /// 全景时间条：已完成口径——done_at 落窗（即使起止出窗）成一行且 done/done_date 区分；
    /// done_at 出窗的长完成项排除；两侧无日期的已完成项回退完成日单日
    #[test]
    fn gantt_done_rows_by_done_at() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |title: &str, start: Option<String>, due: Option<String>| {
            todos::create(
                &ctx,
                &todos::NewTodo {
                    title: title.into(),
                    board_id: Some(b.id.clone()),
                    start_date: start,
                    due_date: due,
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let (d3, d1) = (d(-3), d(-1));
        let done_in = mk("窗内完成", Some(d(-20)), Some(d(-15)));
        todos::set_done(&ctx, &done_in, true, Some(&d3)).unwrap();
        let done_out = mk("窗外完成", Some(d(-5)), Some(d(-3)));
        todos::set_done(&ctx, &done_out, true, Some(&d(-30))).unwrap();
        let done_no_dates = mk("无日期完成", None, None);
        todos::set_done(&ctx, &done_no_dates, true, Some(&d1)).unwrap();
        let open = mk("进行中", Some(d(1)), None);

        let g = pano_gantt(&ctx, None).unwrap();
        let find = |id: &str| -> Option<PanoGanttRow> {
            g.groups
                .iter()
                .flat_map(|grp| grp.rows.iter())
                .find(|r| r.id == id)
                .cloned()
        };
        let r = find(&done_in).unwrap();
        assert!(r.done);
        assert_eq!(r.done_date.as_deref(), Some(d3.as_str()));
        // 出窗起止保留原值（绘制裁剪交由前端）
        assert_eq!((r.start.as_str(), r.due.as_str()), (d(-20).as_str(), d(-15).as_str()));
        assert!(find(&done_out).is_none()); // done_at 出窗 → 排除
        let r = find(&done_no_dates).unwrap();
        assert!(r.done);
        assert_eq!((r.start.as_str(), r.due.as_str()), (d1.as_str(), d1.as_str()));
        let r = find(&open).unwrap();
        assert!(!r.done && r.done_date.is_none());
    }

    /// 全景时间条：按板块分组（板块序，未分板块殿后）；项目过滤只留该项目行，
    /// 里程碑只随「有该项目行的板块」出现（里程碑本体无项目列）
    #[test]
    fn gantt_project_filter_and_grouping() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b1 = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let b2 = boards::create(&ctx, "美术", "#e8833a").unwrap();
        let b3 = boards::create(&ctx, "音乐", "#a678e3").unwrap();
        let pid = projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |title: &str, board: Option<String>, proj: Option<String>, start: String| {
            todos::create(
                &ctx,
                &todos::NewTodo {
                    title: title.into(),
                    board_id: board,
                    project_id: proj,
                    start_date: Some(start),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let t1 = mk("b1 项目", Some(b1.id.clone()), Some(pid.clone()), d(1));
        let t2 = mk("b1 无项目", Some(b1.id.clone()), None, d(1));
        let t3 = mk("b2 项目", Some(b2.id.clone()), Some(pid.clone()), d(2));
        let t4 = mk("未分板块", None, None, d(1));
        let ms = |bid: &str, title: &str, target: String| {
            milestones::create(
                &ctx,
                &milestones::NewMilestone {
                    board_id: bid.into(),
                    title: title.into(),
                    target_date: Some(target),
                    ..Default::default()
                },
            )
            .unwrap()
            .id
        };
        let m1 = ms(&b1.id, "b1 里程碑", d(3));
        let m2 = ms(&b2.id, "b2 里程碑", d(4));
        let m3 = ms(&b3.id, "b3 里程碑", d(5));

        // 无过滤：三组按板块序 + 未分板块殿后；b3 只有里程碑也成组
        let g = pano_gantt(&ctx, None).unwrap();
        let group_ids: Vec<Option<&str>> =
            g.groups.iter().map(|grp| grp.board_id.as_deref()).collect();
        assert_eq!(
            group_ids,
            vec![Some(b1.id.as_str()), Some(b2.id.as_str()), Some(b3.id.as_str()), None]
        );
        assert_eq!(g.groups[0].rows.len(), 2);
        assert_eq!(g.groups[0].milestones.len(), 1);
        assert_eq!(g.groups[0].milestones[0].id, m1);
        assert!(g.groups[2].rows.is_empty());
        assert_eq!(g.groups[2].milestones[0].id, m3);
        assert_eq!(g.groups[3].rows[0].id, t4);

        // 项目过滤：只留 pid 行；b1/b2 组保留（含里程碑），b3 组与未分板块组消失
        let gf = pano_gantt(&ctx, Some(&pid)).unwrap();
        let group_ids: Vec<Option<&str>> =
            gf.groups.iter().map(|grp| grp.board_id.as_deref()).collect();
        assert_eq!(group_ids, vec![Some(b1.id.as_str()), Some(b2.id.as_str())]);
        assert_eq!(
            gf.groups[0].rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![t1.as_str()]
        );
        assert_eq!(gf.groups[0].milestones[0].id, m1);
        assert_eq!(gf.groups[1].rows[0].id, t3);
        assert_eq!(gf.groups[1].milestones[0].id, m2);
        assert!(!gf.groups.iter().flat_map(|grp| grp.rows.iter()).any(|r| r.id == t2));
    }

    /// 全景悬而未决：与待决定列表 / 红点同口径——同一 `decisions::list(pending, project_id)`；
    /// 项目过滤生效时只含该项目（NULL 不出现），排序一致（pending 最陈旧在前）
    #[test]
    fn pano_summary_pending_follows_project_filter() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let pid = projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let d_proj = decisions::create(
            &ctx,
            &decisions::NewDecision {
                title: "挂项目的决定".into(),
                project_id: Some(pid.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let d_none = decisions::create(
            &ctx,
            &decisions::NewDecision { title: "无项目的决定".into(), ..Default::default() },
        )
        .unwrap();

        // 全量（None）：与 decisions::list(pending, None) 同集同序
        let expect: Vec<String> = decisions::list(&conn, Some(decisions::PENDING), None, None)
            .unwrap()
            .items
            .iter()
            .map(|d| d.id.clone())
            .collect();
        let got: Vec<String> = pano_summary(&ctx, None)
            .unwrap()
            .pending_decisions
            .iter()
            .map(|d| d.id.clone())
            .collect();
        assert_eq!(got, expect);
        assert_eq!(got.len(), 2);

        // 项目过滤：只含该项目（无项目项不出现）；与 decisions::list(pending, Some(pid)) 同源
        let got: Vec<String> = pano_summary(&ctx, Some(&pid))
            .unwrap()
            .pending_decisions
            .iter()
            .map(|d| d.id.clone())
            .collect();
        assert_eq!(got, vec![d_proj.id.clone()]);
        assert!(!got.contains(&d_none.id));
    }

    /// 宏观里程碑：守恒（Σ 泳道 = 全量 `deleted=0`，含 done / 未定档 / 任意 `phase`）+
    /// 方向序 = 板块序（含 0 里程碑的空方向泳道）+ 方向内排序（未定档最后、其余 target 升序）
    #[test]
    fn pano_macro_conservation_order_and_empty_lane() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b1 = boards::create(&ctx, "开发", "#5b8def").unwrap();
        let b2 = boards::create(&ctx, "设计", "#e8833a").unwrap();
        let b3 = boards::create(&ctx, "空方向", "#a678e3").unwrap();
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |bid: &str, title: &str, target: Option<String>, phase: Option<&str>| {
            milestones::create(
                &ctx,
                &milestones::NewMilestone {
                    board_id: bid.into(),
                    title: title.into(),
                    target_date: target,
                    phase: phase.map(str::to_string),
                },
            )
            .unwrap()
            .id
        };
        let m_late = mk(&b1.id, "晚节点", Some(d(40)), None);
        let m_early = mk(&b1.id, "早节点", Some(d(3)), Some("P2"));
        let m_undated = mk(&b1.id, "未定档", None, None);
        let m_done = mk(&b2.id, "已达成", Some(d(-2)), Some("P1"));
        milestones::set_done(&ctx, &m_done, true).unwrap();

        let mac = pano_macro(&ctx).unwrap();

        // 方向序 = 板块 sort_order 序；三条泳道都在（空方向占行）
        let lane_ids: Vec<&str> = mac.lanes.iter().map(|l| l.board_id.as_str()).collect();
        assert_eq!(lane_ids, vec![b1.id.as_str(), b2.id.as_str(), b3.id.as_str()]);
        let empty = mac.lanes.iter().find(|l| l.board_id == b3.id).unwrap();
        assert!(empty.milestones.is_empty(), "0 里程碑的方向也要占行");

        // 守恒（§5 B-4）：Σ 泳道里程碑 = 全量 deleted=0——任何一条里程碑都有归宿
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM milestones WHERE deleted=0", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 4);
        assert_eq!(
            mac.lanes.iter().map(|l| l.milestones.len()).sum::<usize>() as i64,
            total
        );

        // 方向内排序：未定档最后；其余 target 升序（已达成留在自己的时间位置，不提前）
        let lane1: Vec<&str> = mac.lanes[0].milestones.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(lane1, vec![m_early.as_str(), m_late.as_str(), m_undated.as_str()]);
        assert_eq!(mac.lanes[1].milestones[0].id, m_done);

        // 软删的里程碑不进结果（守恒口径 = deleted=0），其余仍在
        milestones::delete(&ctx, &m_late).unwrap();
        let mac2 = pano_macro(&ctx).unwrap();
        let all: Vec<String> = mac2
            .lanes
            .iter()
            .flat_map(|l| l.milestones.iter().map(|m| m.id.clone()))
            .collect();
        assert_eq!(all.len(), 3);
        assert!(!all.contains(&m_late));
    }

    /// 宏观里程碑：`state` 单点判定（§4.3）——done 优先；target = 今天算「计划中」、昨天起算逾期；
    /// 未定档 independent；`phase` 与 state 正交
    #[test]
    fn pano_macro_state_caliber_orthogonal_to_phase() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = boards::create(&ctx, "开发", "#5b8def").unwrap();
        let d = |o: i64| {
            (crate::db::business_now() + chrono::Duration::days(o))
                .format("%Y-%m-%d")
                .to_string()
        };
        let mk = |title: &str, target: Option<String>, phase: Option<&str>| {
            milestones::create(
                &ctx,
                &milestones::NewMilestone {
                    board_id: b.id.clone(),
                    title: title.into(),
                    target_date: target,
                    phase: phase.map(str::to_string),
                },
            )
            .unwrap()
            .id
        };
        let m_today = mk("今天到期", Some(d(0)), None);
        let m_yesterday = mk("昨天到期", Some(d(-1)), Some("P3"));
        let m_tomorrow = mk("明天到期", Some(d(1)), Some("  P3  "));
        let m_undated = mk("未定档", None, None);
        let m_done_null = mk("达成但未定档", None, Some("P1"));
        milestones::set_done(&ctx, &m_done_null, true).unwrap();
        // 同 target 不同 phase：判定必须一致（正交）
        let m_yesterday_p1 = mk("昨天到期 P1", Some(d(-1)), Some("P1"));

        let mac = pano_macro(&ctx).unwrap();
        let state = |id: &str| -> String {
            mac.lanes
                .iter()
                .flat_map(|l| l.milestones.iter())
                .find(|m| m.id == id)
                .unwrap()
                .state
                .clone()
        };
        assert_eq!(state(&m_today), "planned"); // target = 今天且未完成 = 计划中
        assert_eq!(state(&m_yesterday), "overdue"); // 逾期从次日开始
        assert_eq!(state(&m_tomorrow), "planned");
        assert_eq!(state(&m_undated), "undated");
        assert_eq!(state(&m_done_null), "done"); // done 优先于 undated（位置落未定档槽、状态仍已达成）
        assert_eq!(state(&m_yesterday_p1), state(&m_yesterday), "phase 不改变 state（正交）");

        // phase 直出（trim 落库）与 done 元数据
        let find = |id: &str| {
            mac.lanes
                .iter()
                .flat_map(|l| l.milestones.iter())
                .find(|m| m.id == id)
                .unwrap()
                .clone()
        };
        assert_eq!(find(&m_tomorrow).phase.as_deref(), Some("P3"));
        assert_eq!(find(&m_undated).phase, None);
        assert!(find(&m_done_null).done);
        assert!(find(&m_done_null).done_date.is_some());
        assert!(find(&m_yesterday).target.is_some(), "定档节点的 target 原值直出");
    }

    /// 宏观窗口（默认 12 月档）：from = 本月首日 − 2 月、to = +11 月的月末
    #[test]
    fn pano_macro_default_window_is_twelve_months() {
        use chrono::Datelike;
        let conn = crate::db::test_conn();
        let mac = pano_macro(&crate::db::context(&conn)).unwrap();

        let today = crate::db::business_now().date();
        let (fy, fm) = shift_month(today.year(), today.month(), -2);
        let expect_from = chrono::NaiveDate::from_ymd_opt(fy, fm, 1).unwrap();
        let (ty, tm) = shift_month(fy, fm, 12);
        let expect_to = chrono::NaiveDate::from_ymd_opt(ty, tm, 1).unwrap()
            - chrono::Duration::days(1);

        assert_eq!(mac.from, expect_from.to_string());
        assert_eq!(mac.to, expect_to.to_string());
        assert_eq!(expect_from.day(), 1, "窗口首 = 月初（含 2 个月历史窗）");
        assert_eq!(
            (expect_to + chrono::Duration::days(1)).day(),
            1,
            "窗口末 = 月末"
        );
        assert_eq!(
            shift_month(expect_from.year(), expect_from.month(), 11),
            shift_month(expect_to.year(), expect_to.month(), 0),
            "窗口 = 12 个月（首月 +11 = 末月）"
        );
    }
}
