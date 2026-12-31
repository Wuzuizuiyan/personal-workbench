#!/usr/bin/env node
/* 收尾批前端行为测试（零外部依赖）：内置极简 DOM + node:vm 加载真实视图脚本。
   重点覆盖（不靠源码字符串断言，直接调用真实 render / 事件处理器）：
   - 报告反序响应 / 错期写入防护、追加与导出绑定成功呈现周期、草稿跨周期恢复
   - 来自后端的 truncated 旗标（含「items 长度 200 也不猜截断」反例）
   - 日历首屏独立计数（不读全量 backlog）、抽屉 aria-expanded / 每次打开展开
   - 日视图已完成预览 3 条、剩余条数、展开记忆；IME 合成 Enter 不提交
   - 插件空态「无可用 / 未选择」区分与打开目录按钮
   - 设置页板块未完成数走后端统计命令
   - 宏观默认隐藏归档板块、开关仅本次运行、统计同集合
   - 待决定来源固定枚举中文标签（unknown 不从文本猜）
   - api.js 新契约命令名与参数、NewDecision snake_case 字段透传
   运行：node app/scripts/closeout-ui-test.mjs */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SRC = path.join(ROOT, 'src-ui');
const loadCode = (rel) => fs.readFileSync(path.join(SRC, rel), 'utf8');

/* ---------------- 极简 DOM ---------------- */
class El {
  constructor(tag = 'div', id = '') {
    this.tagName = String(tag).toUpperCase();
    this.id = id;
    this.children = [];
    this.parentElement = null;
    this.style = {
      display: '',
      cssText: '',
      setProperty(k, v) { this[k] = v; },
      removeProperty(k) { delete this[k]; },
    };
    this.dataset = {};
    this.value = '';
    this.options = [];
    this.checked = false;
    this.draggable = false;
    this.srcdoc = '';
    this.scrollHeight = 0;
    this.clientHeight = 0;
    this._innerHTML = '';
    this._textContent = '';
    this._attrs = {};
    this._events = new Map();
    this._qCache = new Map();
    this._queryAll = new Map();
    this._classSet = new Set();
    this._className = '';
    const self = this;
    this.classList = {
      add(...names) { names.forEach((n) => self._classSet.add(n)); self._sync(); },
      remove(...names) { names.forEach((n) => self._classSet.delete(n)); self._sync(); },
      contains(n) { return self._classSet.has(n); },
      toggle(n, force) {
        const on = force === undefined ? !self._classSet.has(n) : !!force;
        if (on) self._classSet.add(n); else self._classSet.delete(n);
        self._sync();
        return on;
      },
    };
  }
  get childElementCount() { return this.children.length; }
  after(child) {
    const parent = this.parentElement;
    if (!parent) return;
    parent.insertBefore(child, parent.children[parent.children.indexOf(this) + 1]);
  }
  _sync() { this._className = [...this._classSet].join(' '); }
  get className() { return this._className; }
  set className(v) {
    this._className = String(v || '');
    this._classSet = new Set(this._className.split(/\s+/).filter(Boolean));
  }
  get innerHTML() { return this._innerHTML; }
  set innerHTML(v) {
    this._innerHTML = String(v ?? '');
    this.children = [];
    this._textContent = '';
    this._qCache.clear();
    // 极简 DOM 不解析 HTML；把内联 <button> 生成占位子元素，够到既有代码
    // 「innerHTML 写按钮 → children 取用」的路径（如待决定内联操作区）。
    const n = (this._innerHTML.match(/<button\b/g) || []).length;
    for (let i = 0; i < n; i++) this.children.push(new El('button'));
  }
  get textContent() { return this._textContent || this._innerHTML; }
  set textContent(v) {
    this._textContent = String(v ?? '');
    this._innerHTML = '';
    this.children = [];
    this._qCache.clear();
  }
  appendChild(child) {
    if (!child || typeof child !== 'object') return child;
    child.parentElement = this;
    this.children.push(child);
    return child;
  }
  append(...kids) { kids.forEach((k) => this.appendChild(k)); }
  replaceChildren(...kids) {
    this.innerHTML = '';
    this.append(...kids);
  }
  prepend(child) {
    child.parentElement = this;
    this.children.unshift(child);
    return child;
  }
  insertBefore(child, ref) {
    child.parentElement = this;
    const i = ref ? this.children.indexOf(ref) : -1;
    if (i < 0) this.children.push(child); else this.children.splice(i, 0, child);
    return child;
  }
  before(child) {
    const p = this.parentElement;
    if (!p) return child;
    const i = p.children.indexOf(this);
    child.parentElement = p;
    p.children.splice(i < 0 ? p.children.length : i, 0, child);
    return child;
  }
  insertAdjacentElement(_pos, child) {
    child.parentElement = this.parentElement || this;
    const list = (this.parentElement || this).children;
    list.push(child);
    return child;
  }
  insertAdjacentHTML(_pos, html) {
    this._innerHTML += String(html ?? '');
  }
  remove() {
    const p = this.parentElement;
    if (!p) return;
    const i = p.children.indexOf(this);
    if (i >= 0) p.children.splice(i, 1);
    this.parentElement = null;
  }
  querySelector(sel) {
    if (!this._qCache.has(sel)) {
      const e = new El('div');
      e.parentElement = this;
      this._qCache.set(sel, e);
      // 极简 DOM 不解析选择器；把占位节点挂到 children，测试可从真实宿主向下遍历。
      this.children.push(e);
    }
    return this._qCache.get(sel);
  }
  querySelectorAll(sel) {
    if (this._queryAll.has(sel)) return this._queryAll.get(sel);
    // 不解析选择器；给固定 2 个占位元素，覆盖既有代码「取操作按钮数组后逐个绑定」的写法。
    if (!this._qAllFallback) this._qAllFallback = new Map();
    if (!this._qAllFallback.has(sel)) {
      this._qAllFallback.set(sel, [new El('button'), new El('button')]);
    }
    return this._qAllFallback.get(sel);
  }
  closest(sel) {
    if (!this._closestCache) this._closestCache = new Map();
    if (!this._closestCache.has(sel)) this._closestCache.set(sel, new El('div'));
    return this._closestCache.get(sel);
  }
  addEventListener(type, fn) {
    if (!this._events.has(type)) this._events.set(type, []);
    this._events.get(type).push(fn);
  }
  emit(type, event) {
    (this._events.get(type) || []).forEach((fn) => fn(event || {}));
  }
  setAttribute(k, v) { this._attrs[k] = String(v); }
  getAttribute(k) { return this._attrs[k] ?? null; }
  focus() {}
  contains(el) { return !!el && (el === this || this.children.some(c => c.contains(el))); }
  scrollIntoView() {}
  getBoundingClientRect() { return { top: 0, height: 0, left: 0, width: 0 }; }
}

function makeDoc() {
  const body = new El('body');
  const byId = new Map();
  const doc = {
    body,
    documentElement: new El('html'),
    _byId: byId,
    _nullIds: new Set(),
    _queryAll: new Map(),
    _listeners: new Map(),
    addEventListener(type, fn) {
      if (!doc._listeners.has(type)) doc._listeners.set(type, []);
      doc._listeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      doc._listeners.set(type, (doc._listeners.get(type) || []).filter(item => item !== fn));
    },
    emit(type, event) { (doc._listeners.get(type) || []).forEach((fn) => fn(event || {})); },
    createElement(tag) { return new El(tag); },
    getElementById(id) {
      if (doc._nullIds.has(id)) return null;
      if (!byId.has(id)) {
        const e = new El('div', id);
        e.parentElement = body;
        byId.set(id, e);
      }
      return byId.get(id);
    },
    querySelector(sel) {
      if (doc._queryAll.has(sel)) {
        const list = doc._queryAll.get(sel);
        return list[0] || null;
      }
      return null;
    },
    querySelectorAll(sel) {
      if (doc._queryAll.has(sel)) return doc._queryAll.get(sel);
      return [];
    },
  };
  return doc;
}

function makeStorage() {
  const map = new Map();
  return {
    getItem(k) { return map.has(k) ? map.get(k) : null; },
    setItem(k, v) { map.set(k, String(v)); },
    removeItem(k) { map.delete(k); },
    clear() { map.clear(); },
    _map: map,
  };
}

function makeElWithClass(cls, dataset = {}) {
  const e = new El('button');
  e.className = cls;
  e.dataset = { ...dataset };
  return e;
}

function collect(el, out = []) {
  if (!el) return out;
  out.push(el);
  (el.children || []).forEach((c) => collect(c, out));
  return out;
}

function findById(el, id) {
  if (el && el._byId) return el._byId.get(id) || null;
  return collect(el).find((e) => e.id === id) || null;
}

function makeFakeTimers() {
  let seq = 0;
  const items = [];
  return {
    items,
    setTimeout(fn, ms) { const id = ++seq; items.push({ id, fn, ms }); return id; },
    clearTimeout(id) { const i = items.findIndex((x) => x.id === id); if (i >= 0) items.splice(i, 1); },
    run(id) { const i = items.findIndex((x) => x.id === id); if (i < 0) return false; const [t] = items.splice(i, 1); t.fn(); return true; },
    latest(ms) { return [...items].reverse().find((x) => x.ms === ms) || null; },
  };
}

function findClass(el, cls) {
  return collect(el).find((e) => (e.className || '').split(/\s+/).includes(cls)) || null;
}

const textOf = (el) => collect(el).map((e) => e.textContent || '').join(' ');

/* ---------------- vm 环境 ---------------- */
function makeEnv(AppState = {}, options = {}) {
  const doc = makeDoc();
  const localStorage = makeStorage();
  const win = { document: doc, localStorage, addEventListener() {} };
  const ctx = vm.createContext({
    window: win,
    document: doc,
    localStorage,
    console,
    setTimeout: options.setTimeout || setTimeout,
    clearTimeout: options.clearTimeout || clearTimeout,
    setInterval,
    clearInterval,
    Date,
    Math,
    JSON,
    Map,
    Set,
    Promise,
    Object,
    Array,
    String,
    Number,
    Boolean,
    RegExp,
    Error,
  });
  const run = (rel) => vm.runInContext(loadCode(rel), ctx, { filename: rel });
  run('js/util.js');
  run('js/icons.js');
  ctx.ICO = win.ICO;
  ctx.U = win.U;
  ctx.Views = win.Views;
  ctx.WorkbenchSync = win.WorkbenchSync = { init() {}, show() {}, hide() {} };
  ctx.toasts = [];
  const nativeToast = ctx.U.toast;
  ctx.U.toast = (msg, opts) => ctx.toasts.push({ msg, opts });
  const names = new Map();
  const projectNames = new Map();
  run('js/workspace.js');
  run('js/catalog.js');
  const workspace = win.createWorkspace({ today: '2026-10-21', parseDate: win.U.parseDate });
  // The real host and the unit harness must use the same page models.
  win.createWorkspace = () => workspace;
  workspace.enter(AppState.view || 'pano', AppState.projectId ? { id: AppState.projectId } : null);
  const App = {
    registerView(name, create) { ctx.Views[name] = create(workspace.pages[name], App); },
    catalog: { boards: [], projects: [], plugins: [] },
    get view() { return workspace.route.view; },
    get projectFilter() { return workspace.route.filter; },
    switchView: v => workspace.enter(v),
    openDay: date => workspace.enter('day', { date }),
    openPlugin: id => workspace.enter('plugin', { id }),
    openProject: id => workspace.enter('project', { id }),
    openReport: (type, key) => workspace.enter('report', { type, key }),
    setCurrentProject: id => workspace.setFilter(id),
    renderView: (v) => ctx.Views[v].render(),
    refreshCurrentView: () => ctx.Views[workspace.route.view].render(),
    refreshBoards: async () => App.catalog.boards,
    boardOf: (id) => App.catalog.boards.find((b) => b.id === id) || null,
    boardColor: (id) => (App.catalog.boards.find((b) => b.id === id) || {}).color || '#888888',
    boardName: (id) => names.get(id) || '未分板块',
    projectColor: (id) => (App.catalog.projects.find((p) => p.id === id) || {}).color || '#999999',
    projectName: (id) => projectNames.get(id) || '未分项目',
    isProjectHidden: (id) => {
      const p = App.catalog.projects.find((x) => x.id === id);
      return !!(p && p.archived);
    },
    visibleDecisions: (ds) => ds,
    updateDecBadge() {},
    _setBoardName(id, name) { names.set(id, name); },
    _setProjectName(id, name) { projectNames.set(id, name); },
  };
  const api = {
    getWorkFocus: async date => ({ date, scheduled:[], deadlines:[], doing:[], recent_done:null }),
    getSetting: async () => null,
    setSetting: async () => {},
  };
  const Dialog = {
    form: async () => null,
    confirm: async () => false,
    prompt: async () => null,
  };
  ctx.App = App;
  ctx.api = api;
  ctx.Dialog = Dialog;
  win.App = App;
  win.api = api;
  win.Dialog = Dialog;
  return { ctx, doc, win, workspace, App, api, Dialog, run, localStorage, U: ctx.U, Views: ctx.Views, toasts: ctx.toasts, nativeToast };
}

/* ---------------- 测试运行器 ---------------- */
const results = [];
async function test(name, fn) {
  try {
    await fn();
    results.push({ ok: true, name });
    console.log('ok - ' + name);
  } catch (err) {
    results.push({ ok: false, name, err });
    console.error('FAIL - ' + name);
    console.error(err && err.stack ? err.stack : err);
  }
}
const sleep = (ms = 5) => new Promise((r) => setTimeout(r, ms));

/* ---------------- 1. util / api 契约 ---------------- */
await test('U.isImeComposing 识别 isComposing 与 keyCode 229', async () => {
  const { U } = makeEnv();
  assert.equal(U.isImeComposing({ key: 'Enter', isComposing: true }), true);
  assert.equal(U.isImeComposing({ key: 'Enter', keyCode: 229 }), true);
  assert.equal(U.isImeComposing({ key: 'Enter', isComposing: false, keyCode: 13 }), false);
  assert.equal(U.isImeComposing(null), false);
});

await test('待决定来源标签严格按批准枚举显示中文', async () => {
  const { U } = makeEnv();
  const expected = {
    manual: '手动', note: '随手记', review: '代码评审', gui: 'GUI 走查',
    session: '会话', other: '其他', unknown: '未知',
  };
  Object.entries(expected).forEach(([kind, label]) => {
    assert.equal(U.decisionSourceLabel(kind), label);
  });
  assert.equal(U.decisionSourceLabel('nope'), '未知');
  assert.equal(U.decisionSourceLabel(undefined), '未知');
});

