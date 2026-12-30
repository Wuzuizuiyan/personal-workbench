// node scripts/team-overview-service-test.mjs <V5 server> [V3 or V4 server]
// Set WORKBENCH_DESKTOP_TEST_BIN to the Rust library test executable to include the bridge.
// The temporary server and OAuth accounts are loopback-only. Use the API even during migration.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {readFileSync,writeFileSync} from 'node:fs';
import {basename,dirname,join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {startTeam} from './team-fixture.mjs';
import {desktop} from './team-desktop-fixture.mjs';

const [, ,v5,oldServer]=process.argv;
assert.ok(v5,'请指定 V5 团队服务测试程序');
const project={op:'project_create',title:'冬季试玩',goal:'试玩包可独立启动',stage:'原型',exit_criteria:'提交试玩包'};
const task={op:'task_create',title:'提交配置',purpose:'支持联调',acceptance:'可以载入',due_date:'2027-01-13'};
const empty={planned_start:null,planned_end:null,milestone_id:null};
const row=(list,id)=>{
  const rows=list.filter(x=>x.id===id);
  assert.equal(rows.length,1,'找不到记录或记录重复');
  return rows[0];
};
function matches(record,fields){
  for(const [k,v] of Object.entries(fields))assert.deepEqual(record[k],v,k);
}
const t=await startTeam(oldServer||v5);
const request=(session,body)=>t.request(typeof session==='string'?'/v1/agent/change':'/v1/change',
  {session,body:{request_id:randomUUID(),...body}});
async function reject(session,body,status){
  const res=await request(session,body);
  assert.equal(res.status,status,body.op+' '+res.status+' '+(res.body.code||''));
  assert.ok(res.body.code&&res.body.message);
}
async function upgrade(){
  const root=resolve(t.sandbox);
  assert.equal(dirname(root),resolve(tmpdir()));
  assert.match(basename(root),/^wb-team-fixture-[\w-]+$/);
  const binary=readFileSync(v5);
  for(const name of ['WORKBENCH_TEAM_DB','WORKBENCH_TEAM_BIND','WORKBENCH_FORUM_ORIGIN'])
    assert.ok(binary.includes(name),'只支持隔离团队服务');
  await t.stopServer();
  writeFileSync(join(root,'team-server'+(process.platform==='win32'?'.exe':'')),binary,{mode:0o700});
  await t.startServer();
}

try{
  const [a,b,c]=await t.members();
  const oldProject={...project,request_id:randomUUID()};
  const receipt=await t.change(a,oldProject);
  const {project_id}=receipt;
  const {task_id}=await t.change(a,{...task,project_id,assignee_id:a.member.id});
  const grant=await t.request('/v1/delegate',{session:a,body:{project_id,label:'只核对进度',scopes:['read','progress']}});
  assert.equal(grant.status,200);
  const agent=grant.body.agent_token;
  assert.ok(agent);
  const old=await t.snapshot(b);
  if(oldServer){
    assert.ok(!('boards' in old),'升级起点须为 V3 或 V4');
    assert.equal('phases' in old,'planned_start' in old.tasks[0]);
    await upgrade();
  }
  assert.deepEqual(await t.change(a,oldProject),receipt);
  const initial=await t.snapshot(b);
  const current=row(initial.projects,project_id);
  matches(current,old.projects[0]);
  matches(row(initial.tasks,task_id),{...old.tasks[0],...empty});
  assert.equal(initial.phases.length,1);
  assert.deepEqual(initial.milestones,[]);
  assert.deepEqual(initial.boards,[]);
  assert.deepEqual(initial.events,old.events);
  const previous=current.current_phase_id;
  matches(row(initial.phases,previous),{project_id,title:project.stage,goal:project.goal,exit_criteria:project.exit_criteria,
    start_date:null,end_date:null,due_date:null,version:1,updated_at:current.updated_at});
  console.log(oldServer?`通过 · ${'phases' in old?'V4':'V3'} → V5 旧项目、原截止、旧回执、空排期、会话与历史`:'跳过升级 · 未指定旧服务');
  const other=(await t.change(a,{...project,title:'另一项目'})).project_id;
  const otherPhase=row((await t.snapshot(c)).projects,other).current_phase_id;
  assert.ok(otherPhase&&otherPhase!==previous);

  const phase={op:'phase_create',project_id,title:'联调阶段',goal:'公开联调',exit_criteria:'完成首轮反馈',
    start_date:'2027-01-11',end_date:'2027-01-15',due_date:'2027-01-14'};
  await reject(b,phase,403);
  await reject(a,{...phase,end_date:'2027-01-10'},422);
  await reject(a,{...phase,due_date:'2027-02-29'},422);
  const {phase_id}=await t.change(a,phase);
  assert.equal(row((await t.snapshot(b)).projects,project_id).current_phase_id,previous);
  const edit={op:'phase_update',phase_id,expected_version:1,reason:'另定收尾时间',end_date:null};
  await reject(a,{...edit,reason:' '},422);
  await reject(c,edit,403);
  await t.change(a,edit);
  await reject(a,edit,409);
  const activate={op:'phase_activate',phase_id,expected_version:2,reason:'原型检查完成',project_version:1};
  await reject(a,{...activate,expected_version:1},409);
  await reject(a,{...activate,project_version:2},409);
  await reject(b,activate,403);
  const activated=await t.change(a,activate);
  matches(activated,{project_version:2,version:3,phase_id,project_id});
  const active=await t.snapshot(b);
  matches(row(active.projects,project_id),{current_phase_id:phase_id,stage:phase.title,exit_criteria:phase.exit_criteria,
    stage_reason:activate.reason,version:2});
  matches(row(active.phases,phase_id),{version:3,end_date:null,due_date:phase.due_date});
  assert.deepEqual(row(active.phases,previous),row(initial.phases,previous));
  const legacy={op:'project_update',project_id,expected_version:2,stage:'试玩制作',exit_criteria:'反馈已整理',reason:'旧端调整名称'};
  await t.change(a,legacy);
  matches(row((await t.snapshot(c)).phases,phase_id),{version:4,title:legacy.stage,exit_criteria:legacy.exit_criteria,
    goal:phase.goal,start_date:phase.start_date});
  await t.change(a,{...edit,expected_version:4,end_date:phase.end_date,title:'试玩制作与联调'});
  matches(row((await t.snapshot(c)).projects,project_id),{version:4,stage:'试玩制作与联调',goal:project.goal});
  console.log('通过 · 新旧项目阶段、负责人权限、双版本切换、旧端同步与原阶段保留');

  const milestone={op:'milestone_create',project_id,phase_id,title:'交付试玩包',acceptance:'能够启动',
    owner_id:b.member.id,target_date:'2027-01-15',request_id:randomUUID()};
  await reject(c,milestone,403);
  await reject(a,{...milestone,owner_id:randomUUID()},422);
  await reject(a,{...milestone,phase_id:otherPhase},422);
  const [m,replay]=await Promise.all([t.change(a,milestone),t.change(a,milestone)]);
  assert.deepEqual(m,replay);
  const {milestone_id}=m;
  assert.equal((await t.snapshot(c)).milestones.length,1);
  const adjust={op:'milestone_update',milestone_id,expected_version:1,phase_id:null,target_date:null};
  await reject(b,adjust,403);
  await t.change(a,adjust);
  matches(row((await t.snapshot(b)).milestones,milestone_id),{phase_id:null,target_date:null,owner_id:b.member.id,done_at:null});
  await reject(a,adjust,409);
  await t.change(a,{...adjust,expected_version:2,phase_id,target_date:milestone.target_date});
  const finish={op:'milestone_finish',milestone_id,expected_version:3,result:'包体已可启动'};
  await reject(b,finish,403);
  await reject(a,{...finish,result:'  '},422);
  await t.change(a,finish);
  const done=await t.snapshot(b);
  const delivered=row(done.milestones,milestone_id);
  assert.ok(Date.parse(delivered.done_at)>0);
  assert.equal(delivered.result,finish.result);
  assert.equal(row(done.tasks,task_id).status,'todo');
  await reject(a,{...adjust,expected_version:4},409);
  const reopen={op:'milestone_reopen',milestone_id,expected_version:4,reason:'补核对反馈环节'};
  await reject(b,reopen,403);
  await reject(a,{...reopen,reason:''},422);
  await t.change(a,reopen);
  const opened=await t.snapshot(c);
  matches(row(opened.milestones,milestone_id),{done_at:null,result:'',version:5});
  for(const e of [finish,reopen,activate])
    assert.ok(opened.events.some(x=>x.kind===e.op&&x.summary.includes(e.reason||e.result)));
  console.log('通过 · 里程碑引用、相同请求并发、达成与重开、依据保留、普通成员和责任人修改受限');

  const update={op:'task_update',expected_version:1,task_id,planned_start:'2027-01-11',milestone_id};
  await reject(b,{...task,project_id:other,milestone_id},422);
  for(const planned_start of ['2027-02-29','2027-1-1','0000-01-01',true,{}])
    await reject(a,{...update,planned_start},422);
  await t.change(a,update);
  matches(row((await t.snapshot(c)).tasks,task_id),{planned_end:null,planned_start:update.planned_start,milestone_id});
  const plan={op:'task_update',task_id,expected_version:2,planned_end:'2027-01-15'};
  await reject(c,{...plan,planned_end:'2027-01-10'},422);
  const race=[plan,{...plan,planned_end:'2027-01-16'}];
  const responses=await Promise.all([request(b,race[0]),request(c,race[1])]);
  assert.deepEqual(responses.map(r=>r.status).sort(),[200,409]);
  const won=race[responses.findIndex(r=>r.status===200)];
  const schedule={planned_start:update.planned_start,planned_end:won.planned_end,due_date:task.due_date,milestone_id};
  matches(row((await t.snapshot(b)).tasks,task_id),{...schedule,version:3});
  await t.change(a,{op:'task_update',task_id,expected_version:3,progress:'旧端只改进展'});
  matches(row((await t.snapshot(c)).tasks,task_id),{...schedule,version:4,progress:'旧端只改进展'});
  const spare=await t.change(b,{...task,project_id,planned_end:'2028-02-29',milestone_id,due_date:null});
  matches(row((await t.snapshot(a)).tasks,spare.task_id),{planned_start:null,planned_end:'2028-02-29',due_date:null,milestone_id});
  await t.change(b,{op:'task_update',task_id:spare.task_id,expected_version:1,planned_end:null,milestone_id:null});
  matches(row((await t.snapshot(a)).tasks,spare.task_id),{...empty,due_date:null});
  console.log('通过 · 三成员读取、并发改期一成一冲突、保留约定、闰日、单端、清空和旧端改进展');

  await t.change(a,{op:'board_create',project_id,name:'联调'});
  const prior=row((await t.snapshot(a)).projects,project_id);
  const dateReason='尚待协调内部排期';
  await t.change(a,{op:'phase_update',phase_id,expected_version:5,due_date:'2027-01-18',reason:dateReason});
  const rescheduled=await t.snapshot(b);
  assert.ok(rescheduled.events.some(e=>e.kind==='phase_update'&&e.summary.includes(dateReason)));
  const restricted=await t.request('/v1/agent/snapshot',{session:agent});
  assert.equal(restricted.status,200);
  matches(row(rescheduled.projects,project_id),{stage_reason:prior.stage_reason});
  const fresh=await t.request('/v1/delegate',{session:a,body:{project_id,label:'重新授权',scopes:['read','progress']}});
  assert.equal(fresh.status,200);
  const renewed=await t.request('/v1/agent/snapshot',{session:fresh.body.agent_token});
  assert.equal(renewed.status,200);
  for(const view of [restricted.body,renewed.body]){
    assert.deepEqual(view.projects.map(x=>x.id),[project_id]);
    assert.ok(!('stage_reason' in view.projects[0]));
    assert.deepEqual(view.decision_actions,[]);
    assert.ok(!view.events.some(x=>/^(phase_|milestone_|board_|project_update$|decision_apply$)/.test(x.kind)));
    for(const reason of [dateReason,prior.stage_reason,reopen.reason])
      assert.ok(!JSON.stringify(view).includes(reason),'普通读取不能返回管理依据');
    assert.equal(row(view.tasks,task_id).due_date,task.due_date);
  }
  for(const k of ['phases','milestones','boards','tasks']){
    assert.deepEqual(renewed.body[k],rescheduled[k].filter(x=>x.project_id===project_id));
    if(!oldServer)assert.deepEqual(restricted.body[k],renewed.body[k]);
  }
  assert.equal(renewed.body.projects[0].current_phase_id,prior.current_phase_id);
  if(oldServer){
    for(const k of ['phases','milestones','boards'])assert.ok(!(k in restricted.body));
    assert.ok(!('current_phase_id' in restricted.body.projects[0]));
    for(const item of restricted.body.tasks)
      for(const k of ['planned_start','planned_end','milestone_id','board_id'])assert.ok(!(k in item));
  }else{
    assert.equal(restricted.body.projects[0].current_phase_id,prior.current_phase_id);
  }
  await reject(agent,phase,403);
  await reject(agent,milestone,403);
  await reject(agent,{...plan,expected_version:4,progress:'顺带调整'},403);
  const saved=await t.snapshot(b);
  await t.stopServer();
  await t.startServer();
  assert.deepEqual(await t.snapshot(b),saved);
  assert.deepEqual(await t.change(a,milestone),m);
  const reopenedAgent=await t.request('/v1/agent/snapshot',{session:agent});
  assert.equal(reopenedAgent.status,200);
  assert.deepEqual(reopenedAgent.body.tasks,restricted.body.tasks);
  assert.equal('boards' in reopenedAgent.body,!oldServer);
  console.log('通过 · V5 新委托可读排期，普通读取不含管理依据，服务重启快照及回执一致');
  if(oldServer)console.log('通过 · 旧委托在升级、另行授权及重启后仍不可读排期和板块');

  if(process.env.WORKBENCH_DESKTOP_TEST_BIN)await bridge(project_id,task_id,milestone_id,schedule);
  else console.log('跳过 Rust 桌面桥接 · 未指定工作台测试程序');
}finally{await t.close();}

async function bridge(project_id,task_id,milestone_id,schedule){
  const clients=[];
  async function connect(name){
    const client=await desktop(t,name);
    clients.push(client);
    const {epoch}=await client.login();
    return {
      read:()=>client.call({action:'snapshot',epoch}),
      change:change=>client.call({action:'change',epoch,change:{request_id:randomUUID(),...change}})
    };
  }
  try{
    const owner=await connect('alice'),mate=await connect('bob');
    matches(row((await mate.read()).tasks,task_id),schedule);
    const phase={op:'phase_create',project_id,title:'收集反馈',goal:'归类意见',exit_criteria:'列出待确认项'};
    await assert.rejects(mate.change(phase),e=>e.code==='forbidden');
    assert.ok((await mate.read()).projects.length,'项目拒绝编辑后仍可查看全景');
    const {phase_id}=await owner.change(phase);
    await owner.change({op:'phase_update',phase_id,expected_version:1,start_date:'2027-01-18',reason:'周一开始'});
    await owner.change({op:'phase_activate',phase_id,expected_version:2,project_version:row((await owner.read()).projects,project_id).version,reason:'开始记录'});
    const {milestone_id:next}=await owner.change({op:'milestone_create',project_id,phase_id,title:'提交意见',
      owner_id:(await mate.read()).me.id,acceptance:'反馈可复核',target_date:null});
    await owner.change({op:'milestone_update',milestone_id:next,expected_version:1,target_date:'2027-01-22'});
    await owner.change({op:'milestone_finish',milestone_id:next,expected_version:2,result:'已分类'});
    await owner.change({op:'milestone_reopen',milestone_id:next,expected_version:3,reason:'补充意见'});
    const update={op:'task_update',task_id,expected_version:4,planned_end:'2027-01-17',milestone_id};
    const status=t.forum.stats.status;
    for(const bad of [{private_note:'私稿'},{planned_start:{note:'私稿'}},{milestone_id:['私稿']}]){
      await assert.rejects(mate.change({...update,...bad}));
      assert.equal(t.forum.stats.status,status,'私人字段和错误类型必须在发送前拒绝');
    }
    await mate.change(update);
    const after=await owner.read();
    assert.equal(row(after.projects,project_id).current_phase_id,phase_id);
    matches(row(after.milestones,next),{phase_id,done_at:null,version:4,target_date:'2027-01-22'});
    matches(row(after.tasks,task_id),{...schedule,planned_end:update.planned_end,version:5});
    console.log('通过 · Rust 双桌面桥接可写全部阶段与里程碑操作，禁写后仍可读，私人字段本地拒绝');
  }finally{await Promise.all(clients.map(client=>client.close()));}
}
