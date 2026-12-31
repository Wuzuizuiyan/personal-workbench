// node scripts/team-overview-recovery-test.mjs <V4 server>
// Set WORKBENCH_DESKTOP_TEST_BIN. All logins, data, disconnections and grants are local to this test.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {relay} from './team-desktop-fixture.mjs';
import {teamPage,browserForTeam} from './team-page-fixture.mjs';
import {personalFixture,enablePersonal} from './team-personal-fixture.mjs';

const out=process.env.WORKBENCH_TEAM_SHOTS;
const t=await startTeam(process.argv[2]);
const note='甲的离线试用笔记';
let browser,u,link;
async function shot(name){
  if(out)await u.page.screenshot({path:join(out,'recovery-'+name+'.png')});
}
async function retry(){
  await u.click('retry');
  await u.act('retry').waitFor({state:'detached'});
  await u.el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
}
const select=id=>u.el('#team-project').selectOption(id);

try{
  const [a,b]=await t.members();
  const project=async title=>(await t.change(a,{op:'project_create',title,
    stage:'制作试玩包',goal:'首次启动可操作',exit_criteria:'拿到试用反馈'})).project_id;
  const source=await project('回归测试');
  const other=await project('另一项目');
  const {task_id}=await t.change(a,{op:'task_create',project_id:source,title:'独立交付说明',
    purpose:'便于复核',acceptance:'运行步骤可复核',assignee_id:a.member.id,
    planned_start:'2027-01-11',planned_end:'2027-01-13',due_date:'2027-01-13'});
  link=await relay(t,note);
  const {wire}=link;
  browser=await browserForTeam();
  const work=personalFixture();
  u=await teamPage(browser,link,'alice',{...work,viewport:{width:900,height:630}});
  const personal=await enablePersonal(u);
  await u.page.evaluate(()=>{document.documentElement.dataset.theme='dark';});
  const me=await u.login();
  assert.equal(me.member_id,a.member.id);
  await select(source);
  await u.click('schedule');
  await u.click('new-milestone');
  await u.fill({title:'试玩版交付',acceptance:'首次启动成功',owner_id:b.member.id,target_date:'2027-01-15'});
  wire.drop=true;
  await u.submit();
  await u.act('retry').waitFor();
  assert.equal(wire.dropped,1);
  assert.equal(wire.writes.length,1);
  assert.equal(wire.writes[0].status,200);
  const saved=await t.snapshot(b);
  assert.equal(saved.milestones.length,1);
  const m=saved.milestones[0];
  assert.equal(m.project_id,source);
  await select(other);
  await u.fit();
  await shot('lost-reply');
  await retry();
  assert.deepEqual(wire.writes[1],wire.writes[0]);
  assert.equal(await u.el('#team-project').inputValue(),source);
  assert.deepEqual(await t.snapshot(b),saved);
  console.log('通过 · 服务已保存而桌面回复丢失，切换项目后重试原请求，里程碑与动态只写一次');

  await u.click('schedule');
  await u.click('edit-milestone',m.id);
  await u.fill({target_date:'2027-01-17'});
  wire.offline=true;
  await u.submit();
  await u.el('.team-intro').waitFor();
  assert.equal(wire.writes.length,2);
  assert.match(await u.el('.team-intro').innerText(),/尚未确认/);
  await t.change(a,{op:'milestone_update',milestone_id:m.id,expected_version:m.version,target_date:'2027-01-19'});
  wire.offline=false;
  await u.click('reload');
  await u.act('retry').waitFor();
  await select(other);
  await retry();
  assert.equal(await u.el('#team-project').inputValue(),source);
  assert.equal(wire.writes.at(-1).status,409);
  const warning=await u.el('.team-banner').innerText();
  assert.match(warning,/未保存/);
  assert.match(warning,/2027-01-19/);
  assert.equal((await t.snapshot(b)).milestones[0].target_date,'2027-01-19');
  await shot('conflict');
  console.log('通过 · 断线期间另一设备先改期，重试显示原项目最新日期，未覆盖先到修改');

  await u.click('task',task_id);
  await u.el('.team-dialog [data-team=edit-task]').click();
  await u.fill({planned_end:'2027-01-14'});
  wire.offline=true;
  await u.submit();
  await u.el('.team-intro').waitFor();
  await t.change(b,{op:'task_update',task_id,expected_version:1,planned_end:'2027-01-15'});
  wire.offline=false;
  await u.click('reload');
  await u.act('retry').waitFor();
  await retry();
  const taskNotice=await u.el('.team-banner').innerText();
  assert.match(taskNotice,/2027-01-15/);
  assert.match(taskNotice,/2027-01-13/);
  const changed=(await t.snapshot(a)).tasks[0];
  assert.equal(changed.version,2);
  assert.equal(changed.planned_end,'2027-01-15');
  assert.equal(changed.due_date,'2027-01-13');
  assert.equal(wire.writes.at(-1).status,409);
  console.log('通过 · 乙先改预计完成，甲的过期提交被拒，冲突面板同时显示最新预计与原约定');

  await personal.go('pano');
  await personal.open(task_id).click();
  await u.fill({note,date:work.today});
  await u.submit();
  assert.equal(wire.leaks,0);
  const writes=wire.writes.length;
  wire.offline=true;
  await u.page.evaluate(()=>TeamPersonal.verify());
  await u.el('.pt-banner').getByText(/离线/).waitFor();
  await personal.open(task_id).click();
  assert.equal(await u.el('.pt-dialog [name=note]').inputValue(),note);
  assert.match(await u.el('[data-pt-info]').innerText(),/2027-01-13/);
  assert.match(await u.el('[data-pt-info]').innerText(),/2027-01-15/);
  await shot('offline');
  await u.el('[data-pt-close]').click();
  wire.offline=false;
  await personal.go('team');
  await select(source);
  await u.click('schedule');
  await u.click('edit-milestone',m.id);
  await u.fill({target_date:'2027-01-23'});
  wire.offline=true;
  await u.submit();
  await u.el('.team-intro').waitFor();
  wire.offline=false;
  assert.ok(t.revoke(u.client.grant));
  await u.click('reload');
  await u.el('#team-connect').waitFor();
  assert.equal(await u.el('[data-team-private],.team-dialog,.to-overview').count(),0);
  assert.equal(await u.act('retry').count(),0);
  assert.ok(!(await u.el('body').textContent()).includes(note));
  assert.equal((await u.login('bob')).member_id,b.member.id);
  await select(source);
  await u.click('schedule');
  assert.equal(await u.act('retry').count(),0);
  assert.equal(await u.act('new-milestone').count(),0);
  assert.equal(wire.writes.length,writes);
  assert.equal(wire.leaks,0);
  assert.equal((await t.snapshot(b)).milestones[0].target_date,'2027-01-19');
  assert.deepEqual(u.errors,[]);
  console.log('通过 · 离线仍可区分团队日期与私人记录，撤权和换号清空页面与重试，私稿未上行');
}catch(err){
  if(u){
    await shot('failure');
    console.error(u.errors,await u.el('.team-dialog,.team-intro,.team-banner').allInnerTexts());
  }
  throw err;
}finally{
  await u?.close();
  await browser?.close();
  await link?.closeRelay();
  await t.close();
}
