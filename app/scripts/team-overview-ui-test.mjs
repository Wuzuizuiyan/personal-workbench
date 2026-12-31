// node scripts/team-overview-ui-test.mjs <V4 server> [V3 server]
// Requires WORKBENCH_DESKTOP_TEST_BIN. Only the temporary test bridge and loopback OAuth are used.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {teamPage,browserForTeam} from './team-page-fixture.mjs';

const [, ,v4,v3]=process.argv;
assert.ok(v4,'请指定团队服务');
const out=process.env.WORKBENCH_TEAM_SHOTS;
const browser=await browserForTeam();
const project={title:'冬季试玩',goal:'首次启动即体验',stage:'原型验证',exit_criteria:'交付原型'};
const task={title:'提交配置',purpose:'支持联调',acceptance:'可以载入',due_date:'2027-01-13'};
const form='.team-dialog ';
const shot=(u,name)=>out&&u.page.screenshot({path:join(out,'overview-'+name+'.png')});
const details=(u,op,id)=>u.el(form+'[data-team="'+op+'"]'+(id?'[data-id="'+id+'"]':'')).first().click();
const control=(u,op,id)=>u.el('[data-overview="'+op+'"]'+(id?'[data-id="'+id+'"]':'')).first().click();
const save=async(u,values)=>{
  await u.fill(values);
  await u.fit();
  await u.submit();
};
async function run(exe,legacy){
  const t=await startTeam(exe),pages=[];
  async function page(user,width,height){
    const u=await teamPage(browser,t,user,{viewport:{width,height}});
    pages.push(u);
    await u.page.evaluate(()=>{U.todayStr=()=>'2027-01-13';});
    const session=await u.login();
    u.id=session.member_id;
    return u;
  }
  try{
    const a=await page('alice',1450,940);
    const b=legacy?null:await page('bob',900,620);
    await a.click('new-project');
    await save(a,project);
    await a.el('#team-project').waitFor();
    if(legacy){
      assert.equal(await a.act('new-phase').count(),0);
      assert.equal(await a.act('new-milestone').count(),0);
      await a.click('new-task');
      assert.equal(await a.el(form+'[name=planned_start]').count(),0);
      await save(a,task);
      const id=(await a.state()).tasks[0].id;
      await a.click('task',id);
      await details(a,'edit-task',id);
      assert.equal(await a.el(form+'[name=milestone_id]').count(),0);
      await save(a,{due_date:'2027-01-16'});
      assert.equal((await a.state()).tasks[0].due_date,'2027-01-16');
      for(const {request} of a.client.events.filter(x=>x.request.action==='change'))
        for(const key of ['milestone_id','planned_start','planned_end'])assert.ok(!(key in request.change));
      console.log('通过 · 新页面连接 V3，旧项目创建与编辑可用，不发送新增排期字段');
    }else await planning(a,b);
    for(const u of pages)assert.deepEqual(u.errors,[]);
  }catch(err){
    for(const u of pages){
      await shot(u,'failed-'+pages.indexOf(u));
      console.error(u.errors,await u.el('.team-dialog,.team-banner').allInnerTexts());
    }
    throw err;
  }finally{
    await Promise.all(pages.map(u=>u.close()));
    await t.close();
  }
}

