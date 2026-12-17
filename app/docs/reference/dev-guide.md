# 开发 / 构建 / 打包 / 排错指南

> status: active
> updated: 2026-12-18

> 0.3.0 只有一个主窗口，外部 AI 通过同一程序的 `--mcp` 模式访问工作台。侧栏「待决定」是独立视图。桌面已停用内置模型、会话和执行审批。
> 正式程序和安装包无需 Pi SDK、模型凭据或随包 Node。免安装验收包的独立启动器使用 Node，见 §5。
> 产品说明见[根 README](../../../README.md)，应用速查见 [app README](../../README.md)。

---

## 1. 环境要求

- **Rust**：`rust-version = "1.89"`（edition 2021；构建机 rustc 1.95 可用）。
- **系统**　Windows x64，Rust MSVC 工具链、C++ 构建工具与 Windows SDK。Tauri 2 使用 WebView2，NSIS 安装包采用 `embedBootstrapper`。
- **开发工具**　建议使用 Node.js 22.19 或更新版本及 npm，运行 Tauri CLI 和测试脚本。前端直接加载静态 HTML、CSS 和 JS。
- **依赖**　首次构建需要取得 npm、Cargo 和打包工具依赖，已有完整缓存时可复用。正式构建不下载模型 SDK，也不要求旧 `pi-runtime/runtime` 目录。

---

## 2. 目录速览

```
app/
├─ src-ui/                前端静态文件（Tauri frontendDist，零构建链）
│  ├─ index.html          主窗口
│  ├─ css/                公共样式、双风格和各视图样式
│  └─ js/                 入口、API、共享交互及 views/decisions.js 等视图
├─ src-tauri/
│  ├─ src/                Rust 后端（见 architecture.md §3）
│  ├─ Cargo.toml / build.rs
│  ├─ tauri.conf.json    窗口 / CSP / bundle 配置
│  ├─ capabilities/default.json  主窗口权限集
│  └─ icons/             图标源
├─ scripts/               测试与工具脚本（.mjs / .py）
├─ docs/                  文档（本目录）
├─ package.json           Tauri CLI、构建、验收与历史专项测试脚本
└─ README.md              app 局部速查
```

---

## 3. 开发命令

从仓库根目录进入 `app`。常规开发和测试可依次运行以下命令。

```powershell
cd app
npm ci
node scripts/static-check.mjs
npm run check:skill-reference
npm run test:build-consistency
cd src-tauri
cargo test --lib
cargo build
cd ..
node scripts/mcp-smoke.mjs
node scripts/mcp-edge.mjs
```

- `npm run dev` 启动带热重载的开发窗口。开发模式本身不隔离数据，测试示例工作流可用 §5 的验收构建。Tauri CLI 来自项目依赖，入口为 `npm run tauri -- <args>`。
- MCP 脚本默认读取 `src-tauri/target/debug/workbench.exe`。可在命令末尾显式传入待验的 debug 或 release EXE。两个脚本先检查隔离能力，再接入临时 MCP，详见 §4.1。
- `npm run test:build-consistency` 虽位于旧运行时测试目录，常规路径只检查本版构建约定，不需要准备 Pi。

---

## 4. 测试资产

| 资产 | 方式 | 覆盖 | 验证边界 |
|---|---|---|---|
| 领域与接口单测 | `cargo test --lib` | 业务数据、迁移、导出、项目、备份、历史兼容、命令与 MCP 等 | 实际测试列表以 `cargo test --lib -- --list` 为准，历史模块单测不代表已启用旧运行时 |
| MCP 冒烟 | `node scripts/mcp-smoke.mjs [exe]` | 42 个工具和 7 个资源、常用工作流、历史兼容和已撤下的指派及派发入口 | 仅用隔离空间 |
| MCP 边界 | `node scripts/mcp-edge.mjs [exe]` | 接口与错误返回、并发、隔离和导出 | 复核独立的临时路径 |
| 前端静态检查 | `node scripts/static-check.mjs` | 桌面命令、DOM、脚本、样式和 MCP 接口一致性 | 94 个 Tauri 命令、94 个 API 封装、42 个 MCP 工具和 7 个资源 |
| 桌面交互 | `node scripts/desktop-ui-test.mjs src-tauri/target/release/workbench.exe` | 原生窗口、登录和重复打开等交互 | 在隔离空间验证，先核对构建类型 |
| 图标生成 | `python scripts/gen_icons.py` | 生成 `src-tauri/icons/` | 工具脚本 |


