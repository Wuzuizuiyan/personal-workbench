//! Source events remain owned by another provider. The review plugin uses
//! only explicitly visible history; private payloads must not propagate.
use super::*;

#[path = "update_tests.rs"]
mod update_tests;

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
async fn a_shared_todo_does_not_merge_independent_runs() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let task = f.task()?;
    let begin = f.workflow("begin", &task, handoff(), true).await?;
    assert!(!begin.to_string().contains("工作台待办状态为 todo"));
    assert_eq!(begin["quality"]["status"], "unavailable");
    let opening = f.workflow("audit", &task, json!({}), false).await?;
    for dimension in [
        "understanding",
        "boundary",
        "execution",
        "verification",
        "learning",
    ] {
        assert_eq!(
            opening["dimensions"][dimension]["status"], "insufficient",
            "{dimension}"
        );
    }
    assert_eq!(opening["history_search"], "unavailable");
    assert_eq!(opening["user_corrections"], Value::Null);
    let checked = check_handoff(&f, &task, &begin).await?;
    let finish = json!({"head":checked["head"],"result":"已核对"});
    f.workflow("finish", &task, finish, true).await?;
    let outside = {
        let c = f.host.access()?;
        todos::set_status(&c.context(), task["work_id"].as_str().unwrap(), "doing")?;
        let input = json!({"project_id":task["project_id"],"todo_id":task["work_id"],
            "origin":{"goal":"独立接手","authorization":"核实"},
            "event":{"actor":"外部会话","kind":"start","state":"running","summary":"重新核对"}});
        runs::start(&c.context(), "client", serde_json::from_value(input)?)?
    };
    let status = f.workflow("catalog", &task, json!({}), false).await?;
    let c = &status["connection"];
    assert_eq!(c["source"], "mixed");
    assert_eq!(c["state"], "unknown");
    assert_eq!(c["run_id"], begin["run_id"]);
    assert_eq!(c["run_state"], "completed");
    assert_eq!(c["external_run_id"], outside.run_id);
    assert_eq!(c["external_state"], "running");
    let filter = json!({"project_id":task["project_id"]});
    let page = f.operation("workflow", "view", filter, false).await?;
    let html = page.as_str().unwrap();
    assert!(html.contains("外部执行待核对"));
    assert!(html.contains(&outside.run_id) && html.contains(begin["run_id"].as_str().unwrap()));
    Ok(())
}

async fn matches(f: &Fixture, project: &Value, kind: &str) -> Result<Value> {
    let query = json!({"project_id":project,"task_type":kind});
    Ok(f.operation("retrospective", "match", query, false).await?["items"].clone())
}

fn enable_peer(f: &Fixture, hash: &str, enabled: bool) -> Result<()> {
    set_enabled(
        &*f.host.access()?,
        &f.host.db_path,
        "retrospective",
        hash,
        enabled,
    )?;
    Ok(())
}

async fn coverage(f: &Fixture, item: &Value) -> Result<Value> {
    let id = json!({"change_id":item["change_id"]});
    Ok(f.operation("retrospective", "change", id, false).await?["coverage"].clone())
}

async fn check_sample(
    f: &Fixture,
    item: &Value,
    id: &Value,
    revision: u64,
    reminders: Option<u64>,
) -> Result<()> {
    let c = coverage(f, item).await?;
    for n in ["eligible", "matched", "checked"] {
        assert_eq!(c[n], 1, "{n}: {c}");
    }
    // The missing version was explicitly excluded only after the first proposal.
    for n in ["first", "exempt", "pending", "missing"] {
        assert_eq!(c[n], 0, "{n}: {c}");
    }
    assert_eq!(c["user"], u64::from(reminders.is_some()));
    assert_eq!(c["rows"].as_array().unwrap().len(), 1);
    let row = &c["rows"][0];
    assert_eq!(row["run_id"], *id);
    assert_eq!(row["revision"], revision);
    assert_eq!(row["reminders"], json!(reminders));
    assert!(!row.to_string().contains("接手人另一个账号"));
    Ok(())
}

