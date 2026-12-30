// Real desktop pages with one Rust test process per window. The test bridge
// selects only named files under the isolated service's temporary directory.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {readFileSync,writeFileSync,existsSync} from 'node:fs';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {teamPage,browserForTeam} from './team-page-fixture.mjs';

const t=await startTeam();
const pages=[];
const source='试用包说明.txt',target='接收者保存.txt';
const bytes=Buffer.from('版本 1.1\n首个按钮应显示“创建项目”。\n案例编号 '+randomUUID()+'\n');
writeFileSync(join(t.sandbox,source),bytes,{flag:'wx'});
let browser;
function actions(u){
  const dialog=u.el('.team-dialog');
  const within=(name,id)=>dialog.locator('[data-team="'+name+'"]'+(id?'[data-id="'+id+'"]':'')).first();
  const click=(name,id)=>within(name,id).click();
  const submit=()=>dialog.locator('[type=submit]').click();
  async function close(){
    if(await dialog.count())await click('close');
    await dialog.waitFor({state:'detached'});
  }
  async function materials(task){
    await close();
    if(task){
      await u.click('task',task);
      await click('materials',task);
    }else await u.click('materials');
    await within('new-material').waitFor();
  }
  async function detail(id){
    await materials();
    await click('material',id);
  }
  async function create(kind,title,fields={},task){
    await materials(task);
    await click('new-material');
    await u.fill({kind});
    await u.fill({title,...fields});
    if(kind==='attachment'){
      await click('pick-attachment');
      await dialog.getByText(source,{exact:false}).first().waitFor();
    }
    await u.fit();
    await submit();
    await u.page.waitForFunction(title=>TeamDesk.data.materials.some(m=>m.title===title),title);
    const result=(await u.state()).materials.filter(m=>m.title===title);
    assert.equal(result.length,1);
    await close();
    return result[0];
  }
  return {dialog,within,click,submit,close,materials,detail,create};
}

