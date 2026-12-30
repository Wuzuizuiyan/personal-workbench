//! 项目资料的桌面入口。批量读取不打开文件，打开时必须重新检查当前记录。
use super::{conn, AppState};
use crate::domain::{links, model, projects, validation, with_immediate_tx, with_read_snapshot};
use rusqlite::Connection;
use super::State;

#[derive(serde::Serialize)]
pub struct DesktopLink {
    #[serde(flatten)]
    link: model::Link,
    text_only: bool,
}

#[derive(serde::Serialize)]
pub struct ProjectMaterials {
    folders: Vec<model::LinkFolder>,
    links: Vec<DesktopLink>,
}

fn desktop_links(c: &Connection, links: Vec<model::Link>) -> anyhow::Result<Vec<DesktopLink>> {
    let external = crate::sync::external_file_ids(
        c,
        links
            .iter()
            .map(|link| (link.id.as_str(), link.url.as_str())),
    )?;
    Ok(links
        .into_iter()
        .map(|link| DesktopLink {
            text_only: external.contains(&link.id),
            link,
        })
        .collect())
}

fn read_materials(c: &Connection, project_id: Option<&str>) -> anyhow::Result<ProjectMaterials> {
    with_read_snapshot(c, |c| {
        let Some(id) = project_id else {
            return Ok(ProjectMaterials {
                folders: links::list_project_roots(c)?,
                links: vec![],
            });
        };
        let folders = links::list_folders(c, id)?;
        let links = desktop_links(c, links::list_project_links(c, id)?)?;
        Ok(ProjectMaterials { folders, links })
    })
}

