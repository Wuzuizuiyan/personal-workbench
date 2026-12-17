/**
 * 桌面试用数据。只走 stdio MCP，命令行入口每次均新建隔离目录。
 * node scripts/desktop-fixture.mjs [path-to-workbench.exe]
 * 嵌入测试时由调用端提供已经通过隔离探针的 invoke(name, args)。
 */
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { assertBinarySupportsIsolation, isolatedWorkspace, startupIsolationChecks } from './isolation.mjs';

const shanghaiToday = () => new Intl.DateTimeFormat('sv-SE', {
  timeZone: 'Asia/Shanghai', year: 'numeric', month: '2-digit', day: '2-digit',
}).format(new Date());

/** 返回项目、板块、任务、决定、随手记、里程碑的真实 id，测试无需靠标题猜测目标。 */
export async function seedDesktop(invoke, today = shanghaiToday()) {
  return populate(invoke, today, true);
}

async function populate(invoke, today, withBoards) {
  const base = Date.parse(today + 'T00:00:00Z');
  const day = delta => new Date(base + delta * 86400000).toISOString().slice(0, 10);
  assert.ok(Number.isFinite(base) && day(0) === today, 'today 应是有效的 YYYY-MM-DD');
  // 额外防止调用方重复灌入。主隔离闸由 CLI 或嵌入测试的调用方负责。
  for (const [name, args] of [
    ['list_projects', { include_archived: true }], ['list_boards', { include_archived: true }],
    ['list_todos', { include_backlog: true }], ['list_decisions', {}], ['search_notes', {}],
  ]) {
    const data = await invoke(name, args);
    assert.ok(Array.isArray(data.items) && data.items.length === 0, '需要全新的隔离工作区，预检未通过 ' + name);
  }
  const projects = {}, boards = {}, todos = {}, decisions = {}, notes = {}, milestones = {};
  const save = async (group, key, tool, args) => {
    const item = await invoke(tool, args);
    assert.ok(item?.id, tool + ' 未返回 id');
    group[key] = item.id;
    return item.id;
  };
  for (const [key, name, color, description] of [
    ['harbor', '雾港来信', '#327665', '驾着小船穿过晨雾，在退潮前把信送到群岛的每一座灯塔。'],
    ['garden', '折光庭院', '#8668A0', '旋转玻璃温室里的镜片，用一束阳光唤醒沉睡的种子。'],
    ['kite', '纸鸢工坊', '#BA723B', '把竹篾、彩纸和尾穗拼成风筝，在山谷里试飞。'],
  ]) await save(projects, key, 'create_project', { name, color, description });

  if (withBoards) {
    for (const [key, name, color] of [
      ['design', '策划', '#327665'], ['code', '程序', '#5279A4'],
      ['art', '美术', '#BD714E'], ['sound', '音效', '#876E9E'],
    ]) await save(boards, key, 'create_board', { name, color });
    for (const [key, title, offset, phase] of [
      ['code', '雾港首航试玩版', 3, '首次试玩'], ['design', '温室前三关贯通', 5, '首次试玩'],
      ['art', '纸鸢春季图样定稿', 9, '美术定稿'],
    ]) await save(milestones, key, 'create_milestone', {
      board_id: boards[key], title, target_date: day(offset), phase,
    });
  }

  const where = (project, board) => ({
    project_id: projects[project], ...(withBoards && { board_id: boards[board] }),
  });
  const task = (key, project, board, title, note, start, due) => save(todos, key, 'create_todo', {
    ...where(project, board), title, note,
    ...(start != null && { start_date: day(start) }), ...(due != null && { due_date: day(due) }),
    ...(milestones[board] && { milestone_id: milestones[board] }),
  });
  const note = (key, project, board, content, offset) => save(notes, key, 'add_quick_note', {
    ...where(project, board), date: day(offset), content,
  });

  await task('secondary', 'garden', 'design', '复核温室的折射路线', '先遮住提示，看看第二面镜子能否自然引导视线。', 0);
  await invoke('set_todo_status', { id: todos.secondary, status: 'doing' });
  await note('harbor', 'harbor', 'design', '信封上的邮戳能让玩家一眼认出上一座岛。可以把它们串成一条航线。', -1);
  await save(decisions, 'harbor', 'create_decision', {
    source_note_id: notes.harbor, title: '回港后要展示航线吗？',
    context: '直接展示地图能看出送信的路程。只展示邮戳，结尾会更安静。',
  });
  // 宿主 updated_at 只精确到秒。保证两次开始工作和两条决定顺序都明确。
  const firstWrite = performance.now();
  await task('resume', 'harbor', 'code', '打磨渡船靠岸手感', '靠岸前的减速已调好。接下来用手柄逆流入港，检查船尾是否碰岸。', 0, 2);
  await task('ready', 'kite', 'art', '绘制燕形风筝尾穗', '试一组长短不同的飘带，缩小后检查轮廓。', 0, 4);
  await task('done', 'harbor', 'sound', '剪辑码头的清晨环境音', '留下第一声汽笛，压低远处海鸟的音量。', 0);
  await invoke('complete_todo', { id: todos.done });

  // 第一份试玩包昨天开工，今天只出现在截止提醒里。另一个项目有同名任务和同日多项截止。
  await task('due', 'harbor', 'code', '提交试玩包', '核对 Windows 版存档兼容性，附上手柄操作说明。', -1, 0);
  await task('twin', 'garden', 'design', '提交试玩包', '只开放前三间温室，在结尾放入反馈入口。', 2, 5);
  await task('review', 'garden', 'design', '整理第一轮解谜反馈', '标注玩家停留最久的房间。', 3, 5);
  await task('tomorrow', 'harbor', 'code', '验证潮汐切换时的存档', '分别在涨潮和退潮前离开码头，再读档。', 1, 3);
  await task('backlog', 'harbor', 'sound', '采集不同材质的脚步声', '石阶、木栈道与潮湿的沙滩各做一组。');
  await task('gardenIdea', 'garden', 'design', '尝试双光源谜题', '观察两束光线重叠后是否仍能分清方向。');
  await task('kiteIdea', 'kite', 'art', '补一组雨燕纹样', '从侧面试两种翅尖轮廓。');
  for (const [key, project, board, title, description, offset] of [
    ['pier', 'harbor', 'code', '接通灯塔投递流程', '信件送达后，灯塔按投递顺序亮起。', -1],
    ['glass', 'garden', 'design', '跑通第一间温室', '第一关只保留一面能转动的镜子。', -2],
    ['paper', 'kite', 'art', '完成竹骨配色小样', '深色竹篾在蓝天下轮廓更清楚。', -3],
  ]) {
    await task(key, project, board, title, description, offset);
    await invoke('complete_todo', { id: todos[key], done_at: day(offset) + ' 17:20:00' });
  }
  await note('garden', 'garden', 'design', '镜面旋转的最后几度最难对准。试一下靠近刻度时自动吸附。', -2);
  await note('kite', 'kite', 'art', '燕尾分叉再深一些，远看会更像一只停在风里的鸟。', -1);
  await note('sound', 'harbor', 'sound', '潮水退到木桩下方时，给环境音留一拍空白，灯塔的钟声会更清楚。', 0);
  await note('motion', 'harbor', 'code', '逆流靠岸时船头已经稳定，船尾还会轻轻擦到栈桥。', 0);
  for (const [offset, content] of [
    [-2, '第一间温室可以从入口一路走到出口了。去掉箭头后，玻璃上的反光足够引导玩家找到镜子。'],
    [-1, '第一封信已经送到了灯塔。回港时，亮起来的灯比文字提示更能让人记住这段路。下一次试航重点检查靠岸手感。'],
  ]) await invoke('write_report_section', { period_type: 'day', period_key: day(offset), content });

  const remaining = 1010 - (performance.now() - firstWrite);
  if (remaining > 0) await delay(remaining);
  await save(decisions, 'garden', 'create_decision', {
    source_note_id: notes.garden, title: '镜片旋转需要吸附吗？',
    context: '手柄微调比较费力。可以让镜片靠近刻度时吸附，也可以增加一个慢速旋转键。',
  });
  await invoke('set_todo_status', { id: todos.resume, status: 'doing' });
  return { today, projects, boards, todos, decisions, notes, milestones };
}

