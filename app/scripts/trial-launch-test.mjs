/**
 * node scripts/trial-launch-test.mjs [path-to-workbench.exe] 或 --package <unpacked>
 * 临时复制包结构，只用 --prepare-only / --mcp，既不启动 GUI，也不读取业务库文件。
 */
import assert from 'node:assert/strict';
import { execFile, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve, sep } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { trialEnvironment } from './trial-launch.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const packaged = process.argv[2] === '--package' ? resolve(process.argv[3]) : null;
const exe = packaged ? join(packaged, 'app', 'workbench.exe') :
  process.argv[2] ? resolve(process.argv[2]) : join(here, '../src-tauri/target/debug/workbench.exe');
const tmp = mkdtempSync(join(tmpdir(), 'wb-launch-'));
const app = packaged ? join(packaged, 'app') : join(tmp, '试用包 测试', 'app');
const node = packaged ? join(app, 'launcher', 'node.exe') : process.execPath;
const local = join(tmp, '本地数据');
const forbidden = join(tmp, '禁止写入');
const version = join(local, 'WorkbenchReview', '20261217');
const script = join(app, 'trial-launch.mjs');
const scripts = ['trial-launch.mjs', 'desktop-fixture.mjs', 'isolation.mjs'];
mkdirSync(local, { recursive: true });
if (packaged) {
  // 验收目录只能有主程序、隔离脚本、两个 MCP 入口与独立样例启动器。
  assert.deepEqual(readdirSync(app).sort(),
    [...scripts, 'workbench.exe', 'sample-mcp.cmd', 'empty-mcp.cmd', 'launcher'].sort());
  assert.deepEqual(readdirSync(join(app, 'launcher')).sort(), ['LICENSE', 'node.exe']);
  for (const dir of ['pi-runtime', 'sdk', 'node_modules']) {
    assert.ok(!existsSync(join(packaged, dir)), '验收包不得附带 ' + dir);
  }
  for (const file of scripts) assert.deepEqual(readFileSync(join(app, file)), readFileSync(join(here, file)));
  assert.ok(existsSync(node));
} else {
  mkdirSync(app, { recursive: true });
  for (const file of scripts) copyFileSync(join(here, file), join(app, file));
  copyFileSync(exe, join(app, 'workbench.exe'));
}

const env = {
  ...trialEnvironment(tmp), LOCALAPPDATA: local, WORKBENCH_DATA_DIR: forbidden,
  WORKBENCH_DB_PATH: join(forbidden, 'outside.db'), WORKBENCH_PI_ROOT: forbidden,
  WORKBENCH_ARCHIVE_ROOT: forbidden, WORKBENCH_SESSION_ID: 'not-a-real-session',
  WORKBENCH_PI_TEST_SKIP_ACL: '1', PI_CODING_AGENT_DIR: forbidden, OPENAI_API_KEY: 'placeholder',
  WEBVIEW2_USER_DATA_FOLDER: forbidden, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--invalid-test-option',
};
const expected = trialEnvironment(join(version, 'sample'));
// 只对有验收专用编译标记的程序验证误点保护。全部路径均在临时目录。
const probe = spawnSync(exe, ['--isolation-probe'], {env,windowsHide:true,encoding:'utf8',timeout:15000});
if (packaged) assert.ok(probe.stdout?.includes('WORKBENCH_REVIEW_V1'));
if (probe.stdout?.includes('WORKBENCH_REVIEW_V1')) {
  for (const overrides of [
    {WORKBENCH_REVIEW_ENTRY:''}, {WORKBENCH_DB_PATH:join(forbidden,'default.db')},
    {WORKBENCH_PI_ROOT:forbidden}, {WEBVIEW2_USER_DATA_FOLDER:forbidden},
  ]) {
    const direct=spawnSync(exe,['--mcp'], {env:{...expected,...overrides},windowsHide:true,encoding:'utf8',timeout:15000});
    assert.equal(direct.status,78,'使用非验收目录时应在数据库初始化前退出');
    assert.equal(direct.stdout,'');
    assert.ok(!existsSync(expected.WORKBENCH_DATA_DIR));
  }
  console.log('通过　验收版拒绝绕开启动入口或混用数据目录');
}
for (const name of ['WORKBENCH_SESSION_ID', 'WORKBENCH_PI_TEST_SKIP_ACL', 'WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS',
  'NODE_OPTIONS', 'NODE_PATH', 'PI_CODING_AGENT_DIR', 'OPENAI_API_KEY']) assert.equal(expected[name], undefined);
