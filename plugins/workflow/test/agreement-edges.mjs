// node plugins/workflow/test/agreement-edges.mjs <workbench executable>
import assert from 'node:assert/strict';
import {isolatedSessions} from './run-client.mjs';
import {isolated} from './isolated.mjs';

const session=isolatedSessions(process.argv[2]);
const actor='首个会话';
const restatement={why:'让队友能接手',users:'成员查看可领工作',outcome:'自主找到下一项',scope:'含团队项目和个人项目'};
const confirmation='确认表述，按此范围实施';
const initial={actor,goal:'支持接手',why:restatement.why,acceptance:restatement.outcome,next:'核对原授权'};
const question={question:'哪些项目可认领',background:'可见范围会改变成员能看到的任务',
  options:[{choice:'团队',effect:'仅共同目标可认领'},{choice:'全部',effect:'含本人项目'}],
  recommend:'团队',because:'私人任务不用公开',deliverable:1};
const correction='仅团队项目，个人项目不得共享';
const at=v=>({project_id:v.project_id,work_id:v.work_id,actor,head:v.head});
const progress=(v,extra)=>({...at(v),summary:'核对接手范围',alignment:'保留私人任务边界',next:'等待确认',...extra});
let work,interrupted;

await session('correction',async({plugin,call,writes})=>{
  const project_id=(await call('create_project',{name:'纠正与恢复',color:'#155677'})).id;
  const task=await call('create_todo',{project_id,title:'团队交接'});
  work={project_id,work_id:task.id};
  const agreed={...work,...initial,stage:'implement',restatement,confirmation};
  await assert.rejects(plugin('begin',{...agreed,plan_required:true,plan:'先列可领任务'}),/通过|依据/);
  await assert.rejects(plugin('begin',{...agreed,confirmation:''}),/依据/);
  assert.equal((await call('get_todo',{id:task.id})).status,'todo');
  assert.equal((await call('list_runs',{todo_id:task.id})).items.length,0);
  const v=await plugin('begin',agreed);
  assert.equal(v.agreement.stage,'implement');
  const count=writes.length;
  for(const flags of [{},{can_continue:true},{can_continue:false,on_topic:false},{can_continue:false,deliverable:9}])
    await assert.rejects(plugin('ask',{...at(v),...question,...flags}),/追问|偏离|交付/);
  assert.equal(writes.length,count);
  assert.equal((await call('list_decisions',{project_id})).items.length,0);
  const q=await plugin('ask',{...at(v),...question,can_continue:false});
  const answered=await plugin('answer',{...at(v),head:q.head,decision_id:q.decision_id,reply:'先按原范围',rationale:'正在核对交接对象'});
  assert.equal(answered.decided.length,1);
  const detail=await plugin('progress',progress(answered,{correction:'说明里的队友统一写成员',correction_scope:'detail'}));
  assert.equal(detail.agreement.stage,'implement');
  assert.equal(detail.agreement.confirmation,confirmation);
  interrupted=progress(detail,{correction});
  // Lose the response after the MCP host accepted the correction.
  await assert.rejects(plugin('progress',interrupted,async(name,args)=>{
    const reply=await call(name,args);
    if(name==='append_run')throw Error('模拟回执丢失');
    return reply;
  }),/模拟回执丢失/);
});

