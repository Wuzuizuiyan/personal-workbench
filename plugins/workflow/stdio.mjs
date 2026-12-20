// Optional local adapter. Every invocation communicates only with a user-selected
// workbench binary over standard MCP. No files, credentials or client hooks installed.
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {isAbsolute} from 'node:path';
import {requireThat} from './record.mjs';

const allowed=new Set(['list_plugin_extensions','plugin_action','plugin_query','create_project','list_projects','list_todos','list_backlog','list_decisions','list_link_folders',
  'list_links','get_todo','get_day','get_work_focus','create_todo','update_todo','set_todo_status',
  'complete_todo','create_decision','resolve_decision','add_link','create_link_folder','write_report_section','read_report']);

export async function withWorkbench(exe, run, {env=process.env,cwd,clientName='workbench-workflow'}={}) {
  requireThat(typeof exe==='string'&&isAbsolute(exe),'请用 --exe 指定现有工作台程序的绝对路径');
  const child=spawn(exe,['--mcp'],{cwd,env,windowsHide:true,stdio:['pipe','pipe','pipe']});
  let sequence=0, failure;
  const requests=new Map();
  const fail=err=>{
    failure=err;
    for(const {reject} of requests.values())reject(err);
    requests.clear();
  };
  const exited=new Promise(resolve=>{child.once('close',code=>{
    fail(new Error('工作台连接已结束，退出码 '+code));
    resolve(code);
  });});
  child.on('error',fail);
  child.stdin.on('error',fail);
  child.stderr.resume();
  const reader=createInterface({input:child.stdout,crlfDelay:Infinity});
  reader.on('line',line=>{
    let reply;
    try {reply=JSON.parse(line);}catch{fail(new Error('无法读取工作台响应'));return;}
    const pending=requests.get(reply.id);
    if(!pending)return;
    requests.delete(reply.id);
    if(reply.error)pending.reject(new Error(reply.error.message));
    else pending.resolve(reply.result);
  });
  const send=body=>child.stdin.write(JSON.stringify({jsonrpc:'2.0',...body})+'\n');
  const request=(method,params)=>new Promise((resolve,reject)=>{
    if(failure)return reject(failure);
    const id=++sequence;
    const timer=setTimeout(()=>{
      requests.delete(id);
      reject(new Error('工作台响应超时，请先核对记录再重试 '+method));
    },30000);
    requests.set(id,{
      resolve:v=>{clearTimeout(timer); resolve(v);},
      reject:e=>{clearTimeout(timer); reject(e);},
    });
    send({id,method,params});
  });
  try {
    await request('initialize',{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name:clientName,version:'1.0.0'}});
    send({method:'notifications/initialized'});
    const descriptors=(await request('tools/list',{})).tools;
    const tools=new Map(descriptors.map(x=>[x.name,x]));
    const port={
      async call(name,args={}) {
        requireThat(allowed.has(name),'此适配器未开放 '+name);
        requireThat(tools.has(name),'当前工作台未提供 '+name);
        if(name==='update_todo')requireThat(tools.get(name).inputSchema?.properties?.expected && args.expected,
          '当前工作台不支持带原快照更新，已停止写入');
        const response=await request('tools/call',{name,arguments:args});
        const plain=response.content?.find(c=>c.type==='text')?.text;
        if(response.isError)throw new Error(plain||name+' 失败');
        return response.structuredContent??JSON.parse(plain);
      },
      async read(uri) {
        requireThat(uri.startsWith('workbench://'),'只能读取工作台资源');
        const result=await request('resources/read',{uri});
        requireThat(typeof result.contents?.[0]?.text==='string','工作台没有返回可读的资源');
        return result.contents[0].text;
      },
    };
    return await run(port);
  } finally {
    child.stdin.end();
    const timer=setTimeout(()=>child.kill(),2000);
    try {await exited;} finally {clearTimeout(timer);reader.close();}
  }
}
