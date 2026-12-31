# 桌面与 MCP 能力对照

> status: active
> updated: 2026-12-31
> 本表记录接口范围、应核对的结果及例外。单独通过目录校验不能证明同一业务已在两端实测。参见[桌面签名](./commands-api.md)与[MCP 参数](./mcp-api.md)。

## 如何核对

每行的目的也是 GUI 与 MCP 的对照目标。个人操作限定同一工作台、同一项目和同一份起始记录，团队另按身份、项目和委托范围处理。四列依次是命令、两端应得结果、MCP 入口、前提与复查方式。

- 「读」对应 `desktop_query`，「写」对应 `desktop_action`，两者均以首列为 `action`。其他英文名称为专用工具。未标明人工步骤的普通业务无需切换窗口。读取失败先核对范围和参数，写入失败先回读同一对象，遇到旧版本冲突需重新核对变动。
- 「核对」是主窗口需要本人核对的申请。个人 MCP 通过 `desktop_query.review_status` 查结果，`awaiting_user` 和 `running` 都未完成。失败、过期、拒绝或回执不明时不得当作成功。已有精确委托的资料重选和配套插件更新见各行说明。核对通道本身不授予客户端。
- `node scripts/mcp-parity.mjs` 检查所有行的登记、工具、字段映射、主窗口分支、团队窗口请求与服务端变更。此检查不写业务数据。下方「抽样实测」列出额外的动态证据。其他行仍需用真实业务结果核对，尤其是涉及本机目录、服务和系统调用的操作。
- [桌面发行](./release.md)的准备和上传均先执行此检查。新增命令须同步登记两端结果、授权入口和复查方法。缺项或路由不符时停止后续操作。

## 桌面命令

