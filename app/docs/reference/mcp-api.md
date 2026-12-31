# MCP Server 接口参考

> status: active
> updated: 2026-12-31

本文工具和资源属于个人工作台 `--mcp`。另有独立入口 `--team-mcp <委托编号>`，仅包含 team_snapshot、team_material 和 team_change 三项团队工具。它不载入个人资源和工具，也不能用个人插件权限代替委托。使用方式见[团队资料、工作流与 AI 委托](./team-materials.md)。

## 本机工作空间操作

`workspace_team` 仅接受工作台主窗口调用。`list_desktop_operations` 不列出这条命令，`desktop_query`、`desktop_action` 和本地扩展均不能借此取得成员会话、读团队快照或代成员写入。个人同步授权与团队授权分开，详见[团队接口](./team-api.md)。

个人 MCP 可以协助接入团队。先用 `list_desktop_operations` 确认当前连接支持以下两项操作。

- 调用 `desktop_query({"action":"team_connection"})` 查看本机登录。`status` 取 `signed_in`、`signed_out`、`expired` 或 `unavailable`。返回 `signed_in`、UTC 格式的 `expires_at` 和下一步提示 `next`，登录无固定期限时 `expires_at` 为 `null`，可通过 `status=signed_in` 区别于未登录或无法核实。查询不联网、不清理过期登录，`server_verified` 固定为 `false`。服务器是否接受登录须在团队页查看。
- 需要本人操作时，可用 `desktop_action({"action":"open_team","params":{"server":"https://team.example:9466"}})` 申请打开团队页。可省略 `server`，填写时限 HTTPS 根地址。每次申请都由本人在主窗口确认。`awaiting_user` 表示仍在等待，用 `desktop_query` 的 `review_status` 按 `request_id` 回查。`completed` 仅表示打开了页面。地址只预填未登录时的空白栏，保留现有输入和登录。

团队地址核对、论坛登录和按项目委托 AI 均由本人完成。项目授权后，使用「我的 AI 授权」提供的独立 `--team-mcp` 参数。个人 MCP 不接收团队令牌。

桌面端初始化的 `serverInfo` 以 `personal-workbench` 和工作台本身的版本识别连接。检查外部流程时，分别确认客户端可见的工具、已批准的扩展、本项目的规则和这项工作的执行编号。状态摘要优先列出可维护执行的扩展，最多列三份。完整授权清单使用 `list_plugin_extensions`。若旧连接看不到插件操作，先刷新工具清单或重连，再读取原任务。启用状态不能证明客户端实际执行过流程。

对于提供 `catalog`、`resume` 和 `check` 的工作流，先读本机已批准版本的说明。按原任务恢复，读取当前状态、授权阶段和最近操作。提问或实施前核对当前授权和交付关系。接手、重连和检查均无需再创建任务或执行。工作流中登记的外部分工由发起客户端核实，工作台本身不会启动其他模型。

