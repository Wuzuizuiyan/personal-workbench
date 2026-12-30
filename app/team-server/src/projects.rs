//! The transaction owner rechecks the session, then calls these operations.
use super::*;
use db::Identity;
use rusqlite::{types::ValueRef, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};

// List only the public columns. Future service-side metadata must stay private.
pub(super) const PROJECT: &str = "SELECT id,title,goal,stage,exit_criteria,stage_reason,
    owner_id,version,updated_at,current_phase_id FROM projects";
const TASK: &str = "SELECT id,project_id,title,purpose,acceptance,assignee_id,
    assignment,status,blocked_reason,help_needed,progress,result,due_date,
    version,updated_at,done_at,completed_by,completed_via,planned_start,planned_end,milestone_id,board_id,
    p.actor_id AS progress_by,p.actor_name AS progress_name,p.via AS progress_via,
    r.actor_id AS result_by,r.actor_name AS result_name,r.via AS result_via
    FROM tasks
    LEFT JOIN task_text_sources p ON p.task_id=tasks.id AND p.field='progress'
    LEFT JOIN task_text_sources r ON r.task_id=tasks.id AND r.field='result'";
const MISSING: Fault = Fault(422, "not_found", "找不到对应的团队项目、任务或成员");
const DEP: Fault = Fault(
    422,
    "invalid_dependency",
    "前置任务必须同属一个项目，不能指向自己、重复或形成循环",
);
const WAIT: Fault = Fault(
    409,
    "waiting_dependency",
    "前置任务尚未完成，可先认领，暂不能开始或完成",
);
pub(super) fn object(r: &Row<'_>) -> rusqlite::Result<V> {
    let mut value = json!({});
    for (i, k) in r.as_ref().column_names().iter().enumerate() {
        value[*k] = match r.get_ref(i)? {
            ValueRef::Integer(n) => json!(n),
            ValueRef::Null => V::Null,
            _ => json!(r.get::<_, String>(i)?),
        }
    }
    Ok(value)
}
pub(super) fn rows(c: &Connection, sql: &str, params: impl rusqlite::Params) -> Api<Vec<V>> {
    let mut stmt = c.prepare(sql)?;
    let data = stmt
        .query_map(params, object)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(data)
}
pub(super) fn one(c: &Connection, sql: &str, target: &str) -> Api<V> {
    c.query_row(&format!("{sql} WHERE id=?1"), [target], object)
        .optional()?
        .ok_or(MISSING)
}
fn edges(c: &Connection, target: &str) -> Api<Vec<String>> {
    let mut stmt =
        c.prepare("SELECT depends_on FROM dependencies WHERE task_id=?1 ORDER BY rowid")?;
    let data = stmt
        .query_map([target], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(data)
}
pub fn snapshot(c: &Connection, team_id: &str, team_name: &str, me: &Identity) -> Api<V> {
    let scope = me.project();
    let (show_plan, show_management) = match &me.agent {
        Some(g) => {
            let v5 = g.reads_planning();
            (v5, v5 && g.can_manage(c, &me.id)?)
        }
        None => (true, true),
    };
    let mut projects = rows(
        c,
        &format!("{PROJECT} WHERE ?1 IS NULL OR id=?1 ORDER BY updated_at DESC,rowid DESC"),
        [scope],
    )?;
    for project in &mut projects {
        let fields = project.as_object_mut().ok_or(INTERNAL)?;
        if !show_plan {
            fields.remove("current_phase_id");
        }
        if !show_management {
            fields.remove("stage_reason");
        }
    }
    let mut tasks = rows(
        c,
        &format!(
            "{TASK} WHERE ?1 IS NULL OR project_id=?1 ORDER BY updated_at DESC,tasks.rowid DESC"
        ),
        [scope],
    )?;
    let mut dependencies: HashMap<String, Vec<String>> = HashMap::new();
    let mut edges = c.prepare(
        "SELECT task_id,depends_on FROM dependencies
        WHERE ?1 IS NULL OR task_id IN (SELECT id FROM tasks WHERE project_id=?1) ORDER BY rowid",
    )?;
    let mut cursor = edges.query([scope])?;
    while let Some(row) = cursor.next()? {
        dependencies
            .entry(row.get(0)?)
            .or_default()
            .push(row.get(1)?);
    }
    for t in &mut tasks {
        let deps = dependencies.remove(&id(t, "id")?).unwrap_or_default();
        t["depends_on"] = json!(deps);
        if !show_plan {
            let fields = t.as_object_mut().ok_or(INTERNAL)?;
            for key in ["planned_start", "planned_end", "milestone_id", "board_id"] {
                fields.remove(key);
            }
        }
    }
    let members = rows(c, "SELECT id,name,username FROM members ORDER BY rowid", [])?;
    let events = rows(
        c,
        "SELECT id,project_id,task_id,actor_id,actor_name,via,kind,summary,at
         FROM events WHERE (?1 IS NULL OR project_id=?1)
         AND (?2 OR (kind NOT GLOB 'phase_*' AND kind NOT GLOB 'milestone_*'
              AND kind NOT GLOB 'board_*' AND kind NOT IN ('project_update','decision_apply')))
         ORDER BY seq DESC LIMIT 200",
        params![scope, show_management],
    )?;
    let mut data = json!({
        "team_id":team_id, "team_name":team_name,
        "me":{"id":me.id,"name":me.name,"username":me.username},
        "projects":projects, "tasks":tasks, "members":members, "events":events
    });
    data["materials"] = json!(materials::list(c, me)?);
    data["uses"] = json!(materials::uses(c, me)?);
    data["decision_actions"] = if show_management {
        json!(decisions::list(c, me)?)
    } else {
        json!([])
    };
    if show_plan {
        planning::attach(c, &mut data, scope)?;
    }
    if let Some(g) = &me.agent {
        data["grant"] = g.public()?
    } else {
        data["delegations"] = json!(delegation::list(c, me)?)
    }
    Ok(data)
}
pub(super) fn text(body: &V, k: &str, required: bool) -> Api<String> {
    let s = body[k].as_str().ok_or(INVALID)?.trim();
    let max = match k {
        "title" | "stage" => 240,
        "status" => 10,
        _ => 4000,
    };
    if (required && s.is_empty())
        || s.chars().nth(max).is_some()
        || s.chars()
            .any(|x| x.is_control() && !matches!(x, '\n' | '\r' | '\t'))
    {
        return Err(INVALID);
    }
    Ok(s.to_owned())
}
pub(super) fn version(row: &V, b: &V) -> Api<i64> {
    let expected = b["expected_version"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or(INVALID)?;
    if row["version"] != expected {
        return Err(CONFLICT);
    }
    expected.checked_add(1).ok_or(CONFLICT)
}
pub(super) fn patch(next: &mut V, b: &V, fields: &[&str], required: bool) -> Api<()> {
    for k in fields {
        if b.get(*k).is_some() {
            next[*k] = json!(text(b, k, required)?);
        }
    }
    Ok(())
}
pub(super) struct Change {
    pub project: String,
    pub task: Option<String>,
    pub version: i64,
    pub summary: String,
}
fn project(c: &Connection, me: &Identity, b: &V, now: &str, new: bool) -> Api<Change> {
    let keys = ["title", "goal", "stage", "exit_criteria"];
    if new {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "title",
                "goal",
                "stage",
                "exit_criteria",
            ],
        )?;
        let project = uuid();
        let title = text(b, "title", true)?;
        c.execute("INSERT INTO projects(id,title,goal,stage,exit_criteria,stage_reason,owner_id,version,updated_at) VALUES(?1,?2,?3,?4,?5,'',?6,1,?7)",
   params![project,title,text(b,"goal",true)?,text(b,"stage",true)?,text(b,"exit_criteria",true)?,me.id,now])?;
        planning::seed(c, &project)?;
        return Ok(Change {
            project,
            task: None,
            version: 1,
            summary: format!("创建项目 {title}"),
        });
    }
    check_fields(
        b,
        &[
            "op",
            "request_id",
            "project_id",
            "expected_version",
            "title",
            "goal",
            "stage",
            "exit_criteria",
            "reason",
        ],
    )?;
    let project = id(b, "project_id")?;
    let base = one(c, PROJECT, &project)?;
    if base["owner_id"] != me.id {
        return Err(DENIED);
    }
    let version = version(&base, b)?;
    let reason = text(b, "reason", true)?;
    let mut n = base.clone();
    patch(&mut n, b, &keys, true)?;
    if n == base {
        return Err(INVALID);
    }
    let stage_change = n["stage"] != base["stage"] || n["exit_criteria"] != base["exit_criteria"];
    if stage_change {
        n["stage_reason"] = json!(reason);
    }
    c.execute("UPDATE projects SET title=?2,goal=?3,stage=?4,exit_criteria=?5,stage_reason=?6,version=?7,updated_at=?8 WHERE id=?1",
  params![project,n["title"].as_str(),n["goal"].as_str(),n["stage"].as_str(),n["exit_criteria"].as_str(),n["stage_reason"].as_str(),version,now])?;
    let summary = if stage_change {
        planning::sync_current(c, &project)?;
        format!(
            "阶段 {} → {}，依据 {}",
            text(&base, "stage", true)?,
            text(&n, "stage", true)?,
            reason
        )
    } else {
        format!("调整项目，依据 {reason}")
    };
    Ok(Change {
        project,
        task: None,
        version,
        summary,
    })
}
fn validate_edges(c: &Connection, project: &str, target: &str, v: &V) -> Api<(Vec<String>, bool)> {
    let list = v.as_array().filter(|a| a.len() <= 256).ok_or(INVALID)?;
    let mut seen = HashSet::new();
    let mut output = Vec::new();
    let mut ready = true;
    for x in list {
        let dep = x.as_str().filter(|s| identifier(s)).ok_or(DEP)?;
        if dep == target || !seen.insert(dep) {
            return Err(DEP);
        }
        let status: String = c
            .query_row(
                "SELECT status FROM tasks WHERE id=?1 AND project_id=?2",
                params![dep, project],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(DEP)?;
        if status != "done" {
            ready = false
        }
        let cycle: bool = c.query_row(
            "WITH RECURSIVE chain(id) AS (
                SELECT ?1 UNION SELECT d.depends_on FROM dependencies d JOIN chain ON chain.id=d.task_id
            ) SELECT EXISTS(SELECT 1 FROM chain WHERE id=?2)",
            params![dep,target], |r| r.get(0)
        )?;
        if cycle {
            return Err(DEP);
        }
        output.push(dep.to_owned())
    }
    Ok((output, ready))
}
fn assign(c: &Connection, next: &mut V, value: &V, claimed: bool) -> Api<()> {
    if !value.is_null() {
        let member = value.as_str().filter(|s| identifier(s)).ok_or(INVALID)?;
        let found: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE id=?1)",
            [member],
            |r| r.get(0),
        )?;
        if !found {
            return Err(MISSING);
        }
    }
    next["assignee_id"] = value.clone();
    next["assignment"] = json!(if value.is_null() {
        "unassigned"
    } else if claimed {
        "claimed"
    } else {
        "assigned"
    });
    Ok(())
}
fn task(c: &Connection, me: &Identity, b: &V, now: &str, op: &str, out: &mut V) -> Api<Change> {
    let batch = op == "task_batch_create";
    let new = batch || op == "task_create";
    let (target, project, version, base) = if new {
        check_fields(
            b,
            &[
                "op",
                "request_id",
                "project_id",
                "title",
                "purpose",
                "acceptance",
                if batch { "assignee_ids" } else { "assignee_id" },
                "board_id",
                "depends_on",
                "due_date",
                "planned_start",
                "planned_end",
                "milestone_id",
            ],
        )?;
        let p = id(b, "project_id")?;
        one(c, PROJECT, &p)?;
        (
            uuid(),
            p,
            1,
            json!({"status":"todo","assignee_id":null,"assignment":"unassigned","blocked_reason":"","help_needed":"","progress":"","result":"","due_date":null,"depends_on":[]}),
        )
    } else {
        let t = id(b, "task_id")?;
        let mut prior = one(c, TASK, &t)?;
        prior["depends_on"] = json!(edges(c, &t)?);
        (t, id(&prior, "project_id")?, version(&prior, b)?, prior)
    };
    let mut n = base.clone();
    match op {
        "claim" => {
            check_fields(b, &["op", "request_id", "task_id", "expected_version"])?;
            if !base["assignee_id"].is_null() || base["status"] == "done" {
                return Err(CONFLICT);
            }
            assign(c, &mut n, &json!(me.id), true)?;
        }
        "assign" => {
            check_fields(
                b,
                &[
                    "op",
                    "request_id",
                    "task_id",
                    "expected_version",
                    "assignee_id",
                ],
            )?;
            assign(c, &mut n, b.get("assignee_id").ok_or(INVALID)?, false)?;
        }
        "task_create" | "task_batch_create" | "task_update" => {
            if !new {
                check_fields(
                    b,
                    &[
                        "op",
                        "request_id",
                        "task_id",
                        "expected_version",
                        "title",
                        "purpose",
                        "acceptance",
                        "status",
                        "depends_on",
                        "blocked_reason",
                        "help_needed",
                        "progress",
                        "result",
                        "due_date",
                        "planned_start",
                        "planned_end",
                        "milestone_id",
                        "board_id",
                    ],
                )?;
            }
            patch(
                &mut n,
                b,
                &["title", "purpose", "acceptance", "status"],
                true,
            )?;
            patch(
                &mut n,
                b,
                &["blocked_reason", "help_needed", "progress", "result"],
                false,
            )?;
            if !matches!(n["status"].as_str(), Some("todo" | "doing" | "done")) {
                return Err(INVALID);
            }
            planning::dates(&mut n, b, &["planned_start", "planned_end", "due_date"])?;
            planning::link(c, &project, &mut n, b, "milestone_id")?;
            planning::link(c, &project, &mut n, b, "board_id")?;
            if let Some(deps) = b.get("depends_on") {
                n["depends_on"] = deps.clone()
            }
        }
        _ => return Err(INVALID),
    }
    if n == base {
        return Err(INVALID);
    }
    let title = text(&n, "title", true)?;
    let (deps, ready) = validate_edges(c, &project, &target, &n["depends_on"])?;
    if !ready
        && n["status"] != "todo"
        && (n["status"] != base["status"] || n["depends_on"] != base["depends_on"])
    {
        return Err(WAIT);
    }
    // Validate the shared schedule and dependency graph once. Every insert,
    // edge, event and receipt belongs to the caller's single write transaction.
    if new {
        let members = if batch {
            let members = b["assignee_ids"]
                .as_array()
                .filter(|a| (1..=64).contains(&a.len()))
                .ok_or(INVALID)?;
            let mut seen = HashSet::new();
            for m in members {
                if !seen.insert(m.as_str().filter(|s| identifier(s)).ok_or(INVALID)?) {
                    return Err(INVALID);
                }
            }
            members.as_slice()
        } else {
            std::slice::from_ref(&b["assignee_id"])
        };
        let mut ids = Vec::with_capacity(members.len());
        for member in members {
            assign(c, &mut n, member, false)?;
            let key = if ids.is_empty() {
                target.clone()
            } else {
                uuid()
            };
            save_task(c, me, &project, &key, version, now, &base, &n, &deps)?;
            ids.push(key);
        }
        let (task, summary) = if batch {
            out["task_ids"] = json!(ids);
            (None, format!("为 {} 位成员分别新增任务 {title}", ids.len()))
        } else {
            (ids.pop(), format!("新增任务 {title}"))
        };
        return Ok(Change {
            project,
            task,
            version,
            summary,
        });
    }
    save_task(c, me, &project, &target, version, now, &base, &n, &deps)?;
    let action = match op {
        "claim" => "认领",
        "assign" if n["assignee_id"].is_null() => "取消分配",
        "assign" => "分配",
        _ if n["status"] == "done" && base["status"] != "done" => "完成",
        _ if n["status"] != "done" && base["status"] == "done" => "重开",
        _ => "更新",
    };
    Ok(Change {
        project,
        task: Some(target),
        version,
        summary: format!("{action}任务 {title}"),
    })
}