await session('recovery',async({plugin,call})=>{
  const v=await plugin('resume',{...work,include_history:true});
  assert.equal(v.agreement.stage,'align');
  assert.equal(v.agreement.previous.confirmation,confirmation);
  assert.ok(!v.agreement.confirmation);
  assert.equal(v.current.corrections.at(-1),correction);
  assert.equal(v.history.filter(e=>e.correction===correction).length,1);
  await assert.rejects(plugin('progress',interrupted),/变化|重新/);
  const check=await plugin('check',{...work,head:v.head,intent:'write',action:'继续共享私人任务',deliverable:1});
  assert.equal(check.allowed,false);
  await assert.rejects(plugin('progress',progress(v,{deliverable:1,changes:['private.js']})),/授权|对齐/);
  const revised=await plugin('progress',progress(v,{gate:{type:'restate',scope:correction}}));
  assert.deepEqual(revised.agreement.restatement,{...restatement,scope:correction});
  await assert.rejects(plugin('ask',{...at(revised),...question,can_continue:false}),/确认|授权/);
  const confirmed=await plugin('progress',progress(revised,{gate:{type:'confirm',source:'修改后的理解正确'}}));
  assert.equal(confirmed.agreement.stage,'confirmed');
  await assert.rejects(plugin('finish',{...at(confirmed),result:'先交付'}),/确认|交付/);
  const allowed=await plugin('progress',progress(confirmed,{gate:{type:'authorize',allow:'implement',source:'按新范围实施'}}));
  assert.equal(allowed.agreement.stage,'implement');
  assert.equal(allowed.agreement.restatement.scope,correction);
  assert.equal((await call('list_todos',{project_id:work.project_id,include_backlog:true})).items.length,1);
  console.log('通过 · 必要提问、区分细节与实质纠正、回执丢失后接续、仅修订受影响的表述');
});

async function cannotDeliver({plugin,writes},v) {
  const count=writes.length;
  assert.equal(v.can_finish,false,v.current.state);
  const check=await plugin('check',{project_id:v.project_id,work_id:v.work_id,head:v.head,
    action:'结束本轮',intent:'deliver',deliverable:1});
  assert.equal(check.allowed,false,v.current.state);
  assert.ok(check.reasons.length);
  await assert.rejects(plugin('finish',{...at(v),result:'提前交付'}),/暂停|复核|验收|分工|核实|交付|派发|回传|调整/);
  assert.equal(writes.length,count);
}

await session('review',async ctx=>{
  const {call,plugin}=ctx;
  const {project_id}=work;
  const task=await call('create_todo',{project_id,title:'复核交接说明'});
  const ref={project_id,work_id:task.id};
  const doc=await call('create_todo',{project_id,title:'交接依据',note:'核对过的原始版本'});
  const v=await plugin('begin',{...ref,...initial,stage:'plan',restatement,confirmation:'理解正确，只写计划'});
  const plan={gate:{type:'submit_plan',plan:'对照交接依据验证'}};
  const onHold=await plugin('progress',progress(v,{paused:true}));
  await assert.rejects(plugin('progress',progress(onHold,plan)),/暂停|恢复/);
  await assert.rejects(plugin('progress',progress(onHold,{paused:false,...plan})),/暂停|恢复|单独/);
  const resumed=await plugin('progress',progress(onHold,{paused:false}));
  assert.equal(resumed.agreement.stage,'plan');
  const submitted=await plugin('progress',progress(resumed,plan));
  const start=await plugin('progress',progress(submitted,{gate:{type:'approve_plan',source:'计划通过，请实施',allow:'implement'}}));
  assert.equal(start.agreement.stage,'implement');
  const paused=await plugin('progress',progress(start,{paused:true}));
  await cannotDeliver(ctx,paused);
  for(const intent of ['write','implement','dispatch']) {
    const check=await plugin('check',{...ref,head:paused.head,intent,action:'继续原计划',deliverable:1});
    assert.equal(check.allowed,false,intent);
  }
  const evidence={deliverable:1,evidence:['按原文核实可交接']};
  await assert.rejects(plugin('progress',progress(paused,evidence)),/暂停|恢复/);
  const corrected=await plugin('progress',progress(paused,{correction:'标题漏字',correction_scope:'detail'}));
  assert.equal(corrected.current.state,'已暂停');
  await cannotDeliver(ctx,corrected);
  await assert.rejects(plugin('progress',progress(corrected,{paused:false,changes:['edit.js'],...evidence})),/单独|恢复|同时/);
  const restored=await plugin('progress',progress(corrected,{paused:false}));
  const active=await plugin('progress',progress(restored,{...evidence,todo_ids:[doc.id]}));
  const request=v=>plugin('request_review',{...at(v),question:'能否交接'});
  const review=(v,passed)=>plugin('submit_review',{...at(v),actor:'外部复核人',passed,
    findings:passed?'按依据可直接接手':'缺少交接入口'});
  const waiting=await request(active);
  await cannotDeliver(ctx,waiting);
  const returned=await review(waiting,false);
  await cannotDeliver(ctx,returned);
  const updated=await plugin('progress',progress(returned,{deliverable:1,evidence:['交接入口已补齐']}));
  await cannotDeliver(ctx,updated);
  const passed=await review(await request(updated),true);
  assert.equal(passed.review.stale,false);
  assert.equal(passed.collaboration.handoffs.length,0);
  await call('update_todo',{id:doc.id,expected:doc,note:'复核后替换过的交接依据'});
  const stale=await plugin('resume',ref);
  assert.equal(stale.review.stale,true);
  await cannotDeliver(ctx,stale);
  await call('complete_todo',{id:doc.id});
  const fresh=await plugin('resume',ref);
  const rechecked=await plugin('progress',progress(fresh,{deliverable:1,evidence:['已核对替换后的资料']}));
  const valid=await review(await request(rechecked),true);
  assert.equal(valid.can_finish,true);
  assert.equal((await plugin('finish',{...at(valid),result:'外部复核已通过'})).audit.delivered,true);
  console.log('通过 · 暂停、待复核、退回和依据变化均拦截交付，恢复并重审后可交付');
});

