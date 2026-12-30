# 局域网团队接口

> status: active
> updated: 2026-12-30

## 身份和边界

一个独立[团队服务](team-service.md)对应一个稳定的 `team_id`。同一论坛账号在此团队获得稳定的 `member.id`。成员无需导入个人项目或登录个人同步。个人数据库、工作台凭据、论坛应用密钥和团队身份分开管理。业务正文一律按资料展示。

桌面主窗口经 `workspace_team` 调用 Rust 客户端。`status` 只返回公开会话信息，`inspect` 获取团队名称、论坛来源和客户端编号。用户确认后 `login` 重新检查地址和配置，打开系统浏览器。授权页使用 `profile`、单次 `state` 和 PKCE S256，回调固定为 `http://127.0.0.1:48736/workbench-team/callback`。本机最多等 150 秒，`cancel` 可中断。团队主机和论坛均要求 HTTPS，受控回环测试单独开放。

论坛应用密钥只由服务持有。服务通过 `/oauth/token` 交换授权码，通过 `/oauth/userinfo` 读取身份和授权编号，在登录及业务请求时向 `/oauth/session-status` 核实授权。客户端不会得到论坛令牌。桌面登录时生成新 `epoch`，供当前窗口核对后续请求及晚到的响应。退出先删除本机凭据，再尝试注销服务会话。注销失败时显示尚未确认。新登录和由它签发的委托无固定期限。为兼容要求 RFC 3339 时间的旧桌面，v1 的 `expires_at` 用 `9999-12-31T00:00:00.000Z` 表示无固定期限。旧会话和委托仍按签发时的时间失效，重新登录不会恢复原委托。

## HTTP 入口

使用 UTF-8 JSON，操作字段为蛇形命名。团队客户端不跟随重定向，不把密钥放入 URL。服务拒绝 Cookie 与查询串。

| 路径 | 输入 | 返回 |
| --- | --- | --- |
| `GET /v1/forum` | 公开元数据 | `team_id, team_name, origin, client_id, redirect_uri` |
| `POST /v1/login` | `code, verifier` | `session_token, team_id, member, expires_at`。令牌仅由原生端使用 |
| `GET /v1/snapshot` | 成员 Bearer 凭据 | `team_id, team_name, me, members, projects, phases, milestones, boards, tasks, events, materials, uses, decision_actions, delegations` |
| `POST /v1/change` | 成员 Bearer 凭据、下表中的变更 | `project_id, version`，单项任务另有 `task_id`，批量另有 `task_ids`，板块另有 `board_id`，关键决定落实另有 `action_id, material_id, material_version`。随后重读快照 |
| `POST /v1/receipt` | 成员 Bearer 凭据和原始变更对象，只读核对 | `{found:false}` 或 `{found:true,receipt}`。按当前身份和完整请求核对，不同内容复用编号返回 409 |
| `POST /v1/logout` | 成员 Bearer 凭据、空对象 | `ok`。不要求论坛在线 |

[团队资料和委托](./team-materials.md)还提供成员端 `POST /v1/material`、`POST /v1/delegate`、`POST /v1/revoke` 以及受限的 `/v1/agent/snapshot`、`/v1/agent/change`、`/v1/agent/material`。桌面 `workspace_team` 同时支持资料变更、原生文件选择、下载、版本核对、授权与撤销。团队 AI 只从独立 `--team-mcp <委托编号>` 入口使用这些受限的团队服务请求。

