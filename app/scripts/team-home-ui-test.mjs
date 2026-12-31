// Synthetic snapshots only. Set WORKBENCH_TEAM_SHOTS to save optional screenshots outside the repo.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {browserForTeam,teamPage} from './team-page-fixture.mjs';

const browser=await browserForTeam();
const shots=process.env.WORKBENCH_TEAM_SHOTS;
const day='2027-01-05';
const members=['小岚','千禾','阿越'].map((name,i)=>({name,id:'m'+i}));
const project={id:'studio',title:'山谷邮局 · 冬季试玩',owner_id:'m0',stage:'可玩原型',
  goal:'把第一封信送到山顶，走通从收件到送达的完整流程。',exit_criteria:'首次试玩可独立完成投递',current_phase_id:'phase'};
const second={...project,id:'other',title:'音乐拼图',current_phase_id:null,owner_id:'m2'};
const base={project_id:project.id,version:1};
const data={team_name:'纸鸢工作室',me:members[0],members,projects:[project,second],
  phases:[{...base,id:'phase',title:project.stage,due_date:'2027-01-26'}],milestones:[],
  materials:[],uses:[],delegations:[],decision_actions:[],
  events:[{...base,actor_name:'千禾',summary:'提交了山路转角的样稿',at:'2027-01-04T10:00:00Z'}],
  boards:[['art','美术','#d37f2b',40],['design','策划','#27816c'],['code','程序','#5873cd']]
    .map(([id,name,color,manual_progress])=>({...base,id,name,color,manual_progress})),
  tasks:[]};
function task(id,title,board_id,assignee_id,status,extra={}){
  data.tasks.push({...base,id,title,board_id,assignee_id,status,depends_on:[],purpose:'完成一轮试玩',
    assignment:assignee_id?'assigned':'unassigned',...extra});
}
task('one','核对山路指示牌的可读性','art','m0','doing',{progress:'完成了第一轮标记，待对照雪景地图复查。',due_date:day});
task('two','绘制邮局室内光照','art','m1','todo',{blocked_reason:'缺少光源位置',help_needed:'请确认窗户朝向',due_date:'2027-01-03'});
task('three','调整信封展开动画','art','m0','todo',{purpose:'统一信封和手写文字出现的时机。'});
task('four','导出邮局屋顶模型','art','m1','done');
task('five','检查首次接单流程','design','m2','done');
task('six','补齐投递对话','design',null,'todo',{due_date:'2027-01-11'});
task('seven','接入送达提示音','code','m2','doing',{due_date:'2027-01-12'});
task('eight','检查路径存档','code','m2','done');
task('nine','确定下一轮试玩日期',null,null,'todo');
task('other','另一组的任务',null,'m2','todo',{project_id:second.id});

