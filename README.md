# 个人工作台

> status: active
> updated: 2026-12-20

**把今天要做的事、还没想定的问题和已经做过的选择留在同一个地方。** 这是一款 Windows 本地桌面应用，面向独立游戏开发者和需要在多个项目间切换的个人。

![铅印风格的全景页，展示截止提醒、上次的工作和今天的任务](./app/docs/design/decisions-20261218/press.png)

## 0.5.0 桌面版

[下载 Windows 安装包](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/v0.5.0) · [单独下载工作流插件](https://github.com/Wuzuizuiyan/personal-workbench/releases/tag/workflow-v1.0.0)

在「插件」中打开目录，把解压后的完整文件夹放进去并重新加载。在插件页面核对权限后启用。外部 AI 重新连接桌面 MCP 后可以发现规则、按项目接续任务。是否采用工作流由客户端控制。插件单独安装，原有静态插件仍可用。

## 项目和多设备

一台电脑直接使用。需要在多台个人设备上接续工作时，可以[自行部署同步服务](./app/docs/reference/self-hosting.md)，在设置中配对、查看预览并确认。服务器端单独提供源码，Windows 安装包仅包含桌面程序。

在项目或板块内右键新建任务、随手记或待决定，能沿用当前页面的归属。全局页面不会把上次筛选的项目填进新记录。[版本说明和升级前准备](./STATUS.md)

## 从一个问题开始

例如，夜间靠岸时，玩家连续错过了第二个泊位。要给转向加辅助线吗？

1. 进入 **待决定**，写下问题、试玩反馈和来源。也可以直接把灵感池里的随手记转成问题。
2. 按项目或板块筛选，左侧用 ↑ ↓ 浏览，右侧核对背景和原始记录。
3. 选择 **做出决定**，写下「低速转向时显示短辅助线」。默认同时生成一条未排期任务，可以把标题改成「实现低速辅助线并试玩」。
4. 只需留档时，取消勾选即可。选择 **放弃并留痕** 也能保留原因。以后通过问题、背景或结论检索。

![待决定页，左侧列出问题，右侧展示选中的问题和来源](./app/docs/design/decisions-20261218/decisions.png)

两张图均使用虚构的游戏项目。新空间从空白开始。按 `Ctrl+K` 查找，`Ctrl+Shift+N` 快速记录，`Alt+←` 返回。默认使用「铅印」，可切换为「光谱」，明暗主题单独设置。

## 安装与升级

- Windows x64 用户可以从 [Releases](https://github.com/Wuzuizuiyan/personal-workbench/releases) 下载安装包。首次安装无需配置模型或密钥。桌面程序使用 WebView2，系统缺少该组件时安装引导程序可能需要联网。
- 从旧版升级前，在设置中创建完整备份并保存未提交的编辑，再从托盘选择「退出」。先断开正在使用旧程序的 MCP 客户端，安装后重新连接。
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

构建和推送前请按[公开发布与隐私检查](./app/docs/reference/release.md)配置本地检查。正式安装包需 7-Zip 解包复核。

采用 Tauri 2、Rust、SQLite WAL 和原生 HTML、CSS、JavaScript。构建需要 Node.js、Rust 和 Windows 构建工具。日常安装包不附带 Node.js 或模型运行时。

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

构建产物位于 `app/src-tauri/target/release/bundle/nsis/`。测试或试用示例数据时请按[开发指南](./app/docs/reference/dev-guide.md)使用隔离空间。

## 阅读指引

| 入口 | 内容 |
|---|---|
| [应用速查](./app/README.md) · [架构](./app/docs/reference/architecture.md) | 目录、分层和变更通知 |
| [数据模型](./app/docs/reference/data-model.md) | 表结构、迁移和统计口径 |
| [前端](./app/docs/reference/frontend.md) · [桌面命令](./app/docs/reference/commands-api.md) | 视图、导航与调用约定 |
| [MCP 接口](./app/docs/reference/mcp-api.md) · [开发指南](./app/docs/reference/dev-guide.md) | 外部接入、打包、隔离测试和排错 |
| [版本说明](./STATUS.md) | 平台、升级和数据兼容 |
