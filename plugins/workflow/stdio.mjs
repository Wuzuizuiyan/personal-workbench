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
    const hello=await request('initialize',{protocolVersion:'2025-06-18',capabilities:{},clientInfo:{name:clientName,version:'1.0.0'}});
    send({method:'notifications/initialized'});
    const tools=new Map(), seen=new Set();
    let cursor;
    do {
      requireThat(!seen.has(cursor)&&seen.size<64,'工作台工具清单分页异常');
      seen.add(cursor);
      const response=await request('tools/list',cursor?{cursor}:{});
      for(const t of response.tools)tools.set(t.name,t);
      cursor=response.nextCursor;
    } while(cursor);
    const invoke=async(name,args)=>{
      const response=await request('tools/call',{name,arguments:args});
      const plain=response.content?.find(c=>c.type==='text')?.text;
      if(response.isError)throw new Error(plain||name+' 失败');
      return response.structuredContent??JSON.parse(plain);
    };
    const port={
      toolNames:[...tools.keys()],hostVersion:hello?.serverInfo?.version,
      // No generic desktop pass-through, write, or approval route.
      async inspectWorkflow(){
        requireThat(tools.has('desktop_query'),'工作台缺少桌面查询入口');
        const {result}=await invoke('desktop_query',{action:'inspect_plugin_extension',params:{id:'workflow'}});
        return {enabled:result.enabled,changed:result.changed,version:result.version};
      },
      async call(name,args={}) {
        requireThat(allowed.has(name),'此适配器未开放 '+name);
        requireThat(tools.has(name),'当前工作台未提供 '+name);
        if(name==='update_todo')requireThat(tools.get(name).inputSchema?.properties?.expected && args.expected,
          '当前工作台不支持带原快照更新，已停止写入');
        return invoke(name,args);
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

// The fresh connection can prove its own reads. What another client can see
// is only its reported tool list. Never equate either with a completed run.
export async function diagnoseWorkflow(port,{project_id,work_id,client_tools}={}) {
  const valid=s=>typeof s==='string'&&s.trim().length>0;
  requireThat(valid(project_id),'请提供 project_id');
  requireThat(work_id==null||valid(work_id),'请核对 work_id');
  requireThat(client_tools==null||(Array.isArray(client_tools)&&client_tools.every(valid)),'client_tools 应为工具名列表');
  const required=['list_plugin_extensions','plugin_query','plugin_action'];
  const missing=names=>required.filter(name=>!names.includes(name));
  const report={reported_host_version:port.hostVersion,fresh_missing:missing(port.toolNames),client_missing:client_tools?missing(client_tools):null,
    client:!client_tools?'unknown':missing(client_tools).length?'missing_tools':'tools_reported',
    extension:'unknown',catalog:'not_checked',execution:'unverified',hints:[]};
  const stop=(key,state,msg)=>{report[key]=state;report.hints.push(msg);return report;};
  if(report.client_missing?.length&&!report.fresh_missing.length)
    report.hints.push('原会话报告的工具不完整。请在该客户端重连工作台并重新读取工具清单，核对原任务后再继续。');
  if(report.fresh_missing.length)
    return stop('extension','unsupported','新连接也缺少插件入口。请检查所选工作台程序和版本。');
  const {result}=await port.call('list_plugin_extensions',{});
  const installed=result.items.find(item=>item.plugin_id==='workflow');
  if(!installed){
    let meta;
    try{meta=await port.inspectWorkflow();}
    catch{return stop('extension','unavailable','未发现可用的工作流。请核对插件目录、文件和本机版本。');}
    report.version=meta.version;
    if(meta.enabled)return stop('extension','changed_during_check','本机状态刚刚发生变化，请重新核对。');
    return meta.changed?stop('extension','changed','内容有变，原授权已暂停。请本人核对新版本。'):
      stop('extension','disabled','工作流未启用。请本人在插件页核对权限。');
  }
  report.extension='enabled';
  report.version=installed.version;
  const query=async(action,params)=>(await port.call('plugin_query',{plugin_id:'workflow',action,params})).result;
  let config;
  try{config=await query('catalog',{project_id});}
  catch{return stop('catalog','failed','未能读取项目工作流，请检查项目、插件版本和当前授权。');}
  report.catalog='read';
  report.connection=config.connection||{state:'unknown',source:'catalog',label:'旧版未提供接入诊断'};
  if(!config.connection)report.hints.push('当前插件没有接入诊断。请按旧约定从原记录核对进展。');
  report.profile=config.preference?.default_profile;
  report.collaboration=config.collaboration;
  if(!work_id)return stop('execution','not_checked','已读取项目设置。要核对具体任务，请同时提供 work_id。');
  let todo;
  try{todo=await port.call('get_todo',{id:work_id});}
  catch{return stop('execution','unavailable','未能读取指定任务。');}
  if(todo.project_id!==project_id)return stop('execution','mismatch','任务不属于指定项目，请核对归属。');
  try{
    const v=await query('resume',{project_id,work_id});
    requireThat(v.work_id===work_id&&v.project_id===project_id,'工作记录不匹配');
    report.execution='resumed';
    report.connection=v.connection||{state:'legacy',run_id:v.run_id,run_version:v.plan?.version,
      label:'已读回原工作，旧版没有新版接入依据'};
    if(config.connection){
      const checked=(await query('catalog',{project_id,work_id})).connection;
      if(!checked||checked.run_id!==v.connection?.run_id||checked.revision!==v.connection?.revision)
        return stop('execution','unverified','核对过程中记录已有变化，请重新读取。');
      report.connection=checked;
      if(checked.external_run_id)report.hints.push(checked.next);
    }
    report.run_id=v.run_id;
    report.run_version=v.plan?.version;
    report.stage=v.agreement?.stage??null;
    report.state=v.current?.state??'未知';
    report.updated_at=v.current?.updated_at;
    report.ready=v.ready===true;
    if(report.state!=='进行中')report.hints.push('读取成功，当前状态为「'+report.state+'」。请先核对原任务和授权，新连接不会自动恢复执行。');
    if(v.current?.next)report.next=v.current.next;
    report.handoffs=(v.collaboration?.handoffs||[]).map(({role,status,verification})=>
      ({role,status,verification:verification||'unverified'}));
    return report;
  }catch(e){
    if(/当前任务还没有工作流记录/.test(e.message)){
      if(config.connection)try{
        report.connection=(await query('catalog',{project_id,work_id})).connection;
        if(report.connection?.state!=='available')
          return stop('execution','unverified','接入记录无法确认或刚有变化，请先回查原执行，勿重复开工。');
      }catch{return stop('execution','unverified','未能核对待办的工作流接入情况。');}
      return stop('execution','not_started','当前任务尚未登记工作流。新工作核对授权后再开工。');
    }
    return stop('execution','unverified','未能恢复原执行。先核对原始记录与版本，避免重复开工。');
  }
}
