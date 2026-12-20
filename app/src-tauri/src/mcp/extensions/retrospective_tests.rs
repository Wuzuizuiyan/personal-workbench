//! Source events remain owned by another provider. The review plugin uses
//! only explicitly visible history; private payloads must not propagate.
use super::*;

fn publish_execution(f: &Fixture, project_id: &Value, summary: &str) -> Result<Value> {
    let c = f.host.access()?;
    let method =
        json!({"object":{"source":"external/team","kind":"method","id":"delivery"},"version":"v1"});
    let input = json!({"project_id":project_id,"origin":{"goal":"交接时能找回依据","authorization":"核对交付","method":method,
      "parameters":{"private":"unpublished"}},"event":{"actor":"交付人","kind":"handoff","state":"completed","summary":summary,
      "details":{"current_goal":"已核对的交付范围","evidence":["归档的交付记录"],"data":{"private":"unpublished"}}}});
    let run = runs::start(&c.context(), "client", serde_json::from_value(input)?)?;
    Ok(json!({"run_id":run.run_id,"revision":1,"method":method,"project_id":project_id}))
}

async fn observe(f: &Fixture, run: &Value, actor: &str, n: u32) -> Result<Value> {
    f.operation("retrospective","record",json!({"run_id":run["run_id"],"revision":1,"category":"excessive","subject":"同一份材料重复登记",
      "scope":"交接","actor":actor,"role":"reviewer","finding":"已登记资料后仍需复制同一份正文","evidence_index":1,"metrics_basis":"逐项复核交接期间的读取与返工记录","metrics":{"extra_reads":n,"rework":0}}),true).await
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn explicit_rejection_stays_visible_and_cannot_unlock_adoption() -> Result<()> {
    let f = Fixture::new();
    f.install("retrospective")?;
    let task = f.task()?;
    let event = publish_execution(&f, &task["project_id"], "核对交接清单")?;
    let fact = observe(&f, &event, "复核人", 2).await?;
    let proposal=f.operation("retrospective","suggest",json!({"cases":[fact["case"]],"kind":"entry",
      "before":"只能从原始位置查找","after":"登记可搜索的入口","reason":"后续同类工作需要使用","impact":"索引中显示用途"}),true).await?;
    let id = &proposal["change_id"];
    let pending = f
        .operation(
            "retrospective",
            "request_decision",
            json!({"change_id":id,"expected_revision":1}),
            true,
        )
        .await?;
    let q = pending["request"]["id"].as_str().unwrap();
    let resolution = "暂缓\n目前不采纳这项修改。";
    workbench_core::domain::decisions::resolve(&f.host.access()?.context(), q, resolution, false)?;
    let result = f
        .operation("retrospective", "change", json!({"change_id":id}), false)
        .await?;
    assert_eq!(result["answer"], resolution);
    assert_eq!(result["state"], "已有结论，未登记采用");
    let reported = json!({"change_id":id,"expected_revision":2,"resolution":resolution,"actor":"复核人","proof":"已核对决定"});
    assert!(f
        .operation("retrospective", "adopted", reported, true)
        .await
        .is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn approval_and_effect_need_separate_observed_events() -> Result<()> {
    use crate::domain::skills::{proposal, store};
    let f = Fixture::new();
    f.install("retrospective")?;
    f.install("workflow")?;
    let task = f.task()?;
    let prj = &task["project_id"];
    let r1 = publish_execution(&f, prj, "核对原始来源")?;
    let r2 = publish_execution(&f, prj, "按次登记原件")?;
    let first = observe(&f, &r1, "复核人", 2).await?;
    let second = observe(&f, &r2, "复核人", 4).await?;
    let idea=f.operation("retrospective","suggest",json!({
      "cases":[first["case"],second["case"]],"kind":"simplify",
      "before":"记录入口后重复保存一份正文","after":"只记录入口和用途",
      "reason":"原文有稳定位置","impact":"减少重复读取，迁移时需同步入口","counterexample":"临时位置仍需持久化"}),true).await?;
    assert_eq!(idea["effect"], "待观察");
    let content="# Skill：交接方式\n\n> name: 交接方式\n> class: 流程类\n> scope: 本地验证\n> version: v1.0\n> status: active\n> updated: 2026-12-20\n> inject: on-demand\n\n## 用途\n\n有稳定位置时记录入口和用途。\n\n## 边界\n\n临时位置先确认保存方式。\n";
    let id = &idea["change_id"];
    let prepared = f
        .operation(
            "retrospective",
            "submit_skill",
            json!({"change_id":id,"expected_revision":1,
      "name":"交接方式","content":content,"base_sha256":"absent"}),
            true,
        )
        .await?;
    let todo_id = prepared["skill"]["todo_id"].as_str().unwrap();
    let accept = json!({"change_id":id,"expected_revision":2});
    assert!(f
        .operation("retrospective", "adopted", accept.clone(), true)
        .await
        .is_err());
    // Simulate only the host's human review path in a fresh, disposable workbench.
    {
        let c = f.host.access()?;
        let preview = proposal::preview(&c, todo_id)?;
        assert!(preview.can_apply, "{:?}", preview.conflicts);
        assert!(preview.old_text.is_none());
        assert_eq!(preview.new_text, content);
        store::apply(&c, todo_id, &preview.fingerprint)?;
    }
    let active = f
        .operation("retrospective", "adopted", accept, true)
        .await?;
    assert_eq!(active["effect"], "待观察");
    assert_eq!(active["adoption"]["channel"], "skill");
    let imported=f.operation("workflow","save_method",json!({"project_id":prj,"skill":"交接方式","title":"交接方式","summary":"核对稳定入口"}),true).await?;
    let original = f.operation("workflow", "method", imported, false).await?;
    assert_eq!(original["content"], content);
    let old = json!({"change_id":id,"expected_revision":3,"case":first["case"],"proof":"同一执行不能证明变化"});
    assert!(f
        .operation("retrospective", "followup", old, true)
        .await
        .is_err());
    // Local timestamps have second precision. A different run must be later.
    tokio::time::sleep(std::time::Duration::from_millis(1020)).await;
    let next = publish_execution(&f, prj, "再次交接，已省去重复读取")?;
    let actual = observe(&f, &next, "复核人", 1).await?;
    let result=f.operation("retrospective","followup",json!({"change_id":id,"expected_revision":3,"case":actual["case"],"proof":"本次按新版本保留位置"}),true).await?;
    let delta = &result["followups"][0]["deltas"];
    assert_eq!(delta.as_array().unwrap().len(), 2);
    assert_eq!(delta[0]["metric"], "extra_reads");
    assert_eq!(delta[0]["before"], 3);
    assert_eq!(delta[0]["delta"], -2);
    assert_eq!(delta[1]["before"], 0);
    assert_ne!(result["effect"], "待观察");
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn grouped_by_independent_work_and_original_evidence() -> Result<()> {
    let f = Fixture::new();
    f.install("retrospective")?;
    let task = f.task()?;
    let project = &task["project_id"];
    let a = publish_execution(&f, project, "第一份交接")?;
    let b = publish_execution(&f, project, "第二份交接")?;
    let third = publish_execution(&f, project, "未复核的交接")?;
    let case = observe(&f, &a, "复核人", 2).await?;
    let again = observe(&f, &a, "复核人", 2).await?;
    assert_eq!(case["case"], again["case"]);
    assert_eq!(again["reused"], true);
    observe(&f, &a, "接手人", 2).await?;
    let before = f
        .operation(
            "retrospective",
            "review",
            json!({"project_id":project}),
            false,
        )
        .await?;
    assert_eq!(before["repeated"], json!([]));
    observe(&f, &b, "复核人", 3).await?;
    let result = f
        .operation(
            "retrospective",
            "review",
            json!({"method":b["method"]}),
            false,
        )
        .await?;
    assert_eq!(result["repeated"][0]["count"], 2);
    assert_eq!(result["unknown"], 1);
    let detail = f
        .operation("retrospective", "finding", case["case"].clone(), false)
        .await?;
    assert_eq!(detail["source"]["summary"], "第一份交接");
    assert!(!detail.to_string().contains("unpublished"));
    assert_eq!(detail["source"]["goal"], "已核对的交付范围");
    assert_eq!(detail["source"]["original_goal"], "交接时能找回依据");
    let unknown=f.operation("retrospective","record",json!({"run_id":third["run_id"],"revision":1,"category":"missing_tool","subject":"归集","scope":"交接","actor":"交付人","finding":"尚无依据的推测"}),true).await?;
    assert_eq!(unknown["category"], "unknown");
    let wrong = json!({"run_id":third["run_id"],"revision":9});
    assert!(f
        .operation("retrospective", "evidence", wrong, false)
        .await
        .is_err());
    let page = f
        .operation("retrospective", "view", json!({}), false)
        .await?;
    assert!(page.as_str().unwrap().contains("同一份材料重复登记"));
    Ok(())
}