await test('api.js 严格契约：命令名 / 参数 / 旧数组接口兼容 / NewDecision snake 字段透传', async () => {
  const { ctx, run } = makeEnv();
  const calls = [];
  ctx.window.__TAURI__ = {
    core: {
      invoke: async (cmd, args) => {
        calls.push({ cmd, args });
        if (cmd.endsWith('_page')) return { items: [], truncated: false };
        if (cmd === 'get_backlog_count') return 7;
        if (cmd === 'list_board_open_counts') return [];
        return null;
      },
    },
  };
  run('js/api.js');
  const api = ctx.window.api;
  const plain = (v) => JSON.parse(JSON.stringify(v));
  await api.getProjectMaterials();
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'get_project_materials', args: { projectId: null } });
  await api.getProjectMaterials('p1');
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'get_project_materials', args: { projectId: 'p1' } });
  const project = {id:'p1', name:'项目', color:'#ABCDEF', description:'原说明 '};
  await api.updateProject(project, { name:'新名称' });
  assert.deepEqual(plain(calls.at(-1)), {
    cmd:'update_project', args:{id:'p1', expected:project, name:'新名称', color:null, description:null},
  });
  const link = {id:'l1', title:'资料', url:'file:///C:/a.md', note:'备注', text_only:true};
  await api.updateLink(link, {title:'新标题', note:''});
  assert.deepEqual(plain(calls.at(-1)), {
    cmd:'update_link', args:{id:'l1', expected:link, title:'新标题', url:null, note:''},
  });
  await api.listCalendarTodos('2026-10-01', '2026-10-31');
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'list_calendar_todos',
    args: { from: '2026-10-01', to: '2026-10-31', projectId: null },
  });
  await api.listCalendarNoteDates('2026-10-01', '2026-11-11', 'p1');
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'list_calendar_note_dates',
    args: { from: '2026-10-01', to: '2026-11-11', projectId: 'p1' },
  });
  const position = { id: 'one', board_id: 'b1', project_id: null, sort_order: 3 };
  const snapshot = { ...position, note: '正文只随单条任务提交', updated_at: '2026-10-01 00:00:00' };
  await api.updateTodo('one', { title: 'edit' }, snapshot);
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'update_todo', args: { id: 'one', patch: { title: 'edit' }, expected: snapshot } });
  await api.scheduleTodo(snapshot, null);
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'schedule_todo', args: { id: 'one', date: null, expected: snapshot } });
  const scheduled = { ...snapshot, start_date: '2026-10-01', due_date: '2026-10-02' };
  let confirmations = 0, approved = false;
  ctx.window.Dialog = { confirm: async ({ message }) => {
    assert.match(message, /2026-10-02/);
    confirmations++;
    return approved;
  }};
  await api.scheduleTodo(scheduled, scheduled.due_date);
  assert.equal(confirmations, 0);
  const beforeCancel = calls.length;
  assert.equal(await api.scheduleTodo(scheduled, '2026-10-03'), null);
  assert.equal(await api.updateTodo('one', { start_date: '2026-10-03' }, scheduled), null);
  assert.equal(calls.length, beforeCancel);
  approved = true;
  await api.scheduleTodo(scheduled, '2026-10-03');
  assert.equal(calls.at(-1).args.allowAfterDue, true);
  await api.updateTodo('one', { start_date: '2026-10-03' }, scheduled);
  assert.deepEqual(plain(calls.at(-1).args.patch), { start_date: '2026-10-03', allow_after_due: true });
  assert.equal(confirmations, 4);
  await api.searchNotes('笔记', 'b', null, null, 'p', null, {
    limit: 50, after: { date: '2026-10-01', created_at: '2026-10-01 12:00:00', id: 'n', content: '正文' },
  });
  assert.deepEqual(plain(calls.at(-1).args.page), {
    limit: 50, cursor: { date: '2026-10-01', created_at: '2026-10-01 12:00:00', id: 'n' },
  });
  await api.deleteTodo(snapshot);
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'delete_todo', args: { id: 'one', expected: snapshot } });
  await api.reorderTodos('doing', [snapshot], 'b1');
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'reorder_todos', args: { status: 'doing', boardId: 'b1', order: [position] } });
  await api.listCalendarTodos('a', 'b', 'p1');
  assert.deepEqual(plain(calls.at(-1).args), { from: 'a', to: 'b', projectId: 'p1' });
  assert.equal(await api.getBacklogCount(), 7);
  assert.deepEqual(plain(calls.at(-1)), { cmd: 'get_backlog_count', args: { projectId: null } });
  await api.listTodosPage('a', 'b', 'bd', true, 'pj', 'kw');
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'list_todos_page',
    args: { from: 'a', to: 'b', boardId: 'bd', includeBacklog: true, projectId: 'pj', keyword: 'kw' },
  });
  await api.listDecisionsPage('pending', 'pj', 'kw');
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'list_decisions_page',
    args: { status: 'pending', projectId: 'pj', keyword: 'kw' },
  });
  await api.openPluginsDir();
  assert.equal(calls.at(-1).cmd, 'open_plugins_dir');
  await api.listBoardOpenCounts();
  assert.equal(calls.at(-1).cmd, 'list_board_open_counts');
  // 旧数组接口保持兼容（命令名不变）
  await api.listTodosRange('a', 'b');
  assert.equal(calls.at(-1).cmd, 'list_todos_range');
  await api.listDecisions();
  assert.equal(calls.at(-1).cmd, 'list_decisions');
  // GUI 创建待决定：source_kind / source_ref 与既有字段同层，snake_case 原样透传给 serde
  await api.createDecision({
    title: 'T', context: 'C', source_kind: 'review', source_ref: 'R-1',
  });
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'create_decision',
    args: { input: { title: 'T', context: 'C', source_kind: 'review', source_ref: 'R-1' } },
  });
});

/* ---------------- 2. 报告 R3 代次守卫 ---------------- */
function reportFixture(type, key, n = 1) {
  return {
    period_type: type,
    period_key: key,
    layer_a: {
      range_from: '2026-10-19', range_to: '2026-10-25',
      todos_done: n, todos_total: 10, completion_rate: 10 * n,
      notes_count: 2, milestones_done: 0, decisions_resolved: 0,
      board_distribution: [], project_distribution: [], compare_prev: null,
    },
    layer_b: [],
  };
}

// Run the actual host and revision tracker with no timers or native windows.
function routeEnv() {
  const env = makeEnv();
  const { ctx, win, doc, api, run, Views } = env;
  ctx.setInterval = () => 1;
  win.__TAURI__ = {event: { listen() {} }};
  doc._queryAll.set('.content', [new El('div')]);
  doc._nullIds.add('project-shortcuts');
  const writes = [], frames = [];
  api.getChangeRevision = async () => 1;
  api.listDecisions = api.listPlugins = api.listBoards = async () => [];
  api.setSetting = async (key, value) => { if (key === 'ui.current_project') writes.push(value); };
  run('js/revision.js');
  run('js/app.js');
  const app = ctx.App = win.App;
  const render = async () => { frames.push(app.projectFilter); return true; };
  Views.pool = {render, invalidateProject: () => frames.push('invalidated')};
  Views.pano = {render};
  return { ...env, app, writes, frames };
}

await test('切回板块时即使请求仍在等待或已失败，新增里程碑也能接着上次的草稿输入', async () => {
  for (const fail of [false, true]) {
    const { app, api, doc, run, Views } = routeEnv();
    api.listBoards = async () => [{id:'a', name:'甲'}, {id:'b', name:'乙'}];
    api.listBoardsProgress = api.listMilestones = api.listTodosRange = async () => [];
    await app.refreshBoards();
    run('js/views/board.js');
    Views.board.init();
    const host = doc.getElementById('view-board');
    const input = doc.getElementById('mile-input');
    input.tagName = 'INPUT';
    host.appendChild(input);
    const original = host.querySelectorAll.bind(host);
    host.querySelectorAll = sel => sel === 'input, textarea, select' ? [input] : original(sel);
    const open = () => doc.getElementById('mile-add-btn').onclick();
    const append = text => {
      doc.activeElement = input;
      input.value += text;
      doc.emit('input', {target:input});
    };
    for (const id of ['a', 'b']) {
      assert.equal(await app.openBoard(id, 'p'), true);
      open();
      assert.equal(input.value, '');
      append(id + ' 草稿');
    }
    let finish;
    if (fail) api.listTodosRange = async () => { throw Error('读取失败'); };
    else api.listMilestones = () => new Promise(resolve => { finish = () => resolve([]); });
    const back = app.openBoard('a', 'p');
    if (fail) assert.equal(await back, false);
    else await new Promise(resolve => setImmediate(resolve));
    open();
    const before = input.value;
    append(' 续写');
    if (!fail) { finish(); assert.equal(await back, true); }
    api.listMilestones = api.listTodosRange = async () => [];
    assert.equal(before, 'a 草稿');
    assert.equal(await app.renderView('board'), true);
    assert.equal(input.value, 'a 草稿 续写');
    assert.equal(await app.openBoard('b', 'p'), true);
    assert.equal(input.value, 'b 草稿');
  }
});

await test('看板外部刷新时任务先到、里程碑迟到或失败，连续输入都保留完整草稿', async () => {
  for (const fail of [false, true]) {
    const { app, api, doc, run, Views } = routeEnv();
    api.listBoards = async () => [{id:'b', name:'工作'}];
    api.listBoardsProgress = api.listMilestones = api.listTodosRange = async () => [];
    await app.refreshBoards();
    run('js/views/board.js');
    Views.board.init();
    const host = doc.getElementById('view-board');
    const list = doc.getElementById('kanban');
    host.appendChild(list);
    const input = () => findById(list, 'kb-todo-input');
    const original = host.querySelectorAll.bind(host);
    host.querySelectorAll = sel => sel === 'input, textarea, select' ? [input()].filter(Boolean) : original(sel);
    const type = text => {
      const el = input();
      doc.activeElement = el;
      el.value += text;
      doc.emit('input', {target:el});
    };
    assert.equal(await app.openBoard('b'), true);
    type('abc');
    let finish;
    api.listMilestones = () => new Promise((resolve, reject) => {
      finish = () => fail ? reject(Error('里程碑读取失败')) : resolve([]);
    });
    const refresh = app.renderView('board');
    await new Promise(resolve => setImmediate(resolve));
    const during = input().value;
    type('d');
    finish();
    assert.equal(await refresh, !fail);
    assert.equal(during, 'abc');
    assert.equal(input().value, 'abcd');
    api.listMilestones = async () => [];
    assert.equal(await app.renderView('board'), true);
    assert.equal(input().value, 'abcd');
  }
});

await test('灵感池切板块、切搜索范围或输入关键词立即撤下旧行，失败和切回也不能再写入', async () => {
  for (const change of ['board','scope','keyword']) {
    const { app, api, doc, ctx, run, Views } = routeEnv();
    const timers = makeFakeTimers();
    ctx.setTimeout = timers.setTimeout;
    ctx.clearTimeout = timers.clearTimeout;
    delete Views.pool;
    const todos = makeElWithClass('', {scope:'todos'});
    doc._queryAll.set('#pool-scope button', [todos]);
    api.listBoards = async () => [{id:'a',name:'设计'}, {id:'b',name:'美术'}];
    await app.refreshBoards();
    run('js/views/pool.js');
    Views.pool.init();
    const note = {id:'n', content:'A 的记录', date:'2026-12-20', created_at:'2026-12-20 10:00:00', board_id:'a'};
    let deleted = 0, rejectRead;
    api.deleteQuickNote = async () => { ++deleted; throw Error('不应触发旧记录删除'); };
    const notes = async () => [note];
    api.searchNotes = notes;
    assert.equal(await app.openPool(null, 'a'), true);
    const list = doc.getElementById('pool-list');
    const old = findClass(list, 'n-row').querySelector('[data-act="del"]');
    api.searchNotes = api.listTodosPage = () => new Promise((_, reject) => { rejectRead = reject; });
    if (change === 'board') doc.getElementById('pool-chips').children[2].onclick();
    if (change === 'scope') todos.onclick();
    if (change === 'keyword') {
      const field = doc.getElementById('pool-search');
      field.value = '新';
      field.oninput();
      assert.equal(findClass(list, 'n-row'), null);
      timers.run(timers.latest(200).id);
    }
    const removed = !findClass(list, 'n-row');
    await old.onclick();
    rejectRead(Error('读取失败'));
    await new Promise(resolve => setImmediate(resolve));
    await old.onclick();
    api.searchNotes = notes;
    await app.openPool(null, 'a');
    await old.onclick();
    assert.equal(deleted, 0, change);
    assert.equal(removed, true, change);
    assert.ok(findClass(list, 'n-row'));
  }
});

await test('待决定开始搜索就撤下旧记录，旧详情按钮和键盘选中不会重新打开它', async () => {
  const { app, api, doc, ctx, run, Views } = routeEnv();
  const timers = makeFakeTimers();
  ctx.setTimeout = timers.setTimeout;
  ctx.clearTimeout = timers.clearTimeout;
  ctx.Option = class extends El {};
  let opened = 0;
  ctx.Capture = {bindOriginal() {}, decision() { ++opened; }};
  run('js/decision-actions.js');
  ctx.DecisionActions = ctx.window.DecisionActions;
  run('js/views/decisions.js');
  Views.decisions.init();
  api.listDecisions = async () => [{id:'a',title:'旧记录',status:'pending',created_date:'2026-12-20'}];
  await app.openDecisions(null, null, null);
  const detail = doc.getElementById('decision-detail');
  const open = detail.querySelector('[data-open]');
  const row = doc.getElementById('dec-list').children[0];
  const field = doc.getElementById('decision-search');
  field.value = '新内容';
  field.oninput({});
  row.onclick();
  open.onclick();
  doc.getElementById('dec-list').onkeydown({key:'Home',preventDefault() {}});
  assert.equal(opened, 0);
  assert.equal(detail.dataset.id, undefined);
  assert.equal(doc.getElementById('dec-list').children.length, 0);
});

await test('重载 A 的清单晚于切换到 B 时，B 正在读取的正文仍可展示，原地重载也生效', async () => {
  const { app, api, doc, run } = routeEnv();
  const plugins = ['a', 'b'].map(id => ({id, title:id, version:'1', dir:'plugins/'+id}));
  api.listPlugins = async () => plugins;
  api.listProjects = async () => [];
  api.readPluginEntry = async () => '<p>A</p>';
  doc._queryAll.set('.sidebar .spacer', [new El('div')]);
  run('js/views/plugin.js');
  assert.equal(await app.reloadPlugins(), true);
  assert.equal(await app.openPlugin('a'), true);
  const frame = doc.getElementById('plugin-frame');
  const reload = doc.getElementById('view-plugin').querySelector('.page')
    .querySelector('.plug-card').querySelector('.plug-h').querySelector('.ops').querySelector('button');
  assert.equal(frame.srcdoc, '<p>A</p>');
  const original = app.catalog.plugins;
  let releaseList, releaseBody, requests = 0;
  api.listPlugins = () => new Promise(resolve => { ++requests; releaseList = resolve; });
  const reloading = reload.onclick();
  assert.equal(reload.disabled, true);
  const duplicate = reload.onclick();
  assert.equal(requests, 1);
  await duplicate;
  api.readPluginEntry = () => new Promise(resolve => { releaseBody = resolve; });
  const switching = app.openPlugin('b');
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(frame.style.display, 'none');
  releaseList(plugins);
  await reloading;
  assert.equal(app.catalog.plugins, original);
  releaseBody('<p>B</p>');
  assert.equal(await switching, true);
  assert.equal(frame.srcdoc, '<p>B</p>');
  assert.equal(frame.style.display, '');
  assert.equal(reload.disabled, false);
  api.listPlugins = async () => plugins.map(p => ({...p, version:'2'}));
  api.readPluginEntry = async () => '<p>B v2</p>';
  await reload.onclick();
  assert.equal(app.catalog.plugins[1].version, '2');
  assert.equal(frame.srcdoc, '<p>B v2</p>');
});

await test('插件切换后读取挂起和失败都不显示上一插件的正文，重试才展示新正文', async () => {
  const { Views, App, api, doc, run } = makeEnv({view:'plugin'});
  run('js/views/plugin.js');
  App.catalog.plugins = ['a','b'].map(id => ({id, title:id, version:'1', dir:'plugins/'+id}));
  App.openPlugin('a');
  api.readPluginEntry = async () => '<p>A</p>';
  await Views.plugin.render();
  const frame = findById(doc, 'plugin-frame');
  assert.equal(frame.srcdoc, '<p>A</p>');
  let fail;
  api.readPluginEntry = () => new Promise((_, reject) => { fail = reject; });
  App.openPlugin('b');
  const loading = Views.plugin.render();
  const hidden = frame.style.display === 'none' && !frame.srcdoc;
  fail(Error('插件读取失败'));
  await assert.rejects(loading, /插件读取失败/);
  assert.ok(hidden);
  assert.equal(frame.style.display, 'none');
  assert.ok(!frame.srcdoc);
  api.readPluginEntry = async () => '<p>B</p>';
  await Views.plugin.render();
  assert.equal(frame.srcdoc, '<p>B</p>');
  assert.equal(frame.style.display, '');
});

