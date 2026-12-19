#!/usr/bin/env node
/**
 * 生成「工作台接口参考」候选（参考类 skill）。
 *
 * 来源（缺一不可，全部为真实代码/权威文档）：
 * 1. app/workbench-mcp/src 与 app/src-tauri/src/mcp/mod.rs —— `#[tool(description=...)]` 声明、`Parameters<T>` 结构体字段、
 *    `ResourceTemplate::new(...)` resource 模板（工具签名/字段的唯一事实源）；
 * 2. app/docs/reference/mcp-api.md —— 调用约定、安全模型、resource 说明（权威业务口径）；
 * 3. app/docs/reference/data-model.md —— A 层统计口径、agent_tasks 状态机（权威业务口径）；
 * 4. app/templates/工作台接口参考.md —— 仅读取当前版本号用于候选递增（不修改仓库 skill）。
 *
 * 纪律：
 * - 工具集合必须与 mcp-api.md 的工具集合**双向一致**；源码新增工具而文档未同步 → 直接失败，
 *   不允许「生成器忽略新增工具」；
 * - 参数结构必须出现在 mcp-api.md §8 索引；resource 模板必须与 §9 双向一致；
 * - 生成物只是**候选**，发布/升级必须经 GUI 待办审校闸门（domain::skills::proposal::ensure_reference）；
 * - 输出含完整工具签名/字段与业务口径，源码 hash 只作溯源，不是内容主体。
 *
 * 用法：
 *   node scripts/generate-skill-reference.mjs                 # 写 app/generated/工作台接口参考.md
 *   node scripts/generate-skill-reference.mjs --check         # 漂移则退出码 1
 *   node scripts/generate-skill-reference.mjs --root <repo> --out <path>
 */
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_ROOT = path.resolve(HERE, '..', '..');
export const OUT_REL = 'app/generated/工作台接口参考.md';
// Read the same wire declarations used by the shared and desktop routers.
// This order preserves the published tool list, irrespective of directory order.
export const MCP_SOURCES = Object.freeze([
  'app/workbench-mcp/src/params.rs',
  'app/workbench-mcp/src/tools.rs',
  'app/workbench-mcp/src/resources.rs',
  'app/src-tauri/src/mcp/mod.rs',
]);

export function readMcpSources(root = DEFAULT_ROOT) {
  return MCP_SOURCES.map((rel) => read(root, rel)).join('\n');
}
const MCP_DOC_REL = 'app/docs/reference/mcp-api.md';
const DATA_DOC_REL = 'app/docs/reference/data-model.md';
const SKILL_REL = 'app/templates/工作台接口参考.md';

// 文本换行规范化：仅把 CRLF/CR 统一为 LF，消除 Windows checkout 的语义无关差异；
// 其他字符（含空格/Unicode/正文）保持原样，真实内容变化仍参与 hash/比较。
function normalizeEol(text) {
  return text.replace(/\r\n?/g, '\n');
}

function read(root, rel) {
  return normalizeEol(fs.readFileSync(path.join(root, rel), 'utf8'));
}

function decodeLiteral(lit) {
  try {
    return JSON.parse(lit);
  } catch (e) {
    throw new Error(`无法解析字符串字面量 ${lit}: ${e.message}`);
  }
}

function uniqSorted(list) {
  return [...new Set(list)].sort((a, b) => a.localeCompare(b));
}

function setDiff(a, b) {
  const bs = new Set(b);
  return a.filter((x) => !bs.has(x));
}

function assertSame(label, sourceSet, docSet) {
  const missingInDoc = setDiff(sourceSet, docSet);
  const extraInDoc = setDiff(docSet, sourceSet);
  if (missingInDoc.length || extraInDoc.length) {
    const parts = [];
    if (missingInDoc.length) parts.push(`源码有、文档缺：${missingInDoc.join(', ')}`);
    if (extraInDoc.length) parts.push(`文档有、源码缺：${extraInDoc.join(', ')}`);
    throw new Error(`${label}不一致（${parts.join('；')}）。请先同步权威文档，禁止生成器忽略差异`);
  }
}

