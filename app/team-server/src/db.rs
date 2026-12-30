use super::*;
use rusqlite::{OpenFlags, OptionalExtension};
use std::path::Path;

const APP_ID: i64 = 0x5742544D;
pub(super) const SCHEMA: &str = "
CREATE TABLE team_meta(id INTEGER PRIMARY KEY CHECK(id=1),team_id TEXT NOT NULL,forum_origin TEXT NOT NULL,client_id TEXT NOT NULL);
CREATE TABLE members(id TEXT PRIMARY KEY NOT NULL,forum_sub TEXT NOT NULL UNIQUE,name TEXT NOT NULL,username TEXT NOT NULL);
CREATE TABLE sessions(token_hash BLOB PRIMARY KEY NOT NULL,member_id TEXT NOT NULL REFERENCES members(id),grant_id TEXT NOT NULL,expires_at INTEGER NOT NULL);
CREATE INDEX expiry ON sessions(expires_at);
CREATE TABLE projects(id TEXT PRIMARY KEY NOT NULL,title TEXT NOT NULL,goal TEXT NOT NULL,stage TEXT NOT NULL,exit_criteria TEXT NOT NULL,stage_reason TEXT NOT NULL,
 owner_id TEXT NOT NULL REFERENCES members(id),version INTEGER NOT NULL CHECK(version>0),updated_at TEXT NOT NULL);
CREATE TABLE tasks(id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),title TEXT NOT NULL,purpose TEXT NOT NULL,acceptance TEXT NOT NULL,
 assignee_id TEXT REFERENCES members(id),assignment TEXT NOT NULL CHECK(assignment IN ('unassigned','claimed','assigned')),status TEXT NOT NULL CHECK(status IN ('todo','doing','done')),
 blocked_reason TEXT NOT NULL,help_needed TEXT NOT NULL,progress TEXT NOT NULL,result TEXT NOT NULL,due_date TEXT,version INTEGER NOT NULL CHECK(version>0),updated_at TEXT NOT NULL,
 CHECK((assignee_id IS NULL)=(assignment='unassigned')));
CREATE INDEX tasks_by_project ON tasks(project_id);
CREATE TABLE dependencies(task_id TEXT NOT NULL REFERENCES tasks(id),depends_on TEXT NOT NULL REFERENCES tasks(id),PRIMARY KEY(task_id,depends_on),CHECK(task_id<>depends_on));
CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),task_id TEXT REFERENCES tasks(id),
 actor_id TEXT NOT NULL REFERENCES members(id),actor_name TEXT NOT NULL,via TEXT NOT NULL CHECK(via='member'),kind TEXT NOT NULL,summary TEXT NOT NULL,at TEXT NOT NULL);
