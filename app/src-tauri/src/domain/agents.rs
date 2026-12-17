//! agent 名册（agent_roster）：CRUD、启用开关、kind/config_json 校验。
//! 一家 agent 一行 = 一份 config_json = 一个适配器实例；调度跳过 enabled=0。

use super::model::{Agent, AgentPatch};
use crate::db;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// 历史 kind（只读留档）：旧 cli/http/mcp 行保留可查，但**不可再新建/启用**。
pub const KINDS: &[&str] = &["pi", "cli", "http", "mcp"];
/// V8 起新建 agent 只允许 Pi（旧通道退出，禁止改 kind 嫁接）。
pub const NEW_KINDS: &[&str] = &["pi"];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewAgent {
    pub name: String,
    pub kind: String,
    pub config_json: Option<String>,
    pub enabled: Option<bool>,
}

fn row_to_agent(r: &rusqlite::Row) -> rusqlite::Result<Agent> {
    Ok(Agent {
        id: r.get("id")?,
        name: r.get("name")?,
        kind: r.get("kind")?,
        card_json: r.get("card_json")?,
        config_json: r.get("config_json")?,
        enabled: r.get::<_, i64>("enabled")? != 0,
        sort_order: r.get("sort_order")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

fn validate_kind(kind: &str) -> anyhow::Result<()> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(super::validation(format!("无效 kind: {kind}（仅支持 {}）", KINDS.join(" / "))))
    }
}

fn validate_new_kind(kind: &str) -> anyhow::Result<()> {
    validate_kind(kind)?;
    if !NEW_KINDS.contains(&kind) {
        return Err(super::validation(format!(
            "旧 agent 通道已退出，新建只允许 Pi（kind=pi）；收到 {kind}"
        )));
    }
    Ok(())
}

/// config_json 合法性：必须是能解析的 JSON 且顶层为对象（适配器按字段取配置）。
fn validate_config_json(s: &str) -> anyhow::Result<()> {
    match serde_json::from_str::<serde_json::Value>(s) {
        Ok(serde_json::Value::Object(_)) => Ok(()),
        Ok(_) => Err(super::validation("config_json 必须是 JSON 对象")),
        Err(e) => Err(super::validation(format!("config_json 不是合法 JSON：{e}"))),
    }
}

pub fn list(conn: &Connection) -> anyhow::Result<Vec<Agent>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM agent_roster WHERE deleted=0 ORDER BY sort_order, created_at",
    )?;
    let rows = stmt.query_map([], row_to_agent)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<Agent> {
    Ok(conn
        .query_row(
            "SELECT * FROM agent_roster WHERE id=?1 AND deleted=0",
            [id],
            row_to_agent,
        )
        .map_err(super::map_no_rows)?)
}

pub fn create(conn: &Connection, input: &NewAgent) -> anyhow::Result<Agent> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(super::validation("agent 名称不能为空"));
    }
    validate_new_kind(&input.kind)?;
    let config = input.config_json.clone().unwrap_or_else(|| "{}".into());
    validate_config_json(&config)?;
    let id = db::new_id();
    let now = db::now_ts();
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM agent_roster WHERE deleted=0",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO agent_roster (id, name, kind, config_json, enabled, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        rusqlite::params![id, name, input.kind, config, input.enabled.unwrap_or(true) as i64, next_order, now],
    )?;
    get(conn, &id)
}

/// 测试专用：构造历史 kind 行（旧调度器/旧会话回归用；生产无此入口）。
#[cfg(test)]
pub fn create_legacy_for_test(conn: &Connection, input: &NewAgent) -> anyhow::Result<Agent> {
    validate_kind(&input.kind)?;
    let config = input.config_json.clone().unwrap_or_else(|| "{}".into());
    validate_config_json(&config)?;
    let id = db::new_id();
    let now = db::now_ts();
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM agent_roster WHERE deleted=0",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO agent_roster (id, name, kind, config_json, enabled, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        rusqlite::params![id, input.name.trim(), input.kind, config, input.enabled.unwrap_or(true) as i64, next_order, now],
    )?;
    get(conn, &id)
}

pub fn update(conn: &Connection, id: &str, patch: &AgentPatch) -> anyhow::Result<Agent> {
    let a = get(conn, id)?;
    let name = patch.name.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&a.name);
    // V8：禁止改 kind 嫁接（旧 agent 不能借改 kind 重新执行；Pi 也不能伪装旧通道）。
    if let Some(kind) = patch.kind.as_deref() {
        if kind != a.kind {
            return Err(super::validation(
                "禁止修改 agent kind（旧通道已退出；需要 Pi 请新建 agent，旧行只读留档）",
            ));
        }
    }
    let kind = a.kind.as_str();
    validate_kind(kind)?;
    let config_json = patch.config_json.as_deref().unwrap_or(&a.config_json);
    validate_config_json(config_json)?;
    // 空字符串统一视为「清除」（与 todos.update 的哨兵约定一致）
    let norm = |o: &Option<Option<String>>| o.clone().map(|v| v.filter(|s| !s.is_empty()));
    let card_json = norm(&patch.card_json).unwrap_or_else(|| a.card_json.clone());
    let enabled = patch.enabled.unwrap_or(a.enabled);
    if enabled && a.kind != "pi" {
        return Err(super::validation("旧 agent 通道已退出，禁止重新启用"));
    }
    let sort_order = patch.sort_order.unwrap_or(a.sort_order);
    conn.execute(
        "UPDATE agent_roster SET name=?2, kind=?3, card_json=?4, config_json=?5, enabled=?6,
            sort_order=?7, updated_at=?8
         WHERE id=?1",
        rusqlite::params![id, name, kind, card_json, config_json, enabled as i64, sort_order, db::now_ts()],
    )?;
    get(conn, id)
}

