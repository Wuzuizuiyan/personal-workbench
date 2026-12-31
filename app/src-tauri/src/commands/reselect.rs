//! Only the native picker or a reviewed, exact MCP request can supply a file.
//! The webview returns a single-use ticket, never a launch path.
use super::{conn, AppState, State};
use crate::domain::{links, model::Link, with_immediate_tx};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{path::Path, sync::Mutex};
use tauri_plugin_dialog::DialogExt;

pub(crate) const ACTION: &str = "reselect_link_file";

#[derive(Default)]
pub struct Selection(Mutex<Option<Picked>>);

struct Picked {
    ticket: String,
    original: Link,
    url: String,
    request_id: Option<String>,
    issued: std::time::Instant,
}

fn restricted(c: &Connection, id: &str, expected: &str) -> Result<Link> {
    let link = links::get_link(c, id)?;
    ensure!(
        link.url == expected && crate::sync::external_file(c, id, expected)?,
        "链接来源已变化，请重新核对"
    );
    let folder = links::get_folder(c, &link.folder_id)?;
    ensure!(
        !crate::domain::projects::get(c, &folder.project_id)?.archived,
        "归档项目不能修改资料"
    );
    Ok(link)
}

fn file_url(path: &Path) -> Result<String> {
    let url = local_url(path)?;
    ensure!(path.is_file(), "所选文件已不可用，请重新选择");
    Ok(url)
}

// Validate spelling only. A caller without a grant cannot probe the file system.
fn local_url(path: &Path) -> Result<String> {
    ensure!(path.is_absolute(), "请选择本机的普通文件");
    let raw = path.to_str().context("文件路径无法表示为文字")?;
    ensure!(
        !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir)),
        "文件路径不能含上级目录"
    );
    #[cfg(windows)]
    let url = {
        ensure!(
            matches!(path.components().next(),Some(std::path::Component::Prefix(p))
            if matches!(p.kind(),std::path::Prefix::Disk(_))),
            "请选择本机磁盘上的文件"
        );
        format!("file:///{}", raw.replace('\\', "/"))
    };
    #[cfg(not(windows))]
    let url = format!("file://{raw}");
    ensure!(
        url.trim() == url
            && !url.chars().any(char::is_control)
            && !url.contains([
                '\u{202a}', '\u{202b}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}'
            ])
            && links::is_valid_url(&url)
            && super::materials::file_url_to_path(&url).is_some_and(|s| Path::new(s) == path),
        "无法准确保存所选路径"
    );
    Ok(url)
}

impl Picked {
    fn from_request(c: &Connection, p: &Value, request_id: Option<String>) -> Result<Self> {
        let original = restricted(
            c,
            p["id"].as_str().context("缺少链接编号")?,
            p["expected_url"].as_str().context("请提供原地址")?,
        )?;
        let url = p["target_url"].as_str().context("请提供目标文件地址")?;
        let path = super::materials::file_url_to_path(url).context("请选择本机文件")?;
        ensure!(
            local_url(Path::new(path))? == url,
            "请提供完整的本机文件地址"
        );
        Ok(Self {
            original,
            url: url.to_owned(),
            ticket: crate::db::new_id(),
            request_id,
            issued: std::time::Instant::now(),
        })
    }

    fn scope(&self) -> Value {
        json!({"link": self.original, "target_url": self.url})
    }

    fn apply(&self, c: &Connection) -> Result<Value> {
        let original = &self.original;
        let path = super::materials::file_url_to_path(&self.url).context("缺少文件地址")?;
        ensure!(
            file_url(Path::new(path))? == self.url,
            "目标文件已变化，请重新核对"
        );
        with_immediate_tx(c, |tx| {
            let fresh = restricted(tx, &original.id, &original.url)?;
            ensure!(json!(fresh) == json!(original), "资料已变化，请重新核对");
            let saved = links::update_link_checked(
                &crate::db::context(tx),
                &original.id,
                None,
                Some(&self.url),
                None,
                Some(original),
            )?;
            ensure!(saved.url == self.url, "保存的地址与所选文件不一致");
            // The authorized target can match the old text-only URL.
            tx.execute(
                "DELETE FROM sync_external_links WHERE rid=?1 AND url=?2",
                [&original.id, &saved.url],
            )?;
            Ok(json!({"id":original.id,"url":saved.url}))
        })
    }
}

pub(crate) fn mcp(db: &Path, p: &Value) -> Result<Value> {
    let picked = Picked::from_request(&*crate::db::connect(db)?, p, None)?;
    if crate::desktop::grant::consume_matching(db, ACTION, &picked.scope())? {
        return picked.apply(&*crate::db::connect(db)?);
    }
    crate::mcp::review::submit(db, ACTION, p)
}

