// node plugins/workflow/test/collaboration.mjs <workbench executable>
// Exercise the public workflow functions against an isolated MCP client. No
// plugin is approved here. The host's workflow_handoff test covers QuickJS.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {withMcp} from '../../../app/scripts/desktop-fixture.mjs';
import {isolatedWorkspace} from '../../../app/scripts/isolation.mjs';
import {createWorkflow} from '../workflow.mjs';

const flows=JSON.parse(readFileSync(new URL('../flows.json',import.meta.url),'utf8'));
assert.ok(process.argv[2],'请提供工作台程序路径');
await withMcp(resolve(process.argv[2]),isolatedWorkspace('wb-collaboration-'),async invoke=>{
  const project_id=(await invoke('create_project',{name:'分工接续',color:'#28585c'})).id;
  const task=async title=>({project_id,work_id:(await invoke('create_todo',{project_id,title})).id});
  const runTools={list_runs:'desktop_query',read_run:'desktop_query',start_run:'desktop_action',append_run:'desktop_action'};
  const open=(collaboration='auto')=>createWorkflow({
    provider:'client',settings:{projects:{[project_id]:{}},collaboration},supports:name=>Object.hasOwn(runTools,name),
    async call(action,params){
      if(runTools[action])return (await invoke(runTools[action],{action,params})).result;
      return invoke(action,params);
    }
  },flows);
  const actor='协调者', goal='同一工作可由不同参与者接续';
  const work=await task(goal);
  const initial={...work,actor,goal,why:'保留分工依据',acceptance:'接手可查看分工和结论',next:'明确职责'};
  const w=open();
  const started=await w.begin(initial);
  assert.equal(started.collaboration.mode,'auto');
  assert.equal(started.collaboration.coordinator,actor);
  assert.deepEqual(started.collaboration.handoffs,[]);
  const progress={...work,actor,head:started.head,deliverable:1,summary:'分工已登记',
    alignment:'独立验证接手结果',next:'收集各自的结论'};
  const assigned=[
    {role:'implement',actor:'甲',scope:'保留工作分工',status:'assigned'},
    {role:'test',actor:'乙',scope:'测试重新读取',status:'assigned'},
    {role:'accept',actor:'丙',scope:'按原始目标验收',status:'assigned'},
  ].map(h=>({...h,dispatch:'独立回执 '+h.actor}));
  await assert.rejects(w.progress({...progress,handoffs:[{...assigned[0],actor}]}),/同名/);
  await assert.rejects(w.progress({...progress,handoffs:[assigned[0],assigned[0]]}),/同一参与者/);
  await assert.rejects(w.progress({...progress,handoffs:assigned}),/阶段/);
  await w.progress({...progress,handoffs:[assigned[0]]});

  // A fresh workflow receives only identity; no packet or plan is passed on.
  const next=open();
  const read=await next.resume(work);
  assert.equal(read.plan.goal,goal);
  assert.deepEqual(read.collaboration.handoffs.map(h=>h.actor),['甲']);
  assert.equal(read.can_finish,false);
  assert.deepEqual((await next.check(work)).collaboration,read.collaboration);
  const report={...progress,head:read.head,summary:'收齐实现和测试结论',next:'独立验收',
    evidence:['按工作编号重新读取，三方职责齐全']};
  const done=assigned.map(({role,actor},i)=>({role,actor,status:'done',
    evidence:['保存三项职责','读回角色及范围','接手者可追溯原目标与结果'][i]}));
  done[0].artifact='分工说明 v1';
  done[1].procedure='从新连接读取原执行';
  await assert.rejects(next.progress({...report,handoffs:[{...done[0],evidence:''}]}),/依据/);
  const built=await next.progress({...report,summary:'实现已交回',handoffs:[done[0]]});
  await assert.rejects(next.progress({...report,head:built.head,handoffs:[assigned[2]]}),/测试/);
  const trial=await next.progress({...report,head:built.head,summary:'派发测试',handoffs:[assigned[1]]});
  const complete=await next.progress({...report,head:trial.head,handoffs:[done[1]]});
  const corrected=await next.progress({...progress,head:complete.head,summary:'更新验收重点',
    correction:'验收时还需说明如何确认原目标',next:'只调整验收职责'});
  assert.ok(corrected.collaboration.handoffs.every(h=>h.recheck));
  const retained=done.slice(0,2).map(({role,actor})=>({role,actor,status:'retained',
    evidence:'验收说明变化，保存与读取逻辑及其测试不受影响'}));
  assert.equal(corrected.agreement.stage,'align');
  await assert.rejects(next.progress({...report,head:corrected.head,handoffs:[retained[0]]}),/授权|对齐/);
  const revised=await next.progress({...progress,head:corrected.head,gate:{type:'restate',why:initial.why,
    users:'交接成员',scope:goal,outcome:'接手可查看分工、原目标和结论'}});
  const allowed=await next.progress({...progress,head:revised.head,
    gate:{type:'confirm',source:'示例用户已确认补充验收原目标',allow:'implement'}});
  await assert.rejects(next.progress({...report,head:allowed.head,handoffs:[retained[0]]}),/沿用/);
  const reassign=async (v,n)=>next.progress({...report,head:v.head,handoffs:[{...assigned[n],dispatch:'新回执 '+n}]});
  const again=async (v,n)=>next.progress({...report,head:v.head,handoffs:[done[n]]});
  const keepBuild=await again(await reassign(allowed,0),0);
  await assert.rejects(next.progress({...report,head:keepBuild.head,handoffs:[retained[1]]}),/沿用/);
  const keepTest=await again(await reassign(keepBuild,1),1);
  const updated=await next.progress({...report,head:keepTest.head,summary:'按原目标独立验收',
    handoffs:[{...assigned[2],scope:'核对原始目标与接手续读'}]});
  for(const entry of done.slice(0,2)){
    const kept=updated.collaboration.handoffs.find(h=>h.actor===entry.actor);
    assert.ok(!kept.recheck);
    assert.equal(kept.status,'done');
    assert.equal(kept.evidence,entry.evidence);
    assert.equal(kept.revision,entry.role==='implement'?keepBuild.revision:keepTest.revision);
    assert.equal(kept.retained,undefined);
  }
  const request=await next.request_review({...work,actor,head:updated.head,question:initial.acceptance});
  const verdict={...work,head:request.head,passed:true,findings:done[2].evidence};
  for(const {actor} of assigned.slice(0,2)){
    await assert.rejects(next.submit_review({...verdict,actor}),/独立验收|独立复核/);
  }
  await next.submit_review({...verdict,actor:assigned[2].actor});
  const accepted=await open().resume(work);
  assert.equal(accepted.review.stale,false);
  assert.equal(accepted.review.response.kind,'pass');
  assert.equal(accepted.collaboration.handoffs.find(h=>h.role==='accept').status,'done');
  assert.equal(accepted.ready,true);
  assert.deepEqual(accepted.notices,[]);
  const result='重新接手后可以回查分工';
  const end=await next.finish({...work,actor,head:accepted.head,result});
  assert.equal(end.audit.delivered,true);
  assert.equal(end.audit.collaboration.handoffs.length,3);
  for(const entry of done){
    const saved=end.audit.collaboration.handoffs.find(h=>h.role===entry.role);
    assert.equal(saved.actor,entry.actor);
    assert.equal(saved.status,entry.status);
    assert.equal(saved.evidence,entry.evidence);
  }
  assert.deepEqual((await open().audit(work)).collaboration,end.audit.collaboration);
  console.log('通过 · 分工与接手、实质纠正后重新派发、独立验收直接交回并交付');

  const solo=await task('单人核对');
  await assert.rejects(open('solo').begin({...initial,...solo,goal:'单人核对',collaboration:'solo'}),/本人/);
  const single=await w.begin({...initial,...solo,goal:'单人核对',collaboration:'solo',
    solo_basis:{scope:'单人核对',reason:'仅试读记录',source:'这次你自己完成就行'}});
  await assert.rejects(w.progress({...progress,...solo,head:single.head,handoffs:assigned}),/单人/);
  await assert.rejects(w.finish({...solo,actor,head:single.head,result:'仅自查'}),/逐项交付依据/);
  const resumed=await open().resume(solo);
  assert.equal(resumed.run_id,single.run_id);
  assert.deepEqual(resumed.collaboration.handoffs,[]);
  const proof=await w.progress({...progress,...solo,head:resumed.head,summary:'重读分工记录',
    evidence:['接手会话按同一任务重读执行编号相符，独立分工为空，仅本人自查']});
  const own=await w.finish({...solo,actor,head:proof.head,result:'仅自查'});
  assert.equal(own.audit.delivered,true);
  assert.equal(own.audit.collaboration.mode,'solo');
  assert.deepEqual(own.audit.collaboration.handoffs,[]);
  assert.equal(own.review,null);
  console.log('通过 · 单人自查不伪造独立验证，不强制额外送审');
});
