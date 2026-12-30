//! Shared schedules belong to one project in the team service.
//! All operations run inside the caller's authenticated change transaction.
use super::*;
use db::Identity;
use projects::{one, patch, rows, text, version, Change, PROJECT};
const PHASE: &str = "SELECT id,project_id,title,goal,exit_criteria,start_date,end_date,due_date,version,updated_at FROM phases";
const MILESTONE: &str = "SELECT id,project_id,phase_id,title,owner_id,target_date,acceptance,result,done_at,version,updated_at FROM milestones";

const BOARD: &str = "SELECT id,project_id,name,color,sort_order,manual_progress,version,deleted,created_at,updated_at FROM team_boards";

pub fn attach(c: &Connection, data: &mut V, scope: Option<&str>) -> Api<()> {
    data["boards"] = json!(rows(
        c,
        &format!("{BOARD} WHERE ?1 IS NULL OR project_id=?1 ORDER BY sort_order,rowid"),
        [scope]
    )?);
    data["phases"] = json!(rows(
        c,
        &format!("{PHASE} WHERE ?1 IS NULL OR project_id=?1 ORDER BY start_date IS NULL,start_date,rowid"),
        [scope]
    )?);
    data["milestones"] = json!(rows(
        c,
        &format!("{MILESTONE} WHERE ?1 IS NULL OR project_id=?1 ORDER BY target_date IS NULL,target_date,rowid"),
        [scope]
    )?);
    Ok(())
}

pub fn seed(c: &Connection, project: &str) -> rusqlite::Result<()> {
    let phase = uuid();
    c.execute("INSERT INTO phases(id,project_id,title,goal,exit_criteria,version,updated_at)
        SELECT ?1,id,stage,goal,exit_criteria,1,updated_at FROM projects WHERE id=?2 AND current_phase_id IS NULL",params![phase,project])?;
    c.execute(
        "UPDATE projects SET current_phase_id=?1 WHERE id=?2 AND current_phase_id IS NULL",
        params![phase, project],
    )?;
    Ok(())
}

// Both old project edits and applying a decision can change the current
// criteria. Preserve the rest of the plan and invalidate stale phase forms.
pub fn sync_current(c: &Connection, project: &str) -> Api<()> {
    let count = c.execute(
        "UPDATE phases AS f SET title=p.stage,exit_criteria=p.exit_criteria,
        version=f.version+1,updated_at=p.updated_at FROM projects AS p
        WHERE p.id=?1 AND f.project_id=p.id AND f.id=p.current_phase_id",
        [project],
    )?;
    if count != 1 {
        return Err(CONFLICT);
    }
    Ok(())
}

pub fn dates(n: &mut V, b: &V, keys: &[&str]) -> Api<()> {
    for &key in keys {
        if let Some(value) = b.get(key) {
            if !value.is_null() {
                let s = value.as_str().ok_or(INVALID)?;
                if s.len() != 10
                    || s.starts_with("0000")
                    || chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map_or(true, |d| d.to_string() != s)
                {
                    return Err(INVALID);
                }
            }
            n[key] = value.clone();
        }
    }
    if let [start, end, ..] = keys {
        if let (Some(a), Some(z)) = (n[*start].as_str(), n[*end].as_str()) {
            if a > z {
                return Err(Fault(422, "invalid_range", "计划开始不能晚于预计完成"));
            }
        }
    }
    Ok(())
}

pub fn link(c: &Connection, project: &str, n: &mut V, b: &V, key: &str) -> Api<()> {
    if let Some(v) = b.get(key) {
        if !v.is_null() {
            let sql = match key {
                "board_id" => BOARD,
                "phase_id" => PHASE,
                "milestone_id" => MILESTONE,
                _ => return Err(INVALID),
            };
            let row = one(c, sql, &id(b, key)?)?;
            if row["project_id"] != project || (row["deleted"] == 1 && n[key] != *v) {
                return Err(INVALID);
            }
        }
        n[key] = v.clone();
    }
    Ok(())
}

fn owner(c: &Connection, me: &Identity, project: &str) -> Api<V> {
    let p = one(c, PROJECT, project)?;
    me.check_project(project)?;
    me.scope("manage")?;
    if p["owner_id"] != me.id {
        return Err(DENIED);
    }
    Ok(p)
}

pub fn board(
    c: &Connection,
    me: &Identity,
    b: &V,
    now: &str,
    op: &str,
    out: &mut V,
) -> Api<Change> {
    let new = op == "board_create";
    let delete = op == "board_delete";
    let (key, project, mut n, next) = if new {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "project_id",
                "name",
                "color",
                "sort_order",
                "manual_progress",
            ],
        )?;
        (
            uuid(),
            id(b, "project_id")?,
            json!({"color":"#5263c4","sort_order":0,"manual_progress":null}),
            1,
        )
    } else {
        if delete {
            check_fields(b, &["op", "request_id", "board_id", "expected_version"])?;
        } else {
            check_fields(
                b,
                &[
                    "op",
                    "request_id",
                    "board_id",
                    "expected_version",
                    "name",
                    "color",
                    "sort_order",
                    "manual_progress",
                ],
            )?;
        }
        let key = id(b, "board_id")?;
        let row = one(c, BOARD, &key)?;
        let next = version(&row, b)?;
        if row["deleted"] == 1 {
            return Err(CONFLICT);
        }
        (key, id(&row, "project_id")?, row, next)
    };
    owner(c, me, &project)?;
    let prior = n.clone();
    patch(&mut n, b, &["name"], true)?;
    for field in ["color", "sort_order", "manual_progress"] {
        if let Some(value) = b.get(field) {
            n[field] = value.clone();
        }
    }
    let name = text(&n, "name", true)?;
    let color = n["color"].as_str().ok_or(INVALID)?;
    let order = n["sort_order"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or(INVALID)?;
    let manual = &n["manual_progress"];
    if (!delete && prior == n)
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || color.len() != 7
        || !color.starts_with('#')
        || !color[1..].bytes().all(|b| b.is_ascii_hexdigit())
        || !(manual.is_null() || manual.as_i64().is_some_and(|v| (0..=100).contains(&v)))
    {
        return Err(INVALID);
    }
    c.execute("INSERT INTO team_boards(id,project_id,name,color,sort_order,manual_progress,version,deleted,created_at,updated_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,color=excluded.color,sort_order=excluded.sort_order,
        manual_progress=excluded.manual_progress,version=excluded.version,deleted=excluded.deleted,updated_at=excluded.updated_at",
        params![key,project,name,color,order,manual.as_i64(),next,delete,now])?;
    out["board_id"] = json!(key);
    let action = if delete {
        "删除"
    } else if new {
        "新增"
    } else {
        "更新"
    };
    Ok(Change {
        project,
        task: None,
        version: next,
        summary: format!("{action}板块 {name}"),
    })
}

