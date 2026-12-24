// node plugins/workflow/test/agreement.mjs <workbench executable>
// All approvals and handoff references below are synthetic test data.
import assert from 'node:assert/strict';
import {isolatedSessions} from './run-client.mjs';
import {flows} from './isolated.mjs';

const session=isolatedSessions(process.argv[2]);
const actor='协调会话';
const restatement={
  why:'成员完成手头工作后需要知道下一件事',
  users:'项目成员从当前目标找到可认领的工作',
  outcome:'成员无需再次询问负责人就能决定下一步',
  scope:'先对齐需求，确认理解后只制订计划，实施另行授权',
};
const begin={actor,stage:'align',plan_required:true,require_collaboration:['test'],goal:'成员可自主接手工作',
  why:restatement.why,acceptance:restatement.outcome,allowed_paths:['team'],
  basis:['先对齐'],next:'向用户复述理解'};
const confirmation='理解没问题，现在制定计划';
const plan='列出可认领任务，提供依赖依据，再以新成员身份试用';
const approval='计划通过，先等我通知';
const authorization='现在按已审计划实施，允许分工';
const assignment={actor:'试用员',role:'test',scope:'用新成员身份验证可认领任务',status:'assigned'};
const dispatch='隔离演练的派发回执 D1';
const evidence='隔离演练的回传 R1，成员找到了可认领任务';
const result='成员可自行找到下一件事';
let work;

// An invalid operation must fail before the first MCP write, including an
// orphan decision or a partial delivery. A refused check is read-only too.
function scenario({plugin,writes}) {
  const read=()=>plugin('resume',work);
  const at=v=>({...work,actor,head:v.head});
  const move=(v,summary,extra={})=>({...at(v),summary,alignment:'核对成员能否自主选择工作',
    next:'核对最新授权',deliverable:1,...extra});
  const advance=(v,summary,gate)=>plugin('progress',move(v,summary,{gate}));
  async function rejected(action,input,reason) {
    const count=writes.length;
    await assert.rejects(plugin(action,input),reason);
    assert.equal(writes.length,count,action+' 被拒绝后不应留下写入');
  }
  async function check(v,intent,action,expected,extra={}) {
    const count=writes.length;
    const answer=await plugin('check',{...work,head:v.head,intent,action,deliverable:1,...extra});
    assert.equal(answer.allowed,expected,action+' · '+JSON.stringify(answer.reasons));
    assert.equal(answer.reasons.length===0,expected);
    assert.equal(answer.agreement.stage,v.agreement.stage);
    assert.equal(writes.length,count);
  }
  return {read,at,move,advance,rejected,check};
}

await session('alignment',async ctx=>{
  const {call,plugin}=ctx;
  const {at,move,advance,rejected,check}=scenario(ctx);
  const project_id=(await call('create_project',{name:'自主接手演练',color:'#28585c'})).id;
  const task=await call('create_todo',{project_id,title:'对齐自主接手需求',note:'原任务说明'});
  work={project_id,work_id:task.id};
  const catalog=await plugin('catalog',{project_id});
  const v=await plugin('begin',{...work,...begin});
  assert.equal(v.plan.version,flows.version);
  assert.equal(v.plan.version,catalog.version);
  assert.equal(v.plan.profile,catalog.preference.default_profile);
  assert.equal(v.agreement.stage,'align');
  assert.deepEqual(v.collaboration.required_roles,['test']);
  assert.equal(v.can_finish,false);
  await rejected('begin',{...work,...begin},/已有|接续/);
  await check(v,'question','是否还要加一个项目图标',false,{can_continue:true});
  await check(v,'question','是否面向所有成员',true,{can_continue:false});
  await check(v,'question','要改动另一个项目吗',false,{can_continue:false,on_topic:false});
  await check(v,'explore','顺便构思其他工作台',false);
  await check(v,'explore','按用户要求讨论相关用例',true,{requested:true});
  await check(v,'restate','向用户复述当前理解',true);
  await check(v,'plan','直接提交实施计划',false);
  await check(v,'dispatch','派发实现',false);
  await rejected('progress',move(v,'跳过复述',{gate:{type:'confirm',source:confirmation,allow:'plan'}}),/阶段|复述/);
  await rejected('progress',move(v,'漏掉允许范围',{gate:{type:'restate',...restatement,scope:''}}),/范围/);
  const stated=await advance(v,'已复述，等待确认',{type:'restate',...restatement});
  assert.equal(stated.agreement.stage,'confirm');
  await check(stated,'question','总结已说清，末尾再追加问题',false,{can_continue:false});
  await rejected('progress',move(stated,'确认同时开始实施',{gate:{type:'confirm',source:confirmation,allow:'plan'},
    changes:['team/index.js']}),/单独|同时/);
  await rejected('progress',move(stated,'错把确认需求当成实施授权',{
    gate:{type:'confirm',source:confirmation,allow:'implement'}}),/先审|计划/);
  await rejected('request_review',{...at(stated),question:'请代用户确认需求'},/阶段|确认|授权/);
  const planning=await advance(stated,'只允许制定计划',{type:'confirm',source:confirmation,allow:'plan'});
  assert.equal(planning.agreement.stage,'plan');
  await check(planning,'plan','准备认领计划',true);
  await check(planning,'implement','提前开发认领功能',false);
  const submitted=await advance(planning,'送用户审阅',{type:'submit_plan',plan});
  assert.equal(submitted.agreement.stage,'review');
  await rejected('progress',move(planning,'迟到的重复提交',{gate:{type:'submit_plan',plan}}),/变化|重新/);
  console.log('通过 · 对齐后先复述，确认只允许计划，偏题和可省略的追问被拦截');
});

