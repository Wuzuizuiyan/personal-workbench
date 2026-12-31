// UI half of decision-actions-test.mjs. Local DOM, styles and api.js exercise
// the same isolated records as MCP. Only the trusted-window rule activation
// result is a UI fixture. This adapter has no path to grant real approvals.
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {existsSync,readFileSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const {chromium}=createRequire(import.meta.url)('playwright');
const ui=fileURLToPath(new URL('../src-ui/',import.meta.url));
const chrome=process.env.CHROME_PATH;
const html=readFileSync(join(ui,'index.html'),'utf8');

export async function testDecisionUI(mcp,legacy) {
  // desktop-fixture supports one in-flight request. The browser refreshes
  // project and board directories in parallel, so serialize only the bridge.
  let queue=Promise.resolve(),activated;
  function call(name,args) {
    const response=queue.then(()=>mcp(name,args));
    queue=response.catch(()=>{});
    return response;
  }
  const writes=[],errors=[],ranges=[];
  const project_id=(await call('create_project',{name:'界面试用',color:'#214e59'})).id;
  const checkRange=route=>assert.deepEqual(ranges.splice(0),
    [['0001-01-01','9999-12-31',null,true,project_id]],route);
  const create=title=>call('create_decision',{project_id,title,context:'根据交接实际体验核对'});
  const decisions=async()=>(await call('list_decisions',{project_id})).items;
  const read=async d=>(await decisions()).find(v=>v.id===d.id);
  const tasks=async()=>(await call('list_todos',{project_id,include_backlog:true})).items;
  async function invoke(name,args={}) {
    const query=Object.fromEntries(Object.entries(args).filter(([,v])=>v!=null)
      .map(([k,v])=>[k.replace(/[A-Z]/g,c=>'_'+c.toLowerCase()),v]));
    if(name==='set_setting')return;
    if(['list_boards','list_projects','list_backlog'].includes(name))return (await call(name,query)).items;
    if(['list_todos_range','list_todos_page'].includes(name)){
      // Keep the raw desktop arguments. MCP accepts omitted dates, Tauri requires both.
      if(name==='list_todos_range')ranges.push([args.from,args.to,args.boardId,args.includeBacklog,args.projectId]);
      const page=await call('list_todos',query);
      return name==='list_todos_page'?page:page.items;
    }
    if(['list_decisions','list_decisions_page'].includes(name)){
      const page=await call('list_decisions',query);
      if(activated)page.items=page.items.map(d=>d.id===activated.id?activated:d);
      return name==='list_decisions'?page.items:page;
    }
    if(name==='get_todo')return call(name,query);
    if(name==='resolve_decision'){
      writes.push(query);
      if(query.update?.op==='activate_rule'){
        const d=await read(query);
        assert.equal(d.followup.kind,'rule');
        assert.equal(query.update.expected_revision,d.followup_revision);
        activated={...d,followup_revision:d.followup_revision+1,followup:{...d.followup,
          state:'applying',version:query.update.version,activation_evidence:query.update.evidence}};
        return activated;
      }
      if(activated?.id===query.id&&query.update?.op==='verify'){
        assert.equal(query.update.expected_revision,activated.followup_revision);
        assert.equal(query.update.version,activated.followup.version);
        activated={...activated,followup_revision:activated.followup_revision+1,followup:{...activated.followup,
          state:'verified',evidence:query.update.evidence}};
        return activated;
      }
      return call(name,query);
    }
    errors.push(name);
    throw Error('未经测试适配器授权的命令 '+name);
  }

  const browser=await chromium.launch({executablePath:chrome||undefined,headless:true});
  let page;
  async function launch() {
    if(page)await page.close();
    page=await browser.newPage({timezoneId:'Asia/Shanghai',viewport:{width:900,height:600},reducedMotion:'reduce'});
    page.setDefaultTimeout(4500);
    page.on('pageerror',e=>errors.push(e.message));
    await page.exposeFunction('testInvoke',invoke);
    await page.setContent(html.replace(/<link\b[^>]*>|<script\b[^>]*><\/script>/g,''));
    for(const [,css] of html.matchAll(/<link rel="stylesheet" href="([^"]+)">/g)){
      if(existsSync(join(ui,css)))await page.addStyleTag({path:join(ui,css)});
    }
    for(const js of ['util','icons','api','dialog','revision','workspace','catalog','app','views/decisions','decision-actions','capture','task-panel'])
      await page.addScriptTag({path:join(ui,'js',js+'.js')});
    await page.evaluate(async project=>{
      window.__TAURI__={core:{invoke:window.testInvoke}};
      await Promise.all([App.refreshBoards(),App.refreshProjects()]);
      Views.decisions.init();
      await App.openDecisions(project);
    },project_id);
  }
  const el=selector=>page.locator(selector);
  const field=k=>el('.capture-overlay [data-key="'+k+'"]');
  const open=async(d,action='open',status='pending')=>{
    await page.evaluate(()=>App.renderView('decisions'));
    await el('.decision-status [data-status="'+status+'"]').click();
    await el('#dec-list [data-record-id="'+d.id+'"]').click();
    if(action)await el('#decision-detail [data-'+action+']').click();
  };
  async function save() {
    await el('.capture-overlay [data-save]').click();
    await el('.capture-overlay').waitFor({state:'detached'});
  }
  async function fits() {
    const overflow=await page.evaluate(()=>[...document.querySelectorAll(
      '.decision-tools,.decision-actions,.decision-reading,.decision-filter,.capture-overlay,.capture-body,.capture-foot'
    )].filter(e=>e.clientWidth&&e.scrollWidth>e.clientWidth+1).map(e=>e.className));
    assert.deepEqual(overflow,[]);
  }

  try {
    const record=await create('是否调整名称');
    const spawn=await create('如何验证认领冲突');
    const archive=await create('归档后禁止提交');
    await launch();
    await open(record);
    await field('answer').fill('沿用原名');
    if(legacy)await field('spawn').uncheck();
    else assert.equal(await field('route').inputValue(),'record','默认留依据，避免误生成待办');
    await save();
    assert.equal((await read(record)).resolution,'沿用原名');
    assert.equal(ranges.length,0,'仅记录无需读取任务');
    assert.equal((await tasks()).length,0);
    await open(spawn);
    await field('answer').fill('增加并发认领测试');
    if(!legacy)await field('route').selectOption('spawn');
    await field('taskTitle').fill('验证并发认领');
    await fits();
    await save();
    if(!legacy)checkRange('生成任务前应核对项目内同名任务');
    const [task]=await tasks();
    assert.equal(task.title,'验证并发认领');
    assert.equal(task.start_date,null);
    assert.equal(writes.length,2);
    if(!legacy) {
      // A fresh browser context cannot refer to the editor's in-memory map.
      await launch();
      await open(spawn,'task','decided');
      assert.equal(await el('.tp-title').innerText(),task.title);
      const reason=el('.tp-reasons .tp-link');
      assert.ok((await reason.innerText()).includes(spawn.title));
      await reason.click();
      assert.match(await el('.capture-result').innerText(),/增加并发认领测试/);
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await el('.task-panel').waitFor({state:'detached'});
      await testRoutes(task);
    }
    await open(archive);
    await field('answer').fill('不应提交');
    const count=writes.length;
    await call('archive_project',{id:project_id,archived:true});
    await page.evaluate(()=>App.refreshProjects());
    await el('.capture-overlay [data-save]').click();
    await el('.capture-error').waitFor();
    assert.match(await el('.capture-error').innerText(),/归档.*只读/);
    assert.equal(writes.length,count);
    assert.equal((await read(archive)).status,'pending');
    assert.deepEqual(errors,[]);
    console.log('通过 · 真实前端和隔离 MCP 核对仅记录、创建任务、窄窗布局和归档后的零写入');
  } finally {await browser.close();}

  async function testRoutes(task) {
    const linked=await create('已有任务是否复用');
    await open(linked);
    await field('answer').fill('继续已有测试');
    const count=writes.length;
    await field('route').selectOption('spawn');
    await field('taskTitle').fill(task.title);
    await el('.capture-overlay [data-save]').click();
    await el('.capture-error').waitFor();
    assert.match(await el('.capture-error').innerText(),/同名/);
    checkRange('创建前重新检查重名');
    assert.equal(writes.length,count);
    await field('route').selectOption('task');
    await field('existing').selectOption(task.id);
    checkRange('关联已有行动时读取项目任务');
    await save();
    assert.equal((await read(linked)).followup.todo_id,task.id);
    assert.equal((await tasks()).length,1);
    const current=await create('是否继续实施');
    const backlog=await call('create_todo',{project_id,title:'未排期的原型试用'});
    const other=(await call('create_project',{name:'外部协作',color:'#177e52'})).id;
    const foreign=await call('create_todo',{project_id:other,title:task.title});
    await call('set_todo_status',{id:foreign.id,status:'doing'});
    await call('set_todo_status',{id:task.id,status:'doing'});
    await open(current);
    await field('answer').fill('只继续讨论');
    await field('route').selectOption('current');
    await field('existing').selectOption(task.id);
    checkRange('改变当前工作时重新读取进行中任务');
    assert.deepEqual(await field('existing').evaluate(e=>[...e.options].map(o=>o.value).filter(Boolean)),[task.id]);
    await save();
    assert.equal((await read(current)).followup.kind,'current');
    assert.equal((await read(current)).followup.todo_id,task.id);
    assert.deepEqual((await tasks()).map(t=>t.id).sort(),[task.id,backlog.id].sort());
    await call('complete_todo',{id:task.id});
    await open(linked,'verify','decided');
    await field('evidence').fill('两名试用者同时认领仅一人成功');
    await save();
    assert.equal((await read(linked)).followup.state,'verified');
    const hold=await create('等试用材料');
    await open(hold,'hold');
    await field('reason').fill('缺少实测录像');
    await field('owner').fill('试用成员');
    await field('trigger').fill('下次试用结束');
    await save();
    assert.equal((await read(hold)).hold.owner,'试用成员');
    const previewWrites=writes.length;
    const before=await decisions();
    await page.evaluate(()=>App.renderView('decisions'));
    await el('#decision-history').click();
    assert.match(await el('#capture-title').innerText(),/只读/);
    const history=el('.decision-history-group');
    assert.match(await el('.capture-body').innerText(),/暂留或缺材料/);
    assert.ok((await history.allTextContents()).some(text=>text.includes('缺少实测录像')));
    assert.equal(await el('.capture-overlay [data-save]').count(),0);
    await page.keyboard.press('Escape');
    assert.equal(writes.length,previewWrites);
    assert.deepEqual(await decisions(),before);
    await open(hold,'resume');
    await save();
    assert.ok(!(await read(hold)).hold);
    const rule=await create('重要需求先复述');
    await open(rule);
    await field('answer').fill('下轮试用');
    await field('route').selectOption('rule');
    await field('ruleRef').fill('提案 <b>原文</b>');
    await save();
    await open(rule,'activate','decided');
    await field('version').fill('2.3');
    await field('evidence').fill('主窗口审阅样本');
    await save();
    await launch();
    await open(rule,null,'decided');
    const detail=await el('#decision-detail').innerText();
    for(const item of ['提案 <b>原文</b>','2.3','主窗口审阅样本'])assert.ok(detail.includes(item),item);
    assert.equal(await el('.decision-follow b').count(),0);
    await el('#decision-detail [data-verify]').click();
    await field('evidence').fill('下一轮已按本版本复述');
    await save();
    await open(rule,null,'decided');
    assert.match(await el('#decision-detail').innerText(),/下一轮已按本版本复述/);
    assert.equal((await read(rule)).followup.state,'pending','演示启用数据不能改变真实宿主权限');
    await fits();
    console.log('通过 · 新窗口可找回任务，复用已有任务、暂留与恢复，主窗口规则版本以固定样本验证');
  }
}