await session('required-roles',async ctx=>{
  const {call,plugin}=ctx;
  const {project_id}=work;
  const task=await call('create_todo',{project_id,title:'明确要求三方独立回传'});
  const args={project_id,work_id:task.id,...initial,stage:'implement',restatement,confirmation,
    plan_required:true,plan:'分工检查交接',plan_approval:'按计划由三人独立执行',require_collaboration:true};
  await assert.rejects(plugin('begin',{...args,collaboration:'solo'}),/协作|分工/);
  await assert.rejects(plugin('begin',{...args,require_collaboration:['test','test']}),/重复/);
  const start=await plugin('begin',args);
  assert.deepEqual(start.collaboration.required_roles.toSorted(),['accept','implement','test']);
  await cannotDeliver(ctx,start);
  const assign=(actor,role,dispatch)=>({actor,role,dispatch,status:'assigned',scope:'独立核对交接结果'});
  const record=(v,...handoffs)=>plugin('progress',progress(v,{deliverable:1,evidence:['按原文核对各自的交回依据'],handoffs}));
  const request=v=>plugin('request_review',{...at(v),question:'可否按说明接手'});
  const pass=(v,actor)=>plugin('submit_review',{...at(v),actor,passed:true,findings:'核对说明中的交接入口通过'});
  const build=assign('甲','implement','模拟派发甲'),test=assign('乙','test','模拟派发乙'),accept=assign('丙','accept');
  const made={role:'implement',actor:'甲',status:'done',artifact:'交接手册 v1',evidence:'已整合交接资料'};
  const checked={role:'test',actor:'丁',status:'done',procedure:'新成员按手册查工作',evidence:'按说明独立找到工作'};
  const canDispatch=async(v,role)=>(await plugin('check',{project_id,work_id:task.id,head:v.head,
    intent:'dispatch',role,action:'分工',deliverable:1})).allowed;
  const before=ctx.writes.length;
  await assert.rejects(record(start,build,test,accept),/派发|阶段/);
  await assert.rejects(record(start,test),/实现/);
  await assert.rejects(request(start),/实现|测试/);
  assert.equal(await canDispatch(start,'implement'),true);
  assert.equal(await canDispatch(start,'test'),false);
  assert.equal(ctx.writes.length,before);
  const assigned=await record(start,build);
  await assert.rejects(record(assigned,made,test),/阶段|派发/);
  await assert.rejects(record(assigned,{...made,artifact:''}),/成果/);
  const partial=await record(assigned,made);
  assert.deepEqual(partial.collaboration.missing_roles.toSorted(),['accept','test']);
  await cannotDeliver(ctx,partial);
  assert.equal(await canDispatch(partial,'test'),true);
  assert.equal(await canDispatch(partial,'accept'),false);
  await assert.rejects(request(partial),/测试/);
  await assert.rejects(record(partial,accept),/测试/);
  await assert.rejects(record(partial,{...test,dispatch:build.dispatch}),/派发/);
  const trial=await record(partial,test);
  const withdrawn=await record(trial,{role:'test',actor:'乙',status:'withdrawn',evidence:'试用环境不可用，换人'});
  await cannotDeliver(ctx,withdrawn);
  const backfill=await record(withdrawn,assign('丁','test','模拟派发丁'));
  await assert.rejects(record(backfill,{...checked,procedure:undefined}),/实测/);
  await assert.rejects(record(backfill,checked,accept),/阶段|派发/);
  const reported=await record(backfill,checked);
  assert.deepEqual(reported.collaboration.missing_roles,['accept']);
  assert.equal(await canDispatch(reported,'accept'),true);
  const reserved=await record(reported,accept);
  await assert.rejects(request(reserved),/派发/);
  const incomplete=await plugin('progress',progress(reserved,{deliverable:1,
    handoffs:[{role:'accept',actor:'丙',status:'dispatched',dispatch:'模拟派发丙'}]}));
  const missing=await request(incomplete);
  await assert.rejects(pass(missing,'丙'),/证据/);
  const review=await plugin('progress',progress(missing,{deliverable:1,evidence:['新成员按交接手册 v1 独立找到工作，见丁的回传']}));
  await assert.rejects(record(review,{role:'accept',actor:'丙',status:'done',evidence:'同意'}),/submit_review/);
  const pending=await request(review);
  await assert.rejects(pass(pending,'外部复核人'),/派发/);
  await assert.rejects(pass(pending,actor),/独立|派发/);
  const accepted=await pass(pending,'丙');
  assert.deepEqual(accepted.collaboration.missing_roles,[]);
  assert.equal(accepted.collaboration.handoffs.filter(h=>h.verification==='reported').length,3);
  assert.equal((await plugin('finish',{...at(accepted),result:'三方已交回'})).audit.delivered,true);
  console.log('通过 · 指定三方分工时，撤回与外部意见不能代替本人回传，补齐派发与回传后可交付');
});