impl Selection {
    // Called only from the trusted desktop preview. No client-supplied path
    // reaches the apply operation without matching what the dialog displayed.
    pub(crate) fn attach_request(&self, db: &Path, item: &mut Value) -> Result<()> {
        let request = item["request_id"].as_str().context("缺少申请编号")?;
        let picked = Picked::from_request(
            &*crate::db::connect(db)?,
            &item["params"],
            Some(request.to_owned()),
        )?;
        item["context"] = json!({"ticket":picked.ticket,"title":picked.original.title,
            "original":picked.original.url,"target":picked.url});
        *self.0.lock().ok().context("请重新核对申请")? = Some(picked);
        Ok(())
    }

    fn pick(&self, original: Link, path: &Path) -> Result<Value> {
        let picked = Picked {
            ticket: crate::db::new_id(),
            original,
            url: file_url(path)?,
            request_id: None,
            issued: std::time::Instant::now(),
        };
        let summary = json!({"ticket":picked.ticket,"url":picked.url});
        *self.0.lock().ok().context("请重新选择文件")? = Some(picked);
        Ok(summary)
    }

    fn take(&self, id: &str, expected: &str, ticket: &str) -> Result<Picked> {
        let picked = self
            .0
            .lock()
            .ok()
            .context("请重新选择文件")?
            .take()
            .context("请重新选择文件")?;
        ensure!(
            picked.ticket == ticket
                && picked.original.id == id
                && picked.original.url == expected
                && picked.issued.elapsed().as_secs() < crate::desktop::grant::TTL,
            "所选文件已变化，请重新选择"
        );
        Ok(picked)
    }

    fn finish(
        &self,
        c: &Connection,
        id: &str,
        expected: &str,
        ticket: &str,
        confirm: bool,
        db: &Path,
        delegate: bool,
    ) -> Result<Value> {
        let picked = self.take(id, expected, ticket)?;
        if !confirm {
            return Ok(Value::Null);
        }
        if let Some(request) = &picked.request_id {
            ensure!(
                !delegate && crate::mcp::review::status(db, request)?["status"] == "running",
                "申请未获确认或已经失效"
            );
        }
        if delegate {
            ensure!(
                json!(restricted(c, id, expected)?) == json!(picked.original),
                "资料已变化"
            );
            let grant_id = crate::desktop::grant::issue(db, ACTION, &picked.scope())?;
            return Ok(
                json!({"id":id,"expected_url":expected,"target_url":picked.url,"grant_id":grant_id}),
            );
        }
        picked.apply(c)
    }
}

