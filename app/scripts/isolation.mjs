/**
 * MCP 测试隔离辅助（2026-10-21，返工版）。
 *
 * 设计原则（fail closed）：
 * 1. **先静态查目标 exe 是否含隔离能力标识 `WORKBENCH_ISOLATION_V1`**；旧二进制没有标识
 *    直接拒绝，绝不先执行一次未知 exe（旧版可能忽略参数直接起 GUI / 写真实目录）。
 * 2. 再执行 `--isolation-probe`：该分支只做路径解析并打印，不打开 DB、不建目录、不写文件。
 *    脚本校验它报告的 data_root / db_path / skills / plugins / export 全在临时沙盒内，
 *    且 probe 后显式 DB 文件仍不存在（证明无 DB 副作用）。
 * 3. 最后才 spawn `--mcp`；**同时**显式传 `WORKBENCH_DB_PATH` 与 `WORKBENCH_DATA_DIR`，
 *    并把 HOME/USERPROFILE/APPDATA/LOCALAPPDATA/TEMP 等指到沙盒（Windows KnownFolder
 *    若不认环境变量，由第 1/2 步的能力闸兜底；旧版根本不运行）。
 */
import { existsSync, mkdirSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

export const ISOLATION_MARKER = 'WORKBENCH_ISOLATION_V1';

function mkdirp(p) {
  mkdirSync(p, { recursive: true });
  return p;
}

function norm(p) {
  return resolve(p).toLowerCase();
}

function assertUnder(child, parent, label) {
  if (!child) throw new Error(`隔离 probe 未报告 ${label}`);
  const c = norm(child);
  const p = norm(parent);
  const sep = process.platform === 'win32' ? '\\' : '/';
  if (c !== p && !c.startsWith(p.endsWith(sep) ? p : p + sep)) {
    throw new Error(`${label} 越出隔离根：${child} ∉ ${parent}`);
  }
}

export function isolatedWorkspace(prefix = 'wb-iso-') {
  const root = mkdtempSync(join(tmpdir(), prefix));
  const home = mkdirp(join(root, 'home'));
  const documents = mkdirp(join(home, 'Documents'));
  const appdata = mkdirp(join(root, 'appdata'));
  const localappdata = mkdirp(join(root, 'localappdata'));
  const temp = mkdirp(join(root, 'temp'));
  const dbPath = join(root, 'workbench.db');
  const env = {
    ...process.env,
    // 新根 + 显式 DB：即使实现只认旧变量，DB 也不会落到真实数据目录
    WORKBENCH_DATA_DIR: root,
    WORKBENCH_DB_PATH: dbPath,
    WORKBENCH_REVIEW_ENTRY: '20261217',
    WORKBENCH_PI_ROOT: join(root,'pi'),
    WORKBENCH_ARCHIVE_ROOT: join(root,'个人工作台','archives'),
    WEBVIEW2_USER_DATA_FOLDER: join(root,'webview'),
    HOME: home,
    USERPROFILE: home,
    DOCUMENTS: documents,
    APPDATA: appdata,
    LOCALAPPDATA: localappdata,
    TEMP: temp,
    TMP: temp,
    OneDrive: join(root, 'onedrive'),
    OneDriveConsumer: join(root, 'onedrive'),
  };
  delete env.WORKBENCH_SESSION_ID;
  return {
    root,
    env,
    dbPath,
    homeDir: join(root, '个人工作台'),
    skillsRoot: join(root, '个人工作台', 'skills'),
    pluginsRoot: join(root, '个人工作台', 'plugins'),
    sandboxHome: home,
    sandboxAppData: appdata,
    sandboxLocalAppData: localappdata,
    sandboxTemp: temp,
  };
}

/**
 * 隔离能力闸：静态标记 → 无副作用 probe → 路径校验。返回 probe 报告的键值。
 * 任一步失败都抛错（调用脚本在 spawn 前退出，不执行未知 exe）。
 */
export function assertBinarySupportsIsolation(exe, ws) {
  if (!existsSync(exe)) throw new Error(`找不到待测 exe：${exe}`);
  const bytes = readFileSync(exe);
  if (!bytes.includes(Buffer.from(ISOLATION_MARKER, 'utf8'))) {
    throw new Error(
      `目标 exe 缺少隔离能力标识 ${ISOLATION_MARKER}（旧二进制拒绝运行，避免写真实目录）：${exe}`
    );
  }
  const r = spawnSync(exe, ['--isolation-probe'], {
    env: ws.env,
    encoding: 'utf8',
    timeout: 15000,
  });
  if (r.error) {
    throw new Error(`隔离 probe 启动失败（${exe}）：${r.error.message}`);
  }
  if (r.status !== 0) {
    throw new Error(`隔离 probe 退出码 ${r.status}：${(r.stderr || '').trim()}`);
  }
  const lines = (r.stdout || '').split(/\r?\n/).filter(Boolean);
  if (!lines.includes(ISOLATION_MARKER)) {
    throw new Error(`隔离 probe 输出缺标识 ${ISOLATION_MARKER}`);
  }
  const fields = {};
  for (const line of lines) {
    const i = line.indexOf('=');
    if (i > 0) fields[line.slice(0, i)] = line.slice(i + 1);
  }
  assertUnder(fields.data_root, ws.root, 'probe data_root');
  assertUnder(fields.db_path, ws.root, 'probe db_path');
  assertUnder(fields.skills_root, ws.root, 'probe skills_root');
  assertUnder(fields.plugins_root, ws.root, 'probe plugins_root');
  assertUnder(fields.export_root, ws.root, 'probe export_root');
  if (norm(fields.db_path) !== norm(ws.dbPath)) {
    throw new Error(`probe db_path 与显式测试路径不一致：${fields.db_path} ≠ ${ws.dbPath}`);
  }
  if (norm(fields.skills_root) !== norm(ws.skillsRoot)) {
    throw new Error(`probe skills_root 与沙盒不一致：${fields.skills_root} ≠ ${ws.skillsRoot}`);
  }
  if (norm(fields.plugins_root) !== norm(ws.pluginsRoot)) {
    throw new Error(`probe plugins_root 与沙盒不一致：${fields.plugins_root} ≠ ${ws.pluginsRoot}`);
  }
  if (norm(fields.export_root) !== norm(ws.homeDir)) {
    throw new Error(`probe export_root 与沙盒不一致：${fields.export_root} ≠ ${ws.homeDir}`);
  }
  if (existsSync(ws.dbPath)) {
    throw new Error(`隔离 probe 产生了 DB 副作用：${ws.dbPath}`);
  }
  return fields;
}

/**
 * 首次启动后的隔离断言（真实产物，不是脚本自拼的恒真比较）：
 * - probe 报告的根与沙盒；
 * - DB 文件真实存在于显式路径；
 * - 启动时不写入 Skill 文件；
 * - plugins 根由 probe 报告且不越出沙盒（MCP 面不产插件种子，GUI 侧由 Rust 单测覆盖）。
 * 导出文件由 edge 在写入后另断言实际路径与内容。
 */
export function startupIsolationChecks(ws, probe, { expectSkills = true } = {}) {
  const checks = [
    {
      name: `隔离：DB 落显式路径 ${ws.dbPath}`,
      cond: existsSync(ws.dbPath) && norm(ws.dbPath).startsWith(norm(ws.root)),
    },
    {
      name: '隔离：probe 报告的 data_root / export_root 均在沙盒',
      cond: norm(probe.data_root) === norm(ws.root) && norm(probe.export_root) === norm(ws.homeDir),
    },
    {
      name: '隔离：probe 报告的 plugins 根在沙盒（MCP 不产插件种子）',
      cond: norm(probe.plugins_root) === norm(ws.pluginsRoot),
    },
  ];
  if (expectSkills) {
    checks.push({
      name: `隔离：新空间未写入预设 Skill（${ws.skillsRoot}）`,
      cond: ['讨论存档','工作台速览','工作台接口参考','任务创建规范','自我迭代'].every(name => !existsSync(join(ws.skillsRoot, name + '.md'))),
    });
  }
  return checks;
}