pub fn set_enabled(conn: &Connection, id: &str, enabled: bool) -> anyhow::Result<Agent> {
    let a = get(conn, id)?;
    if enabled && a.kind != "pi" {
        return Err(super::validation("旧 agent 通道已退出，禁止重新启用（历史只读）"));
    }
    conn.execute(
        "UPDATE agent_roster SET enabled=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, enabled as i64, db::now_ts()],
    )?;
    get(conn, id)
}

/// 软删除：行保留（历史任务的外键引用不断），list/get 不再可见。
pub fn delete(conn: &Connection, id: &str) -> anyhow::Result<()> {
    get(conn, id)?;
    conn.execute(
        "UPDATE agent_roster SET deleted=1, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Connection {
        crate::db::test_conn()
    }

    #[test]
    fn crud_and_validation() {
        let conn = setup();
        let a = create(
            &conn,
            &NewAgent { name: "Pi".into(), kind: "pi".into(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(a.kind, "pi");
        assert_eq!(a.config_json, "{}");
        assert!(a.enabled);
        assert_eq!(a.sort_order, 0);
        // 第二个 sort_order 自增；V8 起新建只允许 Pi
        let a2 = create(
            &conn,
            &NewAgent { name: "Other".into(), kind: "pi".into(), enabled: Some(false), ..Default::default() },
        )
        .unwrap();
        assert_eq!(a2.sort_order, 1);
        assert!(!a2.enabled);
        // 名称 / kind / config 校验
        assert!(create(&conn, &NewAgent { name: "  ".into(), kind: "pi".into(), ..Default::default() }).is_err());
        assert!(create(&conn, &NewAgent { name: "x".into(), kind: "wat".into(), ..Default::default() }).is_err());
        assert!(create(&conn, &NewAgent { name: "x".into(), kind: "pi".into(), config_json: Some("not-json".into()), ..Default::default() }).is_err());
        assert!(create(&conn, &NewAgent { name: "x".into(), kind: "pi".into(), config_json: Some("[1,2]".into()), ..Default::default() }).is_err());
        assert!(create(&conn, &NewAgent { name: "x".into(), kind: "pi".into(), config_json: Some("42".into()), ..Default::default() }).is_err());
        // 旧 kind 新建立即拒绝（生产通道退出）
        for kind in ["cli", "http", "mcp"] {
            let err = create(&conn, &NewAgent { name: "旧".into(), kind: kind.into(), ..Default::default() }).unwrap_err();
            assert!(err.to_string().contains("新建只允许 Pi"), "{err}");
        }
        // 更新：改名/config；改 kind 一律拒绝（禁止嫁接）
        let a3 = update(&conn, &a.id, &AgentPatch { name: Some("Pi 助手".into()), config_json: Some(r#"{"role":"业务助理"}"#.into()), ..Default::default() }).unwrap();
        assert_eq!(a3.name, "Pi 助手");
        assert!(update(&conn, &a.id, &AgentPatch { kind: Some("cli".into()), ..Default::default() }).is_err());
        assert!(update(&conn, &a.id, &AgentPatch { config_json: Some("[]".into()), ..Default::default() }).is_err());
        let a4 = get(&conn, &a.id).unwrap();
        assert_eq!(a4.kind, "pi"); // 拒绝后保持原值
        assert_eq!(a4.config_json, r#"{"role":"业务助理"}"#);
        // card_json：设置 + 显式清除（空串哨兵）
        let a5 = update(&conn, &a.id, &AgentPatch { card_json: Some(Some(r#"{"name":"n"}"#.into())), ..Default::default() }).unwrap();
        assert!(a5.card_json.is_some());
        let a6 = update(&conn, &a.id, &AgentPatch { card_json: Some(None), ..Default::default() }).unwrap();
        assert!(a6.card_json.is_none());
        // 启用开关
        let a7 = set_enabled(&conn, &a.id, false).unwrap();
        assert!(!a7.enabled);
        assert!(set_enabled(&conn, &a.id, true).unwrap().enabled);

        // 旧 agent 行（历史留档）：可读、默认停用、禁止重新启用
        let legacy = create_legacy_for_test(
            &conn,
            &NewAgent { name: "Kimi".into(), kind: "cli".into(), enabled: Some(false), ..Default::default() },
        )
        .unwrap();
        assert_eq!(legacy.kind, "cli");
        assert!(!legacy.enabled);
        assert!(set_enabled(&conn, &legacy.id, true).is_err());
        assert!(update(&conn, &legacy.id, &AgentPatch { enabled: Some(true), ..Default::default() }).is_err());
        assert!(update(&conn, &legacy.id, &AgentPatch { kind: Some("pi".into()), ..Default::default() }).is_err());

        // 软删除：get/list 不可见，行保留（deleted=1）
        delete(&conn, &a2.id).unwrap();
        assert!(get(&conn, &a2.id).is_err());
        assert_eq!(list(&conn).unwrap().len(), 2); // a + legacy
        let flag: i64 = conn
            .query_row("SELECT deleted FROM agent_roster WHERE id=?1", [&a2.id], |r| r.get(0))
            .unwrap();
        assert_eq!(flag, 1);
        // 对已删行再删报错
        assert!(delete(&conn, &a2.id).is_err());
    }
}