await test('右键新建使用当前页范围，待决定跨板块不串草稿，日期任务不继承隐藏筛选', async () => {
  const { app, api, doc, ctx, win, run, Views } = routeEnv();
  const handlers = new Map();
  win.addEventListener = (type, fn) => handlers.set(type, fn);
  win.getSelection = () => null;
  ctx.innerWidth = 800;
  ctx.innerHeight = 600;
  ctx.Option = class extends El {
    constructor(label, value) { super('option'); this.textContent = label; this.value = value; }
  };
  doc.createTextNode = label => { const node = new El(); node.textContent = label; return node; };
  doc.createElement = tag => {
    const el = new El(tag);
    if (tag === 'dialog') {
      el.showModal = () => { el.open = true; };
      el.close = () => { el.open = false; };
      const child = el.querySelector.bind(el);
      el.querySelector = selector => {
        const input = child(selector);
        input.add = option => input.appendChild(option);
        return input;
      };
      el._queryAll.set('.capture-summary h3, .capture-summary p', []);
    }
    return el;
  };
  api.listProjects = async () => [{id:'p', name:'项目'}];
  api.listBoards = async () => [{id:'a',name:'开发'}, {id:'b',name:'美术'}];
  const writes = [], tasks = [];
  api.createDecision = async value => { writes.push(value); return {id:'new',...value}; };
  await Promise.all([app.refreshProjects(),app.refreshBoards()]);
  ctx.TaskPanel = {create: value => tasks.push(value)};
  for (const name of ['decisions', 'board', 'day']) Views[name] = {render:async () => true};
  Views.decisions.show = async () => {};
  run('js/context-menu.js');
  run('js/capture.js');
  ctx.Capture = win.Capture;
  async function invoke(label) {
    const target = {isConnected:true, closest:() => null};
    handlers.get('contextmenu')({target, clientX:0, clientY:0, preventDefault() {}});
    const menu = doc.body.children.at(-1);
    const button = menu.children.find(b => b.children.at(-1)?.textContent === label);
    await button.onclick();
    const layer = doc.body.children.at(-1);
    return { layer, field: key => layer.querySelector('[data-key="'+key+'"]') };
  }
  await app.openDecisions('p', null, 'a');
  const first = await invoke('新增待决定');
  first.field('title').value = '开发草稿';
  first.layer.querySelectorAll('[data-close]')[0].onclick();
  await app.openBoard('b','p');
  const other = await invoke('新增待决定');
  assert.equal(other.field('title').value, '');
  assert.equal(other.field('board').value, 'b');
  other.field('title').value = '美术问题';
  await other.layer.querySelector('[data-save]').onclick();
  assert.equal(writes.length, 1);
  assert.equal(writes[0].project_id, 'p');
  assert.equal(writes[0].board_id, 'b');
  await app.openDecisions('p', null, 'a');
  const again = await invoke('新增待决定');
  assert.equal(again.field('title').value, '开发草稿');
  again.layer.querySelectorAll('[data-close]')[0].onclick();
  await app.openDay('2026-12-20');
  await invoke('新建任务');
  assert.equal(tasks.length, 1);
  assert.equal(tasks[0].projectId, null);
  assert.equal(tasks[0].boardId, null);
  assert.equal(tasks[0].startDate, '2026-12-20');
});

await test('插件目录仍在加载时先进入日视图，会先初始化页面且启动收尾不会覆盖用户导航', async () => {
  const { api, app, Views, doc } = routeEnv();
  let release, initialized = false;
  api.listProjects = async () => [];
  api.listPlugins = () => new Promise(resolve => { release = resolve; });
  Views.day = {
    init() { initialized = true; },
    async render() { return initialized; },
  };
  const boot = doc._listeners.get('DOMContentLoaded')[0]();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(typeof release, 'function');
  assert.equal(await doc.getElementById('today-btn').onclick(), true);
  release([]);
  await boot;
  assert.equal(app.view, 'day');
});

await test('看板切换先移除旧卡片，旧目录回包不能把新选择重置为全部', async () => {
  const { app, api, doc, run, Views } = routeEnv();
  const boards = [{ id: 'dev', name: '开发' }, { id: 'art', name: '美术' }];
  api.listProjects = async () => [];
  api.listBoards = async () => boards;
  api.listBoardsProgress = api.listMilestones = async () => [];
  api.listTodosRange = async () => [{ id: 't', title:'旧卡片', status:'todo', done:false, sort_order:0 }];
  await app.refreshBoards();
  run('js/views/board.js');
  Views.board.init();
  assert.equal(await app.openBoard('dev'), true);
  const ops = doc.getElementById('board-progress-btn').closest('.ops');
  const picker = findClass(ops, 'kb-scope');
  const list = doc.getElementById('kanban');
  const oldCard = findClass(list, 'kb-card');
  assert.ok(oldCard);
  let release, finish, changed = 0;
  api.listBoards = () => new Promise(resolve => { release = resolve; });
  api.listTodosRange = () => new Promise(resolve => { finish = resolve; });
  api.completeTodo = async () => { ++changed; };
  const pending = app.refreshCurrentView();
  picker.value = 'art';
  const switched = picker.onchange();
  assert.equal(typeof finish, 'function');
  assert.equal(findClass(list, 'kb-card'), null);
  await oldCard.querySelector('.cb').onclick();
  assert.equal(changed, 0);
  finish([]);
  await switched;
  release([boards[0]]);
  assert.equal(await pending, false);
  assert.equal(app.readPage('board').data.id, 'art');
  assert.equal(app.catalog.boards.length, 2);
});

await test('切日后随手记转换结果不能弹出旧日期的详情，旧按钮也不能再写入', async () => {
  const { App, api, ctx, Views, doc } = dayEnv(0);
  const bundle = dayFixture(0);
  bundle.notes = [{ id: 'n1', content: '原文', created_at: '2026-10-21 12:00:00' }];
  api.getDayBundle = async () => bundle;
  let release, writes = 0, opens = 0;
  api.noteToDecision = () => { ++writes; return new Promise(resolve => { release = resolve; }); };
  api.deleteQuickNote = async () => { ++writes; };
  ctx.Capture = { converted() { ++opens; } };
  await Views.day.render();
  const row = doc.getElementById('day-notes').children[0];
  const pending = row.querySelector('.ops .btn').onclick();
  App.openDay('2026-10-22');
  App.openDay('2026-10-21');
  release({id: 'd1'});
  await pending;
  await row.querySelector('.ops .btn:last-child').onclick();
  assert.equal(writes, 1);
  assert.equal(opens, 0);
});

await test('历史保存出发页，任务面板拒绝导航时不改选择、草稿或持久化项目', async () => {
  const { api, app, win, doc, Views, writes, workspace } = routeEnv();
  api.listProjects = async () => [{ id: 'A' }, { id: 'B' }];
  await app.refreshProjects();
  for (const view of ['project','board','day','report','decisions']) Views[view] = {render: async () => true};
  const scroll = doc.querySelector('.content');
  doc._queryAll.set('body > .main > .content', [scroll]);
  assert.equal(await app.openProject('A'), true);
  scroll.scrollTop = 34;
  assert.equal(await app.openBoard('b', 'B'), true);
  scroll.scrollTop = 97;
  assert.equal(await app.openDay('2026-12-19'), true);
  assert.equal(await app.openReport('week', '2026-W51'), true);
  const route = workspace.route;
  win.TaskPanel = {isOpen: () => true, close: () => false};
  for (const action of [
    () => app.openDay('2027-01-01'), () => app.openReport('year', '2027'),
    () => app.openBoard('other', null), () => app.openProject('A'),
    () => app.openDecisions('A', 'changed', null), () => app.openPool(null, null),
    () => app.goBack(),
  ]) {
    assert.equal(await action(), false);
    assert.strictEqual(workspace.route, route);
  }
  assert.deepEqual(writes, ['A', 'B']);
  delete win.TaskPanel;
  assert.equal(await app.goBack(), true);
  assert.equal(app.view, 'day');
  assert.equal(app.readPage('day').data.date, '2026-12-19');
  assert.equal(await app.goBack(), true);
  assert.equal(app.view, 'board');
  assert.equal(app.readPage('board').data.id, 'b');
  assert.equal(app.projectFilter, 'B');
  assert.equal(scroll.scrollTop, 97);
  assert.equal(await app.goBack(), true);
  assert.equal(app.view, 'project');
  assert.equal(app.readPage('project').data.id, 'A');
  assert.equal(app.projectFilter, 'A');
  assert.equal(scroll.scrollTop, 34);
  assert.deepEqual(writes, ['A', 'B', 'A']);
  assert.equal(app.goBack(), undefined);
});

await test('目录响应晚于切页或切换项目时，旧批次不清筛选、不换目录、不消费版本', async () => {
  const { app, api, Views, doc, writes } = routeEnv();
  Views.board = {render: async () => true};
  api.listProjects = async () => [{ id: 'A' }, { id: 'B' }];
  api.listBoards = async () => [{ id: 'old' }];
  await Promise.all([app.refreshProjects(), app.refreshBoards()]);
  await app.openBoard('old', 'A');
  const { projects, boards } = app.catalog;
  let release;
  api.listBoards = () => new Promise(resolve => { release = resolve; });
  api.listProjects = async () => [{ id: 'A' }];
  const first = app.refreshCurrentView();
  await app.setCurrentProject('B');
  release([]);
  assert.equal(await first, false);
  const second = app.refreshCurrentView();
  await app.switchView('pool');
  await app.switchView('board');
  release([]);
  assert.equal(await second, false);
  assert.equal(app.projectFilter, 'B');
  assert.strictEqual(app.catalog.projects, projects);
  assert.strictEqual(app.catalog.boards, boards);
  assert.deepEqual(writes, ['A', 'B']);
  assert.equal(!!findClass(findById(doc, 'view-board'), 'view-error'), false);
  api.listProjects = async () => [{ id: 'B' }];
  api.listBoards = async () => [{ id: 'new' }];
  assert.equal(await app.refreshCurrentView(), true);
  assert.equal(app.catalog.boards[0].id, 'new');
});

await test('待决定在 A → B → A 后只采用最新记录，早先成功与失败均不覆盖当前页面', async () => {
  const { app, api, Views, doc, ctx, run } = routeEnv();
  ctx.Option = class extends El {
    constructor(label, value) { super('option'); this.value = value; this.textContent = label; }
  };
  ctx.Capture = { bindOriginal() {} };
  run('js/decision-actions.js');
  ctx.DecisionActions = ctx.window.DecisionActions;
  run('js/views/decisions.js');
  Views.decisions.init();
  api.listProjects = async () => [{id:'A'}, {id:'B'}];
  await app.refreshProjects();
  const record = id => ({id, status:'pending', project_id:'A', title:'选择 '+id, created_date:'2026-12-20'});
  const pending = [];
  api.listDecisions = (status) => status ? Promise.resolve([]) :
    new Promise((resolve, reject) => pending.push({ resolve, reject }));
  const a = app.openDecisions('A', 'first', null);
  const b = app.openDecisions('B', null, null);
  const last = app.openDecisions('A', 'last', null);
  assert.equal(pending.length, 3);
  pending[2].resolve([record('last')]);
  assert.equal(await last, true);
  pending[1].reject(new Error('已经离开 B'));
  pending[0].resolve([record('first')]);
  assert.deepEqual(await Promise.all([a, b]), [false, false]);
  assert.equal(app.readPage('decisions').data.id, 'last');
  assert.equal(doc.getElementById('decision-detail').dataset.id, 'last');
  assert.equal(doc.getElementById('dec-list').children[0].dataset.id, 'last');
  assert.equal(!!findClass(findById(doc, 'view-decisions'), 'view-error'), false);
});

await test('灵感池按项目保留搜索词，防抖回调和被拒的外部定位不会覆盖当前输入', async () => {
  const { app, api, doc, ctx, win, run, Views } = routeEnv();
  const timers = makeFakeTimers();
  ctx.setTimeout = timers.setTimeout;
  ctx.clearTimeout = timers.clearTimeout;
  delete Views.pool;
  run('js/views/pool.js');
  Views.pool.init();
  const terms = [];
  api.searchNotes = async (search, board, from, to, project) => { terms.push([project, search]); return []; };
  api.listProjects = async () => [{ id: 'A' }, { id: 'B' }];
  await app.refreshProjects();
  assert.equal(await app.openPool('A', null), true);
  const input = doc.getElementById('pool-search');
  input.value = '  甲  ';
  input.oninput();
  const previous = timers.latest(200);
  await app.setCurrentProject('B');
  assert.equal(input.value, '');
  input.value = '乙';
  input.oninput();
  await app.setCurrentProject('A');
  assert.equal(input.value, '  甲  ');
  previous.fn();
  assert.deepEqual(terms, [['A', null], ['B', null], ['A', '甲']]);
  win.TaskPanel = {isOpen: () => true, close: () => false};
  await Views.pool.show('notes', 'A');
  assert.equal(input.value, '  甲  ');
  assert.equal(app.readPage('pool').data.search, '  甲  ');
  delete win.TaskPanel;
  await Views.pool.show('notes', 'A');
  assert.equal(input.value, '');
  await app.setCurrentProject('B');
  assert.equal(input.value, '乙');
  assert.deepEqual(terms.slice(-2), [['A', null], ['B', '乙']]);
});

await test('任务完成明细在离开后返回同一天仍失效，不弹出上一轮结果', async () => {
  const { app, api, Views, doc, win, run, toasts } = routeEnv();
  api.listProjects = async () => [];
  Views.day = {render: async () => true};
  run('js/task-panel.js');
  const date = '2026-12-17';
  await app.openDay(date);
  let finish;
  api.listReportCompletions = () => new Promise(resolve => { finish = resolve; });
  const old = win.TaskPanel.completions('day', date, '完成');
  assert.equal(typeof finish, 'function');
  await app.switchView('pool');
  await app.goBack();
  finish([]);
  await old;
  assert.equal(win.TaskPanel.isOpen(), false);
  assert.equal(toasts.length, 0);
  assert.equal(doc.getElementById('view-day').classList.contains('active'), true);
  const current = win.TaskPanel.completions('day', date, '完成');
  finish([]);
  await current;
  assert.match(toasts[0].msg, /没有相应的完成记录/);
});

await test('离开项目详情后，迟到的项目删除结果不能清掉新页面的筛选', async () => {
  const { api, app, run, writes, frames } = routeEnv();
  run('js/views/project.js');
  const projects = [{id:'A',name:'A'}, {id:'B',name:'B'}];
  api.listProjects = async () => projects;
  await app.refreshProjects();
  let answer;
  api.listProjects = () => new Promise(resolve => { answer = resolve; });
  api.listTodosRange = api.searchNotes = async () => [];
  api.getProjectMaterials = async () => ({folders:[], links:[]});
  const old = app.openProject('A');
  assert.equal(await app.switchView('pool'), true);
  await app.setCurrentProject('B');
  answer(projects.slice(1));
  assert.equal(await old, false);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.view, 'pool');
  assert.equal(app.projectFilter, 'B');
  assert.equal(frames.at(-1), 'B');
  assert.deepEqual(writes, ['A', 'B']);
});

await test('启动目录失败后，同一版本重试恢复已保存的项目，归档与主动选择优先', async () => {
  for (const choice of ['saved','archived','removed','C','all']) {
    const { api, app, doc, frames, writes } = routeEnv();
    const projects = [{id:'C',name:'C'}];
    if (choice !== 'removed') projects.push({id:'B',name:'B',archived:choice === 'archived'});
    api.getSetting = async key => key === 'ui.current_project' ? 'B' : null;
    let calls = 0, finish;
    api.listProjects = async () => projects;
    api.listBoards = async () => {
      if (++calls === 1) throw new Error('首次读取板块失败');
      if (calls > 2) return [];
      return new Promise(resolve => { finish = resolve; });
    };
    await doc._listeners.get('DOMContentLoaded')[0]();
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(calls, 2);
    const manual = choice === 'C' || choice === 'all';
    if (manual) await app.setCurrentProject(choice === 'C' ? 'C' : null);
    finish([]);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(await app.pollRevision(), true);
    const expected = choice === 'saved' ? 'B' : choice === 'C' ? 'C' : null;
    assert.equal(app.projectFilter, expected, choice);
    assert.equal(frames.at(-1), expected, choice);
    assert.deepEqual(writes, manual ? [expected || ''] : []);
    assert.equal(calls, choice === 'C' ? 3 : 2);
  }
});

await test('项目资料概览与详情各只请求一次，跨层级的链接按文件夹 ID 归组', async () => {
  const { Views, App, api, doc, run, U } = makeEnv({ view: 'project' });
  U.collapsible = () => ({ set() {} });
  const requests = [];
  const projects = Array.from({ length: 60 }, (_, i) => ({ id: 'p'+i, name: '项目'+i, archived: i === 5 }));
  const roots = projects.map((p, i) => ({ id: 'f'+i, project_id: p.id, name: '资料夹'+i }));
  const child = { id: 'c', name: '子目录', parent_id: 'f0', project_id: 'p0' };
  api.listProjects = async () => projects;
  api.listTodosRange = api.searchNotes = api.listDecisions = async () => [];
  api.getProjectMaterials = async (id = null) => {
    requests.push(id);
    if (requests.length === 1) throw new Error('暂不可用');
    if (!id) return { folders: roots.slice().reverse(), links: [] };
    return {
      folders: [child, roots[0]],
      links: [
        { id: 'a', folder_id: 'f0', title: '根目录链接', url: 'https://example.invalid/root' },
        { id: 'b', folder_id: 'c', title: '子目录链接', url: 'https://example.invalid/sub' },
      ]
    };
  };
  run('js/views/project.js');
  Views.project.init();
  assert.equal(await Views.project.render(), false, '资料缺失时仍需同版本重试');
  const grid = doc.getElementById('proj-grid');
  assert.equal(grid.children.length, 59);
  assert.equal(await Views.project.render(), true);
  assert.match(grid.children[0].innerHTML, /资料夹0/);
  assert.match(doc.getElementById('proj-arch-grid').children[0].innerHTML, /资料夹5/);
  App.openProject('p0');
  await Views.project.render();
  assert.deepEqual(requests, [null, null, 'p0']);
  const root = doc.getElementById('folder-list').children[0];
  const body = root.querySelector('.folder-b');
  assert.match(body.children[0].innerHTML, /根目录链接/);
  assert.match(body.children[1].querySelector('.folder-b').children[0].innerHTML, /子目录链接/);
});

