// Pure VM tests. No DOM, Tauri, browser, or live data.
import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const window = {};
for (const file of ['workspace', 'catalog']) {
  const code = readFileSync(new URL('../src-ui/js/' + file + '.js', import.meta.url), 'utf8');
  vm.runInNewContext(code, { window }, { filename: file + '.js' });
}
const make = () => window.createWorkspace({
  today: '2026-12-20', parseDate: str => new Date(str + 'T12:00:00'),
});
const json = value => JSON.parse(JSON.stringify(value));

function pending() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

test('navigation publishes one immutable destination and preserves the origin on back', () => {
  const w = make();
  w.enter('project', { id: 'p', filter: 'p' });
  const origin = w.route;
  w.enter('day', { date: '2027-01-02' });
  assert.deepEqual(json(w.pages.calendar.data), { year: 2027, month: 0 });
  assert.equal(w.pages.day.data.date, '2027-01-02');
  assert.equal(origin.day.date, '2026-12-20');
  assert.throws(() => { origin.project.id = 'other'; }, TypeError);
  assert.throws(() => { w.pages.board.data.id = 'other'; }, TypeError);
  w.pages.pano.setMode('macro');
  w.restore(origin, { projects: [{ id: 'p' }], plugins: [] });
  assert.equal(w.pages.project.active(), true);
  assert.equal(w.route.filter, 'p');
  assert.equal(w.pages.pano.data.mode, 'macro');
  assert.equal(w.pages.day.data.date, '2026-12-20');
  assert.throws(() => w.enter('missing'));
  assert.equal(w.route.view, 'project');
});

test('archive and removal are reconciled without changing the saved route', () => {
  const w = make();
  w.enter('project', { id: 'p', filter: 'p' });
  w.enter('plugin', { id: 'x' });
  const original = w.route;
  w.restore(original, { projects: [{ id: 'p', archived: true }], plugins: [] });
  assert.equal(w.route.filter, null);
  assert.equal(w.route.project.id, 'p');
  assert.equal(w.route.plugin.id, null);
  w.restore(original, { projects: [], plugins: [{ id: 'x' }] });
  assert.equal(w.route.project.id, null);
  assert.equal(w.route.plugin.id, 'x');
  const active = w.pages.plugin.begin();
  w.reconcilePlugins([]);
  assert.equal(active(), false);
  assert.equal(original.filter, 'p');
  assert.equal(original.plugin.id, 'x');
});

test('old work is rejected after a newer read, an A–B–A switch, or same-page navigation', () => {
  const w = make();
  w.enter('board', { id: 'b', filter: 'p' });
  const page = w.pages.board;
  const visit = page.guard(), first = page.begin(), latest = page.begin();
  assert.equal(first(), false);
  assert.equal(latest(), true);
  assert.equal(visit(), true);
  const independent = page.requests();
  const second = independent.begin();
  independent.invalidate();
  assert.equal(second(), false);
  assert.equal(latest(), true);
  w.setFilter('other');
  w.setFilter('p');
  assert.equal(visit(), false);
  assert.equal(latest(), false);
  const before = page.begin();
  w.enter('calendar');
  w.enter('board');
  assert.equal(before(), false);
  const again = page.begin();
  w.enter('board', { id: 'b' });
  assert.equal(again(), false);
});

test('non-project pages survive filter changes, project detail can follow the selection', () => {
  const w = make();
  w.enter('report', { type: 'month', key: '2026-12' });
  const live = w.pages.report.begin();
  w.setFilter('a');
  assert.equal(live(), true);
  w.enter('project', { id: 'a' });
  w.setFilter('b', true);
  assert.equal(w.route.project.id, 'b');
  w.pages.project.clearMissing('a');
  assert.equal(w.route.project.id, 'b');
  w.pages.project.clearMissing('b');
  assert.equal(w.route.project.id, null);
  w.setFilter('c', true);
  assert.equal(w.route.project.id, null);
});

test('decision selection, pool scope and capture defaults are independent', () => {
  const w = make();
  const { decisions, pool } = w.pages;
  w.enter('pool', { filter: 'p', board: 'art' });
  pool.setScope('todos');
  pool.search('design');
  const source = w.route;
  w.enter('decisions', { id: 'd', board: 'code', filter: 'other' });
  assert.equal(decisions.data.id, 'd');
  decisions.search('query');
  assert.equal(decisions.data.id, null);
  assert.equal(decisions.data.status, 'all');
  decisions.select('d');
  decisions.search(' query ');
  assert.equal(decisions.data.id, 'd');
  decisions.filterStatus('pending');
  assert.equal(decisions.data.id, null);
  assert.equal(w.captureTarget('today').boardId, 'code');
  w.restore(source, { projects: [{ id: 'p' }], plugins: [] });
  assert.equal(pool.data.search, 'design');
  assert.equal(pool.data.scope, 'todos');
  assert.deepEqual(json(w.captureTarget('today')), { projectId: 'p', boardId: 'art', date: 'today' });
  w.enter('pano');
  w.rememberTaskProject('last');
  assert.equal(w.captureTarget('today').projectId, null);
  assert.equal(w.captureTarget('today', { resume: true }).projectId, 'last');
  assert.equal(make().captureTarget('today', { resume: true }).projectId, null);
});

