// Persistence adapter. One append per fact. The todo and its free text never
// carry a second copy of the run, and old notes keep their original codec.
import {decode,digest,requireThat} from './record.mjs';
import {packet} from './context.mjs';
import {awaitsUser} from './agreement.mjs';
import {evidenceFor} from './quality.mjs';

export const supportsRuns=port=>port.supports?.('read_run')===true;
export const identity=(todo,run)=>({project_id:todo.project_id,work_id:todo.id,
  ...(run?{run_id:run.run_id}:{})});

// A registration describes this work only. Never infer a missing AI session
// from a plain todo, a matching title, or a list of tools in another client.
export function connection(plugin_version,project_id,todo,record,external) {
  const info={plugin_version,project_id,work_id:todo?.id,
    limits:'只核对工作台收到的执行。无法观察外部对话或绕过工作台的行动，登记不代表已核验成果。'};
  const client=external?{external_run_id:external.run_id,external_revision:external.revision,
    external_started_at:external.created_at,external_state:external.state}:{};
  if(record) {
    const {plan,run}=record;
    const current=!!run&&plan.entry_version===1;
    const mismatch=run&&['running','waiting'].includes(run.state)&&run.task_status==='done'&&run.kind!=='finish';
    const own={...info,state:current?'connected':'legacy',source:run?'run':'note',
      label:current?'已接入':'旧版已登记，缺少新版接入依据',
      ...(mismatch?{conflict:'task_closed'}:{}),
      run_id:run?.run_id,revision:run?.revision,provider:run?.provider,
      run_version:plan.version,started_at:run?.created_at||record.events?.[0]?.at,
      next:mismatch?'待办已勾选完成，执行尚未交付。请先核实实际成果和原执行。':'用 resume 取回原约定，按原版本核对授权和进展。'};
    if(!external)return own;
    return {...own,...client,workflow_state:own.state,run_state:run?.state,state:'unknown',source:'mixed',
      label:'同一待办还有独立的外部执行，接入关系待核对',
      next:'请分别核对外部执行和原工作流，不凭待办相同推断已接续。'+own.next};
  }
  if(!todo)return {...info,state:'unknown',source:'catalog',label:'可发现，尚未核对具体工作',
    next:'提供本项目的原待办编号 work_id 再核对。'};
  if(external===null)return {...info,state:'unknown',source:'unknown',label:'原记录待核对',
    next:'原工作记录无法确认，请核对原待办与执行，勿重复开工。'};
  return {...info,state:'available',source:external?'client':'catalog',
    label:external?'外部执行未接入工作流':'可发现，此待办尚无工作流记录',
    ...client,
    next:todo.done?'已完成的工作保留原状，无需补开执行。':'确认需要 AI 交付且已获准后，用原待办 begin。普通手动工作无需接入。'};
}

export async function latest(port,todo,provider=port.provider,active=false) {
  if(!supportsRuns(port))return null;
  const {items}=await port.call('list_runs',{project_id:todo.project_id,todo_id:todo.id,provider,limit:1,...(active?{active:true}:{})});
  const r=items[0];
  requireThat(!r||r.project_id===todo.project_id&&r.todo_id===todo.id&&r.provider===provider,
    '原执行的项目、工作或提供者不匹配');
  return r;
}

// A direct client execution can be seen without exposing its event payload.
// Only a repeated run ID is a duplicate. A shared todo is a cross-reference,
// never evidence that one execution continued or superseded another.
export async function clientEntries(port,project_id,rows,version) {
  if(!supportsRuns(port)||port.provider==='client')return {items:[],unavailable:true};
  const items=[];
  try{
    const filter={project_id,provider:'client',limit:50};
    const page=await port.call('list_runs',filter);
    const active=page.truncated?await port.call('list_runs',{...filter,active:true}):null;
    const seen=new Set(),related=new Map();
    for(const row of rows) {
      const key=JSON.stringify([row.project_id,row.work_id]);
      if(!related.has(key))related.set(key,{run_id:row.run_id||'legacy',created_at:row.connection?.started_at});
    }
    for(const r of [...(active?.items||[]),...page.items]) {
      if(r.provider!=='client'||!r.run_id||!r.todo_id||!r.task_status||!r.project_id||
        project_id&&project_id!==r.project_id)continue;
      if(seen.has(r.run_id))continue;
      seen.add(r.run_id);
      if(items.length>=12)return {items,truncated:true};
      const key=JSON.stringify([r.project_id,r.todo_id]);
      const t={id:r.todo_id,project_id:r.project_id,done:r.task_status==='done'};
      if(!related.has(key))related.set(key,await latest(port,t).catch(()=>({unverified:true})));
      const own=related.get(key),entry=connection(version,r.project_id,t,undefined,r);
      if(own)Object.assign(entry,{state:'unknown',label:'接入关系待核对',
        workflow_run_id:own.run_id,workflow_started_at:own.created_at,
        next:own.unverified?'原工作流暂时无法核对。':'同一待办另有工作流，请分别核对两次执行。'});
      items.push({title:r.title,connection:entry});
    }
    return {items,truncated:!!page.truncated};
  }catch{return {items,unavailable:true};}
}

