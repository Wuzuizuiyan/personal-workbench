//! 里程碑：CRUD、达成（写 done_date）。

use super::model::Milestone;
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewMilestone {
    pub board_id: String,
    pub title: String,
    pub target_date: Option<String>,
    /// 阶段 / 期次（V6 可空）：trim 后落库；空串 / 纯空白 = 未分期（NULL）。
    /// serde(default) 兼容 V6 之前的外部位面（缺字段 = 未分期）。
    #[serde(default)]
    pub phase: Option<String>,
}

fn row_to_milestone(r: &rusqlite::Row) -> rusqlite::Result<Milestone> {
    Ok(Milestone {
        id: r.get("id")?,
        board_id: r.get("board_id")?,
        title: r.get("title")?,
        done: r.get::<_, i64>("done")? != 0,
        done_date: r.get("done_date")?,
        target_date: r.get("target_date")?,
        phase: r.get("phase")?,
        sort_order: r.get("sort_order")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

/// 阶段值归一：trim 后空串归 None（未分期）——与 `target_date` 的「空串 = 清除」同规。
fn norm_phase(p: Option<&str>) -> Option<String> {
    p.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Milestone> {
    conn.query_row(
        "SELECT * FROM milestones WHERE id=?1 AND deleted=0",
        [id],
        row_to_milestone,
    )
    .map_err(super::map_no_rows)
}

pub fn create(conn: &db::Context<'_>, input: &NewMilestone) -> anyhow::Result<Milestone> {
    conn.write(|conn| {
        let title = input.title.trim();
        if title.is_empty() {
            return Err(super::validation("里程碑标题不能为空"));
        }
        super::boards::get(conn, &input.board_id)?;
        if let Some(d) = &input.target_date {
            super::period::parse_date(d)?;
        }
        let phase = norm_phase(input.phase.as_deref());
        let id = db::new_id();
        let now = conn.now_ts();
        conn.execute(
            "INSERT INTO milestones (id, board_id, title, target_date, phase, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            rusqlite::params![id, input.board_id, title, input.target_date, phase, now],
        )?;
        get(conn, &id)
    })
}

pub fn set_done(conn: &db::Context<'_>, id: &str, done: bool) -> anyhow::Result<Milestone> {
    set_done_with_previous(conn, id, done).map(|(_, after)| after)
}

pub fn set_done_with_previous(
    conn: &db::Context<'_>,
    id: &str,
    done: bool,
) -> anyhow::Result<(Milestone, Milestone)> {
    conn.write(|conn| {
        let before = get(conn, id)?;
        let done_date = if done { Some(conn.today()) } else { None };
        conn.execute(
            "UPDATE milestones SET done=?2, done_date=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, done as i64, done_date, conn.now_ts()],
        )?;
        Ok((before, get(conn, id)?))
    })
}

pub fn update(
    conn: &db::Context<'_>,
    id: &str,
    title: Option<&str>,
    target_date: Option<Option<&str>>,
    phase: Option<Option<&str>>,
) -> anyhow::Result<Milestone> {
    conn.write(|conn| {
        let m = get(conn, id)?;
        let new_title = title.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&m.title);
        let new_target = target_date
            .map(|o| o.map(str::to_string).filter(|s| !s.is_empty())) // 空字符串 = 清除
            .unwrap_or(m.target_date.clone());
        if let Some(d) = &new_target {
            super::period::parse_date(d)?;
        }
        // 阶段（V6）：省略 = 不改；空串 / 纯空白 = 清除（归 NULL）；非空值 trim 后落库
        let new_phase = phase.map(norm_phase).unwrap_or_else(|| m.phase.clone());
        conn.execute(
            "UPDATE milestones SET title=?2, target_date=?3, phase=?4, updated_at=?5 WHERE id=?1",
            rusqlite::params![id, new_title, new_target, new_phase, conn.now_ts()],
        )?;
        get(conn, id)
    })
}

pub fn delete(conn: &db::Context<'_>, id: &str) -> anyhow::Result<()> {
    delete_returning(conn, id).map(drop)
}

pub fn delete_returning(conn: &db::Context<'_>, id: &str) -> anyhow::Result<Milestone> {
    conn.write(|conn| {
        let before = get(conn, id)?;
        super::relations::delete_parent(conn, super::relations::Parent::Milestone, id)?;
        Ok(before)
    })
}

/// 撤销删除（C1：删除 toast 内嵌「撤销」入口）：翻回 deleted 位；对未删除行是幂等空操作
pub fn restore(conn: &db::Context<'_>, id: &str) -> anyhow::Result<Milestone> {
    super::relations::restore(conn, super::relations::Restorable::Milestone, id, get)
}

pub fn list(conn: &Connection, board_id: Option<&str>) -> anyhow::Result<Vec<Milestone>> {
    let sql = if board_id.is_some() {
        "SELECT * FROM milestones WHERE deleted=0 AND board_id=?1 ORDER BY done, sort_order, target_date, created_at"
    } else {
        "SELECT * FROM milestones WHERE deleted=0 ORDER BY board_id, done, sort_order, target_date, created_at"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows: Vec<Milestone> = if let Some(bid) = board_id {
        stmt.query_map([bid], row_to_milestone)?
            .collect::<Result<Vec<_>, _>>()?
    } else {
        stmt.query_map([], row_to_milestone)?
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// phase 往返（V6 / S1）：create 带 phase（trim 落库）、纯空白归 NULL（未分期）；
    /// update 省略 = 不改、空串 = 清除、改值生效（trim）；不改变 title / target_date 既有语义
    #[test]
    fn phase_roundtrip_and_sentinels() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let b = crate::domain::boards::create(&ctx, "开发", "#5b8def").unwrap();
        let m1 = create(
            &ctx,
            &NewMilestone {
                board_id: b.id.clone(),
                title: "第一章".into(),
                target_date: Some("2026-11-01".into()),
                phase: Some("  P2  ".into()),
            },
        )
        .unwrap();
        assert_eq!(m1.phase.as_deref(), Some("P2"));
        let m2 = create(
            &ctx,
            &NewMilestone {
                board_id: b.id.clone(),
                title: "第二章".into(),
                target_date: None,
                phase: Some("   ".into()),
            },
        )
        .unwrap();
        assert!(m2.phase.is_none(), "纯空白 phase 应归 NULL（未分期）");
        assert!(m2.target_date.is_none());

        // 省略 = 不改（三个可改字段都省略时保持原值）
        let m1u = update(&ctx, &m1.id, None, None, None).unwrap();
        assert_eq!(m1u.phase.as_deref(), Some("P2"));
        assert_eq!(m1u.target_date.as_deref(), Some("2026-11-01"));
        assert_eq!(m1u.title, "第一章");
        // 改值（trim 落库）
        let m1u = update(&ctx, &m1.id, None, None, Some(Some(" P3 "))).unwrap();
        assert_eq!(m1u.phase.as_deref(), Some("P3"));
        // 空串 = 清除
        let m1u = update(&ctx, &m1.id, None, None, Some(Some(""))).unwrap();
        assert!(m1u.phase.is_none());
        // 再写入后：改标题 / 改期不影响 phase；空串清除 target_date 不影响 phase
        let m1u = update(&ctx, &m1.id, None, None, Some(Some("P4"))).unwrap();
        assert_eq!(m1u.phase.as_deref(), Some("P4"));
        let m1u = update(&ctx, &m1.id, Some("改标题"), Some(Some("2026-12-01")), None).unwrap();
        assert_eq!(m1u.title, "改标题");
        assert_eq!(m1u.target_date.as_deref(), Some("2026-12-01"));
        assert_eq!(m1u.phase.as_deref(), Some("P4"));
        let m1u = update(&ctx, &m1.id, None, Some(Some("")), None).unwrap();
        assert!(m1u.target_date.is_none());
        assert_eq!(m1u.phase.as_deref(), Some("P4"));
        // 落库值以 get 复核（DTO 与表列一致）
        assert_eq!(get(&conn, &m1.id).unwrap().phase.as_deref(), Some("P4"));
    }
}