async function planning(a,b){
  await a.click('schedule');
  await a.el('.to-overview').waitFor();
  const phase={title:'试玩制作',goal:'交付可试玩包',exit_criteria:'收到首次启动反馈',start_date:'2027-01-11',
    end_date:'2027-01-15',due_date:'2027-01-15'};
  await a.click('new-phase');
  await a.fill({...phase,end_date:'2027-01-09'});
  const before=a.client.events.filter(e=>e.request.action==='change').length;
  await a.el(form+'[type=submit]').click();
  await a.el(form+'[role=alert]').waitFor();
  assert.match(await a.el(form+'[role=alert]').innerText(),/计划开始/);
  assert.equal(a.client.events.filter(e=>e.request.action==='change').length,before);
  await save(a,{end_date:phase.end_date});
  let state=await a.state();
  const id=state.phases.find(p=>p.title===phase.title).id;
  assert.notEqual(state.projects[0].current_phase_id,id);
  await a.click('edit-phase',id);
  await save(a,{due_date:'2027-01-16',reason:'为后续复核留一天'});
  await a.click('activate-phase',id);
  await save(a,{reason:'原型已交付'});
  state=await a.state();
  assert.equal(state.projects[0].current_phase_id,id);
  assert.match(await a.el('.to-summary').innerText(),/2027-01-16/);
  await a.click('new-milestone');
  assert.equal(await a.el(form+'[name=phase_id]').inputValue(),id);
  await save(a,{owner_id:b.id,title:'交付试玩包',acceptance:'首轮试玩通过'});
  const milestone_id=(await a.state()).milestones[0].id;
  assert.match(await a.el('.to-focus').innerText(),/日期未定/);
  await a.click('edit-milestone',milestone_id);
  await save(a,{target_date:'2027-01-15'});
  await a.click('new-task');
  await save(a,{...task,planned_start:'2027-01-11',planned_end:task.due_date,assignee_id:a.id,milestone_id});
  const work=(await a.state()).tasks[0].id;
  await a.click('finish-milestone',milestone_id);
  assert.match(await a.el(form+'form').innerText(),/尚有 1 项/);
  await save(a,{result:'试玩包已提交'});
  assert.match(await a.el('.to-focus').innerText(),/试玩包已提交/);
  assert.equal((await a.state()).tasks[0].status,'todo');
  await a.click('reopen-milestone',milestone_id);
  await save(a,{reason:'补齐启动说明'});
  assert.equal((await a.state()).milestones[0].done_at,null);
  await a.fit();
  await shot(a,'stage');
  console.log('通过 · 桌面页面新增、调整和切换阶段，里程碑改期、带依据达成与重开，起止倒置在本机拒绝');

  await b.page.evaluate(()=>{document.documentElement.dataset.theme='dark';});
  await b.reload();
  await b.click('schedule');
  await control(b,'phase',id);
  await control(b,'milestone',milestone_id);
  for(const op of ['new-phase','edit-phase','activate-phase','new-milestone','edit-milestone','finish-milestone'])
    assert.equal(await b.act(op).count(),0,op);
  await b.fit();
  for(const u of [a,b]){
    await u.click('task',work);
    await details(u,'edit-task',work);
    assert.equal(await u.el(form+'[name=milestone_id]').inputValue(),milestone_id);
  }
  await save(a,{planned_end:'2027-01-15'});
  await save(b,{planned_end:'2027-01-16'});
  await b.el('.team-banner').waitFor();
  assert.match(await b.el('.team-banner').innerText(),/当前归属/);
  const current=(await b.state()).tasks[0];
  assert.equal(current.planned_end,'2027-01-15');
  assert.equal(current.due_date,task.due_date);
  assert.match(await b.el('.to-risks').innerText(),/晚于截止 01\/13/);
  await b.fit();
  await shot(b,'conflict');
  await control(b,'calendar');
  for(const day of ['13','15']){
    const grid=b.el('.to-day[data-date="2027-01-'+day+'"] [data-team=task][data-id="'+work+'"]');
    assert.equal(await grid.count(),1);
    assert.match(await grid.innerText(),day==='13'?/截止/:/预计完成/);
  }
  await b.el('.to-day[data-date="2027-01-15"]').evaluate(el=>el.scrollIntoView({block:'center',inline:'center'}));
  await shot(b,'month');
  await b.click('task',work);
  assert.match(await b.el(form+'.to-detail').innerText(),/预计完成 2027-01-15.*截止 2027-01-13/);
  await details(b,'edit-task',work);
  await save(b,{planned_start:'',planned_end:'',milestone_id:''});
  await a.reload();
  const cleared=(await a.state()).tasks[0];
  for(const key of ['planned_start','planned_end','milestone_id'])assert.equal(cleared[key],null);
  assert.equal(cleared.due_date,task.due_date);
  console.log('通过 · 窄屏成员权限、两窗口改期冲突、月历和详情显示计划与截止，清除计划仍保留约定');
}

try{
  console.log('Chromium',browser.version());
  await run(v4,false);
  if(v3)await run(v3,true);
  else console.log('跳过旧版页面 · 未指定 V3 服务');
}finally{await browser.close();}
