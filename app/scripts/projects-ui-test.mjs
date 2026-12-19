#!/usr/bin/env node
/* 项目 / 看板独立回归。通过本地 Playwright 注入 Tauri 内存桩，完全不访问工作台或网络。
   设置 NODE_PATH 指向含 playwright 的目录，CHROME_PATH 可指定系统浏览器。
   用法 node scripts/projects-ui-test.mjs [截图目录] */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
const { chromium } = createRequire(import.meta.url)('playwright');
const ui = fileURLToPath(new URL('../src-ui/', import.meta.url));
const defaultChrome = 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const executablePath = process.env.CHROME_PATH || (fs.existsSync(defaultChrome) ? defaultChrome : undefined);
const shots = process.argv[2];
if (shots) fs.mkdirSync(shots, { recursive: true });

function installMocks() {
  const p1 = { id: 'p1', color: '#3e907b', name: '桌面试用版', description: '确认试用范围，准备周五交付。' };
  const p2 = { id: 'p2', color: '#745398', name: '图标工具', description: '整理各尺寸源文件，校验预览与导出。' };
  const projects = [p1, p2,
    { id: 'p3', color: '#ca942a', name: '新项目探索', description: '探索最小可玩版本。' },
    { id: 'old', color: '#7c879a', name: '早期试验', archived: true },
  ];
  const boards = [
    { id: 'b1', name: '开发', color: '#7483c9', manual_progress: null },
    { id: 'b2', name: '美术', color: '#cf874e', manual_progress: null },
  ];
  const task = (id, title, project_id, status, start, due, done) => ({
    id, title, project_id, board_id: project_id === 'p2' ? 'b2' : 'b1', status,
    sort_order: Number(id.slice(1)), created_at: U.D(-3) + ' 13:15:00',
    start_date: start == null ? null : U.D(start), due_date: due == null ? null : U.D(due),
    done: status === 'done', done_at: done == null ? null : U.D(done) + ' 17:30:00',
  });
  const tasks = [
    task('t1', '提交试用包', 'p1', 'doing', 0, 2),
    task('t2', '提交试用包', 'p2', 'todo', 0, 6),
    task('t3', '整理测试反馈', 'p1', 'todo', 0, 1),
    task('t4', '核对快捷键', 'p1', 'todo', null, null),
    task('t5', '检查导出目录', 'p1', 'done', -3, null, -1),
    task('t6', '首轮启动测试', 'p1', 'done', -25, null, -21),
    task('t7', '复核小尺寸图标', 'p2', 'doing', -2, -1),
    task('t8', '旧版说明', 'old', 'todo', 1, null),
    task('t9', '更新图标源文件', 'p2', 'done', -5, null, -2),
  ];
  tasks[0].note = '安装已验证，还要核对首次启动的图标。';
  // 模拟升级前已指派和关联会话的任务。旧字段不能导致额外请求或阻塞三态切换。
  tasks[1].assigned_agent_id = 'a1';
  tasks[3].assigned_agent_id = 'a1';
  tasks[3].session_id = 'old-session';
  const records = [
    { id:'n1', project_id:'p1', content:'试用范围已确认，下一步复核导出文件。', date:U.D(0), created_at:U.D(0)+' 16:30:00' },
    { id:'n2', project_id:'p1', content:'是否保留旧版布局？', date:U.D(-1), created_at:U.D(-1)+' 10:12:00' },
  ];
  const decisions = [{id:'d1', project_id:'p1', title:'是否保留旧版布局？', status:'pending', source_note_id:'n2'}];
  const folders = [
    {id:'f', project_id:'p1', name:'交付资料'},
    {id:'f2', parent_id:'f', project_id:'p1', name:'归档'},
    {id:'f3', parent_id:'f2', project_id:'p1', name:'旧测试记录'},
  ];
  window.retiredCalls = [];
  const calls = window.calls = [];
  window.fixture = { projects, boards, tasks, decisions, records, folders };
  window.Views.pano = { render: async () => true };
  window.Views.settings = { render: async () => true };
  window.TaskPanel = {
    isOpen: () => false, refresh: () => {},
    create: (opts) => calls.push(['open-create', opts]),
    open: (t) => calls.push(['open-task', t.id]),
  };
  window.Capture = {
    open: (opts) => calls.push(['open-capture', opts]),
    note: (n) => calls.push(['note', n.id]),
    decision: (d) => calls.push(['decision', d.id]),
    notes: (id) => calls.push(['notes', id]),
    pending: (id) => calls.push(['pending', id]),
  };
  const scoped = (xs, id) => xs.filter((x) => !id || x.project_id === id);
  const invoke = async (name, args) => {
    if (/agent|dispatch|approval|^pi_/.test(name)) window.retiredCalls.push(name);
    const find = (id) => tasks.find((t) => t.id === id);
    switch (name) {
      case 'get_setting': return null;
      case 'set_setting': return true;
      case 'get_change_revision': return 1;
      case 'list_plugins': return [];
      case 'list_boards': return boards;
      case 'list_boards_progress': return boards.map((b) => ({...b, pct: 40, manual:false}));
      case 'list_projects': return projects;
      case 'create_project':
        calls.push([name, args.name]);
        projects.push({id:'p4',name:args.name,color:args.color});
        return projects.at(-1);
      case 'archive_project': {
        calls.push([name,args.id,args.archived]);
        const p = projects.find((x) => x.id === args.id);
        p.archived = args.archived;
        return p;
      }
      case 'get_project_materials': return {
        folders: args.projectId ? scoped(folders, args.projectId) : folders.filter(f => !f.parent_id),
        links: args.projectId === 'p1' ? [{id:'l1', folder_id:'f', title:'试用说明', url:'https://example.invalid/demo'}] : [],
      };
      case 'search_notes': return scoped(records, args.projectId);
      case 'list_decisions': return scoped(decisions, args.projectId).filter((d) => !args.status || args.status === d.status);
      case 'list_todos_range': {
        const visible = scoped(tasks, args.projectId).filter((x) => !x.deleted && (!args.boardId || x.board_id === args.boardId));
        if (window.delayP1 && args.projectId === 'p1') await new Promise((resolve) => { window.unblock = resolve; });
        return structuredClone(visible);
      }
      case 'list_milestones': return [{id:'m1',title:'交付首版',board_id:args.boardId,phase:'试用',target_date:U.D(2)}];
      case 'create_todo':
        calls.push([name, args.input]);
        tasks.push({id:'new',status:'todo',done:false,sort_order:100, ...args.input});
        return tasks.at(-1);
      case 'create_milestone':
        if (window.delayMilestone) await new Promise((resolve) => { window.saveMilestone = resolve; });
        calls.push([name, args.input]);
        return args.input;
      case 'delete_todo':
      case 'restore_todo':
        if (name === 'delete_todo' && args.expected?.id !== args.id) throw Error('删除缺少快照');
        calls.push([name, args.id]);
        find(args.id).deleted = name === 'delete_todo';
        return find(args.id);
      case 'set_todo_status':
      case 'complete_todo': {
        calls.push([name, structuredClone(args)]);
        const t = find(args.id);
        if (!args.expected || args.expected.id !== t.id) throw Error('缺少快照');
        const target = name === 'set_todo_status' ? args.status : (args.done ? 'done' : 'todo');
        if (window.completeBeforeWrite) {
          window.completeBeforeWrite = false;
          Object.assign(t, {status:'done', done:true, done_at:'2025-01-02 12:00:00'});
        }
        if (t.status === target) return {task: structuredClone(t), applied: false};
        if (args.expected.status !== t.status) throw Error('任务已被更新');
        t.status = target;
        t.done = t.status === 'done';
        t.done_at = t.done ? U.todayStr() + ' 11:00:00' : null;
        return {task: structuredClone(t), applied: true};
      }
      case 'schedule_todo':
        if (args.expected?.id !== args.id) throw Error('排期缺少快照');
        calls.push([name, structuredClone(args)]);
        find(args.id).start_date = args.date;
        return find(args.id);
      case 'reorder_todos':
        for (const pos of args.order) {
          if (Object.keys(pos).sort().join(',') !== 'board_id,id,project_id,sort_order' ||
              pos.sort_order !== find(pos.id).sort_order) throw Error('排序缺少原位次');
        }
        calls.push([name, structuredClone(args)]);
        args.order.forEach(({id}, i) => { find(id).sort_order = i; });
        return null;
      default: throw new Error('测试不允许调用 ' + name);
    }
  };
  window.__TAURI__ = { core:{invoke}, event:{listen:async () => {}} };
}