await session('changed-after-acceptance',async ctx=>{
  const {call,plugin}=ctx;
  const {project_id}=work;
  const task=await call('create_todo',{project_id,title:'验收后继续修改'});
  const start=await plugin('begin',{project_id,work_id:task.id,...initial,stage:'implement',restatement,confirmation,
    require_collaboration:['test','accept']});
  const roles=[{role:'test',actor:'测试者'},{role:'accept',actor:'验收者'}];
  const move=(v,changes,handoffs)=>plugin('progress',progress(v,{deliverable:1,evidence:['核对交接入口'],changes,handoffs}));
  const original=['team/entry.js'];
  const [trial,review]=roles.map(r=>({...r,status:'assigned',scope:'验证交接入口',dispatch:'模拟派发 '+r.role}));
  const done={...roles[0],status:'done',procedure:'隔离账户查看任务',evidence:'独立核对交接入口'};
  const build=(v,changes,version)=>plugin('progress',progress(v,{deliverable:1,intent:'implement',
    changes,evidence:['主会话实现，交接入口 '+version]}));
  const sign=async(v,passed)=>{
    const request=await plugin('request_review',{...at(v),question:'对照原目标核查交接入口'});
    return plugin('submit_review',{...at(request),actor:review.actor,passed,
      findings:passed?'入口与手册一致':'手册漏写了入口'});
  };
  const built=await build(start,original,'v1');
  const assigned=await move(built,original,[trial]);
  const tested=await move(assigned,original,[done]);
  const ok=await sign(await move(tested,original,[review]),true);
  assert.equal(ok.can_finish,true);
  const changed=[...original,'team/help.md'];
  const revised=await build(ok,changed,'v2');
  assert.ok(revised.collaboration.handoffs.every(h=>h.recheck&&h.verification==='unverified'));
  await cannotDeliver(ctx,revised);
  await assert.rejects(move(revised,changed,[{...roles[0],status:'retained',evidence:'仅改了文档'}]),/沿用/);
  await assert.rejects(move(revised,changed,[review]),/测试/);
  const retry=await move(revised,changed,[trial]);
  const late=await build(retry,changed,'v3');
  await assert.rejects(move(late,changed,[done]),/重新分工/);
  const rechecked=await move(await move(late,changed,[trial]),changed,[done]);
  const rejected=await sign(await move(rechecked,changed,[review]),false);
  await cannotDeliver(ctx,rejected);
  const fixed=await build(rejected,changed,'v4');
  await assert.rejects(move(fixed,changed,[review]),/测试/);
  const passed=await move(await move(fixed,changed,[trial]),changed,[done]);
  const approved=await sign(await move(passed,changed,[review]),true);
  assert.equal(approved.can_finish,true);
  assert.equal(approved.acceptance_basis.state,'reviewed');
  console.log('通过 · 新成果使旧结论与在途回传失效，同路径返工后复测并重新签回');
});

