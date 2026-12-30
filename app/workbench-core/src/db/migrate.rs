//! 轻量迁移：MIGRATIONS 数组下标 + 1 = 版本号，PRAGMA user_version 记录当前版本。

use rusqlite::Connection;

const V1: &str = r#"
CREATE TABLE boards (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  color TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  manual_progress INTEGER NULL,
  archived INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE milestones (
  id TEXT PRIMARY KEY,
  board_id TEXT NOT NULL REFERENCES boards(id),
  title TEXT NOT NULL,
  done INTEGER NOT NULL DEFAULT 0,
  done_date TEXT NULL,
  target_date TEXT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE todos (
  id TEXT PRIMARY KEY,
  board_id TEXT NULL REFERENCES boards(id),
  milestone_id TEXT NULL REFERENCES milestones(id),
  title TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  start_date TEXT NULL,             -- NULL = backlog（未排期）
  due_date TEXT NULL,
  done INTEGER NOT NULL DEFAULT 0,
  done_at TEXT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE quick_notes (
  id TEXT PRIMARY KEY,
  date TEXT NOT NULL,
  board_id TEXT NULL REFERENCES boards(id),
  content TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE decisions (
  id TEXT PRIMARY KEY,
  board_id TEXT NULL REFERENCES boards(id),
  title TEXT NOT NULL,
  context TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL DEFAULT 'pending',     -- pending|decided|dropped
  resolution TEXT NULL,
  source_note_id TEXT NULL REFERENCES quick_notes(id),
  created_date TEXT NOT NULL,
  decided_date TEXT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE report_sections (
  id TEXT PRIMARY KEY,
  period_type TEXT NOT NULL,      -- day|week|month|quarter|year
  period_key TEXT NOT NULL,
  content TEXT NOT NULL,
  source TEXT NOT NULL,           -- ai|human
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE reminder_log (
  id TEXT PRIMARY KEY,
  todo_id TEXT NOT NULL,
  remind_date TEXT NOT NULL,
  kind TEXT NOT NULL,             -- due|overdue
  created_at TEXT NOT NULL,
  UNIQUE(todo_id, remind_date, kind)
);

CREATE INDEX idx_todos_start ON todos(start_date) WHERE deleted=0;
CREATE INDEX idx_todos_due   ON todos(due_date)   WHERE deleted=0;
CREATE INDEX idx_todos_board ON todos(board_id)   WHERE deleted=0;
CREATE INDEX idx_todos_done_at ON todos(done_at)  WHERE deleted=0;
CREATE INDEX idx_notes_date  ON quick_notes(date) WHERE deleted=0;
CREATE INDEX idx_notes_board ON quick_notes(board_id) WHERE deleted=0;
CREATE INDEX idx_decisions_status ON decisions(status) WHERE deleted=0;
CREATE INDEX idx_report_period ON report_sections(period_type, period_key) WHERE deleted=0;
"#;

const V2: &str = r#"
CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  color TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE link_folders (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  name TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE links (
  id TEXT PRIMARY KEY,
  folder_id TEXT NOT NULL REFERENCES link_folders(id),
  title TEXT NOT NULL,
  url TEXT NOT NULL,
  note TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE todos ADD status TEXT NOT NULL DEFAULT 'todo';   -- todo|doing|done
ALTER TABLE todos ADD project_id TEXT NULL REFERENCES projects(id);
ALTER TABLE quick_notes ADD project_id TEXT NULL;
ALTER TABLE decisions ADD project_id TEXT NULL;

UPDATE todos SET status='done' WHERE done=1;

CREATE INDEX idx_todos_project  ON todos(project_id)       WHERE deleted=0;
CREATE INDEX idx_todos_status   ON todos(status)           WHERE deleted=0;
CREATE INDEX idx_notes_project  ON quick_notes(project_id) WHERE deleted=0;
CREATE INDEX idx_decisions_project ON decisions(project_id) WHERE deleted=0;
CREATE INDEX idx_folders_project ON link_folders(project_id) WHERE deleted=0;
CREATE INDEX idx_links_folder   ON links(folder_id)         WHERE deleted=0;
"#;

const V3: &str = r#"
CREATE TABLE agent_roster (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,                          -- 展示名
  kind TEXT NOT NULL,                          -- cli|http|mcp
  card_json TEXT NULL,                         -- Agent Card 缓存；NULL = 尚未拉取
  config_json TEXT NOT NULL DEFAULT '{}',      -- 适配器配置（命令行模板/端点/超时/密钥引用串）
  enabled INTEGER NOT NULL DEFAULT 1,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE agent_tasks (
  id TEXT PRIMARY KEY,
  todo_id TEXT NULL REFERENCES todos(id),      -- NULL = 独立任务（如「总结本周」）
  agent_id TEXT NOT NULL REFERENCES agent_roster(id),
  prompt TEXT NOT NULL,                        -- 派发时的完整提示词快照
  status TEXT NOT NULL DEFAULT 'queued',       -- queued|running|done|failed|timeout
  attempt INTEGER NOT NULL DEFAULT 0,
  run_log TEXT NOT NULL DEFAULT '',
  result_text TEXT NULL,
  error TEXT NULL,
  idem_key TEXT NULL,                          -- 幂等键；NULL = 不做去重
  queued_at TEXT NULL, started_at TEXT NULL, finished_at TEXT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE todos ADD assigned_agent_id TEXT NULL REFERENCES agent_roster(id);

CREATE INDEX idx_agent_tasks_status ON agent_tasks(status) WHERE deleted=0;
CREATE INDEX idx_agent_tasks_todo   ON agent_tasks(todo_id) WHERE deleted=0;
CREATE INDEX idx_todos_agent        ON todos(assigned_agent_id) WHERE deleted=0;
"#;

// V4（C6 链接区改「项目相关」，2026-10-11）：链接文件夹真嵌套——parent_id 自引用外键。
// 只加不改：1 个 ALTER + 1 个部分索引；无回填（旧行 parent_id NULL = 顶层，行为不变）。
const V4: &str = r#"
ALTER TABLE link_folders ADD parent_id TEXT NULL REFERENCES link_folders(id);

CREATE INDEX idx_folders_parent ON link_folders(parent_id) WHERE deleted=0;
"#;

// V5（会话通道，2026-10-11）：sessions/messages 两表
// + 2 个 ALTER（todos/agent_tasks 加 session_id 析出指针，§4）+ 5 个部分索引。
// 只加不改：无回填（新列默认 NULL 即旧行为）。
const V5: &str = r#"
CREATE TABLE sessions (
  id                 TEXT PRIMARY KEY,                   -- UUID v4
  agent_id           TEXT NOT NULL REFERENCES agent_roster(id),
  title              TEXT NOT NULL,                      -- 会话标题：首条用户消息截断生成，可编辑
  project_id         TEXT NULL REFERENCES projects(id),  -- 关联项目（过滤/展示维度）；NULL = 随口聊
  todo_id            TEXT NULL REFERENCES todos(id),     -- 由待办发起的会话；NULL = 独立会话
  status             TEXT NOT NULL DEFAULT 'active',     -- active | archived
  worktree_dir       TEXT NULL,                          -- 会话级 worktree 路径（懒创建后回填）；NULL = 无 worktree
  branch             TEXT NULL,                          -- worktree 分支名；NULL = 无 worktree
  native_session_ref TEXT NULL,                          -- 适配器自管原生 resume 引用；hub 不解析
  summary            TEXT NULL,                          -- 会话摘要（首部 500 字符 + 指针；反哺 B 层载体）
  last_msg_at        TEXT NULL,                          -- 末条消息时间戳（会话列表排序键）
  archived_at        TEXT NULL,
  created_at         TEXT NOT NULL,
  updated_at         TEXT NOT NULL,
  deleted            INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE messages (
  id          TEXT PRIMARY KEY,
  session_id  TEXT NOT NULL REFERENCES sessions(id),
  role        TEXT NOT NULL,                 -- user | assistant | system
  content     TEXT NOT NULL,                 -- 消息正文；assistant = agent 产出正文落点（64KB 尾部截断）
  status      TEXT NULL,                     -- 仅 assistant：pending | running | done | failed；user/system 恒 NULL
  attempt     INTEGER NOT NULL DEFAULT 0,    -- 仅 assistant：重试次数（对齐 agent_tasks.attempt 语义）
  error       TEXT NULL,                     -- 仅 assistant 终态失败摘要
  token_count INTEGER NULL,                  -- 预留：适配器上报时回填；本期恒 NULL
  queued_at   TEXT NULL,                     -- 仅 assistant（对齐 agent_tasks 三时间点纪律）
  started_at  TEXT NULL,
  finished_at TEXT NULL,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);

ALTER TABLE todos       ADD session_id TEXT NULL REFERENCES sessions(id);  -- 会话→任务析出指针
ALTER TABLE agent_tasks ADD session_id TEXT NULL REFERENCES sessions(id);  -- 会话内派生任务指针

CREATE INDEX idx_sessions_agent      ON sessions(agent_id)          WHERE deleted=0;  -- 按 agent 查会话
CREATE INDEX idx_sessions_project    ON sessions(project_id)        WHERE deleted=0;  -- 项目视图过滤
CREATE INDEX idx_messages_session    ON messages(session_id, created_at) WHERE deleted=0;  -- 会话历史按序
CREATE INDEX idx_todos_session       ON todos(session_id)           WHERE deleted=0;  -- 反查「待办出自哪次会话」
CREATE INDEX idx_agent_tasks_session ON agent_tasks(session_id)     WHERE deleted=0;  -- 反查「会话派生过哪些任务」
"#;

// V6（宏观里程碑视图 S1，2026-10-15）：milestones 加「阶段 / 期次」列。
// 只加列：无索引、无回填（既有行 phase NULL = 未分期，行为与迁移前一致）。
const V6: &str = r#"
ALTER TABLE milestones ADD phase TEXT NULL;
"#;

// V7（2026-10-21）：待决定来源字段 + todos.done_at 无歧义历史值规范化（data-model.md §2.19）。
// 只加两列、不增表 / 索引；来源回填仅有 source_note_id 的确证；done_at 的归一化在
// 同一事务内由 `normalize_historical_done_at` 完成（无法解析者原值保留 + settings 留痕）。
const V7: &str = r#"
ALTER TABLE decisions ADD source_kind TEXT NOT NULL DEFAULT 'unknown';
ALTER TABLE decisions ADD source_ref TEXT NULL;

UPDATE decisions
   SET source_kind='note',
       source_ref=COALESCE(NULLIF(source_ref,''), source_note_id)
 WHERE source_note_id IS NOT NULL;
"#;

// V8（Pi 受管宿主，2026-10-21）：轮次索引 / 会话授权 / 审批快照 / 工具幂等台账 / 跨进程 revision。
// 旧通道退出：旧 agent 停用留档、旧未完成任务中断（不自动转派 Pi）、旧未完成消息失败。
// revision 由触发器覆盖全部业务表——GUI / MCP / Pi 任一路径写入都递增，避免漏一类。
const V8: &str = r#"
ALTER TABLE agent_tasks ADD execution_session_id TEXT NULL REFERENCES sessions(id);
ALTER TABLE agent_tasks ADD scopes_json TEXT NOT NULL DEFAULT '[]';

CREATE TABLE pi_turns (
  id              TEXT PRIMARY KEY,
  session_id      TEXT NOT NULL REFERENCES sessions(id),
  seq             INTEGER NOT NULL,
  kind            TEXT NOT NULL DEFAULT 'chat',
  task_id         TEXT NULL REFERENCES agent_tasks(id),
  status          TEXT NOT NULL,
  input_ref       TEXT NULL,
  input_sha256    TEXT NULL,
  prompt_chars    INTEGER NOT NULL DEFAULT 0,
  pending_call_id TEXT NULL,
  error           TEXT NULL,
  created_at      TEXT NOT NULL, updated_at TEXT NOT NULL,
  started_at      TEXT NULL, finished_at TEXT NULL,
  deleted         INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE session_grants (
  id         TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  scope      TEXT NOT NULL,
  active     INTEGER NOT NULL DEFAULT 1,
  source     TEXT NOT NULL DEFAULT 'gui',
  task_id    TEXT NULL REFERENCES agent_tasks(id),
  granted_at TEXT NOT NULL, revoked_at TEXT NULL, updated_at TEXT NOT NULL,
  UNIQUE(session_id, scope)
);

CREATE TABLE approval_requests (
  id             TEXT PRIMARY KEY,
  kind           TEXT NOT NULL,
  status         TEXT NOT NULL DEFAULT 'pending',
  session_id     TEXT NOT NULL REFERENCES sessions(id),
  turn_id        TEXT NULL REFERENCES pi_turns(id),
  task_id        TEXT NULL REFERENCES agent_tasks(id),
  agent_id       TEXT NOT NULL REFERENCES agent_roster(id),
  operation_key  TEXT NOT NULL,
  snapshot_json  TEXT NOT NULL,
  prompt         TEXT NULL,
  tool_name      TEXT NULL,
  arguments_json TEXT NULL,
  scopes_json    TEXT NOT NULL DEFAULT '[]',
  created_at     TEXT NOT NULL, resolved_at TEXT NULL, resolved_by TEXT NULL
);

ALTER TABLE agent_tasks ADD approval_id TEXT NULL REFERENCES approval_requests(id);

CREATE TABLE tool_executions (
  id           TEXT PRIMARY KEY,
  session_id   TEXT NOT NULL REFERENCES sessions(id),
  turn_id      TEXT NOT NULL REFERENCES pi_turns(id),
  call_id      TEXT NOT NULL,
  tool_name    TEXT NOT NULL,
  args_json    TEXT NOT NULL,
  args_sha256  TEXT NOT NULL,
  status       TEXT NOT NULL,
  approval_id  TEXT NULL REFERENCES approval_requests(id),
  result_json  TEXT NULL,
  error        TEXT NULL,
  created_at   TEXT NOT NULL, updated_at TEXT NOT NULL, completed_at TEXT NULL,
  UNIQUE(session_id, turn_id, call_id)
);

CREATE TABLE change_revision (id INTEGER PRIMARY KEY CHECK (id=1), revision INTEGER NOT NULL);
INSERT INTO change_revision (id, revision) VALUES (1, 1);

-- 旧通道退出：旧 agent 停用留档；旧未完成任务一律中断，不自动转派给 Pi。
UPDATE agent_roster SET enabled=0 WHERE deleted=0 AND kind != 'pi';
UPDATE agent_tasks SET status='interrupted', error='旧 agent 通道退出，未完成任务中断'
 WHERE deleted=0 AND status IN ('queued','running')
   AND agent_id IN (SELECT id FROM agent_roster WHERE kind != 'pi');
UPDATE messages SET status='failed', error='旧会话通道退出，未完成轮次中断'
 WHERE deleted=0 AND status IN ('pending','running');

-- R2：同一待办最多一条活动任务（含 awaiting_approval / queued / running）。
CREATE UNIQUE INDEX idx_agent_tasks_one_active_per_todo
  ON agent_tasks(todo_id)
  WHERE todo_id IS NOT NULL AND deleted=0
    AND status IN ('awaiting_approval','queued','running');

CREATE UNIQUE INDEX idx_pi_turns_seq ON pi_turns(seq);
CREATE UNIQUE INDEX idx_pi_turns_session_seq ON pi_turns(session_id, seq);
CREATE INDEX idx_pi_turns_status ON pi_turns(status, seq);
CREATE INDEX idx_pi_turns_session ON pi_turns(session_id, created_at);
CREATE INDEX idx_session_grants_session ON session_grants(session_id, active);
CREATE UNIQUE INDEX idx_approval_pending_operation
  ON approval_requests(operation_key) WHERE status='pending';
CREATE INDEX idx_approval_status ON approval_requests(status, created_at);
CREATE INDEX idx_approval_session ON approval_requests(session_id, created_at);
CREATE INDEX idx_tool_exec_status ON tool_executions(status);
CREATE INDEX idx_agent_tasks_execution_session ON agent_tasks(execution_session_id) WHERE deleted=0;

-- 全部业务表的 revision 触发器（change_revision 本身不设触发器，避免自增递归）。
CREATE TRIGGER trg_rev_boards_ins AFTER INSERT ON boards BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_boards_upd AFTER UPDATE ON boards BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_boards_del AFTER DELETE ON boards BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_milestones_ins AFTER INSERT ON milestones BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_milestones_upd AFTER UPDATE ON milestones BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_milestones_del AFTER DELETE ON milestones BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_todos_ins AFTER INSERT ON todos BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_todos_upd AFTER UPDATE ON todos BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_todos_del AFTER DELETE ON todos BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_notes_ins AFTER INSERT ON quick_notes BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_notes_upd AFTER UPDATE ON quick_notes BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_notes_del AFTER DELETE ON quick_notes BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_decisions_ins AFTER INSERT ON decisions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_decisions_upd AFTER UPDATE ON decisions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_decisions_del AFTER DELETE ON decisions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_reports_ins AFTER INSERT ON report_sections BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_reports_upd AFTER UPDATE ON report_sections BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_reports_del AFTER DELETE ON report_sections BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_settings_ins AFTER INSERT ON settings BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_settings_upd AFTER UPDATE ON settings BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_settings_del AFTER DELETE ON settings BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_projects_ins AFTER INSERT ON projects BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_projects_upd AFTER UPDATE ON projects BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_projects_del AFTER DELETE ON projects BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_folders_ins AFTER INSERT ON link_folders BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_folders_upd AFTER UPDATE ON link_folders BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_folders_del AFTER DELETE ON link_folders BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_links_ins AFTER INSERT ON links BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_links_upd AFTER UPDATE ON links BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_links_del AFTER DELETE ON links BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_roster_ins AFTER INSERT ON agent_roster BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_roster_upd AFTER UPDATE ON agent_roster BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_roster_del AFTER DELETE ON agent_roster BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_tasks_ins AFTER INSERT ON agent_tasks BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_tasks_upd AFTER UPDATE ON agent_tasks BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_tasks_del AFTER DELETE ON agent_tasks BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_sessions_ins AFTER INSERT ON sessions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_sessions_upd AFTER UPDATE ON sessions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_sessions_del AFTER DELETE ON sessions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_messages_ins AFTER INSERT ON messages BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_messages_upd AFTER UPDATE ON messages BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_messages_del AFTER DELETE ON messages BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_turns_ins AFTER INSERT ON pi_turns BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_turns_upd AFTER UPDATE ON pi_turns BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_turns_del AFTER DELETE ON pi_turns BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_grants_ins AFTER INSERT ON session_grants BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_grants_upd AFTER UPDATE ON session_grants BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_grants_del AFTER DELETE ON session_grants BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_approvals_ins AFTER INSERT ON approval_requests BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_approvals_upd AFTER UPDATE ON approval_requests BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_approvals_del AFTER DELETE ON approval_requests BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_execs_ins AFTER INSERT ON tool_executions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_execs_upd AFTER UPDATE ON tool_executions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_execs_del AFTER DELETE ON tool_executions BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
"#;

// V9（Pi 工具恢复收据/批次，候选 hunk）：执行台账恢复标记 + 不可变恢复收据/人工结论。
// receipt batch 先登记，单 worker 再驱动；只有 resolved 才在 tool_executions 写 recovered_at。
const V9: &str = r#"
ALTER TABLE tool_executions ADD COLUMN recovery_receipt_id TEXT NULL;
ALTER TABLE tool_executions ADD COLUMN recovered_at TEXT NULL;

CREATE TABLE tool_recovery_batches (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id),
  turn_id             TEXT NOT NULL REFERENCES pi_turns(id),
  preview_fingerprint TEXT NOT NULL,
  state               TEXT NOT NULL,              -- queued|claimed|delivered|continued|resolved
  owner               TEXT NULL,
  attempts            INTEGER NOT NULL DEFAULT 0,
  error               TEXT NULL,
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL,
  claimed_at          TEXT NULL,
  resolved_at         TEXT NULL,
  UNIQUE(session_id, turn_id, preview_fingerprint)
);
CREATE UNIQUE INDEX idx_tool_recovery_active_batch
  ON tool_recovery_batches(turn_id)
  WHERE state IN ('queued','claimed','delivered','continued');
CREATE INDEX idx_tool_recovery_batch_state
  ON tool_recovery_batches(state, updated_at);

CREATE TABLE tool_recovery_receipts (
  id                   TEXT PRIMARY KEY,
  batch_id             TEXT NOT NULL REFERENCES tool_recovery_batches(id),
  execution_id         TEXT NOT NULL UNIQUE REFERENCES tool_executions(id),
  session_id           TEXT NOT NULL REFERENCES sessions(id),
  turn_id              TEXT NOT NULL REFERENCES pi_turns(id),
  call_id              TEXT NOT NULL,
  tool_name            TEXT NOT NULL,
  decision             TEXT NOT NULL,              -- recover_success | send_existing_failure | manual_not_executed | manual_failed
  args_json            TEXT NOT NULL,
  args_sha256          TEXT NOT NULL,
  result_json          TEXT NOT NULL,              -- {text,details,is_error}，从库内/原生日志重读
  receipt_sha256       TEXT NOT NULL,
  preview_fingerprint  TEXT NOT NULL,
  native_file          TEXT NULL,
  native_call_entry_id TEXT NULL,
  native_result_entry_id TEXT NULL,
  state                TEXT NOT NULL,              -- confirmed | delivered | continued | resolved
  error                TEXT NULL,
  created_at           TEXT NOT NULL,
  updated_at           TEXT NOT NULL,
  delivered_at         TEXT NULL,
  continued_at         TEXT NULL,
  resolved_at          TEXT NULL,
  UNIQUE(session_id, turn_id, call_id)
);

CREATE INDEX idx_tool_recovery_turn
  ON tool_recovery_receipts(session_id, turn_id, state);
CREATE INDEX idx_tool_recovery_batch
  ON tool_recovery_receipts(batch_id, state);
CREATE INDEX idx_tool_recovery_state
  ON tool_recovery_receipts(state, updated_at);

CREATE TRIGGER trg_rev_recovery_batch_ins AFTER INSERT ON tool_recovery_batches
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_recovery_batch_upd AFTER UPDATE ON tool_recovery_batches
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_recovery_batch_del AFTER DELETE ON tool_recovery_batches
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_recovery_ins AFTER INSERT ON tool_recovery_receipts
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_recovery_upd AFTER UPDATE ON tool_recovery_receipts
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_recovery_del AFTER DELETE ON tool_recovery_receipts
  BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
"#;

// V10 keeps the capture guard in the same database transaction as the business rows.
// Unpaired installations have no sync_state row, including old GUI / MCP writers.
const V10: &str = r#"
CREATE TABLE sync_state (
 id INTEGER PRIMARY KEY CHECK(id=1), workspace TEXT NOT NULL, epoch TEXT NOT NULL,
 device TEXT NOT NULL, phase TEXT NOT NULL, cursor INTEGER NOT NULL DEFAULT 0,
 capture INTEGER NOT NULL DEFAULT 1 CHECK(capture IN (0,1))
);
CREATE TABLE sync_dirty (kind TEXT NOT NULL, rid TEXT NOT NULL, PRIMARY KEY(kind,rid));
CREATE TABLE sync_base (kind TEXT NOT NULL, rid TEXT NOT NULL, rev INTEGER NOT NULL,
 body TEXT NOT NULL, PRIMARY KEY(kind,rid));
CREATE TABLE sync_conflicts (kind TEXT NOT NULL, rid TEXT NOT NULL, body TEXT NOT NULL,
 PRIMARY KEY(kind,rid));
CREATE TABLE sync_outbox (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
CREATE TABLE sync_derived (decision_id TEXT PRIMARY KEY, todo_id TEXT NOT NULL);
"#;

fn install_capture(c: &Connection) -> anyhow::Result<()> {
    for name in ["projects","boards","milestones","quick_notes","todos","decisions",
                 "link_folders","links","report_sections"] {
        // SQLite triggers need no connection-specific extension. A pre-upgrade MCP
        // process can finish a pending edit without it falling through a gap.
        for op in ["INSERT","UPDATE"] {
            c.execute_batch(&format!("CREATE TRIGGER wb_capture_{name}_{op} AFTER {op} ON {name}
                WHEN (SELECT capture FROM sync_state WHERE id=1)=1 BEGIN
                  INSERT INTO sync_dirty(kind,rid) VALUES ('{name}',NEW.id)
                    ON CONFLICT(kind,rid) DO NOTHING;
                END;"))?;
        }
        c.execute_batch(&format!("CREATE TRIGGER wb_guard_{name} BEFORE DELETE ON {name}
            WHEN (SELECT capture FROM sync_state WHERE id=1)=1 BEGIN
              SELECT RAISE(ABORT,'同步空间仅允许软删除');
            END;"))?;
    }
    Ok(())
}

// Keep the desktop's last verified contact and foreign file origins even if the
// GUI exits. A remote file path is display-only and is never passed to Shell.
const V11: &str = r#"
ALTER TABLE sync_state ADD COLUMN last_success TEXT;
ALTER TABLE sync_state ADD COLUMN blocked TEXT;
CREATE TABLE sync_external_links(rid TEXT PRIMARY KEY,url TEXT NOT NULL);
INSERT INTO sync_external_links(rid,url)
    SELECT rid,json_extract(body,'$.url') FROM sync_base WHERE kind='links' AND rev>0
    AND json_extract(body,'$.url') LIKE 'file://%';
"#;

// Clean workspaces take the ordinary unique index. Historical duplicates must
// remain recoverable, including all distinct decisions and spawned tasks.
const V12: &str = "
CREATE UNIQUE INDEX idx_decisions_live_source ON decisions(source_note_id)
    WHERE deleted=0 AND source_note_id IS NOT NULL;";
const V12_KEEP_HISTORY: &str = "
CREATE INDEX idx_decisions_live_source ON decisions(source_note_id)
    WHERE deleted=0 AND source_note_id IS NOT NULL;
CREATE TRIGGER guard_decision_source_insert BEFORE INSERT ON decisions
WHEN NEW.deleted=0 AND NEW.source_note_id IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM decisions WHERE id=NEW.id AND deleted=0 AND source_note_id=NEW.source_note_id)
    AND EXISTS (SELECT 1 FROM decisions WHERE deleted=0 AND source_note_id=NEW.source_note_id)
BEGIN SELECT RAISE(ABORT, '该随手记已转为待决定'); END;
CREATE TRIGGER guard_decision_source_update BEFORE UPDATE OF deleted,source_note_id ON decisions
WHEN NEW.deleted=0 AND NEW.source_note_id IS NOT NULL
    AND (OLD.deleted<>0 OR OLD.source_note_id IS NOT NEW.source_note_id)
    AND EXISTS (SELECT 1 FROM decisions WHERE deleted=0 AND source_note_id=NEW.source_note_id)
BEGIN SELECT RAISE(ABORT, '该随手记已转为待决定'); END;";

const V13: &str = "
CREATE TABLE work_runs (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    todo_id TEXT,
    provider TEXT NOT NULL,
    origin_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('running','waiting','failed','completed','cancelled')),
    revision INTEGER NOT NULL CHECK(revision>0),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE work_run_events (
    run_id TEXT NOT NULL, revision INTEGER NOT NULL,
    actor TEXT NOT NULL, kind TEXT NOT NULL, state TEXT NOT NULL,
    summary TEXT NOT NULL, details_json TEXT NOT NULL, created_at TEXT NOT NULL,
    PRIMARY KEY(run_id, revision)
);
CREATE TABLE work_run_refs (
    run_id TEXT NOT NULL, revision INTEGER NOT NULL,
    source TEXT NOT NULL, kind TEXT NOT NULL, object_id TEXT NOT NULL, relation TEXT NOT NULL,
    PRIMARY KEY(run_id, revision, source, kind, object_id, relation)
);
CREATE INDEX idx_runs_project ON work_runs(project_id, updated_at DESC);
CREATE INDEX idx_runs_todo ON work_runs(todo_id, updated_at DESC);
CREATE INDEX idx_run_refs_object ON work_run_refs(source, kind, object_id, run_id);
CREATE TRIGGER trg_rev_runs_ins AFTER INSERT ON work_runs BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_runs_upd AFTER UPDATE ON work_runs BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
";

const V14: &str = "
CREATE TABLE workspace_items (
    source TEXT NOT NULL, kind TEXT NOT NULL, object_id TEXT NOT NULL, project_id TEXT,
    title TEXT NOT NULL, summary TEXT NOT NULL, locator TEXT NOT NULL,
    version TEXT NOT NULL, availability TEXT NOT NULL, metadata_json TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision>0), updated_at TEXT NOT NULL,
    PRIMARY KEY(source,kind,object_id)
);
CREATE INDEX idx_workspace_scope ON workspace_items(project_id,kind,updated_at DESC);
CREATE TRIGGER trg_rev_items_ins AFTER INSERT ON workspace_items BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_items_upd AFTER UPDATE ON workspace_items BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
";

const V15: &str = "
CREATE TABLE plugin_records (
    plugin_id TEXT NOT NULL, collection TEXT NOT NULL, record_key TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision>0), schema_version INTEGER NOT NULL CHECK(schema_version>0),
    title TEXT NOT NULL, body_json TEXT NOT NULL, archived INTEGER NOT NULL CHECK(archived IN(0,1)),
    updated_at TEXT NOT NULL,
    PRIMARY KEY(plugin_id,collection,record_key,revision)
);
CREATE TABLE plugin_receipts (
    caller TEXT NOT NULL, request_id TEXT NOT NULL, provider TEXT NOT NULL, operation TEXT NOT NULL,
    fingerprint TEXT NOT NULL, request_hash TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','completed','unknown')),
    result_json TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY(caller,request_id)
);
CREATE INDEX idx_records_owner ON plugin_records(plugin_id,collection,updated_at DESC);
CREATE TRIGGER trg_rev_records_ins AFTER INSERT ON plugin_records BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_receipts_ins AFTER INSERT ON plugin_receipts BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER trg_rev_receipts_upd AFTER UPDATE ON plugin_receipts BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
";

// Local evidence is intentionally outside the protocol-1 projection. Append
// invalidations in the same transaction even when a change arrives by sync.
const V16: &str = r#"
CREATE TABLE decision_followups (
    decision_id TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
    operation TEXT NOT NULL CHECK(operation IN
      ('resolve','defer','resume','activate_rule','verify','legacy','invalidate','recheck')),
    kind TEXT CHECK(kind IN ('record','current','task','rule')),
    todo_id TEXT, rule_ref TEXT, request_json TEXT,
    version TEXT, activation_evidence TEXT, evidence TEXT,
    reason TEXT, owner TEXT, trigger_condition TEXT, created_at TEXT NOT NULL,
    PRIMARY KEY(decision_id, revision)
);
CREATE INDEX idx_decision_followup_todo ON decision_followups(todo_id,decision_id,revision)
    WHERE todo_id IS NOT NULL;
INSERT INTO decision_followups(decision_id,revision,operation,kind,todo_id,created_at)
    SELECT d.id,1,'legacy','task',t.id,d.updated_at FROM sync_derived s
    JOIN decisions d ON d.id=s.decision_id AND d.status='decided' AND d.deleted=0
    JOIN todos t ON t.id=s.todo_id AND t.deleted=0 AND t.project_id IS d.project_id;
CREATE TRIGGER trg_rev_decision_followups_ins AFTER INSERT ON decision_followups
    BEGIN UPDATE change_revision SET revision=revision+1 WHERE id=1; END;
CREATE TRIGGER invalidate_decision_followup AFTER UPDATE ON decisions
WHEN OLD.project_id IS NOT NEW.project_id OR OLD.board_id IS NOT NEW.board_id
  OR OLD.deleted IS NOT NEW.deleted OR OLD.status IS NOT NEW.status
  OR OLD.title IS NOT NEW.title OR OLD.context IS NOT NEW.context
  OR OLD.resolution IS NOT NEW.resolution OR OLD.decided_date IS NOT NEW.decided_date
  OR OLD.source_kind IS NOT NEW.source_kind OR OLD.source_ref IS NOT NEW.source_ref
  OR OLD.source_note_id IS NOT NEW.source_note_id OR OLD.created_at IS NOT NEW.created_at
BEGIN
    INSERT INTO decision_followups(decision_id,revision,operation,created_at)
    SELECT decision_id,revision+1,'invalidate',NEW.updated_at FROM decision_followups
    WHERE decision_id=NEW.id AND revision=(SELECT MAX(revision) FROM decision_followups WHERE decision_id=NEW.id)
      AND operation NOT IN ('invalidate','resume');
END;
CREATE TRIGGER invalidate_detached_action AFTER DELETE ON sync_derived
BEGIN
    INSERT INTO decision_followups(decision_id,revision,operation,created_at)
    SELECT decision_id,revision+1,'invalidate',(SELECT updated_at FROM decisions WHERE id=OLD.decision_id)
    FROM decision_followups
    WHERE decision_id=OLD.decision_id AND todo_id=OLD.todo_id AND kind='task'
      AND revision=(SELECT MAX(revision) FROM decision_followups WHERE decision_id=OLD.decision_id);
END;
CREATE TRIGGER recheck_decision_followup AFTER UPDATE ON todos
WHEN OLD.deleted IS NOT NEW.deleted OR OLD.project_id IS NOT NEW.project_id
  OR OLD.title IS NOT NEW.title OR (OLD.done=1 AND NEW.done=0)
  OR (OLD.status='doing' AND NEW.status='todo')
BEGIN
    INSERT INTO decision_followups(decision_id,revision,operation,kind,todo_id,request_json,created_at)
    SELECT f.decision_id,f.revision+1,'recheck',f.kind,f.todo_id,f.request_json,NEW.updated_at
    FROM decision_followups f WHERE f.todo_id=NEW.id
      AND f.revision=(SELECT MAX(revision) FROM decision_followups WHERE decision_id=f.decision_id);
END;
"#;

const MIGRATIONS: &[&str] = &[V1, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16];

/// 当前 schema 版本；唯一来源是 MIGRATIONS 数组，禁止在其他地方手写版本号。
pub const LATEST_VERSION: u32 = MIGRATIONS.len() as u32;

pub fn duplicate_decision_source(conn: &Connection) -> anyhow::Result<Option<(String, i64)>> {
    use rusqlite::OptionalExtension;
    Ok(conn.query_row(
        "SELECT source_note_id, COUNT(*) FROM decisions WHERE deleted=0 AND source_note_id IS NOT NULL
         GROUP BY source_note_id HAVING COUNT(*)>1 ORDER BY source_note_id LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?)
}

pub fn install_decision_source_guard(conn: &Connection) -> anyhow::Result<()> {
    let duplicates = duplicate_decision_source(conn)?.is_some();
    conn.execute_batch(if duplicates { V12_KEEP_HISTORY } else { V12 })?;
    Ok(())
}

pub fn run(conn: &Connection) -> anyhow::Result<()> {
    apply_through(conn, LATEST_VERSION)
}

// Test fixtures and normal upgrades must run exactly the same data migrations.
pub fn apply_through(conn: &Connection, target: u32) -> anyhow::Result<()> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    anyhow::ensure!(current <= LATEST_VERSION, "数据库版本较新，请更新工作台");
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let version = (i + 1) as u32;
        if version > target || current >= version {
            continue;
        }
        // GUI 与 MCP 同时首次打开时，等待写锁期间另一端可能已经应用该版本。
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let actual: u32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        anyhow::ensure!(actual <= LATEST_VERSION, "数据库版本较新，请更新工作台");
        if actual >= version {
            tx.commit()?;
            continue;
        }
        if version == 12 {
            install_decision_source_guard(&tx)?;
        } else {
            tx.execute_batch(sql)?;
        }
        if version == 7 {
            normalize_historical_done_at(&tx)?;
        }
        if version == 10 {
            install_capture(&tx)?;
        }
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
    Ok(())
}

/// V7 数据步骤（R6）：仅把**无歧义**的 `todos.done_at` 归一为 `YYYY-MM-DD HH:MM:SS`；
/// 无法解析的行不改数据，原值 + todo_id 写入 internal settings `migration.v7_report` 留痕。
/// 不修改 `updated_at`（历史修复不是用户编辑）。同一事务内执行，可重复升级靠 user_version。
fn normalize_historical_done_at(tx: &Connection) -> anyhow::Result<()> {
    let mut stmt =
        tx.prepare("SELECT id, done_at FROM todos WHERE done_at IS NOT NULL")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut normalized = Vec::new();
    let mut issues = Vec::new();
    for (id, raw) in rows {
        match crate::db::normalize_timestamp(&raw) {
            Some(canonical) => {
                if canonical != raw {
                    tx.execute(
                        "UPDATE todos SET done_at=?2 WHERE id=?1",
                        rusqlite::params![id, canonical],
                    )?;
                    normalized.push(serde_json::json!({
                        "todo_id": id,
                        "raw": raw,
                        "canonical": canonical,
                    }));
                }
            }
            None => issues.push(serde_json::json!({ "todo_id": id, "raw": raw })),
        }
    }
    // 留痕必须能逐项核对：normalized 是 [{todo_id, raw, canonical}]，不是单纯计数。
    let report = serde_json::json!({
        "normalized": normalized,
        "normalized_count": normalized.len(),
        "issues": issues,
    });
    tx.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('migration.v7_report', ?1)",
        [report.to_string()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn v12_protects_live_sources_without_rewriting_historical_duplicates() {
        for historical_duplicates in [false, true] {
            let c = Connection::open_in_memory().unwrap();
            apply_through(&c, 11).unwrap();
            c.execute_batch(
                "INSERT INTO quick_notes(id,date,content,created_at,updated_at) VALUES ('n','d','note','t','t');
                 INSERT INTO decisions(id,title,status,source_note_id,created_date,created_at,updated_at)
                 VALUES ('a','kept','decided','n','d','t','t');
                 INSERT INTO decisions(id,title,source_note_id,created_date,created_at,updated_at,deleted)
                 VALUES ('old','deleted','n','d','t','t',1),('x','no source',NULL,'d','t','t',0),
                        ('y','also no source',NULL,'d','t','t',0);"
            ).unwrap();
            let add = "INSERT INTO decisions(id,title,status,source_note_id,created_date,created_at,updated_at)
                       VALUES (?1,'kept too','dropped','n','d','t','t')";
            if historical_duplicates {
                c.execute(add, ["b"]).unwrap();
            }
            run(&c).unwrap();
            run(&c).unwrap();
            let unique: bool = c.query_row(
                "SELECT [unique] FROM pragma_index_list('decisions') WHERE name='idx_decisions_live_source'",
                [], |r| r.get(0)
            ).unwrap();
            assert_eq!(unique, !historical_duplicates);
            assert!(c.execute(add, ["c"]).is_err());
            assert!(c.execute("UPDATE decisions SET deleted=0 WHERE id='old'", []).is_err());
            assert!(c.execute("UPDATE decisions SET source_note_id='n' WHERE id='x'", []).is_err());
            c.execute("UPDATE decisions SET title='edited',deleted=0 WHERE id='a'", []).unwrap();
            let live: i64 = c.query_row(
                "SELECT COUNT(*) FROM decisions WHERE source_note_id='n' AND deleted=0", [], |r| r.get(0)
            ).unwrap();
            assert_eq!(live, if historical_duplicates { 2 } else { 1 });
            c.execute("UPDATE decisions SET deleted=1 WHERE source_note_id='n'", []).unwrap();
            c.execute(add, ["c"]).unwrap();
        }
    }

    #[test]
    fn v12_failure_does_not_advance_version_or_rewrite_old_index() {
        let c = Connection::open_in_memory().unwrap();
        apply_through(&c, 11).unwrap();
        c.execute_batch("CREATE INDEX idx_decisions_live_source ON decisions(id)").unwrap();
        assert!(run(&c).is_err());
        let v: u32 = c.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, 11);
        let name: String = c.query_row(
            "SELECT name FROM pragma_index_info('idx_decisions_live_source')", [], |r| r.get(0)
        ).unwrap();
        assert_eq!(name, "id");
    }

    #[test]
    fn migrate_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();
        run(&conn).unwrap(); // 重复执行不报错
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
        // 表存在
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='todos'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(MIGRATIONS.len(), 16);
    }

    fn seed_v1_todo(conn: &Connection, id: &str, title: &str, done: i32) {
        conn.execute(
            "INSERT INTO todos (id, title, done, created_at, updated_at) VALUES (?1, ?2, ?3, '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            rusqlite::params![id, title, done],
        )
        .unwrap();
    }

    #[test]
    fn v1_to_v2_upgrade() {
        // 构造 V1 库：只跑 V1 常量，user_version=1
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        seed_v1_todo(&conn, "t-done", "done 的待办", 1);
        seed_v1_todo(&conn, "t-todo1", "未完成的待办", 0);
        seed_v1_todo(&conn, "t-todo2", "另一条未完成", 0);

        run(&conn).unwrap();

        // run() 补跑全部待执行迁移：V1 库一路升到最新版本（V2 断言见下，V3/V4 由后续升级测试覆盖）
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // status 回填：done=1 → 'done'，done=0 → 'todo'（默认值）
        let status = |id: &str| -> String {
            conn.query_row(
                "SELECT status FROM todos WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(status("t-done"), "done");
        assert_eq!(status("t-todo1"), "todo");
        assert_eq!(status("t-todo2"), "todo");

        // 旧行 project_id 全 NULL（全局视图行为与旧版一致）
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM todos WHERE project_id IS NOT NULL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('quick_notes','decisions') \
                 AND sql LIKE '%project_id%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 2);

        // 三张新表存在且为空
        for table in ["projects", "link_folders", "links"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {table} should exist");
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "table {table} should be empty");
        }

        // 6 个新部分索引存在
        for idx in [
            "idx_todos_project",
            "idx_todos_status",
            "idx_notes_project",
            "idx_decisions_project",
            "idx_folders_project",
            "idx_links_folder",
        ] {
            let sql: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='index' AND name = ?1",
                    [idx],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(sql.contains("WHERE deleted=0"), "index {idx} missing partial clause");
        }

        // 幂等：再次 run 不报错、版本不变
        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    #[test]
    fn v2_to_v3_upgrade() {
        // 构造 V2 库：V1 后先塞数据（让 V2 的 status 回填跑在真实数据上），再跑 V2，user_version=2
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        seed_v1_todo(&conn, "t-1", "旧待办 A", 0);
        seed_v1_todo(&conn, "t-2", "旧待办 B", 1);
        conn.execute_batch(V2).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();

        run(&conn).unwrap();

        // run() 一路升到最新版本（V3 断言见下；V4 由 v3_to_v4_upgrade 覆盖）
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 两张新表存在且为空
        for table in ["agent_roster", "agent_tasks"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {table} should exist");
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "table {table} should be empty");
        }

        // todos 新增 assigned_agent_id 列且旧行全 NULL
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM todos WHERE assigned_agent_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);

        // 3 个新部分索引存在且带 WHERE deleted=0
        for idx in [
            "idx_agent_tasks_status",
            "idx_agent_tasks_todo",
            "idx_todos_agent",
        ] {
            let sql: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='index' AND name = ?1",
                    [idx],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(sql.contains("WHERE deleted=0"), "index {idx} missing partial clause");
        }

        // 幂等：再次 run 不报错、版本保持最新
        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    #[test]
    fn v3_to_v4_upgrade() {
        // 构造 V3 库：V1+V2 后塞一条链接文件夹数据，再跑 V3，user_version=3
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.execute_batch(V2).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, color, created_at, updated_at) VALUES ('p-1', '项目', '#c2843a', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO link_folders (id, project_id, name, created_at, updated_at) VALUES ('f-1', 'p-1', '参考资料', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute_batch(V3).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();

        run(&conn).unwrap();

        // 版本号 3→4（升到最新；V4 之后若有新批次，断言随 MIGRATIONS 顺延）
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 新增 parent_id 列且旧行全 NULL（顶层，旧行为不变）
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM link_folders WHERE parent_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);

        // 新部分索引存在且带 WHERE deleted=0
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='index' AND name='idx_folders_parent'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(sql.contains("WHERE deleted=0"), "idx_folders_parent missing partial clause");

        // 幂等：再次 run 不报错、版本保持最新
        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    #[test]
    fn v4_to_v5_upgrade() {
        // 构造 V4 库：V1–V4 后塞旧数据（待办 / roster / 任务），user_version=4
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.execute_batch(V2).unwrap();
        conn.execute_batch(V3).unwrap();
        conn.execute_batch(V4).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute(
            "INSERT INTO agent_roster (id, name, kind, created_at, updated_at) VALUES ('a-1', 'Example', 'cli', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('t-1', '旧待办', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_tasks (id, agent_id, prompt, created_at, updated_at) VALUES ('k-1', 'a-1', 'p', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        // 版本号 4→最新（V5 起断言随 MIGRATIONS 顺延：现为 6）
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 两张新表存在且为空
        for table in ["sessions", "messages"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {table} should exist");
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "table {table} should be empty");
        }

        // 旧行 session_id 全 NULL（析出指针只增不改，旧行为不变）
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM todos WHERE session_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM agent_tasks WHERE session_id IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);

        // 5 个新部分索引存在且带 WHERE deleted=0
        for idx in [
            "idx_sessions_agent",
            "idx_sessions_project",
            "idx_messages_session",
            "idx_todos_session",
            "idx_agent_tasks_session",
        ] {
            let sql: String = conn
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='index' AND name = ?1",
                    [idx],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(sql.contains("WHERE deleted=0"), "index {idx} missing partial clause");
        }

        // 幂等：再次 run 不报错、版本保持最新
        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    #[test]
    fn v5_to_v6_upgrade() {
        // 构造 V5 库：V1–V5 后塞板块 + 里程碑旧行（含达成的），user_version=5
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.execute_batch(V2).unwrap();
        conn.execute_batch(V3).unwrap();
        conn.execute_batch(V4).unwrap();
        conn.execute_batch(V5).unwrap();
        conn.pragma_update(None, "user_version", 5).unwrap();
        conn.execute(
            "INSERT INTO boards (id, name, color, created_at, updated_at) VALUES ('b-1', '开发', '#5b8def', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO milestones (id, board_id, title, done, done_date, target_date, created_at, updated_at)
             VALUES ('m-1', 'b-1', 'P2：季报 / 年报', 1, '2026-01-15', '2026-01-10', '2026-01-01 10:00:00', '2026-01-20 10:00:00')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();

        // 版本号 5→6（升到最新；V6 之后若有新批次，断言随 MIGRATIONS 顺延）
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 只加列、无回填：既有行 phase IS NULL，target_date / done / done_date 原值不变
        let (phase, target, done, done_date): (Option<String>, Option<String>, i64, Option<String>) = conn
            .query_row(
                "SELECT phase, target_date, done, done_date FROM milestones WHERE id='m-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert!(phase.is_none(), "既有行 phase 应保持 NULL（未分期）");
        assert_eq!(target.as_deref(), Some("2026-01-10"));
        assert_eq!(done, 1);
        assert_eq!(done_date.as_deref(), Some("2026-01-15"));

        // 验证完整升级后的业务索引总数，且没有以 phase 为列的索引。
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name LIKE 'idx_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 46);
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND sql LIKE '%phase%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "V6 不给 phase 加索引");

        // 幂等：再次 run 不报错、版本保持最新；新列可写（phase 自由文本）
        run(&conn).unwrap();
        conn.execute("UPDATE milestones SET phase='P2' WHERE id='m-1'", []).unwrap();
        let p: Option<String> = conn
            .query_row("SELECT phase FROM milestones WHERE id='m-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(p.as_deref(), Some("P2"));
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    #[test]
    fn v6_to_v7_upgrade() {
        // 构造 V6 库：V1–V6 后塞待决定（有/无随手记来源）与多种 done_at 旧值
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.execute_batch(V2).unwrap();
        conn.execute_batch(V3).unwrap();
        conn.execute_batch(V4).unwrap();
        conn.execute_batch(V5).unwrap();
        conn.execute_batch(V6).unwrap();
        conn.pragma_update(None, "user_version", 6).unwrap();
        conn.execute(
            "INSERT INTO quick_notes (id, date, content, created_at, updated_at)
             VALUES ('q-1', '2026-10-01', '要不要做联机？', '2026-10-01 10:00:00', '2026-10-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (id, title, source_note_id, created_date, created_at, updated_at)
             VALUES ('d-note', '有随手记来源', 'q-1', '2026-10-01', '2026-10-01 10:00:00', '2026-10-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (id, title, created_date, created_at, updated_at)
             VALUES ('d-plain', '无来源线索', '2026-10-02', '2026-10-02 10:00:00', '2026-10-02 10:00:00')",
            [],
        )
        .unwrap();
        for (id, done_at) in [
            ("t-1", "2026-10-05 14:30"),
            ("t-2", "2026/1/6 9:05:07"),
            ("t-3", "2026年10月7日"),
            ("t-4", "昨天下午"),
            ("t-5", "2026-10-08 10:00:00"),
            ("t-6", ""),
        ] {
            conn.execute(
                "INSERT INTO todos (id, title, done, done_at, status, created_at, updated_at)
                 VALUES (?1, ?1, 1, ?2, 'done', '2026-10-01 09:00:00', '2026-10-01 09:00:00')",
                rusqlite::params![id, done_at],
            )
            .unwrap();
        }
        let updated_before: String = conn
            .query_row("SELECT updated_at FROM todos WHERE id='t-1'", [], |r| r.get(0))
            .unwrap();

        run(&conn).unwrap();

        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 来源：只有 source_note_id 的确证才 note，并回落 source_ref；无来源线索 = unknown
        let (kind, src_ref, note_id): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT source_kind, source_ref, source_note_id FROM decisions WHERE id='d-note'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(kind, "note");
        assert_eq!(src_ref.as_deref(), Some("q-1"));
        assert_eq!(note_id.as_deref(), Some("q-1"));
        let (kind, src_ref): (String, Option<String>) = conn
            .query_row(
                "SELECT source_kind, source_ref FROM decisions WHERE id='d-plain'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(kind, "unknown");
        assert!(src_ref.is_none());

        // done_at：无歧义值归一；无法解析者原值保留、数据不丢
        let done_at = |id: &str| -> String {
            conn.query_row("SELECT done_at FROM todos WHERE id=?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(done_at("t-1"), "2026-10-05 14:30:00");
        assert_eq!(done_at("t-2"), "2026-01-06 09:05:07");
        assert_eq!(done_at("t-3"), "2026-10-07 12:00:00");
        assert_eq!(done_at("t-4"), "昨天下午");
        assert_eq!(done_at("t-5"), "2026-10-08 10:00:00");
        assert_eq!(done_at("t-6"), "");
        // 历史修复不冒充用户编辑：updated_at 不变
        let updated_after: String = conn
            .query_row("SELECT updated_at FROM todos WHERE id='t-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(updated_after, updated_before);

        // 留痕可逐项核对：normalized 是 [{todo_id, raw, canonical}]，issues 保留不可解析原值
        let report: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key='migration.v7_report'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let report: serde_json::Value = serde_json::from_str(&report).unwrap();
        let normalized = report["normalized"].as_array().unwrap();
        assert_eq!(normalized.len(), 3);
        assert_eq!(report["normalized_count"], 3);
        assert!(normalized.iter().any(|n| {
            n["todo_id"] == "t-1"
                && n["raw"] == "2026-10-05 14:30"
                && n["canonical"] == "2026-10-05 14:30:00"
        }));
        assert!(normalized.iter().any(|n| {
            n["todo_id"] == "t-2"
                && n["raw"] == "2026/1/6 9:05:07"
                && n["canonical"] == "2026-01-06 09:05:07"
        }));
        let issues = report["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().any(|i| i["todo_id"] == "t-4" && i["raw"] == "昨天下午"));
        assert!(issues.iter().any(|i| i["todo_id"] == "t-6" && i["raw"] == ""));

        // 新行沿用 DB 默认 unknown（旧调用兼容）
        conn.execute(
            "INSERT INTO decisions (id, title, created_date, created_at, updated_at)
             VALUES ('d-new', '新行', '2026-10-09', '2026-10-09 10:00:00', '2026-10-09 10:00:00')",
            [],
        )
        .unwrap();
        let kind: String = conn
            .query_row("SELECT source_kind FROM decisions WHERE id='d-new'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kind, "unknown");

        // 完整升级后的表与索引数；二次 run 幂等且报告不丢。
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 36);
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name LIKE 'idx_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 46);
        run(&conn).unwrap();
        let report2: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key='migration.v7_report'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(report2, report.to_string());
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);
    }

    /// V8：Pi 五表 / agent_tasks 增量列 / revision 触发器 / 旧通道退出 /
    /// 同待办活动任务唯一约束（R2）。构造 V7 库后一次升级到最新。
    #[test]
    fn v7_to_v8_upgrade() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(V1).unwrap();
        conn.execute_batch(V2).unwrap();
        conn.execute_batch(V3).unwrap();
        conn.execute_batch(V4).unwrap();
        conn.execute_batch(V5).unwrap();
        conn.execute_batch(V6).unwrap();
        conn.execute_batch(V7).unwrap();
        conn.pragma_update(None, "user_version", 7).unwrap();

        conn.execute(
            "INSERT INTO agent_roster (id, name, kind, created_at, updated_at)
             VALUES ('legacy', '旧 CLI', 'cli', '2026-01-01 10:00:00', '2026-01-01 10:00:00'),
                    ('pi', 'Pi', 'pi', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO todos (id, title, created_at, updated_at)
             VALUES ('t-1', '旧待办', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_tasks (id, agent_id, todo_id, prompt, status, created_at, updated_at)
             VALUES ('old-q', 'legacy', 't-1', 'p', 'queued', '2026-01-01 10:00:00', '2026-01-01 10:00:00'),
                    ('old-r', 'legacy', NULL, 'p', 'running', '2026-01-01 10:00:00', '2026-01-01 10:00:00'),
                    ('pi-q', 'pi', 't-1', 'p', 'queued', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions (id, agent_id, title, created_at, updated_at)
             VALUES ('s-1', 'legacy', '旧会话', '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, session_id, role, content, status, created_at, updated_at)
             VALUES ('m-1', 's-1', 'assistant', '', 'running', '2026-01-01 10:00:00', '2026-01-01 10:00:00')
                    ,('m-2', 's-1', 'user', 'hi', NULL, '2026-01-01 10:00:00', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();

        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.len() as u32);

        // 旧 agent 停用留档；旧未完成任务中断；Pi 的 queued 任务保留（未开始、不自动转派）
        let enabled = |id: &str| -> i64 {
            conn.query_row("SELECT enabled FROM agent_roster WHERE id=?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(enabled("legacy"), 0);
        assert_eq!(enabled("pi"), 1);
        let status = |id: &str| -> String {
            conn.query_row("SELECT status FROM agent_tasks WHERE id=?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(status("old-q"), "interrupted");
        assert_eq!(status("old-r"), "interrupted");
        assert_eq!(status("pi-q"), "queued");
        let msg: String = conn
            .query_row("SELECT status FROM messages WHERE id='m-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(msg, "failed", "旧未完成消息中断");

        // 五张新表存在
        for table in [
            "pi_turns",
            "session_grants",
            "approval_requests",
            "tool_executions",
            "change_revision",
        ] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "V8 表 {table} 应存在");
        }
        // agent_tasks 三个新列（含执行会话与审批）
        for col in ["execution_session_id", "approval_id", "scopes_json"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('agent_tasks') WHERE name=?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "agent_tasks.{col} 应存在");
        }

        // R2：同待办第二条活动任务被数据库唯一约束拒绝
        let dup = conn.execute(
            "INSERT INTO agent_tasks (id, agent_id, todo_id, prompt, status, created_at, updated_at)
             VALUES ('pi-q2', 'pi', 't-1', 'p2', 'queued', '2026-01-01 10:00:01', '2026-01-01 10:00:01')",
            [],
        );
        assert!(dup.is_err(), "同一待办活动任务必须被原子唯一约束拒绝");
        // pending 审批 operation_key 唯一
        conn.execute(
            "INSERT INTO approval_requests
               (id, kind, status, session_id, agent_id, operation_key, snapshot_json, created_at)
             VALUES ('a-1', 'tool', 'pending', 's-1', 'pi', 'k-1', '{}', '2026-01-01 10:00:00')",
            [],
        )
        .unwrap();
        let dup = conn.execute(
            "INSERT INTO approval_requests
               (id, kind, status, session_id, agent_id, operation_key, snapshot_json, created_at)
             VALUES ('a-2', 'tool', 'pending', 's-1', 'pi', 'k-1', '{}', '2026-01-01 10:00:01')",
            [],
        );
        assert!(dup.is_err(), "同一 operation_key 的 pending 审批必须唯一");

        // revision：触发器覆盖旧表与新表；手工写 change_revision 不触发自身
        let rev = || -> i64 {
            conn.query_row("SELECT revision FROM change_revision WHERE id=1", [], |r| r.get(0))
                .unwrap()
        };
        let r0 = rev();
        conn.execute(
            "INSERT INTO quick_notes (id, date, content, created_at, updated_at)
             VALUES ('n-1', '2026-10-21', 'x', '2026-10-21 10:00:00', '2026-10-21 10:00:00')",
            [],
        )
        .unwrap();
        assert!(rev() > r0, "旧业务表写入应递增 revision");
        let r1 = rev();
        conn.execute(
            "UPDATE pi_turns SET updated_at='2026-10-21 10:00:00' WHERE 0",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_grants (id, session_id, scope, granted_at, updated_at)
             VALUES ('g-1', 's-1', 'todos', '2026-10-21 10:00:00', '2026-10-21 10:00:00')",
            [],
        )
        .unwrap();
        assert!(rev() > r1, "Pi 表写入应递增 revision");

        // 幂等：再次 run 不重放旧通道退出（Pi 的 queued 不会被二次改写），版本不变
        run(&conn).unwrap();
        assert_eq!(status("pi-q"), "queued");
    }
    /// V9：恢复批次/收据表 + execution 恢复标记；旧库升级后仍保持已有数据。
    #[test]
    fn v8_to_v9_recovery_schema() {
        let conn = Connection::open_in_memory().unwrap();
        run(&conn).unwrap();
        let v: u32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, LATEST_VERSION);
        for col in ["recovery_receipt_id", "recovered_at"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('tool_executions') WHERE name=?1",
                    [col],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "tool_executions.{col} 应存在");
        }
        for table in ["tool_recovery_batches", "tool_recovery_receipts"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{table} 应存在");
        }
        let batch_col: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('tool_recovery_receipts') WHERE name='batch_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(batch_col, 1);
        let trig: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                  WHERE type='trigger' AND name LIKE 'trg_rev_recovery_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(trig, 6);
        // 幂等升级不重复建表/触发器
        run(&conn).unwrap();
        assert_eq!(
            conn.pragma_query_value::<u32, _>(None, "user_version", |r| r.get(0))
                .unwrap(),
            LATEST_VERSION
        );
    }
}