pub fn phase(
    c: &Connection,
    me: &Identity,
    b: &V,
    now: &str,
    op: &str,
    out: &mut V,
) -> Api<Change> {
    let new = op == "phase_create";
    let (key, project, mut n, next) = if new {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "project_id",
                "title",
                "goal",
                "exit_criteria",
                "start_date",
                "end_date",
                "due_date",
            ],
        )?;
        (uuid(), id(b, "project_id")?, json!({}), 1)
    } else {
        let key = id(b, "phase_id")?;
        let row = one(c, PHASE, &key)?;
        let v = version(&row, b)?;
        (key, id(&row, "project_id")?, row, v)
    };
    let p = owner(c, me, &project)?;
    let current = p["current_phase_id"] == key;
    let activate = op == "phase_activate";
    let reason = if new {
        String::new()
    } else {
        text(b, "reason", true)?
    };
    let action = if activate {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "phase_id",
                "expected_version",
                "project_version",
                "reason",
            ],
        )?;
        if current || b["project_version"] != p["version"] {
            return Err(CONFLICT);
        }
        "切换到"
    } else {
        if !new {
            check_fields(
                b,
                &[
                    "op",
                    "request_id",
                    "phase_id",
                    "expected_version",
                    "reason",
                    "title",
                    "goal",
                    "exit_criteria",
                    "start_date",
                    "end_date",
                    "due_date",
                ],
            )?;
        }
        let old = n.clone();
        patch(&mut n, b, &["title", "goal", "exit_criteria"], true)?;
        dates(&mut n, b, &["start_date", "end_date", "due_date"])?;
        if old == n {
            return Err(INVALID);
        }
        if new {
            "增加"
        } else {
            "更新"
        }
    };
    let title = text(&n, "title", true)?;
    let criteria = text(&n, "exit_criteria", true)?;
    c.execute("INSERT INTO phases(id,project_id,title,goal,exit_criteria,start_date,end_date,due_date,version,updated_at)
      VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
      ON CONFLICT(id) DO UPDATE SET title=excluded.title,goal=excluded.goal,exit_criteria=excluded.exit_criteria,
      start_date=excluded.start_date,end_date=excluded.end_date,due_date=excluded.due_date,version=excluded.version,updated_at=excluded.updated_at",
      params![key,project,title,text(&n,"goal",true)?,criteria,n["start_date"].as_str(),n["end_date"].as_str(),n["due_date"].as_str(),next,now])?;
    if activate || current {
        // A scheduling-only edit must not replace the current stage rationale.
        let stage_reason = if activate || p["stage"] != title || p["exit_criteria"] != criteria {
            reason.as_str()
        } else {
            p["stage_reason"].as_str().ok_or(INVALID)?
        };
        let pv = p["version"]
            .as_i64()
            .and_then(|v| v.checked_add(1))
            .ok_or(CONFLICT)?;
        c.execute("UPDATE projects SET current_phase_id=?2,stage=?3,exit_criteria=?4,stage_reason=?5,version=?6,updated_at=?7 WHERE id=?1",
            params![project,key,title,criteria,stage_reason,pv,now])?;
        out["project_version"] = json!(pv);
    }
    out["phase_id"] = json!(key);
    let mut summary = format!("{action}阶段 {title}");
    if !new {
        summary.push_str(&format!("，依据 {reason}"))
    }
    Ok(Change {
        project,
        task: None,
        version: next,
        summary,
    })
}