for (const name of ['WORKBENCH_DB_PATH', 'WORKBENCH_PI_ROOT', 'WORKBENCH_ARCHIVE_ROOT',
  'WEBVIEW2_USER_DATA_FOLDER', 'HOME', 'APPDATA', 'LOCALAPPDATA', 'TEMP']) {
  assert.ok(expected[name].startsWith(join(version, 'sample') + sep), name);
}
const run = (args, overrides = {}, entry = script) => promisify(execFile)(node, [entry, ...args], {
  env: { ...env, ...overrides }, cwd: tmp, windowsHide: true, timeout: 90000,
});
async function prepare(mode) {
  const { stdout } = await run([mode, '--prepare-only']);
  const info = JSON.parse(stdout);
  assert.equal(info.mode, mode);
  assert.equal(info.root, join(version, mode));
  assert.equal(info.dbPath, join(info.root, 'workbench.db'));
  return info;
}

// 走打包后的命令行，严格解析每一行。混入启动器日志或非法 JSON 也会失败。
async function mcp(mode, check) {
  assert.ok(['sample', 'empty'].includes(mode));
  const child = packaged
    ? spawn(process.env.ComSpec, ['/d', '/c', mode + '-mcp.cmd'], { env, cwd: app, windowsHide: true })
    : spawn(node, [script, mode, '--mcp'], { env, cwd: tmp, windowsHide: true });
  const closed = once(child, 'close');
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]();
  const timer = setTimeout(() => child.kill(), 90000);
  let serial = 0, stderr = '';
  child.stderr.setEncoding('utf8').on('data', text => { stderr += text; });
  const send = msg => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...msg }) + '\n');
  const request = async (method, params) => {
    const id = ++serial;
    send({ id, method, params });
    for (;;) {
      const { value, done } = await lines.next();
      assert.ok(!done, 'MCP 提前结束 ' + stderr);
      const response = JSON.parse(value);
      assert.equal(response.jsonrpc, '2.0');
      if (response.id == null) continue;
      assert.equal(response.id, id);
      assert.ok(!response.error, JSON.stringify(response.error));
      return response.result;
    }
  };
  try {
    const handshake = await request('initialize', {
      protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'trial-test', version: '1' },
    });
    assert.ok(handshake.serverInfo.name);
    send({ method: 'notifications/initialized' });
    const tools = (await request('tools/list', {})).tools;
    assert.equal(tools.length, 49);
    for (const retired of ['assign_todo_agent', 'dispatch_task', 'dispatch_business_task']) {
      assert.ok(!tools.some(tool => tool.name === retired), '验收版不得创建内置派发 ' + retired);
    }
    assert.ok(tools.some(tool => tool.name === 'update_todo' && tool.inputSchema.properties.expected));
    assert.equal((await request('resources/templates/list', {})).resourceTemplates.length, 9);
    await check(async (name, args = {}) => {
      const result = await request('tools/call', { name, arguments: args });
      assert.ok(!result.isError, JSON.stringify(result.content));
      return result.structuredContent;
    });
  } finally {
    child.stdin.end();
    const [code] = await closed;
    clearTimeout(timer);
    assert.equal(code, 0, 'MCP 退出异常 ' + stderr);
  }
}

const today = () => new Intl.DateTimeFormat('sv-SE', { timeZone: 'Asia/Shanghai' }).format(new Date());
const started = today();
const [a, b] = await Promise.all([prepare('sample'), prepare('sample')]);
assert.notEqual(a.created, b.created);
assert.ok([started, today()].includes(a.sampleDate));
assert.equal(a.sampleDate, b.sampleDate);
const date = a.sampleDate;
let sampleTask, personalTask;
await mcp('sample', async invoke => {
  assert.equal((await invoke('list_projects')).items.length, 3);
  assert.equal((await invoke('list_boards')).items.length, 4);
  assert.equal((await invoke('list_milestones')).items.length, 3);
  assert.equal((await invoke('list_decisions', { status: 'pending' })).items.length, 2);
  const focus = await invoke('get_work_focus', { date });
  assert.equal(focus.scheduled.length, 4);
  assert.equal(focus.doing[0].title, '打磨渡船靠岸手感');
  assert.equal(focus.deadlines.filter(t => t.due_date === date).length, 1);
  sampleTask = focus.doing[0];
  await invoke('complete_todo', { id: sampleTask.id });
});
console.log('通过　首次并发准备仅灌入一次，MCP 可读取并完成样例工作');