try{
  const [alice,bob,carol]=await t.members();
  const {project_id}=await t.change(alice,{op:'project_create',title:'交接资料试用',goal:'新成员首次启动后能自己创建项目',
    stage:'核对首屏',exit_criteria:'核对版本并留下实际观察'});
  const {task_id:build}=await t.change(alice,{op:'task_create',project_id,title:'组装交接资料',purpose:'把启动方式交给试用者',
    acceptance:'附说明和清单',assignee_id:bob.member.id});
  const {task_id:trial}=await t.change(alice,{op:'task_create',project_id,title:'核对首屏',purpose:'新设备检查',
    acceptance:'标明看到的首个按钮',depends_on:[build],assignee_id:carol.member.id});
  browser=await browserForTeam();
  const files={pick_attachment:source,save_attachment:target};
  for(const name of ['bob','carol'])pages.push(await teamPage(browser,t,name,{files}));
  const [maker,recipient]=pages;
  const b=actions(maker),c=actions(recipient);
  const bLogin=await maker.login();
  assert.equal(bLogin.member_id,bob.member.id);
  const decision=await b.create('decision','首屏只测创建项目',{body:'本轮只核对不依赖登录的入口。'},build);
  assert.equal(decision.task_id,build);
  const file=await b.create('attachment','首屏交接说明',{},build);
  assert.equal(file.task_id,build);
  assert.equal(file.filename,source);
  assert.equal(file.size,bytes.length);
  assert.ok(!('content_base64' in file));
  const workflow=await b.create('workflow','新设备检查方法',{scenario:'新设备检查',inputs:'首屏交接说明',
    outputs:'版本和首个按钮',body:'读说明文件，逐字核对首个按钮。'});
  const v=await t.snapshot(alice);
  assert.equal(v.materials.length,3);
  assert.equal(v.uses.length,0);
  assert.equal((await maker.state()).delegations.length,0);
  console.log('通过 · 成员在项目和任务页添加决定、实际文件和工作流，尚未选用也没有自动授权');

  const granted=await t.request('/v1/delegate',{session:bob,body:{project_id,label:'提交交接',scopes:['read','materials','progress']}});
  assert.equal(granted.status,200);
  const handoff=await t.request('/v1/agent/change',{session:granted.body.agent_token,body:{op:'material_create',kind:'handoff',
    request_id:randomUUID(),project_id,task_id:build,title:'试用交接',body:'先下载首屏交接说明。<b>这是普通文字</b>。'}});
  assert.equal(handoff.status,200);
  const progress='已备齐资料\r\n交接内容见说明',result='首屏检查清单 1.1';
  const sent=await t.request('/v1/agent/change',{session:granted.body.agent_token,body:{op:'task_update',
    request_id:randomUUID(),task_id:build,expected_version:1,progress,result}});
  assert.equal(sent.status,200);
  await maker.reload();
  await maker.click('task',build);
  await b.click('progress',build);
  await maker.fill({status:'done'});
  await maker.submit();
  const completed=(await t.snapshot(alice)).tasks.find(t=>t.id===build);
  assert.equal(completed.completed_via,'member');
  assert.equal(completed.progress,progress);
  assert.equal(completed.progress_via,'ai');
  assert.equal(completed.result_via,'ai');
  await recipient.page.setViewportSize({width:888,height:630});
  await recipient.page.evaluate(()=>{document.documentElement.dataset.theme='dark';});
  const signed=await recipient.login();
  assert.equal(signed.member_id,carol.member.id);
  await recipient.el('[data-group="mine"] [data-team-task="'+trial+'"]').waitFor();
  await recipient.click('task',trial);
  await c.click('task',build);
  for(const text of ['已备齐资料',result]){
    const section=c.dialog.locator('section').filter({hasText:text}).first();
    assert.match(await section.innerText(),/测试乙.*AI/);
  }
  assert.match(await c.dialog.innerText(),/测试乙 本人/);
  await c.materials(trial);
  const fromTask=await c.dialog.innerText();
  assert.match(fromTask,/来自前置工作 · 3/);
  assert.match(fromTask,/本项目共用 · 1/);
  for(const title of ['首屏只测创建项目','首屏交接说明','试用交接','新设备检查方法'])
    assert.ok(fromTask.includes(title),'接手任务缺少 '+title);
  await c.click('material',handoff.body.material_id);
  const note=await c.dialog.innerText();
  assert.match(note,/AI/);
  assert.match(note,/测试乙/);
  assert.ok(note.includes('<b>这是普通文字</b>'));
  assert.equal(await c.within('edit-material').count(),0);
  await c.detail(file.id);
  await c.click('download-attachment');
  await c.dialog.locator('.tm-file [role=status]').waitFor();
  assert.ok(existsSync(join(t.sandbox,target)));
  const received=readFileSync(join(t.sandbox,target));
  assert.ok(received.equals(bytes));
  const [,release,caption,sample]=received.toString('utf8').match(/版本 (\S+)\n首个按钮应显示“([^”]+)”。\n案例编号 (\S+)/);
  await c.detail(workflow.id);
  await c.click('use-workflow',workflow.id);
  await recipient.fill({task_id:trial});
  await c.submit();
  await recipient.page.waitForFunction(()=>TeamDesk.data.uses.length===1);
  const adopted=(await recipient.state()).uses[0];
  assert.equal(adopted.material_version,1);
  assert.equal(adopted.outcome,'');
  await c.close();
  await b.detail(workflow.id);
  await b.click('edit-material',workflow.id);
  const revisedTitle='新设备版本与首屏复核';
  await maker.fill({title:revisedTitle,body:'读说明文件，核对版本并逐字核对首个按钮。'});
  await b.submit();
  await maker.page.waitForFunction(id=>TeamDesk.data.materials.some(m=>m.id===id&&m.version===2),workflow.id);
  await recipient.reload();
  await c.materials(trial);
  assert.ok((await c.dialog.locator('.tm-use').innerText()).includes(workflow.title));
  assert.ok((await c.within('material',workflow.id).innerText()).includes(revisedTitle));
  await c.detail(workflow.id);
  const version=c.dialog.locator('[name=version]');
  await version.selectOption('1');
  await c.dialog.getByText(workflow.body,{exact:false}).first().waitFor();
  const diff=await c.dialog.locator('.tm-diff').innerText();
  assert.ok(diff.includes(workflow.body)&&diff.includes('核对版本并逐字核对首个按钮'));
  assert.ok(diff.includes(workflow.title)&&diff.includes(revisedTitle));
  await recipient.fit();
  await c.click('workflow-outcome',adopted.id);
  assert.ok((await c.dialog.innerText()).includes(workflow.title));
  const report='已取回说明 '+received.length+' 字节，其中案例 '+sample+' 的版本 '+release+' 要求首个按钮为“'+caption+'”。';
  await recipient.fill({outcome:report});
  await c.submit();
  await recipient.page.waitForFunction(result=>TeamDesk.data.uses.some(u=>u.outcome===result),report);
  const actual=(await t.snapshot(alice)).uses.find(item=>item.id===adopted.id);
  assert.equal(actual.material_version,1);
  assert.equal(actual.material_title,workflow.title);
  assert.equal(actual.outcome,report);
  assert.equal(actual.outcome_via,'member');
  console.log('通过 · 另一台桌面能分辨乙授权的 AI，另存文件，方法更新后仍可查看并回报原版');
  console.log('接手页核对',JSON.stringify({task:trial,fromTask:fromTask.split('\n').filter(line=>/来自前置工作|本项目共用/.test(line)),
    progress:completed.progress_via,result:completed.result_via,completion:completed.completed_via,
    selected:actual.material_title,version:actual.material_version,observed:actual.outcome}));

  const resource=await b.create('resource','历史下载入口',{url:t.forum.origin+'/outdated'});
  await b.detail(resource.id);
  await b.click('edit-material',resource.id);
  await b.dialog.locator('[name=flagged]').check();
  await b.submit();
  await maker.page.waitForFunction(id=>TeamDesk.data.materials.some(m=>m.id===id&&m.flagged),resource.id);
  await recipient.reload();
  await c.materials();
  assert.match(await c.within('material',resource.id).innerText(),/不可用/);
  await c.click('material',resource.id);
  assert.match(await c.dialog.innerText(),/不可用.*权限/);
  assert.equal(await c.dialog.locator('a[href]').count(),0);
  console.log('通过 · 手动标记失效的链接在他人的资料列表与详情中均有提示');

  await c.close();
  await recipient.click('delegations');
  await c.click('new-delegation');
  assert.match(await c.dialog.innerText(),/无固定期限/);
  await recipient.fill({label:'丙本次试用'});
  const read=c.dialog.locator('[name=scopes][value=read]');
  assert.ok(await read.isChecked()&&await read.isDisabled());
  for(const name of ['files','materials','progress','complete']){
    const option=c.dialog.locator('[name=scopes][value="'+name+'"]');
    assert.ok(!(await option.isChecked()),'不能预先开启 '+name);
  }
  await c.dialog.locator('[name=scopes][value=files]').check();
  await c.submit();
  const args=c.dialog.locator('input[readonly]').nth(1);
  await args.waitFor();
  const confirmation=await c.dialog.innerText();
  assert.match(confirmation,/无固定期限/);
  assert.doesNotMatch(confirmation,/9999|10000/);
  assert.doesNotMatch(confirmation,/agent_token|session_token|client_secret/);
  const active=(await t.snapshot(carol)).delegations.find(g=>g.label==='丙本次试用');
  assert.deepEqual([...active.scopes].sort(),['files','read']);
  assert.deepEqual(JSON.parse(await args.inputValue()),['--team-mcp',active.id]);
  await recipient.fit();
  await c.close();
  await recipient.click('delegations');
  assert.match(await c.dialog.innerText(),/无固定期限/);
  await c.click('agent-setup',active.id);
  assert.deepEqual(JSON.parse(await args.inputValue()),['--team-mcp',active.id]);
  await c.click('revoke-delegation',active.id);
  await recipient.page.waitForFunction(id=>TeamDesk.data.delegations.some(g=>g.id===id&&g.revoked),active.id);
  assert.ok((await t.snapshot(carol)).delegations.find(g=>g.id===active.id).revoked);
  await c.detail(decision.id);
  t.revoke(recipient.client.grant);
  await recipient.reload();
  await recipient.el('#team-connect').waitFor();
  assert.equal(await c.dialog.count(),0);
  assert.doesNotMatch(await recipient.el('#team-desk').innerText(),/首屏交接说明|创建项目/);
  for(const page of pages)assert.deepEqual(page.errors,[]);
  console.log('通过 · 桌面逐项授权和撤销，提示只显示接入参数，论坛撤权后移除旧资料');
}finally{
  try{await Promise.all(pages.map(p=>p.close()));}
  finally{await browser?.close();await t.close();}
}
