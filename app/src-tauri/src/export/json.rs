//! 全量 JSON 导出：全部业务表（含软删除行）→ 单个带时间戳的 JSON 文件。
//! 定位：P2 同步方案落地前最便宜的备份兜底，也是「开放数据格式」定位下的原始数据出口
//! （评审2 产品 #8；Markdown 导出只覆盖报告，todos / decisions / links 等原始数据此前无出口）。

use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// 生产手动 JSON 入口：走 `backup` 的同一一致快照 + maintenance 门闩。
/// 旧 `export_all(conn)` 仅供既有测试/兼容调用；命令层应改接本函数。
pub fn export_all_snapshot(
    db_path: &std::path::Path,
    cancel: Option<&AtomicBool>,
) -> anyhow::Result<PathBuf> {
    crate::backup::export_json(db_path, cancel)
}

/// 导出表清单（固定常量，无用户输入拼接面）：业务表与 settings，含软删除行（不带 deleted=0 过滤）
const TABLES: &[&str] = &[
    "boards",
    "milestones",
    "todos",
    "quick_notes",
    "decisions",
    "decision_followups",
    "projects",
    "link_folders",
    "links",
    "report_sections",
    "settings",
    "plugin_records",
    "plugin_receipts",
    "workspace_items",
    "work_runs",
    "work_run_events",
    "work_run_refs",
];

/// 整表转 JSON 数组（行 = 列名 → 值的对象）；BLOB 列报错（当前 schema 无 BLOB）
fn dump_table(conn: &Connection, table: &str) -> anyhow::Result<serde_json::Value> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table}"))?;
    let cols: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let rows = stmt
        .query_map([], |r| {
            let mut m = serde_json::Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => serde_json::Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => n.into(),
                    rusqlite::types::ValueRef::Real(f) => f.into(),
                    rusqlite::types::ValueRef::Text(t) => {
                        serde_json::Value::String(String::from_utf8_lossy(t).into_owned())
                    }
                    rusqlite::types::ValueRef::Blob(_) => {
                        return Err(rusqlite::Error::FromSqlConversionFailure(
                            i,
                            rusqlite::types::Type::Blob,
                            format!("{table}.{c} 为 BLOB 列，JSON 导出不支持").into(),
                        ));
                    }
                };
                m.insert(c.clone(), v);
            }
            Ok(serde_json::Value::Object(m))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(serde_json::Value::Array(rows))
}

/// 全量导出 → {export_root}/json/workbench-all-{YYYYMMDDHHMMSS}.json，返回文件路径。
/// 软删除行原样导出（deleted=1），往返导入时按 uuid + updated_at 合并即有完整画面（同步预留三件套）。
pub fn export_all(conn: &Connection) -> anyhow::Result<PathBuf> {
    let schema_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let mut tables = serde_json::Map::new();
    for t in TABLES {
        tables.insert((*t).to_string(), dump_table(conn, t)?);
    }
    let payload = serde_json::json!({
        "app": "个人工作台",
        "schema_version": schema_version,
        "exported_at": crate::db::now_ts(),
        "tables": serde_json::Value::Object(tables),
    });
    let dir = super::markdown::export_root(conn).join("json");
    std::fs::create_dir_all(&dir)?;
    // now_ts = "YYYY-MM-DD HH:MM:SS" → "YYYYMMDDHHMMSS"
    let stamp: String = crate::db::now_ts().chars().filter(|c| c.is_ascii_digit()).collect();
    let path = dir.join(format!("workbench-all-{stamp}.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&payload)?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{boards, decisions, links, milestones, projects, quick_notes, report, todos};

    #[test]
    fn export_all_tables_roundtrip() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let dir = tempfile::tempdir().unwrap();
        // 各表造数（boards 含 4 个默认板块）+ 一条软删除待办（导出必须包含已删除行）
        let b = boards::create(&ctx, "程序", "#5b8def").unwrap();
        let t = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "导出用任务".into(),
                board_id: Some(b.id.clone()),
                start_date: Some("2026-10-10".into()),
                ..Default::default()
            },
        )
        .unwrap();
        todos::delete(&ctx, &t.id).unwrap();
        quick_notes::create(&ctx, "2026-10-10", "导出用灵感", Some(&b.id)).unwrap();
        decisions::create(
            &ctx,
            &decisions::NewDecision {
                title: "导出用决定".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let pid = projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        let f = links::create_folder(&ctx, &pid, "参考资料", None).unwrap();
        links::create_link(&ctx, &f.id, "itch.io", "https://itch.io", None).unwrap();
        milestones::create(
            &ctx,
            &milestones::NewMilestone {
                board_id: b.id.clone(),
                title: "导出用里程碑".into(),
                target_date: None,
                ..Default::default()
            },
        )
        .unwrap();
        report::append_section(&ctx, "day", "2026-10-10", "B 层内容", "human").unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('theme', 'dark')",
            [],
        )
        .unwrap();
        // 导出目录指向临时目录（不复用开发机的真实文档目录）
        let dir_str = dir.path().to_string_lossy().to_string();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('export_dir', ?1)",
            [&dir_str],
        )
        .unwrap();

        let path = export_all(&conn).unwrap();
        assert!(path.exists() && path.to_string_lossy().contains("workbench-all-"));
        let text = std::fs::read_to_string(&path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap(); // 往返可读
        let tables = &v["tables"];
        for name in TABLES {
            assert!(tables[name].is_array(), "缺表 {name}");
        }
        // 软删除行原样在册（test_conn 不含默认板块种子，boards 仅手工创建的 1 个）
        assert_eq!(tables["boards"].as_array().unwrap().len(), 1);
        let todos_rows = tables["todos"].as_array().unwrap();
        assert!(todos_rows.iter().any(|r| r["id"] == t.id && r["deleted"] == 1));
        // 行数与库内（含软删）逐表一致
        for name in TABLES {
            let cnt: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {name}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                tables[name].as_array().unwrap().len() as i64,
                cnt,
                "{name} 行数不一致"
            );
        }
        // settings 导出含写入值
        assert!(tables["settings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["key"] == "theme" && r["value"] == "dark"));
    }
}
