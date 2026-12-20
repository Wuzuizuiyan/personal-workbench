// Uses the Rust test executable's isolated vault. It cannot enroll the
// user's desktop, access the production forum or run the normal program.
import {spawn} from 'node:child_process';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {once} from 'node:events';
import assert from 'node:assert/strict';
import {basename,dirname,join,resolve} from 'node:path';
import {copyFileSync,constants} from 'node:fs';
import {tmpdir} from 'node:os';
import {randomUUID} from 'node:crypto';

// Let Cargo relink its own test target while this isolated copy is running.
const copies=new WeakMap();
const sourceTeams=new WeakMap();
function pin(t, binary){
  t=sourceTeams.get(t)||t;
  if(copies.has(t))return copies.get(t);
  const parent=resolve(t.sandbox);
  assert.equal(dirname(parent),resolve(tmpdir()));
  assert.match(basename(parent),/^wb-team-fixture-[\w-]+$/);
  const path=join(parent,basename(binary));
  copyFileSync(resolve(binary),path,constants.COPYFILE_EXCL);
  copies.set(t,path);
  return path;
}

export async function desktop(t,user,binary=process.env.WORKBENCH_DESKTOP_TEST_BIN,{device=randomUUID()}={}) {
  assert.match(basename(binary||''),/^workbench_lib-[a-z0-9]+(\.exe)?$/i,'请指定桌面库测试程序');
  assert.equal(new URL(t.origin).hostname,'127.0.0.1');
  assert.match(device,/^[A-Za-z0-9_-]{1,64}$/);
  const env={...process.env,WORKBENCH_TEAM_TEST:'local-fixtures',
    WORKBENCH_TEAM_TEST_ROOT:t.sandbox,WORKBENCH_TEAM_TEST_DEVICE:device};
  const child=spawn(pin(t,binary),['--exact','team::bridge::isolated_client','--ignored','--nocapture','--test-threads=1'],
    {windowsHide:true,stdio:['pipe','pipe','inherit'],env});
  const closed=once(child,'close');
  const lines=createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]();
  const events=[];
  async function read() {
    const timer=setTimeout(()=>child.kill(),20000);
    try {
      while(true){
        const {value,done}=await lines.next();
        assert.ok(!done,'桌面测试进程意外中断');
        const i=value.indexOf('WB_TEAM ');
        if(i>=0)return JSON.parse(value.slice(i+8));
      }
    } finally {clearTimeout(timer);}
  }
  let sequence=Promise.resolve(),grant,account=user;
  assert.ok((await read()).ready);
  function invoke(request) {
    const operation=sequence.then(async()=>{
      child.stdin.write(JSON.stringify(request)+'\n');
      let msg=await read();
      if(msg.authorize){
        const step=await t.authorize(msg.authorize,account);
        assert.equal(step.status,200);
        grant=step.grant_id;
        msg=await read();
      }
      const response=JSON.stringify(msg);
      assert.ok(!/session_token|code_verifier|client_secret|access_token|agent_token/.test(response),
        '桌面响应不得包含会话凭据');
      if(!request.agent_call)assert.ok(!response.includes('"content_base64"'),'附件字节不能进入页面');
      events.push({request,response:msg});
      return msg;
    });
    sequence=operation.catch(()=>{});
    return operation;
  }
  async function call(request){
    const msg=await invoke(request);
    if(msg.error)throw Object.assign(new Error(msg.error.message),msg.error);
    return msg.ok;
  }
  async function login(name=account){
    account=name;
    const server=t.origin;
    const expected=await call({action:'inspect',server});
    return call({action:'login',server,expected});
  }
  async function close(){
    if(!child.stdin.destroyed)child.stdin.end('{"stop":true}\n');
    const timer=setTimeout(()=>child.kill(),2000);
    try {await closed;} finally{clearTimeout(timer);}
  }
  return {call,invoke,login,events,get grant(){return grant;},as(name){account=name;},close};
}