await test('项目链接提交失败保留输入，慢写防重，重试成功后只刷新一次', async () => {
  const { ctx, win, Views, App, api, doc, run, U } = makeEnv({view:'project', projectId:'p'});
  U.collapsible = () => ({set() {}});
  run('js/dialog.js');
  ctx.Dialog = win.Dialog;
  const initialKeys = doc._listeners.get('keydown')?.length || 0;
  let refreshes = 0;
  App.refreshCurrentView = async () => { ++refreshes; };
  api.listProjects = async () => [{id:'p', name:'项目'}];
  api.listTodosRange = api.searchNotes = api.listDecisions = async () => [];
  api.getProjectMaterials = async () => ({
    folders: [{id:'f', name:'资料', project_id:'p'}],
    links: [{id:'old', folder_id:'f', title:'旧标题', url:'https://example.invalid'}],
  });
  const calls = [];
  let rejectFirst;
  api.createLink = (...args) => {
    calls.push(args);
    if (calls.length === 1) return new Promise((_, reject) => { rejectFirst = reject; });
    return Promise.resolve();
  };
  api.updateLink = async (...args) => { calls.push(args); };
  run('js/views/project.js');
  Views.project.init();
  await Views.project.render();
  const folder = doc.getElementById('folder-list').children[0];
  const open = button => {
    const action = button.onclick();
    const overlay = doc.body.children.find(e => e.classList.contains('dlg-overlay'));
    assert.ok(overlay);
    const fields = ['title', 'url', 'note'].map((key, i) => Object.assign(new El('input'), {
      dataset: {key}, value: ['文档', '无效地址', '原备注'][i], required: i < 2,
    }));
    overlay._queryAll.set('[data-key]', fields);
    const ok = overlay.querySelector('[data-act="ok"]');
    const cancel = overlay.querySelector('[data-act="cancel"]');
    return { action, overlay, fields, ok, cancel };
  };
  const add = folder.querySelector('[data-act="add-link"]');
  const {action, overlay, fields, ok, cancel} = open(add);
  const saving = ok.onclick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls.length, 1);
  assert.ok(overlay.parentElement, '写入完成前不能丢掉表单');
  assert.ok(ok.disabled && cancel.disabled && fields.every(f => f.disabled));
  ok.onclick();
  cancel.onclick();
  overlay.emit('mousedown', {target: overlay});
  doc.emit('keydown', {key:'Escape', preventDefault() {}});
  assert.ok(overlay.parentElement);
  assert.equal(calls.length, 1);
  rejectFirst(new Error('无效地址'));
  await saving;
  assert.ok(overlay.parentElement);
  assert.ok(!ok.disabled && !cancel.disabled && fields.every(f => !f.disabled));
  assert.deepEqual(fields.map(f => f.value), ['文档','无效地址','原备注']);
  assert.equal(refreshes, 0);
  fields[1].value = 'https://example.invalid/new';
  await ok.onclick();
  await action;
  assert.deepEqual(calls[1], ['f','文档',fields[1].value,'原备注']);
  assert.equal(overlay.parentElement, null);
  assert.equal(refreshes, 1);
  const abandoned = open(add);
  abandoned.cancel.onclick();
  await abandoned.action;
  assert.equal(calls.length, 2);
  const edit = open(folder.querySelector('.folder-b').children[0].querySelector('[data-act="edit"]'));
  edit.fields[1].value = 'https://example.invalid/edited';
  await edit.ok.onclick();
  await edit.action;
  assert.equal(calls[2][0].id, 'old');
  assert.equal(calls[2][0].url, 'https://example.invalid');
  assert.equal(calls[2][1].title, '文档');
  assert.equal(calls[2][1].url, edit.fields[1].value);
  assert.equal(calls[2][1].note, '原备注');
  assert.equal(refreshes, 2);
  api.updateProject = async (...args) => { calls.push(args); };
  const project = open(doc.getElementById('proj-actions').querySelector('[data-act="edit"]'));
  ['name','color','description'].forEach((key, index) => { project.fields[index].dataset.key = key; });
  project.fields[1].value = '#336699';
  await project.ok.onclick();
  await project.action;
  assert.equal(calls[3][0].id, 'p');
  assert.equal(calls[3][0].name, '项目');
  assert.equal(calls[3][1].name, '文档');
  assert.equal(calls[3][1].color, '#336699');
  assert.equal(calls[3][1].description, '原备注');
  assert.equal(refreshes, 3);
  assert.equal(doc._listeners.get('keydown').length, initialKeys);
});

await test('普通表单维持原确认与取消契约，未填写必填项不提交', async () => {
  const { doc, run, win, toasts } = makeEnv();
  run('js/dialog.js');
  const initialKeys = doc._listeners.get('keydown')?.length || 0;
  const answer = win.Dialog.prompt('新建', '名称', '', {required:true});
  const overlay = doc.body.children.at(-1);
  const field = Object.assign(new El('input'), {dataset: {key:'value'}, required:true, value:'   '});
  overlay._queryAll.set('[data-key]', [field]);
  const ok = overlay.querySelector('[data-act="ok"]');
  ok.onclick();
  assert.ok(overlay.parentElement && toasts.length === 1);
  field.value = '  文档  ';
  ok.onclick();
  assert.equal(await answer, '文档');
  const confirm = win.Dialog.confirm({title:'确认'});
  doc.body.children.at(-1).querySelector('[data-act="cancel"]').onclick();
  assert.equal(await confirm, false);
  assert.equal(doc._listeners.get('keydown').length, initialKeys);
});

await test('表单按实际初值生成修改字段，重试可撤回改动或显式清空', async () => {
  const { doc, run, win } = makeEnv();
  run('js/dialog.js');
  const fields = [['name', '项目'], ['color', '#abcdef'], ['description', '第一行\n第二行  ']]
    .map(([key, value]) => Object.assign(new El('input'), { dataset: {key}, value }));
  const patches = [];
  const answer = win.Dialog.form({
    title: '编辑', fields: [],
    onReady: overlay => overlay._queryAll.set('[data-key]', fields),
    onSubmit: async (values, changes) => {
      patches.push({...changes});
      if (patches.length === 1) throw new Error('请核对');
    },
  });
  const ok = doc.body.children.at(-1).querySelector('[data-act="ok"]');
  fields[0].value = '新名';
  await ok.onclick();
  fields[0].value = ' 项目 ';
  fields[2].value = '';
  await ok.onclick();
  assert.deepEqual(patches, [{name:'新名'}, {description:''}]);
  assert.deepEqual({...await answer}, {name:'项目', color:'#abcdef', description:''});
});

function reportEnv() {
  const env = makeEnv({view:'report'});
  const { doc } = env;
  const seg = doc.getElementById('report-type-seg');
  const btns = ['week', 'month', 'quarter', 'year'].map((p) => makeElWithClass('', { ptype: p }));
  seg._queryAll.set('button', btns);
  env.run('js/views/report.js');
  env.Views.report.init();
  return env;
}

await test('报告反序响应：旧期晚到不覆盖新期标题与数据', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  const pending = new Map();
  api.getReport = (type, key) => new Promise((resolve, reject) => pending.set(key, { resolve, reject }));
  workspace.pages.report.show('week', '2026-W42');
  const pA = Views.report.render();
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-W43');
  const pB = Views.report.render();
  pending.get('2026-W43').resolve(reportFixture('week', '2026-W43', 3));
  await pB;
  assert.match(workspace.pages.report.data.key, /W43/);
  const title = findById(doc, 'report-title').textContent;
  assert.match(title, /2026-W43/);
  assert.equal(findById(doc, 'rp-done').textContent, '3 / 10');
  pending.get('2026-W42').resolve(reportFixture('week', '2026-W42', 9));
  await pA;
  assert.match(findById(doc, 'report-title').textContent, /2026-W43/);
  assert.equal(findById(doc, 'rp-done').textContent, '3 / 10');
});

function reportError(doc) {
  return collect(doc.getElementById('view-report'))
    .find((e) => (e.className || '').split(/\s+/).includes('view-error')) || null;
}

await test('报告旧失败晚到不覆盖新成功，且不挂错误块', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  const pending = new Map();
  api.getReport = (type, key) => new Promise((resolve, reject) => pending.set(key, { resolve, reject }));
  workspace.pages.report.show('week', '2026-W42');
  const pA = Views.report.render();
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-W43');
  const pB = Views.report.render();
  pending.get('2026-W43').resolve(reportFixture('week', '2026-W43', 3));
  await pB;
  pending.get('2026-W42').reject(new Error('old failure'));
  await pA;
  assert.match(findById(doc, 'report-title').textContent, /2026-W43/);
  assert.equal(findById(doc, 'rp-done').textContent, '3 / 10');
  assert.equal(reportError(doc), null);
});

await test('报告失败保留旧呈现并标明当前周期；重试成功后清除错误', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  api.getReport = async (type, key) => reportFixture(type, key, 2);
  workspace.pages.report.show('week', '2026-W42');
  await Views.report.render();
  // 新周期请求失败：标题 / 数据仍是 W42，错误块明确当前显示的就是 W42
  api.getReport = async () => { throw new Error('boom'); };
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-W43');
  await Views.report.render();
  assert.match(findById(doc, 'report-title').textContent, /2026-W42/);
  assert.equal(findById(doc, 'rp-done').textContent, '2 / 10');
  const err = reportError(doc);
  assert.ok(err);
  assert.match(err.innerHTML, /boom/);
  assert.match(err.innerHTML, /当前显示 周报 2026-W42/);
  assert.match(err.innerHTML, /请求 周报 2026-W43/);
  // 失败期间导出仍绑定成功呈现的 W42
  const exports = [];
  api.exportReport = async (t, k) => { exports.push([t, k]); return 'x.md'; };
  await findById(doc, 'report-export').onclick();
  assert.deepEqual(exports.at(-1), ['week', '2026-W42']);
  // 重试（真实按钮）成功 → 新周期上屏、错误块移除
  api.getReport = async (type, key) => reportFixture(type, key, 5);
  await err.querySelector('.ve-retry').onclick();
  await sleep(5);
  assert.match(findById(doc, 'report-title').textContent, /2026-W43/);
  assert.equal(reportError(doc), null);
});

await test('报告追加：捕获提交原文/周期；重复提交只一次；切周期与继续输入不丢草稿', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  const calls = [];
  let finishAppend = null;
  api.appendReportSection = (t, k, c) => {
    calls.push([t, k, c]);
    return new Promise((resolve) => { finishAppend = resolve; });
  };
  workspace.pages.report.show('week', '2026-W42');
  await Views.report.render();
  const input = findById(doc, 'rp-b-input');
  const btn = findById(doc, 'rp-b-add');
  input.value = '原文 A';
  input.oninput({ target: input });
  const p = btn.onclick(); // 不 await：模拟追加在途
  btn.onclick(); // 重复提交
  assert.equal(calls.length, 1);
  assert.equal(btn.disabled, true);
  assert.equal(btn.textContent, '追加中…');
  // 追加在途时切到新周期并输入新草稿
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-W43');
  await Views.report.render();
  assert.equal(input.value, '');
  input.value = '新草稿 B';
  input.oninput({ target: input });
  // 提交成功：旧周期草稿按「仍等于提交文本」清掉；当前 B 草稿不受影响
  finishAppend();
  await p;
  assert.equal(calls.length, 1);
  assert.equal(btn.disabled, false);
  assert.equal(btn.textContent, '追加');
  assert.equal(input.value, '新草稿 B');
  // 回到 A：已提交且未改写的草稿不应复活
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-W42');
  await Views.report.render();
  assert.equal(input.value, '');
});

await test('报告追加失败保留原文/草稿并恢复按钮；重试成功才清', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show('week', '2026-W42');
  await Views.report.render();
  const input = findById(doc, 'rp-b-input');
  const btn = findById(doc, 'rp-b-add');
  input.value = '失败原文';
  input.oninput({ target: input });
  api.appendReportSection = async () => { throw new Error('append boom'); };
  await btn.onclick();
  assert.equal(input.value, '失败原文');
  assert.equal(btn.disabled, false);
  assert.equal(btn.textContent, '追加');
  const status = findById(doc, 'rp-b-status');
  assert.equal(status.style.display, '');
  assert.match(status.textContent, /追加失败/);
  assert.match(status.textContent, /内容已保留/);
  // 重试成功：才清空当前 UI 与草稿
  api.appendReportSection = async () => {};
  await btn.onclick();
  assert.equal(input.value, '');
  assert.equal(status.style.display, 'none');
});

await test('报告导出失败无未处理 rejection，按钮恢复', async () => {
  const { Views, workspace, api, doc, toasts } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show('week', '2026-W42');
  await Views.report.render();
  api.exportReport = async () => { throw new Error('export boom'); };
  const btn = findById(doc, 'report-export');
  await btn.onclick();
  assert.equal(btn.disabled, false);
  assert.equal(btn.textContent, '导出 Markdown');
  assert.ok(toasts.some((t) => /导出失败/.test(t.msg)));
});

await test('报告 B 层草稿：本次运行 Map 按周期保存，不写 localStorage', async () => {
  const { Views, workspace, api, localStorage, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show('month', '2026-10');
  await Views.report.render();
  const input = findById(doc, 'rp-b-input');
  input.value = '十月草稿';
  input.oninput({ target: input });
  assert.equal(localStorage.getItem('wb.report_b_draft:month|2026-10'), null);
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-11');
  await Views.report.render();
  assert.equal(input.value, '');
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-10');
  await Views.report.render();
  assert.equal(input.value, '十月草稿');
});

await test('报告首次加载期间已输入文本不被首个 syncDraft 清掉', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  let resolveReport;
  api.getReport = () => new Promise((resolve) => { resolveReport = resolve; });
  workspace.pages.report.show('month', '2026-10');
  const p = Views.report.render();
  const input = findById(doc, 'rp-b-input');
  input.value = '加载期间输入'; // 此时 draftPeriod 仍为 null
  resolveReport(reportFixture('month', '2026-10', 1));
  await p;
  assert.equal(input.value, '加载期间输入');
  // 首次 syncDraft 已把这段文本纳入该期草稿：切走再回来仍在
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-11');
  await Views.report.render();
  assert.equal(input.value, '');
  workspace.pages.report.show(workspace.pages.report.data.type, '2026-10');
  await Views.report.render();
  assert.equal(input.value, '加载期间输入');
});

