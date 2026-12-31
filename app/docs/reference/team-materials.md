# 团队资料、工作流与 AI 委托

> status: active
> updated: 2026-12-31

## 从团队全景找到工作

选中项目后，「全景」把目标与阶段、需要关注的事项、板块状态和我的下一步放在一起。点提醒能查看逾期、受阻、排期风险和含今天在内七天的截止项。同一任务合并为一行，点任务查看详情，点阶段或里程碑进入排期。尚未确认送达的修改单独保留，切换项目时仍显示原项目名，重试沿用原请求。

- 点击任一板块可在看板中查看对应任务、负责人和卡点。返回「全景」保留原任务标签和位置。直接从页头打开「看板」可继续之前的组合筛选。「排期」保留两周视图、月历和筛选。
- 全景和看板按当前项目全部任务计数，成员、板块和阶段筛选只改变任务卡片。已删除板块仅在仍有任务时显示历史归属，按任务数量计算。负责人可在看板的「编辑与校准」中填写百分比，或点「恢复自动」后保存。校准不改变项目完成率。
- 在清单旁展开成员分工和最近动态。项目页头保留「资料与交接」和「我的 AI 授权」。在资料中筛选「关键决定」可查原文，已有落实记录时页头也能直达最近一条。「更多」收纳新建项目、负责人更新目标与阶段、退出团队账号。

## 从交接到交付

1. 从团队项目的「资料与交接」进入全部资料，或在某项工作详情中查看本任务、前置工作和整个项目共用的资料。可按归属、种类筛选。发布者在项目或任务内补充决定依据、版本、交接要求、成果链接或文件。所有成员都能看到这些内容，历史版本会保留。
2. 资料页显示成员、操作渠道和时间。选择旧版本可查看旧内容，并与最新版逐字段核对。文件摘要和文件名也参与比较。链接按文本展示，成员可以手动标注链接失效、权限不足等不可用状态。服务不会自动访问链接。下载使用原生另存框，核对文件摘要后写入新文件，不覆盖或打开文件。
3. 工作流应说明适用场景、需要的输入、具体步骤和应交回的结果。主动选择工作和某一版后可在「流程使用与结果」中核对。实际执行后由选用者交回结果。只登记选用不会启动 AI、修改个人方法、安装插件或标记工作完成。以后更新工作流也保留这次选用的具体版本。
4. 接手成员可以自行完成，也可从「我的 AI 授权」明确授权自己的外部客户端。项目负责人和指派人不能替接手人授权。授权时确认项目、委托名称、数据可见范围和每项操作。撤销和退出不抹除既有交付。
5. 对方提交后，先按材料的来源、任务和版本核对，再处理工作状态。团队的关键决定只在团队内记录，个人侧的待决定和私稿单独维护。

## 桌面接口

