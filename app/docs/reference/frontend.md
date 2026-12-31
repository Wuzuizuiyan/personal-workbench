# 前端（零构建链）参考

> status: active
> updated: 2026-12-31

> `src-ui/` 是 Tauri 的 `frontendDist`。原生 HTML、CSS 和 JS 由一个主窗口 `index.html` 加载。
> 0.7.0 沿用待处理优先的布局。主导航为「待决定」和「团队」提供独立入口，内置助理、会话窗口、模型设置和执行审批已退役。
> `api.js` 提供 117 个封装，对应 [117 个 Tauri 命令](./commands-api.md)。外部 AI 通过 [49 个 MCP 工具和 9 个资源](./mcp-api.md) 访问业务数据，桌面端按变更版本刷新。
> 启动和跨进程数据流见[架构](./architecture.md)。

---

### 插件与执行记录

原任务的执行详情可展开「这次用了哪些经验 · 任务审计」。按需核对工作流的只读审计入口及授权指纹，再查看适用版本、实际行动与五维依据。改进可直查复盘。复盘的回顾结果和改进详情可按执行编号返回原任务。停用后仍可只读查看原执行历史。

在项目或所属任务里展开「查看接入情况」，按需核对能登记执行的插件、当前授权和最近登记。没有记录的项目待办只保留折叠入口，不据此判断操作来源。外部客户端的直接登记只代表该客户端。勾完待办而执行仍在继续时提示核对交付回执。

插件页在本机授权说明内按需查询该提供方最近一次登记的执行。任务和项目的执行记录展示提供者、方法版本、授权和最近依据。界面无法观察外部客户端尚未上报的调用。刷新插件或撤销授权时丢弃旧的内嵌页面，避免旧内容或迟到响应复用新页面的上下文。

### 版本与更新

`js/views/settings.js` 启动时订阅 `workbench:updates` 并读取本机状态。侧栏设置入口、设置页「版本与更新」标签用红点和可访问名称提示新版。无前端定时器。进入分组时刷新本机版本、已启用插件、上次检查时间和自动检查开关。立即检查可在关闭自动检查后使用。

桌面和插件分开列出版本变化和发布说明。发布说明只写入 `textContent`。桌面版确认对话框显示文件名、校验方式及平台动作，取消时不下载。结果区显示可复制的保存路径或错误。Windows 校验后启动安装程序，Linux 提供安装命令。

