# 架构与模块边界

> status: active
> updated: 2026-12-18


> **0.3.0**　工作台只有主窗口 `main`。外部 AI 经独立的 `--mcp` 入口查询和维护业务。桌面保留提醒、托盘、变更同步及备份，不启动内置助理、会话窗口、模型执行队列或模型凭据服务。
> 本文描述 `app/` 的分层、模块职责、运行模式和数据流。历史会话与旧版数据兼容的说明见 历史会话契约。
> 相关：[`data-model.md`](./data-model.md) · [`commands-api.md`](./commands-api.md) · [`mcp-api.md`](./mcp-api.md) · [`frontend.md`](./frontend.md)

---

## 1. 总览：单二进制双模式

同一个可执行文件（`workbench.exe`）由 `main.rs` 按参数分四种模式：

| 模式 | 启动方式 | 入口 | 说明 |
|---|---|---|---|
| GUI（默认） | 无参数或 `--login [--tray]` | `workbench_lib::run()` | Tauri 窗口 + 系统托盘常驻 |
| MCP Server | `--mcp` | `workbench_lib::mcp::run_stdio()`（tokio runtime） | stdio 独立进程，供 AI agent 拉起 |
| 演示数据 | `--seed-demo` | `workbench_lib::seed_demo_cli()` | 注入《星屑旅人》演示数据后退出 |
| 隔离探针 | `--isolation-probe` | `main.rs` 最早分支 | 只打印 `WORKBENCH_ISOLATION_V1` + 解析根；不打开 DB、不写文件（测试能力闸） |

启用 `desktop-review` 编译特性时，隔离探针额外报告 `WORKBENCH_REVIEW_V1`。其他启动模式会在接触数据库、备份或日志之前检查入口版本、数据根目录、数据库、Pi 与 WebView2 目录。缺失或不匹配时返回 78。正式构建默认关闭此特性。隔离验收包使用 [trial-launch.mjs](../../scripts/trial-launch.mjs) 为 sample 和 empty 分开提供环境。样例仅在新目录中经 MCP 创建，重开时保留用户修改。

两种主要模式（GUI / MCP）**可同时运行**，共享同一 SQLite（WAL 并发），互不依赖对方常驻。正式构建无需随包 Node 或 Pi SDK，验收启动器与日用程序的区别见 [开发指南](./dev-guide.md)。

```
main.rs
 ├─ --isolation-probe → db::data_root()/db_path() 仅打印（无副作用）
 ├─ --mcp        → mcp::run_stdio()      （tokio 运行时，stdio）
 ├─ --seed-demo  → seed_demo_cli()       （一次性 CLI）
 └─ 默认          → lib::run()            （Tauri GUI + 托盘）
```

---

## 2. 分层与依赖方向

```text
主窗口 main                               外部 AI 客户端
  9 个业务/设置视图 + 1 个只读插件宿主         │
  api.js 统一封装 invoke                     │ stdio
  │                                          │
  ▼                                          ▼
Tauri 注册表（94 个命令）                   mcp/mod.rs（42 个工具、7 个资源）
  │                                          │
  └──────────────────┬───────────────────────┘
                     ▼
             domain/ 领域规则与事务
  todos / decisions / quick_notes / boards / projects
  milestones / report / period / event_stream / links
  skills / plugins / settings / 历史数据兼容
                     │
                     ▼
          db/ 短连接、迁移与 SQLite WAL
          export/ 派生 Markdown 与备份文件
```

**依赖方向单向向下**：视图 → 接口 → 领域 → 存储。领域层不反向依赖接口层。

---

## 3. 模块树与职责（`src-tauri/src/`）

