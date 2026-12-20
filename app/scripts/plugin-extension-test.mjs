// Real plugin shell, in-memory Tauri substitutes. No plugin files or user data.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

const { chromium } = createRequire(import.meta.url)('playwright');
const read = name => readFileSync(new URL('../src-ui/' + name, import.meta.url), 'utf8');
const executablePath = process.env.CHROME_PATH;
const browser = await chromium.launch(executablePath ? { executablePath } : { channel: 'chrome' });
try {
  const page = await browser.newPage({ viewport: { width: 780, height: 600 } });
  const requests = [];
  await page.route('**/*', route => {
    requests.push(route.request().url());
    return route.abort();
  });
  const html = read('index.html');
  const start = html.indexOf('<div class="view" id="view-plugin">');
  const end = html.indexOf('</div></div>', html.indexOf('id="plugin-foot"', start));
  assert.ok(start > 0 && end > start);
  const stub = 'https://workbench.test/plugin';
  await page.route(stub, route => route.fulfill({
    contentType: 'text/html; charset=utf-8',
    body: html.slice(start, end + '</div></div>'.length),
  }));
  await page.goto(stub);
  await page.addStyleTag({ content: read('css/app.css') });
  await page.evaluate(() => {
    const panel = document.querySelector('#view-plugin');
    panel.classList.add('active');
    panel.style.height = '570px';
    window.U = { $: id => document.getElementById(id) };
    let revision = 0;
    const plugin = { id: 'demo', title: '计数', version: '1', has_extension: true, dir: 'plugins/demo' };
    const model = {
      data: { id: plugin.id },
      active: () => true,
      begin() { const mine = ++revision; return () => mine === revision; },
    };
    const mock = window.mock = {
      writes: [], confirm: false, failed: false, reads: [],
      preview: {
        enabled: false, fingerprint: 'version1', read: ['list_projects'], write: ['create_todo'],
        hint: '打开时请核对项目', guide: '<b>仅作文字</b>', actions: [],
      },
    };
    window.App = {
      catalog: { plugins: [plugin] },
      registerView(name, create) { mock.view = create(model, window.App); },
      refreshCurrentView() { return mock.view.render(); },
    };
    window.Dialog = { confirm: async () => mock.confirm };
    window.api = {
      inspectPluginExtension: async () => ({ ...mock.preview }),
      setPluginExtension: async (id, expected, enabled) => {
        mock.writes.push([id, expected, enabled]);
        mock.preview.enabled = enabled;
      },
      readPluginEntry: async (id, expected) => {
        mock.reads.push([id, expected]);
        if (mock.failed) throw Error('broken view');
        if (!expected) return '<p>静态说明</p>';
        return '<main><details open><summary>详情</summary>项目数量</details>' +
          '<form><button>提交</button></form><img src="https://invalid.test/example">' +
          '<a href="https://invalid.test/">链接</a><iframe></iframe></main>';
      },
    };
  });
  await page.addScriptTag({ content: read('js/views/plugin.js') });
  const refresh = () => page.evaluate(() => App.refreshCurrentView());
  const toggle = () => page.evaluate(() => document.querySelector('.plug-review button').onclick());
  const state = () => page.evaluate(() => [mock.reads.at(-1), mock.writes]);
  const frame = page.locator('#plugin-frame');
  await refresh();
  assert.equal(await frame.getAttribute('sandbox'), '');
  const review = await page.locator('.plug-review').textContent();
  for (const text of ['所有项目', '项目列表', '新建待办', '打开时请核对项目', '<b>仅作文字</b>']) {
    assert.ok(review.includes(text), text);
  }
  await toggle();
  assert.deepEqual(await state(), [['demo', null], []]);
  // The authorization dialog belongs to the exact visit which opened it.
  await page.evaluate(() => {
    mock.confirm = new Promise(resolve => { mock.resolve = resolve; });
    mock.pending = document.querySelector('.plug-review button').onclick();
  });
  await refresh();
  await page.evaluate(() => { mock.resolve(true); return mock.pending; });
  assert.deepEqual(await state(), [['demo', null], []]);
  await page.evaluate(() => { mock.confirm = true; });
  await toggle();
  assert.deepEqual(await state(), [['demo', 'version1'], [['demo', 'version1', true]]]);
  const content = await frame.getAttribute('srcdoc');
  assert.match(content, /default-src 'none'/);
  assert.match(content, /<details open/);
  assert.doesNotMatch(content, /<form|<img|<iframe|href=|https:/);
  assert.deepEqual(requests, []);
  await page.evaluate(() => { mock.failed = true; });
  await refresh();
  assert.match(await frame.getAttribute('srcdoc'), /加载失败/);
  assert.equal(await page.locator('.plug-review button').textContent(), '撤销本机授权');
  await page.evaluate(() => { mock.failed = false; });
  await toggle();
  assert.deepEqual(await state(), [['demo', null], [['demo', 'version1', true], ['demo', 'version1', false]]]);
  assert.match(await frame.getAttribute('srcdoc'), /静态说明/);
  console.log('通过 · 说明与权限、取消、过期确认、隔离视图、加载失败后仍可撤销');
} finally {
  await browser.close();
}