| 命令 | 两端应得结果 | MCP 入口 | 前提和复查方式 |
|---|---|---|---|
| search_workspace | 查对象和操作 | 读 | 核对来源、可见范围与续页 |
| execute_plugin | 调用获准插件 | 写 | 写入带 request_id，读用 plugin_query，核对 plugin_receipt |
| plugin_inventory | 查插件和历史数据 | 读 | 核对插件 ID 和批准版本 |
| export_plugin_data | 导出插件数据 | 写 | 核对本机导出结果 |
| list_runs | 按对象查执行 | 读 | 核对 provider 和 next_offset |
| read_run | 续读执行记录 | 读 | 核对 run_id 和 next_after |
| list_boards | 查板块 | list_boards | 含归档时显式指定 |
| list_boards_progress | 查板块进度 | 读 | 核对分母、完成数和校准值 |
| list_board_open_counts | 查板块未完成数 | 读 | 对照未完成任务 |
| create_board | 创建板块 | create_board | 回读名称、颜色和编号 |
| update_board | 编辑板块 | 写 | 传 expected，回读板块 |
| archive_board | 归档或恢复板块 | 写 | 传 expected，含归档回读 |
| delete_board | 删除板块 | 写 | 传 expected，核对历史关联 |
| set_board_manual_progress | 校准或恢复自动进度 | 写 | 传 expected，自动用 pct=null |
| reorder_boards | 调整板块顺序 | 写 | 传含归档的原全序，回读目标顺序 |
| get_todo | 查单条待办 | get_todo | 核对完整快照 |
| get_work_focus | 查当前重点 | get_work_focus | 核对日期、项目、逾期范围 |
| list_todos_by_date | 查指定日期待办 | 读 | 核对日期 |
| list_todos_for_day | 查当日工作清单 | 读 | 区分排期、截止与完成 |
| list_calendar_todos | 查日历待办 | 读 | 核对区间和项目 |
| list_todos_range | 查跨日待办 | list_todos | 读 items，关键词有截断时收窄范围 |
| list_todos_page | 查待办分页结果 | list_todos | 同步核对截断标记 |
| create_todo | 创建待办 | create_todo | 回读排期。会话来源由宿主提供 |
| update_todo | 修改待办 | update_todo | 传 expected，核对所改字段及排序值 |
| set_todo_status | 切换任务状态 | set_todo_status | 传 expected，核对状态及完成时间 |
| reorder_todos | 调整任务顺序 | 写 | 按状态和板块核对整列 |
| delete_todo | 删除待办 | 写 | 传 expected，核对列表 |
| restore_todo | 恢复待办 | 写 | 按原编号回读 |
| complete_todo | 完成或重开待办 | complete_todo | 传 expected，核对完成时间和同一请求重试 |
| list_backlog | 查未排期待办 | list_backlog | 按板块和项目比对 |
| get_backlog_count | 查未排期数量 | 读 | 与同筛选清单比对 |
| schedule_todo | 排期或取消排期 | schedule_todo | 传 expected，取消用 unschedule_todo，核对截止日 |
| list_calendar_note_dates | 查有随手记的日期 | 读 | 核对区间和项目 |
| list_notes_by_date | 按日查随手记 | 读 | 核对项目和日期 |
| add_quick_note | 新增随手记 | add_quick_note | 按新编号查正文 |
| update_quick_note | 编辑随手记 | update_quick_note | 按原编号查正文 |
| delete_quick_note | 删除随手记 | 写 | 按编号检索应为空 |
| restore_quick_note | 恢复随手记 | 写 | 按编号核对原内容 |
| search_notes | 检索随手记 | search_notes | 传 limit、cursor 续读，灵感池全局范围用 include_archived=false |
| list_decisions | 查待决定 | list_decisions | 核对项目、状态和正文 |
| list_decisions_page | 查待决定分页结果 | list_decisions | 带关键词时核对 truncated |
| create_decision | 创建待决定 | create_decision | 核对来源和关联 |
| note_to_decision | 随手记转待决定 | 写 | 回查 source_note_id |
| resolve_decision | 记录决定 | resolve_decision | 核对结果、后续和关联待办 |
| drop_decision | 放弃决定 | drop_decision | 核对理由与历史 |
| list_milestones | 查里程碑 | list_milestones | 核对板块和阶段 |
| create_milestone | 创建里程碑 | create_milestone | 按编号回读日期和阶段 |
| update_milestone | 更新里程碑 | update_milestone | 核对改动字段 |
| complete_milestone | 达成或重开里程碑 | complete_milestone | 核对达成时间及报告，无补录参数 |
| delete_milestone | 删除里程碑 | 写 | 检查原任务的历史关联 |
| restore_milestone | 恢复里程碑 | 写 | 按原编号回读 |
| get_report | 读报告 | read_report | 核对周期、实时统计和追加正文 |
| list_report_completions | 查报告完成项 | list_report_completions | 核对完成日期与归属 |
| append_report_section | 追加报告段落 | write_report_section | 回读旧内容与新段落 |
| get_day_bundle | 查某日工作 | get_day | 核对日期及各类原记录 |
| get_event_stream | 查工作动态 | get_event_stream | 核对各日事件 |
| get_pano_summary | 查全景摘要 | 读 | 核对项目范围 |
| get_pano_gantt | 查全景排期 | 读 | 核对甘特图源数据 |
| get_pano_macro | 查全景时间线 | 读 | 核对统计范围 |
| get_upcoming | 查即将到期事项 | get_upcoming | 核对日期和天数 |
| export_report | 导出指定报告 | 写 | 核对周期和导出结果 |
| export_today | 导出今日报告 | 写 | 核对本机日期和导出结果 |
| export_all_json | 导出工作台 JSON | 写 | 核对导出路径 |
| create_full_backup | 创建完整备份 | create_full_backup | 仅工作台备份目录及完整类型，核对摘要和可恢复标志 |
| preview_backup_file | 预览完整备份 | 读 | 本人指定的外部文件不在此范围，须用 list_backups 的路径 |
| restore_full_backup | 恢复完整备份 | 核对 | 见本机核对，恢复操作号由 GUI 分配 |
| backup_progress | 查备份进度 | 读 | 只查询同一进程的 operation_id |
| cancel_backup_wait | 取消备份等待 | 写 | 只取消同一进程中仍等待的操作，复查最终结果 |
| get_update_status | 查版本和更新状态 | 读 | 核对当前版本、已安装插件及可用版本 |
| set_update_auto_check | 切换自动检查 | 写 | 回读 get_update_status |
| check_for_updates | 手动检查版本 | 写 | 核对检查时间、来源及失败原因 |
| download_desktop_update | 下载桌面更新 | 写 | MCP 仅校验保存。Windows 在版本页确认后可启动安装器，启动或下载均不证明已安装 |
| download_plugin_update | 下载插件包 | 写 | 仅保存，核对版本和路径 |
| install_plugin_update | 安装插件更新 | 写 | 先 prepare_plugin_update，持有效委托直接安装，另见本机核对 |
| get_setting | 读取本机偏好 | get_setting | 专用工具限白名单，其他可见偏好用 get_preferences |
| set_setting | 修改本机偏好 | 写 | 受限项另需核对，旧 ui.minimize_to_tray 只读 0 |
| get_export_dir | 查报告导出目录 | 读 | 核对当前有效目录 |
| set_export_dir | 更换导出目录 | 核对 | 见本机核对 |
| backup_now | 立即备份 | 写 | 核对备份类型与摘要 |
| workspace_sync | 可选设备同步 | 读/核对 | 查询与变更分开，见本机核对 |
| workspace_team | 进入团队 | 团队 | 见团队窗口及团队变更 |
| seed_demo | 写入示例数据 | 核对 | 见本机核对 |
| list_projects | 查项目 | list_projects | 按需求含归档 |
| create_project | 建项目 | create_project | 按编号查名称、颜色和说明 |
| update_project | 修改项目 | update_project | 传 expected，保护所改字段 |
| archive_project | 归档或恢复项目 | archive_project | 含归档回读 |
| delete_project | 删除项目 | 写 | 核对项目清单及关联结果 |
| reorder_projects | 重排项目 | 写 | 核对完整顺序 |
| get_project_materials | 读取项目资料 | 读 | 核对目录、链接和 text_only |
| list_link_folders | 读取资料目录 | list_link_folders | 核对父目录 |
| create_link_folder | 建资料目录 | create_link_folder | 核对层级和所属项目 |
| update_link_folder | 改资料目录名 | 写 | 按编号回读 |
| delete_link_folder | 删资料目录 | 写 | 核对目录与关联 |
| list_links | 查目录内链接 | list_links | 本机来源标记另查 get_project_materials |
| create_link | 创建链接 | add_link | 核对文件夹、网址和说明 |
| update_link | 编辑链接 | 写 | 传 expected，仅文本路径不能直接转成本机文件 |
| delete_link | 删除链接 | 写 | 核对资料列表 |
| restore_link | 恢复链接 | 写 | 按编号回读 |
| open_link | 打开资料 | 核对 | 见本机核对 |
| reselect_link_file | 重选本机文件 | 核对 | 见本机核对，必须回读新地址和 text_only |
| list_plugins | 查询插件 | 读 | 核对可用版本和权限状态 |
| read_plugin_entry | 读取插件入口 | 读 | 提供预期指纹可拒绝旧版本 |
| plugin_settings | 读取或更新插件设置 | 读/核对 | 写入见本机核对 |
| inspect_plugin_extension | 查插件扩展 | 读 | 核对指纹和权限变化 |
| set_plugin_extension | 启用或停用扩展 | 核对 | 见本机核对 |
| open_plugins_dir | 打开插件目录 | 核对 | 见本机核对 |
| get_migration_report | 读迁移报告 | 读 | 核对导入结果和警告 |
| skill_catalog | 读工作方法目录 | 读 | 核对帮助和模板清单 |
| propose_skill_template | 提议工作方法模板 | 写 | 回查修订项，提案尚未应用 |
| open_skills_dir | 打开工作方法目录 | 核对 | 见本机核对 |
| list_skill_proposals | 列出工作方法修订项 | 读 | 核对提案与状态 |
| preview_skill_revision | 预览工作方法修订 | 读 | 查待办和原指纹 |
| apply_skill_revision | 应用工作方法修订 | 核对 | 见本机核对 |
| recover_skill_transactions | 恢复工作方法事务 | 核对 | 见本机核对 |
| ensure_skill_reference_proposal | 生成接口参考提案 | 写 | 查提案，另需本人同意应用 |
| get_change_revision | 读变更版本 | 读 | 区分同一库的跨进程变化 |
| review_mcp_action | 处理本机核对 | 本人 | 本人渠道，客户端只查 review_status |

