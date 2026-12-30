# 数据模型与 Schema

> status: active
> updated: 2026-12-30


> 本文是**数据库结构的唯一事实源**（single source of truth）。
> 产品文档 §6.2 只保留概念视图并指向本文；`commands-api.md` / `mcp-api.md` 只引用「返回 DTO」，不复制字段表。
> 迁移、共享数据结构和统计口径分别见 `workbench-core/src/db/migrate.rs`、`workbench-core/src/domain/model.rs`、`workbench-core/src/domain/report.rs`。桌面兼容类型在 `src-tauri/src/domain/model.rs`。
> 口径若变更，需同步更新本文与产品文档 §4.4。
>
> **当前版本 V16**。V10–V12 增加同步元数据，V13 起保存本机工作记录。V16 单独保存本机的决定去向与核实依据。下述 V8 是历史基线。
>
> **V8**（2026-10-21，Pi 受管宿主 / 审批 / 授权 / 变更序号）：20 张表、34 个显式索引。V1 8 张表原文不变，V2–V8 只含增量 DDL（V2：3 张新表 + ALTER + 回填 + 6 个索引；V3：2 张新表 + ALTER + 3 个索引；V4：1 个 ALTER + 1 个索引；V5：2 张新表 + 2 个 ALTER + 5 个索引；V6：1 个 ALTER；V7：2 个 ALTER + 两类回填；V8：5 张新表 + 3 个 ALTER + 11 个索引 + 旧通道退出回填 + revision 触发器），见 §2.9 起与 §5。V3 = agent harness MVP（`agent-harness.md`）；V4 = 链接文件夹真嵌套（C6）；V5 = 会话通道（sessions/messages，`session-model.md`）；V6 = 里程碑阶段 / 期次列；V7 = 待决定来源 + `done_at` 规范化；V8 = Pi 受管宿主、审批、授权、工具幂等与 revision（`../design/pi-host-integration-contract.md`）。
>
> **编号更注（2026-10-11）**：C6 链接区嵌套迁移先行占用 **V4**；原设计文档（`v4-plan.md` / `session-model.md`）中的会话「V4 迁移」是**未实现的设计**，其迁移编号已整体顺延为 **V5**，以本文 §5 的 `MIGRATIONS` 数组为唯一事实。

---

## 1. 存储概览

- **引擎**：SQLite（`rusqlite` 0.32，`bundled` 编译内置，无系统依赖）。
- **数据库路径**（`db/mod.rs::db_path`）：
  1. 环境变量 `WORKBENCH_DB_PATH`（测试 / 多实例覆盖，优先级最高）；
  2. 环境变量 `WORKBENCH_DATA_DIR` 非空时 → `{WORKBENCH_DATA_DIR}/workbench.db`；
  3. 否则 `{data_dir}/com.workbench.app/workbench.db`（Windows：`%APPDATA%\com.workbench.app\workbench.db`）。
- **统一数据根** `db/mod.rs::data_root`：`WORKBENCH_DATA_DIR` 非空时作为全部**可写派生目录**的根
  （`个人工作台/{skills,plugins,reports,json,backups}`）；未设置时保持原行为 = 平台文档目录。
  skills / plugins / Markdown 导出（含 JSON 导出）全部消费该根——测试只设统一根（再显式指定
  `WORKBENCH_DB_PATH` 与沙盒 HOME/APPDATA）即可在**首启前**完成 DB / 导出 / Skill 目录 / 插件种子隔离，
  不先污染真实文档目录再改 settings。`WORKBENCH_DB_PATH` 优先于统一根，供旧测试兼容。
- **隔离能力探针**（`main.rs --isolation-probe`，2026-10-21）：只解析并打印 `WORKBENCH_ISOLATION_V1`
  与 data_root / db_path / skills / plugins / export 根，**不打开 DB、不建目录、不写文件**。测试脚本
  先静态检查 exe 是否含该标识（旧版直接拒绝执行），再跑 probe 校验路径全在沙盒且 DB 仍不存在，最后才
  `--mcp`；同时显式设置 `WORKBENCH_DB_PATH` + `WORKBENCH_DATA_DIR` 与 HOME/APPDATA 等沙盒环境。
- **连接模型**：**短连接**——每次操作新建、用毕即弃；GUI 与 `--mcp` 进程并发访问同一库。
- **统一 PRAGMA**（`db/mod.rs::connect`，每个连接都设置）：

  ```sql
  PRAGMA busy_timeout  = 5000;    -- 写锁等待 5s，兜底并发
  PRAGMA journal_mode = WAL;      -- 多进程并发读写
  PRAGMA foreign_keys  = ON;      -- 外键约束
  PRAGMA synchronous   = FULL;    -- 同步队列和业务修改一起持久提交
  ```

- **初始化入口** `db/mod.rs::open_initialized`：跑迁移 + 默认板块种子，在写锁内复核迁移版本。连接探测和初始化阶段对 SQLite 忙、锁定或短暂只读错误每隔 100 毫秒重试，各阶段最多尝试 20 次，耗时达到 2 秒后不再重试。开启立即事务遇 SQLite 忙或锁定且已等待不足 1 秒时，最多再试三次，间隔 25、50、100 毫秒。GUI / MCP / CLI 三入口共用。
- **时间戳格式**：日期 `YYYY-MM-DD`；时间戳 `YYYY-MM-DD HH:MM:SS`（本地时区，`chrono::Local`）。

---

## 2. 表 DDL（业务及历史表 22 张，V10–V11 同步元数据 7 张）

> 来源：`db/migrate.rs` 常量 `V1`（§2.1–2.8）、`V2`（§2.9–2.12）、`V3`（§2.13–2.15）、`V4`（§2.16 增量 ALTER）
> 与 `V5`（§2.17 会话通道批次）、`V6`（§2.18 里程碑阶段列）、`V7`（§2.19 决定来源 + done_at 规范化）、
> `V8`（§2.20 Pi 宿主/审批/授权/变更序号）的增量。下方为核心列定义与中文说明。

### 2.1 `boards` — 板块

```sql
CREATE TABLE boards (
  id              TEXT PRIMARY KEY,
  name            TEXT NOT NULL,
  color           TEXT NOT NULL,           -- #rrggbb
  sort_order      INTEGER NOT NULL DEFAULT 0,
  manual_progress INTEGER NULL,            -- 手动校准进度 0-100；NULL = 按待办完成率自动
  archived        INTEGER NOT NULL DEFAULT 0,
  created_at      TEXT NOT NULL,
  updated_at      TEXT NOT NULL,
  deleted         INTEGER NOT NULL DEFAULT 0
);
```

### 2.2 `milestones` — 里程碑

```sql
CREATE TABLE milestones (
  id          TEXT PRIMARY KEY,
  board_id    TEXT NOT NULL REFERENCES boards(id),
  title       TEXT NOT NULL,
  done        INTEGER NOT NULL DEFAULT 0,
  done_date   TEXT NULL,                   -- 达成日 YYYY-MM-DD
  target_date TEXT NULL,                   -- 目标日 YYYY-MM-DD
  phase       TEXT NULL,                   -- 阶段/期次（V6 增量列）：自由文本如 P2 / 2026 H2；NULL 或空串 = 未分期
  sort_order  INTEGER NOT NULL DEFAULT 0,
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
```

> `phase` 由 **V6 增量迁移**补入（§2.18 / §5）：只加列、**不加索引、无回填**——既有行全 `NULL` = 未分期，行为与迁移前一致。仅为**展示分组维度**（宏观里程碑视图按阶段分段，`../design/milestone-macro-view.md` §3.7 / §4.7），**不进任何统计口径**（§9 不变；宏观视图的 `state` 判定不含 `phase`）。

### 2.3 `todos` — 待办（任务与 DDL 的统一载体）

```sql
CREATE TABLE todos (
  id           TEXT PRIMARY KEY,
  board_id     TEXT NULL REFERENCES boards(id),
  milestone_id TEXT NULL REFERENCES milestones(id),
  title        TEXT NOT NULL,
  note         TEXT NOT NULL DEFAULT '',
  start_date   TEXT NULL,                  -- NULL = backlog（已决定、未排期）；非空 = 排期到该日
  due_date     TEXT NULL,                  -- DDL 日期
  done         INTEGER NOT NULL DEFAULT 0,
  done_at      TEXT NULL,                  -- 完成时间戳；未完成/取消完成 = NULL。新写入统一规范形
                                           -- YYYY-MM-DD HH:MM:SS（V7 起无歧义历史值同规范）
  sort_order   INTEGER NOT NULL DEFAULT 0,
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL,
  deleted      INTEGER NOT NULL DEFAULT 0
);
```

> **backlog 不另建表**：`start_date IS NULL` 即 backlog。拖入日历 = `UPDATE todos SET start_date=?`。

### 2.4 `quick_notes` — 随手记（灵感池数据源）

```sql
CREATE TABLE quick_notes (
  id         TEXT PRIMARY KEY,
  date       TEXT NOT NULL,                -- 归属日 YYYY-MM-DD
  board_id   TEXT NULL REFERENCES boards(id),
  content    TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  deleted    INTEGER NOT NULL DEFAULT 0
);
```

### 2.5 `decisions` — 待决定项（三态）

```sql
CREATE TABLE decisions (
  id             TEXT PRIMARY KEY,
  board_id       TEXT NULL REFERENCES boards(id),
  title          TEXT NOT NULL,
  context        TEXT NOT NULL DEFAULT '',  -- 背景说明
  status         TEXT NOT NULL DEFAULT 'pending',  -- pending | decided | dropped
  resolution     TEXT NULL,                 -- 结论 / 放弃理由
  source_note_id TEXT NULL REFERENCES quick_notes(id),  -- 由哪条随手记转化而来
  source_kind    TEXT NOT NULL DEFAULT 'unknown',  -- V7：manual|note|review|gui|session|other|unknown
  source_ref     TEXT NULL,                 -- V7：来源说明 / 指针字符串（只记录，不读取所指内容）
  created_date   TEXT NOT NULL,             -- 提出日
  decided_date   TEXT NULL,                 -- 落定日（decided/dropped 时写入）
  created_at     TEXT NOT NULL,
  updated_at     TEXT NOT NULL,
  deleted        INTEGER NOT NULL DEFAULT 0
);
```

> 已放弃（dropped）**留痕不删除**；已落定（非 pending）不可再操作（状态机保护）。

### 2.6 `report_sections` — 报告 B 层（只追加）

```sql
CREATE TABLE report_sections (
  id          TEXT PRIMARY KEY,
  period_type TEXT NOT NULL,               -- day | week | month | quarter | year（五种全部有效）
  period_key  TEXT NOT NULL,               -- day=YYYY-MM-DD / week=YYYY-Www / month=YYYY-MM / quarter=YYYY-Qn / year=YYYY
  content     TEXT NOT NULL,
  source      TEXT NOT NULL,               -- ai | human
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
```

> **只 INSERT 不 UPDATE**——`domain/report.rs` 故意不提供任何 update-content 路径，程序绝不覆盖 AI / 手写内容。
> `period::valid_period_type` 接受全部五种 `day|week|month|quarter|year`（`quarter|year` 自 P2 首项起启用，key 格式见 §8）——schema 枚举与代码校验自此同口径，无迁移。

### 2.7 `settings` — 设置（键值）

```sql
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
```

桌面更新沿用本机设置表。`update.auto_check` 为开关，未设置按 `true`。内部键 `update.last_checked_at` 为最近一次检查的 Unix 秒，`update.etag` 为该源对应的条件请求标记，`update.cached_result` 保存 JSON 摘要（版本、已启用插件、候选包、发布说明、时间与最近错误）。这些键不进入个人同步、团队服务或 MCP 读取白名单。

已用键（**唯一事实源 = `domain/settings.rs` REGISTRY**（键/默认值/校验器/internal 标记），本行为人类可读摘要；持久化设置只收注册表内的用户键）：`theme`（auto|light|dark）、`ui.style`（spectrum 光谱 | press 铅印，缺省 press，独立于亮暗模式，MCP 可读）、`ui.minimize_to_tray`（最小化收至托盘，1/0 或 true/false，默认 1，MCP 可读）、`overdue_hour`（逾期提醒小时，默认 21）、`export_dir`（导出根目录）、`skills.dir`（skill 目录，默认 `文档\个人工作台\skills`，相对路径按默认根解析）、`plugins.dir`（插件目录，默认 `文档\个人工作台\plugins`，相对路径按默认根解析；P2 插件加载器）、`backup.enabled`（启动滚动备份开关，缺省开；"0"/"false" 关，V3.1 S3）、`seed_version`（默认板块种子标记，internal）、`demo_seeded`（演示数据标记，internal）、`ui.current_project`（V2 全局项目过滤，NULL/空 = 全部）、`pano_stream_days`（全景故事流窗口 7/30/90，默认 7）、`pano_mode`（全景项目节奏模式 flow|gantt|macro，默认 flow；三模式切换态，macro 自 D2 落地，设计约定 Q8）、`pano_dd_days`（全景截止密度窗口 14|30，默认 14；设计约定）、`pano_macro_months`（宏观视图窗口 12|24|all，默认 12；设计约定 Q1 / 设计稿 §4.6）、`agent.default_repo`（agent 默认仓库路径，评审 高#1：agent config 缺 `repo_path` 时的解析来源，校验为已存在目录；空 = 回落 exe 探测）、`window.main_state`（**internal**：主窗口物理矩形 JSON `{x,y,width,height,frame_width,frame_height,scale_factor}`——`x/y` = `outer_position`，`width/height` = `inner_size`，frame = 外框减客户区，scale = 保存时 DPI；仅 main 窗口，关闭/隐藏/退出前写入，启动按主屏优先、DPI 换算、**`Monitor::work_area` 工作区**（扣任务栏）与外框边距纠正后恢复；小屏临时下调有效 min_size，持久化仍按逻辑最小 900×600；不含 chat 与会话折叠态）、`migration.v7_report`（**internal**：V7 迁移报告 JSON `{normalized:[{todo_id,raw,canonical}], normalized_count, issues:[{todo_id,raw}]}`；可逐项核对哪些值被改；不可解析原值保留、不删数据，可经 GUI 只读 `get_migration_report` / 直接查库查看）。

