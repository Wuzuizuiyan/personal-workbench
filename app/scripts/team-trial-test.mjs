// A single isolated team project with three synthetic identities.
// Requires the ignored Rust test bridge and isolated development binaries.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {relay} from './team-desktop-fixture.mjs';
import {browserForTeam,teamPage} from './team-page-fixture.mjs';
import {enablePersonal,personalFixture} from './team-personal-fixture.mjs';
import {withMcp} from './desktop-fixture.mjs';
import {delegated,item,makerPersonal,observe,one,record,trialBuild,workspaces} from './team-trial-fixture.mjs';
import {ownerWorkflow} from './team-trial-owner.mjs';

const t=await startTeam();
const active=new Set();
let browser,routed;
const text=async el=>(await el.innerText()).trim();
const single=async el=>{await el.first().waitFor();assert.equal(await el.count(),1);return el.first();};
const see=(words,...items)=>{for(const part of items)assert.ok(words.includes(part),'页面缺少 '+part);};
const privateId=randomUUID().slice(0,8);
const secret=['私人约定-'+privateId,'私稿-'+privateId,'我的设备检查-'+privateId];
function separate(data){
  const raw=JSON.stringify(data);
  for(const phrase of secret)assert.ok(!raw.includes(phrase),'私人内容进入其他人的工作区');
}
const doneTask=(state,task)=>item(state.tasks,task.id);
const current=state=>one(state.projects,'本次试用只能有一个团队项目');

async function member(name,extra={},server=t){
  const u=await teamPage(browser,server,name,extra);
  active.add(u);
  const personal=await enablePersonal(u);
  const session=await u.login();
  const dialog=u.el('.team-dialog');
  const close=async()=>{
    if(await dialog.count())await dialog.locator('[data-team=close]').first().click();
    await dialog.waitFor({state:'detached'});
  };
  const detail=async id=>{
    await close();
    await u.click('tab','all');
    await u.click('task',id);
    return text(dialog);
  };
  const edit=async(id,fields,action='edit-task')=>{
    await detail(id);
    await u.click(action,id);
    await u.fill(fields);
    await u.submit();
    return item((await u.state()).tasks,id);
  };
  const quit=async()=>{
    if(!active.has(u))return;
    active.delete(u);
    await u.close();
    assert.deepEqual(u.errors,[]);
  };
  return {...u,...personal,session,dialog,dismiss:close,detail,edit,quit};
}

async function createTask(a,title,purpose,acceptance,assignee_id='',depends){
  await a.click('new-task');
  await a.fill({title,purpose,acceptance,assignee_id});
  if(depends)await a.dialog.locator('[name=depends_on][value="'+depends+'"]').check();
  await a.submit();
  await a.page.waitForFunction(title=>TeamDesk.data.tasks.some(r=>r.title===title),title);
  return one((await a.state()).tasks.filter(r=>r.title===title));
}

// Select from what the incoming member can see. No owner-side task IDs are
// supplied to this lookup. The caller compares with the ledger afterwards.
async function discover(u,key){
  const el=await single(u.el('[data-group="'+key+'"] [data-team-task]'));
  return {id:await el.getAttribute('data-team-task'),words:await text(el)};
}
async function postDecision(a,build,reply){
  await a.detail(build.id);
  await a.click('materials',build.id);
  await a.click('new-material');
  await a.fill({kind:'decision',title:reply.scope,
    body:reply.reason+' 因此不等待旧账号，改用全新的空白便笺板。'});
  await a.submit();
  return one((await a.state()).materials.filter(m=>m.kind==='decision'&&m.task_id===build.id));
}

