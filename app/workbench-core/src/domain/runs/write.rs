use super::{
    super::{model::Todo, projects, todos, validation},
    *,
};
use crate::db::{self, Context};
use anyhow::Result;
use rusqlite::{params, Connection};

fn check(field: &str, s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() || s.contains('\0') || s.chars().count() > max {
        return Err(validation(format!("{field}须填写，最多 {max} 个字符")));
    }
    Ok(())
}

pub(crate) fn check_key(key: &ObjectKey) -> Result<()> {
    check("对象来源", &key.source, 128)?;
    check("对象类型", &key.kind, 128)?;
    check("来源编号", &key.id, 1024)
}

fn check_event(event: &Event) -> Result<()> {
    check("参与者", &event.actor, 128)?;
    check("事件类型", &event.kind, 100)?;
    check("摘要", &event.summary, 2000)?;
    if !matches!(
        event.state.as_str(),
        "running" | "waiting" | "failed" | "completed" | "cancelled"
    ) {
        return Err(validation("执行状态无效"));
    }
    let d = &event.details;
    if let Some(value) = &d.current_goal {
        check("现行目标", value, 2000)?;
    }
    if let Some(value) = &d.current_authorization {
        check("现行阶段", value, 500)?;
    }
    if d.action.len() > 6000
        || d.next.len() > 6000
        || d.deliverable.len() > 6000
        || d.blockers.len() > 32
        || serde_json::to_vec(&d.blockers)?.len() > 8192
        || d.refs.len() > 128
        || serde_json::to_vec(d)?.len() > 192 * 1024
    {
        return Err(validation("执行事件过长，请仅保留摘要与必要依据"));
    }
    for r in &d.refs {
        check_key(&r.object)?;
        check("关联方式", &r.relation, 100)?;
    }
    Ok(())
}

fn validate_target(
    c: &Connection,
    project: &str,
    todo: Option<&str>,
    expected: Option<&Todo>,
) -> Result<()> {
    if projects::get(c, project)?.archived {
        return Err(validation("已归档的项目只能查阅"));
    }
    let target = todo.map(|id| todos::get(c, id)).transpose()?;
    if target
        .as_ref()
        .is_some_and(|t| t.project_id.as_deref() != Some(project))
    {
        return Err(validation("待办与执行的项目不一致"));
    }
    if expected.is_some() && expected != target.as_ref() {
        return Err(validation("待办已变化，请先读回再继续"));
    }
    Ok(())
}

fn record(
    c: &Connection,
    id: &str,
    rev: i64,
    event: &Event,
    now: &str,
    initial: Vec<Reference>,
) -> Result<Summary> {
    c.execute(
        "INSERT INTO work_run_events
        (run_id,revision,actor,kind,state,summary,details_json,created_at)
        VALUES (?,?,?,?,?,?,?,?)",
        params![
            id,
            rev,
            event.actor,
            event.kind,
            event.state,
            event.summary,
            serde_json::to_string(&event.details)?,
            now
        ],
    )?;
    let mut stmt=c.prepare("INSERT INTO work_run_refs
        (run_id,revision,source,kind,object_id,relation) VALUES(?,?,?,?,?,?) ON CONFLICT DO NOTHING")?;
    for r in initial.iter().chain(&event.details.refs) {
        stmt.execute(params![
            id,
            rev,
            r.object.source,
            r.object.kind,
            r.object.id,
            r.relation
        ])?;
    }
    read::current(c, id)
}

pub fn start(ctx: &Context<'_>, provider: &str, input: Start) -> Result<Summary> {
    let origin = &input.origin;
    check("目标", &origin.goal, 2000)?;
    check("本次授权阶段", &origin.authorization, 500)?;
    let body = serde_json::to_string(origin)?;
    if body.len() > 192 * 1024 || origin.deliverables.len() > 128 {
        return Err(validation("原始承诺过长，请引用原始材料"));
    }
    check_event(&input.event)?;
    let mut refs = Vec::new();
    if let Some(method) = &origin.method {
        check_key(&method.object)?;
        check("方法版本", &method.version, 256)?;
        refs.push(Reference {
            object: method.object.clone(),
            relation: "method".into(),
        });
    }
    for (kind, id) in [
        ("project", Some(&input.project_id)),
        ("todo", input.todo_id.as_ref()),
    ] {
        if let Some(id) = id {
            refs.push(Reference {
                object: ObjectKey {
                    source: "workbench".into(),
                    kind: kind.into(),
                    id: id.clone(),
                },
                relation: "owner".into(),
            });
        }
    }
    ctx.write(|ctx|{
        validate_target(ctx,&input.project_id,input.todo_id.as_deref(),input.expected_todo.as_ref())?;
        if input.exclusive && input.todo_id.is_some() && ctx.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_runs WHERE project_id=? AND todo_id=? AND provider=? AND state IN ('running','waiting'))",
            params![input.project_id,input.todo_id,provider],|r|r.get::<_,bool>(0))?{
            return Err(validation("该待办已有进行中的执行，请先读取并接续"));
        }
        let id=db::new_id();
        let now=ctx.now_ts();
        ctx.execute("INSERT INTO work_runs
          (id,project_id,todo_id,provider,origin_json,state,revision,created_at,updated_at)
          VALUES(?1,?2,?3,?4,?5,?6,1,?7,?7)",params![id,input.project_id,input.todo_id,provider,body,input.event.state,now])?;
        record(ctx,&id,1,&input.event,&now,refs)
    })
}

pub fn append(ctx: &Context<'_>, provider: &str, input: Append) -> Result<Summary> {
    check_event(&input.event)?;
    ctx.write(|ctx| {
        let id = &input.run_id;
        let current = read::current(ctx, id)?;
        if current.provider != provider {
            return Err(validation("只有原提供方能续写此执行"));
        }
        if current.revision != input.expected_revision {
            return Err(validation("执行已更新，请先读回最新版本再继续"));
        }
        if !matches!(current.state.as_str(), "running" | "waiting") {
            return Err(validation("执行已结束，重试请另开一次执行"));
        }
        validate_target(
            ctx,
            &current.project_id,
            current.todo_id.as_deref(),
            input.expected_todo.as_ref(),
        )?;
        let now = ctx.now_ts();
        ctx.execute(
            "UPDATE work_runs SET state=?,revision=revision+1,updated_at=? WHERE id=?",
            params![input.event.state, now, id],
        )?;
        record(ctx, id, current.revision + 1, &input.event, &now, vec![])
    })
}
