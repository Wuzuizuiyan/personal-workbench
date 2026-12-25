// node plugins/workflow/test/decision-actions.mjs <workbench executable> [--legacy]
// Synthetic conversation. End each MCP process before reconnecting by ID.
import assert from 'node:assert/strict';
import {isolatedSessions} from './run-client.mjs';

const session=isolatedSessions(process.argv[2]);
const legacy=process.argv.includes('--legacy');
const actor='协调会话';
const note='交接说明原文';
const taskTitle='验证两名成员同时认领';
const deliveries=['成员可认领任务','成员可读交接材料'];
const claim={question:'如何覆盖认领冲突',reply:'补进测试',rationale:'并发认领只应有一位负责人',
  followup:{kind:'task'},todo_title:taskTitle};
const stop={question:'还要继续实施吗',reply:'先停在讨论',rationale:'需要先厘清认领权限',
  followup:{kind:'current'},pause:true};
const detail={timing:'wrapup',deliverable:2,temporary:'先用文字提示，不阻塞试用',
  background:'交接页有两种提示方式',options:[{choice:'文字',effect:'可直接阅读'},{choice:'图标',effect:'节省空间'}],
  recommend:'文字',because:'成员第一次使用时更容易看懂'};
const work={};
let foreign,firstId,secondId,claimId;
const records=async call=>(await call('list_decisions',{project_id:work.project_id})).items;
const tasks=async call=>(await call('list_todos',{project_id:work.project_id,include_backlog:true})).items;
const calendar=new Intl.DateTimeFormat('sv-SE',{timeZone:'Asia/Shanghai',year:'numeric',month:'2-digit',day:'2-digit'});
const at=v=>({...work,head:v.head,actor});
const progress=(v,extra)=>({...at(v),summary:'核对交接',alignment:'确保成员能自主接手',next:'按用户授权继续',...extra});
const check=async(plugin,v,deliverable)=>plugin('check',{...work,head:v.head,intent:'write',action:'按本轮范围修改',deliverable});

await session('conversation',async({call,plugin,writes})=>{
  const project_id=(await call('create_project',{name:'团队交接',color:'#125465'})).id;
  const other=(await call('create_project',{name:'其他项目',color:'#655443'})).id;
  foreign=await call('create_todo',{project_id:other,title:taskTitle});
  const t=await call('create_todo',{project_id,title:'成员自主接手',note});
  Object.assign(work,{project_id,work_id:t.id});
  const v=await plugin('begin',{...work,actor,goal:t.title,why:'减少反复追问',acceptance:'独立成员能认领并试用',
    stage:'implement',restatement:{why:'减少反复追问',users:'新成员',outcome:'能认领任务',scope:'仅团队项目'},
    confirmation:'确认在团队项目试行',deliverables:deliveries,next:'核对本轮选择'});
  console.log('隔离样例',JSON.stringify({...work,run_id:v.run_id}));
  const page=await call('list_decisions',{project_id});
  assert.equal(page.followup_supported===true,!legacy,'请核对测试程序与 --legacy');
  const premise={question:'项目名称要改吗',reply:'沿用原名称',rationale:'无需改变交接材料'};
  if(legacy) {
    const n=writes.length;
    await assert.rejects(plugin('conclude',{...at(v),...premise}),/不支持|更新工作台/);
    await assert.rejects(plugin('ask',{...at(v),...detail,question:'如何显示'}),/不支持|更新工作台/);
    assert.equal(writes.length,n);
    assert.equal((await records(call)).length,0);
    assert.equal((await tasks(call)).length,1);
    console.log('通过 · 旧宿主不识别行动去向时，插件在新增问题或生成待办之前停止');
    return;
  }
  const plain=await plugin('conclude',{...at(v),...premise});
  assert.equal(plain.followup.kind,'record');
  assert.equal(plain.followup.state,'recorded');
  const same=await plugin('conclude',{...at(plain),...premise});
  assert.equal(same.decision_id,plain.decision_id);
  assert.equal(same.head,plain.head);
  const rule=await plugin('conclude',{...at(same),question:'较大需求怎样对齐',reply:'先复述再确认',
    rationale:'避免进入错误阶段',followup:{kind:'rule',rule_ref:'协作约定提案 3'}});
  assert.equal(rule.followup.state,'pending');
  assert.equal(rule.followup.rule_ref,'协作约定提案 3');
  assert.ok(!rule.followup.version);
  await assert.rejects(plugin('conclude',{...at(rule),...claim,todo_title:undefined,
    followup:{kind:'task',todo_id:foreign.id}}),/项目/);
  assert.equal((await records(call)).length,2);
  assert.equal((await tasks(call)).length,1);
  // The real host commits the decision and task. The client loses the reply
  // before either the decision or the newly created ID can be returned.
  await assert.rejects(plugin('conclude',{...at(rule),...claim},async(name,args)=>{
    const r=await call(name,args);
    if(name==='resolve_decision')throw Error('模拟派生回执丢失');
    return r;
  }),/模拟派生回执丢失/);
});