插件选择「下载并核对更新」会校验可复用的下载及配套依赖。一次核对框列出整组版本、权限、来源和各包 SHA-256。取消后保留核验结果，可继续安装。选择「更新并启用」后自动刷新版本、导航和红点。勾选仅授权本机 AI 时保留撤销入口，复用已有的本机状态轮询回读结果。外部客户端在未获授权时可发起一次核对，同一组插件共用一个窗口。见[命令参考](commands-api.md#320-版本与更新6)。

### 数据与同步

`js/sync.js` 与 `css/sync.css` 使用设置页的独立分区。未配对只查询本机状态，不显示顶栏按钮。配对信息使用密码框，离开分区或提交后清空，不参与草稿保存。预览确认、解除绑定和冲突处理均需显式操作。差异和路径用纯文本展示。同步状态、后台失败和待处理数由独立顶栏按钮进入，原跨进程刷新提示仍单独存在。后台查询不能重建正在填写的表单。

配对核对先列出两端的同源历史，不预选主决定。取消不落库。预览中按同一项目核对旧行动的决定、任务、编号和备注，加入关联后还需确认同步。随手记有多条决定时，各视图提示核对，不能按返回顺序打开其中一条。

手动合并文字随输入写入本机 WebView 的 localStorage。键以工作区摘要、记录类型和 ID 隔离，内容按版本令牌和字段区分，保留明确输入的空串。重启或切回后仅同版本自动恢复；旧版本只供查看、复制和清空。清空合并文字会恢复表单原值，采用任一解决方式成功后移除该记录的所有版本。切换工作区只撤下当前显示。存储不可用时提示先复制，未提交文字不随业务上传。

旧冲突草稿里的文件地址缺少本机来源证明时仅显示文字。采用后从项目资料的「重新选择本机文件」打开原生选择框。确认对话框显示原地址和新地址，取消保持只读。也可用「委托 AI 重选」为此资料和所选目标授予 10 分钟单次许可，提示中可撤销。AI 主动提交的目标若已有该许可，直接完成，否则仅核对一次原地址和新地址。保存成功后才恢复打开入口，归档项目只读。

## 1. 原则与约束

1. **零构建链**：直接改 `src-ui/` 下的文件即生效（`npm run dev` 热重载）；无 npm 依赖树。
2. **CSP 约束**：`script-src 'self'`——**禁止内联 `<script>`**；`index.html` 只以 `src` 引入外部 JS（`static-check.mjs` D4 校验）。
3. **禁 emoji 当图标**：全部用 `window.ICO` 的 SVG 字典。
4. **禁原生 `prompt/confirm/alert`**：WebView2 不支持 `prompt/confirm`（静默返回 null）→ 一律走 `window.Dialog`。
5. **`invoke` 唯一封装**：所有后端调用经 `window.api`（统一错误 toast）。
6. **转义纪律**：用户数据插入 `innerHTML` 前一律 `U.esc`（防注入；板块名在 `App.boardName()` 内已转义）。
7. **视觉**　光谱用冷白、靛蓝、半透明曲面和圆角。铅印用朱红、炭黑、套色网点和直线分栏。两者沿用待处理优先的阅读顺序。项目色旁同时给出文字。主窗最小 900 × 600。键盘可见焦点与减少动效偏好跨主题生效。

顶栏风格按钮与「设置 → 常用 → 偏好」共用 `ui.style`（缺省 `press` 铅印，另可选 `spectrum` 光谱）。`theme` 仅控制明暗。MCP 的 `get_setting` 可核对两项偏好，未设置时返回 null。两个按钮不改变业务筛选。全景任务标题旁的小进度条按当天安排计算完成比例，筛选只影响列表，不改变分母。

同一页的「开机自动启动」读取当前 Windows 用户的 `ui.launch`，可选不启动、显示窗口或收进托盘。开发和隔离环境禁用这个控件。Windows 最小化保留任务栏按钮，点 × 才收进系统托盘。点托盘图标恢复，从托盘菜单退出。Linux 最小化交给桌面环境，关闭即退出。

---

主窗口的右键与 Shift+F10 打开工作台操作菜单。任务按 ID 查看、编辑或复制标题，空白处新建和查找，日历按日期新建。输入框保留文本操作，密码框不提供复制。方向键移动，Esc 关闭。插件 iframe 保持隔离。

## 2. 文件结构

```
src-ui/
├─ index.html          共用侧栏、顶栏、滚动容器和 10 个视图，弹层独立于切换中的页面
├─ css/
│  ├─ tokens.css       设计 token（字号/间距/圆角/动效 + --warning）+ 亮/暗/自动三主题色
│  ├─ app.css          基础组件与各视图公共规则
│  ├─ desktop.css      主窗导航、表单、主题、焦点与窄窗布局
│  ├─ studio.css       光谱与铅印的排版、导航、标识、分栏
│  ├─ brand.svg / spectrum.svg / press.svg    本地装饰图形，不依赖网络
│  ├─ focus.css / agenda.css / task-panel.css    首页、日期与任务详情
│  ├─ find.css / capture.css / projects.css      查找、随手记、项目与看板
│  ├─ workspace.css / decisions.css              设置与待决定
│  └─ skill-review.css / backup-restore.css      Skill 审校、备份与恢复
└─ js/
   ├─ util.js          window.U：日期/ISO 周/周期键/转义/toast/DOM 查询 + collapsible/clamp
   ├─ icons.js         window.ICO 公共 SVG 图标字典
   ├─ api.js           window.api 统一封装 117 个 Tauri 命令
   ├─ dialog.js        window.Dialog：应用内对话框（form/confirm/prompt；支持 textarea / hint / onReady）
   ├─ revision.js      版本跟踪，独立于 DOM 和 Tauri
   ├─ workspace.js     路由快照、页面模型、请求有效性
   ├─ catalog.js       板块、项目和插件的只读目录
   ├─ app.js           window.App 管理启动、导航、主题和刷新
   ├─ task-panel.js / focus.js / capture.js / find.js   共享交互入口
   ├─ skill-review.js / backup-restore.js        设置页的两个独立流程
   └─ views/           各视图经 App.registerView 注册（10 内置 + 1 插件宿主）
      ├─ pano.js  calendar.js  day.js  report.js
      └─ pool.js  board.js  project.js  decisions.js  settings.js  plugin.js
```

---

## 3. 加载顺序与全局命名空间

`index.html` 底部按下列顺序注册模块。`app.js` 注册启动监听，后续四个共享模块在 `DOMContentLoaded` 前就绪。

```
util.js → icons.js → api.js → dialog.js → revision.js
→ workspace.js → catalog.js → app.js → context-menu.js
→ views/pano, calendar, day, report, pool, board, project
→ team.js → team-personal.js → team-decisions.js → team-materials.js → views/team, decisions
→ skill-review.js → backup-restore.js → sync.js → views/settings → plugin-actions.js → views/plugin
→ task-panel.js → focus.js → decision-actions.js → capture.js → find.js
```

`window` 上的主要接口如下。

| 全局 | 文件 | 职责 |
|---|---|---|
| `U` | util.js | 日期（`fmtDate`/`todayStr`/`D`/`parseDate`/`dayLabel`/`daySub`/`ageOf`）、周与周期键（`isoWeek`/`weekKeyOf`/`monthKeyOf`/`quarterKeyOf`/`periodKeyOf`/`periodShift`）、`timeOf`、`esc`、`$`、`toast`（支持 `actions` 内嵌操作按钮，如删除后的「撤销」，约 5s 自动消失）、`collapsible`（卡片头 chevron 折叠，展开态会话内保留；`opts.key` / `opts.collapsed`）、`clamp`（line-clamp 长文本截断 + 「展开全文/收起」） |
| `ICO` | icons.js | 导航、操作和事件的 SVG 图标 |
| `api` | api.js | `invoke` 封装，camelCase 方法 ↔ snake_case 命令 |
| `Dialog` | dialog.js | `form(opts)` / `confirm(opts)` / `prompt(title,label,value?,opts?)`；`type:'textarea'` 多行字段（Enter 不提交）+ `onReady(overlay)` 挂载回调 |
| `createWorkspace` / `createCatalog` | workspace.js / catalog.js | 分别创建工作区与只读目录，均可在内存里单独测试 |
| `Views` | views/*.js | 视图注册表，每个视图暴露 `init()` 和 `render(isCurrent)` |
| `App` | app.js | 路由与返回、主题与项目信息、日期定位、刷新与外部变更 |
| `Find` 的对象结果 | find.js | 全局检索复用工作空间摘要。先显示命中原因，选中后读取来源、权限、依赖和近期执行，再由人进入插件、任务或项目。不访问外部定位符 |
| `PluginActions` | plugin-actions.js | 在插件页提供受控操作和独立导出。由宿主渲染文字、收集表单、提交目标操作与授权指纹。iframe 无权发送命令 |
| `RunList` | runs.js | 项目页先查活动执行，任务详情按需读取原约定、现行目标和历史。读取来自共享投影，即使提供方停用也能显示。只按纯文本渲染 |
| `TaskPanel` | task-panel.js | 由任务 ID 打开详情或来源列表。在保存前核对最新值，提交完整的 `expected` 快照。并发修改同一字段时逐项选择，原稿保留到确认保存 |
| `FocusDesk` | focus.js | 首页处理队列、上次工作的进展与多个进行中任务、当日任务列表和状态筛选 |
| `Capture` | capture.js | 结合入口日期与项目显示可修改归属；按项目保留草稿，保存后按记录编号找回 |
| `Find` | find.js | 全局检索项目、任务、随手记与决定，提供快捷操作和键盘导航 |

**启动流程**　`app.js::boot` 在首笔业务查询前读取版本号，再读取板块和项目、恢复主题和筛选并初始化视图。首屏完成时立即再读一次版本号。首屏期间的变更、首读失败或首屏加载失败都会触发补刷。

### 页面状态与更新

**写入范围**　页面用 `App.registerView(name, (model, App) => …)` 注册。只有页面自己拿到对应的 `model`，通过命名方法改变选择。跨页面入口只能通过 `App.readPage(name)` 读取冻结的 `data`、查询 `active()` 或取得 `current()` 判断函数。任务面板打开完成记录前会核对周期，读取后还要核对是否仍是同一次访问。

**导航与草稿**　打开日期、项目、看板或报告时，将完整目标交给 `App.openDay` 等导航方法。外壳先检查任务面板能否关闭，再保存出发页快照、更新目标和触发渲染。历史记录不回滚全景偏好、最近任务的项目或编辑草稿。灵感池按项目保存输入原文，取数时再去掉首尾空格。外部定位只重置目标项目的搜索。日视图和报告各自按日期与周期管理草稿，看板和设置使用外壳的修订号。

**异步结果**　全页刷新调用 `App.renderView(name)`，宿主把 `isCurrent` 传入 `render`。每次异步读取后、更新界面前检查 `isCurrent()`。检索、计数和抽屉可用 `model.requests()` 分别创建独立的请求序列，每次 `begin()` 使上一条失效。只需确认访问未变化时用 `model.guard()`。切走再返回会开启新访问，即使目标编号完全相同。页面离开不会取消已经提交的业务写入。

**新建记录的归属**　右键菜单打开时通过 `App.captureTarget()` 取得当前项目、板块和日期，传给新建任务、随手记和待决定。全局页面不沿用隐藏的项目或板块。待决定按打开表单时的项目和板块选择草稿，写入使用表单中最后确认的归属。首页快捷录入单独指定 `resume`，可接续最近任务的项目。

**列表与草稿**　切换搜索词、范围或板块后，要同步撤下旧行并检查旧事件处理器是否仍然有效。同一范围内的看板刷新等任务、进度和里程碑的查询结束后再重建列表并立即恢复未提交输入。切回板块时，静态的里程碑输入框先恢复草稿，再开始读取数据。

**插件重载**　切换插件先清除旧正文，读取失败时只展示当前插件的信息和重试入口。从插件页重载清单时，目录模块在替换快照前确认发起请求的页面仍然有效，避免旧请求使新插件的正文失效。应用启动、备份恢复仍可独立加载插件目录。

**项目范围**　`App.readPage('project').data.id` 表示正在查看的项目，`App.projectFilter` 表示项目过滤范围。项目、看板、灵感池和待决定使用过滤范围。全景、全局搜索、日期和报告保留跨项目视角。全景中 `pano_mode` 控制故事流、时间条或里程碑，`pano_stream_days`、`pano_dd_days`、`pano_macro_months` 分别保存历程、截止与里程碑窗口。

---

## 4. 视图清单（9 内置 + 1 插件宿主）

空白空间优先显示新建任务和新建项目。只有项目、板块、近日日程、当天记录、接续任务和待决定都为空时，才额外检查未排期任务数。确认没有未排期任务才显示开工区。未排期取数异常时继续显示普通全景。新建项目与新建板块分别聚焦现有表单，输入前不创建任何记录。

| 视图 | 文件 | 职责 | 主要调用命令 |
|---|---|---|---|
| **全景** | `views/pano.js` | 先处理逾期和今天截止的任务，再显示待决定与近期截止。接续区按最近更新的进行中任务展示进展。今日任务按开工日归属，无开工日时才取截止日。下方可在近期安排、工作历程间切换 | `get_work_focus`、`get_pano_summary`、`get_upcoming`、`get_event_stream`、`get_pano_gantt`、`get_pano_macro` |
| **团队** | `team.js`、`team-decisions.js`、`team-materials.js`、`team-overview.js`、`team-planning.js`、`views/team.js` | 负责人从关键决定预览并落实具体调整，各成员可查每版依据。以团队项目查看阶段与条件、协助需求、可提前认领和当前可做的事。`TeamDesk` 管理桌面会话快照。切换成员关闭旧对话框，撤权清除视图。入口与个人同步独立，参见[接口](team-api.md) | `workspace_team` |
| **日历** | `views/calendar.js` | 按可见 42 格取数，区分开工和跨日截止。支持拖拽排期、未排期列表、从日期和周序号进入日视图或报告 | `list_calendar_todos`、`list_calendar_note_dates`、`get_backlog_count`、`schedule_todo` |
| **日视图** | `views/day.js` | 日程、跨日提醒、随手记、日报和导出。重名任务显示项目或短编号。完成时间独立于开工日 | `get_day_bundle`、`get_work_focus`、`complete_todo`、`list_report_completions` |
| **报告** | `views/report.js` | 周、月、季、年切换。导出与追加绑定当前已显示的周期。按实际完成时间列明任务，保留原任务的入口 | `get_report`、`list_report_completions`、`append_report_section`、`export_report` |
| **灵感池** | `views/pool.js` | 按时间或板块查看随手记，支持跨类型查找。可把随手记转成待决定，保留来源 | `search_notes`、`note_to_decision`、`list_decisions_page` |
| **看板** | `views/board.js` | 查看任务、里程碑和板块进度。拖动任务只变更业务状态，历史指派不会触发执行 | `list_todos_range`、`list_milestones`、`list_boards_progress`、`set_board_manual_progress` |
| **项目** | `views/project.js` | 概览活跃与归档项目，详情查看任务、待决定、随手记与资料。归档内容可回查，概览和详情分别只请求一次资料 | `list_projects`、`list_todos_range`、`list_decisions`、`search_notes`、`get_project_materials` |
| **待决定** | `views/decisions.js` | 列表与详情联动。默认看待决定，可切到已决定、已放弃或全部，按项目、板块和关键词筛选 | `list_decisions`、`list_decisions_page`、`create_decision`、`resolve_decision`、`drop_decision` |
| **设置** | `views/settings.js` | 分组导航管理偏好、版本与更新、板块、技能、备份恢复和迁移记录。保留技能审阅和恢复预览两个独立确认流程 | `get_setting`、`set_setting`、`list_board_open_counts`、`reorder_boards` |
| **插件** | `views/plugin.js` | 从「插件」进入列表，主动选择后加载对应页面。本地静态页保留受限 iframe，扩展另需核对说明并批准。只读页面保留被动标签，禁止网络资源和脚本 | `list_plugins`、`read_plugin_entry`、`inspect_plugin_extension`、`set_plugin_extension`、`plugin_settings` |

**待决定与来源**　从项目、看板、灵感池进入待决定时沿用项目筛选，从全景等跨项目视图进入时查看全部项目。侧栏角标显示对应范围内可见的待决定数量。搜索时切到全部状态。详情通过 `Capture` 按编号回查来源，新版 `DecisionActions` 允许只留依据、关联正在做的工作、关联或发起独立行动，以及登记规则修订。生成未排期任务需填写动作标题。详情可暂留、恢复、本人登记规则已启用版本或记录复验依据。任务详情按精确编号回查决定，项目内近似题目仅在“核对历史”中提示。客户端应显式给 `resolve_decision` 提供 `followup` 和 `spawn_todo`。旧契约保持兼容。

**开工日和截止日**　日历、任务详情与看板在 `api.js` 统一使用 `window.Dialog.confirm`。开工日晚于截止日时先说明保留截止日，取消返回 null，不提交也不显示成功。已关联里程碑的任务详情另查有效里程碑，软删除时保留关联，恢复后显示标题。

**随手记续读**　项目详情先读 5 条，灵感池和后续批次读 50 条，各多取一条判断是否显示「加载更多」。按日期、创建时间和 ID 降序续读。切换项目、板块、关键词、分组或离开视图会使旧请求失效。加载失败保留原页。

**导航和返回**　切换视图默认从顶部开始。返回箭头或 `Alt + ←` 恢复前一页的日期、项目、筛选、滚动和可用焦点，路径只在本窗口内保留最近 24 步。任务面板优先返回来源列表，编辑未保存时先提示。`Ctrl + K` 打开全局查找，`Ctrl + Shift + N` 打开随手记。输入法组字和已打开的弹层优先处理按键。
**外部写入刷新**　`revision.js` 只负责查询版本、合并轮询和确认成功。宿主注入读取、刷新、可见性和错误提示。每 2 秒、收到 `workbench:changed` 和窗口重新可见时检查变更。读取版本失败后可点击重试。

`App.refreshCurrentView()` 同时读取板块与项目。只有两份结果都成功、访问和筛选仍有效，且没有更新的目录请求时，才一起替换 `App.catalog` 中的快照并重绘。所有主视图的 `render()` 只有在页面真正应用后才返回 `true`，有效空页面也要确认。请求失效、推迟渲染或自行处理错误时返回 `false`。宿主只在结果为 `true` 且导航仍有效时恢复草稿并确认版本。刷新正忙、抛错或遗漏返回值时，同一版本仍可重试。项目变更和返回历史页共用失效通知，灵感池和待决定立即撤下旧操作。

**筛选恢复**　启动读取的 `ui.current_project` 要等板块和项目目录都成功后再应用。目录读取失败时保留该值供同一版本重试，已归档、已删除的项目不恢复。用户主动切换项目、选择全部或返回历史页后放弃这次恢复。离开项目详情后，迟到的目录结果和归档操作不能覆盖新页面的筛选。
**窗口事件**　托盘 `navigate:day` 进入指定日期。主窗有编辑弹层时保留当前内容并提示。
**完整备份/恢复设置页（2026-10-21 接线）**：`views/settings.js` 把 `window.BackupRestore` 挂到 `#backup-restore-host`，注入 `createFullBackup` / `previewBackupFile` / `restoreFullBackup` / `backupProgress` / `cancelBackupWait`；`onRestored` 依次重载插件清单、板块、项目，并调用 `App.refreshCurrentView()`（任一失败显式抛错，不静默当成功）。设置页「导出全部数据」走 `backupRestore.create('json')`，「备份」走 `create('full')`；`backup.enabled` 开关只控制启动时 C7 SQLite 滚动备份。旧 schema 首次打开时由 `db::open_initialized` 在任何迁移前自动生成 `backups/workbench-full-pre-upgrade-*.json`，不是设置页动作。恢复前自动备份、哈希校验、失败回滚与恢复撤权由后端契约执行；是否通过以 STATUS/安装验收为准。
**项目过滤提示条**：`pool / board / project / decisions` 四个视图头部各有一个常驻容器（`.filter-banner[data-view]`，`index.html` 静态占位），`switchView` / `setCurrentProject` 统一调 `renderFilterBanner()` 维护显隐——过滤（`App.projectFilter`）生效且当前视图消费过滤时显示「项目过滤：{项目名} × 清除」，点「× 清除」走 `setCurrentProject(null)`（下钻写过滤的设计不变）；全景板块条另在卡脚小字标注「项目过滤：{项目名}（板块统计为全量口径）」——板块条本身不消费过滤，标注提示点进板块视图口径不同。
**渲染失败兜底**。翻月、切换模式和提交后重绘都调用 `App.renderView(view)`。它与导航、外部刷新复用 `runViewRender`，由宿主分配请求序号并拒绝非当前页的请求。视图内部仍需在写 DOM 前判断局部请求是否有效。只有当前请求的失败才能挂出可重试的 `.view-error`，后续重绘会清掉它。旧的目录读取即便失败也不能覆盖后发的成功页面。报告页另附请求周期与正在展示的周期。局部检索、抽屉和计数各自控制独立请求。

**主窗口位置/尺寸持久化（2026-10-21，仅 main）**：`lib.rs` 启动时读 `settings['window.main_state']`（internal JSON `{x,y,width,height,frame_width,frame_height,scale_factor}`：外框位置 + 客户区尺寸 + 外框边距 + DPI），经尺寸/DPI 校验 + 主屏优先 + `Monitor::work_area`（扣任务栏）+ 外框边距纠正后恢复；DPI 变化按保存比例保持同一逻辑尺寸；小屏时临时下调有效 min_size 但持久化仍保留逻辑 900×600 语义；Moved/Resized 只更新内存缓存（**不逐次写库**），关闭隐藏前与退出钩子落盘。

旧版会话转出的任务保留原始关联。当前界面只处理业务记录，历史来源和兼容字段见[数据模型](./data-model.md)。

---

### 团队任务与看板

- 新增工作可在「交给谁」之外展开「批量分配」，合并勾选并去重。无人或一人沿用 task_create，多人用 task_batch_create。标题、用途、交付要求、计划开始、预计完成、团队约定截止日、板块、里程碑和前置只填一次。每个任务单独推进，重试沿用原请求。
- 从团队项目页头进入看板，按待开始、进行中、已完成分列。板块、成员、阶段可组合筛选，阶段取关联里程碑所属阶段。未分组、待认领和未关联阶段均可单独筛选。前置未完成时可以认领，不能开工和交付。操作带当前任务版本，冲突后重读快照。
- 项目及板块按完成数占全部任务数的百分比显示，筛选只影响卡片。项目负责人可以新建、编辑、排序、设置颜色或删除板块。手动校准允许 0 到 100 的整数，清空恢复自动计算。已删除板块下的任务保留历史标记，仍可编辑、移入其他板块或取消归属。
- 以快照的 boards 数组判断 V5 支持。V4 仍能使用原全景、清单、单人任务和五项授权，不发送板块字段、批量操作或新增范围。

### 团队资料和委托

`TeamMaterials` 复用主窗口团队对话框，按本任务、前置工作和项目归属组织材料。展示内容经过转义。链接和附件按资料呈现，不自动访问或打开。用户自行选择要采用的共享流程版本，后续可核对两版字段及当时实际提交的结果。旧服务无 materials、uses 或 delegations 时，会提示更新团队服务，已有团队工作可继续操作。

项目中可为自己的 AI 按操作授权。默认仅勾选 read。「一键全选当前项目操作权限」勾选可用项，可再取消，确认后才签发。非负责人不能勾选 manage。AI 落实的决定显示委托人和渠道。网页只拿本机接入命令和非秘密编号。原生端负责文件选择、附件校验和凭据保管。接入参数、权限、重试和撤销见[资料与委托接口](team-materials.md)。

### 团队任务在个人视图中的呈现

`TeamPersonal` 通过主窗口 `workspace_team` 接收本人任务。`views/team.js` 负责项目，`team-personal.js` 负责个人视图。个人 API 和工作区目录里均不创建同名项目或任务。组件使用 `data-pt`、`data-team-id` 和会话代号，普通任务的菜单、拖动、修改完成时间及快捷键不会对团队编号调用个人 API。

- 全景「我的待办」含今天的个人安排、本人负责且未安排私人日期的团队工作、进行中及需要补做或核对的团队工作。团队来源和对应项目同列显示。今日截止、逾期和最近截止也进入提醒。
- 点击团队行可以核对项目目标和交付要求、返回项目、填写本机私人安排。日历和日视图优先按私人日期安排，空时认团队截止日。跨日时另外显示截止提醒。两者都没有日期仍可从未排期列表打开。修改团队日期走团队详情。
- 团队任务勾选统一提交到服务端，以服务核对结果为准。断线、原会话待发和版本冲突分别提示。改派后保留本人的私人记录，可从全景的历史记录查看。
- 当前账号在主窗口查找中可匹配本人任务、私记和步骤。日及周期报告另列当前负责且实际在该周期完成的团队交付，每件工作一次。个人统计与导出不含团队内容。退出和撤权会清理旧身份的结果、弹窗及后台视图。
- 团队及个人页在前台约每 15 秒核对一次。私稿和个人工作不依赖团队网络。离线时只显示同一有效会话的缓存和最近核对时间，离线期间不能即时获知远端撤权。

## 5. API 封装层（`api.js`）

```js
window.api = (() => {
  const call = async (cmd, args = {}) => {
    try { return await window.__TAURI__.core.invoke(cmd, args); }
    catch (e) { U.toast('操作失败：' + msg); throw e; }
  };
  return { /* 117 个 camelCase 方法，如 createTodo: (input) => call('create_todo', { input }) */ };
})();
```

- 参数名必须与 Rust 形参一致（Tauri 按名注入）。`null` 参数照传（Rust 侧 `Option`）。
- 117 个方法对应 117 个 Tauri 命令。`static-check.mjs` D2 和 D8 核对前端封装、Rust 命令及命令文档。
- `list_todos_range` 与 `list_decisions` 继续返回数组，分页查询使用对应的 `*_page` 命令。
- 主窗不再调用 `pi_*` 方法。MCP 与主窗各有独立接口，工具数和命令数分别统计。

---

## 6. Dialog 组件（`dialog.js`）

WebView2 不支持原生对话框，全部交互走此组件：

| 方法 | 返回 | 说明 |
|---|---|---|
| `Dialog.form({title, message?, fields, okText?, danger?, onReady?, onSubmit?})` | `Promise<Object\|null>` | 多字段表单；`fields` 支持 `input`（`type` text/number/password + `min`/`max`）/ `select`(`options`) / `textarea`(`rows`)，`hint` 渲染说明行；`Enter` 确认（非输入法合成、textarea 内不提交）、`Esc` / 遮罩点击关闭；`required` 校验失败 toast 提示且不关闭（不再静默返回 null）；`onReady(overlay)` 挂载回调（条件显隐 / datalist 挂接） |
| `Dialog.confirm({title, message?, okText?, danger?})` | `Promise<boolean>` | 确认框（`form` 无字段特例） |
| `Dialog.prompt(title, label, value?, opts?)` | `Promise<string\|null>` | 单字段输入（prompt 替代品；`opts` 透传 `type`/`placeholder`/`hint`/`min`/`max`/`required`） |

- 所有字段值经 `U.esc` 渲染。首个输入框自动 `focus` + `select`。
- 多字段表单可通过 `onSubmit(values)` 等待异步写入。提交期间控件暂不可用，重复点击、Esc 和遮罩不关闭窗口。成功才关闭并返回原字段值，拒绝后保留输入和原有控件可用性。回调负责报告错误，项目编辑以及链接新增、编辑使用 `api.js` 统一提示。页面刷新留在表单成功返回之后，避免刷新失败导致重复写入。未传回调时维持原确认行为。
- 项目、链接编辑把打开表单时的 `Project` / `Link` 作为 `expected`。`onSubmit` 第二个参数 `changes` 只含相对控件初值发生变化的字段，显式清空仍传空串。桌面端在写锁内校验修改字段，未改字段以 `null` 保留其他端的更新。双方对同一字段做出不同修改时保留表单并提示核对。
- 常见调用包括日视图编辑待办、看板编辑里程碑、设置页改名与删除确认。待决定的创建和结论录入由 `capture.js` 统一处理。

---

## 7. 设计 Token 与主题

- **`tokens.css`**：语义 token——字号 9 级（`--fs-display…--fs-badge` + `--fs-eyebrow` 眉标）、间距 4px 刻度（含半步别名）、圆角 5 级、动效 3 档（`--dur-1/2/3` + ease 曲线）；状态色 `--danger`/`--success`/`--warning`（落地层新增语义色，基线无——供截止密度「今天到期」柱）与 `--accent`；`--success` 状态绿解决「已决定」绿与「关卡」板块绿撞色。
- **三主题**：`:root` / `html[data-theme="light"]`、`html[data-theme="dark"]`、`@media (prefers-color-scheme: dark) html[data-theme="auto"]`；`App.applyTheme` 写 `documentElement.dataset.theme` 并持久化到 `settings.theme`。
- **样式层次**　`app.css` 提供基础组件，`desktop.css` 统一导航和表单。`studio.css` 区分两种风格，最后加载的 `decisions.css` 处理待决定页的列表和详情。
- **组件级内联变量**：`--bc`（板块色，JS 内联注入）、`--weekcol-w`（历周序号列宽，`index.html` 内联）——**不在 tokens.css 定义**，属设计模式而非缺陷（`static-check.mjs` D6 会检查这些注入点）。

---

## 8. 编码约定

1. **转义**：用户数据（标题 / 随手记 / B 层 / 决定 / 板块名）插入 `innerHTML` 前 `U.esc`；板块名统一走 `App.boardName()`（内部已转义）。
2. **DOM 访问**：`U.$(id)`（`getElementById` 封装）；`index.html` 里每个交互元素有稳定 id。
3. **渲染模式**：视图 `render()` 内 `innerHTML = ''` 后重建，或 `document.createElement` 逐条 append；`app.js` 提供 `boardColor/boardName` 取板块样式。
4. **异步竞态**　搜索输入时立即让旧结果失效，再延迟发起新请求，见 `pool.js`。
5. **无内联脚本**：事件用 `el.onclick = ...` / `addEventListener` 绑定（CSP 要求）；`onclick=` 属性不使用。
6. **排版**：`serif` 类用衬线字体；数字显示用等宽数字（tabular-nums）。

---

## 9. 相关文档

- 命令 API：[`commands-api.md`](./commands-api.md) · 数据模型：[`data-model.md`](./data-model.md) · 架构：[`architecture.md`](./architecture.md) · 开发/排错：[`dev-guide.md`](./dev-guide.md)

桌面 0.5.0 起支持 [本机插件扩展](./plugin-extensions.md)。用户核对后，外部客户端能读取插件说明并按已授权范围调用。主窗口提供本地设置表单，外部客户端不能提交。
