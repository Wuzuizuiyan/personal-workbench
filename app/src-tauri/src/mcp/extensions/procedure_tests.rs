use super::*;

async fn advance(f: &Fixture, run: &Value, step: &str, op: &str, more: Value) -> Result<Value> {
    let mut p = json!({"run_id":run["run_id"],"expected_revision":run["revision"],"step":step,"actor":"项目协作者","operation":op});
    p.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    f.operation("workflow", "advance", p, true).await
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn sequence_confirmation_batch_resume_and_local_retry() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let task = f.task()?;
    let child=f.operation("workflow","save_method",json!({"method_id":"preparation","title":"准备","source":"交接手册",
        "summary":"核对原始资料","content":"核对工作原始资料与约定","steps":[
          {"id":"read","title":"整理资料","mode":"explore","acceptance":"原始资料可回查","inputs":["subject"],"outputs":["pointer"]}
        ]}),true).await?;
    let method=f.operation("workflow","save_method",json!({"method_id":"main","title":"工作安排","source":"项目规则","summary":"跨人协作",
      "steps":[{"id":"sub","title":"核对资料","executor":"method","method":{"id":child["id"],"revision":1},"acceptance":"入口可用","outputs":["pointer"]},
               {"id":"audit","title":"独立读取资料","after":[],"acceptance":"保留依据","on_failure":"retry"},
               {"id":"choose","title":"人工复核","executor":"human","after":["sub","audit"],"inputs":["pointer"],"acceptance":"有明确答复"},
               {"id":"revise","title":"按意见修订","when":{"step":"choose","equals":"修订"},"acceptance":"变更清楚"},
               {"id":"deliver","title":"登记交付","when":{"step":"choose","equals":"通过"},"acceptance":"读回交付资料"}]}),true).await?;
    let payload = json!({"project_id":task["project_id"],"work_id":task["work_id"],"actor":"项目协作者",
      "method":{"id":method["id"],"revision":1},"goal":"按依据组织交接","authorization":"交接",
      "items":[{"key":"组一","parameters":{"subject":"第一份资料"}},{"key":"组二","parameters":{"subject":"第二份资料"}}]});
    let start = f
        .operation("workflow", "launch", payload.clone(), true)
        .await?;
    let second = f.operation("workflow", "launch", payload, true).await?;
    let a = &start["items"][0];
    let b = &start["items"][1];
    assert!(a["run_id"].is_string(), "{start}");
    assert_ne!(a["run_id"], b["run_id"]);
    assert_eq!(second["items"][0]["run_id"], a["run_id"]);
    assert_eq!(second["items"][1]["reused"], true);
    let state =
        |v: &Value| f.operation("workflow", "instance", json!({"run_id":v["run_id"]}), false);
    let now = state(a).await?;
    assert_eq!(now["ready"].as_array().unwrap().len(), 2);
    assert_eq!(now["ready"][0]["inputs"]["subject"], "第一份资料");
    let first = advance(&f, &now, "sub/read", "claim", json!({})).await?;
    assert!(advance(&f, &now, "audit", "claim", json!({}))
        .await
        .is_err());
    let parallel = advance(&f, &first, "audit", "claim", json!({})).await?;
    assert_eq!(parallel["working"].as_array().unwrap().len(), 2);
    let complete = json!({"result":"已核对","evidence":["用户维护的原始资料"],"outputs":{"pointer":"资料入口"}});
    let ok = advance(&f, &parallel, "sub/read", "complete", complete.clone()).await?;
    let failed = advance(&f, &ok, "audit", "fail", json!({"reason":"资料暂未取得"})).await?;
    assert_eq!(failed["status"], "waiting");
    let retry = advance(
        &f,
        &failed,
        "audit",
        "retry",
        json!({"reason":"资料已经补齐"}),
    )
    .await?;
    assert_eq!(retry["results"]["sub/read"]["state"], "completed");
    let running = advance(&f, &retry, "audit", "claim", json!({})).await?;
    assert_eq!(running["results"]["audit"]["attempt"], 2);
    let ask = advance(&f, &running, "audit", "complete", complete.clone()).await?;
    assert_eq!(ask["ready"][0]["executor"], "human");
    let waiting=advance(&f,&ask,"choose","ask",json!({"brief":{"question":"是否按当前版本交付","background":"核对已结束，需要负责人确认范围",
       "options":[{"choice":"通过","effect":"本次可以交付"},{"choice":"修订","effect":"回到资料核对"}],"recommend":"通过","because":"核对已有充分依据"}})).await?;
    let reply = "通过\n已核对本次范围。";
    let decision = json!({"result":"已得到本人答复","evidence":["本次决定"],"resolution":reply,"choice":"通过"});
    assert!(advance(&f, &waiting, "choose", "confirm", decision.clone())
        .await
        .is_err());
    let decision_id = waiting["results"]["choose"]["decision_id"]
        .as_str()
        .unwrap();
    workbench_core::domain::decisions::resolve(
        &f.host.access()?.context(),
        decision_id,
        reply,
        false,
    )?;
    let yes = advance(&f, &waiting, "choose", "confirm", decision).await?;
    assert_eq!(yes["skipped"][0], "revise");
    let sign = advance(&f, &yes, "deliver", "claim", json!({})).await?;
    let final_state = advance(&f, &sign, "deliver", "complete", complete).await?;
    assert_eq!(final_state["status"], "completed");
    assert_eq!(state(b).await?["revision"], 1);
    assert_eq!(state(a).await?["skipped"][0], "revise");
    let page = f.operation("workflow", "list", json!({}), false).await?;
    assert!(page
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["run_id"] == b["run_id"]));
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn missing_executor_and_uncertain_write_are_never_completed_blindly() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let task = f.task()?;
    let method=f.operation("workflow","save_method",json!({"title":"归档","summary":"有来源的资料整理","source":"项目交接要求","steps":[
        {"id":"save","title":"收录","executor":"tool","acceptance":"收录后按来源可以找回","tool":{"object":{"source":"plugin/library","kind":"action","id":"capture"},"write":true,"version":"1.0.0"},
         "inputs":["project","locator","title","purpose"]}]}),true).await?;
    let start=f.operation("workflow","launch",json!({"project_id":task["project_id"],"key":"核对工具","authorization":"本机收录","goal":"可以找回成果","actor":"收录者",
      "method_id":method["id"],"revision":1,"parameters":{"project":task["project_id"],"locator":"原件","title":"清单","purpose":"交接前核对"}}),true).await?;
    let entry = &start["items"][0];
    assert_eq!(entry["status"], "waiting", "{start}");
    assert!(entry["blocked"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("缺少"));
    f.install("library")?;
    let v = f
        .operation(
            "workflow",
            "instance",
            json!({"run_id":entry["run_id"]}),
            false,
        )
        .await?;
    let taken = advance(
        &f,
        &v,
        "save",
        "claim",
        json!({"authorization":"用户同意归集"}),
    )
    .await?;
    let job = &taken["results"]["save"];
    let db = f.host.db_path.clone();
    let args = json!({"request_id":job["request_id"],"plugin_id":"library","action":"capture","params":job["inputs"]});
    let receipt = tokio::task::spawn_blocking(move || execute_with_receipt(&db, args)).await??;
    let blocked = advance(&f, &taken, "save", "fail", json!({"reason":"返回途中断开"})).await?;
    assert_eq!(blocked["results"]["save"]["state"], "unknown");
    assert!(advance(
        &f,
        &blocked,
        "save",
        "retry",
        json!({"reason":"未收到回执"})
    )
    .await
    .is_err());
    let ready = json!({"result":"已核对来源和写入结果","evidence":["已查询原回执"]});
    assert!(advance(&f, &blocked, "save", "complete", ready.clone())
        .await
        .is_err());
    let foreign = json!({"reason":"核对","request_id":job["request_id"],"verification":"查看外部记录","outcome":"not_applied",
                         "receipt":{"request_id":job["request_id"],"provider":"another","operation":"capture","state":"absent"}});
    assert!(advance(&f, &blocked, "save", "reconcile", foreign)
        .await
        .is_err());
    let mut known = ready;
    known["receipt"] = receipt;
    let done = advance(&f, &blocked, "save", "complete", known).await?;
    assert_eq!(done["status"], "completed");
    assert_eq!(export_user_data(&f.host.db_path, "library")?["versions"], 1);
    Ok(())
}
