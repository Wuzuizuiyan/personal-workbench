# Tauri Command API 参考

> status: active
> updated: 2026-12-31

## 1. 概览

主窗口注册 117 个命令，按职责分为 15 组。注册入口是 `src-tauri/src/lib.rs` 的 `generate_handler!`。
前端通过 `src-ui/js/api.js` 统一调用，返回字段见[数据模型 §7](./data-model.md#7-共享与桌面数据结构)。

- 业务入口包括 `commands.rs`、`commands/materials.rs`、`commands/reselect.rs` 和 `commands/workspace.rs`。
- 跨进程修订号由 `desktop.rs` 管理，Skill 审校和备份恢复分别见 `skill_commands.rs`、`backup_commands.rs`。
- 外部客户端使用[个人 MCP](./mcp-api.md) 的 49 个工具和 9 个资源模板。旧助理和会话命令已退役，折叠的签名仅供追溯。
- `scripts/static-check.mjs` D8 核对注册表、Rust 命令、前端封装和本文的现行签名。

### 调用与返回

- **分层**　业务命令负责取连接、调用领域层和转换错误。登录项由 `startup.rs` 处理，文件维护命令另校验主窗口。
- **返回类型**：成功 `Ok(T)`，失败 `Err(String)`（前端 toast 提示）。
- **AppState**：`{ db_path: PathBuf }`，由 `lib.rs` 在启动时 `.manage()` 注入；命令通过 `State<AppState>` 取用。
- **连接管理**　数据命令通过 `db::connect` 取得带访问保护的短连接，允许 GUI 与 `--mcp` 并发。恢复期间遵守维护门。
- **写后联动导出**　相关写命令提交后经 `refresh_reports` 调用 `export::markdown::refresh`。按变更类型确定受影响的日期或报告周期，同一批中的相同周期只写一次。单个文件失败会记入 `workbench.log`，不回滚业务数据，继续导出其余文件。[本机 MCP](./mcp-api.md) 共用这套规则。
- **命令名 ↔ 前端**：Tauri 命令名 `snake_case`，前端 `api.js` 暴露 `camelCase` 方法（一一对应，见 §5）。

---

## 2. 分组索引（15 组 / 117 个）

| 组 | 数量 | 命令 |
|---|---|---|
| 板块 | 9 | list_boards, list_boards_progress, list_board_open_counts, create_board, update_board, archive_board, delete_board, set_board_manual_progress, reorder_boards |
| 待办 | 16 | get_todo, list_todos_by_date, list_todos_for_day, list_calendar_todos, list_todos_range, list_todos_page, create_todo, update_todo, set_todo_status, reorder_todos, delete_todo, restore_todo, complete_todo, list_backlog, get_backlog_count, schedule_todo |
| 随手记 | 7 | list_calendar_note_dates, list_notes_by_date, add_quick_note, update_quick_note, delete_quick_note, restore_quick_note, search_notes |
| 待决定 | 6 | list_decisions, list_decisions_page, create_decision, note_to_decision, resolve_decision, drop_decision |
| 里程碑 | 6 | list_milestones, create_milestone, update_milestone, complete_milestone, delete_milestone, restore_milestone |
| 报告 | 4 | get_report, list_report_completions, append_report_section, get_day_bundle |
| 全景 | 6 | get_work_focus, get_event_stream, get_pano_summary, get_pano_gantt, get_pano_macro, get_upcoming |
| 导出 / 设置 / 团队 / 同步 / 完整备份 | 17 | workspace_team, workspace_sync, export_report, export_today, export_all_json, get_setting, get_migration_report, set_setting, get_export_dir, set_export_dir, backup_now, seed_demo, create_full_backup, preview_backup_file, restore_full_backup, backup_progress, cancel_backup_wait |
| 项目（V2） | 6 | list_projects, create_project, update_project, archive_project, delete_project, reorder_projects |
| 链接文件夹 / 链接（V2） | 12 | get_project_materials, list_link_folders, create_link_folder, update_link_folder, delete_link_folder, list_links, create_link, update_link, delete_link, restore_link, open_link, reselect_link_file |
| 本机插件和授权 | 9 | plugin_inventory, export_plugin_data, execute_plugin, plugin_settings, list_plugins, read_plugin_entry, inspect_plugin_extension, set_plugin_extension, open_plugins_dir |
| 跨进程同步及本人确认 | 2 | get_change_revision, review_mcp_action |
| Skill 修订闸门（V8） | 8 | skill_catalog, propose_skill_template, open_skills_dir, list_skill_proposals, preview_skill_revision, apply_skill_revision, recover_skill_transactions, ensure_skill_reference_proposal |
| 版本与更新 | 6 | get_update_status, set_update_auto_check, check_for_updates, download_desktop_update, download_plugin_update, install_plugin_update |
| [工作空间](#工作空间) | 3 | search_workspace, list_runs, read_run |

> 表内 117 个命令按职责各计一次。§3.15 汇总跨组查询接口，§3.18 解释 §3.8 的备份契约。旧版本分组编号保留，便于查阅历史链接。
> 「联动导出」列 ✅ 表示该操作可在提交后触发报告刷新，具体日期与条件见各行。

---

## 3. 命令签名

### 3.1 板块（9）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_boards` | `include_archived: Option<bool>` | `Vec<Board>` | — | `api.listBoards` |
| `list_boards_progress` | — | `Vec<BoardWithProgress>` | — | `api.listBoardsProgress` |
| `create_board` | `name: String, color: String` | `Board` | — | `api.createBoard` |
| `update_board` | `id: String, name: Option<String>, color: Option<String>, expected: Board` | `Board` | — | `api.updateBoard` |
| `archive_board` | `id: String, archived: bool, expected: Board` | `Board` | — | `api.archiveBoard` |
| `delete_board` | `id: String, expected: Board` | `()` | — | `api.deleteBoard` |
| `set_board_manual_progress` | `id: String, pct: Option<i64>, expected: Board` | `Board` | — | `api.setBoardManualProgress` |
| `reorder_boards` | `ids: Vec<String>, expected: Vec<Board>` | `()` | — | `api.reorderBoards` |

> 已有板块的写命令必须带所见快照，事务内比对完整字段，包括同一秒内的改名、换色和进度。排序的 `expected` 取 `list_boards(true)` 返回的原序全表（含归档），`ids` 是目标顺序，不得重复、漏项或加入未知 ID。冲突后重新读取再提交。
>
> 校验：名称非空、颜色 `#rrggbb`、`pct ∈ 0..=100`；删除时若板块下有待办/里程碑/随手记/待决定则拒绝（提示先归档）。`set_board_manual_progress(pct=None)` 恢复自动。

### 3.2 待办（13 个基础命令，其余见查询接口）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `get_todo` | `id: String` | `Todo` | — | `api.getTodo(id)` 按编号读取，排除软删除 |
| `list_todos_by_date` | `date: String` | `Vec<Todo>` | — | `api.listTodosByDate` |
| `list_todos_for_day` | `date: String` | `Vec<Todo>` | — | `api.listTodosForDay` |
| `list_todos_range` | `from, to: String, board_id: Option<String>, include_backlog: Option<bool>, project_id: Option<String>, keyword: Option<String>` | `Vec<Todo>` | — | `api.listTodosRange` |
| `create_todo` | `input: NewTodo, allow_after_due: Option<bool>` | `Todo` | ✅ 变更后 start/due/done_at + today（`todos::export_dates`） | `api.createTodo` |
| `update_todo` | `id: String, patch: TodoPatch, expected: Todo` | `Todo` | ✅ 变更前后 start/due/done_at + today（覆盖日、周、月、季、年）。须传最近读取的完整快照，事务内不匹配则拒绝 | `api.updateTodo` |
| `set_todo_status` | `id, status: String, expected: Todo` | `TodoTransition` | ✅ 实际变更时导出前后日期及今天 | `api.setTodoStatus(expected, status)` |
| `reorder_todos` | `status: String, board_id: Option<String>, order: Vec<TodoPosition>` | `()` | — | `api.reorderTodos` |
| `delete_todo` | `id: String, expected: Todo` | `()` | ✅ 删除前 start/due/done_at + today（after 无） | `api.deleteTodo` |
| `restore_todo` | `id: String` | `Todo` | ✅ 恢复后 start/due/done_at + today | `api.restoreTodo` |
| `complete_todo` | `id: String, done: bool, done_at: Option<String>, expected: Todo` | `TodoTransition` | ✅ 实际变更时导出前后日期及今天 | `api.completeTodo(expected, done, doneAt)` |
| `list_backlog` | `board_id: Option<String>, project_id: Option<String>` | `Vec<Todo>` | — | `api.listBacklog` |
| `schedule_todo` | `id: String, date: Option<String>, expected: Todo, allow_after_due: Option<bool>` | `Todo` | ✅ 变更前后 start/due/done_at + today | `api.scheduleTodo` |

> `NewTodo`（`workbench-core/src/domain/todos.rs`）= `{ title, board_id?, milestone_id?, project_id?, note?, start_date?, due_date? }`；`start_date` / `due_date` 只收规范 `YYYY-MM-DD`；`start_date` 缺省即进 backlog。
> `TodoTransition` 返回 `{ task: Todo, applied: bool }`。两种操作均须带上用户所见的完整快照。目标已达成时返回当前记录和 `applied=false`，不改完成时间，不提供撤销。若目标尚未达成且内容已变化，则拒绝写入并由界面重读。
> `set_todo_status` 负责看板移列和详情状态操作。复选框显式设定 `complete_todo` 的 `done`。两者在 `todos::transition` 内一次写入状态、完成位、完成时间及位次，由 D7 检查。
> 看板拖入「进行中」只改变普通待办状态和列内排序。即使存量待办还有 `assigned_agent_id`，也不会生成派发请求、执行任务或新审批。历史关联继续保留。
> `reorder_todos` 接受按新顺序排列的可见任务。`TodoPosition` 携带原来的 `id`、`board_id`、`project_id`、`sort_order`，不传标题和备注。后端在同一个写事务内核对每项的状态、归属和原位次，重复项、已删除项、越列、越板块或位置过期都会整批拒绝。只更新位次变化的行，隐藏项不参与。已完成列按完成时间展示，跨列走 `set_todo_status`。
>
> 桌面的编辑、排期和删除命令须附带用户看到的完整任务快照。事务内逐字段核对，任何差异都会拒绝并提示重新读取。写入成功后，导出使用本次事务取得的修改前后记录。MCP 保留原有参数兼容性。
> `restore_todo`、`restore_quick_note`、`restore_milestone`、`restore_link` 在同一写事务中恢复并检查所属项目、板块或目录。归档不影响撤销。上级已删除时提示核对归属，回滚恢复、修订号和待发标记，不自动恢复上级。未删除行原样返回。任务对旧里程碑的引用仍按历史规则处理。
> `complete_todo`：定向完成/取消，可选回填 `done_at`——先经 `db::normalize_timestamp` 无歧义归一（`YYYY-M-D`、`YYYY/M/D`、`YYYY.M.D`、`YYYY年M月D日`、`T` 分隔、省略秒等；日期简写补 12:00:00），**仅允许过去/当前时刻**（未来日期拒绝），首次完成且省略时取当前时间；`MM/DD/YYYY`、带时区、自然语言等歧义写法不猜、拒绝。校验唯一落在领域层 `todos::parse_done_at`，GUI 已完成待办的编辑对话框可改「完成时间」。A 层聚合口径不变（完成数仍按 `done_at` 归属周期）。
> 待办写操作的联动导出统一经 `todos::export_dates(before, after)`：只把可解析日期交给导出链；历史脏值只记 `workbench.log` 并跳过，不会短路今天或其他有效周期（生产联动已含季/年，见 `export::markdown` 测试）。
> `list_todos_range` / `list_backlog` 的 `project_id`（V2，S4）省略 = 全部，旧行为不变。
> `list_todos_by_date`：**start-only 排期口径**（`todos::list_by_date`，仅 `start_date = date`）——全景「今日一行」与「最近几天·已做」同源，见 `data-model.md` §9（2026-10-14 修正：此前本行误记为日视图口径，代码实态一直是 start-only；日视图口径由 `list_todos_for_day` 承担）。
> `list_todos_for_day`（全景首屏重构，2026-10-14）：日视图口径（`todos::list_for_day`）的显式对外读口——全景「最近几天」区块的 未做（往日）/ 要做（今天）消费；与 `list_todos_by_date` 并存不互改。
> 新建和排期的 `allow_after_due`、编辑的 `patch.allow_after_due` 默认关闭。日历、详情、看板共享确认框。开工日严格晚于截止日才需确认，取消不提交，确认后保留原截止日及逾期信息。已确认过的日期未动时可继续编辑其他字段。里程碑软删除后可保留原关联，不能新挂已删除目标。
>
> `schedule_todo(date=None)` = 退回 backlog。

### 3.3 随手记（7）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_calendar_note_dates` | `from, to: String, project_id: Option<String>` | `Vec<String>` | 可见日期闭区间内有随手记的日期，去重升序，不读取正文 | `api.listCalendarNoteDates` |
| `list_notes_by_date` | `date: String, project_id: Option<String>` | `Vec<QuickNote>` | — | `api.listNotesByDate` |
| `add_quick_note` | `date, content: String, board_id: Option<String>, project_id: Option<String>` | `QuickNote` | ✅ `[date]` | `api.addQuickNote` |
| `update_quick_note` | `id, content: String` | `QuickNote` | ✅ `[date]` | `api.updateQuickNote` |
| `delete_quick_note` | `id: String` | `()` | ✅ `[date]` | `api.deleteQuickNote` |
| `restore_quick_note` | `id: String` | `QuickNote` | ✅ `[date]` | `api.restoreQuickNote` |
| `search_notes` | `keyword?, board_id?, from?, to?, project_id?, note_id?: Option<String>, page?: NotePage` | `Vec<QuickNote>` | — | `api.searchNotes`，可按原记录 ID 与其他条件同时筛选，先过滤再限量 |

> `search_notes` 全部参数可选，按 `date DESC, created_at DESC, id DESC` 返回；关键词为 `content LIKE %kw%`（灵感池数据源）。
> 不传 `page` 兼容原数组接口（最多 500 条）。项目与灵感池传 `page: { limit, cursor }`，limit 为 1 到 100，首批 cursor 为 null。返回至多 limit + 1 条，额外一条仅判断还有下一页。续读传上一批最后一条**已显示**记录的 `{date, created_at, id}`，其余筛选不变。全局分页在数据库内排除归档项目，显式指定项目可查看该项目历史。
> 不分页时 `project_id`（V2，S4）省略 = 全部；**旧条目不回填**，`NULL` 即全局视图。
> `restore_quick_note`（批 3，C1）：软删除撤销，语义同 `restore_todo`。

### 3.4 待决定（6）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_decisions` | `status: Option<String>, project_id: Option<String>, keyword: Option<String>` | `Vec<Decision>` | — | `api.listDecisions` |
| `create_decision` | `input: NewDecision` | `Decision` | — | `api.createDecision` |
| `note_to_decision` | `note_id: String` | `Decision` | — | `api.noteToDecision` |
| `resolve_decision` | `id: String, resolution?: String, spawn_todo?: bool, todo_title?: String, followup?: FollowupInput, update?: FollowupUpdate` | `ResolvedDecision` | 仅落定时刷新 `[decided_date]` | `api.resolveDecision(id, resolution, spawnTodo = false, todoTitle = null, followup = null)` 和 `api.updateDecision(id, update)` |
| `drop_decision` | `id, reason: String` | `Decision` | ✅ `[decided_date]` | `api.dropDecision` |

> `NewDecision` = `{ title, context?, board_id?, project_id?, source_note_id?, source_kind?, source_ref? }`；新建即 `pending`。`project_id` 校验存在性；`note_to_decision` 继承随手记的板块与项目上下文。
> **V7 来源**：GUI `create_decision` 缺省 `source_kind='manual'`（MCP 省略 = `unknown`；带 `source_note_id` 的 domain 调用默认 `note`）；`source_kind` 只收 `manual|note|review|gui|session|other|unknown`，非法值校验拒绝；`source_ref` 为自由文本说明/指针，**只记录、不读取所指内容**。
> `resolve_decision` 只接受可信主窗口调用。落定时提供 `id`、`resolution` 和可选 `followup`。`record` 仅留结论，`current` 按 `todo_id` 关联本项目未完成工作，`task` 关联已有同项目行动或生成未排期任务，`rule` 记录 `rule_ref` 并待本人审校。仅做关联时不修改任务。
> 明确派生 `task` 须提供 `spawn_todo=true` 和新的 `todo_title`，去除首尾空白后限 1–200 字，须与原问题及同项目未完成任务标题不同。派生任务继承项目及板块，返回原决定及 `spawned_todo_id`。显式去向和原结论一致的精确重试可回读原结果。不同结论或请求不能覆盖已落定的记录。放弃只允许 pending，需非空理由。
> 「待决定」现为一级视图。关键词与状态、项目同时过滤，按 `title / context / resolution` 做字面子串搜索。关键词检索上限 200 条。数组接口 `list_decisions` 继续可用，需要精确截断提示时用 §3.15 的 `list_decisions_page`。外部 MCP 的 `list_decisions` 返回 `{ items, truncated, followup_supported: true }`。
> 旧调用省略 `followup` 时 GUI 默认只记录结论，MCP 默认生成待办，旧式派生未提供标题时沿用问题。新接口的 `followup` 参数和 `defer`、`resume`、`verify` 示例与 [MCP 决定去向](./mcp-api.md#决定去向与后续核实) 一致。

**登记已启用的规则** 仅主窗口可以传 `id` 与 `update: { op:"activate_rule", expected_revision, version, evidence }`。版本号、本人核对的启用来源和实际复验分别保存。登记后返回 `followup.version`、`activation_evidence` 与 `state:"applying"`。该操作不会批准、安装或更改规则文件。复验再传同一版本和实际结果，核对通过后返回 `evidence` 与 `state:"verified"`。如规则再次修订，另立新记录以保留原版本依据。

所有 `update` 均独立提交，`expected_revision` 使用刚读取的 `followup_revision`，不得同时传入落定或派生参数。更新本机核实信息不重新生成报告。V16 的本机保存、历史兼容与跨端变更失效规则见[数据模型 §2.26](./data-model.md#226-v16-决定的去向暂留与核实)。

### 3.5 里程碑（6）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_milestones` | `board_id: Option<String>` | `Vec<Milestone>` | — | `api.listMilestones` |
| `create_milestone` | `input: NewMilestone` | `Milestone` | — | `api.createMilestone` |
| `update_milestone` | `id, title: Option<String>, target_date: Option<Option<String>>, phase: Option<Option<String>>` | `Milestone` | — | `api.updateMilestone` |
| `complete_milestone` | `id: String, done: bool` | `Milestone` | ✅ `[done_date, 旧 done_date]` | `api.completeMilestone` |
| `delete_milestone` | `id: String` | `()` | ✅ 已达成时刷新原达成日 | `api.deleteMilestone` |
| `restore_milestone` | `id: String` | `Milestone` | ✅ 已达成时刷新恢复的达成日 | `api.restoreMilestone` |

> `NewMilestone` = `{ board_id, title, target_date?, phase? }`（`phase` = 阶段 / 期次自由文本，V6 增量列；trim 落库、空串 / 纯空白 = 未分期；见 [`data-model.md` §2.2/§2.18](./data-model.md)）。
> `update_milestone` 的 `phase`（V6 / D2 S1）：**省略 = 不改、空串 = 清除**（哨兵同 `target_date`）；写语义单点在 `domain/milestones.rs::update`，GUI 与 MCP 两侧同参（MCP 两工具扩参但不新增工具）。
> `restore_milestone`（批 3，C1）：软删除撤销。
> `complete_milestone` 联动导出口径（C2 收敛）：done=true 导出新达成日；done=false 清除 `done_date` 前先取旧值，**重导原达成日**（原达成日报告随取消刷新）——MCP 侧同口径。

### 3.6 报告（4）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_report_completions` | `period_type, period_key: String` | `Todo[]`（报告完成数对应的任务，按实际完成时间倒序） | — | `api.listReportCompletions` |
| `get_report` | `period_type, period_key: String` | `Report`（A 层 + B 层） | — | `api.getReport` |
| `append_report_section` | `period_type, period_key, content: String` | `ReportSection` | ✅ 全周期（day 走该日日/周/月/季/年链路；周/月/季/年按 `period_key` 直出） | `api.appendReportSection` |
| `get_day_bundle` | `date: String` | `DayBundle` | — | `api.getDayBundle` |

> `append_report_section` 写 B 层（`source="human"`），**只追加**；`period_type` 接受 `day|week|month|quarter|year`（`quarter|year` 自 P2 首项起启用，key = `YYYY-Qn` / `YYYY`）。
> 联动导出口径：**写任意周期 B 层都联动导出**——day 刷新该日链（现为日/周/月/季/年五文件）；周/月/季/年按 `period_key` 直接导出本周期文件（此前仅 day 联动，写周/月/季/年报不落盘）。与 MCP `write_report_section` 同做法（见 [`mcp-api.md` §3 约定 3](./mcp-api.md)）。
> `Report` 的 A 层由 `report::aggregate` 实时聚合，口径见 [`data-model.md §9`](./data-model.md#9-a-层统计口径domainreportrsaggregate勿在别处复制)（V2 起含 `project_distribution`，与板块分布同口径）。

### 3.7 全景（6）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `get_event_stream` | `days: Option<i64>`（默认 7，clamp 1–90） | `Vec<DayEvents>` | — | `api.getEventStream` |
| `get_work_focus` | `date: Option<String>, days: Option<i64>, include_overdue: Option<bool>, project_id: Option<String>` | `WorkFocus` | — | `api.getWorkFocus(date = null, days = 14, includeOverdue = true, projectId = null)` 读取排期、真实截止、在做和最近完成 |
| `get_pano_summary` | `project_id: Option<String>`（None = 全部；生效时「悬而未决」只含该项目） | `PanoSummary` | — | `api.getPanoSummary` |
| `get_pano_gantt` | `project_id: Option<String>`（None = 全部） | `PanoGantt` | — | `api.getPanoGantt` |
| `get_pano_macro` | —（无参；窗口策略内置：默认 12 月档 = 本月首日 −2 月 → +9 月的月末） | `PanoMacro` | — | `api.getPanoMacro` |
| `get_upcoming` | `days: Option<i64>`（默认 7，clamp 0–90） | `Vec<Todo>` | — | `api.getUpcoming` |

> 事件流 6 类：`done_todo / note / milestone / decision / ai_report / ddl`；「今日 DDL」口径 = `due_date=今天 且未完成`（与提醒调度同函数 `todos::list_due_on`）。
> `get_upcoming`（全景「接下来」区块）：明天到 `今天+days` 的未完成待办，命中 = `start_date` 或 `due_date` 落在 (今天, 今天+days]（backlog 两日期皆 NULL 自然排除）；排序 = 相关日期（落在区间内的那个，取早者）升序。
> `get_pano_gantt`（时间条模式，窗口固定 42 天 = D(-7) → D(+34)）：行 = 窗口内命中的未完成待办（`start_date` 或 `due_date` 落窗，或跨度与窗口相交——两端都出窗但 `start < D(-7)` 且 `due > D(+34)` 的跨窗在办项也成行）＋ 窗口内完成的待办（`done_at` 落窗）；跨度 = start → due（单侧缺失单日退化、两侧皆无回退完成日、倒挂交换），出窗起止保留原值由前端裁剪绘制；`ddl` 标记只认原 `due_date`（退化出的 due 不算硬性截止）；按板块分组（板块序、未分板块殿后），里程碑 = `target_date` 落窗内（含 done 态）；`project_id` 生效时只留该项目行，里程碑只随「有该项目行的板块」出现（里程碑本体无项目列）。故事流（`get_event_stream`）不消费项目过滤，口径不变。
> `get_pano_summary` 的 `pending_decisions`（悬而未决）与待决定列表 / 红点 / MCP `list_decisions` 同口径：同一 `decisions::list(Some("pending"), project_id)` 调用，`project_id` 生效时只含该项目（NULL 不出现）；排序 = pending 最陈旧在前（S3 统一）。

### 3.8 导出 / 设置 / 团队 / 同步 / 完整备份（17）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `export_report` | `period_type, period_key: String` | `String`（文件路径） | — | `api.exportReport` |
| `export_today` | — | `Vec<String>`（3 个路径） | — | `api.exportToday` |
| `export_all_json` | — | `String`（文件路径） | — | `api.exportAllJson` |
| `get_setting` | `key: String` | `Option<String>` | — | `api.getSetting` |
| `get_migration_report` | — | `{normalized:[{todo_id,raw,canonical}], normalized_count, issues:[{todo_id,raw}]}`；不存在 `{}` | — | `api.getMigrationReport` |
| `set_setting` | `key, value: String` | `()` | — | `api.setSetting` |
| `get_export_dir` | — | `String` | — | `api.getExportDir` |
| `set_export_dir` | `dir: String` | `()` | — | `api.setExportDir` |
| `workspace_team` | `request: object` | `object` | — | `api.workspaceTeam` |
| `workspace_sync` | `request: object` | `object` | — | `api.workspaceSync` |
| `backup_now` | — | `String`（备份文件完整路径） | — | `api.backupNow` |
| `create_full_backup` | `destination, kind?, operationId` | `BackupCreated` | — | `api.createFullBackup` |
| `preview_backup_file` | `path` | `BackupPreview` | — | `api.previewBackupFile` |
| `restore_full_backup` | `path, packageSha256, operationId` | `RestoreResult` | — | `api.restoreFullBackup` |
| `backup_progress` | `operationId` | `Option<BackupProgress>` | — | `api.backupProgress` |
| `cancel_backup_wait` | `operationId` | `()` | — | `api.cancelBackupWait` |
| `seed_demo` | — | `usize`（插入条数） | — | `api.seedDemo` |

> 任务变动后刷新当期及后继周、月、季、年报。只因环比受到影响时不补建文件。未能验证生成摘要或检测到手改时保留文件，显式导出返回提示。
>
> `export_report` 支持全部五种周期（季/年导出到 `reports/{quarterly,yearly}/`）；`export_today` 只导出今日「日报 + 周报 + 月报」三文件（手动今日导出，不等于写操作联动链）；**写操作联动链自 2026-10-21 起为日/周/月/季/年五文件**（`export_after_dates`，见 [`architecture.md`](./architecture.md)）。`set_export_dir` 空串报错；`seed_demo` 已注入过时报错。
> `get_migration_report`（2026-10-21）：GUI 只读 V7 迁移报告，普通用户可查看规范化明细与不可解析原值；不存在返回 `{}`；**不**借此开放 MCP settings 全读面。
> `set_setting` 将持久化偏好交给 `domain/settings.rs` 的 REGISTRY 校验。`ui.launch` 仅接受 `off`、`window`、`tray`，由 `startup.rs` 操作当前用户的工作台登录项。`get_setting` 对该项另可返回 `unavailable` 或 `conflict`。MCP 更改此项需本人在本机确认。
> `export_all_json`（兼容旧 GUI 返回 `String`）：可信 main 窗口校验后 `spawn_blocking` 调 `export_all_snapshot`，与完整备份共用一致快照/维护门，导出全部业务表（含软删除行）到 `{export_dir}/json/`；旧 `export_all(conn)` 只留测试/兼容，不再生产接线。
> `workspace_team` 只接受可信主窗口。通过 action 选择账号、团队快照、项目与工作变更、本机私人安排、资料交接或本人授权管理。登录前需核对 inspect 读取的 expected，身份凭据留在系统凭据库。登录后调用需带本次 epoch，操作与返回值见[团队接口](team-api.md)及[资料与委托](team-materials.md)。不经个人同步、插件或通用桌面代理转发。

> `workspace_sync` 限可信主窗口，阻塞操作在后台线程执行。request.action 可取 status、pair、preview、confirm、run、verify、pause、resume、conflicts、resolve、detach、sources、choose_primary。基本参数见[自托管说明](./self-hosting.md)。配对信息只在提交时传入，不记录到设置。预览的 details 请求只对主窗口返回具体差异及文件路径。conflicts 返回修改前、本机、远端和派生草稿。resolve 必须带最新核对 token，choice 可为 remote、local 或 merge，合并时 patch 仅接受指定文字字段。绑定状态下先检查服务器最新进度，草稿已变则拒绝。

- status 的 scope 为数据路径、空间和代次的摘要，needs_primary 表示本机有重复的随手记来源。conflicts 在同一读快照返回 scope 和 items。主窗口 resolve 回传 scope、token，只有提交合并时传入文字 patch。
- 主窗口的 pair 或 preview 如遇同源历史，先返回 sources 与 source_token。用 preview 带回 source_token 和 primary（随手记 ID 到主决定 ID 的映射）可查看选择后的差异，未写入。confirm 原样带回 primary、source_token 和新 preview 指纹。未在配对预览中时，sources 和 choose_primary 可凭同一份清单的令牌及 primary 单独核对本机。
- 详细预览的 candidates.decisions 与 candidates.todos 分别按 ID 提供设备侧和原始行。confirm 可带 actions（决定 ID 到任务 ID 的映射）。只记录已确认的关系。候选变化、跨项目、已关联或重复指向同一任务均拒绝，操作员命令行不能提交这些选择。
>
> `backup_now`（兼容旧 GUI 返回 `String`，已改 async）：可信 main 窗口校验后 `spawn_blocking` 调 `backup::create_backup(..., "full")`；默认输出 db 同级 `backups/<uuid>.json` 独立完整包，不覆盖 DB，不再走仅 SQLite 的 C7 滚动备份，也不在调用线程持维护 guard。
> 完整备份五命令：`create_full_backup / preview_backup_file / restore_full_backup / backup_progress / cancel_backup_wait`，均只接受可信 main 窗口；创建、预览与恢复在后台执行，进度及取消等待为短同步调用；`operationId` 是前端生成的非零安全整数，仅关联操作，不替代窗口身份校验。create 等维护空闲且可取消等待；预览最多 2 个并行；恢复只接受已显示且哈希相同的包，恢复前自动备份、失败回滚、恢复撤权且不自动续跑。自动滚动 DB 备份（仅 SQLite）保留既有开关，与完整备份不是同一 C7 链路；DTO/覆盖范围见 [`data-model.md §11`](./data-model.md#11-完整备份格式与恢复-dto)。

### 3.9 项目（V2，6）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_projects` | `include_archived: Option<bool>`（默认 false） | `Vec<Project>` | — | `api.listProjects` |
| `create_project` | `name, color: String, description: Option<String>` | `Project` | — | `api.createProject` |
| `update_project` | `id: String, expected: Project, name?, color?, description?: Option<String>` | `Project` | 原始快照必传，写锁内校验修改字段。`null` 保留最新值 | `api.updateProject` |
| `archive_project` | `id: String, archived: bool` | `Project` | — | `api.archiveProject` |
| `delete_project` | `id: String` | `()` | — | `api.deleteProject` |
| `reorder_projects` | `ids: Vec<String>` | `()` | — | `api.reorderProjects` |

> 校验：名称非空、颜色 `#rrggbb`；`description` 传空串清除。归档语义：项目下待办/灵感默认过滤隐藏，数据保留（前端过滤，后端只翻转 `archived`）。
> 删除 = 软删除，但项目下还有链接文件夹 / 待办 / 随手记 / 待决定时拒绝（提示先归档）。

### 3.10 项目资料（12 个命令）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `get_project_materials` | `project_id: Option<String>` | `ProjectMaterials { folders, links }` | — | `api.getProjectMaterials` |
| `list_link_folders` | `project_id: String` | `Vec<LinkFolder>`（含 `parent_id`，V4 起） | — | `api.listLinkFolders` |
| `create_link_folder` | `project_id, name: String, parent_id: Option<String>`（可空 = 顶层） | `LinkFolder` | — | `api.createLinkFolder` |
| `update_link_folder` | `id: String, name: Option<String>` | `LinkFolder` | — | `api.updateLinkFolder` |
| `delete_link_folder` | `id: String` | `()` | — | `api.deleteLinkFolder` |
| `list_links` | `folder_id: String` | `Vec<DesktopLink>` | — | `api.listLinks` |
| `create_link` | `folder_id, title, url: String, note: Option<String>` | `Link` | — | `api.createLink` |
| `update_link` | `id: String, expected: Link, title?, url?, note?: Option<String>` | `Link` | 原始快照必传，写锁内校验修改字段。`null` 保留最新值 | `api.updateLink` |
| `delete_link` | `id: String` | `()` | — | `api.deleteLink` |
| `restore_link` | `id: String` | `Link` | — | `api.restoreLink` |
| `reselect_link_file` | `id: String, expected_url: String, ticket: Option<String>, confirm: bool, delegate?: bool, revoke_grant?: String` | `null` 或选取、委托、保存结果 | — | `api.reselectLinkFile` |
| `open_link` | `id: String, expected_url?: String` | `()` | — | `api.openLink` |

只读文本路径可从可信主窗口调用 `reselect_link_file`。首次不带 ticket、confirm 为 false，仅弹出原生文件选择框。取消返回 null，选定返回 {ticket, url}。第二次传回同一链接 ID、原 URL 和一次性 ticket，取消时 confirm 为 false，确认时为 true。后端校验原地址、仅展示状态、归属、归档及目标可用性，通过后返回 {id, url}。命令不打开文件，之后仍走 `open_link`。普通 `update_link` 不能直接把只读文件路径换成另一个本机路径。

主窗口确认原生选择时传 `delegate=true` 只生成 10 分钟单次委托，返回 {id, expected_url, target_url, grant_id}，通过 `revoke_grant` 可撤销。个人 MCP 传来的申请若与委托完全相符，则在本机直接完成重选。无匹配时 `review_mcp_action` 生成绑定本次申请的预览和 ticket，须由主窗口确认后执行。申请不能转签委托。MCP 既不能传入 ticket，也拿不到 grant_id。

概览传空项目，返回所有有效项目（含归档）的顶层目录，链接数组为空。详情传项目 ID，在同一读快照内取该项目有效文件夹、链接和跨设备路径标识。按 `folder_id` 分组，不依赖数组下标对应。其他设备的本地路径会标为 `text_only`。实际打开时按当前 URL 重新核对。

桌面新建、修改和删除文件夹或链接时，六个写命令先在写事务里反查当前项目。项目已归档时拒绝操作，避免旧窗口提交到只读项目。归档不影响资料读取和 `restore_link` 撤销。核心层在写事务中再次校验，覆盖 MCP 的 create_link_folder 和 add_link。同步回放独立执行。

> 「链接文件夹」= 项目页左列「**项目相关**」区块的文件夹（C6 改名；V2 时是分组链接列表，**V4/C6 起真嵌套树**：`parent_id`，≤3 层、不跨项目、父链不成环——守卫在 `domain/links.rs::check_parent`）；链接优先，只存标题 + URL + 备注，不抓 favicon。
> 校验：URL 仅支持 `http/https/file`（≤2048 字符，scheme 白名单在 domain 层收口，`javascript:` 等永远拒绝），标题非空；文件夹下还有链接**或子文件夹**时拒绝删除文件夹。
> `restore_link`（批 3，C1）：软删除撤销，语义同 `restore_todo`。
> `DesktopLink` 是展开的 Link 字段加 `text_only: bool`。同步收到的 `file://` 路径仅显示文字。解绑后仍保留此限制。`open_link` 从库中核对最新 URL 和来源标记，拒绝打开外部设备的文件路径。其他链接由系统默认程序打开。本机文件 URI 打开失败时按裸路径尝试。MCP 发起打开时，主窗口展示当前目标，用户确认后再次核对 URL。

### 3.11 历史 · 旧助理和派发

> 本组 11 个命令均已取消。存量助理任务的查询和取消只保留在 [MCP 兼容接口](./mcp-api.md#7-历史助理记录4)。

<details>
<summary>展开 0.2.x 及更早版本的存档。旧命令不可调用。</summary>

> ### 3.11 Agent Harness（V3，H3，11）
>
> | 命令 | 参数 | 返回 | 联动导出 | 前端 |
> |---|---|---|---|---|
> | `list_agents` | — | `Vec<Agent>` | — | `api.listAgents` |
> | `create_agent` | `input: NewAgent` | `Agent` | — | `api.createAgent` |
> | `update_agent` | `id: String, patch: AgentPatch` | `Agent` | — | `api.updateAgent` |
> | `delete_agent` | `id: String` | `()` | — | `api.deleteAgent` |
> | `set_agent_enabled` | `id: String, enabled: bool` | `Agent` | — | `api.setAgentEnabled` |
> | `assign_todo_agent` | `todo_id: String, agent_id: Option<String>` | `Todo` | — | `api.assignTodoAgent` |
> | `dispatch_task` | `todo_id: String` | `AgentTask` | — | `api.dispatchTask` |
> | `dispatch_adhoc_task` | `agent_id: String, prompt: String` | `AgentTask` | — | `api.dispatchAdhocTask` |
> | `cancel_task` | `task_id: String` | `String`（结果文案） | — | `api.cancelTask` |
> | `list_agent_tasks` | `status: Option<String>, todo_id: Option<String>` | `Vec<AgentTask>` | — | `api.listAgentTasks` |
> | `get_agent_task` | `id: String` | `AgentTask`（含 run_log/result_text） | — | `api.getAgentTask` |
>
> > roster CRUD 复用领域层 `domain/agents.rs`（**V8 起新建只允许 `kind=pi`**；旧 cli/http/mcp 行停用留档、不可改 kind 嫁接、不可重新启用；config_json 必须是 JSON 对象）。删除 = 软删除，历史任务外键引用不断。
> > `assign_todo_agent(agent_id=None)` 清除指派；Some 校验 agent 存在、启用且为 Pi。`assigned_agent_id` 已补进 `Todo` DTO。
> > `dispatch_task`：旧命令保留兼容，但 **V8 起不再自动执行**——只创建 `awaiting_approval` 派发请求（prompt 快照 + 目标 agent + scope 空）。GUI 明确确认的单次批准走 `pi_dispatch_task(confirmed=true)`（§3.16）。
> > `dispatch_adhoc_task`：独立任务（`todo_id=NULL`）同样只创建待审批请求。
> > `cancel_task`：queued/running 标 failed，awaiting_approval 标 cancelled；`pi::cancel::cancel_task` 在单事务内同时收敛任务终态、轮次、审批、执行记录与授权；MCP 不启动 Node，实际 Node abort 由 GUI scheduler owner 观察 DB 意图执行。
> > `list_agent_tasks` status 扩为 `queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted`。
> > 看板三态联动：拖入「进行中」且已指派 → **只发待审批请求（不隐式批准）**；拖回「待办」 → 取消该待办活跃任务；`doing → done` 不动任务。Pi 执行由 `pi/scheduler.rs` 单许可调度器负责。
>

</details>

### 3.12 历史 · 旧会话窗口

> 0.3.0 不再创建 chat 窗口。现有工作数据和旧来源记录仍可保留。

<details>
<summary>展开 0.2.x 及更早版本的存档。旧命令不可调用。</summary>

> ### 3.12 会话（V5，S4–S7，6）
>
> | 命令 | 参数 | 返回 | 联动导出 | 前端 |
> |---|---|---|---|---|
> | `get_active_session` | `agent_id: String` | `Option<Session>`（无 active 会话 = None） | — | `api.getActiveSession` |
> | `send_chat_message` | `agent_id, content: String` | `SentTurn`（user 行 + assistant 占位轮次） | — | `api.sendChatMessage` |
> | `list_session_messages` | `session_id: String` | `Vec<Message>`（created_at 有序，含轮次 status） | — | `api.listSessionMessages` |
> | `list_session_todos` | `session_id: String` | `Vec<Todo>`（析出先后序，走 `idx_todos_session`） | — | `api.listSessionTodos` |
> | `archive_session` | `id: String` | `Session`（status=archived，summary 已生成） | ✅ 反哺联动 | `api.archiveSession` |
> | `toggle_chat_window` | — | `bool`（开合后的可见态） | — | `api.toggleChatWindow` |
>
> > 会话通道（chat）命令薄壳：领域实现 `domain/sessions.rs` / `domain/messages.rs`（V5 S1），调度认领执行在 `agents/scheduler.rs`（V5 S3）。MVP 单会话口径（v4-plan S4）：面板直接进所选 agent 的最近 active 会话（`get_active_session` = list 按 `last_msg_at DESC` 取首个 active），**不做多会话列表**；无会话则 `send_chat_message` 懒创建（title 由首条消息截断，50 字）。
> > `send_chat_message` = 同事务 INSERT user 行 + assistant 占位行（`status='pending'`）+ 更新 `sessions.last_msg_at`；回复由调度循环写入占位行（`finish_turn`，64KB 尾部截断在写入点统一执行），面板侧轮询 `list_session_messages` 渲染（项目无事件推送机制，轮询 2s；发送后立即刷一次）。assistant 行 `status`：pending/running 渲染「思考中」，failed 渲染 error 摘要。
> > 窗口本体见 `src-ui/chat.html`（第二窗口，无边框置顶，开合只走 show/hide 不销毁）。
> > `toggle_chat_window` 负责悬浮窗开合与首次定位（显示器工作区右下角）。Rust 返回开合后的可见态，向主窗发送 `chat:visibility` 布尔事件同步侧栏按钮。系统关闭会话窗时也会隐藏并发送 false。开合失败写入 workbench.log。
> > `archive_session`（V5 S5）：归档 = 只读收口 + **摘要生成**（`sessions.summary` = 消息正文首部 500 字符 + 会话 ID 指针；worktree 模式附 `分支:` / `worktree:` 头部约定行——机械截取非 agent 生成，与任务通道 `feed_summary` 同口径，见 session-model.md §7）+ **B 层反哺**（`report_sections(source='ai', period_type='day', period_key=触发日)` 只追加不覆盖，联动 `export_after_dates`；实现在 `agents/scheduler.rs::feed_session_summary`，失败只记 workbench.log 不阻断）。面板暂无归档按钮（GUI 入口后续加），本命令为归档动作的唯一入口；会话列表的归档不会自动清 worktree（S6 口径同任务）。
> > 析出命令面（V5 S7）：**写入不新增命令**——GUI 手动提升（面板消息 hover「转为待办」）复用既有 `create_todo`，`NewTodo.session_id` 携带来源会话；agent 经 MCP 自建走既有 `create_todo` 工具（来源由进程环境注入，经 `todos.session_id` 回填，见 session-model.md §8）。`list_session_todos` 为唯一新增命令 = 析出查询面（面板渲染「本会话已析出 N 条待办」）；析出后的派发沿用 `dispatch_task`（回填 `agent_tasks.session_id` → 沿用会话 worktree，S6 消费侧）。
>

</details>

### 3.13 插件页面和授权（9）

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `plugin_inventory` | — | `Value` | 本人查看本机插件数据目录 | `api.pluginInventory` |
| `export_plugin_data` | `plugin_id: String` | `Value` | 保存全版本资料 | `api.exportPluginData` |
| `execute_plugin` | `request: Value, write: bool` | `Value` | 主窗口交互组件，校验已批准的内容和操作 | `api.executePlugin` |
| `list_plugins` | — | `Vec<PluginInfo>` | — | `api.listPlugins` |
| `read_plugin_entry` | `id: String, expected?: String` | `String`（省略指纹只读静态页，传入已启用版本的指纹才可生成只读视图） | — | `api.readPluginEntry` |
| `inspect_plugin_extension` | `id: String` | `Preview`（说明、操作、权限、指纹、启用状态） | — | `api.inspectPluginExtension` |
| `plugin_settings` | `id: String, expected: String, revision: Option<String>, request: Value` | `Value` | 仅主窗口，读取或保存本机配置 | `api.pluginSettings` |
| `set_plugin_extension` | `id: String, expected: String, enabled: bool` | `()` | — | `api.setPluginExtension` |

> 插件 = `plugins 根目录/{id}/manifest.json` + 入口 HTML（清单 v1 字段：`name`/`title`/`entry` 必填，`version`/`description` 可选）。根目录默认 `文档/个人工作台/plugins`，settings 键 `plugins.dir` 可覆盖（相对路径按文档目录解析，与 `skills.dir` 同模式）。
> 主窗口核对权限与说明后，启用必须提交刚展示的内容指纹。停用仅撤销本机批准。标准 MCP 没有授权操作。见[插件扩展接口](./plugin-extensions.md)。
>
> `list_plugins`：目录扫描即索引（不建表）；清单缺失/非法的插件不丢出列表，以 `error` 字段带回原因（前端不进导航）。
> `read_plugin_entry`：`id` 必须命中本次扫描（不接受任意路径）；`entry` 拒绝绝对路径与 `..` 穿越，canonicalize 二次校验仍在插件目录内；内容 512KB 上限 + UTF-8 校验。仅本地文件，无远程加载。
> 渲染隔离在前端。入口 HTML 放入 `sandbox=""` iframe（srcdoc，不透明源），只显示声明式 HTML/CSS，禁用脚本和同源访问。插件内容接触不到宿主 DOM、`__TAURI__` 桥和宿主存储。
> 首启由 `lib.rs` setup 种子 hello-world demo 插件（源文件在仓库根 `plugins/hello-world/`，「补齐缺失、永不覆盖」语义）。

### 3.14 历史 · 模型凭据

> 0.3.0 不再注册模型密钥命令。现有凭据不迁移到新配置，也不经 MCP 公开。

<details>
<summary>展开 0.2.x 及更早版本的存档。旧命令不可调用。</summary>

> ### 3.14 API 密钥（BYOK S2，仅 GUI，3）
>
> | 命令 | 参数 | 返回 | 联动导出 | 前端 |
> |---|---|---|---|---|
> | `set_agent_api_key` | `agent_id, key: String` | `()` | — | `api.setAgentApiKey` |
> | `clear_agent_api_key` | `agent_id: String` | `()` | — | `api.clearAgentApiKey` |
> | `get_agent_api_key_status` | `agent_id: String` | `bool`（是否已配置） | — | `api.getAgentApiKeyStatus` |
>
> > **密钥只进 OS 凭据管理器**（Windows = 凭据管理器，经 keyring 4 的 `v1` 模式；实现在 `domain/secrets.rs`）。
> > 命名规范（唯一事实源 = `domain/secrets.rs` 模块头）：service `com.workbench.app`，account `<agent_id>:api_key`；
> > 库内只存引用串 `keyring:<agent_id>:api_key`（`config_json.api_key_ref`）——settings 表同样不放密钥
> > （会被 JSON 导出、滚动备份与 `--mcp` 进程读到）。取不到密钥即失败并写明缺哪个 account，不静默降级。
> > **写入/读取界面的纪律**：密钥值只经 `set_agent_api_key` 单向下行，**返回值永不含明文**——`get_agent_api_key_status`
> > 只回布尔，GUI 只显示「已配置 ✓」；密钥也不落日志、不进 `workbench.log`。
> > **仅 GUI，不进 MCP 面**：MCP 只有只读/事务面，写入密钥的能力不交给 AI（`agent-harness.md §9` 密钥外发面收敛）。
> > `set_agent_api_key` 写前校验 agent_id 存在于 roster（防打错 id 写出孤儿条目）、密钥非空；`clear_agent_api_key`
> > 幂等（未配置再清一次不报错）；三者均不联动导出。
>

</details>

### 3.15 GUI 契约（6）

> 以下命令已注册为正常 `pub fn`（不靠可见性绕检查）。
> 这 6 条不排他——旧 `list_todos_range` / `list_decisions` Vec 命令**保留**，行为不变。

| 命令 | 参数 | 返回 | 联动导出 | 前端 |
|---|---|---|---|---|
| `list_calendar_todos` | `from, to: String, project_id: Option<String>` | `Vec<Todo>` | — | api.listCalendarTodos |
| `get_backlog_count` | `project_id: Option<String>` | `i64` | — | api.getBacklogCount |
| `list_todos_page` | 与 `list_todos_range` 完全一致（`from, to, board_id?, include_backlog?, project_id?, keyword?`） | `{ items: Todo[], truncated: bool }` | — | api.listTodosPage |
| `list_decisions_page` | 与 `list_decisions` 完全一致（`status?, project_id?, keyword?`） | `{ items: Decision[], truncated: bool }` | — | api.listDecisionsPage |
| `open_plugins_dir` | — | `()` | — | api.openPluginsDir |
| `list_board_open_counts` | — | `Vec<{ board_id: String, count: i64 }>` | — | api.listBoardOpenCounts |

> 口径：`list_calendar_todos` = start 优先/start 空认 due 的窗口取数，排除 deleted、不拉全量 backlog，可选项目过滤；
> `get_backlog_count` 与 `list_backlog` 实际列表同源同条件（**含已完成**，不擅改既有口径）；
> `list_todos_page` / `list_decisions_page` 保住关键词面 200 条截断旗标；
> `open_plugins_dir` 只打开当前实际插件根（同源解析 + canonicalize 校验）；
> `list_board_open_counts` 覆盖**全部未删除板块（含归档）**，`status ∈ todo/doing` 且 `deleted=0`（含排期 + backlog、排除 done）。

### 3.16 外部修改同步与本人确认（2）

| 命令 | 参数 | 返回 | 前端 |
|---|---|---|---|
| `get_change_revision` | — | `i64` | `api.getChangeRevision()` |
| `review_mcp_action` | `request_id?, outcome?` | `Value` | `api.reviewMcpAction()` 仅限本机主窗口，读取待核对申请或登记处理状态。外部客户端没有此命令 |

主窗口按修订号检查外部 MCP 写入。取数时通过 `db::connect` 读取 `revision::current`，不启动模型进程。监听 `workbench:changed` 可提前触发检查。完整备份与恢复的维护门继续生效。

#### 历史 · Pi 受管宿主命令

> 以下 20 个 `pi_*` 命令全部退役。留存代码和会话数据不能用作新调用入口。

<details>
<summary>展开 0.2.x 及更早版本的存档。旧命令不可调用。</summary>

> ### 3.16 Pi 受管宿主（V8，2026-10-21，18）
>
> > 命令实现在 `src-tauri/src/pi/commands.rs`，全部 `#[tauri::command]` 正常注册。
> > **审批 / 授权 / 派发 / 凭据命令只在 Tauri 面注册**：外部 MCP 与 Pi 工具没有批准/授权入口。
> > 命令返回字段统一 `snake_case`；认证类命令不回传密钥原文。
>
> | 命令 | 参数 | 返回 | 说明 |
> |---|---|---|---|
> | `pi_runtime_status` | `agent_id: String` | `{available, configured, credential_configured, initializing, error?}` | 只读状态；不启动进程、不泄露密钥 |
> | `pi_set_credential` | `agent_id, api_key: String` | `()` | 仅 GUI；写入 agent 独立 auth-dir，经 Node 原子写 |
> | `pi_clear_credential` | `agent_id: String` | `()` | 幂等清除；后续轮次返回 `credential_required` |
> | `pi_list_sessions` | `agent_id?: String` | `PiSessionSummary[]`（Session flatten + runtime_kind/agent_name/writable/turn_status） | 含 active/archived 与停用旧 agent；最近活动稳定排序 |
> | `pi_create_session` | `agent_id, project_id?: String` | `PiSessionSummary` | 新建独立会话；不归档旧会话 |
> | `pi_get_history` | `session_id: String` | `PiHistory`（session/messages/turns/grant/pending_approvals/unrecovered_executions） | 离线 JSONL 完整分支 + 队列/stream 临时项 + 未恢复执行 DTO；不启动模型/不读凭据 |
> | `pi_send_message` | `session_id, text` | `{turn_id, status}` | 宿主分配轮次并入 FIFO；不同步等模型 |
> | `pi_cancel_turn` | `session_id, turn_id` | `PiTurnInfo` | 取消当前/排队轮次；终态 CAS，迟到事件拒绝 |
> | `pi_preview_recovery` | `session_id, turn_id` | `RecoveryPreview` | 仅 main 窗口；只读预览待恢复 call/证据/fingerprint，不启动模型 |
> | `pi_confirm_recovery` | `session_id, turn_id, preview_fingerprint, decisions: RecoveryDecision[]` | `RecoveryEnqueueResult` | 仅 main 窗口；短事务重新核对后只 enqueue 批次，不调用模型 |
> | `pi_resume_turn` | `session_id, turn_id` | `{turn_id, status}` | 手动继续 = **新轮次重发原输入**；不重放已成功写 |
> | `pi_grant_session` | `session_id, scopes: String[]` | `{scopes, active}` | 仅 `todos|decisions|reports`；重启保留 |
> | `pi_revoke_session` | `session_id` | `{scopes: [], active: false}` | 撤权后已排队/已批准调用再次校验 |
> | `pi_list_approvals` | `session_id?: String` | `PiApproval[]` | 仅 pending；参数/范围来自不可变快照 |
> | `pi_resolve_approval` | `id, approved: bool` | `PiApproval` | GUI only；CAS；重复/已撤销返回当前状态 |
> | `pi_dispatch_task` | `agent_id, prompt, todo_id?, scopes, project_id?, confirmed` | `AgentTask` | `confirmed=true` 单次批准；false 只建待审批请求；独立派发建议显式 project_id |
> | `pi_archive_session` | `session_id, stop_confirmed: bool` | `Session` | 有运行/排队时须确认；停止当前、取消排队、撤权、摘要一次 |
> | `pi_export_session` | `session_id` | `String`（路径） | 导出到 `export_dir/pi-sessions/`，保留消息稳定 id |
> | `pi_message_to_todo` | `session_id, message_id, title` | `Todo` | 项目继承、正文来源可核查、`todos.session_id` 回填 |
> | `pi_get_stream` | `window（注入）, session_id?: String` | `[{session_id,turn_id,content,updated_at}]` | 只读内存流式预览；未持久、不冒充原生原文 |
>
> > **分页方案**：`pi_get_history` 当前一次返回全部（离线 JSONL 读取，不再启动 Node）。
> > 后续前端若需流式分页，契约固定为 `pi_get_history(session_id, offset?, limit?)`，`offset` 为原生映射消息索引、
> > `limit ≤ 500`，响应追加 `total/offset/limit/has_more`；默认省略即取全，不改变现有返回字段。分页只切显示窗口，
> > 不改变「原生文件是正文权威」与导出/转待办的 id 绑定。
>
> > **维护门闩**：备份/恢复批次接入 `pi::maintenance::MaintenanceGuard`（内核文件锁 → 等运行中 idle → `BEGIN IMMEDIATE` 冻结 → 释放）；
> > 公共 GUI/MCP/Skill 写入口已在进入时调用 `ensure_writable`。
>

</details>

### 3.17 Skill 修订闸门（8）

| 命令 | 参数 | 返回 | 说明 |
|---|---|---|---|
| `skill_catalog` | — | SkillCatalog | 主窗口只读帮助和流程示例，不写入用户目录 |
| `propose_skill_template` | `name` | String | 主窗口仅可选择内置流程，返回待审任务 ID，同名文件或提案会阻止创建 |
| `open_skills_dir` | — | () | 主窗口打开本机 Skill 目录，不能指定路径 |
| `list_skill_proposals` | — | `SkillProposalSummary[]` | 未完成待办中的有效 note 提案 |
| `preview_skill_revision` | `todo_id` | `SkillProposalPreview` | 旧/新全文、diff、fingerprint、冲突；只读 |
| `apply_skill_revision` | `todo_id, fingerprint` | `SkillApplyOutcome` | **仅 main 窗口**；从库内 note 重读目标/内容，不信任前端路径 |
| `recover_skill_transactions` | — | `SkillRecoveryReport[]` | **仅 main 窗口**；恢复未完成 journal，幂等 |
| `ensure_skill_reference_proposal` | — | `ReferenceProposalOutcome` | **仅 main 窗口**；接口参考候选只生成待审 backlog |

> 写入命令从 Tauri 注入的 `WebviewWindow` 核对主窗口标签和本地来源。Skill 提案仍交给人审校和确认，外部 AI 不能直接写入 Skill 文件。
> Skill 写入仍经过维护门。该流程独立于已停用的模型会话审批流程。

---

### 3.18 完整备份/恢复契约（5）

权威实现：`src-tauri/src/backup_commands.rs`（命令薄壳）+ `src-tauri/src/backup.rs`（包快照/预览/恢复）+ `src-tauri/src/db/maintenance.rs`（维护门）。五个命令的表项见前方 §3.8；本节只固定契约，不重复命令行。

- **可信窗口**：`create_full_backup / preview_backup_file / restore_full_backup / backup_progress / cancel_backup_wait` 全部 `require_main_window`，普通 webview 不能调用。
- **异步边界**：备份/预览/恢复使用 `spawn_blocking`；`operationId` 为非零安全整数，只关联操作，不替代窗口身份校验；同一时刻只允许一个创建/恢复操作。
- **一致快照**：`create_full_backup` 等维护空闲、阻止新任务启动，可取消等待；预览最多 2 个并发且只读；恢复只接受已展示且哈希相同的包，恢复前自动备份现状，整包替换/失败回滚，恢复撤权且不自动续跑。
- **旧兼容**：`export_all_json` / `backup_now` 保留旧 `String` 返回，但已 async + 可信 main + `spawn_blocking`；`backup_now` 输出 DB 旁 `backups/<uuid>.json` 独立完整包。旧 C7 仅指启动滚动 SQLite 备份，不替代本组。
- **DTO/范围**：见 [`data-model.md §11`](./data-model.md#11-完整备份格式与恢复-dto)。


<a id="工作空间"></a>

### 3.19 工作空间（3）

| 命令 | 参数 | 返回 | 写后动作 | 前端入口 |
| --- | --- | --- | --- | --- |
| `search_workspace` | `query: Value, detail: bool` | `Value` | — | `api.searchWorkspace(query, detail)` |
| `list_runs` | `filter: runs::Filter` | `runs::Page` | — | `api.listRuns(filter)` |
| `read_run` | `query: runs::Read` | `runs::Record` | — | `api.readRun(query)` |

`commands/workspace.rs` 以 `list_runs(filter)` 显示项目和任务摘要，`read_run(query)` 显示原始承诺与执行历史，字段见[执行接口](./plugin-extensions.md#执行接口)。界面只读此投影，编辑任务不改写执行。

### 3.20 版本与更新（6）

以下异步命令仅供主窗口使用。表内为 Rust 参数名，前端传入 `pluginId` 和 `fileName`。

| 命令 | 参数 | 返回 | 写后动作 | 前端入口 |
| --- | --- | --- | --- | --- |
| `get_update_status` | 无 | `Status` | 本机读缓存和已启用插件 | `api.getUpdateStatus()` |
| `set_update_auto_check` | `enabled: bool` | `Status` | 保存本机自动检查开关 | `api.setUpdateAutoCheck(enabled)` |
| `check_for_updates` | 无 | `Status` | 忽略时间限制，更新缓存，发出 `workbench:updates` | `api.checkForUpdates()` |
| `download_desktop_update` | `version, file_name: String` | `Saved` | 校验后 Windows 启动安装器，Linux 打开目录并给出安装命令 | `api.downloadDesktopUpdate(version, fileName)` |
| `download_plugin_update` | `plugin_id, version, file_name: String` | `Saved` | 仅保存已校验的 ZIP | `api.downloadPluginUpdate(pluginId, version, fileName)` |
| `install_plugin_update` | `request: Value` | 更新核对单或回执 | 主窗口核对、安装、委托及撤销 | `api.installPluginUpdate(request)` |

`Status` 返回 `auto_check`、`last_checked_at`（Unix 秒，未检查为空）、`last_error`、`current_version`、`platform`、`source`、`enabled_plugins`（编号到版本的映射）、`desktop_update`（可为空）和 `plugin_updates`。检查请求失败时保留可用缓存，错误见 `last_error`。命令拒绝并发检查，存储失败直接报错。

候选含 `plugin_id`（桌面为空）、`current_version`、`version`、`notes`、`file_name`、`file_url`、`sums_url`。下载只回传所见版本、文件名和插件编号。后端重新读取并验证候选，不接受调用方提供的地址或保存位置。下载成功返回 `Saved { path, sha256, stage, message }`。仅保存为 `downloaded`，Windows 已启动安装器为 `installer_started`，Linux 需执行安装命令为 `manual_install`。应用重启后从 `current_version` 核对实际版本。

`Status.prepared_updates` 由本机临时目录实时读取，不从更新缓存或同步数据继承。安装命令的 `request` 内使用下划线参数名。传 `op:"prepare"` 及 `plugin_id, version, file_name` 取得配套清单、权限、摘要、`request_id` 和 `expected`。传 `op:"preview"` 和编号可查结果。本人确认后传同一编号和摘要，`op:"apply"` 直接更新并启用，`op:"grant"` 仅委托本机客户端执行一次，`op:"revoke"` 撤销。权限与恢复规则见[插件更新](./plugin-extensions.md#已启用插件的成套更新)。

## 4. AppState 与连接管理

```rust
pub struct AppState { pub db_path: PathBuf }
fn conn(state: &State<AppState>) -> Result<db::GuardedConnection, String> { db::connect(&state.db_path).map_err(|e| e.to_string()) }
```

- `lib.rs::run` 中 `.manage(AppState { db_path })` 注入；启动前先 `db::open_initialized` 完成迁移与种子。
- 普通数据请求使用短连接与统一 PRAGMA，完整恢复另有跨进程访问保护。

---

## 5. 前端 `api.js` 对应

`api.js` 是 `invoke` 的**唯一封装层**：`call(cmd, args)` 内 `try/catch`，失败 `U.toast('操作失败：' + msg)` 后重抛。命令名（snake_case）与方法名（camelCase）严格一一对应。

例：`createTodo: (input) => call('create_todo', { input })`——参数名需与 Rust 形参一致（Tauri 按名注入）。

> `api.js` 封装与 Rust 命令名必须由 `static-check` 校验；新增命令必须同步文档与前端封装。

---

## 6. 参数哨兵语义（空串 = 清除）

`update_todo` 的 `patch` 只包含修改字段。`task-panel.js` 另外传入本次核对过的完整 `expected`。以下规则适用于 `board_id`、`milestone_id`、`project_id`、`start_date`、`due_date`，参见[数据模型](./data-model.md)和 [MCP 调用约定](./mcp-api.md#3-调用约定)。

- JSON 省略字段或传 `null` 都会保留当前值。传空字符串 `""` 才会清除该字段，例如 `{"start_date":""}` 将任务退回未排期。
- Rust 内部直接构造 `TodoPatch` 时，`None` 表示省略，`Some(None)` 表示清除。`todos::apply_patch` 也会把 `Some(Some(""))` 归一化为清除。
- `schedule_todo` 是独立的桌面命令，`date=null` 表示取消排期。这个规则不适用于 `update_todo` 的局部更新。

---

## 7. 相关文档

- 数据模型与 DTO：[`data-model.md`](./data-model.md)
- MCP 接口（同域层、同 DTO）：[`mcp-api.md`](./mcp-api.md)
- 架构与数据流：[`architecture.md`](./architecture.md)