await test('报告 B 层默认展开，折叠不改输入值', async () => {
  const { Views, workspace, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show('week', '2026-W42');
  await Views.report.render();
  const body = findById(doc, 'rp-b');
  const foot = findById(doc, 'rp-b-foot');
  assert.equal(body.style.display, '');
  assert.equal(foot.style.display, '');
  const input = findById(doc, 'rp-b-input');
  input.value = '未提交';
  findById(doc, 'rp-b-head').emit('click', { target: { closest: () => null } });
  assert.equal(body.style.display, 'none');
  assert.equal(input.value, '未提交');
});

await test('报告「当前期」按钮回到今天所属周期', async () => {
  const { Views, App, workspace, api, doc, U } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  workspace.pages.report.show('month', '2000-01');
  await Views.report.render();
  findById(doc, 'report-current').onclick();
  await sleep(10);
  assert.equal(workspace.pages.report.data.key, U.periodKeyOf('month', U.todayStr()));
  assert.match(findById(doc, 'report-title').textContent, new RegExp(workspace.pages.report.data.key));
});

/* ---------------- 3. 灵感池 truncated / 来源 / 默认态 ---------------- */
function poolEnv(options) {
  const env = makeEnv({ view: 'pool' }, options);
  const { doc, App, api } = env;
  App.catalog.boards = [{ id: 'b1', name: '工作', color: '#112233', archived: false }];
  App._setBoardName('b1', '工作');
  const scope = doc.getElementById('pool-scope');
  const scopeBtns = ['notes', 'todos', 'decisions'].map((s) => makeElWithClass('', { scope: s }));
  scope._queryAll.set('button', scopeBtns);
  doc._queryAll.set('#pool-scope button', scopeBtns);
  const segBtns = [makeElWithClass('on', { mode: 'time' }), makeElWithClass('', { mode: 'board' })];
  doc._queryAll.set('#pool-seg button', segBtns);
  env.run('js/views/pool.js');
  env.Views.pool.init();
  return { ...env, scopeBtns };
}

await test('项目详情与灵感池续读同秒随手记，游标停在可见页末，保留原项目范围', async () => {
  for (const project of [false, true]) {
    const env = project ? makeEnv({ view: 'project' }) : poolEnv();
    const { Views, api, doc, U, App, run } = env;
    const samples = Array.from({ length: 58 }, (_, i) => ({
      id: 'n' + (58 - i), date: '2026-10-01', created_at: '2026-10-01 12:00:00',
      content: '手记' + i, project_id: 'p', board_id: null,
    }));
    api.listDecisions = api.listTodosRange = async () => [];
    const reads = [];
    api.searchNotes = async (kw, board, from, to, pid, id, page) => {
      reads.push([pid, page.limit, page.after?.id]);
      const offset = page.after ? samples.findIndex(n => n.id === page.after.id) + 1 : 0;
      return samples.slice(offset, offset + page.limit + 1);
    };
    if (project) {
      U.collapsible = () => ({ set() {} });
      api.listProjects = async () => [{ id: 'p', name: '项目' }];
      api.getProjectMaterials = async () => ({ folders: [], links: [] });
      run('js/views/project.js');
      Views.project.init();
      App.openProject('p');
      await Views.project.render();
    } else {
      await Views.pool.render();
    }
    const wrap = doc.getElementById(project ? 'proj-notes' : 'pool-list');
    const more = () => wrap.children.find(el => el.textContent === '加载更多');
    assert.equal(reads.length, 1);
    const first = project ? 5 : 50;
    assert.equal(reads[0][1], first);
    await more().onclick();
    assert.equal(reads[1][2], samples[first - 1].id);
    if (project) await more().onclick();
    assert.ok(reads.every(([pid]) => project ? pid === 'p' : !pid));
    assert.equal(more(), undefined);
    const rows = wrap.children.filter(el => el.classList.contains(project ? 'pj-note' : 'n-row'));
    assert.equal(rows.length, samples.length);
    assert.ok(rows.every((row, i) => row.innerHTML.includes(samples[i].content)));
  }
});

await test('灵感池截断只信 truncated 旗标；切换范围清掉旧提示（200 条不猜）', async () => {
  const { Views, api, doc, scopeBtns } = poolEnv();
  void Views;
  let page = { items: [{ id: 't1', title: 'x', done: false }], truncated: true };
  api.listTodosPage = async () => page;
  api.searchNotes = async () => [];
  api.listDecisions = async () => [];
  api.listDecisionsPage = async () => ({ items: [], truncated: false });
  const todosBtn = scopeBtns.find((b) => b.dataset.scope === 'todos');
  const notesBtn = scopeBtns.find((b) => b.dataset.scope === 'notes');
  todosBtn.onclick();
  await sleep(15);
  const hint = findById(doc, 'pool-trunc');
  assert.equal(hint.style.display, '');
  assert.match(hint.textContent, /200/);
  // 清空/切回随手记 → 旧提示不残留
  notesBtn.onclick();
  await sleep(15);
  assert.equal(hint.style.display, 'none');
  assert.equal(hint.textContent, '');
  // 200 条但 truncated=false：绝不按 items.length 猜截断
  page = { items: new Array(200).fill(0).map((_, i) => ({ id: 't' + i, title: 'x' + i, done: false })), truncated: false };
  todosBtn.onclick();
  await sleep(15);
  assert.equal(hint.style.display, 'none');
  // 只有 5 条但 truncated=true：必须提示（先切回随手记再切待办，模拟真实范围切换）
  notesBtn.onclick();
  await sleep(15);
  page = { items: new Array(5).fill(0).map((_, i) => ({ id: 'u' + i, title: 'y' + i, done: false })), truncated: true };
  todosBtn.onclick();
  await sleep(15);
  assert.equal(hint.style.display, '');
});

await test('灵感池随手记删除：真实 toast 撤销按钮回传同 id 并刷新；定时失效隐藏', async () => {
  const timers = makeFakeTimers();
  const env = poolEnv({ setTimeout: timers.setTimeout, clearTimeout: timers.clearTimeout });
  const { Views, api, doc, U, nativeToast } = env;
  U.toast = nativeToast; // 使用真实 util.js toast/操作条
  const note = {
    id: 'qn1', date: '2026-10-21', content: '随手记正文', board_id: null,
    project_id: null, created_at: '2026-10-21 10:00:00', deleted: false,
  };
  let listCalls = 0;
  const removed = new Set();
  const deleted = [];
  const restored = [];
  api.searchNotes = async () => { listCalls++; return removed.has(note.id) ? [] : [note]; };
  api.listDecisions = async () => [];
  api.deleteQuickNote = async (id) => { deleted.push(id); removed.add(id); };
  api.restoreQuickNote = async (id) => { restored.push(id); removed.delete(id); };
  await Views.pool.render();
  let row = findClass(findById(doc, 'pool-list'), 'n-row');
  assert.ok(row);
  await row.querySelector('[data-act="del"]').onclick();
  await sleep(15);
  assert.deepEqual(deleted, ['qn1']);
  assert.ok(!findClass(findById(doc, 'pool-list'), 'n-row'), '删除后服务不返回该 note，DOM 不应有行');
  let toast = findById(doc, 'wb-toast');
  assert.match(textOf(toast), /已删除随手记/);
  const undo = collect(toast).find((e) => e.tagName === 'BUTTON' && e.textContent === '撤销');
  assert.ok(undo);
  const listCallsBeforeUndo = listCalls;
  await undo.onclick();
  await sleep(15);
  assert.deepEqual(restored, ['qn1']);
  assert.ok(listCalls > listCallsBeforeUndo, '撤销后应新增一次列表刷新');
  row = findClass(findById(doc, 'pool-list'), 'n-row');
  assert.ok(row, '撤销后同 id 笔记应重新出现');
  assert.match(textOf(row), /随手记正文/);
  assert.equal(toast.classList.contains('show'), false);

  // 再次删除→不点撤销，真实 toast 的 5s 定时器应隐藏操作条
  row = findClass(findById(doc, 'pool-list'), 'n-row');
  await row.querySelector('[data-act="del"]').onclick();
  toast = findById(doc, 'wb-toast');
  assert.ok(toast.classList.contains('show'));
  const timer = timers.latest(5000);
  assert.ok(timer, '删除 toast 应带 5000ms 定时失效');
  timers.run(timer.id);
  assert.equal(toast.classList.contains('show'), false);
});

await test('灵感池随手记恢复失败：真实 api.js 错误 toast 可见，不伪装成功', async () => {
  process.once('unhandledRejection', () => {});
  const timers = makeFakeTimers();
  const env = poolEnv({ setTimeout: timers.setTimeout, clearTimeout: timers.clearTimeout });
  const { Views, api, doc, U, win, nativeToast } = env;
  U.toast = nativeToast;
  const note = {
    id: 'qn2', date: '2026-10-21', content: '恢复失败正文', board_id: null,
    project_id: null, created_at: '2026-10-21 10:00:00', deleted: false,
  };
  const restored = [];
  api.searchNotes = async () => [note];
  api.listDecisions = async () => [];
  api.deleteQuickNote = async () => {};
  api.restoreQuickNote = async () => {
    win.__TAURI__ = { core: { invoke: async (cmd) => {
      assert.equal(cmd, 'restore_quick_note');
      throw new Error('restore boom');
    } } };
    env.run('js/api.js');
    await win.api.restoreQuickNote(note.id);
    restored.push(note.id);
  };
  await Views.pool.render();
  const row = findClass(findById(doc, 'pool-list'), 'n-row');
  await row.querySelector('[data-act="del"]').onclick();
  const toast = findById(doc, 'wb-toast');
  const undo = collect(toast).find((e) => e.tagName === 'BUTTON' && e.textContent === '撤销');
  await undo.onclick();
  await sleep(10);
  assert.equal(restored.length, 0);
  assert.match(textOf(toast), /操作失败：restore boom/);
  assert.ok(toast.classList.contains('show'));
});

await test('日视图随手记删除：真实 toast 撤销按钮回传同 id 并刷新', async () => {
  const timers = makeFakeTimers();
  const { Views, api, doc, U, nativeToast } = dayEnv(0, {
    setTimeout: timers.setTimeout, clearTimeout: timers.clearTimeout,
  });
  U.toast = nativeToast;
  let bundles = 0;
  const removed = new Set();
  const deleted = [];
  const restored = [];
  api.getDayBundle = async () => {
    bundles++;
    const b = dayFixture(0);
    b.notes = removed.has('dn1') ? [] : [{ id: 'dn1', content: '日视图随手记', board_id: null, project_id: null, created_at: '2026-10-21 10:00:00' }];
    return b;
  };
  api.listDecisions = async () => [];
  api.deleteQuickNote = async (id) => { deleted.push(id); removed.add(id); };
  api.restoreQuickNote = async (id) => { restored.push(id); removed.delete(id); };
  await Views.day.render();
  let row = findClass(findById(doc, 'day-notes'), 'note-rowx');
  assert.ok(row);
  await row.querySelector('.ops .btn:last-child').onclick();
  await sleep(15);
  assert.deepEqual(deleted, ['dn1']);
  assert.ok(!findClass(findById(doc, 'day-notes'), 'note-rowx'), '删除后服务不返回该 note，DOM 不应有行');
  const toast = findById(doc, 'wb-toast');
  const undo = collect(toast).find((e) => e.tagName === 'BUTTON' && e.textContent === '撤销');
  assert.ok(undo);
  const bundlesBeforeUndo = bundles;
  await undo.onclick();
  await sleep(15);
  assert.deepEqual(restored, ['dn1']);
  assert.ok(bundles > bundlesBeforeUndo, '撤销后应新增一次日视图取数');
  row = findClass(findById(doc, 'day-notes'), 'note-rowx');
  assert.ok(row, '撤销后同 id 笔记应重新出现');
  assert.match(textOf(row), /日视图随手记/);
});

await test('灵感池搜索决定时保留「全部」、来源标签和未知来源，旧记录无过期警示色', async () => {
  const { api, doc, scopeBtns } = poolEnv();
  const decisions = [
    {
      id: 'd1', title: '旧决定', status: 'pending', created_date: '2026-09-01',
      context: '', resolution: null, board_id: null, source_kind: 'review', source_ref: 'R-1',
    },
    {
      id: 'd2', title: '无来源', status: 'pending', created_date: '2026-10-20',
      context: '', resolution: null, board_id: null,
    },
  ];
  const searches = [];
  api.listDecisionsPage = async (...args) => {
    searches.push(args);
    return { items: decisions, truncated: false };
  };
  findById(doc, 'pool-search').value = ' 决定 ';
  findById(doc, 'pool-search').oninput();
  const searchDecisions = scopeBtns.find(b => b.dataset.scope === 'decisions');
  searchDecisions.onclick();
  await sleep(15);
  assert.deepEqual(searches, [[null, null, '决定']]);
  const chips = findById(doc, 'pool-chips');
  assert.equal(chips.children[0].textContent, '全部');
  assert.ok(chips.children[0].classList.contains('on'));
  const cards = collect(findById(doc, 'pool-list')).filter((e) => (e.className || '').includes('dec-card'));
  assert.equal(cards.length, 2);
  assert.match(cards[0].innerHTML, /来源 代码评审 · R-1/);
  assert.match(cards[1].innerHTML, /来源 未知/);
  assert.ok(!cards[0].innerHTML.includes('class="stale"'));
  assert.ok(!cards[1].innerHTML.includes('class="stale"'));
});

/* ---------------- 4. 日历 ---------------- */
await test('日历：首屏只调独立计数不读全量 backlog；抽屉 aria-expanded 与重开展开', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  // index.html 静态 style="display:none"（极简 DOM 不解析 HTML，测试显式还原）
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  let backlogListCalls = 0;
  let backlogCountCalls = 0;
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => ['2026-10-01', '2026-10-15'];
  api.searchNotes = async () => { throw new Error('日历不得读取随手记正文'); };
  api.getBacklogCount = async () => { backlogCountCalls++; return 7; };
  api.listBacklog = async () => { backlogListCalls++; return [{ id: 't1', title: '一件事', board_id: null }]; };
  Views.calendar.init();
  await Views.calendar.render();
  await sleep(10); // 计数与网格并行，等待独立计数落定
  assert.equal(backlogCountCalls, 1);
  assert.equal(backlogListCalls, 0);
  const marked = collect(doc.getElementById('cal-grid')).filter(el=>el.dataset?.date && el.innerHTML.includes('note-dot'));
  assert.deepEqual(marked.map(el=>el.dataset.date), ['2026-10-01','2026-10-15']);
  const toggle = findById(doc, 'cal-backlog-toggle');
  assert.equal(toggle.getAttribute('aria-expanded'), 'false');
  assert.equal(toggle.querySelector('.pill').textContent, '7');
  toggle.onclick();
  await sleep(10);
  assert.equal(toggle.getAttribute('aria-expanded'), 'true');
  assert.equal(findById(doc, 'backlog-drawer').style.display, '');
  assert.equal(backlogListCalls, 1);
  // 标题栏折叠列表
  const listEl = findById(doc, 'cal-backlog-list');
  findById(doc, 'backlog-drawer-h').emit('click', { target: { closest: () => null } });
  assert.equal(listEl.style.display, 'none');
  // 关闭再打开：整抽屉列表恢复默认展开
  toggle.onclick();
  assert.equal(findById(doc, 'backlog-drawer').style.display, 'none');
  toggle.onclick();
  await sleep(10);
  assert.equal(listEl.style.display, '');

  // 失败可重试：抽屉就地显示错误与重试按钮，重试成功后列表回来
  let failOnce = true;
  api.listBacklog = async () => {
    if (failOnce) { failOnce = false; throw new Error('read fail'); }
    backlogListCalls++;
    return [{ id: 't1', title: '一件事', board_id: null }];
  };
  toggle.onclick(); // close
  toggle.onclick(); // open
  await sleep(10);
  assert.match(textOf(listEl), /未排期任务加载失败/);
  const retry = collect(listEl).find((e) => e.textContent === '重试');
  assert.ok(retry);
  await retry.onclick();
  await sleep(10);
  assert.match(textOf(listEl), /一件事/);
});

await test('日历计数失败显示未知并可重试；旧计数不盖抽屉结果，抽屉结果不被后发计数回盖', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  let countMode = 'fail';
  let resolveCount = null;
  api.getBacklogCount = async () => {
    if (countMode === 'fail') throw new Error('count boom');
    if (countMode === 'defer') return new Promise((resolve) => { resolveCount = resolve; });
    return 7;
  };
  let resolveList = null;
  let listMode = 'ok';
  api.listBacklog = () => {
    if (listMode === 'defer') return new Promise((resolve) => { resolveList = resolve; });
    return Promise.resolve([{ id: 't1', title: '一件事', board_id: null }]);
  };
  Views.calendar.init();
  await Views.calendar.render();
  await sleep(10);
  const toggle = findById(doc, 'cal-backlog-toggle');
  const pill = toggle.querySelector('.pill');
  assert.equal(pill.textContent, '?');
  assert.ok(pill.classList.contains('danger'));
  assert.match(pill.title, /计数加载失败/);
  // pill 点按重试（不打开抽屉）
  countMode = 'ok';
  pill.onclick({ stopPropagation() {} });
  await sleep(10);
  assert.equal(pill.textContent, '7');
  assert.ok(!pill.classList.contains('danger'));

  // 旧计数请求晚于抽屉结果返回：不得盖掉抽屉列表给出的新数字
  countMode = 'defer';
  await Views.calendar.render(); // 发出一个挂起的计数请求
  toggle.onclick(); // 打开抽屉（作废在途计数，列表给出 9）
  await sleep(10);
  assert.equal(pill.textContent, '1');
  resolveCount(3);
  await sleep(10);
  assert.equal(pill.textContent, '1');

  // 抽屉在途时又发出的计数，即使晚于抽屉结果回来也不能回盖
  listMode = 'defer';
  toggle.onclick(); // close
  toggle.onclick(); // open（列表挂起，计数序号再作废一次）
  await sleep(5);
  countMode = 'defer';
  await Views.calendar.render(); // 打开后才发出的计数（挂起）
  listMode = 'ok';
  resolveList([{ id: 'a', title: 'a', board_id: null }, { id: 'b', title: 'b', board_id: null }]);
  await sleep(10);
  assert.equal(pill.textContent, '2');
  resolveCount(5);
  await sleep(10);
  assert.equal(pill.textContent, '2');
});