pub fn milestone(
    c: &Connection,
    me: &Identity,
    b: &V,
    now: &str,
    op: &str,
    out: &mut V,
) -> Api<Change> {
    let new = op == "milestone_create";
    let (key, project, mut n, next) = if new {
        (
            uuid(),
            id(b, "project_id")?,
            json!({"result":"","done_at":null}),
            1,
        )
    } else {
        let key = id(b, "milestone_id")?;
        let row = one(c, MILESTONE, &key)?;
        let v = version(&row, b)?;
        (key, id(&row, "project_id")?, row, v)
    };
    owner(c, me, &project)?;
    let title = if new {
        text(b, "title", true)?
    } else {
        text(&n, "title", true)?
    };
    let done = !n["done_at"].is_null();
    let summary = match op {
        "milestone_finish" => {
            check_fields(
                b,
                &[
                    "op",
                    "request_id",
                    "milestone_id",
                    "expected_version",
                    "result",
                ],
            )?;
            if done {
                return Err(CONFLICT);
            }
            n["result"] = json!(text(b, "result", true)?);
            n["done_at"] = json!(now);
            format!("达成里程碑 {title}，依据 {}", text(&n, "result", true)?)
        }
        "milestone_reopen" => {
            check_fields(
                b,
                &[
                    "op",
                    "request_id",
                    "milestone_id",
                    "expected_version",
                    "reason",
                ],
            )?;
            if !done {
                return Err(CONFLICT);
            }
            n["result"] = json!("");
            n["done_at"] = V::Null;
            format!("重开里程碑 {title}，依据 {}", text(b, "reason", true)?)
        }
        "milestone_create" | "milestone_update" => {
            if done {
                return Err(CONFLICT);
            }
            if new {
                check_fields(
                    b,
                    &[
                        "op",
                        "request_id",
                        "project_id",
                        "phase_id",
                        "title",
                        "acceptance",
                        "owner_id",
                        "target_date",
                    ],
                )?;
            } else {
                check_fields(
                    b,
                    &[
                        "op",
                        "request_id",
                        "milestone_id",
                        "expected_version",
                        "phase_id",
                        "title",
                        "acceptance",
                        "owner_id",
                        "target_date",
                    ],
                )?;
            }
            let old = n.clone();
            patch(&mut n, b, &["title", "acceptance", "owner_id"], true)?;
            dates(&mut n, b, &["target_date"])?;
            link(c, &project, &mut n, b, "phase_id")?;
            if n == old {
                return Err(INVALID);
            }
            let assigned = id(&n, "owner_id")?;
            if !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM members WHERE id=?1)",
                [assigned],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(INVALID);
            }
            format!(
                "{}里程碑 {}",
                if new { "增加" } else { "更新" },
                text(&n, "title", true)?
            )
        }
        _ => return Err(INVALID),
    };
    c.execute("INSERT INTO milestones(id,project_id,phase_id,title,owner_id,acceptance,target_date,result,done_at,version,updated_at)
      VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
      ON CONFLICT(id) DO UPDATE SET phase_id=excluded.phase_id,title=excluded.title,owner_id=excluded.owner_id,
      acceptance=excluded.acceptance,target_date=excluded.target_date,result=excluded.result,done_at=excluded.done_at,
      version=excluded.version,updated_at=excluded.updated_at",
      params![key,project,n["phase_id"].as_str(),text(&n,"title",true)?,id(&n,"owner_id")?,text(&n,"acceptance",true)?,n["target_date"].as_str(),n["result"].as_str(),n["done_at"].as_str(),next,now])?;
    out["milestone_id"] = json!(key);
    Ok(Change {
        project,
        task: None,
        version: next,
        summary,
    })
}
