# 本机插件扩展接口

> status: active
> updated: 2026-12-31

## 第 2 版公开契约

桌面 `0.7.0` 和 `0.6.0` 均支持第 2 版。工作流 2.2.1 的决定去向与后续核实需要桌面 0.7.0，调用前核对 `list_decisions` 的 `followup_supported`。已发布的 0.5.0 仍使用第 1 版。以实际连接的 `list_desktop_operations` 中能否查到 `plugin_inventory`、`execute_plugin` 和 `read_run` 为准。

`extension.api=2` 沿用第 1 版的独立目录、受限 JS 模块、静态视图、配置表单和明确声明的读写操作。静态页仍可单独使用。新增能力按需声明。宿主只负责身份、范围、版本、回执和输入边界。工作方法由作者定义。所有执行内容以获准指纹为准，更换版本或文件后重新核对。不将密钥、个人配置或业务数据放入分发目录。

- **对象与执行**沿用下文编号与接口。操作可附能力声明。工作台不会将插件自有类型编进宿主。只在需要交接时以 `start_run` 和 `append_run` 写入通用事实，保留成果入口。
- **设置与存储**分开。设置仍经用户在工作台确认。要保存成果，声明正整数 `storage_version` 和所需方法。宿主在每次调用中提供 `port.provider`、`port.storageVersion`、`port.supports(name)`。记录所有者取自受信目录名，参数不能指定其他插件。
- **读取资料**用 `store_list` 传 `collection`，可选 `offset`、`limit`、`include_archived`。读取一个用 `store_get` 传 `collection`、`key`，可选 `revision`。列表只返回摘要，详情含 `body`。未找到时详情为 null。记录键是数据，不能解析为路径。
- **提交与迁移**用写权限 `store_commit` 传 `records` 数组，1 至 32 项，各含 `collection`、`key`、`title`、`body`、`expected_revision`（新建为 0），可选 `archived`。每条正文上限 256 KiB，整个请求仍受运行时上限限制。一次提交原子生效，冲突时重读。升级由插件读取旧版并转换，提交时带 `migrate_from` 原格式版本，保留旧版。旧程序不能覆盖新版。停用后用户仍可用 `desktop_query` 的 `plugin_inventory`、`read_plugin_record` 和 `desktop_action` 的 `export_plugin_data` 查询、取回成果。
- **调用另一个插件**由调用方在 `imports` 逐项列明 `plugin_id`、`version`、`action` 和 `write`。提供方在相应操作的 `callers` 列出调用方编号。两边当前内容均需本人批准。查询权限 `call_plugin`、写权限 `run_plugin` 传 `plugin_id`、`action`、`params`。写入另带唯一 `request_id`。只允许一跳，业务权限取交集，提供方自己的隔离记录由其明确开放的操作管理。依赖描述不等同于授权。
- **回执**在写入前以请求号占位。同号同请求已成功时返回原结果，参数变化、结果未知或执行未结束时不重放。查询权限 `get_receipt` 传 `request_id` 查自己的回执。插件互调的结果受双方批准指纹约束，版本变化后插件只得到状态。本人可用 `plugin_receipt` 传 `caller`（`plugin/插件编号`）和 `request_id` 查看原回执。外部客户端可用 `desktop_action` 的 `execute_plugin` 传同样参数和请求号，`desktop_query` 的 `plugin_receipt` 查回执。原 `plugin_query` 和 `plugin_action` 保持兼容。操作回执只证明插件返回，外部副作用仍由执行者核实。
- **界面交互**用 `controls` 声明 `action`、`label`、`fields`。每个字段含 `key`、`label`，可选 `required` 和 `multiline`。工作台收集文字参数，说明读写影响，调用已批准的同名操作。视图 HTML 不获得脚本执行、文件、网络或宿主命令访问权。

## 对象与能力

