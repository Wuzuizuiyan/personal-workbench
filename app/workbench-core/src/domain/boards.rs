//! 板块：CRUD、归档、排序；进度 = manual 优先，否则按板块下待办完成率实时计算。

use super::model::{Board, BoardOpenCount, BoardWithProgress};
use crate::db;
use rusqlite::Connection;

fn row_to_board(r: &rusqlite::Row) -> rusqlite::Result<Board> {
    Ok(Board {
        id: r.get("id")?,
        name: r.get("name")?,
        color: r.get("color")?,
        sort_order: r.get("sort_order")?,
        manual_progress: r.get("manual_progress")?,
        archived: r.get::<_, i64>("archived")? != 0,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn list(conn: &Connection, include_archived: bool) -> anyhow::Result<Vec<Board>> {
    let sql = if include_archived {
        "SELECT * FROM boards WHERE deleted=0 ORDER BY sort_order, created_at, id"
    } else {
        "SELECT * FROM boards WHERE deleted=0 AND archived=0 ORDER BY sort_order, created_at, id"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], row_to_board)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Board> {
    conn.query_row(
        "SELECT * FROM boards WHERE id=?1 AND deleted=0",
        [id],
        row_to_board,
    )
    .map_err(super::map_no_rows)
}

pub fn create(conn: &db::Context<'_>, name: &str, color: &str) -> anyhow::Result<Board> {
    conn.write(|conn| {
        let name = name.trim();
        if name.is_empty() {
            return Err(super::validation("板块名称不能为空"));
        }
        if !is_valid_color(color) {
            return Err(super::validation(format!("无效颜色: {color}（期望 #rrggbb）")));
        }
        let id = db::new_id();
        let now = conn.now_ts();
        let next_order: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM boards WHERE deleted=0",
            [],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO boards (id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            rusqlite::params![id, name, color, next_order, now],
        )?;
        get(conn, &id)
    })
}

fn is_valid_color(c: &str) -> bool {
    c.len() == 7
        && c.starts_with('#')
        && c[1..].chars().all(|ch| ch.is_ascii_hexdigit())
}

/// 桌面以渲染时快照提交，比较和嵌套的领域修改共用同一写锁。
pub fn edit_checked<T>(
    conn: &db::Context<'_>,
    id: &str,
    expected: &Board,
    edit: impl FnOnce(&db::Context<'_>, &str) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    conn.write(|tx| {
        if &get(tx, id)? != expected {
            return Err(super::validation("板块已被更新，请刷新后核对"));
        }
        edit(tx, id)
    })
}

pub fn update(
    conn: &db::Context<'_>,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
) -> anyhow::Result<Board> {
    conn.write(|conn| {
        let b = get(conn, id)?;
        let new_name = name.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(&b.name);
        let new_color = color.unwrap_or(&b.color);
        if !is_valid_color(new_color) {
            return Err(super::validation(format!("无效颜色: {new_color}")));
        }
        conn.execute(
            "UPDATE boards SET name=?2, color=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, new_name, new_color, conn.now_ts()],
        )?;
        get(conn, id)
    })
}

pub fn set_archived(conn: &db::Context<'_>, id: &str, archived: bool) -> anyhow::Result<Board> {
    conn.write(|conn| {
        get(conn, id)?;
        conn.execute(
            "UPDATE boards SET archived=?2, updated_at=?3 WHERE id=?1",
            rusqlite::params![id, archived as i64, conn.now_ts()],
        )?;
        get(conn, id)
    })
}

/// 手动校准进度：Some(0-100) 设置；None 恢复自动
pub fn set_manual_progress(conn: &db::Context<'_>, id: &str, pct: Option<i64>) -> anyhow::Result<Board> {
    conn.write(|conn| {
        get(conn, id)?;
        if let Some(p) = pct {
            if !(0..=100).contains(&p) {
                return Err(super::validation("进度必须在 0-100 之间"));
            }
        }
        conn.execute(
            "UPDATE boards SET manual_progress=?2, updated_at=?3 WHERE id=?1",
            rusqlite::params![id, pct, conn.now_ts()],
        )?;
        get(conn, id)
    })
}

pub fn reorder(conn: &db::Context<'_>, ids: &[String]) -> anyhow::Result<()> {
    reorder_checked(conn, ids, None)
}

pub fn reorder_checked(
    conn: &db::Context<'_>, ids: &[String], expected: Option<&[Board]>,
) -> anyhow::Result<()> {
    conn.write(|tx| {
        let current = list(tx, true)?;
        let mut remaining: std::collections::HashSet<_> = current.iter().map(|b| &b.id).collect();
        if expected.is_some_and(|old| old != current)
            || current.len() != ids.len() || !ids.iter().all(|id| remaining.remove(id))
        {
            return Err(super::validation("板块列表或顺序已变化，请刷新后重排"));
        }
        let now = tx.now_ts();
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE boards SET sort_order=?2, updated_at=?3
                 WHERE id=?1 AND deleted=0 AND sort_order<>?2",
                rusqlite::params![id, i as i64, now],
            )?;
        }
        Ok(())
    })
}

