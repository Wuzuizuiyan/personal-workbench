use super::*;

#[tokio::test]
#[ignore = "requires distribution files"]
async fn adopt_copy_pin_and_resume() -> Result<()> {
    let f = Fixture::new();
    let version = f.install("workflow")?;
    let task = f.task()?;
    let db = f.host.db_path.clone();
    let source = "原文\r\n  保留缩进与结尾换行。\r\n";
    let input = json!({"method_id":"handoff","title":"交接核对","source":"已确认的手册","summary":"交接前核对依据",
        "content":source,"materials":[{"name":"task.mjs","content":"throw Error('never execute')"}],
        "dependencies":[{"name":"签收凭据","executor":"交付负责人","object":{"source":"external/records","kind":"receipt","id":"signed"}}]});
    let saved = f
        .operation("workflow", "save_method", input.clone(), true)
        .await?;
    assert_eq!(saved["revision"], 1);
    let again = f.operation("workflow", "save_method", input, true).await?;
    assert_eq!(again["revision"], 1);
    let page = lookup(&db, "discover", json!({"query":"交接核对"}), None)?;
    assert_eq!(page["items"][0]["object"], saved["object"]);
    let old = json!({"id":"handoff","revision":1});
    let original = f
        .operation("workflow", "method", old.clone(), false)
        .await?;
    assert_eq!(original["content"], source);
    assert_eq!(original["code"][0], "task.mjs");
    assert_eq!(original["unverified"][0], "签收凭据");
    let panel_db = db.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let cfg = configure(panel_db.clone(), "workflow", &version, None, json!({}))?;
        let base = cfg["revision"].as_str().unwrap().to_owned();
        configure(
            panel_db,
            "workflow",
            &version,
            Some(base),
            json!({"id":"method:personal","values":{"method_id":"handoff","revision":"1"}}),
        )?;
        Ok(())
    })
    .await??;
    let begin=f.workflow("begin",&task,json!({"goal":"完成交接","why":"避免重复核对","acceptance":"接手人可以读回原始资料","next":"核对接手范围"}),true).await?;
    let copy=f.operation("workflow","save_method",json!({"copy_from":old,"method_id":"local-copy","title":"个人交接核对","content":"个人版本"}),true).await?;
    let changed = f
        .operation(
            "workflow",
            "save_method",
            json!({"method_id":"handoff","expected_revision":1,"content":"更新后的原文"}),
            true,
        )
        .await?;
    assert_eq!(changed["revision"], 2);
    let diff = f
        .operation(
            "workflow",
            "compare_methods",
            json!({"before":old,"after":copy}),
            false,
        )
        .await?;
    assert!(diff["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["key"] == "content"));
    let resume = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(resume["plan"]["method"]["version"], "1");
    assert_eq!(resume["plan"]["method"]["object"], saved["object"]);
    let by_method = lookup(
        &db,
        "describe_object",
        json!({"object":saved["object"]}),
        None,
    )?;
    assert_eq!(by_method["item"]["version"], "2");
    assert!(begin["run_id"].is_string());
    assert_eq!(
        f.operation("workflow", "method", old, false).await?["content"],
        source
    );
    f.operation(
        "workflow",
        "save_method",
        json!({"method_id":"handoff","expected_revision":2,"archived":true}),
        true,
    )
    .await?;
    assert_eq!(
        f.workflow("resume", &task, json!({}), false).await?["plan"]["method"]["version"],
        "1"
    );
    let other = f.task()?;
    assert!(f.workflow("begin",&other,json!({"goal":"开始下一次工作","why":"核对停用","acceptance":"不自动继承","next":"重新选择"}),true).await.is_err());
    let scoped=f.operation("workflow","save_method",json!({"project_id":task["project_id"],"title":"本项目方法","summary":"限定项目","source":"项目手册"}),true).await?;
    let filter = json!({"project_id":other["project_id"]});
    let list = f.operation("workflow", "methods", filter, false).await?;
    assert!(list["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["key"] != scoped["id"]));
    assert!(f
        .operation(
            "workflow",
            "compare_methods",
            json!({"project_id":other["project_id"],"before":scoped,"after":copy}),
            false
        )
        .await
        .is_err());
    Ok(())
}
