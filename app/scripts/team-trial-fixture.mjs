// All identities, statements and trial artifacts are synthetic. Only the local
// test portal signs in a member. The owner uses a separate, probed workspace
// with the development entry and the host's client provider, never user grants.
import assert from 'node:assert/strict';
import {createHash,randomUUID} from 'node:crypto';
import {basename,dirname,join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {constants,copyFileSync,readFileSync} from 'node:fs';
import {isolatedSessions} from '../../plugins/workflow/test/run-client.mjs';
import {isolatedWorkspace} from './isolation.mjs';
import {defaultTeamExe} from './team-fixture.mjs';
import {personalFixture} from './team-personal-fixture.mjs';

export const digest=bytes=>createHash('sha256').update(bytes).digest('hex');
export const one=(items,msg)=>{assert.equal(items.length,1,msg);return items[0];};
export const item=(items,id)=>one(items.filter(t=>t.id===id),'缺少唯一条目 '+id);
export const record=(label,data)=>console.log(label+' '+JSON.stringify(data));

export function workspaces(t){
  const exe=join(t.sandbox,'workbench.exe');
  copyFileSync(process.env.WORKBENCH_MCP_TEST_BIN||join(dirname(defaultTeamExe),'workbench.exe'),exe,constants.COPYFILE_EXCL);
  const ws=isolatedWorkspace(join(basename(t.sandbox),'maker-'));
  assert.equal(dirname(ws.root),t.sandbox);
  // The workflow fixture creates its own fresh directory. Nest it in the
  // same disposable root; the environment of the desktop bridge is unchanged.
  const old={TEMP:process.env.TEMP,TMP:process.env.TMP,TMPDIR:process.env.TMPDIR};
  try{
    for(const k of Object.keys(old))process.env[k]=t.sandbox;
    return {exe,ws,owner:isolatedSessions(exe)};
  }finally{
    for(const [k,v] of Object.entries(old))if(v===undefined)delete process.env[k];else process.env[k]=v;
  }
}

// The desktop's unrelated widgets use the existing synthetic responses.
// Bob's personal task and focus rows are actually stored by the MCP program.
export function makerPersonal(ws,call){
  const basic=personalFixture('',true);
  let queue=Promise.resolve();
  function invoke(name,args){
    const next=queue.then(()=>call(name,args));
    queue=next.catch(()=>{});
    return next;
  }
  const personal=(name,p={})=>name==='get_work_focus'?
    invoke(name,{date:p.date,days:p.days,include_overdue:p.includeOverdue,project_id:p.projectId}):
    basic.personal(name,p);
  return {personal,call:invoke,today:basic.today,device:basename(ws.root)};
}

// A deterministic, inert onboarding sample. No JavaScript, external assets,
// form submission or browser storage. CSS reveals the first workspace after
// the primary control is selected. The case number varies on each run.
export function trialBuild(){
  const caseNo=randomUUID().slice(0,12);
  const version='1.1-'+caseNo;
  const filename='首次启动-'+caseNo+'.html';
  const bytes=Buffer.from(`<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; base-uri 'none'">
<title>便笺板 · 首次使用</title><style>
body{background:#f2f4ec;color:#142c2b;font:17px system-ui;margin:10vh auto;max-width:560px}
main{background:white;padding:36px;border:1px solid #b6cec9;border-radius:20px}
a{display:inline-block;color:white;background:#046159;padding:12px 18px;border-radius:12px;text-decoration:none}
#workspace{display:none}#workspace:target{display:block}#workspace:target+section{display:none}
small{color:#346057}</style><main><small>便笺板 · <output>${version}</output></small>
<section id="workspace"><h1>我的第一块空白便笺板</h1><p>还没有便笺。你可以直接开始。</p></section>
<section><h1>欢迎使用便笺板</h1><p>首次使用，无需登录。</p><a href="#workspace">开始试用</a></section></main></html>`);
  return {caseNo,version,filename,bytes,sha256:digest(bytes)};
}

// Never open arbitrary published content. Only this test's own reviewed
// artifact may render. The browser has no network, scripts or desktop bridge.
export async function observe(browser,path,approved,file){
  const got=readFileSync(path);
  assert.ok(got.equals(approved.bytes),'下载件不等于本次受控样本，停止打开');
  assert.equal(digest(got),file.sha256);
  assert.equal(got.length,file.size);
  const ctx=await browser.newContext({javaScriptEnabled:false,offline:true,serviceWorkers:'block',
    acceptDownloads:false,viewport:{width:900,height:630}});
  try{
    const page=await ctx.newPage();
    page.setDefaultTimeout(6000);
    const outgoing=[];
    const local=pathToFileURL(path).href;
    await ctx.route('**/*',route=>{
      if(route.request().url()===local)return route.continue();
      outgoing.push(route.request().resourceType());
      return route.abort();
    });
    await page.goto(local);
    const version=await page.locator('output').innerText();
    const before=await page.getByRole('heading').innerText();
    const primary=page.getByRole('link');
    assert.equal(await primary.count(),1);
    const action=await primary.innerText();
    assert.equal(await page.locator('input,form').count(),0);
    await primary.click();
    await page.locator('#workspace').waitFor();
    const after=await page.getByRole('heading').innerText();
    assert.notEqual(before,after);
    assert.ok(page.url().endsWith('#workspace'));
    assert.equal(version,approved.version);
    assert.deepEqual(outgoing,[]);
    return {version,before,action,after,external:outgoing.length,bytes:got.length,sha256:digest(got)};
  }finally{await ctx.close();}
}

// The active login signs the grant in the desktop UI. The Rust test bridge
// accepts JSON-RPC calls for that exact grant without returning its token.
export function delegated(client,grant,forbidden){
  const calls=[];
  let seq=0;
  const invoke=async (name,args={},denied=false)=>{
    const response=await client.call({agent_call:grant.id,rpc:{jsonrpc:'2.0',id:++seq,
      method:'tools/call',params:{name,arguments:args}}});
    assert.equal(response.id,seq);
    for(const marker of forbidden)assert.ok(!JSON.stringify(response).includes(marker),'私稿进入代理响应');
    const rejected=!!response.result?.isError||!!response.error;
    assert.equal(rejected,denied,name+' '+(args.change?.op||'')+' 权限结果不符');
    const data=response.error||JSON.parse(response.result.content.find(c=>c.type==='text').text);
    calls.push({name,operation:args.change?.op,kind:args.change?.kind,request:args.change?.request_id,
      target:data.material_id||data.task_id,denied:rejected,code:data.code});
    return data;
  };
  return {calls,snapshot:(denied=false)=>invoke('team_snapshot',{},denied),
    change:(fields,denied=false)=>invoke('team_change',{change:{request_id:randomUUID(),...fields}},denied)};
}
