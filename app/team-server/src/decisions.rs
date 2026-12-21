//! An ordinary decision is only a shared document. The project owner can
//! deliberately apply one public version to selected acceptance criteria.
use super::*;
use db::Identity;
use projects::{object, rows, text, version, Change};
use rusqlite::OptionalExtension;
use std::collections::HashSet;

pub fn list(c: &Connection, me: &Identity) -> Api<Vec<V>> {
    let mut actions = rows(
        c,
        "SELECT a.id,a.project_id,a.project_title,a.project_version,
        a.material_id,a.material_version,m.title AS material_title,a.actor_id,a.actor_name,
        a.at,a.stage_json AS stage,a.tasks_json AS tasks
        FROM decision_actions a JOIN material_versions m
        ON a.material_id=m.material_id AND a.material_version=m.version
        WHERE ?1 IS NULL OR a.project_id=?1 ORDER BY a.rowid DESC",
        [me.project()],
    )?;
    for row in &mut actions {
        for key in ["stage", "tasks"] {
            if let Some(encoded) = row[key].as_str() {
                row[key] = serde_json::from_str(encoded).map_err(|_| INTERNAL)?;
            }
        }
        row["via"] = json!("member");
    }
    Ok(actions)
}

// Called only inside the same authorized immediate transaction that stores
// the event and the original receipt. No partial updates survive a conflict.
pub fn apply(
    c: &rusqlite::Transaction<'_>,
    me: &Identity,
    b: &V,
    now: &str,
    response: &mut V,
) -> Api<Change> {
    if me.agent.is_some() {
        return Err(DENIED);
    }
    check_fields(
        b,
        &[
            "op",
            "request_id",
            "project_id",
            "project_version",
            "material_id",
            "expected_version",
            "exit_criteria",
            "tasks",
        ],
    )?;
    let project = id(b, "project_id")?;
    let mid = id(b, "material_id")?;
    let p = c
        .query_row(
            "SELECT title,stage,exit_criteria,stage_reason,version FROM projects
        WHERE id=?1 AND owner_id=?2",
            params![project, me.id],
            object,
        )
        .optional()?
        .ok_or(DENIED)?;
    let pv = b["project_version"]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or(INVALID)?;
    if p["version"] != pv {
        return Err(CONFLICT);
    }
    let decision = c
        .query_row(
            "SELECT m.version,v.title,v.flagged FROM materials m
        JOIN material_versions v ON m.id=v.material_id AND m.version=v.version
        WHERE m.project_id=?1 AND m.id=?2 AND m.kind='decision'",
            params![project, mid],
            object,
        )
        .optional()?
        .ok_or(INVALID)?;
    let rev = version(&decision, b)? - 1;
    if decision["flagged"] != 0 {
        return Err(CONFLICT);
    }
    let decision_title = text(&decision, "title", true)?;
    let selected = b["tasks"]
        .as_array()
        .filter(|items| items.len() <= 32)
        .ok_or(INVALID)?;
    let mut tasks = Vec::with_capacity(selected.len());
    let mut seen = HashSet::new();
    for input in selected {
        check_fields(input, &["task_id", "expected_version", "acceptance"])?;
        let tid = id(input, "task_id")?;
        if !seen.insert(tid.clone()) {
            return Err(INVALID);
        }
        let t = c
            .query_row(
                "SELECT title,acceptance,version,assignee_id,status FROM tasks
            WHERE project_id=?1 AND id=?2",
                params![project, tid],
                object,
            )
            .optional()?
            .ok_or(INVALID)?;
        let next = version(&t, input)?;
        if t["status"] == "done" {
            return Err(CONFLICT);
        }
        let after = text(input, "acceptance", true)?;
        if t["acceptance"] == after {
            return Err(INVALID);
        }
        c.execute(
            "UPDATE tasks SET acceptance=?2,version=?3,updated_at=?4 WHERE id=?1",
            params![tid, after, next, now],
        )?;
        tasks.push(
            json!({"task_id":tid,"title":t["title"],"assignee_id":t["assignee_id"],
            "before":t["acceptance"],"after":after,"from_version":t["version"],"to_version":next}),
        );
    }
    let mut updated = pv;
    let stage = if b.get("exit_criteria").is_some() {
        let after = text(b, "exit_criteria", true)?;
        if p["exit_criteria"] == after {
            return Err(INVALID);
        }
        updated = pv.checked_add(1).ok_or(CONFLICT)?;
        let reason = format!("关键决定《{decision_title}》第 {rev} 版");
        c.execute(
            "UPDATE projects SET exit_criteria=?2,stage_reason=?3,version=?4,updated_at=?5
            WHERE id=?1",
            params![project, after, reason, updated, now],
        )?;
        planning::sync_current(c, &project)?;
        Some(json!({"name":p["stage"],"before":p["exit_criteria"],"after":after,
            "previous_reason":p["stage_reason"],"reason":reason,"from_version":pv,"to_version":updated}).to_string())
    } else if tasks.is_empty() {
        return Err(INVALID);
    } else {
        None
    };
    let action = uuid();
    c.execute(
        "INSERT INTO decision_actions(id,project_id,project_title,project_version,material_id,
        material_version,actor_id,actor_name,at,stage_json,tasks_json)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            action,
            project,
            p["title"].as_str(),
            pv,
            mid,
            rev,
            me.id,
            me.name,
            now,
            stage,
            json!(tasks).to_string()
        ],
    )?;
    response["action_id"] = json!(action);
    response["material_id"] = json!(mid);
    response["material_version"] = json!(rev);
    let scope = match (stage.is_some(), tasks.len()) {
        (true, 0) => "阶段条件".into(),
        (true, n) => format!("阶段条件和 {n} 项任务的验收要求"),
        (false, n) => format!("{n} 项任务的验收要求"),
    };
    Ok(Change {
        project,
        task: None,
        version: updated,
        summary: format!("落实决定《{decision_title}》第 {rev} 版 · 更新{scope}"),
    })
}
