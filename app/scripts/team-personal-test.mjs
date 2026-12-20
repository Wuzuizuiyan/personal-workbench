// node app/scripts/team-personal-test.mjs [workbench_lib-*.exe] [workbench-team-server.exe] [workbench.exe]
// Each device runs the Rust desktop test bridge. Both services and the relay
// stay on loopback. The relay neither stores nor prints authentication data.
import assert from 'node:assert/strict';
import {createHash,randomUUID} from 'node:crypto';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {basename,dirname,join,resolve,sep} from 'node:path';
import {constants,copyFileSync,existsSync,readFileSync,realpathSync} from 'node:fs';
import {startTeam,defaultTeamExe} from './team-fixture.mjs';
import {desktop,relay} from './team-desktop-fixture.mjs';
import {assertBinarySupportsIsolation,isolatedWorkspace,startupIsolationChecks} from './isolation.mjs';

const marker='device-private-'+randomUUID();
const privateData=(name,date=null)=>({note:marker+' '+name,date,steps:[{title:marker+' 第一步',done:true}]});
const assertPublic=value=>assert.ok(!JSON.stringify(value).includes(marker),'个人笔记或步骤进入了共享内容');

// Pin an ordinary MCP binary under the same temporary root as the desktop.
// Validate that both clients actually use the same workbench.db path. Only
// look for existence of the private store. Never open either SQLite file.
async function checkMcp(ws,session,hidden){
  const hash=s=>createHash('sha256').update(s).digest('hex');
  const key=hash(JSON.stringify([session.server,session.team_id,session.member_id]));
  const store=join(team.sandbox,'WorkBench.Team.Private.v1',hash(ws.dbPath),key+'.sqlite3');
  assert.ok(existsSync(store),'私稿与 MCP 必须共用同一隔离工作区身份');
  const copy=join(team.sandbox,'mcp-test.exe');
  const source=process.argv[4]||process.env.WORKBENCH_MCP_TEST_BIN||join(dirname(defaultTeamExe),'workbench.exe');
  copyFileSync(resolve(source),copy,constants.COPYFILE_EXCL);
  const probe=assertBinarySupportsIsolation(copy,ws);
  const child=spawn(copy,['--mcp'],{cwd:ws.root,env:ws.env,windowsHide:true,stdio:['pipe','pipe','inherit']});
  const closed=once(child,'close');
  const lines=createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]();
  const send=data=>child.stdin.write(JSON.stringify({jsonrpc:'2.0',...data})+'\n');
  const denied=[marker,...hidden,session.team_id,session.member_id,session.epoch,'WorkBench.Team.Private.v1'];
  const clean=(value,source)=>{
    const raw=Buffer.isBuffer(value)?value:Buffer.from(JSON.stringify(value));
    for(const item of denied)assert.ok(!raw.includes(item),source+' 含团队或设备私有资料');
  };
  let seq=0;
  async function request(method,params,expectDenial=false){
    const id=++seq;
    send({id,method,params});
    const timer=setTimeout(()=>child.kill(),25000);
    try{
      for(;;){
        const {done,value}=await lines.next();
        assert.ok(!done,'隔离 MCP 提前结束 '+method);
        const response=JSON.parse(value);
        if(response.id!==id)continue;
        if(response.error){
          if(expectDenial)return {isError:true,error:response.error};
          throw Error(response.error.message);
        }
        return response.result;
      }
    }finally{clearTimeout(timer);}
  }
  async function invoke(name,args={},reject=false){
    const response=await request('tools/call',{name,arguments:args},reject);
    clean(response,name);
    assert.equal(!!response.isError,reject,name+' 返回状态与预期不一致');
    if(reject)assert.match(JSON.stringify(response),/list_desktop_operations|未在本机启用|不支持|未授权/);
    else return response.structuredContent??JSON.parse(response.content.find(c=>c.type==='text').text);
  }
  const readExport=path=>{
    const full=realpathSync(path);
    assert.ok(full.startsWith(realpathSync(ws.root)+sep),'只检查刚生成的临时导出件');
    const raw=readFileSync(full);
    clean(raw,'导出件');
    return JSON.parse(raw.toString('utf8'));
  };
  try{
    await request('initialize',{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name:'team-personal',version:'1'}});
    send({method:'notifications/initialized'});
    for(const test of startupIsolationChecks(ws,probe))assert.ok(test.cond,test.name);
    const tools=(await request('tools/list',{})).tools.map(t=>t.name);
    assert.ok(!tools.includes('workspace_team'));
    const catalog=(await invoke('list_desktop_operations')).result.items;
    assert.ok(catalog.length&&!catalog.some(r=>r.action==='workspace_team'));
    assert.deepEqual((await invoke('list_plugin_extensions')).result.items,[]);
    const route={action:'workspace_team',params:{action:'personal'}};
    for(const name of ['desktop_query','desktop_action'])await invoke(name,route,true);
    await invoke('plugin_query',{plugin_id:'workflow',...route},true);
    const control='mcp-visible-'+randomUUID();
    const date='2031-04-17';
    const project=await invoke('create_project',{name:'隔离个人项目',color:'#31528b'});
    const personal=await invoke('create_todo',{project_id:project.id,title:control,start_date:date});
    const note=await invoke('add_quick_note',{project_id:project.id,date,content:control});
    assert.deepEqual((await invoke('list_todos',{include_backlog:true})).items.map(r=>r.id),[personal.id]);
    assert.deepEqual((await invoke('list_backlog')).items,[]);
    const day=await invoke('get_day',{date});
    assert.ok(JSON.stringify(day).includes(control),'阳性对照应能从日期找到');
    await invoke('get_work_focus',{date,days:7});
    assert.deepEqual((await invoke('search_notes',{keyword:control})).items.map(r=>r.id),[note.id]);
    assert.deepEqual((await invoke('search_notes',{keyword:'device-private-'})).items,[]);
    const period={period_type:'day',period_key:date};
    await invoke('write_report_section',{...period,content:control});
    const report=await invoke('read_report',period);
    assert.equal(report.layer_a.todos_total,1);
    assert.equal(report.layer_a.notes_count,1);
    assert.equal(report.layer_b[0].content,control);
    const reportPath=realpathSync(join(ws.homeDir,'reports','daily',date+'.md'));
    assert.ok(reportPath.startsWith(realpathSync(ws.root)+sep));
    const markdown=readFileSync(reportPath);
    assert.ok(markdown.includes(control));
    clean(markdown,'导出的日报');
    const history=await invoke('desktop_query',{action:'discover',params:{query:'制作试玩包',history:true}});
    assert.deepEqual(history.result.items,[]);
    for(const uri of ['workbench://status','workbench://calendar/'+date,'workbench://report/day/'+date]){
      const doc=await request('resources/read',{uri});
      assert.ok(doc.contents.length);
      clean(doc,uri);
    }
    const written=await invoke('desktop_action',{action:'export_all_json',params:{}});
    const exported=readExport(written.result);
    assert.ok(JSON.stringify(exported).includes(control));
    const saved=(await invoke('create_full_backup')).result;
    const preview=(await invoke('desktop_query',{action:'preview_backup_file',params:{path:saved.path}})).result;
    assert.ok(saved.can_restore&&preview.can_restore);
    assert.equal(preview.package_sha256,saved.package_sha256);
    const pkg=readExport(saved.path);
    assert.ok(JSON.stringify(pkg.tables).includes(control));
    // Scan only the exported backup payload for known test markers.
    const payload=Buffer.from(pkg.database_base64,'base64');
    assert.ok(payload.includes(control));
    clean(payload,'完整备份载荷');
    for(const f of pkg.files)clean(Buffer.from(f.data_base64,'base64'),'完整备份中的文件');
    console.log('通过 · 同一设备工作区的 MCP、日历、搜索与报告、插件入口、JSON 和完整备份均未带出团队记录');
  }finally{
    child.stdin.end();
    const timer=setTimeout(()=>child.kill(),1500);
    try{await closed;}finally{clearTimeout(timer);}
  }
}