async function applyDecision(a,decision,project,build,trial){
  await a.click('materials');
  await a.click('material',decision.id);
  see(await text(a.dialog),'本版尚无关联更新记录','发布决定不会自动修改');
  await a.click('apply-decision',decision.id);
  const targets=[
    ['[name=include_stage]','exit_criteria',project.exit_criteria,''],
    ['[name=include_task][value="'+build.id+'"]','acceptance_'+build.id,build.acceptance,' 交一份离线入口、摘要和工作流。'],
    ['[name=include_task][value="'+trial.id+'"]','acceptance_'+trial.id,trial.acceptance,' 回报实际版本、画面及摘要。']
  ];
  for(const [selector,name,before,addition] of targets){
    const box=a.dialog.locator(selector);
    assert.equal(await box.isChecked(),false);
    await box.check();
    const field=a.dialog.locator('[name="'+name+'"]');
    assert.equal(await field.inputValue(),before);
    await a.dialog.locator('article').filter({has:a.el(selector)}).locator('[data-adopt]').click();
    assert.equal(await field.inputValue(),decision.title);
    if(addition){
      await field.press('Control+End');
      await a.page.keyboard.insertText(addition);
      assert.equal(await field.inputValue(),decision.title+addition);
    }
  }
  await a.dialog.locator('[type=submit]').click();
  const preview=await text(a.dialog);
  see(preview,'确认公开更新',project.exit_criteria,build.acceptance,trial.acceptance);
  for(const [,,,addition] of targets)see(preview,decision.title+addition);
  assert.equal((await a.state()).decision_actions.length,0);
  await a.submit();
  const data=await a.state();
  const action=one(data.decision_actions);
  assert.equal(action.actor_id,a.session.member_id);
  assert.equal(action.via,'member');
  assert.equal(action.material_id,decision.id);
  assert.equal(action.material_version,1);
  assert.equal(action.stage.before,project.exit_criteria);
  assert.equal(action.stage.after,current(data).exit_criteria);
  for(const old of [build,trial]){
    const row=one(action.tasks.filter(t=>t.task_id===old.id));
    assert.equal(row.before,old.acceptance);
    assert.equal(row.after,item(data.tasks,old.id).acceptance);
    assert.equal(row.from_version,old.version);
    assert.equal(row.to_version,old.version+1);
  }
  record('甲预览并确认',{action:action.id,decision:decision.id,version:action.material_version,
    project:action.stage,targets:action.tasks,actor:action.actor_id});
  return action;
}

async function fromTaskToDecision(u,task,action,decision){
  const detail=await u.detail(task.id);
  see(detail,task.acceptance,'影响这项工作的决定');
  const selector='[data-team=decision-record][data-id="'+action.id+'"]';
  await u.dialog.locator(selector).click();
  const display=await text(u.dialog);
  const entry=one(action.tasks.filter(t=>t.task_id===task.id));
  see(display,entry.before,entry.after,'测试甲 本人');
  await u.click('decision-source',action.id);
  see(await text(u.dialog),decision.title,decision.body,'核对落实前后');
  assert.equal(await u.dialog.locator('[data-team=apply-decision]').count(),0);
  await u.dismiss();
}

async function grantMaker(b){
  await b.dismiss();
  await b.click('delegations');
  await b.click('new-delegation');
  await b.fill({label:'只交试用包和说明'});
  for(const scope of ['files','materials','progress'])await b.dialog.locator('[name=scopes][value='+scope+']').check();
  assert.ok(!(await b.dialog.locator('[name=scopes][value=complete]').isChecked()));
  await b.dialog.locator('[type=submit]').click();
  const input=b.dialog.locator('input[readonly]').nth(1);
  await input.waitFor();
  const grant=one((await b.state()).delegations.filter(g=>!g.revoked));
  assert.deepEqual(JSON.parse(await input.inputValue()),['--team-mcp',grant.id]);
  assert.deepEqual([...grant.scopes].sort(),['files','materials','progress','read']);
  await b.dismiss();
  return grant;
}

