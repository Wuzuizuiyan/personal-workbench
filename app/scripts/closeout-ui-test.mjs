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
  const win = { document: doc, localStorage };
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
  ctx.toasts = [];
  const nativeToast = ctx.U.toast;
  ctx.U.toast = (msg, opts) => ctx.toasts.push({ msg, opts });
  const names = new Map();
  const projectNames = new Map();
  const App = {
    state: {
      view: 'pano', calYear: 2026, calMonth: 9, selected: '2026-10-21',
      poolMode: 'time', poolBoard: null, poolSearch: '',
      reportType: 'week', reportKey: '', boardId: null,
      boards: [], projectId: null, currentProjectId: null, projects: [],
      panoDays: 7, panoMode: 'flow', pluginId: null, plugins: [],
      ...AppState,
    },
    switchView(v) { App.state.view = v; },
    refreshBoards: async () => App.state.boards,
    boardOf: (id) => App.state.boards.find((b) => b.id === id) || null,
    boardColor: (id) => (App.state.boards.find((b) => b.id === id) || {}).color || '#888888',
    boardName: (id) => names.get(id) || '未分板块',
    projectColor: (id) => (App.state.projects.find((p) => p.id === id) || {}).color || '#999999',
    projectName: (id) => projectNames.get(id) || '未分项目',
    isProjectHidden: (id) => {
      const p = App.state.projects.find((x) => x.id === id);
      return !!(p && p.archived);
    },
    visibleDecisions: (ds) => ds,
    updateDecBadge() {},
    _setBoardName(id, name) { names.set(id, name); },
    _setProjectName(id, name) { projectNames.set(id, name); },
  };
  // App.state.boards 的默认别名（各测试按需覆盖）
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
  return { ctx, doc, win, App, api, Dialog, run, localStorage, U: ctx.U, Views: ctx.Views, toasts: ctx.toasts, nativeToast };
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
  await api.listCalendarTodos('2026-10-01', '2026-10-31');
  assert.deepEqual(plain(calls.at(-1)), {
    cmd: 'list_calendar_todos',
    args: { from: '2026-10-01', to: '2026-10-31', projectId: null },
  });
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

function reportEnv() {
  const env = makeEnv();
  const { doc } = env;
  const seg = doc.getElementById('report-type-seg');
  const btns = ['week', 'month', 'quarter', 'year'].map((p) => makeElWithClass('', { ptype: p }));
  seg._queryAll.set('button', btns);
  env.run('js/views/report.js');
  env.Views.report.init();
  return env;
}