async fn adopt_scope(f: &Fixture, project: &Value) -> Result<Value> {
    let run = publish_execution(f, project, "核对交接清单")?;
    let fact = observe(f, &run, "复核人", 2).await?;
    let suggestion = json!({"cases":[fact["case"]],"kind":"simplify",
        "before":"逐份复制原件","after":"只列材料入口和版本","reason":"交接需要可追溯",
        "impact":"不重复保存正文","counterexample":"临时材料需另存",
        "application":{"task_type":"handoff","when":["deliver"],"required":["材料","版本"]}});
    let idea = f
        .operation("retrospective", "suggest", suggestion, true)
        .await?;
    let id = &idea["change_id"];
    let change = json!({"change_id":id,"expected_revision":1});
    let pending = f
        .operation("retrospective", "request_decision", change, true)
        .await?;
    let request = &pending["request"];
    for key in ["handoff", "deliver", "材料", "版本"] {
        assert!(request["context"].as_str().unwrap().contains(key));
    }
    assert_eq!(matches(f, project, "handoff").await?, json!([]));
    let resolution = "采纳\n已核对范围";
    workbench_core::domain::decisions::resolve(
        &f.host.access()?.context(),
        request["id"].as_str().unwrap(),
        resolution,
        false,
    )?;
    // A decision alone does not establish that the new check is in use.
    assert_eq!(matches(f, project, "handoff").await?, json!([]));
    let adoption = json!({"change_id":id,"expected_revision":2,
        "resolution":resolution,"actor":"复核人","proof":"交接目录已启用"});
    let mut changed = adoption.clone();
    changed["method"] = run["method"].clone();
    assert!(f
        .operation("retrospective", "adopted", changed, true)
        .await
        .is_err());
    let active = f
        .operation("retrospective", "adopted", adoption, true)
        .await?;
    let items = matches(f, project, "handoff").await?;
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["change_id"], *id);
    assert_eq!(items[0]["source"], request["id"]);
    assert_eq!(items[0]["version"], active["revision"]);
    assert_eq!(items[0]["basis"], active["adoption"]["proof"]);
    assert_eq!(items[0]["required"], idea["application"]["required"]);
    assert_eq!(items[0]["counterexamples"], idea["counterexamples"]);
    assert!(!items.to_string().contains("unpublished"));
    Ok(items[0].clone())
}

fn handoff() -> Value {
    json!({"task_type":"handoff","goal":"整理交接","why":"换人可以接续","acceptance":"交接可查","next":"核对交接"})
}

async fn check_handoff(f: &Fixture, task: &Value, v: &Value) -> Result<Value> {
    assert_eq!(v["can_finish"], false);
    let read = f.workflow("resume", task, json!({}), false).await?;
    assert_eq!(read["run_id"], v["run_id"]);
    assert_eq!(read["effective"]["goal"], "整理交接");
    let proof = json!({"head":read["head"],"summary":"复查交接记录","deliverable":1,
        "alignment":"从原待办可找回接手所需记录","next":"交付",
        "evidence":["从原待办重读后执行编号一致，仍可查到整理交接目标"]});
    f.workflow("progress", task, proof, true).await
}

