# 个人工作台

> status: active
> updated: 2026-12-31

**把今天要做的事、还没想定的问题和已经做过的选择留在同一个地方。** 这是一款支持 Windows 和 Linux 的本地桌面应用，面向独立游戏开发者和需要在多个项目间切换的个人。

![铅印风格的全景页，展示截止提醒、上次的工作和今天的任务](./app/docs/design/decisions-20261218/press.png)

## 下载桌面版

0.9.0 正在准备发行，安装包和插件配套版本见[升级须知](./STATUS.md)。下列链接保留现有发行版。

[Linux amd64 0.8.1](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/v0.8.1) · [Windows x64 0.8.0](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/v0.8.0) · [升级须知](./STATUS.md) · [如何启用插件](./plugins/README.md)

在原任务的执行记录里展开「这次用了哪些经验」，可以回查采用的范围、实际行动和审计依据。联动需要本人启用下面的工作流与工作复盘。个人工作可直接使用。把决定关联到正在做的任务，或给它一个明确的下一步。加入团队后，可以从项目里认领工作，回到全景和个人待办一起处理。

| 可选下载 | 用途 |
| --- | --- |
| [工作流 2.7.0](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/workflow-v2.7.0) | 按交付物选择流程，目标变化后重新核对。开发任务默认由不同参与者依次实现、实测和验收 |
| [资料索引 1.0.0](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/library-v1.0.0) | 按原始位置、用途和适用范围找回资料 |
| [工作复盘 1.1.3](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/retrospective-v1.1.3) | 从原始依据定位重复问题，跟进改进建议和使用效果 |
| [插件开发包](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/plugin-author-kit-v0.6.0) | 根据公开接口制作带数据、表单和操作的独立插件，无需编译桌面程序 |

在「插件」中打开目录，解压需要的插件，重新加载并核对权限后启用。更换版本需要本人再次确认。客户端决定是否以及怎样调用外部 Agent。工作台不会启动模型，也不会改动客户端配置。

### 用团队全景安排一次交付

进入团队项目，先看当前阶段、下一次交付和还缺的工作。按成员或里程碑筛选，切换时间轴和月历查看计划。在任务详情中点「在时间轴定位」，可以追到前置任务的原截止日、预计完成和受影响的同事。

项目负责人可以创建阶段和里程碑。完成任务不会自动切换阶段或确认里程碑。成员可以分别填写计划开始、预计完成和约定截止日。个人日历会合并同一天的标记，私人安排、步骤和笔记仍只留在本机。

共享计划需要配套的[团队服务 V4](./app/docs/reference/team-service.md)。连接旧服务时保留原有入口。个人使用无需部署团队服务。

### 0.7.1 新增团队接入操作

可以请已连接工作台的 AI 查看这台电脑的团队登录是否过期，或申请打开团队页。升级后重新连接个人 MCP，在 `list_desktop_operations` 中核对 [两项操作](./app/docs/reference/mcp-api.md)。

| 想做的事 | 调用方式 | 接下来 |
| --- | --- | --- |
| 查询登录及期限 | `desktop_query({"action":"team_connection"})` | 只读本机记录，联网状态请到团队页核实 |
| 申请打开团队页 | `desktop_action({"action":"open_team"})` | 每次由你在主窗口确认。可选的 `params.server` 仅接受 HTTPS 根地址，只预填未登录时的空白栏 |

项目读写需本人另行授权，详见[团队资料和 AI 委托](./app/docs/reference/team-materials.md)。仅使用团队接入功能无需安装插件。要让审计与复盘联动，请为 0.7.2 或更新的桌面版安装并启用上方两款配套插件。

## 团队项目

在侧栏打开「团队」，输入[团队服务](./app/docs/reference/team-service.md)地址，核对论坛并登录。在项目内查看阶段、分工和前置工作，从「可以认领」中接下一项。团队任务会带来源出现在「全景 → 我的待办」。勾选完成会更新团队进度，私人日期、拆解和笔记留在本人设备上。

在任务的「资料与交接」中查看前置成果、附件、关键决定和工作流。成员可以亲自做，或者单独授权自己的 AI。团队服务提供[独立源码](./app/team-server/)，需要管理员部署并配置论坛登录。安装桌面版不会自动创建团队或上传个人资料。

## 项目和多设备

一台电脑直接使用。需要在多台个人设备上接续工作时，可以[自行部署同步服务](./app/docs/reference/self-hosting.md)，在设置中配对、查看预览并确认。服务器端单独提供源码，Windows 安装包仅包含桌面程序。

在项目或板块内右键新建任务、随手记或待决定，能沿用当前页面的归属。全局页面不会把上次筛选的项目填进新记录。[版本说明和升级前准备](./STATUS.md)

## 从待决定接续工作

在「待决定 → 做出决定」里写下结论，再选「接下来做什么」。可以改变当前工作、关联已有行动、生成未排期任务、修订规则或只保留依据。关联后能从任务查回原因。缺材料的问题可以暂留，写下再次核对的条件。「核对历史」提供只读清单。

