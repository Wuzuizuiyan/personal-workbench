/* 应用外壳负责导航、持久化和 DOM。页面数据与异步请求由独立模型管理。 */
window.App = (() => {
  const workspace = window.createWorkspace({ today: U.todayStr(), parseDate: U.parseDate });
  const { pages } = workspace;
  const directory = window.createCatalog(api);
  const catalog = directory.data;

  const TITLES = { pano: '全景', calendar: '日历', day: '日视图', pool: '灵感池', report: '报告', board: '看板', project: '项目', decisions: '待决定', settings: '设置' };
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

  function startChangePolling() {
    if (revisionTimer) return;
    revisionTimer = setInterval(() => { pollRevision(); }, 2000);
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
