//! The common tool list, including its access annotations, is defined once.
mod plugin_port;

use crate::{err, params::*, Business, Host};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router, ErrorData as McpError};
use workbench_core::{domain::*, markdown::Change as ReportChange};

#[tool_router(router = router, vis = "pub")]
impl<H: Host> Business<H> {
    // ---- P0 核心接口 ----

    #[tool(
        description = "按待办 id 精确读取原任务，包括进展备注、项目、开工日、截止日和状态",
        annotations(read_only_hint = true)
    )]
    async fn get_todo(
        &self,
        Parameters(p): Parameters<IdParam>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        todos::get(&c, &p.id).map(Json).map_err(err)
    }

    #[tool(
        description = "全景工作安排。scheduled 为首日排期，deadlines 为未完成截止任务，doing 按最近更新排序，recent_done 为最后完成。跨组按 id 去重",
        annotations(read_only_hint = true)
    )]
    async fn get_work_focus(
        &self,
        Parameters(p): Parameters<WorkFocusParams>,
    ) -> Result<Json<todos::focus::WorkFocus>, McpError> {
        let c = self.host.access()?;
        todos::focus::read(
            &self.host.context(&c),
            p.date.as_deref(),
            p.days,
            p.include_overdue,
            p.project_id.as_deref(),
        )
        .map(Json)
        .map_err(err)
    }

    /// 读取某日全部信息（待办 + 随手记 + 报告 A/B 层）
    #[tool(
        description = "读取某日全部信息：待办、随手记、日报（A 层实时聚合 + B 层内容）",
        annotations(read_only_hint = true)
    )]
    async fn get_day(
        &self,
        Parameters(p): Parameters<DateParam>,
    ) -> Result<Json<model::DayBundle>, McpError> {
        let c = self.host.access()?;
        report::get_day(&c, &p.date).map(Json).map_err(err)
    }

    #[tool(
        description = "按日期范围/板块/项目/会话/关键词查询待办；from/to 必须成对提供；可附带 backlog（未排期）",
        annotations(read_only_hint = true)
    )]
    async fn list_todos(
        &self,
        Parameters(p): Parameters<ListTodosParams>,
    ) -> Result<Json<ItemsPage<model::Todo>>, McpError> {
        // 单边区间是参数错误——静默降级会让 AI 拿到非预期数据
        if p.from.is_some() != p.to.is_some() {
            return Err(err(validation("from 与 to 必须同时提供")));
        }
        let c = self.host.access()?;
        let page = todos::TodoQuery {
            range: p.from.as_deref().zip(p.to.as_deref()),
            board_id: p.board_id.as_deref(),
            project_id: p.project_id.as_deref(),
            session_id: p.session_id.as_deref(),
            include_backlog: p.include_backlog.unwrap_or(false),
            keyword: p.keyword.as_deref(),
        }
        .list(&c)
        .map_err(err)?;
        Ok(Json(ItemsPage {
            items: page.items,
            truncated: page.truncated,
        }))
    }

    #[tool(
        description = "创建待办；start_date 省略时进入 backlog（已决定未排期）",
        annotations(read_only_hint = false)
    )]
    async fn create_todo(
        &self,
        Parameters(p): Parameters<CreateTodoParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let t = todos::create_confirmed(
            &self.host.context(&c),
            &todos::NewTodo {
                title: p.title,
                board_id: p.board_id,
                milestone_id: p.milestone_id,
                project_id: p.project_id,
                note: p.note,
                start_date: p.start_date,
                due_date: p.due_date,
                // 会话来源标注（V5 S7）：会话内 agent 自建的待办回填来源指针；
                // 普通 MCP 调用（无会话上下文）恒 None，行为不变
                session_id: self.host.session_id(),
            },
            p.allow_after_due.unwrap_or(false),
        )
        .map_err(err)?;
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: None,
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    #[tool(
        description = "更新待办字段（只改传入的字段；board_id/milestone_id/project_id/start_date/due_date 传空字符串表示清除）",
        annotations(read_only_hint = false)
    )]
    async fn update_todo(
        &self,
        Parameters(p): Parameters<UpdateTodoParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let norm = |o: Option<String>| o.map(|s| if s.is_empty() { None } else { Some(s) });
        let (before, t) = todos::update_checked(
            &self.host.context(&c),
            &p.id,
            &model::TodoPatch {
                allow_after_due: p.allow_after_due,
                title: p.title,
                note: p.note,
                board_id: p.board_id.map(Some),
                milestone_id: norm(p.milestone_id),
                project_id: norm(p.project_id),
                start_date: norm(p.start_date),
                due_date: norm(p.due_date),
                sort_order: p.sort_order,
            },
            p.expected.as_ref(),
        )
        .map_err(err)?;
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: Some(&before),
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    #[tool(
        description = "勾选或取消完成待办，重复完成保留原时间，可显式补录过去的 done_at",
        annotations(read_only_hint = false)
    )]
    async fn complete_todo(
        &self,
        Parameters(p): Parameters<CompleteTodoParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let change = todos::StatusChange::Completion {
            done: p.done.unwrap_or(true),
            at: p.done_at.as_deref(),
        };
        let (before, t) =
            todos::transition(&self.host.context(&c), &p.id, p.expected.as_ref(), change).map_err(err)?;
        if before == t {
            return Ok(Json(t));
        }
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: Some(&before),
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    #[tool(description = "写入某日随手记", annotations(read_only_hint = false))]
    async fn add_quick_note(
        &self,
        Parameters(p): Parameters<AddNoteParams>,
    ) -> Result<Json<model::QuickNote>, McpError> {
        let c = self.host.access()?;
        let n = quick_notes::create_in_project(
            &self.host.context(&c),
            &p.date,
            &p.content,
            p.board_id.as_deref(),
            p.project_id.as_deref(),
        )
        .map_err(err)?;
        self.host.refresh(&c, ReportChange::Date(&n.date));
        Ok(Json(n))
    }

    #[tool(
        description = "更新随手记正文，日期、板块和项目归属不变。桌面删除或恢复请查 list_desktop_operations。",
        annotations(read_only_hint = false)
    )]
    async fn update_quick_note(
        &self,
        Parameters(p): Parameters<UpdateNoteParams>,
    ) -> Result<Json<model::QuickNote>, McpError> {
        let c = self.host.access()?;
        let n =
            quick_notes::update_content(&self.host.context(&c), &p.id, &p.content).map_err(err)?;
        // 与 GUI update_quick_note 同口径：刷新该记所属日期的导出链路
        self.host.refresh(&c, ReportChange::Date(&n.date));
        Ok(Json(n))
    }

    #[tool(
        description = "读取报告：A 层实时聚合统计 + B 层持久化内容（day|week|month|quarter|year）",
        annotations(read_only_hint = true)
    )]
    async fn read_report(
        &self,
        Parameters(p): Parameters<ReportParam>,
    ) -> Result<Json<model::Report>, McpError> {
        let c = self.host.access()?;
        report::get_report(&c, &p.period_type, &p.period_key)
            .map(Json)
            .map_err(err)
    }

    #[tool(
        description = "回查报告完成数对应的原始任务，按实际完成时间倒序，含别期排期和已归档项目，参数同 read_report",
        annotations(read_only_hint = true)
    )]
    async fn list_report_completions(
        &self,
        Parameters(p): Parameters<ReportParam>,
    ) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = self.host.access()?;
        report::list_completions(&c, &p.period_type, &p.period_key)
            .map(|items| Json(Items { items }))
            .map_err(err)
    }

    #[tool(
        description = "写入报告 B 层（AI 用）：只追加，永不覆盖已有内容",
        annotations(read_only_hint = false)
    )]
    async fn write_report_section(
        &self,
        Parameters(p): Parameters<WriteReportParams>,
    ) -> Result<Json<model::ReportSection>, McpError> {
        let c = self.host.access()?;
        let s = report::append_section(
            &self.host.context(&c),
            &p.period_type,
            &p.period_key,
            &p.content,
            "ai",
        )
        .map_err(err)?;
        self.host
            .refresh(&c, ReportChange::Section(&p.period_type, &p.period_key));
        Ok(Json(s))
    }

    #[tool(
        description = "创建板块，名称不能为空，颜色为 #rrggbb。先用 list_boards 核对，避免重复。",
        annotations(read_only_hint = false)
    )]
    async fn create_board(
        &self,
        Parameters(p): Parameters<CreateBoardParams>,
    ) -> Result<Json<model::Board>, McpError> {
        let c = self.host.access()?;
        boards::create(&self.host.context(&c), &p.name, &p.color)
            .map(Json)
            .map_err(err)
    }

    #[tool(
        description = "读取板块列表与实时进度（manual 优先，否则按待办完成率）；include_archived=true 时含已归档板块（默认 false 旧行为不变）",
        annotations(read_only_hint = true)
    )]
    async fn list_boards(
        &self,
        Parameters(p): Parameters<ListBoardsParams>,
    ) -> Result<Json<Items<model::BoardWithProgress>>, McpError> {
        let c = self.host.access()?;
        if p.include_archived.unwrap_or(false) {
            // G9 归档放行分支：逐板块取进度（归档是低频路径，boards 量级下 N+1 可接受）
            let mut out = Vec::new();
            for b in boards::list(&c, true).map_err(err)? {
                out.push(boards::progress(&c, &b).map_err(err)?);
            }
            return Ok(Json(Items { items: out }));
        }
        boards::list_with_progress(&c)
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    // ---- P1 扩展 ----

    #[tool(
        description = "读取 backlog（已决定、未排期的待办）",
        annotations(read_only_hint = true)
    )]
    async fn list_backlog(
        &self,
        Parameters(p): Parameters<ListBacklogParams>,
    ) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = self.host.access()?;
        todos::list_backlog(&c, p.board_id.as_deref(), p.project_id.as_deref())
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "把 backlog 任务排期到某日（拖入日历的 MCP 等价操作）",
        annotations(read_only_hint = false)
    )]
    async fn schedule_todo(
        &self,
        Parameters(p): Parameters<ScheduleParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let (before, t) =
            todos::schedule_checked(&self.host.context(&c), &p.id, Some(&p.date), p.expected.as_ref(), p.allow_after_due.unwrap_or(false))
                .map_err(err)?;
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: Some(&before),
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    #[tool(
        description = "取消排期，退回 backlog",
        annotations(read_only_hint = false)
    )]
    async fn unschedule_todo(
        &self,
        Parameters(p): Parameters<UnscheduleParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let (before, t) =
            todos::schedule_checked(&self.host.context(&c), &p.id, None, p.expected.as_ref(), false).map_err(err)?;
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: Some(&before),
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    #[tool(description = "读取里程碑列表", annotations(read_only_hint = true))]
    async fn list_milestones(
        &self,
        Parameters(p): Parameters<BoardIdParam>,
    ) -> Result<Json<Items<model::Milestone>>, McpError> {
        let c = self.host.access()?;
        milestones::list(&c, p.board_id.as_deref())
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "创建里程碑；phase 为阶段/期次（V6 可空，自由文本如 P2；省略 = 未分期）",
        annotations(read_only_hint = false)
    )]
    async fn create_milestone(
        &self,
        Parameters(p): Parameters<CreateMilestoneParams>,
    ) -> Result<Json<model::Milestone>, McpError> {
        let c = self.host.access()?;
        milestones::create(
            &self.host.context(&c),
            &milestones::NewMilestone {
                board_id: p.board_id,
                title: p.title,
                target_date: p.target_date,
                phase: p.phase,
            },
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "更新里程碑：改标题 / 改期 / 改阶段（target_date、phase 省略或 null = 不改，传空串 = 清除）",
        annotations(read_only_hint = false)
    )]
    async fn update_milestone(
        &self,
        Parameters(p): Parameters<UpdateMilestoneParams>,
    ) -> Result<Json<model::Milestone>, McpError> {
        let c = self.host.access()?;
        milestones::update(
            &self.host.context(&c),
            &p.id,
            p.title.as_deref(),
            p.target_date.as_ref().map(|o| o.as_deref()),
            p.phase.as_ref().map(|o| o.as_deref()),
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "达成/取消达成里程碑（写/清 done_date）",
        annotations(read_only_hint = false)
    )]
    async fn complete_milestone(
        &self,
        Parameters(p): Parameters<CompleteMilestoneParams>,
    ) -> Result<Json<model::Milestone>, McpError> {
        let c = self.host.access()?;
        let (before, m) = milestones::set_done_with_previous(
            &self.host.context(&c),
            &p.id,
            p.done.unwrap_or(true),
        )
        .map_err(err)?;
        self.host.refresh(
            &c,
            ReportChange::Milestone {
                before: Some(&before),
                after: Some(&m),
            },
        );
        Ok(Json(m))
    }

    #[tool(
        description = "读取全景事件流（按日分组：完成待办/随手记/里程碑/决定/AI 日报）",
        annotations(read_only_hint = true)
    )]
    async fn get_event_stream(
        &self,
        Parameters(p): Parameters<EventStreamParams>,
    ) -> Result<Json<Items<model::DayEvents>>, McpError> {
        let c = self.host.access()?;
        event_stream::events(&self.host.context(&c), p.days.unwrap_or(7))
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "「接下来 N 天」未完成待办：start 或 due 落在（今天, 今天+days] 的未完成待办（默认 7 天，最大 90；与 GUI 全景同口径）",
        annotations(read_only_hint = true)
    )]
    async fn get_upcoming(
        &self,
        Parameters(p): Parameters<UpcomingParams>,
    ) -> Result<Json<Items<model::Todo>>, McpError> {
        let c = self.host.access()?;
        todos::list_upcoming(&self.host.context(&c), p.days.unwrap_or(7))
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "按项目、状态或关键词读取待决定。followup_supported 表示可记录去向，followup 给出关联行动现状，hold 给出暂留条件。",
        annotations(read_only_hint = true)
    )]
    async fn list_decisions(
        &self,
        Parameters(p): Parameters<ListDecisionsParams>,
    ) -> Result<Json<DecisionList>, McpError> {
        let c = self.host.access()?;
        let page = decisions::list(
            &c,
            p.status.as_deref(),
            p.project_id.as_deref(),
            p.keyword.as_deref(),
        )
        .map_err(err)?;
        Ok(Json(DecisionList {
            items: page.items,
            truncated: page.truncated,
            followup_supported: true,
        }))
    }

    #[tool(
        description = "新建待决定项（悬置中）；source_note_id 可选手记来源——board_id/project_id 省略时继承该随手记归属，同一随手记仅可转化一次；source_kind/source_ref 可选记录来源（省略 = unknown，带 note 来源默认 note；ref 只记录不读取）",
        annotations(read_only_hint = false)
    )]
    async fn create_decision(
        &self,
        Parameters(p): Parameters<CreateDecisionParams>,
    ) -> Result<Json<model::Decision>, McpError> {
        let c = self.host.access()?;
        decisions::create(
            &self.host.context(&c),
            &decisions::NewDecision {
                title: p.title,
                context: p.context,
                board_id: p.board_id,
                project_id: p.project_id,
                source_note_id: p.source_note_id,
                source_kind: p.source_kind,
                source_ref: p.source_ref,
            },
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "落定传 resolution 和 followup。旧调用省略 followup 时默认生成未排期待办。显式 task 可用 todo_id 或 spawn_todo=true 加 todo_title。暂留、恢复、复验只传 id 和 update，不能代本人登记启用规则。",
        annotations(read_only_hint = false)
    )]
    async fn resolve_decision(
        &self,
        Parameters(p): Parameters<ResolveDecisionParams>,
    ) -> Result<Json<decisions::ResolvedDecision>, McpError> {
        let c = self.host.access()?;
        let settling = p.update.is_none();
        let d = decisions::submit(
            &self.host.context(&c),
            &p.id,
            decisions::DecisionAction {
                resolution: p.resolution,
                spawn_todo: p.spawn_todo,
                todo_title: p.todo_title,
                followup: p.followup,
                update: p.update,
            },
            decisions::EntryPoint::Mcp,
        )
        .map_err(err)?;
        if let Some(date) = d.decision.decided_date.as_ref().filter(|_| settling) {
            self.host.refresh(&c, ReportChange::Date(date));
        }
        Ok(Json(d))
    }

    #[tool(
        description = "放弃待决定项（留痕不删除，需填写放弃理由）",
        annotations(read_only_hint = false)
    )]
    async fn drop_decision(
        &self,
        Parameters(p): Parameters<DropDecisionParams>,
    ) -> Result<Json<model::Decision>, McpError> {
        let c = self.host.access()?;
        let d = decisions::drop_decision(&self.host.context(&c), &p.id, &p.reason).map_err(err)?;
        if let Some(date) = &d.decided_date {
            self.host.refresh(&c, ReportChange::Date(date));
        }
        Ok(Json(d))
    }

    #[tool(
        description = "检索灵感池，可按随手记 id、关键词、板块、项目和日期区间筛选。每页最多 500 条，truncated 为真时保持筛选，传 cursor=next_cursor 续读。",
        annotations(read_only_hint = true)
    )]
    async fn search_notes(
        &self,
        Parameters(p): Parameters<SearchNotesParams>,
    ) -> Result<Json<NoteResults>, McpError> {
        let c = self.host.access()?;
        let limit = p.limit.unwrap_or(500);
        let mut items = quick_notes::search_mcp_page(
            &c,
            p.keyword.as_deref(),
            p.board_id.as_deref(),
            p.from.as_deref(),
            p.to.as_deref(),
            p.project_id.as_deref(),
            p.note_id.as_deref(),
            &quick_notes::NotePage { limit, cursor: p.cursor },
            p.include_archived.unwrap_or(true),
        )
        .map_err(err)?;
        let truncated = items.len() > limit;
        items.truncate(limit);
        let next_cursor = items.last().filter(|_| truncated).map(|note| quick_notes::NoteCursor {
            date: note.date.clone(),
            created_at: note.created_at.clone(),
            id: note.id.clone(),
        });
        Ok(Json(NoteResults { items, truncated, next_cursor }))
    }

    /// 三态切换（与 GUI 看板拖列同入口）：done 同步写 done_at，反向改回清除
    #[tool(
        description = "待办三态切换 todo | doing | done。done 同步写 done_at，改回清除。可传 get_todo 返回的完整 expected 快照，防止覆盖其他人的更改。",
        annotations(read_only_hint = false)
    )]
    async fn set_todo_status(
        &self,
        Parameters(p): Parameters<SetTodoStatusParams>,
    ) -> Result<Json<model::Todo>, McpError> {
        let c = self.host.access()?;
        let change = todos::StatusChange::Column(&p.status);
        let (before, t) =
            todos::transition(&self.host.context(&c), &p.id, p.expected.as_ref(), change).map_err(err)?;
        if before == t {
            return Ok(Json(t));
        }
        self.host.refresh(
            &c,
            ReportChange::Todo {
                before: Some(&before),
                after: Some(&t),
            },
        );
        Ok(Json(t))
    }

    // ---- 项目 / 链接（V2） ----

    #[tool(
        description = "读取项目列表（默认不含已归档）",
        annotations(read_only_hint = true)
    )]
    async fn list_projects(
        &self,
        Parameters(p): Parameters<ListProjectsParams>,
    ) -> Result<Json<Items<model::Project>>, McpError> {
        let c = self.host.access()?;
        projects::list(&c, p.include_archived.unwrap_or(false))
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "创建项目：名称非空、颜色 #rrggbb",
        annotations(read_only_hint = false)
    )]
    async fn create_project(
        &self,
        Parameters(p): Parameters<CreateProjectParams>,
    ) -> Result<Json<model::Project>, McpError> {
        let c = self.host.access()?;
        projects::create(
            &self.host.context(&c),
            &p.name,
            &p.color,
            p.description.as_deref(),
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "更新项目名称、颜色或描述。只改传入字段，description 传空串清除。可传完整项目快照 expected 保护旧值。",
        annotations(read_only_hint = false)
    )]
    async fn update_project(
        &self,
        Parameters(p): Parameters<UpdateProjectParams>,
    ) -> Result<Json<model::Project>, McpError> {
        let c = self.host.access()?;
        projects::update_checked(
            &self.host.context(&c),
            &p.id,
            p.name.as_deref(),
            p.color.as_deref(),
            p.description.as_deref(),
            p.expected.as_ref(),
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "归档/取消归档项目（archived=true 归档：列表默认隐藏、数据保留；delete 维持不开）",
        annotations(read_only_hint = false)
    )]
    async fn archive_project(
        &self,
        Parameters(p): Parameters<ArchiveProjectParams>,
    ) -> Result<Json<model::Project>, McpError> {
        let c = self.host.access()?;
        projects::set_archived(&self.host.context(&c), &p.id, p.archived)
            .map(Json)
            .map_err(err)
    }

    #[tool(
        description = "读取项目内的链接文件夹列表（C6 起真嵌套树，含 parent_id，≤3 层）",
        annotations(read_only_hint = true)
    )]
    async fn list_link_folders(
        &self,
        Parameters(p): Parameters<ProjectIdParam>,
    ) -> Result<Json<Items<model::LinkFolder>>, McpError> {
        let c = self.host.access()?;
        links::list_folders(&c, &p.project_id)
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "在项目内创建链接文件夹；parent_id 省略 = 顶层，嵌套最多 3 层、不跨项目、不成环",
        annotations(read_only_hint = false)
    )]
    async fn create_link_folder(
        &self,
        Parameters(p): Parameters<CreateLinkFolderParams>,
    ) -> Result<Json<model::LinkFolder>, McpError> {
        let c = self.host.access()?;
        links::create_folder(
            &self.host.context(&c),
            &p.project_id,
            &p.name,
            p.parent_id.as_deref(),
        )
        .map(Json)
        .map_err(err)
    }

    #[tool(
        description = "读取链接文件夹内的链接条目清单（标题/URL/备注；打开只能由 GUI 触发，MCP 侧只读）",
        annotations(read_only_hint = true)
    )]
    async fn list_links(
        &self,
        Parameters(p): Parameters<FolderIdParam>,
    ) -> Result<Json<Items<model::Link>>, McpError> {
        let c = self.host.access()?;
        links::list_links(&c, &p.folder_id)
            .map(|v| Json(Items { items: v }))
            .map_err(err)
    }

    #[tool(
        description = "向链接文件夹添加链接（仅支持 http/https/file，URL 后端校验）",
        annotations(read_only_hint = false)
    )]
    async fn add_link(
        &self,
        Parameters(p): Parameters<AddLinkParams>,
    ) -> Result<Json<model::Link>, McpError> {
        let c = self.host.access()?;
        links::create_link(
            &self.host.context(&c),
            &p.folder_id,
            &p.title,
            &p.url,
            p.note.as_deref(),
        )
        .map(Json)
        .map_err(err)
    }
}
