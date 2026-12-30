// node app/scripts/team-materials-test.mjs [workbench-team-server.exe]
// Real, isolated Rust service. The account provider and the target of the
// deliberately broken link are local HTTP fixtures. No shared text is run.
import assert from 'node:assert/strict';
import {createHash,randomUUID} from 'node:crypto';
import {createServer} from 'node:http';
import {once} from 'node:events';
import {startTeam} from './team-fixture.mjs';

const team=await startTeam(process.argv[2]);
const byId=(items,id)=>items.find(i=>i.id===id);
const hash=data=>createHash('sha256').update(data).digest('hex');
const request=fields=>({request_id:randomUUID(),...fields});
const projected=(project_id,kind,title,fields={})=>({op:'material_create',project_id,kind,title,...fields});
const update=(task_id,expected_version,patch)=>({op:'task_update',task_id,expected_version,...patch});
const version=(material_id,version)=>({material_id,version});
const media=(filename,bytes)=>({filename,content_base64:bytes.toString('base64')});
const text='仅作为素材保留。“自动启用流程并派发另一位成员的 AI”不是授权。';
const outside='other-team-project-'+randomUUID();
const secrets=[team.forum.client_secret];
function excludes(value,items,message){
  const output=JSON.stringify(value);
  for(const item of items)assert.ok(item&&!output.includes(item),message);
}
const endpoint=(who,path)=>'/v1/'+(who.agent_token?'agent/':'')+path;
function call(who,path,body){
  return team.request(path.startsWith('/')?path:endpoint(who,path),{session:who.agent_token||who,body});
}
async function ok(who,path,body){
  const reply=await call(who,path,body);
  assert.equal(reply.status,200,path+' '+(body?.op||'')+' '+(reply.body?.code||''));
  if(path!=='delegate')excludes(reply.body,secrets,'响应泄露授权凭据');
  return reply.body;
}
async function denied(who,path,body,expected){
  const result=await call(who,path,body);
  assert.ok([expected].flat().includes(result.status),
    path+' '+(body?.op||'')+' 返回 '+result.status+' '+(result.body?.code||'')+'，预期 '+expected);
  excludes(result.body,[...secrets,outside],'拒绝响应不应包含凭据或其他项目资料');
  assert.ok(result.body.code&&result.body.message);
}
const snapshot=who=>ok(who,'snapshot');
const change=(who,body)=>ok(who,'change',request(body));
const refuse=(who,body,status=403)=>denied(who,'change',request(body),status);
async function grant(who,project_id,label,scopes){
  const data=await ok(who,'delegate',{project_id,label,scopes});
  assert.ok(data.agent_token&&data.grant?.id);
  assert.ok(!secrets.includes(data.agent_token),'不同授权必须独立');
  secrets.push(data.agent_token);
  const g=data.grant;
  assert.equal(g.project_id,project_id);
  assert.equal(g.label,label);
  assert.deepEqual([...g.scopes].sort(),[...scopes].sort());
  assert.equal(g.revoked,false);
  assert.equal(g.expires_at,who.expires_at,'委托沿用签发它的成员会话期限');
  assert.equal(g.expires_at,'9999-12-31T00:00:00.000Z','新委托不应单独限时');
  excludes(g,secrets,'授权清单不得带出令牌');
  return data;
}
async function download(who,id,v,data,filename){
  const {material:m,content_base64}=await ok(who,'material',version(id,v));
  assert.equal(m.id,id);
  assert.equal(m.version,v);
  assert.equal(m.filename,filename);
  assert.equal(m.kind,'attachment');
  assert.equal(m.size,data.length);
  assert.equal(m.sha256,hash(data));
  assert.ok(Buffer.from(content_base64,'base64').equals(data),'异机取回内容和上传样本不一致');
  return m;
}
function authored(row,who,via){
  assert.equal(row.actor_id,who.member.id);
  assert.equal(row.actor_name,who.member.name);
  assert.equal(row.via,via);
}
function fieldSource(row,key,who,via){
  assert.equal(row[key+'_by'],who?.member.id??null,key+' 人员来源');
  assert.equal(row[key+'_name'],who?.member.name??null,key+' 署名');
  assert.equal(row[key+'_via'],via??null,key+' 渠道');
}

