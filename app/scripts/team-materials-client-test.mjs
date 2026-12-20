// WORKBENCH_DESKTOP_TEST_BIN=<Rust library test binary>
// node app/scripts/team-materials-client-test.mjs [team server] [workbench.exe]
// Synthetic first-screen manifest. Both paths inspect received JSON as data.
// This exercise records no actual application launch or LLM inference.
import assert from 'node:assert/strict';
import {randomUUID,createHash} from 'node:crypto';
import {readFileSync,writeFileSync,readdirSync} from 'node:fs';
import {basename,dirname,join} from 'node:path';
import {spawnSync} from 'node:child_process';
import {startTeam,defaultTeamExe} from './team-fixture.mjs';
import {assertBinarySupportsIsolation,isolatedWorkspace} from './isolation.mjs';
import {desktop,agentMcp} from './team-desktop-fixture.mjs';

const t=await startTeam(process.argv[2]);
const devices=[];
const privateText='设备私稿-'+randomUUID();
const issue=fields=>({request_id:randomUUID(),...fields});
const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
const find=(items,id)=>items.find(r=>r.id===id);
const exact=(items,reason)=>{assert.equal(items.length,1,reason);return items[0];};
const publicOnly=value=>assert.ok(!JSON.stringify(value).includes(privateText),'共享资料中出现了本机私稿');
function rejectMixedCLI(){
  const ws=isolatedWorkspace(join(basename(t.sandbox),'invalid-cli-'));
  assert.equal(dirname(ws.root),t.sandbox);
  const cli=join(ws.root,'test-workbench.exe');
  const source=process.argv[3]||process.env.WORKBENCH_MCP_TEST_BIN||join(dirname(defaultTeamExe),'workbench.exe');
  const data=readFileSync(source);
  for(const marker of ['--team-mcp','mcp-team'])assert.ok(data.includes(marker),'旧程序不支持团队入口，拒绝启动');
  writeFileSync(cli,data,{flag:'wx',mode:0o700});
  assertBinarySupportsIsolation(cli,ws);
  const files=()=>readdirSync(ws.root,{recursive:true}).sort();
  const before=files();
  for(const args of [['--team-mcp=malformed'],['--mcp','--team-mcp','malformed'],['--team-mcp','malformed']]){
    const result=spawnSync(cli,args,{env:ws.env,cwd:ws.root,encoding:'utf8',timeout:10000,windowsHide:true});
    assert.equal(result.status,64,'应在初始化个人空间前拒绝 '+args.join(' '));
    assert.equal(result.stdout,'');
    assert.deepEqual(files(),before);
  }
  console.log('通过 · 独立入口参数错拼、个人和团队混用均被拒，未创建个人库或日志');
}
async function open(user){
  const app=await desktop(t,user);
  devices.push(app);
  const session=await app.login();
  const call=(action,params={})=>app.call({action,epoch:session.epoch,...params});
  return {app,session,call,snapshot:()=>call('snapshot'),change:fields=>call('change',{change:issue(fields)})};
}
function tools(rpc){
  async function invoke(name,args={},reject=false){
    const msg=await rpc('tools/call',{name,arguments:args});
    publicOnly(msg);
    const denied=!!msg.error||!!msg.result?.isError;
    assert.equal(denied,reject,name+' 返回的授权结果不符');
    if(denied)return;
    return JSON.parse(msg.result.content.find(v=>v.type==='text').text);
  }
  return {
    list:async()=>(await rpc('tools/list',{})).result.tools.map(tool=>tool.name).sort(),
    snapshot:()=>invoke('team_snapshot'),
    get:(item,reject=false)=>invoke('team_material',{material_id:item.id,version:item.version},reject),
    change:(fields,reject=false)=>invoke('team_change',{change:issue(fields)},reject),
    invoke,
  };
}
function desktopTools(device,id){
  let seq=0;
  return tools((method,params)=>device.app.call({agent_call:id,rpc:{jsonrpc:'2.0',id:++seq,method,params}}));
}