`ui.launch` 是 Windows 当前用户的登录启动项，只通过 GUI 设置。值为 `off`（未登记）、`window`（登录时显示）、`tray`（登录时收进托盘）。只读状态 `unavailable` 表示隔离环境或开发版，`conflict` 表示同名项属于其他程序。MCP 可读。该项不写入数据库，备份和恢复不改变机器上的启动项。

### 2.8 `reminder_log` — 提醒去重

```sql
CREATE TABLE reminder_log (
  id          TEXT PRIMARY KEY,
  todo_id     TEXT NOT NULL,
  remind_date TEXT NOT NULL,
  kind        TEXT NOT NULL,               -- due | overdue | exported
  created_at  TEXT NOT NULL,
  UNIQUE(todo_id, remind_date, kind)
);
```

> `UNIQUE` 约束 + `INSERT OR IGNORE` 双保险：同一条待办、同一天、同一类提醒只发一次。

### 2.9 `projects` — 项目（V2 新增）

```sql
CREATE TABLE projects (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  color       TEXT NOT NULL,           -- #rrggbb
  description TEXT NOT NULL DEFAULT '',
  sort_order  INTEGER NOT NULL DEFAULT 0,
  archived    INTEGER NOT NULL DEFAULT 0,  -- 归档后其待办/灵感默认过滤隐藏，数据保留
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
```

> 与 boards **平行双维度**：todos / quick_notes / decisions 可同时挂 `board_id` 与 `project_id`（均可空）；boards 不废弃；milestones 不加 `project_id`（强绑定板块）。

### 2.10 `link_folders` — 链接文件夹（V2 新增；V4 起真嵌套）

```sql
CREATE TABLE link_folders (
  id         TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  name       TEXT NOT NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  deleted    INTEGER NOT NULL DEFAULT 0
);
```

> 项目内「项目相关」文件夹：V2 时是**分组链接列表（非真文件夹）**；**V4（C6）起真嵌套**——
> `parent_id` 自引用（§2.16），≤3 层、不跨项目、父链不成环（守卫在 `domain/links.rs`，
> 层级 + 环检测收敛在 `check_parent`）。删除守卫：下有链接**或子文件夹**时拒绝。

### 2.11 `links` — 链接（V2 新增）

```sql
CREATE TABLE links (
  id         TEXT PRIMARY KEY,
  folder_id  TEXT NOT NULL REFERENCES link_folders(id),
  title      TEXT NOT NULL,
  url        TEXT NOT NULL,            -- 仅 http/https/file（domain 校验，≤2048 字符）
  note       TEXT NOT NULL DEFAULT '',
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  deleted    INTEGER NOT NULL DEFAULT 0
);
```

> **链接优先**：只存标题 + URL + 备注，不存文件、不抓 favicon。

### 2.12 V2 对 V1 表的 ALTER（增量）

```sql
ALTER TABLE todos       ADD status TEXT NOT NULL DEFAULT 'todo';  -- todo|doing|done
ALTER TABLE todos       ADD project_id TEXT NULL REFERENCES projects(id);
ALTER TABLE quick_notes ADD project_id TEXT NULL;
ALTER TABLE decisions   ADD project_id TEXT NULL;

UPDATE todos SET status='done' WHERE done=1;   -- V2 迁移回填：done=1 → status='done'
```

- `todos.status` 与 `done/done_at` 由 `todos::transition` 在同一事务内维护。首次完成或重开后完成采用当前时间或明确补录值。重复完成未传时间则保留原完成时间与报告归属。撤销完成时清空完成时间。
- 里程碑软删除保留任务原引用，只有新建或切换引用才要求目标未删除。排期写入时校验开工日与截止日，确认晚于截止日的改期保留原截止日。确认参数只在调用时使用，不写入任务或同步字段。
- `project_id` 三表均为**可选**；V2 前旧行全 `NULL` → 全局视图行为与 V1 完全一致；`quick_notes` / `decisions` 的 `project_id` 未加 REFERENCES（应用层校验，删除/过滤语义由 domain 层保证）。
- backlog 语义（`start_date IS NULL`）与 status **正交**，互不干扰。

### 2.13 `agent_roster` — agent 名册（V3 新增）

```sql
CREATE TABLE agent_roster (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,                    -- 展示名
  kind        TEXT NOT NULL,                    -- cli | http | mcp（本期仅 cli 有真实适配器）
  card_json   TEXT NULL,                        -- Agent Card 缓存；NULL = 尚未拉取
  config_json TEXT NOT NULL DEFAULT '{}',       -- 适配器配置（命令行模板/端点/超时/密钥引用串）
  enabled     INTEGER NOT NULL DEFAULT 1,
  sort_order  INTEGER NOT NULL DEFAULT 0,
  created_at  TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
```

> 一家 agent 一行 = 一份 `config_json` = 一个适配器实例（配置驱动，hub 按 `kind` 分发，无注册代码）。
> **role 无独立列**：roster 的 role 前缀存 `config_json` 的 `"role"` 键（非空字符串才生效）。
> **MCP 面不下发 config_json 原文**——可能含环境变量名与密钥引用串（`agent-harness.md §9`），
> MCP `list_agents` 只回 id/name/kind/enabled/role 摘要。

### 2.14 `agent_tasks` — agent 任务队列（V3 新增）

```sql
CREATE TABLE agent_tasks (
  id          TEXT PRIMARY KEY,
  todo_id     TEXT NULL REFERENCES todos(id),   -- 关联待办；NULL = 独立任务（如「总结本周」）
  agent_id    TEXT NOT NULL REFERENCES agent_roster(id),
  prompt      TEXT NOT NULL,                    -- 派发时的完整提示词快照
  status      TEXT NOT NULL DEFAULT 'queued',   -- queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted（§10）
  attempt     INTEGER NOT NULL DEFAULT 0,
  run_log     TEXT NOT NULL DEFAULT '',         -- 适配器/调度循环追加的时间戳事件行
  result_text TEXT NULL,                        -- 结果正文；全库唯一存 agent 产出内容的地方
  error       TEXT NULL,
  idem_key    TEXT NULL,                        -- 幂等键（预留列，本期不做去重）
  queued_at   TEXT NULL, started_at TEXT NULL, finished_at TEXT NULL,
  created_at  TEXT NOT NULL, updated_at TEXT NOT NULL,
  deleted     INTEGER NOT NULL DEFAULT 0
);
```

> **status 唯一写入点纪律**（对齐 `todos.status`）：全部状态推进收敛在 `domain/agent_tasks.rs`
> （enqueue / claim_next / finalize·finalize_cas / requeue·requeue_cas / mark_* / cancel_* / fail_orphans），
> 其他地方不得 UPDATE `agent_tasks.status`。
> `result_text` 是全库唯一存 agent 产出内容的地方（链接优先原则的正文落点）；`run_log` 是过程日志，
> 二者分列——报告反哺只取 `result_text`。
> **跨进程收敛**：MCP 进程无调度循环，其 `cancel_task` 只标库（`try_cancel_queued` / `try_cancel_running`）；
> GUI 调度循环的终态推进全部是 CAS（`WHERE status='running'`），外部终态不被覆盖、不被重试复活（§10）。

### 2.15 V3 对既有表的 ALTER（增量）

```sql
ALTER TABLE todos ADD assigned_agent_id TEXT NULL REFERENCES agent_roster(id);
```

- 待办指派 agent 的落点：看板卡片指派下拉的数据源；拖入「进行中」触发自动派发的依据（`agent-harness.md §7`）。
- `assigned_agent_id` 已进 `Todo` DTO（`#[serde(default)]`），不受 D7 done/status 双写点纪律约束。

### 2.16 V4 对既有表的 ALTER（增量，C6 链接区改「项目相关」）

```sql
ALTER TABLE link_folders ADD parent_id TEXT NULL REFERENCES link_folders(id);

CREATE INDEX idx_folders_parent ON link_folders(parent_id) WHERE deleted=0;
```

- `parent_id`：链接文件夹真嵌套（V2 时「分组链接列表，非真文件夹」的口径升级）；`NULL` = 项目顶层，旧行全 `NULL`（无回填，行为不变）。
- 守卫全在 `domain/links.rs`：创建可指定父（须同项目），层级 ≤3 层（`MAX_DEPTH`），父链环检测（`check_parent`，含自引用）；删除文件夹时下有链接或子文件夹即拒绝。
- 新列已进 `LinkFolder` DTO（`#[serde(default)]`，兼容 V4 之前的 MCP 旧客户端）。

### 2.17 V5 批次（增量，旧版会话通道）

```sql
CREATE TABLE sessions ( … );   -- 会话：agent_id→agent_roster、project_id/todo_id 可空、
                               -- status active|archived、worktree_dir/branch、summary、last_msg_at、…
CREATE TABLE messages ( … );   -- 消息：session_id→sessions、role user|assistant|system、
                               -- assistant 行 status pending|running|done|failed + attempt/error/三时间点

ALTER TABLE todos       ADD session_id TEXT NULL REFERENCES sessions(id);  -- 会话→任务析出指针
ALTER TABLE agent_tasks ADD session_id TEXT NULL REFERENCES sessions(id);  -- 会话内派生任务指针
```

- 两张表与两个 ALTER 的字段级 DDL、索引、状态机与写入点纪律见 `session-model.md` §2–§5（会话通道数据模型的唯一事实源，本文不复制字段表）。
- `todos.session_id`：析出方向指针——生产写入侧随 v4-plan **S7** 落地（GUI 手动提升 + agent 经 MCP 自建两通道回填；`domain/todos.rs::create` 带可选 `session_id`，普通待办恒 NULL）。
- `agent_tasks.session_id`：会话内派发时回填（S7 起 `dispatch_todo` 随 `todos.session_id` 写入）；**非空 = 沿用会话 worktree，不另建任务 worktree**（S6 消费侧 + S7 写入侧已接通）；会话外任务恒 NULL。

### 2.18 V6 批次（增量，宏观里程碑视图 S1）

```sql
ALTER TABLE milestones ADD phase TEXT NULL;   -- 阶段 / 期次（自由文本，如 P2 / 2026 H2）
```

- **只加列**：无索引、无回填、不改 V1–V5 原文（表数 15 / 索引数 23 不变）；老库启动时 `run()` 自动补跑（§5）。
- 写面：GUI 板块详情「编辑里程碑」对话框（S3）+ MCP `create_milestone` / `update_milestone` 扩可选 `phase`（省略 = 不改、空串 = 清除——同 `target_date` 哨兵纪律，值 trim 后落库、空串归 `NULL`）；读面：`Milestone` DTO 扩 `phase`（`#[serde(default)]`），宏观里程碑取数（`event_stream::pano_macro`）直出。
- 口径：仅展示分组维度，**不进统计**（§9 不变）；`phase` 不参与里程碑排序（宏观视图方向内仍按 `target_date` / 未定档最后）。

### 2.19 V7 批次（增量，决定来源 + `done_at` 历史规范化，2026-10-21）

```sql
ALTER TABLE decisions ADD source_kind TEXT NOT NULL DEFAULT 'unknown';  -- 来源类别
ALTER TABLE decisions ADD source_ref  TEXT NULL;                        -- 来源说明 / 指针（不解析）

-- 回填 1：旧数据只有 source_note_id 是确证来源 → note，并把 note id 记为 source_ref
UPDATE decisions SET source_kind='note', source_ref=COALESCE(NULLIF(source_ref,''), source_note_id)
 WHERE source_note_id IS NOT NULL;

-- 回填 2（Rust 步骤，同一事务）：todos.done_at 仅对**无歧义**历史值归一化为
-- YYYY-MM-DD HH:MM:SS；每项改动的 todo_id/raw/canonical 与无法解析原值一起写入
-- settings['migration.v7_report'] 留痕（不删数据）。
```

