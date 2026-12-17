/**
 * 临时探针（跑完保留，不属常规测试链）：复现「全景页点击『开发』板块 → 板块视图无待办」的数据层链路。
 *
 * 步骤：
 *   1. 临时目录 + `gui-seed.mjs` 造数（同一 exe、独立 WORKBENCH_DB_PATH，不碰真实库）
 *   2. spawn 第二个 `workbench.exe --mcp` 进程逐条断言（全部经 MCP 工具，不直连 SQLite）
 *
 * 断言对齐 GUI board.js::renderKanban 的实际调用：
 *   listTodosRange('2000-01-01','2100-01-01', boardId, true, currentProjectId)
 *   → MCP list_todos {from,to,board_id,include_backlog,project_id}（同 domain::todos::list_range）
 *
 * 用法：node scripts/mcp-board-probe.mjs [path-to-workbench.exe]
 */
import { spawn } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const exe = process.argv[2] || resolve(__dirname, '../src-tauri/target/debug/workbench.exe');
const seedScript = resolve(__dirname, 'gui-seed.mjs');

const tmp = mkdtempSync(join(tmpdir(), 'wb-board-probe-'));
const dbPath = join(tmp, 'test.db');

const pad = (n) => String(n).padStart(2, '0');
const todayStr = (() => {
  const d = new Date();
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
})();

let passed = 0;
let failed = 0;
const check = (label, cond, actual, raw) => {
  if (cond) {
    passed++;
    console.log(`  ✓ ${label}；实际：${actual}`);
  } else {
    failed++;
    console.error(`  ✗ ${label}；实际：${actual}`);
    if (raw !== undefined) console.error(`    完整响应：\n${JSON.stringify(raw, null, 2)}`);
  }
};
const titles = (arr) => arr.map((t) => `${t.title}(${t.start_date ?? 'backlog'})`).join(' / ');

