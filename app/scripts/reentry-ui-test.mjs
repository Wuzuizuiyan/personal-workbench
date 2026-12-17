#!/usr/bin/env node
/* 乙稿跨页面回归。真实 DOM、CSS 和页面脚本，仅替换 Tauri 边界为内存数据。
   NODE_PATH 指向含 playwright 的目录，CHROME_PATH 可指定本机浏览器。
   node scripts/reentry-ui-test.mjs [截图目录]，无需运行客户端，不连接数据库或网络。 */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';

const { chromium } = createRequire(import.meta.url)('playwright');
const ui = fileURLToPath(new URL('../src-ui/', import.meta.url));
const chrome = 'C:/Program Files/Google/Chrome/Application/chrome.exe';
const executablePath = process.env.CHROME_PATH || (fs.existsSync(chrome) ? chrome : undefined);
const folder = process.argv[2];
if (folder) fs.mkdirSync(folder, {recursive:true});
const today = '2026-12-17';
const twinTitle = '复核靠岸镜头';
const origin = 'https://workbench.test';

function installMock({mode, today, twinTitle}) {
  const NativeDate = Date;
  const instant = NativeDate.parse(today+'T16:00:00+08:00');
  window.Date = class extends NativeDate {
    constructor(...values) { super(...(values.length ? values : [instant])); }
    static now() { return instant; }
  };
  const empty = mode === 'empty';
  const stress = mode === 'long';
  const day = (n) => n == null ? null : new Date(Date.parse(today) + n*86400000).toISOString().slice(0,10);
  const long = '夜泊 · 港口场景与潮汐交互验证'.repeat(8) + 'Build_A07'.repeat(26) + '<img src=x onerror=alert(1)>';
  const projects = empty ? [] : [
    {id:'port', name:stress ? long : '雾港航线', color:'#307f79', description:'首轮试玩前，复核手柄反馈。'},
    {id:'demo', name:'试航样片', color:'#b47533'},
    {id:'old', name:'旧版实验', color:'#909890', archived:true},
  ];
  const boards = empty ? [] : [
    {id:'dev', name:stress ? long : '玩法', color:'#478374', pct:60, manual:false},
    {id:'art', name:'美术', color:'#b47533', pct:45, manual:false},
  ];
  const tasks = [];
  function add(id, title, project_id, status, start, due, note='', time='12:00:00') {
    const row = {id, title, note, project_id, board_id:project_id==='demo'?'art':project_id?'dev':null,
      start_date:day(start), due_date:day(due), status, done:status==='done', sort_order:tasks.length,
      done_at:status==='done'?today+' '+time:null, created_at:day(-8)+' 10:00:00', updated_at:today+' '+time};
    tasks.push(row);
    return row;
  }
  if (!empty) {
    add('resume-1', stress?long:'手柄震动反馈','port','doing',0,5,stress?long:'靠岸触发已验证，接下来测低帧率。','14:00:00');
    add('resume-2','手柄震动反馈','demo','doing',null,null,'对照演示视频复核震动时长。');
    add('twin-a',twinTitle,'port','todo',-2,0);
    add('twin-b',twinTitle,'demo','todo',-3,0);
    add('due-only','打包场景素材','port','todo',null,0);
    add('overdue','旧手柄适配','demo','todo',-3,-1);
    add('soon','试玩字幕验收','demo','todo',1,1);
    add('scheduled','确认帆布动画','port','todo',0,2);
    add('finished','潮汐参数验证','port','done',0,0);
    add('unscheduled','手绘图标',null,'todo',null,null);
    add('next-year','第二轮样片归档','demo','todo',null,20);
    add('old-task','归档后的任务','old','todo',null,null);
    for (let i=0;i<15;i++) add('stage-'+i, '港区第 '+(i+1)+' 轮手柄测试',i%2?'port':'demo','todo',0,null);
  }
  const notes = empty ? [] : [{id:'wake',content:stress?long:'潮水声音太早出现。', date:today,
    created_at:today+' 10:12:00',project_id:'port',board_id:'dev'}];
  const decisions = empty ? [] : [
    {id:'turn',title:stress?long:'转向是否需要辅助线？',context:'夜间靠岸时，船尾的轨迹容易被浪花盖住。试玩中有两位玩家连续错过了第二个泊位。\n\n考虑只在低速转向时显示短辅助线，保留熟练玩家关闭提示的选项。',source_kind:'review',source_ref:'第二轮试玩 · 码头区域',created_date:today,project_id:'port',board_id:'dev',status:'pending'},
    {id:'archive',title:'归档项目的问题',created_date:today,project_id:'old',status:'pending'},
  ];
  const settings = {theme:stress?'dark':'light','ui.launch':'off'};
  const milestone={id:'trial',title:'首轮试玩',target:day(5),state:'planned',phase:'初测',done:false};
  const calls=[], unknown=[];
  window.model = {calls, tasks, notes, projects, boards, decisions, settings, unknown};
  const find = id => tasks.find(t=>t.id===id);
  const scope = (list, a) => list.filter(t=>(!a.projectId || t.project_id===a.projectId) &&
    (!a.boardId || t.board_id===a.boardId) && (!a.status || t.status===a.status) &&
    (!a.keyword || [t.title,t.content,t.note,t.context,t.resolution].some(v=>v?.includes(a.keyword))));
  const page = items => ({items,truncated:false});
  const active = t=>!projects.some(p=>p.archived && p.id===t.project_id);
  const start = t=>t.start_date || t.due_date;
  const scheduled = date=>tasks.filter(t=>start(t)===date);
  function focus(a) {
    const through = new Date(Date.parse(a.date)+(a.days-1)*86400000).toISOString().slice(0,10);
    const all = scope(tasks,a).filter(active);
    return { date:a.date, through,
      scheduled:all.filter(t=>start(t)===a.date).sort((x,y)=>Number(x.done)-Number(y.done)),
      doing:all.filter(t=>t.status==='doing').sort((x,y)=>y.updated_at.localeCompare(x.updated_at)),
      deadlines:all.filter(t=>!t.done && t.due_date && t.due_date<=through && (a.includeOverdue || t.due_date>=a.date))
        .sort((x,y)=>x.due_date.localeCompare(y.due_date)),
      recent_done:all.filter(t=>t.done).sort((x,y)=>y.done_at.localeCompare(x.done_at))[0] || null,
    };
  }
  async function reply(name,a) {
    switch(name) {
      case 'list_boards': case 'list_boards_progress': return boards;
      case 'get_setting': return settings[a.key] ?? null;
      case 'set_setting': settings[a.key]=a.value; return true;
      case 'get_change_revision': return 1;
      case 'get_export_dir': return '';
      case 'get_migration_report': return { normalized:[], issues:[] };
      case 'list_board_open_counts': return [];
      case 'set_board_manual_progress': {
        const board = boards.find(b=>b.id===a.id);
        board.manual = a.pct!==null;
        return board;
      }
      case 'create_project': {
        projects.push({id:'new-project',name:a.name,color:a.color,archived:false});
        return projects.at(-1);
      }
      case 'list_projects': return projects.filter(p=>a.includeArchived || !p.archived);
      case 'list_link_folders': case 'list_plugins':
      case 'list_skill_proposals': return [];
      case 'get_pano_summary': return {boards,today_notes:notes.filter(n=>n.date===today).length,pending_decisions:decisions.filter(d=>d.status==='pending')};
      case 'get_work_focus': return focus(a);
      case 'get_upcoming': return tasks.filter(t=>!t.done && [t.start_date,t.due_date].some(d=>d>today && d<=day(a.days)));
      case 'get_event_stream': return notes.length ? [{date:today,events:[
        {kind:'note',text:notes[0].content,board_id:'dev'},
        {kind:'done_todo',text:'潮汐参数验证',board_id:'dev'},
      ]}] : [];
      case 'get_pano_gantt': return {from:day(-7),to:day(34),groups:boards.map(b=>({
        board_id:b.id,milestones:b.id==='dev'?[milestone]:[],
        rows:scope(tasks,a).filter(t=>t.board_id===b.id && start(t)).map(t=>({
          id:t.id,title:t.title,start:start(t),due:t.due_date||start(t),ddl:!!t.due_date,done:t.done,
          done_date:t.done_at?.slice(0,10),
        })),
      }))};
      case 'get_pano_macro': return {from:'2026-10-01',to:'2027-09-30',lanes:boards.map(b=>({
        board_id:b.id,milestones:b.id==='dev'?[milestone]:[],
      }))};
      case 'list_milestones': return a.boardId==='dev'?[{...milestone,board_id:a.boardId,target_date:milestone.target}]:[];
      case 'list_decisions': return scope(decisions,a);
      case 'list_decisions_page': return page(scope(decisions,a));
      case 'list_todos_for_day': return scheduled(a.date);
      case 'list_todos_by_date': return tasks.filter(t=>t.start_date===a.date);
      case 'list_todos_range': return scope(tasks,a);
      case 'list_todos_page':
        if (window.model.holdSearch===a.keyword) await new Promise(resolve=>{window.model.resumeSearch=resolve;});
        return page(scope(tasks,a));
      case 'search_notes': return scope(notes,a).filter(n=>(!a.from || n.date>=a.from) && (!a.to || n.date<=a.to));
      case 'list_calendar_todos': return tasks.filter(t=>start(t)>=a.from && start(t)<=a.to);
      case 'list_backlog': return tasks.filter(t=>!t.start_date);
      case 'get_backlog_count': if (model.noBacklog) throw new Error('模拟待办读取失败'); return tasks.filter(t=>!t.start_date).length;
      case 'get_day_bundle': {
        const todos = scheduled(a.date);
        const entries = notes.filter(n=>n.date===a.date);
        const done = tasks.filter(t=>t.done_at?.startsWith(a.date));
        return {todos,notes:entries,report:{layer_a:{todos_done:done.length,todos_total:todos.length,
          completion_rate:null,notes_count:entries.length,milestones_done:0,board_distribution:[]},layer_b:[]}};
      }
      case 'get_todo': return find(a.id);
      case 'create_todo': {
        const t=add('created-'+tasks.length,a.input.title,null,'todo',null,null);
        return Object.assign(t,a.input);
      }
      case 'update_todo': return Object.assign(find(a.id),a.patch);
      case 'set_todo_status':
        return Object.assign(find(a.id),{status:a.status,done:a.status==='done',
          done_at:a.status==='done'?today+' 16:00:00':null,updated_at:today+' 16:00:00'});
      case 'add_quick_note':
        notes.push({id:'note-'+notes.length,date:a.date,content:a.content,board_id:a.boardId,
          project_id:a.projectId,created_at:today+' 16:00:00'});
        return notes.at(-1);
      default: unknown.push(name); throw new Error('未预期的 Tauri 调用 '+name);
    }
  }
  window.__TAURI__ = {
    event:{listen:async()=>()=>{}},
    core:{invoke:async(name,a={})=>{
      calls.push([name,structuredClone(a)]);
      // 只挂起指定的一次请求，角标查询及后续页面加载仍按原路径返回。
      if (window.model.delayOnce?.(name,a)) {
        delete window.model.delayOnce;
        await new Promise(resolve=>{window.model.resumeRequest=resolve;});
      }
      return structuredClone(await reply(name,a));
    }},
  };
}