export async function readRecord(port,todo,id) {
  if(id==='legacy')return decode(todo);
  const run_id=id??(await latest(port,todo))?.run_id;
  if(!run_id)return decode(todo);
  requireThat(supportsRuns(port),'请用支持执行记录的工作台读取指定执行');
  const events=[];
  let after=0,first;
  do {
    const result=await port.call('read_run',{run_id,after,limit:64});
    const r=result.current;
    requireThat(r.run_id===run_id&&r.todo_id===todo.id&&r.project_id===todo.project_id&&r.provider===port.provider,
      '执行与项目、工作或提供者不匹配');
    first??=result;
    requireThat(first.current.revision===r.revision,'读取时执行已有变化，请重新接手');
    for(const entry of result.history) {
      const event=entry.details.data;
      requireThat(event?.kind===entry.kind,'原执行需用兼容的插件版本读取');
      if(event.kind!=='receipt')events.push(event);
    }
    after=result.next_after;
  }while(after!=null);
  const plan=first.origin.data?.plan;
  requireThat(plan?.work_id===todo.id&&plan.project_id===todo.project_id&&events[0]?.kind==='begin',
    '无法读取原始约定，请用 read_run 核对原始资料');
  return {plan,original:todo.note||'',events,run:first.current};
}

const kinds={todo_ids:'todo',decision_ids:'decision',link_ids:'link'};
function collect(e){
  const refs=Object.entries(kinds).flatMap(([key,kind])=>(e[key]||[]).map(id=>({
    object:{source:'workbench',kind,id},relation:'related'
  })));
  return [...refs,...(e.refs||[])];
}

export async function persist(port,todo,record,refs,receipt=false){
  const plan=record.plan, last=record.events.at(-1);
  const e=receipt?{kind:'receipt',actor:last.actor,at:last.at}:last;
  const {notices,effective=plan,current:state,agreement,route}=await packet(todo,record,refs);
  // The list reads one event per run. Keep this small display summary out
  // of all decisions, which are rebuilt from the immutable event history.
  // A finish event must round-trip verbatim for the delivery seal. Its
  // following receipt carries the list summary once delivery succeeds.
  const bound_task=record.events.findLast(entry=>entry.task_stamp)?.task_stamp||plan.task_stamp;
  const data=route&&e.kind!=='finish'?{...e,bound_task,route_status:{profile:route.profile,name:route.name,target:route.target,state:state.state,
    next:route.next?.name||null,completed:route.completed.length,total:route.steps.length}}:e;
  const status=receipt?'completed':e.kind==='stop'?e.outcome:
    ['finish','pause','request'].includes(e.kind)||['已暂停','待本人选择'].includes(state.state)||awaitsUser(agreement)?'waiting':'running';
  const event={actor:e.actor,kind:e.kind,state:status,
    summary:e.summary||e.findings||e.question||state.latest,
    details:{current_goal:effective.goal,current_authorization:effective.authorization,
      action:state.action||'',deliverable:state.deliverable||'',next:receipt?'已交付':e.kind==='finish'?'核对任务与报告回执':state.next,
      blockers:receipt?[]:[...new Set([...(state.blockers||[]),...notices])].slice(0,16).map(s=>s.slice(0,140)),
      evidence:evidenceFor(record,e,e.evidence||state.evidence||[],port),refs:collect(e),data}};
  const payload={expected_todo:todo,event};
  if(record.run){
    const {run_id,revision}=record.run;
    record.run=await port.call('append_run',{run_id,expected_revision:revision,...payload});
  }else{
    const {goal,why,deliverables,boundaries,authorization,basis}=plan;
    const origin={goal,why,deliverables,boundaries,authorization,basis,data:{plan},
      method:plan.method||{object:{source:port.provider,kind:'profile',id:plan.profile},version:plan.version},
      parameters:plan.parameters||{}};
    record.run=await port.call('start_run',{project_id:todo.project_id,todo_id:todo.id,exclusive:true,origin,...payload});
  }
  requireThat(record.run?.todo_id===todo.id&&record.run.provider===port.provider,'请核对工作台执行记录');
}

// Always re-read the saved event after a multi-operation delivery. A failure in
// report writing leaves a waiting run with a stable receipt key, not a second job.
export async function confirmDelivery(port,state,seal) {
  if(!state.record.run||state.record.run.state==='completed')return;
  requireThat(state.todo.done&&await digest(state.record.events.at(-1))===await digest(seal),
    '交付记录已有改变，无法登记回执');
  await persist(port,state.todo,state.record,state.refs,true);
}
