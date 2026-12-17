# 前端（零构建链）参考

> status: active
> updated: 2026-12-18

> `src-ui/` 是 Tauri 的 `frontendDist`。原生 HTML、CSS 和 JS 由一个主窗口 `index.html` 加载。
> 0.3.0 延续待处理优先的乙稿。主导航为「待决定」提供独立入口，内置助理、会话窗口、模型设置和执行审批已退役。
> `api.js` 提供 94 个封装，对应 [94 个 Tauri 命令](./commands-api.md)。外部 AI 通过 [42 个 MCP 工具和 7 个资源](./mcp-api.md) 访问业务数据，桌面端按变更版本刷新。
> 启动和跨进程数据流见[架构](./architecture.md)。

---

## 1. 原则与约束

1. **零构建链**：直接改 `src-ui/` 下的文件即生效（`npm run dev` 热重载）；无 npm 依赖树。
2. **CSP 约束**：`script-src 'self'`——**禁止内联 `<script>`**；`index.html` 只以 `src` 引入外部 JS（`static-check.mjs` D4 校验）。
3. **禁 emoji 当图标**：全部用 `window.ICO` 的 SVG 字典。
4. **禁原生 `prompt/confirm/alert`**：WebView2 不支持 `prompt/confirm`（静默返回 null）→ 一律走 `window.Dialog`。
5. **`invoke` 唯一封装**：所有后端调用经 `window.api`（统一错误 toast）。
6. **转义纪律**：用户数据插入 `innerHTML` 前一律 `U.esc`（防注入；板块名在 `App.boardName()` 内已转义）。
7. **视觉**　光谱用冷白、靛蓝、半透明曲面和圆角。铅印用朱红、炭黑、套色网点和直线分栏。两者沿用待处理优先的阅读顺序。项目色旁同时给出文字。主窗最小 900 × 600。键盘可见焦点与减少动效偏好跨主题生效。

顶栏风格按钮与「设置 → 常用 → 偏好」共用 `ui.style`（缺省 `press` 铅印，另可选 `spectrum` 光谱）。`theme` 仅控制明暗。MCP 的 `get_setting` 可核对两项偏好，未设置时返回 null。两个按钮不改变业务筛选。全景任务标题旁的小进度条按当天安排计算完成比例，筛选只影响列表，不改变分母。

同一页的「开机自动启动」读取当前 Windows 用户的 `ui.launch`，可选不启动、显示窗口或收进托盘。开发和隔离环境禁用这个控件。「最小化至托盘」对应 `ui.minimize_to_tray`，默认移至托盘，也可留在任务栏。点关闭始终隐藏，从托盘菜单退出。两项独立保存，真正生效的值由原生端回读。

---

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
   ├─ api.js           window.api 统一封装 94 个 Tauri 命令
   ├─ dialog.js        window.Dialog：应用内对话框（form/confirm/prompt；支持 textarea / hint / onReady）
   ├─ app.js           window.App：全局状态 + 视图路由 + 主题 + 启动
   ├─ task-panel.js / focus.js / capture.js / find.js   共享交互入口
   ├─ skill-review.js / backup-restore.js        设置页的两个独立流程
   └─ views/           各视图 IIFE，挂到 window.Views（9 内置 + 1 插件宿主）
      ├─ pano.js  calendar.js  day.js  report.js
      └─ pool.js  board.js  project.js  decisions.js  settings.js  plugin.js
