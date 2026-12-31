// node scripts/team-overview-linked-test.mjs <V4 server>
// Requires WORKBENCH_DESKTOP_TEST_BIN, Playwright and optionally WORKBENCH_TEAM_SHOTS.
// Team actions traverse the real views, test desktop clients and isolated loopback service.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {teamPage,browserForTeam} from './team-page-fixture.mjs';
import {personalFixture,enablePersonal} from './team-personal-fixture.mjs';

const out=process.env.WORKBENCH_TEAM_SHOTS;
const shot=(u,name)=>out&&u.page.screenshot({path:join(out,'linked-'+name+'.png')});
const pages=[];
const t=await startTeam(process.argv[2]);
let browser;
const today=personalFixture().today;
const offset=(day,delta)=>new Date(Date.parse(day)+86400000*delta).toISOString().slice(0,10);
const mon=offset(today,-((new Date(today).getUTCDay()+6)%7));
const [tue,wed,thu,fri]=[1,2,3,4].map(n=>offset(mon,n));
const short=d=>d.slice(5).replace('-','/');
const note='只属于乙的笔记';
const step='乙的个人复核步骤';
const calendar=(u,id,day)=>u.personal.open(id,'#cal-grid .day-cell[data-date="'+day+'"]');
const task=(id)=>'[data-team=task][data-id="'+id+'"]';
const dialog=(u,op)=>u.el('.team-dialog [data-team="'+op+'"]').first().click();
const verify=u=>u.page.evaluate(()=>TeamPersonal.verify());
const mark=(u,id)=>u.el('#work-focus [data-pt=mark][data-team-id="'+id+'"]');
const onTeam=async u=>{
  if(await u.page.evaluate(()=>App.view==='team'))await u.reload();
  else await u.personal.go('team');
  await u.click('schedule');
  await u.el('.to-overview').waitFor();
};
const daily=async(u,date,id)=>{
  await u.page.evaluate(d=>App.openDay(d),date);
  const one=u.personal.open(id,'#day-todos');
  await one.waitFor();
  assert.equal(await one.count(),1,'同日任务在日视图中应仅出现一次');
};
async function openMember(account,id,viewport){
  const work=personalFixture('个人任务');
  const u=await teamPage(browser,t,account,{...work,viewport});
  pages.push(u);
  u.work=work;
  u.personal=await enablePersonal(u);
  // Only the team overview simulates Wednesday. Personal reports use the server's actual completion day.
  await u.page.evaluate(day=>{
    const actual=U.todayStr;
    U.todayStr=()=>App.view==='team'?day:actual();
  },wed);
  assert.equal((await u.login()).member_id,id);
  await u.click('schedule');
  return u;
}
async function clickMark(u,id,on){
  await u.personal.go('pano');
  await verify(u);
  await mark(u,id).click();
  await u.page.waitForFunction(([id,on])=>document.querySelector(
    '#work-focus [data-pt=mark][data-team-id="'+id+'"]')?.getAttribute('aria-pressed')===String(on),[id,on]);
}