async fn review_delivery(f: &Fixture, task: &Value, v: &Value, findings: &str) -> Result<Value> {
    let ask = json!({"head":v["head"],"question":"本次交接能否使用？"});
    let request = f.workflow("request_review", task, ask, true).await?;
    let review = json!({"project_id":task["project_id"],"work_id":task["work_id"],"head":request["head"],
        "actor":"接手人","passed":true,"findings":findings});
    f.operation("workflow", "submit_review", review, true).await
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn adoption_is_scoped_and_does_not_rewrite_older_runs() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let hash = f.install("retrospective")?;
    let task = f.task()?;
    let project = &task["project_id"];
    let old = f.workflow("begin", &task, handoff(), true).await?;
    assert_eq!(old["quality"]["status"], "none");
    let item = adopt_scope(&f, project).await?;
    let other = projects::create(&f.host.access()?.context(), "独立项目", "#286441", None)?;
    assert_eq!(matches(&f, &json!(other.id), "handoff").await?, json!([]));
    assert_eq!(matches(&f, project, "handoffs").await?, json!([]));
    let now = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(now["quality"]["items"], json!([]));
    assert_eq!(now["head"], old["head"]);
    let checked = check_handoff(&f, &task, &now).await?;
    let done = json!({"head":checked["head"],"run_id":old["run_id"],"result":"已交接"});
    let first = f.workflow("finish", &task, done.clone(), true).await?;
    assert_eq!(first["audit"]["attempts_count"], 1);
    assert_ne!(
        first["audit"]["dimensions"]["verification"]["status"],
        "observed"
    );
    // Retrying the same task cannot erase its previous receipt or add another todo.
    todos::set_status(
        &f.host.access()?.context(),
        task["work_id"].as_str().unwrap(),
        "doing",
    )?;
    let mut retry = handoff();
    retry["retry"] = json!(true);
    let next = f.workflow("begin", &task, retry, true).await?;
    assert_ne!(next["run_id"], old["run_id"]);
    f.workflow("finish", &task, done, true).await?;
    let current = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(current["head"], next["head"]);
    assert_eq!(current["task_status"], "doing");
    let cancel = json!({"head":next["head"],"outcome":"cancelled","reason":"暂缓第二次移交","next":"保留旧件"});
    let stopped = f.workflow("stop", &task, cancel, true).await?;
    assert_eq!(stopped["audit"]["attempts_count"], 2);
    assert_eq!(stopped["audit"]["incomplete"], true);
    assert!(stopped["audit"]["markdown"]
        .as_str()
        .unwrap()
        .contains("暂缓第二次移交"));
    // The selected attempt owns its feedback cursor. Both queries export one task audit.
    let note = json!({"run_id":old["run_id"],"feedback_id":"add-summary","expected_revision":0,
        "origin":"new_request","source":"复看首次交接后提出","correction":"后续需要简版"});
    f.workflow("feedback", &task, note, true).await?;
    let original = f
        .workflow("audit", &task, json!({"run_id":old["run_id"]}), false)
        .await?;
    let latest = f.workflow("audit", &task, json!({}), false).await?;
    assert_eq!(original["requested_run"]["delivered"], true);
    assert_eq!(original["feedback_revision"], 1);
    assert_eq!(latest["feedback_revision"], 0);
    assert_eq!(latest["delivered"], false);
    for field in ["delivered", "result", "claims", "dimensions", "markdown"] {
        assert_eq!(original[field], latest[field], "{field}");
    }
    assert_eq!(original["revision"], first["audit"]["revision"]);
    assert_eq!(original["task_id"], stopped["audit"]["task_id"]);
    // Neither work begun before adoption nor an interrupted attempt is a sample.
    assert_eq!(coverage(&f, &item).await?["eligible"], 0);
    let interrupted = json!({"project_id":project,"run_id":next["run_id"]});
    assert!(f
        .operation("retrospective", "observe_run", interrupted, true)
        .await
        .is_err());
    // A later completed attempt belongs in the denominator even when the peer was absent.
    enable_peer(&f, &hash, false)?;
    tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
    let mut retry = handoff();
    retry["retry"] = json!(true);
    let missed = f.workflow("begin", &task, retry.clone(), true).await?;
    assert_eq!(missed["quality"]["status"], "unavailable");
    let checked = check_handoff(&f, &task, &missed).await?;
    let close = json!({"head":checked["head"],"result":"独立完成移交"});
    let closed = f.workflow("finish", &task, close, true).await?;
    assert_eq!(closed["current"]["state"], "已交付");
    assert_eq!(closed["retrospective"]["saved"], false);
    enable_peer(&f, &hash, true)?;
    let pending = coverage(&f, &item).await?;
    assert_eq!(pending["eligible"], 1, "{pending}");
    assert_eq!(pending["pending"], 1);
    // A subsequent authorized start repairs the old receipt without another finish.
    todos::set_status(
        &f.host.access()?.context(),
        task["work_id"].as_str().unwrap(),
        "doing",
    )?;
    let resumed = f.workflow("begin", &task, retry, true).await?;
    let recovered = &resumed["recovered_observation"];
    assert_eq!(recovered["saved"], true, "{recovered}");
    assert_eq!(recovered["run_id"], missed["run_id"]);
    assert_eq!(
        recovered["request_id"],
        closed["retrospective"]["request_id"]
    );
    assert_ne!(resumed["run_id"], missed["run_id"]);
    let gap = coverage(&f, &item).await?;
    assert_eq!(gap["rows"][0]["run_id"], missed["run_id"]);
    assert_eq!(gap["missing"], 1);
    assert_eq!(gap["checked"], 0);
    assert_eq!(gap["pending"], 0);
    let retire = json!({"change_id":item["change_id"],"expected_revision":item["version"],
        "reason":"交接方式已变更","actor":"复核人"});
    f.operation("retrospective", "retire", retire, true).await?;
    assert_eq!(matches(&f, project, "handoff").await?, json!([]));
    let prior = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(prior["quality"]["status"], "changed");
    assert_eq!(prior["quality"]["items"][0]["change_id"], item["change_id"]);
    assert_eq!(prior["quality"]["items"][0]["active"], false);
    Ok(())
}