test('catalog publishes an isolated immutable snapshot only after both reads succeed', async () => {
  const board = { id: 'b', fields: ['example'] };
  const api = { listBoards: async () => [board], listProjects: async () => [{ id: 'p' }] };
  const store = window.createCatalog(api);
  const data = store.data;
  assert.equal(await store.refresh(), true);
  board.fields.push('new');
  assert.deepEqual(json(data.boards[0].fields), ['example']);
  assert.throws(() => { data.boards[0].fields[0] = 'mutated'; }, TypeError);
  const boards = data.boards, projects = data.projects;
  api.listBoards = async () => [];
  api.listProjects = async () => { throw Error('unavailable'); };
  await assert.rejects(store.refresh(), /unavailable/);
  assert.equal(data.boards, boards);
  assert.equal(data.projects, projects);
});

test('a late catalog success or failure cannot override a targeted refresh', async () => {
  for (const fails of [true, false]) {
    const old = pending();
    const api = { listBoards: () => old.promise, listProjects: async () => [{ id: 'obsolete' }] };
    const store = window.createCatalog(api);
    const slow = store.refresh();
    api.listBoards = async () => [{ id: 'fresh' }];
    assert.equal(await store.refresh('boards'), true);
    if (fails) old.reject(Error('old'));
    else old.resolve([]);
    assert.equal(await slow, false);
    assert.equal(store.data.boards[0].id, 'fresh');
    assert.equal(store.data.projects.length, 0);
  }
});

test('plugin reload ignores stale entries and excludes broken manifests', async () => {
  const old = pending();
  const api = { listPlugins: () => old.promise };
  const store = window.createCatalog(api);
  const first = store.loadPlugins();
  api.listPlugins = async () => [{ id: 'ok' }, { id: 'bad', error: 'missing' }];
  assert.equal((await store.loadPlugins())[0].id, 'bad');
  old.resolve([{ id: 'old' }]);
  assert.equal(await first, null);
  assert.deepEqual(json(store.data.plugins), [{ id: 'ok' }]);
});

test('pool keeps the latest raw search per project across back, deep links and archived filters', () => {
  const w = make(), pool = w.pages.pool;
  const catalog = { projects: [{ id: 'p' }, { id: 'q' }], plugins: [] };
  w.enter('pool', { filter: 'p', board: 'b' });
  pool.search('  原画  ');
  pool.setScope('todos');
  const origin = w.route;
  w.setFilter('q');
  assert.equal(pool.data.search, '');
  pool.search('动画');
  w.setFilter('p');
  assert.equal(pool.data.search, '  原画  ');
  pool.search('已改');
  w.enter('day', { date: '2027-01-09' });
  w.restore(origin, catalog);
  assert.equal(pool.data.search, '已改');
  assert.equal(pool.data.board, 'b');
  assert.equal(pool.data.scope, 'todos');
  w.enter('pool', { filter: 'p', board: null });
  assert.equal(pool.data.search, '');
  assert.equal(pool.data.scope, 'notes');
  w.setFilter('q');
  assert.equal(pool.data.search, '动画');
  w.setFilter(null);
  pool.search('所有项目');
  w.restore(origin, { projects: [], plugins: [] });
  assert.equal(w.route.filter, null);
  assert.equal(pool.data.search, '所有项目');
});

test('a rejected visit cannot publish either catalog or propagate a stale read error', async () => {
  const w = make();
  let boards = Promise.resolve([{ id: 'initial' }]);
  const directory = window.createCatalog({
    listBoards: () => boards, listProjects: async () => [{ id: w.route.filter }],
  });
  w.enter('board', { id: 'b', filter: 'p' });
  await directory.refresh();
  const { projects, boards: original } = directory.data;
  for (const fail of [false, true]) {
    const later = pending();
    boards = later.promise;
    const read = directory.refresh('all', w.guard(true));
    w.setFilter('q');
    w.setFilter('p');
    if (fail) later.reject(Error('过期错误'));
    else later.resolve([]);
    assert.equal(await read, false);
    assert.strictEqual(directory.data.boards, original);
    assert.strictEqual(directory.data.projects, projects);
  }
});

test('the actual HTML script order registers every view without exposing writable page models', () => {
  const html = readFileSync(new URL('../src-ui/index.html', import.meta.url), 'utf8');
  const context = vm.createContext({ document: { addEventListener() {} }, addEventListener() {} });
  context.window = context;
  const used = new Set();
  for (const [, file] of html.matchAll(/<script\s+src="(js\/[\w/-]+\.js)"/g)) {
    const source = readFileSync(new URL('../src-ui/' + file, import.meta.url), 'utf8');
    for (const [, key] of source.matchAll(/\bApp\??\.(\w+)/g)) used.add(key);
    vm.runInContext(source, context, { filename: file });
  }
  const names = [...html.matchAll(/class="view(?: active)?" id="view-([\w-]+)"/g)].map(m => m[1]);
  const { App, Views } = context;
  assert.ok(names.length > 0);
  assert.deepEqual(Object.keys(Views).sort(), names.sort());
  assert.ok(Object.isFrozen(App));
  for (const key of used) assert.ok(Object.hasOwn(App, key), '缺少公开接口 ' + key);
  assert.equal(App.state, undefined);
  assert.equal(App.pages, undefined);
  for (const name of names) {
    const reader = App.readPage(name);
    assert.ok(Object.isFrozen(reader));
    assert.deepEqual(Object.keys(reader).sort(), ['active', 'current', 'data']);
    assert.ok(Object.isFrozen(reader.data));
    assert.equal(typeof Views[name].render, 'function');
    assert.throws(() => App.registerView(name, () => ({})), /重复注册/);
  }
  assert.throws(() => App.registerView('unknown', () => ({})), /未知/);
});
