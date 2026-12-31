use super::*;
use crate::domain::settings;
use zip::{write::SimpleFileOptions, ZipWriter};

fn bundle(files: Vec<(String, String)>) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, body) in files {
        zip.start_file(path, SimpleFileOptions::default())?;
        zip.write_all(body.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn archive(id: &str, v: &str, peer: &str, pv: &str) -> Result<Vec<u8>> {
    let manifest = json!({
        "name":id,"title":id,"version":v,"entry":"index.html",
        "extension":{"api":2,"guide":"guide.md","module":"test.mjs",
          "modules":["test.mjs"],"assets":["guide.md","index.html"],
          "read":["call_plugin"],"write":[],
          "imports":[{"plugin_id":peer,"version":pv,"action":"example","write":false}],
          "actions":[{"name":"example","description":"只读","callers":[peer],"write":false}]}
    });
    bundle(vec![
        (format!("{id}/manifest.json"), manifest.to_string()),
        (format!("{id}/guide.md"), "测试".into()),
        (format!("{id}/index.html"), format!("<p>{v}</p>")),
        (
            format!("{id}/test.mjs"),
            format!("export async function invoke(){{return '{v}';}}"),
        ),
    ])
}

fn setup(dir: &Path) -> Result<(PathBuf, Plan, Value)> {
    let root = dir.join("plugins");
    fs::create_dir(&root)?;
    let db = dir.join("data.db");
    let c = db::open_initialized(&db)?;
    settings::set(&c, "plugins.dir", root.to_str().unwrap())?;
    let mut plan = Plan {
        request_id: db::new_id(),
        source: Source::current()?.api.to_string(),
        expires_at: now() + EXPIRY,
        items: vec![],
    };
    let stage = folder(&db, &plan.request_id)?;
    fs::create_dir_all(&stage)?;
    for (id, old, v, peer, old_peer, target) in [
        (
            "workflow",
            "2.7.0",
            "2.7.1",
            "retrospective",
            "1.1.3",
            "1.1.4",
        ),
        (
            "retrospective",
            "1.1.3",
            "1.1.4",
            "workflow",
            "2.7.0",
            "2.7.1",
        ),
    ] {
        unpack(&root, id, &archive(id, old, peer, old_peer)?)?;
        let previous = extensions::inspect(&c, &db, id)?.fingerprint;
        extensions::set_enabled(&c, &db, id, &previous, true)?;
        let blob = archive(id, v, peer, target)?;
        let tmp = Scratch::create(&stage)?;
        unpack(&tmp.0, id, &blob)?;
        let permissions = inspect(&tmp.0, &db, id, v)?;
        write(&stage.join(format!("{id}.zip")), &blob)?;
        plan.items.push(Item {
            plugin_id: id.into(),
            current_version: old.into(),
            version: v.into(),
            previous,
            permissions,
            sha256: hash(&blob),
        });
    }
    write(&stage.join("plan.json"), &serde_json::to_vec(&plan)?)?;
    let p = json!({"request_id":plan.request_id,"expected":plan.scope()?});
    Ok((db, plan, p))
}

fn verify(db: &Path, updated: bool) -> Result<()> {
    let c = db::open_initialized(db)?;
    let enabled = extensions::enabled_versions(&c, db);
    assert_eq!(enabled["workflow"], if updated { "2.7.1" } else { "2.7.0" });
    assert_eq!(
        enabled["retrospective"],
        if updated { "1.1.4" } else { "1.1.3" }
    );
    Ok(())
}

#[tokio::test]
async fn grant_allows_one_delegated_pair_update_and_receipt_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, plan, p) = setup(dir.path())?;
    assert!(run(&db, &p, Action::Delegated).is_err());
    run(&db, &p, Action::Grant)?;
    assert_eq!(pending(&db)[0]["status"], "authorized");
    let mut altered = p.clone();
    altered["expected"] = json!("changed");
    assert!(run(&db, &altered, Action::Delegated).is_err());
    let result =
        crate::updater::desktop_operation(db.clone(), "install_plugin_update", p.clone()).await?;
    assert_eq!(result["status"], "installed");
    assert_eq!(result["items"].as_array().unwrap().len(), 2);
    assert_eq!(run(&db, &p, Action::Delegated)?, result);
    assert_eq!(run(&db, &p, Action::Read)?, result);
    verify(&db, true)?;
    for item in plan.items {
        assert!(
            extensions::desktop_entry(db.clone(), &item.plugin_id, None)?.contains(&item.version)
        );
    }
    assert!(pending(&db).is_empty());
    Ok(())
}

