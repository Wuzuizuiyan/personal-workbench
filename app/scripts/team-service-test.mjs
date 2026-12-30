// node scripts/team-service-test.mjs [workbench-team-server.exe]
// Uses only a temporary team DB, three synthetic accounts and two loopback
// HTTP servers. No team changes are made through the personal workbench.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {startTeam,callbackURI} from './team-fixture.mjs';

const t=await startTeam(process.argv[2]);
const snapshot=t.snapshot;
const change=t.change;
const request=(session,body)=>t.request('/v1/change',{session,body:{request_id:randomUUID(),...body}});
const rawLogin=({code,verifier})=>t.request('/v1/login',{body:{code,verifier}});
const noEcho=(value,...privateFields)=>{
  const raw=JSON.stringify(value);
  for(const field of privateFields)assert.ok(field&&!raw.includes(field),'接口不得泄露授权信息');
};
function failure(result,status,context=''){
  const {body}=result;
  assert.ok([status].flat().includes(result.status),context+' 错误状态 '+result.status+' '+(body?.code||'')+'，预期 '+status);
  assert.ok(typeof body.code==='string'&&body.code&&typeof body.message==='string'&&body.message);
  noEcho(body,t.forum.client_secret);
}
const project={op:'project_create',title:'海岛试用',goal:'让新成员能跑通第一关',stage:'可玩原型',exit_criteria:'试玩者能独立抵达码头'};
const task=(project_id,title,props={})=>({op:'task_create',project_id,title,purpose:'确认新成员能自行接手',acceptance:'交接材料可供复查',...props});
const update=(row,patch)=>({op:'task_update',task_id:row.id,expected_version:row.version,...patch});
const assign=(row,assignee_id)=>({op:'assign',task_id:row.id,expected_version:row.version,assignee_id});
const claim=row=>({op:'claim',task_id:row.id,expected_version:row.version});
const read=async(session,id)=>{
  const row=(await snapshot(session)).tasks.find(t=>t.id===id);
  assert.ok(row,'任务应出现在队友的回读结果中');
  return row;
};
const byId=(rows,id)=>rows.find(r=>r.id===id);