## 本机核对

| 操作 | 目的和判断依据 | 主窗口 | 出错时的处理 |
|---|---|---|---|
| request_plugin_update | 核对配套版本、权限及预期指纹 | 无有效委托时核对一次 | 查 plugin_update_status，再验证插件新版本与真实调用 |
| open_team | 打开指定服务对应团队页 | 本人核对服务、登录和授权 | completed 只表示页面已开，另查 team_connection 和团队身份 |
| open_plugins_dir | 打开当前插件目录 | 本人核对本机资源管理器操作 | 查 get_plugins_dir，不接受任意路径 |
| open_link | 用默认程序打开现有资料 | 本人核对目标，支持 expected_url | 再查当前 URL，仅文本路径禁止打开 |
| reselect_link_file | 按资料编号、原地址与新地址重选 | 已匹配一次许可则直办，无匹配核对一次，无需另选文件 | 查 get_project_materials，旧地址、归档、目标丢失或取消均不得改动 |
| open_skills_dir | 打开工作方法目录 | 本人核对本机目录操作 | 核对 skills.dir 及系统反馈 |
| set_plugin_extension | 以实际指纹启停扩展 | 本人授权访问范围 | 查 list_plugin_extensions 及实际调用，内容有变先重新核对 |
| apply_skill_revision | 应用指定提案 | 本人核对指纹 | 查提案和结果，指纹变化重新预览 |
| recover_skill_transactions | 仅恢复已登记事务 | 本人核对恢复 | 复查提案与磁盘状态 |
| restore_full_backup | 恢复前备份当前内容并核对整包 | 本人核对路径、摘要、外部设置与数据替换 | 查看恢复报告和主要对象，回执不明时勿重做 |
| plugin_settings | 读取当前设置，按 revision 写入 | 写入时核对版本、权限和字段 | 再查设置及 revision |
| set_export_dir | 更新本机导出位置 | 本人确认目录与影响 | 再查 get_export_dir |
| seed_demo | 写入示例记录 | 本人批准数据写入 | 核对示例清单，勿重复写入 |
| workspace_sync | status、preview、conflicts、verify 可查询 | pair、confirm、pause、resume、run、resolve、detach 分别核对，配对票据由本人输入 | 重新查状态和冲突，预览变化须重取 |

