// Persistence adapter. One append per fact. The todo and its free text never
// carry a second copy of the run, and old notes keep their original codec.
import {decode,digest,requireThat} from './record.mjs';
import {packet} from './context.mjs';
import {awaitsUser} from './agreement.mjs';

export const supportsRuns=port=>port.supports?.('read_run')===true;
export const identity=(todo,run)=>({project_id:todo.project_id,work_id:todo.id,
  ...(run?{run_id:run.run_id}:{})});

export async function latest(port,todo) {
  if(!supportsRuns(port))return null;
  const {items}=await port.call('list_runs',{project_id:todo.project_id,todo_id:todo.id,provider:port.provider,limit:1});
  return items[0];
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
    requireThat(r.todo_id===todo.id&&r.project_id===todo.project_id&&r.provider===port.provider,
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
  const {notices,effective=plan,current:state,agreement}=await packet(todo,record,refs);
  const status=receipt?'completed':e.kind==='stop'?e.outcome:
    ['finish','pause','request'].includes(e.kind)||state.state==='已暂停'||awaitsUser(agreement)?'waiting':'running';
  const event={actor:e.actor,kind:e.kind,state:status,
    summary:e.summary||e.findings||e.question||state.latest,
    details:{current_goal:effective.goal,current_authorization:effective.authorization,
      action:state.action||'',deliverable:state.deliverable||'',next:receipt?'已交付':e.kind==='finish'?'核对任务与报告回执':state.next,
      blockers:receipt?[]:[...new Set([...(state.blockers||[]),...notices])].slice(0,16).map(s=>s.slice(0,140)),
      evidence:e.evidence||state.evidence,refs:collect(e),data:e}};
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