export function parseTools(source) {
  const re = /^\s*#\[\s*tool\s*\(\s*description\s*=\s*("(?:[^"\\]|\\.)*")\s*,\s*annotations\(\s*read_only_hint\s*=\s*(?:true|false)\s*\)\s*\)\]\s*async fn\s+([A-Za-z0-9_]+)\s*\(\s*&self\s*(?:,\s*Parameters\(p\)\s*:\s*Parameters<\s*([A-Za-z0-9_]+)\s*>,?)?\s*\)\s*->\s*Result<\s*Json<\s*([\s\S]*?)\s*>\s*,\s*McpError\s*>/gm;
  const tools = [];
  let m;
  while ((m = re.exec(source)) !== null) {
    const description = decodeLiteral(m[1]);
    const name = m[2];
    const paramStruct = m[3] || null;
    const returns = m[4].replace(/\s+/g, ' ').trim();
    tools.push({ name, description, paramStruct, returns });
  }
  const attrs = (source.match(/^\s*#\[\s*tool\b/gm) || []).length;
  if (attrs !== tools.length) {
    throw new Error(
      `发现 ${attrs} 个 #[tool] 声明，但只解析出 ${tools.length} 个；` +
        '工具声明格式非法或生成器未覆盖新写法，拒绝忽略',
    );
  }
  if (!tools.length) throw new Error('MCP 源码未解析到任何工具');
  const names = new Set();
  for (const { name } of tools) {
    if (names.has(name)) throw new Error(`MCP 工具重复声明：${name}`);
    names.add(name);
  }
  return tools;
}

export function parseStructs(source) {
  const structs = new Map();
  const re = /pub struct\s+([A-Za-z0-9_]+)\s*\{([\s\S]*?)\n\}/g;
  let m;
  while ((m = re.exec(source)) !== null) {
    const name = m[1];
    const body = m[2];
    const fields = [];
    let docs = [];
    for (const rawLine of body.split('\n')) {
      const line = rawLine.trim();
      if (!line) {
        docs = [];
        continue;
      }
      if (line.startsWith('///')) {
        docs.push(line.replace(/^\/\/\/\s?/, '').trim());
        continue;
      }
      if (line.startsWith('#[')) continue;
      const fm = line.match(/^pub\s+([A-Za-z0-9_]+)\s*:\s*(.+?),?\s*$/);
      if (!fm) {
        if (line.startsWith('pub ')) {
          throw new Error(`结构体 ${name} 字段格式无法解析：${line}`);
        }
        continue;
      }
      fields.push({
        name: fm[1],
        type: fm[2].replace(/,\s*$/, '').trim(),
        doc: docs.join(' ').trim(),
        optional: /^Option\s*</.test(fm[2].trim()),
      });
      docs = [];
    }
    structs.set(name, fields);
  }
  return structs;
}

function parseResources(source) {
  const re = /ResourceTemplate::new\(\s*("(?:[^"\\]|\\.)*")\s*,\s*("(?:[^"\\]|\\.)*")\s*\)/g;
  const resources = [];
  let m;
  while ((m = re.exec(source)) !== null) {
    const start = m.index;
    const next = source.indexOf('ResourceTemplate::new(', start + 1);
    const block = source.slice(start, next === -1 ? source.length : next);
    const desc = block.match(/\.with_description\(\s*("(?:[^"\\]|\\.)*")\s*\)/);
    resources.push({
      uri: decodeLiteral(m[1]),
      name: decodeLiteral(m[2]),
      description: desc ? decodeLiteral(desc[1]) : '',
    });
  }
  const ctorCount = (source.match(/ResourceTemplate::new\(/g) || []).length;
  if (ctorCount !== resources.length) {
    throw new Error(`resource 模板解析不完整：${ctorCount} 个构造 vs ${resources.length} 个解析结果`);
  }
  return resources;
}

function extractDocTools(doc) {
  const start = doc.indexOf('## 4.');
  const end = doc.indexOf('## 8.');
  if (start < 0 || end < 0) throw new Error('mcp-api.md 缺少 §4 或 §8，无法校验工具集合');
  const block = doc.slice(start, end);
  const names = [];
  for (const m of block.matchAll(/^###\s+`([^`]+)`/gm)) {
    for (const part of m[1].split('/')) names.push(part.trim());
  }
  for (const m of block.matchAll(/^\|\s*`([a-z][a-z0-9_]*)`\s*\|/gm)) names.push(m[1]);
  return uniqSorted(names);
}

function extractDocStructs(doc) {
  const start = doc.indexOf('## 8.');
  const end = doc.indexOf('## 9.');
  if (start < 0 || end < 0) throw new Error('mcp-api.md 缺少 §8 或 §9');
  const names = [];
  for (const m of doc.slice(start, end).matchAll(/^\|\s*\d+\s*\|\s*`([A-Za-z0-9_]+)`\s*\|/gm)) {
    names.push(m[1]);
  }
  return uniqSorted(names);
}

function extractDocResources(doc) {
  const start = doc.indexOf('## 9.');
  const end = doc.indexOf('## 10.');
  if (start < 0 || end < 0) throw new Error('mcp-api.md 缺少 §9 或 §10');
  const uris = [];
  for (const m of doc.slice(start, end).matchAll(/^\|\s*`(workbench:\/\/[^`]+)`\s*\|/gm)) {
    uris.push(m[1]);
  }
  return uniqSorted(uris);
}

function headingSection(text, startRe, endRe) {
  const lines = text.split('\n');
  let start = -1;
  let end = lines.length;
  for (let i = 0; i < lines.length; i += 1) {
    if (start < 0 && startRe.test(lines[i])) {
      start = i;
      continue;
    }
    if (start >= 0 && endRe.test(lines[i])) {
      end = i;
      break;
    }
  }
  if (start < 0) throw new Error(`权威文档缺少章节 ${startRe}`);
  return lines.slice(start, end).join('\n').trim();
}

function demoteHeadings(block) {
  return block
    .split('\n')
    .map((line) => {
      if (/^###\s/.test(line)) return '#####' + line.slice(3);
      if (/^##\s/.test(line)) return '####' + line.slice(2);
      return line;
    })
    .join('\n');
}

function versionParts(version) {
  const m = String(version || '').match(/^v(\d+)(?:\.(\d+))?$/);
  if (!m) return null;
  return [Number(m[1]), Number(m[2] || 0)];
}

function compareVersion(a, b) {
  return a[0] === b[0] ? a[1] - b[1] : a[0] - b[0];
}

/**
 * 参考候选版本必须高于已转正的 v1.0：
 * - 当前工作树基线可能仍是旧 draft（如 v0.2）→ 至少 v1.1；
 * - 当前已是 v1.1 → v1.2；v2.3 → v2.4。
 * 候选落盘前仍必须经 GUI 待办审阅。
 */
function bumpVersion(version) {
  const current = versionParts(version);
  const floor = [1, 0];
  if (!current || compareVersion(current, floor) <= 0) return 'v1.1';
  return `v${current[0]}.${current[1] + 1}`;
}

function parseHeaderVersion(text) {
  const m = String(text || '').match(/^>\s*version:\s*(v[0-9]+(?:\.[0-9]+)?)\s*$/m);
  return m ? m[1] : null;
}

function parseUpdated(text) {
  const m = String(text || '').match(/^>\s*updated:\s*([0-9]{4}-[0-9]{2}-[0-9]{2})\s*$/m);
  return m ? m[1] : null;
}

function escapeCell(s) {
  return String(s).replace(/\|/g, '\\|');
}

function requiredLabel(field) {
  return field.optional ? '否' : '是';
}

function toolSection(tools) {
  return tools
    .map((t) => {
      const lines = [
        `#### \`${t.name}\``,
        `- 说明：${t.description}`,
        `- 参数：${t.paramStruct ? '`' + t.paramStruct + '`（字段见下）' : '无'}`,
        `- 返回：\`${t.returns}\``,
      ];
      return lines.join('\n');
    })
    .join('\n\n');
}

function paramSection(structs, tools) {
  const used = new Map();
  for (const t of tools) {
    if (!t.paramStruct) continue;
    if (!used.has(t.paramStruct)) used.set(t.paramStruct, []);
    used.get(t.paramStruct).push(t.name);
  }
  const names = [...used.keys()].sort((a, b) => a.localeCompare(b));
  const blocks = names.map((name) => {
    const fields = structs.get(name);
    if (!fields) throw new Error(`工具参数结构 ${name} 在 MCP 源码中未定义`);
    const rows = fields.map(
      (f) =>
        `| \`${f.name}\` | \`${escapeCell(f.type)}\` | ${requiredLabel(f)} | ${escapeCell(f.doc || '—')} |`,
    );
    return [
      `#### \`${name}\``,
      `用于：${used.get(name).map((x) => '`' + x + '`').join(' / ')}`,
      '',
      '| 字段 | 类型 | 必填 | 说明 |',
      '|---|---|---|---|',
      ...rows,
    ].join('\n');
  });
  return { text: blocks.join('\n\n'), count: names.length };
}

function resourceSection(resources) {
  const rows = resources.map(
    (r) => `| \`${escapeCell(r.uri)}\` | \`${escapeCell(r.name)}\` | ${escapeCell(r.description || '—')} |`,
  );
  return [
    '| URI 模板 | name | 说明 |',
    '|---|---|---|',
    ...rows,
  ].join('\n');
}

export function buildReference({ root = DEFAULT_ROOT } = {}) {
  const mcpSource = readMcpSources(root);
  const mcpDoc = read(root, MCP_DOC_REL);
  const dataDoc = read(root, DATA_DOC_REL);
  const skillSource = read(root, SKILL_REL);

  const tools = parseTools(mcpSource);
  const structs = parseStructs(mcpSource);
  const resources = parseResources(mcpSource);

  // 双向集合校验：新增工具/结构/resource 未同步文档 → 失败（不忽略）
  assertSame('MCP 工具集合', uniqSorted(tools.map((t) => t.name)), extractDocTools(mcpDoc));
  const usedStructs = uniqSorted(tools.map((t) => t.paramStruct).filter(Boolean));
  assertSame('MCP 参数结构索引', usedStructs, extractDocStructs(mcpDoc));
  assertSame('MCP resource 模板', uniqSorted(resources.map((r) => r.uri)), extractDocResources(mcpDoc));

  const currentVersion = parseHeaderVersion(skillSource) || 'v0.1';
  const version = bumpVersion(currentVersion);
  const updated = [parseUpdated(mcpDoc), parseUpdated(dataDoc), parseUpdated(skillSource)]
    .filter(Boolean)
    .sort()
    .pop() || '2026-10-21';

  const conventions = demoteHeadings(
    headingSection(mcpDoc, /^##\s+3\.\s+调用约定/, /^##\s+3\.1/),
  );
  const security = demoteHeadings(headingSection(mcpDoc, /^##\s+3\.1/, /^##\s+4\./));
  const resourcesDoc = demoteHeadings(headingSection(mcpDoc, /^##\s+9\./, /^##\s+10\./));
  const aggregate = demoteHeadings(headingSection(dataDoc, /^##\s+9\./, /^###\s+9\.1/));
  const stateMachine = demoteHeadings(headingSection(dataDoc, /^##\s+10\./, /^##\s+11\./));

  const params = paramSection(structs, tools);
  const sourceHash = crypto
    .createHash('sha256')
    .update(mcpSource)
    .update(mcpDoc)
    .update(dataDoc)
    .digest('hex');

  const content = [
    '# Skill：工作台接口参考',
    '',
    '> name: 工作台接口参考',
    '> class: 参考类',
    '> scope: global',
    `> version: ${version}`,
    '> status: active',
    `> updated: ${updated}`,
    '> inject: never',
    '> 面向：所有接入个人工作台 MCP 的 agent（参考类；按需读取，不内联进 prompt）',
    '',
    '> 自动生成，勿手改。生成器：`app/scripts/generate-skill-reference.mjs`。',
    '> 来源：`app/workbench-mcp/src/` 和 `app/src-tauri/src/mcp/mod.rs`（`#[tool]` 声明/参数结构/resource 模板）+',
    '> `app/docs/reference/mcp-api.md`（调用约定/安全模型/resource 说明）+',
    '> `app/docs/reference/data-model.md`（统计口径/任务状态机）。',
    `> 溯源：源码 SHA-256 \`${sourceHash}\`（仅溯源；正文含完整签名/字段/口径）。`,
    '> 发布/升级只能生成待审提案，经 GUI 预览并人工批准后落盘；MCP/Pi 无 skill 文件写权限。',
    '',
    '## 用途',
    '',
    '给接入工作台 MCP 的 agent 一份与代码同步的接口地图：工具名、参数结构/字段、返回值、',
    'resource 指针，以及必须遵守的调用约定、安全边界与统计口径。读它可替代猜测工具行为。',
    '',
    '## 何时',
    '',
    '- 首次接入工作台 MCP，或需要确认某个工具/字段的准确含义时；',
    '- 准备批量写业务数据（待办/报告/决定）前，先核对调用约定与写后联动导出；',
    '- 需要引用统计口径（完成数按 `done_at`、分母三选一）或 `agent_tasks` 八态（含 `awaiting_approval`）时。',
    '',
    '## 流程',
    '',
    '1. 先读本文件的「调用约定」与「安全模型」，确认写面边界；',
    '2. 在工具目录查找目标工具，按参数结构准备字段（`?` = 可选）；',
    '3. 读 resource 指针现用现拉；不要缓存会随版本漂移的正文；',
    '4. 涉及完成/时间/统计时，以「业务口径」章节为唯一解释，不自行推断。',
    '',
    `### 工具目录（${tools.length}）`,
    '',
    toolSection(tools),
    '',
    `### 参数结构（${params.count}）`,
    '',
    params.text,
    '',
    `### Resource 模板（${resources.length}）`,
    '',
    resourceSection(resources),
    '',
    '#### mcp-api.md §9 权威说明',
    '',
    resourcesDoc,
    '',
    '### 调用约定（摘自 mcp-api.md §3）',
    '',
    conventions,
    '',
    '### 安全模型（摘自 mcp-api.md §3.1）',
    '',
    security,
    '',
    '### 业务口径（摘自 data-model.md §9，唯一权威）',
    '',
    aggregate,
    '',
    '### agent_tasks 状态机（摘自 data-model.md §10）',
    '',
    stateMachine,
    '',
    '## 边界',
    '',
    '- 本章节是参考类：**始终只给 resource 指针，不内联进 prompt**；',
    '- 不提供 skill 文件写能力；修订/升级只能生成待办提案，经 GUI 人工批准；',
    '- 工具/字段/口径以源码与 `mcp-api.md`/`data-model.md` 为准；本文件由生成器产出，漂移由 `--check` 拦截；',
    '- 源码 hash 仅用于溯源，不是内容主体；新增工具未同步文档会使生成失败，而不是被静默忽略。',
    '',
  ].join('\n');

  return { content, tools, structs, resources, version, updated, sourceHash };
}

export function checkReference({ root = DEFAULT_ROOT, out = OUT_REL } = {}) {
  const built = buildReference({ root });
  const outPath = path.isAbsolute(out) ? out : path.join(root, out);
  if (!fs.existsSync(outPath)) {
    return { ok: false, reason: `缺少生成物：${outPath}`, built };
  }
  const current = normalizeEol(fs.readFileSync(outPath, 'utf8'));
  if (current === built.content) return { ok: true, built, outPath };
  const a = current.split('\n');
  const b = built.content.split('\n');
  let line = 0;
  while (line < a.length && line < b.length && a[line] === b[line]) line += 1;
  const detail = [
    `生成物漂移：${outPath}`,
    `首个差异在第 ${line + 1} 行：`,
    `  文件: ${a[line] === undefined ? '<EOF>' : a[line]}`,
    `  生成: ${b[line] === undefined ? '<EOF>' : b[line]}`,
  ].join('\n');
  return { ok: false, reason: detail, built, outPath };
}

export function writeReference({ root = DEFAULT_ROOT, out = OUT_REL } = {}) {
  const built = buildReference({ root });
  const outPath = path.isAbsolute(out) ? out : path.join(root, out);
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, built.content, 'utf8');
  return { built, outPath };
}

export async function main(argv = process.argv.slice(2)) {
  let root = DEFAULT_ROOT;
  let out = OUT_REL;
  let check = false;
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--check') check = true;
    else if (a === '--root') root = path.resolve(argv[++i]);
    else if (a.startsWith('--root=')) root = path.resolve(a.slice('--root='.length));
    else if (a === '--out') out = argv[++i];
    else if (a.startsWith('--out=')) out = a.slice('--out='.length);
    else {
      console.error(`未知参数：${a}`);
      return 2;
    }
  }
  if (check) {
    const r = checkReference({ root, out });
    if (r.ok) {
      console.log(`OK：接口参考无漂移（${r.built.tools.length} 工具 / ${r.built.resources.length} resource）`);
      return 0;
    }
    console.error(r.reason);
    return 1;
  }
  const r = writeReference({ root, out });
  console.log(
    `已生成候选：${r.outPath}（${r.built.tools.length} 工具 / ${r.built.resources.length} resource，版本 ${r.built.version}）`,
  );
  return 0;
}

const invokedDirectly =
  process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (invokedDirectly) {
  main()
    .then((code) => {
      process.exitCode = code;
    })
    .catch((e) => {
      console.error(`生成失败：${e.message}`);
      process.exitCode = 1;
    });
}