// This process receives only the two IDs. The previous view, head and approval
// state are deliberately not passed in.
await session('plan-review',async ctx=>{
  const {call,plugin}=ctx;
  const {read,at,move,advance,rejected,check}=scenario(ctx);
  const v=await read();
  const a=v.agreement;
  assert.equal(a.stage,'review');
  assert.deepEqual(a.restatement,restatement);
  assert.equal(a.confirmation,confirmation);
  assert.equal(a.plan,plan);
  assert.ok(!a.plan_approval);
  assert.equal(v.last_operation.summary,'送用户审阅');
  const run=await call('read_run',{run_id:v.run_id,after:0});
  assert.equal(run.current.authorization,a.label);
  assert.equal(run.current.next,v.current.next);
  assert.equal(v.can_finish,false);
  await check(v,'write','写入实现',false);
  await check(v,'dispatch','派发测试',false);
  await check(v,'deliver','标为已交付',false);
  await rejected('progress',move(v,'已实现',{changes:['team/index.js']}),/待审|授权/);
  await rejected('progress',move(v,'已分工',{handoffs:[assignment]}),/待审|授权/);
  await rejected('progress',move(v,'自行确认计划',{gate:{type:'approve_plan',allow:'implement'}}),/依据/);
  await rejected('finish',{...at(v),result},/待审|授权|交付/);
  assert.equal((await read()).head,v.head);
  assert.equal((await call('list_todos',{project_id:work.project_id,include_backlog:true})).items.length,1);
  assert.equal((await call('list_runs',{todo_id:work.work_id})).items.length,1);
  const approved=await advance(v,'审批通过，未授权开工',{type:'approve_plan',source:approval});
  assert.equal(approved.agreement.stage,'approved');
  await check(approved,'implement','批准后立即开工',false);
  const started=await advance(approved,'收到单独授权',{type:'authorize',source:authorization,allow:'implement'});
  assert.equal(started.agreement.stage,'implement');
  assert.equal(started.agreement.plan_approval,approval);
  assert.equal(started.agreement.authorization_source,authorization);
  await check(started,'deliver','尚未分工就声称已独立测试',false);
  await check(started,'implement','缺少版本依据',false,{head:undefined});
  await check(started,'implement','继续使用过期状态',false,{head:v.head});
  await check(started,'implement','实现认领入口',true);
  await check(started,'dispatch','没有成果不能委托测试',false,{role:'test'});
  await check(started,'write','修改范围外的项目',false,{changes:['team-old/index.js']});
  await check(started,'write','未约定的交付',false,{deliverable:2});
  await rejected('progress',move(started,'越界变更',{changes:['team-old/index.js']}),/范围|越界/);
  await rejected('progress',move(started,'提前登记测试职责',{handoffs:[assignment]}),/实现/);
  const built=await plugin('progress',move(started,'主会话实现完成，单独委托实测',{
    intent:'implement',changes:['team/index.js'],evidence:['试用版 1，入口 team/index.js']}));
  await check(built,'dispatch','委托独立测试',true,{role:'test'});
  const assigned=await plugin('progress',move(built,'仅登记测试职责',{handoffs:[assignment]}));
  assert.equal(assigned.collaboration.handoffs[0].verification,'unverified');
  await check(assigned,'deliver','把登记分工当成已测试',false);
  await rejected('finish',{...at(assigned),result},/核实|分工|回传/);
  const returned={actor:assignment.actor,role:'test',status:'done',evidence};
  await rejected('progress',move(assigned,'没有派发依据的回传',{handoffs:[returned]}),/派发/);
  const dispatched=await plugin('progress',move(assigned,'登记派发依据',{handoffs:[
    {actor:assignment.actor,role:'test',status:'dispatched',dispatch}]}));
  assert.equal(dispatched.collaboration.handoffs[0].verification,'unverified');
  await rejected('finish',{...at(dispatched),result},/核实|分工|回传/);
  const view=await plugin('view',{project_id:work.project_id});
  for(const text of ['未核实',assignment.actor,dispatch,flows.version])assert.ok(view.includes(text),text);
  console.log('通过 · 重连后计划仍待审，审批和实施授权分开，分工与派发均不能冒充回传');
});

await session('delivery',async ctx=>{
  const {call,plugin}=ctx;
  const {read,at,move,check}=scenario(ctx);
  const v=await read();
  assert.equal(v.agreement.stage,'implement');
  assert.equal(v.agreement.authorization_source,authorization);
  assert.equal(v.collaboration.handoffs[0].dispatch,dispatch);
  const done=await plugin('progress',move(v,'核对试用结果',{changes:['team/index.js'],evidence:[evidence],
    handoffs:[{actor:assignment.actor,role:'test',status:'done',procedure:'试用版 1，新成员认领工作',evidence}]}));
  const entry=done.collaboration.handoffs[0];
  assert.equal(entry.verification,'reported');
  assert.equal(entry.dispatch,dispatch);
  assert.equal(entry.evidence,evidence);
  const view=await plugin('view',{project_id:work.project_id});
  for(const text of [entry.actor,dispatch,evidence])assert.ok(view.includes(text),text);
  await check(done,'deliver','提交可认领任务的验证结果',true);
  const end=await plugin('finish',{...at(done),result});
  assert.equal(end.audit.delivered,true);
  assert.deepEqual(end.audit.collaboration.handoffs,[entry]);
  const again=await plugin('finish',{...at(end),result});
  assert.equal(again.revision,end.revision);
  const report=await call('read_report',end.report);
  assert.equal(report.layer_b.filter(s=>s.content.includes(end.run_id)).length,1);
  const saved=await call('get_todo',{id:work.work_id});
  assert.equal(saved.done,true);
  assert.equal(saved.note,'原任务说明');
  console.log('通过 · 回传与派发依据跨进程可查，完成原待办，重试未多写执行或日报');
});
