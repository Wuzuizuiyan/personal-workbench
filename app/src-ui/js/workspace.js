/* 页面只拿到自己的模型。导航由外壳提交，历史记录只保存不可变的路由快照。 */
window.createWorkspace = function createWorkspace({ today, parseDate }) {
  const freeze = Object.freeze;
  const date = parseDate(today);
  const decisions = (id = null, board = null) => freeze({ id, board, status: 'pending', search: '' });
  let route = freeze({
    view: 'pano', filter: null,
    calendar: freeze({ year: date.getFullYear(), month: date.getMonth() }),
    day: freeze({ date: today }),
    report: freeze({ type: 'week', key: null }),
    board: freeze({ id: null }),
    project: freeze({ id: null }),
    plugin: freeze({ id: null }),
    decisions: decisions(),
    pool: freeze({ mode: 'time', board: null, search: '', scope: 'notes' }),
  });
  // 全景偏好与最近使用的项目应跨页面保留，后退不回滚它们。
  let pano = freeze({ days: 7, mode: 'flow' });
  // 搜索框不随列表重建。每个项目保留最后输入的原文，返回历史页也不复活旧草稿。
  const poolQueries = new Map();
  let recentProject = null;
  let visit = 0;
  let filterVersion = 0;

  function update(name, values) {
    route = freeze({ ...route, [name]: freeze({ ...route[name], ...values }) });
  }

  // A → B → A 也会让第一次 A 的操作失效。guard 保护本次访问内的后续操作，
  // begin 另要求它仍是最新请求。每类页面内的局部请求可单独创建一个通道。
  function guard(scoped = false) {
    const entry = visit, filter = filterVersion;
    return () => entry === visit && (!scoped || filter === filterVersion);
  }

  function requests(scoped) {
    let revision = 0;
    function current() {
      const sequence = revision, sameVisit = guard(scoped);
      return () => sequence === revision && sameVisit();
    }
    function invalidate() { ++revision; }
    function begin() {
      invalidate();
      return current();
    }
    return freeze({ begin, current, invalidate });
  }

  function page(name, actions = {}, scoped = false) {
    return freeze({
      get data() { return name === 'pano' ? pano : route[name]; },
      get filter() { return route.filter; },
      active: () => route.view === name,
      guard: () => guard(scoped),
      requests: () => requests(scoped),
      ...requests(scoped),
      ...actions,
    });
  }

  const pages = freeze({
    calendar: page('calendar', {
      show(year, month) { update('calendar', { year, month }); },
    }),
    day: page('day'),
    report: page('report', {
      show(type, key) { update('report', { type, key }); },
    }),
    board: page('board', {
      select(id) { update('board', { id }); },
    }, true),
    project: page('project', {
      clearMissing(id) {
        if (route.project.id === id) update('project', { id: null });
      },
    }),
    plugin: page('plugin'),
    team: page('team'),
    settings: page('settings'),
    pool: page('pool', {
      setMode(mode) { update('pool', { mode }); },
      setScope(scope) { update('pool', { scope }); },
      filterBoard(board) { update('pool', { board }); },
      search(search) {
        if (search) poolQueries.set(route.filter, search);
        else poolQueries.delete(route.filter);
        update('pool', { search });
      },
    }, true),
    decisions: page('decisions', {
      reset() { update('decisions', decisions()); },
      select(id) { update('decisions', { id }); },
      filterStatus(status) { update('decisions', { status, id: null }); },
      filterBoard(board) { update('decisions', { board, id: null }); },
      search(search) {
        const changed = route.decisions.search.trim() !== search.trim();
        const next = changed ? { status: search.trim() ? 'all' : 'pending', id: null } : {};
        update('decisions', { ...next, search });
      },
    }, true),
    pano: page('pano', {
      setDays(days) {
        if ([7, 30, 90].includes(days)) pano = freeze({ ...pano, days });
      },
      setMode(mode) {
        if (['flow', 'gantt', 'macro'].includes(mode)) pano = freeze({ ...pano, mode });
      },
    }),
  });

  function publish(next) {
    if (next.view === 'pool') {
      next.pool = freeze({ ...next.pool, search: poolQueries.get(next.filter) || '' });
    }
    if (next.filter !== route.filter) ++filterVersion;
    route = freeze(next);
  }

  function setFilter(filter, followDetail = false) {
    const project = followDetail && route.view === 'project' && route.project.id
      ? freeze({ id: filter }) : route.project;
    publish({ ...route, filter, project });
  }

  // 进入页面前构造完整目的地。普通侧栏切换沿用各页已有选择。
  function enter(view, target) {
    if (!Object.hasOwn(pages, view)) throw new Error('未知页面 ' + view);
    const next = { ...route, view };
    if (target) {
      if (Object.hasOwn(target, 'filter')) next.filter = target.filter;
      switch (view) {
        case 'day': {
          const day = parseDate(target.date);
          next.day = freeze({ date: target.date });
          next.calendar = freeze({ year: day.getFullYear(), month: day.getMonth() });
          break;
        }
        case 'project':
        case 'board':
        case 'plugin':
          next[view] = freeze({ id: target.id });
          break;
        case 'report':
          next.report = freeze({ type: target.type, key: target.key });
          break;
        case 'decisions':
          next.decisions = decisions(target.id, target.board);
          break;
        case 'pool':
          poolQueries.delete(next.filter);
          next.pool = freeze({ ...route.pool, scope: 'notes', board: target.board });
          break;
      }
    }
    ++visit;
    publish(next);
  }

  function restore(saved, catalog) {
    const next = { ...saved };
    if (next.filter && !catalog.projects.some(p => p.id === next.filter && !p.archived)) next.filter = null;
    if (next.project.id && !catalog.projects.some(p => p.id === next.project.id)) next.project = freeze({ id: null });
    if (next.plugin.id && !catalog.plugins.some(p => p.id === next.plugin.id)) next.plugin = freeze({ id: null });
    ++visit;
    publish(next);
  }

  function reconcilePlugins(plugins) {
    if (route.plugin.id && !plugins.some(p => p.id === route.plugin.id)) {
      update('plugin', { id: null });
      pages.plugin.invalidate();
    }
  }

  function captureTarget(today, { resume = false } = {}) {
    const { view, filter } = route;
    const projectId = view === 'project' ? route.project.id || (resume ? null : filter)
      : ['pool', 'decisions', 'board'].includes(view) ? filter
      : view === 'pano' && resume ? recentProject : null;
    const boardId = view === 'board' ? route.board.id
      : view === 'decisions' ? route.decisions.board : view === 'pool' ? route.pool.board : null;
    return { date: view === 'day' ? route.day.date : today, projectId, boardId };
  }

  return freeze({
    get route() { return route; },
    pages, enter, restore, setFilter, guard, reconcilePlugins, captureTarget,
    rememberTaskProject(id) { recentProject = id; },
  });
};