## 受限偏好

| 键 | 目的 | 入口 | 复查 |
|---|---|---|---|
| plugins.dir | 变更插件来源 | set_setting | 本人核对，查插件目录与库存 |
| skills.dir | 变更工作方法来源 | set_setting | 本人核对，查有效目录 |
| export_dir | 变更报告目标 | set_setting | 本人核对，查 get_export_dir |
| backup.enabled | 开关自动备份 | set_setting | 本人核对，查 get_preferences |
| ui.launch | 调整系统登录时的启动方式 | set_setting | 本人核对，查状态与系统反馈 |

## 团队窗口

团队数据由独立 `--team-mcp` 访问。个人入口的 `team_connection` 与 `open_team` 只用于检查本机状态和申请导航。下表将身份与系统边界和仍缺少的业务能力分别列出。

| 窗口请求 | 目的 | MCP 入口 | 角色和边界 |
|---|---|---|---|
| status | 登录、期限 | team_connection | 个人入口仅核对本机状态，不证明服务已授权 |
| inspect | 核对服务身份 | 本人 | 登录前由本人核对服务 |
| login | 论坛登录 | 本人 | 不能借用成员凭据 |
| cancel | 取消登录 | 本人 | 限当前登录尝试 |
| logout | 退出身份 | 本人 | 当前成员身份管理 |
| snapshot | 查项目、成员、任务、规划、动态及资料 | team_snapshot | 单个已授权项目，旧权限或快照可能看不到规划 |
| change | 提交公开更改 | team_change | 见团队变更，服从项目范围和成员权限 |
| pick_attachment | 选择并准备上传附件 | team_change | materials 和 files，传 filename、content_base64，不能指定本机任意路径 |
| material | 查看资料指定版本 | team_material | 传 material_id 和 version |
| save_attachment | 读取附件内容 | team_material | files 授权，校验内容和摘要，保存到系统任意位置仍需本人 |
| delegate | 授予 AI 项目权限 | 本人 | 当前成员核对项目与权限 |
| revoke | 撤销委托 | 本人 | 撤销后读写和重试均应失败 |
| delegation_setup | 获取本机连接信息 | 本人 | 禁向个人或团队工具提供凭据 |
| personal | 读取本地私有工作记录 | 缺口 | 团队授权不包含私人记录 |
| save_personal | 保存本地私人笔记与排期 | 缺口 | 缺独立私有数据授权与版本核对 |
| mark_personal | 在个人侧标记进度及发送 | 部分 | team_change 可改授权的公开状态，无法维护本地发送队列 |
| retry_personal | 核对未送达记录后重发 | 缺口 | 团队接口可按原请求编号重试自身请求，不能管理个人队列 |
| discard_personal | 取消未送达的本地记录 | 缺口 | 保留本人私有队列边界 |

## 团队变更

以下操作仍受当前成员身份和项目角色上限约束。每次写入带稳定 `request_id`，更新已有对象带 `expected_version`。回包丢失用同一编号和相同内容核对，收到冲突后读新快照，禁止盲目重放。结果查 `team_snapshot`，资料版本查 `team_material`。