### 4.1 测试隔离（2026-10-21，fail closed）

- `scripts/isolation.mjs` 在 **spawn 之前**：
  1. 静态读取目标 exe，必须含 `WORKBENCH_ISOLATION_V1`；旧二进制直接失败、**不执行**（旧版可能忽略参数起 GUI）。
  2. 执行 `--isolation-probe`：该分支只打印 data_root / db_path / skills / plugins / export 根，不打开 DB/不写文件；脚本校验全在沙盒、DB 仍不存在（无副作用）。probe 只读环境/路径解析，不读 settings 覆盖。
  3. 同时显式设置 `WORKBENCH_DB_PATH` 与 `WORKBENCH_DATA_DIR`，并把 HOME / USERPROFILE / DOCUMENTS / APPDATA / LOCALAPPDATA / TEMP / TMP 指到沙盒；最后才 spawn `--mcp`。
- 隔离覆盖：SQLite DB（显式 `{root}/workbench.db`）、skill 首启种子（`{root}/个人工作台/skills`）、插件根（probe 报告，MCP 不产插件种子；GUI 种子由 Rust 单测覆盖）、Markdown/JSON 导出（`{root}/个人工作台` 或 settings 显式目录，edge 断言真实文件内容）。
- 不使用「先污染真实目录再证明失败」或仅覆盖 `USERPROFILE` 的方式；Windows KnownFolder 不认环境变量时由能力闸兜底（旧版不运行）。
- `WORKBENCH_PI_ROOT` 仍用于隔离旧版数据。保留这个变量不代表会启动内置助理。测试不要使用真实历史文件、认证文件或业务目录。
- **受限沙箱限制**：Node 子进程管道可能 EPERM、`taskkill` 可能 Access denied。前者会在能力闸处 fail closed（不执行 MCP），后者只影响进程终止类用例；不要把这两类环境失败当代码回归；验证方法/限制见本节，执行结果不入文档。

---

## 5. 构建与打包

在 `app` 中按用途选择构建入口。

| 用途 | npm 命令 | 结果 |
|---|---|---|
| 正式安装 | `npm run build` | 正式 EXE 和当前用户 NSIS 安装包 |
| 日用 EXE | `npm run build:daily` | 正式 EXE，跳过安装包 |
| 隔离验收 | `npm run build:review` | 启用 `desktop-review` 的 EXE，必须通过验收启动器进入样例或空白环境 |
| 免安装验收包 | 验收构建后运行 `npm run pack:review` | `src-tauri/target/review-*/Workbench-Review-Windows-x64.zip` |

前三个入口先运行 `check:skill-reference` 与 `test:build-consistency`，再由 `scripts/build-review.mjs` 核对前端文件并执行 Tauri 构建。Rust 依赖使用 `--locked`。安装入口只打 NSIS 包，另外两种传 `--no-bundle`。构建结束后校验产物的隔离标记、构建类型及本机路径。

默认产物在 `src-tauri/target/release/` 下。三种构建**共用 `workbench.exe` 文件名**，请按用途分开保存。安装包位于 `bundle/nsis/个人工作台_<version>_x64-setup.exe`。启用 `CARGO_TARGET_DIR` 时构建输出根随之变化，验收打包脚本仍从默认目录取 EXE。

正式程序的 `--isolation-probe` 输出含 `WORKBENCH_ISOLATION_V1`。验收程序还含 `WORKBENCH_REVIEW_V1`。验收包启动器使用固定发行版 Node 22.22.2 的 `node.exe` 和许可文件。打包时复用已有文件、缓存或从官方发行源取得压缩包，校验哈希后只收录启动器所需文件。验收包不带 Pi SDK。

升级日用程序前，先退出托盘并关闭仍连接旧 EXE 的 MCP 客户端，核对新旧隔离探针指向的数据位置。升级后重连客户端，确认工具清单已刷新。无需手动删除旧数据、凭据或备份。

<details>
<summary>旧版 V8 构建记录，0.3.0 已撤下此流程</summary>

旧版 release 需执行 `prepare:pi-runtime` 和 `verify:pi-runtime`，按锁文件准备 Node、Pi SDK 与 clean-install 标记。旧 `build.rs` 另查 Node 哈希及运行时目录。如今 `build.rs` 只调用 `tauri_build::build()`。仓库保留旧准备与校验脚本以及 `test:legacy-runtime` 供历史专项测试，不属于现行构建步骤。

</details>

---

## 6. 运行模式与启动参数