- **只加列 + 回填**：无新表、无新索引（表数 15 / 索引数 23 不变）；不改 V1–V6 原文，老库启动时 `run()` 自动补跑（§5）。
- `decisions.source_kind` 枚举：`manual | note | review | gui | session | other | unknown`。
  - 默认值 `unknown`（DB 默认 + MCP 省略且无来源线索时）；
  - GUI 新建（`create_decision` 命令）缺省 `manual`；`note_to_decision` / `from_note` 恒 `note`；
  - 带 `source_note_id` 的 MCP `create_decision` 省略 `source_kind` → `note`；显式合法来源优先（显式非法值 → 校验类错误）；
  - `source_ref` 是自由文本来源说明 / 指针（如 note id、review 名称），**只记录、不读取所指链接/文件内容**；`note` 未显式给 `source_ref` 时回落 `source_note_id`。
- `todos.done_at` 规范化（R6）：新写入经 `todos::parse_done_at` + `db::normalize_timestamp` 归一为
  `YYYY-MM-DD HH:MM:SS`；接受且仅接受**无歧义**写法——`YYYY-MM-DD` / `YYYY-M-D` / `YYYY/M/D` /
  `YYYY.M.D` / `YYYY年M月D日`，可带 ` HH:MM`、` HH:MM:SS` 或 `THH:MM[:SS]`（日期简写补 `12:00:00`）；
  `MM/DD/YYYY`、`DD/MM/YYYY`、带时区偏移、自然语言等歧义/不可解析值一律**不猜**。
- V7 规范化只更新 `done_at` 原值，**不动 `updated_at`**；无法解析的行不改数据，原值与 todo_id 记入
  `settings['migration.v7_report'].issues`；已改动的逐项记入 `normalized:[{todo_id,raw,canonical}]`
  （另有 `normalized_count`）——可核对哪些值被改，不是只有一个数量（internal 键，JSON；备份 / JSON 导出随之保留）。
  迁移在事务内完成，失败整体回滚，可重复升级。
- 异常原值**可查看**：GUI `get_migration_report()`（只读、不存在 `{}`）或直接查
  `settings['migration.v7_report']`；运行期 `todos::export_dates` 对同类异常只记日志并跳过该日期，
  不短路今天/其他有效周期。**写操作联动链自 2026-10-21 起为日/周/月/季/年五文件**
  （`export_after_dates` 按周期类型与键去重），变更、撤销、删除都会刷新新旧两套周期。
  `export::markdown::historical_done_at_change_refreshes_all_period_files` 只调用该生产入口，
  用实际文件内容覆盖旧/新五周期回归。

---

### 2.20 V8 批次（Pi 受管宿主 / 审批 / 授权 / 变更序号，2026-10-21）

> 来源：`db/migrate.rs` 常量 `V8`。协议与宿主边界见 `../design/pi-runtime-contract.md`
> 与 `../design/pi-host-integration-contract.md`。本批**不改** V1–V7 原文。

```sql
-- 1) agent_tasks：业务任务与来源会话分离 + 审批状态 + 普通写入范围快照
ALTER TABLE agent_tasks ADD execution_session_id TEXT NULL REFERENCES sessions(id);
ALTER TABLE agent_tasks ADD approval_id TEXT NULL REFERENCES approval_requests(id);
ALTER TABLE agent_tasks ADD scopes_json TEXT NOT NULL DEFAULT '[]';

-- 2) 旧通道退出（先中断旧未完成任务，再建「同待办仅一条活动任务」唯一索引）
UPDATE agent_roster SET enabled=0 WHERE deleted=0 AND kind != 'pi';
UPDATE agent_tasks SET status='interrupted', error='旧 agent 通道退出，未完成任务中断'
 WHERE deleted=0 AND status IN ('queued','running')
   AND agent_id IN (SELECT id FROM agent_roster WHERE kind != 'pi');
UPDATE messages SET status='failed', error='旧会话通道退出，未完成轮次中断'
 WHERE deleted=0 AND status IN ('pending','running');

CREATE UNIQUE INDEX idx_agent_tasks_one_active_per_todo
  ON agent_tasks(todo_id)
  WHERE todo_id IS NOT NULL AND deleted=0
    AND status IN ('awaiting_approval','queued','running');

-- 3) Pi 轮次索引：正文在原生会话文件，这里只存轮次身份/排队输入引用/终态
CREATE TABLE pi_turns (
  id             TEXT PRIMARY KEY,
  session_id     TEXT NOT NULL REFERENCES sessions(id),
  seq            INTEGER NOT NULL,              -- 全局严格 FIFO 序号（宿主分配）
  kind           TEXT NOT NULL DEFAULT 'chat',  -- chat | task
  task_id        TEXT NULL REFERENCES agent_tasks(id),
  status         TEXT NOT NULL,                 -- queued|running|awaiting_approval|completed|aborted|error|interrupted
  input_ref      TEXT NULL,                     -- <pi_root>/queue 下相对文件名；发送前正文只在这里
  input_sha256   TEXT NULL,
  prompt_chars   INTEGER NOT NULL DEFAULT 0,
  pending_call_id TEXT NULL,                    -- 等审批时挂起的工具 call id
  error          TEXT NULL,
  created_at     TEXT NOT NULL, updated_at TEXT NOT NULL,
  started_at     TEXT NULL, finished_at TEXT NULL,
  deleted        INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX idx_pi_turns_seq ON pi_turns(seq);
CREATE UNIQUE INDEX idx_pi_turns_session_seq ON pi_turns(session_id, seq);
CREATE INDEX idx_pi_turns_status ON pi_turns(status, seq);
CREATE INDEX idx_pi_turns_session ON pi_turns(session_id, created_at);

-- 4) 会话普通写入授权：仅 todos|decisions|reports；重启保留，结束/归档/撤销失效
CREATE TABLE session_grants (
  id         TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  scope      TEXT NOT NULL,                     -- todos | decisions | reports
  active     INTEGER NOT NULL DEFAULT 1,
  source     TEXT NOT NULL DEFAULT 'gui',       -- gui | task_approval
  task_id    TEXT NULL REFERENCES agent_tasks(id),
  granted_at TEXT NOT NULL, revoked_at TEXT NULL, updated_at TEXT NOT NULL,
  UNIQUE(session_id, scope)
);
CREATE INDEX idx_session_grants_session ON session_grants(session_id, active);

-- 5) 审批请求：完整不可变操作快照 + CAS 状态
CREATE TABLE approval_requests (
  id             TEXT PRIMARY KEY,
  kind           TEXT NOT NULL,                 -- tool | task
  status         TEXT NOT NULL DEFAULT 'pending', -- pending|approved|rejected|cancelled|superseded
  session_id     TEXT NOT NULL REFERENCES sessions(id),
  turn_id        TEXT NULL REFERENCES pi_turns(id),
  task_id        TEXT NULL REFERENCES agent_tasks(id),
  agent_id       TEXT NOT NULL REFERENCES agent_roster(id),
  operation_key  TEXT NOT NULL,                 -- tool:<sid>:<tid>:<call> / task:<task_id>
  snapshot_json  TEXT NOT NULL,                 -- 不可变完整操作快照（审批只读它）
  prompt         TEXT NULL,
  tool_name      TEXT NULL,
  arguments_json TEXT NULL,
  scopes_json    TEXT NOT NULL DEFAULT '[]',
  created_at     TEXT NOT NULL, resolved_at TEXT NULL, resolved_by TEXT NULL
);
CREATE UNIQUE INDEX idx_approval_pending_operation
  ON approval_requests(operation_key) WHERE status='pending';
CREATE INDEX idx_approval_status ON approval_requests(status, created_at);
CREATE INDEX idx_approval_session ON approval_requests(session_id, created_at);

-- 6) 工具执行幂等台账：call_id 稳定、参数指纹、结果/CAS
CREATE TABLE tool_executions (
  id           TEXT PRIMARY KEY,
  session_id   TEXT NOT NULL REFERENCES sessions(id),
  turn_id      TEXT NOT NULL REFERENCES pi_turns(id),
  call_id      TEXT NOT NULL,
  tool_name    TEXT NOT NULL,
  args_json    TEXT NOT NULL,
  args_sha256  TEXT NOT NULL,
  status       TEXT NOT NULL,                   -- running|awaiting_approval|succeeded|failed|uncertain|cancelled
  approval_id  TEXT NULL REFERENCES approval_requests(id),
  result_json  TEXT NULL,
  error        TEXT NULL,
  created_at   TEXT NOT NULL, updated_at TEXT NOT NULL, completed_at TEXT NULL,
  UNIQUE(session_id, turn_id, call_id)
);
CREATE INDEX idx_tool_exec_status ON tool_executions(status);

-- 7) 跨进程递增变更序号（GUI/MCP/Pi 所有业务写入统一由触发器递增）
CREATE TABLE change_revision (id INTEGER PRIMARY KEY CHECK (id=1), revision INTEGER NOT NULL);
INSERT INTO change_revision (id, revision) VALUES (1, 1);
-- 每张业务表 AFTER INSERT/UPDATE/DELETE → UPDATE change_revision SET revision=revision+1 WHERE id=1
```

- `agent_tasks.status` 枚举扩展为 `queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted`；
  `session_id` 保持**来源会话**语义，`execution_session_id` 才是任务实际执行的会话（授权对象）。
  旧任务不自动转派给 Pi：迁移把所有旧 `queued/running` 任务标 `interrupted`，旧 agent 全部 `enabled=0` 留档。
- `idx_agent_tasks_one_active_per_todo` 是 R2 的数据库原子约束：同一待办最多一条
  `awaiting_approval|queued|running` 任务；双进程并发派发由 SQLite 唯一索引裁决，不靠先查后写。
- `pi_turns.input_ref` 指向 `<pi_root>/queue/<turn_id>.txt`（管理目录内），正文不进 SQLite；
  轮次严格按 `seq` FIFO 发送，未发送内容不会进入前一轮的原生上下文。
- `session_grants` 只接受普通写入 scope；`删除/派发` 不能成为普通 scope，必须逐次审批。
- 审批批准/拒绝以 `approval_requests.id` 做 CAS；快照 `snapshot_json` 创建后不可修改，
  审批读取原快照，不从模型参数重新组装。同一操作重复请求由 pending 唯一索引拒绝。
- `tool_executions` 以 `(session_id, turn_id, call_id)` 为幂等键；同键参数指纹不同即拒绝。
  业务写入与工具台账在同一事务提交；磁盘/进程结果不明时状态为 `uncertain`，要求先核对、不重放。
- `change_revision` 是跨进程 revision 唯一来源；触发器覆盖全部业务表（含 Pi 五表），
  任何入口写入都会递增，前端 `get_change_revision()` + `workbench:changed` 事件不再依赖秒级 `updated_at`。

---

### 2.21 V9 批次（Pi 工具恢复收据，2026-10-21）

> 来源：`db/migrate.rs` 常量 `V9`；服务实现 `pi/recovery.rs`。本批只解决
> `succeeded` / `uncertain` 的**恢复收据**，不恢复 aborted 轮次，不新增业务授予。
> 该批只增量追加，不改 V1–V8 原文。

```sql
ALTER TABLE tool_executions ADD COLUMN recovery_receipt_id TEXT NULL;
ALTER TABLE tool_executions ADD COLUMN recovered_at TEXT NULL;

CREATE TABLE tool_recovery_batches (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id),
  turn_id             TEXT NOT NULL REFERENCES pi_turns(id),
  preview_fingerprint TEXT NOT NULL,
  state               TEXT NOT NULL,              -- queued|claimed|delivered|continued|resolved
  owner               TEXT NULL,                 -- 单 worker 认领者
  attempts            INTEGER NOT NULL DEFAULT 0,
  error               TEXT NULL,
  created_at          TEXT NOT NULL, updated_at TEXT NOT NULL,
  claimed_at          TEXT NULL, resolved_at TEXT NULL,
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
  args_json            TEXT NOT NULL,              -- 从 tool_executions 重读的原始参数
  args_sha256          TEXT NOT NULL,
  result_json          TEXT NOT NULL,              -- {text,details,is_error} 规范结果
  receipt_sha256       TEXT NOT NULL,
  preview_fingerprint  TEXT NOT NULL,
  native_file          TEXT NULL,
  native_call_entry_id TEXT NULL,
  native_result_entry_id TEXT NULL,
  state                TEXT NOT NULL,              -- confirmed | delivered | continued | resolved
  error                TEXT NULL,
  created_at           TEXT NOT NULL, updated_at TEXT NOT NULL,
  delivered_at         TEXT NULL, continued_at TEXT NULL, resolved_at TEXT NULL,
  UNIQUE(session_id, turn_id, call_id)
);
CREATE INDEX idx_tool_recovery_turn ON tool_recovery_receipts(session_id, turn_id, state);
CREATE INDEX idx_tool_recovery_batch ON tool_recovery_receipts(batch_id, state);
CREATE INDEX idx_tool_recovery_state ON tool_recovery_receipts(state, updated_at);
-- batch/receipt 两表 INSERT/UPDATE/DELETE 同步递增 change_revision
```

- **两阶段**：GUI 只调用 `enqueue_recovery` 在短事务内重读预览/台账并写 batch + receipts（`queued`）；
  模型只能由持有 scheduler permit 的单 worker 调 `drive_recovery` 驱动；GUI 不直接 `continue_turn`。
  同一 turn 可有多个先后批次：旧批次 resolved 的 call 不重复发送，新 call 必须新预览/新 fingerprint/新决策。