try {
  const pub=await t.request('/v1/forum');
  assert.equal(pub.status,200);
  const info=pub.body;
  assert.equal(info.origin,t.forum.origin);
  assert.equal(info.client_id,t.forum.client_id);
  assert.equal(info.redirect_uri,callbackURI);
  assert.ok(info.team_name&&info.team_id);
  noEcho(info,t.forum.client_secret);
  failure(await t.request('/v1/snapshot'),401);
  failure(await request(null,project),401);
  // A wrong verifier is itself well formed, so the real token endpoint
  // must be reached and reject the non-matching S256 challenge.
  const pending=await t.issue('alice');
  const wrong=await t.issue('alice');
  const mismatch=await rawLogin({...pending,verifier:wrong.verifier});
  failure(mismatch,[401,422]);
  noEcho(mismatch,pending.code,wrong.verifier);
  assert.equal(t.forum.stats.token,1);
  assert.equal(t.forum.stats.userinfo,0);
  const first=await rawLogin(wrong);
  assert.equal(first.status,200);
  assert.equal(t.forum.stats.userinfo,1);
  const replay=await rawLogin(wrong);
  failure(replay,[401,422]);
  noEcho(replay,wrong.code,wrong.verifier,first.body.session_token);
  const [alice,bob,carol]=await t.members();
  const team=[alice,bob,carol];
  const ids=team.map(s=>s.member.id);
  assert.equal(new Set(ids).size,3);
  assert.equal(new Set(team.map(s=>s.session_token)).size,3);
  assert.equal(first.body.member.id,alice.member.id,'同一论坛成员重复登录必须稳定映射');
  assert.ok(first.body.session_token!==alice.session_token);
  for(const [i,s] of team.entries()){
    assert.equal(s.member.username,['alice','bob','carol'][i]);
    assert.equal(s.team_id,info.team_id);
    assert.ok(s.session_token);
    assert.equal(s.expires_at,'9999-12-31T00:00:00.000Z','成员登录不应再按小时过期');
    const n=t.forum.stats.status;
    const v=await snapshot(s);
    assert.ok(t.forum.stats.status>n,'每次读都须向论坛核实授权');
    assert.deepEqual(v.me,s.member);
    assert.deepEqual(v.members.map(m=>m.id).sort(),[...ids].sort());
    assert.deepEqual(v.projects,[]);
    assert.deepEqual(v.tasks,[]);
    noEcho(v,...team.flatMap(x=>[x.session_token,x.grant_id]),t.forum.client_secret);
  }
  const browser=await fetch(t.origin+'/v1/snapshot',{redirect:'error',signal:AbortSignal.timeout(5000),
    headers:{authorization:'Bearer '+alice.session_token,cookie:'view=fixture'}});
  assert.equal(browser.headers.get('cache-control'),'no-store');
  failure({status:browser.status,body:await browser.json()},422,'团队接口不接受浏览器 cookie');
  console.log('通过 · 回环授权和真实 PKCE 换码，错配与重放拒绝，三名成员独立登录');

  const create={...project,request_id:randomUUID()};
  const n=t.forum.stats.status;
  const [created,concurrent]=await Promise.all([change(alice,create),change(alice,create)]);
  assert.deepEqual(concurrent,created,'同一成员同一次创建的同时重试也应拿到同一回执');
  assert.ok(t.forum.stats.status>n,'每次写均须向论坛核实授权');
  assert.equal(created.version,1);
  const {project_id}=created;
  assert.deepEqual(await change(alice,create),created);
  failure(await request(alice,{...create,title:'同一请求另一个项目'}),409);
  const initial=await snapshot(carol);
  assert.equal(initial.projects.length,1);
  assert.equal(initial.projects[0].owner_id,alice.member.id);
  assert.equal(initial.events.length,1,'重放不应再次写入动态');
  const stage={op:'project_update',project_id,expected_version:1,stage:'公开试玩',
    exit_criteria:'收到三份有效反馈',reason:'已独立跑通首关并留存回放',request_id:randomUUID()};
  failure(await request(bob,{...stage,goal:'普通成员替换项目目标'}),403);
  failure(await request(alice,{...stage,reason:'  '}),422);
  assert.deepEqual((await snapshot(bob)).projects,initial.projects);
  const changed=await change(alice,stage);
  assert.equal(changed.version,2);
  failure(await request(carol,stage),[403,409]);
  failure(await request(alice,{...stage,request_id:randomUUID()}),409);
  await change(alice,{op:'project_update',project_id,expected_version:changed.version,title:'海岛试玩版本',reason:'统一名称'});
  const after=await snapshot(bob);
  const p=byId(after.projects,project_id);
  assert.equal(p.version,3);
  assert.equal(p.goal,project.goal);
  assert.equal(p.stage,stage.stage);
  assert.equal(p.stage_reason,stage.reason,'仅改标题不会抹掉阶段变化的依据');
  assert.equal(p.exit_criteria,stage.exit_criteria);
  assert.ok(after.events.some(e=>e.actor_id===alice.member.id&&e.via==='member'&&e.summary.includes(stage.reason)));
  assert.equal(after.events.length,3);
  console.log('通过 · 项目负责人、过期变更、重试冲突与阶段依据，改名不覆盖上次阶段原因');

  const action=await change(bob,task(project_id,'联系试用者'));
  const free=await read(carol,action.task_id);
  assert.equal(free.status,'todo');
  assert.equal(free.assignment,'unassigned');
  assert.equal(free.assignee_id,null);
  assert.equal(free.due_date,null);
  assert.ok(free.purpose&&free.acceptance);
  failure(await request(bob,assign(free,randomUUID())),[404,422],'不存在的成员不能成为负责人');
  assert.deepEqual(await read(alice,free.id),free);
  const attempts=[bob,carol].map(session=>({session,body:{...claim(free),request_id:randomUUID()}}));
  const claims=await Promise.all(attempts.map(a=>request(a.session,a.body)));
  assert.deepEqual(claims.map(c=>c.status).sort(),[200,409]);
  const win=claims.findIndex(c=>c.status===200);
  const winner=attempts[win],loser=attempts[1-win];
  const claimed=await read(loser.session,free.id);
  assert.equal(claimed.version,free.version+1);
  assert.equal(claimed.assignment,'claimed');
  assert.equal(claimed.assignee_id,winner.session.member.id);
  failure(await request(loser.session,claim(claimed)),409);
  const reassigned=await change(alice,assign(claimed,loser.session.member.id));
  const assigned=await read(winner.session,free.id);
  assert.equal(assigned.assignment,'assigned');
  assert.equal(assigned.assignee_id,loser.session.member.id);
  failure(await request(winner.session,update(claimed,{progress:'旧设备迟到的进展'})),409);
  failure(await request(winner.session,assign(claimed,winner.session.member.id)),409);
  assert.deepEqual(await change(winner.session,winner.body),claims[win].body,'历史回执不能覆盖当前分配');
  assert.deepEqual(await read(alice,free.id),assigned);
  assert.equal(assigned.version,reassigned.version);
  await change(bob,assign(assigned,null));
  const returned=await read(carol,free.id);
  assert.equal(returned.assignment,'unassigned');
  assert.equal(returned.assignee_id,null);
  console.log('通过 · 并发认领只有一个负责人，区分认领、指派和解除，迟到写入与回执均不覆盖改派');

  const source=await change(carol,task(project_id,'准备回放',{assignee_id:alice.member.id,due_date:'2030-05-10'}));
  const prereq=await read(alice,source.task_id);
  assert.equal(prereq.assignment,'assigned');
  assert.equal(prereq.due_date,'2030-05-10');
  const next=await change(alice,task(project_id,'根据回放复核',{depends_on:[prereq.id]}));
  const waiting=await read(bob,next.task_id);
  assert.deepEqual(waiting.depends_on,[prereq.id]);
  assert.equal(waiting.blocked_reason,'','依赖不能凭空写成人工阻塞');
  await change(bob,claim(waiting));
  let review=await read(carol,waiting.id);
  for(const status of ['doing','done'])
    failure(await request(bob,update(review,{status,result:'缺材料时不能提前完成'})),[409,422]);
  failure(await request(alice,update(prereq,{depends_on:[prereq.id]})),[409,422]);
  failure(await request(alice,update(prereq,{depends_on:[review.id]})),[409,422]);
  const other=await change(alice,{...project,title:'独立测试场景'});
  const foreign=await change(alice,task(other.project_id,prereq.title));
  failure(await request(bob,update(review,{depends_on:[foreign.task_id]})),[409,422]);
  const unassigned=await read(alice,foreign.task_id);
  await change(alice,update(unassigned,{status:'done',result:'独立场景已核实'}));
  const doneFree=await read(bob,foreign.task_id);
  assert.equal(doneFree.assignee_id,null);
  failure(await request(bob,claim(doneFree)),409,'未指派的已完成任务也不能认领');
  assert.deepEqual(await read(alice,review.id),review);
  await change(bob,update(review,{blocked_reason:'还缺一位试用者',help_needed:'请提供候选名单'}));
  await change(alice,update(prereq,{status:'done',result:'已上传首关回放',due_date:null}));
  assert.equal((await read(bob,prereq.id)).due_date,null);
  review=await read(carol,review.id);
  assert.equal(review.status,'todo');
  assert.equal(review.blocked_reason,'还缺一位试用者');
  assert.equal(review.help_needed,'请提供候选名单');
  await change(bob,update(review,{blocked_reason:'',help_needed:'',status:'doing',progress:'复核首关'}));
  review=await read(alice,review.id);
  assert.equal(review.status,'doing');
  assert.equal(review.progress,'复核首关');
  assert.equal(review.blocked_reason,'');
  await change(bob,update(review,{status:'done',result:'回放符合交接要求'}));
  const finished=await read(carol,review.id);
  assert.equal(finished.status,'done');
  assert.equal(finished.result,'回放符合交接要求');
  failure(await request(carol,claim(finished)),409);
  await change(bob,update(finished,{status:'todo'}));
  const reopened=await read(carol,review.id);
  assert.equal(reopened.status,'todo');
  assert.equal(reopened.version,finished.version+1);
  const feed=await snapshot(carol);
  for(const e of feed.events){
    assert.equal(e.via,'member');
    assert.equal(e.actor_name,byId(feed.members,e.actor_id)?.name);
    assert.ok(e.kind&&e.summary&&Number.isFinite(Date.parse(e.at)));
  }
  console.log('通过 · 前置未完成时可认领，禁止开工与完成；循环、跨项目、人工阻塞、完成与重开均按原任务回读');

  const before=await snapshot(alice);
  const failed=update(reopened,{progress:'此变更不可写入'});
  const secondDevice=await t.login('bob');
  const status=t.forum.pauseStatus(secondDevice);
  const delayed=request(secondDevice,failed);
  try{
    await status.reached;
    await t.logout(secondDevice);
  }finally{status.release();}
  failure(await delayed,401,'论坛核验期间已退出，迟到的核验不能提交写入');
  assert.deepEqual((await snapshot(bob)).tasks,before.tasks);
  t.offline(true);
  failure(await t.request('/v1/snapshot',{session:bob}),503);
  failure(await request(bob,failed),503);
  assert.deepEqual(await t.logout(first.body),{ok:true},'论坛故障也能本地退出');
  t.offline(false);
  failure(await t.request('/v1/snapshot',{session:first.body}),401);
  failure(await request(first.body,failed),401);
  assert.deepEqual((await snapshot(bob)).tasks,before.tasks);
  const remaining=await t.login('alice');
  assert.ok(t.revoke(alice));
  failure(await t.request('/v1/snapshot',{session:alice}),401);
  failure(await request(alice,create),401,'重试也要先检查撤权');
  failure(await request(alice,failed),401);
  assert.deepEqual((await snapshot(remaining)).tasks,before.tasks,'撤回单次论坛授权不影响同账号的其他授权');
  const fresh=await t.login('alice');
  assert.equal(fresh.member.id,alice.member.id);
  assert.deepEqual((await snapshot(fresh)).events,before.events);
  assert.deepEqual((await snapshot(carol)).tasks,before.tasks);
  await t.logout(carol);
  failure(await t.request('/v1/snapshot',{session:carol}),401);
  failure(await request(carol,failed),401);
  console.log('通过 · 论坛故障时拒绝读写，退出不依赖论坛，撤权后重放也拒绝，重新授权映射原成员');

  await t.stopServer();
  await assert.rejects(t.request('/v1/forum'),/fetch failed|ECONNREFUSED/);
  await t.startServer();
  const relogged=await t.login('alice');
  assert.equal(relogged.team_id,info.team_id);
  assert.equal(relogged.member.id,alice.member.id);
  assert.deepEqual(await change(relogged,create),created);
  const persisted=await snapshot(relogged);
  assert.deepEqual(persisted.projects,before.projects);
  assert.deepEqual(persisted.tasks,before.tasks);
  assert.deepEqual(persisted.events,before.events);
  failure(await t.request('/v1/snapshot',{session:carol}),401);
  console.log('通过 · 重启后团队、成员、版本、动态与成功回执稳定，退出账号保持失效');
  console.log('隔离样例',JSON.stringify({team_id:info.team_id,project_id,task_id:free.id,forum:t.forum.stats}));
}finally{await t.close();}

const restricted=await startTeam(process.argv[2],{allowedSubs:['test-alice']});
try{
  const alice=await restricted.login('alice');
  const {code,verifier}=await restricted.issue('bob');
  const denied=await restricted.request('/v1/login',{body:{code,verifier}});
  failure(denied,403);
  noEcho(denied,code,verifier,restricted.forum.client_secret);
  assert.deepEqual((await restricted.snapshot(alice)).members,[alice.member]);
  console.log('通过 · 开启可选论坛成员范围后，被拒用户不会进入成员目录');
}finally{await restricted.close();}