// Disconnect the desktop without interrupting the owner's independent
// connection. For one request, drop only the reply after a real server commit.
export async function relay(team,marker) {
  assert.equal(new URL(team.origin).hostname,'127.0.0.1');
  const wire={offline:false,drop:null,dropped:0,calls:0,writes:[],receipts:[],leaks:0};
  const server=createServer(async(req,res)=>{
    try {
      wire.calls++;
      if(!/^\/v1\/(forum|login|snapshot|change|receipt|material|logout)$/.test(req.url))return res.destroy();
      let raw='';
      req.setEncoding('utf8');
      for await(const chunk of req)raw+=chunk;
      if(marker&&(raw.includes(marker)||JSON.stringify(req.headers).includes(marker)))wire.leaks++;
      if(wire.offline)return res.destroy();
      const headers={'content-type':'application/json'};
      if(req.headers.authorization)headers.authorization=req.headers.authorization;
      const reply=await fetch(team.origin+req.url,{method:req.method,headers,body:raw||undefined,
        redirect:'error',signal:AbortSignal.timeout(8000)});
      const bytes=await reply.text();
      if(req.url==='/v1/change'||req.url==='/v1/receipt'){
        const body=JSON.parse(raw);
        const mutation=req.url==='/v1/change';
        (mutation?wire.writes:wire.receipts).push({body,status:reply.status});
        if(mutation&&reply.ok&&(wire.drop===true||wire.drop===body.request_id)){
          wire.dropped++;
          wire.drop=null;
          return res.destroy();
        }
      }
      res.writeHead(reply.status,{'content-type':'application/json','cache-control':'no-store'});
      res.end(bytes);
    }catch{res.destroy();}
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const routed={...team,origin:'http://127.0.0.1:'+server.address().port,wire,
    async closeRelay(){
      const done=once(server,'close');
      server.close();
      server.closeAllConnections();
      await done;
    }};
  // Direct and delayed clients in a single trial share one pinned build.
  sourceTeams.set(routed,team);
  return routed;
}

// Use only the ignored test entry point, a loopback service and the grant
// issued by that fixture. Do not open a real OS vault or log a credential.
export async function agentMcp(t,delegation,binary=process.env.WORKBENCH_DESKTOP_TEST_BIN){
  assert.match(basename(binary||''),/^workbench_lib-[a-z0-9]+(\.exe)?$/i);
  assert.match(t.origin,/^http:\/\/127\.0\.0\.1:\d+$/);
  assert.ok(delegation.agent_token&&delegation.grant?.id);
  const env={...process.env,WORKBENCH_TEAM_TEST:'local-fixtures',WORKBENCH_TEAM_TEST_SERVER:t.origin,
    WORKBENCH_TEAM_TEST_TOKEN:delegation.agent_token,WORKBENCH_TEAM_TEST_GRANT:delegation.grant.id};
  const child=spawn(pin(t,binary),['--exact','team::bridge::isolated_mcp','--ignored','--nocapture','--test-threads=1'],
    {cwd:t.sandbox,windowsHide:true,stdio:['pipe','pipe','pipe'],env});
  const closed=once(child,'close');
  const lines=createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]();
  const secrets=[delegation.agent_token,t.forum.client_secret];
  let logged=false,stderrTail='',seq=0;
  child.stderr.setEncoding('utf8');
  child.stderr.on('data',chunk=>{
    const msg=stderrTail+chunk;
    if(secrets.some(s=>msg.includes(s)))logged=true;
    stderrTail=msg.slice(-128);
  });
  const send=data=>child.stdin.write(JSON.stringify({jsonrpc:'2.0',...data})+'\n');
  async function rpc(method,params={}){
    const id=++seq;
    send({method,params,id});
    const timer=setTimeout(()=>child.kill(),20000);
    try{
      for(;;){
        const {value,done}=await lines.next();
        assert.ok(!done,'独立团队 MCP 未返回 '+method);
        assert.ok(!secrets.some(s=>value.includes(s)),'MCP 响应泄露凭据');
        const start=value.indexOf('{');
        if(start<0)continue;
        const response=JSON.parse(value.slice(start));
        if(response.id===id)return response;
      }
    }finally{clearTimeout(timer);}
  }
  async function close(){
    child.stdin.end();
    const timer=setTimeout(()=>child.kill(),2000);
    try{await closed;}finally{clearTimeout(timer);}
    assert.ok(!logged,'独立 MCP 不应在诊断中输出凭据');
  }
  try{
    const init=await rpc('initialize',{protocolVersion:'2025-06-18',capabilities:{},
      clientInfo:{name:'isolated-agent-client',version:'1'}});
    assert.ok(init.result?.serverInfo,'独立团队 MCP 未完成初始化');
    send({method:'notifications/initialized'});
    return {rpc,close};
  }catch(e){await close();throw e;}
}