- **状态机**：batch `queued→claimed→delivered→continued→resolved`；receipt `confirmed→delivered→continued→resolved`。
  `recover_tool_results` 必须回 `complete=true` 且 `remaining=[]`，并覆盖本批全部 call；`continue_turn` 必须
  `accepted=true/resumed=true/status=continuing` 且 `turn_id` 非空；`duplicate`/`continuing` 只能等待
  `get_turn_state`，不能当完成。任一步失败只写 `error`，同 fingerprint 可重试。
- **恢复标记**：`tool_executions.recovered_at IS NULL` 才计入 `unrecovered_for_session`；
  只有 `resolved` 收据会写该列。`succeeded` 成功恢复不改业务写入；`uncertain` 仅在原生
  call/name/args/result 与库内一致时才可升为 `succeeded`；无证据时只能由用户明确选择
  `manual_failed`（无法确认、按失败结束）或 `manual_not_executed`（确知未执行），不得伪造成功。
- **不变量**：收据的 `execution_id` / `session_id` / `turn_id` / `call_id` / `tool_name` /
  `args_sha256` 必须与当前台账一致；`preview_fingerprint` 绑定轮次状态、台账结果、最新轮次、
  原生文件 hash 与全部 call 的证据。恢复不写 `session_grants`、不新增用户轮次、不重发 prompt、
  不重复创建任务，也不自动重试原写操作；任务停用/取消/归档/撤权后重试拒绝，已有 resolved 只读幂等。

---

---

### 2.22 V10–V11 私有工作空间同步

保留全部旧业务表。下表列出新增字段与约束。除序号、游标和开关为 INTEGER 外，其他字段为 TEXT。同步表不触发 `change_revision`。

| 表 | 主键及字段 | 用途 |
|---|---|---|
| `sync_state` | id 固定 1，workspace、epoch、device、phase、cursor、capture，V11 增加可空 last_success 及 blocked | 未绑定时无行。配对、启用、暂停和失效状态分开，回放时同一事务临时关闭捕获。last_success 仅在没有未确认项和冲突时更新，blocked 只记录需用户核对的固定错误提示。凭据、服务地址和证书不放在此表 |
| `sync_dirty` | 联合主键 kind、rid | 九类实体插入或更新时由触发器同事务登记，合并对同一 ID 的连续修改。删除沿用软删除，阻止同步期间直接物理删除 |
| `sync_base` | 联合主键 kind、rid，rev、body | 正版本保存远端已确认的白名单投影，供客户端合并和服务端核对。版本 0 是本机隔离标记，不作为远端基线。初始 `body` 为隐藏行，恢复并进入发送批次后记下当时的活动投影。若尚无回执又删除，只有重配快照包含同一记录时才把这次删除纳入核对，绝不向没有该记录的空间主动补发删除 |
| `sync_outbox` | id 固定 1，body | 单个待确认请求。首次发送前冻结请求 ID、已拉取上界 after、预期版本和内容。其后写入仍由 dirty 捕获 |
| `sync_conflicts` | 联合主键 kind、rid，body | 原始值、候选、服务端版本和原因。基线可前进，未决本地内容可取回。新草稿的本机随机标识 `body.draft_id` 参与版本令牌，避免相同内容再次冲突时重用旧令牌。旧草稿无需回填。文件链接草稿在 `body.local_file_text_only` 保留原路径是否仅供展示的布尔值，只在本机使用。采纳来源未知的旧草稿时按仅展示处理 |
| `sync_derived` | decision_id 主键，todo_id | 本机落定决定时，在同一事务记录原决定与派生任务 ID。未配对也记录，确认、离线解绑、完整恢复和重配均保留。冲突时若对端未确认该任务，将最新内容随原决定放入草稿，仅此时移除对应关系。协议 1 不传此表，旧库缺失的来源不可按标题推断。主窗口在配对预览中按决定和任务 ID 人工补认，确认后在启用事务末尾写入此表并追加 V16 的 `legacy/task` 去向。只接受同项目且无其他有效去向的记录，不补造核实依据。 |
| `sync_external_links`（V11） | rid 主键，url | 按 ID 和完整地址核对异机文件路径，只作文字展示，解绑仍保留防护。采纳原为异机路径的草稿时在同一事务中恢复标记，明确改到其他本机地址不继承原限制。恢复后可在资料中重选本机文件。确认时只撤销该记录与所选地址完全匹配的限制，地址作为普通链接同步。此表和草稿来源标记均不参与协议投影 |

服务端在同库中单独初始化以下内部表，均不进入跨设备业务数据。协议 1 的提交序号按空间单调递增，代次变更时旧客户端必须重新配对。

- `server_log(seq INTEGER PRIMARY KEY, body TEXT, received_at INTEGER)` 保存每次完整原子提交。received_at 从 V11 记录接收时刻的 UTC 秒数，旧事件为空，排序始终依据 seq。基线和删除标记随对象持久化。
- `server_receipts(actor, op, digest, result)` 联合主键为身份与操作 ID。保存摘要与原应答，复用 ID 但内容不同则拒绝。
- `server_devices(id, name, digest, revoked INTEGER, created)` 与 `server_codes(digest, expires INTEGER)` 分别以 id、digest 为主键。只存随机凭据的摘要。管理操作不走 MCP。

只投影项目、板块、里程碑、随手记、决定、待办、报告段落、链接文件夹和链接。字段沿用上文各表，待办排除旧 agent 和会话外键。设备专属设置、审批、提示记录、调试信息、历史私有文件与任何认证材料全部排除。备份为恢复保留同步草稿，恢复不带有效连接。服务端还原时切换代次并撤权。

### 2.23 V13 执行与证据

**一次执行**有独立编号。同一待办可以关联多次尝试。原始承诺随首次写入固定，后续发现只追加事件。插件可解释自己的数据，工作台始终可读公共部分。所有时间使用工作台时钟。

| 表 | 字段与约束 |
| --- | --- |
| `work_runs` | `id` TEXT 主键、`project_id`、可空 `todo_id`、宿主核定的 `provider`、`origin_json`（目标、动机、交付项、约束、授权阶段、依据、可选方法版本与参数）、`state`（running / waiting / failed / completed / cancelled）、`revision` INTEGER 从 1 递增、`created_at`、`updated_at`。除序号外均 TEXT。项目与待办仅为逻辑引用，源记录归档后历史仍可读 |
| `work_run_events` | `run_id` TEXT 与 `revision` INTEGER 联合主键，`actor`、`kind`、`state`、`summary`、`details_json`（行动、交付项、阻塞、下一步、证据、对象引用和提供方自有数据。可选 current_goal、current_authorization 表示提供方报告的现行约定，原约定不变，均不作为权限凭据）、`created_at` 均为 TEXT。不可覆盖。事件与执行版本同事务写入 |
| `work_run_refs` | `run_id`、`revision`、`source`、`kind`、`object_id`、`relation` 联合主键。除序号 INTEGER 外均 TEXT。按事件从引用生成，供反向查询。对象身份由来源、类型和原编号共同确定，引用本身不授予读取权限 |

- `idx_runs_project`、`idx_runs_todo` 分别按项目、任务与最近更新索引。`idx_run_refs_object` 按对象与执行索引。执行新增和更新触发 `change_revision`。事件序号同时用于防止两个客户端互相覆盖。
- 仅增加新表。既有备注保留，由旧格式兼容入口读取。执行详情以事件为准，任务入口可直接从关联查询生成。插件停用不删除历史。工作台全量备份、恢复与用户 JSON 导出包含三表，升级前按原机制先备份。同步协议 1 白名单保持原样，本机执行不随待办同步。

### 2.24 V14 对象与可复用能力

`workspace_items` 只保存提供方主动登记的索引。工作台原生对象按原表查找，插件操作从获准的声明生成，二者都不复制正文。

- `source`、`kind`、`object_id` 联合主键。来源由宿主校验。独立客户端维护 `external/` 下的来源，插件只维护自身命名空间，内置来源和已装操作不可冒充。
- `project_id` 可空，空值表示个人范围。非空时限定项目，已登记的身份不改归属。`title`、`summary`、`locator`、`version`、`availability`、`metadata_json`、`updated_at` 保存名称、用途、定位方式、版本、提供者报告的状态、关联与能力声明、更新时间。前述字段均为 TEXT。`revision` INTEGER 从 1 起，按期望版本更新。内容完全相同的再次登记沿用原版本。
- 能力可声明输入、输出、依赖、权限和使用入口。可发现、环境可用、已取得调用许可分列。外部定位符作为数据保存，宿主不主动访问。失效与撤下保留原身份。
- `idx_workspace_scope` 按项目、种类和更新时间查找。写入触发 `change_revision`。复用次数来自执行引用按成功执行去重，不额外保存计数副本。全量备份、恢复和 JSON 导出覆盖新表，同步协议 1 保持不变。

### 2.25 V15 插件记录与调用回执

两个表都属于用户的本地工作资料，由隔离存储和回执接口读写。完整备份、恢复与用户 JSON 导出均包含两表。停用插件、移走插件目录、撤销版本授权均保留记录，恢复业务资料不会恢复插件信任。两表不在同步协议 1。

| 表 | 结构与约束 |
| --- | --- |
| `plugin_records` | `plugin_id`、`collection`、`record_key`、`revision` 联合主键。由宿主指定所有者。每次写入追加 `schema_version`、`title`、`body_json`、`archived` 和 `updated_at`。版本与归档位均为 INTEGER，其余 TEXT。读当前版本取最大 revision。迁移必须指明旧格式，保留旧版本 |
| `plugin_receipts` | `caller`、`request_id` 联合主键。记录 `provider`、`operation`、`fingerprint`、`request_hash`、`state`、可空 `result_json`、`created_at`、`updated_at`，均为 TEXT。发起时先占位，完成后登记结果。指纹列直接调用为提供方指纹，互调为提供方与调用方的组合，授权变化后插件只能读取回执状态。未获得确定结果时保留 pending 或 unknown，不自动重试 |

`idx_records_owner` 按插件、集合、更新时间索引。新增记录和回执状态变动都会触发 `change_revision`。插件只能访问自己的记录和调用回执。本人经本机接口可跨提供方查阅和导出。

### 2.26 V16 决定的去向、暂留与核实

原 `decisions` 三态和同步协议 1 的九类数据投影保持不变。新增本机表 `decision_followups`，每次变更只追加一行，按决定取最大版本。桌面和服务端各自在所在数据库中保存，不会通过个人同步传给另一端。完整备份、恢复和用户全量 JSON 导出保留本表，普通报告不插入暂留信息、规则或复验材料。

| 列 | 类型和约定 |
| --- | --- |
| `decision_id`、`revision` | TEXT、INTEGER 联合主键。正整数版本递增，尚未登记时 DTO 返回 0。追加触发 `change_revision` |
| `operation`、`created_at` | 非空 TEXT。操作为 resolve、defer、resume、activate_rule、verify、legacy、invalidate 或 recheck。记录写入时间 |
| `kind`、`todo_id`、`rule_ref` | 可空 TEXT。去向为 record（仅留结论）、current（改变已有工作）、task（关联或新建行动）、rule（规则修订）。任务只按 ID 引用同项目待办。规则引用只作资料，不会访问链接、修改文件或授予权限 |
| `request_json` | 可空 TEXT。显式落定时保存规范化的去向、是否派生和原始行动标题，后续版本沿用。原结论与请求一致才可重试。旧调用和历史关联不据此重试 |
| `version`、`activation_evidence`、`evidence` | 可空 TEXT。本人在可信桌面窗口登记已核实启用的规则版本与依据，实际复验另记证据。登记不会执行审校或启用。任务复验只写 evidence |
| `reason`、`owner`、`trigger_condition` | 可空 TEXT。暂留原因、谁能补充、何时再看，三项一起填写。恢复处理仍为 pending，清除当前暂留标记并保留历史 |

- 落定、引用校验、派生未排期待办和来源关系在一个写事务中完成。更新暂留或核实记录须带所见版本。显式派生的行动标题必须区别于原问题及同项目未完成任务的标题。更改已有工作只建立关联，实际操作由具备相应权限的客户端完成。生成新待办时沿用 `sync_derived` 记录本机来源。升级仅接续有该关系、同项目且未删除的已决定项和待办。其余历史保留原文，不根据标题补造关系。 旧式 JSON 恢复遇到同一决定的重复版本会停止导入，避免覆盖已有依据。
- 决定的归属、内容、结论、状态、来源或删除标记发生改变时，同一事务使旧去向及暂留失效。同步发生冲突、撤下本机派生关系时也停用原关联。任务移出项目或删除后不再提供其标题、状态和旧验证依据。重新打开、改名或移入其他项目时，旧验证不能自动恢复。以上规则也适用于同步回放。待办查询与决定在同一读取快照，按当前项目和有效状态核对。
- `Decision.followup.state` 依现有事实计算。仅留据为 recorded。规则待本人审校或行动尚未开始为 pending。已登记启用、正在行动、完成后尚未核实为 applying。task 须任务已完成，current 须已开始或完成，rule 须与本人登记的版本一致。满足相应条件且另有复验依据才为 verified。没有本机依据时不猜测其他设备的实施状态。 独立任务另有 `action_unchanged`。只在最近操作为 resolve 且关联任务仍属于本项目并可见时返回 true。此前的暂留记录不影响该值。重新打开、退回待办列、改派、复验或迁入的旧关联均为 false。该字段只帮助核对中断的开工操作，不授予开工权限。