try{
  const [alice,bob,carol]=await t.members();
  const {project_id}=await t.change(alice,{op:'project_create',title:'联调试玩',
    goal:'试玩包可独立启动',stage:'试玩制作',exit_criteria:'联调并完成一轮试用'});
  const {milestone_id}=await t.change(alice,{op:'milestone_create',project_id,title:'交付试玩包',
    owner_id:bob.member.id,acceptance:'首轮试玩通过',target_date:fri});
  async function create(title,assignee_id,planned_start,planned_end,due_date,depends_on=[],milestone=milestone_id){
    return (await t.change(alice,{op:'task_create',project_id,title,assignee_id,purpose:'支持周五试用',
      acceptance:'交回结果',planned_start,planned_end,due_date,depends_on,milestone_id:milestone})).task_id;
  }
  const first=await create('提交配置',alice.member.id,mon,wed,wed);
  const second=await create('集成试玩包',null,thu,thu,thu,[first]);
  const third=await create('试玩验证',carol.member.id,fri,fri,fri,[second]);
  const sibling=await create('另做配置说明',alice.member.id,fri,fri,fri,[first],null);
  const read=async id=>(await t.snapshot(alice)).tasks.find(x=>x.id===id);
  browser=await browserForTeam();
  console.log('Chromium',browser.version(),'团队模拟周三',wed,'个人报告日',today);
  const a=await openMember('alice',alice.member.id,{width:1480,height:940});
  const b=await openMember('bob',bob.member.id,{width:1280,height:860});
  const c=await openMember('carol',carol.member.id,{width:900,height:660});
  await b.click('task',second);
  await dialog(b,'claim');
  await b.el('.team-dialog').waitFor({state:'detached'});
  await b.el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
  assert.equal((await read(second)).assignee_id,bob.member.id);
  await onTeam(a);
  for(const u of [a,b]){
    await u.click('task',first);
    await dialog(u,'edit-task');
  }
  await a.fill({planned_end:fri});
  await a.submit();
  await b.fill({planned_end:thu});
  await b.submit();
  const banner=await b.el('.team-banner').innerText();
  for(const word of ['测试甲',fri,wed])assert.ok(banner.includes(word),'冲突提示缺少 '+word);
  await shot(b,'conflict');
  for(const u of [a,b,c]){
    await onTeam(u);
    const row=(await u.state()).tasks.find(x=>x.id===first);
    assert.equal(row.planned_end,fri);
    assert.equal(row.due_date,wed);
    assert.equal(await u.el('.to-bar'+task(first)).count(),1);
    const risk=u.el('.to-risks');
    assert.ok((await risk.innerText()).includes(short(wed)));
    assert.ok((await risk.innerText()).includes(short(thu)));
    assert.ok((await risk.innerText()).includes(short(fri)));
    assert.match(await u.el('.to-focus').innerText(),/有延期风险/);
    assert.equal(await risk.locator(task(sibling)+' .to-warning').count(),0,'同期可开工的兄弟任务只应等待');
    assert.match(await risk.locator(task(third)).innerText(),/集成试玩包/);
    await u.fit();
  }
  await shot(b,'delayed');
  await b.el('.to-risks '+task(second)).click();
  const detail=b.el('.team-dialog .to-detail');
  const text=await detail.innerText();
  for(const word of ['提交配置','试玩验证','测试甲','测试丙','交付试玩包',short(wed),short(thu),short(fri)])
    assert.ok(text.includes(word),'联调详情缺少 '+word);
  await shot(b,'impact');
  await detail.locator(task(first)).click();
  await dialog(b,'locate-task');
  const focused=b.el('.to-row-link:focus'+task(first));
  await focused.waitFor();
  assert.ok(await focused.evaluate(el=>el.getBoundingClientRect().bottom<=innerHeight));
  await shot(b,'located');
  await c.el('[data-overview=calendar]').click();
  for(const [day,id] of [[wed,first],[fri,first],[thu,second],[fri,third]])
    assert.equal(await c.el('.to-day[data-date="'+day+'"] '+task(id)).count(),1);
  console.log('通过 · 乙认领、甲改期、乙冲突回读并定位，三端同一约定、排期和风险，丙的月历显示完整，同日可开工的分支无误报');

  await a.personal.go('calendar');
  await calendar(a,first,mon).waitFor();
  for(const day of [mon,wed,fri])assert.equal(await calendar(a,first,day).count(),1,'甲的工作日期 '+day);
  for(const day of [tue,thu])assert.equal(await calendar(a,first,day).count(),0,'区间内空白日不额外生成日程');
  assert.equal(await a.personal.open(second,'#cal-grid').count(),0);
  await a.page.setViewportSize({width:900,height:660});
  for(const [id,title] of [[first,'提交配置'],[sibling,'另做配置说明']]){
    const tip=await calendar(a,id,fri).getAttribute('title');
    assert.ok(tip?.includes(title),'日期相同的任务悬停未显示标题 '+title);
  }
  await shot(a,'two-tasks');
  await a.page.evaluate(d=>App.openDay(d),fri);
  await a.personal.open(first,'#day-due').waitFor();
  assert.equal(await a.personal.open(first,'#day-todos').count(),0);
  await a.page.setViewportSize({width:1480,height:940});
  const before=await t.snapshot(alice);
  await b.personal.go('calendar');
  await calendar(b,second,thu).click();
  await b.fill({note,date:thu});
  await b.el('[data-pt-add]').click();
  await b.el('.pt-step input[type=text]').fill(step);
  await b.submit();
  await calendar(b,second,thu).waitFor();
  assert.equal(await calendar(b,second,thu).count(),1);
  const labels=await calendar(b,second,thu).evaluate(e=>e.innerText+' '+e.title);
  for(const s of ['开始','预计','截止','我的安排'])assert.ok(labels.includes(s),'同日合并后缺少 '+s);
  await shot(b,'personal-calendar');
  await daily(b,thu,second);
  const privateDay=today===thu?wed:today;
  await b.personal.open(second,'#day-todos').click();
  await b.fill({date:privateDay});
  await b.submit();
  await b.personal.go('calendar');
  await calendar(b,second,privateDay).waitFor();
  assert.equal(await b.personal.open(second,'#cal-grid').count(),2);
  await daily(b,privateDay,second);
  await b.personal.go('pano');
  await b.personal.open(second).waitFor();
  await verify(b);
  assert.equal(await b.personal.open(second).count(),1);
  const summary=await b.el('.pt-focus').filter({has:b.el('[data-pt=open][data-team-id="'+second+'"]')}).allInnerTexts();
  assert.ok(summary.join().includes(thu)&&summary.join().includes(privateDay),'个人全景应能看出两套日期');
  assert.ok(await mark(b,second).isDisabled(),'前置未交付时不可直接完成');
  await shot(b,'personal');
  assert.deepEqual(await t.snapshot(alice),before);
  for(const u of [a,c]){
    await onTeam(u);
    const raw=JSON.stringify(await u.state())+await u.el('#team-desk').innerText();
    assert.ok(!raw.includes(note)&&!raw.includes(step));
  }
  console.log('通过 · 四种同日信息合并，个人日历和日视图不重复，私人安排、笔记和步骤未改变团队快照');

  await clickMark(a,first,true);
  assert.equal((await read(first)).completed_by,alice.member.id);
  await clickMark(b,second,true);
  const done=await read(second);
  assert.equal(done.completed_by,bob.member.id);
  assert.equal(done.status,'done');
  assert.equal(done.due_date,thu);
  assert.equal(b.work.tasks[0].done,false);
  await onTeam(c);
  assert.match(await c.el('.to-summary').innerText(),/已完成 2 \/ 4/);
  assert.equal(await c.el('.to-risks '+task(third)).count(),0);
  assert.equal((await read(third)).status,'todo');
  await b.personal.today();
  await b.personal.open(second,'#view-day [data-team-report]').waitFor({state:'attached'});
  assert.equal(await b.personal.open(second,'#view-day [data-team-report]').count(),1);
  await b.page.evaluate(()=>App.openReport('week',U.weekKeyOf(U.todayStr())));
  await b.el('#view-report [data-team-report] summary').click();
  assert.equal(await b.personal.open(second,'#view-report [data-team-report]').count(),1);
  await shot(b,'report');
  await clickMark(b,second,false);
  assert.equal((await read(second)).done_at,null);
  await b.personal.today();
  assert.equal(await b.personal.open(second,'#view-day [data-team-report]').count(),0);
  await onTeam(c);
  assert.match(await c.el('.to-summary').innerText(),/已完成 1 \/ 4/);
  assert.match(await c.el('.to-risks '+task(third)).innerText(),/等待 集成试玩包/);
  console.log('通过 · 前置交付后乙可完成，团队计数同步，日报周报各一次，重开后下游恢复等待');

  await onTeam(a);
  await a.click('task',second);
  await dialog(a,'assign');
  await a.fill({assignee_id:carol.member.id});
  await a.submit();
  const assigned=await read(second);
  assert.equal(assigned.assignee_id,carol.member.id);
  for(const k of ['planned_start','planned_end','due_date','milestone_id'])assert.equal(assigned[k],done[k]);
  await b.personal.go('pano');
  await verify(b);
  await b.personal.open(second).waitFor({state:'detached'});
  await b.el('[data-pt=history]').click();
  await b.el('.pt-dialog [data-pt=open]').click();
  assert.equal(await b.el('.pt-dialog [name=note]').inputValue(),note);
  assert.equal(await b.el('.pt-dialog [name=date]').inputValue(),privateDay);
  assert.equal(await b.el('.pt-step input[type=text]').inputValue(),step);
  await b.el('[data-pt-close]').click();
  await c.personal.go('calendar');
  await verify(c);
  await calendar(c,second,thu).waitFor();
  assert.equal(await c.personal.open(second,'#cal-grid').count(),1);
  await calendar(c,second,thu).click();
  assert.equal(await c.el('.pt-dialog [name=note]').inputValue(),'');
  assert.equal(await c.el('.pt-dialog [name=date]').inputValue(),'');
  assert.equal(await c.el('.pt-step').count(),0);
  assert.ok((await c.el('[data-pt-info]').innerText()).includes(thu));
  await shot(c,'reassigned');
  const missing=await create('确定测试地点',null,null,null,wed,[],null);
  const partial=await create('核对预算',null,wed,null,null,[],null);
  await onTeam(a);
  const filter=op=>a.el('.to-filters [data-overview="'+op+'"]').first().click();
  await a.el('.to-filters [data-overview=member][data-id=""]').click();
  await filter('unscheduled');
  assert.equal(await a.el('.to-grid '+task(partial)).count(),0);
  assert.equal(await a.el('.to-grid .to-flag'+task(missing)).count(),1);
  assert.equal(await a.el('.to-grid '+task(first)).count(),0);
  await filter('reset');
  assert.equal(await a.el('.to-grid .to-bar'+task(first)).count(),1);
  assert.equal(await a.el('.to-grid .to-bar.partial'+task(partial)).count(),1);
  for(const u of pages)assert.deepEqual(u.errors,[]);
  console.log('通过 · 改派后团队排期完整，原负责人保有私稿，接手人看不到原私稿和私人日期，未排期可与待认领组合筛选');
}catch(err){
  for(const [i,u] of pages.entries()){
    await shot(u,'failure-'+i);
    console.error(i,u.errors,await u.page.evaluate(()=>[
      App.view,document.querySelector('.view.active')?.innerText.slice(0,460),
      document.querySelector('dialog')?.innerText.slice(0,460)]));
  }
  throw err;
}finally{
  await Promise.all(pages.map(u=>u.close()));
  await browser?.close();
  await t.close();
}
