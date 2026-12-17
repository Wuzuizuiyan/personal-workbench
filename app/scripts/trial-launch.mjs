/**
 * Windows 免安装包入口。同目录提供 workbench.exe、desktop-fixture.mjs、isolation.mjs。
 * node trial-launch.mjs sample|empty [--prepare-only | --mcp]
 * 仅首次初始化空目录。任何已有空间均不得补灌、清空、覆盖或迁往正式目录。
 */
import { spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { lstatSync, mkdirSync, readFileSync, realpathSync, unlinkSync, writeFileSync } from 'node:fs';
import { join, parse, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { seedDesktop, withMcp } from './desktop-fixture.mjs';
import { ISOLATION_MARKER, assertBinarySupportsIsolation, startupIsolationChecks } from './isolation.mjs';

const version = '20261217';
const exe = fileURLToPath(new URL('./workbench.exe', import.meta.url));
const stat = path => lstatSync(path, { throwIfNoEntry: false, bigint: true });
const equalPath = (a, b) => !!a && resolve(a).toLowerCase() === resolve(b).toLowerCase();

function requirePlain(path, kind, optional = false) {
  const info = stat(path);
  if (optional && !info) return;
  const valid = kind === 'dir' ? info?.isDirectory() : info?.isFile() && info.nlink === 1n;
  if (valid && !info.isSymbolicLink()) {
    try {
      if (equalPath(realpathSync.native(path), path)) return info;
    } catch (e) {
      // 初始化标记、WAL 等可在两次查询之间被另一进程正常删除。
      if (optional && e.code === 'ENOENT') return;
      throw e;
    }
  }
  throw new Error('隔离路径缺失、类型错误或存在链接，已停止启动。请检查 ' + path);
}

function ensureDirectory(path) {
  let created = false;
  try { mkdirSync(path); created = true; }
  catch (e) { if (e.code !== 'EEXIST') throw e; }
  requirePlain(path, 'dir');
  return created;
}

function trialRoot(mode) {
  const base = process.env.LOCALAPPDATA;
  if (process.platform !== 'win32' || !/^[a-z]:[\\/]/i.test(base || '') ||
      base.slice(2).includes(':') || base.split(/[\\/]/).includes('..') ||
      equalPath(base, parse(base).root) || !stat(base)?.isDirectory()) {
    throw new Error('需要有效的本机 Windows LOCALAPPDATA 目录。');
  }
  const parent = join(realpathSync.native(base), 'WorkbenchReview');
  ensureDirectory(parent);
  ensureDirectory(join(parent, version));
  return join(parent, version, mode);
}

// 仅传系统依赖。不继承外部 MCP 会话、工作台设置、浏览器调试参数、Node 预加载或模型凭据。
export function trialEnvironment(root) {
  const env = {};
  for (const key of [
    'SystemRoot', 'WINDIR', 'SystemDrive', 'ComSpec', 'PATHEXT', 'PROGRAMDATA',
    'ProgramFiles', 'ProgramFiles(x86)', 'ProgramW6432', 'CommonProgramFiles', 'CommonProgramFiles(x86)',
    'NUMBER_OF_PROCESSORS', 'PROCESSOR_ARCHITECTURE', 'OS', 'COMPUTERNAME', 'USERNAME', 'USERDOMAIN',
  ]) if (process.env[key]) env[key] = process.env[key];
  if (!env.SystemRoot) throw new Error('缺少 Windows 系统路径。');
  const system32 = join(env.SystemRoot, 'System32');
  const home = join(root, 'profile');
  const drive = parse(home).root.slice(0, 2);
  return {
    ...env, PATH: [system32, env.SystemRoot, join(system32, 'WindowsPowerShell', 'v1.0')].join(';'),
    WORKBENCH_REVIEW_ENTRY: version,
    WORKBENCH_DATA_DIR: root, WORKBENCH_DB_PATH: join(root, 'workbench.db'),
    WORKBENCH_PI_ROOT: join(root, 'pi'),
    // release 的归档由 data_root 推导，与测试覆盖路径保持一致。
    WORKBENCH_ARCHIVE_ROOT: join(root, '个人工作台', 'archives'),
    WEBVIEW2_USER_DATA_FOLDER: join(root, 'webview'),
    USERPROFILE: home, HOME: home, HOMEDRIVE: drive, HOMEPATH: home.slice(drive.length),
    DOCUMENTS: join(home, 'Documents'), APPDATA: join(root, 'roaming'), LOCALAPPDATA: join(root, 'local'),
    TEMP: join(root, 'temp'), TMP: join(root, 'temp'),
  };
}

function workspace(root) {
  const env = trialEnvironment(root);
  const homeDir = join(root, '个人工作台');
  return { root, env, dbPath: env.WORKBENCH_DB_PATH, homeDir,
    skillsRoot: join(homeDir, 'skills'), pluginsRoot: join(homeDir, 'plugins') };
}

function checkLayout(ws) {
  const { root, env, homeDir } = ws;
  for (const folder of [
    env.USERPROFILE, env.DOCUMENTS, env.APPDATA, env.LOCALAPPDATA, env.TEMP,
    env.WEBVIEW2_USER_DATA_FOLDER, env.WORKBENCH_PI_ROOT, homeDir, env.WORKBENCH_ARCHIVE_ROOT,
  ]) ensureDirectory(folder);
  // skills 首启由应用创建；预先建空目录会使应用跳过种子。
  for (const folder of [
    ws.skillsRoot, ws.pluginsRoot, join(homeDir, 'reports'), join(root, 'backups'),
    join(env.WORKBENCH_PI_ROOT, 'agents'),
  ]) requirePlain(folder, 'dir', true);
  for (const name of [
    'workbench.db-wal', 'workbench.db-shm', 'workbench.db-journal', 'workbench.log',
    'workbench.db.access.lock', 'workbench.db.start.lock', 'workbench.db.maintenance.lock',
    'workbench.pi-scheduler.lock', 'workbench.restore-journal.json',
  ]) requirePlain(join(root, name), 'file', true);
}

function preflight(ws) {
  // 公用探针要求目标尚不存在。抢占初始化之前用同空间全新路径验证能力，拒绝旧程序时不留下空壳。
  requirePlain(ws.root, 'dir', true);
  const dbPath = join(ws.root, '.probe-' + randomUUID() + '.db');
  const result = assertBinarySupportsIsolation(exe, { ...ws, dbPath, env: { ...ws.env, WORKBENCH_DB_PATH: dbPath } });
  if (!equalPath(result.data_root, ws.root)) throw new Error('隔离程序返回了意外的数据目录。');
  return result;
}

function verifyExisting(ws) {
  const before = requirePlain(ws.dbPath, 'file');
  if (before.size === 0n) throw new Error('原数据文件为空，已保留现场 ' + ws.root);
  // preflight 已验证隔离标识与无副作用。此处只读复核真实路径，避免对已有库调用首启检查。
  const probe = spawnSync(exe, ['--isolation-probe'], {
    env: ws.env, cwd: ws.root, windowsHide: true, timeout: 15000, encoding: 'utf8',
  });
  const lines = probe.stdout?.split(/\r?\n/) || [];
  const expected = {
    data_root: ws.root, db_path: ws.dbPath, skills_root: ws.skillsRoot,
    plugins_root: ws.pluginsRoot, export_root: ws.homeDir,
  };
  const after = requirePlain(ws.dbPath, 'file');
  if (probe.status !== 0 || !lines.includes(ISOLATION_MARKER) ||
      Object.entries(expected).some(([key, value]) => !lines.includes(key + '=' + value)) ||
      before.dev !== after.dev || before.ino !== after.ino) {
    throw new Error('已有工作区隔离校验未通过，已停止启动 ' + ws.root);
  }
}

async function waitForOwner(root, lock, ready) {
  // mkdir 是进程间首次初始化的唯一抢占点，其他进程等待，绝不接手重建。
  const start = Date.now();
  for (;;) {
    const owner = requirePlain(lock, 'file', true);
    if (!owner && stat(ready)) return;
    if (Date.now() - start > 60000) throw new Error('工作区仍在准备，请稍后再试 ' + root);
    if (Date.now() - start > 500) {
      let pid = 0;
      if (owner && owner.size < 12n) {
        try { pid = Number(readFileSync(lock, 'utf8')); }
        catch (e) { if (e.code === 'ENOENT') continue; throw e; }
      }
      let running = Number.isSafeInteger(pid) && pid > 0;
      if (running) {
        try { process.kill(pid, 0); } catch (e) { running = e.code === 'EPERM'; }
      }
      if (!running && !stat(lock) && stat(ready)) return;
      if (!running) throw new Error('工作区未完成初始化。为保护已有内容，请先备份并核对整个目录 ' + root);
    }
    await delay(120);
  }
}

async function prepare(mode) {
  requirePlain(exe, 'file');
  const root = trialRoot(mode);
  const ws = workspace(root);
  const probe = preflight(ws);
  const created = ensureDirectory(root);
  const lock = join(root, '.initializing');
  const ready = join(root, '.trial.json');
  if (created) {
    writeFileSync(lock, String(process.pid), { flag: 'wx' });
    try {
      checkLayout(ws);
      const sampleDate = await withMcp(exe, ws, async (invoke, names) => {
        for (const check of startupIsolationChecks(ws, probe)) {
          if (!check.cond) throw new Error(check.name);
        }
        if (mode === 'empty') return null;
        if (!names.has('create_board')) throw new Error('此工作台版本不支持完整样例。请重新解压配套试用包。');
        const sample = await seedDesktop(invoke);
        const focus = await invoke('get_work_focus', { date: sample.today });
        if (focus.scheduled.length !== 4 || focus.doing[0]?.id !== sample.todos.resume) {
          throw new Error('样例写入后回读不一致。');
        }
        return sample.today;
      });
      writeFileSync(ready, JSON.stringify({ mode, version, sampleDate }), { flag: 'wx', flush: true });
    } catch (e) {
      throw new Error('初始化失败，未清除任何数据。请保留目录 ' + root + '\n' + e.message);
    } finally { unlinkSync(lock); }
  } else {
    await waitForOwner(root, lock, ready);
  }
  if (requirePlain(ready, 'file').size > 512n) throw new Error('工作区标识不正确 ' + root);
  let state;
  try { state = JSON.parse(readFileSync(ready, 'utf8')); }
  catch { throw new Error('无法读取工作区标识，原记录已保留 ' + ready); }
  if (state?.mode !== mode || state.version !== version ||
      (mode === 'sample' ? !/^\d{4}-\d{2}-\d{2}$/.test(state.sampleDate) : state.sampleDate !== null)) {
    throw new Error('工作区版本或类型不符，原记录已保留 ' + root);
  }
  if (!created) { checkLayout(ws); verifyExisting(ws); }
  return { ws, info: { mode, root, created, sampleDate: state.sampleDate, dbPath: ws.dbPath } };
}

async function main() {
  const [mode, option] = process.argv.slice(2);
  if (!['sample', 'empty'].includes(mode) || process.argv.length > 4 ||
      ![undefined, '--prepare-only', '--mcp'].includes(option)) {
    throw new Error('用法 node trial-launch.mjs sample|empty [--prepare-only 或 --mcp]');
  }
  if (option === undefined) {
    console.log('个人工作台 · ' + (mode === 'sample' ? '样例验收' : '空白体验'));
    console.log('正在准备独立工作空间，完成后此窗口将自动关闭。');
  }
  const { ws, info } = await prepare(mode);
  if (option === '--prepare-only') {
    console.log(JSON.stringify(info));
    return;
  }
  const options = { cwd: ws.root, env: ws.env };
  if (option === '--mcp') {
    // 原样透传 stdio，准备日志不占用 JSON-RPC 通道。
    const child = spawn(exe, ['--mcp'], { ...options, stdio: 'inherit', windowsHide: true });
    const [code] = await once(child, 'close');
    process.exitCode = code ?? 1;
  } else {
    const child = spawn(exe, [], { ...options, stdio: 'ignore', detached: true });
    await once(child, 'spawn');
    child.unref();
  }
}

if (process.argv[1] && equalPath(process.argv[1], fileURLToPath(import.meta.url))) {
  main().catch(error => { console.error('个人工作台试用版启动失败。' + error.message); process.exitCode = 1; });
}