// 单连接按序发请求。readline 在 UTF-8 字符跨缓冲区时仍能完整解析中文结果。
export async function withMcp(exe, ws, run) {
  assertBinarySupportsIsolation(exe, ws);
  const child = spawn(exe, ['--mcp'], { cwd: ws.root, env: ws.env, windowsHide:true, stdio: ['pipe', 'pipe', 'inherit'] });
  const reader = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const lines = reader[Symbol.asyncIterator]();
  let sequence = 0, failure;
  const fail = err => { failure = err; reader.close(); };
  child.on('error', fail);
  child.stdin.on('error', fail);
  const write = msg => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...msg }) + '\n');
  const request = async (method, params) => {
    const id = ++sequence;
    const timer = setTimeout(() => fail(new Error('MCP 请求超时 ' + method)), 30000);
    try {
      write({ method, params, id });
      for (;;) {
        const { value, done } = await lines.next();
        if (done || failure) throw failure || new Error('MCP 在返回结果之前退出');
        const response = JSON.parse(value);
        if (response.id !== id) continue;
        if (response.error) throw new Error(response.error.message);
        return response.result;
      }
    } finally { clearTimeout(timer); }
  };
  try {
    await request('initialize', {
      protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'desktop-fixture', version: '1' },
    });
    write({ method: 'notifications/initialized' });
    const names = new Set((await request('tools/list', {})).tools.map(t => t.name));
    const invoke = async (name, args) => {
      const result = await request('tools/call', { name, arguments: args });
      if (result.isError) throw new Error(name + ' ' + JSON.stringify(result.content));
      return result.structuredContent ?? JSON.parse(result.content.find(p => p.type === 'text').text);
    };
    return await run(invoke, names);
  } finally {
    reader.close();
    child.stdin.end();
    setTimeout(() => child.kill(), 1500).unref();
  }
}