async function givePackage(b,grant,sample){
  const helper=delegated(b.client,grant,secret);
  const snapshot=await helper.snapshot();
  const me=snapshot.me;
  assert.equal(snapshot.grant.id,grant.id);
  assert.equal(me.id,b.session.member_id);
  const project=current(snapshot);
  const task=one(snapshot.tasks.filter(r=>r.assignee_id===me.id&&r.status==='doing'));
  const decision=one(snapshot.materials.filter(m=>m.task_id===task.id&&m.kind==='decision'));
  const trial=one(snapshot.tasks.filter(r=>r.depends_on.includes(task.id)));
  assert.ok(trial.acceptance.includes(decision.title));
  assert.ok(task.acceptance.includes(decision.title));
  await helper.change({op:'project_update',project_id:project.id,expected_version:project.version,
    goal:'无权代甲改变范围',reason:'验证授权边界'},true);
  const status={op:'task_update',task_id:task.id,expected_version:task.version};
  await helper.change({...status,status:'done'},true);
  const publish=(kind,title,values)=>helper.change({op:'material_create',project_id:project.id,task_id:task.id,
    kind,title,...values});
  const file=await publish('attachment','首次启动试用包 '+sample.version,{filename:sample.filename,
    content_base64:sample.bytes.toString('base64'),body:'离线样本。核对摘要和来源后再打开。'});
  const title='新设备首次进入检查';
  const flow=await publish('workflow',title,{scenario:trial.purpose,inputs:'本轮决定、已校验的试用包',
    outputs:'实际版本、入口文字、点击后画面、是否要求登录及摘要',
    body:'在全新离线浏览器打开样本。记下首屏文字，点击唯一入口，对照验收条件，记录进入的页面。'});
  const guide=await publish('handoff','从这里开始',{body:decision.title+' 先核对“'+sample.filename+'”及其 SHA-256 '+sample.sha256+
    '。采用“'+title+'”。只在核实来源后打开。无需复测旧数据恢复。'});
  const result=await publish('result','已交付 '+sample.version,{body:'本任务附件 '+file.material_id+'，工作流 '+flow.material_id+
    '，依据甲的团队决定 '+decision.id+'。'});
  await helper.change({...status,progress:'首次进入样本和核对步骤已备齐',result:'已交付 '+sample.version+'；从本任务的资料与交接取件。'});
  const delivered=await helper.snapshot();
  const latest=item(delivered.tasks,task.id);
  assert.equal(latest.status,'doing');
  assert.equal(latest.result_via,'ai');
  assert.equal(current(delivered).goal,project.goal);
  for(const ref of [file,flow,guide,result]){
    const material=item(delivered.materials,ref.material_id);
    assert.equal(material.actor_id,me.id);
    assert.equal(material.via,'ai');
  }
  await b.click('delegations');
  await b.click('revoke-delegation',grant.id);
  await b.page.waitForFunction(id=>TeamDesk.data.delegations.some(g=>g.id===id&&g.revoked),grant.id);
  await b.dismiss();
  await helper.change({...status,expected_version:latest.version,progress:'已撤权，不能写入'},true);
  record('乙的实际工具调用',{scopes:grant.scopes,calls:helper.calls,version:latest.version,
    stays:latest.status,attachment:file.material_id,workflow:flow.material_id,handoff:guide.material_id,result:result.material_id});
}

async function receive(c,sample,destination){
  const mine=await discover(c,'mine');
  const data=await c.state();
  separate(data);
  const task=item(data.tasks,mine.id);
  assert.equal(task.assignment,'claimed');
  assert.equal(task.assignee_id,data.me.id);
  assert.ok(!data.delegations.length);
  const from=item(data.tasks,one(task.depends_on));
  assert.equal(from.status,'done');
  assert.equal(from.completed_via,'member');
  assert.equal(from.progress_via,'ai');
  const detail=await c.detail(task.id);
  see(detail,task.acceptance,from.title);
  await c.click('materials',task.id);
  const contents=await text(c.dialog);
  const sources=data.materials.filter(m=>m.task_id===from.id);
  const find=kind=>one(sources.filter(m=>m.kind===kind),'前置工作缺少唯一的 '+kind);
  const decision=find('decision'),guide=find('handoff'),file=find('attachment'),flow=find('workflow'),result=find('result');
  see(contents,'来自前置工作',guide.title,flow.title,file.title,decision.title,result.title);
  assert.equal(sources.length,5);
  assert.equal(flow.scenario,task.purpose);
  await c.click('material',guide.id);
  const guideText=await text(c.dialog);
  see(guideText,flow.title,file.filename,file.sha256,'委托的 AI',decision.title);
  await c.click('materials',task.id);
  await c.click('material',file.id);
  see(await text(c.dialog),file.sha256);
  await c.click('download-attachment',file.id);
  await c.dialog.locator('.tm-file [role=status]').waitFor();
  await c.click('materials',task.id);
  await c.click('material',flow.id);
  see(await text(c.dialog),flow.inputs,flow.body,flow.outputs);
  await c.click('use-workflow',flow.id);
  assert.equal(await c.dialog.locator('[name=task_id]').inputValue(),task.id);
  await c.submit();
  const use=one((await c.state()).uses);
  assert.equal(use.material_version,flow.version);
  assert.equal(use.task_id,task.id);
  assert.equal(use.actor_id,data.me.id);
  assert.equal(use.via,'member');
  assert.ok(!use.outcome);
  assert.equal(doneTask(await c.state(),task).status,'todo');
  await c.click('start',task.id);
  await c.el('[data-group=doing] [data-team-task="'+task.id+'"]').waitFor();
  const observation=await observe(browser,join(t.sandbox,destination),sample,file);
  assert.ok(result.title.includes(observation.version));
  assert.ok(task.acceptance.includes(observation.after));
  record('丙凭前置资料接手',{mine,prerequisite:from.id,sourceTitles:sources.map(m=>m.title),
    workflow:flow.id,selected:use.material_version,use:use.id,steps:flow.body,observation});
  const message=observation.version+'，首屏“'+observation.before+'”，点“'+observation.action+'”后进入“'+observation.after+
    '”。过程中未出现登录表单，外部请求 '+observation.external+'。SHA-256 '+observation.sha256;
  await c.detail(task.id);
  await c.click('materials',task.id);
  await c.click('workflow-outcome',use.id);
  await c.fill({outcome:message});
  routed.wire.drop=true;
  await c.submit();
  const sent=routed.wire.writes.at(-1);
  assert.equal(routed.wire.dropped,1);
  assert.equal(sent.status,200);
  assert.equal(sent.body.use_id,use.id);
  await c.act('retry',sent.body.request_id).waitFor();
  const saved=item((await c.state()).uses,use.id);
  assert.equal(saved.outcome,message);
  await c.click('retry',sent.body.request_id);
  await c.act('retry',sent.body.request_id).waitFor({state:'detached'});
  await c.el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
  assert.deepEqual(routed.wire.writes.at(-1),sent);
  assert.equal(routed.wire.writes.filter(w=>w.body.request_id===sent.body.request_id).length,2);
  assert.deepEqual((await c.state()).uses,[saved]);
  const completed=await c.edit(task.id,{status:'done',result:message},'progress');
  assert.equal(completed.completed_by,data.me.id);
  assert.equal(completed.completed_via,'member');
  assert.equal(completed.result,message);
  assert.equal(completed.result_via,'member');
  record('丙核对并重试',{request:sent.body.request_id,attempts:2,uses:(await c.state()).uses.length,
    via:saved.outcome_via,task:completed.id,version:completed.version,status:completed.status});
  return {completed,use:saved,decision,observation};
}