fn audit_export(a: &Value) -> Result<&str> {
    let md = a["markdown"].as_str().unwrap();
    let (front, body) = md
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    for field in [
        "task_id",
        "task_type",
        "feedback_revision",
        "user_corrections",
        "violations_total",
        "history_search",
    ] {
        let prefix = format!("{field}: ");
        let raw = front
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(raw)?, a[field], "{field}");
    }
    for group in a["dimensions"].as_object().unwrap().values() {
        assert!(body.contains(group["label"].as_str().unwrap()));
    }
    Ok(body)
}

async fn late_feedback(
    f: &Fixture,
    task: &Value,
    item: &Value,
    done: &Value,
    hash: &str,
) -> Result<()> {
    let audit = &done["audit"];
    assert_eq!(audit["task_id"], task["work_id"]);
    assert_eq!(audit["run_id"], done["run_id"]);
    assert_eq!(audit["feedback_revision"], 0);
    assert_eq!(audit["user_corrections"], Value::Null);
    let body = audit_export(audit)?;
    for text in [
        "移交原件链接",
        "移交目录入口",
        "移交归档链接",
        "已重新从直链取回原件",
    ] {
        assert!(body.contains(text), "missing {text} in {body}");
    }
    let resume = f.workflow("resume", task, json!({}), false).await?;
    assert_eq!(resume["audit"], *audit);
    let extra = json!({"run_id":done["run_id"],"feedback_id":"new-format","expected_revision":0,
        "origin":"new_request","source":"下一版还想要便携格式","correction":"新增一种格式"});
    let added = f.workflow("feedback", task, extra, true).await?;
    assert_eq!(added["revision"], 1);
    assert_eq!(added["audit"]["user_corrections"], Value::Null);
    assert_eq!(
        added["audit"]["violations_total"],
        audit["violations_total"]
    );
    let issue = json!({"run_id":done["run_id"],"feedback_id":"missing-read-access","expected_revision":1,
        "origin":"user","source":"接手人另一个账号无法访问","correction":"原签回只覆盖单一账号",
        "dimension":"verification","cause":"structure","patch":"交接时核对接收范围",
        "change_id":item["change_id"],"version":item["version"],
        "event_revision":done["quality"]["checkpoints"][2]["revision"]});
    let result = f.workflow("feedback", task, issue.clone(), true).await?;
    assert_eq!(result["revision"], 2);
    assert_eq!(
        result["retrospective"]["saved"], true,
        "{}",
        result["retrospective"]
    );
    check_sample(f, item, &done["run_id"], 2, Some(1)).await?;
    assert_eq!(
        f.workflow("feedback", task, issue.clone(), true).await?["revision"],
        2
    );
    let mut changed = issue;
    changed["correction"] = json!("更换同号内容");
    assert!(f.workflow("feedback", task, changed, true).await.is_err());
    let current = f.workflow("audit", task, json!({}), false).await?;
    assert_eq!(current["feedback_revision"], 2);
    assert_eq!(current["feedback"].as_array().unwrap().len(), 2);
    assert_eq!(current["revision"], audit["revision"]);
    assert_eq!(current["result"], audit["result"]);
    assert_eq!(current["user_corrections"], 1);
    assert_eq!(current["structural_issues"], 1);
    assert_eq!(current["patch_proposals"], 1);
    assert_eq!(current["dimensions"]["verification"]["status"], "violation");
    let revised = audit_export(&current)?;
    assert!(revised.contains("原签回只覆盖单一账号") && revised.contains("移交原件链接"));
    let key = json!({"project_id":task["project_id"],"run_id":done["run_id"]});
    let facts = f
        .operation("workflow", "audit_facts", key.clone(), false)
        .await?;
    assert_eq!(facts["revision"], 2);
    assert_eq!(facts["feedback"][1]["change_id"], item["change_id"]);
    for private in ["接手人另一个账号", "原签回只覆盖", "核对接收范围"] {
        assert!(!facts.to_string().contains(private));
    }
    // A later clarification revises attribution without erasing the original report.
    let clarify = json!({"run_id":done["run_id"],"feedback_id":"scope-confirmed","expected_revision":2,
        "supersedes":2,"origin":"new_request","source":"回查交接约定，最初只含一个账号",
        "correction":"第二个账号是新增要求","dimension":"verification"});
    enable_peer(f, hash, false)?;
    let replaced = f.workflow("feedback", task, clarify.clone(), true).await?;
    assert_eq!(replaced["retrospective"]["saved"], false);
    let final_audit = &replaced["audit"];
    assert_eq!(final_audit["feedback_revision"], 3);
    assert_eq!(final_audit["feedback"][1]["superseded_by"], 3);
    assert_eq!(final_audit["user_corrections"], Value::Null);
    assert_eq!(final_audit["violations_total"], audit["violations_total"]);
    let body = audit_export(final_audit)?;
    assert!(body.contains("第二个账号是新增要求") && body.contains("原签回只覆盖单一账号"));
    let facts = f
        .operation("workflow", "audit_facts", key.clone(), false)
        .await?;
    assert_eq!(facts["revision"], 3);
    assert!(facts["feedback"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["origin"] != "user"));
    enable_peer(f, hash, true)?;
    // A stale peer result must not be read as the current finding. Reads never submit.
    let stale = coverage(f, item).await?;
    assert_eq!(stale["pending"], 1, "{stale}");
    assert_eq!(stale["user"], 0);
    f.workflow("resume", task, json!({}), false).await?;
    let before = f
        .operation("retrospective", "observation", key.clone(), false)
        .await?;
    assert_eq!(before["revision"], 2);
    let repaired = f.workflow("feedback", task, clarify, true).await?;
    assert_eq!(repaired["revision"], 3);
    assert_eq!(
        repaired["retrospective"]["request_id"],
        replaced["retrospective"]["request_id"]
    );
    // A caller's claimed revision cannot replace the feedback held by the approved workflow.
    let mut claim = key.clone();
    claim["audit"] = json!({"revision":99,"feedback":[]});
    let duplicate = f
        .operation("retrospective", "observe_run", claim, true)
        .await?;
    assert_eq!(duplicate["revision"], 3);
    let after = f
        .operation("retrospective", "observation", key, false)
        .await?;
    assert_eq!(after["revision"], 3, "{after}");
    check_sample(f, item, &done["run_id"], 3, None).await?;
    let c = f.host.access()?;
    let project = task["project_id"].as_str();
    let tasks = todos::list_all_filtered(&c, None, project, true, None)?;
    assert_eq!(tasks.items.len(), 1);
    assert_eq!(tasks.items[0].id, task["work_id"]);
    assert!(tasks.items[0].done);
    assert_eq!(
        workbench_core::domain::decisions::list(&c, None, project, None)?
            .items
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn adopted_scope_is_checked_before_delivery() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let hash = f.install("retrospective")?;
    let task = f.task()?;
    let mut item = adopt_scope(&f, &task["project_id"]).await?;
    // Adoption and run timestamps are stored at second precision.
    tokio::time::sleep(std::time::Duration::from_millis(1050)).await;
    let mut agreement = handoff();
    agreement["stage"] = json!("implement");
    agreement["restatement"] =
        json!({"why":"移交原件","users":"接手人","outcome":"可追溯","scope":"本次交接"});
    agreement["confirmation"] = json!("范围无误，请实施");
    let begin = f.workflow("begin", &task, agreement, true).await?;
    let progress = json!({"head":begin["head"],"deliverable":1,"summary":"核对交接范围",
        "alignment":"接手人可回查","next":"复核","evidence":["在接手人账号已核对交接目录"]});
    let start = f.workflow("progress", &task, progress, true).await?;
    assert_eq!(
        start["quality"]["status"], "matched",
        "{}",
        start["quality"]
    );
    item["active"] = json!(true);
    assert_eq!(start["quality"]["items"][0], item);
    let finish = |v: &Value| json!({"head":v["head"],"result":"移交目录入口"});
    assert!(f
        .workflow("finish", &task, finish(&start), true)
        .await
        .is_err());
    let action = |v: &Value| json!({"head":v["head"],"intent":"deliver","action":"移交目录入口","deliverable":1});
    let mut proposal = action(&start);
    proposal["proposal"] = json!("移交原件链接");
    proposal["origin"] = json!("first");
    proposal["checks"] = json!([{"change_id":item["change_id"],"version":item["version"],
        "covered":[{"item":"材料","evidence":"归档目录已核对原件链接"}]}]);
    let first = f
        .workflow("checkpoint", &task, proposal.clone(), true)
        .await?;
    let record = &first["quality"]["checkpoints"][0];
    assert_eq!(record["passed"], false);
    assert_eq!(record["checks"][0]["missing"], json!(["版本"]));
    let gap = &first["quality"]["pending"][0];
    assert_eq!(gap["reason"], "检查尚有遗漏");
    assert_eq!(gap["missing"], json!(["版本"]));
    let deny = f.workflow("check", &task, action(&first), false).await?;
    assert_eq!(deny["allowed"], false);
    assert!(f
        .workflow("finish", &task, finish(&first), true)
        .await
        .is_err());
    proposal["head"] = first["head"].clone();
    proposal["origin"] = json!("self");
    proposal["checks"][0]["exceptions"] = json!([{"item":"版本"}]);
    assert!(f
        .workflow("checkpoint", &task, proposal.clone(), true)
        .await
        .is_err());
    let source = "本人明确本次只交材料链接，版本另行处理";
    proposal["proposal"] = json!("移交目录入口");
    proposal["origin"] = json!("user");
    proposal["source"] = json!(source);
    proposal["checks"][0]["exceptions"][0]["source"] = json!(source);
    let mut stale = proposal.clone();
    stale["checks"][0]["version"] = json!(1);
    assert!(f.workflow("checkpoint", &task, stale, true).await.is_err());
    f.workflow("checkpoint", &task, proposal.clone(), true)
        .await?;
    let resume = f.workflow("resume", &task, json!({}), false).await?;
    let records = &resume["quality"]["checkpoints"];
    assert_eq!(records[0], *record);
    assert_eq!(records[1]["passed"], true);
    assert_eq!(records[1]["checks"][0]["exceptions"][0]["source"], source);
    let allow = f.workflow("check", &task, action(&resume), false).await?;
    assert_eq!(allow["allowed"], true, "{allow}");
    let mut other = action(&resume);
    other["action"] = json!("另交材料全文");
    assert_eq!(
        f.workflow("check", &task, other, false).await?["allowed"],
        false
    );
    let mut wider = finish(&resume);
    wider["result"] = json!("移交全部材料及版本");
    assert!(f.workflow("finish", &task, wider, true).await.is_err());
    enable_peer(&f, &hash, false)?;
    let revoked = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(revoked["quality"]["status"], "unavailable");
    assert_eq!(revoked["quality"]["checkpoints"][1]["valid"], false);
    assert!(f
        .workflow("finish", &task, finish(&resume), true)
        .await
        .is_err());
    enable_peer(&f, &hash, true)?;
    let accepted = review_delivery(&f, &task, &resume, "从目录可取原件").await?;
    assert_eq!(
        f.workflow("check", &task, action(&accepted), false).await?["allowed"],
        true
    );
    // Changing only the delivery, after sign-off, must invalidate the earlier review.
    proposal["head"] = accepted["head"].clone();
    proposal["origin"] = json!("self");
    proposal["proposal"] = json!("移交归档链接");
    proposal["checks"][0]["covered"][0]["evidence"] = json!("入口换为归档直链");
    let changed = f.workflow("checkpoint", &task, proposal, true).await?;
    assert_eq!(changed["review"]["stale"], true);
    assert_eq!(
        f.workflow("check", &task, action(&changed), false).await?["allowed"],
        false
    );
    let mut result = json!({"head":changed["head"],"result":"移交归档链接"});
    assert!(f
        .workflow("finish", &task, result.clone(), true)
        .await
        .is_err());
    let fresh = review_delivery(&f, &task, &changed, "已重新从直链取回原件").await?;
    result["head"] = fresh["head"].clone();
    let delivered = f.workflow("finish", &task, result.clone(), true).await?;
    assert_eq!(delivered["current"]["state"], "已交付");
    assert_eq!(
        delivered["retrospective"]["saved"], true,
        "{}",
        delivered["retrospective"]
    );
    check_sample(&f, &item, &delivered["run_id"], 0, None).await?;
    // Simulate a lost finish response with an exact retry, including the original head.
    let replayed = f.workflow("finish", &task, result, true).await?;
    assert_eq!(replayed["audit"], delivered["audit"]);
    let claim = &delivered["audit"]["claims"][0];
    assert_eq!(claim["evidence"], start["current"]["evidence"][0]);
    assert_eq!(claim["revision"], start["revision"]);
    assert_eq!(claim["run_id"], start["run_id"]);
    late_feedback(&f, &task, &item, &delivered, &hash).await?;
    Ok(())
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
