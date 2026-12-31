/* 应用外壳负责导航、持久化和 DOM。页面数据与异步请求由独立模型管理。 */
window.App = (() => {
  const workspace = window.createWorkspace({ today: U.todayStr(), parseDate: U.parseDate });
  const { pages } = workspace;
  const directory = window.createCatalog(api);
  const catalog = directory.data;

  const TITLES = { pano: '全景', team: '团队', calendar: '日历', day: '日视图', pool: '灵感池', report: '报告', board: '看板', project: '项目', decisions: '待决定', settings: '设置' };
  // 这些页面使用顶栏项目筛选。全景、日历、日视图和报告独立于当前筛选。
  const PROJECT_VIEWS = ['pool', 'board', 'project', 'decisions'];

  // undefined means the saved selection has not been read yet. A manual
  // selection (even "all") cancels its restoration before the first good read.
  let startupProject;
  async function refreshBoards() {
    await directory.refresh('boards');
    return catalog.boards;
  }
  const boardOf = (id) => catalog.boards.find((b) => b.id === id) || null;
  const boardColor = (id) => (boardOf(id) || {}).color || 'var(--t3)';
  // 注意：返回值已做 HTML 转义，仅供 innerHTML 场景使用（板块名可用户自定义，防注入）
  const boardName = (id) => U.esc((boardOf(id) || {}).name || (id ? '未知板块' : '未分板块'));

  async function refreshProjects() {
    if (await directory.refresh('projects')) applyProjects(false);
    return catalog.projects;
  }

  async function refreshCatalog(stillCurrent = () => true) {
    // 目录读取期间的切页、切筛选和页内重绘都优先于这个批次。
    const sameScope = workspace.guard(true);
    const accept = () => sameScope() && stillCurrent();
    if (!await directory.refresh('all', accept) || !accept()) return false;
    applyProjects(true);
    return true;
  }

  function applyProjects(restore) {
    if (restore && startupProject) {
      const id = startupProject;
      startupProject = null;
      if (catalog.projects.some(p => p.id === id && !p.archived)) changeFilter(id, false);
    }
    const filter = workspace.route.filter;
    if (filter && !catalog.projects.some(p => p.id === filter && !p.archived)) {
      changeFilter(null, true);
    }
    renderProjectSwitcher();
    if (started) renderShortcuts();
  }
  const projectOf = (id) => catalog.projects.find((p) => p.id === id) || null;
  const projectColor = (id) => (projectOf(id) || {}).color || 'var(--t3)';
  const projectName = (id) => U.esc((projectOf(id) || {}).name || (id ? '未知项目' : '无项目'));
  // 归档项目的条目默认隐藏（数据保留）；选中具体项目时不额外隐藏（过滤即只看该项目）
  const isProjectHidden = (pid) => !!pid && !!(projectOf(pid) || {}).archived;
  // 待决定项可见性约定（决定列表 / 侧栏红点 / 全景悬而未决共用这一份）：项目过滤交给
  // 后端同参取数，「全部」下的归档项目隐藏在此收口——防三处各自拼条件再次口径分裂
  const visibleDecisions = (list) =>
    (list || []).filter((d) => workspace.route.filter || !isProjectHidden(d.project_id));

  // 顶栏项目切换下拉：「全部」+ 未归档项目
  function renderProjectSwitcher() {
    const sel = U.$('proj-switch');
    if (!sel) return;
    const cur = workspace.route.filter || '';
    sel.innerHTML = `<option value="">全部项目</option>` + catalog.projects
      .filter((p) => !p.archived || cur === p.id)
      .map((p) => `<option value="${U.esc(p.id)}">${U.esc(p.name)}</option>`)
      .join('');
    sel.value = cur;
  }

  // 项目过滤提示条：四个消费视图头部各有一个静态容器（index.html，class + data-view
  // 寻址），显隐与内容统一在此维护——过滤生效且当前视图消费过滤时显示，「× 清除」= setCurrentProject(null)。
  // 项目名走 projectName（返回值已 HTML 转义，仅供 innerHTML）。
  function renderFilterBanner() {
    document.querySelectorAll('.filter-banner').forEach((el) => {
      const on = !!workspace.route.filter && el.dataset.view === workspace.route.view;
      el.style.display = on ? '' : 'none';
      if (!on) return;
      el.innerHTML = `<span>项目过滤：<b>${projectName(workspace.route.filter)}</b></span>
        <button class="fb-clear" title="清除项目过滤 · 恢复全部项目">× 清除</button>`;
      el.querySelector('.fb-clear').onclick = () => workspace.route.view === 'project' ? openProject(null) : setCurrentProject(null);
    });
  }

  // render 主链兜底：api.js 统一 toast 后 re-throw，主链再没 catch 就是 unhandled
  // rejection + 视图停在旧 DOM，toast 2.6s 消失后既无持久错误态、也无重试入口。
  // 约定：每次渲染尝试前先清旧错误块，失败的一方负责挂回——错误块始终反映「最近一次渲染结果」，
  // 视图自己兜底的与 app.js 兜底的不致互相清掉。块挂在视图容器 .page 顶部
  // （对齐页面内边距），只加一块，不碰视图既有静态 DOM（视图靠稳定 id 复用骨架）。
  function clearViewError(v) {
    const host = U.$('view-' + v);
    if (host) host.querySelectorAll('.view-error').forEach((el) => el.remove());
  }

  function renderViewError(v, err, retry = () => runViewRender(v)) {
    const host = U.$('view-' + v);
    if (!host) return;
    clearViewError(v);
    const raw = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
    const box = document.createElement('div');
    box.className = 'view-error';
    // 错误消息来自 api.js（Rust 侧文案），按数据转义后拼接
    box.innerHTML = `<span class="ve-msg">加载失败：${U.esc(raw || '未知错误')}</span>
      <button class="ve-retry" title="重新加载本视图">重试</button>`;
    box.querySelector('.ve-retry').onclick = retry;
    (host.querySelector('.page') || host).prepend(box);
  }

  // 路由、外部刷新和页内操作共用一个代次。离开的页面不能抢占当前页的请求。
  async function runViewRender(v) {
    if (v !== workspace.route.view) return false;
    const current = pages[v].begin();
    clearViewError(v);
    try {
      const applied = await Views[v].render(current);
      if (applied !== true || !current()) return false;
      restoreDrafts(v);
      return true;
    } catch (err) {
      if (current()) {
        console.error(`视图 ${v} 渲染失败`, err);
        renderViewError(v, err);
      }
      return false;
    }
  }

  function invalidateProjectViews() {
    for (const view of PROJECT_VIEWS) Views[view]?.invalidateProject?.();
  }

  // 切换项目先更新界面。设置按操作顺序写入，慢写不能阻塞导航或覆盖下一次切换。
  let projectWrite = Promise.resolve();
  function persistProject() {
    const value = workspace.route.filter || '';
    projectWrite = projectWrite.then(() => api.setSetting('ui.current_project', value)).catch(() => {});
  }
  function changeFilter(id, persist, followDetail = false) {
    const previous = workspace.route.filter;
    workspace.setFilter(id || null, followDetail);
    if (previous !== workspace.route.filter) invalidateProjectViews();
    if (persist) persistProject();
  }

  async function setCurrentProject(id, { persist = true, rerender = true } = {}) {
    startupProject = null;
    changeFilter(id, persist, rerender);
    renderProjectSwitcher();
    renderFilterBanner();
    renderShortcuts();
    if (rerender && PROJECT_VIEWS.includes(workspace.route.view)) {
      await runViewRender(workspace.route.view);
    }
    updateDecBadge();
  }

  // 历史只持有进入目的地之前的只读路由。草稿由各自编辑器管理。
  const trail = [];
  const scroller = () => document.querySelector('body > .main > .content');
  let started = false;
  const overlayOpen = () => !!document.querySelector('.capture-overlay, .task-shade, .find-overlay, .dlg-overlay, dialog[open]');
  function remember() {
    const route = workspace.route;
    const target=document.activeElement;
    const origin=target?.closest?.('[data-origin]')?.dataset.origin;
    trail.push({ route, y:scroller()?.scrollTop || 0, target, origin });
    if (trail.length > 24) trail.shift();
  }
  function syncBack() {
    const back = U.$('nav-back');
    if (!back) return;
    const prev = trail.at(-1);
    back.hidden = !prev;
    if (prev) {
      const text = '返回' + (TITLES[prev.route.view] || '上页');
      back.title = text + '  Alt + ←';
      back.setAttribute('aria-label', text);
    }
  }
  function goBack(fallback) {
    if (overlayOpen()) return;
    const previous = trail.at(-1);
    if (!previous) return fallback ? switchView(fallback) : undefined;
    return navigate(previous.route.view, null, previous);
  }

  function openProject(id) {
    if (id && !projectOf(id)) { U.toast('项目已不存在，请刷新'); return false; }
    return navigate('project', { id: id || null, filter: isProjectHidden(id) ? null : id || null });
  }
  const openDay = date => navigate('day', { date });
  const openReport = (type, key) => navigate('report', { type, key });
  const openBoard = (id, filter = workspace.route.filter) => navigate('board', { id, filter });
  const openPlugin = id => navigate('plugin', { id });
  const openDecisions = (filter, id, board) => navigate('decisions', { filter, id, board });
  const openPool = (filter, board) => navigate('pool', { filter, board });
  const switchView = view => navigate(view);

  function renderShortcuts() {
    const box = U.$('project-shortcuts');
    if (!box) return;
    const items = catalog.projects.filter(p => !p.archived).slice(0, 4);
    const active = workspace.route.view === 'project' && workspace.route.project.id;
    const stamp = JSON.stringify([active, items.map(p => [p.id,p.color,p.name])]);
    if (stamp === box.dataset.stamp) return;
    box.dataset.stamp = stamp;
    box.replaceChildren();
    if (!items.length) return;
    const head = document.createElement('h2');
    head.textContent = '项目快捷入口';
    box.append(head);
    for (const p of items) {
      const b = document.createElement('button');
      b.className = 'nav' + (active === p.id ? ' on' : '');
      b.title = p.name;
      b.dataset.project = p.id;
      b.innerHTML = `<i></i><span>${U.esc(p.name)}</span>`;
      b.querySelector('i').style.backgroundColor = p.color;
      b.onclick = () => openProject(p.id);
      box.append(b);
    }
  }
  const captureTarget = options => workspace.captureTarget(U.todayStr(), options);
  function openCapture() {
    const target = captureTarget({ resume: true });
    if (!projectOf(target.projectId) || isProjectHidden(target.projectId)) target.projectId = null;
    window.Capture.open(target);
  }
  function bindDesktop() {
    document.querySelectorAll('[data-ico]').forEach(el => { el.innerHTML = ICO[el.dataset.ico] || ''; });
    U.$('nav-back').onclick = () => goBack();
    U.$('capture-btn').onclick = openCapture;
    U.$('today-btn').onclick = () => openDay(U.todayStr());
    U.$('find-btn').onclick = () => window.Find.open();
    document.addEventListener('keydown', e => {
      if (e.defaultPrevented || e.repeat || e.isComposing || e.keyCode === 229 || overlayOpen()) return;
      if (e.altKey && e.key === 'ArrowLeft' && trail.length) { e.preventDefault(); goBack(); return; }
      if ((!e.ctrlKey && !e.metaKey) || e.altKey) return;
      if (e.key.toLowerCase() === 'k') { e.preventDefault(); window.Find.open(); }
      if (e.shiftKey && e.key.toLowerCase() === 'n') { e.preventDefault(); openCapture(); }
    });
  }

  async function navigate(v, target = null, restore = null) {
    if (!Views[v] || !Object.hasOwn(pages, v)) return false;
    if (window.TaskPanel?.isOpen() && !window.TaskPanel.close()) return false;
    const from = workspace.route;
    if (from.view === 'team' && v !== 'team') Views.team?.leave?.();
    if (restore) {
      trail.pop();
      workspace.restore(restore.route, catalog);
    } else {
      if (started && (v !== from.view || (v === 'project' && target && from.project.id !== target.id))) remember();
      workspace.enter(v, target);
    }
    started = true;
    const current = workspace.guard();
    if (restore || (target && Object.hasOwn(target, 'filter'))) startupProject = null;
    if (from.filter !== workspace.route.filter) {
      invalidateProjectViews();
      persistProject();
      renderProjectSwitcher();
    } else if (v === 'project' && target) {
      persistProject();
    }
    const navKey = { day: 'calendar' }[v] || v;
    const surface = document.querySelector('body > .main');
    if (surface) surface.dataset.page = v;
    renderShortcuts();
    syncBack();
    document.querySelectorAll('.nav[data-view]').forEach((b) => {
      if (b.dataset.view === 'plugin') return;
      b.classList.toggle('on', b.dataset.view === navKey);
      b.setAttribute('aria-current', b.dataset.view === navKey ? 'page' : 'false');
    });
    syncPluginNav();
    document.querySelectorAll('.view').forEach((el) => el.classList.remove('active'));
    U.$('view-' + v).classList.add('active');
    window.TeamPersonal?.enter(v);
    U.$('view-title').textContent =
      v === 'plugin'
        ? ((catalog.plugins.find((p) => p.id === workspace.route.plugin.id) || {}).title || '插件')
        : (TITLES[v] || v);
    U.$('view-sub').textContent =
      v === 'calendar' ? `${workspace.route.calendar.year} 年 ${workspace.route.calendar.month + 1} 月` : '';
    // 9 个视图共用一个 .content 滚动容器（index.html:49，class 非 id）：切视图复位到顶部，
    // 否则从长视图切走会落在新视图的中段/底部
    document.querySelector('.content').scrollTop = 0;
    const sw = U.$('proj-switch');
    if (sw) sw.style.display = PROJECT_VIEWS.includes(v) ? '' : 'none';
    renderFilterBanner();
    // render 主链兜底：失败不再抛给调用方（避免 unhandled rejection），改在视图内渲染持久错误块
    const applied = Views[v].render ? await runViewRender(v) : true;
    if (!current()) return false;
    if (restore && applied) {
      const scroll = scroller();
      if (scroll) scroll.scrollTop = restore.y;
      let target = restore.target;
      if (!target?.isConnected || !target.getClientRects().length) {
        const data=target?.dataset || {};
        const key=['fn','project','task','note','id'].find(k=>data[k]);
        const host=U.$('view-'+v);
        if (key) target=[...host.querySelectorAll('[data-'+key+']')].find(el=>
          el.dataset[key]===data[key] && el.closest('[data-origin]')?.dataset.origin===restore.origin && el.getClientRects().length);
      }
      if (target?.isConnected && target.getClientRects().length) target.focus({preventScroll:true});
      else document.querySelector('.nav.on')?.focus({preventScroll:true});
    }
    updateDecBadge();
    return applied;
  }

  let badgeRevision = 0;
  async function updateDecBadge() {
    const seq = ++badgeRevision;
    const current = workspace.guard(true);
    try {
      // 角标与点击入口后的项目范围相同。全景、日历等全局页面不带上次的项目筛选。
      const filter = PROJECT_VIEWS.includes(workspace.route.view) ? workspace.route.filter : null;
      const decisions = await api.listDecisions('pending', filter);
      if (seq !== badgeRevision || !current()) return;
      const pend = decisions.filter(d => !isProjectHidden(d.project_id));
      const n = pend.length;
      const badge = U.$('dec-badge');
      badge.style.display = n ? '' : 'none';
      badge.textContent = n;
    } catch {
      if (seq === badgeRevision && current()) U.$('dec-badge').style.display = 'none';
    }
  }

  // 顶栏「刷新」（外部写入同步）：MCP等外部进程写入后，不切视图重取当前视图数据。
  // 口径 = 与 switchView 同一 render 主链（runViewRender 错误块兜底）+ 顶栏派生状态（过滤条 /
  // 红点）；板块与项目缓存一并重取（视图 render 经 boardOf / projectName 读缓存，不刷显示旧名）。
  // 与切视图的差异：不重置 .content 滚动位置（保留用户正在读的位置）、不碰导航高亮。
  // 刷新逻辑只此一处——将来自动推送（跨窗口）也在此收口，不散落到各视图。
  let refreshing = false;
  let refreshPending = false;

  // 外部同步的唯一草稿事实源：用户 input/change 事件按「视图 + 业务作用域 + 稳定 id」记录最新修订。
  // 视图 render 完成后只回填仍未提交的最新修订；不保存 render 前快照，避免把 render 期间新输入或已提交值复活。
  // 草稿归属：settings/board 交中央；pool/day/report 已有按项目、日期或周期的草稿，中央不碰；无 id 控件由视图自管。
  const DRAFT_VIEWS = new Set(['settings', 'board']);
  const drafts = new Map();
  let draftRevision = 0;

  function draftScope(view) {
    if (view === 'board') return `${workspace.route.board.id || ''}|${workspace.route.filter || ''}`;
    return '';
  }

  function stableDraftId(el) {
    return ((el && el.dataset && el.dataset.draftKey) || (el && el.id) || '').trim();
  }

  function draftKey(view, el) {
    const id = stableDraftId(el);
    if (!id) return null;
    return `${view}|${draftScope(view)}|${id}`;
  }

  function recordDraft(el) {
    const view = workspace.route.view;
    if (!DRAFT_VIEWS.has(view) || !el) return;
    if (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA' && el.tagName !== 'SELECT') return;
    if (el.type === 'password' || el.type === 'file' || el.dataset?.noDraft !== undefined) return;
    const key = draftKey(view, el);
    if (!key) return; // 无稳定身份：视图自己负责，中央不按位置猜
    if (el.closest && !el.closest('#view-' + view)) return;
    const rev = ++draftRevision;
    drafts.set(key, {
      key, view, scope: draftScope(view), id: stableDraftId(el),
      type: el.type || '', checked: !!el.checked, value: el.value,
      focused: document.activeElement === el,
      selectionStart: typeof el.selectionStart === 'number' ? el.selectionStart : null,
      selectionEnd: typeof el.selectionEnd === 'number' ? el.selectionEnd : null,
      rev,
    });
    if (el.dataset) {
      el.dataset.draftKeyResolved = key;
      el.dataset.draftRev = String(rev);
      el.dataset.dirty = '1';
    }
  }

  document.addEventListener('input', (e) => recordDraft(e.target), true);
  document.addEventListener('change', (e) => {
    const el = e.target;
    if (el && (el.tagName === 'SELECT' || el.type === 'checkbox' || el.type === 'radio')) recordDraft(el);
  }, true);

  function restoreDrafts(view) {
    if (!DRAFT_VIEWS.has(view)) return;
    const host = U.$('view-' + view);
    if (!host) return;
    const scope = draftScope(view);
    const current = [...host.querySelectorAll('input, textarea, select')];
    const byId = new Map(current
      .map((el) => [stableDraftId(el), el])
      .filter(([id]) => !!id));
    let focusEl = null;
    let focusEntry = null;
    drafts.forEach((d) => {
      if (d.view !== view || d.scope !== scope) return;
      const el = byId.get(d.id);
      if (!el) return;
      if (d.type === 'checkbox' || d.type === 'radio') el.checked = d.checked;
      else el.value = d.value;
      if (el.dataset) {
        el.dataset.draftKeyResolved = d.key;
        el.dataset.draftRev = String(d.rev);
        el.dataset.dirty = '1';
      }
      if (d.focused) { focusEl = el; focusEntry = d; }
    });
    if (focusEl && !overlayOpen()) {
      const active = document.activeElement;
      const activeStillInView = !!(active && host.contains && host.contains(active));
      if (!active || active === document.body || !activeStillInView) focusEl.focus();
      if (focusEntry && focusEntry.selectionStart !== null && typeof focusEl.setSelectionRange === 'function') {
        try { focusEl.setSelectionRange(focusEntry.selectionStart, focusEntry.selectionEnd); } catch { /* 非文本控件忽略 */ }
      }
    }
  }

  function draftRevisionOf(el) {
    if (!el) return 0;
    if (el.dataset && el.dataset.draftRev) return Number(el.dataset.draftRev) || 0;
    const key = draftKey(workspace.route.view, el);
    return (key && drafts.get(key) && drafts.get(key).rev) || 0;
  }

  function commitDraft(el, rev) {
    if (!el || !rev) return;
    const key = (el.dataset && el.dataset.draftKeyResolved) || draftKey(workspace.route.view, el);
    const d = key && drafts.get(key);
    if (!d || d.rev !== rev) return; // 期间已有新输入：保留新修订
    drafts.delete(key);
    if (el.dataset) {
      el.dataset.dirty = '';
      if (Number(el.dataset.draftRev) === rev) delete el.dataset.draftRev;
    }
  }

  async function refreshCurrentView() {
    if (!Views[workspace.route.view] || !Views[workspace.route.view].render) return true; // 无视图可刷，允许消费 revision
    if (refreshing) {
      refreshPending = true; // 合并到当前刷新结束后的补刷；busy 调用不得消费 revision
      return false;
    }
    refreshing = true;
    const view = workspace.route.view;
    const current = workspace.guard(), beforeCatalog = pages[view].current();
    try {
      if (!await refreshCatalog(beforeCatalog) || !current()) return false;
      renderFilterBanner();
      if (!await runViewRender(view) || !current()) return false;
      window.TaskPanel?.refresh();
      updateDecBadge();
      return true;
    } catch (err) {
      // 目录请求本身也可能晚于翻月、切换筛选或保存后的重绘。
      if (current() && beforeCatalog()) renderViewError(view, err, refreshCurrentView);
      return false;
    } finally {
      refreshing = false;
      if (refreshPending) {
        refreshPending = false;
        setTimeout(() => { refreshCurrentView(); }, 0); // 不重入；合并刷新结束后补一次
      }
    }
  }

  /* ---------- 外部变更同步（revision 轮询 + workbench:changed） ---------- */
  let revisionTimer = null;
  const revisions = window.createRevisionTracker({
    read: () => api.getChangeRevision(),
    apply: refreshCurrentView,
    hidden: () => document.hidden,
    onError: failed => setSyncStatus(failed ? '同步失败 · 重试' : ''),
  });
  const pollRevision = () => revisions.poll();
  const retryRevision = () => revisions.poll({retry:true});

  function setSyncStatus(text) {
    const el = U.$('sync-status');
    if (!el) return;
    el.style.display = text ? '' : 'none';
    el.textContent = text || '';
    el.onclick = text ? retryRevision : null;
  }

  // Only the main window may confirm these requests. Never evaluate an
  // operation name, HTML or an approval flag supplied by a client.
  let reviewing = false;
  async function describeRequest({ action, params: p, context }) {
    const fixed = {
      open_plugins_dir: ['打开本机插件目录', '将在资源管理器中显示当前插件目录。', () => api.openPluginsDir()],
      open_skills_dir: ['打开工作方法目录', '如目录不存在，工作台会先创建它。', () => api.openSkillsDir()],
      open_link: ['用系统默认程序打开资料', '请先核对目标。打开不可信文件可能运行其他程序。', () => api.openLink(p.id, context), context],
      set_setting: ['修改本机设置', '目录、开机启动或自动备份的变更会影响此后的使用。', () => api.setSetting(p.key, p.value)],
      set_export_dir: ['更改导出目录', '此后的自动报告和手动导出都将写入这个位置。', () => api.setExportDir(p.dir)],
      seed_demo: ['写入示例数据', '示例记录会出现在当前工作台。', () => api.seedDemo()],
      recover_skill_transactions: ['继续处理上次中断的工作方法修订', '只处理工作台已登记的未完成写入。', () => api.recoverSkillTransactions()],
    };
    if (Object.hasOwn(fixed, action)) return fixed[action];
    if (action === 'request_plugin_update') {
      const plan=await api.installPluginUpdate({op:'preview',request_id:p.request_id});
      if (plan.expected!==p.expected || plan.status!=='ready') throw Error('更新已变化，请核对当前版本或已授权的更新');
      return ['安装并启用本次插件更新',
        '仅本次所列插件。启用后，已连接的 AI 可按所列权限访问本机所有项目。',
        async () => {
          const result=await api.installPluginUpdate({op:'apply',request_id:plan.request_id,expected:plan.expected});
          if(result.status!=='installed')throw Error('未能核实安装结果');
          await Views.settings.refreshUpdates();
        }, {更新范围:Views.settings.describeUpdates(plan)}];
    }
    if (action === 'reselect_link_file') {
      if (!context?.ticket) throw Error('未取得本机文件核对凭据');
      return ['更换这条资料的本机文件',
        '仅更新该资料的路径，不会打开或上传文件。启用同步时，新地址会同步至其他设备。请只确认可信的本机文件。',
        () => api.reselectLinkFile({id:p.id,url:context.original}, context.ticket, true),
        {资料:context.title, 编号:p.id, 原地址:context.original, 新地址:context.target}];
    }
    if (action === 'open_team') {
      const current = workspace.guard();
      return ['打开团队页',
        '保留当前账号和已填写的地址。未登录时，申请中的地址只能填入空白栏。请自行核对服务、登录论坛和决定是否授权 AI。',
        async () => {
          if (!current() || window.TaskPanel?.isOpen()) throw Error('页面已变化，请先完成当前编辑。');
          // Keep in-flight sign-in and unsubmitted forms intact on an already open team page.
          if (workspace.route.view !== 'team' && !await switchView('team')) throw Error('团队页未能打开。');
          Views.team.prefillAddress(p.server);
        }, {申请预填的团队服务地址: p.server || '未提供'}];
    }
    if (action === 'set_plugin_extension' || action === 'plugin_settings') {
      const v = await api.inspectPluginExtension(p.id);
      if (!v.fingerprint || v.fingerprint !== p.expected) throw Error('插件已改变，请重新核对');
      if (action === 'plugin_settings') {
        if (!v.enabled || !p.request?.values) throw Error('插件未授权或没有要保存的表单');
        return ['保存「' + v.title + '」的设置', '更改保存在本机，下次调用就会使用新设置。',
          () => api.pluginSettings(p.id, v.fingerprint, p.revision, p.request), p.request];
      }
      if (typeof p.enabled !== 'boolean') throw Error('未指定启用或停用');
      return [(p.enabled ? '启用' : '停用') + '「' + v.title + '」 ' + v.version,
        p.enabled ? '外部客户端可按下列权限调用此版本。允许写入后，日常修改不会逐次询问。只批准你信任的插件。'
          : '外部客户端将无法再调用该插件，原有文件和记录都会保留。',
        () => api.setPluginExtension(p.id, v.fingerprint, p.enabled),
        { 读取: v.read, 写入: v.write, 存储版本: v.storage_version || '未声明',
          可调用的其他插件: (v.imports || []).map(i=>i.plugin_id+' v'+i.version+' · '+i.action+(i.write?' · 写入':' · 查询')),
          允许其他插件调用: v.actions.filter(a=>a.callers?.length).map(a=>a.name+' ← '+a.callers.join('、')),
          界面操作: (v.controls||[]).map(c=>c.label+' · '+c.action), 操作: v.actions, 说明: v.guide, 版本指纹: v.fingerprint }];
    }
    if (action === 'apply_skill_revision') {
      const v = await api.previewSkillRevision(p.todo_id);
      if (!v.can_apply || !v.fingerprint || v.fingerprint !== p.fingerprint) throw Error('修订已变化或存在冲突');
      return ['应用工作方法修订', '本机工作方法文件将变更。请核对版本和全文。',
        () => api.applySkillRevision(p.todo_id, v.fingerprint),
        { 目标: v.target, 版本: v.version, 注意: v.warnings, 原文: v.old_text, 新内容: v.new_text }];
    }
    if (action === 'restore_full_backup') {
      const v = await api.previewBackupFile(context);
      if (!v.can_restore || v.package_sha256 !== p.package_sha256) throw Error('不能恢复或备份已变化');
      return ['用这份备份替换当前工作台', '将先备份当前状态，再整包替换数据及受管文件。请先保存未提交的编辑。',
        () => api.restoreFullBackup(v.path, v.package_sha256, Date.now()),
        { 来源: v.path, 备份时间: v.created_at, 文件: v.file_counts, 记录: v.table_counts,
          外部路径: v.external_settings_paths, 注意: v.warnings, SHA256: v.package_sha256 }];
    }
    if (action === 'workspace_sync') {
      const labels = { pair: '连接设备并预览同步范围', confirm: '确认首次同步并发送变更', run: '立即收发同步数据',
        pause: '暂停同步', resume: '恢复同步并发送变更', resolve: '处理同步冲突', detach: '解除设备绑定' };
      if (!Object.hasOwn(labels, p.action)) throw Error('不支持的同步操作');
      const info = await api.workspaceSync({action:'status'});
      let preview;
      if (p.action === 'confirm') {
        preview = await api.workspaceSync({action:'preview'});
        if (preview.preview !== p.preview) throw Error('同步内容已变更，请重新预览');
      }
      if (p.action === 'resolve') {
        preview = (await api.workspaceSync({action:'conflicts'})).items.find(item => item.token === p.token);
        if (!preview) throw Error('请重新读取冲突记录');
      }
      return [labels[p.action], p.action === 'pair' ? '请核对服务地址后填写配对票据。票据不会返回给外部客户端。'
        : '请核对目标工作空间、待发送内容和本次操作。确认同步后，变更会影响其他设备。',
        ticket => api.workspaceSync(ticket ? {...p, ticket} : p), {当前设备: info, 申请: p, 预览: preview}];
    }
    throw Error('无法核对的桌面操作');
  }

  async function checkRequests() {
    if (reviewing || document.hidden || !document.hasFocus() || overlayOpen() || !api.reviewMcpAction) return;
    reviewing = true;
    let item, dialog, outcome;
    try {
      item = await api.reviewMcpAction();
      if (!item || overlayOpen() || !document.hasFocus()) return;
      const [title, reason, perform, detail] = await describeRequest(item);
      if (overlayOpen() || !document.hasFocus()) return;
      dialog = document.createElement('dialog');
      dialog.className = 'plug-editor';
      dialog.setAttribute('aria-label', title);
      const add = (parent, tag, value = '', cls = '') => {
        const node = document.createElement(tag);
        node.className = cls;
        node.textContent = value;
        parent.append(node);
        return node;
      };
      const form = add(dialog, 'form');
      form.onsubmit = e => e.preventDefault();
      const header = add(form, 'header');
      add(header, 'small', '外部客户端申请 · 仅限这一次');
      add(header, 'h2', title);
      add(header, 'p', reason);
      const body = add(form, 'div', '', 'plug-fields');
      const data = detail ?? item.params;
      for (const [label, value] of Object.entries(typeof data === 'string' ? {目标: data} : data)) {
        if (value == null) continue;
        const row = add(body, 'div');
        add(row, 'strong', label);
        const pre = add(row, 'pre', typeof value === 'string' ? value : JSON.stringify(value, null, 2));
        Object.assign(pre.style, {whiteSpace:'pre-wrap', overflowWrap:'anywhere', userSelect:'text', marginTop:'6px'});
      }
      let ticket;
      if (item.action === 'workspace_sync' && item.params.action === 'pair') {
        const label = add(body, 'label');
        add(label, 'span', '一次性配对票据');
        ticket = add(label, 'input');
        ticket.type = 'password';
        ticket.autocomplete = 'off';
        ticket.required = true;
      }
      const foot = add(form, 'footer');
      const reject = add(foot, 'button', '拒绝', 'btn');
      const allow = add(foot, 'button', '确认并执行', 'btn primary');
      reject.type = allow.type = 'button';
      reject.autofocus = true;
      document.body.append(dialog);
      const approved = await new Promise(resolve => {
        reject.onclick = () => resolve(false);
        dialog.oncancel = e => { e.preventDefault(); resolve(false); };
        allow.onclick = e => { if (e.isTrusted && form.reportValidity()) resolve(true); };
        dialog.showModal();
      });
      if (!approved) { outcome = 'declined'; return; }
      reject.disabled = allow.disabled = true;
      allow.textContent = '执行中…';
      await api.reviewMcpAction(item.request_id, 'running');
      await perform(ticket?.value);
      outcome = 'completed';
      U.toast('已完成 · ' + title);
    } catch (e) {
      if (item) { outcome = 'failed'; U.toast('未能确认完成，请核对实际状态。' + (e.message || e)); }
    } finally {
      if (item && outcome) {
        await api.reviewMcpAction(item.request_id, outcome).catch(() => U.toast('回执未保存，请核对实际状态'));
      }
      dialog?.remove();
      reviewing = false;
      if (outcome === 'completed' && item.action !== 'open_team') {
        await loadPlugins();
        await refreshCurrentView();
      }
    }
  }

  function startChangePolling() {
    if (revisionTimer) return;
    revisionTimer = setInterval(() => {
      pollRevision();
      checkRequests();
      Views.settings?.watchDelegatedUpdate?.();
    }, 2000);
    window.addEventListener('focus', checkRequests);
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) retryRevision();
    });
    if (window.__TAURI__ && window.__TAURI__.event && window.__TAURI__.event.listen) {
      window.__TAURI__.event.listen('workbench:changed', retryRevision);
    }
  }

  /* ---------- 插件（P2 加载器 hello-world） ---------- */
  // 发现的插件在侧栏动态追加导航按钮（插在 .spacer 前，设置按钮保持沉底）——
  // 这就是「视图槽」预留的落点。清单非法的插件（error 非空）不进导航，仅 console 备查
  // （本期无插件管理 UI）。须在 boot 的通用导航绑定之后调用：通用循环会给所有
  // .nav[data-view] 覆盖 onclick，插件按钮需各自带 pluginId 的处理器。
  const PLUGIN_ICON =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">' +
    '<path d="M10 3v3M14 3v3M7 6h10a2 2 0 0 1 2 2v3h-2.5a2.5 2.5 0 0 0 0 5H19v3a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-3h2.5a2.5 2.5 0 0 1 0-5H5V8a2 2 0 0 1 2-2z"/></svg>';

  function syncPluginNav() {
    const active = workspace.route.plugin.id || null;
    document.querySelectorAll('.nav[data-view="plugin"]').forEach((b) => {
      const id = b.dataset.pluginId || null;
      const on = workspace.route.view === 'plugin' && id === active;
      b.classList.toggle('on', on);
      b.setAttribute('aria-current', on ? 'page' : 'false');
    });
  }

  function syncPluginTitle() {
    if (workspace.route.view !== 'plugin') return;
    const title = U.$('view-title');
    if (!title) return;
    const p = catalog.plugins.find((x) => x.id === workspace.route.plugin.id);
    title.textContent = p ? p.title : '插件';
  }

  async function loadPlugins(accept) {
    let errors;
    try {
      errors = await directory.loadPlugins(accept);
    } catch { return false; }
    if (!errors) return false;
    workspace.reconcilePlugins(catalog.plugins);
    errors.forEach((p) => console.warn(`插件 ${p.id} 清单非法：${p.error}`));
    document.querySelectorAll('.sidebar .nav[data-plugin-id]').forEach((b) => b.remove());
    const spacer = document.querySelector('.sidebar .spacer');
    if (!spacer) return false;
    for (const p of catalog.plugins) {
      if (p.id === 'hello-world') continue; // 内置示例保留在插件页
      const btn = document.createElement('button');
      btn.className = 'nav';
      btn.dataset.view = 'plugin';
      btn.dataset.pluginId = p.id;
      btn.title = p.title;
      btn.setAttribute('aria-label', p.title);
      btn.innerHTML = PLUGIN_ICON + '<span>' + U.esc(p.title) + '</span>';
      btn.onclick = () => openPlugin(p.id);
      spacer.before(btn);
    }
    syncPluginNav();
    syncPluginTitle();
    return true;
  }

  /* ---------- 主题 ---------- */
  const THEME_CYCLE = { auto: ['light', '亮色'], light: ['dark', '暗色'], dark: ['auto', '自动'] };
  function applyTheme(t, persist = true) {
    document.documentElement.dataset.theme = t;
    const themeName = { auto: '跟随系统', light: '浅色', dark: '深色' }[t];
    U.$('theme-btn').title = '主题 · ' + themeName + '，切换至' + THEME_CYCLE[t][1];
    U.$('theme-btn').setAttribute('aria-label', U.$('theme-btn').title);
    document.querySelectorAll('#theme-seg button').forEach((b) =>
      b.classList.toggle('on', b.dataset.theme === t));
    if (persist) api.setSetting('theme', t).catch(() => {});
  }

  // 只切换外观，不重新加载页面、弹层和未保存的输入。
  function bindStyle(initial) {
    const root = document.documentElement;
    const toggle = U.$('style-switch');
    const choices = [...document.querySelectorAll('#style-seg button')];
    const names = { spectrum: '光谱', press: '铅印' };
    const next = () => root.dataset.style === 'press' ? 'spectrum' : 'press';
    function show(style) {
      root.dataset.style = style;
      toggle.querySelector('span').textContent = names[style];
      toggle.title = '视觉风格 · ' + names[style] + '，切换至' + names[next()];
      toggle.setAttribute('aria-label', toggle.title);
      for (const b of choices) {
        b.classList.toggle('on', b.dataset.look === style);
        b.setAttribute('aria-pressed', String(b.dataset.look === style));
      }
    }
    let saving = false;
    async function choose(style) {
      const previous = root.dataset.style;
      if (saving || previous === style) return;
      saving = true;
      show(style);
      try { await api.setSetting('ui.style', style); }
      catch { show(previous); }
      finally { saving = false; }
    }
    show(initial === 'spectrum' ? 'spectrum' : 'press');
    toggle.disabled = false;
    toggle.onclick = () => choose(next());
    for (const b of choices) b.onclick = () => choose(b.dataset.look);
  }

  /* ---------- 启动 ---------- */
  async function boot() {
    const [, savedProject] = await Promise.all([
      revisions.baseline(), api.getSetting('ui.current_project').catch(() => null),
    ]);
    if (startupProject === undefined) startupProject = savedProject || null;
    try {
      if (!await refreshCatalog()) revisions.invalidate();
    } catch {
      revisions.invalidate();
    }
    // 主题持久化
    const [saved, style] = await Promise.all(['theme', 'ui.style'].map(k => api.getSetting(k).catch(() => null)));
    bindStyle(style);
    applyTheme(saved || 'auto', false);

    // 全景事件流窗口恢复（C4；非法/缺失值回落默认 7）
    const savedDays = parseInt(await api.getSetting('pano_stream_days').catch(() => null), 10);
    pages.pano.setDays(savedDays);

    // 全景项目节奏模式恢复（三模式 flow|gantt|macro；非法/缺失值回落默认故事流）
    const savedPanoMode = await api.getSetting('pano_mode').catch(() => null);
    pages.pano.setMode(savedPanoMode);

    // 先初始化页面再开放导航。即使插件发现较慢，用户也能在此期间安全切页。
    Object.values(Views).forEach(v => v.init?.());
    bindDesktop();
    renderProjectSwitcher();
    renderShortcuts();
    U.$('proj-switch').onchange = (e) => workspace.route.view === 'project'
      ? openProject(e.target.value || null) : setCurrentProject(e.target.value || null);

    U.$('theme-btn').onclick = () => {
      const [next] = THEME_CYCLE[document.documentElement.dataset.theme] || THEME_CYCLE.auto;
      applyTheme(next);
    };
    document.querySelectorAll('#theme-seg button').forEach((b) => {
      b.onclick = () => applyTheme(b.dataset.theme);
    });
    U.$('refresh-btn').onclick = () => refreshCurrentView();
    document.querySelectorAll('.nav[data-view]').forEach((b) => {
      b.onclick = () => {
        const v = b.dataset.view;
        if (v === 'project') return openProject(null);
        if (v === 'decisions') return Views.decisions.show(PROJECT_VIEWS.includes(workspace.route.view) ? workspace.route.filter : null);
        return switchView(v);
      };
    });
    const pluginEntry = U.$('plugin-nav');
    if (pluginEntry) {
      pluginEntry.onclick = () => openPlugin(null);
    }

    // 插件发现（P2）：动态侧栏按钮在通用导航绑定之后追加（按钮自带 onclick，见 loadPlugins 注）
    await loadPlugins();
    // 托盘通知/菜单跳转：进入指定日视图
    window.__TAURI__.event.listen('navigate:day', async (e) => {
      if (!overlayOpen()) await openDay(e.payload);
      else U.toast('收到日程提醒，请先完成当前编辑');
    });

    if (!started && !await switchView('pano')) revisions.invalidate();
    startChangePolling();
    // 启动即取一次 revision 基线；失败走可见重试状态
    pollRevision();
  }

  document.addEventListener('DOMContentLoaded', boot);

  // 页面仅在注册时取得自己的写接口。跨页读取只暴露只读快照和失效判断。
  const readers = new Map(Object.entries(pages).map(([name, model]) => [name, Object.freeze({
    get data() { return model.data; },
    active: model.active,
    current: model.current,
  })]));
  const app = Object.freeze({
    registerView(name, create) {
      if (!readers.has(name) || Object.hasOwn(Views, name)) throw new Error('未知或重复注册的页面 ' + name);
      Views[name] = create(pages[name], app);
    },
    readPage: name => readers.get(name),
    get view() { return workspace.route.view; },
    get projectFilter() { return workspace.route.filter; },
    catalog, captureTarget, rememberTaskProject: workspace.rememberTaskProject,
    switchView, goBack, openDay, openProject, openReport, openBoard, openPlugin, openDecisions, openPool,
    refreshCurrentView, reloadPlugins: loadPlugins,
    renderView: runViewRender, refreshBoards, boardOf, boardColor, boardName, updateDecBadge,
    refreshProjects, projectOf, projectColor, projectName, isProjectHidden, visibleDecisions,
    setCurrentProject,
    pollRevision, startChangePolling,
    restoreDrafts, draftRevision: draftRevisionOf, commitDraft,
    // render 链路错误块：视图自己兜底 render 主链时复用同一块样式与清除口径
    renderViewError, clearViewError,
  });
  return app;
})();
