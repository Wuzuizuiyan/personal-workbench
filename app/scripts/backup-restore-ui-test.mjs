#!/usr/bin/env node
/* 完整备份/恢复 UI 行为测试：无浏览器、无 Tauri、无真实文件。 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, '..', '..');
const results = [];

async function test(name, fn) {
  try {
    await fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}`);
  } catch (e) {
    results.push({ name, ok: false, error: e });
    console.error(`FAIL ${name}\n  ${e.stack || e.message}`);
  }
}

function deferred() {
  let resolve; let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

class ClassList {
  constructor(v = []) { this.v = new Set(v.filter(Boolean)); }
  add(...xs) { xs.forEach((x) => this.v.add(x)); }
  remove(...xs) { xs.forEach((x) => this.v.delete(x)); }
  contains(x) { return this.v.has(x); }
  toggle(x, force) {
    const on = force === undefined ? !this.v.has(x) : !!force;
    if (on) this.v.add(x); else this.v.delete(x);
    return on;
  }
  toString() { return [...this.v].join(' '); }
}

function attrName(raw) {
  if (!raw.startsWith('data-')) return raw;
  return raw.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
}

class El {
  constructor(tag, doc) {
    this.tagName = String(tag).toUpperCase();
    this.ownerDocument = doc;
    this.children = [];
    this.parentNode = null;
    this._text = '';
    this._className = '';
    this.classList = new ClassList();
    this._attrs = {};
    this.dataset = {};
    this.style = {};
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this.value = '';
    this.type = '';
    this.placeholder = '';
    this.autocomplete = '';
    this.onclick = null;
    this.oninput = null;
    this.onchange = null;
  }
  set className(v) { this._className = String(v || ''); this.classList = new ClassList(this._className.split(/\s+/)); }
  get className() { return this._className; }
  set textContent(v) { this._text = String(v ?? ''); this.children = []; }
  get textContent() { return this._text + this.children.map((c) => c.textContent).join(''); }
  get firstChild() { return this.children[0] || null; }
  appendChild(c) { if (c.parentNode) c.parentNode.removeChild(c); c.parentNode = this; this.children.push(c); return c; }
  removeChild(c) { const i = this.children.indexOf(c); if (i >= 0) this.children.splice(i, 1); c.parentNode = null; return c; }
  setAttribute(k, v) { this._attrs[k] = String(v); }
  getAttribute(k) { return this._attrs[k] ?? null; }
  _matches(sel) {
    return String(sel).split(',').some((part) => {
      let s = part.trim();
      if (!s) return false;
      const attr = s.match(/\[([^=\]]+)(?:="([^"]*)")?\]/);
      if (attr) {
        const key = attrName(attr[1]);
        const v = this._attrs[attr[1]] ?? this.dataset[key] ?? this.dataset[attr[1]];
        if (attr[2] !== undefined && String(v) !== attr[2]) return false;
        s = s.replace(attr[0], '');
        if (!s) return true;
      }
      const classes = [...s.matchAll(/\.([\w-]+)/g)].map((m) => m[1]);
      if (classes.some((c) => !this.classList.contains(c))) return false;
      s = s.replace(/\.[\w-]+/g, '').trim();
      return !s || this.tagName === s.toUpperCase();
    });
  }
  _findAll(sel, out = []) {
    for (const c of this.children) {
      if (c._matches(sel)) out.push(c);
      c._findAll(sel, out);
    }
    return out;
  }
  querySelector(sel) { return this._findAll(sel)[0] || null; }
  querySelectorAll(sel) { return this._findAll(sel); }
  focus() {}
}

function makeDoc() {
  const doc = { body: new El('body'), createElement: (t) => new El(t, doc) };
  return doc;
}

function loadComponent(intervals) {
  const code = fs.readFileSync(path.join(REPO, 'app/src-ui/js/backup-restore.js'), 'utf8');
  const sandbox = {
    window: {},
    console,
    crypto: { getRandomValues(a) { a[0] = 123; a[1] = 456; return a; } },
    setInterval: (fn) => { intervals.push(fn); return intervals.length; },
    clearInterval: () => {},
  };
  vm.createContext(sandbox);
  vm.runInContext(code, sandbox);
  return sandbox.window.BackupRestore;
}

function text(node) { return node ? node.textContent : ''; }
function byText(root, tag, needle) {
  return root._findAll(tag).find((e) => e.textContent.includes(needle));
}

function preview(pathValue = 'C:\\tmp\\pkg.json') {
  return {
    path: pathValue, package_sha256: 'sha-abc', format: 'workbench-backup',
    format_version: 1, kind: 'full', schema_version: 9, current_schema_version: 9,
    created_at: '2026-10-21 12:00:00', table_counts: { todos: 2 },
    file_counts: { pi: 1 }, total_file_bytes: 120,
    roots: [{ category: 'pi', path: 'C:\\data\\pi', exists: true, file_count: 1 }],
    warnings: ['测试警告'], missing_components: ['archives'], external_settings_paths: [],
    legacy: false, can_restore: true, requires_full_replace: true,
  };
}

function mount(H, options = {}) {
  const host = H.doc.createElement('div');
  H.doc.body.appendChild(host);
  const calls = {
    create: [], preview: [], restore: [], progress: [], cancel: [],
  };
  const dialogs = [];
  const api = {
    createFullBackup: options.createFullBackup || ((destination, kind, op) => {
      calls.create.push([destination, kind, op]);
      return Promise.resolve({ path: destination, package_sha256: 'sha-created' });
    }),
    previewBackupFile: options.previewBackupFile || ((p) => {
      calls.preview.push(p);
      return Promise.resolve(preview(p));
    }),
    restoreFullBackup: options.restoreFullBackup || ((p, sha, op) => {
      calls.restore.push([p, sha, op]);
      return Promise.resolve({
        status: 'restored', package_sha256: sha, auto_backup_path: 'C:\\tmp\\before.json',
        restored_tables: 1, restored_files: 2, change_revision: 7, warnings: [],
      });
    }),
    backupProgress: options.backupProgress || ((op) => {
      calls.progress.push(op);
      return Promise.resolve({ phase: 'waiting', message: '等待维护', current: 1, total: 10, cancellable: true });
    }),
    cancelBackupWait: options.cancelBackupWait || ((op) => { calls.cancel.push(op); return Promise.resolve(); }),
  };
  const Dialog = {
    form: async (opts) => {
      dialogs.push(opts);
      return options.dialogResult === undefined ? { destination: 'C:\\tmp\\full.json' } : options.dialogResult;
    },
  };
  const apiObj = H.BackupRestore.mount(host, { api, Dialog, onRestored: options.onRestored });
  return { host, apiObj, api, calls, dialogs };
}

const H = { doc: makeDoc(), intervals: [], BackupRestore: loadComponent([]) };
H.BackupRestore = loadComponent(H.intervals);

await test('mount 缺 api 明确报错，且不触碰 window.prompt/confirm', async () => {
  const doc = makeDoc();
  const host = doc.createElement('div');
  assert.throws(() => H.BackupRestore.mount(host, { api: {}, Dialog: { form: async () => null } }), /missing api/);
});

await test('创建备份：Dialog 路径、双击防重、等待取消、完成显示 path/hash', async () => {
  const create = deferred();
  const env = mount(H, {
    createFullBackup: (d, k, op) => { env.calls.create.push([d, k, op]); return create.promise; },
  });
  const createBtn = byText(env.host, 'button', '创建完整备份');
  const pathInput = env.host.querySelector('.br-path');
  createBtn.onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(env.dialogs.length, 1);
  assert.equal(createBtn.disabled, true);
  assert.equal(pathInput.disabled, false);
  assert.equal(env.calls.create.length, 1);
  assert.equal(env.calls.create[0][1], 'full');
  assert.equal(env.host.querySelector('.br-progress').hidden, false);
  createBtn.onclick();
  assert.equal(env.dialogs.length, 1);
  create.resolve({ path: 'C:\\tmp\\full.json', package_sha256: 'sha-created' });
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(env.host.querySelector('.br-status')), /备份完成/);
  assert.equal(pathInput.value, 'C:\\tmp\\full.json');
  assert.equal(env.host.querySelector('.br-progress').hidden, true);
  assert.equal(createBtn.disabled, false);
});

await test('创建期间编辑路径不被成功结果覆盖，结果卡独立显示输出路径', async () => {
  const create = deferred();
  const env = mount(H, {
    dialogResult: { destination: 'C:\\tmp\\created.json' },
    createFullBackup: () => create.promise,
  });
  const input = env.host.querySelector('.br-path');
  input.value = 'C:\\tmp\\typed-before.json';
  byText(env.host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  input.value = 'C:\\tmp\\typed-during.json';
  create.resolve({ path: 'C:\\tmp\\created.json', package_sha256: 'sha' });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(input.value, 'C:\\tmp\\typed-during.json');
  assert.match(text(env.host.querySelector('.br-preview')), /C:\\tmp\\created\.json/);
});

await test('预览覆盖范围按 kind/legacy 区分，缺项/外部路径用用户文案，主卡显示数据概览', async () => {
  const cases = [
    { kind: 'full', legacy: false, expected: /整包替换数据库、旧版会话\/队列、Skills、插件和讨论存档/ },
    { kind: 'json', legacy: false, expected: /Skills、插件、讨论存档保留当前内容/ },
    { kind: 'json', legacy: true, expected: /旧 JSON 只恢复导出的记录/ },
    { kind: 'db', legacy: true, expected: /旧 \.db 只恢复数据库/ },
  ];
  for (const c of cases) {
    const env = mount(H, {
      previewBackupFile: async (p) => ({
        ...preview(p), kind: c.kind, legacy: c.legacy,
        file_counts: c.legacy ? {} : { pi: 1 },
        missing_components: ['pi_native', 'pi_queue', 'skills', 'archives'],
        external_settings_paths: ['C:\\old\\export'],
      }),
    });
    const input = env.host.querySelector('.br-path');
    input.value = 'C:\\tmp\\scope.json';
    byText(env.host, 'button', '校验 / 预览').onclick();
    await new Promise((r) => setTimeout(r, 0));
    const body = text(env.host);
    assert.match(body, c.expected);
    assert.match(body, /旧版会话正文/);
    assert.match(body, /旧版队列文件/);
    assert.match(body, /旧版会话授权和待审批请求将失效/);
    assert.match(body, /旧版后台任务不会自动运行/);
    assert.doesNotMatch(body, /Pi 会话|Pi 待执行队列|打开会话面板|模型密钥|前往助理页|重新批准|重新确认授权/);
    assert.match(body, /Skills/);
    assert.match(body, /讨论存档/);
    assert.match(body, c.kind === 'db' ? /数据库（旧 \.db）/ : /数据库 2 行/);
    assert.match(body, c.kind === 'db' ? /旧版会话不包含/ :
      c.legacy ? /旧版会话\/队列 0 文件/ : /旧版会话\/队列 1 文件/);
    assert.match(body, /按当前管理根\/导出位置重新绑定/);
    assert.doesNotMatch(body, /pi_native|pi_queue/);
    if (c.kind === 'db') {
      assert.match(body, /旧数据库备份包/);
      assert.ok(!body.includes('完整备份包'));
    }
  }
});

await test('恢复成功调用一次 onRestored，结果卡保留；刷新失败可重试且不再次恢复', async () => {
  let restoreCalls = 0;
  let refreshCalls = 0;
  let failRefresh = true;
  const env = mount(H, {
    onRestored: async () => {
      refreshCalls++;
      if (failRefresh) throw new Error('plugin refresh failed');
    },
    restoreFullBackup: async (p, sha, op) => {
      restoreCalls++;
      return {
        status: 'restored', package_sha256: sha, auto_backup_path: 'C:\\tmp\\before.json',
        restored_tables: 1, restored_files: 2, change_revision: 7, warnings: [],
      };
    },
  });
  const input = env.host.querySelector('.br-path');
  input.value = 'C:\\tmp\\pkg.json';
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const cb = env.host.querySelector('.br-confirm-check');
  cb.checked = true;
  cb.onchange();
  env.host.querySelector('.br-restore').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(restoreCalls, 1);
  assert.equal(refreshCalls, 1);
  assert.match(text(env.host), /恢复完成/);
  assert.match(text(env.host), /界面刷新失败/);
  const retry = byText(env.host, 'button', '重试刷新');
  assert.ok(retry);
  failRefresh = false;
  retry.onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(refreshCalls, 2);
  assert.equal(restoreCalls, 1, '重试刷新不得再次恢复');
  assert.match(text(env.host), /数据与插件清单已刷新/);
});

await test('刷新重试挂起期间 preview/create/双击重试都不能开新操作或覆盖新结果', async () => {
  const refreshes = [];
  let restoreCalls = 0;
  const env = mount(H, {
    onRestored: () => new Promise((resolve, reject) => { refreshes.push({ resolve, reject }); }),
    restoreFullBackup: async (p, sha) => {
      restoreCalls++;
      return {
        status: 'restored', package_sha256: sha, auto_backup_path: 'C:\\tmp\\before.json',
        restored_tables: 1, restored_files: 1, change_revision: 1, warnings: [],
      };
    },
  });
  const input = env.host.querySelector('.br-path');
  input.value = 'C:\\tmp\\pkg.json';
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const beforePreview = env.calls.preview.length;
  const beforeDialogs = env.dialogs.length;
  const cb = env.host.querySelector('.br-confirm-check');
  cb.checked = true;
  cb.onchange();
  env.host.querySelector('.br-restore').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(refreshes.length, 1);
  refreshes[0].reject(new Error('first refresh fail'));
  await new Promise((r) => setTimeout(r, 0));
  const retry = byText(env.host, 'button', '重试刷新');
  assert.ok(retry);
  retry.onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(refreshes.length, 2);
  await env.apiObj.preview('C:\\tmp\\other.json');
  await env.apiObj.create('full');
  assert.equal(env.calls.preview.length, beforePreview);
  assert.equal(env.dialogs.length, beforeDialogs);
  retry.onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(refreshes.length, 2);
  refreshes[1].resolve();
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(env.host), /数据与插件清单已刷新/);
  assert.equal(restoreCalls, 1);
});

await test('销毁后迟到 restore 结果不调用 onRestored', async () => {
  const pending = deferred();
  let refreshCalls = 0;
  const env = mount(H, {
    onRestored: async () => { refreshCalls++; },
    restoreFullBackup: () => pending.promise,
  });
  const input = env.host.querySelector('.br-path');
  input.value = 'C:\\tmp\\pkg.json';
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const cb = env.host.querySelector('.br-confirm-check');
  cb.checked = true;
  cb.onchange();
  env.host.querySelector('.br-restore').onclick();
  await new Promise((r) => setTimeout(r, 0));
  env.apiObj.destroy();
  pending.resolve({
    status: 'restored', package_sha256: 'sha', auto_backup_path: 'before',
    restored_tables: 1, restored_files: 1, change_revision: 1, warnings: [],
  });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(refreshCalls, 0);
  assert.equal(env.host.children.length, 0);
});

await test('JSON 全量导出走同一等待流程，kind=json', async () => {
  const env = mount(H, { dialogResult: { destination: 'C:\\tmp\\all.json' } });
  await env.apiObj.create('json');
  assert.equal(env.calls.create.length, 1);
  assert.equal(env.calls.create[0][1], 'json');
  assert.match(env.dialogs[0].title, /JSON/);
});

await test('取消等待使用当前 operationId；取消失败可见；Dialog 取消不清未提交路径', async () => {
  const create = deferred();
  const cancel = deferred();
  const env = mount(H, {
    createFullBackup: (d, k, op) => { env.calls.create.push([d, k, op]); return create.promise; },
    cancelBackupWait: (op) => { env.calls.cancel.push(op); return cancel.promise; },
  });
  const pathInput = env.host.querySelector('.br-path');
  pathInput.value = 'C:\\tmp\\typed.json';
  byText(env.host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const op = env.calls.create[0][2];
  byText(env.host, 'button', '取消等待').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.deepEqual(env.calls.cancel, [op]);
  cancel.reject(new Error('cancel failed'));
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(env.host.querySelector('.br-status')), /取消失败/);
  create.resolve({ path: 'C:\\tmp\\typed.json', package_sha256: 'sha' });
  await new Promise((r) => setTimeout(r, 0));

  const cancelMount = mount(H, { dialogResult: null });
  const p = cancelMount.host.querySelector('.br-path');
  p.value = '未提交路径';
  byText(cancelMount.host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(p.value, '未提交路径');
  assert.equal(cancelMount.calls.create.length, 0);
});

await test('预览失败可重试；路径改变清空预览；恢复只用已显示 path+sha+勾确认', async () => {
  let fail = true;
  const env = mount(H, {
    previewBackupFile: (p) => {
      env.calls.preview.push(p);
      if (fail) { fail = false; return Promise.reject(new Error('bad package')); }
      return Promise.resolve(preview(p));
    },
  });
  const input = env.host.querySelector('.br-path');
  input.value = 'C:\\tmp\\pkg.json';
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(env.host.querySelector('.br-status')), /预览失败/);
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const restoreBtn = env.host.querySelector('.br-restore');
  assert.ok(restoreBtn);
  assert.equal(restoreBtn.disabled, true);
  input.value = 'C:\\tmp\\other.json';
  input.oninput();
  assert.equal(env.host.querySelector('.br-restore'), null);
  assert.match(text(env.host.querySelector('.br-status')), /路径已改变/);

  input.value = 'C:\\tmp\\pkg.json';
  byText(env.host, 'button', '校验 / 预览').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const cb = env.host.querySelector('.br-confirm-check');
  const btn = env.host.querySelector('.br-restore');
  assert.equal(btn.disabled, true);
  cb.checked = true;
  cb.onchange();
  assert.equal(btn.disabled, false);
  btn.onclick();
  btn.onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(env.calls.restore.length, 1);
  assert.deepEqual(env.calls.restore[0].slice(0, 2), ['C:\\tmp\\pkg.json', 'sha-abc']);
  assert.match(text(env.host.querySelector('.br-status')), /恢复完成/);
  assert.match(text(env.host), /旧版会话授权已撤销，待审批请求已失效/);
  assert.match(text(env.host), /旧版后台任务不会自动运行/);
  assert.doesNotMatch(text(env.host), /重新批准|重新确认授权|重新派发/);
  assert.match(text(env.host), /change revision/);
});

await test('进度轮询不重叠，操作结束/下一操作后旧 progress 不更新', async () => {
  const intervals = [];
  const BR = loadComponent(intervals);
  const doc = makeDoc();
  const host = doc.createElement('div');
  doc.body.appendChild(host);
  const progressResolvers = [];
  const creates = [];
  let dialogCalls = 0;
  const inst = BR.mount(host, {
    api: {
      createFullBackup: () => new Promise((resolve) => { creates.push(resolve); }),
      previewBackupFile: async (p) => preview(p),
      restoreFullBackup: async () => ({}),
      backupProgress: () => new Promise((resolve) => { progressResolvers.push(resolve); }),
      cancelBackupWait: async () => {},
    },
    Dialog: { form: async () => { dialogCalls++; return { destination: 'C:\\tmp\\progress.json' }; } },
  });
  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const tickA = intervals[intervals.length - 1];
  tickA();
  await new Promise((r) => setTimeout(r, 0));
  tickA(); // 不重叠
  assert.equal(progressResolvers.length, 1);
  progressResolvers[0]({ phase: 'waiting', message: 'A 进度', current: 1, total: 2, cancellable: true });
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(host.querySelector('.br-progress-text')), /A 进度/);

  creates[0]({ path: 'C:\\tmp\\a.json', package_sha256: 'a' });
  await new Promise((r) => setTimeout(r, 0));
  const afterEnd = text(host.querySelector('.br-progress-text'));
  tickA(); // 操作结束后的旧 tick
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progressResolvers.length, 1);
  assert.equal(text(host.querySelector('.br-progress-text')), afterEnd);

  // 下一操作开始后，上一操作的旧 progress 响应不能改新进度
  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(dialogCalls, 2);
  const tickB = intervals[intervals.length - 1];
  tickB();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progressResolvers.length, 2);
  progressResolvers[1]({ phase: 'waiting', message: 'B 进度', current: 1, total: 3, cancellable: true });
  await new Promise((r) => setTimeout(r, 0));
  assert.match(text(host.querySelector('.br-progress-text')), /B 进度/);
  tickA(); // A 的旧 tick 不可落 B
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progressResolvers.length, 2);

  inst.destroy();
});

await test('销毁期间 Dialog.form 拒绝不写已卸载页面', async () => {
  const pending = deferred();
  const doc = makeDoc();
  const host = doc.createElement('div');
  doc.body.appendChild(host);
  const intervals = [];
  const BR = loadComponent(intervals);
  const inst = BR.mount(host, {
    api: {
      createFullBackup: async () => ({}),
      previewBackupFile: async (p) => preview(p),
      restoreFullBackup: async () => ({}),
      backupProgress: async () => null,
      cancelBackupWait: async () => {},
    },
    Dialog: { form: () => pending.promise },
  });
  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  inst.destroy();
  pending.reject(new Error('dialog late'));
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(host.children.length, 0);
});

await test('旧 progress finally 不清新操作的 polling 标志', async () => {
  const intervals = [];
  const BR = loadComponent(intervals);
  const doc = makeDoc();
  const host = doc.createElement('div');
  doc.body.appendChild(host);
  const creates = [];
  const progresses = [];
  const inst = BR.mount(host, {
    api: {
      createFullBackup: () => new Promise((resolve) => { creates.push(resolve); }),
      previewBackupFile: async (p) => preview(p),
      restoreFullBackup: async () => ({}),
      backupProgress: () => new Promise((resolve) => { progresses.push(resolve); }),
      cancelBackupWait: async () => {},
    },
    Dialog: { form: async () => ({ destination: 'C:\\tmp\\race.json' }) },
  });
  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const tickA = intervals[intervals.length - 1];
  tickA();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progresses.length, 1);
  creates[0]({ path: 'C:\\tmp\\a.json', package_sha256: 'a' });
  await new Promise((r) => setTimeout(r, 0));

  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const tickB = intervals[intervals.length - 1];
  tickB();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progresses.length, 2);
  progresses[0]({ phase: 'old', message: '旧', current: 1, total: 2, cancellable: true });
  await new Promise((r) => setTimeout(r, 0));
  tickB();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(progresses.length, 2, '旧 finally 不应清掉新 poll 的 in-flight 标志');
  progresses[1]({ phase: 'new', message: '新', current: 1, total: 2, cancellable: true });
  await new Promise((r) => setTimeout(r, 0));
  inst.destroy();
});

await test('销毁后迟到 create/progress 不更新已关闭页面', async () => {
  const create = deferred();
  const progress = deferred();
  const intervals = [];
  const BR = loadComponent(intervals);
  const env = mount({ doc: H.doc, BackupRestore: BR, intervals });
  // Re-mount using this component instance and a dedicated deferred API.
  const host = H.doc.createElement('div');
  H.doc.body.appendChild(host);
  const inst = BR.mount(host, {
    api: {
      createFullBackup: () => create.promise,
      previewBackupFile: async (p) => preview(p),
      restoreFullBackup: async () => ({}),
      backupProgress: () => progress.promise,
      cancelBackupWait: async () => {},
    },
    Dialog: { form: async () => ({ destination: 'C:\\tmp\\late.json' }) },
  });
  byText(host, 'button', '创建完整备份').onclick();
  await new Promise((r) => setTimeout(r, 0));
  const runningText = text(host.querySelector('.br-progress-text'));
  inst.destroy();
  assert.equal(host.children.length, 0);
  create.resolve({ path: 'C:\\tmp\\late.json', package_sha256: 'late' });
  progress.resolve({ phase: 'done', message: '迟到进度', current: 10, total: 10, cancellable: false });
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(host.children.length, 0);
  assert.equal(runningText, text(host.querySelector('.br-progress-text') || { textContent: runningText }));
});

await test('BackupRestore 不直接 invoke/__TAURI__/window.prompt/confirm', async () => {
  const src = fs.readFileSync(path.join(REPO, 'app/src-ui/js/backup-restore.js'), 'utf8');
  assert.ok(!/window\.(prompt|confirm)\s*\(/.test(src));
  assert.ok(!/__TAURI__/.test(src.replace(/不读写 __TAURI__/g, '')));
  assert.ok(!/\.invoke\s*\(/.test(src));
});

await test('5 个 backup invoke 仅在 api.js 统一封装，参数按 camelCase', async () => {
  const apiSrc = fs.readFileSync(path.join(REPO, 'app/src-ui/js/api.js'), 'utf8');
  [
    ['create_full_backup', 'operationId'],
    ['preview_backup_file', 'path'],
    ['restore_full_backup', 'packageSha256'],
    ['backup_progress', 'operationId'],
    ['cancel_backup_wait', 'operationId'],
  ].forEach(([cmd, arg]) => {
    const idx = apiSrc.indexOf(`'${cmd}'`);
    assert.ok(idx >= 0, cmd);
    assert.ok(apiSrc.slice(idx, idx + 180).includes(arg), `${cmd} ${arg}`);
  });
  const uiSrc = fs.readFileSync(path.join(REPO, 'app/src-ui/js/backup-restore.js'), 'utf8');
  assert.ok(!uiSrc.includes(`call('create_full_backup'`));
});

const failed = results.filter((r) => !r.ok);
console.log(`\nbackup-restore-ui-test: ${results.length - failed.length}/${results.length} passed`);
if (failed.length) process.exitCode = 1;