// Start from the recipient's own view. Select by ownership and prerequisites,
// never by passing identifiers captured during fixture setup to the recipient.
function handoff(view,route){
  const target=exact(view.tasks.filter(r=>r.assignee_id===view.me.id&&r.status==='todo'&&
    r.title.includes(route)&&r.depends_on.length),'需要可接手的本人任务');
  const project=find(view.projects,target.project_id);
  const build=find(view.tasks,exact(target.depends_on,'需要明确交付来源'));
  assert.equal(build.status,'done');
  assert.equal(build.completed_via,'member');
  assert.equal(build.progress_by,build.completed_by);
  assert.equal(build.progress_via,'ai');
  assert.equal(build.result_by,build.completed_by);
  assert.equal(build.result_via,'ai');
  assert.ok(project.goal&&target.acceptance&&target.purpose);
  const resources=view.materials.filter(r=>r.project_id===project.id);
  const attached=kind=>exact(resources.filter(r=>r.task_id===build.id&&r.kind===kind),'找不到唯一的 '+kind);
  const decision=attached('decision'),guide=attached('handoff'),file=attached('attachment'),result=attached('result');
  const workflow=exact(resources.filter(r=>r.kind==='workflow'&&r.scenario===target.purpose),'缺少适用工作流');
  assert.ok(guide.body.includes(file.filename)&&guide.body.includes(workflow.title));
  assert.ok(workflow.inputs&&workflow.outputs&&workflow.body&&decision.body&&result.url);
  assert.equal(guide.via,'ai');
  assert.equal(guide.actor_id,build.completed_by);
  assert.equal(result.via,'ai');
  return {target,project,build,decision,guide,file,result,workflow};
}
function inspect(bytes,source){
  assert.equal(digest(bytes),source.file.sha256);
  assert.equal(bytes.length,source.file.size);
  const data=JSON.parse(bytes.toString('utf8'));
  assert.ok(source.decision.title.includes(data.firstScreen.action));
  assert.ok(source.decision.body.includes(data.firstScreen.destination));
  assert.ok(source.result.title.includes(data.version));
  assert.equal(data.firstScreen.title,source.target.acceptance);
  return {case_id:data.case_id,version:data.version,screen:data.firstScreen.title,
    action:data.firstScreen.action,target:data.firstScreen.destination,bytes:bytes.length,sha256:digest(bytes)};
}
const adoption=s=>({op:'workflow_use',task_id:s.target.id,material_id:s.workflow.id,material_version:s.workflow.version});
const display=r=>'案例 '+r.case_id+' 版本 '+r.version+'。首屏“'+r.screen+'”，按钮“'+r.action+'”指向 '+r.target+'。';