const browser = await chromium.launch({headless:true,executablePath});
let passed=0, total=0;
async function check(name, mode, run, width=1180,height=800) {
  total++;
  const context = await browser.newContext({viewport:{width,height},timezoneId:'Asia/Shanghai',locale:'zh-CN'});
  const page = await context.newPage();
  const errors=[];
  page.on('pageerror',e=>errors.push(e.stack));
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text());});
  page.setDefaultTimeout(4500);
  const el = sel=>page.locator(sel);
  const click = sel=>el(sel).click();
  const key = shortcut=>page.keyboard.press(shortcut);
  const snap = async label=>{if(folder) await page.screenshot({path:path.join(folder,label+'.png'),animations:'disabled'});};
  try {
    await context.route('**/*', async route=>{
      const url=new URL(route.request().url());
      if (url.origin===origin && /^\/(index\.html|(css|js)\/[\w/-]+\.(css|js|svg))$/.test(url.pathname)) {
        const file=path.join(ui,url.pathname);
        if (!fs.existsSync(file)) {
          errors.push('应用资源缺失 '+url.pathname);
          return route.fulfill({status:404});
        }
        // 仅在主页面初始化一次。不能向隔离的插件 iframe 注入测试脚本。
        if (url.pathname==='/js/util.js') {
          const setup = '('+installMock.toString()+')('+JSON.stringify({mode,today,twinTitle})+');\n';
          return route.fulfill({contentType:'text/javascript',body:setup+fs.readFileSync(file,'utf8')});
        }
        return route.fulfill({path:file});
      }
      if (url.pathname==='/favicon.ico') return route.fulfill({status:204});
      errors.push('非本地资源 '+url);
      return route.abort();
    });
    await page.goto(origin+'/index.html');
    await el('#work-focus :is(.focus-resume,.first-work)').waitFor();
    assert.equal(await page.evaluate(()=>U.todayStr()),today);
    const panel = async id=>{
      await el('.tp-kicker [title="'+id+'"]').waitFor();
      assert.equal(await el('.tp-title').innerText(),await page.evaluate(id=>model.tasks.find(t=>t.id===id).title,id));
    };
    const closed = ()=>el('.task-shade').waitFor({state:'detached'});
    await run({page,el,click,key,snap,panel,closed});
    assert.deepEqual(await page.evaluate(()=>model.unknown),[]);
    assert.deepEqual(errors,[]);
    console.log('ok - '+name);
    passed++;
  } catch(e) {
    await snap('failure-'+total).catch(()=>{});
    console.error('FAIL - '+name, e.message, errors, await page.evaluate(()=>window.model?.unknown).catch(()=>[]));
    process.exitCode=1;
  } finally {
    await context.close();
  }
}