```

---

## 3. 加载顺序与全局命名空间

`index.html` 底部按下列顺序注册模块。`app.js` 注册启动监听，后续四个共享模块在 `DOMContentLoaded` 前就绪。

```
util.js → icons.js → api.js → dialog.js
→ views/pano, calendar, day, report, pool, board, project, decisions
→ skill-review.js → backup-restore.js → views/settings, plugin
→ app.js → task-panel.js → focus.js → capture.js → find.js
```

全局单例（均为 `window.*` IIFE）：

| 全局 | 文件 | 职责 |
|---|---|---|
| `U` | util.js | 日期（`fmtDate`/`todayStr`/`D`/`parseDate`/`dayLabel`/`daySub`/`ageOf`）、周与周期键（`isoWeek`/`weekKeyOf`/`monthKeyOf`/`quarterKeyOf`/`periodKeyOf`/`periodShift`）、`timeOf`、`esc`、`$`、`toast`（支持 `actions` 内嵌操作按钮，如删除后的「撤销」，约 5s 自动消失）、`collapsible`（卡片头 chevron 折叠，展开态会话内保留；`opts.key` / `opts.collapsed`）、`clamp`（line-clamp 长文本截断 + 「展开全文/收起」） |
| `ICO` | icons.js | 导航、操作和事件的 SVG 图标 |
| `api` | api.js | `invoke` 封装，camelCase 方法 ↔ snake_case 命令 |
| `Dialog` | dialog.js | `form(opts)` / `confirm(opts)` / `prompt(title,label,value?,opts?)`；`type:'textarea'` 多行字段（Enter 不提交）+ `onReady(overlay)` 挂载回调 |
| `Views` | views/*.js | 视图注册表，每个视图暴露 `init()` / `render()` |
| `App` | app.js | 路由与返回、主题与项目信息、日期定位、刷新与外部变更 |
| `TaskPanel` | task-panel.js | 由任务 ID 打开详情或来源列表。在保存前核对最新值，提交完整的 `expected` 快照。并发修改同一字段时逐项选择，原稿保留到确认保存 |
| `FocusDesk` | focus.js | 首页处理队列、上次工作的进展与多个进行中任务、当日任务列表和状态筛选 |
| `Capture` | capture.js | 结合入口日期与项目显示可修改归属；按项目保留草稿，保存后按记录编号找回 |
| `Find` | find.js | 全局检索项目、任务、随手记与决定，提供快捷操作和键盘导航 |

**启动流程**　`app.js::boot` 在 `DOMContentLoaded` 后读取板块、主题、项目和筛选，再恢复历程显示偏好。绑定导航、插件和窗口事件，初始化各视图，进入全景并启动变更检查。

**视图状态**　`projectId` 表示正在查看的项目，`currentProjectId` 表示项目过滤范围。项目、看板、灵感池和待决定使用过滤范围。全景、全局搜索、日期和报告保留跨项目视角。全景中 `pano_mode` 控制故事流、时间条或里程碑，`pano_stream_days`、`pano_dd_days`、`pano_macro_months` 分别保存历程、截止与里程碑窗口。

---

## 4. 视图清单（9 内置 + 1 插件宿主）

空白空间优先显示新建任务和新建项目。只有项目、板块、近日日程、当天记录、接续任务和待决定都为空时，才额外检查未排期任务数。确认没有未排期任务才显示开工区。未排期取数异常时继续显示普通全景。新建项目与新建板块分别聚焦现有表单，输入前不创建任何记录。

| 视图 | 文件 | 职责 | 主要调用命令 |
|---|---|---|---|
| **全景** | `views/pano.js` | 先处理逾期和今天截止的任务，再显示待决定与近期截止。接续区按最近更新的进行中任务展示进展。今日任务按开工日归属，无开工日时才取截止日。下方可在近期安排、工作历程间切换 | `get_work_focus`、`get_pano_summary`、`get_upcoming`、`get_event_stream`、`get_pano_gantt`、`get_pano_macro` |
| **日历** | `views/calendar.js` | 按可见 42 格取数，区分开工和跨日截止。支持拖拽排期、未排期列表、从日期和周序号进入日视图或报告 | `list_calendar_todos`、`get_backlog_count`、`schedule_todo` |
| **日视图** | `views/day.js` | 日程、跨日提醒、随手记、日报和导出。重名任务显示项目或短编号。完成时间独立于开工日 | `get_day_bundle`、`get_work_focus`、`complete_todo`、`list_report_completions` |
| **报告** | `views/report.js` | 周、月、季、年切换。导出与追加绑定当前已显示的周期。按实际完成时间列明任务，保留原任务的入口 | `get_report`、`list_report_completions`、`append_report_section`、`export_report` |
| **灵感池** | `views/pool.js` | 按时间或板块查看随手记，支持跨类型查找。可把随手记转成待决定，保留来源 | `search_notes`、`note_to_decision`、`list_decisions_page` |
| **看板** | `views/board.js` | 查看任务、里程碑和板块进度。拖动任务只变更业务状态，历史指派不会触发执行 | `list_todos_range`、`list_milestones`、`list_boards_progress`、`set_board_manual_progress` |
| **项目** | `views/project.js` | 概览活跃与归档项目，详情查看任务、待决定、随手记与资料。归档内容可回查，资料沿用文件夹与链接模型 | `list_projects`、`list_todos_range`、`list_decisions`、`search_notes`、`list_link_folders` |
| **待决定** | `views/decisions.js` | 列表与详情联动。默认看待决定，可切到已决定、已放弃或全部，按项目、板块和关键词筛选 | `list_decisions`、`list_decisions_page`、`create_decision`、`resolve_decision`、`drop_decision` |
| **设置** | `views/settings.js` | 分组导航管理偏好、板块、技能、备份恢复和迁移记录。保留技能审阅和恢复预览两个独立确认流程 | `get_setting`、`set_setting`、`list_board_open_counts`、`reorder_boards` |
| **插件** | `views/plugin.js` | 从「插件」进入列表，主动选择后加载对应页面。保留本地插件检查与受限 iframe | `list_plugins`、`read_plugin_entry` |

**待决定与来源**　从项目、看板、灵感池进入待决定时沿用项目筛选，从全景等跨项目视图进入时查看全部项目。侧栏角标显示对应范围内可见的待决定数量。搜索时切到全部状态。详情通过 `Capture` 按编号回查来源，结论可单独保存，也可勾选生成未排期任务。放弃时保留理由。外部 AI 调用 `resolve_decision` 时应显式指定 `spawn_todo`，省略时 MCP 默认生成任务。

**导航和返回**　切换视图默认从顶部开始。返回箭头或 `Alt + ←` 恢复前一页的日期、项目、筛选、滚动和可用焦点，路径只在本窗口内保留最近 24 步。任务面板优先返回来源列表，编辑未保存时先提示。`Ctrl + K` 打开全局查找，`Ctrl + Shift + N` 打开随手记。输入法组字和已打开的弹层优先处理按键。
**顶栏刷新（外部写入同步）**：顶栏「刷新」按钮（`index.html` `.topbar .right`，复用 `.btn`）→ `App.refreshCurrentView()`——重取板块/项目缓存（视图 render 经 `boardOf`/`projectName` 读缓存）后，走与切视图同一 render 主链（`runViewRender` + 错误块兜底），并刷顶栏派生状态（`renderFilterBanner` / `updateDecBadge`）；与切视图的差异：不重置 `.content` 滚动（保留阅读位置）、不碰导航高亮，并发点击去重。插件视图「重新加载」按钮复用同一主链。外部写入同步已接：启动 `startChangePolling()` 每 2s 调 `get_change_revision`，revision 变化即 `refreshCurrentView`；同时监听 Tauri `workbench:changed` 事件触发立即轮询。`document.hidden` 时暂停，重新可见先补一次；revision 读取失败显示可点击重试；刷新并发合并，未实际消费的 revision 不推进基线，下一轮重试/补刷。
**窗口事件**　托盘 `navigate:day` 进入指定日期。主窗有编辑弹层时保留当前内容并提示。
**完整备份/恢复设置页（2026-10-21 接线）**：`views/settings.js` 把 `window.BackupRestore` 挂到 `#backup-restore-host`，注入 `createFullBackup` / `previewBackupFile` / `restoreFullBackup` / `backupProgress` / `cancelBackupWait`；`onRestored` 依次重载插件清单、板块、项目，并调用 `App.refreshCurrentView()`（任一失败显式抛错，不静默当成功）。设置页「导出全部数据」走 `backupRestore.create('json')`，「备份」走 `create('full')`；`backup.enabled` 开关只控制启动时 C7 SQLite 滚动备份。旧 schema 首次打开时由 `db::open_initialized` 在任何迁移前自动生成 `backups/workbench-full-pre-upgrade-*.json`，不是设置页动作。恢复前自动备份、哈希校验、失败回滚与恢复撤权由后端契约执行；是否通过以 STATUS/安装验收为准。
**项目过滤提示条**：`pool / board / project / decisions` 四个视图头部各有一个常驻容器（`.filter-banner[data-view]`，`index.html` 静态占位），`switchView` / `setCurrentProject` 统一调 `renderFilterBanner()` 维护显隐——过滤（`state.currentProjectId`）生效且当前视图消费过滤时显示「项目过滤：{项目名} × 清除」，点「× 清除」走 `setCurrentProject(null)`（下钻写过滤的设计不变）；全景板块条另在卡脚小字标注「项目过滤：{项目名}（板块统计为全量口径）」——板块条本身不消费过滤，标注提示点进板块视图口径不同。
**渲染失败兜底**：视图 `render` 主链（`switchView` 与 `setCurrentProject` 共用 `runViewRender`）失败时不再抛给调用方——`api.js` 的 toast 只是瞬时提示，持久错误态由视图内常驻错误块承担：`.view-error` 挂在目标视图容器 `.page` 顶部（「加载失败：{消息} · 重试」，样式同 `.filter-banner` 的中性纸感 + `--danger` 描边），「重试」重跑同一主链（每次渲染尝试前清旧块，失败方重画 → 重试失败不会递归、成功即移除），只加这一块、不清空视图静态 DOM（视图靠稳定 id 复用骨架）。待决定页切换筛选时也使用同一错误块，重试时保留原筛选。