const team=await startTeam(process.argv[3]);
const clients=new Set();
let routed;
async function device(name) {
  const app=await desktop(routed,'bob',process.argv[2],{device:name});
  clients.add(app);
  let session=await app.login();
  const call=(action,fields={})=>app.call({action,epoch:session.epoch,...fields});
  return {
    app,call,get session(){return session;},login:async name=>{session=await app.login(name);},
    snapshot:async()=>{const v=await call('snapshot');assertPublic(v);return v;},
    personal:()=>call('personal'),
    change:change=>call('change',{change:{request_id:randomUUID(),...change}}),
    async close(){await app.close();clients.delete(app);},
  };
}
const ref=r=>({project_id:r.project_id,task_id:r.task_id});
const row=(v,task_id)=>v.rows.find(r=>r.task_id===task_id);
const task=(v,id)=>v.tasks.find(r=>r.id===id);
const local=async(app,id)=>row(await app.personal(),id);
const save=(app,r,data)=>app.call('save_personal',{...ref(r),expected_version:r.version,private:data});
const mark=(app,r,status,request_id=randomUUID())=>app.call('mark_personal',{
  ...ref(r),expected_version:r.task.version,status,request_id});
const queued=(app,op,r)=>app.call(op,{...ref(r),request_id:r.pending.request_id});
const reject=(promise,...codes)=>assert.rejects(promise,e=>codes.includes(e.code));
const absent=(v,id)=>assert.ok(!v.rows.some(r=>r.assigned&&r.task_id===id),'改派后仍保留旧负责人的在办');
const events=(v,id)=>v.events.filter(e=>e.task_id===id&&e.kind==='task_update');
function unique(v,ids){
  assert.deepEqual(v.rows.filter(r=>r.assigned).map(r=>r.task_id).sort(),[...ids].sort());
  assert.equal(new Set(v.rows.map(r=>r.project_id+'/'+r.task_id)).size,v.rows.length);
}