/// 软删除：板块下有未删除待办/里程碑/随手记/待决定时拒绝（先归档或处理）
pub fn delete(conn: &db::Context<'_>, id: &str) -> anyhow::Result<()> {
    conn.write(|conn| {
        get(conn, id)?;
        let todos: i64 = conn.query_row(
            "SELECT COUNT(*) FROM todos WHERE board_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let milestones: i64 = conn.query_row(
            "SELECT COUNT(*) FROM milestones WHERE board_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let notes: i64 = conn.query_row(
            "SELECT COUNT(*) FROM quick_notes WHERE board_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        let decisions: i64 = conn.query_row(
            "SELECT COUNT(*) FROM decisions WHERE board_id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )?;
        if todos > 0 || milestones > 0 || notes > 0 || decisions > 0 {
            return Err(super::validation(format!(
                "板块下还有 {todos} 条待办、{milestones} 个里程碑、{notes} 条随手记、{decisions} 项待决定，请先归档而不是删除"
            )));
        }
        super::relations::delete_parent(conn, super::relations::Parent::Board, id)?;
        Ok(())
    })
}

/// 板块未完成计数（GUI 新契约 `list_board_open_counts`）：status ∈ todo/doing，
/// **含排期与 backlog**，排除 done/deleted；覆盖**全部未删除板块（含归档）**——
/// 设置页按板块展示未完成数，归档板块不能因列表默认过滤而缺行。无未完成项计 0。
/// board_id 为 NULL 的待办不在任何板块计数内（契约只返回板块行）。
pub fn list_open_counts(conn: &Connection) -> anyhow::Result<Vec<BoardOpenCount>> {
    let boards = list(conn, true)?;
    let mut stmt = conn.prepare(
        "SELECT board_id, COUNT(*) FROM todos
          WHERE deleted=0 AND status IN ('todo','doing') AND board_id IS NOT NULL
          GROUP BY board_id",
    )?;
    let counts: std::collections::HashMap<String, i64> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(boards
        .into_iter()
        .map(|b| BoardOpenCount {
            count: counts.get(&b.id).copied().unwrap_or(0),
            board_id: b.id,
        })
        .collect())
}

/// 实时进度：manual 非空优先；否则 完成/全部 待办（含 backlog）
pub fn progress(conn: &Connection, board: &Board) -> anyhow::Result<BoardWithProgress> {
    if let Some(p) = board.manual_progress {
        return Ok(BoardWithProgress {
            board: board.clone(),
            pct: p,
            manual: true,
        });
    }
    let (done, total): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(done),0), COUNT(*) FROM todos WHERE board_id=?1 AND deleted=0",
        [&board.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let pct = if total > 0 { done * 100 / total } else { 0 };
    Ok(BoardWithProgress {
        board: board.clone(),
        pct,
        manual: false,
    })
}

/// 实时进度列表：manual 非空优先；否则按板块下待办完成率（含 backlog）。
/// 一次 GROUP BY 聚合取回全部板块统计 + 内存合并，替代每板块一条查询的 N+1。
pub fn list_with_progress(conn: &Connection) -> anyhow::Result<Vec<BoardWithProgress>> {
    let boards = list(conn, false)?;
    let mut stmt = conn.prepare(
        "SELECT board_id, COALESCE(SUM(done),0), COUNT(*) FROM todos
         WHERE deleted=0 AND board_id IS NOT NULL GROUP BY board_id",
    )?;
    let stats: std::collections::HashMap<String, (i64, i64)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<Result<_, _>>()?;
    Ok(boards
        .iter()
        .map(|b| {
            if let Some(p) = b.manual_progress {
                return BoardWithProgress { board: b.clone(), pct: p, manual: true };
            }
            let (done, total) = stats.get(&b.id).copied().unwrap_or((0, 0));
            let pct = if total > 0 { done * 100 / total } else { 0 };
            BoardWithProgress { board: b.clone(), pct, manual: false }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        crate::db::test_conn()
    }

    #[test]
    fn snapshots_reject_stale_edits_and_partial_reorders_even_in_one_second() {
        let c = setup();
        let ctx = crate::db::context(&c);
        let first = create(&ctx, "一", "#123456").unwrap();
        let second = create(&ctx, "二", "#123456").unwrap();
        let mut stale = list(&c, true).unwrap();
        let renamed = edit_checked(&ctx, &first.id, &first, |tx, id| {
            update(tx, id, Some("改名"), None)
        }).unwrap();
        stale[0].updated_at = renamed.updated_at.clone();
        assert!(edit_checked(&ctx, &first.id, &stale[0], |tx, id| {
            update(tx, id, Some("覆盖"), None)
        }).is_err());
        let progress = set_manual_progress(&ctx, &first.id, Some(52)).unwrap();
        let old = Board { updated_at: progress.updated_at.clone(), ..renamed };
        assert!(edit_checked(&ctx, &first.id, &old, |tx, id| set_manual_progress(tx, id, None)).is_err());
        assert_eq!(get(&c, &first.id).unwrap(), progress);
        let snapshot = list(&c, true).unwrap();
        let ids = [second.id.clone(), first.id.clone()];
        assert!(reorder_checked(&ctx, &ids, Some(&stale)).is_err());
        assert!(reorder_checked(&ctx, &ids[..1], Some(&snapshot)).is_err());
        assert!(reorder_checked(&ctx, &[first.id.clone(), first.id], Some(&snapshot)).is_err());
        assert_eq!(list(&c, true).unwrap(), snapshot);
        reorder_checked(&ctx, &ids, Some(&snapshot)).unwrap();
        assert!(reorder_checked(&ctx, &ids, Some(&snapshot)).is_err());
        assert_eq!(list(&c, true).unwrap()[0].id, second.id);
    }

    #[test]
    fn crud_and_validation() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = create(&ctx, "程序", "#5b8def").unwrap();
        assert_eq!(b.sort_order, 0);
        assert!(create(&ctx, "  ", "#fff").is_err());
        assert!(create(&ctx, "x", "red").is_err());
        let b2 = update(&ctx, &b.id, Some("程序组"), None).unwrap();
        assert_eq!(b2.name, "程序组");
        assert!(set_manual_progress(&ctx, &b.id, Some(101)).is_err());
        assert!(set_manual_progress(&ctx, &b.id, Some(60)).is_ok());
        assert!(set_manual_progress(&ctx, &b.id, None).is_ok());
    }

    #[test]
    fn progress_manual_priority() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = create(&ctx, "程序", "#5b8def").unwrap();
        // 无待办 → 0%
        assert_eq!(progress(&conn, &b).unwrap().pct, 0);
        // 手动优先
        let b = set_manual_progress(&ctx, &b.id, Some(60)).unwrap();
        let p = progress(&conn, &b).unwrap();
        assert!(p.manual && p.pct == 60);
    }

    #[test]
    fn open_counts_include_todo_doing_scheduled_and_backlog() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = create(&ctx, "程序", "#5b8def").unwrap();
        let other = create(&ctx, "美术", "#e8833a").unwrap();
        let mk = |board_id: &str, title: &str| {
            crate::domain::todos::create(
                &ctx,
                &crate::domain::todos::NewTodo {
                    title: title.into(),
                    board_id: Some(board_id.into()),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        // 排期 todo + backlog todo + doing backlog：均计入
        let scheduled = mk(&b.id, "排期 todo");
        crate::domain::todos::schedule(&ctx, &scheduled.id, Some("2026-10-21")).unwrap();
        mk(&b.id, "backlog todo");
        let doing = mk(&b.id, "doing");
        crate::domain::todos::set_status(&ctx, &doing.id, "doing").unwrap();
        // done / 软删 不计入
        let done = mk(&b.id, "done");
        crate::domain::todos::set_done(&ctx, &done.id, true, None).unwrap();
        let deleted = mk(&b.id, "deleted");
        crate::domain::todos::delete(&ctx, &deleted.id).unwrap();
        // 无未完成项的板块回 0
        let _empty = other.id.clone();
        // 归档板块仍必须出现在设置页计数里（只是列表默认过滤）
        let archived = create(&ctx, "归档", "#888888").unwrap();
        mk(&archived.id, "归档板块内的未完成");
        set_archived(&ctx, &archived.id, true).unwrap();

        let counts = list_open_counts(&conn).unwrap();
        assert_eq!(counts.len(), 3, "全部未删除板块（含归档、含 0 计数）: {counts:?}");
        let get = |id: &str| counts.iter().find(|c| c.board_id == id).map(|c| c.count);
        assert_eq!(get(&b.id), Some(3));
        assert_eq!(get(&other.id), Some(0));
        assert_eq!(get(&archived.id), Some(1), "归档板块未完成数仍计数: {counts:?}");
        // 与状态联动：doing → done 后计数减一
        crate::domain::todos::set_status(&ctx, &doing.id, "done").unwrap();
        let counts = list_open_counts(&conn).unwrap();
        assert_eq!(counts.iter().find(|c| c.board_id == b.id).unwrap().count, 2);
    }

    #[test]
    fn delete_blocked_by_todos() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = create(&ctx, "程序", "#5b8def").unwrap();
        crate::domain::todos::create(
            &ctx,
            &crate::domain::todos::NewTodo {
                title: "t".into(),
                board_id: Some(b.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(delete(&ctx, &b.id).is_err());
    }

    #[test]
    fn delete_blocked_by_notes_and_decisions() {
        let conn = setup();
        let ctx = crate::db::context(&conn);
        let b = create(&ctx, "美术", "#e8833a").unwrap();
        // 随手记：时间流模式仍可见，但分组模式下悬空引用会整组消失（B1）
        let n = crate::domain::quick_notes::create(&ctx, "2026-10-10", "像素还是手绘？", Some(&b.id)).unwrap();
        assert!(delete(&ctx, &b.id).is_err());
        crate::domain::quick_notes::delete(&ctx, &n.id).unwrap();
        // 待决定：同守卫语义
        let d = crate::domain::decisions::create(
            &ctx,
            &crate::domain::decisions::NewDecision {
                title: "风格了断".into(),
                board_id: Some(b.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(delete(&ctx, &b.id).is_err());
        crate::domain::decisions::drop_decision(&ctx, &d.id, "先搁置").unwrap();
        // dropped 仍留痕计数 → 依然拒绝（与 todos/milestones 软删语义一致：deleted=0 且不限状态）
        assert!(delete(&ctx, &b.id).is_err());
        assert_eq!(list(&conn, true).unwrap().len(), 1); // 板块未被误删
    }
}
