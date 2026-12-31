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
  window.model = {calls, tasks, notes, projects, boards, decisions, settings, unknown, revision:1};
  model.updates = {platform:'windows',auto_check:true,current_version:'0.8.1',enabled_plugins:{workflow:'2.7.0'},plugin_updates:[]};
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
      case 'get_update_status': return model.updates;
      case 'set_update_auto_check': model.updates.auto_check=a.enabled; return model.updates;
      case 'check_for_updates':
        model.updates.last_checked_at=1800000000;
        model.updates.desktop_update={current_version:'0.8.1',version:'0.9.0',file_name:'setup.exe',notes:'<img src=bad> 更新说明'};
        model.updates.plugin_updates=[{plugin_id:'workflow',current_version:'2.7.0',version:'2.8.0',
          file_name:'workflow-2.8.0.zip',notes:'新方法'}];
        return model.updates;
      case 'download_desktop_update': throw Error('SHA-256 校验失败');
      case 'install_plugin_update': {
        const request=a.request;
        const plan={request_id:'pair',expected:'digest',source:'release',status:'ready',
          items:[{...model.updates.plugin_updates[0],sha256:'a'.repeat(64),
            permissions:{read:['get_day'],write:['update_todo'],imports:[],callers:[],settings:false}}]};
        if (request.op==='prepare') { model.updates.prepared_updates=[plan]; return plan; }
        if (request.op==='preview' && request.request_id==='pair') return model.updates.prepared_updates?.[0]??plan;
        if(request.request_id!=='pair'||request.expected!=='digest')throw Error('更新授权与核验结果不符');
        if (request.op==='grant') {
          const authorized={...plan,status:'authorized'};
          model.updates.prepared_updates=[authorized];
          return authorized;
        }
        model.updates.prepared_updates=[];
        if(request.op==='revoke')return {...plan,status:'revoked'};
        if(request.op!=='apply')throw Error('未知更新动作');
        model.updates.enabled_plugins.workflow='2.8.0';
        model.updates.plugin_updates=[];
        return {...plan,status:'installed'};
      }
      case 'get_setting': return settings[a.key] ?? null;
      case 'set_setting': settings[a.key]=a.value; return true;
      case 'get_change_revision': return model.revision;
      case 'workspace_team':
        if(a.request?.action==='status')return {signed_in:false};
        throw Error('个人独用不应请求团队资料');
      case 'list_runs': return {items:[],next_offset:null,total:0};
      case 'review_mcp_action':
        if (a.outcome) { model.reviewOutcome=a.outcome; model.reviewRequest=null; return null; }
        return model.reviewRequest||null;
      case 'search_workspace': return {items:[],truncated:false};
      case 'workspace_sync': {
        const m=window.model,req=a.request;
        const s=m.sync ||= {phase:'local',conflicts:0};
        if(req.action==='status')return s;
        if(req.action==='pair'||req.action==='preview'){
          if(req.action==='pair')Object.assign(s,{phase:'preview',device:'sample-device',name:req.name,
            workspace:'sample-workspace',address:req.address,cursor:0,pending:0});
          if(m.legacy && !req.primary)return {
            workspace:s.workspace,source_token:'first',sources:{n:{notes:[{side:'本机',row:{content:'原记'}}],
              decisions:['a','b'].map(id=>({side:'本机',row:{id,title:'同题',status:id==='a'?'decided':'dropped',resolution:'结论'+id,source_ref:'原说明'}}))}}
          };
          const recovery=m.legacy?{source_token:req.source_token,primary:req.primary,candidates:{
            decisions:{a:['本机',{title:'同题',resolution:'结论a',project_id:null}]},
            todos:{t1:['本机',{title:'同名',note:'干扰项',project_id:null}],t2:['服务器',{title:'同名',note:'本次行动 <img src=x>',project_id:null}]}
          }}:{};
          return {...recovery,workspace:s.workspace,preview:'sample-preview',outgoing:3,incoming:2,same:1,conflicts:1,
            local:{counts:{todos:3,links:1,projects:1},total:5,file_links:1,deleted:1},
            remote:{counts:{todos:2,quick_notes:2},total:4,file_links:0,deleted:0},
            file_paths:['本机 · file:///C:/document.md'],details:[{direction:'需核对',kind:'todos',label:'<img src=x>'}]};
        }
        if(req.action==='confirm'){
          m.confirmed=req;
          if(req.preview!=='sample-preview')throw new Error('预览已变');
          Object.assign(s,{phase:'ready',cursor:15,conflicts:1,last:today+' 16:16:16'});
        }
        if(req.action==='conflicts' && m.items)return {items:m.items,scope:s.scope};
        if(req.action==='conflicts')return {items:[{
          id:'example',kind:'todos',token:'conflict',reason:'两端同时修改',
          local:{title:'本机草稿',note:long},base:{title:'旧任务',note:'旧备注'},remote:{title:'服务器修改',note:'新备注'}
        }]};
        if(req.action==='resolve'){
          if(m.items)m.items=m.items.filter(item=>item.token!==req.token);
          s.conflicts=m.items?.length||0;
          m.chosen=req;
        }
        if(req.action==='pause')s.phase='paused';
        if(req.action==='resume')s.phase='ready';
        if(req.action==='verify')return {verified:true,summary:{total:7}};
        if(req.action==='detach'){m.sync={phase:'local',conflicts:0};return m.sync;}
        return s;
      }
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
      case 'get_project_materials': return model.materials||{folders: [], links: []};
      case 'reselect_link_file': {
        if(a.revokeGrant){
          if(a.revokeGrant!==model.grant?.grant_id)throw Error('许可编号不符');
          model.grant=null;
          return null;
        }
        if(!a.ticket)return {ticket:'pick',url:'file:///selected.txt'};
        if(a.confirm && a.delegate && a.ticket==='pick'){
          return model.grant={grant_id:'one-use',expected_url:a.expectedUrl,id:a.id,target_url:'file:///selected.txt'};
        }
        if(a.confirm && a.ticket==='pick')Object.assign(model.materials.links[0],{url:'file:///selected.txt',text_only:false});
        return a.confirm?{id:a.id,url:'file:///selected.txt'}:null;
      }
      case 'open_link': model.opened=a;return null;
      case 'list_link_folders': case 'list_plugins':
      case 'list_skill_proposals': return [];
      case 'get_pano_summary': return {boards,today_notes:notes.filter(n=>n.date===today).length,pending_decisions:decisions.filter(d=>d.status==='pending')};
      case 'get_work_focus':
        if(mode==='boot-race' && !model.bumped){model.bumped=true;model.revision++;}
        return focus(a);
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
      case 'list_calendar_note_dates': return [...new Set(scope(notes,a)
        .filter(n=>n.date>=a.from && n.date<=a.to).map(n=>n.date))];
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
      case 'complete_todo':
      case 'set_todo_status': {
        const t=find(a.id);
        if (a.expected?.id!==t.id) throw Error('缺少任务快照');
        const status=name==='complete_todo' ? (a.done?'done':'todo') : a.status;
        if (status===t.status && !a.doneAt) return {task:t,applied:false};
        if (a.expected.status!==t.status) throw Error('任务已被更新');
        Object.assign(t,{status,done:status==='done',
          done_at:status==='done'?(a.doneAt || today+' 16:00:00'):null,updated_at:today+' 16:00:00'});
        return {task:t,applied:true};
      }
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
  await check('首屏读取过程中发生外部写入时补刷最新内容','boot-race',async ({page})=>{
    await page.waitForFunction(()=>model.calls.filter(([k])=>k==='get_work_focus').length>=2);
    const order=await page.evaluate(()=>model.calls.map(([k])=>k));
    assert.ok(order.indexOf('get_change_revision')<order.indexOf('get_work_focus'));
  });

  await check('视图、板块或项目读取失败时同一版本会再次刷新','dense',async ({page})=>{
    const counts=await page.evaluate(async()=>{
      const results=[], original=Views.pano.render, log=console.error;
      const planned=new Error('temporary-view-test');
      console.error=(...args)=>{if(!args.includes(planned))log(...args);};
      try {
        let renders=0;
        for(const part of ['view','listBoards','listProjects']){
          const before=renders;
          const originalRead=api[part];
          let failed=false;
          const once=()=>{ if(!failed){failed=true;throw planned;} };
          if(originalRead)api[part]=async (...args)=>{once();return originalRead(...args);};
          Views.pano.render=async()=>{if(part==='view')once();renders++;return true;};
          model.revision++;
          await App.pollRevision();
          const acknowledgedEarly=!document.querySelector('#view-pano .view-error');
          await App.pollRevision();
          await App.pollRevision();
          results.push([failed,acknowledgedEarly,renders-before,!!document.querySelector('#view-pano .view-error')]);
          if(originalRead)api[part]=originalRead;
        }
      }finally{Views.pano.render=original;console.error=log;}
      return results;
    });
    assert.deepEqual(counts,Array.from({length:3},()=>[true,false,1,false]));
  });

  await check('灵感池切换项目立即撤下旧操作，慢请求与失败均不能恢复旧行','dense',async ({page,el})=>{
    await page.evaluate(async()=>{
      model.notes.push({...model.notes[0],id:'demo-note',content:'另一个项目',project_id:'demo'});
      await Views.pool.show('notes','port');
      model.oldDelete=document.querySelector('#pool-list [data-act=del]');
      model.delayOnce=(name,a)=>name==='search_notes' && a.projectId==='demo';
      model.slow=App.setCurrentProject('demo');
    });
    await page.waitForFunction(()=>!!model.resumeRequest);
    assert.equal(await el('#pool-list [data-act=del]').count(),0);
    const result=await page.evaluate(async()=>{
      await App.setCurrentProject('port');
      model.resumeRequest();
      await model.slow;
      model.oldDelete.click();
      const valid=!!document.querySelector('#pool-list [data-record-id=wake]');
      const original=api.searchNotes, log=console.error, planned=new Error('temporary-pool-test');
      console.error=(...args)=>{if(!args.includes(planned))log(...args);};
      api.searchNotes=async()=>{throw planned;};
      try{await App.setCurrentProject('demo');}
      finally{api.searchNotes=original;console.error=log;}
      return [valid,model.calls.filter(([k])=>k==='delete_quick_note').length];
    });
    assert.deepEqual(result,[true,0]);
    assert.equal(await el('#pool-list [data-act=del]').count(),0);
    await el('#view-pool .view-error').waitFor();
    await el('#view-pool .ve-retry').click();
    await el('#pool-list [data-record-id=demo-note]').waitFor();
  });

  await check('右键按任务 ID 定位、键盘可用、边缘不越界且可编辑文本','dense',async ({page,el,key,panel,snap})=>{
    const menu=el('.wb-context');
    const task=el('[data-fn="due:twin-a"]');
    await task.click({button:'right'});
    await menu.waitFor();
    await snap('context-task');
    await menu.getByText('查看任务').click();
    await panel('twin-a');
    await key('Escape');
    await task.press('Shift+F10');
    assert.equal(await page.evaluate(()=>document.activeElement.textContent),'查看任务');
    await key('ArrowDown');
    assert.equal(await page.evaluate(()=>document.activeElement.textContent),'编辑任务');
    await key('Escape');
    assert.equal(await menu.count(),0);
    await page.mouse.click(1178,798,{button:'right'});
    const r=await menu.boundingBox();
    assert.ok(r.x+r.width<=1180 && r.y+r.height<=800);
    await key('Escape');
    await page.evaluate(()=>{const x=document.createElement('textarea');x.id='editmenu'; x.value='测试文字'; x.style.cssText='position:fixed;left:8px;top:8px;z-index:99999';document.body.append(x);});
    await el('#editmenu').click({button:'right'});
    await menu.getByText('全选').click();
    assert.equal(await el('#editmenu').evaluate(x=>x.selectionEnd-x.selectionStart),4);
    assert.equal(await menu.count(),0);
  });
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

  await check('旧决定与同名行动逐项核对，取消无写入，确认只使用所选编号','empty',async({page,el,click})=>{
    const act=name=>'#replica-panel [data-sync='+name+']';
    await page.evaluate(()=>{
      model.legacy=true;
      model.sync={phase:'preview',workspace:'space',device:'one',conflicts:0};
    });
    await click('.nav[data-view=settings]');
    await click('[data-preference=sync]');
    await click(act('preview'));
    const primary=el('#replica-body select[data-source]');
    assert.equal(await primary.inputValue(),'');
    await primary.selectOption('b');
    await click(act('cancel-primary'));
    assert.equal(await page.evaluate(()=>model.confirmed),undefined);
    await click(act('preview'));
    assert.equal(await primary.inputValue(),'');
    await primary.selectOption('a');
    await click(act('stage-primary'));
    await el('#replica-body summary').filter({hasText:'核对旧决定'}).click();
    const inputs=el('#replica-body select');
    assert.equal(await inputs.first().inputValue(),'');
    await inputs.first().selectOption('a');
    assert.equal(await inputs.nth(1).inputValue(),'');
    await inputs.nth(1).selectOption('t2');
    await el('#replica-body pre').filter({hasText:'本次行动'}).waitFor();
    assert.equal(await el('#replica-body img').count(),0);
    await el('#replica-body button').filter({hasText:'加入本次关联'}).click();
    await click(act('confirm'));
    await click('.dlg-actions [data-act=cancel]');
    assert.equal(await page.evaluate(()=>model.confirmed),undefined);
    await click(act('confirm'));
    await click('.dlg-actions [data-act=ok]');
    await page.waitForFunction(()=>model.confirmed);
    assert.deepEqual(await page.evaluate(()=>model.confirmed),{action:'confirm',preview:'sample-preview',
      primary:{n:'a'},source_token:'first',actions:{a:'t2'}});
  });

  await check('本机合并草稿跨页面重启，工作区隔离，旧版只读，清空与解决均持久生效','empty',async({page,el,click})=>{
    const act=name=>'#replica-panel [data-sync='+name+']';
    const title=el('#replica-review textarea[data-field=title]');
    async function restart(scope,token='v1'){
      await page.reload();
      await el('#work-focus .first-work').waitFor();
      await page.evaluate(({scope,token})=>{
        model.sync={phase:'ready',scope,workspace:'same',device:'one',conflicts:1};
        model.items=[{kind:'todos',id:'same',token,local:{title:'原文'},remote:{title:'已改'}}];
      },{scope,token});
      await click('.nav[data-view=settings]');
      await click('[data-preference=sync]');
      await click(act('conflicts'));
      await title.waitFor({state:'attached'});
      if(!await title.isVisible())await el('#replica-review summary').filter({hasText:'手动合并'}).click();
    }
    await restart('one');
    await title.fill('未提交的本机文字');
    await restart('two');
    assert.equal(await title.inputValue(),'原文');
    await title.fill('另一个工作区');
    await restart('one');
    assert.equal(await title.inputValue(),'未提交的本机文字');
    await restart('one','v2');
    assert.equal(await title.inputValue(),'原文');
    assert.match(await el('.replica-previous').textContent(),/未提交的本机文字/);
    await el('.replica-previous summary').click();
    await click(act('clear-old'));
    await click('.dlg-actions [data-act=ok]');
    await el('.replica-previous').waitFor({state:'detached'});
    await restart('one','v2');
    assert.equal(await el('.replica-previous').count(),0);
    await title.fill('清空本稿');
    await click(act('clear-edit'));
    await click('.dlg-actions [data-act=ok]');
    await title.waitFor({state:'hidden'});
    await restart('one','v2');
    assert.equal(await title.inputValue(),'原文');
    await title.fill('解决后不再恢复');
    await click(act('remote'));
    await click('.dlg-actions [data-act=ok]');
    await title.waitFor({state:'detached'});
    await restart('one','v2');
    assert.equal(await title.inputValue(),'原文');
    await restart('two');
    assert.equal(await title.inputValue(),'另一个工作区');
  });

  await check('旧文件仅显示路径，原生重选再确认，打开时传入所选目标','dense',async({page,el,click})=>{
    await page.evaluate(async()=>{
      model.materials={folders:[{id:'folder',name:'资料',project_id:'port'}],
        links:[{id:'old',folder_id:'folder',title:'旧文件',url:'file:///decoy.txt',text_only:true}]};
      await App.openProject('port');
    });
    const pick=el('.link-row button').filter({hasText:'重新选择本机文件'});
    await pick.waitFor();
    assert.equal(await el('.link-row button.t').count(),0);
    await pick.click();
    await el('.dlg-actions').waitFor();
    assert.equal(await el('.link-row button.t').count(),0);
    await click('.dlg-actions [data-act=cancel]');
    assert.equal(await page.evaluate(()=>model.opened),undefined);
    assert.equal(await el('.link-row button.t').count(),0);
    await el('.link-row button').filter({hasText:'委托 AI 重选'}).click();
    await click('.dlg-actions [data-act=ok]');
    await el('button').filter({hasText:'撤销许可'}).waitFor();
    assert.deepEqual(await page.evaluate(()=>model.grant),{grant_id:'one-use',id:'old',
      expected_url:'file:///decoy.txt',target_url:'file:///selected.txt'});
    assert.equal(await el('.link-row button.t').count(),0);
    await el('button').filter({hasText:'撤销许可'}).click();
    await page.waitForFunction(()=>model.grant===null);
    await pick.click();
    await click('.dlg-actions [data-act=ok]');
    await click('.link-row button.t');
    assert.deepEqual(await page.evaluate(()=>model.opened),{id:'old',expectedUrl:'file:///selected.txt'});
  });

  await check('AI 申请重选文件，拒绝不改，确认一次且无需再选文件','dense',async ({page,el})=>{
    await page.evaluate(()=>{
      model.materials={links:[{id:'old',url:'file:///decoy.txt',text_only:true}],folders:[]};
    });
    for (const approve of [false,true]) {
      await page.evaluate(id=>{
        model.reviewOutcome=null;
        model.reviewRequest={request_id:id,action:'reselect_link_file',
          params:{id:'old',expected_url:'file:///decoy.txt',target_url:'file:///selected.txt'},
          context:{ticket:'pick',original:'file:///decoy.txt',target:'file:///selected.txt',title:'旧文件 <img src=x>'}};
        window.dispatchEvent(new Event('focus'));
      },approve?'approved':'declined');
      const review=el('dialog[aria-label="更换这条资料的本机文件"]');
      await review.waitFor();
      assert.match(await review.innerText(),/旧文件 <img src=x>.*decoy\.txt.*selected\.txt/s);
      assert.equal(await review.locator('img').count(),0);
      await review.getByRole('button',{name:approve?'确认并执行':'拒绝'}).click();
      await page.waitForFunction(status=>model.reviewOutcome===status,approve?'completed':'declined');
      const calls=await page.evaluate(()=>model.calls.filter(([k])=>k==='reselect_link_file').map(([,a])=>a));
      assert.deepEqual(calls,approve?
        [{id:'old',expectedUrl:'file:///decoy.txt',ticket:'pick',confirm:true,delegate:false,revokeGrant:null}]:[]);
      assert.equal(await page.evaluate(()=>model.materials.links[0].text_only),!approve);
      assert.equal(await page.evaluate(()=>model.materials.links[0].url),approve?'file:///selected.txt':'file:///decoy.txt');
    }
  },900,600);

  await check('处理冲突 A 后保留 B 的手动合并文字，版本变化时只供核对','empty',async ({page,el,click})=>{
    const act=name=>'#replica-panel [data-sync='+name+']';
    const item=i=>el('#replica-review [data-review-index="'+i+'"]');
    await page.evaluate(()=>{
      const row=id=>({kind:'todos',id,token:'v1-'+id,reason:'两端同时修改',
        local:{title:'本机-'+id,note:'原文'},remote:{title:'云端-'+id,note:'云端文本'},base:{title:id,note:'旧'}});
      model.items=[row('a'),row('b')];
      model.sync={phase:'ready',workspace:'one',device:'one',conflicts:2,pending:0,cursor:2};
    });
    await click('.nav[data-view=settings]');
    await click('[data-preference=sync]');
    await click(act('conflicts'));
    await item(1).locator(':scope > summary').click();
    await item(1).locator('summary').filter({hasText:'手动合并文字'}).click();
    const title='未提交的合并文字 <img src=x>';
    await item(1).locator('textarea[data-field=title]').fill(title);
    await item(1).locator('textarea[data-field=note]').fill('');
    await item(0).locator('[data-sync=remote]').click();
    await click('.dlg-actions [data-act=ok]');
    await item(1).waitFor({state:'detached'});
    assert.equal(await item(0).locator('textarea[data-field=title]').inputValue(),title);
    assert.equal(await item(0).locator('textarea[data-field=note]').inputValue(),'');
    await page.evaluate(()=>{
      model.items[0].token='v2-b';
      model.items[0].remote.title='又有了修改';
    });
    await click(act('conflicts'));
    await item(0).locator('.replica-previous').waitFor();
    assert.equal(await item(0).locator('textarea[data-field=title]').inputValue(),'本机-b');
    assert.ok((await item(0).locator('.replica-previous').textContent()).includes(title));
    assert.equal(await el('#replica-review img').count(),0);
    await item(0).locator('summary').filter({hasText:'手动合并文字'}).click();
    await item(0).locator('textarea[data-field=title]').fill('已重新确认');
    await item(0).locator('[data-sync=merge]').click();
    await click('.dlg-actions [data-act=ok]');
    await item(0).waitFor({state:'detached'});
    const chosen=await page.evaluate(()=>model.chosen);
    assert.equal(chosen.token,'v2-b');
    assert.deepEqual(chosen.patch,{title:'已重新确认',note:'原文'});
    assert.equal(await el('#replica-review textarea').count(),0);
  });

  await check('可选同步不泄露配对码，明确预览后才上传，冲突三方核对与解绑','empty',async ({page,el,click,snap})=>{
    const act=name=>'#replica-panel [data-sync='+name+']';
    await click('.nav[data-view=settings]');
    await click('[data-preference=sync]');
    await el('#replica-state').filter({hasText:'仅在本机保存'}).waitFor();
    assert.equal(await el('#replica-badge').isVisible(),false);
    assert.equal(await page.evaluate(()=>model.calls.some(([name,p])=>name==='workspace_sync' && p.request.action!=='status')),false);
    await click(act('open'));
    await el('#replica-name').fill('工作电脑');
    await el('#replica-address').fill('https://workbench.example');
    await el('#replica-ticket').fill('sample-enrollment');
    await click('[data-preference=general]');
    await click('[data-preference=sync]');
    assert.equal(await el('#replica-ticket').inputValue(),'');
    await el('#replica-ticket').fill('sample-enrollment');
    await snap('sync-connect');
    await click(act('pair'));
    await el('.replica-table').waitFor();
    assert.equal(await page.evaluate(()=>model.sync.phase),'preview');
    const list=el('#replica-body summary').filter({hasText:'查看变动清单'});
    await list.click();
    await el('#replica-body li').filter({hasText:'<img src=x>'}).waitFor();
    await list.click();
    assert.equal(await el('#replica-panel img').count(),0);
    assert.equal(await el('#replica-ticket').count(),0);
    await snap('sync-preview');
    await click(act('confirm'));
    await click('.dlg-actions [data-act=cancel]');
    assert.equal(await page.evaluate(()=>model.sync.phase),'preview');
    await click(act('confirm'));
    await click('.dlg-actions [data-act=ok]');
    await el('#replica-badge').filter({hasText:'需核对'}).waitFor();
    await click('.nav[data-view=pano]');
    await click('#replica-badge');
    await click(act('conflicts'));
    await el('.replica-compare').waitFor();
    await page.setViewportSize({width:900,height:600});
    assert.equal(await el('#replica-review img').count(),0);
    await snap('sync-compare');
    await el('#replica-review summary').filter({hasText:'手动合并文字'}).click();
    await el('#replica-review textarea[data-field=title]').fill('合并修改');
    await click(act('merge'));
    await click('.dlg-actions [data-act=ok]');
    await el('#replica-badge').filter({hasText:'已同步'}).waitFor();
    assert.equal(await page.evaluate(()=>model.chosen.patch.title),'合并修改');
    assert.equal(await page.evaluate(()=>model.chosen.token),'conflict');
    await click(act('pause'));
    await el('#replica-state').filter({hasText:'已暂停'}).waitFor();
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await click(act('resume'));
    await el('#replica-state').filter({hasText:'已同步'}).waitFor();
    await snap('sync-ready');
    await click(act('detach'));
    await click('.dlg-actions [data-act=ok]');
    await el('#replica-state').filter({hasText:'仅在本机保存'}).waitFor();
    assert.equal(await el('#replica-badge').isVisible(),false);
  });

  await check('更新说明按纯文本展示，校验错误可见，插件可委托、撤销和直接安装','empty',async ({page,el,click})=>{
    await click('#settings-nav');
    await click('#updates-tab');
    await click('#update-auto');
    await el('#update-auto[aria-checked=false]').waitFor();
    await click('#update-check');
    await el('#update-dot').waitFor();
    assert.equal(await el('#update-list img').count(),0);
    assert.match(await el('#update-list').innerText(),/<img src=bad> 更新说明/);
    const downloads=()=>page.evaluate(()=>model.calls.filter(([k])=>k.startsWith('download_')));
    const desktop=el('#update-list button').first();
    await desktop.click();
    await click('.dlg-actions [data-act=cancel]');
    assert.deepEqual(await downloads(),[]);
    await desktop.click();
    await click('.dlg-actions [data-act=ok]');
    await el('#update-result.error').waitFor();
    assert.match(await el('#update-result').innerText(),/SHA-256 校验失败/);
    const plugin=el('#update-list button').last();
    await plugin.click();
    assert.match(await el('.dlg-message').innerText(),/get_day.*update_todo.*SHA-256/s);
    await click('.dlg-actions [data-act=cancel]');
    await plugin.filter({hasText:'继续安装'}).click();
    await el('.dlg-overlay input[type=checkbox]').check();
    await click('.dlg-actions [data-act=ok]');
    await plugin.filter({hasText:'撤销本次 AI 更新授权'}).click();
    await plugin.filter({hasText:'下载并核对更新'}).click();
    await click('.dlg-actions [data-act=ok]');
    await el('#update-result').filter({hasText:'已更新并启用'}).waitFor();
    assert.match(await el('#update-plugins').innerText(),/工作流 2.8.0/);
    assert.equal(await el('#update-list button').count(),1);
    assert.deepEqual(await page.evaluate(()=>model.calls.filter(([name,args])=>name==='install_plugin_update'&&args.request.op!=='preview').map(([,args])=>args.request.op)),['prepare','grant','revoke','prepare','apply']);
    assert.deepEqual(await downloads(),[
      ['download_desktop_update',{version:'0.9.0',fileName:'setup.exe'}],
    ]);
    assert.equal(await el('#updates-panel').evaluate(e=>e.scrollWidth>e.clientWidth),false);
  },900,600);

  await check('未委托的配套更新通过外部申请一次核对，并刷新插件版本','empty',async ({page,el,click})=>{
    await click('#settings-nav');
    await click('#updates-tab');
    await click('#update-check');
    await el('#update-list button').last().click();
    await click('.dlg-actions [data-act=cancel]');
    await page.evaluate(()=>{
      model.reviewRequest={request_id:'review-id',action:'request_plugin_update',params:{request_id:'pair',expected:'digest'}};
      window.dispatchEvent(new Event('focus'));
    });
    const review=el('dialog[aria-label="安装并启用本次插件更新"]');
    await review.waitFor();
    assert.match(await review.innerText(),/工作流.*get_day.*update_todo.*SHA-256/s);
    await review.getByRole('button',{name:'确认并执行'}).click();
    await page.waitForFunction(()=>model.reviewOutcome==='completed');
    assert.match(await el('#update-plugins').innerText(),/工作流 2.8.0/);
    assert.deepEqual(await page.evaluate(()=>model.calls.filter(([k])=>k==='install_plugin_update').map(([,a])=>a.request.op)),['prepare','preview','apply']);
  },900,600);

  await check('最小化保留任务栏，登录方式独立，隔离时禁用启动项','empty',async ({page,el,click,snap})=>{
    await page.setViewportSize({width:900,height:600});
    await click('.nav[data-view=settings]');
    const selected = async (id, mode) => el('#'+id+'-seg [data-mode="'+mode+'"][aria-pressed="true"]').waitFor();
    await selected('launch', 'off');
    await el('#window-behavior').filter({hasText:'最小化后留在任务栏'}).waitFor();
    assert.equal(await el('#minimize-seg').count(),0);
    await click('#launch-seg [data-mode="tray"]');
    await selected('launch', 'tray');
    await el('#launch-seg').scrollIntoViewIfNeeded();
    await snap('desktop-options');
    assert.equal(await page.evaluate(()=>model.settings['ui.launch']),'tray');
    assert.equal(await page.evaluate(()=>model.settings['ui.minimize_to_tray']),undefined);
    await click('.nav[data-view=pano]');
    await page.evaluate(()=>{model.settings['ui.launch']='unavailable'});
    await click('.nav[data-view=settings]');
    await el('#launch-note').filter({hasText:'隔离体验'}).waitFor();
    assert.equal(await el('#launch-seg button:disabled').count(),3);
    await el('#window-behavior').filter({hasText:'关闭窗口后收进系统托盘'}).waitFor();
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
    assert.equal(await page.evaluate(()=>App.view),'pano');
    assert.equal(await page.evaluate(()=>model.calls.filter(([name])=>name==='set_board_manual_progress').length),1);
    await page.waitForFunction(()=>document.activeElement.dataset.fn==='board-open:dev');
    await key('Enter');
    await page.waitForFunction(()=>App.view==='board' && App.readPage('board').data.id==='dev');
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
    await page.waitForFunction(e=>!e.isConnected && App.projectFilter===null,original);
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
    await page.waitForFunction(()=>App.readPage('day').data.date==='2027-01-01');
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
    assert.equal(await page.evaluate(()=>App.projectFilter),'port');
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
    assert.equal(await page.evaluate(()=>App.view),'calendar');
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
    assert.equal(await page.evaluate(()=>App.projectFilter),null);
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