```
main.rs            三模式分发入口 + `--isolation-probe`（无 DB 副作用隔离能力探针）
lib.rs             GUI 入口、94 个命令、窗口恢复与托盘、滚动备份、修订号监听、提醒
commands.rs        83 个普通 Tauri 命令
skill_commands.rs  5 个 Skill 审校命令
backup.rs          完整备份/恢复：一致快照、JSON 包、恢复 journal/回滚、升级前备份、预览
backup_commands.rs 5 个完整备份/恢复 GUI 命令（仅可信 main 窗口；异步/后台）
startup.rs         Windows 当前用户登录项、每个工作空间的主窗口唤回
tray.rs            系统托盘（菜单 + 左键显示 + 「今天」跳转事件）
db/
  mod.rs           路径解析（WORKBENCH_DB_PATH > WORKBENCH_DATA_DIR > 平台数据目录）/ 统一数据根 data_root / 短连接+PRAGMA / open_initialized(重试) / today·now_ts·new_id / done_at 无歧义归一
  migrate.rs       V1–V9 增量迁移（V8：Pi/授权/审批与旧通道退出；V9：恢复批次、条目与执行记录恢复字段）+ user_version 版本管理
  seed.rs          默认 4 板块（IMMEDIATE 事务）+ 演示数据注入
domain/
  mod.rs           模块声明（「一个概念只有一个家」）+ 可组合事务 with_immediate_tx（外层无事务= BEGIN，已有= SAVEPOINT）
  model.rs         DTO（前端/MCP/导出共享线格式；V8 增 Pi 会话/历史/审批 DTO）
  boards.rs        板块 CRUD / 归档 / 排序 / 进度（manual 优先，否则完成率）
  todos.rs         待办 CRUD / 三态写入（set_status·set_done 互调 + toggle 原子）/ backlog / 排期 / 保留旧指派字段
  todos/focus.rs   工作接续查询，分别提供当天排期、截止窗口和进行中任务
  quick_notes.rs   随手记 CRUD / 按日期 / 关键词·板块·区间检索（LIKE 转义 + LIMIT）
  decisions.rs     待决定三态状态机 / 随手记转化 / resolve 生成 backlog（继承 project）/ 来源类别（V7）/ 可组合事务（V8）
  milestones.rs    里程碑 CRUD / 达成
  report.rs        A 层聚合（唯一定义）+ B 层只追加 + get_day + list_completions
  period.rs        周期 key ↔ 日期区间（ISO 周，周一起）
  event_stream.rs  全景事件流（6 类事件合并）+ pano_summary + pano_gantt（时间条，双模式）
  projects.rs      项目 CRUD / 归档 / 排序 / 删除守卫（V2）
  links.rs         链接文件夹 + 链接条目（URL 白名单校验，V2）
  agents.rs        旧名册领域逻辑，MCP 仅返回历史摘要
  agent_tasks.rs   旧任务记录、状态查询与取消
  agent_dispatch.rs 历史角色摘要和旧版测试逻辑，生产无派发入口
  sessions.rs      旧会话与来源追溯
  messages.rs      旧消息记录
  skills.rs        skill 体系：目录扫描 / 元信息解析 / 索引·概览渲染 / 首启种子（只读面）
  plugins.rs       P2 插件加载器（只读）
  settings.rs      settings 键注册表 + 校验器 + MCP 只读白名单 + 主窗口状态解析
  secrets.rs       历史 BYOK 兼容代码，主窗口不提供设置入口
agents/            旧 CLI/HTTP 通道，生产不启动
pi/                保留与旧记录兼容的领域能力，模型宿主已退役
  commands.rs      注册 get_change_revision，另为备份和 Skill 命令提供主窗口校验函数
  revision.rs      读取 change_revision，供外部更新同步
  maintenance.rs   备份、恢复和全量 JSON 的跨进程维护门
  cancel.rs        外部 MCP 取消旧版未结束的任务，事务内清理关联状态
  paths.rs         旧数据路径，供备份和历史数据兼容
```

<details>
<summary>历史模块分工 · 0.2.x 及更早版本</summary>

> 下列旧注释仅解释存量字段与历史测试，调度、授权、密钥配置和模型通信均已从日用入口撤下。

> ```text
>   secrets.rs       旧 BYOK API 密钥存取（OS 凭据管理器；Pi 凭据不再走这里）
> agents/            （V3，V8 生产停用）旧 agent harness 适配器层：cli/http 代码保留，scheduler 不再启动、不注册适配器
> pi/                （V8）Pi 受管宿主：runtime/manifest 校验、ACL、stdio 协议、单许可调度、审批/授权/幂等台账
>   runtime.rs       随包 Node + SDK 定位/核心哈希/版本校验（release manifest 摘要固定在二进制）
>   acl.rs           auth-dir ACL 收紧 + Get-Acl 复核 + reparse point 拒绝
>   host.rs          子进程启动/握手/NDJSON 应答与事件分发/stderr 脱敏/kill
>   scheduler.rs     单全局许可 + pi_turns FIFO + 审批让出/恢复 + 重启中断 + 任务终态撤权
>   approvals.rs     approval_requests 不可变快照 + pending 唯一 + CAS 决议
>   grants.rs        session_grants 普通 scope（todos|decisions|reports）
>   executions.rs    tool_executions 幂等键/参数指纹/结果 CAS
>   turns.rs         pi_turns 索引 + 队列输入文件 + 取消/中断/恢复
>   tools.rs         业务工具桥（query/resource/写入/删除/派发）+ 系统提示
>   dispatch.rs      派发请求/审批通过/拒绝/任务撤权 + 同待办活动任务原子约束
>   history.rs       历史合并/归档一次摘要/导出/消息转待办/手动继续
>   maintenance.rs   跨进程维护门闩（完整备份/恢复、全量 JSON 接线）
>   recovery.rs      人工核对批次/条目、原生与业务台账比对、结果补送、幂等继续
>   recovery_host.rs  原生恢复协议适配；不重放已提交业务操作
>   cancel.rs        取消/终态收敛；停止确认后才释放原生维护许可
>   native.rs        完整原生消息读取与索引关联校验
>   manager.rs       受管 Host/凭据配置与生命周期缓存
>   stream.rs        按会话/轮次/事件序号读取流片段
>   revision.rs      跨进程 change_revision 只读
>   commands.rs      21 个 Pi GUI 命令（审批/授权/派发/凭据/历史/流式/人工核对）
> ```

