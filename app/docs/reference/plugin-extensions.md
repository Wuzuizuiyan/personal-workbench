# 本机插件扩展接口

> status: active
> updated: 2026-12-20

本机插件目录里的每个子文件夹代表一个插件。现有静态插件继续提供 `manifest.json` 与 HTML 入口，扫描时每个文件最多读取 512 KiB。需要向外部客户端提供协作说明、读写操作或只读数据页的插件，可以额外声明扩展。主程序无需理解具体业务规则。

## 安装、信任与移除

1. 从工作台打开插件目录，把完整的插件文件夹放入其中，重新加载。打开静态页面不会启用扩展。
2. 在主窗口展开「查看权限与说明」，核对来源、读取与写入范围、明文说明、操作和版本指纹。**权限覆盖本机工作台的全部项目**。插件可将获准读取的资料返回给调用方。确认信任来源后才启用。
3. 启用后，本机已连接的外部客户端可以看见说明，并按声明调用操作。页面渲染仅可读取，写入请求通过外部客户端发起。工作台不会为每次写入单独弹窗。
4. 撤销本机授权后，后续调用会被拒绝。移走插件目录后重新加载，导航和调用入口消失。已写入的业务资料及另行批准的 Skill 保留。插件更新须重新核对。旧会话已经读到的文字不会从其聊天历史撤回。

授权以主数据库文件旁的 `.plugin-consent` 后缀目录保存，与插件目录分开，不通过工作空间同步或普通设置分发。指纹覆盖安装位置、目录创建信息、清单和全部声明输入。更换版本后，旧授权不能用于不同内容。授权是用户对具体版本的选择，不认证插件发布者。不要运行来自不可信来源的扩展。

## 如何确认当前版本支持扩展

检查当前连接的 `tools/list` 是否包含 `list_plugin_extensions`、`plugin_query`、`plugin_action`。旧的静态插件版本只显示 `index.html`。更换程序后重连外部客户端才会刷新工具列表。插件清单不会将扩展安装到其他机器。

## 最小示例

以下示例放在名为 `counter` 的目录中。插件只读取项目列表。向 `guide.md` 写入“使用 count 查询可见项目数量”，`index.html` 为未授权时显示的静态页面。

```json
{
  "name": "counter",
  "title": "项目计数",
  "version": "1.0.0",
  "entry": "index.html",
  "extension": {
    "api": 1,
    "guide": "guide.md",
    "hint": "需要查询项目数量时可使用 count。",
    "module": "main.mjs",
    "modules": ["main.mjs"],
    "assets": ["index.html", "guide.md"],
    "view": "view",
    "read": ["list_projects"],
    "write": [],
    "actions": [
      {"name": "count", "write": false, "description": "返回可见项目数"},
      {"name": "view", "write": false, "description": "显示项目数"}
    ]
  }
}
```

`main.mjs` 导出下列函数。外部客户端使用 `plugin_query`，传入 `{"plugin_id":"counter","action":"count","params":{}}`。工作台在用户打开此插件时用空对象调用 `view`。

```js
export async function invoke(port, assets, action, params) {
  const projects = await port.call('list_projects', {})
  const count = projects.items.length
  if (action === 'view') return '<p>当前项目数 ' + count + '</p>'
  if (action === 'count') return { count }
  throw new Error('未知操作')
}
```

## 主窗口表单（桌面 0.5.0 起）

需要可编辑设置的插件在 `extension` 增加 `"settings":true`，并在入口模块导出 `configure(port, assets, request)`。普通操作和配置界面均可通过 `port.settings` 读取这个插件的本机设置，首次为 `{}`。外部客户端可用 `desktop_query` 读取已启用插件的表单，`desktop_action` 提交设置或授权申请。保存和启用都需用户在主窗口核对，不接受客户端自行批准。配置调用只有插件已申请的只读权限。

