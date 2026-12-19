//! 桌面数据库跨进程变更序号（V8）。唯一事实源是 `change_revision` 表。
//!
//! 递增由 V8 迁移创建的触发器完成，覆盖全部业务表（GUI / MCP / Pi 任一入口写入都会
//! 递增），因此业务代码**不得**手工 `revision+1`。唯一例外是凭据文件变化（不落 DB 密钥，
//! 但其他窗口必须能感知 credential 状态变化），用 `bump()` 显式递增。

use rusqlite::Connection;

/// 当前业务变更序号（integer）。表缺失/未迁移属于安装损坏，显式报错而非回 0。
pub fn current(conn: &Connection) -> anyhow::Result<i64> {
    Ok(conn.query_row(
        "SELECT revision FROM change_revision WHERE id=1",
        [],
        |r| r.get(0),
    )?)
}

/// 凭据/维护等非业务表写入后可靠递增 revision（不保存任何密钥内容）。
pub fn bump(conn: &Connection) -> anyhow::Result<i64> {
    conn.execute(
        "UPDATE change_revision SET revision=revision+1 WHERE id=1",
        [],
    )?;
    current(conn)
}

/// 测试辅助：直接读触发器累计值（与 `current` 同源，仅命名区分语义）。
#[cfg(test)]
pub fn trigger_value(conn: &Connection) -> anyhow::Result<i64> {
    current(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_business_write_increments_revision() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let r0 = current(&conn).unwrap();
        // GUI/domain 写入
        let t = crate::domain::todos::create(
            &ctx,
            &crate::domain::todos::NewTodo {
                title: "rev".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let r1 = current(&conn).unwrap();
        assert!(r1 > r0, "todos 写入必须递增");
        // 更新同样递增（不能只靠 updated_at 秒级）
        crate::domain::todos::update(
            &ctx,
            &t.id,
            &crate::domain::model::TodoPatch {
                title: Some("rev2".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let r2 = current(&conn).unwrap();
        assert!(r2 > r1);
        // Pi 五表也由触发器覆盖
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
        let r3 = current(&conn).unwrap();
        crate::pi::turns::enqueue(&conn, &sid, "x", "chat", None).unwrap();
        let r4 = current(&conn).unwrap();
        assert!(r4 > r3, "pi_turns 写入必须递增");
        crate::pi::grants::set_scopes(&conn, &sid, &["todos".into()], "gui", None).unwrap();
        assert!(current(&conn).unwrap() > r4, "session_grants 写入必须递增");
    }
}