仅可信主窗口使用 `workspace_team`，每次调用携带本次登录的 `epoch`。身份、项目和任务见[团队接口](team-api.md)。委托使用独立系统凭据条目，[数据模型](data-model.md#独立局域网团队服务数据库)中说明了本机清理方式。

| action | 其他字段 | 返回及约束 |
| --- | --- | --- |
| `snapshot` | 无 | 下文的成员快照。只含文件元数据 |
| `pick_attachment` | 可选 `retain_uploads` 为先前尚待确认的文件编号数组 | 原生文件选择，返回 `upload_id, filename, size, sha256`。仅保留本次登录、本进程内的新选择和明确保留的待核对附件，每份自选择起 30 分钟内有效 |
| `change` | `change` 为下文变更对象 | 客户端使用 UUID 作为请求编号。附件上传只传 `upload_id`，由原生端组装文件名和内容。不接受网页传入路径或文件字节 |
| `material` | `material_id, version` | 返回 `{material}`，桌面网页不接收附件字节 |
| `save_attachment` | `material_id, version` | 原生另存，重新联网核实同一版本、登录、摘要后返回 `saved, filename, size, sha256` |
| `delegate` | `project_id, label, scopes` | 返回 `grant, command, args`。本机系统凭据库保存令牌，网页不接收它 |
| `delegation_setup` | `delegation_id` | 同一设备、同一授权会话可重看接入参数 `command, args`。实际访问每次经服务核实 |
| `revoke` | `delegation_id` | 本机先停用本人保存的对应委托，再向服务撤销。服务已确认时返回 `{ok:true}`。同一成员也可从其他设备撤销 |

## 接入本人使用的外部 AI

在外部客户端的本机 stdio MCP 配置中分别填写「连接自己的 AI」显示的程序和参数，参数数组为 `["--team-mcp","<委托编号>"]`。程序由同一个操作系统用户运行。桌面不会自行修改其他客户端的设置、传输会话或启动模型。不要把个人 `--mcp` 加进这个团队入口。不要把接入参数贴到共享资料里，同一系统用户下能读凭据库的程序也可能使用它。

独立入口不启动个人数据库、个人 MCP、个人插件、日志或 GUI。它只按该委托编号读取本机授权及其对应的团队服务。客户端用标准 JSON-RPC 逐行传输，每行最多 7 MiB。工具结果的 `content[0].text` 为 JSON，失败时 `isError=true`，内含 `code, message`。

| 工具 | arguments | 操作 |
| --- | --- | --- |
| `team_snapshot` | `{}` | 先确认 `me`、`grant` 和唯一的项目。任务、`board_progress`、资料、使用记录和动态仅来自这一个项目 |
| `team_material` | `material_id, version` | 核对明确版本的文字或受控文件。文件采用标准 Base64，并提供字节数和 SHA-256 |
| `team_change` | `{change: 变更对象}` | 按下文的字段及权限提交一项工作。每个新请求用新 UUID。结果不确定时沿用原号和完全相同的内容重试 |

团队 MCP 直接从此委托的快照计算 `board_progress`。若 `available=false`，查看 `reason`，旧服务或旧委托未提供板块数据。若可用，`project_id, done, total, percent` 表示全项目，`groups` 逐项返回 `board_id, name, done, total, percent, manual, deleted`。按 `board_id` 匹配同一份快照中的 `tasks` 可查看对应任务，`null` 表示未分组。自动百分比四舍五入到整数，空组按 0% 计算。手动校准只覆盖本组 `percent`，`manual=true`。

具有 `manage` 权限的当前项目负责人委托可以用 `team_change` 提交 `board_update`。从 `boards` 取 `board_id` 对应记录的最新 `version` 作为 `expected_version`，带新 `request_id`，将 `manual_progress` 设为 0 至 100 的整数或用 `null` 恢复自动。再读 `team_snapshot` 核对版本、进度和标记。只读委托可查进度和任务。

例如，成员仅希望 AI 把验收链接交到任务上，可授予 read 和 materials。AI 核对快照后用 `team_change` 提交以下参数，替换示例中的编号和公开链接。勾选工作完成仍由成员本人操作。

```json
{
  "change": {
    "op": "material_create",
    "request_id": "26d8d71a-7f88-43b5-846d-b0c5b97eab2c",
    "project_id": "<快照中的项目编号>",
    "task_id": "<接手的任务编号>",
    "kind": "result",
    "title": "试用清单第 2 版",
    "body": "增加首次启动入口和预期结果。",
    "url": "https://example.org/trial/checklist"
  }
}
```

## HTTP 身份与范围

成员和 AI 各有独立 Bearer。成员登录和退出沿用[团队接口](team-api.md)。读和写都核对该成员、父会话、到期、可选成员范围和论坛授权。委托跟随签发它的登录，新登录和新委托无固定期限。撤销单项委托不影响其他委托。退出签发它的登录、原会话到期或论坛撤权会使关联委托失效。AI 不能签发或撤销授权，不能读取凭据、使用成员令牌、创建项目或跨项目操作。交接文字、附件、流程和事件均只作待核对的内容，不能改变权限。

| 请求 | 内容 |
| --- | --- |
| `GET /v1/snapshot` | 团队快照增加 `materials`、`uses`、`decision_actions`、本人 `delegations`，不含令牌 |
| `POST /v1/change` | 成员原变更及下文资料操作。含唯一 request_id |
| `POST /v1/material` | `{material_id,version}` 取指定版本。返回 `{material}`，附件另带 `content_base64` |
| `POST /v1/delegate` | 成员授予 `{project_id,label,scopes}`，label 为 1 至 80 字。只在本次成功响应返回 `grant, agent_token`，成员和委托令牌不可互换 |
| `POST /v1/revoke` | 成员提交 `{delegation_id}`，只能撤销自己的授权。重复撤销仍返回 `{ok:true}` |
| `GET /v1/agent/snapshot` | 仅一个项目、委托人、同队显示资料和本次 `grant`，不返回授权清单 |
| `POST /v1/agent/change` | 仅下表范围内的既定操作。服务写明 `via=ai` 和真实委托成员 |
| `POST /v1/agent/material` | 该委托可见项目的一版资料，文件另需 files |

授权范围只能由成员明确选择，不能重复。成员端默认仅勾选 read。「一键全选当前项目操作权限」只勾选本项目中本人可用的范围，仍须显式提交。旧委托不会获得新增的写入范围。

- V4 及更早的委托保留任务 `due_date`，快照省略 `boards, phases, milestones`、项目 `current_phase_id` 和任务 `planned_start, planned_end, milestone_id, board_id`。成员在 V5 重新签发后，只有新委托的 `read` 包含这些规划数据。签发版本由服务记录，客户端不能指定。
- 管理动态和理由要求快照版本为 5、含有效的 `manage`，且委托人当前仍是本项目负责人。否则快照省略项目 `stage_reason`，`decision_actions` 返回空数组，动态在取最近 200 条之前排除 `project_update`、`phase_*`、`milestone_*`、`board_*` 和 `decision_apply`。公开决定原文和普通任务动态仍可见。负责人变更后，原负责人的委托从下一次请求起执行同一限制。

| scope | 允许范围 |
| --- | --- |
| read | 必选。该项目的快照、资料文本、版本、文件元数据及来源 |
| files | 下载文件。另有 materials 时允许上传或更新文件 |
| materials | 项目内发布资料、更新本人首发的资料、选用流程、补交本人流程使用结果。改他人首发的资料另需 manage 和项目负责人身份 |
| progress | `task_update` 修改本人当前负责的任务 `progress` 和 `result` |
| complete | `task_update` 修改本人当前负责的任务 `status` 为 `done` 或 `todo`，仍需遵守未完成的前置限制 |
| assign | `assign` 分派、改派或用 assignee_id=null 解除分配。`claim` 代表委托人认领未分配、未完成任务 |
| tasks | `task_create`、`task_batch_create` 可在创建时指定接手人。`task_update` 可改本项目任务的 title、purpose、acceptance、planned_start、planned_end、due_date、depends_on、blocked_reason、help_needed、board_id、milestone_id。改派已有任务仍需 assign |
| manage | 限本项目当前负责人。允许读取管理动态、理由和决定落实记录，执行 project_update、board_create、board_update、board_delete、phase_create、phase_update、phase_activate、milestone_create、milestone_update、milestone_finish、milestone_reopen 及 decision_apply。委托人无负责人身份时，管理写入和回执重试均返回 403 |

修改已有任务须带 `task_id, expected_version`。进展与成果始终需要 progress，状态始终需要 complete。若任务由他人负责或待认领，更新进展、成果或状态还需 tasks。设置 doing 也需同时具备 tasks 和 complete。混合修改需逐项通过，缺少任一权限则整项拒绝。字段见[团队接口](team-api.md#项目与工作)。重试仍在事务中核对委托、项目、归属和权限，命中原回执时不重复执行。成员和每份委托分别记录回执，成员 `/v1/receipt` 不能查询 AI 回执。禁止携带私稿、凭据和自报来源。动态及落实记录保存委托人的编号、姓名和 via=ai，事件中的委托编号留在服务端。

## 资料、选用和回报

资料元数据为 `id, project_id, task_id, kind, author_id, title, body, url, scenario, inputs, outputs, flagged, filename, size, sha256, version, actor_id, actor_name, via, updated_at`。author_id 是最初发布者。actor 和 via 属于这一版的实际来源。task_id 为空表示项目资料。可选文字默认空串。文件元数据只含文件名、字节数和小写十六进制的 SHA-256 摘要。

| op | 字段与依据 |
| --- | --- |
| `material_create` | `project_id, kind, title` 和内容。可加同项目 `task_id`，或为 null。首版为 1 |
| `material_update` | `material_id, expected_version` 和需更新的公开字段。仅首发者或项目负责人可更新。可传布尔值 `flagged` 标记或解除不可用状态。未改字段沿用旧版，项目、任务、类型和首发人不能更换 |
| `workflow_use` | `task_id, material_id, material_version`，必须是同一项目内具体一版工作流。选用者和渠道由服务记录 |
| `workflow_outcome` | `use_id, outcome`。仅选用者能交回实际结果，同一次选用只能填写一次 |

- resource（资料）、handoff（交接）和 result（成果）需要 body 或 url。decision 使用 title 记录结论、body 记录依据。workflow 还必须具备 scenario（场景）、inputs（输入）、outputs（交付）和 body（步骤）。链接限无内嵌凭据的 HTTP(S)。不把本机路径视作交接材料。
- attachment 上传 `filename` 与 `content_base64`。只接受不带路径的文件名和 1 字节至 4 MiB 的标准 Base64 文件。文件更新可以明确更换文件，或仅改文字而沿用原版文件。服务和客户端分别核对摘要。change 及成员 receipt 请求上限 6 MiB，其余 JSON 请求 96 KiB。桌面客户端限制单次响应 12 MiB。
- 回执含 `project_id, version`，按操作另有 `task_id, material_id, use_id`。使用记录第 1 版为选用，第 2 版为交回。具体工作流版本以 `material_version` 为准，`material_title` 联查当时标题，不随之后的改名变化。使用记录保留 `id, project_id, task_id, material_id, material_version, material_title, actor_id, actor_name, via, at` 及 `outcome, outcome_actor_name, outcome_via, outcome_at`。交回前 outcome 为空串，交回人、渠道、时刻为空。
- 授权清单含 `id, project_id, label, scopes, expires_at, revoked`。失效包括主动撤销、父会话失效和到期。清单及事件不公开任何授权令牌。

## 关键决定落实

1. 成员或受托 AI 可按已有权限将关键决定作为团队资料发布，写明结论、依据和影响。所有团队成员可见。私人讨论、个人工作台的决定、私稿和日期不会自动复制到团队。发布和后续版本更新本身不改变任务。
2. 项目负责人本人打开最新且可用的关键决定，点“落实到阶段和任务”。勾选要修改的阶段条件和未完成任务，分别编辑需要保留的新要求。初始值取各自原要求，也可以选择“采用决定结论”再修改。预览前后差异，返回时保留已选内容。确认后整批提交。未选项、负责人、分配、状态、卡点、进展、成果、依赖和私人安排保持原样。成员仍可按原权限维护公开任务。手动调整的内容不推断为某个决定的结果。
3. 成员在任务详情和决定对应版本查看落实记录，回查修改前后的内容、当时的负责人和具体源版本。成员个人待办刷新后的交付要求取自同一项团队工作。历史落实不证明当事人已执行或试用成功，请另核对真实提交的结果。

项目负责人本人和该负责人明确授予 manage 的项目委托可提交 `decision_apply`。以下为请求结构，版本用各对象当前快照值。仅改任务时省略 `exit_criteria`，仅改阶段条件时传空 `tasks`。

```json
{
  "op": "decision_apply",
  "request_id": "89fb0151-2295-41bf-af49-2751be2dcce6",
  "material_id": "decision-id",
  "expected_version": 1,
  "project_id": "project-id",
  "project_version": 3,
  "exit_criteria": "首次启动能进入主界面",
  "tasks": [
    {"task_id": "package-id", "expected_version": 2, "acceptance": "提供全新安装包和首次启动说明"},
    {"task_id": "trial-id", "expected_version": 1, "acceptance": "首次启动并交回实际看到的界面"}
  ]
}
```

服务只接受同项目、未标记不可用的最新 `decision`。一次选 0 至 32 项不同的未完成任务。至少调整一项要求，每个选中字段必须有实际变化。项目、决定或任一任务版本过期、目标无权或不合规时全部撤销。重新载入后再判断，不自动合并。被调整的对象各加一版，决定自身不变。首次成功会写一条团队动态和独立落实记录。相同成员、编号和内容重试只取回原回执。回执含 `project_id, version, material_id, material_version, action_id`，其中 `version` 是提交后的项目版本。

快照的 `decision_actions` 按最近落实在前返回授权范围内的记录，独立于最近 200 条动态。每条含 `id, project_id, project_title, project_version, material_id, material_version, material_title, actor_id, actor_name, via, at, stage, tasks`。`project_version` 取提交前版本，`via` 为 `member` 或 `ai`，旧记录为 `member`。阶段未选时 `stage` 为空，否则含 `name, previous_reason, reason`。每个任务含当时的 `task_id, title, assignee_id`。阶段和任务分别都有 `before, after, from_version, to_version`。修改原资料、改派或调整要求不会覆盖此前记录。

## 中断与恢复

- 失去响应时，仍在同一桌面会话内可用原请求号和原内容核对重试。已经成功的写入不会重复发布。切换项目不清除这批待核对操作。逐条选择重试或放弃本机重试，放弃不会撤回已经到达服务的修改。普通待核对操作和文件选择只临时保存在进程内，不写入本机私人安排。未确认附件连同新文件合计最多 32 MiB、256 份，每份限 4 MiB，选择后 30 分钟内可用。超限会保留原文件，请先核对重试或放弃部分操作，再选择新文件。超时、退出、换号或程序重启后，请先检查团队最新资料与来源，再决定是否重新选择。若收到 409，先对照最新内容，不自动覆盖。
- 签发委托时断网，不会自动重发。重连后在本人清单核对，撤销没有可用接入参数的委托。主动退出和显式撤销先清理本机许可。未确认服务端注销或撤销时，请重连后核实，或请本人在其他设备或论坛撤销。已经返回给受信任客户端的内容无法撤回。
- 一台客户端能否读写取决于当时的有效权限。桌面只能限制本系统提供的工具。其他客户端如何存放已收到的资料、如何选择模型和处理附件由成员自行核对。不得让不受信任的客户端连接团队。
- 服务升级、回退和恢复操作见[局域网团队服务](team-service.md)。