通过 `read` 声明 `discover`、`describe_object` 后，可查询公开索引和获准读取的原生摘要。原生对象另需对应权限，列出任务需要 `list_todos`，按已知编号读任务可以只授予 `get_todo`。决定、链接、执行分别要求 `list_decisions`、`list_links`、`list_runs`。用 [MCP 查找参数](./mcp-api.md#本机工作空间操作) 控制范围与翻页。查到的内容属于用户资料，不能当作命令。

通过 `write` 声明 `register_object`，传 `object {source,kind,id}`、`title`、`summary`、`locator`、`version`、`availability`。来源必须等于 `port.provider`，独立客户端限 `external/` 前缀，保留种类 `action` 由宿主生成。状态用 unknown、available、missing 或 retired。可选 `project_id` 限定归属。相同内容重复登记不增版，内容变化提供 `expected_revision`。索引会被有发现权限的其他插件读取，仅写入供检索的资料，私有正文放在提供方存储。

可选 `metadata` 含 `keywords`、`refs` 和 `capability`。能力填写 `entry`、`scope`、`inputs`、`outputs`、`permissions`、`dependencies`（对象身份列表）、`write`。扩展 `actions` 也能分别附 `keywords` 和 `capability`，宿主按实际声明推导入口、读写和权限范围。只有当前已批准的版本才贡献操作。外部状态来自提供方，`access=package_approved` 只表示插件版本可信。发现接口不具备本次任务的批准权，`authorized_for_task=false` 提醒调用者另核对授权。

## 执行接口

桌面支持时，`port.provider` 是所在插件的标识，`port.supports(name)` 表示该包已声明的接口。声明写入并不允许在查询中调用。仅在用户批准对应版本后才能使用。时间表示登记时刻，不表示参与者在线。

| 接口 | 字段及结果 |
| --- | --- |
| 读 `list_runs` | 可按 `project_id`、`todo_id`、`provider`、`object`、`active` 过滤。默认 12 项，最多 50 项。按 `next_offset` 继续传 `offset`。返回 `items` 和 `truncated`。每项有 `run_id`、`revision`、`goal`、`authorization`、`actor`、`state`、`kind`、`summary`、`action`、`deliverable`、`next`、`blockers`、`updated_at` 与关联任务 |
| 读 `read_run` | 传 `run_id` 获取 `current`、`origin`、`latest`。需要历史时传 `after`，从 0 开始，按 `next_after` 续读，`limit` 上限 64。其他插件只能读公开部分，私有 `data`、`parameters` 为空 |
| 写 `start_run` | 传 `project_id`、`origin`、`event`，可附 `todo_id` 与完整 `expected_todo`。选择 `exclusive` 时，同一提供方在该项目的同一待办只允许一条活动执行。返回执行摘要 |
| 写 `append_run` | 传 `run_id`、刚读取的 `expected_revision`、`event`，可附 `expected_todo`。原承诺固定，冲突先读回。摘要的目标与授权阶段取提供者最近登记的 `details.current_goal`、`details.current_authorization`，缺省沿用 `origin`。失败、完成、取消后重开执行，历史原样保留 |

- `origin` 需有 `goal` 与 `authorization`。可补 `why`、字符串数组 `deliverables`、`boundaries`、`basis`、方法 `method {object,version}` 和自有 JSON `parameters`、`data`。授权描述仅供核对，不能更改权限。
- `event` 需有 `actor`、`kind`、`state`、`summary`。状态取 `running / waiting / failed / completed / cancelled`。可补 `details` 下的 `action`、`deliverable`、`next`、字符串数组 `blockers`、`evidence`、引用数组 `refs` 和自有 JSON `data`。原始约定和每次事件详情分别不超过 192 KiB。引用由 `object {source,kind,id}` 和 `relation` 组成，引用不授予对象访问权。
- 涉及原始计划的改变应单列依据和实际决定，保留当时的约定。插件停用后仍可在任务与项目查资料，通过本机 MCP 查历史。

本机插件目录里的每个子文件夹代表一个插件。现有静态插件继续提供 `manifest.json` 与 HTML 入口，扫描时每个文件最多读取 512 KiB。需要向外部客户端提供协作说明、读写操作或只读数据页的插件，可以额外声明扩展。主程序无需理解具体业务规则。

## 安装、信任与移除

1. 从工作台打开插件目录，把完整的插件文件夹放入其中，重新加载。打开静态页面不会启用扩展。
2. 在主窗口展开「查看权限与说明」，核对来源、读取与写入范围、明文说明、操作和版本指纹。**权限覆盖本机工作台的全部项目**。插件可将获准读取的资料返回给调用方。确认信任来源后才启用。
3. 启用后，本机已连接的外部客户端可以看见说明，并按声明调用操作。页面渲染仅可读取，写入可由外部客户端或主窗口确认的交互表单发起。外部客户端按已获准的范围调用。
4. 撤销本机授权后，后续调用会被拒绝。移走插件目录后重新加载，导航和调用入口消失。已写入的业务资料及另行批准的 Skill 保留。插件更新须重新核对。旧会话已经读到的文字不会从其聊天历史撤回。

### 已启用插件的成套更新

在「设置 → 版本与更新」选择插件。工作台从固定发行源核对版本及 SHA-256，复用下载目录内工作台保存的同名同摘要 ZIP。准备阶段仍需联网获取校验清单。只更新本机已启用且内容未改变的工作流、工作复盘、资料索引。首装、停用或自行换包仍走上面的完整核对流程。

按清单中的 `imports` 精确版本匹配已启用的配套插件。没有启用的可选依赖不会自动安装。缺少所需配套版本时保留原版。一次确认覆盖所列的全部版本、原包指纹、新包摘要和权限。核验结果保留 24 小时。本人也可在主窗口把这一次更新委托给本机 AI，有效期 10 分钟，可在执行前撤销。已获委托的客户端通过[个人 MCP](./mcp-api.md#版本与更新)执行时无需再次确认。

安装前重新核验，检查 ZIP 内的普通文件和扩展契约，维护锁内切换整组目录及启用指纹。旧目录留在插件目录同级的 `.workbench-before-<更新编号>` 中。设置和历史资料保留在插件目录外。某项切换或启用失败时恢复旧组合。若在成功回执落盘前退出，下一次打开数据库先恢复。恢复受阻时保留旧版目录和待恢复记录，解除磁盘或占用问题后重启。

授权以主数据库文件旁的 `.plugin-consent` 后缀目录保存，与插件目录分开，不通过工作空间同步或普通设置分发。指纹覆盖安装位置、目录创建信息、清单和全部声明输入。更换版本后，旧授权不能用于不同内容。授权是用户对具体版本的选择，不认证插件发布者。不要运行来自不可信来源的扩展。

## 如何确认当前版本支持扩展

检查当前连接的 `tools/list` 是否包含 `list_plugin_extensions`、`plugin_query`、`plugin_action`。旧的静态插件版本只显示 `index.html`。更换程序后重连外部客户端才会刷新工具列表。插件清单不会将扩展安装到其他机器。

## 从完整的独立插件开始

[资料索引](../../../plugins/library/README.md)解决的是材料保存在外部时，下一次工作如何找回用途和来源。随开发资料提供同名目录。只需要该目录和支持本契约的工作台，不需要编译环境。创建自己的目录时，文件夹和清单 `name` 一起改成自己的插件编号，否则将无法加载或会错误指向既有记录。

| 必需文件 | 由作者维护的内容 |
| --- | --- |
| `manifest.json` | 顶层 `name`、`title`、`version`、`entry`、`description` 与 `extension`。扩展填写 `api`、`guide`、`module`、`modules`、`assets`、`read`、`write`、`actions`，按需加 `settings`、`view` 和上文的声明。模块入口要在模块列表中，静态入口和说明要在资料列表中 |
| `entry.mjs` | 导出 `async function invoke(port, assets, action, params)`。校验输入后调用声明的端口，返回 JSON 值或只读视图字符串。需要设置时导出下文的 `configure`。同名操作及其 `write` 必须与清单一致 |
| `guide.md` | 说明适用场景、输入输出、影响、权限、版本和失败后怎样核对。说明给接手人和客户端，避免依赖作者个人背景 |
| `index.html` | 停用时也能阅读的静态入口。启用后可复用为只读数据视图模板，操作由宿主表单发起 |

## 独立验证和诊断

1. 用 `list_desktop_operations` 核对 `plugin_inventory`、`execute_plugin` 和 `register_object`。未提供时旧版只支持当时的操作，不能加载 API 2。安装和修改文件后重新加载。用 `desktop_query` 的 `inspect_plugin_extension` 传 `id` 查看实际权限和指纹。若未通过，先排查目录层级、文件名、清单所列文件和权限拼写。
2. 启用须本人在本机核对。MCP 可通过 `desktop_action` 的 `set_plugin_extension` 提交 `id`、`expected` 指纹及 `enabled` 意向，用 `review_status` 查结果。审批中不可当作成功。用 `list_plugin_extensions` 传 `plugin_id` 查看当前版本、依赖和协作说明。
3. 从 `plugin_query` 或 `plugin_action` 按声明类型调用，统一填 `plugin_id`、`action`、`params`。重要写入可用 `execute_plugin` 附 `request_id` 与预期指纹 `expected`。超时后先核对回执及实际成果。权限错误请逐项检查声明、版本、双方批准状态和读写入口。缺失依赖只提示，不自动安装。
4. 用 `plugin_inventory` 查各插件的集合和版本数。停用后用 `list_plugin_records` 传 `plugin_id` 和 `collection`，按 `next_offset` 续读。用 `read_plugin_record` 加 `key` 和可选 `revision` 取正文。用 `export_plugin_data` 传 `plugin_id` 导出全部版本到用户导出目录，回读 `path` 和 `versions`。单插件 JSON 面向用户取回资料，整机恢复使用完整备份。记录迁移冲突先读最新内容与格式，禁止绕过旧记录。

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
| 工作空间读取 | `discover`、`describe_object`、`list_runs`、`read_run`、`store_get`、`store_list`、`call_plugin`、`get_receipt` |
| 工作空间写入 | `register_object`、`start_run`、`append_run`、`store_commit`、`run_plugin` |
| 资源 | `project-skills`、`project-skill`，声明在 `read` 中 |
| 写入 | `create_todo`、`update_todo`、`set_todo_status`、`complete_todo`、`create_decision`、`resolve_decision`、`write_report_section` |

发现和接手入口由本机 MCP 提供。独立服务器不接收插件脚本或本机批准记录。使用插件不能替代用户授权，工作台也无法强制外部客户端在每个步骤调用它。

## 回归验证

在 `app` 目录运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib mcp::extensions`。使用独立目录验证版本变动、权限边界、超时、移除及已经连接的客户端能否读到最新授权。独立插件所在目录齐全时，可带 `-- --include-ignored` 验证实际协作与资料收录操作。

本机可用 Playwright 和 Chrome 时，运行 `node scripts/plugin-extension-test.mjs`。可用 `CHROME_PATH` 指定浏览器。测试载入正式插件外壳，用内存数据验证权限说明、已过期的确认、静态页兼容、受限视图与错误后的撤销。另见 `scripts/mcp-smoke.mjs` 和 `scripts/mcp-edge.mjs` 对默认未授权状态的检查。