CREATE TABLE change_receipts(member_id TEXT NOT NULL REFERENCES members(id),request_id TEXT NOT NULL,payload_hash BLOB NOT NULL,response TEXT NOT NULL,PRIMARY KEY(member_id,request_id));
";
fn open(path: &Path, create: bool) -> anyhow::Result<Connection> {
    ensure!(
        path.is_absolute() && !path.is_dir(),
        "请指定团队库文件的绝对路径"
    );
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let c = Connection::open_with_flags(path, flags)?;
    c.busy_timeout(Duration::from_secs(5))?;
    c.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")?;
    Ok(c)
}
pub(super) fn migrate_through_v4(
    tx: &rusqlite::Transaction<'_>,
    origin: &str,
    client: &str,
) -> anyhow::Result<(String, i64)> {
    let app: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if app == 0 && version == 0 {
        let count: i64 = tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
        ensure!(count == 0, "需要独立空库");
        tx.execute_batch(SCHEMA)?;
        tx.execute(
            "INSERT INTO team_meta VALUES(1,?1,?2,?3)",
            params![uuid(), origin, client],
        )?;
        tx.pragma_update(None, "application_id", APP_ID)?;
        tx.pragma_update(None, "user_version", 1)?;
    } else {
        ensure!(
            app == APP_ID && (1..=5).contains(&version),
            "此文件不是支持的团队库"
        )
    }
    let team: String = tx.query_row(
        "SELECT team_id FROM team_meta WHERE forum_origin=?1 AND client_id=?2",
        params![origin, client],
        |r| r.get(0),
    )?;
    // A v1 done task may have been edited later. Its completion time is
    // unknown, even when an updated_at value is present.
    if version < 2 {
        tx.execute_batch(
            "ALTER TABLE tasks ADD COLUMN done_at TEXT;
             ALTER TABLE tasks ADD COLUMN completed_by TEXT REFERENCES members(id);",
        )?;
        tx.pragma_update(None, "user_version", 2)?;
    }
    if version < 3 {
        tx.execute_batch(include_str!("v3.sql"))?;
        tx.pragma_update(None, "user_version", 3)?;
    }
    // Early V3 fixtures already have materials but no per-field authorship.
    // Never infer a text author from the most recent task event.
    tx.execute_batch("CREATE TABLE IF NOT EXISTS task_text_sources(
        task_id TEXT NOT NULL REFERENCES tasks(id),field TEXT NOT NULL CHECK(field IN ('progress','result')),
        actor_id TEXT NOT NULL REFERENCES members(id),actor_name TEXT NOT NULL,via TEXT NOT NULL CHECK(via IN ('member','ai')),
        PRIMARY KEY(task_id,field)
    );")?;
    // History is independent of the bounded event feed and of later edits.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS decision_actions(
        id TEXT PRIMARY KEY NOT NULL,project_id TEXT NOT NULL REFERENCES projects(id),
        project_title TEXT NOT NULL,project_version INTEGER NOT NULL CHECK(project_version>0),
        material_id TEXT NOT NULL,material_version INTEGER NOT NULL,
        actor_id TEXT NOT NULL REFERENCES members(id),actor_name TEXT NOT NULL,at TEXT NOT NULL,
        stage_json TEXT,tasks_json TEXT NOT NULL,
        FOREIGN KEY(material_id,material_version) REFERENCES material_versions(material_id,version)
    );
    CREATE INDEX IF NOT EXISTS decision_actions_project ON decision_actions(project_id);",
    )?;
    if version < 4 {
        tx.execute_batch(include_str!("v4.sql"))?;
        let projects = tx
            .prepare("SELECT id FROM projects")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for project in projects {
            planning::seed(tx, &project)?;
        }
        tx.pragma_update(None, "user_version", 4)?;
    }
    Ok((team, version))
}
pub fn init(path: &Path, origin: &str, client: &str) -> anyhow::Result<String> {
    let mut c = open(path, true)?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (team, version) = migrate_through_v4(&tx, origin, client)?;
    if version < 5 {
        tx.execute_batch(include_str!("v5.sql"))?;
        tx.pragma_update(None, "user_version", 5)?;
    }
    // Early V5 databases also lack a record of which grants predate V5.
    // Only an explicit new grant can opt in to the planning snapshot.
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('delegations') WHERE name='snapshot_version')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute_batch(
            "ALTER TABLE delegations ADD COLUMN snapshot_version INTEGER NOT NULL
             DEFAULT 4 CHECK(snapshot_version IN (4,5));",
        )?;
    }
    // Also cover an early database in which decision_actions had to be recreated above.
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('decision_actions') WHERE name='via')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE decision_actions ADD COLUMN via TEXT NOT NULL DEFAULT 'member' CHECK(via IN ('member','ai'));")?;
    }
    tx.commit()?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    Ok(team)
}
pub async fn run<T: Send + 'static>(
    s: &App,
    f: impl FnOnce(&mut Connection) -> Api<T> + Send + 'static,
) -> Api<T> {
    let s = s.clone();
    tokio::task::spawn_blocking(move || {
        let mut c = open(&s.db, false).map_err(|_| INTERNAL)?;
        let ok: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM team_meta
               WHERE id=1 AND team_id=?1 AND forum_origin=?2 AND client_id=?3)",
            params![s.team_id, s.forum.origin, s.forum.client],
            |r| r.get(0),
        )?;
        if !ok {
            return Err(INTERNAL);
        }
        f(&mut c)
    })
    .await
    .map_err(|_| INTERNAL)?
}
pub struct Identity {
    pub id: String,
    pub name: String,
    pub username: String,
    pub sub: String,
    pub grant: String,
    pub agent: Option<delegation::Grant>,
}
pub fn session(c: &Connection, digest: &[u8]) -> Api<Identity> {
    c.query_row(
        "SELECT m.id,m.name,m.username,m.forum_sub,s.grant_id FROM sessions s
         JOIN members m ON s.member_id=m.id WHERE s.token_hash=?1 AND s.expires_at>?2",
        params![digest, Utc::now().timestamp()],
        |r| {
            Ok(Identity {
                id: r.get(0)?,
                name: r.get(1)?,
                username: r.get(2)?,
                sub: r.get(3)?,
                grant: r.get(4)?,
                agent: None,
            })
        },
    )
    .optional()?
    .ok_or(AUTH)
}