**主窗口位置/尺寸持久化（2026-10-21，仅 main）**：`lib.rs` 启动时读 `settings['window.main_state']`（internal JSON `{x,y,width,height,frame_width,frame_height,scale_factor}`：外框位置 + 客户区尺寸 + 外框边距 + DPI），经尺寸/DPI 校验 + 主屏优先 + `Monitor::work_area`（扣任务栏）+ 外框边距纠正后恢复；DPI 变化按保存比例保持同一逻辑尺寸；小屏时临时下调有效 min_size 但持久化仍保留逻辑 900×600 语义；Moved/Resized 只更新内存缓存（**不逐次写库**），关闭隐藏前与退出钩子落盘。

旧版会话转出的任务保留原始关联。当前界面只处理业务记录，历史来源和兼容字段见[数据模型](./data-model.md)。

---

## 5. API 封装层（`api.js`）

```js
window.api = (() => {
  const call = async (cmd, args = {}) => {
    try { return await window.__TAURI__.core.invoke(cmd, args); }
    catch (e) { U.toast('操作失败：' + msg); throw e; }
  };
  return { /* 94 个 camelCase 方法，如 createTodo: (input) => call('create_todo', { input }) */ };
})();
```

- 参数名必须与 Rust 形参一致（Tauri 按名注入）。`null` 参数照传（Rust 侧 `Option`）。
- 94 个方法对应 94 个 Tauri 命令。`static-check.mjs` D2 和 D8 核对前端封装、Rust 命令及命令文档。
- `list_todos_range` 与 `list_decisions` 继续返回数组，分页查询使用对应的 `*_page` 命令。
- 主窗不再调用 `pi_*` 方法。MCP 与主窗各有独立接口，工具数和命令数分别统计。

