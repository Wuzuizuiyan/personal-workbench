//! 随手记：录入、按日/板块/关键词检索（灵感池数据源）。

use super::model::QuickNote;
use crate::db;
use rusqlite::Connection;

fn row_to_note(r: &rusqlite::Row) -> rusqlite::Result<QuickNote> {
    Ok(QuickNote {
        id: r.get("id")?,
        date: r.get("date")?,
        board_id: r.get("board_id")?,
        project_id: r.get("project_id")?,
        content: r.get("content")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

pub fn get(conn: &Connection, id: &str) -> anyhow::Result<QuickNote> {
    conn.query_row(
        "SELECT * FROM quick_notes WHERE id=?1 AND deleted=0",
        [id],
        row_to_note,
    )
    .map_err(super::map_no_rows)
}

pub fn create(
    conn: &db::Context<'_>,
    date: &str,
    content: &str,
    board_id: Option<&str>,
) -> anyhow::Result<QuickNote> {
    create_in_project(conn, date, content, board_id, None)
}

/// create 的项目维度版本：可选携带 project_id（不强制）；缺省与 create 完全一致
pub fn create_in_project(
    conn: &db::Context<'_>,
    date: &str,
    content: &str,
    board_id: Option<&str>,
    project_id: Option<&str>,
) -> anyhow::Result<QuickNote> {
    conn.write(|conn| {
        super::period::parse_date(date)?;
        let content = content.trim();
        if content.is_empty() {
            return Err(super::validation("随手记内容不能为空"));
        }
        if let Some(bid) = board_id {
            super::boards::get(conn, bid)?;
        }
        if let Some(pid) = project_id {
            super::projects::get(conn, pid)?;
        }
        let id = db::new_id();
        let now = conn.now_ts();
        conn.execute(
            "INSERT INTO quick_notes (id, date, board_id, project_id, content, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            rusqlite::params![id, date, board_id, project_id, content, now],
        )?;
        get(conn, &id)
    })
}

pub fn update_content(conn: &db::Context<'_>, id: &str, content: &str) -> anyhow::Result<QuickNote> {
    conn.write(|conn| {
        get(conn, id)?;
        let content = content.trim();
        if content.is_empty() {
            return Err(super::validation("随手记内容不能为空"));
        }
        conn.execute(
            "UPDATE quick_notes SET content=?2, updated_at=?3 WHERE id=?1",
            rusqlite::params![id, content, conn.now_ts()],
        )?;
        get(conn, id)
    })
}

pub fn delete(conn: &db::Context<'_>, id: &str) -> anyhow::Result<()> {
    delete_returning(conn, id).map(drop)
}

pub fn delete_returning(conn: &db::Context<'_>, id: &str) -> anyhow::Result<QuickNote> {
    conn.write(|conn| {
        let before = get(conn, id)?;
        super::relations::delete_parent(conn, super::relations::Parent::Note, id)?;
        Ok(before)
    })
}

/// 撤销删除（C1：删除 toast 内嵌「撤销」入口）：翻回 deleted 位；对未删除行是幂等空操作
pub fn restore(conn: &db::Context<'_>, id: &str) -> anyhow::Result<QuickNote> {
    super::relations::restore(conn, super::relations::Restorable::Note, id, get)
}

pub fn list_by_date(conn: &Connection, date: &str) -> anyhow::Result<Vec<QuickNote>> {
    list_by_date_filtered(conn, date, None)
}

/// 按日查询 + 可选项目过滤（缺省 = 旧行为，与 list_by_date 完全一致）；
/// 供 list_notes_by_date 命令的项目过滤入口使用，日报等既有调用方保持走 list_by_date
pub fn list_by_date_filtered(
    conn: &Connection,
    date: &str,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<QuickNote>> {
    super::period::parse_date(date)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM quick_notes WHERE deleted=0 AND date=?1
         AND (?2 IS NULL OR project_id = ?2) ORDER BY created_at")?;
    let rows = stmt.query_map(rusqlite::params![date, project_id], row_to_note)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Calendar dots need dates only. This query never materializes note bodies.
pub fn calendar_dates(
    conn: &Connection,
    from: &str,
    to: &str,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<String>> {
    super::period::parse_date(from)?;
    super::period::parse_date(to)?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT date FROM quick_notes
         WHERE deleted=0 AND date BETWEEN ?1 AND ?2 AND (?3 IS NULL OR project_id=?3)
         ORDER BY date",
    )?;
    let dates = stmt.query_map(rusqlite::params![from, to, project_id], |r| r.get(0))?;
    Ok(dates.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Stream the complete appendix in chronological order. Interactive search
/// keeps its own limit and ordering independently of report rendering.
pub(crate) fn visit_report_notes(
    conn: &Connection,
    from: &str,
    to: &str,
    mut visit: impl FnMut(QuickNote),
) -> anyhow::Result<()> {
    super::period::parse_date(from)?;
    super::period::parse_date(to)?;
    let mut stmt = conn.prepare(
        "SELECT * FROM quick_notes WHERE deleted=0 AND date BETWEEN ?1 AND ?2
         ORDER BY date, created_at",
    )?;
    for row in stmt.query_map([from, to], row_to_note)? {
        visit(row?);
    }
    Ok(())
}

/// 灵感池检索：关键词 + 板块 + 日期区间 + 项目，全部可选；按日期倒序。
/// 关键词为 `content` 的 LIKE 子串（`%` / `_` / `\` 预转义 + `ESCAPE '\'`，与待办 / 待决定的
/// 关键词面共用 `domain/mod.rs::push_like_clause`——通配符只作字面量匹配，搜「100%」不会命中「100x」）；
/// 旧数组接口取前 500 条。需要续读时用 search_page 或 search_mcp_page。
pub fn search(
    conn: &Connection,
    keyword: Option<&str>,
    board_id: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    project_id: Option<&str>,
) -> anyhow::Result<Vec<QuickNote>> {
    search_with_id(conn, keyword, board_id, from, to, project_id, None)
}

/// 通过决定等来源回查原记录。先精确过滤再取前 500 条，避免旧记录被截断。
pub fn search_with_id(
    conn: &Connection,
    keyword: Option<&str>,
    board_id: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    project_id: Option<&str>,
    note_id: Option<&str>,
) -> anyhow::Result<Vec<QuickNote>> {
    search_page(conn, keyword, board_id, from, to, project_id, note_id, None)
}

#[derive(Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct NoteCursor {
    pub date: String,
    pub created_at: String,
    pub id: String,
}

#[derive(serde::Deserialize)]
pub struct NotePage {
    pub cursor: Option<NoteCursor>,
    pub limit: usize,
}

/// 交互页多取一条判断是否可续读。未指定页面时保留原有数组及上限。
pub fn search_page(
    conn: &Connection,
    keyword: Option<&str>,
    board_id: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    project_id: Option<&str>,
    note_id: Option<&str>,
    page: Option<&NotePage>,
) -> anyhow::Result<Vec<QuickNote>> {
    query_page(conn, keyword, board_id, from, to, project_id, note_id, page, 100, false)
}

/// 个人 MCP 的无项目查询一直允许检索归档项目。保持此范围，不套用灵感池的隐藏规则。
pub fn search_mcp_page(
    conn: &Connection,
    keyword: Option<&str>,
    board_id: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    project_id: Option<&str>,
    note_id: Option<&str>,
    page: &NotePage,
    include_archived: bool,
) -> anyhow::Result<Vec<QuickNote>> {
    query_page(conn, keyword, board_id, from, to, project_id, note_id, Some(page), 500, include_archived)
}

fn query_page(
    conn: &Connection,
    keyword: Option<&str>,
    board_id: Option<&str>,
    from: Option<&str>,
    to: Option<&str>,
    project_id: Option<&str>,
    note_id: Option<&str>,
    page: Option<&NotePage>,
    maximum: usize,
    include_archived: bool,
) -> anyhow::Result<Vec<QuickNote>> {
    let mut sql = String::from("SELECT * FROM quick_notes WHERE deleted=0");
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![];
    if let Some(id) = note_id {
        sql.push_str(" AND id = ?");
        params.push(Box::new(id.to_string()));
    }
    if let Some(k) = keyword.map(str::trim).filter(|k| !k.is_empty()) {
        super::push_like_clause(&mut sql, &mut params, &["content"], k);
    }
    if let Some(b) = board_id {
        sql.push_str(" AND board_id = ?");
        params.push(Box::new(b.to_string()));
    }
    if let Some(f) = from {
        super::period::parse_date(f)?;
        sql.push_str(" AND date >= ?");
        params.push(Box::new(f.to_string()));
    }
    if let Some(t) = to {
        super::period::parse_date(t)?;
        sql.push_str(" AND date <= ?");
        params.push(Box::new(t.to_string()));
    }
    if let Some(p) = project_id {
        sql.push_str(" AND project_id = ?");
        params.push(Box::new(p.to_string()));
    }
    let limit = if let Some(page) = page {
        if !(1..=maximum).contains(&page.limit) {
            return Err(super::validation(format!("随手记每页须为 1 到 {maximum} 条")));
        }
        // 项目详情允许回查归档项目。灵感池全局查询须在 LIMIT 前排除归档项目。
        if !include_archived && project_id.is_none() {
            sql.push_str(" AND NOT EXISTS (SELECT 1 FROM projects p WHERE p.id=quick_notes.project_id AND p.deleted=0 AND p.archived=1)");
        }
        if let Some(cursor) = &page.cursor {
            super::period::parse_date(&cursor.date)?;
            if cursor.id.trim().is_empty() || cursor.created_at.trim().is_empty() {
                return Err(super::validation("随手记游标不完整"));
            }
            sql.push_str(" AND (date, created_at, id) < (?, ?, ?)");
            params.push(Box::new(cursor.date.clone()));
            params.push(Box::new(cursor.created_at.clone()));
            params.push(Box::new(cursor.id.clone()));
        }
        page.limit + 1
    } else {
        500
    };
    sql.push_str(" ORDER BY date DESC, created_at DESC, id DESC LIMIT ?");
    params.push(Box::new(limit as i64));
    let mut stmt = conn.prepare(&sql)?;
    let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
    let rows = stmt.query_map(param_refs.as_slice(), row_to_note)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_pages_keep_equal_times_filters_and_archive_scope() {
        let (c, board) = setup();
        let ctx = crate::db::context(&c);
        let project = crate::domain::projects::create(&ctx, "记录", "#abcdef", None).unwrap();
        c.execute(
            "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<507)
             INSERT INTO quick_notes (id, date, created_at, updated_at, board_id, project_id, content)
             SELECT printf('%04d',x), '2025-12-01', '2025-12-01 12:00:00', '2025-12-01 12:00:00',
                    ?1, ?2, CASE WHEN x=507 THEN '无关' ELSE '100%' END FROM n",
            [&board, &project.id],
        ).unwrap();
        let read = |page: &NotePage, pid: Option<&str>| search_page(
            &c, Some("100%"), Some(&board), None, None, pid, None, Some(page)
        ).unwrap();
        let mut page = NotePage { cursor: None, limit: 50 };
        let mut ids = Vec::new();
        loop {
            let mut rows = read(&page, Some(&project.id));
            assert!(rows.len() <= 51);
            let more = rows.len() > page.limit;
            rows.truncate(page.limit);
            let last = rows.last().unwrap();
            page.cursor = Some(NoteCursor {
                date: last.date.clone(), created_at: last.created_at.clone(), id: last.id.clone()
            });
            ids.extend(rows.into_iter().map(|n| n.id));
            if !more { break; }
        }
        assert_eq!(ids, (1..=506).rev().map(|i| format!("{i:04}")).collect::<Vec<_>>());
        crate::domain::projects::set_archived(&ctx, &project.id, true).unwrap();
        page.cursor = None;
        assert!(read(&page, None).is_empty());
        assert_eq!(read(&page, Some(&project.id)).len(), 51);
        let mcp = |limit| search_mcp_page(
            &c, Some("100%"), Some(&board), None, None, None, None, &NotePage {cursor: None, limit}, true
        );
        assert_eq!(mcp(500).unwrap().len(), 501);
        assert!(mcp(0).is_err());
        assert!(mcp(501).is_err());
        assert!(search_mcp_page(
            &c, Some("100%"), Some(&board), None, None, None, None, &page, false
        ).unwrap().is_empty());
    }

    fn setup() -> (Connection, String) {
        let conn = crate::db::test_conn();
        let b = crate::domain::boards::create(&crate::db::context(&conn), "程序", "#5b8def").unwrap();
        (conn, b.id)
    }

    #[test]
    fn calendar_dates_ignore_search_limit_and_respect_scope_and_boundaries() {
        let (c, _) = setup();
        let ctx = crate::db::context(&c);
        let p = crate::domain::projects::create(&ctx, "scope", "#123456", None).unwrap();
        create_in_project(&ctx, "2026-10-01", "early", None, Some(&p.id)).unwrap();
        for _ in 0..500 {
            create(&ctx, "2026-10-03", "late", None).unwrap();
        }
        let hidden = create(&ctx, "2026-10-02", "removed", None).unwrap();
        delete(&ctx, &hidden.id).unwrap();
        create(&ctx, "2026-10-04", "outside", None).unwrap();
        let dates = |project| calendar_dates(&c, "2026-10-01", "2026-10-03", project).unwrap();
        assert_eq!(dates(None), ["2026-10-01", "2026-10-03"]);
        assert_eq!(dates(Some(p.id.as_str())), ["2026-10-01"]);
        assert_eq!(search(&c, None, None, None, None, None).unwrap().len(), 500);
        assert!(calendar_dates(&c, "invalid", "2026-10-01", None).is_err());
    }

    #[test]
    fn crud_and_search() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        create(&ctx, "2026-10-10", "跳跃 bug 根因找到了", Some(&bid)).unwrap();
        create(&ctx, "2026-10-09", "节奏表横轴用时间", None).unwrap();
        create(&ctx, "2026-10-08", "bug 复现步骤备忘", Some(&bid)).unwrap();
        assert!(create(&ctx, "2026-10-10", "   ", None).is_err());
        assert!(create(&ctx, "bad-date", "x", None).is_err());

        assert_eq!(list_by_date(&conn, "2026-10-10").unwrap().len(), 1);
        assert_eq!(search(&conn, Some("bug"), None, None, None, None).unwrap().len(), 2);
        assert_eq!(search(&conn, None, Some(&bid), None, None, None).unwrap().len(), 2);
        assert_eq!(
            search(&conn, None, None, Some("2026-10-09"), Some("2026-10-10"), None).unwrap().len(),
            2
        );
        // 倒序
        let all = search(&conn, None, None, None, None, None).unwrap();
        assert!(all[0].date >= all[1].date);
    }

    #[test]
    fn search_note_by_id_precedes_limit_and_respects_filters_and_deletion() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let pid = crate::domain::projects::create(&ctx, "试玩", "#c2843a", None).unwrap().id;
        let old = create_in_project(&ctx, "2026-01-01", "原问题", Some(&bid), Some(&pid)).unwrap();
        for _ in 0..500 {
            create(&ctx, "2026-01-02", "稍晚", None).unwrap();
        }
        let latest = search(&conn, None, None, None, None, None).unwrap();
        assert_eq!(latest.len(), 500);
        assert!(!latest.iter().any(|n| n.id == old.id));
        let matching = search_with_id(
            &conn, Some("原"), Some(&bid), Some("2026-01-01"), Some("2026-01-01"), Some(&pid), Some(&old.id),
        ).unwrap();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].id, old.id);
        let find = |project| search_with_id(&conn, None, None, None, None, project, Some(&old.id)).unwrap();
        assert!(find(Some("another")).is_empty());
        delete(&ctx, &old.id).unwrap();
        assert!(find(None).is_empty());
        restore(&ctx, &old.id).unwrap();
        assert_eq!(find(None)[0].content, old.content);
    }

    #[test]
    fn search_by_project() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let n = create(&ctx, "2026-10-10", "跳跃 bug 根因找到了", Some(&bid)).unwrap();
        create(&ctx, "2026-10-09", "节奏表横轴用时间", None).unwrap();
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        conn.execute(
            "UPDATE quick_notes SET project_id=?1 WHERE id=?2",
            rusqlite::params![pid, n.id],
        )
        .unwrap();
        assert_eq!(search(&conn, None, None, None, None, None).unwrap().len(), 2); // 缺省 = 旧行为
        assert_eq!(search(&conn, None, None, None, None, Some(&pid)).unwrap().len(), 1);
        assert_eq!(
            search(&conn, Some("跳跃"), None, None, None, Some(&pid)).unwrap().len(),
            1
        );
    }

    #[test]
    fn delete_then_restore_same_id_preserves_content() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let n = create(&ctx, "2026-10-10", "删除后撤销原文", Some(&bid)).unwrap();
        delete(&ctx, &n.id).unwrap();
        assert!(get(&conn, &n.id).is_err());
        assert_eq!(list_by_date(&conn, "2026-10-10").unwrap().len(), 0);

        let restored = restore(&ctx, &n.id).unwrap();
        assert_eq!(restored.id, n.id);
        assert_eq!(restored.content, n.content);
        assert_eq!(restored.date, n.date);
        assert_eq!(restored.board_id, n.board_id);
    }

    #[test]
    fn restore_repeat_and_unknown_id_semantics() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let n = create(&ctx, "2026-10-10", "幂等撤销", Some(&bid)).unwrap();
        // 未删除行上恢复：幂等返回同一行，不制造副本
        let same = restore(&ctx, &n.id).unwrap();
        assert_eq!(same.id, n.id);
        delete(&ctx, &n.id).unwrap();
        let once = restore(&ctx, &n.id).unwrap();
        let twice = restore(&ctx, &n.id).unwrap();
        assert_eq!(once.id, twice.id);
        assert_eq!(once.content, twice.content);
        assert_eq!(list_by_date(&conn, "2026-10-10").unwrap().len(), 1);

        let err = restore(&ctx, "no-such-note").unwrap_err();
        assert!(err.to_string().contains("随手记不存在"));
    }

    #[test]
    fn create_with_project_and_list_filter() {
        let (conn, bid) = setup();
        let ctx = crate::db::context(&conn);
        let pid = crate::domain::projects::create(&ctx, "星屑旅人", "#c2843a", None).unwrap().id;
        // create 可选携带 project_id；旧调用（None）行为不变
        let n = create_in_project(&ctx, "2026-10-10", "项目灵感甲", Some(&bid), Some(&pid)).unwrap();
        assert_eq!(n.project_id.as_deref(), Some(pid.as_str()));
        create(&ctx, "2026-10-10", "无项目灵感", None).unwrap();
        // 校验项目存在性
        assert!(create_in_project(&ctx, "2026-10-10", "x", None, Some("no-such")).is_err());
        // list_by_date 缺省 = 旧行为（NULL 与任意项目都出现）
        assert_eq!(list_by_date(&conn, "2026-10-10").unwrap().len(), 2);
        // 项目过滤 = 只看该项目（不排除语义，NULL 不出现）
        assert_eq!(list_by_date_filtered(&conn, "2026-10-10", Some(&pid)).unwrap().len(), 1);
        assert_eq!(list_by_date_filtered(&conn, "2026-10-10", None).unwrap().len(), 2);
        assert_eq!(list_by_date_filtered(&conn, "2026-10-09", Some(&pid)).unwrap().len(), 0);
    }
}
