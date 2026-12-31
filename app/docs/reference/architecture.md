# 架构与模块边界

> status: active
> updated: 2026-12-31


> **0.7.1**　工作台只有主窗口 `main`。外部 AI 经独立的 `--mcp` 入口查询和维护业务。桌面保留提醒、托盘、变更同步及备份，不启动内置助理、会话窗口、模型执行队列或模型凭据服务。
> 本文描述 `app/` 的分层、模块职责、运行模式和数据流。
> 相关：[`data-model.md`](./data-model.md) · [`commands-api.md`](./commands-api.md) · [`mcp-api.md`](./mcp-api.md) · [`frontend.md`](./frontend.md)

---

## 团队与个人的边界

`team-server` 是独立的局域网服务。它从论坛确认成员身份，并用独立库维护团队项目、任务、分工和事件。其地址、运行账号、数据库和授权不与个人同步服务共用。运行方式见[团队服务](./team-service.md)。

独立入口 `workbench --team-mcp <委托编号>` 在个人程序启动前分流。它只会取得对应项目委托和该委托的本机许可，不从个人工作台取得数据库连接，也不加载个人工具。服务核对父会话、论坛授权、项目和动作，再决定是否返回资料或提交工作。与成员令牌、其他委托以及个人 `--mcp` 分开。错误或混合团队参数会直接退出。详见[团队资料与委托](team-materials.md)。