```bash
workbench.exe               # 手动打开，已有实例时唤回主窗口
workbench.exe --login       # 登录时打开主窗口
workbench.exe --login --tray  # 登录时静默驻留
workbench.exe --mcp         # MCP Server（stdio，由 AI agent 拉起）
workbench.exe --seed-demo   # 写入演示数据后退出，仅在已隔离的测试空间使用
workbench.exe --isolation-probe  # 仅打印隔离能力标识与解析根；不打开 DB、不写文件
```

「设置 → 常用 → 偏好 → 开机自动启动」管理当前用户的 Windows 登录项 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 下的「个人工作台」。默认不登记。若打算迁移安装目录或卸载，先选择「不启动」。若已登记却未自启，可检查 Windows 的「启动应用」是否禁用该项。

---

## 7. 数据与导出位置

| 内容 | 路径 |
|---|---|
| 统一数据根 | `WORKBENCH_DATA_DIR` 非空时 = 该目录（DB / skills / plugins / 导出全部落其下）；未设置时 = 平台文档目录。**测试必须在首次启动前设置**，不要先污染真实目录再改 settings |
| 数据库 | `%APPDATA%\com.workbench.app\workbench.db`（`WORKBENCH_DB_PATH` 可覆盖；其次 `WORKBENCH_DATA_DIR\workbench.db`） |
| 数据库滚动备份 | db 同级 `backups\workbench-YYYYMMDD-HHMMSS.db`（启动时 VACUUM INTO，保留最新 5 份，仅 GUI；`settings.backup.enabled` 可关）。仅 SQLite，不是完整备份 |
| 完整备份/恢复 | 设置页 `BackupRestore`：`create_full_backup` / `preview_backup_file` / `restore_full_backup` / `backup_progress` / `cancel_backup_wait`；恢复成功回调重载插件、板块、项目并刷新当前视图。旧 `export_all_json` / `backup_now` 保留 String 兼容入口，后者输出 DB 旁 `backups/<uuid>.json` 完整包 |
| 全量 JSON | 设置页「导出全部数据」→ `backupRestore.create('json')` → `create_full_backup(kind=json)` → `backup::create_backup`（一致快照/维护门）；`export_all_snapshot` 仅旧 `export_all_json` 兼容入口，旧 `export_all(conn)` 仅测试兼容 |
| 升级前完整包 | `db::open_initialized` 探测到 `0 < user_version < LATEST_VERSION` 时，在任何 migration 前自动调用 `backup::pre_upgrade_backup`，输出 db 旁 `backups/workbench-full-pre-upgrade-*.json`；失败阻止升级。新空库/当前版本不生成 |
| Markdown 导出 | 默认 `文档\个人工作台\reports\{daily,weekly,monthly}\{period_key}.md`（季/年报手动导出落 `{quarterly,yearly}`；设置页可改 `settings.export_dir`；`WORKBENCH_DATA_DIR` 下为 `{root}\个人工作台\reports`） |
| skill 文件 | 默认 `文档\个人工作台\skills\*.md`（`settings.skills.dir` 可覆盖；相对路径按统一数据根解析，不随进程 CWD）；GUI / `--mcp` 首启逐文件补齐缺失预置，**永不覆盖用户文件**；历史版 `skills\.history\`、项目级 `skills\projects\{项目名}\` 由 `project-skills` / `project-skill` resource 按项目读取 |
| 插件目录（P2） | 默认 `文档\个人工作台\plugins`（`settings.plugins.dir` 可覆盖，相对路径按统一数据根解析）；GUI 首启种子 hello-world；GUI「打开插件目录」只打开该实际根（canonicalize 校验）；Pi 不自动加载项目扩展/插件代码 |
| 旧版 Pi 文件 | 历史凭据和原生会话文件可能仍在。当前程序不再启用会话或模型。历史存储格式见会话归档 |
| 主窗口状态 | `settings['window.main_state']`（internal JSON `{x,y,width,height,frame_width,frame_height,scale_factor}`：外框位置 + 客户区尺寸 + 外框边距 + 保存时 DPI）：仅 main 窗口；关闭/隐藏/退出前保存，启动按主屏优先、DPI 换算、`Monitor::work_area`（扣任务栏）与外框边距纠正后恢复；小屏/高 DPI 临时下调有效 min_size，持久化仍保留逻辑 900×600 语义 |

---

## 8. 配置参考

### 8.1 依赖（`src-tauri/Cargo.toml`）

| 用途 | crate | 版本 / features |
|---|---|---|
| 桌面框架 | tauri | 2（`tray-icon`, `image-png`） |
| 通知 | tauri-plugin-notification | 2 |
| 序列化 | serde / serde_json | 1 |
| 存储 | rusqlite | 0.32（`bundled`） |
| 时间 | chrono | 0.4（`std`, `clock`） |
| ID | uuid | 1（`v4`） |
| MCP | **rmcp** | **`=3.5.1`**（`server`, `macros`, `transport-io`） |
| Schema | schemars | 1 |
| 异步 | tokio | 1（`rt-multi-thread`, `macros`, `time`, `process`） |
| 其他 | anyhow 1 / thiserror 2 / dirs 6 | |
| 历史 BYOK 依赖 | reqwest / keyring | 0.13 / 4，保留旧代码依赖，当前桌面无模型设置或凭据入口 |
| MSRV | 无 crate | `rust-version = "1.89"`（Cargo.toml 当前值） |
| build-dep | tauri-build 2、indexmap 1.9（`std`）、sha2 0.10.9 | `build.rs` 不再校验外置运行时 |
| dev-dep | tempfile 3 + tokio（`net`, `io-util`——假 HTTP 端点单测） | |

### 8.2 `tauri.conf.json`

- `frontendDist: "../src-ui"`，`withGlobalTauri: true`（前端用 `window.__TAURI__`）。
- 唯一窗口 `main` 初始隐藏，1180 × 800，最小 900 × 600，可缩放。位置与尺寸通过 `settings['window.main_state']` 跨重启恢复。
- CSP 仅允许同源脚本。样式可内联，`connect-src` 允许同源与 Tauri IPC。
- bundle：nsis / currentUser / embedBootstrapper（见 §5）。

### 8.3 `capabilities/default.json`

权限集仅适用于 `main`，包含 `core:default`、`core:event:default`、`core:tray:default`、`notification:default`、`shell:allow-open` 和 `dialog:allow-message`。

---

## 9. 排错 FAQ（来自开发踩坑记录）

| 现象 | 根因 / 解决 |
|---|---|
| `E0107`（indexmap std 未启用） | `tauri-build` → `schemars 0.8.22`(preserve_order) 依赖 indexmap 1.x，当前工具链下其 `std` feature 未启用。**修复**：`[build-dependencies]` 显式加 `indexmap = { version="1.9", features=["std"] }`。 |
| rmcp API 不匹配 | **精确锁版** `rmcp = "=3.5.1"`（features `server/macros/transport-io`）；配套 `schemars` 需 1.x。 |
| 托盘图标/菜单不生效、权限报错 | capability 用 `core:tray:default`；`tauri.conf.json` 的 nsis 配置在 `bundle.windows.nsis` 下。 |
| 除零 panic | 曾用 `then_some(x/y)`——`then_some` 参数**急切求值**，分母为 0 时仍计算。改 `then(\|\| x/y)`（惰性）。 |
| `chrono` weekday 编译失败 | 需 `use chrono::Datelike`（`weekday()` / `iso_week()` 是 trait 方法）。 |
| 前端 `prompt/confirm` 无反应 | **WebView2 不支持 `window.prompt/confirm`**（静默返回 null）。改用 `src-ui/js/dialog.js` 应用内对话框。 |
| 通知点击无跳转 | `tauri-plugin-notification` 在 Windows 无 on_action API。**降级**：托盘菜单「今天」→ `navigate:day` 事件跳转日视图。 |
| 双进程首启报 `SQLITE_READONLY` | 两进程同时对**尚不存在**的库做首次初始化（WAL 模式切换 + 迁移写）的竞态。**已修**：`open_initialized` 对初始化步骤做 20 次 × 100ms 重试。 |
| `spawn kimi 失败: program not found`（**历史 CLI，已退出生产；仅追溯**） | npm 全局安装的 kimi CLI 只有 `kimi.cmd`（无 `.exe`），Windows CreateProcess 按 PATH 只补 `.exe`、不解析 `.cmd`。**已兜底**：适配器对白名单裸名直启 NotFound 自动回落 `cmd /c` 重试（run_log 留一行）；兜底仍失败时改用 `node.exe` 绝对路径 + `npm root -g` 下 kimi 包的 `main.mjs` 入口。 |
| 并发勾选状态错乱 | `toggle_todo` 用**原子 UPDATE**（`done = 1 - done`，SET 子句 CASE 同语句收敛 `done_at`/`status`），消除读-改-写窗口。**形态演变**：V1 原子 SQL → S3 重构收敛为 `get+set_done` 读-改-写（双进程竞态回归）→ 批 1 恢复原子 SQL 并与双写收敛共存（`toggle` 为第三条受限路径，D7 白名单契约「GUI 主线程串行、跨进程靠原子 SQL」）。 |
| 看板/日历卡片拖不动（Windows） | `tauri.conf.json` 窗口 `dragDropEnabled` 默认 true：WebView2 的 OLE 拖放截获会破坏 Web 层 HTML5 拖拽。**已修**：置 `false`（本应用无 OS 文件拖入需求）。2026-10-11 B 线真机验收发现。 |
| 导出文件找不到 | 默认跟随系统 Documents 重定向。检查设置页导出目录与 `WORKBENCH_DATA_DIR`。 |
| agent 任务跑了但没建 worktree、改动直落主仓（**历史 CLI，已退出生产；仅追溯**） | 查 roster 该 agent 的 `config_json` 是否为 `{}`——GUI 新建时预设 JSON 只在「预设」下拉显式选择时填入，只选 kind=cli 得到空配置，`worktree` 缺省 false。修正：agent 视图编辑该 agent 填入预设 JSON（见 agent.js `KIMI_PRESET`）。2026-10-11 真机踩坑。**2026-10-14 起 GUI 前置拦截**：kind=cli 空 config 保存即拦下、kind 选 cli 自动带预设、`worktree` 非 true 需 danger 确认（agent.js `applyKimiPreset`/`cliConfigOk`）。 |

---

## 10. 已知问题与技术债

> 下表保留历次评审口径。旧 CLI、HTTP 和 Pi 相关记录仅供追溯。

| # | 项 | 位置 | 说明 |
|---|---|---|---|
| 1 | ~~MCP `complete_todo` 无法指定 `done_at`~~ | `mcp/mod.rs` | **已闭环@V2.1**：可选 `done_at` 参数（格式校验 + 拒绝未来日期），GUI 编辑对话框可改完成时间；开放问题 #10 已裁决 |
| 2 | ~~MCP `update_todo` 缺 `milestone_id`~~ | `mcp/mod.rs` | **已闭环@批 1**：`UpdateTodoParams` 已带 `milestone_id`（设置 / 空串清除，与 GUI 同语义） |
| 3 | ~~取消达成里程碑不重导原日期链路~~ | `commands.rs::complete_milestone` | **已闭环@V3.1 S1**：`done=false` 前先取旧 `done_date`，清库后并入 `export_after` 日期集合（GUI/MCP 两调用侧同改，复用 `export_after_dates` 去重），原达成日报告随取消重导 |
| 4 | ~~`report.js` 环比类名与语义相反~~ | `src-ui/js/views/report.js` | **已闭环@V3.1 S1**：`delta>=0`→`delta-up`、`delta<0`→`delta-dn`，CSS 两选择器颜色值随类名对调，视觉零变化 |
| 5 | 板块详情 backlog 拖拽无落点 | `src-ui/js/views/board.js` | 板块详情内 `draggable` 无 drop 目标（真正拖排入口在日历抽屉）→ 用户可能困惑（**已闭环@V2 S3**：看板重写后该拖拽已不存在，第二轮评审确认） |
| 6 | ~~`day.js::refresh()` 冗余重绘~~ | `src-ui/js/views/day.js` | **已闭环@V3.1 S1**：删 `refresh()` 及其后台 `Views.calendar.render()`；日历经 `switchView('calendar')` 进入时自有 `render()` 拉新数据（`listTodosRange`+`searchNotes`），真刷新路径不受影响 |
| 7 | `static-check.mjs` D6 已知误报 | `scripts/static-check.mjs` | `--bc` / `--weekcol-w` 为**内联注入的组件级 CSS 变量**，运行时无风险；退出码因该误报为 1（**已闭环@S0**：2026-10-11 实测退出码 0、27 全过） |
| 8 | ~~可维护性小项~~ | `period.rs` / `decisions.rs` | **已闭环**：`decisions::list` 的 `let _ = filtered;` 死变量@批 1 已删；`MONTH: &str = &"month"` 多层引用@批 2 已改为 `"month"` |
| 9 | ~~启动失败处理~~ | `lib.rs` | **已闭环@批 1**：启动失败 = `log_line` 落 `workbench.log` + 系统原生错误弹窗 + `exit(1)`（release 无控制台使 `eprintln` 不可见的问题一并解决，见 #12） |
| 10 | ~~decisions 的 `project_id` 未接线~~ | `domain/decisions.rs` / `model.rs` | **已闭环@批 1**：DTO + `NewDecision` + create/`from_note` 写入 + list 项目过滤（GUI/MCP）+ `projects::delete` 守卫补查 decisions + 灵感池待决定 tab 过滤 |
| 11 | ~~toggle 读-改-写回归~~ | `domain/todos.rs` | **已闭环@批 1**：恢复原子 UPDATE（`done = 1 - done` + CASE 同语句收敛 `done_at`/`status`），作为 set_status/set_done 两语义写入点之外的第三条受限路径，D7 白名单契约已更新（见 §9 形态演变） |
| 12 | ~~release GUI 错误不可见~~ | `lib.rs` / `reminder/scheduler.rs` | **已闭环@批 1**：错误统一收口 lib 级 `log_line`（→ `workbench.log`），启动失败追加系统原生弹窗；scheduler 通知/导出失败亦走 `log_line` |
| 13 | ~~MCP 写工具缺 project 维度~~ | `mcp/mod.rs` | **已闭环@批 1**：`create_todo` / `update_todo` / `add_quick_note` / `create_decision` 均带可空 `project_id`（后端校验存在性），`list_backlog` 拆出 `ListBacklogParams` |
| 14 | ~~`delete_todo` 导出漏 today~~ | `commands.rs` | **已闭环@批 1**：删除链路补 `db::today()`，与 toggle/set_status 同口径 |
| 15 | ~~MCP `list_todos` 接口层重写 SQL~~ | `mcp/mod.rs` | **已闭环@批 2**：无区间分支下沉 `todos::list_all_filtered`，MCP 只做转发（14 字段 row mapper 随之收敛到 `row_to_todo` 唯一） |
| 16 | ~~`export_after` 重复~~ | `commands.rs` / `mcp/mod.rs` | **已闭环@批 2**：逐字重复下沉 `export::markdown::export_after_dates`，两侧调用（失败日志仍按入口分口径：GUI → workbench.log，MCP → stderr） |
| 17 | ~~搜索 LIKE 未转义 + 无 LIMIT~~ | `domain/quick_notes.rs` | **已闭环@批 2**：关键词 `%` / `_` / `\` 预转义 + `ESCAPE '\'`（搜「100%」不再命中「100x」）+ `LIMIT 500` |
| 18 | ~~小项打包~~ | 多处 | **已闭环**：`api.js` 重复定义@批 1 已删；`mcp/mod.rs`「Y4-MM-DD」typo@批 1 已修；frontend.md §2/§3/§4 与 architecture.md §7 的「7 视图」@批 2 已改 8（含 project.js）；dev-guide §3/§4 构建命令与测试数字@批 2 已刷新；同类问题防再现由 static-check 新增 **D10 api.js 重复键检查** 兜底@批 2 |

