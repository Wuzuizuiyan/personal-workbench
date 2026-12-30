// node scripts/task-panel-test.mjs（Playwright 可由 NODE_PATH 提供，前端用真实 api.js，后端仅模拟 invoke。）
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { readFileSync, existsSync, mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

const { chromium } = createRequire(import.meta.url)('playwright');
const ui = fileURLToPath(new URL('../src-ui/', import.meta.url));
const chrome = process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const browser = await chromium.launch({ executablePath: existsSync(chrome) ? chrome : undefined, headless: true });
try {
  const page = await browser.newPage({ timezoneId: 'Asia/Shanghai', viewport: { width: 1180, height: 800 } });
  page.setDefaultTimeout(4500);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const html = readFileSync(join(ui, 'index.html'), 'utf8');
  await page.setContent(html.replace(/<link\b[^>]*>|<script\b[^>]*><\/script>/g, ''));
  for (const [, css] of html.matchAll(/<link rel="stylesheet" href="([^"]+)">/g)) {
    await page.addStyleTag({ path: join(ui, css) });
  }
  for (const js of ['util','icons','api','revision','workspace','catalog','app','dialog','task-panel']) {
    await page.addScriptTag({ path: join(ui,'js',js+'.js') });
  }
  await page.evaluate(async () => {
    document.querySelectorAll('[data-ico]').forEach(el=>{el.innerHTML=ICO[el.dataset.ico] || ''});
    const projects=['试航','短片','资料库','已归档'].map((name,i)=>({id:'ABCD'[i],name,archived:i===3}));
    const boards=['开发','设计','美术'].map((name,i)=>({id:'b'+i,name}));
    const initial={ id:'a', title:'打磨渡船靠岸手感', board_id:'b0', project_id:'A', status:'doing',
      note:'靠近栈桥时减速', start_date:'2026-12-17', due_date:'2026-12-25', done:false, done_at:null,
      milestone_id:null, assigned_agent_id:null, session_id:null, sort_order:5,
      created_at:'2026-12-01 17:31:10', updated_at:'2026-12-14 08:01:45' };
    const other={...initial,id:'b',title:'校对船票图标'};
    const archive={...initial,id:'z',project_id:'D'};
    const calls=[];
    const tasks={};
    const reset=()=>{tasks.a={...initial};tasks.b={...other};tasks.z={...archive};calls.length=0};
    reset();
    window.fixture={tasks,calls,reset,projects,boards};
    window.__TAURI__={core:{async invoke(name,args){
      calls.push([name,structuredClone(args)]);
      const t=tasks[args.id];
      switch(name) {
        case 'list_boards': return boards;
        case 'list_projects': return projects;
        case 'list_decisions': return [];
        case 'get_todo':
          if (!t) throw Error('任务已移除');
          return structuredClone(t);
        case 'update_todo':
          if (fixture.race) {
            Object.assign(t,fixture.race);
            fixture.race=null;
          }
          if (JSON.stringify(args.expected)!==JSON.stringify(t)) throw Error('任务已被更新');
          for (const [k,v] of Object.entries(args.patch)) t[k]=v==='' && k!=='note' ? null : v;
          return structuredClone(t);
        case 'set_todo_status':
          if (args.expected?.id !== t.id) throw Error('缺少快照');
          if (args.status===t.status) return {task:structuredClone(t),applied:false};
          if (args.expected.status!==t.status || args.expected.title!==t.title) throw Error('任务已被更新');
          t.status=args.status;
          t.done=t.status==='done';
          t.done_at=t.done?'2026-12-17 10:30:00':null;
          return {task:structuredClone(t),applied:true};
        case 'list_report_completions':
          return structuredClone(Object.values(tasks).filter(row=>row.done &&
            U.periodKeyOf(args.periodType,row.done_at.slice(0,10))===args.periodKey));
        default: throw Error('未模拟 '+name);
      }
    }}};
    Views.day={render:async()=>true};
    await Promise.all([App.refreshBoards(),App.refreshProjects()]);
    await App.openDay('2026-12-17');
    U.$('find-btn').onclick=()=>TaskPanel.open('a');
  });
  const loc=(s)=>page.locator(s);
  const action=k=>loc('[data-tp="'+k+'"]');
  const click=k=>action(k).click();
  const field=k=>loc('.tp-editor [name="'+k+'"]');
  const pick=(k,side)=>loc('.tp-review [name="'+k+'"][value="'+side+'"]');
  const press=k=>page.keyboard.press(k);
  const writes=()=>page.evaluate(()=>fixture.calls.filter(([name])=>name==='update_todo').map(([,args])=>args));
  const change=patch=>page.evaluate(p=>Object.assign(fixture.tasks.a,p),patch);
  const edit=async ()=>{
    await page.evaluate(()=>fixture.reset());
    await loc('#find-btn').click();
    await click('edit');
  };
  const shot=async name=>{
    const wide=await page.evaluate(()=>[...document.querySelectorAll('.task-panel,.tp-body,.tp-foot,.tp-review,fieldset,.tp-editor')]
      .filter(el=>el.clientWidth && el.scrollWidth>el.clientWidth+1).map(el=>el.className));
    assert.deepEqual(wide,[],name+' 横向溢出');
    if (process.env.TASK_PANEL_SHOTS) {
      mkdirSync(process.env.TASK_PANEL_SHOTS,{recursive:true});
      await page.screenshot({path:join(process.env.TASK_PANEL_SHOTS,name+'.png'),animations:'disabled'});
    }
  };
  const focus=el=>el.evaluate(e=>document.activeElement===e);
  const closeDirty=async ()=>{
    await click('close');
    assert.equal(await action('confirm').innerText(),'放弃修改');
    await click('confirm');
    await loc('.task-shade').waitFor({state:'detached'});
  };

  await change({status:'todo',assigned_agent_id:'legacy',session_id:'old-session'});
  await loc('#find-btn').click();
  assert.equal(await action('agent').count(),0);
  assert.doesNotMatch(await loc('.task-panel').innerText(),/助理|审批|派发|来自会话/);
  await click('edit');
  await field('note').fill('旧任务仍可记录进展');
  await click('save');
  await action('state:doing').waitFor();
  const [legacyEdit]=await writes();
  assert.deepEqual(legacyEdit.patch,{note:'旧任务仍可记录进展'});
  assert.deepEqual([legacyEdit.expected.assigned_agent_id,legacyEdit.expected.session_id],['legacy','old-session']);
  await click('state:doing');
  await click('undo');
  await click('state:doing');
  await click('state:todo');
  await click('state:done');
  await action('state:todo').waitFor();
  assert.deepEqual(await page.evaluate(()=>fixture.calls.filter(([name])=>name==='set_todo_status').map(([,args])=>args.status)),
    ['doing','todo','doing','todo','done']);
  assert.equal(await page.evaluate(()=>fixture.calls.some(([name])=>/agent|dispatch|approval|^pi_/.test(name))),false);
  assert.deepEqual(await page.evaluate(()=>[fixture.tasks.a.assigned_agent_id,fixture.tasks.a.session_id]),['legacy','old-session']);
  await press('Escape');
  console.log('ok - 历史指派与会话来源字段保留，开始、撤销、退回和完成不再依赖内置助理');

  await page.evaluate(()=>fixture.reset());
  await loc('#find-btn').click();
  await action('state:done').waitFor();
  await change({status:'done',done:true,done_at:'2026-12-16 11:00:00'});
  await click('state:done');
  await action('state:todo').waitFor();
  assert.equal(await action('undo').count(),0,'别处已完成的状态不能在这里撤销');
  assert.equal(await page.evaluate(()=>fixture.tasks.a.done_at),'2026-12-16 11:00:00');
  await change({title:'另一窗口的标题'});
  await click('state:todo');
  await loc('.task-panel').getByText('另一窗口的标题',{exact:true}).first().waitFor();
  assert.equal(await page.evaluate(()=>fixture.tasks.a.status),'done');
  await press('Escape');
  console.log('ok - 旧快照不产生额外撤销，冲突后载入最新任务');

  await edit();
  await field('note').fill('准备第二次试航');
  await field('note').dispatchEvent('keydown',{key:'Enter',ctrlKey:true,isComposing:true});
  await field('note').dispatchEvent('keydown',{key:'Enter',ctrlKey:true,repeat:true});
  assert.equal((await writes()).length,0);
  const next=await change({title:'补充靠岸手柄反馈'});
  await press('Control+Enter');
  assert.equal(await loc('.tp-title').innerText(),next.title);
  const normal=(await writes())[0];
  assert.deepEqual(normal.patch,{note:'准备第二次试航'});
  await press('Escape');
  assert(await focus(loc('#find-btn')));
  console.log('ok - 正常编辑只更新修改项，候选与长按不提交，保留外部标题');

  await edit();
  await field('title').fill('保留本地试航草稿');
  await change({title:'补充靠岸手柄反馈'});
  await page.evaluate(()=>TaskPanel.refresh());
  await click('save');
  await loc('.tp-review').waitFor();
  assert.match(await loc('.tp-review').innerText(),/此任务已在其他窗口修改/);
  assert(await focus(pick('title','mine')));
  assert(await action('save').isDisabled());
  await shot('conflict-light');
  await click('edit-again');
  assert.equal(await field('title').inputValue(),'保留本地试航草稿');
  await click('save');
  await click('close');
  assert(await focus(action('cancel-confirm')));
  await press('Shift+Tab');
  assert(await focus(action('confirm')));
  await press('Escape');
  assert(await focus(action('close')));
  await closeDirty();
  assert.equal((await writes()).length,0);
  console.log('ok - 冲突不默认选择，支持返回编辑、键盘取消与直接关闭放弃');

  await page.setViewportSize({width:900,height:600});
  await page.evaluate(()=>{document.documentElement.dataset.theme='dark'});
  await edit();
  await field('title').fill('本地标题');
  await field('project_id').selectOption('B');
  await field('due_date').fill('2026-12-29');
  await field('note').fill('保留试航记录');
  await change({title:'手柄震动反馈',project_id:'C',board_id:'b1',note:'<img src=x onerror=window.bad=1> 最新进展'});
  await click('save');
  await loc('.tp-review').waitFor();
  assert.deepEqual(await loc('.tp-review legend').allTextContents(),['任务标题','所属项目','任务进展']);
  assert.match(await loc('[data-field="project_id"]').innerText(),/短片[\s\S]*资料库/);
  assert.equal(await loc('.tp-review img').count(),0);
  await press('Control+Enter');
  assert.equal((await writes()).length,0);
  await press('Space');
  await pick('project_id','latest').check();
  await pick('note','mine').check();
  assert(await action('save').isEnabled());
  assert.equal((await writes()).length,0);
  await shot('conflict-dark');
  await change({title:'再次调整后的标题'});
  await click('save');
  assert.equal(await pick('title','mine').isChecked(),false);
  assert(await pick('project_id','latest').isChecked());
  assert(await pick('note','mine').isChecked());
  assert.equal((await writes()).length,0);
  await pick('title','mine').check();
  await page.evaluate(()=>{fixture.race={note:'核对与提交之间新增的进展'}});
  await click('save');
  assert.match(await loc('.tp-validation').innerText(),/任务已被更新/);
  assert(await pick('title','mine').isChecked());
  await click('save');
  assert.equal(await pick('note','mine').isChecked(),false);
  assert(await pick('title','mine').isChecked());
  assert.match(await loc('[data-field="note"]').innerText(),/核对与提交之间新增的进展/);
  await pick('note','latest').check();
  const latest=await page.evaluate(()=>fixture.tasks.a);
  await press('Control+Enter');
  await loc('.tp-title').waitFor();
  const attempts=await writes();
  assert.equal(attempts.length,2);
  assert.deepEqual(attempts[1].patch,{title:'本地标题',due_date:'2026-12-29'});
  assert.match(await loc('.tp-note').innerText(),/核对与提交之间新增的进展/);
  assert.equal(await page.evaluate(()=>fixture.tasks.a.board_id),'b1');
  await press('Escape');
  console.log('ok - 逐项选择、再次变化只重核受影响字段、提交竞争保留草稿及选择');

  await edit();
  await field('title').fill('拟采用最新');
  await change({title:'直接采用这版'});
  await click('save');
  await pick('title','latest').check();
  await click('save');
  assert.equal(await loc('.tp-title').innerText(),'直接采用这版');
  assert.equal((await writes()).length,0);
  await press('Escape');
  await edit();
  await field('due_date').fill('2026-12-19');
  await change({start_date:'2026-12-21'});
  await click('save');
  // Another editor moved the start. The confirmation must use the merged dates.
  assert.match(await loc('.dlg-message').innerText(),/2026-12-21.*2026-12-19/);
  await loc('.dlg-actions [data-act=cancel]').click();
  assert.equal((await writes()).length,0);
  assert.equal(await page.evaluate(()=>fixture.tasks.a.start_date),'2026-12-21');
  assert.equal(await field('due_date').inputValue(),'2026-12-19');
  await field('due_date').fill('');
  await click('save');
  assert.deepEqual((await writes())[0].patch,{due_date:''});
  assert.equal((await writes())[0].expected.start_date,'2026-12-21');
  await press('Escape');
  await page.evaluate(()=>TaskPanel.open('z',{edit:true}));
  assert.match(await loc('.tp-body').innerText(),/只读/);
  assert.equal(await action('edit').count(),0);
  await press('Escape');
  await edit();
  await field('title').fill('不覆盖归档任务');
  await change({project_id:'D'});
  await click('save');
  assert.match(await loc('.tp-validation').innerText(),/归档/);
  assert.equal((await writes()).length,0);
  await closeDirty();
  console.log('ok - 全选最新不写入、合并日期校验、清空日期、归档只读及编辑中归档');

  await page.evaluate(()=>{
    fixture.reset();
    TaskPanel.list('进行中的任务',structuredClone([fixture.tasks.a,fixture.tasks.b]),t=>t.status==='doing');
  });
  assert(await focus(action('item:a')));
  await press('Enter');
  await loc('.tp-title').waitFor();
  await change({title:'刚更新的标题'});
  await page.evaluate(()=>TaskPanel.refresh());
  await press('Escape');
  assert.match(await action('item:a').innerText(),/刚更新的标题/);
  assert(await focus(action('item:a')));
  await click('item:a');
  await change({status:'done',done:true,done_at:'2026-12-17 10:30:00'});
  await page.evaluate(()=>TaskPanel.refresh());
  await click('return');
  assert.equal(await action('item:a').count(),0);
  assert(await focus(action('item:b')));
  await page.evaluate(()=>{delete fixture.tasks.b});
  await click('item:b');
  await action('reload').waitFor();
  await press('Escape');
  assert.equal(await loc('.tp-item').count(),0);
  assert(await focus(action('close')));
  await press('Escape');
  await page.evaluate(()=>{
    fixture.reset();
    for (const id of ['a','b']) Object.assign(fixture.tasks[id],{status:'done',done:true,done_at:'2026-12-17 12:00:00'});
    return TaskPanel.completions('day','2026-12-17','当日完成');
  });
  await click('item:b');
  await page.evaluate(()=>{
    fixture.tasks.a.title='另一条已更新';
    fixture.tasks.b.done_at='2026-12-16 12:00:00';
  });
  await press('Escape');
  await action('item:a').getByText('另一条已更新').waitFor();
  assert.equal(await action('item:b').count(),0);
  assert(await focus(action('item:a')));
  await press('Escape');
  console.log('ok - 任务返回时修正标题、剔除移组与删除项、相邻项回焦、按完成周期重读');

  // 长标题、归属在列表收短，详情保留原文；旧请求返回不能覆盖刚打开的另一项。
  await page.evaluate(async ()=>{
    fixture.reset();
    fixture.tasks.a.title='试航'.repeat(100);
    fixture.projects[0].name='港口动画'.repeat(40);
    fixture.boards[0].name='开发'.repeat(50);
    await Promise.all([App.refreshBoards(),App.refreshProjects()]);
    TaskPanel.list('进行中的任务',[fixture.tasks.a,fixture.tasks.b],t=>t.status==='doing',
      ()=>new Promise(resolve=>{fixture.finishList=resolve}));
  });
  await shot('long-list');
  assert(await action('item:a').locator('b').evaluate(el=>el.clientHeight<=46 && el.scrollHeight>el.clientHeight));
  assert(await action('item:a').locator('small').first().evaluate(el=>el.clientHeight<28 && el.scrollWidth>el.clientWidth));
  await click('item:a');
  assert.equal((await loc('.tp-title').innerText()).length,200);
  assert((await loc('.tp-meta').innerText()).includes('港口动画'.repeat(40)));
  await click('return');
  await click('item:b');
  await page.evaluate(()=>fixture.finishList([]));
  assert.equal(await loc('.tp-title').innerText(),'校对船票图标');
  await click('close');
  console.log('ok - 长任务和长归属列表截断，迟到列表响应不覆盖详情');

  await page.setViewportSize({width:390,height:600});
  await page.evaluate(()=>{
    fixture.reset();
    document.documentElement.dataset.theme='light';
    return TaskPanel.open('a',{edit:true});
  });
  await field('title').fill('LONG'.repeat(52));
  await field('board_id').selectOption('b2');
  await field('start_date').fill('');
  await change({title:'最新标题'.repeat(20),board_id:'b1',start_date:'2026-12-18'});
  await click('save');
  await shot('conflict-narrow');
  assert.deepEqual(await loc('.tp-review legend').allTextContents(),['任务标题','板块','开工日']);
  assert.match(await loc('[data-field="start_date"]').innerText(),/未排期/);
  await closeDirty();
  assert.deepEqual(errors,[]);
  assert.deepEqual(normal.expected,next);
  assert.deepEqual(attempts[1].expected,latest);
  console.log('ok - 390px 长值不溢出，正常编辑与冲突处理均提交完整最新快照');
} finally {
  await browser.close();
}