if(!legacy)await session('recover-action',async({call,plugin})=>{
  const recovered=await plugin('resume',work);
  const saved=recovered.decided.find(d=>d.title===claim.question);
  assert.ok(saved?.followup.todo_id);
  claimId=saved.followup.todo_id;
  assert.equal((await call('get_todo',{id:claimId})).start_date,null);
  const replay=await plugin('conclude',{...at(recovered),...claim});
  assert.equal(replay.followup.todo_id,claimId);
  assert.equal(replay.decision_id,saved.id);
  console.log('行动回执',JSON.stringify({decision_id:saved.id,todo_id:claimId}));
  await assert.rejects(plugin('conclude',{...at(replay),...claim,reply:'改成手工核对'}));
  await assert.rejects(plugin('conclude',{...at(replay),...claim,start_now:true}));
  assert.equal((await call('get_todo',{id:claimId})).start_date,null,'重放不能把未排期行动改为立即开工');
  assert.equal((await tasks(call)).length,2);
  const reuse={question:'何时开始并发测试',reply:'现在就做',rationale:'这是本轮试用条件',
    followup:{kind:'task',todo_id:claimId},start_now:true};
  await assert.rejects(plugin('conclude',{...at(replay),...claim,question:reuse.question}),/同名|todo_id/);
  const beforeStart=calendar.format(new Date());
  const started=await plugin('conclude',{...at(replay),...reuse});
  const t=await call('get_todo',{id:claimId});
  assert.equal(t.status,'doing');
  assert.ok([beforeStart,calendar.format(new Date())].includes(t.start_date),'开工按上海自然日计算');
  assert.equal(t.due_date,null);
  assert.equal(started.followup.todo_status,'doing');
  assert.equal((await tasks(call)).length,2);
  await call('set_todo_status',{id:claimId,status:'todo'});
  const reset=await plugin('resume',work);
  const repeated=await plugin('conclude',{...at(reset),...reuse});
  assert.equal(repeated.decision_id,started.decision_id);
  assert.equal(repeated.followup.todo_status,'todo');
  assert.equal((await call('get_todo',{id:claimId})).status,'todo','开工后人工退回待办，旧答复不能再次开工');
  const one=await plugin('ask',{...at(repeated),...detail,question:'交接入口怎么提示'});
  assert.equal(one.timing,'wrapup');
  assert.ok(!one.prompt);
  const two=await plugin('ask',{...at(one),...detail,question:'材料缺失怎么提示'});
  const review=await plugin('wrapup',work);
  assert.equal(review.items.length,2);
  assert.deepEqual(review.delivery_issues,['缺少逐项交付依据 · 第 1、2 项']);
  firstId=review.next.id;
  secondId=review.items.find(r=>r.id!==firstId).id;
  assert.deepEqual([firstId,secondId].sort(),[one.decision_id,two.decision_id].sort());
  for(const item of review.items){
    assert.equal(item.temporary,detail.temporary);
    for(const text of [detail.background,detail.because,...detail.options.map(o=>o.effect)])assert.ok(item.context.includes(text));
  }
  await plugin('answer',{...at(review),decision_id:firstId,reply:'保留文字提示',rationale:'第一次就能看懂',followup:{kind:'record'}});
  console.log('通过 · 回执丢失不多建单，上海当天授权开工，人工退回后旧回答不重开，收尾答完第一项');
});