合并表单的未提交文字只存于本机主窗口的 WebView 本地存储，按数据库规范路径、空间与代次的摘要、类型、记录 ID 和冲突令牌隔离。不进入 SQLite、完整备份、业务导出、同步草稿正文或协议。

## 3. 索引清单（V1–V7：23 个；V8 新增 11 个 → 34 个；V9 新增 5 个 → 39 个；V12 新增 1 个 → 40 个；V13 新增 3 个 → 43 个；V14 新增 1 个 → 44 个；V15 新增 1 个 → 45 个；V16 新增 1 个 → 46 个）

V16 新增 `idx_decision_followup_todo`，按 `todo_id, decision_id, revision` 索引带待办引用的本机记录。

V1（8 个）：

```sql
CREATE INDEX idx_todos_start    ON todos(start_date)  WHERE deleted=0;
CREATE INDEX idx_todos_due      ON todos(due_date)    WHERE deleted=0;
CREATE INDEX idx_todos_board    ON todos(board_id)    WHERE deleted=0;
CREATE INDEX idx_todos_done_at  ON todos(done_at)     WHERE deleted=0;
CREATE INDEX idx_notes_date     ON quick_notes(date)  WHERE deleted=0;
CREATE INDEX idx_notes_board    ON quick_notes(board_id) WHERE deleted=0;
CREATE INDEX idx_decisions_status ON decisions(status) WHERE deleted=0;
CREATE INDEX idx_report_period  ON report_sections(period_type, period_key) WHERE deleted=0;
```

V2 新增（6 个）：

```sql
CREATE INDEX idx_todos_project     ON todos(project_id)       WHERE deleted=0;
CREATE INDEX idx_todos_status      ON todos(status)           WHERE deleted=0;
CREATE INDEX idx_notes_project     ON quick_notes(project_id) WHERE deleted=0;
CREATE INDEX idx_decisions_project ON decisions(project_id)   WHERE deleted=0;
CREATE INDEX idx_folders_project   ON link_folders(project_id) WHERE deleted=0;
CREATE INDEX idx_links_folder      ON links(folder_id)        WHERE deleted=0;
```

V3 新增（3 个）：

```sql
CREATE INDEX idx_agent_tasks_status ON agent_tasks(status) WHERE deleted=0;  -- 调度轮询索引
CREATE INDEX idx_agent_tasks_todo   ON agent_tasks(todo_id) WHERE deleted=0;  -- 按待办查任务历史
CREATE INDEX idx_todos_agent        ON todos(assigned_agent_id) WHERE deleted=0;  -- 指派下拉/按 agent 查待办
```

V4 新增（1 个，C6）：

```sql
CREATE INDEX idx_folders_parent ON link_folders(parent_id) WHERE deleted=0;  -- 子文件夹查询/删除守卫计数
```

V5 新增（5 个，会话通道 S0）：

```sql
CREATE INDEX idx_sessions_agent      ON sessions(agent_id)          WHERE deleted=0;  -- 按 agent 查会话
CREATE INDEX idx_sessions_project    ON sessions(project_id)        WHERE deleted=0;  -- 项目视图过滤
CREATE INDEX idx_messages_session    ON messages(session_id, created_at) WHERE deleted=0;  -- 会话历史按序
CREATE INDEX idx_todos_session       ON todos(session_id)           WHERE deleted=0;  -- 反查「待办出自哪次会话」
CREATE INDEX idx_agent_tasks_session ON agent_tasks(session_id)     WHERE deleted=0;  -- 反查「会话派生过哪些任务」
```

V9 新增（5 个，Pi 恢复批次/收据）：

```sql
CREATE UNIQUE INDEX idx_tool_recovery_active_batch
  ON tool_recovery_batches(turn_id)
  WHERE state IN ('queued','claimed','delivered','continued');
CREATE INDEX idx_tool_recovery_batch_state
  ON tool_recovery_batches(state, updated_at);
CREATE INDEX idx_tool_recovery_turn  ON tool_recovery_receipts(session_id, turn_id, state);
CREATE INDEX idx_tool_recovery_batch ON tool_recovery_receipts(batch_id, state);
CREATE INDEX idx_tool_recovery_state ON tool_recovery_receipts(state, updated_at);
```
> `WHERE deleted=0` 把软删除行排除在索引外，与全部查询「`deleted=0` 前置」的约定一致。

V12 随手记转化唯一性（桌面和服务端共用）

```sql
CREATE UNIQUE INDEX idx_decisions_live_source ON decisions(source_note_id)
  WHERE deleted=0 AND source_note_id IS NOT NULL;
```

同一来源只允许一条未删除的决定，包含已决定和已放弃。普通无来源决定不受限制。迁移前先检查既有重复。若已有重复，保留每条原始决定和关联任务，建立同名同条件的普通索引与 `guard_decision_source_insert`、`guard_decision_source_update` 两个触发器，阻止新增、改来源或恢复时再产生重复。既有重复须人工核对，不自动删改。本人确认后仅主决定保留 `source_note_id`。若一端曾解除这个决定 ID 的来源引用，按本人明确选择补回。已有不同随手记引用时拒绝改指。其余决定解除这条唯一引用，保留来源类别和已有 `source_ref`，缺少说明时以原随手记 ID 补全。标题、背景、状态、结论、日期和派生任务均保留。沿用 V1 的决定投影与回执。旧 JSON 在新建的暂存库完成导入后按同一规则安装约束，避免替换掉已有决定。该版本不改变同步字段或协议版本。

---

## 4. 枚举域与取值

| 字段 | 取值 | 说明 |
|---|---|---|
| `boards.manual_progress` | `NULL` 或 `0..=100` | `NULL` = 自动（待办完成率）；否则手动优先 |
| `decisions.status` | `pending` / `decided` / `dropped` | 常量见 `domain/decisions.rs` |
| `decisions.source_kind`（V7） | `manual` / `note` / `review` / `gui` / `session` / `other` / `unknown` | 来源类别；DB 默认 `unknown`，GUI 新建缺省 `manual`，随手记转化 = `note`；显式非法值拒绝 |
| `todos.status`（V2） | `todo` / `doing` / `done` | 与 `done/done_at` 双写收敛，见 §2.12 |
| `report_sections.period_type` | `day` / `week` / `month` / `quarter` / `year` | 五种全部有效（`quarter|year` 自 P2 首项起启用，key 见 §8） |
| `report_sections.source` | `ai` / `human` | 写入时校验，其他值报错 |
| `agent_roster.kind`（V3） | `cli` / `http` / `mcp` | 本期仅 `cli` 有真实适配器；http/mcp 为 `agent-harness.md §5.3/5.4` 预留 |
| `agent_tasks.status`（V3/V8） | `queued` / `awaiting_approval` / `running` / `done` / `failed` / `timeout` / `cancelled` / `interrupted` | 八态状态机见 §10；`running` 唯一入口为 CAS 认领，等待审批时让出执行许可 |
| `pi_turns.status`（V8） | `queued` / `running` / `awaiting_approval` / `completed` / `aborted` / `error` / `interrupted` | 轮次终态；`settled` 是唯一正常终态，取消/重启/归档后迟到事件 CAS 拒绝 |
| `approval_requests.status`（V8） | `pending` / `approved` / `rejected` / `cancelled` / `superseded` | GUI 决议 CAS；重复决议/已失效给出明确结果 |
| `session_grants.scope`（V8） | `todos` / `decisions` / `reports` | 普通写入范围；删除/派发不可成为普通 scope |
| `tool_executions.status`（V8） | `running` / `awaiting_approval` / `succeeded` / `failed` / `uncertain` / `cancelled` | `uncertain` = 结果未知，需先核对，不自动重放 |
| `todos.done` / `milestones.done` / `boards.archived` / `projects.archived` / `*.deleted` | 整型 0 / 1 | Rust 侧映射为 `bool` |
| `link_folders.parent_id`（V4） | `NULL` 或父文件夹 id | 真嵌套 ≤3 层、不跨项目、父链不成环（`domain/links.rs::check_parent`） |
| `milestones.phase`（V6） | `NULL` / 空串 = 未分期；否则自由文本（如 `P2` / `2026 H2`） | **展示分组维度**（宏观里程碑视图按阶段分段），不进统计口径（§9 不变）；值 trim 后精确匹配（不做大小写 / 全半角归一化） |
| `sessions.status`（V5） | `active` / `archived` | 无「运行中」态——「等回复」体现在末条 assistant 消息的 pending（session-model.md §2） |
| `messages.role`（V5） | `user` / `assistant` / `system` | 首期仅用前两种 |
| `messages.status`（V5） | `NULL`（user/system 行）/ `pending` / `running` / `done` / `failed`（assistant 行） | 轮次四态；status 唯一写入点 = `domain/messages.rs` 收敛四函数（session-model.md §3） |
| `StreamEvent.kind` | `done_todo` / `note` / `milestone` / `decision` / `ai_report` / `ddl` | 全景事件流事件类型 |

---

## 5. 迁移机制

- **版本数组**：`MIGRATIONS: &[&str] = &[V1, V2, V3, V4, V5, V6, V7, V8, V9, V10, V11, V12, V13, V14, V15, V16]`（V2 于 2026-10-11 S1 落地；V3 于 2026-10-11 H0 落地；V4 于 2026-10-11 C6 落地；V5 于 2026-10-11 会话通道 S0 落地；V6 于 2026-10-15 宏观里程碑视图 S1 落地；V7 于 2026-10-21 决定来源 + done_at 规范化落地；V8 于 2026-10-21 Pi 宿主/审批/授权/变更序号落地），数组下标 + 1 = 版本号，用 `PRAGMA user_version` 记录当前版本。
- **V8 批次内容**（`const V8`）：5 张新表（`pi_turns` / `session_grants` / `approval_requests` / `tool_executions` / `change_revision`）+ 3 个 `ALTER TABLE agent_tasks ADD COLUMN`（`execution_session_id` / `approval_id` / `scopes_json`）+ 11 个显式索引（含同待办活动任务唯一约束）+ 旧通道退出回填（旧 agent 停用、旧未完成任务中断、旧未完成消息失败）+ 全部业务表 revision 触发器。无 V1–V7 原文修改。
- **执行**（`migrate::run`）：逐版本比较 `user_version`，低于版本号的迁移在事务内 `execute_batch` 并更新 `user_version`；幂等（重复执行不报错，有单测 `migrate_idempotent`）。
- **V2 批次内容**（`const V2`，只含增量 DDL，V1 原文不改）：3 张新表（§2.9–2.11）+ 3 个 `ALTER TABLE ADD COLUMN` + `status` 回填 + 6 个部分索引（§3）。
- **V3 批次内容**（`const V3`，只含增量 DDL）：2 张新表（§2.13–2.14，`agent_roster` / `agent_tasks`）+ 1 个 `ALTER TABLE ADD COLUMN`（`todos.assigned_agent_id`）+ 3 个部分索引（§3）。无回填（新列默认 NULL 即旧行为）。
- **V4 批次内容**（`const V4`，只含增量 DDL，C6 链接区改「项目相关」）：1 个 `ALTER TABLE ADD COLUMN`（`link_folders.parent_id`，自引用可空）+ 1 个部分索引（`idx_folders_parent`，§2.16/§3）。无回填（旧行 `parent_id NULL` = 顶层）。**占用说明**：会话功能的 V4 设计编号已顺延 V5（见 v4-plan.md / session-model.md 更注）。
- **V5 批次内容**（`const V5`，只含增量 DDL，会话通道 S0）：2 张新表（`sessions` / `messages`，§2.17，字段级 DDL 见 session-model.md §2–§3）+ 2 个 `ALTER TABLE ADD COLUMN`（`todos.session_id` / `agent_tasks.session_id`，均可空 REFERENCES sessions(id)）+ 5 个部分索引（§3）。无回填（新列默认 NULL 即旧行为）。
- **V6 批次内容**（`const V6`，只含增量 DDL，宏观里程碑视图 S1）：1 个 `ALTER TABLE ADD COLUMN`（`milestones.phase`，可空；§2.2 / §2.18）。**无索引、无回填**（既有行 `phase NULL` = 未分期，旧行为不变）。
- **V7 批次内容**（`const V7` + 同事务 Rust 步骤，决定来源 + `done_at` 规范化，§2.19）：2 个 `ALTER TABLE ADD COLUMN`（`decisions.source_kind` NOT NULL DEFAULT `unknown`、`source_ref` 可空）+ 2 类回填（`source_note_id` 确证 → `note`/`source_ref`；无歧义 `done_at` 规范化，无法解析者原值保留 + `settings['migration.v7_report']` 留痕）。**无新表、无新索引**。
- **V1 → V7 升级路径**：老库启动时 `run()` 自动补跑全部待执行迁移（V1 库一路升到 V7）。单测 `v1_to_v2_upgrade` 断言 V1→最新版的 status 回填与新增结构；`v2_to_v3_upgrade` 断言 V2→V3：版本号 2→最新、`agent_roster`/`agent_tasks` 存在且为空、旧行 `assigned_agent_id IS NULL`、3 个新索引均含 `WHERE deleted=0`、二次 `run` 幂等；`v3_to_v4_upgrade` 断言 V3→V4：版本号 3→最新、旧行 `parent_id IS NULL`、新索引含 `WHERE deleted=0`、二次 `run` 幂等；`v4_to_v5_upgrade` 断言 V4→V5：版本号 4→最新、两表存在且为空、旧行 `session_id IS NULL`、5 个新索引均含 `WHERE deleted=0`、二次 `run` 幂等；`v5_to_v6_upgrade` 断言 V5→V6：版本号 5→最新、既有里程碑行 `phase IS NULL` 且 `target_date` / `done` / `done_date` 不变、索引数仍 23（无新增）、二次 `run` 幂等；`v6_to_v7_upgrade` 断言 V6→V7：来源列默认/回填、`done_at` 无歧义值规范化、不可解析值原样保留并在 `migration.v7_report` 留痕、二次 `run` 幂等。
- **新增 Vn 的步骤**：
  1. 在 `migrate.rs` 追加 `const Vn: &str = r#" ... "#;`
  2. `MIGRATIONS` 改为 `&[V1, V2, …, Vn]`
  3. Vn 只写**增量 DDL**（`ALTER TABLE` / `CREATE TABLE` / `CREATE INDEX`），不要修改 V1/V2 原文
  4. 老库启动时 `run()` 会自动补跑 Vn
  5. 需数据归一化 / 复杂回填时，可在 `run()` 内**同一事务**追加 Rust 步骤（V7 `normalize_historical_done_at` 先例）；失败整体回滚、`user_version` 不前进，禁止先改数据后补版本号
