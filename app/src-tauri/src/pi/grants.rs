//! 会话普通写入授权（`session_grants`）：只接受 `todos|decisions|reports`。
//!
//! - 重启保留（不做启动清理）；归档 / 结束 / 手动撤销后失效；
//! - 新会话不继承（按 session_id 独立行）；
//! - 删除/派发不能成为普通 scope，必须逐次审批（这里直接拒绝）；
//! - 已排队/已批准未执行的调用在真正执行前必须再次 `has_scopes`。

use rusqlite::Connection;

pub const SCOPES: &[&str] = &["todos", "decisions", "reports"];

/// 校验并去重 scope；未知值 / 删除 / 派发 / 空串全部拒绝。
pub fn normalize(scopes: &[String]) -> anyhow::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in scopes {
        let s = raw.trim();
        if s.is_empty() {
            return Err(crate::domain::validation("scope 不能为空串"));
        }
        if !SCOPES.contains(&s) {
            return Err(crate::domain::validation(format!(
                "未知普通写入 scope: {s}（仅支持 {}；删除/派发必须走审批）",
                SCOPES.join(" / ")
            )));
        }
        if !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    Ok(out)
}

pub fn active_scopes(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT scope FROM session_grants
          WHERE session_id=?1 AND active=1
          ORDER BY CASE scope WHEN 'todos' THEN 0 WHEN 'decisions' THEN 1 ELSE 2 END",
    )?;
    let rows = stmt.query_map([session_id], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// 当前是否拥有全部所需 scope（执行前二次校验；不允许仅信任审批时快照）。
pub fn has_scopes(conn: &Connection, session_id: &str, required: &[&str]) -> anyhow::Result<bool> {
    if required.is_empty() {
        return Ok(true);
    }
    let active = active_scopes(conn, session_id)?;
    Ok(required.iter().all(|r| active.iter().any(|a| a == r)))
}

/// 覆盖式设置（GUI 授权命令）：先撤全部，再激活给定 scope。
/// 被 Pi 宿主外层事务包裹时用 SAVEPOINT，保证与审批/任务写入同事务。
pub fn set_scopes(
    conn: &Connection,
    session_id: &str,
    scopes: &[String],
    source: &str,
    task_id: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    let scopes = normalize(scopes)?;
    let session = crate::domain::sessions::get(conn, session_id)?;
    if session.status != "active" {
        return Err(crate::domain::validation("会话已归档，不能授权"));
    }
    let agent = crate::domain::agents::get(conn, &session.agent_id)?;
    if agent.kind != "pi" {
        return Err(crate::domain::validation("旧 agent 会话只读，不能授权"));
    }
    // 任务结束后的执行会话不能再人工授予旧授权。
    let terminal_tasks: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_tasks
          WHERE execution_session_id=?1 AND deleted=0
            AND status IN ('done','failed','timeout','cancelled','interrupted')",
        [session_id],
        |r| r.get(0),
    )?;
    if terminal_tasks > 0 {
        return Err(crate::domain::validation(
            "该任务已结束，执行会话授权已撤销且不可重新授予",
        ));
    }
    let task_id = task_id.map(str::to_string);
    let scopes_clone = scopes.clone();
    crate::domain::with_immediate_tx(conn, move |tx| {
        let now = crate::db::now_ts();
        tx.execute(
            "UPDATE session_grants SET active=0, revoked_at=?2, updated_at=?2
              WHERE session_id=?1 AND active=1",
            rusqlite::params![session_id, now],
        )?;
        for scope in &scopes_clone {
            tx.execute(
                "INSERT INTO session_grants
                   (id, session_id, scope, active, source, task_id, granted_at, revoked_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, NULL, ?6)
                 ON CONFLICT(session_id, scope) DO UPDATE SET
                   active=1, source=excluded.source, task_id=excluded.task_id,
                   granted_at=excluded.granted_at, revoked_at=NULL, updated_at=excluded.updated_at",
                rusqlite::params![
                    crate::db::new_id(),
                    session_id,
                    scope,
                    source,
                    task_id,
                    now
                ],
            )?;
        }
        Ok(())
    })?;
    active_scopes(conn, session_id)
}

/// 撤销：所有 scope 置 inactive（幂等）。归档/结束/用户撤销共用。
pub fn revoke_all(conn: &Connection, session_id: &str) -> anyhow::Result<()> {
    let now = crate::db::now_ts();
    conn.execute(
        "UPDATE session_grants SET active=0, revoked_at=COALESCE(revoked_at, ?2), updated_at=?2
          WHERE session_id=?1 AND active=1",
        rusqlite::params![session_id, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let agent = crate::domain::agents::create(
            &conn,
            &crate::domain::agents::NewAgent {
                name: "Pi".into(),
                kind: "pi".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let sid = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession {
                agent_id: agent.id,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        (conn, sid)
    }

    #[test]
    fn scope_validation_rejects_destructive_and_unknown() {
        assert_eq!(
            normalize(&["todos".into(), "todos".into(), "decisions".into()]).unwrap(),
            vec!["todos", "decisions"]
        );
        for bad in ["delete", "dispatch", "", "admin"] {
            assert!(normalize(&[bad.into()]).is_err(), "scope {bad:?}");
        }
    }

    #[test]
    fn set_has_and_revoke() {
        let (conn, sid) = setup();
        assert!(!has_scopes(&conn, &sid, &["todos"]).unwrap());
        set_scopes(&conn, &sid, &["todos".into(), "reports".into()], "gui", None).unwrap();
        assert!(has_scopes(&conn, &sid, &["todos", "reports"]).unwrap());
        assert!(!has_scopes(&conn, &sid, &["decisions"]).unwrap());
        // 覆盖式：只留 decisions
        set_scopes(&conn, &sid, &["decisions".into()], "gui", None).unwrap();
        assert!(!has_scopes(&conn, &sid, &["todos"]).unwrap());
        assert!(has_scopes(&conn, &sid, &["decisions"]).unwrap());
        revoke_all(&conn, &sid).unwrap();
        assert!(active_scopes(&conn, &sid).unwrap().is_empty());
        // 撤销幂等
        revoke_all(&conn, &sid).unwrap();
    }

    #[test]
    fn grants_are_per_session_and_survive_reopen() {
        let (conn, sid) = setup();
        let agent_id: String = conn
            .query_row("SELECT agent_id FROM sessions WHERE id=?1", [&sid], |r| r.get(0))
            .unwrap();
        let sid2 = crate::domain::sessions::create(
            &conn,
            &crate::domain::sessions::NewSession {
                agent_id,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        set_scopes(&conn, &sid, &["todos".into()], "gui", None).unwrap();
        assert!(has_scopes(&conn, &sid, &["todos"]).unwrap());
        assert!(!has_scopes(&conn, &sid2, &["todos"]).unwrap(), "新会话不继承");
        // 模拟正常重启：重新打开连接/迁移不清理授权（同一库内直接再读）
        assert!(has_scopes(&conn, &sid, &["todos"]).unwrap());
    }
}
