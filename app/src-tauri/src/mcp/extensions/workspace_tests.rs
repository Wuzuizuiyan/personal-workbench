//! Uses public distribution files at test time and a fresh workbench per test.
//! No personal data, approvals or package code enter the product binary.
use super::*;
use workbench_core::domain::{projects, runs, todos};

#[path = "method_tests.rs"]
mod method_tests;
#[path = "procedure_tests.rs"]
mod procedure_tests;
#[path = "retrospective_tests.rs"]
mod retrospective_tests;

fn install_peer(f: &Fixture, id: &str, props: Value, module: &str) -> Result<String> {
    let root = f.dir.with_file_name(id);
    fs::create_dir_all(&root)?;
    let mut extension = json!({"api":2,"guide":"guide.md","module":"entry.mjs","modules":["entry.mjs"],
       "assets":["index.html","guide.md"]});
    extension
        .as_object_mut()
        .unwrap()
        .extend(props.as_object().unwrap().clone());
    let manifest =
        json!({"name":id,"title":id,"version":"1.0","entry":"index.html","extension":extension});
    for (name, content) in [
        ("entry.mjs", module),
        ("guide.md", "仅供隔离验证"),
        ("index.html", "<p>测试</p>"),
    ] {
        fs::write(root.join(name), content)?;
    }
    fs::write(root.join("manifest.json"), manifest.to_string())?;
    let db = &f.host.db_path;
    let hash = inspect(&*f.host.access()?, db, id)?.fingerprint;
    set_enabled(&*f.host.access()?, db, id, &hash, true)?;
    Ok(hash)
}