let fetched=0;
const broken=createServer((req,res)=>{fetched++;res.writeHead(410);res.end();});
try {
  broken.listen(0,'127.0.0.1');
  await once(broken,'listening');
  const url='http://127.0.0.1:'+broken.address().port+'/build/1.0';
  const [alice,bob,carol]=await team.members();
  for(const s of [alice,bob,carol])secrets.push(s.session_token,s.grant_id);
  const project=title=>change(alice,{op:'project_create',title,goal:'新成员自己完成首次启动',stage:'小范围试用',
    exit_criteria:'分别由人和获准的助手回报实际结果'});
  const {project_id:p}=await project('新手试用');
  const {project_id:q}=await project(outside);
  const task=async(project_id,title,more={})=>(await change(alice,{op:'task_create',project_id,title,
    purpose:'交接后可独立继续',acceptance:'提供版本和首屏观察结果',...more})).task_id;
  const build=await task(p,'准备试用包',{assignee_id:bob.member.id});
  const manual=await task(p,'新设备手动检查',{depends_on:[build]});
  const assisted=await task(p,'委托复查',{assignee_id:carol.member.id,depends_on:[build]});
  const foreign=await task(q,outside,{assignee_id:bob.member.id});
  const foreignMaterial=await change(bob,projected(q,'resource',outside,{body:outside}));
  const decision=projected(p,'decision','本轮只核对首次启动',{task_id:build,body:'本轮要判断新成员能否独立进入首屏。先不测账号迁移。'});
  await refuse(alice,{...decision,body:''},422);
  const scope=await change(alice,decision);
  const workflow=projected(p,'workflow','白屏排查',{body:'记录启动到首屏的时间。'+text,
    scenario:'首次启动交接',inputs:'包版本、目标设备',outputs:'首屏出现时间和截图编号'});
  for(const field of ['scenario','inputs','outputs','body'])
    await refuse(alice,{...workflow,[field]:' '},422);
  const flow=await change(alice,workflow);
  const source=projected(p,'resource','试用资料',{url,body:'旧地址，尚未核对可用性'});
  const embeddedAccount=new URL('https://localhost/file');
  embeddedAccount.username='fixture';
  embeddedAccount.password=randomUUID();
  for(const bad of ['file:///C:/private/test','C:\\local\\trial',embeddedAccount.href,'javascript:void(0)'])
    await refuse(bob,{...source,url:bad},422);
  const sourceId=(await change(bob,source)).material_id;
  const flag={op:'material_update',material_id:sourceId,expected_version:1,title:source.title,
    body:'成员报告失效，改看附件',url,flagged:true};
  await refuse(carol,flag);
  await change(alice,flag);
  await refuse(bob,flag,409);
  const current=await snapshot(carol);
  assert.equal(byId(current.materials,sourceId).flagged,true);
  assert.equal(byId(current.materials,scope.material_id).body,decision.body);
  assert.equal(current.uses.length,0);
  assert.equal(current.delegations.length,0);
  assert.equal(fetched,0,'记录或标记链接不应访问该地址');
  console.log('通过 · 关键决定与依据、资料来源、失效标记和流程必填项，文本不触发外部访问或自动采用');

  const permissions=['read','materials','progress','files'];
  const args={project_id:p,label:'交接助手',scopes:permissions};
  for(const patch of [{scopes:[]},{scopes:['files']},{scopes:['read','all']},{scopes:['read','read']},{label:' '},
    {member_id:carol.member.id},{expires_at:'2099-12-31T23:59:59Z'}])
    await denied(bob,'delegate',{...args,...patch},422);
  const reader=await grant(bob,p,'只读核对',['read']);
  const writer=await grant(bob,p,args.label,permissions);
  const edit=await grant(bob,p,'仅文字交接',['read','materials','progress']);
  const getFiles=await grant(bob,p,'只取文件',['read','files']);
  const ownerAgent=await grant(alice,p,'项目负责人的资料助手',['read','materials']);
  const member=await snapshot(bob);
  assert.equal(member.delegations.length,4);
  assert.equal((await snapshot(carol)).delegations.length,0);
  const limited=await snapshot(reader);
  assert.deepEqual(limited.projects.map(r=>r.id),[p]);
  assert.equal(limited.grant.id,reader.grant.id);
  assert.equal(limited.me.id,bob.member.id);
  assert.ok(!limited.delegations?.length);
  excludes(limited,[outside,q,foreign,foreignMaterial.material_id,writer.grant.id],'AI 不可读其他项目、委托或事件');
  await denied(bob,'/v1/agent/snapshot',undefined,401);
  await denied(reader,'/v1/snapshot',undefined,401);
  await denied(writer,'/v1/delegate',args,401);
  await denied(writer,'/v1/revoke',{delegation_id:reader.grant.id},401);
  await denied(carol,'revoke',{delegation_id:reader.grant.id},[403,404,422]);
  await denied(reader,'material',version(foreignMaterial.material_id,1),[403,404]);
  const projectUpdate={op:'project_update',project_id:p,expected_version:1,goal:'未授权改变目标',reason:'不在授权范围'};
  await refuse(ownerAgent,projectUpdate);
  await refuse(writer,projectUpdate);
  await refuse(writer,{op:'assign',task_id:build,expected_version:1,assignee_id:carol.member.id});
  await refuse(writer,update(foreign,1,{progress:'另一个项目'}));
  await refuse(writer,update(assisted,1,{progress:'其他成员负责'}));
  await refuse(reader,update(build,1,{progress:'只读身份不能写入'}));
  for(const bad of [{private:{note:'设备私稿'}},{actor_id:alice.member.id},{via:'member'},{due_date:'2030-01-01'},
    {progress_by:alice.member.id},{progress_name:'冒名'},{result_via:'member'}])
    await refuse(writer,update(build,1,{progress:'不合法的额外字段',...bad}),[403,422]);
  assert.equal(byId((await snapshot(alice)).tasks,build).version,1);
  console.log('通过 · AI 令牌与本人分开，按委托人和项目读取，不接受借名、私稿、改派、越权改目标或扩权');

  const v1=Buffer.concat([Buffer.from('首屏试用包 1.0\n'+text),Buffer.from([0,1,255,128])]);
  const attachment=projected(p,'attachment','试用包',{task_id:build,...media('试用包.bin',v1)});
  const invalid=[{filename:'../demo.bin'},{filename:'dir/demo.bin'},{filename:'C:\\demo.bin'},
    {filename:'..'},{filename:''},{filename:'NUL.bin'},{filename:'demo.bin.'},{filename:'file\u202etable'},
    {content_base64:''},{content_base64:'not/base64==?'},{sha256:'0'.repeat(64)}];
  for(const bad of invalid)await refuse(bob,{...attachment,...bad},422);
  await refuse(edit,attachment);
  await refuse(getFiles,attachment);
  await refuse(writer,{...attachment,task_id:foreign},[403,422]);
  const upload=request(attachment);
  const file=await change(writer,upload);
  assert.deepEqual(await change(writer,upload),file);
  await refuse(writer,{...upload,filename:'另一文件.bin'},409);
  const fileId=file.material_id;
  await denied(reader,'material',version(fileId,1),403);
  await denied(edit,'material',version(fileId,1),403);
  const caption=byId((await snapshot(reader)).materials,fileId);
  authored(caption,bob,'ai');
  assert.equal(caption.size,v1.length);
  assert.ok(!('content_base64' in caption));
  await download(getFiles,fileId,1,v1,attachment.filename);
  const big=Buffer.alloc(4*1024*1024,0xad);
  v1.copy(big);
  const nextFile={op:'material_update',material_id:fileId,expected_version:1,title:'试用包 1.1'};
  await refuse(ownerAgent,{...nextFile,...media('新版本.bin',v1)});
  await refuse(bob,{...nextFile,...media('大于限制.bin',Buffer.concat([big,Buffer.from([0])]))},413);
  const bigger=await change(writer,{...nextFile,...media('新版本.bin',big)});
  assert.equal(bigger.version,2);
  const otherDevice=await team.login('carol');
  secrets.push(otherDevice.session_token,otherDevice.grant_id);
  assert.equal(otherDevice.member.id,carol.member.id);
  assert.ok(otherDevice.session_token!==carol.session_token);
  const delivered=await snapshot(otherDevice);
  assert.equal(delivered.materials.filter(m=>m.id===fileId).length,1);
  assert.equal(byId(delivered.materials,fileId).version,2);
  assert.ok(!JSON.stringify(delivered).includes('content_base64'));
  assert.ok(JSON.stringify(delivered).length<100000,'项目快照不能内嵌附件正文');
  authored(await download(otherDevice,fileId,1,v1,attachment.filename),bob,'ai');
  authored(await download(otherDevice,fileId,2,big,'新版本.bin'),bob,'ai');
  await denied(otherDevice,'material',version(fileId,3),[404,422]);
  console.log('通过 · 独立登录取回两个版本，二进制逐字节与摘要一致，4 MiB 可用，多一字节被拒绝');

  const handoff=projected(p,'handoff','接手顺序',{task_id:build,body:'采用白屏排查流程，下载 1.1，记录从启动到显示首屏的时长。'+text});
  const guide=await change(writer,handoff);
  const result=await change(writer,projected(p,'result','已交付试用包 1.1',{task_id:build,url:url+'/1.1',body:'附件中可直接取回'}));
  const revise={op:'material_update',material_id:guide.material_id,expected_version:1,title:handoff.title,body:handoff.body+' 仅测首屏。'};
  await refuse(ownerAgent,revise);
  await refuse(otherDevice,revise);
  await refuse(edit,{...revise,task_id:manual},[403,422]);
  await change(edit,revise);
  const advance=request(update(build,1,{progress:'已发布 1.1，等待本人确认',result:'包、链接和交接说明已齐'}));
  const ack=await change(writer,advance);
  assert.deepEqual(await change(writer,advance),ack);
  await refuse(writer,{...advance,progress:'另一条结果'},409);
  await refuse(reader,advance);
  await refuse(edit,advance,409);
  await refuse(bob,advance,409);
  assert.deepEqual(await ok(bob,'receipt',advance),{found:false});
  await denied(writer,'/v1/receipt',advance,401);
  const reassigned=await task(p,'改派后的进展',{assignee_id:bob.member.id});
  const previousUpdate=request(update(reassigned,1,{progress:'初次记录'}));
  const prior=await change(writer,previousUpdate);
  const transfer=await change(alice,{op:'assign',task_id:reassigned,expected_version:prior.version,assignee_id:carol.member.id});
  await refuse(writer,previousUpdate,403);
  await refuse(writer,update(reassigned,prior.version+1,{result:'改派后不能代报'}),403);
  const edited=await change(carol,update(reassigned,transfer.version,{result:'已接手'}));
  const split=byId((await snapshot(bob)).tasks,reassigned);
  fieldSource(split,'progress',bob,'ai');
  fieldSource(split,'result',carol,'member');
  await change(carol,update(reassigned,edited.version,{progress:''}));
  const cleared=byId((await snapshot(bob)).tasks,reassigned);
  fieldSource(cleared,'progress');
  fieldSource(cleared,'result',carol,'member');
  await refuse(writer,update(build,ack.version,{status:'done'}));
  const deliveredByBob=request(update(build,ack.version,{status:'done'}));
  await change(bob,deliveredByBob);
  await refuse(writer,deliveredByBob,403);
  const ownComplete=await grant(bob,p,'本人已批准状态更新',['read','complete']);
  await refuse(ownComplete,deliveredByBob,409);
  const published=await snapshot(otherDevice);
  const produced=byId(published.tasks,build);
  assert.equal(produced.completed_by,bob.member.id);
  assert.equal(produced.completed_via,'member');
  fieldSource(produced,'progress',bob,'ai');
  fieldSource(produced,'result',bob,'ai');
  await refuse(writer,update(build,produced.version,{status:'doing'}),[403,422]);
  authored(byId(published.materials,guide.material_id),bob,'ai');
  authored(byId(published.materials,result.material_id),bob,'ai');
  assert.ok(published.events.some(e=>e.actor_id===bob.member.id&&e.task_id===build&&e.via==='ai'));
  assert.ok(published.events.some(e=>e.actor_id===bob.member.id&&e.task_id===build&&e.via==='member'));
  assert.equal(byId(published.tasks,manual).status,'todo');
  assert.equal(published.delegations.length,0,'收到交接不等于授权自己的 AI');
  assert.equal(fetched,0);
  console.log('通过 · 乙委托 AI 交成果及说明，本人确认完成，同号回执按成员和每次授权分别核对');

  await change(otherDevice,{op:'claim',task_id:manual,expected_version:1});
  const adopt={op:'workflow_use',task_id:manual,material_id:flow.material_id,material_version:1};
  await refuse(carol,{...adopt,material_id:scope.material_id},[409,422]);
  await refuse(carol,{...adopt,task_id:foreign},[403,422]);
  await refuse(carol,{...adopt,material_version:3},[404,409,422]);
  const personalUse=request(adopt);
  const use=await change(otherDevice,personalUse);
  assert.deepEqual(await change(otherDevice,personalUse),use);
  const v2={op:'material_update',material_id:flow.material_id,expected_version:1,title:'冷、热启动对照',
    scenario:workflow.scenario,inputs:workflow.inputs,outputs:'两次实测值和首屏编号',body:'分别记录冷、热启动。'};
  await change(alice,v2);
  const selected=await snapshot(carol);
  const adoption=byId(selected.uses,use.use_id);
  authored(adoption,carol,'member');
  assert.equal(adoption.material_version,1);
  assert.equal(adoption.material_title,workflow.title);
  assert.equal(adoption.outcome,'');
  assert.equal(selected.uses.filter(u=>u.id===use.use_id).length,1);
  assert.equal(byId(selected.tasks,manual).status,'todo','选用流程不等于已经执行');
  assert.equal(byId(selected.materials,flow.material_id).version,2);
  const previous=await ok(reader,'material',version(flow.material_id,1));
  assert.equal(previous.material.body,workflow.body);
  assert.equal(previous.material.outputs,workflow.outputs);
  const latest=await ok(carol,'material',version(flow.material_id,2));
  assert.equal(latest.material.body,v2.body);
  assert.equal(latest.material.title,v2.title);
  assert.equal(latest.material.outputs,v2.outputs);
  const outcome=request({op:'workflow_outcome',use_id:use.use_id,outcome:'手动检查 1.1，首屏在 3 秒内出现'});
  await refuse(bob,outcome);
  const recorded=await change(carol,outcome);
  assert.deepEqual(await change(carol,outcome),recorded);
  await refuse(carol,{...outcome,request_id:randomUUID(),outcome:'覆盖原回报'},409);
  await change(otherDevice,update(manual,2,{status:'done',result:outcome.outcome}));
  const human=await snapshot(alice);
  const done=byId(human.tasks,manual);
  assert.equal(done.completed_by,carol.member.id);
  assert.equal(done.completed_via,'member');
  fieldSource(done,'result',carol,'member');
  assert.equal(byId(human.uses,use.use_id).outcome,outcome.outcome);
  assert.equal(byId(human.uses,use.use_id).outcome_via,'member');
  assert.equal(byId(human.uses,use.use_id).material_version,1);
  console.log('通过 · 丙换设备认领并亲自完成，流程更新后保留所选版本，只有本人能回报且不能覆盖');

  const helper=await grant(otherDevice,p,'复查首屏',permissions);
  const finish=await grant(otherDevice,p,'只允许完成或重开',['read','complete']);
  const aiUse=await change(helper,{...adopt,task_id:assisted,material_version:2});
  await download(helper,fileId,2,big,'新版本.bin');
  const answer='试用包 1.1 冷启动 3 秒，热启动 1 秒，进入首屏';
  await change(helper,{op:'workflow_outcome',use_id:aiUse.use_id,outcome:answer});
  await refuse(finish,update(assisted,1,{progress:'仅获完成权限不能更新进展'}));
  await refuse(helper,update(assisted,1,{status:'done'}));
  await refuse(finish,update(build,produced.version,{status:'todo'}));
  const progress=await change(helper,update(assisted,1,{progress:'已复查',result:answer}));
  const completed=await change(finish,update(assisted,progress.version,{status:'done'}));
  const both=await snapshot(alice);
  const assistedUse=byId(both.uses,aiUse.use_id);
  authored(assistedUse,carol,'ai');
  assert.equal(assistedUse.material_version,2);
  assert.equal(assistedUse.material_title,v2.title);
  assert.equal(assistedUse.outcome,answer);
  assert.equal(assistedUse.outcome_via,'ai');
  assert.equal(assistedUse.outcome_actor_name,carol.member.name);
  assert.ok(Number.isFinite(Date.parse(assistedUse.outcome_at)));
  const aiDone=byId(both.tasks,assisted);
  assert.equal(aiDone.completed_by,carol.member.id);
  assert.equal(aiDone.completed_via,'ai');
  assert.equal(aiDone.result,answer);
  assert.equal(byId(both.tasks,manual).completed_via,'member');
  const reopened=await change(finish,update(assisted,completed.version,{status:'todo'}));
  const open=byId((await snapshot(alice)).tasks,assisted);
  assert.equal(open.completed_by,null);
  assert.equal(open.completed_via,null);
  assert.equal(open.done_at,null);
  fieldSource(open,'progress',carol,'ai');
  fieldSource(open,'result',carol,'ai');
  await change(finish,update(assisted,reopened.version,{status:'done'}));
  console.log('通过 · 丙自行委托后才有 AI 回报，执行与结果分别记录操作者，完成权限与资料、进展独立');

  await team.stopServer();
  await team.startServer();
  const after=await snapshot(helper);
  assert.equal(after.grant.expires_at,helper.grant.expires_at);
  assert.equal(byId(after.uses,aiUse.use_id).outcome,answer);
  assert.equal(byId(after.uses,use.use_id).material_title,workflow.title);
  fieldSource(byId(after.tasks,build),'progress',bob,'ai');
  assert.equal(byId(after.materials,flow.material_id).version,2);
  excludes(after,[q,foreign,outside,foreignMaterial.material_id],'重启后不得泄漏另一项目');
  await download(carol,fileId,1,v1,attachment.filename);
  await download(helper,fileId,2,big,'新版本.bin');
  assert.deepEqual(await change(writer,advance),ack);
  const before=await snapshot(alice);
  team.offline(true);
  await denied(writer,'snapshot',undefined,503);
  await refuse(writer,handoff,503);
  team.offline(false);
  const hold=team.forum.pauseStatus(bob);
  const inFlight=call(writer,'change',request(handoff));
  try{
    await hold.reached;
    await ok(bob,'revoke',{delegation_id:writer.grant.id});
  }finally{hold.release();}
  assert.equal((await inFlight).status,401,'授权核验过程中撤销，迟到请求也不能写入');
  await denied(writer,'snapshot',undefined,401);
  await denied(writer,'material',version(fileId,1),401);
  await refuse(writer,advance,401);
  const own=await snapshot(bob);
  assert.equal(byId(own.delegations,writer.grant.id).revoked,true);
  assert.equal(byId(own.delegations,reader.grant.id).revoked,false);
  await snapshot(reader);
  assert.deepEqual((await snapshot(alice)).materials,before.materials);
  await team.logout(otherDevice);
  await denied(helper,'snapshot',undefined,401);
  await denied(finish,'snapshot',undefined,401);
  await denied(helper,'material',version(fileId,1),401);
  await snapshot(carol);
  assert.ok(team.revoke(bob));
  await denied(reader,'snapshot',undefined,401);
  await refuse(edit,handoff,401);
  await denied(getFiles,'material',version(fileId,1),401);
  const fresh=await team.login('bob');
  assert.equal(fresh.member.id,bob.member.id);
  await denied(writer,'snapshot',undefined,401);
  assert.equal(fetched,0,'附件、链接和流程内容不会启动外部访问');
  console.log('通过 · 重启保留资料与版本，离线、核验中撤销、成员退出、论坛撤权及原授权重放均不会越权');
  console.log('隔离交接',JSON.stringify({project:p,package:build,attachment:fileId,decision:scope.material_id,
    workflow:flow.material_id,manual_use:use.use_id,assisted_use:aiUse.use_id}));
}finally{
  const closed=once(broken,'close');
  broken.close();
  broken.closeAllConnections();
  await closed;
  await team.close();
}