独立扩展的写入回执、停用后读取、按版本导出与双向授权见[第 2 版插件契约](./plugin-extensions.md#第-2-版公开契约)。通过 `desktop_query` 查询资料、回执和审批状态，`desktop_action` 提交操作。工具清单由 `list_desktop_operations` 按宿主动态返回。

- `desktop_query` 的 `discover` 接受 `query`、`project_id`、`source`、`kind`、`capabilities_only`、`history`、`offset`、`limit` 与 `byte_budget`。先查名称、用途与关键词，未命中再查获准读取的正文。设置 `history=true` 可专查正文。默认 6 项、结果对象 4096 UTF-8 字节，上限 32 项和 32768 字节，下限 1 项和 2048 字节。按 `truncated` 和 `next_offset` 续读。预算只计算紧凑结果，不含 MCP 外层。
- `describe_object` 需要 `object {source,kind,id}`，可传 `project_id`，关联用 `offset` 和 `limit` 翻页。返回 `item`、环境状态、声明权限、依赖、近期执行和关联。原生 `workbench` 支持 project、board、todo、note、decision、folder、link、milestone、report、run。宿主以 `mcp` 来源和 `action` 类型索引当前版本公布的工具，以 `plugin/插件编号` 索引已批准的操作。输入输出字段由工具声明提取，完整类型和必填要求以 `tools/list` 为准。其他来源可自定义类型。原生内容仅返回摘要。根据原编号取正文，查全部执行走 `list_runs`。无法定位标为 `missing_or_out_of_scope`，不探测外部位置。
- `desktop_action` 的 `register_object` 用稳定身份维护外部记录。参数与约束见[对象与能力](./plugin-extensions.md#对象与能力)。工作台不会根据外部声明运行程序。

用 `list_desktop_operations` 核对当前版本的操作和必填项。通过 `desktop_query` 查询 `list_runs`、`read_run`，通过 `desktop_action` 提交 `start_run`、`append_run`。参数见[执行接口](./plugin-extensions.md#执行接口)。桌面 MCP 直接提交的记录归 `client`，插件提交的记录归 `plugin/插件标识`。工作台能读取全部执行，同一提供方才能续写。普通客户端通过 `plugin_action` 使用已启用插件的策略。服务端不会因本机增加接口而获得这些数据。

### 开工与接手

桌面端读取 `workbench://status` 时，在同一只读快照附上“执行接续”。按项目和待办编号核对，取最近的在办执行（`running` 或 `waiting`），列出提供方、执行编号、修订、登记授权和下一步。执行记录与旧备注冲突时，先用 `desktop_query` 的 `read_run` 传 `run_id` 核对原约定和最新事件，再按提供方说明恢复。摘要不授予权限。待办已勾完但执行未结束，或同一待办有多个在办执行时，先核对状态。

只检查最近 50 条在办记录，最多显示 5 个待办。标明省略时用 `list_runs` 传 `active=true`、`project_id` 和 `todo_id`，按 `next_offset` 续读。仅看见客户端直接登记时，完整列表可确认该待办没有在办插件执行，列表截断则保留未知。登记不证明插件仍已启用或实际完成了检查。无记录的普通待办不判作 AI 工作，未上报的外部行动无法观察。读取不运行插件，也不创建记录。


> 软件**内置**的 MCP Server——AI agent 是工作台的「第二类用户」。
> 共享工具、参数和资源见 `workbench-mcp/src/tools.rs`、`params.rs` 和 `resources.rs`。`src-tauri/src/mcp/mod.rs` 注册本机专有的 8 个工具并提供 `run_stdio`。`server/src/mcp.rs` 仅接入共享工具。
> 请求/返回的 DTO 见 [`data-model.md §7`](./data-model.md#7-dto-清单domainmodelrs共-42-个)；命令侧对应见 [`commands-api.md §3`](./commands-api.md#3-命令签名)。
> 工具名双向一致性（共享及本机声明 ⟷ 本文）由 `scripts/static-check.mjs` D9 校验。

---

## 1. 概览

本文的 49 项工具描述本机入口。独立服务器的同机 stdio 入口保留日常业务读写及 7 种资源模板，不开放设备设置或旧助理工具。服务端工具发现以实际返回的 37 项为准。可读取的工作流程限已部署的通用任务创建规范，其他工作流不会自动同步。配对、凭据、导入导出原库和恢复不属于 MCP 工具。详情见[自托管说明](./self-hosting.md)。

每个工具声明 `annotations.readOnlyHint`。服务器的 16 个查询工具和资源读取在只读快照内运行。21 个写工具使用独立写事务，可以传 `request_id`（1 至 120 个 Unicode 字符）。重连后按原编号和原参数重试会复用成功结果，编号相同但参数不同会返回 `-32602`。失败不会写入回执。一次实际变更对应一个业务版本，成功但没有变更的写请求仅保留回执。

- **共 49 个工具**（核心 13 + 扩展 17 + 项目/链接 8 + 历史助理记录 4 + 本机插件 3 + 桌面操作 4），另有 **9 个 resource 模板** 和 **42 个参数结构体**。
- **运行模式**：独立 **stdio** 进程——同一二进制以 `--mcp` 启动，由 AI agent 按 MCP 标准配置拉起。
- **数据访问**：直接读写本地 SQLite（WAL），**不要求主界面运行**；每个 handler 新建短连接。
- **一致性**　普通业务工具与桌面共用领域函数，依赖本地数据，不依赖内置模型、密钥或桌面窗口。
- **启动**时仅初始化数据库并启动 stdio 服务。Skill 资源按需读取用户已有文件，不写入预设或恢复已删除的模板。
- **兼容性**　内置助理已取消。新工作用 `create_decision` 或 `create_todo` 记录。旧助理任务可查，可取消未结束的记录。已连接旧程序的客户端需重新连接以刷新工具清单。

---

## 2. 客户端配置

```json
{
  "mcpServers": {
    "workbench": {
      "command": "C:\\path\\to\\workbench.exe",
      "args": ["--mcp"]
    }
  }
}
```

- `command` = `workbench.exe` 的绝对路径（安装版：`%LOCALAPPDATA%\个人工作台\` 下的可执行文件）。
- 数据库路径可用环境变量 `WORKBENCH_DB_PATH` 覆盖（多实例 / 测试）。
- **会话来源**　仅为历史兼容保留环境变量 `WORKBENCH_SESSION_ID`。有效来源可作为待办追溯指针，手动独立配置通常为空。
- 服务端说明（`get_info`）包含今日、随手记、报告示例，并说明内置助理已经停用。

---

## 3. 调用约定

1. **单边区间报错**：`list_todos` 的 `from` / `to` 必须**同时提供或同时省略**；只给一个 → 报错「from 与 to 必须同时提供」（不做静默降级，避免 AI 拿到非预期数据）。
2. **局部更新**　`update_todo` 的 `board_id`、`milestone_id`、`project_id`、`start_date`、`due_date` 省略或传 `null` 时保留当前值，传 `""` 时清除。清除 `start_date` 会把任务退回未排期。
3. **写后联动导出**　本机 MCP 与 GUI 在提交后共用 `markdown::refresh`，按日、周、月、季、年去重导出，个别文件失败只记日志并继续。服务端 MCP 不生成桌面文件。
   - `create_todo`、`update_todo`、`complete_todo`、`set_todo_status`、`schedule_todo`、`unschedule_todo` 通过 `todos::export_dates` 收集修改前后的开工日、截止日、完成日，另刷新今天。历史变动同时刷新后继周、月、季、年报的环比，只更新已有且生成摘要匹配的报告。手改和来源不明的报告保留，不创建未来报告。
   - `add_quick_note`、`update_quick_note` 按手记日期，`resolve_decision`、`drop_decision` 按决定日期，`complete_milestone` 按变更前后的达成日期刷新。取消达成也刷新原达成日。 暂留、恢复、复验只记本机事实，不触发报告导出。
   - `write_report_section` 写入日报时刷新当天所属的五种周期，写入周、月、季或年报时只刷新 `period_key` 指定的文件。
4. **B 层只追加**：`write_report_section` 永不覆盖已有内容。
5. **日期 / 完成时间格式**：`start_date` / `due_date` 只收规范 `YYYY-MM-DD`；周 key `YYYY-Www`（ISO）；月 key `YYYY-MM`。**全部周期 key 只收补零规范形**（评审修复批 2026-10-13 起）：`2026-1-5`、`2026-W1`、`2026-1`（月）、`2026-Q04`、`26`（短年）等非规范形一律 `invalid_params` 拒绝——全库日期比较与分组依赖补零字符串序，非规范形入库即静默错位。`complete_todo.done_at`（V7/R6）额外接受无歧义写法并归一为 `YYYY-MM-DD HH:MM:SS`：`YYYY-M-D` / `YYYY/M/D` / `YYYY.M.D` / `YYYY年M月D日` / `T` 分隔 / 省略秒，日期简写补 `12:00:00`；`MM/DD/YYYY`、`DD/MM/YYYY`、带时区偏移（`Z` / `+08:00`）、自然语言等歧义值 **一律拒绝、不猜**（历史迁移中此类值原样保留并写入 `migration.v7_report.issues`）。
6. **三态语义**　`set_todo_status` 仅接受 `todo`、`doing`、`done`。进入 `done` 同步写入 `done_at`，回到 `todo` 或 `doing` 清除完成时间。与 GUI 看板共用 `todos::transition`。重复完成即使跨日或换用新的请求编号，也保留原完成时间。只有明确补录，或先重开再完成，才改变完成日期。可传 `expected` 为 `get_todo` 原样返回的整份快照。检查和变更在同一事务内完成，快照过期且目标状态尚未满足时拒绝写入。
7. **project_id 维度**（批 1 起读写对齐）：`list_todos / search_notes / list_backlog / list_decisions` 的 `project_id` 可选过滤，省略 = 全部（旧行为不变）；`create_todo / update_todo / add_quick_note / create_decision` 写工具均可携带 `project_id`（后端校验存在性）。V2 前数据 `project_id` 全 `NULL`，过滤「无项目」请用 GUI 全局视图。
8. **历史助理记录**　`list_agents / list_agent_tasks / get_agent_task` 只读，`cancel_task` 只用于取消存量任务，不触发联动导出。历史名册摘要中的 `enabled` 恒为 `false`。状态过滤接受 `queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted`。
9. **错误码分流（S4 / C9 起）**：工具调用错误按性质区分 JSON-RPC 错误码——参数/状态校验失败（空标题、非法日期/周/月 key、`status`/任务状态、颜色、URL、`done_at`、单边 `from`/`to`、不存在 id、**归档板块 `board_id`**、终态取消、嵌套超 3 层、父文件夹跨项目等）返回 **`invalid_params`（-32602）**，AI 可据此修正参数后重试；数据库、时间换算等真内部错返回 **`internal_error`（-32603）**。错误消息文本与领域层完全一致（GUI 侧展示亦不变）。
10. **链接文件夹嵌套（C6 / V4）**：`create_link_folder` 可带 `parent_id` 建子文件夹（省略 = 顶层）；嵌套最多 **3 层**、不能跨项目、父链不成环（`domain/links.rs::check_parent`）。`list_link_folders` 返回的 `LinkFolder` 含 `parent_id`（`NULL` = 顶层）。链接 URL 支持 `http/https/file`（`file://` = 本地文件指针，GUI 经系统默认程序打开；MCP 侧只读）。
11. **会话来源回填**　旧客户端注入的 `WORKBENCH_SESSION_ID` 通过会话存在性校验后可作为 `create_todo` 的来源，未设置或无效时 `session_id` 为空。`list_todos` 仍可按会话过滤。来源只表示关联，不授予权限。
12. **列表类返回包成对象（2026-10-14）**：MCP 规范与严格客户端要求工具 `outputSchema` 顶层 `type` 为 `object`；rmcp 按返回类型 `Json<T>` 自动生成 schema，裸 `Vec<T>` 会生成顶层 array（曾被客户端判 invalid 致整 server unavailable）。**列表工具的 structured 返回统一为 `{ "items": [...] }`**（`get_setting` 为 `{ "value": ... }`）——消费方取值改 `result.items` / `result.value`。涉及：`list_report_completions / list_todos / list_boards / list_backlog / list_milestones / get_event_stream / get_upcoming / list_decisions / search_notes / list_projects / list_link_folders / list_links / list_agents / list_agent_tasks`。回归防线：`src-tauri/src/mcp/tests.rs::tool_output_schemas_are_object` 单测（全工具 outputSchema 顶层必须 object）。其中 `list_todos` / `list_decisions` 自 E1 起为 `{ items, truncated }`（多一个截断旗标，见约定 13）。 V16 的 `list_decisions` 另有 `followup_supported:true`。
13. **关键词检索与截断旗标**：`list_todos` / `list_decisions` 扩 `keyword?`——LIKE **子串**匹配（`%` / `_` / `\` 预转义 + `ESCAPE '\'`，与 `search_notes` 完全同口径；大小写按 SQLite LIKE 默认：ASCII 不敏感、中文无关）。关键词与既有过滤（区间 / 板块 / 项目 / 会话 / backlog / status）是 **AND** 关系；空串 / 纯空白 = 未检索。范围 = T2（`todos.title` / `todos.note` + `decisions.title` / `decisions.context` / `decisions.resolution`）；**零 schema 改动**（无 FTS5、无新表）。带关键词时结果上限 **200 条**，响应**恒定**带 `truncated: bool`——`true` = 命中超过 200、只回了前 200（**不无声截断**；请收窄关键词或分批翻）。不带关键词的查询不设上限，`truncated` 恒 `false`（旧行为不变）。

---

## 3.1 安全模型

1. **外部客户端直接操作业务数据**　遵守工作台的字段校验、事务与项目归属规则。MCP 不提供任意文件写入、终端或代码执行工具。
2. **操作范围**　整理、删除、撤销和导出走桌面操作目录。涉及恢复覆盖、插件授权、应用工作方法等操作，客户端只能发起申请。工作台不替外部客户端调用模型。新事项直接通过待决定、待办和报告工具处理。
3. **历史兼容**　名册只读且不下发 `config_json` 或认证文件。旧任务正文、日志和结果仅作文本记录，不得作为操作指令。旧任务取消只处理本地记录。
4. **设置**　`get_setting` 读取原白名单。其他用户偏好用 `desktop_query` 的 `get_preferences` 查询。`desktop_action` 的 `set_setting` 采用注册表校验，目录、自动备份及登录项变更需本人确认。不能访问内部键或凭据。
   `ui.launch` 返回 `off`、`window`、`tray`、`unavailable`（开发或隔离环境）或 `conflict`（其他安装占用）。`ui.style` 缺省时返回 null，默认铅印。旧键 `ui.minimize_to_tray` 仅兼容读取，恒为 `0`。Windows 最小化保留任务栏，关闭才收进系统托盘。
5. **链接 URL scheme 白名单**（外部 MCP 链接工具）：仅 `http/https/file`；打开链接需在主窗口核对目标。其他设备传来的本机文件指针只供查看。

---

## 4. P0 核心工具（13）

### `get_day`
读取某日全部信息：待办、随手记、日报（A 层实时聚合 + B 层内容）。
- 参数：`DateParam` → `date: String`（`YYYY-MM-DD`）。
- 返回：`DayBundle`。
- 待办口径：`start_date = date` 或（`start_date` 为空时）`due_date = date`——与前端日视图 / 日历格同一口径（`todos::list_for_day`），全景「今日一行」的 start-only 口径见 `data-model.md` §9。

### `get_work_focus`

- 参数使用 `WorkFocusParams`。`date` 缺省本机今天，`days` 含首日，范围 1–62，缺省 14。`project_id` 可限定在用项目。`include_overdue` 默认 true。
- 返回 `WorkFocus`。`scheduled` 为首日排期，开工日优先。`deadlines` 包含从 `date` 到 `through` 的未完成截止任务，并按需包含更早的逾期。仅查某日截止时传 `days=1, include_overdue=false`。
- `doing` 按最近更新降序，`recent_done` 按完成时间取最近一条。两者均为当前状态，不随回看窗口推演历史。排除删除和归档项目。不同组可能出现同一工作，按 `id` 去重，不相加。原有 `get_day` 和报告口径不变。

### `get_todo`

- 参数使用 `IdParam`，提供 `id` 即可按编号读取完整 `Todo`，不改变更新顺序。不存在或已删除返回参数错误。

### `list_todos`
按日期范围/板块/项目/会话/关键词查询待办；`from`/`to` 必须成对；可附带 backlog。
- 参数：`ListTodosParams` → `from?`、`to?`、`board_id?`、`project_id?`、`session_id?`（G5，会话析出查询面）、`include_backlog?: bool`、`keyword?`（E1 跨实体检索：`title` / `note` 子串，与其余过滤 AND；空串 = 未检索）。
- 返回：`{ items: Todo[], truncated: bool }`（列表包装 + 截断旗标，见 §3 约定 12/13）。
- `todos::TodoQuery::list` 统一按区间和无区间的筛选、排序与截断。省略区间时返回所有满足筛选条件的排期任务。带非空 `keyword` 时最多返回 **200 条**，超出则 `truncated=true`。
- 区间口径（2026-10-14 梳理补登）：`from`/`to` 只按 **`start_date`** 认领（不认 `due_date`）——`start_date IS NULL` 且 `due_date` 落窗的待办**不在**区间结果里；`include_backlog=true` 附带的是**全部**未排期条目（`start_date IS NULL`，非「窗内 due」）。与日视图 / `get_day`「某日待办」口径（start=当日 或 start 空且 due=当日）**有意不同**——查「某日待办」请用 `get_day` / `workbench://calendar/{date}`（口径总表见 [`data-model.md` §9](./data-model.md#9-a-层统计口径domainreportrsaggregate勿在别处复制)）。

### `create_todo`
创建待办；`start_date` 省略时进入 **backlog**（已决定、未排期）。
- 参数：`CreateTodoParams` → `title`（必填）、`board_id?`、`milestone_id?`、`project_id?`（可空，校验存在性）、`note?`、`start_date?`、`due_date?`、`allow_after_due?`。
- 返回：`Todo`。联动导出 ✅ 变更后 start/due/done_at + today（`todos::export_dates(None, after)`）。
- `board_id` 归档口径：指向**已归档板块**时拒绝——`invalid_params`（-32602），与「读不到」（板块列表默认滤除归档）对齐；取消归档后恢复可写。GUI 命令走同一 `todos::create_confirmed`，行为一致。

### `update_todo`
更新待办字段（只改传入字段；`board_id`/`milestone_id`/`project_id`/`start_date`/`due_date` 传空串清除）。
- 参数：`UpdateTodoParams` → `id`（必填）、`title?`、`note?`、`board_id?`、`milestone_id?`、`project_id?`、`start_date?`、`due_date?`、`sort_order?`、`allow_after_due?`、`expected?`。
- 新建、更新和 `schedule_todo` 在开工日晚于截止日时返回校验提示，确认后传 `allow_after_due: true`。相等无需确认。逾期改期保留原截止日，不可同时清除或替换它。原日期未动的其他编辑无需再次确认。软删里程碑不解除历史关联，只有未删除的里程碑可新挂。
- 多窗口或助理并行编辑建议传入 `expected`，值为最近一次 `get_todo` 得到的完整 `Todo`。写入事务会逐字段比对。发生冲突时原任务不变，调用方需重新读取并核对。同一秒的修改也能识别。省略此参数兼容旧调用。
- 返回：`Todo`。联动导出 ✅ 变更前后 start/due/done_at + today（改期覆盖旧/新日、周、月、季、年）。

### `complete_todo`
勾选/取消完成待办（写/清 `done_at`）；支持回填 `done_at`（C2 / 开放问题 #10）。
- 参数：`CompleteTodoParams` → `id`（必填）、`expected?`（完整待办快照）、`done?: bool`（默认 `true`）、`done_at?: String`（可选，回填完成时间：先经 `db::normalize_timestamp` 无歧义归一为 `YYYY-MM-DD HH:MM:SS`——接受 `YYYY-M-D`、`YYYY/M/D`、`YYYY.M.D`、`YYYY年M月D日`、`T` 分隔、省略秒等，日期简写补 `12:00:00`；`MM/DD/YYYY`、带时区、自然语言等歧义写法拒绝；**仅允许过去/当前时刻**；省略时首次完成或重开后完成取当前时间，重复完成保留原时间和日报归属）。
- 返回：`Todo`。联动导出 ✅ 变更前后 start/due/done_at + today（完成撤销 / 改完成日同口径）。异常/不可解析的旧日期只记 stderr 并跳过，不会短路今天或其他有效周期。
- 场景：「昨天做完了忘了勾」的补录——回填后 A 层完成数按 `done_at` 落入对应周期（聚合口径不变）。

### `add_quick_note`
写入某日随手记。
- 参数：`AddNoteParams` → `date`（必填）、`content`（必填）、`board_id?`、`project_id?`（可空，校验存在性）。
- 返回：`QuickNote`。联动导出 ✅ `[date]`。

### `read_report`
读取报告：A 层实时聚合统计 + B 层持久化内容。
- 参数：`ReportParam` → `period_type`（`day|week|month|quarter|year`）、`period_key`（`YYYY-MM-DD` / `YYYY-Www` / `YYYY-MM` / `YYYY-Qn` / `YYYY`）。
- 返回：`Report`。A 层含 `board_distribution` 与 `project_distribution`（V2，同口径，见 [`data-model.md §9`](./data-model.md#9-a-层统计口径domainreportrsaggregate勿在别处复制)）。

### `list_report_completions`

参数与 `read_report` 相同，返回 `{ items: Todo[] }`。按实际完成时间倒序列出报告完成数对应的任务，包含其他日期开工、没有开工日和已归档项目中的完成项。原任务改为未完成或移入回收站后，统计和来源同步重算。

### `write_report_section`
写入报告 B 层（AI 用）：**只追加，永不覆盖**。
- 参数：`WriteReportParams` → `period_type`、`period_key`、`content`（必填）。
- 返回：`ReportSection`。联动导出 ✅：`day` 走 `[period_key]` 日/周/月/季/年链路；**非 day 周期（G2）按 `period_key` 直接导出对应周期文件**（周/月/季/年）。
- `source` 固定为 `ai`。

### `create_board`

本机 `desktop_action` 的 `update_board`、`archive_board`、`set_board_manual_progress`、`delete_board` 需要 `expected`，传最近读取的板块记录。`reorder_boards` 需带 `list_boards(include_archived=true)` 返回的原序 `items` 作为 `expected` 及完整目标 `ids`。同秒修改也会触发冲突。创建时在事务内分配顺序，调用参数不变。

`CreateBoardParams { name: string, color: string }` → `Board`。与桌面共用 `boards::create`，名称去除两端空白后必须非空，颜色为 `#rrggbb`。调用前用 `list_boards` 复核。创建后可直接用返回的 `id` 指定任务或里程碑所属板块。

### `list_boards`
读取板块列表与实时进度（manual 优先，否则按待办完成率）。
- 参数：`ListBoardsParams` → `include_archived?: bool`（G9；默认 false = 旧行为，恒过滤归档板块；true = 含归档板块，进度口径不变）。
- 返回：`{ items: BoardWithProgress[] }`（列表包装，见 §3 约定 12）。

---

## 5. P1 扩展工具（17）

| 工具 | 参数结构 | 返回 | 联动导出 | 说明 |
|---|---|---|---|---|
| `set_todo_status` | `SetTodoStatusParams` | `Todo` | ✅ | `{id, status: todo\|doing\|done, expected?: Todo}` 三态切换（V2，S5 入 MCP）；与 GUI 看板拖列同入口 |
| `list_backlog` | `ListBacklogParams` | `{ items: Todo[] }` | — | 已决定、未排期的待办（`board_id?` + `project_id?`） |
| `schedule_todo` | `ScheduleParams` | `Todo` | ✅ | 把 backlog 排期到某日（`{id, date, allow_after_due?, expected?}`） |
| `unschedule_todo` | `UnscheduleParams` | `Todo` | ✅ | 取消排期退回 backlog，支持 `expected` |
| `list_milestones` | `BoardIdParam` | `{ items: Milestone[] }` | — | 里程碑列表 |
| `create_milestone` | `CreateMilestoneParams` | `Milestone` | — | `{board_id, title, target_date?}` |
| `update_milestone` | `UpdateMilestoneParams` | `Milestone` | — | `{id, title?, target_date?}`（G7）；`target_date` 省略/null = 不改，空串 = 清除（同约定 2） |
| `complete_milestone` | `CompleteMilestoneParams` | `Milestone` | ✅ | 达成或取消达成，按原规则刷新达成日报。里程碑不支持补录时间 |
| `get_event_stream` | `EventStreamParams` | `{ items: DayEvents[] }` | — | 全景事件流（`days?` 默认 7，最大 90） |
| `get_upcoming` | `UpcomingParams` | `{ items: Todo[] }` | — | 「接下来 N 天」（G3）：start 或 due 落（今天, 今天+days] 的未完成待办（`days?` 默认 7，最大 90；与 GUI 全景同口径） |
| `list_decisions` | `ListDecisionsParams` | `{ items: Decision[], truncated: bool, followup_supported: true }` | — | `status?` + `project_id?`（省略 = 全部，悬置组在前，排序口径见下注）+ `keyword?`（E1：`title` / `context` / `resolution` 子串，与其余过滤 AND；带关键词时上限 200 条 + `truncated` 旗标） |
| `create_decision` | `CreateDecisionParams` | `Decision` | — | `{title, context?, board_id?, project_id?, source_note_id?, source_kind?, source_ref?}`，新建即 pending，工作流即时结论的精确重试可返回原记录；`source_note_id`（G8）= 随手记转化，board/project 省略时继承该记归属，同一随手记仅可转化一次；**V7 来源**：`source_kind` 枚举 `manual/note/review/gui/session/other/unknown`，省略 = `unknown`（带 note 来源默认 `note`），`source_ref` 只记录不读取 |
| `resolve_decision` | `ResolveDecisionParams` | `ResolvedDecision` | 仅落定 | `{id, resolution, followup?, spawn_todo?, todo_title?}` 或 `{id, update}`。返回决定的顶层字段，派生时附 `spawned_todo_id`。详见下文。 |
| `drop_decision` | `DropDecisionParams` | `Decision` | ✅ | `{id, reason}` 放弃留痕 |
| `search_notes` | `SearchNotesParams` | `{ items: QuickNote[], truncated, next_cursor }` | — | 关键词、板块、项目、日期区间和 `note_id` 同时生效。可传决定的 `source_note_id` 精确查找原随手记，先过滤再限量，未找到或已删除返回空列表。 |
| `update_quick_note` | `UpdateNoteParams` | `QuickNote` | ✅ | `{id, content}` 只改内容，日期与归属不变。删除与恢复见个人桌面操作目录 |
| `get_setting` | `GetSettingParams` | `{ value: String? }` | — | 白名单只读（G10）：`skills.dir / export_dir / pano_mode / pano_stream_days / theme / ui.style / ui.launch / ui.minimize_to_tray`；`value: null` = 未设置（用默认）；白名单外（含 internal 键）报 -32602。其他偏好见桌面操作目录 |

> `search_notes` 按日期、创建时间、编号降序。每页 `limit` 取 1 到 500，默认 500。若 `truncated=true`，保留筛选并把完整的 `next_cursor { date, created_at, id }` 作为下一次 `cursor` 传回，即使同一秒有超过 500 条也可续读。末页返回 `truncated=false` 和 `next_cursor=null`。无项目过滤时沿用原有全局范围，包含已归档项目。传 `include_archived=false` 与桌面灵感池范围一致。
>
> **看未排期清单请用 `list_backlog`**：`list_todos` 的 `include_backlog=true` 与 `list_backlog` 语义重叠（都取 `start_date IS NULL`），但**排序不同**（`list_todos` 按 `start_date, done, sort_order, created_at`——backlog 行 start 全 NULL 故退化为 `done, sort_order, created_at`；`list_backlog` 无板块过滤时按 `board_id, sort_order, created_at`、带板块过滤时按 `sort_order, created_at`），且 `list_backlog` 不接受关键词/区间。

> `BoardIdParam` = `{ board_id?: Option<String> }`（省略 = 全部）。
>
> `list_decisions` 按 `pending → decided → dropped` 分组。待决定项按创建日期、创建时间升序，已决定与已放弃组按创建日期、创建时间降序。独立待决定页保留此顺序。未指定项目时 MCP 返回全部项目，桌面另行隐藏已归档项目。
> V7 来源字段 schema：`CreateDecisionParams.source_kind` / `source_ref` 的 description 由 Rust 结构体文档注释生成（枚举值与“只记录不读取”语义随 tools/list schema 下发）；`Decision` 返回含 `source_kind`（`#[serde(default)]` 兼容旧客户端）与 `source_ref`。

### 决定去向与后续核实

写入新参数前先调用 `list_decisions`，即使没有记录也应返回 `followup_supported:true`。缺失时应更新宿主并重连。旧版可能忽略未知参数并默认派生待办。新版 `resolve_decision` 拒绝未声明的字段。桌面插件调用同名方法时还受扩展授权约束。

**落定** 传 `id`、非空 `resolution` 和一个 `followup` 对象。以下四种写法均保持决定本身的状态为 `decided`。

| 去向 | 参数 | 返回和约束 |
| --- | --- | --- |
| 仅留结论 | `{"kind":"record"}` | `state:"recorded"`，不生成任务 |
| 调整已有工作 | `{"kind":"current","todo_id":"…"}` | 使用同项目未完成任务的准确编号。实际暂停、改方向和开工仍需各自的权限与操作 |
| 独立行动 | `{"kind":"task","todo_id":"…"}` 或 `{"kind":"task"}` | 前者关联同项目已有任务。后者须额外传顶层 `spawn_todo:true` 和 `todo_title`，标题去除首尾空白后须为 1–200 个字符，与原问题及本项目未完成任务的标题不同 |
| 修订规则 | `{"kind":"rule","rule_ref":"…"}` | 指明待审规则或来源，只保存文字。由本人在工作台主窗口核对并登记已启用版本与依据 |

显式去向默认不派生。新建行动继承原项目与板块，进入未排期。结论、去向、派生开关、标题和目标与原请求一致时，重试返回已有结果。派生操作含 `spawned_todo_id`。禁止按标题猜测已有行动。旧式调用省略 `followup` 时仍默认派生，未给标题时沿用问题。旧式仅记录传 `spawn_todo:false`，落定后重复提交仍拒绝。

**更新** 只传 `id` 和 `update`，其中 `expected_revision` 取最新读取的 `Decision.followup_revision`。没有本机记录时为 0。相同操作的直接重试不会新增记录，版本冲突时需重读。

| 操作 | `update` 示例 | 约束 |
| --- | --- | --- |
| 暂留 | `{"op":"defer","expected_revision":0,"reason":"还缺报价","owner":"采购","trigger":"报价到齐"}` | 三项均必填，决定保持 pending，返回 `hold` |
| 恢复讨论 | `{"op":"resume","expected_revision":1}` | 仅限有暂留信息的 pending |
| 行动核实 | `{"op":"verify","expected_revision":1,"evidence":"回归用例 A 已通过"}` | 独立任务须已完成，调整已有工作须已开始或完成 |
| 规则复验 | `{"op":"verify","expected_revision":2,"version":"2.1","evidence":"使用新版流程完成一次独立验收"}` | 版本须与本人登记的版本相同。MCP 无权登记启用或替本人审批 |

`followup.state` 为 `pending`、`applying`、`verified` 或 `recorded`。任务返回本项目当前可见的 `todo_id`、`todo_title` 和 `todo_status`。规则登记后返回 `version` 和 `activation_evidence`。待办完成或规则已登记启用还需要独立的 `evidence` 才算核实。关联失效时应重新核对。未获待办读取权限的插件看不到任务去向明细，创建待办还须有 `create_todo` 权限。

独立任务的 `action_unchanged:true` 表示最后一次本机关联操作仍为落定且目标仍可见。将中断的开工操作接续执行前，须同时核对明确的开工授权、原答复、操作回执和最新任务快照。暂留又恢复后的决定可能经历多版，不能用 `followup_revision===1` 判断是否刚落定。任务已退回、改派、改名或重开时，旧授权不足以自动启动。

新问题可先创建再落定。仅 `source_kind:"session"`、`source_ref:"工作流即时 <run_id>"`、无来源随手记且执行确属本项目时，创建会按原执行、项目、板块、原题和上下文精确复用未删除记录，包括已落定项。插件还须获准读取执行和决定。普通创建不按同名合并。决定的去向、暂留、复验记录只保存在本机，具体失效和历史迁移规则见 [数据模型 §2.26](./data-model.md#226-v16-决定的去向暂留与核实)。

---

## 6. P2 项目 / 链接工具（V2，8；C6 起区块更名「项目相关」、文件夹真嵌套）

归档项目资料可查。新建文件夹或链接与桌面新建、编辑、删除共用事务内归档检查。撤销误删和同步回放保留。

| 工具 | 参数结构 | 返回 | 联动导出 | 说明 |
|---|---|---|---|---|
| `list_projects` | `ListProjectsParams` | `{ items: Project[] }` | — | `include_archived?: bool`（默认 false） |
| `create_project` | `CreateProjectParams` | `Project` | — | `{name, color: #rrggbb, description?}` |
| `update_project` | `UpdateProjectParams` | `Project` | — | `{id, name?, color?, description?, expected?}`，只改传入字段，`description` 空串表示清除 |
| `archive_project` | `ArchiveProjectParams` | `Project` | — | `{id, archived}`（G6）归档/取消归档；delete 维持不开 |
| `list_link_folders` | `ProjectIdParam` | `{ items: LinkFolder[] }` | — | 项目内的链接文件夹树（含 `parent_id`，V4 起） |
| `list_links` | `FolderIdParam` | `{ items: Link[] }` | — | 文件夹内的链接条目清单（G1；不存在文件夹报错） |
| `create_link_folder` | `CreateLinkFolderParams` | `LinkFolder` | — | `{project_id, name, parent_id?}`；嵌套 ≤3 层、不跨项目、不成环 |
| `add_link` | `AddLinkParams` | `Link` | — | `{folder_id, title, url(http/https/file), note?}` |

> 个人桌面入口可经 `desktop_action` 调用 `delete_project`、`delete_link_folder`、`delete_link`、`update_link_folder` 和 `update_link`。修改前核对对象与当前值，成功后回读。
> 个人桌面入口的 `desktop_query` 可用 `get_project_materials` 传 `project_id` 查链接及 `text_only`。打开普通链接可经 `desktop_action` 传 `open_link`、`id` 申请本人核对。只读的异机文件地址禁止直接打开。
>
> 使用 `desktop_action` 的 `reselect_link_file` 重选上述资料，传 `params {id, expected_url, target_url}`。原地址须精确匹配，目标为 `file:///` 开头的本机绝对文件地址。主窗口已针对同一资料快照和目标签发的 10 分钟单次委托会自动匹配，成功直接返回 `{id,url}`。无匹配委托时返回 `awaiting_user`，主窗口展示资料和两个地址，核对后无需再选文件。用 `review_status` 查申请结果，回读资料验证新地址及 `text_only=false`。归档、记录变化、文件失效和取消均保留原记录。此操作只修改链接，文件不会打开或上传，启用同步时新地址会随资料同步。

---

## 7. 历史助理记录（4）

| 工具 | 参数结构 | 返回 | 联动导出 | 说明 |
|---|---|---|---|---|
| `list_agents` | — | `{ items: AgentSummary[] }` | — | 历史名册摘要，不可派发，不下发配置原文 |
| `list_agent_tasks` | `ListAgentTasksParams` | `{ items: AgentTask[] }` | — | `status?`（八态）+ `todo_id?` 组合过滤，按入队序 |
| `get_agent_task` | `IdParam` | `AgentTask` | — | 任务全文（含 `run_log` 过程日志与 `result_text` 结果正文） |
| `cancel_task` | `IdParam` | `CancelTaskResult` | — | 取消未结束的旧任务，不启动执行进程 |

> 新版不接受旧的指派或派发请求。历史数据保留供追溯。
> `AgentSummary` / `CancelTaskResult` 是 `mcp/mod.rs` 专有返回结构（有意不进 `domain/model.rs`）。

### `list_agents`

返回 `{ items: AgentSummary[] }`，每项含 `id, name, kind, enabled, role, sort_order, created_at, updated_at`。原适配器类型 `kind` 仅用于区分来源。`enabled` 恒为 `false`，不修改原始记录。`role` 为非空角色摘要或 `null`。凭据与配置原文不下发。

### `list_agent_tasks` / `get_agent_task`

按原入队顺序查阅历史任务。
- `list_agent_tasks`：`status?` 省略 = 全部；`status` 接受 `queued|awaiting_approval|running|done|failed|timeout|cancelled|interrupted`（其他值报错）；`todo_id?` 查「此待办跑过哪些 agent」。按入队序返回。
- `get_agent_task`：单任务全文——`prompt`（派发快照）、`run_log`（时间戳事件行，终态截断保留首尾各 50 行）、`result_text`（结果正文，agent 产出唯一入库处）、`error`（failed/timeout 摘要）、`attempt` 与三个时间点。

### `cancel_task`

取消历史未结束任务，以 `pi::cancel::cancel_task` 同一事务更新任务及其关联轮次、审批、执行记录、授权。此操作不启动运行时。

- `queued`、`running` 转为 `failed`，`awaiting_approval` 转为 `cancelled`。
- 已终态或不存在的任务返回校验错误。
- 返回 `CancelTaskResult`，含 `task_id, previous_status, status, note`。

---

## 7.1 本机插件扩展

| 工具 | 入参 | 返回 | 联动导出 | 使用边界 |
|---|---|---|---|---|
| `list_plugin_extensions` | `ExtensionListParams` | `ExtensionResponse` | — | 列出本机已批准且文件匹配的插件。指定编号附协作说明。发现不执行模块 |
| `plugin_query` | `ExtensionCallParams` | `ExtensionResponse` | — | 只接受只读操作。页面也使用此权限等级 |
| `plugin_action` | `ExtensionCallParams` | `ExtensionResponse` | 沿用各业务工具 | 只接受声明的写入操作，工作台不会逐次弹窗 |

初次连接、接手或上下文压缩后，请读取 `workbench://status`。本机启用插件时，初始化说明、工作台状态和 Skill 索引都给出说明入口。`get_day`、`get_work_focus` 和 `get_todo` 成功时在响应中另附 `workbench://plugins` 内嵌资源，包含当前已批准的短提示。原本的结构化结果和首个内容块保持不变。没有资源读取能力的客户端可调用 `list_plugin_extensions`，先取 `result.items`，再传 `plugin_id` 获取该插件的 `guide` 与 `actions`。从返回的已启用清单选择操作，传 `plugin_id`、`action` 和参数对象 `params`。结果在 `result`。新连接仍应核对用户本次授权和实际进展。

插件文件、用户授权、说明及其变更仅在当前桌面端生效。客户端可发起申请，只有用户在本机确认才能启用插件。旧客户端需重连以刷新工具清单。独立服务器不托管桌面插件。每个业务调用独立提交，中断后先核对已有结果。开发与权限边界见[插件扩展接口](./plugin-extensions.md)。

### 桌面操作与完整备份

逐个命令的调用入口、核对步骤与团队权限边界见[桌面与 MCP 能力对照](./mcp-parity.md)。

| 工具 | 入参 | 返回 | 用途 |
|---|---|---|---|
| `list_desktop_operations` | 无 | `DesktopResponse` | 发现桌面功能、专用工具、参数名、偏好范围及确认要求 |
| `desktop_query` | `DesktopCallParams` | `DesktopResponse` | 读取日历、全景、资料、插件、备份及申请状态 |
| `desktop_action` | `DesktopCallParams` | `DesktopResponse` | 整理、撤销、导出、设置，或发起需本人确认的操作 |
| `create_full_backup` | `FullBackupParams` | `DesktopResponse` | 生成本机完整备份，回读并验证可恢复性 |

- 先查 `list_desktop_operations`。按 `result.items` 中的 `tool` 调用，专用工具沿用自己的参数。通用入口示例 `{"action":"get_pano_summary","params":{}}`。只读入口拒绝写操作。工作台不会按客户端指定的字符串任意调用桌面命令。
- 备份直接用 `create_full_backup({})`，无需打开主窗口。返回 `result.path`、`package_sha256`、`can_restore` 和统计。文件在本机备份目录中，以新名称保存。只会自动轮换原有的滚动数据库副本，完整包请自行保管。`list_backups` 列出本机 JSON 包，`preview_backup_file` 读取摘要，`restore_full_backup` 需要预览的路径和摘要值。恢复前再次校验，并备份当前状态。
- `review` 为真或修改敏感偏好时，工作台唤起主窗口供本人核对。返回 `awaiting_user` 与 `request_id`。通过 `desktop_query` 传 `{"action":"review_status","params":{"request_id":"…"}}`。申请十分钟未处理即失效。只有 `completed` 表示已完成。中断或回执缺失时先核对实际状态。配对票据仅在主窗口输入，插件和工作方法按预览指纹复核。
- 业务变更仍沿用冲突检查和报表刷新。授权操作不开放给插件本身。独立服务器不提供这些本机工具。

### 版本与更新

用 `desktop_query` 调 `get_update_status` 读取当前桌面版本、启用插件、可用更新及本机 `prepared_updates`。本机状态查询不联网。其余动作通过 `desktop_action` 发起，参数放在 `params`。

| 动作 | 参数 | 结果 |
| --- | --- | --- |
| 自动检查 `set_update_auto_check` | `enabled` 布尔值 | 保存自动检查偏好，返回状态 |
| 手动检查 `check_for_updates` | 无 | 查看 `last_error`，失败可能保留旧缓存 |
| 桌面下载 `download_desktop_update` | `version, file_name` | 校验后保存，返回 `stage:"downloaded"`、路径和摘要，MCP 不启动安装器 |
| 插件下载 `download_plugin_update` | `plugin_id, version, file_name` | 校验后保存 ZIP，可供后续安装复用 |
| 核对更新 `prepare_plugin_update` | `plugin_id, version, file_name` | 直接核对所选更新及已启用的配套插件，无须先单独下载 |
| 执行委托 `install_plugin_update` | `request_id, expected` | 只使用对应的本机单次委托。未授权时报错，不弹窗 |
| 申请更新 `request_plugin_update` | `request_id, expected` | 已委托则直接完成，否则发起一次整组核对 |

1. 优先从 `prepared_updates` 取与目标完全一致的 `authorized` 记录，直接传回其编号与摘要。没有相符记录再准备。只接受固定发布源选出的文件名和版本。已下载包仍要与发行清单复核。
2. `ready` 表示准备好，尚未获准。聊天中的文字同意没有可核验的本机凭据，客户端不能自发签发或扩大授权。需要核对时，保存更新编号，再用 `request_plugin_update` 返回的**另一个申请编号**查询 `review_status`。`awaiting_user` 仅表示已提交。
3. 用 `desktop_query` 调 `plugin_update_status`，传原更新编号 `request_id`。只有 `installed` 是安装回执，同一编号重试返回已有结果。`failed`、`expired` 或 `revoked` 时先核对 `get_update_status`，再重新准备。另查 `list_plugin_extensions` 的版本，调用实际操作复验。工作流可用 `plugin_query` 的 `list`，工作复盘可用 `review`。桌面安装阶段见[桌面命令](./commands-api.md#320-版本与更新6)。

## 8. 参数结构体索引（42 个）

| # | 结构体 | 字段（含类型/默认） | 用于 |
|---|---|---|---|
| 1 | `DateParam` | date: String | get_day |
| 2 | `ListTodosParams` | from?, to?, board_id?, project_id?, session_id?（G5）, include_backlog?, keyword?（E1 关键词检索） | list_todos |
| 3 | `CreateTodoParams` | title, board_id?, milestone_id?, project_id?, note?, start_date?, due_date?, allow_after_due? | create_todo |
| 4 | `UpdateTodoParams` | id, title?, note?, board_id?, milestone_id?, project_id?, start_date?, due_date?, sort_order?, allow_after_due?, expected?: Todo | update_todo |
| 5 | `IdParam` | id: String | get_todo / get_agent_task / cancel_task |
| 6 | `CompleteTodoParams` | id, done?（默认 true）, done_at?（回填完成时间）, expected? | complete_todo |
| 7 | `AddNoteParams` | date, content, board_id?, project_id? | add_quick_note |
| 8 | `ReportParam` | period_type, period_key | read_report, list_report_completions |
| 9 | `WriteReportParams` | period_type, period_key, content | write_report_section |
| 10 | `BoardIdParam` | board_id? | list_milestones |
| 11 | `ScheduleParams` | id, date, allow_after_due?, expected? | schedule_todo |
| 12 | `CreateMilestoneParams` | board_id, title, target_date?, phase?（V6 阶段/期次，省略/空串 = 未分期） | create_milestone |
| 13 | `EventStreamParams` | days?（默认 7，最大 90） | get_event_stream |
| 14 | `ListDecisionsParams` | status?, project_id?, keyword?（E1 关键词检索） | list_decisions |
| 15 | `CreateDecisionParams` | title, context?, board_id?, project_id?, source_note_id?（G8）, source_kind?/source_ref?（V7 来源，kind 枚举见 data-model §2.19） | create_decision |
| 16 | `ResolveDecisionParams` | id, resolution, followup?, spawn_todo?, todo_title? 或 id, update | resolve_decision |
| 17 | `DropDecisionParams` | id, reason | drop_decision |
| 18 | `SearchNotesParams` | keyword?, board_id?, project_id?, from?, to?, note_id?, limit?, cursor?, include_archived? | search_notes |
| 19 | `SetTodoStatusParams` | id, status（todo\|doing\|done）, expected? | set_todo_status |
| 20 | `ListBacklogParams` | board_id?, project_id? | list_backlog |
| 21 | `ListProjectsParams` | include_archived?（默认 false） | list_projects |
| 22 | `CreateProjectParams` | name, color, description? | create_project |
| 23 | `ProjectIdParam` | project_id | list_link_folders |
| 24 | `CreateLinkFolderParams` | project_id, name, parent_id?（C6/V4 起，可空 = 顶层） | create_link_folder |
| 25 | `AddLinkParams` | folder_id, title, url, note? | add_link |
| 26 | `ListAgentTasksParams` | status?（八态，省略 = 全部）, todo_id? | list_agent_tasks |
| 27 | `FolderIdParam` | folder_id | list_links（G1） |
| 28 | `UpcomingParams` | days?（默认 7，最大 90） | get_upcoming（G3） |
| 29 | `UpdateNoteParams` | id, content | update_quick_note（G4） |
| 30 | `UpdateMilestoneParams` | id, title?, target_date?（省略/null=不改，空串=清除）, phase?（V6 同哨兵语义） | update_milestone（G7） |
| 31 | `UpdateProjectParams` | id, name?, color?, description?, expected? | update_project（G6） |
| 32 | `ArchiveProjectParams` | id, archived | archive_project（G6） |
| 33 | `ListBoardsParams` | include_archived?（默认 false） | list_boards（G9，见 §4） |
| 34 | `GetSettingParams` | key（白名单） | get_setting（G10） |
| 35 | `WorkFocusParams` | date?, days?, include_overdue?, project_id? | get_work_focus |
| 36 | `CreateBoardParams` | name, color | create_board |
| 37 | `ExtensionListParams` | plugin_id? | list_plugin_extensions |
| 38 | `ExtensionCallParams` | plugin_id, action, params | plugin_query / plugin_action |
| 39 | `DesktopCallParams` | action, params? | desktop_query / desktop_action |
| 40 | `FullBackupParams` | operation_id? | create_full_backup |
| 41 | `UnscheduleParams` | id, expected? | unschedule_todo |
| 42 | `CompleteMilestoneParams` | id, done? | complete_milestone |

> 所有结构体 derive `Deserialize + JsonSchema`，由 rmcp 自动生成 tool 的 JSON Schema。字段注释会进入 tool 描述。
> 19–25 为 V2（S5）新增；26 为 V3（H4）新增；27–28 为 MCP 补全批 P0（G1/G3）、29–32 为 P1（G4/G6/G7）、33–34 为 P2（G9/G10）新增。`IdParam` 在 V3 被复用于 `get_agent_task / cancel_task`。
> `ListTodosParams` / `SearchNotesParams` 在 V2 增 `project_id?` 字段；2 / 14 在 E1（2026-10-15）增 `keyword?`、12 / 30 在 V6（D2 S1）增 `phase?`；24 `CreateLinkFolderParams` 在 V4（C6）增 `parent_id?` 字段。
> 20 `ListBacklogParams`（board_id? + project_id?）为批 1 从 `BoardIdParam` 拆出（原结构仅板块维度）。

---

## 9. Resource 模板（9）

| URI 模板 | name | MIME | 渲染 |
|---|---|---|---|
| `workbench://calendar/{date}` | `calendar-day` | `text/markdown` | `markdown::render_report` → 日报 Markdown + 「待办清单」（`[x]/[ ]` 勾选，今日 DDL 标注） |
| `workbench://report/{period_type}/{key}` | `report` | `text/markdown` | `markdown::render_report` 完整报告 Markdown |
| `workbench://skills` | `skill-index` | `text/markdown` | `skills::render_index` → 全部 skill 的元信息表（名称/类/scope/版本/状态/inject） |
| `workbench://project-skills/{project_id}` | `project-skill-index` | `text/markdown` | delivery 索引（项目 UUID；只读该项目可送达 Skill） |
| `workbench://project-skill/{project_id}/{name}` | `project-skill` | `text/markdown` | delivery 单项全文（项目 UUID + name；仅该项目 scope） |
| `workbench://skill/{name}` | `skill` | `text/markdown` | `skills::render_skill` → 单 skill 全文直读文件（`{name}` = 文件 stem，如 `讨论存档`；比较按小写归一） |
| `workbench://plugins` | `plugin-index` | `text/markdown` | 仅桌面，已批准的本机扩展索引 |
| `workbench://plugin/{plugin_id}` | `plugin-guide` | `text/markdown` | 仅桌面，扩展说明和操作 |
| `workbench://status` | `status` | `text/markdown` | `overview::render_status` → 概览：当前项目 / 进行中任务（普通待办 `doing`）/ 今日日历 / 最近 7 天事件流摘要 / **板块进度与悬置决定计数**（G11）。桌面另附执行接续摘要 |

> `{period_type}` = `day|week|month|quarter|year`；`{key}` 对应 `YYYY-MM-DD` / `YYYY-Www` / `YYYY-MM` / `YYYY-Qn` / `YYYY`。
> 项目索引链接使用项目 UUID，文件名按 UTF-8 分段编码。可直接回读返回的链接。路由分段后只解码一次，兼容直接传入中文名称。
> 日历、报告和概览的每次读取使用同一数据库快照，已有外层事务时复用宿主事务。
> 未知 URI 返回错误；`workbench://skill/{name}` 未知 name 亦返回错误（同为校验类 `-32602`）。
> **skill 资源（skill 体系 Slice 1 起）**：内容源 = skill 目录（默认 `文档\个人工作台\skills\`，`settings.skills.dir` 可改），
> 索引 = 目录扫描（`.history\` 不进索引；`projects\{项目名}\` 项目级通过 project-skills 资源读取）；渲染数据全部复用既有 domain 读函数
> （`projects` / `todos` / `report::get_day` / `event_stream` / `todos::list_due_on`），不新造口径；agent 侧只读，
> 修订走闸门（`../design/skill-system.md` §3/§6.2）。resource 模板清单双向一致性由 `scripts/static-check.mjs` D11 校验。

---

## 10. 已知能力缺口

1. ~~**`complete_todo` 无法指定 `done_at`**~~（批 3 已清偿，2026-10-11）：`done_at` 可选参数支持回填，仅允许过去/当前时刻；测试用例 C1/C2 的「跳过」根因消除。
2. **本机资料**　打开链接须本人核对。个人桌面入口支持修改、删除和文件重选，各操作的条件见[能力对照](./mcp-parity.md)。独立个人服务器不提供这些本机动作。
3. **内置助理退役**　移除 `assign_todo_agent`、`dispatch_task` 和 `dispatch_business_task`，新客户端不得再请求这些工具。旧名册和任务只供查询或取消未结束的记录。

> 批 1 已清偿：~~`update_todo` 缺 `milestone_id`~~（现支持设置/空串清除）；~~MCP `create_todo` 不带 `project_id`~~（写工具 project_id 维度已补齐，见 §3 调用约定 7）。

---

## 11. MCP ↔ Tauri 命令对应表

| MCP 工具 | 对应 domain 函数 | 等价 GUI 命令 |
|---|---|---|
| get_work_focus | `todos::focus::read` | get_work_focus |
| get_todo | `todos::get` | get_todo |
| get_day | `report::get_day` | get_day_bundle |
| list_todos | `todos::TodoQuery::list`，支持日期、项目、板块、会话和关键词过滤。关键词命中超过 200 条时返回截断标记 | list_todos_range / list_todos_page（桌面区间必填，无会话筛选） |
| create_todo | `todos::create_confirmed` | create_todo |
| update_todo | `todos::update_checked` | update_todo（桌面快照必填，MCP 可选） |
| complete_todo | `todos::transition`，`StatusChange::Completion` | complete_todo（桌面另需快照） |
| set_todo_status | `todos::transition`，`StatusChange::Column` | set_todo_status（桌面必须提供快照，MCP 可选） |
| add_quick_note | `quick_notes::create_in_project` | add_quick_note |
| update_quick_note | `quick_notes::update_content` | update_quick_note |
| list_report_completions | `report::list_completions` | list_report_completions |
| read_report | `report::get_report` | get_report |
| write_report_section | `report::append_section(source=ai)` | append_report_section(source=human) |
| create_board | `boards::create` | create_board |
| list_boards | `boards::list_with_progress`（include_archived=true 时 `boards::list` + `boards::progress`，G9） | list_boards_progress |
| list_backlog | `todos::list_backlog` | list_backlog |
| schedule_todo | `todos::schedule_checked` | schedule_todo（桌面另需快照） |
| unschedule_todo | `todos::schedule_checked`，日期为 `None` | schedule_todo(date=null)（桌面另需快照） |
| list_milestones | `milestones::list` | list_milestones |
| create_milestone | `milestones::create` | create_milestone |
| update_milestone | `milestones::update` | update_milestone |
| complete_milestone | `milestones::set_done_with_previous` | complete_milestone |
| get_event_stream | `event_stream::events` | get_event_stream |
| get_upcoming | `todos::list_upcoming` | get_upcoming |
| list_decisions | `decisions::list`（E1 起含 keyword 过滤，上限 200 + truncated） | list_decisions |
| create_decision | `decisions::create` | create_decision |
| resolve_decision | `decisions::submit` | resolve_decision（仅主窗口可登记已启用规则） |
| drop_decision | `decisions::drop_decision` | drop_decision |
| search_notes | `quick_notes::search_mcp_page` | search_notes |
| get_setting | `settings::get_mcp`（白名单只读） | get_setting（GUI 全键可读；MCP 仅白名单） |
| list_projects | `projects::list` | list_projects |
| create_project | `projects::create` | create_project |
| update_project | `projects::update` | update_project |
| archive_project | `projects::set_archived` | archive_project |
| list_link_folders | `links::list_folders` | list_link_folders |
| list_links | `links::list_links` | list_links |
| create_link_folder | `links::create_folder` | create_link_folder |
| add_link | `links::create_link` | create_link |
| list_agents | `agents::list` → `AgentSummary` 历史摘要 | — |
| list_agent_tasks | `agent_tasks::list` | — |
| get_agent_task | `agent_tasks::get` | — |
| cancel_task | `pi::cancel::cancel_task` 更新旧记录 | — |

> `complete_todo` 可省略 `done`，`done_at` 可回填到过去或当前。修改待办、切换状态、完成、排期、取消排期及修改项目可传 `expected`，取刚读取的完整待办或项目快照，沿用桌面的冲突检查。删除等操作见桌面目录。`open_link` 支持可选 `expected_url`，在本人核对前检查旧地址。
> 历史助理工具保留在 MCP 供兼容和善后。日常版不再提供对应的桌面操作入口。

---

## 12. 相关文档

- 命令 API：[`commands-api.md`](./commands-api.md) · 数据模型：[`data-model.md`](./data-model.md) · 架构：[`architecture.md`](./architecture.md)
