// Direct multi-account guards for applying one public decision. In particular,
// a rejected second target must roll back the first target and the stage.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {startTeam} from './team-fixture.mjs';

const team=await startTeam(process.argv[2]);
const pick=(rows,id)=>rows.find(r=>r.id===id);
const issue=fields=>({request_id:randomUUID(),...fields});
try{
  const [owner,maker,trial]=await team.members();
  const change=data=>team.change(owner,data);
  const project=async title=>(await change({op:'project_create',title,goal:'能继续试用',stage:'核对首次进入',
    exit_criteria:'首次进入和重启恢复'})).project_id;
  const p=await project('范围调整'),q=await project('未涉及项目');
  const work=async(project_id,title)=>(await change({op:'task_create',title,project_id,
    purpose:'核对范围',acceptance:'原验收要求',assignee_id:maker.member.id})).task_id;
  const first=await work(p,'拆分样本'),second=await work(p,'核对样本'),other=await work(q,'核对样本');
  const finished=await work(p,'已封存'),spare=await work(p,'未选中');
  await team.change(maker,{op:'task_update',task_id:finished,expected_version:1,status:'done'});
  const document=async(project_id,kind='decision')=>(await change({op:'material_create',project_id,kind,
    title:'只看首次进入',body:'重启没有旧账号样本'})).material_id;
  const key=await document(p),outside=await document(q),resource=await document(p,'resource');
  const target=(task_id,acceptance='只核对首次进入',expected_version=1)=>({task_id,acceptance,expected_version});
  const stage='首屏可达';
  const apply={op:'decision_apply',project_id:p,project_version:1,material_id:key,expected_version:1,
    exit_criteria:stage,tasks:[target(first),target(second)]};
  const snapshot=()=>team.snapshot(trial);
  const delegate=async project_id=>{
    const r=await team.request('/v1/delegate',{session:owner,body:{project_id,label:'项目授权',scopes:['read','materials']}});
    assert.equal(r.status,200);
    return r.body.agent_token;
  };
  const agent=await delegate(p),foreign=await delegate(q);
  const denied=async(session,patch,status)=>{
    const action=typeof session==='string'?'/v1/agent/change':'/v1/change';
    const r=await team.request(action,{session,body:issue({...apply,...patch})});
    assert.equal(r.status,status,JSON.stringify({code:r.body.code,status:r.status,keys:Object.keys(patch)}));
  };
  const original=await snapshot();
  await denied(maker,{},403);
  await denied(agent,{},403);
  for(const [patch,code] of [
    [{expected_version:2},409],[{project_version:2},409],[{material_id:outside},422],[{material_id:resource},422],
    [{tasks:[target(first),target(first)]},422],[{tasks:[target(first),target(other)]},422],
    [{tasks:[target(first),target(second,'同一内容',2)]},409],[{tasks:[target(first),target(finished,'重开',2)]},409],
    [{tasks:[target(first),{...target(second),private:{note:'拒绝私有字段'}}]},422],
    [{tasks:[target(first),target(second,'原验收要求')]},422],[{tasks:[target(first),target(second,'')]},422],
    [{tasks:[],exit_criteria:undefined},422],[{tasks:[target(first)],exit_criteria:'首次进入和重启恢复'},422]
  ])await denied(owner,patch,code);
  assert.deepEqual(await snapshot(),original);
  console.log('通过 · 非负责人和负责人授权的工具均不可代为落实，第二项过期、越界、失效时前项与阶段均不改变');

  await team.change(maker,{op:'task_update',task_id:second,expected_version:1,progress:'刚确认设备'});
  const active=await snapshot();
  await denied(owner,{},409);
  assert.deepEqual(await snapshot(),active);
  const ok=issue({...apply,tasks:[target(first),target(second,'首屏与动作',2)]});
  const [a,b]=await Promise.all([change(ok),change(ok)]);
  assert.deepEqual(a,b);
  assert.ok(a.action_id);
  await denied(owner,{...ok,exit_criteria:'同号不同内容'},409);
  const committed=await snapshot();
  assert.equal(committed.decision_actions.length,1);
  const saved=pick(committed.decision_actions,a.action_id);
  assert.equal(saved.material_id,key);
  assert.equal(saved.material_title,'只看首次进入');
  assert.equal(saved.material_version,1);
  assert.equal(saved.actor_id,owner.member.id);
  assert.equal(saved.via,'member');
  assert.equal(saved.stage.before,'首次进入和重启恢复');
  assert.equal(saved.stage.after,stage);
  assert.equal(saved.stage.to_version,2);
  assert.equal(pick(committed.projects,p).exit_criteria,stage);
  for(const before of active.tasks){
    const after=pick(committed.tasks,before.id);
    const changed=saved.tasks.find(r=>r.task_id===before.id);
    if(![first,second].includes(before.id)){
      assert.deepEqual(after,before);
      assert.equal(changed,undefined);
      continue;
    }
    assert.equal(changed.assignee_id,maker.member.id);
    assert.equal(changed.before,before.acceptance);
    assert.equal(changed.after,after.acceptance);
    assert.equal(changed.from_version,before.version);
    assert.equal(changed.to_version,before.version+1);
    assert.equal(after.version,before.version+1);
    assert.equal(after.progress,before.progress);
    assert.equal(after.progress_by,before.progress_by);
  }
  assert.equal(pick(committed.tasks,spare).version,1);
  const outsideView=await team.request('/v1/agent/snapshot',{session:foreign});
  assert.equal(outsideView.status,200);
  assert.deepEqual(outsideView.body.decision_actions,[]);
  assert.ok(!JSON.stringify(outsideView.body).includes(saved.id));
  console.log('通过 · 重连刷新后同号并发只落实一次，未选项、既有进展和另一项目独立');

  await change({op:'material_update',material_id:key,title:'后续改为首次进入加说明',expected_version:1});
  await denied(owner,{project_version:2,tasks:[target(spare)]},409);
  const justTask=await change({...apply,project_version:2,expected_version:2,exit_criteria:undefined,tasks:[target(spare)]});
  const later=await snapshot();
  assert.equal(pick(later.projects,p).version,2);
  assert.equal(pick(later.decision_actions,justTask.action_id).stage,null);
  const justStage=await change({...apply,project_version:2,expected_version:2,tasks:[],exit_criteria:'首屏可达并附说明'});
  assert.deepEqual(pick((await snapshot()).decision_actions,justStage.action_id).tasks,[]);
  await change({op:'material_update',material_id:key,expected_version:2,flagged:true});
  await denied(owner,{project_version:3,expected_version:3,tasks:[]},409);
  await change({op:'assign',task_id:first,expected_version:2,assignee_id:trial.member.id});
  await team.stopServer();
  await team.startServer();
  const reopened=await snapshot();
  assert.deepEqual(pick(reopened.decision_actions,saved.id),saved);
  assert.equal(reopened.decision_actions.length,3);
  assert.deepEqual(await change(ok),a);
  assert.deepEqual(await snapshot(),reopened);
  console.log('通过 · 仅任务与仅阶段分别留证，决定改版、失效、改派和重启后原历史与原回执保持不变');
}finally{await team.close();}
