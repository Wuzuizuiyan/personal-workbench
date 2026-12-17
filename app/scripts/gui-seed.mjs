/**
 * GUI 点击测试造数脚本：spawn `workbench.exe --mcp` + 临时库，建出覆盖全部 9 视图的夹具数据。
 * 用法：node scripts/gui-seed.mjs <dbPath> [path-to-workbench.exe]
 *   dbPath 缺省 = mkdtemp(wb-gui-seed)/test.db；打印 DB_PATH=... 供 GUI 测试实例复用。
 * 口径：板块直写库预置（MCP 无建板块工具，同 mcp-smoke.mjs 模式）；其余全走 MCP 工具，
 *   个别需要回填时间的字段（decisions.created_date）建后直写库修正。
 */
import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';

const __dirname = dirname(fileURLToPath(import.meta.url));
const exe = process.argv[3] || resolve(__dirname, '../src-tauri/target/debug/workbench.exe');
const dbPath = process.argv[2] || join(mkdtempSync(join(tmpdir(), 'wb-gui-seed-')), 'test.db');
mkdirSync(dirname(dbPath), { recursive: true });

const pad = (n) => String(n).padStart(2, '0');
const dateOf = (offset) => {
  const d = new Date();
  d.setDate(d.getDate() + offset);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
};
const today = dateOf(0);
const ts = (d, h = 9) => `${d} ${pad(h)}:00:00`;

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
  const text = (res.content || []).filter(c => c.type === 'text').map(c => c.text).join('');
  try { return JSON.parse(text); } catch { return text; }
};

const summary = [];
const mark = (label) => { summary.push(label); console.log(`  ✓ ${label}`); };