首次读取的 `request` 是空对象。返回 `{panel:{tabs:[{id,label,groups}],viewLabel}}`。每组可有标题 `title`、说明 `info`、强调标记 `featured`、操作 `actions` 和行列表 `items`。每行可有标题、说明、标记 `badge`、展开的纯文字列表 `details` 和操作。操作描述为 `{id,label,title,help,fields}`，字段为 `{key,label,type,value,help,required}`。支持单行、多行 `textarea` 和带 `options:[{value,label}]` 的 `select`。保留最后一页用于查看原只读视图。

用户保存时，主窗口把 `{id,values}` 传入同一函数。插件校验并返回 `{panel,save}`。主窗口核对授权指纹和原始配置版本后，把 `save` 对象原子写入授权目录下独立的 `options-<id>.json`，最多 192 KiB。表单不执行插件 HTML。更换同名插件的版本仍要重新授权，授权后可读到原设置。设置只保存在本机，不随业务资料同步，避免填写凭据。停用不删除配置。

## 契约和限制

- 目录名和 `name` 相同。标识符与操作名以小写英文字母开头，可含小写字母、数字、短横线和下划线，最多 64 字节。模块是同目录的 `.mjs` 文件。资料扩展名可为 `.html`、`.md`、`.txt`、`.json`、`.css`。模块与资料各最多 24 份，单文件不超过 512 KiB，总计不超过 2 MiB。清单与说明各不超过 64 KiB。文件使用 UTF-8，不接受链接或上级路径。
- `guide` 是面向外部客户端的 Markdown 全文。`hint` 可省略，填写时为最多 720 字节的单行提示。声明 1 至 32 个操作。`view` 可省略，有值时必须指向只读操作。省略后继续使用静态页。
- 每次调用在独立的 QuickJS 内存环境中执行，模块只能从已核准的声明清单加载。宿主不提供文件系统、网络、进程、模型、数据库连接或桌面命令。输入对象和单次端口请求各限 512 KiB，端口结果和最终结果各限 4 MiB。每次运行限制 64 MiB 引擎内存、96 次端口调用、8 次写入、6 秒执行预算及 2 万次异步任务。正在进行的原生业务调用可能超出执行预算。超时不会回滚已经提交的步骤。
- `assets` 是按文件名索引的文本对象。`globalThis.workbenchSHA256(text)` 返回 UTF-8 文本的 SHA-256 十六进制摘要。不要用摘要当作参与者身份证明。
- 返回值应可序列化为 JSON。视图返回不超过 512 KiB 的 HTML 字符串。使用标题、段落、列表、表格、`details`、`summary`、`style` 等被动内容，自行转义业务文字。桌面客户端去除可执行标签、事件与导航属性，再用不透明来源的 `sandbox=""` 框架展示，禁止联网资源。
- `port.call(name, params)` 沿用[工作台 MCP 参数](./mcp-api.md)和领域校验。写入工具仍逐次提交，失败重试前须核对原记录。`update_todo` 必须带 `expected` 原快照。`port.read(uri)` 只支持已声明的项目规则索引与项目规则正文。

| 权限类型 | 可申请的名称 |
| --- | --- |
| 查询 | `get_todo`、`list_todos`、`list_backlog`、`list_projects`、`list_decisions`、`list_link_folders`、`list_links`、`read_report` |
| 资源 | `project-skills`、`project-skill`，声明在 `read` 中 |
| 写入 | `create_todo`、`update_todo`、`set_todo_status`、`complete_todo`、`create_decision`、`resolve_decision`、`write_report_section` |

发现和接手入口由本机 MCP 提供。独立服务器不接收插件脚本或本机批准记录。使用插件不能替代用户授权，工作台也无法强制外部客户端在每个步骤调用它。

## 回归验证

在 `app` 目录运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib mcp::extensions`。计数示例在临时目录验证版本变动、权限边界、超时、移除及已经连接的客户端能否读到最新授权。

本机可用 Playwright 和 Chrome 时，运行 `node scripts/plugin-extension-test.mjs`。可用 `CHROME_PATH` 指定浏览器。测试载入正式插件外壳，用内存数据验证权限说明、已过期的确认、静态页兼容、受限视图与错误后的撤销。另见 `scripts/mcp-smoke.mjs` 和 `scripts/mcp-edge.mjs` 对默认未授权状态的检查。
