//! 链接：项目内「项目相关」文件夹（C6 起真嵌套树，≤3 层）与链接条目，链接优先只存标题+URL+备注。

use super::model::{Link, LinkFolder};
use crate::db;
use rusqlite::Connection;

/// 嵌套上限（防御）：文件夹层级最深 3 层（顶层 = 第 1 层）
const MAX_DEPTH: i64 = 3;

// ==================== link_folders ====================

fn row_to_folder(r: &rusqlite::Row) -> rusqlite::Result<LinkFolder> {
    Ok(LinkFolder {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        parent_id: r.get("parent_id")?,
        name: r.get("name")?,
        sort_order: r.get("sort_order")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn list_folders(conn: &Connection, project_id: &str) -> anyhow::Result<Vec<LinkFolder>> {
    super::projects::get(conn, project_id)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM link_folders WHERE deleted=0 AND project_id=?1 ORDER BY sort_order, created_at",
    )?;
    let rows = stmt.query_map([project_id], row_to_folder)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get_folder(conn: &Connection, id: &str) -> anyhow::Result<LinkFolder> {
    Ok(conn
        .query_row(
            "SELECT * FROM link_folders WHERE id=?1 AND deleted=0",
            [id],
            row_to_folder,
        )
        .map_err(super::map_no_rows)?)
}

/// 父链校验：沿 parent_id 上溯，成环或深度超过 MAX_DEPTH 即拒绝。
/// 正常写路径（create_folder 的层级守卫）不会成环，本函数是环检测的收敛防线（含直接自引用）。
fn check_parent(conn: &Connection, start: &str) -> anyhow::Result<()> {
    let mut depth: i64 = 2; // start 本身是第 2 层（其父为顶层第 1 层）
    let mut seen = std::collections::HashSet::new();
    let mut cur = start.to_string();
    loop {
        if !seen.insert(cur.clone()) {
            return Err(super::validation("文件夹父链成环，已拒绝"));
        }
        if depth > MAX_DEPTH {
            return Err(super::validation(format!("文件夹嵌套最多 {MAX_DEPTH} 层")));
        }
        let parent: Option<String> = conn.query_row(
            "SELECT parent_id FROM link_folders WHERE id=?1 AND deleted=0",
            [&cur],
            |r| r.get(0),
        )?;
        match parent {
            Some(p) => {
                cur = p;
                depth += 1;
            }
            None => return Ok(()),
        }
    }
}

pub fn create_folder(
    conn: &Connection,
    project_id: &str,
    name: &str,
    parent_id: Option<&str>,
) -> anyhow::Result<LinkFolder> {
    super::projects::get(conn, project_id)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(super::validation("文件夹名称不能为空"));
    }
    if let Some(p) = parent_id {
        let parent = get_folder(conn, p)?;
        // 嵌套不跨项目：父文件夹必须属于同一项目（parent_id 外键只保证存在性）
        if parent.project_id != project_id {
            return Err(super::validation("父文件夹不属于该项目"));
        }
        // 层级守卫：新文件夹深度 = 父深度 + 1，超过 3 层拒绝（环检测收敛在 check_parent）
        check_parent(conn, p)?;
    }
    let id = db::new_id();
    let now = db::now_ts();
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM link_folders WHERE deleted=0 AND project_id=?1",
        [project_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO link_folders (id, project_id, name, parent_id, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        rusqlite::params![id, project_id, name, parent_id, next_order, now],
    )?;
    get_folder(conn, &id)
}

pub fn update_folder(conn: &Connection, id: &str, name: Option<&str>) -> anyhow::Result<LinkFolder> {
    let f = get_folder(conn, id)?;
    let new_name = name.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(&f.name);
    conn.execute(
        "UPDATE link_folders SET name=?2, updated_at=?3 WHERE id=?1",
        rusqlite::params![id, new_name, db::now_ts()],
    )?;
    get_folder(conn, id)
}

/// 软删除：文件夹下还有未删除链接或子文件夹时拒绝（先删链接 / 子文件夹）
pub fn delete_folder(conn: &Connection, id: &str) -> anyhow::Result<()> {
    get_folder(conn, id)?;
    let links: i64 = conn.query_row(
        "SELECT COUNT(*) FROM links WHERE folder_id=?1 AND deleted=0",
        [id],
        |r| r.get(0),
    )?;
    if links > 0 {
        return Err(super::validation(format!("文件夹下还有 {links} 条链接，请先删除而不是删除文件夹")));
    }
    let children: i64 = conn.query_row(
        "SELECT COUNT(*) FROM link_folders WHERE parent_id=?1 AND deleted=0",
        [id],
        |r| r.get(0),
    )?;
    if children > 0 {
        return Err(super::validation(format!("文件夹下还有 {children} 个子文件夹，请先删除而不是删除文件夹")));
    }
    conn.execute(
        "UPDATE link_folders SET deleted=1, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
}

// ==================== links ====================

fn row_to_link(r: &rusqlite::Row) -> rusqlite::Result<Link> {
    Ok(Link {
        id: r.get("id")?,
        folder_id: r.get("folder_id")?,
        title: r.get("title")?,
        url: r.get("url")?,
        note: r.get("note")?,
        sort_order: r.get("sort_order")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn list_links(conn: &Connection, folder_id: &str) -> anyhow::Result<Vec<Link>> {
    get_folder(conn, folder_id)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM links WHERE deleted=0 AND folder_id=?1 ORDER BY sort_order, created_at",
    )?;
    let rows = stmt.query_map([folder_id], row_to_link)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn get_link(conn: &Connection, id: &str) -> anyhow::Result<Link> {
    Ok(conn
        .query_row(
            "SELECT * FROM links WHERE id=?1 AND deleted=0",
            [id],
            row_to_link,
        )
        .map_err(super::map_no_rows)?)
}

/// 系统浏览器打开用：只取 URL
pub fn get_url(conn: &Connection, id: &str) -> anyhow::Result<String> {
    Ok(conn
        .query_row(
            "SELECT url FROM links WHERE id=?1 AND deleted=0",
            [id],
            |r| r.get(0),
        )
        .map_err(super::map_no_rows)?)
}

fn is_valid_url(u: &str) -> bool {
    // http/https/file 三种 scheme 后都必须还有非空剩余部分（主机或路径），不引依赖、字符串判断即可
    if u.len() > 2048 {
        return false;
    }
    match u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
        .or_else(|| u.strip_prefix("file://"))
    {
        Some(rest) => !rest.is_empty(),
        None => false,
    }
}

pub fn create_link(
    conn: &Connection,
    folder_id: &str,
    title: &str,
    url: &str,
    note: Option<&str>,
) -> anyhow::Result<Link> {
    get_folder(conn, folder_id)?;
    let title = title.trim();
    if title.is_empty() {
        return Err(super::validation("链接标题不能为空"));
    }
    let url = url.trim();
    if !is_valid_url(url) {
        return Err(super::validation("无效链接地址（仅支持 http/https/file）"));
    }
    let id = db::new_id();
    let now = db::now_ts();
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM links WHERE deleted=0 AND folder_id=?1",
        [folder_id],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO links (id, folder_id, title, url, note, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        rusqlite::params![id, folder_id, title, url, note.unwrap_or_default(), next_order, now],
    )?;
    get_link(conn, &id)
}

pub fn update_link(
    conn: &Connection,
    id: &str,
    title: Option<&str>,
    url: Option<&str>,
    note: Option<&str>,
) -> anyhow::Result<Link> {
    let l = get_link(conn, id)?;
    let new_title = title.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(&l.title);
    let new_url = url.map(str::trim).unwrap_or(&l.url);
    if !is_valid_url(new_url) {
        return Err(super::validation("无效链接地址（仅支持 http/https/file）"));
    }
    let new_note = note.map(str::trim).unwrap_or(&l.note);
    conn.execute(
        "UPDATE links SET title=?2, url=?3, note=?4, updated_at=?5 WHERE id=?1",
        rusqlite::params![id, new_title, new_url, new_note, db::now_ts()],
    )?;
    get_link(conn, id)
}

pub fn delete_link(conn: &Connection, id: &str) -> anyhow::Result<()> {
    get_link(conn, id)?;
    conn.execute(
        "UPDATE links SET deleted=1, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    Ok(())
}

/// 撤销删除（C1：删除 toast 内嵌「撤销」入口）：翻回 deleted 位；对未删除行是幂等空操作
pub fn restore(conn: &Connection, id: &str) -> anyhow::Result<Link> {
    let n = conn.execute(
        "UPDATE links SET deleted=0, updated_at=?2 WHERE id=?1",
        rusqlite::params![id, db::now_ts()],
    )?;
    if n == 0 {
        return Err(super::validation(format!("链接不存在: {id}")));
    }
    get_link(conn, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let p = crate::domain::projects::create(&conn, "星屑旅人", "#c2843a", None).unwrap();
        (conn, p.id)
    }

    #[test]
    fn folder_crud_and_guard() {
        let (conn, pid) = setup();
        let f = create_folder(&conn, &pid, "参考资料", None).unwrap();
        assert_eq!(f.sort_order, 0);
        assert_eq!(f.parent_id, None);
        assert!(create_folder(&conn, &pid, "  ", None).is_err());
        assert!(create_folder(&conn, "no-such", "x", None).is_err());
        let f2 = create_folder(&conn, &pid, "工具", None).unwrap();
        assert_eq!(list_folders(&conn, &pid).unwrap().len(), 2);
        let f = update_folder(&conn, &f.id, Some("参考")).unwrap();
        assert_eq!(f.name, "参考");
        // 有链接时拒绝删除文件夹
        create_link(&conn, &f.id, "itch.io", "https://itch.io", None).unwrap();
        assert!(delete_folder(&conn, &f.id).is_err());
        assert!(delete_folder(&conn, &f2.id).is_ok());
        assert_eq!(list_folders(&conn, &pid).unwrap().len(), 1);
    }

    #[test]
    fn folder_nesting_depth_cycle_and_guard() {
        let (conn, pid) = setup();
        // 三层链：参考(1) → 子(2) → 孙(3)
        let a = create_folder(&conn, &pid, "参考", None).unwrap();
        let b = create_folder(&conn, &pid, "子", Some(&a.id)).unwrap();
        assert_eq!(b.parent_id.as_deref(), Some(a.id.as_str()));
        let c = create_folder(&conn, &pid, "孙", Some(&b.id)).unwrap();
        assert_eq!(list_folders(&conn, &pid).unwrap().len(), 3);
        // 第 4 层拒绝
        let err = create_folder(&conn, &pid, "曾孙", Some(&c.id)).unwrap_err().to_string();
        assert!(err.contains("最多 3 层"), "{err}");
        // 父文件夹不存在 / 跨项目拒绝
        assert!(create_folder(&conn, &pid, "x", Some("no-such")).is_err());
        let p2 = crate::domain::projects::create(&conn, "另一项目", "#5b8def", None).unwrap();
        let other = create_folder(&conn, &p2.id, "别项目", None).unwrap();
        let err = create_folder(&conn, &pid, "x", Some(&other.id)).unwrap_err().to_string();
        assert!(err.contains("不属于该项目"), "{err}");
        // 环检测：人为造环（a.parent_id=b）→ 再在 b 下建子文件夹被 check_parent 拒绝
        conn.execute(
            "UPDATE link_folders SET parent_id=?2 WHERE id=?1",
            rusqlite::params![a.id, b.id],
        )
        .unwrap();
        let err = create_folder(&conn, &pid, "环", Some(&b.id)).unwrap_err().to_string();
        assert!(err.contains("成环"), "{err}");
        // 环检测：直接自引用（a.parent_id=a）
        conn.execute(
            "UPDATE link_folders SET parent_id=?2 WHERE id=?1",
            rusqlite::params![a.id, a.id],
        )
        .unwrap();
        let err = create_folder(&conn, &pid, "环2", Some(&a.id)).unwrap_err().to_string();
        assert!(err.contains("成环"), "{err}");
        // 删除守卫：先恢复干净的两层链（环检测阶段把 a.parent_id 改成了自引用）
        conn.execute(
            "UPDATE link_folders SET parent_id=NULL WHERE id=?1",
            [&a.id],
        )
        .unwrap();
        // 有子文件夹（b.parent_id=a）时拒绝删 a
        conn.execute(
            "UPDATE link_folders SET parent_id=?2 WHERE id=?1",
            rusqlite::params![b.id, a.id],
        )
        .unwrap();
        let err = delete_folder(&conn, &a.id).unwrap_err().to_string();
        assert!(err.contains("子文件夹"), "{err}");
        // 叶子空文件夹可删
        assert!(delete_folder(&conn, &c.id).is_ok());
        // 先删子级再删父级
        assert!(delete_folder(&conn, &b.id).is_ok());
        assert!(delete_folder(&conn, &a.id).is_ok());
        assert_eq!(list_folders(&conn, &pid).unwrap().len(), 0);
    }

    #[test]
    fn valid_url_schemes() {
        // 合法：http/https/file 且 scheme 后有非空主机或路径
        for u in [
            "http://a.io",
            "https://a.io",
            "https://itch.io/games?x=1#top",
            "file:///C:/work/x.md",
            "file:///home/u/x.md",
        ] {
            assert!(is_valid_url(u), "应通过: {u}");
        }
        // 非法：空主机/空路径、超长、其他 scheme
        assert!(!is_valid_url("http://"));
        assert!(!is_valid_url("https://"));
        assert!(!is_valid_url("file://"));
        assert!(!is_valid_url("javascript:alert(1)"));
        assert!(!is_valid_url("ftp://bad"));
        assert!(!is_valid_url("notaurl"));
        assert!(!is_valid_url(""));
        let too_long = format!("https://{}", "a".repeat(2048));
        assert!(!is_valid_url(&too_long));
    }

    #[test]
    fn link_crud_and_validation() {
        let (conn, pid) = setup();
        let f = create_folder(&conn, &pid, "参考资料", None).unwrap();
        let l = create_link(&conn, &f.id, "itch.io", "https://itch.io", Some("发行平台")).unwrap();
        assert_eq!(l.sort_order, 0);
        assert_eq!(l.note, "发行平台");
        assert!(create_link(&conn, &f.id, "x", "ftp://bad", None).is_err());
        assert!(create_link(&conn, &f.id, "x", "javascript:alert(1)", None).is_err());
        assert!(create_link(&conn, &f.id, "x", "https://", None).is_err()); // 空主机
        assert!(create_link(&conn, &f.id, "x", "http://", None).is_err()); // 空主机
        assert!(create_link(&conn, &f.id, "  ", "https://a.io", None).is_err()); // 空标题
        assert!(create_link(&conn, &f.id, "x", "  ", None).is_err());
        let l2 = update_link(&conn, &l.id, None, Some("https://itch.io/games"), Some("")).unwrap();
        assert_eq!(l2.url, "https://itch.io/games");
        assert_eq!(l2.title, "itch.io"); // 未触碰字段保留
        // file:// scheme 放行
        let lf = create_link(&conn, &f.id, "设计稿", "file:///C:/work/design.pdf", None).unwrap();
        assert_eq!(lf.url, "file:///C:/work/design.pdf");
        let l2 = update_link(&conn, &lf.id, None, Some("file:///home/u/notes.md"), None).unwrap();
        assert_eq!(l2.url, "file:///home/u/notes.md");
        assert!(update_link(&conn, &l.id, None, Some("notaurl"), None).is_err());
        assert_eq!(get_url(&conn, &l.id).unwrap(), "https://itch.io/games");
        assert!(get_url(&conn, "no-such").is_err());
        delete_link(&conn, &l.id).unwrap();
        assert!(get_link(&conn, &l.id).is_err());
        delete_link(&conn, &lf.id).unwrap();
        assert_eq!(list_links(&conn, &f.id).unwrap().len(), 0);
    }
}