- 无回滚（down）迁移；如需回退依赖备份（Markdown 导出即最后防线）。

---

## 6. 全局约定

1. **主键**：全表 `id TEXT PRIMARY KEY`，值 = UUID v4（`db::new_id()`）。
2. **软删除**：全表 `deleted INTEGER NOT NULL DEFAULT 0`；删除 = `UPDATE ... SET deleted=1`，不物理删除。
3. **时间戳**：全表带 `created_at` / `updated_at`（`YYYY-MM-DD HH:MM:SS`），每次写更新 `updated_at`。
4. **外键**：`PRAGMA foreign_keys=ON`；`todos.board_id` / `milestone_id`、`milestones.board_id`、`quick_notes.board_id`、`decisions.board_id` / `source_note_id` 均为外键；V2 起 `todos.project_id → projects(id)`、`link_folders.project_id → projects(id)`、`links.folder_id → link_folders(id)` 亦为外键；V3 起 `todos.assigned_agent_id → agent_roster(id)`、`agent_tasks.todo_id → todos(id)`（可空）、`agent_tasks.agent_id → agent_roster(id)` 亦为外键；V4 起 `link_folders.parent_id → link_folders(id)`（可空，自引用）亦为外键；V5 起 `sessions.agent_id → agent_roster(id)`、`sessions.project_id → projects(id)`（可空）、`sessions.todo_id → todos(id)`（可空）、`messages.session_id → sessions(id)`、`todos.session_id → sessions(id)`（可空，V5 ALTER）、`agent_tasks.session_id → sessions(id)`（可空，V5 ALTER）亦为外键。
5. **backlog**：`todos.start_date IS NULL`（不另建表）；排期 = `UPDATE start_date`；退回 backlog = `start_date = NULL`。
6. **同步版本**　跨机顺序按服务端序号，日期用于业务显示，UUID 保留身份，软删除保留删除状态。
7. **查询纪律**：所有查询带 `WHERE deleted=0`；写入一律参数绑定（无字符串拼接注入面）。

---

## 7. 共享与桌面数据结构

> 共享模型和桌面兼容模型分别定义在两个包的 `domain/model.rs`。另列的 `WorkFocus` 是 `workbench-core/src/domain/todos/focus.rs` 的查询结果。
> 输入型结构（`NewTodo` / `NewDecision` / `NewMilestone` / `NewAgent` 等）在各 domain 模块内，不在此列。
> MCP 专有返回结构（`AgentSummary` / `CancelTaskResult`）定义在 `mcp/mod.rs`——有意不进 model.rs：
> 它们是接口面的收敛形态（config_json 不下发），不是领域线格式。

| DTO | 用途 | 关键字段 |
|---|---|---|
| `Board` | 板块 | id, name, color, sort_order, manual_progress, archived, created_at, updated_at |
| `BoardWithProgress` | 板块 + 实时进度 | `#[serde(flatten)] Board` + `pct: i64` + `manual: bool` |
| `Todo` | 待办 | id, board_id, milestone_id, project_id, title, note, start_date, due_date, done, done_at, status, assigned_agent_id（V3，`#[serde(default)]`）, session_id（V5 S7 析出指针，`#[serde(default)]`）, sort_order, … |
| `TodoPatch` | 待办局部更新 | `title`、`note` 为 `Option<String>`，`board_id`、`milestone_id`、`project_id`、`start_date`、`due_date` 为 `Option<Option<String>>`，另有 `sort_order` 和本次改期确认位 `allow_after_due: Option<bool>`。JSON 省略这五个可空字段或传 `null` 时保留当前值，传 `""` 时清除。桌面 `update_todo` 必须另传 `expected: Todo`，MCP 同名工具允许省略。传入快照时在写事务内逐字段比对，冲突时拒绝写入。快照不入库。 |
| `TodoPage` | 待办分页返回（GUI 新命令 `list_todos_page`） | `items: Vec<Todo>` + `truncated: bool`（口径同 `list_todos_range`：仅关键词面截断 200） |
| `DecisionPage` | 待决定分页返回（GUI 新命令 `list_decisions_page`） | `items: Vec<Decision>` + `truncated: bool`（口径同 `decisions::list` 关键词面） |
| `BoardOpenCount` | 板块未完成计数（GUI 新命令 `list_board_open_counts`） | `board_id: String` + `count: i64`（全部未删除板块含归档；status ∈ todo/doing，排期 + backlog，排除 done/deleted） |
| `NotePage` | 桌面随手记分页输入 | `limit` 和可空的 `cursor`，游标取上一页末项的 `date, created_at, id`，仅用于查询。 |
| `QuickNote` | 随手记 | id, date, board_id, project_id, content, … |
| `WorkFocus` | 全景及日历只读投影 | `date`、`through` 首尾含当日，`scheduled` 首日开工优先，无开工日时用截止日，`deadlines` 为未完成且窗口内截止的任务，可额外包含逾期。`doing` 按 `updated_at` 降序，`recent_done` 按实际完成时间取最后一项。各组以 `Todo.id` 定位，可交叉，均排除归档项目。详见 `domain/todos/focus.rs`。不改表或 A 层。 |
| `Decision` | 待决定项 | id, board_id, project_id, title, context, status, resolution, source_note_id, source_kind, source_ref, created_date, decided_date, created_at, updated_at。V16 增加 followup_revision、可选 hold（reason、owner、trigger）和 followup（kind、state 及可选 todo_id、todo_title、todo_status、action_unchanged、rule_ref、version、activation_evidence、evidence），见 §2.26。落定响应 `decisions::ResolvedDecision` 保留这些顶层字段，只在派生未排期待办或精确重试该派生请求时附带 `spawned_todo_id`。 |
| `Project` | 项目（V2） | id, name, color, description, sort_order, archived, … |
| `LinkFolder` | 链接文件夹（V2，V4 起真嵌套） | id, project_id, parent_id（V4 可空 = 顶层，`#[serde(default)]`）, name, sort_order, … |
| `Link` | 链接（V2） | id, folder_id, title, url, note, sort_order, … |
| `Milestone` | 里程碑 | id, board_id, title, done, done_date, target_date, phase（V6，可空 = 未分期，`#[serde(default)]`）, sort_order, … |
| `ReportSection` | 报告 B 层一条 | id, period_type, period_key, content, source, … |
| `ReportA` | 报告 A 层（实时聚合） | period_type, period_key, range_from, range_to, todos_done, todos_total, completion_rate, notes_count, milestones_done, decisions_resolved, board_distribution, project_distribution, compare_prev |
| `Report` | 完整报告 | `layer_a: ReportA` + `layer_b: Vec<ReportSection>` |
| `DayBundle` | 某日全部信息 | date, todos, notes, report（MCP `get_day` / 前端日视图） |
| `DayEvents` | 全景单日事件组 | date, events: Vec\<StreamEvent\> |
| `StreamEvent` | 单个事件 | kind, board_id, text, meta, block |
| `PanoSummary` | 全景摘要 | boards, pending_decisions, today_done, today_total, today_ddl, today_notes |
| `PanoGantt` | 全景时间条（双模式） | from, to（42 天窗口 = D(-7) → D(+34)）；行选取 = 未完成项 `start_date`/`due_date` 落窗或跨度整窗覆盖（区间相交）、已完成项 `done_at` 落窗, groups: Vec\<PanoGanttGroup\> |
| `PanoGanttGroup` | 时间条板块分组 | board_id（None = 未分板块，殿后）, milestones, rows |
| `PanoGanttRow` | 时间条条目行 | id, title, start, due（单日退化后的跨度；出窗起止保留原值由前端裁剪）, ddl（原 due 非空 = 硬性截止）, done, done_date |
| `PanoGanttMilestone` | 时间条里程碑 | id, title, target, done |
| `PanoMacro` | 全景宏观里程碑（第三模式 `macro`） | from, to（默认 12 月窗口 = 本月首日 −2 月 → +9 月的月末）；lanes: Vec\<PanoMacroLane\>（方向 = 活跃板块序） |
| `PanoMacroLane` | 宏观视图方向泳道 | board_id（含 0 里程碑的泳道）, milestones: Vec\<PanoMacroMilestone\>（未定档最后，其余 `target_date` 升序） |
| `PanoMacroMilestone` | 宏观视图节点 | id, title, target（可空 = 未定档，落行尾槽）, done, done_date, state（`done` / `overdue` / `planned` / `undated`，后端单点判定）, phase（可空 = 未分期） |
| `Agent` | agent 名册（V3） | id, name, kind, card_json, config_json, enabled, sort_order, …（GUI 线格式；MCP 侧经 `AgentSummary` 收敛后下发） |
| `AgentPatch` | agent 局部更新（V3） | name/kind/config_json `Option<String>`；card_json `Option<Option<String>>`；enabled/sort_order |
| `AgentTask` | agent 任务信封（V3/V8） | id, todo_id, agent_id, prompt, status（八态）, attempt, run_log, result_text, error, idem_key, session_id（来源会话）, execution_session_id（执行会话，V8）, approval_id/scopes_json（V8）, queued_at/started_at/finished_at, … |
| `Session` | 会话（V5） | id, agent_id, title（首条消息截断 50 字生成）, project_id, todo_id, status（active/archived）, worktree_dir, branch, native_session_ref, summary, last_msg_at, archived_at, … |
| `Message` | 消息（V5） | id, session_id, role, content（assistant = 产出正文第二落点，64KB 尾部截断）, status, attempt, error, token_count, queued_at/started_at/finished_at, … |
| `PluginInfo` | 本机插件信息 | id（目录名）, name, version, title, entry, description, dir, has_extension（仅表示有声明，须另查批准状态）, error（非空 = 清单缺失/非法不可加载） |
| `PiRuntimeStatus` | Pi 运行时状态（V8） | available, configured, credential_configured, error?（绝不回传密钥） |
| `PiSessionSummary` | Pi 会话列表项（V8） | `#[serde(flatten)] Session` + runtime_kind, agent_name, writable, turn_status?, task_id?, task_status? |
| `PiMessage` | Pi 历史消息（V8） | id（原生 entry id / `queue:<turn>`）, role, content, created_at, turn_id?, state |
| `PiTurnInfo` | Pi 轮次状态（V8） | id, status, error? |
| `PiGrant` | 会话授权（V8） | scopes: String[]（todos/decisions/reports）, active |
| `PiApproval` | 审批卡（V8） | id, kind(tool/task), session_id, turn_id?, task_id?, project_id?, todo_id?, agent_id, agent_name, prompt?, tool_name?, arguments?, scopes, status, created_at |
| `PiExecutionRecovery` | 未恢复执行（V8） | id, turn_id, tool_name, status, error?, created_at |
| `PiHistory` | 历史详情（V8） | session: PiSessionSummary, messages, turns, grant, pending_approvals, unrecovered_executions: PiExecutionRecovery[] |
| `PiSendResult` | 发送/继续结果（V8） | turn_id, status |
| `PiTaskSnapshot` | 派发审批快照（V8，存 snapshot_json） | action, agent_id, agent_name, prompt, todo_id?, source_session_id?, project_id?, scopes |

> `PiApproval` 的 `project_id`/`todo_id` 仅 `kind=task` 时从不可变 `PiTaskSnapshot` 读取；`kind=tool` 不解析 task 快照，`arguments` 仍按原快照原样返回。字段缺省/旧任务为 `None`，坏 task 快照明确报错。

