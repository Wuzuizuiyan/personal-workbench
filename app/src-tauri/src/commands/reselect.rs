//! The webview receives a single-use ticket. It can never supply a launch path.
use super::{conn, AppState, State};
use crate::domain::{links, model::Link, with_immediate_tx};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{path::Path, sync::Mutex};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
pub struct Selection(Mutex<Option<Picked>>);

struct Picked {
    ticket: String,
    original: Link,
    url: String,
}

fn restricted(c: &Connection, id: &str, expected: &str) -> Result<Link> {
    let link = links::get_link(c, id)?;
    ensure!(
        link.url == expected && crate::sync::external_file(c, id, expected)?,
        "链接来源已变化，请重新核对"
    );
    Ok(link)
}

fn file_url(path: &Path) -> Result<String> {
    ensure!(path.is_absolute(), "请选择本机的普通文件");
    let raw = path.to_str().context("文件路径无法表示为文字")?;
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
        path.is_file()
            && url.trim() == url
            && !url.chars().any(char::is_control)
            && links::is_valid_url(&url)
            && super::materials::file_url_to_path(&url).is_some_and(|s| Path::new(s) == path),
        "无法准确保存所选路径"
    );
    Ok(url)
}

impl Selection {
    fn pick(&self, original: Link, path: &Path) -> Result<Value> {
        let picked = Picked {
            ticket: crate::db::new_id(),
            original,
            url: file_url(path)?,
        };
        let summary = json!({"ticket":picked.ticket,"url":picked.url});
        *self.0.lock().ok().context("请重新选择文件")? = Some(picked);
        Ok(summary)
    }

    fn finish(
        &self,
        c: &Connection,
        id: &str,
        expected: &str,
        ticket: &str,
        confirm: bool,
    ) -> Result<Value> {
        let picked = self
            .0
            .lock()
            .ok()
            .context("请重新选择文件")?
            .take()
            .context("请重新选择文件")?;
        ensure!(
            picked.ticket == ticket && picked.original.id == id && picked.original.url == expected,
            "所选文件已变化，请重新选择"
        );
        if !confirm {
            return Ok(Value::Null);
        }
        let path = super::materials::file_url_to_path(&picked.url).context("缺少文件地址")?;
        ensure!(Path::new(path).is_file(), "所选文件已不可用，请重新选择");
        with_immediate_tx(c, |tx| {
            restricted(tx, id, expected)?;
            let saved = links::update_link_checked(
                &crate::db::context(tx),
                id,
                None,
                Some(&picked.url),
                None,
                Some(&picked.original),
            )?;
            ensure!(saved.url == picked.url, "保存的地址与所选文件不一致");
            // Choosing the very same path is valid only with the native ticket.
            tx.execute(
                "DELETE FROM sync_external_links WHERE rid=?1 AND url=?2",
                [id, &saved.url],
            )?;
            Ok(json!({"id":id,"url":saved.url}))
        })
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
) -> Result<Value, String> {
    crate::desktop::require_main_window(&window)?;
    if let Some(ticket) = ticket {
        return selection
            .finish(&*conn(&state)?, &id, &expected_url, &ticket, confirm)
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
            state.finish(&c, &l.id, &l.url, v["ticket"].as_str().unwrap(), yes)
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
        assert!(state.finish(&c, &l.id, &l.url, "forged", true).is_err());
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