const browser = await chromium.launch({executablePath, headless:true});
try {
  const page = await browser.newPage({viewport:{width:1180,height:800}, timezoneId:'Asia/Shanghai'});
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  await page.route('**/*', (route) => route.abort());
  const html = fs.readFileSync(path.join(ui, 'index.html'), 'utf8');
  await page.setContent(html.replace(/<script [^>]*><\/script>|<link rel="stylesheet"[^>]*>/g, ''));
  for (const [, href] of html.matchAll(/<link rel="stylesheet" href="([^"]+)"/g)) {
    const file = path.join(ui, href);
    if (fs.existsSync(file)) await page.addStyleTag({path:file});
  }
  for (const file of ['util', 'icons', 'api', 'dialog', 'revision', 'workspace', 'catalog', 'app', 'views/board', 'views/project']) {
    await page.addScriptTag({path:path.join(ui, 'js', file + '.js')});
  }
  await page.evaluate(installMocks);
  await page.evaluate(() => document.dispatchEvent(new Event('DOMContentLoaded')));
  const el = (selector) => page.locator(selector);
  const click = (s) => el(s).click();
  const snap = async (id) => {
    if (shots) await page.screenshot({animations:'disabled', path:path.join(shots, id + '.png')});
  };
  async function measure() {
    const bad = await page.evaluate(() =>
      [...document.querySelectorAll('.main > .content, .view.active .page, .p-card, .pj-task, .kcol, .kb-card, .folder-h, .link-row')]
        .filter((e) => e.offsetWidth > 0 && e.scrollWidth > e.clientWidth + 2)
        .map((e) => [e.className, e.clientWidth, e.scrollWidth]));
    assert.deepEqual(bad, []);
    assert.deepEqual(errors, []);
  }
  const last = () => page.evaluate(() => window.calls.at(-1));
  const assertMove = async (id, from, to) => {
    const [name, args] = await last();
    assert.equal(name, 'set_todo_status');
    assert.deepEqual([args.id, args.expected.id, args.expected.status, args.status], [id,id,from,to]);
    assert(args.expected.title && args.expected.project_id);
  };
  const task = (id) => `.kb-card[data-todo-id="${id}"]`;
  const project = (id) => `.p-card[data-project-id="${id}"] [data-act="open"]`;
  const choose = (id) => el('#proj-switch').selectOption(id);
  const size = (width, height) => page.setViewportSize({width, height});
  await page.waitForFunction(() => !!window.App?.catalog.projects.length);
  await click('.nav[data-view="project"]');
  await el(project('p1')).waitFor();
  assert.equal(await el('#proj-grid .p-card').count(), 3);
  assert.equal(await el('#proj-arch-grid .p-card').count(), 1);
  assert.match(await el('#proj-grid').innerText(), /逾期 1 项/);
  assert.match(await el('#proj-grid').innerText(), /检查导出目录/);
  assert.match(await el('#proj-grid').innerText(), /安装已验证/);
  await measure();
  await snap('projects-1180');
  await click('#proj-grid-wrap .phead button');
  await el('#proj-new-name').fill('游戏原画');
  await el('#proj-new-name').press('Escape');
  assert.equal(await el('#proj-new-name').isVisible(), false);
  await click('#proj-grid-wrap .phead button');
  assert.equal(await el('#proj-new-name').inputValue(), '游戏原画');
  await el('#proj-new-name').press('Enter');
  await el(project('p4')).waitFor();
  assert.deepEqual(await last(), ['create_project', '游戏原画']);
  await click('#wb-toast button');
  assert.equal(await el('#proj-title').innerText(), '游戏原画');
  await click('#proj-back');
  await click('[data-project-id="p1"] [data-task="t1"]');
  assert.deepEqual(await last(), ['open-task', 't1']);
  await click('[data-project-id="p1"] .pj-due');
  assert.deepEqual(await last(), ['open-task', 't3']);
  await click(project('p1'));
  await el('#proj-detail .pj-task').first().waitFor();
  await measure();
  await snap('project-1180');
  await click('.pj-decision');
  assert.deepEqual(await last(), ['decision','d1']);
  await click('.pj-decisions [data-act="all"]');
  assert.deepEqual(await last(), ['pending', 'p1']);
  await click('.pj-more-notes');
  assert.deepEqual(await last(), ['notes', 'p1']);
  await el('button.pj-note').first().click();
  assert.deepEqual(await last(), ['note','n1']);
  await click('#proj-note-add-btn');
  assert.equal((await last())[1].projectId, 'p1');
  await click('#proj-todo-add-btn');
  assert.deepEqual(await last(), ['open-create', {projectId:'p1', boardId:null, startDate:null}]);
  assert.equal(await el('.folder-c').count(), 3);
  assert.equal(await el('.folder-c .folder-c .folder-c [data-act="add-sub"]').count(), 0);
  await el('.pj-folder-name').first().click();
  assert.equal(await el('.pj-folder-name:visible').count(), 1);
  await page.evaluate(() => window.App.refreshCurrentView());
  assert.equal(await el('.pj-folder-name:visible').count(), 1);
  await el('.pj-folder-name').first().click();
  await click('.pj-task[data-todo-id="t1"] .pj-open-task');
  assert.deepEqual(await last(), ['open-task','t1']);
  await click('#proj-actions [data-act="board"]');
  await el(task('t1')).waitFor();
  assert.match(await el(task('t1')+' .kb-progress').innerText(), /安装已验证/);
  assert.equal(await el(task('t2')).count(), 0);
  await el('.kb-scope').selectOption('b1');
  await el('#mile-add-btn').waitFor();
  assert.equal(await el('.kb-card .kb-assign, .kb-card [data-act="agent"]').count(), 0);
  await snap('board-scoped');
  await el('#kb-todo-input').fill('本项目草稿');
  await el('.kb-scope').selectOption('b2');
  await el('.kcol-empty').first().waitFor();
  assert.equal(await el('#kb-todo-input').inputValue(), '');
  await el('.kb-scope').selectOption('b1');
  await el(task('t1')).waitFor();
  assert.equal(await el('#kb-todo-input').inputValue(), '本项目草稿');
  await el('#kb-todo-input').press('Enter');
  await el(task('new')).waitFor();
  assert.deepEqual(await last(), ['create_todo', { title:'本项目草稿', board_id:'b1', project_id:'p1' }]);
  assert.equal(await page.evaluate(() => document.activeElement.id), 'kb-todo-input');
  // 提交被延迟时切换板块，旧草稿只提交一次，当前板块的新输入保留。
  await page.evaluate(() => { window.delayMilestone = true; });
  await click('#mile-add-btn');
  await el('#mile-input').fill('新里程碑');
  await el('#mile-input').press('Enter');
  await page.waitForFunction(() => !!window.saveMilestone);
  await el('.kb-scope').selectOption('b2');
  await el('.kcol-empty').first().waitFor();
  await click('#mile-add-btn');
  await el('#mile-input').fill('美术进度');
  await page.evaluate(() => { window.delayMilestone = false; window.saveMilestone(); });
  assert.deepEqual(await last(), ['create_milestone', {board_id:'b1',title:'新里程碑'}]);
  await el('.kb-scope').selectOption('b1');
  await el(task('t1')).waitFor();
  assert.equal(await el('#mile-input').inputValue(), '');
  await el('.kb-scope').selectOption('b2');
  await el('.kcol-empty').first().waitFor();
  assert.equal(await el('#mile-input').inputValue(), '美术进度');
  await el('.kb-scope').selectOption('');
  await choose('');
  await el(task('t2')).waitFor();
  assert.equal(await el('#mile-add-btn').isVisible(), false);
  assert.equal(await el('#board-progress-btn').isVisible(), false);
  assert.equal(await el(task('t8')).count(), 0);
  await measure();
  await snap('board-1180');
  await click(task('t2')+' [data-act="open"]');
  assert.deepEqual(await last(), ['open-task','t2']);
  assert.equal(await el(task('t2')+' [data-act="move"]').innerText(),'开始');
  await click(task('t2')+' [data-act="move"]');
  await el('.kcol[data-status="doing"] '+task('t2')).waitFor();
  await assertMove('t2','todo','doing');
  assert.equal(await page.evaluate(() => window.fixture.tasks.find((t) => t.id==='t2').project_id),'p2');
  await click(task('t2')+' [data-act="more"]');
  await click(task('t2')+' [data-act="return"]');
  await el('.kcol[data-status="todo"] '+task('t2')).waitFor();
  await assertMove('t2','doing','todo');
  assert.equal(await el('.dlg-overlay').count(),0);
  assert.equal(await page.evaluate(() => fixture.tasks.find(t => t.id==='t2').assigned_agent_id),'a1');
  await click(task('t2')+' [data-act="more"]');
  await click(task('t3')+' [data-act="more"]');
  assert.equal(await el('.kb-card .kb-assign, .kb-card [data-act="agent"], .kb-card [data-act="result"]').count(),0);
  await el(task('t3')+' [data-act="down"]').press('Enter');
  assert.equal((await last())[0], 'reorder_todos');
  await click(task('t3')+' [data-act="schedule"]');
  const tomorrow = await page.evaluate(() => U.D(1));
  await el('.dlg-overlay input').fill(tomorrow);
  await click('.dlg-overlay [data-act="ok"]');
  const [scheduleCommand, schedule] = await last();
  assert.equal(scheduleCommand, 'schedule_todo');
  assert.deepEqual([schedule.id, schedule.date, schedule.expected.id, schedule.expected.start_date],
    ['t3', tomorrow, 't3', await page.evaluate(() => U.D(0))]);
  await click('.k-fold');
  assert.equal(await el(task('t6')).count(), 1);
  // 拖拽时的外部刷新不能替换被拖动的 DOM，松手后恢复同步。
  await page.evaluate(async () => {
    window.dragItem = document.querySelector('.kb-card[data-todo-id="t4"]');
    window.transfer = new DataTransfer();
    window.dragItem.dispatchEvent(new DragEvent('dragstart', {dataTransfer:window.transfer}));
    await window.App.refreshCurrentView();
  });
  assert.equal(await page.evaluate(() => window.dragItem.isConnected), true);
  await page.evaluate(() => {
    const target = document.querySelector('.kcol[data-status="doing"] .kcol-b');
    target.dispatchEvent(new DragEvent('drop', {dataTransfer:window.transfer,cancelable:true}));
    window.dragItem.dispatchEvent(new DragEvent('dragend', {dataTransfer:window.transfer}));
  });
  await el('.kcol[data-status="doing"] '+task('t4')).waitFor();
  await assertMove('t4','todo','doing');
  await click(task('t4')+' [data-act="move"]');
  await assertMove('t4','doing','done');
  await el('.kcol[data-status="done"] '+task('t4')).waitFor();
  assert.deepEqual(await page.evaluate(() => {
    const {assigned_agent_id,session_id} = fixture.tasks.find(t => t.id === 't4');
    return [assigned_agent_id,session_id];
  }), ['a1','old-session']);
  assert.deepEqual(await page.evaluate(() => window.retiredCalls),[]);
  await size(900,600);
  await page.evaluate(() => { document.documentElement.dataset.theme = 'dark'; });
  await measure();
  await snap('board-dark-900');
  await click(task('t3')+' [data-act="delete"]');
  await el(task('t3')).waitFor({state:'detached'});
  await click('#wb-toast button');
  await el(task('t3')).waitFor();
  assert.deepEqual(await last(), ['restore_todo','t3']);
  await page.evaluate(() => { window.completeBeforeWrite = true; });
  await click(task('t2')+' .cb');
  await el('.kcol[data-status="done"] '+task('t2')).waitFor();
  const [command, data] = await last();
  assert.deepEqual([command,data.id,data.done,data.expected.status],['complete_todo','t2',true,'todo']);
  assert.equal(await page.evaluate(() => fixture.tasks.find(t=>t.id==='t2').done_at),'2025-01-02 12:00:00');
  await click(task('t2')+' .cb');
  await el('.kcol[data-status="todo"] '+task('t2')).waitFor();
  assert.equal((await last())[1].done,false);
  await click('.nav[data-view="project"]');
  await click(project('old'));
  assert.equal(await el('#proj-todo-add-btn').isVisible(), false);
  assert.equal(await el('#proj-detail .pj-task button').count(), 0);
  await click('#proj-actions [data-act="archive"]');
  assert.deepEqual(await last(), ['archive_project', 'old', false]);
  await el('#proj-todo-add-btn').waitFor();
  assert.equal(await el('#proj-switch').inputValue(), 'old');
  await click('#proj-actions [data-act="archive"]');
  assert.deepEqual(await last(), ['archive_project', 'old', true]);
  assert.equal(await el('#proj-todo-add-btn').isVisible(), false);
  assert.equal(await el('#proj-switch').inputValue(), '');
  await click('#proj-back');
  await el(project('p1')).waitFor();

  // 过期 A 响应晚于 B，不应把 A 的任务画到 B。
  await page.evaluate(() => { window.delayP1 = true; window.App.openProject('p1'); });
  await page.waitForFunction(() => !!window.unblock);
  await page.evaluate(() => window.App.openProject('p2'));
  await page.evaluate(() => { window.delayP1 = false; window.unblock(); });
  assert.equal(await el('#proj-title').innerText(), '图标工具');
  assert.equal(await el('#proj-detail [data-todo-id="t1"]').count(), 0);
  await measure();
  await page.evaluate(() => {
    const malicious = 'A'.repeat(280) + '<img src=x onerror=alert(1)>';
    window.fixture.tasks[1].title = malicious;
    window.fixture.projects[1].name = malicious;
    window.fixture.projects[1].description = malicious;
    window.fixture.folders[0].name = malicious;
    window.fixture.records[0].content = malicious;
  });
  for (const [w,h] of [[900,600],[1180,800],[1440,900]]) {
    await size(w,h);
    await page.evaluate(() => window.App.openProject(null));
    await measure();
    await page.evaluate(() => window.App.openProject('p1'));
    await measure();
    await page.evaluate(() => window.App.openProject('p2'));
    await measure();
    await page.evaluate(() => window.App.switchView('board'));
    await measure();
    assert.equal(await el('#view-project img, #view-board img').count(), 0);
  }
  await page.evaluate(async () => {
    window.fixture.boards.length = 0;
    window.fixture.tasks.length = 0;
    await App.refreshCurrentView();
  });
  assert.match(await el('#board-sub').innerText(), /无需板块/);
  assert.equal(await el('#mile-add-btn').isVisible(), false);
  assert.equal(await el('#board-progress-btn').isVisible(), false);
  await el('#kb-todo-input').fill('试玩记录');
  await el('#kb-todo-input').press('Enter');
  await el(task('new')).waitFor();
  assert.deepEqual(await last(), ['create_todo',{title:'试玩记录',board_id:null,project_id:'p2'}]);
  await click('.kb-manage');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'board-new-name');
  assert.deepEqual(errors, []);
  assert.deepEqual(await page.evaluate(() => window.retiredCalls),[]);
  console.log('projects-ui-test: project, task, board, legacy tasks, draft, race and layout checks passed');
} catch (e) {
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser.close();
}
