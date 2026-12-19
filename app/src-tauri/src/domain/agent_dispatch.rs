//! 派发编排（agent-harness §3.2 / §7）：role 前缀解析、待办上下文行、prompt 快照组装、
//! 入队防呆与入队。命令层（GUI）与 MCP 工具共用本模块——同一实现两处转发，
//! 保证两入口派发语义完全一致（勿复制逻辑）。

use super::model::{Agent, AgentTask, Todo};
use super::{agent_tasks, agents, boards, projects, sessions, todos};
use rusqlite::Connection;

/// agent 的 role 前缀：config_json.role（非空字符串才生效；roster 无 role 列，配置驱动原则）。
pub fn agent_role(agent: &Agent) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(&agent.config_json)
        .ok()?
        .get("role")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// 待办上下文行：板块/项目名称 + 排期/截止（名称查不到时跳过该行，不阻断派发）。
fn todo_context_lines(conn: &Connection, t: &Todo) -> Vec<String> {
    let mut v = vec![];
    if let Some(bid) = &t.board_id {
        if let Ok(b) = boards::get(conn, bid) {
            v.push(format!("板块：{}", b.name));
        }
    }
    if let Some(pid) = &t.project_id {
        if let Ok(p) = projects::get(conn, pid) {
            v.push(format!("项目：{}", p.name));
        }
    }
    if let Some(d) = &t.start_date {
        v.push(format!("排期：{d}"));
    }
    if let Some(d) = &t.due_date {
        v.push(format!("截止：{d}"));
    }
    v
}

/// 组装派发的 prompt 快照（入队后改待办不影响已入队语义，§3.2）。
pub fn build_dispatch_prompt(conn: &Connection, t: &Todo, agent: &Agent) -> String {
    let mut p = String::new();
    if let Some(role) = agent_role(agent) {
        p.push_str(&format!("【角色】\n{role}\n\n"));
    }
    p.push_str(&format!("【任务】\n{}\n", t.title));
    if !t.note.trim().is_empty() {
        p.push_str(&format!("\n【备注】\n{}\n", t.note));
    }
    let ctx = todo_context_lines(conn, t);
    if !ctx.is_empty() {
        let lines = ctx.iter().map(|l| format!("· {l}")).collect::<Vec<_>>().join("\n");
        p.push_str(&format!("\n【上下文】\n{lines}\n"));
    }
    // V5 S7：析出待办的会话来源标注（hub 注入；会话已软删/查不到则跳过，不阻断派发）
    if let Some(sid) = &t.session_id {
        if let Ok(session) = sessions::get(conn, sid) {
            p.push_str(&format!(
                "\n【会话来源】\n\
                 · 本任务派生自工作台会话「{}」（{}）；你经工作台 MCP create_todo 建出的待办会自动标注来源会话\n\
                 · 待办不会自动执行——指派与派发由用户在 GUI 完成\n",
                session.title, session.id,
            ));
        }
    }
    p.push_str(
        "\n【工作约定】\n\
         · 全部工作在任务工作目录（worktree）内完成，不改动无关文件\n\
         · 完成后把结果摘要输出到 stdout（纯文本；引用资料用「标题 + URL」，不落地文件）\n\
         · 不要提交 task.md 本身\n",
    );
    p
}

/// dispatch_task 核心：已指派校验 + 重复入队防呆 + 组装 prompt 入队。
pub fn dispatch_todo(conn: &Connection, todo_id: &str) -> anyhow::Result<AgentTask> {
    let t = todos::get(conn, todo_id)?;
    let agent_id = t
        .assigned_agent_id
        .as_deref()
        .ok_or_else(|| super::validation("该待办未指派 agent，无法派发"))?;
    let agent = agents::get(conn, agent_id)?;
    if !agent.enabled {
        return Err(super::validation(format!("agent「{}」已停用，无法派发", agent.name)));
    }
    // 重复入队防呆：同一待办只允许一个 queued/running 任务（§6.4 幂等的本期口径）
    let active = agent_tasks::list(conn, None, Some(todo_id))?
        .into_iter()
        .filter(|x| x.status == "queued" || x.status == "running")
        .count();
    if active > 0 {
        return Err(super::validation("该待办已有排队或运行中的 agent 任务，请先取消再派发"));
    }
    let prompt = build_dispatch_prompt(conn, &t, &agent);
    agent_tasks::enqueue(
        conn,
        &agent_tasks::NewAgentTask {
            agent_id: agent.id,
            todo_id: Some(t.id),
            prompt,
            idem_key: None,
            // V5 S7：析出待办的任务回填会话指针（非空 = 沿用会话 worktree，S6 消费侧）
            session_id: t.session_id,
            ..Default::default()
        },
    )
}

