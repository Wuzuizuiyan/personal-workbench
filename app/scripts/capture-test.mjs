// node scripts/capture-test.mjs（需 Playwright，可通过 NODE_PATH 提供。仅模拟 invoke，绝不连接本机工作台。）
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { readFileSync, existsSync, mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const ui = fileURLToPath(new URL('../src-ui/', import.meta.url));
const chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const browser = await chromium.launch({ executablePath: existsSync(chrome) ? chrome : undefined, headless: true });
try {
  const page = await browser.newPage({ timezoneId: 'Asia/Shanghai', viewport: { width: 1180, height: 800 } });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.emulateMedia({ reducedMotion: 'reduce' });
  // 真实 DOM、样式和 api.js，主动挂载目标视图，不启动桌面周期轮询。
  const html = readFileSync(join(ui, 'index.html'), 'utf8');
  await page.setContent(html.replace(/<link\b[^>]*>|<script\b[^>]*><\/script>/g, ''));
  for (const [, css] of html.matchAll(/<link rel="stylesheet" href="([^"]+)">/g)) {
    const file = join(ui, css);
    if (existsSync(file)) await page.addStyleTag({ path: file });
  }
  for (const js of ['util', 'icons', 'api', 'revision', 'workspace', 'catalog', 'app', 'views/pool', 'views/decisions', 'decision-actions', 'capture', 'task-panel', 'find']) {
    await page.addScriptTag({ path: join(ui, 'js', js + '.js') });
  }
  await page.evaluate(async () => {
    const projects = [
      { id: 'A', name: '桌面试用版', color: '#235d4e' },
      { id: 'B', name: '图标工具', color: '#6f5296' },
      { id: 'old', name: '已归档', archived: true },
    ];
    const boards = ['开发', '美术', '资产', '运营'].map((name, i) => ({ name, id: 'b' + i, color: '#54856d' }));
    const date = U.todayStr();
    const notes = [
      { id: 'older', project_id: 'A', content: '同名记录', date: '2025-01-01', board_id: null },
      { id: 'n1', project_id: 'A', content: '样机的导出目录需要更清晰。', date, board_id: 'b0', created_at: date + ' 14:38:00' },
      { id: 'n2', project_id: 'B', content: '检查图标在不同尺寸下的边缘细节。', date, board_id: 'b1', created_at: date + ' 10:24:00' },
    ];
    const decisions = [
      { id: 'd1', title: '是否保留旧版布局？', context: '试用前确认最终的切换方式。', project_id: 'A', board_id: 'b0', source_kind: 'review', source_ref: '评审记录' },
      { id: 'd2', title: '浅色模式的图标需要深色描边吗？', project_id: 'B', board_id: 'b1' },
    ].map((item) => ({ ...item, status: 'pending', created_date: date }));
    const calls = [];
    const year = Number(date.slice(0, 4));
    const todos = ['other', 'target'].map((id) => ({
      id, title: '跨年工作' + 'VFX'.repeat(60), note: '任务原文 ' + id, project_id: 'A', board_id: 'b0',
      status: 'doing', start_date: (year - 1) + '-12-31', due_date: (year + 1) + '-01-02',
    }));
    window.fixture = { notes, decisions, calls, todos, projects };
    async function invoke(name, a) {
      calls.push([name, a]);
      if (fixture.hold === name) await new Promise((r) => { fixture.continueWrite = r; });
      const matches = (item, text) => (!a.projectId || item.project_id === a.projectId) &&
        (!a.boardId || item.board_id === a.boardId) && (!a.keyword || text.includes(a.keyword));
      switch (name) {
        case 'set_setting': return;
        case 'list_projects': return projects;
        case 'list_boards': return boards;
        case 'get_todo': return todos.find((t) => t.id === a.id);
        case 'list_todos_page': return { items: todos.filter((t) => matches(t, t.title)), truncated: false };
        case 'list_decisions': return decisions.filter((d) => matches(d, d.title) && (!a.status || d.status === a.status));
        case 'list_decisions_page':
          return { items: decisions.filter((d) => matches(d, d.title + d.context + d.resolution)), truncated: false };
        case 'search_notes': {
          // 模拟超出普通窗口的旧记录与迟到响应。
          if (a.keyword === '样机') await new Promise((r) => { fixture.release = r; });
          const rows = notes.filter((n) => matches(n, n.content) && (a.noteId ? n.id === a.noteId : n.id !== 'older'));
          if (!a.page) return rows;
          const { cursor, limit } = a.page;
          const start = cursor ? rows.findIndex(n => n.id === cursor.id) + 1 : 0;
          return rows.slice(start, start + limit + 1);
        }
        case 'add_quick_note': {
          if (fixture.fail) throw new Error('模拟保存失败');
          if (fixture.pause) await new Promise((r) => { fixture.resume = r; });
          const n = { id: 'n' + (notes.length + 1), date: a.date, board_id: a.boardId, project_id: a.projectId, content: a.content };
          notes.unshift(n);
          return n;
        }
        case 'create_decision':
        case 'note_to_decision': {
          const n = notes.find((n) => n.id === a.noteId);
          const input = a.input || { title: n.content, project_id: n.project_id, board_id: n.board_id,
            source_note_id: n.id, source_kind: 'note', source_ref: n.id };
          const d = { ...input, id: 'd' + (decisions.length + 1), status: 'pending', created_date: date };
          decisions.push(d);
          return d;
        }
        case 'drop_decision':
        case 'resolve_decision': {
          const d = decisions.find((d) => d.id === a.id);
          if (!d || d.status !== 'pending') throw Error('决定已处理');
          Object.assign(d, { status: a.reason ? 'dropped' : 'decided', resolution: a.reason || a.resolution, decided_date: date });
          const id = 't' + (todos.length + 23);
          if (a.spawnTodo) todos.push({ id, status: 'todo', title: a.todoTitle || d.title, project_id: d.project_id });
          return { ...d, spawned_todo_id: a.spawnTodo ? id : undefined };
        }
        default: throw Error('未模拟 ' + name);
      }
    }
    window.__TAURI__ = { core: { invoke } };
    await Promise.all([App.refreshBoards(), App.refreshProjects()]);
    document.querySelectorAll('[data-ico]').forEach((el) => { el.innerHTML = ICO[el.dataset.ico] || ''; });
    U.$('capture-btn').onclick = () => Capture.open();
    Views.pool.init();
    Views.decisions.init();
    await App.switchView('pool');
  });
  const loc = (s) => page.locator(s), click = (s) => loc(s).first().click();
  const field = (k) => loc('.capture-overlay [data-key="' + k + '"]');
  const layer = loc('.capture-overlay');
  const press = (k) => page.keyboard.press(k);
  const save = () => click('[data-save]');
  const calls = (name) => page.evaluate((name) => fixture.calls.filter(([k]) => k === name).map(([, args]) => args), name);
  const open = (projectId) => page.evaluate((projectId) => Capture.open({ projectId }), projectId);
  const checkLayout = async (name) => {
    const overflow = await page.evaluate(() => [...document.querySelectorAll(
      '#view-pool .tools, #view-pool .n-row, .pool-task, .capture-overlay, .capture-body, .capture-foot, .decision-tools, .decision-row, .decision-meta, .decision-reading, .decision-actions, .decision-filter, #decision-detail, .capture-fields'
    )].filter((el) => el.clientWidth && el.scrollWidth > el.clientWidth + 1).map((el) => el.className));
    assert.deepEqual(overflow, [], name + ' 溢出 ' + overflow);
    if (process.env.CAPTURE_SHOTS) {
      mkdirSync(process.env.CAPTURE_SHOTS, { recursive: true });
      await page.screenshot({ path: join(process.env.CAPTURE_SHOTS, name + '.png'), animations: 'disabled' });
    }
  };
  await checkLayout('notes');
  await click('#capture-btn');
  assert(await field('content').evaluate((e) => document.activeElement === e));
  assert.equal(await field('project').locator('option').count(), 3);
  await field('project').selectOption('A');
  await field('board').selectOption('b1');
  await field('content').fill('A 项目草稿');
  await checkLayout('capture');
  await press('Escape');
  assert.equal(await layer.count(), 0);
  assert.equal(await page.evaluate(() => document.activeElement.id), 'capture-btn');
  await open('B');
  assert.equal(await field('content').inputValue(), '');
  await field('content').fill('B 项目草稿');
  await press('Escape');
  await open('A');
  assert.equal(await field('content').inputValue(), 'A 项目草稿');
  assert.equal(await field('board').inputValue(), 'b1');
  await field('project').selectOption('B');
  assert.equal(await field('content').inputValue(), 'A 项目草稿');
  await field('content').fill('是否启用新插画？ <img src=x onerror=window.bad=1>');
  await field('content').dispatchEvent('keydown', { key: 'Enter', ctrlKey: true, isComposing: true });
  assert.equal((await calls('add_quick_note')).length, 0);
  await page.evaluate(() => { fixture.fail = true; });
  await press('Control+Enter');
  await loc('.capture-error').waitFor();
  assert.match(await field('content').inputValue(), /新插画/);
  await page.evaluate(async () => { fixture.fail = false; fixture.pause = true; await App.refreshCurrentView(); });
  await save();
  await press('Control+Enter');
  await press('Escape');
  assert.equal(await layer.count(), 1);
  assert.equal((await calls('add_quick_note')).length, 2);
  await page.evaluate(() => { fixture.pause = false; fixture.resume(); });
  await layer.waitFor({ state: 'detached' });
  await click('.wb-toast-act');
  await loc('.n-row.pool-found').waitFor();
  assert.equal(await page.evaluate(() => App.projectFilter), 'B');
  assert.equal(await loc('#view-pool img').count(), 0);
  assert.equal((await calls('add_quick_note')).at(-1).boardId, 'b1');
  await open('B');
  assert.equal(await field('content').inputValue(), 'B 项目草稿');
  await field('drafts').selectOption('new');
  assert.equal(await field('content').inputValue(), '');
  assert.equal(await field('project').inputValue(), 'B');
  await field('content').fill('  ');
  await save();
  await loc('.capture-error').waitFor();
  await field('drafts').selectOption('0');
  assert.equal(await field('content').inputValue(), 'B 项目草稿');
  await press('Escape');
  await page.evaluate(() => Capture.open({ projectId: 'B', date: '2024-01-05' }));
  assert.equal(await field('content').inputValue(), '');
  assert.equal(await field('date').innerText(), '2024-01-05');
  await field('content').fill('早期画稿');
  await press('Escape');
  await open('B');
  assert.equal(await field('content').inputValue(), 'B 项目草稿');
  await press('Escape');
  console.log('ok - 分项目草稿、IME、刷新、重试、并发提交与保存后定位');

  await click('.n-row[data-record-id="n4"] [data-act="to-dec"]');
  await click('.n-row[data-record-id="n4"] .tx');
  await save(); // 已转记录直接打开原决定
  await field('original').locator('summary').click();
  await field('original').getByText(/新插画/).waitFor();
  assert.match(await field('original').innerText(), /新插画/);
  assert.equal((await calls('search_notes')).at(-1).noteId, 'n4');
  await field('answer').fill('采用新版插画');
  await field('spawn').uncheck();
  await press('Escape');
  await click('.n-row[data-record-id="n4"] [data-act="to-dec"]');
  assert.equal(await field('answer').inputValue(), '采用新版插画');
  assert.equal(await field('spawn').isChecked(), false);
  await save();
  let action = (await calls('resolve_decision')).at(-1);
  assert.equal(action.spawnTodo, false);
  assert.equal(action.todoTitle ?? null, null);

  await page.evaluate(() => Capture.pending());
  assert.equal(await page.evaluate(() => App.projectFilter), null);
  await checkLayout('pending');
  await click('#dec-list [data-record-id="d1"]');
  assert.match(await loc('#decision-detail').innerText(),/试用前确认最终的切换方式/);
  await click('#decision-detail [data-open]');
  await field('answer').fill('只提供新版，简化维护流程。');
  await field('taskTitle').fill('项'.repeat(201));
  await save();
  await loc('.capture-error').waitFor();
  assert.equal((await calls('resolve_decision')).length, 1);
  await field('taskTitle').fill('移除旧版布局入口');
  await checkLayout('action');
  await field('answer').dispatchEvent('compositionstart');
  await field('answer').dispatchEvent('compositionend');
  await field('answer').dispatchEvent('keydown', { key: 'Enter', ctrlKey: true });
  await field('answer').dispatchEvent('keydown', { key: 'Enter', ctrlKey: true, repeat: true });
  assert.equal((await calls('resolve_decision')).length, 1);
  await page.evaluate(() => { fixture.hold = 'resolve_decision'; });
  await press('Control+Enter');
  await layer.dispatchEvent('keydown', { key: 'Enter', ctrlKey: true });
  await press('Escape');
  assert.equal(await layer.count(), 1);
  assert.equal((await calls('resolve_decision')).length, 2);
  await page.evaluate(() => { fixture.hold = ''; fixture.continueWrite(); });
  await layer.waitFor({ state: 'detached' });
  action = (await calls('resolve_decision')).at(-1);
  assert.equal(action.id, 'd1');
  assert.equal(action.spawnTodo, true);
  assert.equal(action.todoTitle, '移除旧版布局入口');
  await click('.wb-toast-act');
  assert.equal(await loc('.tp-title').innerText(), '移除旧版布局入口');
  assert.equal((await calls('get_todo')).at(-1).id, 't25');
  await press('Escape');
  await loc('#decision-search').fill('简化维护');
  await loc('#dec-list [data-record-id="d1"]').waitFor();
  assert.equal(await loc('#dec-list .decision-row').count(), 1);
  await page.evaluate(() => Capture.pending('A'));
  await loc('#decision-board').selectOption('b1');
  await click('#dec-new');
  assert.equal(await field('project').inputValue(), 'A');
  assert.equal(await field('board').inputValue(), 'b1');
  await field('title').fill('是否采用替换图标？');
  await field('context').fill('保留这份讨论');
  await field('project').selectOption('B');
  await field('board').selectOption('b0');
  await field('more').locator('summary').click();
  await field('source_ref').fill('评审记录');
  await click('.capture-foot [data-close]');
  await loc('#decision-board').selectOption('b0');
  await click('#dec-new');
  assert.equal(await field('title').inputValue(), '');
  await press('Escape');
  await loc('#decision-board').selectOption('b1');
  await click('#dec-new');
  assert.equal(await field('title').inputValue(), '是否采用替换图标？');
  assert.equal(await field('project').inputValue(), 'B');
  assert.equal(await field('board').inputValue(), 'b0');
  assert.equal(await field('context').inputValue(), '保留这份讨论');
  assert.equal(await field('source_ref').inputValue(), '评审记录');
  await page.evaluate(() => { fixture.hold = 'create_decision'; });
  await save();
  await layer.dispatchEvent('keydown', { key: 'Enter', ctrlKey: true });
  assert.equal((await calls('create_decision')).length, 1);
  await page.evaluate(() => { fixture.hold = ''; fixture.continueWrite(); });
  await loc('#dec-list [data-record-id="d4"][aria-current="true"]').waitFor();
  const created = (await calls('create_decision')).at(-1).input;
  assert.equal(created.project_id, 'B');
  assert.equal(created.board_id, 'b0');
  assert.equal(created.source_kind, 'manual');
  await click('#decision-detail [data-drop]');
  await field('answer').fill('无需替换');
  await save();
  assert.equal((await calls('drop_decision')).at(-1).reason, '无需替换');
  console.log('ok - 记录到决定、来源、仅存结论、行动标题、待办定位、自选归属与放弃留痕');

  await page.evaluate(() => Capture.notes());
  await loc('#pool-search').fill('样机');
  await page.waitForFunction(() => !!fixture.release);
  await loc('#pool-search').fill('尺寸');
  await page.waitForFunction(() => document.querySelectorAll('#pool-list .n-row').length === 1);
  await page.evaluate(() => fixture.release());
  assert.match(await loc('#pool-list').innerText(), /尺寸/);
  assert.equal(await loc('#pool-list .n-row').count(), 1);
  await page.evaluate(() => Views.pool.show('notes', 'A', 'older'));
  assert.match(await layer.innerText(), /同名记录/);
  assert.equal((await calls('search_notes')).at(-1).noteId, 'older');
  await press('Escape');
  await page.setViewportSize({ width: 900, height: 600 });
  await page.evaluate(() => {
    document.documentElement.dataset.theme = 'dark';
    fixture.decisions[1].title = 'VFX'.repeat(240);
    fixture.decisions[1].context = '设计说明 '.repeat(300);
    return Capture.pending();
  });
  await checkLayout('dark-pending');
  assert(await loc('.decision-row .decision-question').first().evaluate((el) => el.clientHeight < 70));
  await click('#dec-list [data-record-id="d2"]');
  await click('#decision-detail [data-open]');
  await checkLayout('dark-action');
  assert.equal(await loc('.capture-body').evaluate((el) => el.scrollTop), 0);
  assert(await field('taskTitle').evaluate((el) =>
    el.getBoundingClientRect().bottom <= document.querySelector('.capture-foot').getBoundingClientRect().top));
  await click('.capture-summary .u-clamp-btn');
  assert(await loc('.capture-summary h3').evaluate((el) => el.clientHeight > 100));
  await field('answer').fill('沿用原问题标题');
  await save();
  const unchanged = (await calls('resolve_decision')).at(-1);
  assert.equal(unchanged.spawnTodo, true);
  assert.equal(unchanged.todoTitle ?? null, null);
  await page.evaluate(() => Capture.notes());
  await checkLayout('dark-notes');
  await open('B');
  await checkLayout('dark-capture');
  await press('Escape');

  // 同名任务从灵感池按原 ID 打开，跨年日期不得只显示月日，键盘可回到原行。
  await click('#pool-scope [data-scope="todos"]');
  const target = loc('.row[data-record-id="target"] .pool-task');
  const dates = await page.evaluate(() => [fixture.todos[1].start_date, fixture.todos[1].due_date]);
  assert(dates.every((date) => date.includes('-')));
  const timing = await target.locator('.meta').innerText();
  assert(dates.every((date) => timing.includes(date)));
  assert(await target.locator('.t').evaluate((el) => el.clientHeight <= 50 && el.scrollHeight > el.clientHeight));
  await checkLayout('dark-tasks');
  await target.focus();
  await press('Enter');
  assert.equal((await calls('get_todo')).at(-1).id, 'target');
  assert.match(await loc('.tp-note').innerText(), /任务原文 target/);
  await click('[data-tp="capture"]');
  assert.equal(await field('project').inputValue(), 'A');
  assert.equal(await field('board').inputValue(), 'b0');
  await press('Escape');
  assert.equal(await loc('.task-shade').count(), 1);
  assert(await loc('[data-tp="capture"]').evaluate((el) => el === document.activeElement));
  await press('Escape');
  assert(await target.evaluate((el) => el === document.activeElement));
  assert.equal((await calls('complete_todo')).length, 0);

  // 全局查找允许阅读归档内容，不得转换、落定或放弃。仍可追溯到原始随手记。
  await page.evaluate(() => {
    fixture.notes.push({ id: 'archive-note', project_id: 'old', date: U.todayStr(), content: '旧路线的灵感记录' });
    fixture.decisions.push({ id: 'archive-decision', title: '旧路线要保留吗？', project_id: 'old', status: 'pending',
      created_date: U.todayStr(), source_kind: 'note', source_note_id: 'archive-note' });
  });
  const writes = () => page.evaluate(() => fixture.calls.filter(([k]) =>
    ['resolve_decision', 'drop_decision', 'note_to_decision', 'delete_quick_note', 'create_decision'].includes(k)).length);
  const before = await writes();
  for (const kind of ['随手记', '决定']) {
    await page.evaluate(() => Find.open());
    await loc('#find-query').fill('旧路线');
    await click('#find-items [aria-label="' + kind + '"] [role=option]');
    assert.match(await loc('.capture-archive').innerText(), /归档.*只读/);
    assert.equal(await layer.locator('textarea,[data-save],[data-key=switch]').count(), 0);
    await press('Control+Enter');
    if (kind === '随手记') await field('linked').click();
    assert.equal(await loc('#capture-title').innerText(), '待决定');
    await field('original').locator('summary').click();
    await field('original').getByText(/旧路线的灵感记录/).waitFor();
    await checkLayout('archive');
    await press('Escape');
  }
  assert.equal(await writes(), before);
  // 已打开时项目刚被归档，也不允许从旧表单写入。
  await page.evaluate(() => {
    Capture.decision({ id: 'stale', project_id: 'A', status: 'pending', title: '已打开', created_date: U.todayStr() });
    fixture.projects[0].archived = true;
  });
  await field('answer').fill('未保存结论');
  await save();
  assert.match(await loc('.capture-error').innerText(), /归档.*只读/);
  assert.equal(await writes(), before);
  await press('Escape');
  await page.evaluate(() => { fixture.projects[0].archived = false; });
  console.log('ok - 真实任务面板、同名任务直达、跨年日期、全局搜索归档只读与打开后归档');

  await page.evaluate(() => {
    fixture.notes.length = 0;
    for (let i = 0; i < 500; i++) fixture.notes.push({
      id: 'bulk' + i, date: U.todayStr(), created_at: U.todayStr() + ' 10:00:00', content: '场景交互'.repeat(i % 5 ? 1 : 80),
    });
    return Capture.notes();
  });
  const loadMore = loc('#pool-list').getByRole('button', { name:'加载更多' });
  for (let count=50; count<500; count+=50) {
    assert.equal(await loc('#pool-list .n-row').count(), count);
    await loadMore.click();
    assert.equal((await calls('search_notes')).at(-1).page.cursor.id, 'bulk' + (count-1));
  }
  assert.equal(await loadMore.count(), 0);
  assert.equal(await loc('#pool-list .n-row').count(), 500);
  assert.equal(await loc('#pool-list .u-clamp-btn').count(), 100);
  const firstLong = loc('#pool-list .u-clamp-btn').first();
  await firstLong.click();
  assert.equal(await firstLong.getAttribute('aria-expanded'), 'true');
  assert(await loc('#pool-list .tx').first().evaluate((el) => el.clientHeight > 100));
  await firstLong.click();
  assert.equal(await firstLong.getAttribute('aria-expanded'), 'false');
  assert.equal(await page.evaluate(() => !!window.bad), false);
  assert.deepEqual(errors, []);
  console.log('ok - 慢响应保护、跨日精确定位、亮暗主题、长标题沿用及 500 条记录展开收起');
} finally {
  await browser.close();
}