if(!legacy)await session('finish-questions',async({call,plugin})=>{
  const closing=await plugin('wrapup',work);
  assert.deepEqual(closing.items.map(d=>d.id),[secondId]);
  assert.equal(closing.next.id,secondId);
  const hold={decision_id:secondId,reason:'还没有试用录像',owner:'试用负责人',trigger:'收到录像后'};
  await assert.rejects(plugin('hold',{...at(closing),...hold,trigger:''}),/再看|何时|触发/);
  const held=await plugin('hold',{...at(closing),...hold});
  assert.equal(held.next,null);
  assert.equal(held.held[0].hold.owner,hold.owner);
  assert.equal(held.held[0].status,'pending');
  const resumed=await plugin('hold',{...at(held),decision_id:secondId,resume:true});
  assert.equal(resumed.next.id,secondId);
  const kept=await plugin('hold',{...at(resumed),...hold});
  // Drop the connection between the saved answer and the execution receipt.
  await assert.rejects(plugin('conclude',{...at(kept),...stop},async(name,args)=>{
    if(name==='append_run'&&args.event.kind==='ruling')throw Error('模拟当前工作回执中断');
    return call(name,args);
  }),/模拟当前工作回执中断/);
});

if(!legacy)await session('discussion-only',async({call,plugin})=>{
  const v=await plugin('resume',work);
  assert.equal((await check(plugin,v,1)).allowed,false);
  const paused=await plugin('conclude',{...at(v),...stop});
  assert.equal(paused.discussion_only,true);
  assert.equal(paused.followup.todo_id,work.work_id);
  const board=await plugin('view',{project_id:work.project_id});
  assert.match(board,/只继续讨论|仅讨论|停在讨论/);
  assert.doesNotMatch(board,/当前阶段<\/dt><dd>已获实施授权|授权<\/span><span>已获实施授权/);
  assert.equal((await tasks(call)).length,2);
  await assert.rejects(plugin('progress',progress(paused,{paused:false})),/讨论|授权/);
  const read=await plugin('resume',{...work,include_history:true});
  assert.equal(read.history.filter(e=>e.discussion_only).length,1);
  assert.equal((await check(plugin,read,2)).allowed,false);
  assert.equal(read.closing.held[0].id,secondId);
  assert.equal((await call('get_todo',{id:work.work_id})).note,note);
  const restored=await plugin('progress',progress(read,{paused:false,resume_authorization:'明确恢复实施'}));
  assert.equal((await check(plugin,restored,1)).allowed,true);
  const pending=await plugin('ask',{...at(restored),...detail,timing:'blocking',temporary:undefined,deliverable:1,
    question:'是否允许跨项目认领',can_continue:false});
  const restricted=await plugin('resume',work);
  assert.equal((await check(plugin,restricted,1)).allowed,false);
  assert.equal((await check(plugin,restricted,2)).allowed,true);
  const before=await records(call);
  await assert.rejects(plugin('conclude',{...at(restricted),...claim,question:'需要开始额外验证吗',
    todo_title:'增加跨项目认领用例'}),/依赖|决定|阻塞/);
  assert.deepEqual(await records(call),before,'受阻的派生不应先新增未落定的问题');
  assert.equal((await tasks(call)).length,2);
  const allowed=await plugin('progress',progress(restricted,{deliverable:2,changes:['team/guide.md']}));
  await plugin('answer',{...at(allowed),decision_id:pending.decision_id,reply:'仅本项目',rationale:'便于核对责任',followup:{kind:'record'}});
  console.log('通过 · 答过的不再问，暂留可恢复，当前工作回执中断后不能擅自实施，关键问题只暂停相关交付');
});

if(!legacy)await session('history',async({call,plugin,writes})=>{
  const {project_id}=work;
  const create=(title,context)=>call('create_decision',{project_id,title,context});
  const a=await create('是否使用图标？','交接材料入口');
  const b=await create('是否使用 图标?','缺失材料提醒');
  const missing=await create('还缺什么');
  const dropped=await create('旧版需要兼容吗','无旧用户');
  await call('drop_decision',{id:dropped.id,reason:'已停用'});
  await call('create_decision',{project_id:foreign.project_id,title:a.title,context:'其他项目同名记录'});
  const before=await records(call),count=writes.length;
  const report=await plugin('decision_history',{project_id});
  assert.deepEqual(report.duplicates.map(d=>d.id).sort(),[a.id,b.id].sort());
  assert.deepEqual(report.active.map(d=>d.id).sort(),[a.id,b.id].sort());
  assert.deepEqual(report.missing.map(d=>d.id).sort(),[missing.id,secondId].sort());
  assert.deepEqual(report.dropped.map(d=>d.id),[dropped.id]);
  assert.ok(report.decided.find(d=>d.id===firstId));
  assert.ok(report.decided.find(d=>d.followup?.todo_id===claimId));
  assert.equal(writes.length,count);
  assert.deepEqual(await records(call),before);
  assert.equal((await plugin('wrapup',work)).items.length,0);
  console.log('通过 · 历史只读分组，不跨项目、不按相似题目合并，不把无关历史添加到当前收尾');
});