成员只展示 `id, name, username`。项目含目标、阶段、进入下一阶段的条件、最近阶段调整依据 `stage_reason` 和负责人。任务标出 `assignee_id`、`assignment`（`assigned`、`claimed` 或 `unassigned`）、状态、实际进展、阻塞原因、协助需求、结果和前置编号。最近 200 条事件按写入顺序倒序返回。归属及阶段依据不依靠该窗口推断。时间使用 UTC RFC3339。字段和存储边界见[数据模型](data-model.md#独立局域网团队服务数据库)。

## 项目与工作

每次写入为一个 JSON 对象，含 `op`、唯一 `request_id` 及该操作的字段。改动已有对象需要 `expected_version`。同一成员重发同一内容和编号会取得原回执，不重复写入。更改内容须换请求编号。操作者从当前有效身份取得。

| `op` | 业务字段与条件 |
| --- | --- |
| `project_create` | `title, goal, stage, exit_criteria`。创建者负责项目 |
| `project_update` | `project_id, reason` 和需要更新的项目字段。限负责人，调整须给出依据 |
| `decision_apply` | 限项目负责人或其获 manage 授权的 AI。带 `project_id, project_version, material_id, expected_version, tasks`，可选 `exit_criteria`。按已公开决定的原版核对实际修改，详见[关键决定落实](team-materials.md#关键决定落实) |
| `task_create` | `project_id, title, purpose, acceptance`。可附 `assignee_id, depends_on, planned_start, planned_end, due_date, milestone_id, board_id` |
| `task_batch_create` | 同单项创建，用必填的 `assignee_ids` 数组替换 `assignee_id`。1 到 64 个互不重复的本团队有效成员编号，按输入顺序每人一条 |
| `task_update` | `task_id` 和要修改的字段。可修改标题、用途、交付要求、`status, depends_on, blocked_reason, help_needed, progress, result, due_date, planned_start, planned_end, milestone_id, board_id` |
| `assign` | `task_id, assignee_id`。可分派无人负责的任务或改派已有负责人，传 `null` 解除分配 |
| `claim` | `task_id`。仅未完成且无人负责的任务能认领。版本检查与写入同一事务 |

批量创建在同一写事务核对项目、成员、日期、板块、里程碑及依赖。已有白名单时，已移出的历史成员不可再接收分配。任一项失败，任务、依赖、事件和回执均不写入。成功只记一条批量动态，返回 `{project_id,version:1,task_ids:[…]}`。原号原内容重试返回相同编号与顺序。各任务初始为 assigned、todo、第 1 版，后续进度、依赖及完成事实分别维护。

允许团队成员开单、分配、认领、维护公开进展。状态为 `todo, doing, done`。未完成的前置允许提前认领，不能直接开工或完成。服务拒绝自依赖、跨项目和循环依赖。补充依赖不会自动写入人为卡点，达成前置不会改动下游状态。任务完成后，`done_at`、`completed_by`、`completed_via` 由服务记录完成时刻、成员和渠道（member 或 ai）。重开清空完成事实，事后补充进度不会改写这三个字段。升级前缺少完成证据的工作仍保持完成，时刻为空。进展及成果文字各自带最近一次实际编辑者的 `progress_by, progress_name, progress_via` 与 `result_by, result_name, result_via`。相同文字和后续改派、完成不会替换来源。清空文字对应的来源为空，旧版缺少依据的记录也留空。共同约定日 `due_date` 为 `YYYY-MM-DD` 或 `null`。

异常回应包含 `code, message`。401 表示授权无效，403 为权限不足，409 要求重读最新归属或版本，413 为文件或请求过大，422 为参数不合规，503 表示服务、附件完整性或身份核验暂不可用。支持附件的 change 与成员 receipt 请求上限 6 MiB，其余 JSON 请求上限 96 KiB。网络中断不能推断提交是否已落地，重试使用原编号和原内容。

## 团队全景

成员快照和 V5 新签发的项目委托快照同时返回 `phases`、`milestones`，项目带 `current_phase_id`。旧服务没有这两个数组时，保留原有读写，不发送新字段。任务创建和修改可附 `planned_start, planned_end, milestone_id`。缺省保留，传 null 清空。所有日期按 YYYY-MM-DD 读取，可单独设置起止。预计完成即使迟于截止日也不修改约定。

上述快照在 V5 增加 `boards`，含已删除的历史板块及整数 deleted 标志，按 sort_order、创建顺序排列。任务带可空 board_id。任务变更时省略可保留，传 null 移到未分组，传编号仅可选本项目有效板块。软删后允许编辑已关联任务并保留原值。无 boards 的旧服务继续使用原有单人操作、排期和授权范围。

升级保留的旧委托在 `GET /v1/agent/snapshot` 中省略上述规划和板块字段，保留任务 `due_date`。读取管理动态、阶段理由及决定落实记录要求快照版本为 5、含 `manage` 和委托人当前的项目负责人身份。有效委托缺少任一条件时，普通快照仍返回 200。管理写入继续核对 `manage` 和当前负责人身份，任一不符返回 403。详见[团队委托](team-materials.md#http-身份与范围)。

下列变更限项目负责人或其获 manage 授权的 AI，沿用 request_id、事件和回执。返回 project_id、board_id、phase_id 或 milestone_id 以及该记录的 version。切换阶段时另返回 project_version。客户端写后重新取快照。

| 操作 | 字段和约束 |
| --- | --- |
| board_create | project_id、name（1 至 80 字），可选 color（#RRGGBB，默认 #5263c4）、sort_order（32 位整数，默认 0）、manual_progress（默认 null） |
| board_update | board_id、expected_version 及需修改的名称、颜色、排序或 manual_progress。0 至 100 的整数表示手动校准，null 恢复自动计算 |
| board_delete | board_id、expected_version。软删，保留原任务及版本，不再接受新归属 |
| phase_create | project_id、title、goal、exit_criteria，可填 start_date、end_date、due_date。只添加阶段，不自动切换 |
| phase_update | phase_id、expected_version、reason 与待改阶段字段。若为当前阶段，同步项目的阶段名和条件 |
| phase_activate | phase_id、expected_version、project_version、reason。按目标阶段版本及当前项目版本切换，保留依据 |
| milestone_create | project_id、title、acceptance、owner_id，可填 phase_id、target_date |
| milestone_update | milestone_id、expected_version 与待改字段。阶段引用可置空。已达成的里程碑需先重开 |
| milestone_finish | milestone_id、expected_version、result。确认达成并写明结果，服务记录时间 |
| milestone_reopen | milestone_id、expected_version、reason。清除当前达成状态，事件记录重开依据 |

## 本机私人安排命令

仅主窗口通过 `workspace_team` 访问本机数据。以下请求都带当前 `epoch`，操作单项时还带准确的 `project_id` 和 `task_id`。本机接口不提供给插件或 MCP。普通 `snapshot` 只返回团队公开资料，成功后同步更新本机视图。

普通 `change` 在联网前先按操作核对字段名和类型。额外的私人字段及嵌套对象会在本机拒绝。私人安排的笔记最多 20000 个字符，步骤最多 256 项，每项标题不超过 400 个字符。个人待办的完成或重开只组装 `op: "task_update"`、任务编号、原团队版本、目标状态和请求编号，查回执也使用这五项。

| `action` | 参数和行为 |
| --- | --- |
| `personal` | 仅读本机。新会话在第一次成功获取团队快照前返回空视图 |
| `save_personal` | 带本机 `expected_version` 和 `private:{note,steps:[{title,done}],date}`。日期为 `YYYY-MM-DD` 或 null。只编辑本人资料，不改共同截止日和进度 |
| `mark_personal` | 带团队任务的 `expected_version`、`status` 为 done 或 todo、`request_id` 为新的 UUID。先保存原操作，再把状态变更送往团队 |
| `retry_personal` | 带原 `request_id`。先联网核对同一成员的回执、当前归属和任务版本，仅在原操作仍可执行时按原内容重新发送 |
| `discard_personal` | 带原 `request_id`。只移除对应的本机未确认操作，不撤回任何已送达的团队变更 |

返回 `{as_of,rows}`。时间为最近一次成功核实的 UTC 时间或 null。行包含 `project_id, task_id, project_title, old_title, task, assigned, private, version, pending, waits`。本机编辑版本 `version` 初始为 0，团队版本取 `task.version`。前置未完成时 `waits` 包含其标题。改派后有私稿或未确认操作的行保留原名，`assigned=false` 且 `task=null`，无权从本机缓存读取后来接手者的任务内容。

未确认操作 `pending` 为 null 或 `{request_id,status,state}`。离线或回包丢失时为 pending，明确收到成功回执后为 sent，取得后续快照确认后清除。改派或版本变化时为 conflict。重登同一账号后旧操作为 other_session，只能在核对后放弃旧请求，不能以新会话重放。重新联网或打开页面只查回执，不会自动提交。

离线期间只能读取同一未过期会话已核实的本机资料。未联网时无法获知论坛后续撤权。再次联网确认撤权、主动退出或本机到期后旧会话不能继续读取。私人缓存和工作区隔离方式见[本机团队私人记录](./data-model.md#本机团队私人记录)。