fn save_task(
    c: &Connection,
    me: &Identity,
    project: &str,
    target: &str,
    version: i64,
    now: &str,
    base: &V,
    n: &V,
    deps: &[String],
) -> Api<()> {
    let title = text(n, "title", true)?;
    c.execute("INSERT INTO tasks(id,project_id,title,purpose,acceptance,assignee_id,assignment,status,blocked_reason,help_needed,progress,result,due_date,version,updated_at,planned_start,planned_end,milestone_id,board_id)
 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
 ON CONFLICT(id) DO UPDATE SET title=excluded.title,purpose=excluded.purpose,acceptance=excluded.acceptance,
 assignee_id=excluded.assignee_id,assignment=excluded.assignment,status=excluded.status,blocked_reason=excluded.blocked_reason,
 help_needed=excluded.help_needed,progress=excluded.progress,result=excluded.result,due_date=excluded.due_date,
 planned_start=excluded.planned_start,planned_end=excluded.planned_end,milestone_id=excluded.milestone_id,board_id=excluded.board_id,version=excluded.version,updated_at=excluded.updated_at",
 params![target,project,title,text(n,"purpose",true)?,text(n,"acceptance",true)?,n["assignee_id"].as_str(),n["assignment"].as_str(),
 n["status"].as_str(),n["blocked_reason"].as_str(),n["help_needed"].as_str(),n["progress"].as_str(),n["result"].as_str(),n["due_date"].as_str(),version,now,n["planned_start"].as_str(),n["planned_end"].as_str(),n["milestone_id"].as_str(),n["board_id"].as_str()])?;
    if n["status"] == "done" && base["status"] != "done" {
        c.execute(
            "UPDATE tasks SET done_at=?1, completed_by=?2,completed_via=?4 WHERE id=?3",
            params![now, me.id, target, me.via()],
        )?;
    } else if base["status"] == "done" && n["status"] != "done" {
        c.execute(
            "UPDATE tasks SET done_at=NULL, completed_by=NULL,completed_via=NULL WHERE id=?1",
            [&target],
        )?;
    }
    for field in ["progress", "result"] {
        if n[field] == base[field] {
            continue;
        }
        if n[field] == "" {
            c.execute(
                "DELETE FROM task_text_sources WHERE task_id=?1 AND field=?2",
                params![target, field],
            )?;
        } else {
            c.execute(
                "INSERT INTO task_text_sources(task_id,field,actor_id,actor_name,via)
                VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(task_id,field) DO UPDATE SET actor_id=excluded.actor_id,
                actor_name=excluded.actor_name,via=excluded.via",
                params![target, field, me.id, me.name, me.via()],
            )?;
        }
    }
    if n["depends_on"] != base["depends_on"] {
        c.execute("DELETE FROM dependencies WHERE task_id=?1", [&target])?;
        for dep in deps {
            c.execute(
                "INSERT INTO dependencies(task_id,depends_on) VALUES(?1,?2)",
                params![target, dep],
            )?;
        }
    }
    Ok(())
}
// Receipt lookup has no write path. Successful responses are scoped to an
// authenticated actor and the complete original body, not just an action ID.
pub fn receipt(c: &Connection, me: &Identity, b: &V) -> Api<Option<V>> {
    let request = id(b, "request_id")?;
    let (sql,actor) = match &me.agent {
        Some(g)=>("SELECT payload_hash,response FROM agent_receipts WHERE delegation_id=?1 AND request_id=?2",&g.id),
        None=>("SELECT payload_hash,response FROM change_receipts WHERE member_id=?1 AND request_id=?2",&me.id),
    };
    let old: Option<(Vec<u8>, String)> = c
        .query_row(sql, params![actor, request], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if let Some((prior, response)) = old {
        if prior != hash(b.to_string().as_bytes()) {
            return Err(CONFLICT);
        }
        return serde_json::from_str(&response)
            .map(Some)
            .map_err(|_| INTERNAL);
    }
    Ok(None)
}

pub fn change(
    c: &rusqlite::Transaction<'_>,
    me: &Identity,
    b: &V,
    allowed: Option<&HashSet<String>>,
) -> Api<V> {
    let request = id(b, "request_id")?;
    let op = b["op"].as_str().ok_or(INVALID)?;
    me.check_change(c, op, b)?;
    if let Some(previous) = receipt(c, me, b)? {
        return Ok(previous);
    }
    // The member table retains historical authors even after the administrator
    // removes them from the allowlist. Do not give them new assignments.
    if let Some(allowed) = allowed {
        let targets = match op {
            "task_batch_create" => b["assignee_ids"]
                .as_array()
                .filter(|a| a.len() <= 64)
                .ok_or(INVALID)?
                .as_slice(),
            "task_create" | "assign" => std::slice::from_ref(&b["assignee_id"]),
            "milestone_create" | "milestone_update" => std::slice::from_ref(&b["owner_id"]),
            _ => &[],
        };
        for member in targets.iter().filter_map(V::as_str) {
            let sub: Option<String> = c
                .query_row("SELECT forum_sub FROM members WHERE id=?1", [member], |r| {
                    r.get(0)
                })
                .optional()?;
            if sub.is_none_or(|s| !allowed.contains(&s)) {
                return Err(MISSING);
            }
        }
    }
    let digest = hash(b.to_string().as_bytes());
    let now = timestamp(Utc::now());
    let mut response = json!({});
    let result = match op {
        "board_create" | "board_update" | "board_delete" => {
            planning::board(c, me, b, &now, op, &mut response)?
        }
        "phase_create" | "phase_update" | "phase_activate" => {
            planning::phase(c, me, b, &now, op, &mut response)?
        }
        "milestone_create" | "milestone_update" | "milestone_finish" | "milestone_reopen" => {
            planning::milestone(c, me, b, &now, op, &mut response)?
        }
        "decision_apply" => decisions::apply(c, me, b, &now, &mut response)?,
        "material_create" | "material_update" => materials::publish(c, me, b, &now, &mut response)?,
        "workflow_use" | "workflow_outcome" => materials::workflow(c, me, b, &now, &mut response)?,
        "project_create" | "project_update" => project(c, me, b, &now, op == "project_create")?,
        "task_create" | "task_batch_create" | "task_update" | "assign" | "claim" => {
            task(c, me, b, &now, op, &mut response)?
        }
        _ => return Err(INVALID),
    };
    me.check_project(&result.project)?;
    c.execute("INSERT INTO events(id,project_id,task_id,actor_id,actor_name,via,kind,summary,at,delegation_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![uuid(),result.project,result.task,me.id,me.name,me.via(),op,result.summary,now,me.agent.as_ref().map(|g|&g.id)])?;
    response["project_id"] = json!(result.project);
    response["version"] = json!(result.version);
    if let Some(t) = result.task {
        response["task_id"] = json!(t);
    }
    let (sql,actor) = match &me.agent {
        Some(g)=>("INSERT INTO agent_receipts(delegation_id,request_id,payload_hash,response) VALUES(?1,?2,?3,?4)",&g.id),
        None=>("INSERT INTO change_receipts(member_id,request_id,payload_hash,response) VALUES(?1,?2,?3,?4)",&me.id),
    };
    c.execute(sql, params![actor, request, digest, response.to_string()])?;
    Ok(response)
}
