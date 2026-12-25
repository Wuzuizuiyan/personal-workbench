// Test-only adapter for reconnecting to the same probed workspace. The CLI
// requires a user-approved plugin. Here Node loads the development entry point
// and the real MCP host stores runs under its public "client" provider instead.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {createInterface} from 'node:readline';
import {invoke} from '../entry.mjs';
import {isolated} from './isolated.mjs';

const read=name=>readFileSync(new URL('../'+name,import.meta.url),'utf8');
const {extension}=JSON.parse(read('manifest.json'));
const assets=Object.fromEntries(extension.assets.map(name=>[name,read(name)]));
const routes={list_runs:'desktop_query',read_run:'desktop_query',start_run:'desktop_action',append_run:'desktop_action'};

export function isolatedSessions(executable) {
  const {exe,root,env}=isolated(executable);
  return async function session(name,run,settings={}) {
    const child=spawn(exe,['--mcp'],{cwd:root,env,windowsHide:true,stdio:['pipe','pipe','inherit']});
    const closed=once(child,'close');
    const lines=createInterface({input:child.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]();
    let seq=0;
    const send=msg=>child.stdin.write(JSON.stringify({jsonrpc:'2.0',...msg})+'\n');
    async function request(method,params) {
      const id=++seq;
      const timer=setTimeout(()=>child.kill(),30000);
      try {
        send({id,method,params});
        for(;;) {
          const line=await lines.next();
          assert.ok(!line.done,'MCP 连接中断或超时 · '+method);
          const response=JSON.parse(line.value);
          if(response.id!==id)continue;
          assert.equal(response.error,undefined,response.error?.message);
          return response.result;
        }
      } finally {clearTimeout(timer);}
    }
    try {
      await request('initialize',{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name,version:'1'}});
      send({method:'notifications/initialized'});
      const tools=new Set((await request('tools/list',{})).tools.map(t=>t.name));
      const writes=[];
      async function call(action,params) {
        const tool=routes[action]||action;
        assert.ok(tools.has(tool),tool);
        if(extension.write.includes(action))writes.push(action);
        const response=await request('tools/call',{name:tool,arguments:routes[action]?{action,params}:params});
        const plain=response.content.find(c=>c.type==='text')?.text;
        if(response.isError)throw Error(action+' · '+plain);
        const value=response.structuredContent??JSON.parse(plain);
        return routes[action]?value.result:value;
      }
      const port={provider:'client',call,settings,supports:action=>Object.hasOwn(routes,action),
        read:async uri=>(await request('resources/read',{uri})).contents[0].text};
      const plugin=(action,params,transport=call)=>invoke({...port,call:transport},assets,action,params);
      return await run({call,plugin,writes});
    } finally {
      child.stdin.end();
      const timer=setTimeout(()=>child.kill(),2000);
      try {await closed;} finally {clearTimeout(timer);}
    }
  };
}