await test('日历：晚到旧月份响应不覆盖新月份标题与网格', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  const pending = new Map();
  api.listCalendarTodos = (from, to) => new Promise((resolve) => pending.set(from, resolve));
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 0;
  workspace.pages.calendar.show(2026, 8);
  const pOld = Views.calendar.render();
  const oldFrom = [...pending.keys()][0];
  workspace.pages.calendar.show(workspace.pages.calendar.data.year, 9);
  const pNew = Views.calendar.render();
  const newFrom = [...pending.keys()][1];
  pending.get(newFrom)([]);
  await pNew;
  assert.match(findById(doc, 'cal-title').textContent, /10 月/);
  const cellsAfterNew = findById(doc, 'cal-grid').children.length;
  pending.get(oldFrom)([]);
  await pOld;
  assert.match(findById(doc, 'cal-title').textContent, /10 月/);
  assert.equal(findById(doc, 'cal-grid').children.length, cellsAfterNew);
});

function calendarRoute() {
  const env = routeEnv();
  const { run, Views, api, app } = env;
  run('js/views/calendar.js');
  Views.calendar.init();
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 0;
  env.workspace.pages.calendar.show(2026, 9);
  return env;
}

await test('日历翻月已成功时，旧月份的晚到错误不能挂到新页', async () => {
  const { doc, api, app } = calendarRoute();
  let rejectOld;
  api.listCalendarTodos = () => new Promise((_, reject) => { rejectOld = reject; });
  const old = app.switchView('calendar');
  api.listCalendarTodos = async () => [];
  findById(doc, 'cal-next').onclick();
  await new Promise(setImmediate);
  assert.match(findById(doc, 'cal-title').textContent, /11 月/);
  rejectOld(new Error('十月读取失败'));
  assert.equal(await old, false);
  assert.equal(!!findClass(findById(doc, 'view-calendar'), 'view-error'), false);
});

await test('日历保留最新失败的重试入口，翻月成功会撤下旧错误', async () => {
  const { doc, api, app } = calendarRoute();
  api.listCalendarTodos = async () => { throw new Error('当前月份失败'); };
  assert.equal(await app.switchView('calendar'), false);
  const host = findById(doc, 'view-calendar');
  const box = findClass(host, 'view-error');
  assert.match(box.innerHTML, /当前月份失败/);
  assert.equal(typeof box.querySelector('.ve-retry').onclick, 'function');
  host._queryAll.set('.view-error', [box]);
  api.listCalendarTodos = async () => [];
  findById(doc, 'cal-next').onclick();
  await new Promise(setImmediate);
  assert.match(findById(doc, 'cal-title').textContent, /11 月/);
  assert.equal(!!findClass(host, 'view-error'), false);
});

await test('日视图保存后已刷新，旧请求报错不能覆盖保存结果', async () => {
  const { run, Views, doc, api, app } = routeEnv();
  run('js/views/day.js');
  Views.day.init();
  api.getDayBundle = async () => dayFixture(0);
  api.createTodo = async () => ({});
  assert.equal(await app.openDay('2026-10-21'), true);
  let rejectOld;
  api.getDayBundle = () => new Promise((_, reject) => { rejectOld = reject; });
  const old = app.switchView('day');
  api.getDayBundle = async () => dayFixture(1);
  const input = findById(doc, 'todo-input');
  input.value = '已保存';
  await input.onkeydown({key:'Enter', target:input});
  await new Promise(setImmediate);
  assert.equal(findById(doc, 'day-todo-count').textContent, '2');
  rejectOld(new Error('上一轮读取失败'));
  assert.equal(await old, false);
  assert.equal(!!findClass(findById(doc, 'view-day'), 'view-error'), false);
});

await test('页面内最新请求优先于较早的目录读取错误，未成功的外部刷新仍返回 false', async () => {
  const { doc, api, app } = calendarRoute();
  api.listCalendarTodos = async () => [];
  api.listProjects = async () => [];
  assert.equal(await app.switchView('calendar'), true);
  let rejectOld;
  api.listBoards = () => new Promise((_, reject) => { rejectOld = reject; });
  const old = app.refreshCurrentView();
  findById(doc, 'cal-next').onclick();
  await new Promise(setImmediate);
  rejectOld(new Error('较早的目录请求失败'));
  assert.equal(await old, false);
  assert.match(findById(doc, 'cal-title').textContent, /11 月/);
  assert.equal(!!findClass(findById(doc, 'view-calendar'), 'view-error'), false);
});

await test('切走后才完成的保存不再取旧页数据，也不作废当前页的加载', async () => {
  const { run, Views, doc, api, app } = calendarRoute();
  run('js/views/day.js');
  Views.day.init();
  let reads = 0, saved, next;
  api.getDayBundle = async () => { reads++; return dayFixture(0); };
  api.createTodo = () => new Promise(resolve => { saved = resolve; });
  assert.equal(await app.switchView('day'), true);
  const input = findById(doc, 'todo-input');
  input.value = '保存中';
  const save = input.onkeydown({key:'Enter', target:input});
  api.listCalendarTodos = () => new Promise(resolve => { next = resolve; });
  const arriving = app.switchView('calendar');
  saved({});
  await save;
  next([]);
  assert.equal(await arriving, true);
  assert.equal(reads, 1);
  assert.equal(app.view, 'calendar');
});

await test('全景模式由启动流程恢复，页内后发操作优先于早先读取', async () => {
  const { run, Views, doc, api, app, workspace } = routeEnv();
  delete Views.pano;
  run('js/views/pano.js');
  Views.pano.init();
  workspace.pages.pano.setMode('macro');
  let oldReject, reads = 0;
  api.getSetting = async k => { if (k === 'pano_mode') reads++; return null; };
  api.listTodosForDay = api.listTodosByDate = api.getUpcoming = async () => [];
  api.getPanoSummary = () => new Promise((_, reject) => { oldReject = reject; });
  api.getPanoMacro = async () => ({from:'2026-01-01', lanes:[]});
  const old = app.switchView('pano');
  await new Promise(setImmediate);
  api.getPanoSummary = async () => ({boards:[], pending_decisions:[], today_notes:1});
  findById(doc, 'pano-macro-archived').onclick();
  await new Promise(setImmediate);
  assert.equal(findById(doc, 'pano-macro-archived').getAttribute('aria-pressed'), 'true');
  oldReject(new Error('早先读取失败'));
  assert.equal(await old, false);
  assert.equal(!!findClass(findById(doc, 'view-pano'), 'view-error'), false);
  workspace.pages.pano.setMode('flow');
  api.getEventStream = async () => [];
  assert.equal(await app.renderView('pano'), true);
  assert.equal(reads, 0);
});

/* ---------------- 5. 日视图 ---------------- */
function dayFixture(doneCount) {
  const todos = [];
  for (let i = 0; i < doneCount; i++) {
    todos.push({
      id: 'd' + i, title: '已完成' + i, done: true, status: 'done',
      done_at: `2026-10-21 1${i}:00:00`, start_date: '2026-10-21',
      board_id: null, project_id: null, due_date: null, note: '',
    });
  }
  todos.push({
    id: 'open', title: '未完成', done: false, status: 'todo',
    start_date: '2026-10-21', board_id: null, project_id: null, due_date: null, note: '',
  });
  return {
    todos,
    notes: [],
    report: {
      layer_a: {
        todos_done: doneCount, todos_total: todos.length, completion_rate: 10,
        notes_count: 0, milestones_done: 0, board_distribution: [],
      },
      layer_b: [],
    },
  };
}

function dayEnv(doneCount, options) {
  const env = makeEnv({}, options);
  const { App, api } = env;
  App.openDay('2026-10-21');
  App.catalog.boards = [];
  api.getDayBundle = async () => dayFixture(doneCount);
  api.listDecisions = async () => [];
  api.createTodo = async () => ({});
  api.addQuickNote = async () => ({});
  env.run('js/views/day.js');
  env.Views.day.init();
  return env;
}

await test('日视图旧请求失效且后发读取失败，同一修订号仍补刷并确认一次', async () => {
  const { ctx, win, Views, api, run } = dayEnv(0);
  let rev = 1, reads = 0, release;
  api.getChangeRevision = async () => rev;
  api.listBoards = api.listProjects = async () => [];
  api.getDayBundle = async () => {
    reads++;
    if (reads === 1) return new Promise(resolve => { release = resolve; });
    if (reads === 2) throw new Error('第二次读取失败');
    return dayFixture(1);
  };
  run('js/revision.js');
  run('js/app.js');
  const app = ctx.App = win.App;
  assert.equal(await app.pollRevision(), true);
  rev = 2;
  const stale = app.pollRevision();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(reads, 1);
  await assert.rejects(Views.day.render(), /第二次读取失败/);
  release(dayFixture(0));
  assert.equal(await stale, false, '已失效的请求不得确认新版本');
  assert.equal(await app.pollRevision(), true);
  assert.equal(reads, 3);
  assert.equal(await app.pollRevision(), true);
  assert.equal(reads, 3, '已应用的版本不应再渲染');
});

await test('日视图 done 预览最多 3 条：总数/剩余/展开，排序沿用', async () => {
  const { Views, api, doc } = dayEnv(5);
  await Views.day.render();
  const card = findById(doc, 'day-todos');
  const doneRows = () => collect(card).filter((e) => (e.className || '').includes('row') && (e.className || '').includes('done'));
  assert.equal(doneRows().length, 3);
  const fold = findClass(card, 'fold-sub');
  assert.match(fold.innerHTML, /已完成 \(5\)/);
  assert.match(fold.innerHTML, /剩余 2 条/);
  fold.onclick();
  assert.equal(doneRows().length, 5);
  assert.match(fold.innerHTML, /收起/);
  // 重渲染仍是本次运行内展开（模块级记忆）
  await Views.day.render();
  assert.equal(doneRows().length, 5);
  void api;
});

await test('日视图 done ≤3 / 0：全部直出、无空展开控件', async () => {
  const two = dayEnv(2);
  await two.Views.day.render();
  const card2 = findById(two.doc, 'day-todos');
  const done2 = collect(card2).filter((e) => (e.className || '').includes('row') && (e.className || '').includes('done'));
  assert.equal(done2.length, 2);
  assert.equal(collect(card2).filter((e) => (e.className || '').includes('fold-sub')).length, 1);
  assert.ok(!collect(card2).some((e) => /剩余/.test(e.innerHTML || '')));

  const zero = dayEnv(0);
  await zero.Views.day.render();
  const card0 = findById(zero.doc, 'day-todos');
  assert.equal(collect(card0).filter((e) => (e.className || '').includes('fold-sub')).length, 0);
  assert.ok(!collect(card0).some((e) => (e.className || '').includes('done')));
});

await test('日视图切日守卫：旧日期晚到 bundle 不覆盖新日期', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/day.js');
  const pending = new Map();
  api.getDayBundle = (date) => new Promise((resolve) => pending.set(date, resolve));
  api.listDecisions = async () => [];
  App.openDay('2026-10-21');
  Views.day.init();
  const pOld = Views.day.render();
  App.openDay('2026-10-22');
  const pNew = Views.day.render();
  pending.get('2026-10-22')(dayFixture(1));
  await pNew;
  assert.match(findById(doc, 'day-title').textContent, /10 月 22 日/);
  pending.get('2026-10-21')(dayFixture(4));
  await pOld;
  assert.match(findById(doc, 'day-title').textContent, /10 月 22 日/);
});

await test('日视图 IME：合成中的 Enter（isComposing / keyCode 229）不建待办', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let created = 0;
  api.createTodo = async () => { created++; };
  const input = findById(doc, 'todo-input');
  input.value = '拼音';
  await input.onkeydown({ key: 'Enter', isComposing: true, target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 229, target: input });
  assert.equal(created, 0);
  input.value = '正常提交';
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1);
});

await test('日视图 IME：compositionend 先于确认 Enter 时不提交，下一次 Enter 正常提交', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let created = 0;
  api.createTodo = async () => { created++; };
  const input = findById(doc, 'todo-input');
  input.value = 'n';
  doc.emit('compositionstart', { target: input });
  doc.emit('compositionend', { target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 0, '候选确认 Enter 不应建待办');
  assert.equal(input.value, 'n');
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1, '确认候选后的下一次 Enter 应正常提交');
});

await test('日视图 IME：组合态 Enter 先到、compositionend 后到时不吞下一次 Enter', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let created = 0;
  api.createTodo = async () => { created++; };
  const input = findById(doc, 'todo-input');
  input.value = '中文';
  doc.emit('compositionstart', { target: input });
  await input.onkeydown({ key: 'Enter', isComposing: true, target: input });
  doc.emit('compositionend', { target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1);
});

await test('看板读取期间开始拖动时不确认已应用，结束后补刷', async () => {
  const {run, Views, App, api, doc} = makeEnv({view:'board'});
  const task = {id:'a', title:'卡片', status:'todo', done:false, sort_order:0};
  let release, requests = 0;
  api.listTodosRange = async () => [task];
  App.refreshCurrentView = () => { requests++; };
  run('js/views/board.js');
  Views.board.init();
  assert.equal(await Views.board.render(), true);
  const card = findClass(doc.getElementById('kanban'), 'kb-card');
  api.listTodosRange = () => new Promise(resolve => { release = resolve; });
  const pending = Views.board.render();
  card.ondragstart({dataTransfer:{setData() {}}});
  release([]);
  assert.equal(await pending, false);
  assert.equal(findClass(doc.getElementById('kanban'), 'kb-card'), card);
  card.ondragend();
  assert.equal(requests, 1);
});

await test('看板快捷录入：compositionend 先于 Enter 不建项/不清原文，下一次 Enter 正常建项', async () => {
  const env = makeEnv({view:'board'});
  const { api, doc, App, workspace, Dialog } = env;
  workspace.pages.board.select(null);
  App.setCurrentProject(null);
  App.catalog.projects = [];
  api.createMilestone = async () => ({});
  api.listBoardsProgress = async () => [];
  api.listTodosRange = async () => [];
  env.run('js/views/board.js');
  env.Views.board.init();
  let created = 0;
  api.createMilestone = async () => { created++; return {}; };
  const input = findById(doc, 'mile-input');
  input.value = '里程碑';
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 0, '未选板块时不应误建里程碑');
  workspace.pages.board.select('b1');
  doc.emit('compositionstart', { target: input });
  await input.onkeydown({ key: 'Escape', isComposing: true, target: input });
  assert.equal(input.value, '里程碑');
  doc.emit('compositionend', { target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 0);
  assert.equal(input.value, '里程碑');
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1);
  void Dialog;
});

await test('看板待办快捷录入：compositionend 先于 Enter 不建项，下一次 Enter 正常建项', async () => {
  const env = makeEnv({view:'board'});
  const { api, doc, App, workspace } = env;
  const board = { id: 'b1', name: '测试板块', color: '#888888', archived: false };
  workspace.pages.board.select('b1');
  App.setCurrentProject(null);
  App.catalog.boards = [board];
  api.listBoardsProgress = async () => [{ id: 'b1', pct: 0, manual: false }];
  api.listMilestones = async () => [];
  api.listTodosRange = async () => [];
  api.createTodo = async () => ({});
  env.run('js/views/board.js');
  env.Views.board.init();
  await env.Views.board.render();
  const input = collect(findById(doc, 'kanban')).find((e) => e.id === 'kb-todo-input');
  assert.ok(input);
  let created = 0;
  api.createTodo = async () => { created++; return {}; };
  input.value = '新任务';
  doc.emit('compositionstart', { target: input });
  doc.emit('compositionend', { target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 0);
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1);
});

await test('共享 IME helper：同一确认 Enter 事件被多个监听器调用仍为 true', async () => {
  const env = makeEnv();
  const { doc, U } = env;
  const input = doc.getElementById('ime-multi-listener');
  doc.emit('compositionstart', { target: input });
  doc.emit('compositionend', { target: input });
  const ev = { key: 'Enter', keyCode: 13, target: input };
  assert.equal(U.isImeComposing(ev), true);
  assert.equal(U.isImeComposing(ev), true);
  const next = { key: 'Enter', keyCode: 13, target: input };
  assert.equal(U.isImeComposing(next), false);
});