// ---- 1. 造数：shell 调用 gui-seed.mjs（其内部 spawn 自己的 --mcp 进程） ----
function runSeed() {
  return new Promise((resolveP, reject) => {
    const p = spawn(process.execPath, [seedScript, dbPath, exe], { stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    let err = '';
    p.stdout.on('data', (c) => { out += c.toString('utf8'); });
    p.stderr.on('data', (c) => { err += c.toString('utf8'); });
    const killer = setTimeout(() => { p.kill(); reject(new Error('gui-seed 超时（120s）')); }, 120000);
    p.on('close', (code) => {
      clearTimeout(killer);
      if (code !== 0 || !out.includes('SEED_RESULT=OK')) {
        reject(new Error(`gui-seed 退出码 ${code}\nstdout:\n${out}\nstderr:\n${err}`));
      } else {
        resolveP(out.trim());
      }
    });
  });
}

// ---- 2. MCP stdio JSON-RPC 客户端（写法同 mcp-smoke.mjs） ----
const child = spawn(exe, ['--mcp'], {
  env: { ...process.env, WORKBENCH_DB_PATH: dbPath },
  stdio: ['pipe', 'pipe', 'inherit'],
});
let buf = '';
const pending = new Map();
let nextId = 1;
child.stdout.on('data', (chunk) => {
  buf += chunk.toString('utf8');
  let idx;
  while ((idx = buf.indexOf('\n')) >= 0) {
    const line = buf.slice(0, idx).trim();
    buf = buf.slice(idx + 1);
    if (!line) continue;
    let msg;
    try { msg = JSON.parse(line); } catch { continue; }
    if (msg.id !== undefined && pending.has(msg.id)) {
      pending.get(msg.id)(msg);
      pending.delete(msg.id);
    }
  }
});
const req = (method, params = {}) => {
  const id = nextId++;
  return new Promise((resolveP, reject) => {
    pending.set(id, resolveP);
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    setTimeout(() => { if (pending.has(id)) { pending.delete(id); reject(new Error(`timeout: ${method}`)); } }, 15000);
  });
};
const tool = async (name, args = {}) => {
  const r = await req('tools/call', { name, arguments: args });
  if (r.error) throw new Error(`${name}: ${JSON.stringify(r.error)}`);
  const res = r.result;
  if (res.isError) throw new Error(`${name} isError: ${JSON.stringify(res.content)}`);
  if (res.structuredContent !== undefined) return res.structuredContent;
  const text = (res.content || []).filter((c) => c.type === 'text').map((c) => c.text).join('');
  try { return JSON.parse(text); } catch { return text; }
};

try {
  console.log('== 造数（gui-seed.mjs） ==');
  const seedOut = await runSeed();
  console.log(seedOut.split('\n').map((l) => `  ${l}`).join('\n'));

  await req('initialize', {
    protocolVersion: '2025-06-18',
    capabilities: {},
    clientInfo: { name: 'mcp-board-probe', version: '0.1.0' },
  });
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');

  const projects = (await tool('list_projects', {})).items;
  const proj = projects.find((p) => p.name === '测试项目·星屑');
  if (!proj) throw new Error(`未找到造数项目，list_projects=${JSON.stringify(projects)}`);

  const RANGE = { from: '2000-01-01', to: '2100-01-01' };

  console.log('\n== 断言 1：list_todos（GUI 同参数，含 include_backlog）= 6 条？ ==');
  const r1 = (await tool('list_todos', { ...RANGE, board_id: 'b-gui-dev', include_backlog: true })).items;
  check('1. 开发板待办数 = 6', r1.length === 6, `${r1.length} 条：${titles(r1)}`, r1);
  check('1b. 全部命中开发板（board_id 纯净）', r1.every((t) => t.board_id === 'b-gui-dev'),
    r1.map((t) => t.board_id).join(','), r1);
  check('1c. 含「项目待办A」（挂开发板的项目待办也在内）', r1.some((t) => t.title === '项目待办A'),
    r1.map((t) => t.title).join(' / '), r1);

  console.log('\n== 断言 2：不传 / 传 false include_backlog ==');
  const r2a = (await tool('list_todos', { ...RANGE, board_id: 'b-gui-dev' })).items;
  const r2b = (await tool('list_todos', { ...RANGE, board_id: 'b-gui-dev', include_backlog: false })).items;
  check('2a. 不传 include_backlog → 6 条（与含 backlog 相同）', r2a.length === 6,
    `${r2a.length} 条：${titles(r2a)}`, r2a);
  check('2b. 显式 false → 6 条', r2b.length === 6, `${r2b.length} 条：${titles(r2b)}`, r2b);
  check('2c. 开发板 backlog 待办（start_date 为空）= 0（全部已排期）',
    r1.filter((t) => t.start_date === null || t.start_date === undefined).length === 0,
    `${r1.filter((t) => t.start_date === null || t.start_date === undefined).length} 条`);

  console.log('\n== 断言 3：加 project_id 过滤 ==');
  const r3a = (await tool('list_todos', { ...RANGE, board_id: 'b-gui-dev', include_backlog: true, project_id: proj.id })).items;
  check('3a. board_id + project_id → 1 条（项目待办A）', r3a.length === 1,
    `${r3a.length} 条：${titles(r3a)}`, r3a);
  const r3b = (await tool('list_todos', { ...RANGE, include_backlog: true, project_id: proj.id })).items;
  check('3b. 仅 project_id → 2 条（项目待办A + 项目待办B）', r3b.length === 2,
    `${r3b.length} 条：${titles(r3b)}`, r3b);
  check('3c. 结果全部属于该项目（project_id 纯净）',
    [...r3a, ...r3b].every((t) => t.project_id === proj.id),
    [...r3a, ...r3b].map((t) => t.project_id).join(','));

  console.log('\n== 断言 4：list_boards 开发板 pct ==');
  const boards = (await tool('list_boards', {})).items;
  const dev = boards.find((b) => b.id === 'b-gui-dev');
  const test = boards.find((b) => b.id === 'b-gui-test');
  check('4. 开发板 pct = 33（6 条 2 done，自动口径）', dev && dev.pct === 33,
    dev ? `pct=${dev.pct} manual=${dev.manual}（测试板块 pct=${test?.pct}）` : JSON.stringify(boards));
  check('4b. 开发板 pct 为自动口径（manual=false）', dev && dev.manual === false, dev ? `manual=${dev.manual}` : 'n/a');

  console.log('\n== 断言 5：get_day 今日 todos ==');
  const day = await tool('get_day', { date: todayStr });
  const dayTitles = (day.todos || []).map((t) => t.title);
  check('5a. 含「开发：进行中待办」', dayTitles.includes('开发：进行中待办'),
    `今日 todos = [${dayTitles.join(' / ')}]`, day.todos);
  check('5b. 含「开发：今天完成的待办」', dayTitles.includes('开发：今天完成的待办'),
    `今日 todos = [${dayTitles.join(' / ')}]`, day.todos);

  console.log('\n== 断言 6：list_backlog ==');
  const bl = (await tool('list_backlog', {})).items;
  check('6a. list_backlog {} → 1 条（无板块backlog待办）', bl.length === 1,
    `${bl.length} 条：${titles(bl)}`, bl);
  const blDev = (await tool('list_backlog', { board_id: 'b-gui-dev' })).items;
  check('6b. list_backlog {board_id:b-gui-dev} → 0 条（开发板全排期过）', blDev.length === 0,
    `${blDev.length} 条：${titles(blDev)}`, blDev);

  console.log('\n== 断言 7：get_event_stream 今日分组含 done_todo ==');
  const stream = (await tool('get_event_stream', { days: 7 })).items;
  const todayGroup = stream.find((g) => g.date === todayStr);
  const todayEvents = todayGroup ? todayGroup.events : [];
  check('7. 今日分组含「开发：今天完成的待办」的 done_todo 事件',
    todayEvents.some((e) => e.kind === 'done_todo' && (e.text || '').includes('开发：今天完成的待办')),
    `今日事件 kinds=[${todayEvents.map((e) => e.kind).join(',')}] events=[${todayEvents.map((e) => e.text).join(' | ')}]`,
    todayGroup);

  console.log('\n== 断言 8：全景摘要 MCP 面无直接工具 → 跳过 ==');
} catch (e) {
  console.error('探针异常：', e);
  failed++;
} finally {
  child.kill();
  console.log(`\nDB_PATH=${dbPath}`);
  console.log(`结果：${passed} 通过，${failed} 失败`);
  process.exitCode = failed ? 1 : 0;
}