if(!legacy)await session('interrupted-start',async({call,plugin})=>{
  const {project_id}=work;
  const existing=await call('create_todo',{project_id,title:'核对现有交接用例'});
  const v=await plugin('resume',work);
  const start={question:'还需安排核对用例吗',reply:'现在开始',rationale:'交接依赖该用例',
    followup:{kind:'task',todo_id:existing.id},start_now:true};
  let changed=false;
  await assert.rejects(plugin('conclude',{...at(v),...start},async(name,args)=>{
    if(name==='set_todo_status'&&args.id===existing.id){
      await call('complete_todo',{id:existing.id});
      changed=true;
    }
    return call(name,args);
  }));
  assert.ok(changed);
  const task=await call('get_todo',{id:existing.id});
  assert.equal(task.status,'done','另一端已经完成的任务不能被迟到的开工指令重开');
  const latest=await plugin('resume',work);
  await assert.rejects(plugin('conclude',{...at(latest),...start}),/完成|状态/);
  assert.equal((await records(call)).filter(d=>d.title===start.question).length,1);
  assert.equal((await tasks(call)).length,3);
  console.log('通过 · 授权开工后另一端已经完成，迟到状态和重试都不能重开行动');
});

let external;
if(!legacy)await session('desktop-answer',async({call,plugin})=>{
  const original=await plugin('resume',work);
  const d=await call('create_decision',{project_id:work.project_id,title:'桌面临时调整',source_kind:'manual'});
  const resolution='先停在讨论，待试用者反馈。\n'+'交接材料需经试用者复核。'.repeat(210)+'原文结束。';
  external=await call('resolve_decision',{id:d.id,resolution,
    followup:{kind:'current',todo_id:work.work_id}});
  assert.equal(external.resolution,resolution);
  assert.ok(resolution.length>2400);
  const changed=await plugin('resume',work);
  assert.notEqual(changed.head,original.head);
  await assert.rejects(plugin('progress',progress(original,{deliverable:1,changes:['team/claim.js']})));
});

if(!legacy)await session('reconcile',async({plugin,call})=>{
  const v=await plugin('resume',work);
  assert.ok(v.decision_limits.some(d=>d.id===external.id));
  for(const intent of ['write','dispatch','deliver']){
    const check=await plugin('check',{...work,head:v.head,intent,deliverable:1,action:'继续原计划'});
    assert.equal(check.allowed,false,intent);
  }
  await assert.rejects(plugin('progress',progress(v,{deliverable:1,changes:['team/claim.js']})));
  await assert.rejects(plugin('finish',{...at(v),result:'忽略外部决定'}));
  const input={...at(v),decision_id:external.id,reply:external.resolution,pause:true};
  await assert.rejects(plugin('reconcile',{...input,reply:input.reply.slice(0,2400)}));
  await assert.rejects(plugin('reconcile',{...input,reply:input.reply.slice(0,-1)+'？'}));
  await plugin('reconcile',input);
  const paused=await plugin('resume',work);
  assert.equal(paused.discussion_only,true);
  const restored=await plugin('progress',progress(paused,{paused:false,resume_authorization:'已收齐反馈，继续实施'}));
  assert.equal((await check(plugin,restored,1)).allowed,true);
  const first=await plugin('progress',progress(restored,{deliverable:1,evidence:['已核对认领入口和反馈']}));
  await assert.rejects(plugin('finish',{...at(first),result:'尚未核对交接材料'}),/逐项/);
  const ready=await plugin('progress',progress(first,{deliverable:2,evidence:['交接材料可通过任务详情回查']}));
  const done=await plugin('finish',{...at(ready),result:'完成可交付部分，材料提示仍等录像'});
  assert.equal(done.audit.delivered,true);
  assert.equal((await call('get_todo',{id:work.work_id})).done,true);
  console.log('通过 · 桌面直接落定能拦住旧执行，超过 2400 字逐字核对后只讨论，重新获准再继续');
});

