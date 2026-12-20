#!/usr/bin/env node
/**
 * Skill 收尾批行为测试（无浏览器、无 Tauri、无真实业务目录）：
 * 1. app/src-ui/js/skill-review.js：init/render、列表→预览→批准/取消、只提交
 *    (todo_id, fingerprint)、无默认自动批准、异步守卫/重复点击禁用、错误可重试；
 * 2. scripts/generate-skill-reference.mjs：真实仓库生成/--check；新增工具未同步文档必须失败
 *    （不允许忽略）；非法工具声明必须失败；生成物漂移必须被 --check 检出。
 *
 * 只读真实仓库作为生成器夹具；所有写操作都在 os.tmpdir() 的临时目录内。
 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';
import {
  buildReference,
  checkReference,
  writeReference,
  parseTools,
  MCP_SOURCES,
  OUT_REL,
} from './generate-skill-reference.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
// 可选只读夹具根：用于隔离 worktree 的脚本验证 F 主仓当前全部来源；默认本仓库。
const REPO = process.env.WB_SKILL_REVIEW_REPO
  ? path.resolve(process.env.WB_SKILL_REVIEW_REPO)
  : path.resolve(HERE, '..', '..');
const results = [];
let failed = 0;

function test(name, fn) {
  try {
    fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}`);
  } catch (e) {
    failed += 1;
    results.push({ name, ok: false, error: e });
    console.error(`FAIL ${name}\n  ${e.stack || e.message}`);
  }
}

async function testAsync(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}`);
  } catch (e) {
    failed += 1;
    results.push({ name, ok: false, error: e });
    console.error(`FAIL ${name}\n  ${e.stack || e.message}`);
  }
}

// ---------------- 最小 DOM stub（只实现组件实际使用的接口） ----------------
class FakeClassList {
  constructor(values = []) {
    this.values = new Set(values.filter(Boolean));
  }
  add(...cs) { cs.forEach((c) => this.values.add(c)); }
  remove(...cs) { cs.forEach((c) => this.values.delete(c)); }
  contains(c) { return this.values.has(c); }
  toggle(c, force) {
    const on = force === undefined ? !this.values.has(c) : Boolean(force);
    if (on) this.values.add(c);
    else this.values.delete(c);
    return on;
  }
  toString() { return [...this.values].join(' '); }
}

class FakeElement {
  constructor(tag, doc) {
    this.tagName = String(tag).toUpperCase();
    this.ownerDocument = doc;
    this.children = [];
    this.parentNode = null;
    this._text = '';
    this._className = '';
    this.classList = new FakeClassList();
    this.style = {};
    this.dataset = {};
    this.disabled = false;
    this.onclick = null;
    this.type = '';
  }
  set className(v) {
    this._className = String(v || '');
    this.classList = new FakeClassList(this._className.split(/\s+/));
  }
  get className() { return this.classList.toString(); }
  set textContent(v) {
    this._text = String(v);
    this.children = [];
  }
  get textContent() {
    return this._text + this.children.map((c) => c.textContent).join('');
  }
  get firstChild() { return this.children[0] || null; }
  appendChild(child) {
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    const i = this.children.indexOf(child);
    if (i >= 0) this.children.splice(i, 1);
    child.parentNode = null;
    return child;
  }
  setAttribute(k, v) { this[k] = v; }
}

function makeDocument() {
  const doc = { createElement: (tag) => new FakeElement(tag, doc) };
  return doc;
}

function all(node, cls, out = []) {
  if (node.classList && node.classList.contains(cls)) out.push(node);
  for (const c of node.children || []) all(c, cls, out);
  return out;
}

function first(node, cls) {
  return all(node, cls)[0] || null;
}

function text(node) {
  return node ? node.textContent : '';
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

function loadComponent() {
  const code = fs.readFileSync(path.join(REPO, 'app/src-ui/js/skill-review.js'), 'utf8');
  // 故意不提供 document / MutationObserver 全局：组件只能经 host.ownerDocument 建节点
  const sandbox = { window: {}, console, setTimeout, clearTimeout };
  vm.createContext(sandbox);
  vm.runInContext(code, sandbox);
  return { api: sandbox.window.SkillReview, code, sandbox };
}

function previewFixture(overrides = {}) {
  return {
    todo_id: 'todo-1',
    todo_title: 'Skill 修订：工作台速览 v0.3',
    todo_status: 'todo',
    todo_done: false,
    target: '工作台速览.md',
    scope: 'global',
    version: 'v0.3',
    base_sha256: 'a'.repeat(64),
    base_version: 'v0.2',
    project_id: null,
    project_name: null,
    fingerprint: 'f'.repeat(64),
    old_text: '旧完整文本',
    new_text: '新完整文本\n第二行',
    diff: [
      { kind: 'remove', old_line: 1, new_line: null, text: '旧完整文本' },
      { kind: 'add', old_line: null, new_line: 1, text: '新完整文本' },
      { kind: 'add', old_line: null, new_line: 2, text: '第二行' },
    ],
    conflicts: [],
    warnings: [],
    can_apply: true,
    is_new: false,
    resume: false,
    ...overrides,
  };
}

const DEFAULT_PROPOSALS = [
  {
    todo_id: 'todo-1',
    title: 'Skill 修订：工作台速览 v0.3',
    target: '工作台速览.md',
    version: 'v0.3',
    status: 'todo',
    reason: '补充边界',
  },
];

function makeApi({ proposals = DEFAULT_PROPOSALS, preview = previewFixture(), apply = null } = {}) {
  const calls = { list: 0, preview: [], apply: [] };
  return {
    calls,
    async listSkillProposals() {
      calls.list += 1;
      return proposals;
    },
    async previewSkillRevision(todoId) {
      calls.preview.push(todoId);
      if (typeof preview === 'function') return preview(todoId, calls);
      return preview;
    },
    async applySkillRevision(todoId, fingerprint) {
      calls.apply.push([todoId, fingerprint]);
      if (typeof apply === 'function') return apply(todoId, fingerprint, calls);
      return { message: '已应用修订（测试）' };
    },
  };
}

function makeHost() {
  const doc = makeDocument();
  const host = doc.createElement('div');
  host.ownerDocument = doc;
  return host;
}

// ---------------- 组件行为 ----------------
await testAsync('init 显式依赖：缺 host/api 直接抛错', async () => {
  const { api: SR } = loadComponent();
  assert.throws(() => SR.init({}), /宿主元素|host/);
  assert.throws(() => SR.init({ host: makeHost() }), /api/);
  await assert.rejects(SR.render(), /未初始化/);
});

await testAsync('列表→预览→批准：只提交 todo_id+fingerprint，绝不默认自动批准', async () => {
  const { api: SR } = loadComponent();
  const pv = previewFixture();
  const api = makeApi({ proposals: [{ todo_id: pv.todo_id, title: pv.todo_title, target: pv.target, version: pv.version, status: 'todo', reason: '补充边界' }], preview: pv });
  const host = makeHost();
  await SR.init({ host, api });

  assert.equal(api.calls.list, 1);
  assert.equal(api.calls.apply.length, 0, 'init/render 绝不能自动批准');
  // render() 是显式公开入口：重新拉取列表，仍不得自动批准
  await SR.render();
  assert.equal(api.calls.list, 2);
  assert.equal(api.calls.apply.length, 0);
  assert.ok(first(host, 'sr-item-btn'), '应渲染提案列表');
  assert.match(text(first(host, 'sr-item-meta')), /工作台速览\.md/);

  const item = first(host, 'sr-item-btn');
  await item.onclick();
  assert.deepEqual(api.calls.preview, [pv.todo_id]);
  assert.equal(api.calls.apply.length, 0, '打开预览不能触发应用');

  const body = text(host);
  assert.ok(body.includes(pv.todo_title), '显示来源提案标题');
  assert.ok(body.includes(pv.target), '显示完整目标');
  assert.ok(body.includes(pv.fingerprint), '显示实际 fingerprint');
  assert.ok(body.includes('旧完整文本'), '显示旧文全文');
  assert.ok(body.includes('新完整文本'), '显示新文全文');
  assert.ok(all(host, 'sr-diff-add').length >= 1, '显示行差异');

  const approve = first(host, 'sr-approve');
  assert.ok(approve, '存在批准按钮');
  assert.equal(approve.disabled, false);
  await approve.onclick();
  assert.deepEqual(api.calls.apply, [[pv.todo_id, pv.fingerprint]], '只提交 id+fingerprint');
  assert.equal(api.calls.apply[0].length, 2, '不得提交 content/target 字段');
  assert.ok(text(host).includes('已应用修订'));
});

await testAsync('重复点击/异步守卫：应用只发一次，按钮禁用', async () => {
  const { api: SR } = loadComponent();
  const api = makeApi();
  const d = deferred();
  api.applySkillRevision = async (todoId, fingerprint) => {
    api.calls.apply.push([todoId, fingerprint]);
    return d.promise;
  };
  const host = makeHost();
  await SR.init({ host, api });
  await first(host, 'sr-item-btn').onclick();
  const approve = first(host, 'sr-approve');
  const pending = approve.onclick();
  assert.equal(api.calls.apply.length, 1);
  // 同一按钮的第二次点击：busy 守卫
  const second = approve.onclick();
  assert.equal(second, undefined);
  assert.equal(api.calls.apply.length, 1, '重复点击不得重复提交');
  // 重新绘制后的按钮必须是 disabled
  assert.equal(first(host, 'sr-approve').disabled, true);
  d.resolve({ message: 'ok' });
  await pending;
  assert.equal(api.calls.apply.length, 1);
});

await testAsync('预览失败可重试：重试按钮重新预览而不是静默刷新', async () => {
  const { api: SR } = loadComponent();
  let n = 0;
  const api = makeApi({
    preview: () => {
      n += 1;
      if (n === 1) throw new Error('网络抖动');
      return previewFixture();
    },
  });
  const host = makeHost();
  await SR.init({ host, api });
  await first(host, 'sr-item-btn').onclick();
  assert.ok(text(host).includes('预览失败'));
  assert.equal(api.calls.apply.length, 0);
  const retry = first(host, 'sr-retry');
  assert.ok(retry, '错误态应有重试按钮');
  await retry.onclick();
  assert.deepEqual(api.calls.preview, ['todo-1', 'todo-1']);
  assert.ok(first(host, 'sr-approve'), '重试成功后进入预览');
});

await testAsync('应用失败可重试：错误提示保留预览，重试再次提交', async () => {
  const { api: SR } = loadComponent();
  let n = 0;
  const api = makeApi({
    apply: async () => {
      n += 1;
      if (n === 1) throw new Error('数据库忙');
      return { message: '重试成功' };
    },
  });
  const host = makeHost();
  await SR.init({ host, api });
  await first(host, 'sr-item-btn').onclick();
  await first(host, 'sr-approve').onclick();
  assert.equal(api.calls.apply.length, 1);
  assert.ok(text(host).includes('应用失败（可重试）'));
  assert.ok(first(host, 'sr-approve'), '失败后仍保留预览与手动批准入口');
  await first(host, 'sr-retry').onclick();
  assert.equal(api.calls.apply.length, 2);
  assert.ok(text(host).includes('重试成功'));
});

await testAsync('冲突不可应用：批准按钮禁用且点击不提交', async () => {
  const { api: SR } = loadComponent();
  const pv = previewFixture({ can_apply: false, conflicts: ['base 冲突：目标已被修改'] });
  const api = makeApi({ preview: pv });
  const host = makeHost();
  await SR.init({ host, api });
  await first(host, 'sr-item-btn').onclick();
  assert.ok(text(host).includes('base 冲突'));
  const approve = first(host, 'sr-approve');
  assert.equal(approve.disabled, true);
  await approve.onclick();
  assert.equal(api.calls.apply.length, 0);
});

await testAsync('取消返回列表且不提交', async () => {
  const { api: SR } = loadComponent();
  const api = makeApi();
  const host = makeHost();
  await SR.init({ host, api });
  await first(host, 'sr-item-btn').onclick();
  await first(host, 'sr-cancel').onclick();
  assert.equal(api.calls.apply.length, 0);
  assert.ok(first(host, 'sr-item-btn'));
});

await testAsync('实现不使用 MutationObserver / 全局节点自动发现', async () => {
  const { code, sandbox } = loadComponent();
  assert.equal(sandbox.MutationObserver, undefined);
  assert.ok(!code.includes('new MutationObserver'), '不得使用 MutationObserver');
  assert.ok(!code.includes('new window.MutationObserver'), '不得使用 MutationObserver');
  assert.ok(!code.includes('querySelector'), '不得自动寻找全局节点');
  assert.ok(code.includes('window.SkillReview'));
  assert.ok(/init\s*,?\s*render|return\s*{\s*init\s*,\s*render\s*}/.test(code));
});

// ---------------- 生成器 ----------------
function fixtureRoot() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wb-skill-gen-'));
  for (const rel of [
    ...MCP_SOURCES,
    'app/docs/reference/mcp-api.md',
    'app/docs/reference/data-model.md',
    'app/templates/工作台接口参考.md',
  ]) {
    const dst = path.join(root, rel);
    fs.mkdirSync(path.dirname(dst), { recursive: true });
    fs.copyFileSync(path.join(REPO, rel), dst);
  }
  return root;
}

test('生成器：真实仓库可生成完整工具签名/字段/口径与 resource', () => {
  const built = buildReference({ root: REPO });
  assert.equal(built.tools.length, 49);
  for (const name of ['assign_todo_agent','dispatch_task','dispatch_business_task']) {
    assert.ok(!built.tools.some(t => t.name === name), '已停用的派发入口仍在工具清单中 ' + name);
  }
  for (const name of ['create_board','get_todo','get_work_focus','list_report_completions',
    'create_decision','resolve_decision','drop_decision','write_report_section',
    'list_plugin_extensions','plugin_query','plugin_action','list_agent_tasks','get_agent_task','cancel_task']) {
    assert.ok(built.tools.some(t => t.name === name), '缺少桌面同源工具 ' + name);
  }
  for (const field of ['note_id','todo_title','expected']) {
    assert.ok(built.content.includes('| `' + field + '` |'), '缺少同步参数 ' + field);
  }
  assert.equal(built.resources.length, 9);
  const [major, minor] = built.version.replace(/^v/, '').split('.').map(Number);
  assert.ok(
    major > 1 || (major === 1 && minor > 0),
    `参考候选必须高于 v1.0，实际 ${built.version}`,
  );
  assert.ok(built.content.includes('自动生成，勿手改'));
  assert.ok(built.content.includes('## 用途') && built.content.includes('## 何时'));
  assert.ok(built.content.includes('## 流程') && built.content.includes('## 边界'));
  assert.ok(built.content.includes('| `keyword` | `Option<String>` | 否 |'));
  assert.ok(built.content.includes('workbench://status'));
  assert.ok(built.content.includes('done_at'));
  assert.ok(built.content.includes('agent_tasks'));
  for (const t of built.tools) assert.ok(built.content.includes('`' + t.name + '`'), `缺工具 ${t.name}`);
});

test('生成器：--check 对已提交候选无漂移', () => {
  const r = checkReference({ root: REPO });
  if (!r.ok) throw new Error(r.reason);
  assert.ok(fs.existsSync(path.join(REPO, OUT_REL)));
});

test('生成器：新增工具未同步 mcp-api.md 必须失败（不能忽略新增工具）', () => {
  const root = fixtureRoot();
  try {
    const p = path.join(root, 'app/src-tauri/src/mcp/mod.rs');
    const src = fs.readFileSync(p, 'utf8');
    const implIdx = src.indexOf('impl Local {');
    const close = src.indexOf('\n}', implIdx) + 1;
    assert.ok(implIdx > 0 && close > 0);
    const extra = [
      '',
      '    #[tool(description = "新增测试工具：漂移检测", annotations(read_only_hint = true))]',
      '    async fn fake_new_tool(&self, Parameters(p): Parameters<DateParam>) -> Result<Json<model::Todo>, McpError> {',
      '        let _ = p;',
      '        unreachable!()',
      '    }',
    ].join('\n');
    fs.writeFileSync(p, src.slice(0, close) + extra + '\n' + src.slice(close));
    assert.throws(
      () => buildReference({ root }),
      (e) => e.message.includes('fake_new_tool') && e.message.includes('工具集合'),
      '新增工具必须让生成失败并点名遗漏工具',
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('生成器：共享工具与桌面工具重名时拒绝生成', () => {
  const root = fixtureRoot();
  try {
    const p = path.join(root, 'app/src-tauri/src/mcp/mod.rs');
    const src = fs.readFileSync(p, 'utf8');
    fs.writeFileSync(p, src.replace('async fn get_setting(', 'async fn get_day('));
    assert.throws(() => buildReference({ root }), /工具重复声明：get_day/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('生成器：同一个工具的单行和 rustfmt 多行声明等价', () => {
  const signature = 'async fn example(&self) -> Result<Json<Items<Record>>, McpError> {';
  const one = '#[tool(description = "demo", annotations(read_only_hint = true))]';
  const many = '#[tool(\n    description = "demo",\n    annotations(read_only_hint = true)\n)]';
  const parsed = parseTools(one + '\n' + signature);
  assert.equal(parsed[0].name, 'example');
  assert.deepEqual(parseTools(many + '\n' + signature), parsed);
  assert.throws(() => parseTools(one + '\n' + signature + '\n#[tool]'), /声明格式非法/);
});

test('生成器：非法工具声明格式必须失败', () => {
  const root = fixtureRoot();
  try {
    const p = path.join(root, 'app/workbench-mcp/src/tools.rs');
    let src = fs.readFileSync(p, 'utf8');
    const end = src.indexOf('async fn get_day(');
    const close = src.lastIndexOf(']', end);
    assert.ok(end > 0 && close > src.lastIndexOf('#[tool(', end));
    src = src.slice(0, close) + src.slice(close + 1);
    fs.writeFileSync(p, src);
    assert.throws(
      () => buildReference({ root }),
      (e) => e.message.includes('声明格式非法') || e.message.includes('只解析出'),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('生成器：--check 检出源码变化造成的生成物漂移', () => {
  const root = fixtureRoot();
  try {
    writeReference({ root });
    const p = path.join(root, 'app/workbench-mcp/src/tools.rs');
    const src = fs.readFileSync(p, 'utf8');
    fs.writeFileSync(p, src.replace('读取某日全部信息：待办、随手记、日报', '读取某日全部信息（漂移）：待办、随手记、日报'));
    const r = checkReference({ root });
    assert.equal(r.ok, false);
    assert.ok(r.reason.includes('生成物漂移'), r.reason);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('生成器：全部来源与生成物 LF/CRLF 等价，真实内容变化仍失败', () => {
  const root = fixtureRoot();
  const sources = [
    ...MCP_SOURCES,
    'app/docs/reference/mcp-api.md',
    'app/docs/reference/data-model.md',
    'app/templates/工作台接口参考.md',
  ];
  const rewrite = (file, eol) => {
    const text = fs.readFileSync(file, 'utf8').replace(/\r\n?/g, '\n');
    fs.writeFileSync(file, eol === 'crlf' ? text.replace(/\n/g, '\r\n') : text);
  };
  try {
    const lfBuilt = buildReference({ root });
    const { outPath } = writeReference({ root });
    assert.equal(checkReference({ root }).ok, true, 'LF 来源 + LF 生成物应通过');

    // 全部来源 CRLF，生成物仍 LF：语义未变，hash/内容应等价
    for (const rel of sources) rewrite(path.join(root, rel), 'crlf');
    const crlfBuilt = buildReference({ root });
    assert.equal(crlfBuilt.content, lfBuilt.content);
    assert.equal(crlfBuilt.sourceHash, lfBuilt.sourceHash);
    assert.equal(checkReference({ root }).ok, true, 'CRLF 来源 + LF 生成物应通过');

    // 全部来源 CRLF + 生成物 CRLF
    rewrite(outPath, 'crlf');
    assert.equal(checkReference({ root }).ok, true, 'CRLF 来源 + CRLF 生成物应通过');

    // 全部来源 LF + 生成物 LF 回归
    for (const rel of sources) rewrite(path.join(root, rel), 'lf');
    rewrite(outPath, 'lf');
    assert.equal(checkReference({ root }).ok, true, 'LF 来源 + LF 生成物回归应通过');

    // 真实正文变化（非换行）仍必须失败
    const mcp = path.join(root, 'app/workbench-mcp/src/tools.rs');
    const before = fs.readFileSync(mcp, 'utf8');
    const marker = '读取某日全部信息：待办、随手记、日报';
    assert.ok(before.includes(marker));
    fs.writeFileSync(mcp, before.replace(marker, `${marker}（真实内容变化）`));
    rewrite(mcp, 'crlf');
    const r = checkReference({ root });
    assert.equal(r.ok, false, '真实内容变化必须被 --check 检出');
    assert.ok(r.reason.includes('生成物漂移'), r.reason);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('生成器：文档缺少工具/结构/资源也必须失败', () => {
  const root = fixtureRoot();
  try {
    const p = path.join(root, 'app/docs/reference/mcp-api.md');
    const src = fs.readFileSync(p, 'utf8');
    // 去掉 get_day 的 heading（§4 工具集合校验应点名）
    fs.writeFileSync(p, src.replace(/### `get_day`\r?\n/, ''));
    assert.throws(
      () => buildReference({ root }),
      (e) => e.message.includes('get_day') && e.message.includes('工具集合'),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
  const root2 = fixtureRoot();
  try {
    const p = path.join(root2, 'app/docs/reference/mcp-api.md');
    const src = fs.readFileSync(p, 'utf8');
    fs.writeFileSync(p, src.replace(/\n\|\s*`workbench:\/\/status`[^\n]*/, '\n'));
    assert.throws(
      () => buildReference({ root: root2 }),
      (e) => e.message.includes('resource'),
    );
  } finally {
    fs.rmSync(root2, { recursive: true, force: true });
  }
});

// ---------------- 汇总 ----------------
const passed = results.filter((r) => r.ok).length;
console.log(`\n${passed}/${results.length} passed, ${failed} failed`);
if (failed) process.exitCode = 1;