> 派发项目事实（V8）：显式 `project_id` 与关联待办项目冲突时拒绝，**不依赖** `source_session_id` 是否存在；待办无项目时显式值继承；非法项目沿用 `projects::get` 的既有错误。`PiTaskSnapshot.project_id` 与执行会话项目同源。

**`ReportA.completion_rate`**：`Option<i64>`，分母为 0 时为 `None`（前端显示「—」）。
**`ReportA.board_distribution`**：`Vec<(board_id, count)>`，`board_id` 为空串表示「未分板块」。
**`ReportA.project_distribution`**（V2）：`Vec<(project_id, count)>`，与 `board_distribution` **完全同口径**（`done_at ∈ 区间` 分组）；字段带 `#[serde(default)]`，V2 之前的 MCP 旧客户端收到缺字段 JSON 仍可反序列化。
**`ReportA.compare_prev`**：`Option<(前一期完成数, 前一期完成率)>`，日报为 `None`，周/月/季/年报有值。

---

## 8. 周期 key 与日期区间（`domain/period.rs`）

| 周期 | key 格式 | 示例 | 区间 |
|---|---|---|---|
| day | `YYYY-MM-DD` | `2026-10-10` | 当日 00:00:00 ~ 23:59:59 |
| week | `YYYY-Www`（ISO 8601，**周一起**） | `2026-W41` | 周一 00:00:00 ~ 周日 23:59:59 |
| month | `YYYY-MM` | `2026-10` | 1 日 00:00:00 ~ 月末 23:59:59 |
| quarter | `YYYY-Qn`（自然季，Q1 = 1/1–3/31） | `2026-Q4` | 季初 00:00:00 ~ 季末 23:59:59 |
| year | `YYYY` | `2026` | 1/1 00:00:00 ~ 12/31 23:59:59（含闰年 2/29） |

- `valid_period_type` 接受全部五种 `day|week|month|quarter|year`；其余报错（`period_range` / `period_date_range` / `key_of` / `prev_key` / 聚合 / B 层写入同源校验）。
- ISO 周按「周四定年」：如 `2025-12-29`（周一）属 `2026-W01`；`2027-01-01` 与 `2026-12-31` 同属 `2026-W53`。
- `prev_key`：周 = 上周；月 = 上月；季 = 上一季（`2026-Q1` → `2025-Q4`）；年 = 上一年；**日报不支持环比**（返回 `None`）。

关键函数：`parse_date` / `period_range`（时间戳闭区间）/ `period_date_range`（NaiveDate 闭区间）/ `key_of` / `prev_key`。

---

## 9. A 层统计口径（`domain/report.rs::aggregate`，勿在别处复制）

> **本节是全库统计口径的唯一权威**；前端、MCP、Markdown 导出三方都调用 `aggregate()`，统计逻辑只有一份。

设周期区间为 `[from, to]`（日期），完成时间戳区间为 `[from 00:00:00, to 23:59:59]`：

| 指标 | 口径 |
|---|---|
| `todos_done`（完成数） | `done=1 AND done_at ∈ [from_ts, to_ts]`——**所有周期统一按 done_at**，与事件流同口径 |
| `todos_total`（分母） | `start_date ∈ [from, to]` **OR** `due_date ∈ [from, to]` **OR** `done_at ∈ [from_ts, to_ts]` |
| `completion_rate` | `todos_done * 100 / todos_total`；分母 0 → `None` |
| `notes_count` | `quick_notes.date ∈ [from, to]` |
| `milestones_done` | `done=1 AND done_date ∈ [from, to]` |
| `decisions_resolved` | `status != 'pending' AND decided_date ∈ [from, to]` |
| `board_distribution` | `done_at ∈ 区间` 的完成项按 `board_id` 分组计数（降序） |
| `project_distribution`（V2） | `done_at ∈ 区间` 的完成项按 `project_id` 分组计数（降序）——与 board 版**完全同口径**，仅分组键不同；NULL 组同样以空串表示「无项目」 |
| `compare_prev` | 非日报周期：前一周期同口径的 `(todos_done, completion_rate)`，**递归仅一层** |

> **pano_summary（全景「今日一行」）口径**：
> `today_done` / `today_total` = `start_date = 今天` 的排期待办中已完成数 / 总数——**按排期日**，
> 非 A 层的 `done_at` 口径。语义是「今日排期的完成情况」，与事件流 / A 层「今日真正做完」
> 并存；GUI 全景「今日一行」已加小字「按排期日统计」标注，本口径从此有文档锚点，防再次分裂。
> **「今日一行」仍保持本口径**（`todos::list_by_date` = start_date 单口径；
> 同日修复的日视图口径见下条，两者有意并存，不要互相改齐）。
>
> **待决定**　`pano_summary.pending_decisions` 与 `list_decisions` 使用同一领域查询。传入 `project_id` 时只返回该项目。
> 全景始终查询全局，隐藏归档项目，再把待处理问题与近期截止任务放在「需要你处理」中。首屏最多展示两条，可以展开全部。
> 侧栏角标统计入口对应项目范围内的待决定，隐藏归档项目。全景、日历等全局页面从全部项目进入，项目、看板、灵感池和待决定沿用项目筛选。
> 独立待决定页按状态、板块和关键词进一步筛选。问题按提出日期、创建时间升序排列，已决定和已放弃组按创建时间从新到旧排列。
>
> **日视图 / 日历口径**：`day.js` / `calendar.js` 的某格 = `start_date = 当日`
> **或**（`start_date IS NULL` 时）`due_date = 当日`——对齐「接下来」（`todos::list_upcoming` 落窗取早者）
> 与全景时间条：start=NULL + due 落窗的待办从「接下来」点击跳转后有落点（不再查无此条），due-only
> 待办在日视图带「今日 DDL」徽标、日历格带 DDL 红标。`start_date` 非空时 `due_date` 不参与匹配
> （start 优先，同一待办不重复计入 due 日）；两日期皆空（真 backlog）不进任何日。实现唯一落点是
> `todos::list_for_day`；日视图 / `calendar.js` 画格 / MCP `get_day` / `workbench://calendar/{date}`
> resource 同一口径。**边界**：日历格只画可见 42 天网格，due-only 待办若 due 落在网格外（如 due 早于
> 本月网格首日）仍不可见——与排期待办同局限，不在本批。
>
> **done_at 写入纪律**（批 3，C2 / 开放问题 #10）：`complete_todo`（GUI 命令与 MCP 工具同参）支持
> 可选回填 `done_at`——`YYYY-MM-DD HH:MM:SS` 或 `YYYY-MM-DD`（补 `12:00:00`），**拒绝未来时刻**；
> 省略 = 当前时间。校验唯一一份在 `domain/todos.rs::parse_done_at`，写入仍收敛在 D7 白名单的
> `set_done` 函数体内（加可选 `at` 参数，不新增写入点）；A 层聚合口径不变（完成数仍按 `done_at` 归属周期）。

**为何如此设计**：
- 「完成数按 done_at」解决「昨天排期、今天完成」在日报与周/月/季/年报/事件流之间的**同屏数字矛盾**。
- 分母纳入 `done_at` 保证**完成数 ≤ 总数**，不会出现「完成 1 / 0」。
- 口径修改必须同步更新本文与产品文档 §4.4，并在 `report.rs` 头部注释同步。

### 9.1 查询范围

全景展示全部活动项目。列表页可以按项目筛选，工作区中的归档项目保留历史数据。外部客户端需要区分桌面上的可见记录和 MCP 返回的完整查询结果。

## 10. `agent_tasks` 状态机（旧版历史兼容）

日常版不会再创建、批准、派发或执行内置助理任务。旧记录留在原表中，供备份、历史核对和取消遗留请求使用。待办状态与旧指派独立，拖入「进行中」只改变待办进度。下列状态与流程用于解释旧数据。

八态：`queued | awaiting_approval | running | done | failed | timeout | cancelled | interrupted`（常量 `domain/agent_tasks.rs::STATUSES`）。
`awaiting_approval` 是派发请求等 GUI 审批；`cancelled` 是拒绝/取消；`interrupted` 是重启或轮次中断，不自动继续。
`idx_agent_tasks_one_active_per_todo` 保证同一待办最多一条 `awaiting_approval|queued|running` 任务
（跨进程原子约束；不是先查后写）。

### 10.1 历史 Pi 流转

```
MCP / Pi 工具请求（未明确确认）
        │ request_approval：建 execution_session_id + approval，不建轮次/不授权
        ▼
 awaiting_approval ── GUI reject/取消 ──→ cancelled
        │
        │ GUI approve（approval CAS）
        │ 授予 execution_session scopes + enqueue task turn
        ▼
      queued ── claim（CAS） ──→ running ── turn completed ──→ done
        │                         │
        │ cancel_task             ├─ turn aborted（会话/轮次取消，非 cancel_task）──→ cancelled
        ▼                         ├─ turn error/其他 ──→ failed
      failed                      └─ restart/轮次中断 ──→ interrupted
```

- 明确确认的 GUI 派发在同一事务完成 request + approve；MCP/Pi 没有批准入口。批准后
  `awaiting_approval → queued`，任务轮次才可被调度；批准重复请求是幂等的。
- 执行会话由 `execution_session_id` 单独标识；`session_id` 只是来源会话。批准时授予
  `scopes_json` 的普通写入范围，任务进入任意终态后撤销。
- `queued → running` 只能经 `agent_tasks::claim_next` / 调度 CAS；`running` 结果按轮次终态
  `completed→done`、`aborted→cancelled`、`error/其他→failed`、重启/超时中断→`interrupted`。
  终态写入全部是 CAS，迟到轮次事件不能覆盖已落库终态。
- `cancel_task`：`awaiting_approval→cancelled`；`queued/running→failed`；同一事务取消审批/
  执行、撤销任务授权，running 由 GUI scheduler owner 观察取消意图后 abort 实际 Node。
- 派发待审批、queued、running **都算活动任务**，同一 todo 最多一条；独立任务 `todo_id=NULL`
  不受该唯一索引约束。
- `run_log`：关键节点追加时间戳行；任务终态后截断保留首尾各 50 行 + 标记行。
- `idem_key` 仍是预留列；当前重复派发防呆以 `awaiting_approval|queued|running` 唯一索引为准。

> **历史 V3 说明**：旧的 poll/retry、`queued` 回队、旧 CLI/HTTP 取消与旧五态描述只保留在
> `agent-harness.md` 的历史段。

---

## 11. 完整备份格式与恢复 DTO

业务表沿用 V9，当前迁移版本为 V12。完整备份及全量 JSON 共用
`workbench-full-backup / format_version=1`，`kind=full|json`。包内 `tables`
包含全部业务行（包括软删除与旧会话），`database_base64` 是同一冻结快照的 SQLite 副本；
顶层 `app/schema_version/exported_at/tables` 保持旧 JSON 读取兼容。

- `manifest`：格式、kind、应用名、创建时间、schema、change revision、各表行数、各文件
  相对路径/类别/长度/SHA-256、管理根清单、数据库长度/哈希、总文件长度与警告。
- `files`：`category=pi|skills|plugins|archives`、相对 `path`、`length`、`sha256`、
  `data_base64`。`json` 仅覆盖数据库和 Pi 原生会话/队列；`full` 另含管理的 Skill、
  `.history`、插件和讨论存档。认证、密钥、日志缓存、外部文件和链接目标均不在包内。
- 原生会话按 Pi 名册与 `sessions.native_session_ref` 精确关联并读取完整 JSONL；
  旧 CLI/HTTP 的原生引用保留为旧历史，不当作 Pi 路径迁移。
- 校验包含格式/schema、数据库完整性与外键、数据库行与 JSON 行一致、文件哈希/长度、
  路径边界及原生索引关联。缺失或损坏明确失败，不静默跳过。

`BackupPreview` 返回 `path/package_sha256/format/format_version/kind/schema_version/`
`current_schema_version/created_at/table_counts/file_counts/total_file_bytes/roots/`
`warnings/missing_components/external_settings_paths/legacy/can_restore/requires_full_replace`。
`requires_full_replace` 指数据库整包替换；文件覆盖范围须结合 `kind/legacy` 展示，
不能把旧 DB 或 JSON 表述为覆盖全部管理文件。

`BackupCreated` 返回输出路径、包哈希、kind、schema、各表/文件计数与文件总长度。
`RestoreResult` 返回 `status/package_sha256/auto_backup_path/restored_tables/restored_files/`
`change_revision/warnings`。`BackupProgress` 为 `phase/message/current/total/cancellable`。

恢复使用预览所显示的路径与包哈希，先完整备份当前状态，再替换，失败回滚；恢复后撤权、
中断未完成工作，不自动续跑。旧 JSON/SQLite 仅恢复其已有内容并列出缺项。
恢复日志与回滚材料位于数据库旁，日志未妥善恢复或清理前普通连接拒绝访问；
启动先处理日志，旧 schema 迁移前留完整备份，再执行顺序迁移。

## 独立局域网团队服务数据库

团队服务使用管理员单独指定的 SQLite 文件，独立的 `application_id=0x5742544D`、`user_version=5` 和 WAL。初始化只接受空库或服务自身的版本。不接入个人库、个人同步、个人导出、报告或备份。论坛来源和应用编号首次绑定后不能通过切换环境来接管原有账号。每个库对应一个稳定的 `team_id`。操作契约见[团队接口](./team-api.md)及[资料与委托接口](./team-materials.md)。