| 操作 | 应得结果 | MCP 入口 | 授权和复查 |
|---|---|---|---|
| project_create | 创建新项目 | 缺口 | 项目级委托不能创建新项目，需本人先建项目和授权 |
| project_update | 更新目标、阶段或退出条件 | team_change | 负责人 manage，查版本及理由 |
| task_create | 建任务，保留排期、责任人和验收标准 | team_change | tasks，核对实际任务 |
| task_batch_create | 逐人建任务，失败整体撤销 | team_change | tasks，核对人员集合和任务数 |
| task_update | 改任务、排期、依赖、状态或进展 | team_change | tasks、progress、complete 按字段检查，doing 及修改他人进度状态另需 tasks |
| assign | 分派、改派或解除 | team_change | assign，核对 assignee_id |
| claim | 认领未分配任务 | team_change | assign，核对当前成员 |
| board_create | 建板块 | team_change | 负责人 manage，查颜色和顺序 |
| board_update | 改名称、排序或校准进度 | team_change | 负责人 manage，manual_progress=null 恢复自动，查 board_progress |
| board_delete | 删除板块 | team_change | 负责人 manage，核对历史任务关联 |
| phase_create | 创建阶段 | team_change | 负责人 manage，核对目标和起止时间 |
| phase_update | 修改阶段 | team_change | 负责人 manage，复查版本和调整理由 |
| phase_activate | 切换当前阶段 | team_change | 负责人 manage，另核 project_version |
| milestone_create | 建里程碑 | team_change | 负责人 manage，核对负责人和验收标准 |
| milestone_update | 改阶段、日期等 | team_change | 负责人 manage，核对里程碑版本 |
| milestone_finish | 记达成结果 | team_change | 负责人 manage，核对结果和状态 |
| milestone_reopen | 重开里程碑 | team_change | 负责人 manage，核对原因和状态 |
| material_create | 发布资料、决定、流程或附件 | team_change | materials，附件另需 files，核对作者和版本 |
| material_update | 追加新版或调整标记 | team_change | materials，改他人资料另需负责人 manage，附件另需 files |
| decision_apply | 落实决定和验收条件 | team_change | 负责人 manage，另核 project_version 和所涉任务版本 |
| workflow_use | 关联任务与流程版本 | team_change | materials，核对 material_version |
| workflow_outcome | 记录实际使用结果 | team_change | materials，仅本人使用记录 |

### 明确边界

- [团队委托规则](./team-materials.md)禁止 AI 创建项目或借用成员凭据。服务端 [身份校验](../../team-server/src/delegation.rs) 将委托绑定到已有项目，[审计规则](../../team-server/src/v3.sql) 要求 AI 事件关联委托编号。经用户本人创建项目后仍需单独授权。将来如支持代建，需单次授权指定团队和创建内容，记录 AI 身份，禁止自动继承新项目权限。
- [私人资料约定](./data-model.md#本机团队私人记录) 排除 AI 查询，资料与发送队列也没有现成写入授权。当前团队委托可处理获准的公开状态。私人草稿和队列只由本人处理。将来若获得独立许可，应限个人入口的本机账号、项目、任务、版本和具体动作。重发前须用原编号检查送达回执，撤销或换账号即失效。
- 完整备份可由个人 MCP 直接创建。受管目录内的恢复可从 MCP 提交、由本人核对一次后查结果。跨进程操控另一端的进度或等待、向任意外部目录写入，都超出这条操作的授权。

## 抽样实测

| 验证范围 | 复现位置 | 证据上限 |
|---|---|---|
| 全部桌面登记和受限偏好 | `src-tauri/src/mcp/tests.rs` 的 `desktop_catalog_covers_user_operations_but_not_the_review_channel` | 核对真实工具路由、必填声明、拒绝客户端自批和取消回执，不执行每项系统操作 |
| 同一秒 501 条随手记 | 同文件的 `same_day_501_notes_match_the_desktop_without_skips_or_duplicates` | 将真实 MCP 传输的 500 + 1 与桌面分页的 501 条完整对象逐项比对 |
| 修改旧值保护 | 同文件的 `expected_snapshots_protect_completion_scheduling_and_project_edits` | 旧快照被拒，重读原值，再用新快照提交 |
| 文件重选 | `reselect_link_file_transport_requires_real_authority_and_returns_saved_materials`、`src-tauri/src/commands/reselect.rs`、`scripts/reentry-ui-test.mjs` | 核对真实 MCP 路由、委托匹配、取消、撤销、过期、失败与回读。浏览器测试只替换 Tauri 边界 |
| 更新 | `src-tauri/src/updater`、`scripts/reentry-ui-test.mjs` | 核对更新状态、安装和回滚，外网发布另行验证 |
| 团队公开变更 | `src-tauri/src/team/personal.rs` 的 `all_scoped_team_changes_share_the_public_validator` | 21 条合法样例双端通过，夹带私有内容和漏传请求编号均拒绝。服务端权限与最终写入另见 `team-server/src/tests.rs` |
| 团队板块 | `scripts/team-home-linked-test.mjs` | 项目快照、校准和恢复自动的联调，其他子操作不据此推定可用 |