主窗口 `Views.team` 通过 `TeamDesk` 请求快照，经 `workspace_team` 交给 `src-tauri/src/team`。原生端持有令牌并验证会话代号，不接收任意请求路径。写入使用请求编号，失败时核对最新快照。团队页关闭后停止该页轮询。任务和项目仅按编号关联，外部内容以文本显示。其他视图由 `TeamPersonal` 维护独立刷新。个人页面优先呈现本地结果，不等待论坛响应。本人任务快照、私稿及未送达提交在[本机团队私人记录](data-model.md#本机团队私人记录)中保存，不在个人数据库或托管的文件目录里。完整备份与恢复若发现托管目录和该私有根重叠会拒绝继续。

## 1. 桌面与无界面构建

桌面程序 `src-tauri` 和无界面服务端 `server` 分别持有 Cargo 清单、锁文件和程序入口。两个宿主通过 Cargo 的本地路径依赖引用下列库。每个库都有自己的清单、锁文件和单测，可以脱离两个宿主编译。

| 包 | 共享内容 | 依赖方向 |
|---|---|---|
| `workbench-core` | 业务模型、领域规则、SQLite 迁移、报表渲染、同步协议与记录校验 | 不依赖宿主、Tauri 或 MCP |
| `workbench-mcp` | 37 个工具的参数和调用、读写标注、7 个资源模板、URI 解析、错误分类 | 依赖 `workbench-core` 与 rmcp，宿主实现 `Host` 和 `SkillSource` |

仅需数据库的查询直接接收 `&Connection`。需要业务时钟或会话校验的操作借用 `db::Context`，其生命周期受连接及访问锁约束。桌面使用本地时钟，可校验历史会话。服务端固定 UTC+8，拒绝历史会话指针。外层事务存在时，领域写入使用保存点。宿主角色由传入的类型和实例决定，同一进程可同时使用两种时钟。平台接口继续使用 `cfg(windows)` 或 `cfg(unix)`。

`server` 默认启用 `unix-service`，在 Linux 通过 Unix 套接字接入 MCP，数据保存在服务端本地磁盘。Windows 可在 `app/server` 执行 `cargo test --locked --no-default-features` 检查服务端存储及适配器。两个共享库的独立测试命令见[开发指南](./dev-guide.md)。发布前还需在 Linux 运行默认 `cargo test --locked` 验证守护进程构建和 Unix 备份轮转，详见[自托管说明](./self-hosting.md)。

同一个可执行文件（`workbench.exe`）由 `main.rs` 按参数分六种模式。

| 模式 | 启动方式 | 入口 | 说明 |
|---|---|---|---|
| GUI（默认） | 无参数或 `--login [--tray]` | `workbench_lib::run()` | Tauri 窗口 + 系统托盘常驻 |
| MCP Server | `--mcp` | `workbench_lib::mcp::run_stdio()`（tokio runtime） | stdio 独立进程，供 AI agent 拉起 |
| 团队 MCP | `--team-mcp <委托编号>` | `workbench_lib::team_stdio()` | 仅用本人授权的项目和动作，不打开个人数据库 |
| 同步管理 | `--sync-admin` | `sync::maintenance_cli()` | 本机操作员从标准输入提交一次设备管理请求。不提供业务写入或冲突正文读取 |
| 演示数据 | `--seed-demo` | `workbench_lib::seed_demo_cli()` | 注入《星屑旅人》演示数据后退出 |
| 隔离探针 | `--isolation-probe` | `main.rs` 最早分支 | 只打印 `WORKBENCH_ISOLATION_V1` + 解析根；不打开 DB、不写文件（测试能力闸） |

个人 MCP 的 `team_connection` 仅在本机读取登录是否有效及到期时间，不联网确认令牌，不返回成员、团队或凭据。`open_team` 经主窗口逐次确认后走正常导航，仅可建议 HTTPS 根地址。核对地址、登录和项目授权由本人在团队页完成。详见 [MCP 接口](./mcp-api.md)。

启用 `desktop-review` 编译特性时，隔离探针额外报告 `WORKBENCH_REVIEW_V1`。其他启动模式会在接触数据库、备份或日志之前检查入口版本、数据根目录、数据库、Pi 与 WebView2 目录。缺失或不匹配时返回 78。正式构建默认关闭此特性。隔离验收包使用 [trial-launch.mjs](../../scripts/trial-launch.mjs) 为 sample 和 empty 分开提供环境。样例仅在新目录中经 MCP 创建，重开时保留用户修改。

两种主要模式（GUI / MCP）**可同时运行**，共享同一 SQLite（WAL 并发），互不依赖对方常驻。正式构建无需随包 Node 或 Pi SDK，验收启动器与日用程序的区别见 [开发指南](./dev-guide.md)。

### 自托管同步

默认没有连接。用户配对并确认预览后，`src/sync` 的后台线程随 GUI 启动。每个数据路径的桌面实例独占登录任务，手动操作和后台交换还共用一把跨进程文件锁。只有托盘或窗口运行时才自动同步。独立桌面 MCP 与旧连接的业务写入由 V10 触发器在本地事务中捕获，暂停和离线也能记录。服务端单独运行，不依赖桌面。

1. `network.rs` 使用 HTTPS。设备凭据放在 Windows 凭据管理器，凭据与当前数据文件路径、空间、代次、设备编号、服务器地址及信任根绑定。地址和公开证书留在同目录的设备配置文件，不在业务数据中。
2. `sync/mod.rs` 在确认启用前完成本机完整备份及回读。`pairing.rs` 负责预览和核对内容是否改变，`reconcile.rs` 计算需要隔离的关联记录。`engine.rs` 在写事务内重算预览，确认后应用本次比对结果、启用变更捕获。空服务端的首批内容同时固定。网络传输期间不持有写事务。重试时先查回执。本机回执到达前新增的编辑保留待发。
3. 每轮先拉取固定上界内的完整事务。按页原子提交可见数据、冲突草稿、已确认基线及连续游标。服务端检查上传所基于的版本和已读取上界，过期就返回重读提示。推送成功后再次拉取。工作台沿用本地变更通知刷新视图。
4. 同源历史选择先在预览副本计算，确认后才更改实际行。服务端尚未释放的历史引用保留原始基线，按原版本排入待发。两端在同一事务中先释放来源，再写主关联，提交前复查唯一性和归属。人工补认的派生关系在应用快照后写入并回读，避免本轮隔离误收任务。
5. `records.rs` 是双端共用的九类字段白名单。各端的 WAL 与数据库独立，旧会话及设备字段留在原端。单机恢复会断开原绑定，以免复制凭据或自动发送旧队列。详见[自托管说明](./self-hosting.md)及[数据模型](./data-model.md)。

```
main.rs
 ├─ --isolation-probe → db::data_root()/db_path() 仅打印（无副作用）
 ├─ --team-mcp   → team_stdio() （本人委托、独立入口）
 ├─ --mcp        → mcp::run_stdio()      （tokio 运行时，stdio）
 ├─ --sync-admin → sync::maintenance_cli() （单次设备管理）
 ├─ --seed-demo  → seed_demo_cli()       （一次性 CLI）
 └─ 默认          → lib::run()            （Tauri GUI + 托盘）
```

---

## 2. 分层与依赖方向

```text
主窗口 main                               外部 AI 客户端
  9 个业务/设置视图 + 1 个插件宿主         │
  api.js 统一封装 invoke                     │ stdio
  │                                          │
  ▼                                          ▼
Tauri 注册表（117 个命令）                   mcp/mod.rs（49 个工具、9 个资源）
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

桌面主路径是视图 → 接口 → 领域 → 存储。桌面接口负责窗口身份、取连接、适配参数和提交后的派生操作。领域代码可以依赖数据库、时间与领域内的其他模块，不经 Tauri 命令或 MCP 工具相互调用。桌面与服务端分别装配数据访问策略。修改共享库后，先运行库内测试，再分别验证两个宿主。

| 服务端入口 | 负责的工作 | 复用的代码 |
|---|---|---|
| `server/src/api.rs` | 处理配对和设备同步，校验设备、空间和代次。HTTPS 路由不提供 MCP 工具 | 协议类型和记录白名单来自 `workbench-core/src/records.rs` |
| `server/src/approved.rs` | 仅提供管理员启用的只读流程模板 | 状态由共享的 `domain/overview.rs` 渲染，服务端不扫描桌面个人目录 |
| `server/src/mcp.rs`、`server/src/tool_tx.rs` | 按工具声明选择访问模式。读取在只读快照内检查空间状态，写入用立即事务处理请求编号与回执 | `workbench-mcp/src/tools.rs` 定义共享工具，`server` 仅为写工具追加 `request_id` |
| `server/src/store.rs` | 接受上传、校验上界与对象版本、写日志和回执、按游标提供事务页 | `workbench-core/src/records.rs`、`domain/relations.rs` 约束投影和归属，服务端没有桌面冲突草稿界面 |

---

## 3. 模块树与职责

### 共享库

```text
workbench-core/src/
  db/clock.rs      时间格式、时间戳规范化、本地和 UTC+8 时钟
  db/context.rs    借用数据库和时钟，接受可选的会话校验函数
  db/migrate.rs       V1–V12 增量迁移、旧数据保护及 user_version 管理
  records.rs       协议类型、同步字段投影、变更校验和基线
  markdown.rs      从一致快照生成报告文本，定义写后变更类型
  domain/
    mod.rs           组合读快照 with_read_snapshot、写事务 with_immediate_tx 及嵌套保存点
    relations.rs     有效归属与历史引用，统一检查删除、撤销、同步投影的关联
    model.rs         共享业务 DTO 与序列化字段
    boards.rs        板块事务写入 / 快照冲突检查 / 归档 / 排序 / 进度（manual 优先，否则完成率）
    todos.rs         待办读写入口、状态与排期校验、保留旧指派字段
    todos/query.rs   日期列表、区间查询、未排期列表与计数、提醒用的到期查询
    todos/ordering.rs 看板按可见位置校验并重排，改备注不触发位置冲突
    todos/focus.rs   工作接续查询，分别提供当天排期、截止窗口和进行中任务
    quick_notes.rs   随手记 CRUD / 按日期 / 关键词·板块·区间检索与时间游标续读
    decisions.rs     待决定三态状态机 / 随手记转化 / resolve 生成 backlog（继承 project）/ 来源类别（V7）/ 可组合事务（V8）
    milestones.rs    里程碑 CRUD / 达成
    report.rs        A 层聚合（唯一定义）+ B 层只追加 + get_day + list_completions
    period.rs        周期 key ↔ 日期区间（ISO 周，周一起）
    event_stream.rs  全景事件流（6 类事件合并）+ pano_summary + pano_gantt（时间条，双模式）
    projects.rs      项目 CRUD / 归档 / 排序 / 删除守卫（V2）
    links.rs         链接文件夹 + 链接条目（URL 白名单校验，V2）
    overview.rs    当前项目、焦点、日历和事件流的概览文本
workbench-mcp/src/
  lib.rs           Host、Business 和错误码
  params.rs        工具参数、列表和分页包装
  tools.rs         共享工具实现和读写属性
  resources.rs     模板、URI 路由和 SkillSource 接口
```

### 桌面宿主（`src-tauri/src/`）

```
main.rs            六种运行模式分发，`--isolation-probe` 不打开数据库
lib.rs             GUI 入口、117 个命令、窗口恢复与托盘、滚动备份、修订号监听、提醒
commands.rs        84 个命令（业务与设置 76、版本更新 6、多端同步 1、团队 1）
commands/workspace.rs  6 个工作空间、插件与执行记录命令
commands/materials.rs  11 个项目资料命令，批量读取目录、链接与其他设备路径标识
commands/reselect.rs   1 个命令，可信主窗口原生文件重选、限定委托和 MCP 申请，复用项目资料的写入守卫
desktop/grant.rs       可信窗口签发的短时单次许可，独立于副本和资料，按当前库、动作和完整范围匹配
desktop.rs         2 个命令，get_change_revision 与 review_mcp_action，校验主窗口身份和来源
skill_commands.rs  8 个 Skill 相关命令
backup.rs          完整备份/恢复：一致快照、JSON 包、恢复 journal/回滚、升级前备份、预览
backup_commands.rs 5 个完整备份/恢复 GUI 命令（仅可信 main 窗口；异步/后台）
startup.rs         Windows 当前用户登录项、每个工作空间的主窗口唤回
tray.rs            系统托盘（菜单 + 左键显示 + 「今天」跳转事件）
db/
  mod.rs           路径解析（WORKBENCH_DB_PATH > WORKBENCH_DATA_DIR > 平台数据目录）/ 统一数据根 data_root / 短连接+PRAGMA / open_initialized(重试) / today·now_ts·new_id / done_at 无歧义归一
  access.rs        数据文件共享访问和独占切换
  revision.rs      读取触发器维护的 change_revision
  maintenance.rs   备份、恢复和全量 JSON 的跨进程维护锁
  seed.rs          新装仅写初始化标记，板块留空。显式注入演示数据时才按需创建四个演示板块
domain/
  mod.rs           接入共享领域，组合桌面专属模块
  model.rs         共享 DTO 入口和旧助理、插件、会话的本机类型
  todos.rs         接入共享任务规则，保留旧版指派逻辑
  agents.rs        旧名册领域逻辑，MCP 仅返回历史摘要
  agent_tasks.rs   旧任务记录、状态查询与取消
  agent_dispatch.rs 历史角色摘要和旧版测试逻辑，生产无派发入口
  sessions.rs      旧会话与来源追溯
  messages.rs      旧消息记录
  skills.rs        skill 体系：目录扫描 / 元信息解析 / 索引·概览渲染 / 只读帮助与可选模板
  plugins.rs       P2 插件加载器（只读）
  settings.rs      settings 键注册表 + 校验器 + MCP 只读白名单 + 主窗口状态解析
  secrets.rs       历史 BYOK 兼容代码，主窗口不提供设置入口
sync/
  mod.rs           启用前备份、确认与解绑、后台同步协调
  network.rs       网络传输、信任配置与设备凭据
  pairing.rs       桌面端预览、内容核对与变更清单
  recovery.rs      历史来源核对、选择主关联、显式补认行动及回读
  reconcile.rs     首次核对与增量回放共用的冲突和依赖分析
  engine.rs        发送批次、接收事务、草稿与冲突处理
  file_origin.rs   文件路径在接收、回退与选择草稿时的来源标记
agents/            旧 CLI/HTTP 通道，生产不启动
pi/                保留与旧记录兼容的领域能力，模型宿主已退役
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
  markdown.rs      使用共享渲染器，负责导出目录、文件写入和手动今日导出
  markdown/refresh.rs 桌面与本机 MCP 共用的写后刷新规则，按周期类型和键去重
  json.rs          旧 export_all_json 兼容入口（export_all_snapshot）；完整 JSON 走 backup::create_backup(kind=json)
reminder/
  scheduler.rs     GUI 内 60s 定时：DDL 到期/逾期提醒 + 每日 23:50 兜底导出
mcp/
  mod.rs           本机连接与来源、37 项共享工具和 5 项本机工具的路由、run_stdio
```

---

## 4. 双模式运行与生命周期

### GUI 模式（`lib.rs::run`）
1. 解析 `db_path`；`setup` 内 `db::open_initialized` 完成迁移和初始化标记——**失败不 panic 闪退**：`log_line` 落 `workbench.log` + 系统原生错误弹窗（release 无控制台，`eprintln` 不可见）+ `exit(1)`。
2. 注册通知、外部链接和系统对话框插件。
3. `.manage(AppState { db_path })` 注入状态。
4. `setup`：
   - 主窗口状态恢复：读 `settings['window.main_state']` → 校验 → 主屏优先 + `Monitor::work_area`（扣任务栏）+ DPI/外框边距纠正 → 临时有效 min_size → `set_size/set_position`（仅 main；坏值保持 tauri.conf 默认）；
   - `tray::setup` 创建托盘。主窗初始隐藏，手动启动及 `--login` 在托盘就绪后显示，`--login --tray` 静默驻留。当前 Windows 会话内按数据库路径区分 GUI，重复手动打开用命名事件唤回已有窗口。`--mcp` 和命令行工具不参与。
   - 主窗口 `CloseRequested` 先保存窗口状态。Windows 用 `prevent_close()` 和 `hide()` 隐藏，Linux 正常关闭退出。
   - 两端最小化都交给系统，Windows 保留任务栏入口。移动和调整大小只更新正常窗口的内存缓存。退出钩子保存窗口几何。
   - 主程序每秒检查一次修订号。变化时发送 `workbench:changed`，前端也会轮询 `get_change_revision`，按需刷新并保护草稿。
   - `reminder::scheduler::start` 启动到期提醒与报告导出。不会启动模型调度或恢复旧模型任务。
5. `generate_handler!` 注册 117 个命令（分组见[命令参考](./commands-api.md)），调用 `build().run()`。
   - 启动初始化（迁移 / 初始化标记 / 插件种子 / 导出根）统一消费 `db::data_root()`；测试用 `WORKBENCH_DATA_DIR` 在首启前整体隔离。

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
- 连接时先设 SQLite 等待时间，再启用 WAL。探测版本后需要升级才释放共享访问锁并成包。首次建库并发执行迁移时，在立即事务内复核版本。SQLite 忙或锁定时有限重试连接、初始化及事务开始操作。首次连接探测与初始化还会重试短暂的只读错误。业务回调、提交和维护操作不会重放。
- 普通完整包、JSON 包、升级前与恢复前完整包共用流式写入。对编码后 JSON 执行 1 GiB 上限，临时包落盘后核对长度及 SHA-256，校验内嵌数据库和文件清单，通过后原子替换并回读目标。失败阻止后续升级或恢复。
- 仅当 `0 < current < LATEST_VERSION` 时，在任何 migration 前调用 `backup::pre_upgrade_backup`；失败阻止升级。新空库（0）与当前版本不生成升级前包，当前版本重开不重复备份。
- 完整备份、恢复、全量 JSON 共用 `db/maintenance` 的空闲等待与跨进程写入门。恢复 journal 未清理时拒绝普通维护。当前桌面窗口校验和变更监听均独立于已退役的助理宿主，备份仍兼容历史会话文件。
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


### 桌面更新（`updater.rs`）

提醒循环只用当轮连接读取开关和上次检查时间。默认开启，距上次尝试满 24 小时才提交短时异步任务，手动检查共用互斥锁。不新增线程或常驻 HTTP 客户端，网络等待期间释放数据库连接。失败也记录检查时间。前端启动和打开设置时只读本机状态，调度器首轮按相同条件判断是否联网。设置键见[数据模型](data-model.md#27-settings--设置键值)。

- 原生端匿名请求 `https://api.github.com/repos/Wuzuizuiyan/personal-workbench/releases?per_page=20`，不发送本机插件列表、个人同步或团队凭据。按本机审批指纹取得已启用插件，忽略草稿和预发布。桌面仅认 `vX.Y.Z`，插件分别认 `workflow-v`、`retrospective-v`、`library-v` 加三段数字。按数值选择包含对应平台包或同名同版 ZIP 和 `SHA256SUMS.txt` 的最高新版。
- 缓存与源、平台、桌面和已启用插件版本对应。匹配时带 `If-None-Match`，304 不读正文。检查结果与时间、ETag 同事务保存，发出 `workbench:updates`。检查不下载附件。
- 确认后重新核对来源、同一标签路径、重定向域名和单段文件名。先取清单，再流式写入系统下载目录中的独立子目录，校验通过才将 `.part` 原子改名。Windows 启动安装器，Linux 请求打开目录，插件保留 ZIP，审批仍由本人完成。校验值来自同一 Release，不能独立证明发布者身份。
- 仅测试或调试构建接受 `WORKBENCH_UPDATE_API_BASE=http://127.0.0.1:端口`，自动追加上述 API 路径与查询参数。模拟附件和跳转均须同源，文件只写系统临时目录下的 `workbench-update-test`，不启动程序。正式构建忽略此变量。

### 提醒调度（`reminder/scheduler.rs`）
- 启动时立即检查，此后每 60 秒检查一次。只查询截止日不晚于今天的未完成任务。今天到期的任务先发到期提醒，到 `overdue_hour`（默认 21 时）后再发逾期提醒。更早到期的任务在当天首次检查时发逾期提醒。每日 23:50–23:59 兜底导出当日链路。
- 每轮在 `tokio::task::spawn_blocking` 中串行处理，调度器等待整轮结束，跳过错过的周期。提醒直接调用 `notify_rust::Notification::show`，等待 Windows WinRT 或 Linux D-Bus 返回。Tauri 通知插件的桌面 `show` 只表示已安排后台任务，不能据此登记发送成功。
- 平台发送接口返回成功后，才按任务、日期和提醒类型写入 `reminder_log` 去重。成功表示平台接受请求，不保证用户看到通知。发送失败记日志且不写回执，下轮复查。查询或写回失败也记日志。写回遇锁只重试插入，若最终未能写入，后续轮次可能再次发送。

---

## 5. 关键架构约定

桌面端和外部 MCP 经同一组领域函数查询。任务详情以 ID 定位。桌面命令 `update_todo` 必须传入 `expected` 任务快照。外部 MCP 的同名工具仍允许省略该参数。传入快照时，领域层在同一写事务内核对和更新，避免同秒改动被覆盖。任务详情页收到冲突后重取最新记录，用户只处理自己也改过且与外部结果不同的字段。完成任务回查由 `report::list_completions` 按 `done_at` 选择报告周期。

任务列表使用 `todos::TodoQuery` 组合日期范围、是否附带未排期、板块、项目、会话与关键词，区间两端同时存在或同时省略。区间只匹配开工日，附带未排期时包括所有未排期记录。日历与日视图保留各自查询，开工日为空的记录按截止日入格。未排期列表与角标共用条件，包括已完成的记录。

1. **A 层聚合唯一定义**于 `domain/report.rs::aggregate`；前端 / MCP / Markdown 导出三方调用同一函数，**无第二份实现**。
2. **B 层只 INSERT**：`report.rs` 故意不提供任何 update-content 路径，程序绝不覆盖 AI / 手写内容。
3. **单二进制双模式 + 短连接 + WAL + busy_timeout=5000**：GUI 与 MCP 进程并发读写安全。
4. **零构建链前端 + CSP**：`script-src 'self'`，无内联脚本、无 emoji 图标（见 [`frontend.md`](./frontend.md)）。
5. **软删除与历史归属**　UUID 标识记录。同步使用已确认版本和协议投影，界面写入按操作核对原始字段或快照，不能仅靠秒级 `updated_at` 识别并发修改。上级删除不自动删除子项。保留历史关系时还要验证对端存在可供外键引用的行。
6. **视图与写入**　界面提供即时反馈。需要保护数据的前置条件在写事务中复核。桌面独有的交互限制由相应命令执行。归档项目资料的只读检查在共享写事务中执行，撤销误删和同步回放保留。两端一致的状态、归属和报告规则放在领域层。文件导出在提交后执行。

---

## 6. 一次写操作的数据流

以「勾选一条待办」为例：

```
前端 day.js、board.js、project.js、pool.js → api.completeTodo(task, !task.done)
  → invoke('complete_todo') → commands.rs::complete_todo
      → todos::transition_checked → transition（事务内比较快照并写入目标）
      → 有实际变更时传递 ReportChange::Todo { before, after }
          → markdown::refresh 收集五种周期和受影响的后继，按类型与周期键去重
              → managed::write 校验文件并调用共享渲染器
                  → 文档/个人工作台/reports/{daily,weekly,monthly,quarterly,yearly}/…
  ← Ok({ task, applied }) → 前端刷新，以实际记录为准
```

要点：
- **任务状态写入**统一走 `domain/todos.rs` 的 `transition`。桌面操作必须传入完整快照，已达到目标时保留完成时间并返回 `applied=false`，否则先核对快照再更新。跨列排序和状态同事务生效。MCP 沿用原有定向接口。`static-check.mjs` D7 约束应用层的状态写入点，种子、迁移及报告测试夹具另行处理。
- **改期场景**同时导出变更前后 `start_date` / `due_date` / `done_at` 日期 + `today`（R7 起统一 `todos::export_dates(before, after)`，GUI / MCP 共用；避免旧周期报告文件过期）。
- **勾选 / 完成撤销 / 删除 / 恢复场景**同样走上述集合：删除用 before（after 为空），恢复用 after，完成撤销同时覆盖旧/新 `done_at` 日。
- 桌面与本机 MCP 在提交后复用当前连接执行 `markdown::refresh`。任务变更取前后两份记录，里程碑按达成日期处理删除和恢复。写入日报分节刷新五类报告，其余分节只刷新自身。单文件失败不阻断其他周期，桌面记入 `workbench.log`，本机 MCP 记入 stderr。服务端不写本机派生文件。手动 `export_today` 仍只导出日、周、月。
- 历史任务变动还刷新下一期已有的周、月、季、年报。用周期末日的次日定位后继，不创建未来报告。例行刷新今天不补建缺失的后继。每份报告的环比只查询上一周期的完成数和分母，不读取上一期的分布和附录。同一任务的开工日、截止日、完成日命中同一周期时，分母只计一次。

---

报告生成时在导出根的 `.workbench-reports/` 保存按类型和周期区分的 SHA-256。桌面与本机 MCP 互斥写出，替换已有报告前校验原始字节。没有生成记录、手改、校验失败或文件来源不明均保留，显式导出提示。旧版报告不会按标题自动认领。

## 7. 前端视图层（概述）

`src-ui/js/views/` 设有 `pano`、`decisions`、`calendar`、`day`、`project`、`board`、`pool`、`report`、`settings` 九个内置视图，另有 `plugin` 只读宿主。待决定位于全景之后。灵感池以随手记为主，可以把问题送到独立的决定视图。日视图由日期导航进入。
`app.js` 创建一个 `workspace.js` 工作区和一个 `catalog.js` 目录。`window.App` 提供导航、查询和刷新。每个页面通过 `App.registerView` 取得自己的模型，跨页协作只读取 `App.readPage(name)` 和 `App.catalog` 的只读数据。`window.Views` 保存视图实例，`window.api` 封装命令调用。
导航、页面内的整页重绘和外部刷新共用 `runViewRender`，在页面内通过 `App.renderView` 调用。视图先在异步结果返回时检查本页的请求序号或筛选条件，再应用到 DOM 并返回 `true`。失败、推迟渲染或被后发请求取代时，宿主不确认本轮版本。启动目录、外部刷新和手工切换必须保护用户最新的项目选择。详见 [前端约定](./frontend.md)。

---

## 8. 扩展点与落地清单

### 修改业务能力时按影响范围选择入口

| 改动 | 核对位置 | 关键验证 |
|---|---|---|
| 增加持久字段 | 先改 [数据模型](./data-model.md)，再追加迁移，核对 DTO、查询、写入及备份恢复 | 新建库、升级、旧备份恢复，旧值无需自动猜测 |
| 修改领域规则 | 在相应 `domain` 模块处理。读多张表要考虑一致快照，读取后决定是否写入需要同一写事务。归属变化同时核对 `relations.rs` | 两连接并发、同秒写入、重复指令与回滚。失败不得留下待发记录 |
| 修改同步字段或关系 | 区分本机字段和协议字段，核对 `records.rs`、捕获触发器、合并分组与 `reconcile.rs` | 初次配对、重配、增量、恢复、回执丢失和无关修改能否继续提交 |
| 增加页面 | 在 `workspace.js` 声明本页的数据、操作和项目筛选范围。在 `index.html` 加入容器与脚本，脚本通过 `App.registerView` 注册 | 用 `workspace-test.mjs` 核对加载顺序和只读接口，用 `closeout-ui-test.mjs` 检查导航和过期响应 |
| 增加桌面操作 | 选择已有命令模块或按业务单独组织，注册到 `lib.rs`，同步 `api.js` 和 [命令文档](./commands-api.md) | 旧页面操作、未提交的编辑、迟到请求和同版本重试。影响报告时核对提交后刷新 |
| 增加 MCP 工具 | 业务工具写在 `workbench-mcp/src/tools.rs`，本机工具写在 `src-tauri/src/mcp/mod.rs`。标明读写属性。更新 [MCP 文档](./mcp-api.md)并重新生成接口参考候选 | 工具清单、只读连接、重复请求、参数冲突及失败回滚。仅桌面可用的能力不依靠操作系统名称判断 |

**本地插件**　`domain/plugins.rs` 扫描插件目录并解析 `manifest.json`。默认目录为 `文档/个人工作台/plugins`，可通过 `plugins.dir` 覆盖。侧栏为有效的自装插件添加入口，内置 `hello-world` 示例保留在插件页。选中插件后，`read_plugin_entry` 读取入口 HTML，在受限 `sandbox` iframe 中以 `srcdoc` 加载。

---

## 9. 权威性声明

- 本文描述分层、职责、运行模式与数据流。
- 表结构见 [`data-model.md`](./data-model.md)（唯一事实源）；命令签名见 [`commands-api.md`](./commands-api.md)；MCP 参数见 [`mcp-api.md`](./mcp-api.md)。

桌面 0.5.0 起支持 [本机插件扩展](./plugin-extensions.md)。用户核对后，外部客户端能读取插件说明并按已授权范围调用。主窗口提供本地设置表单，外部客户端不能提交。