---

## 6. Dialog 组件（`dialog.js`）

WebView2 不支持原生对话框，全部交互走此组件：

| 方法 | 返回 | 说明 |
|---|---|---|
| `Dialog.form({title, message?, fields, okText?, danger?, onReady?})` | `Promise<Object\|null>` | 多字段表单；`fields` 支持 `input`（`type` text/number/password + `min`/`max`）/ `select`(`options`) / `textarea`(`rows`)，`hint` 渲染说明行；`Enter` 确认（非输入法合成、textarea 内不提交）、`Esc` / 遮罩点击关闭；`required` 校验失败 toast 提示且不关闭（不再静默返回 null）；`onReady(overlay)` 挂载回调（条件显隐 / datalist 挂接） |
| `Dialog.confirm({title, message?, okText?, danger?})` | `Promise<boolean>` | 确认框（`form` 无字段特例） |
| `Dialog.prompt(title, label, value?, opts?)` | `Promise<string\|null>` | 单字段输入（prompt 替代品；`opts` 透传 `type`/`placeholder`/`hint`/`min`/`max`/`required`） |

- 所有字段值经 `U.esc` 渲染；首个输入框自动 `focus` + `select`。
- 常见调用包括日视图编辑待办、看板编辑里程碑、设置页改名与删除确认。待决定的创建和结论录入由 `capture.js` 统一处理。

