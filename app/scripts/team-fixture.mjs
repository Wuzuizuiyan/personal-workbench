// Shared, loopback-only OAuth provider and isolated Rust team server.
// No requests to a real forum. No browser credentials or persistent secrets.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {randomBytes,randomUUID,createHash} from 'node:crypto';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {readFileSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {basename,dirname,join,resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {isolatedWorkspace} from './isolation.mjs';

export const defaultTeamExe=process.env.WORKBENCH_TEAM_TEST_BINARY||fileURLToPath(new URL('../team-server/target/debug/workbench-team-server'+(process.platform==='win32'?'.exe':''),import.meta.url));
export const callbackURI='http://127.0.0.1:48736/workbench-team/callback';
const random=()=>randomBytes(32).toString('base64url');
const digest=v=>createHash('sha256').update(v).digest('base64url');
const accountNames={alice:'测试甲',bob:'测试乙',carol:'测试丙'};
const requestOptions=()=>({redirect:'manual',signal:AbortSignal.timeout(10000)});

// The browser adapter selects just one synthetic forum identity per visit.
// The forum validates the actual client, redirect, scope and PKCE exchange.
export async function startForum(){
  const client_id='test-workbench',client_secret=random();
  const codes=new Map(),tokens=new Map(),grants=new Map();
  const pendingStatus=new Map();
  const stats={authorize:0,token:0,userinfo:0,status:0};
  let offline=false,origin;
  const server=createServer(async(req,res)=>{
    function reply(status,value){
      res.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'});
      res.end(JSON.stringify(value));
    }
    const invalid=()=>reply(400,{error:'invalid_request'});
    const reject=()=>reply(401,{error:'invalid_grant'});
    try {
      const url=new URL(req.url,origin);
      if(offline)return reply(503,{error:'temporarily_unavailable'});
      if(url.pathname==='/oauth/authorize'&&req.method==='GET'){
        stats.authorize++;
        const p=url.searchParams;
        const user=req.headers['x-fixture-user'];
        if(!user||!/^[a-z][a-z0-9_-]{0,48}$/i.test(user))return reject();
        for(const [k,v] of Object.entries({response_type:'code',scope:'profile',client_id,
          redirect_uri:callbackURI,code_challenge_method:'S256'})){
          if(p.getAll(k).length!==1||p.get(k)!==v)return invalid();
        }
        const challenge=p.get('code_challenge'),state=p.get('state');
        if(!state||p.getAll('state').length!==1||p.getAll('code_challenge').length!==1||
          !/^[A-Za-z0-9_-]{43}$/.test(challenge)||p.has('client_secret')||p.has('code_verifier'))return invalid();
        const profile={sub:'test-'+user,preferred_username:user,name:accountNames[user]||'成员 '+user,grant_id:randomUUID()};
        const code=random();
        grants.set(profile.grant_id,profile);
        codes.set(code,{challenge,profile});
        const redirect=new URL(callbackURI);
        redirect.search=new URLSearchParams({code,state}).toString();
        res.writeHead(302,{Location:redirect.href,'Cache-Control':'no-store'});
        return res.end();
      }
      if(url.pathname==='/oauth/userinfo'&&req.method==='GET'){
        stats.userinfo++;
        const token=/^Bearer (\S+)$/.exec(req.headers.authorization||'')?.[1];
        const profile=tokens.get(token);
        return profile&&grants.has(profile.grant_id)?reply(200,profile):reject();
      }
      if(req.method!=='POST'||!req.headers['content-type']?.startsWith('application/x-www-form-urlencoded'))return invalid();
      let body='';
      for await(const chunk of req){
        body+=chunk;
        if(body.length>16384)return invalid();
      }
      const p=new URLSearchParams(body);
      if(p.get('client_id')!==client_id||p.get('client_secret')!==client_secret)return reject();
      if(url.pathname==='/oauth/token'){
        stats.token++;
        if(p.get('grant_type')!=='authorization_code'||p.get('redirect_uri')!==callbackURI)return invalid();
        const code=p.get('code'),verifier=p.get('code_verifier')||'';
        const ticket=codes.get(code);
        if(!ticket)return reject();
        codes.delete(code);
        if(!/^[A-Za-z0-9._~-]{43,128}$/.test(verifier)||digest(verifier)!==ticket.challenge||
          !grants.has(ticket.profile.grant_id))return reject();
        const access_token=random();
        tokens.set(access_token,ticket.profile);
        return reply(200,{access_token,token_type:'Bearer',scope:'profile',expires_in:3600});
      }
      if(url.pathname==='/oauth/session-status'){
        stats.status++;
        const profile=grants.get(p.get('grant_id'));
        const active=!!profile&&profile.sub===p.get('sub');
        const hold=pendingStatus.get(p.get('grant_id'));
        if(hold){
          pendingStatus.delete(p.get('grant_id'));
          hold.enter();
          await hold.wait;
        }
        return reply(200,{active});
      }
      reply(404,{error:'not_found'});
    }catch{if(!res.headersSent)invalid();else res.destroy();}
  });
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  origin='http://127.0.0.1:'+server.address().port;
  async function authorize(url,user='alice',{follow=true}={}){
    const from=new URL(url);
    assert.ok(from.origin===origin&&from.pathname==='/oauth/authorize','只允许访问当前回环测试论坛');
    const response=await fetch(from,{...requestOptions(),headers:{'x-fixture-user':user}});
    assert.equal(response.status,302,'模拟论坛未签发授权码');
    const callback=new URL(response.headers.get('location'));
    assert.equal(callback.origin+callback.pathname,callbackURI);
    assert.ok(callback.searchParams.get('state')===from.searchParams.get('state'),'授权 state 已变化');
    const code=callback.searchParams.get('code');
    const grant_id=codes.get(code).profile.grant_id;
    const data={callback:callback.href,grant_id,code};
    if(!follow)return {...data,status:response.status,body:''};
    const result=await fetch(callback,requestOptions());
    return {...data,status:result.status,body:await result.text()};
  }
  async function issue(user){
    const verifier=random(),state=random();
    const params=new URLSearchParams({response_type:'code',scope:'profile',client_id,redirect_uri:callbackURI,
      code_challenge_method:'S256',code_challenge:digest(verifier),state});
    const {code,grant_id}=await authorize(origin+'/oauth/authorize?'+params,user,{follow:false});
    return {code,verifier,grant_id};
  }
  // Hold a single response to reproduce a logout after the forum's decision
  // and before the Rust service can write. There is no timing-based race.
  function pauseStatus(session){
    const id=session.grant_id||session;
    assert.ok(grants.has(id)&&!pendingStatus.has(id));
    let enter,release;
    const wait=new Promise(resolve=>{release=resolve;});
    const reached=new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>reject(Error('论坛未收到要暂停的状态核对')),3500);
      enter=()=>{clearTimeout(timer);resolve();};
    });
    pendingStatus.set(id,{wait,enter});
    return {reached,release};
  }
  return {origin,client_id,client_secret,stats,authorize,issue,pauseStatus,
    offline:(value=true)=>{offline=value;},
    revoke:session=>grants.delete(session?.grant_id||session),
    close:async()=>{
      const done=once(server,'close');
      server.close();
      server.closeAllConnections();
      await done;
    }};
}