![待决定页，左侧列出问题，右侧展示选中的问题和来源](./app/docs/design/decisions-20261218/decisions.png)

两张图均使用虚构的游戏项目。新空间从空白开始。按 `Ctrl+K` 查找，`Ctrl+Shift+N` 快速记录，`Alt+←` 返回。默认使用「铅印」，可切换为「光谱」，明暗主题单独设置。

## 安装与升级

- Linux 版在 Debian 12 x86_64 上构建。下载同一版的 `.deb` 和 `SHA256SUMS.txt`，在下载目录运行 `sha256sum -c SHA256SUMS.txt`，通过后运行 `sudo apt install ./workbench-0.8.1-amd64.deb`。在应用菜单打开「个人工作台」，或执行 `workbench`。最小化后可继续同步，关闭窗口会退出。团队登录和同步凭据需要桌面密钥环支持。MCP 客户端的命令为 `/usr/bin/workbench`，参数为 `--mcp`。
- Windows x64 用户可以从 [Releases](https://github.com/Wuzuizuiyan/personal-workbench/releases) 下载安装包。首次安装无需配置模型或密钥。桌面程序使用 WebView2，系统缺少该组件时安装引导程序可能需要联网。
- 从旧版升级前，在设置中创建完整备份并保存未提交的编辑，再从托盘选择「退出」。先断开正在使用旧程序的 MCP 客户端，安装后重新连接。从 0.7.0 升级沿用原数据结构。从更早版本升级会更新本机数据结构，回退需使用升级前的备份。
- 程序使用本机个人空间。旧版助理入口和派发功能已移除，历史数据保留在原空间及完整备份中。备份包含工作内容，请妥善保管。
- 关闭窗口后程序会驻留托盘。登录启动与最小化方式可以在「设置 → 常用 → 偏好」中分别设定。

## 使用帮助与可选流程

在「设置 → Skill 审校」查看工作台速览和接口参考。任务创建规范、讨论存档、自我迭代可按需选择。展开模板并生成待审提案，核对全文后点击「批准并应用」。本机已有的文件会保留，可通过「打开本机目录」自行编辑或删除。启动时不会补回已删除的文件，也不会修改外部 AI 客户端的配置。

## 连接外部 AI

桌面可以独立使用。要让支持本机 stdio MCP 的客户端整理任务、记录问题或追加日报，请将示例路径改为实际安装位置。

```json
{
  "mcpServers": {
    "workbench": {
      "command": "C:\\Apps\\Workbench\\workbench.exe",
      "args": ["--mcp"]
    }
  }
}
```

同一用户下，默认启动的桌面和 MCP 使用同一个本地空间。只连接可信客户端，按需授权其访问工作内容。建议先读取 `workbench://status` 和 `get_day`，再调用 `list_projects`、`list_todos`、`list_decisions` 对齐已有记录。例如，可以向客户端提出这样的请求。

> 找出今天试玩反馈中还需要我拍板的问题，按项目去重，把背景和出处放进「待决定」，先别排期。

接口以当前进程的 `tools/list` 和 [MCP 参考](./app/docs/reference/mcp-api.md) 为准。桌面提供 49 个工具和 9 个资源模板。客户端负责推理和工具调用，桌面接收变更并刷新。

创建备份时，外部客户端可以直接调用 `create_full_backup` 并核对返回的保存位置和可恢复状态。其他桌面操作先查 `list_desktop_operations`。覆盖恢复、启用插件等敏感操作会唤起工作台，由本人核对后执行。

## 本地开发

构建和推送前请按[公开发布与隐私检查](./app/docs/reference/release.md)配置本地检查。Windows 安装包需 7-Zip 解包复核。

采用 Tauri 2、Rust、SQLite WAL 和原生 HTML、CSS、JavaScript。构建需要 Node.js、Rust 和对应平台的 Tauri 构建工具。日常安装包不附带 Node.js 或模型运行时。

```powershell
Set-Location app
npm ci
npm run dev
# 退出开发进程后
cargo test --locked --manifest-path src-tauri/Cargo.toml
node scripts/test-shared-rust.mjs
node scripts/static-check.mjs
npm run build
```

Windows 安装包位于 `app/src-tauri/target/release/bundle/nsis/`，Linux 安装包位于 `app/src-tauri/target/release/`。测试或试用示例数据时请按[开发指南](./app/docs/reference/dev-guide.md)使用隔离空间。

## 阅读指引

| 入口 | 内容 |
|---|---|
| [应用速查](./app/README.md) · [架构](./app/docs/reference/architecture.md) | 目录、分层和变更通知 |
| [数据模型](./app/docs/reference/data-model.md) | 表结构、迁移和统计口径 |
| [前端](./app/docs/reference/frontend.md) · [桌面命令](./app/docs/reference/commands-api.md) | 视图、导航与调用约定 |
| [MCP 接口](./app/docs/reference/mcp-api.md) · [开发指南](./app/docs/reference/dev-guide.md) | 外部接入、打包、隔离测试和排错 |
| [版本说明](./STATUS.md) | 平台、升级和数据兼容 |