// Seed a 2.1 run using the public host format. Do not ask the new begin()
// implementation to manufacture its own compatibility fixture.
await session('old-run',async({call,plugin})=>{
  const {project_id}=work;
  const task=await call('create_todo',{project_id,title:'旧交付',note:'旧任务原文'});
  const old={project_id,work_id:task.id};
  const origin={goal:'交付旧约定',why:'验证升级不改授权',authorization:'仅按旧约定提交资料',deliverables:['旧资料可查']};
  const plan={...old,...origin,version:'2.1.0',profile:'general',name:'通用',common:['先核对原文'],
    checks:['旧资料能否查到'],review_rule:'按需',acceptance:'旧资料可查',collaboration:'auto'};
  const event={actor,kind:'begin',summary:'已登记目标'};
  const run=await call('start_run',{project_id,todo_id:task.id,expected_todo:task,exclusive:true,
    origin:{...origin,data:{plan}},event:{...event,state:'running',details:{data:{...event,at:new Date().toISOString(),next:'提交资料'}}}});
  await call('set_todo_status',{id:task.id,status:'doing'});
  const v=await plugin('resume',old);
  assert.equal(v.run_id,run.run_id);
  assert.deepEqual(v.plan,plan);
  assert.equal(v.effective.authorization,origin.authorization);
  assert.ok(!v.agreement);
  await assert.rejects(plugin('progress',progress(v,{gate:{type:'authorize',source:'跳过核对',allow:'implement'}})),/原约定|阶段/);
  const done=await plugin('progress',progress(v,{deliverable:1,evidence:['已核对原文']}));
  const end=await plugin('finish',{...at(done),result:'旧资料已提交'});
  assert.equal(end.audit.delivered,true);
  assert.equal(end.plan.version,'2.1.0');
  assert.equal((await call('get_todo',{id:task.id})).note,'旧任务原文');
  console.log('通过 · 旧版执行保留原授权、规则和版本，接续不会重新要求审批');
});

await isolated(process.argv[2]).client('note-only',async(w,port)=>{
  const project_id=(await port.call('create_project',{name:'旧备注',color:'#155677'})).id;
  const task=await port.call('create_todo',{project_id,title:'接续旧备注',note:'保留这段文字'});
  const start={project_id,work_id:task.id,...initial};
  await assert.rejects(w.begin({...start,stage:'align'}),/独立执行|旧备注/);
  assert.equal((await port.call('get_todo',{id:task.id})).note,task.note);
  const v=await w.begin(start);
  assert.ok(!v.agreement);
  assert.equal((await w.resume({project_id,work_id:task.id})).original_note,task.note);
  console.log('通过 · 仅支持旧备注的连接不能静默降级阶段校验，原有备注流程仍可用');
});