await test('报告反序响应：旧期晚到不覆盖新期标题与数据', async () => {
  const { Views, App, api, doc } = reportEnv();
  const pending = new Map();
  api.getReport = (type, key) => new Promise((resolve, reject) => pending.set(key, { resolve, reject }));
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
  const pA = Views.report.render();
  App.state.reportKey = '2026-W43';
  const pB = Views.report.render();
  pending.get('2026-W43').resolve(reportFixture('week', '2026-W43', 3));
  await pB;
  assert.match(App.state.reportKey, /W43/);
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
  const { Views, App, api, doc } = reportEnv();
  const pending = new Map();
  api.getReport = (type, key) => new Promise((resolve, reject) => pending.set(key, { resolve, reject }));
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
  const pA = Views.report.render();
  App.state.reportKey = '2026-W43';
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
  const { Views, App, api, doc } = reportEnv();
  api.getReport = async (type, key) => reportFixture(type, key, 2);
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
  await Views.report.render();
  // 新周期请求失败：标题 / 数据仍是 W42，错误块明确当前显示的就是 W42
  api.getReport = async () => { throw new Error('boom'); };
  App.state.reportKey = '2026-W43';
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
  const { Views, App, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  const calls = [];
  let finishAppend = null;
  api.appendReportSection = (t, k, c) => {
    calls.push([t, k, c]);
    return new Promise((resolve) => { finishAppend = resolve; });
  };
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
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
  App.state.reportKey = '2026-W43';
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
  App.state.reportKey = '2026-W42';
  await Views.report.render();
  assert.equal(input.value, '');
});

await test('报告追加失败保留原文/草稿并恢复按钮；重试成功才清', async () => {
  const { Views, App, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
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
  const { Views, App, api, doc, toasts } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
  await Views.report.render();
  api.exportReport = async () => { throw new Error('export boom'); };
  const btn = findById(doc, 'report-export');
  await btn.onclick();
  assert.equal(btn.disabled, false);
  assert.equal(btn.textContent, '导出 Markdown');
  assert.ok(toasts.some((t) => /导出失败/.test(t.msg)));
});

await test('报告 B 层草稿：本次运行 Map 按周期保存，不写 localStorage', async () => {
  const { Views, App, api, localStorage, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportType = 'month';
  App.state.reportKey = '2026-10';
  await Views.report.render();
  const input = findById(doc, 'rp-b-input');
  input.value = '十月草稿';
  input.oninput({ target: input });
  assert.equal(localStorage.getItem('wb.report_b_draft:month|2026-10'), null);
  App.state.reportKey = '2026-11';
  await Views.report.render();
  assert.equal(input.value, '');
  App.state.reportKey = '2026-10';
  await Views.report.render();
  assert.equal(input.value, '十月草稿');
});

await test('报告首次加载期间已输入文本不被首个 syncDraft 清掉', async () => {
  const { Views, App, api, doc } = reportEnv();
  let resolveReport;
  api.getReport = () => new Promise((resolve) => { resolveReport = resolve; });
  App.state.reportType = 'month';
  App.state.reportKey = '2026-10';
  const p = Views.report.render();
  const input = findById(doc, 'rp-b-input');
  input.value = '加载期间输入'; // 此时 draftPeriod 仍为 null
  resolveReport(reportFixture('month', '2026-10', 1));
  await p;
  assert.equal(input.value, '加载期间输入');
  // 首次 syncDraft 已把这段文本纳入该期草稿：切走再回来仍在
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportKey = '2026-11';
  await Views.report.render();
  assert.equal(input.value, '');
  App.state.reportKey = '2026-10';
  await Views.report.render();
  assert.equal(input.value, '加载期间输入');
});

await test('报告 B 层默认展开，折叠不改输入值', async () => {
  const { Views, App, api, doc } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportType = 'week';
  App.state.reportKey = '2026-W42';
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
  const { Views, App, api, doc, U } = reportEnv();
  api.getReport = async (t, k) => reportFixture(t, k, 1);
  App.state.reportType = 'month';
  App.state.reportKey = '2000-01';
  await Views.report.render();
  findById(doc, 'report-current').onclick();
  await sleep(10);
  assert.equal(App.state.reportKey, U.periodKeyOf('month', U.todayStr()));
  assert.match(findById(doc, 'report-title').textContent, new RegExp(App.state.reportKey));
});

/* ---------------- 3. 灵感池 truncated / 来源 / 默认态 ---------------- */
function poolEnv(options) {
  const env = makeEnv({}, options);
  const { doc, App, api } = env;
  App.state.boards = [{ id: 'b1', name: '工作', color: '#112233', archived: false }];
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  // index.html 静态 style="display:none"（极简 DOM 不解析 HTML，测试显式还原）
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  let backlogListCalls = 0;
  let backlogCountCalls = 0;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
  api.getBacklogCount = async () => { backlogCountCalls++; return 7; };
  api.listBacklog = async () => { backlogListCalls++; return [{ id: 't1', title: '一件事', board_id: null }]; };
  Views.calendar.init();
  await Views.calendar.render();
  await sleep(10); // 计数与网格并行，等待独立计数落定
  assert.equal(backlogCountCalls, 1);
  assert.equal(backlogListCalls, 0);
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  const pending = new Map();
  api.listCalendarTodos = (from, to) => new Promise((resolve) => pending.set(from, resolve));
  api.searchNotes = async () => [];
  api.getBacklogCount = async () => 0;
  App.state.calYear = 2026;
  App.state.calMonth = 8;
  const pOld = Views.calendar.render();
  const oldFrom = [...pending.keys()][0];
  App.state.calMonth = 9;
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
  App.state.selected = '2026-10-21';
  App.state.boards = [];
  api.getDayBundle = async () => dayFixture(doneCount);
  api.listDecisions = async () => [];
  api.createTodo = async () => ({});
  api.addQuickNote = async () => ({});
  env.run('js/views/day.js');
  env.Views.day.init();
  return env;
}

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
  App.state.selected = '2026-10-21';
  Views.day.init();
  const pOld = Views.day.render();
  App.state.selected = '2026-10-22';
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

await test('看板快捷录入：compositionend 先于 Enter 不建项/不清原文，下一次 Enter 正常建项', async () => {
  const env = makeEnv();
  const { api, doc, App, Dialog } = env;
  App.state.boardId = null;
  App.state.currentProjectId = null;
  App.state.projects = [];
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
  App.state.boardId = 'b1';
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
  const env = makeEnv();
  const { api, doc, App } = env;
  const board = { id: 'b1', name: '测试板块', color: '#888888', archived: false };
  App.state.boardId = 'b1';
  App.state.currentProjectId = null;
  App.state.boards = [board];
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
  App.state.selected = '2026-10-22';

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
  App.state.selected = '2026-10-22';
  await Views.day.render();
  assert.equal(ti.value, '');
  assert.equal(ni.value, '');
  assert.equal(ri.value, '');
  ti.value = '22 日待办';
  ti.oninput({ target: ti });
  // 切回 21：恢复；再切 22：22 日草稿仍在
  App.state.selected = '2026-10-21';
  await Views.day.render();
  assert.equal(ti.value, '首次待办');
  assert.equal(ni.value, '首次随手记');
  assert.equal(ri.value, '首次日报');
  App.state.selected = '2026-10-22';
  await Views.day.render();
  assert.equal(ti.value, '22 日待办');
});

await test('日视图未成功呈现时提交不回落 App.state.selected，原文保留', async () => {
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
  App.state.plugins = [];
  App.state.pluginId = null;
  await Views.plugin.render();
  const empty = findById(doc, 'plugin-empty');
  assert.match(textOf(empty), /暂无可用插件/);
  const btnNone = findById(empty, 'plugin-open-dir');
  assert.ok(btnNone);
  await btnNone.onclick();
  assert.equal(opened, 1);

  App.state.plugins = [{ id: 'p1', title: 'Hello', version: '1.0.0', dir: 'plugins/hello' }];
  App.state.pluginId = null;
  await Views.plugin.render();
  assert.match(textOf(empty), /选择要打开的插件/);
  assert.match(textOf(empty), /Hello/);
  const btnUnsel = findById(empty, 'plugin-open-dir');
  assert.ok(btnUnsel);
  await btnUnsel.onclick();
  assert.equal(opened, 2);

  // 点击已有具体插件：正常读取入口；重载后插件消失则回到无可用的通用空态
  App.state.pluginId = 'p1';
  await Views.plugin.render();
  assert.match(findById(doc, 'plugin-frame').srcdoc, /<p>hi<\/p>/);
  App.state.plugins = [];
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
  App.state.plugins = [p1];
  App.state.pluginId = 'p1';
  const old = Views.plugin.render();
  App.state.plugins = [];
  App.state.pluginId = null;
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
  assert.match(app, /state\.pluginId = null; \/\/ 通用插件页：不隐式选择首个插件/);
  assert.match(app, /reloadPlugins: loadPlugins/);
  const plugin = fs.readFileSync(new URL('../src-ui/js/views/plugin.js', import.meta.url), 'utf8');
  assert.ok(!plugin.includes('文档\\\\个人工作台\\\\plugins'));
  assert.ok(!plugin.includes('不能访问主窗口数据或其他应用'));
  assert.match(plugin, /if \(reload\.disabled\) return;/);
  assert.match(plugin, /const seq = \+\+reloadSeq/);
  assert.match(plugin, /App\.state\.view !== 'plugin'/);
  assert.match(plugin, /reload\.disabled = true/);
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
  App.state.boards = [];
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

await test('设置页板块未完成数消费后端统计命令（不前端拼口径）', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/settings.js');
  App.state.boards = [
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
  App.state.boards = [];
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/pano.js');
  const today = '2026-10-21';
  App.state.panoMode = 'macro';
  App.state.boards = [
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  let items = [];
  let countCalls = 0;
  let listCalls = 0;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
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

  App.state.calMonth = 10;
  await Views.calendar.render();
  await sleep(0);
  App.state.calMonth = 11;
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

await test('日历抽屉拖拽期间刷新不重建列表/网格，结束后再补刷', async () => {
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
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
  const { Views, App, api, doc, run } = makeEnv();
  run('js/views/calendar.js');
  doc.getElementById('backlog-drawer').style.display = 'none';
  App.state.calYear = 2026;
  App.state.calMonth = 9;
  api.listCalendarTodos = async () => [];
  api.searchNotes = async () => [];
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