const changes=[];
let offline=false;
const client={close:async()=>{},invoke:async({action,change})=>{
  if(action==='status')return {ok:{signed_in:true,epoch:'test-'+data.me.id,member_id:data.me.id}};
  if(action==='personal')return {ok:{rows:[],as_of:null}};
  if(action==='snapshot')return {ok:data};
  if(action==='change'){
    changes.push(change);
    if(offline)return {error:{code:'offline',message:'连接暂时中断'}};
    if(change.op==='board_update'){
      const b=data.boards.find(x=>x.id===change.board_id);
      assert.equal(b.version,change.expected_version);
      b.manual_progress=change.manual_progress;
      b.version++;
      return {ok:{project_id:b.project_id,board_id:b.id,version:b.version}};
    }
    if(change.op==='claim')return {ok:{task_id:change.task_id}};
  }
  throw Error('Unexpected action '+action);
}};
let u;
try {
  u=await teamPage(browser,null,'home',{client,viewport:{width:1366,height:768}});
  const {el,act,page,click}=u;
  const shot=name=>shots&&page.screenshot({path:join(shots,'home-'+name+'.png'),animations:'disabled'});
  await page.evaluate(d=>{U.todayStr=()=>d;},day);
  await u.reload();
  const home=()=>el('.team-brief').waitFor();
  const strip=()=>el('.tb-strip [data-id=art]');
  const metric=()=>el('.tb-board .tb-metrics [data-id=art][data-team=filter-board]');
  async function first(){
    await home();
    await u.fit();
    const box=await el('.team-row[data-team-task=one] [data-team=task]').first().boundingBox();
    assert.ok(box&&box.y+box.height<=page.viewportSize().height,'本人第一项工作应在首屏内');
    assert.equal(await el('.to-grid,.tb-columns').count(),0);
    assert.equal(await el('[data-team-task=other]').count(),0);
    assert.match(await strip().innerText(),/40%[\s\S]*1 \/ 4 · 手动校准/);
    assert.match(await act('attention').innerText(),/1 项逾期.*1 项受阻.*2 项近 7 天截止/);
  }
  await first();
  assert.equal(await el('.tb-metrics').evaluate(e=>e.clientWidth===e.scrollWidth),true);
  await shot('desktop');
  await click('attention');
  assert.equal(await el('.team-dialog [data-team=task]').count(),3,'同一项逾期和受阻只出现一次');
  await el('.team-dialog [data-team=task][data-id=two]').click();
  assert.match(await el('.team-dialog').innerText(),/缺少光源位置/);
  await click('close');
  for(const op of ['materials','delegations','goal']){
    await click(op);
    await el('.team-dialog').waitFor();
    await click('close');
  }
  for(const key of ['members','events']){
    const fold=el('[data-team-fold='+key+']');
    await fold.locator('summary').click();
    assert.match(await fold.innerText(),/千禾/);
  }
  await el('.team-more summary').click();
  for(const op of ['new-project','edit-project','logout'])assert.ok(await act(op).isVisible());
  await page.keyboard.press('Escape');
  assert.equal(await act('logout').isVisible(),false);
  console.log('通过 · 第一屏、合并提醒、资料与授权、项目菜单和按需分工动态');

  await page.setViewportSize({width:900,height:640});
  await page.evaluate(()=>{document.documentElement.dataset.theme='dark';});
  await first();
  assert.equal(await el('.tb-metrics').evaluate(e=>e.clientWidth===e.scrollWidth),true);
  await shot('compact');
  await click('tab','all');
  await click('toggle-board');
  await el('[data-board-filter=member]').selectOption('m2');
  await click('home');
  const initial=await el('#team-desk').evaluate(node=>node.closest('.content').scrollTop=48);
  await click('open-board','art');
  assert.equal(await el('.tb-card').count(),4);
  assert.match(await metric().innerText(),/40%/);
  await el('[data-board-filter=member]').selectOption('m0');
  assert.equal(await el('.tb-card').count(),2);
  assert.match(await metric().innerText(),/40%[\s\S]*1 \/ 4/);
  await click('task','one');
  await click('close');
  await u.fit();
  await shot('board');
  await click('home');
  assert.equal(await act('tab','all').getAttribute('aria-pressed'),'true');
  assert.equal(await el('#team-desk').evaluate(node=>node.closest('.content').scrollTop),initial);
  assert.ok(await strip().evaluate(e=>e===document.activeElement));
  assert.equal(await el('[data-team-fold=members]').evaluate(e=>e.open),true);
  await click('toggle-board');
  assert.equal(await el('[data-board-filter=member]').inputValue(),'m2');
  await click('home');
  await click('open-board','art');
  await click('edit-board','art');
  await el('[data-board-auto]').click();
  await u.submit();
  assert.equal(changes.at(-1).manual_progress,null);
  assert.match(await metric().innerText(),/25%/);
  await click('home');
  assert.match(await strip().innerText(),/25%/);
  await click('open-board','~');
  assert.equal(await el('.tb-card').count(),1);
  await click('schedule');
  await click('home');
  await click('toggle-board');
  assert.equal(await el('[data-board-filter=member]').inputValue(),'m2');
  await click('home');
  console.log('通过 · 全项目 1/4 校准 40%，成员筛选 2 条，清除校准恢复 25%，返回原筛选与位置，未分组可查看');

  await click('schedule');
  await el('.to-grid').waitFor();
  await el('[data-overview=calendar]').click();
  await el('[data-overview=member][data-id=m1]').click();
  await click('home');
  await click('schedule');
  assert.ok(await el('.to-calendar').isVisible());
  assert.equal(await el('[data-overview=member][data-id=m1]').getAttribute('aria-pressed'),'true');
  await click('home');
  data.phases[0].due_date='2027-01-09';
  data.milestones.push({...base,id:'target',title:'完成首轮交付',target_date:'2027-01-10',owner_id:'m2'});
  await u.reload();
  await click('attention');
  await click('attention-milestone','target');
  assert.match(await el('.to-focus').innerText(),/完成首轮交付/);
  await click('home');
  await click('attention');
  await click('attention-phase','phase');
  assert.match(await el('.to-phase').innerText(),/可玩原型/);
  await click('home');
  const longName='长项目名称与多端体验'.repeat(10);
  const originalBoards=data.boards;
  data.projects[0]={...project,title:longName,stage:'跨组联调'.repeat(10),goal:'目标说明'.repeat(24)};
  data.boards=originalBoards.concat(Array.from({length:12},(_,i)=>({...base,id:'extra'+i,name:'空板块 '+i})));
  await u.reload();
  offline=true;
  await click('claim','nine');
  await act('retry').waitFor();
  await el('#team-desk').evaluate(node=>{node.closest('.content').scrollTop=0;});
  await click('tab','next');
  assert.equal(await el('.team-banner').count(),1,'与重试对应的断线原因不应重复占用一行');
  assert.match(await act('retry-info').innerText(),/尚未确认送达[\s\S]*连接暂时中断/);
  for(const [width,height] of [[900,600],[901,600],[900,640],[1366,768]]){
    await page.setViewportSize({width,height});
    await u.fit();
    assert.equal(await act('tab','next').getAttribute('aria-pressed'),'true');
    const firstRow=el('.team-row[data-team-task=one] .team-row-main');
    const box=await firstRow.boundingBox();
    assert.equal(await el('#team-desk').evaluate(node=>node.closest('.content').scrollTop),0);
    assert.ok(box&&box.y>=0&&box.y+box.height<=height,'未送达时首项任务应完整可见 '+width+'×'+height);
    for(const button of ['retry-info','retry','dismiss','attention']){
      const action=await act(button).boundingBox();
      assert.ok(action&&action.y>=0&&action.y+action.height<=height,button+' 应在首屏');
    }
    await shot('pending-'+width+'x'+height);
    // Click in viewport coordinates. Locator.click() could silently scroll a hidden row into view.
    await page.mouse.click(box.x+box.width/2,box.y+box.height/2);
    await el('.team-dialog[data-task=one]').waitFor();
    await click('close');
    console.log('通过 · 未送达首屏直接打开任务',width+'×'+height,'y='+box.y,'bottom='+(box.y+box.height));
  }
  await click('retry-info');
  const retryInfo=await el('.team-dialog').innerText();
  assert.ok(retryInfo.includes(longName)&&retryInfo.includes('认领 · 确定下一轮试玩日期'));
  assert.match(retryInfo,/重试会沿用原请求编号/);
  await click('close');
  await page.setViewportSize({width:900,height:640});
  await el('#team-project').selectOption('other');
  assert.equal(await strip().count(),0);
  assert.equal(await act('edit-project').count(),0);
  await act('retry').waitFor();
  assert.ok((await el('.team-banner').first().innerText()).includes(longName));
  offline=false;
  await click('retry');
  await act('retry').waitFor({state:'detached'});
  assert.deepEqual(changes.at(-1),changes.at(-2));
  assert.equal(await el('#team-project').inputValue(),project.id);
  data.projects[0]=project;
  data.boards=originalBoards;
  console.log('通过 · 月历与成员筛选恢复、未送达提醒、跨项目重试保留原请求与归属');

  data.me=members[1];
  data.boards.push({...base,id:'old',name:'曾用板块',deleted:1,manual_progress:100});
  task('old-task','历史工作','old','m1','todo');
  data.projects[0].title='长项目名称'.repeat(28);
  data.projects[0].stage='联调评审'.repeat(14);
  data.boards[0].name='很长的板块标题'.repeat(10);
  for(let i=0;i<12;i++)data.boards.push({...base,id:'empty'+i,name:'空板块 '+i});
  await u.reload();
  await u.fit();
  const percentage=el('.tb-stat strong').first();
  assert.ok(await percentage.evaluate(e=>e.clientHeight<=25),'长板块名称不能挤压百分比换行');
  await el('[data-board-step="1"]').click();
  await page.waitForFunction(()=>document.querySelector('.tb-metrics').scrollLeft>0);
  await el('[data-board-step="-1"]').click();
  await page.waitForFunction(()=>document.querySelector('.tb-metrics').scrollLeft===0);
  await shot('long');
  assert.match(await act('open-board','old').innerText(),/已删除[\s\S]*0%/);
  await click('open-board','old');
  assert.equal(await el('.tb-card').count(),1);
  assert.equal(await el('[data-team=edit-board],[data-team=new-board],[data-team=delete-board]').count(),0);
  await u.fit();
  await click('home');
  assert.ok(await el('.tb-metrics').evaluate(e=>e.scrollLeft>0));
  data.tasks=[];data.boards=[];
  await u.reload();
  assert.match(await el('.tb-strip').innerText(),/已完成 0 \/ 0/);
  assert.ok(await act('new-task').isVisible());
  delete data.boards;
  await u.reload();
  assert.equal(await act('toggle-board').count(),0);
  assert.match(await el('.tb-unavailable').innerText(),/不提供板块状态/);
  assert.deepEqual(u.errors,[]);
  console.log('通过 · 窄窗长标题与长板块、普通成员、历史和空板块、缺少 V5 字段不误报进度');
}finally{await u?.close();await browser.close();}