#[test]
fn expired_or_changed_grants_cannot_install_or_enable() -> Result<()> {
    for expired in [true, false] {
        let dir = tempfile::tempdir()?;
        let (db, mut plan, p) = setup(dir.path())?;
        run(&db, &p, Action::Grant)?;
        let root = folder(&db, &plan.request_id)?;
        if expired {
            fs::File::options()
                .write(true)
                .open(root.join("ticket"))?
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(grant::TTL + 1))?;
            assert_eq!(run(&db, &p, Action::Read)?["status"], "expired");
            assert!(run(&db, &p, Action::Delegated).is_err());
        } else {
            plan.items[0].permissions["write"] = json!(["create_todo"]);
            fs::write(root.join("plan.json"), serde_json::to_vec(&plan)?)?;
            let changed = json!({"request_id":plan.request_id,"expected":plan.scope()?});
            assert!(run(&db, &changed, Action::Delegated).is_err());
        }
        verify(&db, false)?;
    }
    Ok(())
}

#[test]
fn direct_window_update_and_revoked_delegation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, _, p) = setup(dir.path())?;
    run(&db, &p, Action::Window)?;
    verify(&db, true)?;
    let dir = tempfile::tempdir()?;
    let (db, _, p) = setup(dir.path())?;
    run(&db, &p, Action::Grant)?;
    run(&db, &p, Action::Revoke)?;
    assert!(run(&db, &p, Action::Delegated).is_err());
    verify(&db, false)
}

#[test]
fn modified_second_package_and_mismatched_peer_keep_old_pair() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, mut plan, p) = setup(dir.path())?;
    let c = db::connect(&db)?;
    let enabled = extensions::enabled_versions(&c, &db);
    drop(c);
    validate_pair(&plan, &enabled)?;
    plan.items.pop();
    assert!(validate_pair(&plan, &enabled).is_err());
    fs::write(
        folder(&db, &plan.request_id)?.join("retrospective.zip"),
        "bad",
    )?;
    assert!(run(&db, &p, Action::Window).is_err());
    let failure = run(&db, &p, Action::Read)?;
    assert_eq!(failure["status"], "failed");
    assert!(failure["error"].as_str().unwrap().contains("retrospective"));
    assert_eq!(failure["can_prepare_again"], true);
    assert!(pending(&db).is_empty());
    verify(&db, false)
}

#[test]
fn second_grant_write_failure_restores_both_directories_and_consents() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, plan, p) = setup(dir.path())?;
    run(&db, &p, Action::Grant)?;
    // Only the second backup is blocked. The first package will have switched
    // and been approved when the second grant encounters the write failure.
    fs::create_dir(folder(&db, &plan.request_id)?.join("previous-retrospective"))?;
    let error = run(&db, &p, Action::Delegated).unwrap_err();
    assert!(error.to_string().contains("已恢复旧版"), "{error:#}");
    assert!(!journal(&db)?.exists());
    assert_eq!(run(&db, &p, Action::Read)?["status"], "failed");
    assert!(run(&db, &p, Action::Delegated).is_err());
    verify(&db, false)
}

#[test]
fn crash_before_receipt_restores_old_fingerprints_on_startup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (db, plan, _) = setup(dir.path())?;
    let c = db::connect(&db)?;
    let root = root_of(&c)?;
    let backup = recover_dir(&root, &plan.request_id)?;
    fs::create_dir(&backup)?;
    atomic(
        &journal(&db)?,
        &serde_json::to_vec(
            &json!({"request_id":plan.request_id,"expected":plan.scope()?,"root":hash(root.as_os_str().as_encoded_bytes())}),
        )?,
    )?;
    let id = "workflow";
    fs::rename(root.join(id), backup.join(id))?;
    unpack(
        &root,
        id,
        &read(&folder(&db, &plan.request_id)?.join("workflow.zip"), MAX)?,
    )?;
    let new = extensions::inspect(&c, &db, id)?;
    fs::rename(
        extensions::grant_path(&db, id)?,
        folder(&db, &plan.request_id)?.join("previous-workflow"),
    )?;
    extensions::set_enabled(&c, &db, id, &new.fingerprint, true)?;
    drop(c);
    verify(&db, false)?;
    assert!(!journal(&db)?.exists());
    Ok(())
}

#[test]
fn rejects_unsafe_and_duplicate_paths_before_switch() -> Result<()> {
    for name in [
        "workflow/../bad",
        "bad/test",
        "workflow/CON",
        "workflow/test\\bad",
        "workflow/A.md",
    ] {
        let dir = tempfile::tempdir()?;
        let archive = bundle(vec![
            ("workflow/a.md".into(), "a".into()),
            (name.into(), "b".into()),
        ])?;
        assert!(unpack(dir.path(), "workflow", &archive).is_err(), "{name}");
    }
    Ok(())
}
