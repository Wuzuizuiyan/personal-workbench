// node app/scripts/team-board-ui-test.mjs <team-server Rust test executable>
// Exercise real UI and SQLite operations over pipes. No TCP, system vault or personal data.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {resolve} from 'node:path';
import {browserForTeam,teamPage} from './team-page-fixture.mjs';

assert.ok(process.argv[2],'请指定团队服务的 Rust 测试程序');
const browser=await browserForTeam();
const server=spawn(resolve(process.argv[2]),['--ignored','--exact','tests::board_ui_fixture','--nocapture'],{
  windowsHide:true,stdio:['pipe','pipe','inherit'],
  env:{TEMP:process.env.TEMP,TMP:process.env.TMP,SystemRoot:process.env.SystemRoot,
    WORKBENCH_TEAM_TEST:'local-fixtures'}
});
const ended=once(server,'exit');
const lines=createInterface({input:server.stdout})[Symbol.asyncIterator]();
const pages=[],changes=[];
let queue=Promise.resolve();
async function transact(input){
  server.stdin.write(JSON.stringify(input)+'\n');
  for(;;){
    const {value,done}=await lines.next();
    assert.ok(!done,'测试进程提前结束');
    if(value.includes('BOARD_TEST '))return JSON.parse(value.split('BOARD_TEST ')[1]);
  }
}
async function open(user,legacy=false){
  const client={close:async()=>{},invoke:async req=>{
    const {action,change,project_id,label,scopes}=req;
    if(action==='status')return {ok:{signed_in:true,epoch:user,member_id:user,expires_at:'9999-12-31T00:00:00.000Z'}};
    if(action==='personal')return {ok:{rows:[],as_of:null}};
    if(change)changes.push(change);
    const response=await (queue=queue.then(()=>transact({user,action,change,body:{project_id,label,scopes}})));
    if(legacy&&action==='snapshot'){
      delete response.ok.boards;
      for(const t of response.ok.tasks)delete t.board_id;
    }
    return response;
  }};
  const u=await teamPage(browser,null,user,{client,viewport:{width:900,height:640}});
  pages.push(u);
  await u.el('.team-header').waitFor();
  return u;
}
const dialog='.team-dialog ';
const values={title:'校验 <样例>',purpose:'验证效果',acceptance:'各自交回'};
const count=async(u,selector,n)=>assert.equal(await u.el(selector).count(),n,selector);
async function grant(u,owner){
  await u.click('delegations');
  await u.click('new-delegation');
  const checked=()=>u.el(dialog+'[name=scopes]:checked').evaluateAll(items=>items.map(el=>el.value));
  assert.deepEqual(await checked(),['read']);
  await u.click('all-scopes');
  const wanted=['read','files','materials','progress','complete','assign','tasks',...(owner?['manage']:[])];
  assert.deepEqual(await checked(),wanted);
  await u.fill({label:'协助'});
  await u.el(dialog+'button[type=submit]').click();
  await u.el(dialog+'input[readonly]').first().waitFor();
  assert.deepEqual((await u.state()).delegations[0].scopes,wanted);
  await u.click('close');
}
try{
  const u=await open('a');
  const state=await u.state();
  const phase=state.phases[0].id,milestone_id=state.milestones[0].id;
  await u.click('toggle-board');
  await count(u,'.tb-columns section',3);
  await u.click('new-board');
  await u.fill({name:'程序 <img>',sort_order:'-2',manual_progress:'0'});
  await u.submit();
  const board_id=(await u.state()).boards[0].id;
  await count(u,'.tb-metrics img',0);
  assert.match(await u.el('.tb-metrics').innerText(),/手动校准/);
  await u.click('new-task');
  await u.fill({...values,assignee_id:'a',board_id,milestone_id,planned_start:'2027-02-01',planned_end:'2027-02-10',due_date:'2027-02-12'});
  await u.el('.tb-batch summary').click();
  for(const id of ['a','b'])await u.el(dialog+'[name=assignee_ids][value="'+id+'"]').check();
  await u.fit();
  await u.submit();
  assert.equal(changes.at(-1).op,'task_batch_create');
  assert.deepEqual(changes.at(-1).assignee_ids,['a','b']);
  assert.ok(!('assignee_id' in changes.at(-1)));
  const tasks=(await u.state()).tasks;
  assert.equal(tasks.length,2);
  assert.ok(tasks.every(t=>t.board_id===board_id&&t.milestone_id===milestone_id&&t.due_date==='2027-02-12'));
  const mine=tasks.find(t=>t.assignee_id==='a'),their=tasks.find(t=>t.assignee_id==='b');
  await u.click('start',mine.id);
  await u.act('complete',mine.id).waitFor();
  assert.equal(changes.at(-1).expected_version,1);
  await u.click('complete',mine.id);
  await u.fill({result:'已交付'});
  await u.submit();
  assert.equal(changes.at(-1).expected_version,2);
  await count(u,'[data-column=done] .tb-card',1);
  await count(u,'[data-column=todo] .tb-card',1);
  assert.match(await u.el('.tb-board .team-tools').innerText(),/50%/);
  assert.match(await u.el('.tb-metrics article').first().innerText(),/0%/);
  await u.click('edit-board',board_id);
  await u.fill({manual_progress:''});
  await u.submit();
  assert.equal(changes.at(-1).manual_progress,null);
  assert.match(await u.el('.tb-metrics article').first().innerText(),/50%/);
  await u.click('new-task');
  await u.fill({...values,title:'等待前置'});
  await u.el(dialog+'[name=depends_on][value="'+their.id+'"]').check();
  await u.submit();
  assert.equal(changes.at(-1).op,'task_create');
  assert.equal(changes.at(-1).assignee_id,null);
  const blocked=(await u.state()).tasks.find(t=>!t.assignee_id);
  await count(u,'[data-team-task="'+blocked.id+'"] [data-team=start]',0);
  assert.match(await u.el('[data-team-task="'+blocked.id+'"]').innerText(),/等待 校验/);
  for(const [key,id,n] of [['board',board_id,2],['phase',phase,2],['member','b',1]]){
    await u.el('[data-board-filter="'+key+'"]').selectOption(id);
    await count(u,'.tb-card',n);
    assert.match(await u.el('.tb-board .team-tools').innerText(),/33%/);
  }
  await u.click('reset-board');
  await u.fit();
  await count(u,'.tb-card',3);
  await u.click('reopen-task',mine.id);
  await u.act('start',mine.id).waitFor();
  assert.equal(changes.at(-1).expected_version,3);
  console.log('通过 · 多选去重、统一排期、独立交付、重开、前置阻塞、项目与板块百分比、三项筛选');
  await u.click('delete-board',board_id);
  await u.el('.dlg-overlay [data-act=ok]').click();
  await u.act('edit-board',board_id).waitFor({state:'detached'});
  await u.click('task',mine.id);
  await u.click('edit-task',mine.id);
  await u.fill({purpose:'更新用途'});
  await u.submit();
  assert.equal((await u.state()).tasks.find(t=>t.id===mine.id).board_id,board_id);
  await u.click('new-task');
  await count(u,dialog+'[name=board_id] option',1);
  await u.fill({...values,assignee_id:'a'});
  await u.submit();
  assert.equal(changes.at(-1).op,'task_create');
  assert.equal(changes.at(-1).assignee_id,'a');
  await grant(u,true);
  const member=await open('b');
  await member.click('toggle-board');
  await count(member,'[data-team=new-board]',0);
  await grant(member,false);
  console.log('通过 · 软删保留历史、单人分派、仅默认读取、按身份全选、显式签发');
  const old=await open('b',true);
  await count(old,'[data-team=toggle-board]',0);
  await old.click('new-task');
  await count(old,dialog+'[name=board_id],'+dialog+'[name=assignee_ids]',0);
  await old.fill({...values,assignee_id:'c',planned_start:'2027-02-01'});
  await old.submit();
  assert.equal(changes.at(-1).op,'task_create');
  assert.ok(!('board_id' in changes.at(-1)));
  await old.click('delegations');
  await old.click('new-delegation');
  await count(old,dialog+'[name=scopes]',5);
  for(const page of pages)assert.deepEqual(page.errors,[]);
  console.log('通过 · 模拟 V4 快照，原任务表单、日期与五项授权保持可用');
}finally{
  for(const page of pages)await page.close();
  server.stdin.end();
  await browser.close();
  assert.equal((await ended)[0],0);
}
