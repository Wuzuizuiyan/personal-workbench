// Chromium renders the actual desktop HTML, CSS and views. The Tauri call
// transport is replaced by a Rust test process with an isolated in-memory vault.
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {fileURLToPath} from 'node:url';
import {join} from 'node:path';
import assert from 'node:assert/strict';
import {desktop} from './team-desktop-fixture.mjs';
const {chromium}=createRequire(import.meta.url)('playwright');
const ui=fileURLToPath(new URL('../src-ui/',import.meta.url));
const html=readFileSync(join(ui,'index.html'),'utf8');

export const browserForTeam=()=>chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined});
export async function teamPage(browser,t,user,options={}) {
  const client=options.client??await desktop(t,user,undefined,{device:options.device});
  const page=await browser.newPage({timezoneId:'Asia/Shanghai',reducedMotion:'reduce',viewport:options.viewport||{width:1240,height:830}});
  page.setDefaultTimeout(6500);
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  page.on('console',e=>{if(e.type()==='error' && !e.text().includes('Failed to load resource'))errors.push(e.text());});
  await page.exposeFunction('teamInvoke',async(name,args={})=>{
    if(name==='workspace_team'){
      const request=args.request;
      // The renderer must not choose paths or invoke fixture-only actions.
      for(const field of ['test_file','agent_call','restart','stop'])
        assert.ok(!Object.hasOwn(request,field),'页面请求包含测试操作 '+field);
      if(['pick_attachment','save_attachment'].includes(request.action)){
        const selection=options.files?.[request.action];
        if(selection){
          assert.ok(!/[\\/:]/.test(selection)&&!['.','..'].includes(selection));
          return client.invoke({...request,test_file:selection});
        }
      }
      return client.invoke(request);
    }
    if(options.personal)return {ok:await options.personal(name,args)};
    if(['list_projects','list_boards','list_decisions'].includes(name))return {ok:[]};
    if(name==='set_setting'||name==='get_setting')return {ok:null};
    errors.push('意外调用 '+name);
    return {error:{code:'unsupported',message:'未模拟 '+name}};
  });
  try {
    await page.setContent(html.replace(/<link\b[^>]*>|<script\b[^>]*><\/script>/g,''));
    for(const [,css] of html.matchAll(/<link rel="stylesheet" href="([^"]+)">/g))
      await page.addStyleTag({path:join(ui,css)});
    await page.evaluate(()=>{
      window.__TAURI__={core:{invoke:async(name,args)=>{
        const r=await window.teamInvoke(name,args);
        if(r.error)throw r.error;
        return r.ok;
      }}};
    });
    for(const [,src] of html.matchAll(/<script src="([^"]+)">/g))await page.addScriptTag({path:join(ui,src)});
    await page.evaluate(async()=>{
      document.querySelectorAll('[data-ico]').forEach(el=>{el.innerHTML=ICO[el.dataset.ico]||'';});
      document.querySelectorAll('.nav[data-view]').forEach(b=>b.onclick=()=>App.switchView(b.dataset.view));
      Views.team.init();
      await App.switchView('team');
    });
  } catch(error) {await client.close(); await page.close();throw error;}
  const el=s=>page.locator(s);
  const act=(name,id)=>el('[data-team="'+name+'"]'+(id?'[data-id="'+id+'"]':''));
  const click=(name,id)=>act(name,id).first().click();
  const fill=async values=>{
    for(const [name,value] of Object.entries(values)){
      const input=el('.team-dialog [name="'+name+'"]');
      if(await input.evaluate(e=>e.tagName)==='SELECT')await input.selectOption(value);
      else await input.fill(value);
    }
  };
  async function submit(){
    await el('.team-dialog button[type="submit"]').click();
    await el('.team-dialog').waitFor({state:'detached'});
    await el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
  }
  async function login(name=user){
    client.as(name);
    await el('#team-connect input').fill(t.origin);
    await el('#team-connect button').click();
    await act('signin').waitFor();
    await click('signin');
    await el('.team-header').waitFor();
    return page.evaluate(()=>TeamDesk.session);
  }
  const reload=()=>page.evaluate(()=>App.renderView('team'));
  const state=()=>page.evaluate(()=>TeamDesk.data);
  const fit=async()=>{
    const clipped=await page.evaluate(()=>[...document.querySelectorAll(
      '#team-desk,.team-row,.team-objective,.team-center,.team-intro,.team-dialog,.team-dialog form,.team-fields,.team-tabs,.team-header,.team-side,.team-page .team-line'
    )].filter(el=>el.clientWidth&&el.scrollWidth>el.clientWidth+2).map(el=>el.className));
    assert.deepEqual(clipped,[]);
  };
  return {client,page,errors,el,act,click,fill,submit,login,reload,state,fit,close:async()=>{
    await page.close();
    await client.close();
  }};
}