</details>

```text
export/
  markdown.rs      Markdown 导出（派生层）：render_report / export_period / export_chain_for_date / export_after_dates
  json.rs          旧 export_all_json 兼容入口（export_all_snapshot）；完整 JSON 走 backup::create_backup(kind=json)
reminder/
  scheduler.rs     GUI 内 60s 定时：DDL 到期/逾期提醒 + 每日 23:50 兜底导出
mcp/
  mod.rs           MCP Server（rmcp 3.5.1）：42 工具 + 7 resource + run_stdio
```

---

## 4. 双模式运行与生命周期

### GUI 模式（`lib.rs::run`）
1. 解析 `db_path`；`setup` 内 `db::open_initialized` 完成迁移 + 默认板块——**失败不 panic 闪退**：`log_line` 落 `workbench.log` + 系统原生错误弹窗（release 无控制台，`eprintln` 不可见）+ `exit(1)`。
2. 注册通知、外部链接和系统对话框插件。
3. `.manage(AppState { db_path })` 注入状态。
4. `setup`：
   - 主窗口状态恢复：读 `settings['window.main_state']` → 校验 → 主屏优先 + `Monitor::work_area`（扣任务栏）+ DPI/外框边距纠正 → 临时有效 min_size → `set_size/set_position`（仅 main；坏值保持 tauri.conf 默认）；
   - `tray::setup` 创建托盘。主窗初始隐藏，手动启动及 `--login` 在托盘就绪后显示，`--login --tray` 静默驻留。当前 Windows 会话内按数据库路径区分 GUI，重复手动打开用命名事件唤回已有窗口。`--mcp` 和命令行工具不参与。
   - 主窗口 `CloseRequested` → 先保存窗口状态 → `prevent_close()` + `hide()`（**关窗即隐藏，托盘常驻**）；
   - 主窗移动和调整大小只更新内存缓存。最小化时读 `ui.minimize_to_tray`，缺省隐藏，设为关闭时留在任务栏。退出钩子保存窗口几何。
   - 主程序每秒检查一次修订号。变化时发送 `workbench:changed`，前端也会轮询 `get_change_revision`，按需刷新并保护草稿。
   - `reminder::scheduler::start` 启动到期提醒与报告导出。不会启动模型调度或恢复旧模型任务。
5. `generate_handler!` 注册 94 个命令（普通业务 83、变更修订号 1、Skill 审校 5、完整备份与恢复 5），调用 `build().run()`。
   - 启动初始化（迁移 / 默认板块 / skill 与插件种子 / 导出根）统一消费 `db::data_root()`；测试用 `WORKBENCH_DATA_DIR` 在首启前整体隔离。

### 托盘（`tray.rs`）
- 菜单：`打开工作台` / `今天` / `退出`；左键单击 = 显示并聚焦主窗口。
- 「今天」→ 显示窗口 + `emit("navigate:day", today)`；前端监听后跳转日视图（见 [`frontend.md`](./frontend.md)）。
- 真退出只走托盘「退出」（`app.exit(0)`）。

### MCP 模式（`mcp::run_stdio`）
- 先 `db::open_initialized`（MCP 可能先于 GUI 启动）；再 `WorkbenchMcp::new(db_path).serve(rmcp::transport::stdio())`。
- **普通业务**　外部 AI 直接读写项目、待办、决定、随手记和报告。桌面与 MCP 共用领域规则、事务和导出链。状态资源 `workbench://status` 的进行中部分读取 `todos::focus::read` 的 `doing`，与首页一致。
- **历史兼容**　名册只读，旧任务仅可追溯和取消。已撤下 `dispatch_task`、`dispatch_business_task`、`assign_todo_agent`。新任务不会进入待审批或执行队列。已经连接旧版的客户端需重连后读取新工具清单。