enum Target<'a> {
    Project(&'a str),
    Folder(&'a str),
    Link(&'a str),
}

/// Resolve ownership from the database after acquiring the write lock. An
/// editor can outlive the active project it was opened in. Undo is separate.
fn edit_material<T>(
    c: &Connection,
    target: Target<'_>,
    edit: impl FnOnce(&workbench_core::db::Context<'_>, &str) -> anyhow::Result<T>,
) -> Result<T, String> {
    with_immediate_tx(c, |tx| {
        let (id, project_id) = match target {
            Target::Project(id) => (id, id.to_owned()),
            Target::Folder(id) => (id, links::get_folder(tx, id)?.project_id),
            Target::Link(id) => {
                let link = links::get_link(tx, id)?;
                (id, links::get_folder(tx, &link.folder_id)?.project_id)
            }
        };
        if projects::get(tx, &project_id)?.archived {
            return Err(validation("项目已归档，资料仅供查看。请先取消归档再修改"));
        }
        edit(&crate::db::context(tx), id)
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_project_materials(
    state: State<AppState>,
    project_id: Option<String>,
) -> Result<ProjectMaterials, String> {
    read_materials(&*conn(&state)?, project_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_link_folders(
    state: State<AppState>,
    project_id: String,
) -> Result<Vec<model::LinkFolder>, String> {
    links::list_folders(&*conn(&state)?, &project_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_link_folder(
    state: State<AppState>,
    project_id: String,
    name: String,
    parent_id: Option<String>,
) -> Result<model::LinkFolder, String> {
    edit_material(&*conn(&state)?, Target::Project(&project_id), |tx, id| {
        links::create_folder(tx, id, &name, parent_id.as_deref())
    })
}

#[tauri::command]
pub fn update_link_folder(
    state: State<AppState>,
    id: String,
    name: Option<String>,
) -> Result<model::LinkFolder, String> {
    edit_material(&*conn(&state)?, Target::Folder(&id), |tx, id| {
        links::update_folder(tx, id, name.as_deref())
    })
}

#[tauri::command]
pub fn delete_link_folder(state: State<AppState>, id: String) -> Result<(), String> {
    edit_material(&*conn(&state)?, Target::Folder(&id), links::delete_folder)
}

#[tauri::command]
pub fn list_links(state: State<AppState>, folder_id: String) -> Result<Vec<DesktopLink>, String> {
    let c = conn(&state)?;
    with_read_snapshot(&c, |c| desktop_links(c, links::list_links(c, &folder_id)?))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_link(
    state: State<AppState>,
    folder_id: String,
    title: String,
    url: String,
    note: Option<String>,
) -> Result<model::Link, String> {
    edit_material(&*conn(&state)?, Target::Folder(&folder_id), |tx, id| {
        links::create_link(tx, id, &title, &url, note.as_deref())
    })
}

#[tauri::command]
pub fn update_link(
    state: State<AppState>,
    id: String,
    title: Option<String>,
    url: Option<String>,
    note: Option<String>,
    expected: model::Link,
) -> Result<model::Link, String> {
    edit_material(&*conn(&state)?, Target::Link(&id), |tx, id| {
        if let Some(next) = url.as_deref().map(str::trim).filter(|s|s.starts_with("file://")) {
            let current=links::get_url(tx,id)?;
            if next!=expected.url && current!=next && crate::sync::external_file(tx,id,&current)? {
                return Err(validation("请用「重新选择本机文件」核对这个文件地址"));
            }
        }
        links::update_link_checked(
            tx,
            id,
            title.as_deref(),
            url.as_deref(),
            note.as_deref(),
            Some(&expected),
        )
    })
}

#[tauri::command]
pub fn delete_link(state: State<AppState>, id: String) -> Result<(), String> {
    edit_material(&*conn(&state)?, Target::Link(&id), links::delete_link)
}

/// 撤销删除（C1）：翻回 deleted 位
#[tauri::command]
pub fn restore_link(state: State<AppState>, id: String) -> Result<model::Link, String> {
    links::restore(&conn(&state)?.context(), &id).map_err(|e| e.to_string())
}

/// 系统默认程序打开链接（不开 webview、不内嵌预览）；URL 后端现取
/// （Shell::open 官方标记 deprecated 指向 plugin-opener；本期按 v2-plan 约定用 shell，不引新插件）。
/// http/https 走系统浏览器；file:// 优先转裸路径打开（Windows 下 URI 形式对中文/空格不可靠），
/// 失败再试原样 URI——存储侧 scheme 白名单（http/https/file）已在 domain 层收口。
#[tauri::command]
#[allow(deprecated)]
pub fn open_link(app: tauri::AppHandle, state: State<AppState>, id: String, expected_url: Option<String>) -> Result<(), String> {
    let url = open_target(&*conn(&state)?, &id, expected_url.as_deref())?;
    let shell = tauri_plugin_shell::ShellExt::shell(&app);
    if let Some(path) = file_url_to_path(&url) {
        if shell.open(path, None).is_err() {
            shell.open(url, None).map_err(|e| e.to_string())?;
        }
    } else {
        shell.open(url, None).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(super) fn open_target(
    c: &Connection,
    id: &str,
    expected_url: Option<&str>,
) -> Result<String, String> {
    let tx = c.unchecked_transaction().map_err(|e| e.to_string())?;
    let url = links::get_url(&tx, id).map_err(|e| e.to_string())?;
    if expected_url.is_some_and(|expected| expected != url) {
        return Err("链接目标已变更，请重新核对".into());
    }
    if crate::sync::external_file(&tx, id, &url).map_err(|e| e.to_string())? {
        return Err("此路径仅供查看和复制，请先重新选择本机文件".into());
    }
    Ok(url)
}

/// file:// URL → Windows 裸路径："file:///C:/a" → "C:/a"（剥第三斜杠仅当其后是盘符）；
/// "file://D:/a" → "D:/a"；非 file:// 返回 None。
pub(super) fn file_url_to_path(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("file://")?;
    match rest.strip_prefix('/') {
        Some(s) if s.len() >= 2 && s.as_bytes()[1] == b':' => Some(s),
        _ => Some(rest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_material_edits_cannot_write_to_an_archived_project_but_undo_and_reads_work() {
        let c = crate::db::test_conn();
        let ctx = crate::db::context(&c);
        let p = projects::create(&ctx, "资料", "#123456", None).unwrap();
        let other = projects::create(&ctx, "仍可编辑", "#123456", None).unwrap();
        let root = edit_material(&c, Target::Project(&p.id), |tx, id| {
            assert!(!tx.is_autocommit());
            links::create_folder(tx, id, "目录", None)
        })
        .unwrap();
        let child = links::create_folder(&ctx, &p.id, "子目录", Some(&root.id)).unwrap();
        let link = edit_material(&c, Target::Folder(&child.id), |tx, id| {
            links::create_link(tx, id, "资料", "https://example.invalid", None)
        })
        .unwrap();
        let deleted =
            links::create_link(&ctx, &root.id, "待撤销", "https://example.invalid", None).unwrap();
        edit_material(&c, Target::Link(&deleted.id), links::delete_link).unwrap();
        projects::set_archived(&ctx, &p.id, true).unwrap();

        let before = c.total_changes();
        let edit_link = || {
            edit_material(&c, Target::Link(&link.id), |tx, id| {
                links::update_link_checked(tx, id, None, None, Some("补充"), Some(&link))
            })
        };
        for error in [
            edit_material(&c, Target::Project(&p.id), |tx, id| {
                links::create_folder(tx, id, "多余", None)
            })
            .err(),
            edit_material(&c, Target::Folder(&child.id), |tx, id| {
                links::update_folder(tx, id, Some("改名"))
            })
            .err(),
            edit_material(&c, Target::Folder(&root.id), links::delete_folder).err(),
            edit_material(&c, Target::Folder(&child.id), |tx, id| {
                links::create_link(tx, id, "附加", "https://example.invalid", None)
            })
            .err(),
            edit_link().err(),
            edit_material(&c, Target::Link(&link.id), links::delete_link).err(),
        ] {
            assert!(error.is_some_and(|e| e.contains("项目已归档")));
        }
        assert!(c.is_autocommit());
        assert_eq!(before, c.total_changes());
        assert_eq!(read_materials(&c, Some(&p.id)).unwrap().links.len(), 1);
        links::restore(&ctx, &deleted.id).unwrap();
        assert_eq!(read_materials(&c, Some(&p.id)).unwrap().links.len(), 2);
        edit_material(&c, Target::Project(&other.id), |tx, id| {
            links::create_folder(tx, id, "可用", None)
        })
        .unwrap();
        projects::set_archived(&ctx, &p.id, false).unwrap();
        assert_eq!(edit_link().unwrap().note, "补充");
        assert!(c.is_autocommit());
    }

    #[test]
    fn overview_and_detail_keep_project_scope_and_exact_external_url_checks() {
        let c = crate::db::test_conn();
        let ctx = crate::db::context(&c);
        let a = projects::create(&ctx, "one", "#123456", None).unwrap();
        let b = projects::create(&ctx, "two", "#123456", None).unwrap();
        let root = links::create_folder(&ctx, &a.id, "top", None).unwrap();
        let child = links::create_folder(&ctx, &a.id, "child", Some(&root.id)).unwrap();
        let other = links::create_folder(&ctx, &b.id, "other", None).unwrap();
        let removed = links::create_folder(&ctx, &a.id, "removed", None).unwrap();
        links::delete_folder(&ctx, &removed.id).unwrap();
        let add = |folder: &str, title: &str, url: &str| {
            links::create_link(&ctx, folder, title, url, None).unwrap()
        };
        let file = add(&child.id, "other device", "file:///docs/资料 #1.pdf");
        let local = add(&child.id, "this device", "file:///docs/local.pdf");
        let web = add(&root.id, "web", "https://example.invalid");
        let removed = add(&child.id, "removed", "https://example.invalid/old");
        links::delete_link(&ctx, &removed.id).unwrap();
        add(&other.id, "unrelated", "https://example.invalid/other");
        for (id, url) in [
            (&file.id, file.url.as_str()),
            (&local.id, "file:///old"),
            (&web.id, web.url.as_str()),
        ] {
            c.execute(
                "INSERT INTO sync_external_links (rid, url) VALUES (?1, ?2)",
                rusqlite::params![id, url],
            )
            .unwrap();
        }
        c.execute("UPDATE projects SET archived=1 WHERE id=?1", [&b.id])
            .unwrap();
        let overview = read_materials(&c, None).unwrap();
        assert!(overview.links.is_empty());
        assert_eq!(overview.folders.len(), 2);
        assert!(overview.folders.iter().all(|f| f.parent_id.is_none()));
        let detail = read_materials(&c, Some(&a.id)).unwrap();
        assert_eq!(detail.folders.len(), 2);
        assert_eq!(detail.links.len(), 3);
        let nested: Vec<_> = detail
            .links
            .iter()
            .filter(|l| l.link.folder_id == child.id)
            .map(|l| l.link.id.as_str())
            .collect();
        assert_eq!(nested, [file.id.as_str(), local.id.as_str()]);
        for row in &detail.links {
            assert_eq!(row.text_only, row.link.id == file.id);
            assert_eq!(
                row.text_only,
                crate::sync::external_file(&c, &row.link.id, &row.link.url).unwrap()
            );
        }
        assert_eq!(read_materials(&c, Some(&b.id)).unwrap().links.len(), 1);
        assert!(read_materials(&c, Some("missing")).is_err());
        assert!(c.is_autocommit());
    }

    #[test]
    fn file_url_to_path_strips() {
        assert_eq!(
            file_url_to_path("file:///C:/work/a.pdf"),
            Some("C:/work/a.pdf")
        );
        assert_eq!(
            file_url_to_path("file:///D:/示例资料/a b.html"),
            Some("D:/示例资料/a b.html")
        );
        assert_eq!(
            file_url_to_path("file://D:/work/a.pdf"),
            Some("D:/work/a.pdf")
        );
        assert_eq!(
            file_url_to_path("file://server/share/x"),
            Some("server/share/x")
        ); // UNC 形态原样
        assert_eq!(file_url_to_path("https://a.io"), None);
        assert_eq!(file_url_to_path("file://"), Some("")); // 空路径（domain 层已拒，这里只保映射正确）
    }
}