---

## 7. 设计 Token 与主题

- **`tokens.css`**：语义 token——字号 9 级（`--fs-display…--fs-badge` + `--fs-eyebrow` 眉标）、间距 4px 刻度（含半步别名）、圆角 5 级、动效 3 档（`--dur-1/2/3` + ease 曲线）；状态色 `--danger`/`--success`/`--warning`（落地层新增语义色，基线无——供截止密度「今天到期」柱）与 `--accent`；`--success` 状态绿解决「已决定」绿与「关卡」板块绿撞色。
- **三主题**：`:root` / `html[data-theme="light"]`、`html[data-theme="dark"]`、`@media (prefers-color-scheme: dark) html[data-theme="auto"]`；`App.applyTheme` 写 `documentElement.dataset.theme` 并持久化到 `settings.theme`。
- **样式层次**　`app.css` 提供基础组件，`desktop.css` 统一导航和表单。`studio.css` 区分两种风格，最后加载的 `decisions.css` 处理待决定页的列表和详情。
- **组件级内联变量**：`--bc`（板块色，JS 内联注入）、`--weekcol-w`（历周序号列宽，`index.html` 内联）——**不在 tokens.css 定义**，属设计模式而非缺陷（`static-check.mjs` D6 已知误报）。

---

## 8. 编码约定

1. **转义**：用户数据（标题 / 随手记 / B 层 / 决定 / 板块名）插入 `innerHTML` 前 `U.esc`；板块名统一走 `App.boardName()`（内部已转义）。
2. **DOM 访问**：`U.$(id)`（`getElementById` 封装）；`index.html` 里每个交互元素有稳定 id。
3. **渲染模式**：视图 `render()` 内 `innerHTML = ''` 后重建，或 `document.createElement` 逐条 append；`app.js` 提供 `boardColor/boardName` 取板块样式。
4. **异步竞态**：搜索类交互加**防抖 + 请求序号**（仅渲染最后一次请求的响应，`pool.js` 范式）。
5. **无内联脚本**：事件用 `el.onclick = ...` / `addEventListener` 绑定（CSP 要求）；`onclick=` 属性不使用。
6. **排版**：`serif` 类用衬线字体；数字显示用等宽数字（tabular-nums）。

---

## 9. 相关文档

- 命令 API：[`commands-api.md`](./commands-api.md) · 数据模型：[`data-model.md`](./data-model.md) · 架构：[`architecture.md`](./architecture.md) · 开发/排错：[`dev-guide.md`](./dev-guide.md)
