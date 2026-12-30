//! Shared validation, transaction boundaries, wire models and date ranges.

use rusqlite::Connection;
use rusqlite::Error as SqliteError;

pub mod boards;
pub mod catalog;
pub mod decisions;
pub mod event_stream;
pub mod links;
pub mod milestones;
pub mod model;
pub mod overview;
pub mod period;
pub mod plugin_data;
pub mod projects;
pub mod quick_notes;
pub mod relations;
pub mod report;
pub mod runs;
pub mod todos;

/// 校验类错误标记（C9）：参数/状态校验失败——空标题、非法日期/status/颜色/URL/key、
/// 不存在 id、终态或重复操作等。MCP 层 downcast 识别后映射 `invalid_params`（-32602），
/// AI 可据此修正参数重试；GUI 侧只透传 Display 文本，行为不变。
/// 未标记的错误（DB / 时间换算 / IO 等）MCP 一律映射 `internal_error`（-32603）。
#[derive(Debug)]
pub struct ValidationError(String);

impl ValidationError {
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ValidationError {}

/// 构造校验类错误：消息文本与既有 `anyhow::bail!` 完全一致，仅多一层类型标记。
pub fn validation(msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(ValidationError(msg.into()))
}

/// 实体 get 的「行不存在」归类：`QueryReturnedNoRows` → 校验类（消息文本保持 rusqlite
/// 原样），其余 DB 错误照旧视为内部错。
pub fn map_no_rows(e: SqliteError) -> anyhow::Error {
    match e {
        SqliteError::QueryReturnedNoRows => validation(e.to_string()),
        other => other.into(),
    }
}

/// Merge just one editable text field under the caller's write lock. Fields
/// omitted by MCP and fields unchanged in a desktop form keep the live value.
fn edit_text<'a>(
    label: &str,
    current: &'a str,
    expected: Option<&str>,
    proposed: Option<&'a str>,
) -> anyhow::Result<&'a str> {
    let Some(value) = proposed else {
        return Ok(current);
    };
    if let Some(original) = expected {
        if value == original || value == current {
            return Ok(current);
        }
        if current != original {
            return Err(validation(format!("{label}已被更新，请核对最新内容后重试")));
        }
    }
    Ok(value)
}

/// Keep related reads on one SQLite snapshot. Reuse an enclosing transaction
/// when invoked from an MCP request or while exporting an existing snapshot.
pub fn with_read_snapshot<T>(
    conn: &Connection,
    read: impl FnOnce(&Connection) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    if !conn.is_autocommit() {
        return read(conn);
    }
    let tx = conn.unchecked_transaction()?;
    let result = read(&tx)?;
    tx.commit()?;
    Ok(result)
}

// —— 可组合写事务 ——
//
// SQLite 不支持嵌套 BEGIN。领域函数（decisions::resolve / agent_tasks::append_run_log 等）
// 既要能独立调用，也要能被 Pi 宿主包进外层事务；统一用「外层无事务 → BEGIN IMMEDIATE，
// 已有事务 → SAVEPOINT」的辅助，禁止复制业务逻辑、禁止先写业务后另记幂等。
static SAVEPOINT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 在当前连接上执行一个可组合事务单元：
/// - `conn.is_autocommit()`：开启 `BEGIN IMMEDIATE`，成功 COMMIT、失败 ROLLBACK；
/// - 已在外层事务内：开启唯一命名 SAVEPOINT，成功 RELEASE、失败 ROLLBACK TO + RELEASE。
///
/// 只接受同步闭包（rusqlite 连接非 Send）；调用方不要在其中做阻塞 IO 之外的长时间等待。
pub fn with_immediate_tx<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    if conn.is_autocommit() {
        crate::db::retry_locked(|| Ok(conn.execute_batch("BEGIN IMMEDIATE")?))?;
        match f(conn) {
            Ok(v) => {
                if let Err(err) = conn.execute_batch("COMMIT") {
                    // A deferred FK failure or a full volume can leave a transaction
                    // open. Never let a reused connection observe partial replay.
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(err.into());
                }
                Ok(v)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    } else {
        let name = format!(
            "domain_sp_{}",
            SAVEPOINT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        conn.execute_batch(&format!("SAVEPOINT {name}"))?;
        match f(conn) {
            Ok(v) => {
                conn.execute_batch(&format!("RELEASE {name}"))?;
                Ok(v)
            }
            Err(e) => {
                let _ = conn.execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"));
                Err(e)
            }
        }
    }
}

// —— 关键词检索（E1 跨实体检索，`LIKE` 子串扩参、零迁移、上限 200 + truncated） ——

/// 关键词检索的结果上限（**200 条 + `truncated` 旗标，不无声截断**）。
/// 带 `keyword` 的列表查询按「多取 1 条」判定是否截断（见 `ListPage::cut`）。
pub const SEARCH_LIMIT: usize = 200;

/// 列表查询结果 + 截断旗标：`truncated = true` 表示命中数超过 `SEARCH_LIMIT`，
/// `items` 只含前 `SEARCH_LIMIT` 条。未带关键词的查询恒 `false`（行为与旧版一致）。
#[derive(Debug, Clone)]
pub struct ListPage<T> {
    pub items: Vec<T>,
    pub truncated: bool,
}

impl<T> ListPage<T> {
    /// 无关键词的查询（不设上限）：行为与 E1 之前完全一致，旗标恒 `false`。
    pub fn plain(items: Vec<T>) -> Self {
        Self {
            items,
            truncated: false,
        }
    }

    /// 关键词查询按上限裁定截断：取数时多取 1 条（`SEARCH_LIMIT + 1`），多出来即「还有命中」。
    pub fn cut(mut items: Vec<T>) -> Self {
        let truncated = items.len() > SEARCH_LIMIT;
        if truncated {
            items.truncate(SEARCH_LIMIT);
        }
        Self { items, truncated }
    }
}

/// 关键词的 LIKE 模式（`%kw%`）：`\` / `%` / `_` 预转义，配 `ESCAPE '\'` 只作字面量匹配
/// （搜「100%」不会命中「100x」）。转义纪律单点在此——随手记 / 待办 / 待决定三处共用。
pub fn like_pattern(keyword: &str) -> String {
    let escaped = keyword
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// 把关键词子句拼进 `sql` 与参数表：`(col1 LIKE ? ESCAPE '\' OR col2 LIKE ? ESCAPE '\')`，
/// 与既有过滤是 **AND** 关系。`columns` 由调用方给列名（编译期字面量，无注入面）。
/// 空串 / 纯空白的忽略在调用方（`trim` 后判空）——本函数只负责拼装。
pub fn push_like_clause(
    sql: &mut String,
    params: &mut Vec<Box<dyn rusqlite::ToSql>>,
    columns: &[&str],
    keyword: &str,
) {
    let pat = like_pattern(keyword);
    sql.push_str(" AND (");
    for (i, col) in columns.iter().enumerate() {
        if i > 0 {
            sql.push_str(" OR ");
        }
        sql.push_str(col);
        sql.push_str(" LIKE ? ESCAPE '\\'");
    }
    sql.push(')');
    for _ in columns {
        params.push(Box::new(pat.clone()));
    }
}

/// 关键词检索的 SQL `LIMIT` 片段（多取 1 条以判定截断）；调用方在 `ORDER BY` 之后追加。
pub fn search_limit_clause() -> String {
    format!(" LIMIT {}", SEARCH_LIMIT + 1)
}
