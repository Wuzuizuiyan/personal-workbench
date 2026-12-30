# 开发 / 构建 / 打包 / 排错指南

> status: active
> updated: 2026-12-29

> 0.7.1 只有一个主窗口，外部 AI 通过同一程序的 `--mcp` 模式访问工作台。[团队协作](team-service.md)使用单独的服务和账号，团队 AI 仅能通过本人授权的 `--team-mcp` 入口操作。桌面已停用内置模型、会话和执行审批。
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
node scripts/workspace-test.mjs
node scripts/revision-test.mjs
node scripts/closeout-ui-test.mjs
npm run check:skill-reference
npm run test:build-consistency
cargo test --locked --manifest-path workbench-core/Cargo.toml
cargo test --locked --manifest-path workbench-mcp/Cargo.toml
cargo test --locked --no-default-features --manifest-path server/Cargo.toml
cd src-tauri
cargo test --lib
cargo build
cd ..
node scripts/mcp-smoke.mjs
node scripts/mcp-edge.mjs
```

- `workspace-test.mjs` 按 `index.html` 顺序在内存环境加载真实脚本，核对各页面注册、导航、请求失效和目录快照。`revision-test.mjs` 与 `closeout-ui-test.mjs` 覆盖版本轮询、跨页行为和兼容性。以上脚本不启动浏览器或桌面窗口。
- `node scripts/test-shared-rust.mjs` 依次把核心库、MCP 库和服务端的 Rust 源码与锁文件复制到临时目录，检查依赖树并执行可移植测试，可验证没有桌面源码时的构建。复用 `server/target`。
- `npm run dev` 启动带热重载的开发窗口。开发模式本身不隔离数据，测试示例工作流可用 §5 的验收构建。Tauri CLI 来自项目依赖，入口为 `npm run tauri -- <args>`。
- MCP 脚本默认读取 `src-tauri/target/debug/workbench.exe`。可在命令末尾显式传入待验的 debug 或 release EXE。两个脚本先检查隔离能力，再接入临时 MCP，详见 §4.1。
- `npm run test:build-consistency` 虽位于旧运行时测试目录，常规路径只检查本版构建约定，不需要准备 Pi。

---

## 4. 测试资产

| 资产 | 方式 | 覆盖 | 验证边界 |
|---|---|---|---|
| 共享库 | 分别在 `workbench-core` 和 `workbench-mcp` 执行 `cargo test --locked` | 领域规则、时钟、迁移、同步字段、资源及错误分类 | 两个库都可以单独测试，不启动宿主 |
| 服务端 | 在 `server` 执行 `cargo test --locked --no-default-features` | MCP 读写策略、事务、重试和同步存储 | Linux 另测默认功能及守护进程 |
| 桌面接口单测 | 在 `src-tauri` 执行 `cargo test --locked --lib` | 导出、备份、历史兼容、命令与 MCP 组合路由等 | 实际测试列表以 `cargo test --lib -- --list` 为准，历史模块单测不代表已启用旧运行时 |
| MCP 冒烟 | `node scripts/mcp-smoke.mjs [exe]` | 49 个工具和 9 个资源、常用工作流、历史兼容和已撤下的指派及派发入口 | 仅用隔离空间 |
| MCP 边界 | `node scripts/mcp-edge.mjs [exe]` | 接口与错误返回、并发、隔离和导出 | 复核独立的临时路径 |
| 服务端隔离验证 | 在 Linux 的 app/server 下执行 python3 tests/independent.py target/release/workbench-server | 本机 HTTPS、MCP、重启、备份与恢复 | [自托管说明](./self-hosting.md) |
| 前端静态检查 | `node scripts/static-check.mjs` | 桌面命令、DOM、页面注册、状态写入边界、样式和 MCP 接口一致性 | 116 个 Tauri 命令、116 个 API 封装、49 个 MCP 工具和 9 个资源 |
| 桌面交互 | `node scripts/desktop-ui-test.mjs src-tauri/target/release/workbench.exe` | 原生窗口、登录和重复打开等交互 | 在隔离空间验证，先核对构建类型 |
| 图标生成 | `python scripts/gen_icons.py` | 生成 `src-tauri/icons/` | 工具脚本 |


### 4.1 测试隔离（2026-10-21，fail closed）

- `scripts/isolation.mjs` 在 **spawn 之前**：
  1. 静态读取目标 exe，必须含 `WORKBENCH_ISOLATION_V1`；旧二进制直接失败、**不执行**（旧版可能忽略参数起 GUI）。
  2. 执行 `--isolation-probe`：该分支只打印 data_root / db_path / skills / plugins / export 根，不打开 DB/不写文件；脚本校验全在沙盒、DB 仍不存在（无副作用）。probe 只读环境/路径解析，不读 settings 覆盖。
  3. 同时显式设置 `WORKBENCH_DB_PATH` 与 `WORKBENCH_DATA_DIR`，并把 HOME / USERPROFILE / DOCUMENTS / APPDATA / LOCALAPPDATA / TEMP / TMP 指到沙盒；最后才 spawn `--mcp`。
- 隔离覆盖：SQLite DB（显式 `{root}/workbench.db`）、确认启动不向 Skill 目录写入预设（`{root}/个人工作台/skills`）、插件根（probe 报告，MCP 不产插件种子；GUI 种子由 Rust 单测覆盖）、Markdown/JSON 导出（`{root}/个人工作台` 或 settings 显式目录，edge 断言真实文件内容）。
- 不使用「先污染真实目录再证明失败」或仅覆盖 `USERPROFILE` 的方式；Windows KnownFolder 不认环境变量时由能力闸兜底（旧版不运行）。
- `WORKBENCH_PI_ROOT` 仍用于隔离旧版数据。保留这个变量不代表会启动内置助理。测试不要使用真实历史文件、认证文件或业务目录。
- **受限沙箱限制**：Node 子进程管道可能 EPERM、`taskkill` 可能 Access denied。前者会在能力闸处 fail closed（不执行 MCP），后者只影响进程终止类用例；不要把这两类环境失败当代码回归；验证方法/限制见本节，执行结果不入文档。

---

## 5. 构建与打包

先阅读[公开发布与隐私检查](./release.md)。在发布仓库中运行 `npm run privacy:install`，正式安装包需 7-Zip 解包验证。构建失败时禁止使用遗留文件。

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
| skill 文件 | 默认 `文档\个人工作台\skills\*.md`（`settings.skills.dir` 可覆盖；相对路径按统一数据根解析，不随进程 CWD）；桌面和 MCP 均不补写模板，旧文件保留，删除后不恢复；历史版 `skills\.history\`、项目级 `skills\projects\{项目名}\` 由 `project-skills` / `project-skill` resource 按项目读取 |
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
| 双进程首启报 `SQLITE_READONLY` | 两进程同时对**尚不存在**的库做首次初始化（WAL 模式切换 + 迁移写）的竞态。`open_initialized` 在连接探测和初始化时分别最多尝试 20 次，间隔 100 毫秒，耗时达到 2 秒后不再重试。不重放恢复与升级前备份。 |
| `spawn kimi 失败: program not found`（**历史 CLI，已退出生产；仅追溯**） | npm 全局安装的 kimi CLI 只有 `kimi.cmd`（无 `.exe`），Windows CreateProcess 按 PATH 只补 `.exe`、不解析 `.cmd`。**已兜底**：适配器对白名单裸名直启 NotFound 自动回落 `cmd /c` 重试（run_log 留一行）；兜底仍失败时改用 `node.exe` 绝对路径 + `npm root -g` 下 kimi 包的 `main.mjs` 入口。 |
| 并发勾选状态错乱 | 桌面通过 `complete_todo` / `set_todo_status` 提交目标和完整快照。`todos::transition` 在同一事务比对、写入和回读，D7 限制状态写入点。旧页面和新程序需一起更新。 |
| 看板/日历卡片拖不动（Windows） | `tauri.conf.json` 窗口 `dragDropEnabled` 默认 true：WebView2 的 OLE 拖放截获会破坏 Web 层 HTML5 拖拽。**已修**：置 `false`（本应用无 OS 文件拖入需求）。2026-10-11 B 线真机验收发现。 |
| 导出文件找不到 | 默认跟随系统 Documents 重定向。检查设置页导出目录与 `WORKBENCH_DATA_DIR`。 |
| agent 任务跑了但没建 worktree、改动直落主仓（**历史 CLI，已退出生产；仅追溯**） | 查 roster 该 agent 的 `config_json` 是否为 `{}`——GUI 新建时预设 JSON 只在「预设」下拉显式选择时填入，只选 kind=cli 得到空配置，`worktree` 缺省 false。修正：agent 视图编辑该 agent 填入预设 JSON（见 agent.js `KIMI_PRESET`）。2026-10-11 真机踩坑。**2026-10-14 起 GUI 前置拦截**：kind=cli 空 config 保存即拦下、kind 选 cli 自动带预设、`worktree` 非 true 需 danger 确认（agent.js `applyKimiPreset`/`cliConfigOk`）。 |

---

## 10. 兼容性

单机模式支持离线使用。多设备同步仅适用于同一个人的空间，配对与同步需要 UTC+8。安装包只含桌面端，部署和测试服务端见[自托管说明](./self-hosting.md)。

## 11. 新增功能 Checklist

1. **新增表或字段**　先更新[数据模型](./data-model.md)，再追加增量迁移和测试。保留历史行与来源关联。
2. **新增领域逻辑**　在 `model.rs` 定义 DTO，`domain/` 实现业务规则和单测，按实际需要接入桌面与外部 MCP。
3. **新增桌面命令**　在相应模块定义命令，更新 `lib.rs` 中的注册、`src-ui/js/api.js`、视图和[命令参考](./commands-api.md)。用静态检查核对三方清单。
4. **新增 MCP 工具**　在 `workbench-mcp/src/` 声明共享接口，桌面专用工具保留在 `src-tauri/src/mcp/mod.rs`，复用领域层。涉及报告的写入核对导出日期。同步[接口文档](./mcp-api.md)、生成候选、静态检查、冒烟与边界断言。外部 AI 可维护业务记录，工具不得向退役的审批队列提交请求。

---

## 12. 相关文档

- 架构：[`architecture.md`](./architecture.md) · 数据模型：[`data-model.md`](./data-model.md) · 命令 API：[`commands-api.md`](./commands-api.md) · MCP：[`mcp-api.md`](./mcp-api.md) · 前端：[`frontend.md`](./frontend.md)

桌面 0.5.0 起支持 [本机插件扩展](./plugin-extensions.md)。用户核对后，外部客户端能读取插件说明并按已授权范围调用。主窗口提供本地设置表单，外部客户端不能提交。
