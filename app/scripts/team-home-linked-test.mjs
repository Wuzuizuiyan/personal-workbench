// node app/scripts/team-home-linked-test.mjs <team-server>
// Requires WORKBENCH_DESKTOP_TEST_BIN. Synthetic loopback service + test vault only.
import assert from 'node:assert/strict';
import {startTeam} from './team-fixture.mjs';
import {browserForTeam,teamPage} from './team-page-fixture.mjs';
import {delegated} from './team-trial-fixture.mjs';

const t=await startTeam(process.argv[2]);
const pages=[];
let browser;
try{
  const [a,b]=await t.members();
  const project=async title=>(await t.change(a,{op:'project_create',title,
    stage:'联调',goal:'对齐板块',exit_criteria:'确认校准和恢复自动'})).project_id;
  const project_id=await project('进度走查'),other=await project('不在委托范围内');
  const {board_id}=await t.change(a,{op:'board_create',project_id,name:'美术'});
  const foreign=await t.change(a,{op:'board_create',project_id:other,name:'另一项目的板块'});
  const {material_id}=await t.change(a,{op:'material_create',project_id,kind:'decision',
    title:'只检查初稿',body:'每项任务交付一版初稿即可'});
  const ids=[];
  for(let i=0;i<4;i++){
    const {task_id}=await t.change(a,{op:'task_create',project_id,board_id,
      title:'背景草图 '+i,purpose:'验证构图',acceptance:'初稿',assignee_id:(i<2?a:b).member.id});
    ids.push(task_id);
  }
  await t.change(a,{op:'task_update',task_id:ids[0],status:'done',result:'已交初稿',expected_version:1});
  await t.change(b,{op:'task_update',task_id:ids[3],blocked_reason:'等待地形尺寸',expected_version:1});
  browser=await browserForTeam();
  async function enter(user,manage){
    const u=await teamPage(browser,t,user,{viewport:{width:900,height:640}});
    pages.push(u);
    await u.login();
    await u.el('#team-project').selectOption(project_id);
    await u.click('materials');
    await u.el('.team-dialog [name=filter_kind]').selectOption('decision');
    await u.click('material',material_id);
    await u.el('.team-dialog').getByText('每项任务交付一版初稿即可',{exact:false}).first().waitFor();
    assert.equal(await u.act('apply-decision').count(),manage?1:0);
    await u.click('close');
    await u.click('delegations');
    await u.click('new-delegation');
    await u.fill({label:'核对板块'});
    const scope=u.el('.team-dialog [name=scopes][value=manage]');
    if(manage)await scope.check();
    else assert.ok(await scope.isDisabled());
    await u.el('.team-dialog [type=submit]').click();
    await u.el('.team-dialog input[readonly]').first().waitFor();
    const grant=(await u.state()).delegations.find(g=>g.label==='核对板块'&&!g.revoked);
    assert.deepEqual([...grant.scopes].sort(),manage?['manage','read']:['read']);
    await u.click('close');
    return {u,agent:delegated(u.client,grant,[foreign.board_id,'不在委托范围内','另一项目的板块'])};
  }
  const owner=await enter('alice',true),reader=await enter('bob',false);
  async function compare({u,agent},percent,manual){
    const {tasks,board_progress:summary}=await agent.snapshot();
    assert.equal(summary.project_id,project_id);
    assert.equal(summary.available,true);
    assert.deepEqual([summary.done,summary.total,summary.percent],[1,4,25]);
    const metric=summary.groups.find(g=>g.board_id===board_id);
    assert.deepEqual([metric.done,metric.total,metric.percent,metric.manual],[1,4,percent,manual]);
    await u.reload();
    const text=await u.act('open-board',board_id).innerText();
    assert.ok(text.includes(percent+'%')&&text.includes('1 / 4'));
    assert.equal(text.includes('手动校准'),manual);
    await u.click('open-board',board_id);
    const cards=await u.el('.tb-card').evaluateAll(rows=>rows.map(r=>r.dataset.teamTask));
    assert.deepEqual(cards.sort(),tasks.filter(r=>r.board_id===board_id).map(r=>r.id).sort());
    assert.ok((await u.el('.tb-columns').innerText()).includes('等待地形尺寸'));
    await u.click('home');
  }
  const update=(version,value)=>({op:'board_update',board_id,expected_version:version,manual_progress:value});
  const {u,agent}=owner;
  await compare(reader,25,false);
  await reader.agent.change(update(1,40),true);
  await agent.change({...update(1,40),board_id:foreign.board_id},true);
  await u.click('open-board',board_id);
  await u.click('edit-board',board_id);
  await u.fill({manual_progress:'40'});
  await u.submit();
  await u.click('home');
  await compare(reader,40,true);
  await agent.change(update(2,null));
  await compare(owner,25,false);
  await agent.change(update(3,40));
  await compare(owner,40,true);
  await u.click('open-board',board_id);
  await u.click('edit-board',board_id);
  await u.el('[data-board-auto]').click();
  await u.submit();
  await u.click('home');
  await compare(reader,25,false);
  for(const p of pages)assert.deepEqual(p.errors,[]);
  console.log('通过 · 成员查决定与只读委托、负责人管理委托、拒绝越权及跨项目写入，委托快照不含另一项目');
  console.log('通过 · 全景、看板与 team_snapshot 板块任务一致，GUI 和 team_change 双向校准 40% 与恢复自动 1/4 = 25%');
}finally{
  for(const p of pages)await p.close();
  await browser?.close();
  await t.close();
}