### 完整备份 / 启动恢复接线（2026-10-21）

- `db::open_initialized` 先 `backup::recover_pending_restore`：存在未完成 restore journal 时先回滚；失败直接拒绝打开，不继续迁移。
- 随后用 `connect(path)` 的 shared guard 块探测 `user_version`，块结束即 drop；**不持 guard 跨备份生命周期**。
- 仅当 `0 < current < LATEST_VERSION` 时，在任何 migration 前调用 `backup::pre_upgrade_backup`；失败阻止升级。新空库（0）与当前版本不生成升级前包，当前版本重开不重复备份。
- 完整备份/恢复、全量 JSON 共用 `pi/maintenance` 的空闲等待与跨进程写入门；恢复 journal 未清理时普通维护入口 fail closed。
- 恢复期间任何普通 `connect` 先被 access 门阻断，不创建/改 PRAGMA 新库；新库首次打开仍走原有初始化重试。

### 内置助理的历史边界

0.3.0 不再调度会话，也不会因看板状态变动自动派发工作。旧配置和记录按原数据结构保留。旧模型授权不会变成外部 MCP 的权限。Skill 修订仍需在主窗口人工核对。

<details>
<summary>展开 0.2.x 模型调度和 V3 兼容行为</summary>

> 这是旧版行为记录。不要在新版启动流程中据此创建会话、审批、调度线程或工作目录。

> ### Pi 受管宿主调度（`pi/scheduler.rs`，V8）
>
> - **只运行在 GUI 常驻进程内**；一个全局模型执行许可（`Mutex`），chat 与业务任务共用，
>   严格按 `pi_turns.seq` FIFO。MCP / `--seed-demo` 进程不启动它。
> - 每轮：取最小 seq 的 queued 轮次 → CAS 认领 → ensure 原生会话 → `prompt` → 读事件到 `settled`；
>   事件按 `session_id/turn_id` 二次过滤，旧轮迟到事件丢弃。
> - 工具需要审批：`pi/approvals` 持久化完整快照 → 轮次 `awaiting_approval` → **释放许可返回**；
>   GUI 批准后调度器重新取得许可才回 `tool_result`，不会同时跑两个模型。
> - 重启：`running`/`awaiting_approval` 轮次 → `interrupted`，待审批请求保留；queued 未开始按批准计划保留；
>   **不自动重发 prompt、不重放工具**。终态写入全部 CAS。
> - 业务工具桥（`pi/tools.rs`）按真实 domain 执行：查询直达；普通写入查 `session_grants`；
>   删除/派发逐次审批；`tool_executions` 与业务写入同事务幂等（同 call id 不同参数拒绝）。
> - 旧 `agents/scheduler.rs` 生产不注册适配器、不启动循环；旧 agent 行停用留档，只读历史。
>
> ### 旧 agent 调度循环（`agents/scheduler.rs`，V3，V8 起生产停用）
>
> - 代码保留供历史/测试；`lib.rs setup` 只注入一个空 `SchedulerHandle` 供既有取消命令做 DB 收敛，
>   不再 spawn 轮询、不再注册 CLI/HTTP 执行器。旧未完成任务由启动收敛标 `interrupted`。

</details>


### 提醒调度（`reminder/scheduler.rs`）
- `tokio::time::interval(60s)`，启动即检查一次；取数 = **due_date ≤ 今天且未完成**（2026-10-15 拍板推翻「只提醒今天到期」）：旧逾期项当天首见即提醒一次，当日到期项 `overdue_hour`（settings，默认 21）后发逾期提醒；`reminder_log` 去重；每日 23:50–23:59 兜底导出当日链路。

---

## 5. 关键架构约定

桌面端和外部 MCP 经同一组领域函数查询。任务详情以 ID 定位。写入 `update_todo` 时可附上 `expected` 任务快照，领域层在同一写事务内核对和更新，避免同秒改动被覆盖。旧客户端可省略该字段。任务详情页收到冲突后重取最新记录，用户只处理自己也改过且与外部结果不同的字段。完成任务回查由 `report::list_completions` 按 `done_at` 选择报告周期。