try {
  routed=await relay(team,marker);
  const ws=isolatedWorkspace(join(basename(team.sandbox),'laptop-'));
  assert.equal(dirname(ws.root),team.sandbox);
  ws.env.LOCALAPPDATA=team.sandbox;
  const laptopName=basename(ws.root);
  const {wire}=routed;
  const owner=await team.login('alice'),other=await team.login('carol');
  let laptop=await device(laptopName);
  const phone=await device('phone');
  const bob=laptop.session.member_id;
  assert.equal(bob,phone.session.member_id);
  assert.notEqual(laptop.session.epoch,phone.session.epoch);
  assert.equal((await laptop.personal()).rows.length,0);
  const publicView=async()=>{const v=await team.snapshot(owner);assertPublic(v);return v;};
  const createProject=async title=>(await team.change(owner,{op:'project_create',title,goal:'可直接交接',
    stage:'试玩',exit_criteria:'完成一次交接'})).project_id;
  const createTask=async(project_id,fields={})=>(await team.change(owner,{op:'task_create',project_id,
    title:'制作试玩包',purpose:'供新成员试用',acceptance:'可以独立启动',...fields})).task_id;
  const p=await createProject('主线'),q=await createProject('外传');
  const a=await createTask(p,{assignee_id:bob});
  const b=await createTask(p);
  const c=await createTask(q,{assignee_id:bob,due_date:'2031-04-22'});
  const next=await createTask(p,{title:'检查试玩材料',assignee_id:bob,depends_on:[a]});
  const notMine=await createTask(q,{assignee_id:other.member.id});
  await phone.snapshot();
  unique(await phone.personal(),[a,c,next]);
  await phone.change({op:'claim',task_id:b,expected_version:1});
  for(const d of [phone,laptop]){
    await d.snapshot();
    await d.snapshot();
    const v=await d.personal();
    assert.ok(v.as_of);
    unique(v,[a,b,c,next]);
    assert.ok(!row(v,notMine));
    for(const [id,assignment] of [[a,'assigned'],[b,'claimed'],[c,'assigned']]){
      const r=row(v,id);
      assert.equal(r.project_id,id===c?q:p);
      assert.equal(r.project_title,id===c?'外传':'主线');
      assert.equal(r.task.title,'制作试玩包');
      assert.equal(r.task.assignment,assignment);
      assert.equal(r.task.due_date,id===c?'2031-04-22':null);
      assert.equal(r.task.assignee_id,bob);
      assert.equal(r.version,0);
    }
    assert.deepEqual(row(v,next).waits,['制作试玩包']);
  }
  console.log('通过 · 两台 Rust 设备按项目与任务编号回读，同名、无日期、指派和认领均只出现一次');

  const old=await local(laptop,a);
  const initial=await publicView();
  const calls=wire.calls;
  const laptopNote=privateData('笔记本今晚检查','2031-04-17');
  const phoneNote=privateData('手机明天回看','2031-04-18');
  const bNote=privateData('改派后仍保留');
  const aSaved=row(await save(laptop,old,laptopNote),a);
  assert.deepEqual(aSaved.private,laptopNote);
  assert.ok(aSaved.version>old.version);
  await reject(save(laptop,old,phoneNote),'conflict');
  await reject(save(laptop,{...aSaved,project_id:q},phoneNote),'input','missing','conflict');
  await reject(save(laptop,aSaved,{...phoneNote,date:'2031-02-29'}),'input');
  assert.deepEqual((await local(laptop,a)).private,laptopNote);
  assert.ok(!(await local(phone,a)).private.note);
  await save(phone,await local(phone,a),phoneNote);
  await save(laptop,await local(laptop,b),bNote);
  for(const patch of [{private:laptopNote},{note:marker},{steps:laptopNote.steps},{date:laptopNote.date},
    {progress:{note:marker}},{depends_on:[{title:marker}]},{internal_note:marker}]){
    await reject(laptop.change({op:'task_update',task_id:a,expected_version:old.task.version,
      status:'done',...patch}),'input');
    assert.equal(wire.calls,calls,'普通团队操作必须在发网前拒绝 '+Object.keys(patch)[0]);
  }
  assert.equal(wire.calls,calls,'保存本机备注不得发起网络操作');
  assert.deepEqual(await publicView(),initial);
  await laptop.snapshot();
  assert.deepEqual((await local(laptop,a)).private,laptopNote);
  assert.deepEqual((await local(phone,a)).private,phoneNote);
  console.log('通过 · 私人日期、步骤和备注按设备隔离，旧编辑及错误项目被拒绝，团队任务和动态完全不变');

  const completion=randomUUID();
  const sentView=await mark(laptop,await local(laptop,a),'done',completion);
  assert.deepEqual(row(sentView,a).pending,{request_id:completion,status:'done',state:'sent'});
  await laptop.snapshot();
  const shared=await phone.snapshot();
  const done=task(shared,a);
  assert.equal(done.status,'done');
  assert.equal(done.completed_by,bob);
  assert.ok(Number.isFinite(Date.parse(done.done_at))&&/(Z|\+00:00)$/.test(done.done_at));
  assert.equal(done.due_date,null);
  assert.equal(events(shared,a).length,1);
  assert.equal(events(shared,a)[0].actor_id,bob);
  assert.deepEqual((await local(phone,next)).waits,[]);
  assert.equal((await local(phone,next)).task.status,'todo');
  assert.ok(!(await local(laptop,a)).pending);
  await mark(phone,await local(phone,a),'todo');
  await phone.snapshot();
  await laptop.snapshot();
  const reopened=await laptop.snapshot();
  assert.equal(task(reopened,a).status,'todo');
  assert.equal(task(reopened,a).done_at,null);
  assert.equal(task(reopened,a).completed_by,null);
  assert.equal(events(reopened,a).length,2);
  assert.deepEqual((await local(laptop,next)).waits,['制作试玩包']);
  unique(await laptop.personal(),[a,b,c,next]);
  assert.deepEqual((await local(laptop,a)).private,laptopNote);
  const sent=wire.writes.find(r=>r.body.request_id===completion);
  assert.deepEqual(sent.body,{op:'task_update',request_id:completion,task_id:a,expected_version:old.task.version,status:'done'});
  await mark(laptop,old,'done',completion);
  assert.equal(wire.writes.filter(r=>r.body.request_id===completion).length,1);
  assert.equal(task(await publicView(),a).status,'todo','已重开的任务不能被旧点击再完成');
  const observer=await team.request('/v1/receipt',{session:owner,body:sent.body});
  assert.deepEqual(observer.body,{found:false},'另一位成员不能借同一请求号查询本人回执');
  console.log('通过 · 完成、依赖解除、重开和重复刷新同源，重开清除完成时间和完成人，私稿不随之改动');

  wire.offline=true;
  const bPending=await mark(laptop,await local(laptop,b),'done');
  const offline=row(bPending,b);
  assert.equal(offline.pending.state,'pending');
  assert.equal(offline.pending.status,'done');
  const offlineNote=privateData('离线也能安排','2031-04-19');
  await save(laptop,await local(laptop,c),offlineNote);
  await laptop.app.call({restart:true});
  assert.deepEqual((await local(laptop,b)).pending,offline.pending);
  assert.deepEqual((await local(laptop,c)).private,offlineNote);
  await checkMcp(ws,laptop.session,[p,q,a,b,c,next,offline.pending.request_id]);
  await team.change(owner,{op:'assign',task_id:b,expected_version:offline.task.version,assignee_id:other.member.id});
  wire.offline=false;
  const beforeRetry=wire.writes.length;
  await laptop.snapshot();
  const moved=await local(laptop,b);
  assert.equal(moved.assigned,false);
  assert.equal(moved.task,null);
  assert.deepEqual(moved.private,bNote);
  assert.equal(moved.pending.state,'conflict');
  await reject(queued(laptop,'retry_personal',moved),'conflict','input','missing');
  assert.equal(wire.writes.length,beforeRetry,'恢复时不得自动投递给新的负责人');
  const afterMove=await phone.snapshot();
  assert.equal(task(afterMove,b).assignee_id,other.member.id);
  assert.equal(task(afterMove,b).status,'todo');
  absent(await phone.personal(),b);
  await queued(laptop,'discard_personal',moved);
  assert.deepEqual((await local(laptop,b)).private,bNote);
  assert.ok(!(await local(laptop,b)).pending);
  console.log('通过 · 离线勾选与本机私稿经过重载仍在，改派后拒绝旧提交，旧负责人只保留私稿');

  // The service is unavailable, then a colleague writes a new revision
  // before the user presses retry. Re-read the team even without a UI refresh.
  await team.stopServer();
  const conflict=row(await mark(laptop,await local(laptop,a),'done'),a);
  assert.equal(conflict.pending.state,'pending');
  await team.startServer();
  await team.change(owner,{op:'task_update',task_id:a,expected_version:conflict.task.version,progress:'已更换试玩材料'});
  const writeCount=wire.writes.length;
  await reject(queued(laptop,'retry_personal',conflict),'conflict');
  await laptop.snapshot();
  const newer=await local(laptop,a);
  assert.equal(newer.pending.state,'conflict');
  assert.equal(newer.task.progress,'已更换试玩材料');
  assert.equal(newer.task.status,'todo');
  assert.equal(wire.writes.length,writeCount);
  await queued(laptop,'discard_personal',newer);
  console.log('通过 · 服务重启后同一负责人已有新进展，直接点重试也先核对版本');

  wire.offline=true;
  const pending=row(await mark(laptop,await local(laptop,c),'done'),c);
  const id=pending.pending.request_id;
  wire.offline=false;
  await laptop.snapshot();
  assert.equal((await local(laptop,c)).pending.state,'pending');
  assert.equal(wire.writes.filter(r=>r.body.request_id===id).length,0);
  assert.equal(task(await publicView(),c).status,'todo');
  wire.drop=id;
  const lost=await queued(laptop,'retry_personal',pending);
  assert.equal(row(lost,c).pending.state,'pending');
  assert.equal(wire.dropped,1);
  const afterDrop=await publicView();
  const delivered=task(afterDrop,c);
  assert.equal(delivered.status,'done');
  assert.equal(delivered.due_date,'2031-04-22');
  assert.equal(events(afterDrop,c).length,1);
  // A later team edit must survive reconnect. An observed status alone is
  // neither a receipt for our submission nor permission to send it again.
  await team.change(owner,{op:'task_update',task_id:c,expected_version:delivered.version,status:'todo'});
  const committed=await publicView();
  await laptop.app.call({restart:true});
  await laptop.snapshot();
  await laptop.snapshot();
  const recovered=await local(laptop,c);
  assert.equal(recovered.task.status,'todo');
  assert.equal(recovered.task.version,delivered.version+1);
  assert.ok(!recovered.pending);
  assert.deepEqual(recovered.private,offlineNote);
  await queued(laptop,'retry_personal',pending);
  assert.ok(wire.receipts.some(r=>r.body.request_id===id&&r.status===200));
  assert.equal(wire.writes.filter(r=>r.body.request_id===id).length,1);
  const posting=wire.writes.find(r=>r.body.request_id===id).body;
  for(const r of wire.receipts.filter(r=>r.body.request_id===id))
    assert.deepEqual(r.body,posting,'查回执只能发送原团队请求');
  assert.deepEqual(await publicView(),committed);
  console.log('通过 · 真实提交后丢失 HTTP 回执，重连能查到原回执，重复重试不会覆盖他人随后的重开');

  wire.offline=true;
  const held=row(await mark(laptop,await local(laptop,a),'done'),a);
  wire.offline=false;
  const originalEpoch=laptop.session.epoch;
  await laptop.call('logout');
  await laptop.login('carol');
  assert.equal(laptop.session.member_id,other.member.id);
  await reject(laptop.app.call({action:'personal',epoch:originalEpoch}),'account');
  assert.equal((await laptop.personal()).rows.length,0);
  await laptop.snapshot();
  assertPublic(await laptop.personal());
  assert.ok((await local(laptop,b)).assigned);
  await reject(laptop.app.call({action:'save_personal',epoch:originalEpoch,...ref(offline),
    expected_version:offline.version,private:laptopNote}),'account');
  await reject(laptop.app.call({action:'mark_personal',epoch:originalEpoch,...ref(offline),
    expected_version:offline.task.version,status:'done',request_id:randomUUID()}),'account');
  await reject(queued(laptop,'retry_personal',held),'account','input','missing','conflict');
  assert.equal(task(await publicView(),a).status,'todo');
  await laptop.call('logout');
  await laptop.login('bob');
  assert.equal((await laptop.personal()).rows.length,0);
  await laptop.snapshot();
  const previous=await local(laptop,a);
  assert.equal(previous.pending.state,'other_session');
  await reject(queued(laptop,'retry_personal',previous),'account','conflict','input');
  assert.equal(wire.writes.filter(r=>r.body.request_id===held.pending.request_id).length,0);
  await queued(laptop,'discard_personal',previous);
  assert.deepEqual((await local(laptop,a)).private,laptopNote);
  assert.ok(team.revoke(laptop.app.grant));
  await reject(laptop.snapshot(),'expired','forbidden');
  await reject(laptop.personal(),'account','expired');
  assert.equal((await laptop.app.call({action:'status'})).signed_in,false);
  await phone.snapshot();
  assert.deepEqual((await local(phone,a)).private,phoneNote);
  await laptop.close();
  laptop=await device(laptopName);
  assert.equal((await laptop.personal()).rows.length,0);
  await laptop.snapshot();
  assert.deepEqual((await local(laptop,a)).private,laptopNote);
  assert.deepEqual((await local(laptop,b)).private,bNote);
  assert.deepEqual((await local(laptop,c)).private,offlineNote);
  assert.equal(wire.leaks,0);
  assert.deepEqual(await publicView(),committed);
  console.log('通过 · 换号不可读旧私稿、过期身份无法重试，撤权后另一端仍独立，原设备进程重开可找回私稿');
  console.log('隔离样例',JSON.stringify({team_id:laptop.session.team_id,projects:[p,q],assigned:a,claimed:b,recovered:c}));
}finally{
  await Promise.allSettled([...clients].map(c=>c.close()));
  await routed?.closeRelay();
  await team.close();
}