#[tokio::test]
async fn delegation_checks_both_sides_and_deduplicates_writes() -> Result<()> {
    let f = Fixture::new();
    let target = install_peer(
        &f,
        "target",
        json!({
            "storage_version":1,"read":["store_get","list_projects"],"write":["store_commit"],
            "actions":[{"name":"save","description":"保存","write":true,"callers":["source"]},
               {"name":"projects","description":"项目","write":false,"callers":["source"]},
               {"name":"closed","description":"未开放","write":false}]
        }),
        r#"export async function invoke(port,assets,action,p){
       if(action==='projects') return port.call('list_projects',{});
       if(action==='closed')return 'closed';
       return port.call('store_commit',{records:[{collection:'data',key:'k',expected_revision:0,title:'写入',body:p}]});
    }"#,
    )?;
    let _ = install_peer(
        &f,
        "source",
        json!({
            "read":["call_plugin","get_receipt"],"write":["run_plugin"],
            "imports":[{"plugin_id":"target","action":"save","version":"1.0","write":true},
               {"plugin_id":"target","action":"projects","version":"1.0","write":false},
               {"plugin_id":"target","action":"closed","version":"1.0","write":false}],
            "actions":[{"name":"post","description":"提交","write":true},{"name":"lookup","description":"读取","write":false}]
        }),
        r#"export async function invoke(port,assets,action,p){
        if(p.receipt)return port.call('get_receipt',{request_id:p.receipt});
        return port.call(action==='post'?'run_plugin':'call_plugin',p);
    }"#,
    )?;
    let request =
        json!({"plugin_id":"target","action":"save","params":{"field":7},"request_id":"first"});
    let first = f.operation("source", "post", request.clone(), true).await?;
    assert_eq!(first["state"], "completed");
    assert_eq!(first["result"]["items"][0]["revision"], 1);
    let same = f.operation("source", "post", request.clone(), true).await?;
    assert_eq!(first, same);
    let fetched = f
        .operation("source", "lookup", json!({"receipt":"first"}), false)
        .await?;
    assert_eq!(first, fetched);
    for action in ["projects", "closed"] {
        assert!(f
            .operation(
                "source",
                "lookup",
                json!({"plugin_id":"target","action":action,"params":{}}),
                false
            )
            .await
            .is_err());
    }
    let db = &f.host.db_path;
    fs::write(
        f.dir.with_file_name("source").join("guide.md"),
        "调用方新版本",
    )?;
    let new_hash = inspect(&*f.host.access()?, db, "source")?.fingerprint;
    set_enabled(&*f.host.access()?, db, "source", &new_hash, true)?;
    let limited = f
        .operation("source", "lookup", json!({"receipt":"first"}), false)
        .await?;
    assert_eq!(limited["restricted"], true);
    assert!(limited.get("result").is_none());
    assert!(f
        .operation("source", "post", request.clone(), true)
        .await
        .is_err());
    set_enabled(&*f.host.access()?, db, "target", &target, false)?;
    assert!(f.operation("source", "post", request, true).await.is_err());
    let export = export_user_data(db, "target")?;
    let data: Value = serde_json::from_slice(&fs::read(export["path"].as_str().unwrap())?)?;
    assert_eq!(data["records"][0]["body"]["field"], 7);
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn independent_package_uses_controls_and_retains_user_data() -> Result<()> {
    let f = Fixture::new();
    let hash = f.install("library")?;
    let task = f.task()?;
    let db = f.host.db_path.clone();
    let (cfg_db, cfg_hash) = (db.clone(), hash.clone());
    tokio::task::spawn_blocking(move || -> Result<()> {
        let panel = configure(cfg_db.clone(), "library", &cfg_hash, None, json!({}))?;
        let rev = panel["revision"].as_str().unwrap().to_owned();
        let saved = configure(
            cfg_db.clone(),
            "library",
            &cfg_hash,
            Some(rev),
            json!({"id":"limit","values":{"limit":"10"}}),
        )?;
        assert_ne!(panel["revision"], saved["revision"]);
        assert_eq!(
            crate::mcp::extensions::settings::read(&cfg_db, "library")?["limit"],
            10
        );
        Ok(())
    })
    .await??;
    let input = json!({"plugin_id":"library","expected":hash,"action":"capture","request_id":"capture1",
          "params":{"project":task["project_id"],"purpose":"可追溯的用途","locator":"reference/brief","title":"可复用资料"}});
    let user_call = |args| {
        let db = db.clone();
        tokio::task::spawn_blocking(move || run_control(&db, args, true))
    };
    let first = user_call(input.clone()).await??;
    let second = user_call(input.clone()).await??;
    assert_eq!(first, second);
    let object = &first["result"]["object"];
    let page = f.operation("library", "view", json!({}), false).await?;
    assert!(page.as_str().unwrap().contains("可复用资料"));
    let record = lookup(&db, "describe_object", json!({"object":object}), None)?;
    assert_eq!(record["related"]["completed_runs"], 1);
    let key = object["id"].clone();
    let original = read_user_data(
        &db,
        "read_plugin_record",
        &json!({"plugin_id":"library","collection":"sources","key":key}),
    )?;
    assert_eq!(original["body"]["purpose"], "可追溯的用途");
    let pkg = crate::backup::pre_upgrade_backup(&db)?;
    let preview = crate::backup::preview_backup(&db, &pkg)?;
    assert!(preview.can_restore);
    let mut next = input.clone();
    next["request_id"] = json!("capture2");
    next["params"]["expected_revision"] = json!("1");
    next["params"]["purpose"] = json!("修改用途");
    assert_eq!(user_call(next).await??["result"]["revision"], 2);
    let restored = crate::backup::restore_backup(
        &db,
        &pkg,
        &preview.package_sha256,
        "plugin-test",
        std::time::Duration::from_secs(20),
        None,
    )?;
    assert_eq!(restored.status, "restored");
    assert_eq!(export_user_data(&db, "library")?["versions"], 1);
    set_enabled(&*f.host.access()?, &db, "library", &hash, false)?;
    assert!(user_call(input).await?.is_err());
    assert_eq!(
        lookup(&db, "describe_object", json!({"object":object}), None)?["availability"],
        "provider_unavailable"
    );
    fs::rename(
        f.dir.with_file_name("library"),
        f._temp.path().join("removed"),
    )?;
    assert_eq!(export_user_data(&db, "library")?["versions"], 1);
    let history = read_user_data(&db, "plugin_receipt", &json!({"request_id":"capture1"}))?;
    assert_eq!(history, first);
    Ok(())
}

impl Fixture {
    pub(super) fn install(&self, id: &str) -> Result<String> {
        let dest = self.dir.with_file_name(id);
        fs::create_dir(&dest)?;
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .join(id);
        let manifest: Value = serde_json::from_slice(&fs::read(src.join("manifest.json"))?)?;
        for key in ["modules", "assets"] {
            for item in manifest["extension"][key].as_array().unwrap() {
                let name = item.as_str().unwrap();
                assert_eq!(Path::new(name).components().count(), 1);
                fs::copy(src.join(name), dest.join(name))?;
            }
        }
        fs::copy(src.join("manifest.json"), dest.join("manifest.json"))?;
        let db = &self.host.db_path;
        let version = inspect(&*self.host.access()?, db, id)?.fingerprint;
        set_enabled(&*self.host.access()?, db, id, &version, true)?;
        Ok(version)
    }