/// dispatch_adhoc_task 核心：独立任务（todo_id=NULL），agent 须存在且启用。
pub fn dispatch_adhoc(conn: &Connection, agent_id: &str, prompt: &str) -> anyhow::Result<AgentTask> {
    let agent = agents::get(conn, agent_id)?;
    if !agent.enabled {
        return Err(super::validation(format!("agent「{}」已停用，无法派发", agent.name)));
    }
    agent_tasks::enqueue(
        conn,
        &agent_tasks::NewAgentTask {
            agent_id: agent.id,
            todo_id: None,
            prompt: prompt.to_string(),
            idem_key: None,
            // 独立任务无会话来源（V5 S7 口径：会话指针只随析出待办）
            session_id: None,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_assembly_shape() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let board = boards::create(&ctx, "开发", "#5b8def").unwrap();
        let agent = agents::create_legacy_for_test(
            &conn,
            &agents::NewAgent {
                name: "Kimi".into(),
                kind: "cli".into(),
                config_json: Some(r#"{"role":"资深客户端程序"}"#.into()),
                ..Default::default()
            },
        )
        .unwrap();
        let todo = todos::create(
            &ctx,
            &todos::NewTodo {
                title: "打磨跳跃手感".into(),
                note: Some("参考 Celeste".into()),
                board_id: Some(board.id),
                start_date: Some("2026-10-12".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let p = build_dispatch_prompt(&conn, &todo, &agent);
        assert!(p.contains("【角色】\n资深客户端程序\n"));
        assert!(p.contains("【任务】\n打磨跳跃手感\n"));
        assert!(p.contains("【备注】\n参考 Celeste\n"));
        assert!(p.contains("板块：开发"));
        assert!(p.contains("排期：2026-10-12"));
        assert!(p.contains("【工作约定】"));
        // 无 role 的 agent 不产角色段；无备注/上下文的待办产对应空段
        let agent2 = agents::create_legacy_for_test(
            &conn,
            &agents::NewAgent { name: "Plain".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let todo2 = todos::create(&ctx, &todos::NewTodo { title: "x".into(), ..Default::default() }).unwrap();
        let p2 = build_dispatch_prompt(&conn, &todo2, &agent2);
        assert!(!p2.contains("【角色】"));
        assert!(!p2.contains("【备注】"));
        assert!(!p2.contains("【上下文】"));
        // dispatch_adhoc：prompt 空白由 enqueue 校验（dispatch 层透传）
        assert!(dispatch_adhoc(&conn, &agent.id, "   ").is_err());
        assert!(dispatch_adhoc(&conn, &agent.id, "总结一下").is_ok());
    }

    /// V5 S7：析出待办派发——prompt 注入会话来源标注、agent_tasks.session_id 回填；
    /// 普通待办/独立任务不产标注、指针恒 NULL（旧行为）。
    #[test]
    fn dispatch_promotes_session_source() {
        let conn = crate::db::test_conn();
        let ctx = crate::db::context(&conn);
        let agent = agents::create_legacy_for_test(
            &conn,
            &agents::NewAgent { name: "Kimi".into(), kind: "cli".into(), ..Default::default() },
        )
        .unwrap();
        let sid = sessions::create(
            &conn,
            &sessions::NewSession {
                agent_id: agent.id.clone(),
                first_message: Some("评估 Boss 战规模".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .id;

        // 会话内析出的待办（GUI 手动提升 / agent 经 MCP 自建同一张指针）
        let extracted = todos::create(
            &ctx,
            &todos::NewTodo { title: "砍规模出原型".into(), session_id: Some(sid.clone()), ..Default::default() },
        )
        .unwrap();
        todos::assign_agent(&conn, &extracted.id, Some(&agent.id)).unwrap();
        let task = dispatch_todo(&conn, &extracted.id).unwrap();
        assert_eq!(task.session_id.as_deref(), Some(sid.as_str()), "派发回填会话指针");
        assert!(task.prompt.contains("【会话来源】"), "prompt: {}", task.prompt);
        assert!(task.prompt.contains(&format!("（{sid}）")), "prompt: {}", task.prompt);
        assert!(task.prompt.contains("评估 Boss 战规模"), "会话标题随标注: {}", task.prompt);

        // 普通待办：无标注、指针 NULL
        let plain = todos::create(&ctx, &todos::NewTodo { title: "日常维护".into(), ..Default::default() }).unwrap();
        todos::assign_agent(&conn, &plain.id, Some(&agent.id)).unwrap();
        let p = build_dispatch_prompt(&conn, &plain, &agent);
        assert!(!p.contains("【会话来源】"));
        let task2 = dispatch_todo(&conn, &plain.id).unwrap();
        assert!(task2.session_id.is_none());
        // 独立任务恒无会话来源
        assert!(dispatch_adhoc(&conn, &agent.id, "总结").unwrap().session_id.is_none());

        // 软删会话（指针残留）不产标注、不阻断派发（外键仍满足）
        sessions::archive(&conn, &sid).unwrap();
        let p3 = build_dispatch_prompt(&conn, &extracted, &agent);
        assert!(p3.contains("【会话来源】"), "归档会话仍可回看来源标注");
    }
}