**已修复（供回溯）**：`prompt/confirm` 全量替换（P0-1）、MCP 写联动导出（P1-1）、导出日期链路（P1-2）、首启种子竞态（P1-3）、`pano_summary` DDL 口径（P1-4）、日报/周月报口径统一（P1-5/6）、toggle 竞态（P1-7）、待办编辑入口（P1-8）、`list_todos` 单边区间（P1-10）、搜索防抖+序号（P1-11）、板块名转义（P2-6）。

---

## 11. 新增功能 Checklist

1. **新增表或字段**　先更新[数据模型](./data-model.md)，再追加增量迁移和测试。保留历史行与来源关联。
2. **新增领域逻辑**　在 `model.rs` 定义 DTO，`domain/` 实现业务规则和单测，按实际需要接入桌面与外部 MCP。
3. **新增桌面命令**　在相应模块定义命令，更新 `lib.rs` 中的注册、`src-ui/js/api.js`、视图和[命令参考](./commands-api.md)。用静态检查核对三方清单。
4. **新增 MCP 工具**　在 `mcp/mod.rs` 声明参数和工具，复用领域层。涉及报告的写入核对导出日期。同步[接口文档](./mcp-api.md)、生成候选、静态检查、冒烟与边界断言。外部 AI 可维护业务记录，工具不得向退役的审批队列提交请求。

---

## 12. 相关文档

- 架构：[`architecture.md`](./architecture.md) · 数据模型：[`data-model.md`](./data-model.md) · 命令 API：[`commands-api.md`](./commands-api.md) · MCP：[`mcp-api.md`](./mcp-api.md) · 前端：[`frontend.md`](./frontend.md)