    fn task(&self) -> Result<Value> {
        let conn = self.host.access()?;
        let ctx = conn.context();
        let project = projects::create(&ctx, "本地验证", "#286441", None)?;
        let todo = todos::create(
            &ctx,
            &todos::NewTodo {
                project_id: Some(project.id.clone()),
                title: "任务交接".into(),
                note: Some("原始手写说明".into()),
                ..Default::default()
            },
        )?;
        Ok(json!({"project_id":project.id,"work_id":todo.id}))
    }

    async fn operation(&self, id: &str, action: &str, params: Value, write: bool) -> Result<Value> {
        invoke(self.host.clone(), id.into(), action.into(), params, write).await
    }
    async fn workflow(
        &self,
        action: &str,
        base: &Value,
        args: Value,
        write: bool,
    ) -> Result<Value> {
        let mut params = base.clone();
        params
            .as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        if write {
            params["actor"] = json!("执行者");
        }
        self.operation("workflow", action, params, write).await
    }
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn discovery_budget() -> Result<()> {
    use workbench_core::domain::catalog as objects;
    let f = Fixture::new();
    let hash = f.install("workflow")?;
    let db = &f.host.db_path;
    let request = json!({"query":"接手","capabilities_only":true});
    // Compare a single full directory read with the compact query on the
    // same installed packages. Drop fields not present in the legacy response.
    let mut full = catalog(&f.host, None)?;
    for a in full["items"][0]["actions"].as_array_mut().unwrap() {
        let a = a.as_object_mut().unwrap();
        a.remove("capability");
        a.remove("keywords");
    }
    let previous = serde_json::to_vec(&full)?.len();
    let backup = lookup(
        db,
        "discover",
        json!({"query":"create_full_backup","capabilities_only":true}),
        None,
    )?;
    assert_eq!(backup["items"][0]["object"]["source"], "mcp");
    assert_eq!(backup["items"][0]["authorized_for_task"], false);
    let found = lookup(db, "discover", request.clone(), None)?;
    let today = serde_json::to_vec(&found)?.len();
    let key = &found["items"][0]["object"];
    assert_eq!(key["id"], "resume");
    assert!(today < previous && today <= 4096);
    let one = lookup(db, "describe_object", json!({"object":key}), None)?;
    assert_eq!(one["access"], "package_approved");
    assert_eq!(one["authorized_for_task"], false);
    assert_eq!(
        one["item"]["metadata"]["capability"]["inputs"][0],
        "project_id"
    );
    let c = f.host.access()?;
    let hint = entry(&c, db);
    assert!(hint.len() <= 1080 && hint.contains("授权"));
    let mut env = super::super::discovery::environment(&c, db, None);
    for n in 0..60 {
        let mut unrelated = env.actions[0].clone();
        unrelated.title = format!("无关条目{n}");
        unrelated.summary = "无关功能".into();
        unrelated.object.id = n.to_string();
        unrelated.metadata.keywords.clear();
        env.actions.push(unrelated);
    }
    let extra = objects::discover(&c, &env, &serde_json::from_value(request)?)?;
    assert_eq!(extra, found);
    println!(
        "DISCOVERY_METRICS full={previous}, compact={today}, intro={}, with_extra={}",
        hint.len(),
        serde_json::to_vec(&extra)?.len()
    );
    set_enabled(&c, db, "workflow", &hash, false)?;
    drop(c);
    let absent = lookup(db, "describe_object", json!({"object":key}), None)?;
    assert_eq!(absent["availability"], "missing_or_out_of_scope");
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn workflow_reconnect_preserves_confirmed_scope() -> Result<()> {
    use crate::mcp::{tests::{rpc, start, stop}, WorkbenchMcp};
    let f = Fixture::new();
    let task = f.task()?;
    let db = &f.host.db_path;
    // One connection predates installation, the other is new. Both must see
    // the live grant, the same original execution and the same approved scope.
    let (mut old, old_handle) = start(WorkbenchMcp::new(db.clone(), None)).await;
    let empty = rpc(&mut old, 2, "tools/call", json!({"name":"list_plugin_extensions","arguments":{}})).await;
    assert_eq!(empty["structuredContent"]["result"]["items"],json!([]));
    for id in ["alpha","bravo","charlie"] {
        install_peer(&f,id,json!({"read":["list_projects"],"write":[],
            "hint":"additional entry ".repeat(23).trim(),
            "actions":[{"name":"info","description":"只读","write":false}]}),
            "export function invoke(){return 0}")?;
    }
    f.install("workflow")?;
    let start_record = f.workflow("begin",&task,json!({
        "goal":"让接手人看清任务","why":"减少重复说明","acceptance":"接手人能找到下一步",
        "next":"仅复述","stage":"align","plan_required":true
    }),true).await?;
    let deny = f.workflow("check",&task,json!({
        "head":start_record["head"],"intent":"dispatch","action":"派发实施","deliverable":1
    }),false).await?;
    assert_eq!(deny["allowed"],false);
    let stated = f.workflow("progress",&task,json!({
        "head":start_record["head"],"summary":"已复述","alignment":"等待用户确认",
        "deliverable":1,"next":"等待确认","gate":{"type":"restate","why":"少解释","users":"接手人",
            "outcome":"能接着做","scope":"只制定计划"}
    }),true).await?;
    let plan = f.workflow("progress",&task,json!({
        "head":stated["head"],"summary":"仅制定计划","alignment":"已确认复述",
        "deliverable":1,"next":"提交计划","gate":{"type":"confirm","source":"理解正确，先给计划","allow":"plan"}
    }),true).await?;
    let (mut fresh, new_handle) = start(WorkbenchMcp::new(db.clone(), None)).await;
    for io in [&mut old, &mut fresh] {
        let resource = rpc(io, 3, "resources/read", json!({"uri":"workbench://status"})).await;
        assert!(resource["contents"][0]["text"].as_str().unwrap().contains("workbench://plugin/workflow"));
        let resume = rpc(io, 4, "tools/call", json!({"name":"plugin_query","arguments":{
            "plugin_id":"workflow","action":"resume","params":task
        }})).await;
        let value = &resume["structuredContent"]["result"];
        assert_eq!(value["run_id"],start_record["run_id"]);
        assert_eq!(value["agreement"]["stage"],"plan");
        assert_eq!(value["head"],plan["head"]);
    }
    let forbidden = f.workflow("check",&task,json!({
        "head":plan["head"],"intent":"implement","action":"开始实施","deliverable":1
    }),false).await?;
    assert_eq!(forbidden["allowed"],false);
    let blocked = f.workflow("finish",&task,json!({"head":plan["head"],"result":"不能直接完成"}),true).await;
    assert!(blocked.is_err());
    let c = f.host.access()?;
    let rows = runs::list(&c, &runs::Filter {
        todo_id:Some(task["work_id"].as_str().unwrap().into()),..Default::default()
    })?;
    assert_eq!(rows.items.len(),1);
    assert_eq!(rows.items[0].task_status.as_deref(),Some("doing"));
    drop(c);
    stop(old,old_handle).await;
    stop(fresh,new_handle).await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn workflow_selects_and_transfers_in_one_run() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let task = f.task()?;
    let preview = f
        .workflow("catalog", &task, json!({"goal":"设计角色成长草案"}), false)
        .await?;
    assert_eq!(preview["selection"]["profile"], "design");
    let start = f
        .workflow(
            "begin",
            &task,
            json!({"goal":"设计角色成长草案","why":"验证前期体验","acceptance":"成长反馈可见","next":"对比节奏"}),
            true,
        )
        .await?;
    assert_eq!(start["route"]["next"]["id"], "explore");
    let mut v = start.clone();
    for (id, summary) in [
        ("explore", "比较即时解锁和累计解锁"),
        ("sample", "两关成长表"),
        ("evaluate", "两关内可看到成长反馈"),
    ] {
        v = f
            .workflow(
                "progress",
                &task,
                json!({"head":v["head"],"step":id,"summary":summary,
                    "evidence":["示例表前两行","未覆盖长期平衡"]}),
                true,
            )
            .await?;
    }
    assert_eq!(v["can_finish"], true);
    let switch = json!({"to":"development","collaboration":"solo","reason":"制作可操作示例",
        "solo_basis":{"scope":"设计角色成长草案","reason":"仅对两关草案做离线试验",
            "source":"示例会话第 2 条","quote":"这次可以由你单人完成本任务"},
        "carry":"两关成长表 <draft>","source":"示例用户选定即时解锁，允许制作"});
    let next = f
        .workflow(
            "progress",
            &task,
            json!({"head":v["head"],"switch_profile":switch}),
            true,
        )
        .await?;
    assert_eq!(next["run_id"], start["run_id"]);
    assert_eq!(next["plan"], start["plan"]);
    assert_eq!(next["effective"]["profile"], "development");
    assert_eq!(next["route"]["transfers"][0]["previous"], json!([2, 3, 4]));
    assert_eq!(next["can_finish"], false);
    let filter = json!({"project_id":task["project_id"]});
    let list = f.operation("workflow", "list", filter.clone(), false).await?;
    assert_eq!(list[0]["route"]["next"], "交回实现");
    let html = f.operation("workflow", "view", filter, false).await?;
    let html = html.as_str().unwrap();
    assert!(html.contains("两关成长表 &lt;draft&gt;") && !html.contains("<draft>"));
    let built = f
        .workflow(
            "progress",
            &task,
            json!({"head":next["head"],"summary":"完成两关示例",
                "step":{"id":"build","version":"demo-01"},"evidence":["两关离线样例"]}),
            true,
        )
        .await?;
    assert_eq!(built["can_finish"], false);
    let checked = f
        .workflow(
            "progress",
            &task,
            json!({"head":built["head"],"summary":"已核对两关反馈",
                "step":{"id":"check","version":"demo-01","procedure":"从第一关连续运行两关","limits":"尚未独立验证长期体验"},
                "evidence":["本地运行示例两关可见反馈","单人自查，未独立验收"]}),
            true,
        )
        .await?;
    assert_eq!(checked["acceptance_basis"]["state"], "self_check");
    assert_eq!(checked["can_finish"], true);
    let closed = f
        .workflow(
            "finish",
            &task,
            json!({"head":checked["head"],"result":"两关示例已交付"}),
            true,
        )
        .await?;
    assert_eq!(closed["audit"]["route"]["profile"], "development");
    assert_eq!(closed["audit"]["delivered"], true);
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn workflow_handoff() -> Result<()> {
    let f = Fixture::new();
    let version = f.install("workflow")?;
    let task = f.task()?;
    let begin=f.workflow("begin",&task,json!({"goal":"原始目标","why":"交接时不能变更承诺","acceptance":"从依据回查变更","next":"验证交接","authorization":"实现","basis":["原计划"]}),true).await?;
    let found=f.workflow("observe",&task,json!({"head":begin["head"],"finding":"获得一份外部资料","source":"用户提供","impact":"补充核对依据"}),true).await?;
    assert_eq!(begin["plan"], found["effective"]);
    assert_eq!(found["current"]["next"], "验证交接");
    let progress = json!({"head":found["head"],"summary":"检查交付","alignment":"可追溯","next":"验收","deliverable":1});
    let next = f
        .workflow("progress", &task, progress.clone(), true)
        .await?;
    assert_eq!(next["current"]["deliverable"], "从依据回查变更");
    assert!(f.workflow("progress", &task, progress, true).await.is_err());
    let drift = f
        .workflow(
            "check",
            &task,
            json!({"action":"未经约定的计划","deliverable":2}),
            false,
        )
        .await?;
    assert!(drift["deviation"].is_string());
    let question=f.workflow("ask",&task,json!({"head":next["head"],"question":"是否更改目标？","background":"材料改变了工作量",
        "options":[{"choice":"保留","effect":"原计划继续"},{"choice":"调整","effect":"额外工作"}],"recommend":"保留","because":"原始目标仍能实现",
        "change":{"field":"goal","proposed":"候选目标","reason":"新资料","impact":"改变交付范围","source":"讨论"}}),true).await?;
    let pending = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(pending["effective"]["goal"], "原始目标");
    assert_eq!(pending["changes"][0]["status"], "pending");
    let decided=f.workflow("answer",&task,json!({"head":question["head"],"decision_id":question["decision_id"],"reply":"按调整后目标继续","choice":"adopt","rationale":"核对后确认调整"}),true).await?;
    assert_eq!(decided["plan"]["goal"], "原始目标");
    assert_eq!(decided["effective"]["goal"], "候选目标");
    assert_eq!(decided["pending"], json!([]));
    assert_eq!(decided["can_finish"], false);
    let evidence = json!({"head":decided["head"],"summary":"核对目标调整回执","deliverable":1,
        "alignment":"同时保留原定和调整后的目标","next":"交付",
        "evidence":["记录中的原始目标和候选目标分别保留，待决定已清空"]});
    let checked = f.workflow("progress", &task, evidence, true).await?;
    let delivered = f
        .workflow(
            "finish",
            &task,
            json!({"head":checked["head"],"result":"记录可回查"}),
            true,
        )
        .await?;
    assert_eq!(delivered["current"]["state"], "已交付");
    assert_eq!(delivered["original_note"], "原始手写说明");
    assert_eq!(delivered["audit"]["original_goal"], "原始目标");
    assert_eq!(delivered["audit"]["goal"], "候选目标");
    assert_eq!(delivered["audit"]["delivered"], true);
    assert_eq!(delivered["audit"]["observed_effect"], "unknown");
    let review = f.workflow("audit", &task, json!({}), false).await?;
    assert_eq!(review, delivered["audit"]);
    let c = f.host.access()?;
    set_enabled(&c, &f.host.db_path, "workflow", &version, false)?;
    let recovery = runs::read(
        &c,
        &runs::Read {
            run_id: begin["run_id"].as_str().unwrap().into(),
            after: Some(0),
            limit: None,
        },
        None,
    )?;
    assert_eq!(recovery.origin.goal, "原始目标");
    assert_eq!(recovery.current.goal, "候选目标");
    assert_eq!(recovery.current.state, "completed");
    assert!(recovery
        .history
        .unwrap()
        .iter()
        .any(|r| r.event.kind == "ruling"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires distribution files"]
async fn workflow_decision_receipts_and_closeout() -> Result<()> {
    let f = Fixture::new();
    f.install("workflow")?;
    let task = f.task()?;
    let at = f.workflow("begin", &task, json!({
        "goal":"完成小版本试用","why":"明确谁来补测","acceptance":"能找回行动","next":"核对影响"
    }), true).await?;
    let mut reply = json!({"head":at["head"], "question":"谁验证同时认领？",
        "reply":"我来验证，现在开始", "rationale":"原任务未覆盖此路径",
        "followup":{"kind":"task"}, "todo_title":"验证同一时刻两人认领", "start_now":true});
    let answered = f.workflow("conclude", &task, reply.clone(), true).await?;
    assert_eq!(answered["followup"]["todo_status"], "doing");
    let action = &answered["followup"]["todo_id"];
    assert!(action.is_string());
    reply["head"] = answered["head"].clone();
    let again = f.workflow("conclude", &task, reply, true).await?;
    assert_eq!(&again["followup"]["todo_id"], action);

    let q = f.workflow("ask", &task, json!({
        "head":again["head"], "question":"提示放在何处？", "timing":"wrapup",
        "deliverable":1, "temporary":"暂置于任务旁", "background":"已有文字说明",
        "options":[{"choice":"行内","effect":"方便核对"},{"choice":"详情","effect":"节省空间"}],
        "recommend":"行内","because":"首次试用更直观"
    }), true).await?;
    let review = f.workflow("wrapup", &task, json!({}), false).await?;
    assert_eq!(review["next"]["id"], q["decision_id"]);
    let decided = f.workflow("answer", &task, json!({
        "head":review["head"], "decision_id":q["decision_id"],
        "reply":"保持行内","rationale":"不需要改版","followup":{"kind":"record"}
    }), true).await?;
    let pause = f.workflow("conclude", &task, json!({
        "head":decided["head"], "question":"继续开发吗？", "reply":"暂停，先讨论",
        "rationale":"要重新确认方向","followup":{"kind":"current"}, "pause":true
    }), true).await?;
    assert!(pause["closing"]["items"].as_array().unwrap().is_empty());
    let resumed = f.workflow("resume", &task, json!({}), false).await?;
    assert_eq!(resumed["discussion_only"], true);
    assert_eq!(resumed["current"]["state"], "已暂停");
    let check = f.workflow("check", &task, json!({
        "head":resumed["head"],"intent":"implement","action":"执行制作","deliverable":1
    }), false).await?;
    assert_eq!(check["allowed"], false);
    Ok(())
}