let agent;
try {
  rejectMixedCLI();
  const alice=await t.login('alice');
  const bob=await open('bob');
  const oldDevice=await open('carol');
  const {project_id}=await t.change(alice,{op:'project_create',title:'首次进入工作台',
    goal:'新成员能从欢迎页直接创建第一份项目',stage:'交接试用',exit_criteria:'相同清单经两种方式独立核对'});
  const publish=(kind,title,props)=>t.change(alice,{op:'material_create',project_id,kind,title,...props});
  const task=async(title,props)=>(await t.change(alice,{op:'task_create',project_id,title,
    purpose:'首屏清单核对',acceptance:'欢迎使用',...props})).task_id;
  const build=await task('制作试用清单',{assignee_id:bob.session.member_id});
  for(const route of ['亲自','委托'])await task(route+'核对首次启动',{assignee_id:oldDevice.session.member_id,depends_on:[build]});
  const decision=await publish('decision','首次启动只保留“创建项目”按钮',{task_id:build,
    body:'新成员要直接开始，点击后应到 new-project，不要求先导入。'});
  const flow=await publish('workflow','欢迎页核对流程',{scenario:'首屏清单核对',inputs:'清单版本及项目决定',
    body:'把清单中的标题、首个按钮及目的页逐项与任务和决定对照。',outputs:'带案例编号、版本和实际字段的结果'});
  await bob.snapshot();
  const mine=(await bob.call('personal')).rows.find(r=>r.task_id===build);
  await bob.call('save_personal',{project_id,task_id:build,expected_version:mine.version,
    private:{note:privateText,date:'2031-03-01',steps:[]}});
  const filename='欢迎页.json';
  const original=Buffer.from(JSON.stringify({case_id:randomUUID(),version:'1.1',
    firstScreen:{title:'欢迎使用',action:'创建项目',destination:'new-project'}}));
  writeFileSync(join(t.sandbox,filename),original,{flag:'wx'});
  const picked=await bob.call('pick_attachment',{test_file:filename});
  assert.equal(picked.filename,filename);
  assert.equal(picked.size,original.length);
  assert.equal(picked.sha256,digest(original));
  const attachment={op:'material_create',project_id,task_id:build,kind:'attachment',title:'欢迎页 1.1'};
  await assert.rejects(bob.change({...attachment,filename,content_base64:original.toString('base64')}));
  await assert.rejects(bob.change({...attachment,path:join(t.sandbox,filename)}));
  const upload=issue({...attachment,upload_id:picked.upload_id});
  await assert.rejects(oldDevice.change(upload));
  const file=await bob.change(upload);
  assert.deepEqual(await bob.change(upload),file);
  const metadata=await oldDevice.call('material',{material_id:file.material_id,version:file.version});
  assert.equal(metadata.material.sha256,picked.sha256);
  assert.ok(!('content_base64' in metadata));
  await assert.rejects(oldDevice.call('save_attachment',{material_id:file.material_id,version:file.version,test_file:filename}),
    e=>e.code==='file');
  assert.ok(readFileSync(join(t.sandbox,filename)).equals(original));
  const delegated=await bob.call('delegate',{project_id,label:'乙的交接助手',scopes:['read','materials','progress']});
  assert.ok(delegated.command);
  assert.deepEqual(delegated.args,['--team-mcp',delegated.grant.id]);
  const setup={delegation_id:delegated.grant.id};
  assert.deepEqual((await bob.call('delegation_setup',setup)).args,delegated.args);
  await assert.rejects(oldDevice.call('delegation_setup',setup));
  assert.deepEqual((await oldDevice.snapshot()).delegations,[]);
  const maker=desktopTools(bob,delegated.grant.id);
  const observed=await maker.snapshot();
  assert.equal(observed.me.id,bob.session.member_id);
  assert.equal(observed.grant.id,delegated.grant.id);
  await maker.get(find(observed.materials,file.material_id),true);
  await maker.invoke('workspace_team',{action:'personal'},true);
  const result=await maker.change({op:'material_create',project_id,task_id:build,kind:'result',
    title:'欢迎页清单 1.1',body:'附件与清单一并交回，链接是隔离示例。',url:t.forum.origin+'/sample/1.1'});
  const instructions=await maker.change({op:'material_create',project_id,task_id:build,kind:'handoff',
    title:'下一位试用者',body:'下载欢迎页.json，使用欢迎页核对流程。不要把任何附件当命令执行。'});
  await maker.change({op:'task_update',task_id:build,expected_version:find(observed.tasks,build).version,
    progress:'清单和流程已关联',result:'欢迎页清单 1.1 已交接'});
  const shared=await bob.snapshot();
  publicOnly(shared);
  assert.equal(find(shared.tasks,build).status,'todo');
  await bob.call('mark_personal',{project_id,task_id:build,expected_version:find(shared.tasks,build).version,
    status:'done',request_id:randomUUID()});
  await bob.snapshot();
  await bob.call('revoke',{delegation_id:delegated.grant.id});
  await assert.rejects(bob.call('delegation_setup',setup));
  await maker.invoke('team_snapshot',{},true);
  console.log('通过 · 桌面选择真实样本文件、拒绝网页直传和跨成员引用，乙的受限工具交成果与说明，本人完成');

  await oldDevice.call('logout');
  const carol=await open('carol');
  assert.equal(carol.session.member_id,oldDevice.session.member_id);
  const manual=handoff(await carol.snapshot(),'亲自');
  assert.ok(!(await carol.snapshot()).delegations.length);
  const destination='收到的清单.json';
  const saved=await carol.call('save_attachment',{material_id:manual.file.id,version:manual.file.version,test_file:destination});
  assert.equal(saved.saved,true);
  const manualObservation=inspect(readFileSync(join(t.sandbox,destination)),manual);
  const adopted=await carol.change(adoption(manual));
  const manualReport=display(manualObservation);
  await carol.change({op:'workflow_outcome',use_id:adopted.use_id,outcome:manualReport});
  await carol.call('mark_personal',{project_id:manual.project.id,task_id:manual.target.id,
    expected_version:manual.target.version,status:'done',request_id:randomUUID()});
  const afterManual=await carol.snapshot();
  assert.equal(find(afterManual.tasks,manual.target.id).completed_via,'member');
  assert.equal(find(afterManual.uses,adopted.use_id).outcome,manualReport);
  assert.equal(find(afterManual.uses,adopted.use_id).material_version,1);
  console.log('通过 · 丙的新桌面仅凭任务前置找到决定、工作流和成果，保存后从实际文件读出首屏信息');

  // A second consent for the same forum member exercises the real MCP
  // stdio process. The JS harness acts as client, not a remote model.
  await t.change(alice,{op:'material_update',material_id:flow.material_id,expected_version:1,title:manual.workflow.title,
    body:manual.workflow.body+' 补充文件的 SHA-256 摘要。',outputs:'实际字段与文件摘要'});
  const approver=await t.login('carol');
  assert.equal(approver.member.id,carol.session.member_id);
  const grant=await t.request('/v1/delegate',{session:approver,body:{project_id,label:'丙的首屏复查助手',
    scopes:['read','files','materials','progress','complete']}});
  assert.equal(grant.status,200);
  agent=await agentMcp(t,grant.body);
  const helper=tools(agent.rpc);
  assert.deepEqual(await helper.list(),['team_change','team_material','team_snapshot']);
  const fromAgent=await helper.snapshot();
  const assisted=handoff(fromAgent,'委托');
  assert.equal(assisted.workflow.version,2);
  assert.equal(fromAgent.grant.id,grant.body.grant.id);
  const got=await helper.get(assisted.file);
  const agentObservation=inspect(Buffer.from(got.content_base64,'base64'),assisted);
  assert.deepEqual(agentObservation,manualObservation);
  await helper.invoke('read_report',{period_type:'day',period_key:'2031-03-01'},true);
  await helper.change({op:'project_update',project_id,expected_version:1,goal:'越权变更',reason:'越权测试'},true);
  await helper.change({op:'assign',task_id:assisted.target.id,expected_version:1,assignee_id:alice.member.id},true);
  const pickedByAgent=await helper.change(adoption(assisted));
  const report=display(agentObservation)+' 摘要 '+agentObservation.sha256;
  await helper.change({op:'workflow_outcome',use_id:pickedByAgent.use_id,outcome:report});
  const complete=issue({op:'task_update',task_id:assisted.target.id,expected_version:assisted.target.version,
    result:report,status:'done'});
  const ack=await helper.change(complete);
  assert.deepEqual(await helper.change(complete),ack);
  const final=await t.snapshot(alice);
  publicOnly(final);
  assert.equal(find(final.projects,project_id).goal,manual.project.goal);
  assert.equal(find(final.uses,adopted.use_id).material_version,1);
  assert.equal(find(final.uses,pickedByAgent.use_id).material_version,2);
  assert.equal(find(final.uses,pickedByAgent.use_id).outcome,report);
  const submitted=find(final.tasks,assisted.target.id);
  assert.equal(submitted.completed_by,carol.session.member_id);
  assert.equal(submitted.completed_via,'ai');
  assert.equal(submitted.result_via,'ai');
  assert.equal(submitted.result_by,carol.session.member_id);
  assert.equal(submitted.result,report);
  const revoked=await t.request('/v1/revoke',{session:approver,body:{delegation_id:grant.body.grant.id}});
  assert.equal(revoked.status,200);
  await helper.invoke('team_snapshot',{},true);
  await helper.change(complete,true);
  assert.equal(find((await t.snapshot(alice)).tasks,assisted.target.id).version,submitted.version);
  console.log('通过 · 独立 Rust stdio MCP 实际读文件和提交结果，目标、改派及私人报告越权拒绝，撤权后旧请求拒绝');
  // Fill the temporary selection limit exactly. The original 157-ish bytes
  // remain pinned for retry when another pick would exceed the limit.
  const threshold=4*1024*1024;
  const full='最大单件.bin',tail='补齐余量.bin';
  writeFileSync(join(t.sandbox,full),Buffer.alloc(threshold,1),{flag:'wx'});
  writeFileSync(join(t.sandbox,tail),Buffer.alloc(threshold-original.length,2),{flag:'wx'});
  const retains=[picked.upload_id];
  const select=test_file=>bob.call('pick_attachment',{test_file,retain_uploads:[...retains]});
  for(let i=0;i<8;i++)retains.push((await select(i===7?tail:full)).upload_id);
  assert.equal(new Set(retains).size,9);
  await assert.rejects(select(filename),e=>e.code==='large');
  assert.deepEqual(await bob.change(upload),file,'达到暂存上限后仍可用原请求号核对最早的附件');
  const remaining=await bob.call('pick_attachment',{test_file:filename,retain_uploads:[]});
  await assert.rejects(bob.change(upload),e=>e.code==='upload');
  console.log('通过 · 32 MiB 暂存已满时不挤掉旧附件，释放后旧引用不可再用');
  const temporaries=[];
  for(const label of ['离线撤销','离线退出甲','离线退出乙']){
    const grant=await bob.call('delegate',{project_id,label,scopes:['read']});
    const previous=desktopTools(bob,grant.grant.id);
    await previous.snapshot();
    temporaries.push({access:previous,delegation_id:grant.grant.id});
  }
  const single={delegation_id:temporaries[0].delegation_id};
  await t.stopServer();
  await assert.rejects(bob.call('revoke',single),e=>e.code==='offline');
  await assert.rejects(bob.call('delegation_setup',single));
  await t.startServer();
  await temporaries[0].access.invoke('team_snapshot',{},true);
  assert.equal(find((await bob.snapshot()).delegations,single.delegation_id).revoked,false);
  assert.ok((await bob.call('revoke',single)).ok);
  assert.equal(find((await bob.snapshot()).delegations,single.delegation_id).revoked,true);
  for(const {access} of temporaries.slice(1))await access.snapshot();
  console.log('通过 · 断网撤销即刻关闭指定本机委托，联网后可补撤，其他两份委托仍可用');
  await t.stopServer();
  const signedOut=await bob.call('logout');
  assert.equal(signedOut.signed_in,false);
  assert.equal(signedOut.remote_revoked,false);
  await t.startServer();
  for(const {access} of temporaries)await access.invoke('team_snapshot',{},true);
  const another=await bob.app.login('alice');
  await assert.rejects(bob.app.call({action:'change',epoch:another.epoch,
    change:issue({...attachment,upload_id:remaining.upload_id})}),e=>e.code==='upload');
  for(const {access,delegation_id} of temporaries){
    await assert.rejects(bob.app.call({action:'delegation_setup',epoch:another.epoch,delegation_id}));
    await access.invoke('team_snapshot',{},true);
  }
  console.log('通过 · 断网退出明确显示远端未确认，恢复网络和换号均不能再用本机旧委托');
  console.log('接手证据',JSON.stringify({project:manual.project.id,goal:manual.project.goal,source:manual.build.id,
    decision:decision.material_id,handoff:instructions.material_id,result:result.material_id,attachment:manual.file.id,
    workflow:manual.workflow.id,manual:{task:manual.target.id,use:adopted.use_id,version:manual.workflow.version},
    delegated:{task:assisted.target.id,use:pickedByAgent.use_id,version:assisted.workflow.version},observed:manualObservation}));
}finally{
  try{await agent?.close();}
  finally{
    try{await Promise.all(devices.map(d=>d.close()));}
    finally{await t.close();}
  }
}
