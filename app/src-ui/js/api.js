/* invoke 唯一封装层：所有 Tauri Commands 调用都经过这里，统一错误提示 */
window.api = (() => {
  const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
  const call = async (cmd, args = {}, quiet = false) => {
    try {
      return await invoke(cmd, args);
    } catch (e) {
      const msg = typeof e === 'string' ? e : (e && e.message) || String(e);
      if (!quiet) U.toast('操作失败：' + msg);
      throw e;
    }
  };

  // 返回 null 表示用户取消。只有明确同意才向后端传确认位。
  async function confirmDates(before, next) {
    const start = next.start_date, due = next.due_date;
    if (!start || (start === before?.start_date && due === before?.due_date)) return {};
    if (before?.due_date && start !== before.start_date && due !== before.due_date &&
        (start > before.due_date || due && start > due)) {
      U.toast('逾期改期须保留原截止日，请分开修改两个日期');
      return null;
    }
    if (!due || start <= due) return {};
    const yes = await window.Dialog.confirm({
      title: '开工日晚于截止日',
      message: `开工日 ${start} 晚于截止日 ${due}。将保留该截止日和逾期信息，仍要保存吗？`,
      okText: '保留截止日并保存',
    });
    return yes ? { allowAfterDue: true } : null;
  }

  return {
    searchWorkspace: (query, detail = false) => call('search_workspace', { query, detail }),
    listRuns: (filter) => call('list_runs', { filter }),
    readRun: (query) => call('read_run', { query }),
    // 板块
    listBoards: (includeArchived = false) => call('list_boards', { includeArchived }),
    listBoardsProgress: () => call('list_boards_progress'),
    createBoard: (name, color) => call('create_board', { name, color }),
    updateBoard: (expected, name, color) => call('update_board', { id: expected.id, expected, name, color }),
    archiveBoard: (expected, archived) => call('archive_board', { id: expected.id, expected, archived }),
    deleteBoard: (expected) => call('delete_board', { id: expected.id, expected }),
    setBoardManualProgress: (expected, pct) => call('set_board_manual_progress', { id: expected.id, expected, pct }),
    reorderBoards: (ids, expected) => call('reorder_boards', { ids, expected }),
    // 待办
    getTodo: (id) => call('get_todo', { id }),
    getWorkFocus: (date = null, days = 14, includeOverdue = true, projectId = null) =>
      call('get_work_focus', { date, days, includeOverdue, projectId }),
    listTodosByDate: (date) => call('list_todos_by_date', { date }),
    listTodosForDay: (date) => call('list_todos_for_day', { date }),
    // 日历按可见窗口取数（严格契约：返回数组；projectId 缺省 null 与旧口径一致）
    listCalendarTodos: (from, to, projectId = null) =>
      call('list_calendar_todos', { from, to, projectId }),
    listCalendarNoteDates: (from, to, projectId = null) =>
      call('list_calendar_note_dates', { from, to, projectId }),
    // 旧数组接口保持兼容（日历以外的既有调用方继续使用）
    listTodosRange: (from, to, boardId = null, includeBacklog = false, projectId = null, keyword = null) =>
      call('list_todos_range', { from, to, boardId, includeBacklog, projectId, keyword }),
    // 搜索分页面：{ items, truncated }（truncated 只信后端旗标，不按 items.length 猜）
    listTodosPage: (from, to, boardId = null, includeBacklog = false, projectId = null, keyword = null) =>
      call('list_todos_page', { from, to, boardId, includeBacklog, projectId, keyword }),
    createTodo: async (input) => {
      const confirmed = await confirmDates(null, input);
      return confirmed && call('create_todo', { input, ...confirmed });
    },
    updateTodo: async (id, patch, expected) => {
      const confirmed = await confirmDates(expected, { ...expected, ...patch });
      if (!confirmed) return null;
      if (confirmed.allowAfterDue) patch = { ...patch, allow_after_due: true };
      return call('update_todo', { id, patch, expected });
    },
    setTodoStatus: (expected, status) =>
      call('set_todo_status', { id: expected.id, status, expected }),
    reorderTodos: (status, tasks, boardId = null) => call('reorder_todos', {
      status, boardId,
      order: tasks.map(({ id, board_id, project_id, sort_order }) =>
        ({ id, board_id, project_id, sort_order })),
    }),
    deleteTodo: (expected) => call('delete_todo', { id: expected.id, expected }),
    restoreTodo: (id) => call('restore_todo', { id }),
    completeTodo: (expected, done, doneAt = null) =>
      call('complete_todo', { id: expected.id, done, doneAt, expected }),
    listBacklog: (boardId = null, projectId = null) => call('list_backlog', { boardId, projectId }),
    // 独立计数：与 listBacklog 同口径（含 done；后端统计，前端不得改口径）
    getBacklogCount: (projectId = null) => call('get_backlog_count', { projectId }),
    scheduleTodo: async (expected, date) => {
      const confirmed = await confirmDates(expected, { ...expected, start_date: date });
      return confirmed && call('schedule_todo', { id: expected.id, date, expected, ...confirmed });
    },
    // 随手记
    addQuickNote: (date, content, boardId = null, projectId = null) =>
      call('add_quick_note', { date, content, boardId, projectId }),
    updateQuickNote: (id, content) => call('update_quick_note', { id, content }),
    deleteQuickNote: (id) => call('delete_quick_note', { id }),
    restoreQuickNote: (id) => call('restore_quick_note', { id }),
    listNotesByDate: (date, projectId = null) => call('list_notes_by_date', { date, projectId }),
    searchNotes: (keyword = null, boardId = null, from = null, to = null, projectId = null, noteId = null, page = null) => {
      const args = { keyword, boardId, from, to, projectId, noteId };
      if (page) {
        const last = page.after;
        const cursor = last ? { date: last.date, created_at: last.created_at, id: last.id } : null;
        args.page = { cursor, limit: page.limit };
      }
      return call('search_notes', args);
    },
    // 待决定
    listDecisions: (status = null, projectId = null, keyword = null) => call('list_decisions', { status, projectId, keyword }),
    // 搜索分页面：{ items, truncated }（200 上限 + 旗标，旧数组接口保留兼容）
    listDecisionsPage: (status = null, projectId = null, keyword = null) =>
      call('list_decisions_page', { status, projectId, keyword }),
    // NewDecision 与既有字段同一层（title/context/board_id/project_id/source_note_id +
    // source_kind/source_ref）；Tauri 原样序列化 input 对象，Rust serde 按 snake_case 读取。
    createDecision: (input) => call('create_decision', { input }),
    noteToDecision: (noteId) => call('note_to_decision', { noteId }),
    resolveDecision: (id, resolution, spawnTodo = false, todoTitle = null, followup = null) =>
      call('resolve_decision', { id, resolution, spawnTodo, todoTitle, ...(followup ? {followup} : {}) }),
    updateDecision: (id, update) => call('resolve_decision', { id, update }),
    dropDecision: (id, reason) => call('drop_decision', { id, reason }),
    // 里程碑
    listMilestones: (boardId = null) => call('list_milestones', { boardId }),
    createMilestone: (input) => call('create_milestone', { input }),
    updateMilestone: (id, title, targetDate, phase = null) => call('update_milestone', { id, title, targetDate, phase }),
    completeMilestone: (id, done) => call('complete_milestone', { id, done }),
    deleteMilestone: (id) => call('delete_milestone', { id }),
    restoreMilestone: (id) => call('restore_milestone', { id }),
    // 报告 / 全景
    getReport: (periodType, periodKey) => call('get_report', { periodType, periodKey }),
    listReportCompletions: (periodType, periodKey) => call('list_report_completions', { periodType, periodKey }),
    appendReportSection: (periodType, periodKey, content) =>
      call('append_report_section', { periodType, periodKey, content }),
    getDayBundle: (date) => call('get_day_bundle', { date }),
    getEventStream: (days = 7) => call('get_event_stream', { days }),
    getPanoSummary: (projectId = null) => call('get_pano_summary', { projectId }),
    getPanoGantt: (projectId = null) => call('get_pano_gantt', { projectId }),
    getPanoMacro: () => call('get_pano_macro'),
    getUpcoming: (days = 7) => call('get_upcoming', { days }),
    // 导出 / 设置
    exportReport: (periodType, periodKey) => call('export_report', { periodType, periodKey }),
    exportToday: () => call('export_today'),
    exportAllJson: () => call('export_all_json'),
    getSetting: (key) => call('get_setting', { key }),
    setSetting: (key, value) => call('set_setting', { key, value }),
    getExportDir: () => call('get_export_dir'),
    setExportDir: (dir) => call('set_export_dir', { dir }),
    backupNow: () => call('backup_now'),
    // The settings page renders its own inline errors. Background checks stay quiet.
    getUpdateStatus: () => call('get_update_status', {}, true),
    setUpdateAutoCheck: enabled => call('set_update_auto_check', { enabled }, true),
    checkForUpdates: () => call('check_for_updates', {}, true),
    downloadDesktopUpdate: (version, fileName) => call('download_desktop_update', { version, fileName }, true),
    downloadPluginUpdate: (pluginId, version, fileName) => call('download_plugin_update', { pluginId, version, fileName }, true),
    installPluginUpdate: request => call('install_plugin_update', { request }, true),
    workspaceTeam: (request) => call('workspace_team', { request }, true),
    workspaceSync: (request) => call('workspace_sync', { request }, true),
    createFullBackup: (destination, kind = null, operationId) =>
      call('create_full_backup', { destination, kind, operationId }),
    previewBackupFile: (path) => call('preview_backup_file', { path }),
    restoreFullBackup: (path, packageSha256, operationId) =>
      call('restore_full_backup', { path, packageSha256, operationId }),
    backupProgress: (operationId) => call('backup_progress', { operationId }),
    cancelBackupWait: (operationId) => call('cancel_backup_wait', { operationId }),
    seedDemo: () => call('seed_demo'),
    // 项目
    listProjects: (includeArchived = false) => call('list_projects', { includeArchived }),
    createProject: (name, color, description = null) =>
      call('create_project', { name, color, description }),
    updateProject: (expected, {name = null, color = null, description = null}) =>
      call('update_project', {id: expected.id, expected, name, color, description}),
    archiveProject: (id, archived) => call('archive_project', { id, archived }),
    deleteProject: (id) => call('delete_project', { id }),
    reorderProjects: (ids) => call('reorder_projects', { ids }),
    // 链接文件夹 / 链接（项目相关）
    getProjectMaterials: (projectId = null) => call('get_project_materials', { projectId }),
    listLinkFolders: (projectId) => call('list_link_folders', { projectId }),
    createLinkFolder: (projectId, name, parentId = null) =>
      call('create_link_folder', { projectId, name, parentId }),
    updateLinkFolder: (id, name) => call('update_link_folder', { id, name }),
    deleteLinkFolder: (id) => call('delete_link_folder', { id }),
    listLinks: (folderId) => call('list_links', { folderId }),
    createLink: (folderId, title, url, note = null) =>
      call('create_link', { folderId, title, url, note }),
    updateLink: (expected, {title = null, url = null, note = null}) =>
      call('update_link', {id: expected.id, expected, title, url, note}),
    deleteLink: (id) => call('delete_link', { id }),
    restoreLink: (id) => call('restore_link', { id }),
    reselectLinkFile: (link, ticket = null, confirm = false, delegate = false, revokeGrant = null) =>
      call('reselect_link_file', { id: link.id, expectedUrl: link.url, ticket, confirm, delegate, revokeGrant }),
    openLink: (id, expectedUrl = null) => call('open_link', { id, expectedUrl }),
    getChangeRevision: () => call('get_change_revision'),
    reviewMcpAction: (requestId = null, outcome = null) => call('review_mcp_action', { requestId, outcome }, true),
    getMigrationReport: () => call('get_migration_report'),
    // Skill 审校闸门（S 模块；批准只回传 todo_id + fingerprint，内容由 Rust 从库内 note 重读）
    skillCatalog: () => call('skill_catalog'),
    proposeSkillTemplate: (name) => call('propose_skill_template', { name }),
    openSkillsDir: () => call('open_skills_dir'),
    listSkillProposals: () => call('list_skill_proposals'),
    previewSkillRevision: (todoId) => call('preview_skill_revision', { todoId }),
    applySkillRevision: (todoId, fingerprint) =>
      call('apply_skill_revision', { todoId, fingerprint }),
    recoverSkillTransactions: () => call('recover_skill_transactions'),
    ensureSkillReferenceProposal: () => call('ensure_skill_reference_proposal'),
    // 本机插件。只读视图和主窗口内的扩展授权分开。
    executePlugin: (request, write) => call('execute_plugin', { request, write }),
    pluginInventory: () => call('plugin_inventory'),
    exportPluginData: pluginId => call('export_plugin_data', { pluginId }),
    listPlugins: () => call('list_plugins'),
    readPluginEntry: (id, expected = null) => call('read_plugin_entry', { id, expected }),
    pluginSettings: (id, expected, revision = null, request = {}) => call('plugin_settings', { id, expected, revision, request }),
    inspectPluginExtension: (id) => call('inspect_plugin_extension', { id }),
    setPluginExtension: (id, expected, enabled) => call('set_plugin_extension', { id, expected, enabled }),
    // 打开本地插件目录（GUI 专用；无 MCP 任意路径打开能力，失败由 call 层统一 toast）
    openPluginsDir: () => call('open_plugins_dir'),
    // 板块未完成统计（后端统计：todo/doing，含排期与 backlog；排除 done/deleted）
    listBoardOpenCounts: () => call('list_board_open_counts'),
  };
})();
