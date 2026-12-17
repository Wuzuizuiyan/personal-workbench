# 个人工作台 0.3.0

> status: active
> updated: 2026-12-18

此版本供 Windows x64 试用。桌面和本地 stdio MCP 使用同一可执行程序。任务、待决定、日历、项目、看板、灵感池、报告和备份都保存在本机。

- [使用说明](README.md) · [运行与构建](app/README.md) · [当前接口](app/docs/reference/mcp-api.md)
- [下载安装包及校验清单](https://github.com/Wuzuizuiyan/personal-workbench/releases)

桌面默认使用「铅印」，可以在顶栏切换风格。待决定支持只保存结论，或生成一条未排期任务。外部客户端负责模型调用，桌面和 MCP 都不再提供内置对话或派发任务的入口。旧数据相关的兼容源码和合成夹具用于读取与恢复验证。

建议先用一个空白项目验证记录和回看流程。升级前请先存好编辑内容，创建完整备份，在托盘退出旧版，并断开旧 MCP 客户端。升级后重新连接以刷新工具列表。文档或旧版 Skill 与实际接口不一致时，以当前程序的 `tools/list` 为准。
