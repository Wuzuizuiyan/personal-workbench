//! End-to-end upgrade under an isolated test process, real extension host and
//! an in-memory release feed. See scripts/update-pair-test.mjs.
use super::*;
use crate::{
    mcp::{operations, DesktopCallParams},
    updater,
};
use anyhow::Context;

async fn operation(db: &Path, action: &str, params: Value, write: bool) -> Result<Value> {
    let request = DesktopCallParams {
        action: action.to_owned(),
        params: Some(params),
    };
    Ok(operations::call(db.to_owned(), request, write)
        .await
        .map_err(|e| anyhow::anyhow!("{action}: {e:?}"))?
        .0
        .result)
}

fn old(f: &Fixture, id: &str, version: &str) -> Result<()> {
    let input = PathBuf::from(std::env::var("WORKBENCH_TEST_OLD_PLUGINS")?).join(id);
    let dst = f.dir.with_file_name(id);
    fs::create_dir(&dst)?;
    for item in fs::read_dir(input)? {
        let item = item?;
        ensure!(
            item.file_type()?.is_file(),
            "only test fixture files allowed"
        );
        fs::copy(item.path(), dst.join(item.file_name()))?;
    }
    let db = &f.host.db_path;
    let c = f.host.access()?;
    let previous = inspect(&c, db, id)?;
    assert_eq!(previous.version, version);
    set_enabled(&c, db, id, &previous.fingerprint, true)
}

#[tokio::test]
#[ignore = "requires old and current distribution files and a loopback release feed"]
async fn upgrade_distribution_pair_through_desktop_and_mcp() -> Result<()> {
    ensure!(
        std::env::var("WORKBENCH_UPDATE_API_BASE")?.starts_with("http://127.0.0.1:"),
        "requires isolated loopback server"
    );
    for delegated in [true, false] {
        let f = Fixture::new();
        old(&f, "workflow", "2.7.0")?;
        old(&f, "retrospective", "1.1.3")?;
        let db = &f.host.db_path;
        let task = f.task()?;
        let start = f.workflow("begin", &task, handoff(), true).await?;
        let run = publish_execution(&f, &task["project_id"], "保留复盘")?;
        let case = observe(&f, &run, "复核人", 2).await?;
        let prefs = operation(db, "set_update_auto_check", json!({"enabled":false}), true).await?;
        assert_eq!(prefs["auto_check"], false);
        assert!(
            operation(db, "set_update_auto_check", json!({"enabled":true}), false)
                .await
                .is_err()
        );
        let status = operation(db, "check_for_updates", json!({}), true).await?;
        assert_eq!(status["last_error"], Value::Null);
        assert_eq!(
            status["plugin_updates"]
                .as_array()
                .context("updates")?
                .len(),
            2
        );
        let desktop = &status["desktop_update"];
        let saved = operation(
            db,
            "download_desktop_update",
            json!({"version":desktop["version"],"file_name":desktop["file_name"]}),
            true,
        )
        .await?;
        assert_eq!(saved["stage"], "downloaded");
        let mut target =
            json!({"plugin_id":"workflow","version":"2.7.1","file_name":"workflow-2.7.1.zip"});
        let zip = operation(db, "download_plugin_update", target.clone(), true).await?;
        assert_eq!(zip["stage"], "downloaded");
        let pending = if delegated {
            operation(db, "prepare_plugin_update", target, true).await?
        } else {
            target["op"] = json!("prepare");
            updater::window_operation(db.clone(), target).await?
        };
        assert_eq!(pending["items"].as_array().context("pair")?.len(), 2);
        assert_eq!(pending["items"][0]["sha256"], zip["sha256"]);
        let id = &pending["request_id"];
        let params = json!({"request_id":id,"expected":pending["expected"]});
        assert!(operation(db, "install_plugin_update", params.clone(), true)
            .await
            .is_err());
        let mut request = params.clone();
        request["op"] = json!("grant");
        assert!(
            operation(db, "install_plugin_update", request.clone(), true)
                .await
                .is_err()
        );
        let result = if delegated {
            updater::window_operation(db.clone(), request).await?;
            let active = operation(db, "get_update_status", json!({}), false).await?;
            assert_eq!(active["prepared_updates"][0]["status"], "authorized");
            let resumed=operation(db,"prepare_plugin_update",json!({"plugin_id":"retrospective","version":"1.1.4","file_name":"retrospective-1.1.4.zip"}),true).await?;
            assert_eq!(&resumed["request_id"], id);
            assert_eq!(resumed["status"], "authorized");
            operation(db, "request_plugin_update", params.clone(), true).await?
        } else {
            request["op"] = json!("apply");
            updater::window_operation(db.clone(), request).await?
        };
        assert_eq!(result["status"], "installed");
        assert_eq!(
            operation(db, "install_plugin_update", params, true).await?,
            result
        );
        drop(crate::db::open_initialized(db)?);
        let receipt =
            operation(db, "plugin_update_status", json!({"request_id":id}), false).await?;
        assert_eq!(receipt, result);
        let status = operation(db, "get_update_status", json!({}), false).await?;
        assert_eq!(status["enabled_plugins"]["workflow"], "2.7.1");
        assert_eq!(status["enabled_plugins"]["retrospective"], "1.1.4");
        assert_eq!(status["plugin_updates"], json!([]));
        assert_eq!(status["prepared_updates"], json!([]));
        assert_eq!(status["auto_check"], false);
        let list = f
            .operation(
                "workflow",
                "list",
                json!({"project_id":task["project_id"]}),
                false,
            )
            .await?;
        assert!(list
            .as_array()
            .context("工作流执行列表")?
            .iter()
            .any(|v| v["run_id"] == start["run_id"]));
        let review = f
            .operation(
                "retrospective",
                "review",
                json!({"project_id":task["project_id"]}),
                false,
            )
            .await?;
        assert!(review["repeated"].is_array());
        let preserved = f
            .operation("retrospective", "finding", case["case"].clone(), false)
            .await?;
        assert_eq!(preserved["source"]["summary"], "保留复盘");
        let resumed = f.workflow("resume", &task, json!({}), false).await?;
        assert_eq!(resumed["run_id"], start["run_id"]);
        let next = todos::create(
            &f.host.access()?.context(),
            &todos::NewTodo {
                project_id: task["project_id"].as_str().map(str::to_owned),
                title: "更新后的新交接".into(),
                ..Default::default()
            },
        )?;
        let next_task = json!({"project_id":task["project_id"],"work_id":next.id});
        let new = f.workflow("begin", &next_task, handoff(), true).await?;
        assert_ne!(new["run_id"], start["run_id"]);
        assert_eq!(new["quality"]["status"], "none");
        eprintln!("{}: 2.7.0+1.1.3 -> 2.7.1+1.1.4, list/review, resume, new task, peer quality and history verified",result["via"]);
    }
    Ok(())
}
