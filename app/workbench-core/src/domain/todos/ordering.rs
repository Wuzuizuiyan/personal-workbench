//! The board reorders a visible subset. Compare only membership and order,
//! so unrelated edits to a title or note neither travel over IPC nor block a move.
use crate::{
    db,
    domain::validation,
};
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;

#[derive(serde::Deserialize)]
pub struct TodoPosition {
    pub id: String,
    pub board_id: Option<String>,
    pub project_id: Option<String>,
    pub sort_order: i64,
}

pub fn reorder(
    conn: &db::Context<'_>,
    status: &str,
    board_id: Option<&str>,
    order: &[TodoPosition],
) -> anyhow::Result<()> {
    if !matches!(status, "todo" | "doing" | "done") {
        return Err(validation(format!(
            "非法状态：{status}（仅支持 todo / doing / done）"
        )));
    }
    let mut seen = HashSet::new();
    for item in order {
        if !seen.insert(&item.id) {
            return Err(validation("排序列表存在重复 id"));
        }
        if board_id.is_some() && board_id != item.board_id.as_deref() {
            return Err(validation("排序项与当前板块不一致"));
        }
    }
    conn.write(|tx| {
        let mut check = tx.prepare(
            "SELECT sort_order FROM todos WHERE id=?1 AND status=?2 AND deleted=0
             AND board_id IS ?3 AND project_id IS ?4",
        )?;
        for item in order {
            let existing = check
                .query_row(
                    params![item.id, status, item.board_id, item.project_id],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
            if existing != Some(item.sort_order) {
                return Err(validation("任务归属、状态或顺序已变化，请刷新后重排"));
            }
        }
        let now = conn.now_ts();
        let mut update = tx.prepare("UPDATE todos SET sort_order=?2, updated_at=?3 WHERE id=?1")?;
        for (i, item) in order.iter().enumerate() {
            if item.sort_order != i as i64 {
                update.execute(params![item.id, i as i64, now])?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
impl From<&super::Todo> for TodoPosition {
    fn from(t: &super::Todo) -> Self {
        Self {
            id: t.id.clone(),
            board_id: t.board_id.clone(),
            project_id: t.project_id.clone(),
            sort_order: t.sort_order,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{
        projects,
        todos::{self, NewTodo},
    };

    #[test]
    fn stale_positions_and_changed_projects_leave_the_entire_order_untouched() {
        let c = db::test_conn();
        let ctx = crate::db::context(&c);
        let create = |title: &str| {
            todos::create(
                &ctx,
                &NewTodo {
                    title: title.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let a = create("a");
        let b = create("b");
        let first = [(&b).into(), (&a).into()];
        let second = [(&a).into(), (&b).into()];
        reorder(&ctx, "todo", None, &first).unwrap();
        let before = c.total_changes();
        assert!(reorder(&ctx, "todo", None, &second).is_err());
        assert_eq!(c.total_changes(), before);

        let a = todos::get(&c, &a.id).unwrap();
        let b = todos::get(&c, &b.id).unwrap();
        let next = [(&a).into(), (&b).into()];
        let p = projects::create(&ctx, "moved", "#123456", None).unwrap();
        c.execute(
            "UPDATE todos SET project_id=?1 WHERE id=?2",
            params![p.id, b.id],
        )
        .unwrap();
        let before = c.total_changes();
        assert!(reorder(&ctx, "todo", None, &next).is_err());
        assert_eq!(c.total_changes(), before);
        assert_eq!(todos::get(&c, &a.id).unwrap(), a);
    }

    #[test]
    fn no_op_order_is_read_only_and_concurrent_note_edits_survive() {
        let c = db::test_conn();
        let ctx = crate::db::context(&c);
        let a = todos::create(
            &ctx,
            &NewTodo {
                title: "a".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let b = todos::create(
            &ctx,
            &NewTodo {
                title: "b".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let initial = [(&a).into(), (&b).into()];
        let before = c.total_changes();
        reorder(&ctx, "todo", None, &initial).unwrap();
        assert_eq!(c.total_changes(), before);
        c.execute("UPDATE todos SET note='new' WHERE id=?1", [&a.id])
            .unwrap();
        reorder(&ctx, "todo", None, &[(&b).into(), (&a).into()]).unwrap();
        let after = todos::get(&c, &a.id).unwrap();
        assert_eq!((after.note.as_str(), after.sort_order), ("new", 1));
    }
}