// 首次从 --mcp 进入空白空间，初始化阶段也不得占用 stdout。
await mcp('empty', async invoke => {
  assert.deepEqual((await invoke('list_projects')).items, []);
  assert.deepEqual((await invoke('list_boards')).items, []);
  assert.deepEqual((await invoke('list_todos', { include_backlog: true })).items, []);
  personalTask = await invoke('create_todo', { title: '只存在于独立空白空间', start_date: date });
  assert.equal(personalTask.session_id, null);
});
const empty = await prepare('empty');
assert.equal(empty.created, false);
assert.equal(empty.sampleDate, null);
assert.equal((await prepare('sample')).created, false);
await mcp('empty', async invoke => {
  assert.deepEqual((await invoke('get_day', { date })).todos.map(t => t.id), [personalTask.id]);
});
await mcp('sample', async invoke => {
  assert.equal((await invoke('get_todo', { id: sampleTask.id })).done, true);
  const day = await invoke('get_day', { date });
  assert.equal(day.todos.length, 4);
  assert.ok(day.todos.every(t => t.id !== personalTask.id));
  assert.equal((await invoke('list_projects')).items.length, 3);
});
assert.ok(!existsSync(forbidden));
console.log('通过　空白空间和样例空间分别可写，重开不重置，两个 MCP 实例互不可见');

const refused = (args, message, vars, entry) => assert.rejects(run(args, vars, entry),
  err => err.code === 1 && !err.stdout && message.test(err.stderr));
await refused(['../sample', '--prepare-only'], /用法/);
await refused(['empty', '--prepare-only', '--mcp'], /用法/);
await refused(['empty', '--prepare-only'], /LOCALAPPDATA/, { LOCALAPPDATA: 'relative' });
const other = join(tmp, '其他配置');
const unknown = join(other, 'WorkbenchReview', '20261217', 'empty');
mkdirSync(unknown, { recursive: true });
writeFileSync(join(unknown, '保留.txt'), '请原样保留');
await refused(['empty', '--prepare-only'], /保护已有内容/, { LOCALAPPDATA: other });
assert.deepEqual(readdirSync(unknown), ['保留.txt']);
symlinkSync(unknown, join(dirname(unknown), 'sample'), 'junction');
await refused(['sample', '--prepare-only'], /隔离路径/, { LOCALAPPDATA: other });
assert.deepEqual(readdirSync(unknown), ['保留.txt']);
console.log('通过　拒绝非法参数、相对根、来源不明的已有目录与目录联接');

const broken = join(tmp, '不完整包');
const brokenScript = join(broken, 'trial-launch.mjs');
mkdirSync(broken);
for (const file of scripts) copyFileSync(join(here, file), join(broken, file));
writeFileSync(join(broken, 'workbench.exe'), 'missing isolation capability', { flag: 'wx' });
await refused(['sample', '--prepare-only'], /WORKBENCH_ISOLATION_V1/, { LOCALAPPDATA: broken }, brokenScript);
assert.ok(!existsSync(join(broken, 'WorkbenchReview', '20261217', 'sample')));
await refused(['empty', '--mcp'], /WORKBENCH_ISOLATION_V1/, {}, brokenScript);
assert.equal((await prepare('empty')).created, false);
console.log('通过　不兼容程序在新旧工作区均被拦截，未占用首次初始化资格');

writeFileSync(join(unknown, '.initializing'), '0', { flag: 'wx' });
await refused(['empty', '--mcp'], /保护已有内容/, { LOCALAPPDATA: other });
assert.deepEqual(readdirSync(unknown).sort(), ['.initializing', '保留.txt'].sort());
const malformed = join(broken, 'WorkbenchReview', '20261217', 'sample');
mkdirSync(malformed);
writeFileSync(join(malformed, '.trial.json'), '{', { flag: 'wx' });
await refused(['sample', '--prepare-only'], /无法读取工作区标识/, { LOCALAPPDATA: broken });
assert.deepEqual(readdirSync(malformed), ['.trial.json']);
assert.ok(!existsSync(forbidden));
console.log('通过　首次准备中断或标识损坏时，保留已有内容并提示检查');
console.log('隔离验收目录 ' + tmp);