await test('日视图：多字母拼音 compositionstart→i→keyup→compositionend→Enter 不提交，第二次提交', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let created = 0;
  api.createTodo = async () => { created++; };
  const input = findById(doc, 'todo-input');
  input.value = 'ni';
  doc.emit('compositionstart', { target: input });
  doc.emit('keydown', { key: 'i', keyCode: 229, isComposing: true, target: input });
  await input.onkeydown({ key: 'i', keyCode: 229, isComposing: true, target: input });
  doc.emit('keyup', { key: 'i', target: input });
  doc.emit('compositionend', { data: 'ni', target: input });
  await input.onkeydown({ key: 'Enter', keyCode: 13, isComposing: false, target: input });
  assert.equal(created, 0);
  await input.onkeydown({ key: 'Enter', keyCode: 13, target: input });
  assert.equal(created, 1);
});

await test('日视图随手记/ CtrlEnter 报告共用 IME 守卫：确认 Enter 不提交，下一次提交', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let notes = 0;
  let sections = 0;
  api.addQuickNote = async () => { notes++; };
  api.appendReportSection = async () => { sections++; };
  const note = findById(doc, 'note-input');
  note.value = '随手记';
  doc.emit('compositionstart', { target: note });
  doc.emit('compositionend', { target: note });
  await note.onkeydown({ key: 'Enter', keyCode: 13, target: note });
  assert.equal(notes, 0);
  await note.onkeydown({ key: 'Enter', keyCode: 13, target: note });
  assert.equal(notes, 1);

  const report = findById(doc, 'report-b-input');
  report.value = '日报';
  doc.emit('compositionstart', { target: report });
  doc.emit('compositionend', { target: report });
  await report.onkeydown({ key: 'Enter', keyCode: 13, ctrlKey: true, target: report });
  assert.equal(sections, 0);
  await report.onkeydown({ key: 'Enter', keyCode: 13, ctrlKey: true, target: report });
  assert.equal(sections, 1);
});

await test('日视图提交：去重、成功仅清未改变输入、绑定实际呈现日期', async () => {
  const { Views, App, api, doc } = dayEnv(0);
  await Views.day.render(); // 呈现 2026-10-21
  // 之后 state 被改成 22 但未重新呈现：提交仍必须绑定 21
  api.getDayBundle = (date) => (date === '2026-10-22'
    ? new Promise(() => {}) // 新日期的刷新保持在途，不影响 21 的提交语义
    : Promise.resolve(dayFixture(0)));
  App.openDay('2026-10-22');

  const todoCalls = [];
  let finishTodo;
  api.createTodo = (input) => {
    todoCalls.push(input);
    return new Promise((resolve) => { finishTodo = resolve; });
  };
  const ti = findById(doc, 'todo-input');
  ti.value = '待办原文';
  ti.oninput({ target: ti });
  const p = ti.onkeydown({ key: 'Enter', keyCode: 13, target: ti });
  ti.value = '提交中继续输入';
  ti.oninput({ target: ti });
  ti.onkeydown({ key: 'Enter', keyCode: 13, target: ti }); // 重复提交
  assert.equal(todoCalls.length, 1);
  assert.equal(todoCalls[0].start_date, '2026-10-21');
  finishTodo({});
  await p;
  assert.equal(ti.value, '提交中继续输入'); // 值已改变，不清
  assert.equal(todoCalls.length, 1);

  const noteCalls = [];
  api.addQuickNote = async (date, content) => { noteCalls.push([date, content]); };
  const ni = findById(doc, 'note-input');
  ni.value = '随手记原文';
  ni.oninput({ target: ni });
  await ni.onkeydown({ key: 'Enter', keyCode: 13, target: ni });
  assert.deepEqual(noteCalls[0], ['2026-10-21', '随手记原文']);
  assert.equal(ni.value, ''); // 未改变 → 清

  const appendCalls = [];
  api.appendReportSection = async (type, date, content) => { appendCalls.push([type, date, content]); };
  const ri = findById(doc, 'report-b-input');
  ri.value = '日报原文';
  ri.oninput({ target: ri });
  await findById(doc, 'report-b-add').onclick();
  assert.deepEqual(appendCalls[0], ['day', '2026-10-21', '日报原文']);
  assert.equal(ri.value, '');
});

await test('日视图三处提交失败保留原文，按钮恢复；失败后仍可重试', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  const fail = async () => { throw new Error('boom'); };
  api.createTodo = fail;
  api.addQuickNote = fail;
  api.appendReportSection = fail;
  const ti = findById(doc, 'todo-input');
  ti.value = '待办失败原文';
  ti.oninput({ target: ti });
  await ti.onkeydown({ key: 'Enter', keyCode: 13, target: ti });
  assert.equal(ti.value, '待办失败原文');
  // 失败后闸门复位，可再次提交
  let retried = 0;
  api.createTodo = async () => { retried++; };
  await ti.onkeydown({ key: 'Enter', keyCode: 13, target: ti });
  assert.equal(retried, 1);
  assert.equal(ti.value, '');

  const ni = findById(doc, 'note-input');
  ni.value = '随手记失败原文';
  ni.oninput({ target: ni });
  await ni.onkeydown({ key: 'Enter', keyCode: 13, target: ni });
  assert.equal(ni.value, '随手记失败原文');

  const ri = findById(doc, 'report-b-input');
  ri.value = '日报失败原文';
  ri.oninput({ target: ri });
  await findById(doc, 'report-b-add').onclick();
  assert.equal(ri.value, '日报失败原文');
  const btn = findById(doc, 'report-b-add');
  assert.equal(btn.disabled, false);
  assert.equal(btn.textContent, '追加');
});

await test('日视图按日期草稿：切日保留、切回恢复；首次加载期间输入不被清', async () => {
  const { Views, App, api, doc } = dayEnv(0);
  let resolveFirst;
  api.getDayBundle = () => new Promise((resolve) => { resolveFirst = resolve; });
  const p = Views.day.render(); // 首次加载挂起
  const ti = findById(doc, 'todo-input');
  const ni = findById(doc, 'note-input');
  const ri = findById(doc, 'report-b-input');
  ti.value = '首次待办';
  ni.value = '首次随手记';
  ri.value = '首次日报';
  resolveFirst(dayFixture(0));
  await p;
  // 首个 syncDraft 保留加载期间输入，并纳入 21 日草稿
  assert.equal(ti.value, '首次待办');
  assert.equal(ni.value, '首次随手记');
  assert.equal(ri.value, '首次日报');
  // 切到 22：空；输入 22 日草稿
  api.getDayBundle = async () => dayFixture(0);
  App.openDay('2026-10-22');
  await Views.day.render();
  assert.equal(ti.value, '');
  assert.equal(ni.value, '');
  assert.equal(ri.value, '');
  ti.value = '22 日待办';
  ti.oninput({ target: ti });
  // 切回 21：恢复；再切 22：22 日草稿仍在
  App.openDay('2026-10-21');
  await Views.day.render();
  assert.equal(ti.value, '首次待办');
  assert.equal(ni.value, '首次随手记');
  assert.equal(ri.value, '首次日报');
  App.openDay('2026-10-22');
  await Views.day.render();
  assert.equal(ti.value, '22 日待办');
});

await test('日视图未成功呈现时提交不回落到目标日期，原文保留', async () => {
  const { Views, api, doc } = dayEnv(0);
  // 不调用 render：presentedDay 仍为 null
  let called = 0;
  api.createTodo = async () => { called++; };
  api.addQuickNote = async () => { called++; };
  api.appendReportSection = async () => { called++; };
  const ti = findById(doc, 'todo-input');
  const ni = findById(doc, 'note-input');
  const ri = findById(doc, 'report-b-input');
  ti.value = '未呈现待办';
  ni.value = '未呈现随手记';
  ri.value = '未呈现日报';
  await ti.onkeydown({ key: 'Enter', keyCode: 13, target: ti });
  await ni.onkeydown({ key: 'Enter', keyCode: 13, target: ni });
  await findById(doc, 'report-b-add').onclick();
  assert.equal(called, 0);
  assert.equal(ti.value, '未呈现待办');
  assert.equal(ni.value, '未呈现随手记');
  assert.equal(ri.value, '未呈现日报');
  void Views;
});

await test('日视图 IME 合成态 Escape 不清原文；Enter 仍不提交', async () => {
  const { Views, api, doc } = dayEnv(0);
  await Views.day.render();
  let created = 0;
  api.createTodo = async () => { created++; };
  const input = findById(doc, 'todo-input');
  input.value = '组合态原文';
  await input.onkeydown({ key: 'Escape', isComposing: true, target: input });
  assert.equal(input.value, '组合态原文');
  await input.onkeydown({ key: 'Escape', keyCode: 229, target: input });
  assert.equal(input.value, '组合态原文');
  await input.onkeydown({ key: 'Enter', isComposing: true, target: input });
  assert.equal(created, 0);
  // 非组合态 Escape 才清空
  await input.onkeydown({ key: 'Escape', keyCode: 13, target: input });
  assert.equal(input.value, '');
});

/* ---------------- 6. 插件空态 ---------------- */
await test('插件空态：无可用插件 vs 未选择插件，两态都有打开目录按钮', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/plugin.js');
  let opened = 0;
  api.openPluginsDir = async () => { opened++; };
  api.readPluginEntry = async () => '<p>hi</p>';
  Views.plugin.init();
  App.catalog.plugins = [];
  App.openPlugin(null);
  await Views.plugin.render();
  const empty = findById(doc, 'plugin-empty');
  assert.match(textOf(empty), /暂无可用插件/);
  const btnNone = findById(empty, 'plugin-open-dir');
  assert.ok(btnNone);
  await btnNone.onclick();
  assert.equal(opened, 1);

  App.catalog.plugins = [{ id: 'p1', title: 'Hello', version: '1.0.0', dir: 'plugins/hello' }];
  App.openPlugin(null);
  await Views.plugin.render();
  assert.match(textOf(empty), /选择要打开的插件/);
  assert.match(textOf(empty), /Hello/);
  const btnUnsel = findById(empty, 'plugin-open-dir');
  assert.ok(btnUnsel);
  await btnUnsel.onclick();
  assert.equal(opened, 2);

  // 点击已有具体插件：正常读取入口；重载后插件消失则回到无可用的通用空态
  App.openPlugin('p1');
  await Views.plugin.render();
  assert.match(findById(doc, 'plugin-frame').srcdoc, /<p>hi<\/p>/);
  App.catalog.plugins = [];
  await Views.plugin.render();
  assert.match(textOf(empty), /暂无可用插件/);
  assert.equal(findById(doc, 'plugin-frame').style.display, 'none');
});

await test('插件旧正文读取返回不覆盖后续空态/其它插件', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/plugin.js');
  const p1 = { id: 'p1', title: 'Hello', version: '1.0.0', dir: 'plugins/hello' };
  let resolveOld;
  api.readPluginEntry = (id) => (id === 'p1'
    ? new Promise((resolve) => { resolveOld = resolve; })
    : Promise.resolve('<p>other</p>'));
  App.catalog.plugins = [p1];
  App.openPlugin('p1');
  const old = Views.plugin.render();
  App.catalog.plugins = [];
  App.openPlugin(null);
  await Views.plugin.render();
  resolveOld('<p>old</p>');
  await old;
  assert.equal(findById(doc, 'plugin-frame').srcdoc, '');
  assert.match(textOf(findById(doc, 'plugin-empty')), /暂无可用插件/);
});

await test('插件导航静态入口始终存在，通用入口不依赖插件清单', async () => {
  const index = fs.readFileSync(new URL('../src-ui/index.html', import.meta.url), 'utf8');
  assert.match(index, /id="plugin-nav"[^>]*data-view="plugin"[^>]*title="插件"/);
  assert.match(index, /aria-label="插件"/);
  assert.match(index, /点击打开插件目录查看实际位置；放入完整插件后点击重新加载。/);
  assert.match(index, /不能直接访问主窗口数据；内容来自本地插件目录/);
  assert.ok(!index.includes('文档\\个人工作台\\plugins'));
  const app = fs.readFileSync(new URL('../src-ui/js/app.js', import.meta.url), 'utf8');
  assert.match(app, /pluginEntry\.onclick = \(\) => openPlugin\(null\)/);
  assert.match(app, /reloadPlugins: loadPlugins/);
  const plugin = fs.readFileSync(new URL('../src-ui/js/views/plugin.js', import.meta.url), 'utf8');
  assert.ok(!plugin.includes('文档\\\\个人工作台\\\\plugins'));
  assert.ok(!plugin.includes('不能访问主窗口数据或其他应用'));
  assert.ok(!plugin.includes("s.head.style.display = 'none'"));
  assert.match(app, /function syncPluginTitle/);
});

/* ---------------- 7. 设置板块未完成数 ---------------- */
await test('设置页挂载备份恢复并显式注入5个API/Dialog；旧JSON入口走新维护流程', async () => {
  const env = makeEnv();
  const { Views, App, api, doc, run, Dialog } = env;
  let mounted = null;
  let mountCalls = 0;
  const created = [];
  env.win.BackupRestore = {
    mount(host, opts) {
      mountCalls++;
      mounted = { host, opts };
      return { create: async (kind) => { created.push(kind); } };
    },
  };
  App.catalog.boards = [];
  api.listBoardOpenCounts = async () => [];
  api.getSetting = async () => '';
  api.getExportDir = async () => '/tmp/out';
  api.getMigrationReport = async () => ({ normalized: [], issues: [] });
  api.createFullBackup = async () => ({});
  api.previewBackupFile = async () => ({});
  api.restoreFullBackup = async () => ({});
  api.backupProgress = async () => null;
  api.cancelBackupWait = async () => {};
  run('js/views/settings.js');
  Views.settings.init();
  assert.ok(mounted);
  assert.equal(mountCalls, 1);
  assert.equal(mounted.host, findById(doc, 'backup-restore-host'));
  assert.equal(mounted.opts.Dialog, Dialog);
  ['createFullBackup', 'previewBackupFile', 'restoreFullBackup', 'backupProgress', 'cancelBackupWait']
    .forEach((k) => assert.equal(typeof mounted.opts.api[k], 'function'));
  Views.settings.init();
  assert.equal(mountCalls, 1); // 设置页重复初始化不丢当前备份组件实例
  let reloads = 0;
  App.reloadPlugins = async () => { reloads++; return true; };
  App.refreshBoards = async () => {};
  App.refreshProjects = async () => {};
  App.refreshCurrentView = async () => {};
  await mounted.opts.onRestored();
  assert.equal(reloads, 1);
  App.refreshCurrentView = async () => false;
  await assert.rejects(mounted.opts.onRestored(), /当前页面刷新失败/);
  await doc.getElementById('export-all-btn').onclick();
  assert.deepEqual(created, ['json']);
  await doc.getElementById('backup-now-btn').onclick();
  assert.deepEqual(created, ['json', 'full']);
});