async function cli() {
  if (process.argv.length > 3) throw new Error('用法 node scripts/desktop-fixture.mjs [path-to-workbench.exe]');
  const exe = process.argv[2] ? resolve(process.argv[2])
    : fileURLToPath(new URL('../src-tauri/target/debug/workbench.exe', import.meta.url));
  const ws = isolatedWorkspace('wb-desktop-');
  const probe = assertBinarySupportsIsolation(exe, ws);
  await withMcp(exe, ws, async (invoke, tools) => {
    for (const check of startupIsolationChecks(ws, probe)) assert.ok(check.cond, check.name);
    const hasBoards = tools.has('create_board');
    if (!hasBoards) console.error('旧版 MCP 无 create_board，本次跳过板块和里程碑。');
    const ids = await populate(invoke, shanghaiToday(), hasBoards);
    const { today, todos } = ids;
    const { todos: scheduled } = await invoke('get_day', { date: today });
    assert.deepEqual(scheduled.map(t => t.status).sort(), ['doing','doing','done','todo']);
    const active = scheduled.filter(t => t.status === 'doing').sort((a,b) => b.updated_at.localeCompare(a.updated_at));
    assert.ok(active[0].updated_at > active[1].updated_at && active[0].id === todos.resume);
    assert.ok(active[0].title.length <= 16 && active[0].note);
    assert.equal((await invoke('list_projects', {})).items.length, 3);
    assert.equal((await invoke('list_boards', {})).items.length, hasBoards ? 4 : 0);
    assert.equal((await invoke('list_milestones', {})).items.length, hasBoards ? 3 : 0);
    assert.equal((await invoke('list_backlog', {})).items.length, 3);
    const pending = (await invoke('list_decisions', { status: 'pending' })).items;
    assert.deepEqual(pending.map(d => d.id), [ids.decisions.harbor, ids.decisions.garden]);
    assert.equal(pending[0].project_id, ids.projects.harbor);
    assert.equal(pending[0].source_note_id, ids.notes.harbor);
    const notes = (await invoke('search_notes', {})).items;
    assert.equal(notes.length, 5);
    for (const key of ['harbor', 'garden']) {
      const original = notes.find(n => n.id === ids.notes[key]);
      const report = await invoke('read_report', { period_type: 'day', period_key: original.date });
      assert.ok(report.layer_b.length === 1 && report.layer_b[0].content);
    }
    if (tools.has('get_work_focus')) {
      const focus = await invoke('get_work_focus', { date: today, days: 7 });
      assert.deepEqual(focus.doing.map(t => t.id), [todos.resume, todos.secondary]);
      assert.deepEqual(focus.deadlines.filter(t => t.due_date === today).map(t => t.id), [todos.due]);
      const twin = focus.deadlines.find(t => t.id === todos.twin);
      assert.ok(twin && twin.project_id === ids.projects.garden && twin.title === focus.deadlines[0].title);
      assert.equal(focus.deadlines.filter(t => t.due_date === twin.due_date).length, 2);
    }
    console.log(JSON.stringify({ workspace: ws.root, ...ids }, null, 2));
  });
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  cli().catch(err => { console.error(err.message); process.exitCode = 1; });
}