// Restart retains the same temporary database and port. A failed startup,
// assertion or normal shutdown must never leave the child process running.
export async function startTeam(executable=process.env.WORKBENCH_TEAM_SERVER_TEST_BIN||defaultTeamExe,{allowedSubs}={}){
  const exe=resolve(executable);
  const binary=readFileSync(exe);
  for(const name of ['WORKBENCH_TEAM_DB','WORKBENCH_TEAM_BIND','WORKBENCH_FORUM_ORIGIN'])
    assert.ok(binary.includes(name),'目标不是支持隔离的团队服务 · '+name);
  const forum=await startForum();
  const ws=isolatedWorkspace('wb-team-fixture-');
  const copy=join(ws.root,'team-server'+(process.platform==='win32'?'.exe':''));
  const env={...ws.env};
  for(const key of Object.keys(env)){
    if(/^(WORKBENCH_|HTTP_PROXY$|HTTPS_PROXY$|ALL_PROXY$)/i.test(key))delete env[key];
  }
  Object.assign(env,{WORKBENCH_TEAM_DB:join(ws.root,'team.db'),WORKBENCH_TEAM_NAME:'隔离试用小组',
    WORKBENCH_TEAM_BIND:'127.0.0.1:0',WORKBENCH_FORUM_ORIGIN:forum.origin,
    WORKBENCH_FORUM_CLIENT_ID:forum.client_id,WORKBENCH_FORUM_CLIENT_SECRET:forum.client_secret,NO_PROXY:'127.0.0.1'});
  if(allowedSubs)env.WORKBENCH_TEAM_ALLOWED_SUBS=allowedSubs.join(',');
  let child,exited,origin,closed=false;
  function terminate(){if(child&&child.exitCode===null)child.kill();}
  process.once('exit',terminate);
  async function stopServer(){
    if(!child)return;
    terminate();
    await exited;
    child=undefined;
  }
  async function startServer(){
    assert.ok(!closed&&!child,'服务已经启动或夹具已经关闭');
    child=spawn(copy,[],{env,cwd:ws.root,windowsHide:true,stdio:['ignore','pipe','pipe']});
    exited=new Promise(done=>child.once('close',done));
    child.stderr.resume();
    const lines=createInterface({input:child.stdout,crlfDelay:Infinity});
    let timer;
    try{
      const port=await new Promise((ready,reject)=>{
        timer=setTimeout(()=>reject(Error('隔离团队服务启动超时')),15000);
        child.once('error',reject);
        child.once('close',code=>reject(Error('隔离团队服务退出 '+code)));
        lines.on('line',line=>{
          const match=/^workbench-team-server http:\/\/127\.0\.0\.1:(\d+)$/.exec(line.trim());
          if(match)ready(match[1]);
        });
      });
      if(origin)assert.equal(origin,'http://127.0.0.1:'+port,'重启后地址发生变化');
      origin='http://127.0.0.1:'+port;
      env.WORKBENCH_TEAM_BIND='127.0.0.1:'+port;
      return origin;
    }finally{clearTimeout(timer);}
  }
  async function close(){
    if(closed)return;
    closed=true;
    await stopServer();
    process.removeListener('exit',terminate);
    await forum.close();
    const root=resolve(ws.root);
    assert.equal(dirname(root),resolve(tmpdir()));
    assert.match(basename(root),/^wb-team-fixture-[\w-]+$/);
    rmSync(root,{recursive:true,force:true,maxRetries:4,retryDelay:100});
  }
  try{
    // Pin the tested build even if another contributor recompiles on Windows.
    writeFileSync(copy,binary,{flag:'wx',mode:0o700});
    await startServer();
  }catch(e){await close();throw e;}
  async function request(path,{method,session,body}={}){
    const url=new URL(path,origin);
    assert.ok(url.origin===origin&&url.pathname.startsWith('/v1/'),'仅回环测试团队服务可接收测试令牌');
    const headers={};
    if(session)headers.authorization='Bearer '+(session.session_token||session);
    if(body!==undefined)headers['content-type']='application/json';
    const result=await fetch(url,{...requestOptions(),headers,method:method||(body===undefined?'GET':'POST'),
      body:body===undefined?undefined:JSON.stringify(body)});
    const raw=await result.text();
    let value;
    try{value=JSON.parse(raw);}catch{throw Error('团队接口未返回 JSON '+path+' '+result.status);}
    return {status:result.status,body:value};
  }
  async function ok(path,params){
    const result=await request(path,params);
    if(result.status<200||result.status>=300)throw Error(path+' '+result.status+' '+result.body?.code);
    return result.body;
  }
  async function login(user){
    const {grant_id,code,verifier}=await forum.issue(user);
    return {...await ok('/v1/login',{body:{code,verifier}}),grant_id};
  }
  return {origin,forum,request,login,close,sandbox:ws.root,startServer,stopServer,authorize:forum.authorize,
    issue:forum.issue,offline:forum.offline,revoke:forum.revoke,
    members:()=>Promise.all(['alice','bob','carol'].map(login)),
    snapshot:session=>ok('/v1/snapshot',{session}),
    logout:session=>ok('/v1/logout',{session,body:{}}),
    change:(session,body)=>ok('/v1/change',{session,body:{request_id:randomUUID(),...body}})};
}
