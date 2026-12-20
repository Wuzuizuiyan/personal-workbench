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
    window.Dialog = { confirm: async () => mock.confirm,
      form: async opts => opts.fields.length ? mock.values : (mock.last = opts.message) };
    mock.operations = [];
    window.api = {
      listRuns: async filter => {
        mock.runFilter = filter;
        return { items: mock.runs || [] };
      },
      pluginInventory: async () => ({ items: mock.operations.length ? [{ plugin_id:'demo' }] : [] }),
      executePlugin: async (request,write) => {
        mock.operations.push({request,write});
        return {result:{message:'资料已登记'}};
      },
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
  await page.addScriptTag({ content: read('js/plugin-actions.js') });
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
  const check = page.locator('.plug-review details').filter({hasText:'核对外部客户端'});
  const status = check.locator('[role=status]');
  await check.evaluate(el => { el.open = true; });
  await page.waitForFunction(() => document.querySelector('.plug-review [role=status]')?.textContent.includes('还没有'));
  assert.deepEqual(await page.evaluate(() => mock.runFilter), {provider:'plugin/demo',limit:1});
  await page.evaluate(() => { mock.runs = [{title:'<img>已登记',updated_at:'2026-01-01'}]; });
  await refresh();
  await check.evaluate(el => { el.open = true; });
  await page.waitForFunction(() => document.querySelector('.plug-review [role=status]')?.textContent.includes('最近一次'));
  assert.match(await status.textContent(), /<img>已登记/);
  assert.equal(await status.locator('img').count(),0);
  assert.equal(await page.evaluate(() => mock.operations.length),0);
  const content = await frame.getAttribute('srcdoc');
  assert.match(content, /default-src 'none'/);
  assert.match(content, /<details open/);
  assert.doesNotMatch(content, /<form|<img|<iframe|href=|https:/);
  assert.deepEqual(requests, []);
  const bar = page.locator('.plug-tools');
  assert.equal(await bar.isVisible(),false);
  await page.evaluate(() => {
    mock.preview.controls=[{action:'capture',label:'收录',fields:[{key:'title',label:'名称'}]}];
    mock.preview.actions=[{name:'capture',write:true,description:'记录来源'}];
    mock.values=new Promise(resolve=>{ mock.submit=resolve; });
  });
  await refresh();
  await page.evaluate(() => { mock.pending = document.querySelector('.plug-tools button').onclick(); });
  await refresh();
  await page.evaluate(() => { mock.submit({title:'已失效的输入'}); return mock.pending; });
  assert.equal(await page.evaluate(() => mock.operations.length),0);
  await page.evaluate(() => {
    mock.values={title:'进展'};
    return document.querySelector('.plug-tools button').onclick();
  });
  const ops=await page.evaluate(() => mock.operations);
  assert.equal(ops.length,1);
  const {request,write}=ops[0];
  assert.equal(write,true);
  const { request_id,...body }=request;
  assert.match(request_id,/^[a-f0-9-]{36}$/);
  assert.deepEqual(body,{plugin_id:'demo',expected:'version1',action:'capture',params:{title:'进展'}});
  assert.ok((await page.evaluate(() => mock.last)).includes(request_id));
  await page.evaluate(() => { mock.failed = true; });
  await refresh();
  assert.match(await frame.getAttribute('srcdoc'), /加载失败/);
  assert.equal(await page.locator('.plug-review button').textContent(), '撤销本机授权');
  await page.evaluate(() => { mock.failed = false; });
  await toggle();
  assert.deepEqual(await state(), [['demo', null], [['demo', 'version1', true], ['demo', 'version1', false]]]);
  assert.match(await frame.getAttribute('srcdoc'), /静态说明/);
  assert.equal(await bar.textContent(),'导出资料');
  await page.addScriptTag({ content: read('js/dialog.js') });
  await page.evaluate(() => {
    U.isImeComposing=()=>false;
    U.esc=s=>String(s).replaceAll('&','&amp;').replaceAll('<','&lt;');
    mock.preview.enabled=true;
    mock.preview.controls[0].fields=[{key:'content',label:'正文',multiline:true,required:true}];
    api.executePlugin=async (request,write)=>{
      mock.operations.push({request,write});
      return {result:{message:request.params.content}};
    };
    return App.refreshCurrentView();
  });
  const original='  保留缩进\n'+'原文'.repeat(3100)+'\n  完整结尾\n';
  await page.locator('.plug-tools button').first().click();
  await page.locator('textarea[data-key=content]').fill(original);
  await page.locator('.dlg-overlay [data-act=ok]').click();
  await page.locator('.dlg-message').filter({hasText:'完整结尾'}).waitFor();
  assert.equal(await page.evaluate(()=>mock.operations.at(-1).request.params.content),original);
  assert.ok((await page.locator('.dlg-message').textContent()).startsWith(original));
  console.log('通过 · 权限、取消、过期确认、隔离视图、表单与请求编号、撤销授权后导出入口、长文保留与完整查看');
} finally {
  await browser.close();
}
