# 个人工作台 · 本地开发速查

> status: active
> updated: 2026-12-21

0.7.1 是 Windows 桌面应用，采用 Tauri 2、Rust、原生 HTML / CSS / JS 与 SQLite。主窗口默认进入「全景」，可继续正在做的任务、处理截止提醒，或从侧栏进入「待决定」查看问题、记录结论。可将结论关联到已有工作、另建行动、仅留档或提交规则审校。

[项目总览](../README.md) · [项目状态](../STATUS.md) · [开发与排错](./docs/reference/dev-guide.md)

桌面默认使用本机个人空间。如需在多台设备间同步，可按[单人自托管说明](./docs/reference/self-hosting.md)部署服务，并在设置中手动配对。构建桌面端时请保留同级 `workbench-core`、`workbench-mcp` 两个 Rust 包。

0.5.0 起，桌面插件可申请接入外部 AI，并在主窗口提供本机设置。用户在插件目录放入完整文件夹、重新加载、核对权限后即可启用。外部客户端需要连接桌面程序的 MCP，是否采用工作流由客户端控制。

如需在团队中协作，请先按[局域网服务说明](./docs/reference/team-service.md)单独构建并配置团队服务。使用团队接入的论坛账号登录，个人数据和成员权限分别管理。本人可按项目和操作范围设置[团队 AI 委托](./docs/reference/team-materials.md)。

## 在本地启动

准备 Windows x64、WebView2、Rust 1.89 或更高版本的 MSVC 工具链、C++ 构建工具、Windows SDK 和 Node.js。建议使用 Node.js 22.19 或更新版本。从仓库根目录运行以下命令。

```powershell
cd app
npm ci
npm run dev
```

开发窗口可能使用本机业务数据。需要独立样例或空白环境时，按下表构建验收包并用包内启动器进入。正常使用时，关闭主窗口会收进托盘，可从托盘菜单退出。开机启动在「设置 → 常用」中管理。

## 验证与构建

在 `app` 目录运行以下命令。两个 MCP 脚本检查隔离能力，并在独立临时目录中测试新构建的程序。

```powershell
node scripts/static-check.mjs
npm run check:skill-reference
cd src-tauri
cargo test --lib
cargo build
cd ..
node scripts/mcp-smoke.mjs
node scripts/mcp-edge.mjs
```

| 需要的产物 | 在 `app` 中运行 | 默认输出 |
|---|---|---|
| 日用程序 | `npm run build:daily` | `src-tauri/target/release/workbench.exe` |
| 正式安装包 | `npm run build` | `src-tauri/target/release/bundle/nsis/` |
| 隔离验收包 | `npm run build:review` 后运行 `npm run pack:review` | `src-tauri/target/review-*/Workbench-Review-Windows-x64.zip` |

三种构建共用同一个 EXE 输出路径。正式程序无需随包 Node 或 Pi SDK。验收包为独立启动器附带 Node，详见[构建与打包](./docs/reference/dev-guide.md#5-构建与打包)。

## 连接外部 AI

内置模型、会话窗口和派发审批已退役。外部客户端通过 stdio 启动同一正式程序的 `--mcp` 模式，可与主窗口共享业务数据。将示例路径替换为本机正式程序的绝对路径。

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

重连后可先读取 `workbench://status`，再用 `get_day` 和 `get_work_focus` 核对日程与当前工作。外部客户端可创建任务和待决定、追加报告。调用 `resolve_decision` 仅记录结论时请传 `spawn_todo=false`。旧助理名册和任务仍可查询，未结束的旧任务可取消。

## 工程参考

| 内容 | 入口 |
|---|---|
| 运行模式、模块与调用关系 | [架构](./docs/reference/architecture.md) |
| 主窗口、待决定、样式与外部写入刷新 | [前端](./docs/reference/frontend.md) |
| 97 个桌面命令 | [Tauri API](./docs/reference/commands-api.md) |
| 49 个桌面 MCP 工具、9 个资源模板 | [MCP API](./docs/reference/mcp-api.md) |
| 本地插件的说明、权限和外部调用 | [插件扩展](./docs/reference/plugin-extensions.md) |
| 数据结构、历史关联与迁移 | [数据模型](./docs/reference/data-model.md) |
| 数据目录、备份恢复与安装 | [开发指南](./docs/reference/dev-guide.md) |