try {
  await check('视觉风格独立于亮暗主题，切换保留焦点、筛选与任务归属','dense',async ({page,el,snap,click,key})=>{
    const style = () => el('html').getAttribute('data-style');
    const theme = () => el('html').getAttribute('data-theme');
    assert.equal(await style(),'press');
    await click('#style-switch');
    assert.equal(await style(),'spectrum');
    await snap('spectrum');
    await click('.ft-filters button[data-fn="filter:doing"]');
    await click('#style-switch');
    assert.equal(await style(),'press');
    assert.equal(await theme(),'light');
    assert.equal(await el('.ft-row').count(),1);
    assert.equal(await page.evaluate(()=>model.settings['ui.style']),'press');
    assert.ok(await el('#style-switch').evaluate(b=>b===document.activeElement));
    await click('.ft-filters button[data-fn="filter:all"]');
    await snap('press');
    await click('#theme-btn');
    assert.equal(await style(),'press');
    assert.equal(await theme(),'dark');
    await page.setViewportSize({width:900,height:600});
    await snap('press-dark');
    await click('#style-switch');
    assert.equal(await theme(),'dark');
    await snap('spectrum-dark');
    await click('.nav[data-view=settings]');
    await click('#style-seg [data-look=press]');
    assert.equal(await el('#style-seg [data-look=press]').getAttribute('aria-pressed'),'true');
    await click('.nav[data-view=pano]');
    await el('.focus-resume').waitFor();
    await click('.focus-resume .primary');
    assert.equal(await el('.tp-title').innerText(),'手柄震动反馈');
    await key('Escape');
  });

  await check('登录方式和最小化偏好互相独立，隔离时禁用启动项','empty',async ({page,el,click,snap})=>{
    await page.setViewportSize({width:900,height:600});
    await click('.nav[data-view=settings]');
    const selected = async (id, mode) => el('#'+id+'-seg [data-mode="'+mode+'"][aria-pressed="true"]').waitFor();
    await selected('launch', 'off');
    await selected('minimize', '1');
    await click('#launch-seg [data-mode="tray"]');
    await selected('launch', 'tray');
    await click('#minimize-seg [data-mode="0"]');
    await selected('minimize','0');
    await el('#launch-seg').scrollIntoViewIfNeeded();
    await snap('desktop-options');
    assert.equal(await page.evaluate(()=>model.settings['ui.launch']),'tray');
    assert.equal(await page.evaluate(()=>model.settings['ui.minimize_to_tray']),'0');
    await click('.nav[data-view=pano]');
    await page.evaluate(()=>{model.settings['ui.launch']='unavailable'});
    await click('.nav[data-view=settings]');
    await el('#launch-note').filter({hasText:'隔离体验'}).waitFor();
    assert.equal(await el('#launch-seg button:disabled').count(),3);
    await selected('minimize','0');
    await click('#minimize-seg [data-mode="1"]');
    await selected('minimize','1');
    assert.equal(await el('html').getAttribute('data-style'),'press');
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth <= innerWidth),true);
  });

  await check('两套视觉风格的空白状态都保留第一步入口','empty',async ({el,snap,click})=>{
    await snap('press-start');
    await click('#style-switch');
    await snap('spectrum-start');
    assert.equal(await el('.first-work .btn').count(),2);
  });

  await check('首次打开可新建、键盘保存、开始和完成任务','empty',async ({el,click,key,snap,panel,closed,page})=>{
    assert.equal(await el('.first-work h2').innerText(),'从一件想做的事开始');
    assert.equal(await el('#work-focus [data-fn="new"]').count(),1);
    assert.equal(await page.evaluate(()=>model.tasks.length),0);
    await snap('first-run');
    await click('.first-work [data-fn="new"]');
    assert.equal(await el('.tp-editor [name=start_date]').inputValue(),today);
    await el('.tp-editor [name=title]').fill('接入第一支手柄');
    await key('Control+k');
    assert.equal(await el('#find-query').count(),0);
    await key('Escape');
    await el('[data-tp="cancel-confirm"]').waitFor();
    await key('Escape');
    assert.equal(await el('.tp-editor [name=title]').inputValue(),'接入第一支手柄');
    await key('Control+Enter');
    await panel('created-0');
    await click('[data-tp="state:doing"]');
    await el('[data-tp="state:todo"]').waitFor();
    await click('[data-tp="state:done"]');
    await el('.tp-state.done').waitFor();
    await key('Escape');
    await closed();
    await el('.ft-row.done').waitFor();
    assert.match(await el('.focus-resume h2').innerText(),/最近完成/);
    assert.equal(await page.evaluate(()=>model.tasks.length),1);
  });

  await check('空白空间直达板块和项目输入框，保留返回焦点，首项创建后回到常规首页','empty',async ({el,click,key,snap,page})=>{
    await page.setViewportSize({width:900,height:600});
    for (let i=0;i<2 && await el('html').getAttribute('data-theme')!=='dark';i++) await click('#theme-btn');
    assert.equal(await el('html').getAttribute('data-theme'),'dark');
    assert.ok(await el('.first-work .ico').first().evaluate(n=>n.getBoundingClientRect().left<innerWidth/2));
    await snap('first-run-dark');
    assert.ok(await el('.first-harbor').evaluate(n=>n.getBoundingClientRect().width>200));
    await click('.first-board button');
    await page.waitForFunction(()=>document.activeElement.id==='board-new-name');
    await key('Alt+ArrowLeft');
    await el('.first-board button').waitFor();
    await page.waitForFunction(()=>document.activeElement.dataset.fn==='first-board');
    await click('.first-work [data-fn="project"]');
    await page.waitForFunction(()=>document.activeElement.id==='proj-new-name');
    await el('#proj-new-name').fill('摇光港');
    await key('Enter');
    await page.waitForFunction(()=>document.querySelector('#proj-grid').textContent.includes('摇光港'));
    await key('Alt+ArrowLeft');
    await el('.focus-resume').waitFor();
    assert.equal(await el('.first-work').count(),0);
    assert.deepEqual(await page.evaluate(()=>model.projects.map(p=>p.name)),['摇光港']);
    assert.equal(await page.evaluate(()=>model.tasks.length),0);
  });

  await check('空白引导只用于没有任务、待决定或其他工作的空间','empty',async ({el,page})=>{
    for (const item of ['backlog','decision','unavailable']) {
      await page.evaluate(async item=>{
        model.tasks.length=0;
        model.decisions.length=0;
        if (item==='backlog') model.tasks.push({id:'next',title:'核对版本',status:'todo',done:false});
        if (item==='decision') model.decisions.push({id:'wait',status:'pending',title:'要改开场吗？'});
        model.noBacklog=item==='unavailable';
        await Views.pano.render();
      },item);
      assert.equal(await el('.first-work').count(),0);
      assert.equal(await el('.focus-attention').count(),1);
      if (item==='decision') assert.match(await el('.focus-attention').innerText(),/要改开场吗/);
      assert.equal(await el('#approval-badge,#chat-toggle').count(),0);
    }
  });

  await check('键盘可单独恢复板块自动进度，不误入看板，返回时回到原板块','dense',async ({key,el,page})=>{
    await page.evaluate(async()=>{
      model.boards[0].manual=true;
      await Views.pano.render();
    });
    await el('.board-stat .restore-auto').focus();
    await key('Enter');
    await el('.board-stat .restore-auto').waitFor({state:'detached'});
    assert.equal(await page.evaluate(()=>App.state.view),'pano');
    assert.equal(await page.evaluate(()=>model.calls.filter(([name])=>name==='set_board_manual_progress').length),1);
    await page.waitForFunction(()=>document.activeElement.dataset.fn==='board-open:dev');
    await key('Enter');
    await page.waitForFunction(()=>App.state.view==='board' && App.state.boardId==='dev');
    await key('Alt+ArrowLeft');
    await page.waitForFunction(()=>document.activeElement.dataset.fn==='board-open:dev');
  });

  await check('接续清单按真实任务刷新，完成后返回不残留','dense',async ({click,key,panel,el,snap})=>{
    await snap('home-dense');
    await click('.focus-resume [data-fn="task:resume-1"]');
    await panel('resume-1');
    await key('Escape');
    await click('[data-fn="doing"]');
    assert.equal(await el('.tp-item').count(),2);
    await click('[data-tp="item:resume-2"]');
    await panel('resume-2');
    await click('[data-tp="state:done"]');
    await el('.tp-state.done').waitFor();
    await key('Escape');
    await el('.tp-item').first().waitFor();
    assert.deepEqual(await el('.tp-item').evaluateAll(rows=>rows.map(b=>b.dataset.tp)),['item:resume-1']);
  });

  await check('全景截止密度含逾期，不混淆同名任务，完成后返回移出截止清单','dense',async ({click,key,panel,el,page})=>{
    assert.equal(await el('#dd-wrap .today .n').innerText(),'4');
    await el('#dd-wrap .today').press('Enter');
    assert.equal(await el('.tp-item').count(),4);
    await click('[data-tp="item:twin-b"]');
    await panel('twin-b');
    assert.equal(await el('[data-tp="project"]').innerText(),'试航样片');
    await click('[data-tp="state:done"]');
    await el('.tp-state.done').waitFor();
    await click('[data-tp="return"]');
    assert.equal(await page.evaluate(()=>model.tasks.find(t=>t.id==='twin-a').status),'todo');
    assert.equal(await el('[data-tp="item:twin-b"]').count(),0);
    assert.equal(await el('.tp-item').count(),3);
    await key('Escape');
  });

  await check('日历截止不混入逾期，排期不重复，处理后清单同步','dense',async ({click,key,panel,el,snap})=>{
    await click('.nav[data-view=calendar]');
    await el('.day-cell.today').waitFor();
    await snap('month-dense');
    assert.equal(await el('.day-cell').count(),42);
    assert.equal(await el('.day-cell.today .cal-due').innerText(),'3 截止');
    await click('.day-cell.today .cal-due');
    assert.equal(await el('.tp-item').count(),3);
    await click('[data-tp="item:twin-a"]');
    await panel('twin-a');
    await click('[data-tp="state:done"]');
    await el('.tp-state.done').waitFor();
    await key('Escape');
    await el('.tp-item').first().waitFor();
    assert.equal(await el('.tp-item').count(),2);
    assert.equal(await el('[data-tp="item:twin-a"]').count(),0);
  });

  await check('需要处理分组、稍后恢复、跨项目接续归属','dense',async ({el,click,key,panel,page})=>{
    assert.equal(await el('[data-view="agent"],#approval-badge,#chat-toggle').count(),0);
    assert.equal(await el('#dec-badge').innerText(),'1');
    assert.match(await el('.focus-attention .focus-label').innerText(),/7 项/);
    assert.equal(await el('.focus-issue').count(),2);
    await click('[data-fn=expand]');
    assert.equal(await el('.focus-issue').count(),7);
    assert.equal(await el('[data-fn="later:duetwin-a"]').count(),0);
    assert.equal(await el('[data-fn="decision:archive"]').count(),0);
    // 首次悬停显示「稍后」，恢复提醒走键盘路径。
    await el('.focus-issue.decision').hover();
    await click('[data-fn="later:decisionturn"]');
    assert.match(await el('.focus-attention .focus-label').innerText(),/6 项.*稍后 1/);
    await click('#refresh-btn');
    await el('.focus-issue.later').waitFor();
    await el('[data-fn="decision:turn"]').focus();
    await key('Tab');
    assert.equal(await page.evaluate(()=>document.activeElement.dataset.fn),'later:decisionturn');
    await key('Enter');
    assert.equal(await el('.focus-issue.later').count(),0);
    await click('[data-fn="due:twin-a"]');
    await panel('twin-a');
    await key('Escape');
    await click('[data-fn="due:twin-b"]');
    await panel('twin-b');
    await key('Escape');
    assert.equal(await page.evaluate(()=>model.calls.filter(([k])=>k==='set_todo_status').length),0);
    assert.match(await el('.focus-resume').innerText(),/雾港航线/,'同名进行中任务要在接续卡直接辨识项目');
  });

  await check('今日筛选和滚动位置随项目返回，键盘落回原任务','dense',async ({click,key,el,page,panel})=>{
    assert.equal(await el('.ft-header small').innerText(),'19');
    assert.equal(await el('.ft-row').count(),10);
    assert.deepEqual(await el('#upcoming-body .up-item .t').allTextContents(),['试玩字幕验收'],
      '今天已排期、未来几天才截止的任务不应重复进入近期安排');
    await click('[data-fn="filter:todo"]');
    await click('[data-fn="showall"]');
    assert.equal(await el('.ft-row').count(),17);
    const source = '.ft-row[data-fn="task:stage-14"]';
    await el(source).evaluate(e=>{e.scrollIntoView({block:'center'});e.focus();});
    const original = await el(source).elementHandle();
    const scroll=()=>page.evaluate(()=>document.querySelector('.main>.content').scrollTop);
    const before=await scroll();
    assert.ok(before>100);
    await key('Enter');
    await panel('stage-14');
    await click('[data-tp="project"]');
    await el('#view-project.active .pj-task').first().waitFor();
    assert.equal(await el('#proj-title').innerText(),'试航样片');
    await key('Alt+ArrowLeft');
    await el('#view-pano.active').waitFor();
    await page.waitForFunction(e=>!e.isConnected && App.state.currentProjectId===null,original);
    assert.equal(await el('[data-fn="filter:todo"]').getAttribute('aria-pressed'),'true');
    assert.equal(await el('.ft-row').count(),17);
    assert.ok(Math.abs(await scroll()-before)<=1,'返回全景应保留原滚动位置');
    assert.equal(await page.evaluate(()=>document.activeElement.dataset.fn),'task:stage-14','返回后应能用回车继续操作刚才的任务');
  });

  await check('同一任务在接续和今天各有入口，编辑后焦点仍回到所选行','dense',async ({click,key,el,page,panel,closed})=>{
    const row='.ft-row[data-fn="task:resume-1"]';
    await el(row).focus();
    await key('Enter');
    await panel('resume-1');
    await click('[data-tp=progress]');
    await el('.tp-editor [name=note]').fill('下一轮确认靠岸镜头抖动。');
    await key('Control+Enter');
    await el('.tp-feedback').waitFor();
    await page.waitForFunction(()=>document.querySelector('.focus-resume').textContent.includes('下一轮确认靠岸镜头抖动'));
    const changes=await page.evaluate(()=>model.calls.filter(([k])=>k==='update_todo').map(([,a])=>[a.id,a.patch]));
    assert.deepEqual(changes,[['resume-1',{note:'下一轮确认靠岸镜头抖动。'}]]);
    await key('Escape');
    await closed();
    assert.equal(await page.evaluate(sel=>document.activeElement.matches(sel),row),true,'任务面板关闭后不应跳到同名的接续卡');
  });

  await check('同名任务搜索与慢请求竞态、中文输入、快捷记录归属','dense',async ({el,key,page,panel,closed})=>{
    await key('Control+k');
    await el('#find-query').waitFor();
    assert.equal(await page.evaluate(()=>document.activeElement.id),'find-query');
    await page.evaluate(()=>{model.holdSearch='港区';});
    await el('#find-query').fill('港区');
    await page.waitForFunction(()=>!!model.resumeSearch);
    await el('#find-query').evaluate((input, text) => {
      input.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      input.value = text;
      input.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true,data:text}));
      input.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:text}));
    }, twinTitle);
    await el('#find-1').waitFor();
    await page.evaluate(()=>model.resumeSearch());
    assert.equal(await el('#find-items [role=option]').count(),2);
    assert.match(await el('#find-0').innerText(),/雾港航线/);
    assert.match(await el('#find-1').innerText(),/试航样片/);
    await el('#find-query').dispatchEvent('keydown',{key:'Enter',isComposing:true,bubbles:true});
    assert.equal(await el('#find-query').isVisible(),true);
    await key('ArrowDown');
    assert.equal(await el('#find-query').getAttribute('aria-activedescendant'),'find-1');
    await key('Enter');
    await panel('twin-b');
    await key('Control+Shift+n');
    assert.equal(await el('.capture-overlay').count(),0);
    await key('Escape');
    await closed();
    await key('Control+Shift+n');
    const note=el('.capture-note');
    await note.waitFor();
    assert.equal(await el('.capture-overlay [data-key=project]').inputValue(),'demo');
    await note.fill('手柄断线恢复也要复测。');
    await key('Escape');
    await el('.capture-overlay').waitFor({state:'detached'});
    await key('Control+Shift+n');
    assert.equal(await note.inputValue(),'手柄断线恢复也要复测。');
    await key('Control+Enter');
    await el('.capture-overlay').waitFor({state:'detached'});
    assert.deepEqual(await page.evaluate(()=>model.calls.filter(([name])=>name==='add_quick_note')),[
      ['add_quick_note',{date:today,content:'手柄断线恢复也要复测。',projectId:'demo',boardId:null}],
    ]);
  });

  await check('跨日截止与当日排期分开，月历与日视图往返不丢月份','dense',async ({click,key,el,panel,page,closed})=>{
    await click('.nav[data-view=calendar]');
    await click('.day-cell.today .chip-more');
    await el('#day-due .day-due-main').waitFor();
    assert.match(await el('.day-due-main').innerText(),/2 项跨日/);
    assert.equal(await el('#day-todo-count').innerText(),'19');
    assert.equal(await el('.day-task').filter({hasText:'打包场景素材'}).count(),1);
    assert.equal(await el('.day-task').filter({hasText:twinTitle}).count(),0);
    const names=await el('#day-due .day-due-item').evaluateAll(rows=>rows.map(b=>b.getAttribute('aria-label') || b.textContent));
    assert.equal(new Set(names).size,names.length,'跨日任务重名时，快捷入口也需要能区分');
    await click('.day-due-main');
    assert.equal(await el('.tp-item').count(),2);
    await click('[data-tp="item:twin-a"]');
    await panel('twin-a');
    await key('Escape');
    await key('Escape');
    await closed();
    await key('Alt+ArrowLeft');
    await click('#cal-next');
    await page.waitForFunction(()=>document.querySelector('#cal-title').innerText==='2027 年 1 月');
    await click('[data-date="2027-01-01"] .date-open');
    await page.waitForFunction(()=>App.state.selected==='2027-01-01');
    await key('Control+Shift+n');
    assert.equal(await el('.capture-overlay [data-key=date]').innerText(),'2027-01-01');
    await key('Escape');
    await click('#nav-back');
    await el('#view-calendar.active').waitFor();
    assert.equal(await el('#cal-title').innerText(),'2027 年 1 月');
  });

  await check('清单内撤销后恢复原位置，外部完成后刷新清单','dense',async ({click,key,el,page,panel})=>{
    await click('[data-fn="doing"]');
    await click('[data-tp="item:resume-1"]');
    await panel('resume-1');
    await click('[data-tp="state:done"]');
    await click('[data-tp="undo"]');
    await el('.tp-state.doing').waitFor();
    await key('Escape');
    const ids=()=>el('.tp-item').evaluateAll(rows=>rows.map(b=>b.dataset.tp));
    assert.deepEqual(await ids(),['item:resume-1','item:resume-2']);
    await page.evaluate(async()=>{
      Object.assign(model.tasks.find(t=>t.id==='resume-2'),{done:true,status:'done',done_at:'2026-12-17 16:00:00'});
      await App.refreshCurrentView();
    });
    await el('[data-fn="doing"]').waitFor({state:'detached'});
    await el('[data-tp="item:resume-2"]').waitFor({state:'detached'});
    assert.deepEqual(await ids(),['item:resume-1']);
  });

  await check('深色最小窗口与常规宽度，长中文、路径和标记不挤出主要操作','long',async ({click,key,el,page,panel,closed,snap})=>{
    const failures=[];
    const checkLayout=async id=>{
      await snap(id);
      const wide=await page.evaluate(()=>{
        const boxes=['body','.main > .content','.sidebar','.nav-list','.topbar','.view.active .page',
          '.focus-attention','.focus-open','.ft-row','.ft-header','.focus-issues','.review-area',
          '.focus-resume > *','.resume-context','.focus-bottom button',
          '.task-panel','.tp-top','.tp-body','.tp-meta','.tp-foot','.tp-item','.tp-editor',
          '.cal-grid','.day-cell','.day-num','.bl-row','.day-task','.note-rowx','.day-due-main',
          '.find-overlay','.find-h','#find-items','[role=option]','.capture-overlay'];
        const overflow=[...document.querySelectorAll(boxes.join(','))]
          .filter(e=>e.offsetWidth && e.scrollWidth>e.clientWidth+2)
          .map(e=>[e.id || e.className,e.clientWidth,e.scrollWidth]).slice(0,5);
        // 接续卡右下有刻意超出卡片的装饰伪元素，实际文字与操作都必须留在边界内。
        const card=document.querySelector('.focus-resume');
        const bounds=card.getBoundingClientRect();
        for (const child of card.querySelectorAll('*')) {
          const r=child.getBoundingClientRect();
          if (r.width && (r.left<bounds.left-1 || r.right>bounds.right+1 || r.bottom>bounds.bottom+1)) {
            overflow.push(['接续卡内容溢出',child.tagName,child.className.toString()]);
          }
        }
        return overflow;
      });
      if (wide.length) failures.push([id,wide]);
      assert.equal(await el('img[src="x"]').count(),0);
    };
    assert.equal(await el('html').getAttribute('data-theme'),'dark');
    await checkLayout('dark-home-900');
    assert.ok(await el('.focus-resume .primary').evaluate(e=>e.getBoundingClientRect().bottom<=innerHeight),
      '最小窗口首屏仍可直接继续工作');
    await click('[data-fn=expand]');
    await checkLayout('dark-attention-900');
    await click('[data-fn=doing]');
    await checkLayout('dark-doing-900');
    assert.ok(await el('.tp-item').first().evaluate(e=>e.clientHeight<e.closest('.tp-body').clientHeight),
      '长标题不应让清单的第一条任务占满整个面板');
    await click('[data-tp="item:resume-1"]');
    await panel('resume-1');
    await checkLayout('dark-task-900');
    await click('[data-tp=edit]');
    await checkLayout('dark-edit-900');
    await key('Escape');
    await click('[data-tp=close]');
    await closed();
    await key('Control+k');
    await el('#find-query').fill('夜泊');
    await el('#find-0').waitFor();
    await checkLayout('dark-search-900');
    await key('Escape');
    await key('Control+Shift+n');
    await el('.capture-note').waitFor();
    await checkLayout('dark-capture-900');
    await key('Escape');
    await click('.nav[data-view=calendar]');
    await el('.day-cell.today').waitFor();
    await checkLayout('dark-month-900');
    await click('#cal-backlog-toggle');
    await el('.bl-row').first().waitFor();
    await checkLayout('dark-backlog-900');
    await click('.day-cell.today .date-open');
    await el('.day-task').first().waitFor();
    await checkLayout('dark-day-900');
    assert.ok(await el('.day-task').first().evaluate(e=>e.clientHeight<e.closest('.content').clientHeight),
      '日视图中的长任务与项目名应能在一屏内预览');
    await page.setViewportSize({width:1440,height:900});
    await click('.nav[data-view=pano]');
    await el('#view-pano.active .focus-open').first().waitFor();
    await checkLayout('dark-home-1440');
    await click('#style-switch');
    await checkLayout('press-long-1440');
    await page.setViewportSize({width:900,height:600});
    await checkLayout('press-long-900');
    assert.deepEqual(failures,[]);
  },900,600);

  await check('独立待决定按真实项目和记录定位，刷新保持选中，回顾结论保留筛选','dense',async ({page,el,click,key,snap})=>{
    await page.evaluate(()=>{
      const last = model.decisions[0];
      const add = (id,title,extra) => model.decisions.push({...last,id,title,context:'',...extra});
      add('haze','雾天是否需要缩短灯塔闪烁间隔？',{project_id:'demo',board_id:'art'});
      add('guide','浅滩边界用浮标还是水面颜色提示？',{board_id:'art'});
      add('voice','保留首日的语音引导吗？',{});
      add('build','试玩样片输出什么画幅？',{status:'decided',resolution:'保留宽屏版',decided_date:last.created_date});
      add('old-rule','要加入燃料限制吗？',{status:'dropped',resolution:'缩短试玩流程',decided_date:last.created_date});
    });
    await click('.nav[data-view=decisions]');
    await el('#dec-list [data-id=turn]').waitFor();
    assert.equal(await el('.nav[data-view=decisions]').getAttribute('aria-current'),'page');
    assert.equal(await el('#dec-list button').count(),4);
    assert.equal(await el('#dec-list [data-id=archive]').count(),0);
    assert.equal(await el('#dec-badge').innerText(),'4');
    await snap('decisions');
    await el('#dec-list [data-id=turn]').focus();
    await key('ArrowDown');
    assert.match(await el('#decision-detail').innerText(),/闪烁/);
    await page.evaluate(async()=>{
      model.decisions[2].context='从外部补充的背景';
      await App.refreshCurrentView();
    });
    assert.match(await el('#decision-detail').innerText(),/从外部补充/);
    await click('.decision-status [data-status=decided]');
    assert.match(await el('#decision-detail').innerText(),/保留宽屏版/);
    await el('#decision-search').fill('燃料');
    await el('#dec-list [data-id=old-rule]').waitFor();
    assert.match(await el('#decision-detail').innerText(),/缩短试玩流程/);
    await click('.nav[data-view=calendar]');
    await click('#nav-back');
    assert.equal(await el('#decision-search').inputValue(),'燃料');
    await click('#decision-reset');
    await el('#dec-list [data-id=turn]').waitFor();
    await el('#proj-switch').selectOption('demo');
    await page.waitForFunction(()=>document.querySelector('#dec-list button[aria-current=true]')?.dataset.id==='haze');
    assert.equal(await el('#dec-list button').count(),1);
    await click('.nav[data-view=pano]');
    await click('.nav[data-view=decisions]');
    await el('#dec-list [data-id=turn]').waitFor();
    assert.equal(await el('#proj-switch').inputValue(),'');
    await page.setViewportSize({width:900,height:600});
    await click('#theme-btn');
    await snap('decisions-dark');
    await click('#style-switch');
    await snap('decisions-spectrum');
    assert.equal(await page.evaluate(()=>document.querySelector('.decision-desk').scrollWidth <= document.querySelector('.decision-desk').clientWidth+1),true);
    assert.deepEqual(await page.evaluate(()=>model.calls.filter(([k])=>/^(pi_|list_agent|dispatch|toggle_chat)/.test(k))),[]);
  });

  await check('待决定切换项目时，慢响应期间不能操作上个项目的记录','dense',async ({page,el,click,key})=>{
    await page.evaluate(()=>{
      model.decisions.push({...model.decisions[0],id:'dock',project_id:'demo',title:'保留样片结尾吗？'});
    });
    await click('.nav[data-view=decisions]');
    await el('#dec-list [data-id=dock]').waitFor();
    await el('#proj-switch').selectOption('port');
    await el('#dec-list [data-id=dock]').waitFor({state:'detached'});
    await el('#dec-list [data-id=turn][aria-current=true]').waitFor();
    await page.evaluate(()=>{
      model.delayOnce=(name,a)=>name==='list_decisions' && a.projectId==='demo' && !a.status;
    });
    await el('#proj-switch').selectOption('demo');
    await page.waitForFunction(()=>!!model.resumeRequest);
    assert.equal(await el('#proj-switch').inputValue(),'demo');
    const stale = el('#dec-list [data-id=turn], #decision-detail [data-open], #decision-detail [data-drop]');
    assert.deepEqual(await stale.evaluateAll(nodes=>nodes
      .filter(n=>n.checkVisibility() && !n.disabled && !n.closest('[inert]'))
      .map(n=>n.textContent.trim())),[],'等待新项目时，旧记录和操作应不可用');
    await page.evaluate(()=>model.resumeRequest());
    await el('#dec-list [data-id=dock][aria-current=true]').waitFor();
    assert.equal(await el('#dec-list button').count(),1);
    await el('#decision-detail [data-open]').focus();
    await key('Enter');
    assert.equal(await el('.capture-summary h3').innerText(),'保留样片结尾吗？');
    assert.match(await el('.capture-meta').innerText(),/试航样片/);
  });

  await check('从全景进入待决定时，迟到的项目设置响应不会抢走后续导航','dense',async ({page,el,click})=>{
    await click('#project-shortcuts [data-project=port]');
    await el('#view-project.active .pj-task').first().waitFor();
    await click('.nav[data-view=pano]');
    await el('#view-pano.active .focus-resume').waitFor();
    assert.equal(await page.evaluate(()=>App.state.currentProjectId),'port');
    await page.evaluate(()=>{
      model.delayOnce=(name,a)=>name==='set_setting' && a.key==='ui.current_project' && a.value==='';
    });
    await click('.nav[data-view=decisions]');
    await page.waitForFunction(()=>!!model.resumeRequest);
    await click('.nav[data-view=calendar]');
    await el('#view-calendar.active .day-cell.today').waitFor();
    await page.evaluate(async()=>{
      model.resumeRequest();
      await new Promise(requestAnimationFrame);
    });
    assert.equal(await page.evaluate(()=>App.state.view),'calendar');
    assert.equal(await el('.nav[data-view=calendar]').getAttribute('aria-current'),'page');
  });

  await check('待决定刷新后保留原始随手记展开状态和当前键盘操作','dense',async ({page,el,click,key})=>{
    await page.evaluate(()=>{model.decisions[0].source_note_id='wake';});
    await click('.nav[data-view=decisions]');
    const summary=el('#decision-detail summary'), drop=el('#decision-detail [data-drop]');
    const opened=el('#decision-detail details[open]').filter({hasText:'潮水声音太早出现'});
    await summary.focus();
    await key('Enter');
    await opened.waitFor();
    await page.evaluate(async()=>{
      model.decisions[0].context='外部补充的决定背景';
      await App.refreshCurrentView();
    });
    assert.match(await el('#decision-detail').innerText(),/外部补充的决定背景/);
    assert.ok(await summary.evaluate(n=>document.activeElement===n),'刷新后焦点应留在原始随手记摘要');
    await opened.waitFor();
    await drop.focus();
    await page.evaluate(()=>App.refreshCurrentView());
    assert.ok(await drop.evaluate(n=>document.activeElement===n),'刷新后回车仍应对应放弃操作');
    await opened.waitFor();
    await key('Enter');
    assert.equal(await el('.capture-overlay #capture-title').innerText(),'放弃决定');
  });

  await check('待决定搜索时外部刷新保留中文组字，选字后再检索','dense',async ({page,el,click})=>{
    await page.evaluate(()=>{
      model.decisions.push({...model.decisions[0],id:'tide',title:'潮汐动画要调整吗？'});
    });
    await click('.nav[data-view=decisions]');
    await el('#dec-list [data-id=turn][aria-current=true]').waitFor();
    const search=el('#decision-search');
    await search.focus();
    await search.evaluate(async input=>{
      input.dispatchEvent(new CompositionEvent('compositionstart',{bubbles:true}));
      input.value='chaoxi';
      input.dispatchEvent(new InputEvent('input',{bubbles:true,isComposing:true,data:input.value,inputType:'insertCompositionText'}));
      await App.refreshCurrentView();
    });
    assert.equal(await search.inputValue(),'chaoxi');
    assert.ok(await search.evaluate(n=>document.activeElement===n));
    await search.evaluate(input=>{
      input.value='潮汐';
      input.dispatchEvent(new CompositionEvent('compositionend',{bubbles:true,data:input.value}));
      input.dispatchEvent(new InputEvent('input',{bubbles:true,data:input.value}));
    });
    await el('#dec-list [data-id=tide][aria-current=true]').waitFor();
    assert.equal(await el('#dec-list button').count(),1);
    assert.deepEqual(await page.evaluate(()=>model.calls.filter(([name])=>name==='list_decisions_page')
      .map(([,a])=>a.keyword)),['潮汐']);
  });

  await check('截止窗口跨年，键盘进单条任务和真实截止日','dense',async ({click,el,page,panel})=>{
    assert.equal(await el('#dd-wrap .dd-col').count(),14);
    await click('#pano-dd-seg [data-days="30"]');
    await el('#dd-wrap [data-date="2027-01-06"]').waitFor();
    assert.equal(await el('#dd-wrap .dd-col').count(),30);
    assert.equal(await page.evaluate(()=>model.settings.pano_dd_days),'30');
    await el('#dd-wrap [data-date="2027-01-06"]').press('Space');
    await panel('next-year');
    await click('[data-tp="date:2027-01-06"]');
    await el('#view-day.active .day-task').waitFor();
    assert.match(await el('#day-title').innerText(),/2027 年 1 月 6 日/);
    assert.equal(await el('#day-todo-count').innerText(),'1');
  });

  await check('时间条范围与取数一致，键盘与鼠标都能打开正确的同名任务','dense',async ({click,el,page,snap,panel,key,closed})=>{
    await click('#project-shortcuts [data-project="demo"]');
    await el('#view-project.active .pj-task').first().waitFor();
    await click('.nav[data-view=pano]');
    await click('[data-overview=history]');
    await el('#timeline .tl-ev').first().waitFor();
    await click('#pano-mode-seg [data-mode=gantt]');
    await el('#pg-body .pg-row').first().waitFor();
    await snap('history-gantt');
    await el('#pg-src').scrollIntoViewIfNeeded();
    await snap('history-gantt-legend');
    const projectId=await page.evaluate(()=>model.calls.findLast(([k])=>k==='get_pano_gantt')[1].projectId);
    assert.equal((await el('#pg-src').innerText()).includes('项目过滤：试航样片'),projectId==='demo','时间条范围文案必须与实际查询相符');
    assert.equal(await el('#pg-body .pg-name').filter({hasText:'确认帆布动画'}).count(),projectId?0:1);
    assert.match(await el('#pg-src').innerText(),/所有项目/);
    // 时间条固定从 7 天前开始，今天后第 20 天的截止任务不受首页 14 天窗口影响。
    assert.equal(await el('#pg-head .pg-dd').count(),42);
    assert.equal(await el('#pg-head .pg-dd').nth(27).getAttribute('title'),'6 日 1 条截止');
    assert.equal(await el('#pg-body .pg-name').filter({hasText:twinTitle}).count(),2);
    await el('#pg-body [data-task="twin-a"]').press('Enter');
    await panel('twin-a');
    assert.equal(await el('[data-tp=project]').innerText(),'雾港航线');
    await key('Escape');
    await closed();
    assert.equal(await page.evaluate(()=>document.activeElement.dataset.task),'twin-a');
    await click('#pg-body [data-task="twin-b"] .pg-name');
    await panel('twin-b');
    assert.equal(await el('[data-tp=project]').innerText(),'试航样片');
    await snap('gantt-twin-b');
  });

  await check('工作历程用键盘展开和收起，里程碑可从键盘进入对应板块','dense',async ({click,el,key,snap})=>{
    await click('[data-overview=history]');
    await el('#timeline .tl-ev').first().waitFor();
    const day=el('#timeline .tl-day-h');
    const done=el('#timeline .tl-done-head');
    const canFocus=selector=>selector.evaluate(e=>e.tabIndex>=0);
    const foldDay=await canFocus(day);
    const foldDone=await canFocus(done);
    if (foldDay && foldDone) {
      await done.press('Enter');
      await el('.tl-done-items .tl-ev').waitFor();
      await day.press('Space');
      await el('#timeline .tl-items').waitFor({state:'hidden'});
      await day.press('Enter');
      await el('#timeline .tl-items').waitFor();
    }
    await click('#pano-mode-seg [data-mode=macro]');
    const lane=el('#pm-body [data-board=dev]');
    await lane.waitFor();
    await snap('history-macro');
    assert.deepEqual({foldDay,foldDone,board:await canFocus(lane)},{foldDay:true,foldDone:true,board:true});
    await lane.focus();
    await key('Enter');
    await el('#view-board.active .kb-card').first().waitFor();
    assert.equal(await el('.kb-scope').inputValue(),'dev');
  });

  await check('键盘查找归档项目及其任务只读，返回后无归档筛选残留','dense',async ({el,key,panel,page,closed})=>{
    await key('Control+k');
    await el('#find-query').fill('旧版实验');
    await el('#find-0').waitFor();
    await key('Enter');
    await el('#view-project.active .pj-task').first().waitFor();
    assert.match(await el('#proj-sub').innerText(),/已归档/);
    assert.equal(await el('#proj-todo-add-btn').isVisible(),false);
    await key('Control+k');
    await el('#find-query').fill('归档后的任务');
    await el('#find-0').waitFor();
    await key('Enter');
    await panel('old-task');
    assert.equal(await el('.task-panel [data-tp=edit],.task-panel [data-tp=remove],.task-panel [data-tp^="state:"]').count(),0);
    await key('Escape');
    await closed();
    await key('Alt+ArrowLeft');
    await el('#view-pano.active').waitFor();
    assert.equal(await page.evaluate(()=>App.state.currentProjectId),null);
  });

  await check('里程碑的年季月标尺、今天线与方向泳道在横向滚动后仍对齐','dense',async ({click,el,page,snap})=>{
    await click('[data-overview=history]');
    await click('#pano-mode-seg [data-mode=macro]');
    await el('#pm-body .pm-track').first().waitFor();
    for (const months of [12,24]) {
      if (months===24) await click('#pano-macro-win-seg [data-months="24"]');
      await page.waitForFunction(n=>document.querySelectorAll('#pm-head .pm-sc-m').length===n,months);
      if (months===24) {
        await el('.pm-scroll').evaluate(e=>{e.scrollLeft=e.scrollWidth;});
        assert.ok(await el('.pm-scroll').evaluate(e=>e.scrollLeft>0));
      }
      await snap('axis-'+months);
      const actual=await page.evaluate(()=>{
        const box=s=>document.querySelector(s).getBoundingClientRect();
        const rects=s=>[...document.querySelectorAll(s)].map(e=>e.getBoundingClientRect());
        const header=box('#pm-head'), track=box('#pm-body .pm-track');
        const years=rects('#pm-head .pm-sc-y'), quarters=rects('#pm-head .pm-sc-q'), labels=rects('#pm-head .pm-sc-m');
        const current=box('#pm-head .pm-sc-m.today'), lines=rects('#pm-body .pm-today');
        const near=(a,b)=>Math.abs(a-b)<1;
        const badge=document.querySelector('.pm-today-tag')?.getBoundingClientRect();
        const readable=[...document.querySelectorAll('.pm-sc-y,.pm-sc-q,.pm-sc-m')].every(cell=>{
          if (!badge || !badge.width) return true;
          const range=document.createRange();
          range.selectNodeContents(cell);
          const text=range.getBoundingClientRect();
          return text.left>=badge.right || text.right<=badge.left || text.top>=badge.bottom || text.bottom<=badge.top;
        });
        return {
          readable,
          rows:[years,quarters,labels].every(row=>row.length && row.every(r=>r.width>0 && r.height>0 && near(r.top,row[0].top))),
          order:years[0].bottom<=quarters[0].top && quarters[0].bottom<=labels[0].top && labels[0].bottom<=header.bottom,
          aligned:near(labels[0].left,track.left) && near(labels.at(-1).right,track.right),
          today:lines.length>0 && lines.every(r=>r.left>=current.left && r.left<=current.right),
        };
      });
      assert.deepEqual(actual,{readable:true,rows:true,order:true,aligned:true,today:true},months+' 月标尺');
    }
  },900,600);
} finally {
  await browser.close();
  console.log('reentry-ui-test: '+passed+'/'+total+' passed');
}