| 表 | 字段与约定 |
| --- | --- |
| `team_meta` | 单行 id=1，team_id、forum_origin、client_id 为 TEXT，组名由环境提供 |
| `members` | id 为 TEXT 主键，forum_sub 为唯一 TEXT，name、username 为显示资料。同一论坛身份再次登录复用 id |
| `sessions` | token_hash 为 BLOB 主键，只保存不透明会话令牌的 SHA-256 摘要。member_id、grant_id 记录论坛授权归属。expires_at 以 INTEGER 最大值表示无固定期限，旧会话仍按原 UTC 秒数过期。索引覆盖到期清理。论坛密钥、授权码、校验串、访问令牌不入库 |
| `projects` | id、title、goal、stage、exit_criteria、stage_reason、owner_id、updated_at 为 TEXT，version 为 INTEGER。仅负责人可调整，最近阶段或条件变化的理由单独保留 |
| `tasks` | id、project_id、title、purpose、acceptance、assignment、status、blocked_reason、help_needed、progress、result、updated_at 为 TEXT，assignee_id、due_date 可空。V2 增加可空 TEXT `done_at` 及 `completed_by`（成员外键）。assignment 为 unassigned、assigned 或 claimed，status 为 todo、doing 或 done。version 为 INTEGER。按项目索引 |
| `team_boards` | V5 团队板块。id 为 TEXT 主键，project_id 引用项目。name 为 1 到 80 字，color 为 #RRGGBB，sort_order 为有符号 32 位整数。manual_progress 为 0 到 100 的整数或 NULL。version 从 1 递增，deleted 为 0 或 1，created_at 和 updated_at 为 UTC 时间。按项目和排序号建索引 |
| `phases` | V4 阶段。id 为 TEXT 主键，project_id 引用项目。title、goal、exit_criteria 为必填文本，start_date、end_date、due_date 为可空日期。version 为正整数，updated_at 为更新时间。按项目索引，由项目负责人维护 |
| `milestones` | V4 里程碑。id 为 TEXT 主键，project_id、owner_id 分别引用项目与成员，phase_id 可空且只能引用本项目阶段。title、acceptance 为必填文本，target_date 为可空目标日。result 为达成依据，done_at 为可空 UTC 时间。version 为正整数，updated_at 为更新时间。按项目索引 |
| `dependencies` | task_id、depends_on 为 TEXT 联合主键，同项目、无重复、无自依赖、无环。单独维护前置关系，不自动更改手工阻塞或进度 |
| `events` | seq 自增，id 唯一。project_id、可空 task_id、actor_id、actor_name、via、kind、summary、at 保存发生时的操作者和变更摘要。V3 的 via 支持 member 或 ai，可空 delegation_id 留在服务端。快照在获准范围内按 seq 倒序取最近 200 条 |
| `change_receipts` | member_id、request_id 为联合主键，payload_hash 为规范 JSON 的 SHA-256 摘要，response 为原成功回执 JSON。每次重试仍需核对当前身份、有效会话和论坛授权 |
| `delegations` | V3 新增。id 为 TEXT 主键，member_id、project_id、label、scopes_json、expires_at 记录本人授予的项目和范围，期限继承父会话，含无固定期限标记。V5 增加 `snapshot_version INTEGER NOT NULL DEFAULT 4 CHECK(snapshot_version IN (4,5))`，记录签发时的快照可见范围。token_hash 为唯一 BLOB，只保存委托令牌摘要。parent_hash 外键指向原 session 摘要，删除会话时置空。revoked 为显式撤销标志，实际失效还包括父会话失效及过期。按成员及父会话索引 |
| `agent_receipts` | delegation_id、request_id 联合主键，payload_hash、response 与成员回执同义。委托之间及与成员回执均不互通 |
| `materials` | id 为 TEXT 主键。project_id、可空 task_id、kind、author_id 为固定归属、类型和最初作者，version 为当前版本，按项目索引。kind 为 resource、decision、result、handoff、workflow 或 attachment |
| `material_versions` | material_id、version 联合主键。title、body、url、scenario、inputs、outputs、flagged、filename、size、sha256、可空 content BLOB、actor_id、actor_name、via、updated_at 保存每版资料与来源。附件最多 4 MiB，摘要为小写十六进制 SHA-256。快照仅含当前版本的文本、元数据和标记。按版本取回时先核查身份及内容摘要 |
| `task_text_sources` | V3 增补表，task_id、field 联合主键。field 为 progress 或 result，actor_id、actor_name、via 分别为当前文字的作者编号、姓名和来源渠道。仅在文字实际变化时改写，清空时删除对应来源。任务快照按字段返回 progress_by、progress_name、progress_via 及 result_by、result_name、result_via。早期隔离 V3 在打开时补建空表，不推断原文作者 |
| `decision_actions` | V3 增补表，id 为 TEXT 主键。project_id、project_title、project_version（提交前的项目版本）、material_id、material_version、actor_id、actor_name、at 和 V5 新增的 via（旧行为 member，受托操作为 ai）记录负责人将已公开的关键决定落实到哪一个项目。外键指向该资料的确切版本。可空 stage_json 保存阶段名、原条件、原理由、新条件、新理由及前后版本。tasks_json 只保存本次选中任务的编号、原名、当时负责人、原验收要求、新验收要求及前后版本。按项目建索引，关联原版标题回查。旧库打开时补建空表，无来源的旧调整不补造历史 |
| `workflow_uses` | id 为 TEXT 主键。project_id、task_id、material_id、material_version 和选用时的 actor_id、actor_name、via、at 留存实际选用版本及来源，外键指向该资料的具体版本，按项目索引。快照联查具体版本的标题 material_title，后续改名不追溯替换。outcome 初始为空，仅选用成员可补交一次，同时写入 outcome_via、outcome_actor_name 和 outcome_at，未交回时后三项为空 |

团队库 V1 到 V2 在运行前的同一事务内追加完成字段，旧版已完成条目没有可靠的完成时刻，不用更新时间冒充，保留空值。任务从其他状态转入 done 时由服务端记录 UTC 时间及操作者，后续改派、补成果均不改变完成时间。重新打开清空两项，再完成记录新的事实。客户端不能提交完成时刻和代签身份。个人回顾以本地日期归属，仅按任务稳定编号计当前完成一次，另列本人的团队工作。回退时停服，恢复升级前的完整团队副本再使用老程序。

V3 在同一升级事务内扩充事件来源，保留原事件顺序、编号和所有成员回执。tasks 新增可空 TEXT `completed_via`，有明确完成事实的 V2 记录补 member，V1 未知来源保留空值。新完成由服务记录 member 或 ai，重开同时清空时间、成员和渠道。服务器核对委托人身份后才可授予及撤销。委托只继承指定项目和显式操作，绑定签发时的论坛会话，重新登录不会恢复旧委托。授权密钥不进快照、事件或回执。不同账号及不同委托相同请求编号可独立使用。项目和资料的成员视图不包含服务内部授权标识。

V4 在同一事务中为每个旧项目保留一个当前阶段，沿用原阶段名、项目目标、进入条件及原更新时间。projects.current_phase_id 为可空 TEXT 外键，创建项目时同事务补齐。旧端更改当前阶段文字以及关键决定更改进入条件时同步更新该阶段及其版本。切换当前阶段保留其他阶段和任务。tasks 增加可空 TEXT planned_start、planned_end、milestone_id。里程碑引用须在同一项目，日期按日历日存储，只有两端都已知时要求起始不晚于结束。原 due_date 保留，缺失的计划起止日期不由截止或私人日期推断。私人缓存只为本人的团队任务带入公开日期和里程碑编号。

V5 在同一事务中增加团队板块、tasks.board_id（可空 TEXT 外键，旧任务为 NULL）和决定落实渠道。新关联仅接受同项目有效板块。软删不改变既有任务及其版本，历史归属可保留或显式更换。成员和 V5 新签发的委托按项目读取板块（含删除标志）、阶段和里程碑。项目完成率按全部任务、各有效板块按所属任务计算，完成数除以总数后四舍五入到整数百分比，空组为 0%。手动值只覆盖该板块的显示。批量创建共用一次事务、一个事件和一份含有序 task_ids 的回执，每项独立计数和更新。

同一事务内为缺少 `delegations.snapshot_version` 的库补列，包括早期 V5 开发库。原委托一律取 4，不读取排期和板块。成员在 V5 明确签发时，服务为新行写入 5，重启或另签委托都不改变旧行。管理动态、阶段理由和决定落实记录仅向持有 V5 `manage` 且委托人仍为该项目负责人的 AI 开放。负责人身份取自当前事务中的 `projects.owner_id`，不随委托保存。

项目、任务的版本从 1 开始，每次成功变更多 1。认领使用写事务核对版本、未完成和未分配条件。写入、事件与回执一同提交或一同回滚。项目、任务、成员及事件对外均使用不透明 UUID。时间为 UTC RFC3339，截止日采用 `YYYY-MM-DD`。成员、项目与待办通过外键在本库关联。数据库保存的资料均属于该团队，成员可见项目和任务，接口不回传论坛 sub、grant_id 或凭据摘要。

## 12. 权威性声明

- 本文件是**表结构、索引、迁移、DTO、周期 key、聚合口径**的唯一事实源。
- 产品文档 §6.2「数据模型草案」为**概念视图**，字段级细节以本文为准。
- 相关：命令 API [`commands-api.md`](./commands-api.md) · MCP 接口 [`mcp-api.md`](./mcp-api.md) · 架构 [`architecture.md`](./architecture.md) · agent harness 设计 `agent-harness.md`

桌面端用操作系统当前用户的凭据库保存团队服务来源、团队和成员编号、到期时间、会话代号及令牌。条目按本机个人工作区路径的摘要区分，服务名为 `WorkBench.Team.Device.v1`。身份不进个人数据库、同步、备份或前端存储。桌面侧操作只返回会话代号和非秘密元数据。

桌面在本机系统凭据库中另设 `WorkBench.Team.Delegation.v1`，按委托编号保存该委托的令牌、原服务、团队、成员、项目、到期时间和签发时的会话代号。会话代号对应的本机许可在 `WorkBench.Team.DelegationGate.v1`，记录成员、是否停用和索引页数，每页最多 20 个非秘密委托编号。本机退出时先停用，再清除本次会话的委托条目及索引。独立 `--team-mcp` 入口按委托编号取本人的 AI 委托，每次调用重查本机许可和远端有效性，不读取成员登录凭据、个人库或私稿。撤销时删除本机对应条目，在其他设备撤销则以服务核对为准。签发到达前连接中断可在本人授权列表查找并撤销，不能从服务补取原令牌。

## 本机团队私人记录

操作系统当前用户的本地数据目录下使用独立根 `WorkBench.Team.Private.v1`。第一级子目录为个人工作区数据库路径的 SHA-256 摘要，文件名为服务来源、团队编号、成员编号三元组的 SHA-256 摘要加 `.sqlite3`。这是本机独立 SQLite 文件，`application_id=0x57425054`、`user_version=1`，不属于团队服务或个人工作台的业务库。存储依赖操作系统用户目录的访问权限。访问令牌仍只在操作系统凭据库中。

目录、数据库和已存在的 SQLite 辅助文件不得经软链接或 Windows 重解析点重定向。常规定时刷新只更新变化的任务、归属和核实时间。桌面将联网快照、交付、重试与放弃请求串行处理，退出可以独立执行。旧账号的迟到响应不能恢复该账号的缓存访问。

| 表 | 字段及约定 |
| --- | --- |
| `local_view` | 单行 id=1。epoch 为当前已核实会话代号的摘要，as_of 为最近一次成功取得团队快照的 UTC RFC3339 时间。新会话在重新取得快照前不能读旧数据 |
| `personal_items` | project_id、task_id 联合主键。project_title、old_title 是本人负责时看到的名称。task_json 为仅本人负责的团队任务，waits_json 只保存尚未完成的前置标题。note、steps_json、可空的 local_date 为私人资料。version 从 0 开始，仅编辑私人资料时递增 |
| `personal_changes` | request_id 为主键。project_id、task_id、team_version、status、epoch 是原请求的目标、所见版本、目标状态和原会话摘要。state 为 pending、sent、conflict、confirmed 或 discarded。同一项目和任务只允许一个未确认操作，部分唯一索引覆盖前三种状态。最后两种只留在本机防止旧编号复用 |

每次成功联网核实身份及任务快照后，只保留现在归属本人的任务副本。改派后有私人安排或未确认请求的条目保留本人原先看到的名称，清空团队任务正文和前置信息。私人日期与共同截止日分开，私人步骤与团队任务状态分开。团队完成和重开的实际结果只由服务端快照提供。

断网时仅同一未过期的已核实会话可读缓存和编辑私人资料。客户端先持久化需要送达的操作，再按白名单组装公开请求。取回执与实际写入使用相同的请求编号及字段。联网同步只核对回执、版本和归属，不会自行重放。不同会话的待发工作在本人重新登录并核实后标为 `other_session`，不可沿用旧授权发送。私人资料不进入团队请求、个人同步、报告、导出、备份、插件或 AI 查询。