1. **A 层聚合唯一定义**于 `domain/report.rs::aggregate`；前端 / MCP / Markdown 导出三方调用同一函数，**无第二份实现**。
2. **B 层只 INSERT**：`report.rs` 故意不提供任何 update-content 路径，程序绝不覆盖 AI / 手写内容。
3. **单二进制双模式 + 短连接 + WAL + busy_timeout=5000**：GUI 与 MCP 进程并发读写安全。
4. **零构建链前端 + CSP**：`script-src 'self'`，无内联脚本、无 emoji 图标（见 [`frontend.md`](./frontend.md)）。
5. **软删除 + uuid + `updated_at`**：为 P2 同步预留。
6. **视图层不含业务规则**：只做数据声明与渲染；Markdown 导出是存储层的**派生能力**，业务层不感知。

---

## 6. 一次写操作的数据流

以「勾选一条待办」为例：

```
前端 day.js  →  api.toggleTodo(id)
  → invoke('toggle_todo')  →  commands.rs::toggle_todo
      → todos::toggle(conn, id)            [原子 UPDATE: done = 1 - done + CASE 收敛 done_at/status]
      → export_after(state, [start_date|"", today])
          → markdown::export_after_dates(conn, dates)   [与 MCP 侧共用的唯一实现]
              → export_all_periods_for_date(conn, d)
                  → export_period(DAY/WEEK/MONTH/QUARTER/YEAR)
                    → 文档/个人工作台/reports/{daily,weekly,monthly,quarterly,yearly}/…
                  （写操作联动链 = 日/周/月/季/年五文件；export_today 仍只日/周/月三文件）
  ← Ok(Todo) → 前端 refresh()（重绘日视图 + 日历 + A 层统计）
```

要点：
- **三态写入只有三个合法点**（`domain/todos.rs`）：`set_status` / `set_done` 是两个**语义写入点**（互调收敛，done/status/done_at 三方同步），`toggle` 是**受限第三条路径**——单条原子 UPDATE，契约「GUI 主线程串行、跨进程靠原子 SQL」（GUI 与 `--mcp` 两进程并发时读-改-写存在 lost-update 窗口）。全库其余地方直写 `todos.done/done_at/status` 由 `static-check.mjs` D7 白名单兜底（seed / migrate / report 测试夹具豁免）。
- **改期场景**同时导出变更前后 `start_date` / `due_date` / `done_at` 日期 + `today`（R7 起统一 `todos::export_dates(before, after)`，GUI / MCP 共用；避免旧周期报告文件过期）。
- **勾选 / 完成撤销 / 删除 / 恢复场景**同样走上述集合：删除用 before（after 为空），恢复用 after，完成撤销同时覆盖旧/新 `done_at` 日。
- MCP 侧写工具调**同一个** `export::markdown::export_after_dates`，失败日志按入口分口径（GUI → `workbench.log`，MCP → stderr）。

---

## 7. 前端视图层（概述）

`src-ui/js/views/` 设有 `pano`、`decisions`、`calendar`、`day`、`project`、`board`、`pool`、`report`、`settings` 九个内置视图，另有 `plugin` 只读宿主。待决定位于全景之后。灵感池以随手记为主，可以把问题送到独立的决定视图。日视图由日期导航进入。
全局单例：`window.App`（状态+路由）、`window.U`（工具）、`window.Views`（视图注册表）、`window.api`（invoke 封装）、`window.Dialog`（应用内对话框）、`window.ICO`（SVG 图标）。
详见 [`frontend.md`](./frontend.md)。

---

## 8. 扩展点与落地清单

**新增一个领域概念**（例：新增「装备系统」）需改动的文件：
1. 先在 `data-model.md` 确定字段和迁移规则，再在 `db/migrate.rs` 追加迁移。已有版本保持不变。
2. `domain/model.rs`：加 DTO；
3. `domain/<概念>.rs`：加业务函数；
4. `commands.rs` + `lib.rs`：加命令 + 注册；
5. `mcp/mod.rs`：加工具（可选）；
6. `src-ui/js/api.js` + 新视图/视图改造；
7. 文档同步本文、`commands-api.md` 与 `frontend.md`。MCP 变更同时更新 `mcp-api.md` 并重新生成接口参考候选。

**本地插件**　`domain/plugins.rs` 扫描插件目录并解析 `manifest.json`。默认目录为 `文档/个人工作台/plugins`，可通过 `plugins.dir` 覆盖。侧栏为有效的自装插件添加入口，内置 `hello-world` 示例保留在插件页。选中插件后，`read_plugin_entry` 读取入口 HTML，在受限 `sandbox` iframe 中以 `srcdoc` 加载。

---

## 9. 权威性声明

- 本文描述分层、职责、运行模式与数据流。
- 表结构见 [`data-model.md`](./data-model.md)（唯一事实源）；命令签名见 [`commands-api.md`](./commands-api.md)；MCP 参数见 [`mcp-api.md`](./mcp-api.md)。