#[tauri::command]
pub async fn reselect_link_file(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    selection: tauri::State<'_, Selection>,
    id: String,
    expected_url: String,
    ticket: Option<String>,
    confirm: bool,
    delegate: Option<bool>,
    revoke_grant: Option<String>,
) -> Result<Value, String> {
    crate::desktop::require_main_window(&window)?;
    if let Some(grant_id) = revoke_grant {
        return crate::desktop::grant::revoke(&state.db_path, ACTION, &grant_id)
            .map(|_| Value::Null)
            .map_err(|e| e.to_string());
    }
    if let Some(ticket) = ticket {
        return selection
            .finish(
                &*conn(&state)?,
                &id,
                &expected_url,
                &ticket,
                confirm,
                &state.db_path,
                delegate.unwrap_or(false),
            )
            .map_err(|e| e.to_string());
    }
    if confirm {
        return Err("请先选择本机文件".into());
    }
    let original = restricted(&*conn(&state)?, &id, &expected_url).map_err(|e| e.to_string())?;
    // Do not probe or seed the picker with any part of the untrusted URL.
    let Some(file) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("重新选择本机文件")
        .blocking_pick_file()
    else {
        return Ok(Value::Null);
    };
    let path = file.into_path().map_err(|_| "请选择本机文件".to_string())?;
    selection.pick(original, &path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, domain::projects, sync::external_file};
    use workbench_core::records::{collect, current};

    #[test]
    fn review_executes_only_the_displayed_target() -> Result<()> {
        use crate::mcp::review;
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("synthetic.db");
        let c = db::open_initialized(&db_path)?;
        let ctx = c.context();
        let target = dir.path().join("selected.txt");
        std::fs::write(&target, "test")?;
        let project = projects::create(&ctx, "模拟项目", "#123456", None)?;
        let folder = links::create_folder(&ctx, &project.id, "资料", None)?;
        let l = links::create_link(&ctx, &folder.id, "旧地址", "file:///old.txt", None)?;
        c.execute(
            "INSERT INTO sync_external_links(rid,url) VALUES(?1,?2)",
            [&l.id, &l.url],
        )?;
        let state = Selection::default();
        let params = json!({"id":l.id,"expected_url":l.url,"target_url":file_url(&target)?});
        let pending = mcp(&db_path, &params)?;
        let request = pending["request_id"].as_str();
        let mut preview = review::exchange(&db_path, None, None)?;
        assert_eq!(preview["request_id"], pending["request_id"]);
        state.attach_request(&db_path, &mut preview)?;
        let ticket = preview["context"]["ticket"].as_str().unwrap();
        assert_eq!(preview["context"]["target"], params["target_url"]);
        assert_eq!(preview["context"]["original"], l.url);
        assert_eq!(links::get_url(&c, &l.id)?, l.url);
        review::exchange(&db_path, request, Some("running"))?;
        let result = state.finish(&c, &l.id, &l.url, ticket, true, &db_path, false)?;
        review::exchange(&db_path, request, Some("completed"))?;
        assert_eq!(
            review::status(&db_path, request.unwrap())?["status"],
            "completed"
        );
        assert_eq!(result["url"], params["target_url"]);
        assert_eq!(links::get_url(&c, &l.id)?, result["url"]);
        assert!(state
            .finish(&c, &l.id, &l.url, ticket, true, &db_path, false)
            .is_err());
        Ok(())
    }

    #[test]
    fn scoped_reselection_needs_no_dialog_and_rechecks_the_record() -> Result<()> {
        use crate::mcp::review;
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("synthetic.db");
        let c = db::open_initialized(&db_path)?;
        let ctx = c.context();
        let old = dir.path().join("old.txt");
        let target = dir.path().join("selected.txt");
        let other = dir.path().join("other.txt");
        for file in [&old, &target, &other] {
            std::fs::write(file, "mock")?;
        }
        let project = projects::create(&ctx, "模拟项目", "#123456", None)?;
        let folder = links::create_folder(&ctx, &project.id, "资料", None)?;
        let l = links::create_link(&ctx, &folder.id, "旧地址", &file_url(&old)?, None)?;
        c.execute(
            "INSERT INTO sync_external_links(rid,url) VALUES(?1,?2)",
            [&l.id, &l.url],
        )?;
        let state = Selection::default();
        let issue = || -> Result<Value> {
            let choice = state.pick(restricted(&c, &l.id, &l.url)?, &target)?;
            state.finish(
                &c,
                &l.id,
                &l.url,
                choice["ticket"].as_str().unwrap(),
                true,
                &db_path,
                true,
            )
        };
        let p = json!({"id":l.id, "expected_url":l.url, "target_url":file_url(&target)?});
        let grant = issue()?;
        let mut bad = p.clone();
        bad["expected_url"] = json!("file:///stale");
        assert!(mcp(&db_path, &bad).is_err());
        bad = p.clone();
        for url in [
            "https://example.invalid",
            "file://relative",
            "file:///abc\nnew",
        ] {
            bad["target_url"] = json!(url);
            assert!(mcp(&db_path, &bad).is_err());
        }
        assert!(review::exchange(&db_path, None, None)?.is_null());
        bad["target_url"] = json!(file_url(&other)?);
        let pending = mcp(&db_path, &bad)?;
        assert_eq!(pending["status"], "awaiting_user");
        review::exchange(&db_path, pending["request_id"].as_str(), Some("declined"))?;
        crate::desktop::grant::revoke(&db_path, ACTION, grant["grant_id"].as_str().unwrap())?;
        let pending = mcp(&db_path, &p)?;
        assert_eq!(pending["status"], "awaiting_user");
        let mut preview = review::exchange(&db_path, None, None)?;
        state.attach_request(&db_path, &mut preview)?;
        let req = pending["request_id"].as_str();
        let ticket = preview["context"]["ticket"].as_str().unwrap();
        // The request is only a preview and has not been approved.
        assert!(state
            .finish(&c, &l.id, &l.url, ticket, true, &db_path, false)
            .is_err());
        review::exchange(&db_path, req, Some("declined"))?;
        assert_eq!(links::get_url(&c, &l.id)?, l.url);
        issue()?;
        projects::set_archived(&ctx, &project.id, true)?;
        assert!(mcp(&db_path, &p).is_err());
        projects::set_archived(&ctx, &project.id, false)?;
        std::fs::remove_file(&target)?;
        assert!(mcp(&db_path, &p).is_err());
        assert!(external_file(&c, &l.id, &l.url)?);
        std::fs::write(&target, "new")?;
        issue()?;
        links::update_link(&ctx, &l.id, Some("改名"), None, None)?;
        let pending = mcp(&db_path, &p)?;
        assert_eq!(pending["status"], "awaiting_user");
        review::exchange(&db_path, pending["request_id"].as_str(), Some("declined"))?;
        issue()?;
        assert_eq!(mcp(&db_path, &p)?, json!({"id":l.id,"url":p["target_url"]}));
        assert!(review::exchange(&db_path, None, None)?.is_null());
        assert!(mcp(&db_path, &p).is_err());
        let result = links::get_link(&c, &l.id)?;
        assert_eq!(result.title, "改名");
        assert_eq!(result.url, p["target_url"]);
        assert!(!external_file(&c, &l.id, &result.url)?);
        Ok(())
    }

    #[test]
    fn sync_old_file_requires_native_selection_and_exact_one_time_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("synthetic.db");
        let c = db::open_initialized(&db_path).unwrap();
        let ctx = c.context();
        let old = dir.path().join("decoy.txt");
        let selected = dir.path().join("实际 选择 #1.txt");
        std::fs::write(&old, "wrong").unwrap();
        std::fs::write(&selected, "right").unwrap();
        let project = projects::create(&ctx, "项目", "#123456", None).unwrap();
        let folder = links::create_folder(&ctx, &project.id, "资料", None).unwrap();
        let l = links::create_link(&ctx, &folder.id, "旧草稿", "https://example.invalid/", None)
            .unwrap();
        let mut legacy = current(&c, "links", &l.id).unwrap().unwrap().row;
        legacy["url"] = json!(file_url(&old).unwrap());
        c.execute(
            "INSERT INTO sync_conflicts(kind,rid,body) VALUES('links',?1,?2)",
            [&l.id, &json!({"local":legacy,"reason":"旧稿"}).to_string()],
        )
        .unwrap();
        let drafts = crate::sync::control(&db_path, json!({"action":"conflicts"})).unwrap();
        let draft = &drafts["items"][0];
        assert!(draft.get("local_file_text_only").is_none());
        crate::sync::control(
            &db_path,
            json!({"action":"resolve","scope":drafts["scope"],
             "token":draft["token"],"choice":"local"}),
        )
        .unwrap();
        let l = links::get_link(&c, &l.id).unwrap();
        assert_eq!(l.url, file_url(&old).unwrap());
        c.execute_batch(
            "INSERT INTO sync_state(id,workspace,epoch,device,phase)
            VALUES(1,'space','epoch','dev','ready')",
        )
        .unwrap();
        let state = Selection::default();
        let pick = || {
            state
                .pick(restricted(&c, &l.id, &l.url).unwrap(), &selected)
                .unwrap()
        };
        let finish = |v: &Value, yes: bool| {
            state.finish(
                &c,
                &l.id,
                &l.url,
                v["ticket"].as_str().unwrap(),
                yes,
                &db_path,
                false,
            )
        };
        let target = |expected| super::super::materials::open_target(&c, &l.id, expected);
        assert!(target(None).is_err());
        let v = pick();
        assert!(target(Some(&l.url)).is_err());
        assert!(external_file(&c, &l.id, &l.url).unwrap());
        finish(&v, false).unwrap();
        assert!(finish(&v, true).is_err());
        assert!(external_file(&c, &l.id, &l.url).unwrap());
        assert!(collect(&c, true).unwrap().is_empty());
        let v = pick();
        assert!(state
            .finish(&c, &l.id, &l.url, "forged", true, &db_path, false)
            .is_err());
        assert!(finish(&v, true).is_err());
        let v = pick();
        projects::set_archived(&ctx, &project.id, true).unwrap();
        assert!(finish(&v, true).is_err());
        projects::set_archived(&ctx, &project.id, false).unwrap();
        assert_eq!(links::get_url(&c, &l.id).unwrap(), l.url);
        let v = pick();
        finish(&v, true).unwrap();
        assert!(finish(&v, true).is_err());
        assert!(target(Some(&l.url)).is_err());
        let url = target(None).unwrap();
        assert!(!external_file(&c, &l.id, &url).unwrap());
        let path = super::super::materials::file_url_to_path(&url).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "right");
        assert_eq!(std::fs::read_to_string(old).unwrap(), "wrong");
        let wire = current(&c, "links", &l.id).unwrap().unwrap();
        wire.validate().unwrap();
        assert_eq!(wire.row["url"], url);
        assert!(wire.row.get("local_file_text_only").is_none());
        assert!(wire.row.get("ticket").is_none());
    }
}