try {
  await req('initialize', {
    protocolVersion: '2025-06-18', capabilities: {},
    clientInfo: { name: 'gui-seed', version: '0.1.0' },
  });
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');

  // 板块×2 直写库（MCP 无建板块工具）
  {
    const db = new DatabaseSync(dbPath);
    db.exec('PRAGMA busy_timeout = 5000');
    const ins = db.prepare(
      `INSERT INTO boards (id, name, color, sort_order, archived, created_at, updated_at, deleted)
       VALUES (?, ?, ?, ?, 0, ?, ?, 0)`);
    ins.run('b-gui-dev', '开发', '#5b8def', 0, ts(today), ts(today));
    ins.run('b-gui-test', '测试板块', '#e8833a', 1, ts(today), ts(today));
    db.close();
  }
  mark('板块×2：开发 / 测试板块');

  // 项目×1 + 链接文件夹/链接（项目视图有内容）
  const proj = await tool('create_project', { name: '测试项目·星屑', color: '#a678e3', description: 'GUI 测试夹具项目' });
  const folder = await tool('create_link_folder', { project_id: proj.id, name: '参考资料' });
  await tool('add_link', { folder_id: folder.id, title: '示例链接', url: 'https://example.com' });
  mark('项目×1（含链接文件夹+链接）');

  // 「开发」板待办：todo×2（1 排期明天、1 带 DDL 后天）/ doing×1 / done×2（1 条 14 天前）
  const t1 = await tool('create_todo', { title: '开发：明日排期待办', board_id: 'b-gui-dev', start_date: dateOf(1) });
  const t2 = await tool('create_todo', { title: '开发：后天DDL待办', board_id: 'b-gui-dev', start_date: dateOf(1), due_date: dateOf(2) });
  const t3 = await tool('create_todo', { title: '开发：进行中待办', board_id: 'b-gui-dev', start_date: today });
  await tool('set_todo_status', { id: t3.id, status: 'doing' });
  const t4 = await tool('create_todo', { title: '开发：今天完成的待办', board_id: 'b-gui-dev', start_date: today });
  await tool('complete_todo', { id: t4.id });
  const t5 = await tool('create_todo', { title: '开发：两周前完成的待办', board_id: 'b-gui-dev', start_date: dateOf(-14) });
  await tool('complete_todo', { id: t5.id, done_at: ts(dateOf(-14), 15) });
  mark('开发板待办×5（todo2/doing1/done2，含14天前）');

  // 「测试板块」todo×1；无板块 backlog×1；项目挂 2 条待办
  await tool('create_todo', { title: '测试板块：待办一件', board_id: 'b-gui-test', start_date: dateOf(1) });
  await tool('create_todo', { title: '无板块backlog待办' });
  // 只给 due_date 不给 start_date：复现「接下来」口径 ≠ 日视图口径（A-1）
  await tool('create_todo', { title: '只有DDL的待办', board_id: 'b-gui-dev', due_date: dateOf(3) });
  await tool('create_todo', { title: '项目待办A', board_id: 'b-gui-dev', project_id: proj.id, start_date: dateOf(1) });
  await tool('create_todo', { title: '项目待办B', project_id: proj.id, start_date: dateOf(2), due_date: dateOf(3) });
  mark('测试板块×1 + backlog×1 + 项目待办×2');

  // 里程碑：开发板 1 未达成（目标 7 天后）+ 1 已达成
  await tool('create_milestone', { board_id: 'b-gui-dev', title: '开发里程碑·未达成', target_date: dateOf(7) });
  const mDone = await tool('create_milestone', { board_id: 'b-gui-dev', title: '开发里程碑·已达成', target_date: dateOf(-3) });
  await tool('complete_milestone', { id: mDone.id });
  mark('里程碑×2（1未达成/1已达成）');

  // 待决定 pending×2（1 条回填 created_date = 8 天前，验证悬置标注）
  await tool('create_decision', { title: '刚挂起的决定', context: '今天刚挂起', board_id: 'b-gui-dev' });
  const dOld = await tool('create_decision', { title: '悬置8天的旧决定', context: '该翻出来拍板了', board_id: 'b-gui-dev' });
  {
    const db = new DatabaseSync(dbPath);
    db.exec('PRAGMA busy_timeout = 5000');
    db.prepare('UPDATE decisions SET created_date = ? WHERE id = ?').run(dateOf(-8), dOld.id);
    db.close();
  }
  mark('待决定×2（1条悬置8天）');

  // 随手记×2（今天/昨天）+ 日报 B 层一段
  await tool('add_quick_note', { date: today, content: '今天的随手记：GUI 测试造数', board_id: 'b-gui-dev' });
  await tool('add_quick_note', { date: dateOf(-1), content: '昨天的随手记：给事件流留痕', board_id: 'b-gui-dev' });
  await tool('write_report_section', { period_type: 'day', period_key: today, content: '今日小结：GUI 测试夹具已就位。' });
  mark('随手记×2 + 日报B层×1');

  // 读回校验
  const boards = (await tool('list_boards')).items;
  const devTodos = (await tool('list_todos', { from: '2000-01-01', to: '2100-01-01', board_id: 'b-gui-dev', include_backlog: true })).items;
  const pend = (await tool('list_decisions', { status: 'pending' })).items;
  const checks = [
    [boards.length === 2, `板块数=2（实际${boards.length}）`],
    [devTodos.length === 7, `开发板待办=7（实际${devTodos.length}）`],
    [pend.length === 2, `待决定=2（实际${pend.length}）`],
  ];
  let bad = 0;
  checks.forEach(([c, label]) => { if (c) mark(`校验 ${label}`); else { bad++; console.error(`  ✗ 校验失败 ${label}`); } });

  console.log(`\nDB_PATH=${dbPath}`);
  console.log(bad ? `SEED_RESULT=FAIL(${bad})` : 'SEED_RESULT=OK');
  process.exitCode = bad ? 1 : 0;
} catch (e) {
  console.error('造数失败:', e);
  process.exitCode = 1;
} finally {
  child.kill();
}