if(!legacy)await session('after-delivery',async({plugin,call})=>{
  const closing=await plugin('wrapup',work);
  assert.deepEqual(closing.held.map(d=>d.id),[secondId]);
  await plugin('hold',{...at(closing),decision_id:secondId,resume:true});
  const open=await plugin('wrapup',work);
  assert.equal(open.next.id,secondId);
  assert.equal((await call('get_todo',{id:work.work_id})).done,true);
  const d=(await records(call)).find(d=>d.id===secondId);
  assert.equal(d.status,'pending');
  await call('resolve_decision',{id:secondId,resolution:'材料到齐，沿用文字',followup:{kind:'record'}});
  const result=await plugin('wrapup',work);
  assert.deepEqual(result.items,[]);
  assert.deepEqual(result.held,[]);
  const runs=(await call('list_runs',{todo_id:work.work_id})).items;
  assert.equal(runs.length,1);
  assert.equal(runs[0].state,'completed');
  console.log('通过 · 交付后继续核对暂留项，既有执行保持已完成，答过的问题不再出现');
});

if(!legacy)await session('scope-correction',async({plugin,call})=>{
  const {project_id}=work;
  const t=await call('create_todo',{project_id,title:'试用成员认领体验'});
  const scope={project_id,work_id:t.id};
  await plugin('begin',{...scope,actor,goal:t.title,why:'测试试用流程',acceptance:'试用成员可以认领',
    stage:'implement',restatement:{why:'减少反复追问',users:'试用成员',outcome:'能认领任务',scope:'仅团队项目'},
    confirmation:'先在团队项目打通',deliverables:[deliveries[0]],next:'开始试用'});
  const d=await call('create_decision',{project_id,title:'试用对象是否调整'});
  const reply='试用改为管理员演示';
  await call('resolve_decision',{id:d.id,resolution:reply,followup:{kind:'current',todo_id:t.id}});
  const v=await plugin('resume',scope);
  const correction={...scope,actor,head:v.head,decision_id:d.id,reply,correction:'操作对象、验收标准需要重新确认'};
  await assert.rejects(plugin('reconcile',{...correction,pause:true}));
  await plugin('reconcile',correction);
  const changed=await plugin('resume',scope);
  assert.equal(changed.agreement.stage,'align');
  assert.ok(!changed.decision_limits.some(r=>r.id===d.id));
  const check=await plugin('check',{...scope,head:changed.head,intent:'write',deliverable:1,action:'继续原试用成员流程'});
  assert.equal(check.allowed,false);
  await assert.rejects(plugin('reconcile',{...correction,head:changed.head}));
  console.log('通过 · 桌面纠正试用对象后重新对齐需求，不能沿用旧授权或重复处理回执');
});

if(!legacy)await session('held-start-recovery',async({call,plugin})=>{
  const project_id=work.project_id;
  const work_id=(await call('create_todo',{project_id,title:'填写缺失数据并补测'})).id;
  const scope={project_id,work_id};
  const req=v=>({...scope,actor,head:v.head});
  const first=await plugin('begin',{...scope,actor,goal:'补充确认',why:'收到材料后立即行动',
    deliverables:deliveries,acceptance:'只生成一条行动',next:'待人补齐材料'});
  const q=await plugin('ask',{...req(first),...detail,question:'需要补做复现测试吗'});
  const held=await plugin('hold',{...req(q),decision_id:q.decision_id,
    owner:'试用者',reason:'还缺复现记录',trigger:'收到记录'});
  const resumed=await plugin('hold',{...req(held),decision_id:q.decision_id,resume:true});
  const reply={decision_id:q.decision_id,reply:'立即验证复现',rationale:'材料已齐',
    followup:{kind:'task'},todo_title:'验证复现录像',start_now:true};
  await assert.rejects(plugin('answer',{...req(resumed),...reply},async(name,params)=>{
    if(name==='set_todo_status')throw Error('模拟断电');
    return call(name,params);
  }),/模拟断电/);
  const saved=await plugin('resume',scope);
  assert.ok(saved.decided[0].followup_revision>1);
  const result=await plugin('answer',{...req(saved),...reply});
  const id=result.followup.todo_id;
  assert.equal((await call('get_todo',{id})).status,'doing');
  const list=(await tasks(call)).filter(t=>t.title===reply.todo_title);
  assert.equal(list.length,1);
  console.log('通过 · 暂留后恢复，开工意外中断，原行动只补缺失的一步');
});