await test('更新检查不下载，桌面按平台处理，配套插件保留核验结果并一次确认安装', async () => {
  const { Views, App, api, win, Dialog, doc, run } = makeEnv({view:'settings'});
  const el = id => doc.getElementById(id);
  let event, checks = 0;
  win.__TAURI__ = {event:{listen(name, fn) { assert.equal(name, 'workbench:updates'); event = fn; }}};
  const data = { current_version:'0.8.1', enabled_plugins:{workflow:'2.7.0'}, auto_check:true,
    last_checked_at:null, desktop_update:null, plugin_updates:[], platform:'windows' };
  api.getUpdateStatus = async () => data;
  api.setUpdateAutoCheck = async enabled => ({...data, auto_check:enabled});
  api.checkForUpdates = async () => { checks++; return data; };
  const downloads = [];
  api.downloadDesktopUpdate = async (...args) => { downloads.push(args); throw Error('SHA-256 校验失败'); };
  const steps = [];
  const permissions={read:['get_day'],write:['update_todo'],imports:[],callers:[],settings:false};
  const plan = {request_id:'prepared', expected:'digest', source:'release', status:'ready', items:[
    {plugin_id:'workflow',current_version:'2.7.0',version:'2.8.0',sha256:'aaa',permissions},
    {plugin_id:'retrospective',current_version:'1.1.3',version:'1.1.4',sha256:'bbb',permissions},
  ]};
  App.reloadPlugins = async () => { steps.push('reload'); return true; };
  api.installPluginUpdate = async request => {
    steps.push(request.op);
    if(request.op==='prepare') {
      assert.equal(request.file_name,'workflow-2.8.0.zip');
      data.prepared_updates=[plan];
      return plan;
    }
    assert.equal(request.request_id,plan.request_id);
    assert.equal(request.expected,plan.expected);
    data.prepared_updates=[];
    data.plugin_updates=[];
    data.enabled_plugins = {workflow:'2.8.0',retrospective:'1.1.4'};
    return {...plan,status:'installed'};
  };
  run('js/views/settings.js');
  Views.settings.init();
  await sleep();
  assert.equal(el('update-dot').hidden,true);
  assert.match(el('update-plugins').textContent,/工作流 2.7.0/);
  await el('update-auto').onclick();
  assert.equal(el('update-auto').getAttribute('aria-checked'),'false');
  assert.equal(checks,0);
  data.desktop_update = {version:'0.9.0',current_version:'0.8.1',notes:'<script>BAD</script>',file_name:'setup.exe'};
  data.plugin_updates = [{plugin_id:'workflow',version:'2.8.0',current_version:'2.7.0',notes:'新版',file_name:'workflow-2.8.0.zip'}];
  await el('update-check').onclick();
  assert.equal(checks,1);
  assert.equal(el('update-dot').hidden,false);
  const [desktop,plugin] = el('update-list').children;
  assert.equal(desktop.children[1].textContent,'<script>BAD</script>');
  assert.equal(desktop.children[1].innerHTML,'');
  assert.equal(desktop.children[2].textContent,'下载并安装');
  await desktop.children[2].onclick();
  await plugin.children[2].onclick();
  assert.deepEqual(downloads,[]);
  assert.deepEqual(steps,['prepare']);
  const resume=el('update-list').children[1].children[2];
  assert.equal(resume.textContent,'继续安装');
  let prompt;
  Dialog.confirm = async opts => { prompt=opts; return true; };
  await desktop.children[2].onclick();
  assert.match(el('update-result').textContent,/SHA-256 校验失败/);
  await resume.onclick();
  assert.match(prompt.message,/工作流.*2.8.0.*get_day.*update_todo.*工作复盘.*1.1.4.*bbb/s);
  assert.match(el('update-result').textContent,/已更新并启用.*工作复盘 1.1.4/);
  assert.match(el('update-plugins').textContent,/工作流 2.8.0/);
  assert.deepEqual(steps,['prepare','apply','reload']);
  assert.deepEqual(downloads,[['0.9.0','setup.exe']]);
  data.platform='linux';
  data.desktop_update.file_name='workbench.deb';
  await event();
  assert.equal(el('update-list').children[0].children[2].textContent,'下载安装包');
  data.desktop_update=null;
  data.plugin_updates=[];
  await event();
  assert.equal(el('update-tab-dot').hidden,true);
  assert.equal(checks,1);
});

await test('设置页板块未完成数消费后端统计命令（不前端拼口径）', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/settings.js');
  App.catalog.boards = [
    { id: 'b1', name: '工作', color: '#111111', archived: false },
    { id: 'b2', name: '归档项', color: '#222222', archived: true },
  ];
  let calls = 0;
  api.listBoardOpenCounts = async () => {
    calls++;
    return [{ board_id: 'b1', count: 4 }, { board_id: 'b2', count: 1 }];
  };
  api.getSetting = async (k) => (k === 'backup.enabled' ? '1' : '');
  api.getExportDir = async () => '/tmp/out';
  Views.settings.init();
  await Views.settings.render();
  assert.equal(calls, 1);
  const rows = findById(doc, 'settings-boards').children;
  assert.equal(rows.length, 2);
  assert.match(rows[0].innerHTML, /data-open-count="4"/);
  assert.match(rows[0].innerHTML, /未完成 4/);
  assert.match(rows[1].innerHTML, /data-open-count="1"/);
});

await test('历史日期区文案：查看规范化记录与需人工核对日期，不宣称不修改原日期', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/settings.js');
  App.catalog.boards = [];
  api.listBoardOpenCounts = async () => [];
  api.getSetting = async (k) => (k === 'backup.enabled' ? '1' : '');
  api.getExportDir = async () => '/tmp/out';
  api.getMigrationReport = async () => ({
    normalized_count: 2,
    normalized: [{ todo_id: 't1', raw: '2026/1/2', canonical: '2026-01-02' }],
    issues: [{ todo_id: 't2', raw: '待人工核对' }],
  });
  Views.settings.init();
  await Views.settings.render();
  await sleep(15);
  const text = textOf(findById(doc, 'migration-report'));
  assert.match(text, /已规范化 2 条/);
  assert.match(text, /需人工核对 1 条/);
  assert.match(text, /查看规范化记录与需人工核对的日期/);
  assert.ok(!text.includes('只读报告'));
  assert.ok(!text.includes('不修改原历史日期'));
  assert.ok(!text.includes('无法解析'));
});

await test('主窗口提供独立待决定和本地审校，移除助理、聊天和密钥配置入口', async () => {
  const index = fs.readFileSync(new URL('../src-ui/index.html', import.meta.url), 'utf8');
  assert.match(index, /<button[^>]*data-view="decisions"[^>]*>.*待决定/);
  assert.match(index, /id="view-decisions"/);
  assert.match(index, /data-preference="skills"/);
  assert.doesNotMatch(index, /data-view="agent"|data-preference="assist"|id="(?:view-agent|chat-toggle|approval-badge|agt-[^"]+|byok-[^"]+)"/);
  assert.doesNotMatch(index, /会话面板|配置密钥|设置密钥|接入模型|模型接入|助理页|模型服务|等待审批|待审批/);
  assert.doesNotMatch(index, /(?:views\/agent|pi-recovery|chat)\.(?:js|css|html)|\/legacy\//);
  assert.match(index, /查看完整修改，批准后应用/);
  assert.match(index, /查看规范化记录与需人工核对的日期/);
  assert.ok(!index.includes('pi_set_credential'));
  assert.ok(!index.includes('localStorage'));
  assert.ok(!index.includes('只接受 GUI 命令'));
  assert.ok(!index.includes('待办 note'));
  assert.ok(!index.includes('只读报告'));

  const root = new URL('../src-ui/', import.meta.url);
  for (const file of ['chat.html','js/chat.js','js/views/agent.js','js/pi-recovery.js','css/chat.css','css/pi-recovery.css']) {
    assert.equal(fs.existsSync(new URL(file, root)), false, file + ' 不应进入正式资源包');
  }
  const config = JSON.parse(fs.readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
  assert.ok(!config.app.windows.some(w => w.label === 'chat' || w.url === 'chat.html'));
  const desktop = ['js/api.js','js/app.js','js/focus.js','js/views/settings.js','js/views/board.js','js/task-panel.js']
    .map(file => fs.readFileSync(new URL(file, root), 'utf8')).join('\n');
  assert.doesNotMatch(desktop, /pi_(?:set_credential|dispatch_task|list_approvals)|set_agent_api_key|toggle_chat_window|assign_todo_agent|dispatch_(?:adhoc_)?task/);
  assert.doesNotMatch(desktop, /前往助理|助理页|会话面板|设置密钥|切换模型|开始并申请审批|待审批/);
});

/* ---------------- 8. 宏观归档过滤 ---------------- */
await test('宏观默认隐藏归档板块；开关仅本次运行；图例统计与泳道同集合', async () => {
  const { Views, App, workspace, api, doc, run } = makeEnv();
  run('js/views/pano.js');
  const today = '2026-10-21';
  workspace.pages.pano.setMode('macro');
  App.catalog.boards = [
    { id: 'b1', name: '活跃方向', color: '#123456', archived: false },
    { id: 'b2', name: '归档方向', color: '#654321', archived: true },
  ];
  App._setBoardName('b1', '活跃方向');
  App._setBoardName('b2', '归档方向');
  const lanes = [
    {
      board_id: 'b1',
      milestones: [{ id: 'm1', board_id: 'b1', title: '节点一', target: today, done: false, phase: 'P1', state: 'planned' }],
    },
    {
      board_id: 'b2',
      milestones: [{ id: 'm2', board_id: 'b2', title: '归档节点', target: today, done: false, phase: 'P1', state: 'planned' }],
    },
  ];
  api.getSetting = async (k) => {
    if (k === 'pano_dd_days') return '14';
    if (k === 'pano_macro_months') return '12';
    return null;
  };
  api.getPanoSummary = async () => ({ boards: [], pending_decisions: [], today_total: 0, today_done: 0, today_notes: 0, today_ddl: null });
  api.getUpcoming = async () => [];
  api.listTodosForDay = async () => [];
  api.listTodosByDate = async () => [];
  api.getWorkFocus = async () => ({ date: today, scheduled: [], deadlines: [], doing: [], recent_done: null });
  api.getPanoGantt = async () => ({ groups: [], from: '2026-01-01', to: today });
  api.getPanoMacro = async () => ({ from: '2026-08-01', lanes });
  Views.pano.init();
  await Views.pano.render();
  const body = () => findById(doc, 'pm-body').innerHTML;
  const legend = () => findById(doc, 'pm-legend').innerHTML;
  assert.ok(body().includes('活跃方向'));
  assert.ok(!body().includes('归档方向'));
  assert.match(legend(), /里程碑 1/);
  assert.equal(findById(doc, 'pano-macro-archived').getAttribute('aria-pressed'), 'false');
  // 打开开关（本次运行内存）→ 归档泳道与统计同步出现
  findById(doc, 'pano-macro-archived').onclick();
  await sleep(15);
  assert.ok(body().includes('归档方向'));
  assert.match(legend(), /里程碑 2/);
  assert.equal(findById(doc, 'pano-macro-archived').getAttribute('aria-pressed'), 'true');
});

await test('日历刷新：外部新增后计数与已打开抽屉同步；折叠保持，关闭重开恢复展开', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  let items = [];
  let countCalls = 0;
  let listCalls = 0;
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => { countCalls++; return items.length; };
  api.listBacklog = async () => { listCalls++; return items.map((x) => ({ ...x })); };
  Views.calendar.init();
  await Views.calendar.render();
  await sleep(10);
  const toggle = findById(doc, 'cal-backlog-toggle');
  toggle.onclick();
  await sleep(10);
  const listEl = findById(doc, 'cal-backlog-list');
  assert.equal(listCalls, 1);
  assert.match(textOf(listEl), /暂无未排期任务/);

  findById(doc, 'backlog-drawer-h').emit('click', { target: { closest: () => null } });
  assert.equal(listEl.style.display, 'none');
  items = [
    { id: 'a', title: '外部新增 A', board_id: null },
    { id: 'b', title: '外部新增 B', board_id: null },
  ];
  await Views.calendar.render();
  await sleep(10);
  assert.ok(countCalls >= 2);
  assert.equal(toggle.querySelector('.pill').textContent, '2');
  assert.match(textOf(listEl), /外部新增 A/);
  assert.match(textOf(listEl), /外部新增 B/);
  assert.ok(!textOf(listEl).includes('暂无未排期任务'));
  assert.equal(listEl.style.display, 'none');

  toggle.onclick();
  toggle.onclick();
  await sleep(10);
  assert.equal(listEl.style.display, '');
  assert.match(textOf(listEl), /外部新增 B/);
});

await test('日历抽屉异步保护：关闭重开/切月份后的旧列表响应不覆盖当前内容', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 0;
  const pending = [];
  api.listBacklog = () => new Promise((resolve) => { pending.push(resolve); });
  Views.calendar.init();
  await Views.calendar.render();
  const toggle = findById(doc, 'cal-backlog-toggle');
  const listEl = findById(doc, 'cal-backlog-list');
  toggle.onclick();
  await sleep(0);
  toggle.onclick();
  toggle.onclick();
  await sleep(0);
  assert.equal(pending.length, 2);
  pending[0]([{ id: 'old', title: '旧关闭响应', board_id: null }]);
  await sleep(10);
  assert.ok(!textOf(listEl).includes('旧关闭响应'));
  pending[1]([{ id: 'new', title: '重开响应', board_id: null }]);
  await sleep(10);
  assert.match(textOf(listEl), /重开响应/);

  workspace.pages.calendar.show(workspace.pages.calendar.data.year, 10);
  await Views.calendar.render();
  await sleep(0);
  workspace.pages.calendar.show(workspace.pages.calendar.data.year, 11);
  await Views.calendar.render();
  await sleep(0);
  assert.equal(pending.length, 4);
  pending[2]([{ id: 'old2', title: '旧月份响应', board_id: null }]);
  await sleep(10);
  assert.ok(!textOf(listEl).includes('旧月份响应'));
  pending[3]([{ id: 'new2', title: '新月份响应', board_id: null }]);
  await sleep(10);
  assert.match(textOf(listEl), /新月份响应/);
});

await test('日历排期只接受本次拖拽，过期写入失败后刷新且不冒用新快照', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.switchView('calendar');
  const shown = { id: 'a', title: '拖拽时所见任务', board_id: null, start_date: null, done: false };
  const writes = [];
  let refreshes = 0;
  App.refreshCurrentView = async () => { refreshes++; };
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 1;
  api.listBacklog = async () => [shown];
  api.getTodo = async () => ({ ...shown, title: '另一个用户刚改过' });
  api.scheduleTodo = async (expected, date) => {
    writes.push({ expected, date });
    throw new Error('过期');
  };
  Views.calendar.init();
  await Views.calendar.render();
  findById(doc, 'cal-backlog-toggle').onclick();
  await sleep(10);
  const row = collect(findById(doc, 'cal-backlog-list')).find(e => e.draggable);
  const cell = findById(doc, 'cal-grid').children[1];
  const drop = id => cell.ondrop({ preventDefault() {}, dataTransfer: { getData: () => id } });
  await drop('a');
  row.ondragstart({ dataTransfer: { setData() {} } });
  await drop('other');
  await drop('a');
  row.ondragend();
  await drop('a');
  assert.deepEqual(writes, [{ expected: shown, date: '2026-09-28' }]);
  assert.equal(refreshes, 1);
});

await test('日历抽屉拖拽期间刷新不重建列表/网格，结束后再补刷', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 1;
  api.listBacklog = async () => [{ id: 'a', title: '拖拽项', board_id: null }];
  Views.calendar.init();
  await Views.calendar.render();
  findById(doc, 'cal-backlog-toggle').onclick();
  await sleep(10);
  const listEl = findById(doc, 'cal-backlog-list');
  const row = collect(listEl).find((e) => (e.className || '').split(/\s+/).includes('bl-row'));
  assert.ok(row);
  const grid = findById(doc, 'cal-grid');
  const beforeGrid = grid.children.length;
  row.ondragstart({ dataTransfer: { setData() {}, effectAllowed: '' } });
  await Views.calendar.render();
  await sleep(10);
  assert.equal(grid.children.length, beforeGrid);
  assert.equal(collect(listEl).filter((e) => (e.className || '').split(/\s+/).includes('bl-row')).length, 1);
  row.ondragend();
  await sleep(10);
  assert.ok(collect(listEl).some((e) => (e.className || '').split(/\s+/).includes('bl-row')));
});

await test('日历：render 取数挂起后开始拖拽，返回不重建网格/列表，dragend 后补刷', async () => {
  const { Views, workspace, api, doc, run } = makeEnv({view:'calendar'});
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  workspace.pages.calendar.show(2026, 9);
  api.listCalendarTodos = async () => [];
  api.listCalendarNoteDates = async () => [];
  api.getBacklogCount = async () => 1;
  api.listBacklog = async () => [{ id: 'a', title: '拖拽项', board_id: null }];
  Views.calendar.init();
  await Views.calendar.render();
  findById(doc, 'cal-backlog-toggle').onclick();
  await sleep(10);
  const listEl = findById(doc, 'cal-backlog-list');
  const row = collect(listEl).find((e) => (e.className || '').split(/\s+/).includes('bl-row'));
  assert.ok(row);

  let resolveCal;
  api.listCalendarTodos = () => new Promise((resolve) => { resolveCal = resolve; });
  const p = Views.calendar.render();
  await sleep(0);
  const grid = findById(doc, 'cal-grid');
  const beforeFirstCell = grid.children[0];
  row.ondragstart({ dataTransfer: { setData() {}, effectAllowed: '' } });
  resolveCal([{
    id: 'td1', title: '拖拽后补刷', status: 'todo', done: false,
    start_date: '2026-10-05', due_date: null, board_id: null, project_id: null, note: '',
  }]);
  await p;
  await sleep(10);
  assert.equal(grid.children[0], beforeFirstCell);
  assert.ok(collect(listEl).includes(row));

  api.listCalendarTodos = async () => [{
    id: 'td1', title: '拖拽后补刷', status: 'todo', done: false,
    start_date: '2026-10-05', due_date: null, board_id: null, project_id: null, note: '',
  }];
  row.ondragend();
  await sleep(20);
  assert.notEqual(grid.children[0], beforeFirstCell);
  assert.match(textOf(grid), /拖拽后补刷/);
});

/* ---------------- 汇总 ---------------- */
const failed = results.filter((r) => !r.ok);
console.log(`\ncloseout-ui-test: ${results.length - failed.length}/${results.length} passed`);
if (failed.length) {
  process.exitCode = 1;
} else {
  process.exitCode = 0;
}
