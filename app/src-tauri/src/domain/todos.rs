//! Desktop compatibility for legacy assignments. Task rules live in workbench-core.
use super::model::Todo;
use crate::db;
use rusqlite::Connection;
pub use workbench_core::domain::todos::*;

/// 指派/清除待办的协作 agent（看板卡片指派入口，§7）。
/// agent_id=Some：校验存在且 enabled=1（停用 agent 拒绝新指派）；None：清除指派。
/// assigned_agent_id 不属于 done/status 双写点纪律的受管列（D7 只管 done/done_at/status）。
pub fn assign_agent(conn: &Connection, id: &str, agent_id: Option<&str>) -> anyhow::Result<Todo> {
    get(conn, id)?;
    if let Some(aid) = agent_id {
        let a = super::agents::get(conn, aid)?;
        if !a.enabled {
            return Err(super::validation(format!(
                "agent「{}」已停用，不能指派（可在 agent 视图重新启用）",
                a.name
            )));
        }
    }
    conn.execute(
        "UPDATE todos SET assigned_agent_id=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, agent_id, db::now_ts()],
    )?;
    get(conn, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let b = crate::domain::boards::create(&crate::db::context(&conn), "程序", "#5b8def").unwrap();
        (conn, b.id)
    }

    /// assign_agent：指派/清除 + 存在性与 enabled 校验；assigned_agent_id 不受 status 联动
    #[test]
    fn assign_agent_lifecycle() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let disabled = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent {
                name: "Off".into(),
                kind: "cli".into(),
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        let t = create(&ctx, &NewTodo { title: "任务".into(), ..Default::default() }).unwrap();
        assert!(t.assigned_agent_id.is_none());
        // 指派成功 + 状态切换不影响指派列
        let t = assign_agent(&conn, &t.id, Some(&agent.id)).unwrap();
        assert_eq!(t.assigned_agent_id.as_deref(), Some(agent.id.as_str()));
        let t = set_status(&ctx, &t.id, "doing").unwrap();
        assert_eq!(t.assigned_agent_id.as_deref(), Some(agent.id.as_str()));
        // 不存在的 agent / 停用 agent 拒绝，且拒绝后不产生写入
        assert!(assign_agent(&conn, &t.id, Some("no-such")).is_err());
        assert!(assign_agent(&conn, &t.id, Some(&disabled.id)).is_err());
        assert_eq!(
            get(&conn, &t.id).unwrap().assigned_agent_id.as_deref(),
            Some(agent.id.as_str())
        );
        // 清除指派
        let t = assign_agent(&conn, &t.id, None).unwrap();
        assert!(t.assigned_agent_id.is_none());
        // 不存在的待办报错
        assert!(assign_agent(&conn, "no-such", Some(&agent.id)).is_err());
    }

    /// V5 S7：析出指针写入侧——create 带 session_id 回填、普通新建恒 NULL、
    /// 会话不存在友好报错；list_by_session 按析出先后反查。
    #[test]
    fn session_pointer_written_and_queryable() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;

        // 析出通道一/二共用同一张指针：create 带 session_id 即回填
        let t1 = create(
            &ctx,
            &NewTodo { title: "析出一".into(), board_id: Some(bid.clone()), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        assert_eq!(t1.session_id.as_deref(), Some(sid.as_str()));
        let t2 = create(
            &ctx,
            &NewTodo { title: "析出二".into(), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        // 普通待办（GUI 直接新建 / 旧行为）恒 NULL
        let plain = create(&ctx, &NewTodo { title: "普通".into(), ..Default::default() }).unwrap();
        assert!(plain.session_id.is_none());

        // 反查「待办出自哪次会话」：两行按析出先后序（idx_todos_session）
        let ids: Vec<String> = list_by_session(&conn, &sid).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![t1.id.clone(), t2.id.clone()]);
        // 无析出的会话为空；软删的待办不再反查
        let agent2 = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Other".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid2 = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent2.id, ..Default::default() },
        )
        .unwrap()
        .id;
        assert!(list_by_session(&conn, &sid2).unwrap().is_empty());
        delete(&ctx, &t1.id).unwrap();
        let ids: Vec<String> = list_by_session(&conn, &sid).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![t2.id.clone()]);

        // 不存在的会话：友好报错（先于外键约束）
        let e = create(
            &ctx,
            &NewTodo { title: "x".into(), session_id: Some("no-such".into()), ..Default::default() },
        )
        .unwrap_err();
        assert!(!e.to_string().is_empty());
    }

    /// G5：session_id 组合过滤——与区间 / 无区间两分支同型组合（与 board_id/project_id 同型），
    /// 不过滤时行为不变；不存在的会话 id 命中空集（与 project_id='no-such' 同口径）
    #[test]
    fn session_filter_composes_in_list_queries() {
        let (conn, _) = setup();
        let ctx = crate::db::context(&conn);
        let agent = crate::domain::agents::create_legacy_for_test(
            &conn,
            &crate::domain::agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession { agent_id: agent.id, ..Default::default() },
        )
        .unwrap()
        .id;
        let scheduled = create(
            &ctx,
            &NewTodo { title: "会话内排期".into(), start_date: Some("2026-10-20".into()), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        let backlog = create(
            &ctx,
            &NewTodo { title: "会话内 backlog".into(), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        create(
            &ctx,
            &NewTodo { title: "普通排期".into(), start_date: Some("2026-10-20".into()), ..Default::default() },
        )
        .unwrap();

        // 区间分支 + session：排期项命中；带 backlog 时会话 backlog 一并命中（NULL 排最前）
        let r = list_range_ex(&conn, "2026-10-01", "2026-10-31", None, true, None, Some(&sid), None).unwrap();
        assert_eq!(
            r.items.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            vec![backlog.id.clone(), scheduled.id.clone()]
        );
        // 不带 backlog：只剩排期项
        let r2 = list_range_ex(&conn, "2026-10-01", "2026-10-31", None, false, None, Some(&sid), None).unwrap();
        assert_eq!(r2.items.len(), 1);
        assert_eq!(r2.items[0].id, scheduled.id);
        // 无区间分支 + session
        let all = list_all_filtered_ex(&conn, None, None, true, Some(&sid), None).unwrap();
        assert_eq!(all.items.len(), 2);
        // 不带 session 过滤 = 旧行为（3 条全见）
        assert_eq!(list_all_filtered(&conn, None, None, true, None).unwrap().items.len(), 3);
        assert_eq!(list_range(&conn, "2026-10-01", "2026-10-31", None, true, None, None).unwrap().items.len(), 3);
        // 不存在的会话 → 空集（不报错）
        assert!(list_all_filtered_ex(&conn, None, None, true, Some("no-such"), None).unwrap().items.is_empty());
    }
}
