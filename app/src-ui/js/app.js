/* 应用骨架：全局状态 / 视图路由 / 主题 / 启动 */
window.App = (() => {
  const state = {
    view: 'pano',
    calYear: new Date().getFullYear(),
    calMonth: new Date().getMonth(),
    selected: U.todayStr(),
    decisionStatus: 'pending',
    decisionBoard: null,
    decisionSearch: '',
    decisionId: null,
    poolMode: 'time',
    poolBoard: null,
    poolSearch: '',
    reportType: 'week',   // week | month | quarter | year
    reportKey: null,
    boardId: null,        // 板块详情当前板块
    boards: [],           // 板块缓存（含归档）
    projectId: null,      // 项目视图下钻中的项目（null = 项目网格）
    currentProjectId: null, // 项目过滤（null = 全部），仅供 灵感池 / 待决定 / 看板 / 项目使用
    projects: [],         // 项目缓存（含归档）
    panoDays: 7,          // 全景事件流窗口（C4：7/30/90，持久化 pano_stream_days）
    panoMode: 'flow',     // 工作历程（故事流默认，持久化 pano_mode = flow | gantt | macro）
    pluginId: null,       // 插件宿主视图当前插件（P2 加载器；plugins 清单中的 id）
    plugins: [],          // 已发现插件缓存（list_plugins，清单非法的不进此列）
  };

  const TITLES = { pano: '全景', calendar: '日历', day: '日视图', pool: '灵感池', report: '报告', board: '看板', project: '项目', decisions: '待决定', settings: '设置' };
  // 项目过滤下拉仅在这些视图显示（calendar / day / report 本期不消费；pano 的悬而未决区块
  // 与时间条已消费过滤但下拉不在此显示，过滤生效时分别由行内小字 / 时间条图例标注）
  const PROJECT_VIEWS = ['pool', 'board', 'project', 'decisions'];

  async function refreshBoards() {
    state.boards = await api.listBoards(true);
    return state.boards;
  }
  const boardOf = (id) => state.boards.find((b) => b.id === id) || null;
  const boardColor = (id) => (boardOf(id) || {}).color || 'var(--t3)';
  // 注意：返回值已做 HTML 转义，仅供 innerHTML 场景使用（板块名可用户自定义，防注入）
  const boardName = (id) => U.esc((boardOf(id) || {}).name || (id ? '未知板块' : '未分板块'));

  async function refreshProjects() {
    state.projects = await api.listProjects(true);
    // 当前选中项目被归档/删除时回落到「全部」
    if (state.currentProjectId && !state.projects.some((p) => p.id === state.currentProjectId && !p.archived)) {
      await setCurrentProject(null, { rerender: false });
    }
    renderProjectSwitcher();
    renderShortcuts();
    return state.projects;
  }
  const projectOf = (id) => state.projects.find((p) => p.id === id) || null;
  const projectColor = (id) => (projectOf(id) || {}).color || 'var(--t3)';
  const projectName = (id) => U.esc((projectOf(id) || {}).name || (id ? '未知项目' : '无项目'));
  // 归档项目的条目默认隐藏（数据保留）；选中具体项目时不额外隐藏（过滤即只看该项目）
  const isProjectHidden = (pid) => !!pid && !!(projectOf(pid) || {}).archived;
  // 待决定项可见性约定（决定列表 / 侧栏红点 / 全景悬而未决共用这一份）：项目过滤交给
  // 后端同参取数，「全部」下的归档项目隐藏在此收口——防三处各自拼条件再次口径分裂
  const visibleDecisions = (list) =>
    (list || []).filter((d) => state.currentProjectId || !isProjectHidden(d.project_id));

  // 顶栏项目切换下拉：「全部」+ 未归档项目
  function renderProjectSwitcher() {
    const sel = U.$('proj-switch');
    if (!sel) return;
    const cur = state.currentProjectId || '';
    sel.innerHTML = `<option value="">全部项目</option>` + state.projects
      .filter((p) => !p.archived || cur === p.id)
      .map((p) => `<option value="${U.esc(p.id)}">${U.esc(p.name)}</option>`)
      .join('');
    sel.value = cur;
  }

  // 项目过滤提示条：三个消费视图头部各有一个静态容器（index.html，class + data-view
  // 寻址），显隐与内容统一在此维护——过滤生效且当前视图消费过滤时显示，「× 清除」= setCurrentProject(null)。
  // 项目名走 projectName（返回值已 HTML 转义，仅供 innerHTML）。
  function renderFilterBanner() {
    document.querySelectorAll('.filter-banner').forEach((el) => {
      const on = !!state.currentProjectId && el.dataset.view === state.view;
      el.style.display = on ? '' : 'none';
      if (!on) return;
      el.innerHTML = `<span>项目过滤：<b>${projectName(state.currentProjectId)}</b></span>
        <button class="fb-clear" title="清除项目过滤 · 恢复全部项目">× 清除</button>`;
      el.querySelector('.fb-clear').onclick = () => state.view === 'project' ? openProject(null) : setCurrentProject(null);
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

  function renderViewError(v, err) {
    const host = U.$('view-' + v);
    if (!host) return;
    clearViewError(v);
    const raw = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
    const box = document.createElement('div');
    box.className = 'view-error';
    // 错误消息来自 api.js（Rust 侧文案），按数据转义后拼接
    box.innerHTML = `<span class="ve-msg">加载失败：${U.esc(raw || '未知错误')}</span>
      <button class="ve-retry" title="重新加载本视图">重试</button>`;
    // 同一主链再跑一次：失败仍落到 renderViewError（重画错误块），不会回调自身 → 无递归
    box.querySelector('.ve-retry').onclick = () => runViewRender(v);
    (host.querySelector('.page') || host).prepend(box);
  }

  async function runViewRender(v) {
    clearViewError(v);
    try {
      await Views[v].render();
      restoreDrafts(v);
    } catch (err) {
      console.error(`视图 ${v} 渲染失败`, err);
      renderViewError(v, err);
    }
  }

  // 切换项目先更新界面。设置按操作顺序写入，慢写不能阻塞导航或覆盖下一次切换。
  let projectWrite = Promise.resolve();
  function persistProject() {
    const value = state.currentProjectId || '';
    projectWrite = projectWrite.then(() => api.setSetting('ui.current_project', value)).catch(() => {});
  }
  async function setCurrentProject(id, opts = {}) {
    const { persist = true, rerender = true } = opts;
    const changed = state.currentProjectId !== (id || null);
    state.currentProjectId = id || null;
    if (changed) Views.decisions?.invalidateProject?.();
    renderProjectSwitcher();
    renderFilterBanner();
    if (presented && state.view === presented.view && rerender) presented.currentProjectId = state.currentProjectId;
    if (persist) persistProject();
    if (rerender && PROJECT_VIEWS.includes(state.view)) {
      if (state.view === 'project' && state.projectId && state.projectId !== state.currentProjectId) {
        state.projectId = state.currentProjectId; // 下钻页跟随全局切换
      }
      await runViewRender(state.view); // 与 switchView 同一主链兜底（失败渲染错误块而非抛给调用方）
    }
    updateDecBadge(); // 过滤口径跟随项目切换（红点与待决定列表同口径）
  }


  // Per-view history excludes editor contents. Restore the exact project, filter and scroll offset.
  const trail = [];
  const routeFields = ['view', 'calYear', 'calMonth', 'selected', 'poolMode', 'poolBoard',
    'poolSearch', 'decisionStatus', 'decisionBoard', 'decisionSearch', 'decisionId',
    'reportType', 'reportKey', 'boardId', 'projectId', 'currentProjectId', 'pluginId'];
  const scroller = () => document.querySelector('body > .main > .content');
  let presented = null;
  let navigation = 0;
  const overlayOpen = () => !!document.querySelector('.capture-overlay, .task-shade, .find-overlay, .dlg-overlay, dialog[open]');
  const snapshot = () => Object.fromEntries(routeFields.map(k => [k, state[k]]));
  function remember() {
    if (!presented) return;
    // Callers may set destination fields before switching. Keep the previous page's own context.
    const route = { ...presented };
    const own = { calendar:['calYear','calMonth'], day:['selected'], report:['reportType','reportKey'],
      decisions:['decisionStatus','decisionBoard','decisionSearch','decisionId'],
      pool:['poolMode','poolBoard','poolSearch'], board:['boardId'] }[state.view] || [];
    for (const k of own) route[k] = state[k];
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
  async function goBack(fallback) {
    if (overlayOpen()) return;
    const prev = trail.pop();
    if (!prev) return fallback ? switchView(fallback) : undefined;
    const { route } = prev;
    if (route.currentProjectId && (!projectOf(route.currentProjectId) || isProjectHidden(route.currentProjectId))) route.currentProjectId = null;
    if (route.projectId && !projectOf(route.projectId)) route.projectId = null;
    const changeFilter = route.currentProjectId !== state.currentProjectId;
    const { view, ...fields } = route;
    Object.assign(state, fields);
    if (changeFilter) {
      renderProjectSwitcher();
      Views.decisions?.invalidateProject?.();
      persistProject();
    }
    await switchView(view, {restore:prev});
  }
  async function openProject(id) {
    if (window.TaskPanel?.isOpen() && !window.TaskPanel.close()) return;
    if (id && !projectOf(id)) { U.toast('项目已不存在，请刷新'); return; }
    if (state.view !== 'project' || state.projectId !== id) remember();
    state.projectId = id || null;
    await setCurrentProject(isProjectHidden(id) ? null : id, {rerender:false});
    return switchView('project', {replace:true});
  }
  function openDay(date) {
    if (window.TaskPanel?.isOpen() && !window.TaskPanel.close()) return;
    const d = U.parseDate(date);
    if (state.view!=='day') remember();
    state.selected = date;
    state.calYear = d.getFullYear();
    state.calMonth = d.getMonth();
    return switchView('day', {replace:true});
  }
  function renderShortcuts() {
    const box = U.$('project-shortcuts');
    if (!box) return;
    const items = state.projects.filter(p => !p.archived).slice(0, 4);
    const active = state.view === 'project' && state.projectId;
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
  function openCapture() {
    const projectId = state.view === 'project' ? state.projectId :
      PROJECT_VIEWS.includes(state.view) ? state.currentProjectId : state.view === 'pano' ? state.lastTaskProject : null;
    window.Capture.open({
      date:state.view === 'day' ? state.selected : U.todayStr(),
      projectId: projectId && projectOf(projectId) && !isProjectHidden(projectId) ? projectId : null,
      boardId: state.view === 'board' ? state.boardId : state.view === 'decisions' ? state.decisionBoard : state.view === 'pool' ? state.poolBoard : null
    });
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

  async function switchView(v, {restore=null, replace=false}={}) {
    if (!Views[v]) return;
    if (window.TaskPanel?.isOpen() && !window.TaskPanel.close()) return;
    if (!restore && !replace && v !== state.view) remember();
    const seq = ++navigation;
    state.view = v;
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
        ? ((state.plugins.find((p) => p.id === state.pluginId) || {}).title || '插件')
        : (TITLES[v] || v);
    U.$('view-sub').textContent =
      v === 'calendar' ? `${state.calYear} 年 ${state.calMonth + 1} 月` : '';
    // 9 个视图共用一个 .content 滚动容器（index.html:49，class 非 id）：切视图复位到顶部，
    // 否则从长视图切走会落在新视图的中段/底部
    document.querySelector('.content').scrollTop = 0;
    const sw = U.$('proj-switch');
    if (sw) sw.style.display = PROJECT_VIEWS.includes(v) ? '' : 'none';
    renderFilterBanner();
    // render 主链兜底：失败不再抛给调用方（避免 unhandled rejection），改在视图内渲染持久错误块
    presented = snapshot();
    if (Views[v] && Views[v].render) await runViewRender(v);
    if (seq !== navigation) return;
    presented = snapshot();
    if (restore) {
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
  }

  let badgeRevision = 0;
  async function updateDecBadge() {
    const seq = ++badgeRevision;
    try {
      // 角标与点击入口后的项目范围相同。全景、日历等全局页面不带上次的项目筛选。
      const filter = PROJECT_VIEWS.includes(state.view) ? state.currentProjectId : null;
      const decisions = await api.listDecisions('pending', filter);
      if (seq !== badgeRevision) return;
      const pend = decisions.filter(d => !isProjectHidden(d.project_id));
      const n = pend.length;
      const badge = U.$('dec-badge');
      badge.style.display = n ? '' : 'none';
      badge.textContent = n;
    } catch {
      if (seq === badgeRevision) U.$('dec-badge').style.display = 'none';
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
  // 草稿归属：settings/board/pool 交中央；day/report 已有按日期/周期草稿，中央不碰；无 id 控件由视图自管。
  const DRAFT_VIEWS = new Set(['settings', 'board', 'pool']);
  const drafts = new Map();
  let draftRevision = 0;

  function draftScope(view) {
    if (view === 'board') return `${state.boardId || ''}|${state.currentProjectId || ''}`;
    if (view === 'pool') return state.currentProjectId || '';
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
    const view = state.view;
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
    const key = draftKey(state.view, el);
    return (key && drafts.get(key) && drafts.get(key).rev) || 0;
  }

  function clearDrafts(view, id, scope) {
    for (const [key,d] of drafts) if (d.view === view && d.id === id && (scope === undefined || d.scope === scope)) drafts.delete(key);
  }

  function commitDraft(el, rev) {
    if (!el || !rev) return;
    const key = (el.dataset && el.dataset.draftKeyResolved) || draftKey(state.view, el);
    const d = key && drafts.get(key);
    if (!d || d.rev !== rev) return; // 期间已有新输入：保留新修订
    drafts.delete(key);
    if (el.dataset) {
      el.dataset.dirty = '';
      if (Number(el.dataset.draftRev) === rev) delete el.dataset.draftRev;
    }
  }

  async function refreshCurrentView() {
    if (!Views[state.view] || !Views[state.view].render) return true; // 无视图可刷，允许消费 revision
    if (refreshing) {
      refreshPending = true; // 合并到当前刷新结束后的补刷；busy 调用不得消费 revision
      return false;
    }
    refreshing = true;
    const view = state.view;
    try {
      await refreshBoards().catch(() => {});
      await refreshProjects().catch(() => {});
      if (state.view !== view) return false; // 期间已切视图：交给下一次刷新
      renderFilterBanner();
      await runViewRender(view); // runViewRender 内 render 后回填中央草稿最新修订
      if (view === state.view) presented = snapshot();
      window.TaskPanel?.refresh();
      updateDecBadge();
      return true;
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
  let revisionBusy = false;
  let revisionError = false;
  let lastRevision = null;

  function setSyncStatus(text) {
    const el = U.$('sync-status');
    if (!el) return;
    el.style.display = text ? '' : 'none';
    el.textContent = text || '';
    el.onclick = text ? () => { revisionError = false; setSyncStatus(''); pollRevision(); } : null;
  }

  async function pollRevision() {
    if (document.hidden || revisionBusy || revisionError) return;
    revisionBusy = true;
    try {
      const rev = await api.getChangeRevision();
      if (lastRevision !== null && rev !== lastRevision) {
        const applied = await refreshCurrentView();
        if (!applied) return; // 实际未刷新：本 revision 未消费，下一轮重试/补刷
      }
      lastRevision = rev;
      setSyncStatus('');
    } catch {
      // 失败只呈现一次可重试状态；避免每 2s 用 toast 刷屏
      revisionError = true;
      setSyncStatus('同步失败 · 重试');
    } finally {
      revisionBusy = false;
    }
  }

  function startChangePolling() {
    if (revisionTimer) return;
    revisionTimer = setInterval(() => { pollRevision(); }, 2000);
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) { revisionError = false; pollRevision(); }
    });
    if (window.__TAURI__ && window.__TAURI__.event && window.__TAURI__.event.listen) {
      window.__TAURI__.event.listen('workbench:changed', () => { revisionError = false; pollRevision(); });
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
    const active = state.pluginId || null;
    document.querySelectorAll('.nav[data-view="plugin"]').forEach((b) => {
      const id = b.dataset.pluginId || null;
      const on = state.view === 'plugin' && id === active;
      b.classList.toggle('on', on);
      b.setAttribute('aria-current', on ? 'page' : 'false');
    });
  }

  function syncPluginTitle() {
    if (state.view !== 'plugin') return;
    const title = U.$('view-title');
    if (!title) return;
    const p = state.plugins.find((x) => x.id === state.pluginId);
    title.textContent = p ? p.title : '插件';
  }

  async function loadPlugins() {
    let list = [];
    try {
      list = await api.listPlugins();
    } catch { return false; } // toast 已在 api 层；插件加载失败不影响主界面启动
    state.plugins = list.filter((p) => !p.error);
    if (state.pluginId && !state.plugins.some((p) => p.id === state.pluginId)) {
      state.pluginId = null; // 重载后原选中插件消失：回到通用“未选择”页
    }
    list.filter((p) => p.error).forEach((p) => console.warn(`插件 ${p.id} 清单非法：${p.error}`));
    document.querySelectorAll('.sidebar .nav[data-plugin-id]').forEach((b) => b.remove());
    const spacer = document.querySelector('.sidebar .spacer');
    if (!spacer) return false;
    for (const p of state.plugins) {
      if (p.id === 'hello-world') continue; // 内置示例保留在插件页
      const btn = document.createElement('button');
      btn.className = 'nav';
      btn.dataset.view = 'plugin';
      btn.dataset.pluginId = p.id;
      btn.title = p.title;
      btn.setAttribute('aria-label', p.title);
      btn.innerHTML = PLUGIN_ICON + '<span>' + U.esc(p.title) + '</span>';
      btn.onclick = () => {
        state.pluginId = p.id;
        switchView('plugin');
      };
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
    bindDesktop();
    await refreshBoards();
    // 主题持久化
    const [saved, style] = await Promise.all(['theme', 'ui.style'].map(k => api.getSetting(k).catch(() => null)));
    bindStyle(style);
    applyTheme(saved || 'auto', false);

    // 项目缓存 + 全局项目过滤恢复（归档/已删除的项目回落到「全部」）
    await refreshProjects().catch(() => {});
    const savedProj = await api.getSetting('ui.current_project').catch(() => null);
    if (savedProj && state.projects.some((p) => p.id === savedProj && !p.archived)) {
      state.currentProjectId = savedProj;
    }
    renderProjectSwitcher();
    U.$('proj-switch').onchange = (e) => state.view === 'project'
      ? openProject(e.target.value || null) : setCurrentProject(e.target.value || null);

    // 全景事件流窗口恢复（C4；非法/缺失值回落默认 7）
    const savedDays = parseInt(await api.getSetting('pano_stream_days').catch(() => null), 10);
    if ([7, 30, 90].includes(savedDays)) state.panoDays = savedDays;

    // 全景项目节奏模式恢复（三模式 flow|gantt|macro；非法/缺失值回落默认故事流）
    const savedPanoMode = await api.getSetting('pano_mode').catch(() => null);
    if (savedPanoMode === 'flow' || savedPanoMode === 'gantt' || savedPanoMode === 'macro') state.panoMode = savedPanoMode;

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
        if (v === 'decisions') return Views.decisions.show(PROJECT_VIEWS.includes(state.view) ? state.currentProjectId : null);
        return switchView(v);
      };
    });
    const pluginEntry = U.$('plugin-nav');
    if (pluginEntry) {
      pluginEntry.onclick = () => {
        state.pluginId = null; // 通用插件页：不隐式选择首个插件
        switchView('plugin');
      };
    }

    // 插件发现（P2）：动态侧栏按钮在通用导航绑定之后追加（按钮自带 onclick，见 loadPlugins 注）
    await loadPlugins();
    // 托盘通知/菜单跳转：进入指定日视图
    window.__TAURI__.event.listen('navigate:day', async (e) => {
      if (!overlayOpen()) await openDay(e.payload);
      else U.toast('收到日程提醒，请先完成当前编辑');
    });

    Object.values(Views).forEach((v) => v.init && v.init());
    await switchView('pano');
    startChangePolling();
    // 启动即取一次 revision 基线；失败走可见重试状态
    pollRevision();
  }

  document.addEventListener('DOMContentLoaded', boot);

  return { state, switchView, goBack, openDay, openProject, clearDrafts, refreshCurrentView, reloadPlugins: loadPlugins,
    refreshBoards, boardOf, boardColor, boardName, updateDecBadge,
    refreshProjects, projectOf, projectColor, projectName, isProjectHidden, visibleDecisions,
    setCurrentProject, renderProjectSwitcher,
    pollRevision, startChangePolling,
    restoreDrafts, draftRevision: draftRevisionOf, commitDraft,
    // render 链路错误块：视图自己兜底 render 主链时复用同一块样式与清除口径
    renderViewError, clearViewError };
})();