async function run(ws,owner,invoke){
  const local=makerPersonal(ws,invoke);
  const personal=await local.call('create_todo',{title:secret[0],start_date:local.today});
  const makerId=local.device;
  const a=await member('alice');
  const b=await member('bob',local);
  const c=await member('carol',personalFixture('',true));
  const aid=a.session.member_id,bid=b.session.member_id,cid=c.session.member_id;
  assert.equal(new Set([aid,bid,cid]).size,3);
  assert.equal(new Set([a,b,c].map(u=>u.session.team_id)).size,1);
  await a.click('new-project');
  await a.fill({title:'小版本试用',goal:'新成员能独立完成第一次使用，进入自己的空白便笺板。',
    stage:'小范围试用',exit_criteria:'首次启动后进入空白便笺板，重启能恢复旧账号数据。'});
  await a.submit();
  const project=current(await a.state());
  assert.equal(project.owner_id,aid);
  const build=await createTask(a,'制作试用包','让接手者能从新设备试用','提供首次启动与旧账号重启恢复两个样本。',bid);
  const trial=await createTask(a,'试用首次进入','在新设备上核对首次体验','首次启动后再重启，核对旧账号数据恢复。','',build.id);
  assert.equal(build.assignment,'assigned');
  assert.equal(trial.assignment,'unassigned');
  await c.reload();
  const wait=await discover(c,'later');
  assert.equal(wait.id,trial.id);
  see(wait.words,'等 '+build.title,'预先认领');
  record('甲分工后丙看到',{team:a.session.team_id,project:project.id,owner:aid,maker:bid,recipient:cid,
    objective:await text(c.el('.team-objective')),upstream:build.id,downstream:wait});

  await b.go('pano');
  const route=await single(b.el('#work-focus .ft-list [data-pt=open]'));
  const makerRow=await text(route);
  see(makerRow,project.title,build.title);
  see(await text(b.el('#work-focus')),secret[0]);
  assert.equal(await route.getAttribute('data-team-id'),build.id);
  await route.click();
  see(await text(b.el('[data-pt-info]')),build.acceptance);
  await b.el('.pt-dialog [name=note]').fill(secret[1]);
  await b.el('.pt-dialog [name=date]').fill(local.today);
  for(const task of [secret[2],'整理交接']){
    await b.el('[data-pt-add]').click();
    await b.el('.pt-step input[type=text]').last().fill(task);
  }
  await b.el('.pt-step input[type=checkbox]').first().check();
  await b.submit();
  const privateRead=async u=>item((await u.client.call({action:'personal',epoch:u.session.epoch})).rows.map(r=>({...r,id:r.task_id})),build.id);
  const plan=(await privateRead(b)).private;
  assert.equal(plan.note,secret[1]);
  assert.deepEqual(plan.steps.map(x=>x.done),[true,false]);
  await route.click();
  await b.el('[data-pt-go]').click();
  await b.dialog.waitFor();
  await b.click('progress',build.id);
  await b.fill({status:'doing',progress:'首次启动样本可制作。',blocked_reason:'旧账号恢复缺少可用样本。等待会推迟首次启动试用。',
    help_needed:'这次是否只验证首次启动？'});
  await b.submit();
  await a.reload();
  const problem=await text(a.el('.team-shortcut'));
  const blocked=doneTask(await a.state(),build);
  see(problem,blocked.help_needed,blocked.blocked_reason);
  separate(await a.state());
  record('乙从个人页发起范围核对',{makerRow,ordinaryTask:personal.id,privateSteps:plan.steps.length,
    dateIsLocal:plan.date===local.today&&blocked.due_date===null,visibleToOwner:problem,version:blocked.version});

  const reply=await owner.decide(project,blocked,trial,'只验证首次启动。新成员无需登录，点击一次进入“我的第一块空白便笺板”。');
  const publicDecision=await postDecision(a,blocked,reply);
  assert.equal(publicDecision.author_id,aid);
  await b.reload();await c.reload();
  const pre=await c.state();
  const oldWork=doneTask(await b.state(),build);
  const oldTrial=doneTask(pre,trial);
  const oldStage=current(pre);
  record('只发布决定后的读回',{decision:publicDecision.id,project:oldStage.exit_criteria,
    maker:oldWork.acceptance,recipient:oldTrial.acceptance,projectV:oldStage.version,makerV:oldWork.version,recipientV:oldTrial.version});
  assert.equal(oldWork.acceptance,build.acceptance);
  assert.equal(oldTrial.acceptance,trial.acceptance);
  assert.equal(oldStage.exit_criteria,project.exit_criteria);
  assert.equal(item(pre.materials,publicDecision.id).title,reply.scope);
  assert.equal(pre.decision_actions.length,0);
  const action=await applyDecision(a,publicDecision,project,blocked,trial);
  const updated=doneTask(await a.state(),build),revised=doneTask(await a.state(),trial);
  const adjusted=current(await a.state());
  await owner.bind(adjusted,updated,revised,publicDecision,action);
  await c.reload();await b.reload();
  await fromTaskToDecision(c,revised,action,publicDecision);
  await fromTaskToDecision(b,updated,action,publicDecision);
  await b.go('pano');
  await b.open(build.id).click();
  see(await text(b.el('[data-pt-info]')),updated.acceptance);
  await b.el('[data-pt-go]').click();
  await b.dialog.waitFor();
  await b.click('progress',build.id);
  await b.fill({blocked_reason:'',help_needed:'',progress:'按新范围只交首次启动样本。'});
  await b.submit();
  assert.equal((await b.state()).delegations.length,0);
  record('实际交付条件',{teamDecision:publicDecision.id,stage:adjusted.exit_criteria,
    maker:updated.acceptance,recipient:revised.acceptance,workVersion:updated.version,trialVersion:revised.version});
  const sample=trialBuild();
  const grant=await grantMaker(b);
  await givePackage(b,grant,sample);
  await b.go('pano');
  await b.page.evaluate(()=>TeamPersonal.verify());
  const check=await single(b.el('#work-focus [data-pt=mark]'));
  assert.equal(await check.getAttribute('data-team-id'),build.id);
  await check.click();
  await b.page.waitForFunction(()=>!!document.querySelector('#work-focus [data-pt=mark][aria-pressed=true]'));
  assert.equal((await local.call('get_todo',{id:personal.id})).status,'todo');
  await c.reload();
  const ready=await discover(c,'ready');
  assert.equal(ready.id,trial.id);
  const beforeClaim=await c.state();
  const delivered=doneTask(beforeClaim,build);
  assert.equal(delivered.status,'done');
  assert.equal(delivered.completed_by,bid);
  assert.equal(delivered.completed_via,'member');
  assert.equal(delivered.result_via,'ai');
  assert.equal(doneTask(beforeClaim,trial).status,'todo');
  assert.equal(doneTask(beforeClaim,trial).assignment,'unassigned');
  separate(beforeClaim);
  await c.click('claim',ready.id);
  await c.el('[data-group=mine] [data-team-task]').waitFor();
  const claimed=doneTask(await c.state(),trial);
  assert.equal(claimed.assignee_id,cid);
  assert.equal(claimed.assignment,'claimed');
  await c.go('pano');
  const claimedPersonal=await text(await single(c.el('#work-focus .ft-list [data-pt=open]')));
  see(claimedPersonal,trial.title);
  record('乙本人完成后丙主动认领',{version:delivered.version,source:delivered.completed_via,completion:delivered.done_at,
    ready,claimedPersonal,assignee:claimed.assignee_id,assignment:claimed.assignment,trialV:claimed.version});
  await c.quit();
  await b.quit();
  const destination='丙收到的样本.html';
  const fresh=await member('carol',{...personalFixture('',true),files:{save_attachment:destination}},routed);
  assert.equal(fresh.session.member_id,cid);
  assert.notEqual(fresh.session.epoch,c.session.epoch);
  const {completed,use,decision,observation}=await receive(fresh,sample,destination);
  assert.equal(decision.id,publicDecision.id);
  assert.equal(completed.id,trial.id);
  await a.reload();
  const verified=await a.state();
  separate(verified);
  assert.equal(item(verified.uses,use.id).outcome,completed.result);
  const inspected=await a.detail(completed.id);
  see(inspected,observation.after,observation.version,observation.sha256,'测试丙 本人');
  await a.click('materials',trial.id);
  const adoption=await text(a.dialog.locator('.tm-use'));
  see(adoption,observation.version,observation.sha256,'测试丙 本人');
  await a.dismiss();
  await a.el('.team-more summary').click();
  await a.click('edit-project');
  await a.fill({stage:'首次启动已核对',reason:'丙按流程 '+use.id+' 进入“'+observation.after+'”，已核对 '+observation.version+'。'});
  await a.submit();
  const final=current(await a.state());
  await a.click('goal');
  const objective=await text(a.dialog);
  see(objective,final.stage,final.stage_reason,'已完成 2 / 2');
  await a.dismiss();
  record('甲回到项目验收',{objective,adoption,finalVersion:final.version});
  await owner.closeout(completed,use,final);
  await a.quit();
  await fresh.quit();
  await t.stopServer();
  await t.startServer();
  const returned=await member('bob',local);
  assert.equal(local.device,makerId);
  assert.equal(returned.session.member_id,bid);
  const again=await privateRead(returned);
  assert.deepEqual(again.private,plan);
  const other=await member('carol',personalFixture('',true));
  assert.equal(other.session.member_id,cid);
  assert.equal((await other.client.call({action:'personal',epoch:other.session.epoch})).rows.some(r=>r.task_id===build.id),false);
  const latest=await other.state();
  separate(latest);
  assert.deepEqual(current(latest),final);
  assert.deepEqual(doneTask(latest,trial),completed);
  assert.deepEqual(doneTask(latest,build),delivered);
  assert.deepEqual(item(latest.materials,publicDecision.id),decision);
  assert.deepEqual(item(latest.decision_actions,action.id),action);
  await fromTaskToDecision(other,completed,action,publicDecision);
  assert.deepEqual(item(latest.uses,use.id),use);
  assert.equal((await local.call('get_todo',{id:personal.id})).status,'todo');
  record('重启服务和客户端后',{project:final.id,claimedBy:completed.assignee_id,decision:decision.id,
    claimedStatus:completed.status,creatorStatus:delivered.status,privateSteps:again.private.steps.length,personalStillOpen:true});
}

try{
  const {exe,ws,owner}=workspaces(t);
  browser=await browserForTeam();
  routed=await relay(t);
  await withMcp(exe,ws,invoke=>run(ws,ownerWorkflow(owner),invoke));
  console.log('通过 · 同一项目三方角色贯通，观察仅限本次受控试用');
}finally{
  try{
    try{await Promise.all([...active].map(u=>u.close()));}
    finally{await browser?.close();}
  }finally{try{await routed?.closeRelay();}finally{await t.close();}}
}
