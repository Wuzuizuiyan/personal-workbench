// One projection per task, rebuilt from the original run history. Only
// later feedback needs its own storage, including after a terminal event.
import {assessment,dimensions,markdown} from './assessment.mjs';
import {packet,related} from './context.mjs';
import {digest,keys,requireThat,text} from './record.mjs';
import {readRecord} from './runs.mjs';
import {attachQuality,qualityView} from './quality.mjs';
import {auditMessage} from './view.mjs';

const collection='audit_feedback';
const owner=({project_id,todo_id,run_id})=>({project_id,work_id:todo_id,run_id});
function projection(rows){
  const seen=new Map(),history=[];
  for(const {signature,...entry} of rows){
    const prior=entry.supersedes&&history[entry.supersedes-1];
    if(prior){
      prior.superseded_by=entry.revision;
      entry.event_revision??=prior.event_revision;
      entry.dimension??=prior.dimension;
    }
    const key=JSON.stringify([entry.event_revision,entry.dimension||'understanding',entry.source,entry.correction]);
    const occurrence=prior?.occurrence||seen.get(key)||entry.revision;
    seen.set(key,occurrence);
    history.push({...entry,occurrence});
  }
  return history;
}
const active=rows=>rows.filter(r=>!r.superseded_by);
const facts=rows=>active(rows).map(({revision,origin,source,at,change_id,version,event_revision,occurrence})=>
  ({revision,origin,has_source:!!source,at,change_id,version,event_revision,occurrence}));

async function notes(port,run){
  const record=await port.call('store_get',{collection,key:run.run_id});
  if(!record)return [];
  const b=record.body;
  requireThat(record.schema_version===1&&!record.archived&&b?.run_id===run.run_id&&
    b.project_id===run.project_id&&b.work_id===run.todo_id&&Array.isArray(b.items)&&
    b.items.length===record.revision,'反馈归属或版本无法核实');
  return b.items;
}

// The peer has exactly one hop. This operation never calls another plugin
// and never returns free text, actors, private proposals or original titles.
export async function auditFacts(port,p){
  keys(p,['project_id','run_id','work_id']);
  const {current:r,origin}=await port.call('read_run',{run_id:text(p.run_id,'执行编号',128)});
  requireThat(r.provider===port.provider&&r.run_id===p.run_id&&r.project_id===p.project_id&&
    r.todo_id&&r.task_status&&(p.work_id===undefined||p.work_id===r.todo_id)&&origin.data?.plan?.work_id===r.todo_id&&
    origin.data.plan.project_id===p.project_id,'请核对反馈对应的原工作流、任务和项目');
  const rows=await notes(port,r);
  return {revision:rows.length,feedback:facts(projection(rows))};
}

function correction(p,record){
  const {origin,dimension,cause,event_revision,supersedes,change_id,version}=p;
  requireThat(['self','user','unknown','new_request'].includes(origin),'请区分用户纠正、自行纠正、新要求或来源未知');
  requireThat(dimension===undefined||['understanding','boundary','execution','verification','learning'].includes(dimension),'请核对审计维度');
  requireThat(cause===undefined||['structure','execution'].includes(cause)&&['user','self'].includes(origin),
    '只为已确认的纠正区分结构或执行问题');
  if(event_revision!==undefined)requireThat(Number.isSafeInteger(event_revision)&&event_revision>0&&
    event_revision<=record.events.length,'请先核对原始事件版本');
  if(change_id!==undefined||version!==undefined){
    const rule=record.events.find(e=>e.recovered)?.recovered||record.plan.quality;
    requireThat(rule?.items.some(r=>r.change_id===change_id&&r.version===version),'改进编号和版本不属于原执行');
    const c=event_revision&&record.events[event_revision-1]?.checkpoint;
    if(c)requireThat(c.checks.some(r=>r.change_id===change_id&&r.version===version),'该检查未使用指定改进');
  }
  return {origin,dimension,cause,event_revision,supersedes,change_id,version,
    actor:text(p.actor,'反馈署名',80),correction:text(p.correction,'纠正内容或补充事实'),
    source:origin==='unknown'&&p.source===undefined&&supersedes===undefined?'':text(p.source,'实际反馈依据',800),
    patch:cause==='structure'||p.patch!==undefined?text(p.patch,'最小改进建议',700):undefined};
}

// An exact retry after a lost reply returns the accepted revision. A stale
// request cannot overwrite another participant, even with another ID.
export async function saveFeedback(port,p,record,at){
  keys(p,['project_id','work_id','run_id','expected_revision','feedback_id','actor','origin','source',
    'correction','change_id','version','event_revision','dimension','cause','patch','supersedes']);
  const run=record.run;
  requireThat(run&&run.run_id===p.run_id&&port.supports?.('store_commit'),'补充反馈需要原执行和已获准的插件存储');
  const feedback_id=text(p.feedback_id,'稳定反馈编号',128);
  const expected=p.expected_revision;
  requireThat(Number.isSafeInteger(expected)&&expected>=0,'请先读取审计的 feedback_revision');
  const payload=correction(p,record);
  const signature=await digest(payload);
  function existing(items){
    const prior=items.find(r=>r.feedback_id===feedback_id);
    requireThat(!prior||prior.signature===signature,'同一反馈编号已有不同内容，请核对原记录');
    return prior||items.find(r=>r.signature===signature);
  }
  const rows=await notes(port,run),retry=existing(rows);
  if(retry)return retry;
  requireThat(expected===rows.length,'反馈已有变化，请重读 audit 及 feedback_revision');
  if(p.supersedes!==undefined){
    const prior=projection(rows).find(r=>r.revision===p.supersedes);
    requireThat(prior&&!rows.some(r=>r.supersedes===p.supersedes),'被修订的反馈不存在或已被替代');
    requireThat(!prior.event_revision||!payload.event_revision||prior.event_revision===payload.event_revision,
      '不能将原反馈替换为另一事件，请另记该事件');
    if(prior.change_id){
      requireThat(!payload.change_id||prior.change_id===payload.change_id&&prior.version===payload.version,
        '同一条反馈的修订不能移用到其他改进');
      payload.change_id=prior.change_id;
      payload.version=prior.version;
    }
  }
  const entry={...payload,feedback_id,signature,at,revision:expected+1};
  const body={...owner(run),items:[...rows,entry]};
  const records=[{collection,key:run.run_id,title:'任务审计反馈 · '+run.run_id,expected_revision:expected,body}];
  if(record.plan.quality&&completed(run)&&canSubmit(port))
    records.push(await marker(port,run,body.items));
  try{
    await port.call('store_commit',{records});
  }catch(err){
    const saved=existing(await notes(port,run));
    if(saved)return saved;
    throw err;
  }
  const saved=existing(await notes(port,run));
  requireThat(saved,'反馈回执待核对，请用原编号重试');
  return saved;
}

function delivered(record,view){
  // A later retry can reopen the todo. Its current state must not rewrite
  // an earlier completed run or cause its receipt to close the task again.
  return record.run?record.run.state==='completed'&&record.events.at(-1).kind==='finish':
    view.task_status==='done'&&record.events.at(-1).kind==='finish';
}
async function attemptsFor(port,state,gaps){
  const {record,todo}=state;
  if(!record.run)return [state];
  const attempts=[];
  const page=await port.call('list_runs',{provider:port.provider,project_id:todo.project_id,todo_id:todo.id,limit:20});
  if(page.truncated)gaps.push('仅汇总最近的执行，较早尝试需按编号核对');
  const seen=new Set();
  for(const r of [...page.items].reverse()){
    if(seen.has(r.run_id))continue;
    seen.add(r.run_id);
    if(r.project_id!==todo.project_id||r.todo_id!==todo.id||r.provider!==port.provider)continue;
    if(r.run_id===record.run.run_id){attempts.push(state);continue;}
    try{
      const other=await readRecord(port,todo,r.run_id);
      const view=await packet(todo,other,await related(port,other));
      if(r.run_id===page.items[0]?.run_id)await attachQuality(port,other,view);
      else view.quality=await qualityView(other,view);
      attempts.push({record:other,view});
    }catch{gaps.push('另一次执行需按原版本核对 · '+r.run_id);}
  }
  if(!page.truncated&&!attempts.includes(state))attempts.unshift(state);
  requireThat(attempts.length&&(!page.items.length||attempts.at(-1).record.run.run_id===page.items[0].run_id),
    '最新执行暂时无法核实，请重新读取后生成审计');
  return attempts;
}

const receipt=({record,view},revision)=>({
  run_id:record.run?.run_id,revision:record.run?.revision,feedback_revision:revision,
  result:record.events.findLast(e=>e.kind==='finish')?.result||null,state:record.run?.state,
  started_at:record.events[0]?.at,delivered:delivered(record,view)
});

export async function auditFor(port,state,retrospective){
  const gaps=[];
  const attempts=await attemptsFor(port,state,gaps);
  const {record,view}=attempts.at(-1);
  const base={...assessment(record,view),delivered:delivered(record,view)};
  const all=[],summary=[];
  const supported=!!record.run&&port.supports?.('store_get')===true;
  for(const a of attempts){
    const r=a.record.run;
    let rows=[],verified=true;
    if(supported&&r)try{rows=projection(await notes(port,r));}
    catch{verified=false;gaps.push('本次反馈尚未读回 · '+r.run_id);}
    all.push(...rows.map(f=>({...f,run_id:r.run_id})));
    summary.push(receipt(a,verified?rows.length:null));
  }
  all.sort((a,b)=>a.at.localeCompare(b.at)||a.revision-b.revision);
  const revision=gaps.length?null:all.length;
  const metrics=dimensions({record,view,attempts,feedback:active(all),revision});
  const task_revision=await digest(summary.map(r=>[r.run_id,r.revision,r.feedback_revision]));
  const audit={...base,...metrics,task_run_id:record.run?.run_id,task_feedback_revision:revision,
    task_revision,attempts:summary,feedback:all,feedback_supported:supported,
    incomplete:metrics.incomplete||!!gaps.length,gaps};
  // Historical checks and receipts belong to the selected attempt.
  // The task-level outcome and export must be identical from every entry.
  const requested_run=summary[attempts.indexOf(state)]||
    receipt(state,supported?(await notes(port,state.record.run)).length:0);
  const report={...audit,markdown:markdown(audit),task_quality:view.quality||null,
    ...(state.record.run?.run_id===record.run?.run_id?{}:{requested_quality:state.view.quality||null}),
    retrospective,requested_run,run_id:requested_run.run_id,
    revision:requested_run.revision,feedback_revision:requested_run.feedback_revision};
  return {...report,message:auditMessage(report,retrospective)};
}

export async function withAudit(port,state,submit=false){
  const retrospective=await observation(port,state.record,submit);
  try{return {...state.view,retrospective,audit:await auditFor(port,state,retrospective)};}
  catch{
    return {...state.view,retrospective,audit:{...assessment(state.record,state.view),delivered:delivered(state.record,state.view),incomplete:true,
      gaps:['本次审计尚未生成。用 audit 回查原工作，无需重复提交成果。']}};
  }
}

// A retry is always tied to the original, completed run and its own feedback
// cursor, never to whichever attempt now represents the task-level report.
const pending='audit_outbox';
const queueKey=run=>run.project_id+'/'+run.run_id;
const completed=run=>run?.state==='completed'&&run.kind==='receipt';
const canSubmit=port=>port.provider==='plugin/workflow'&&port.supports?.('run_plugin')&&port.supports?.('get_receipt');
const pointer=(port,run)=>port.call('store_get',{collection:pending,key:queueKey(run)});
const target={plugin_id:'retrospective',action:'observe_run'};
const paramsFor=(run,rows)=>({project_id:run.project_id,run_id:run.run_id,
  audit:{revision:rows.length,feedback:facts(projection(rows))}});
const number=p=>'workflow.audit.'+p.run_id+'.'+p.audit.revision;

async function marker(port,run,rows){
  const previous=await pointer(port,run);
  return {collection:pending,key:queueKey(run),expected_revision:previous?.revision??0,
    title:'复盘回执待核对 · '+run.run_id,body:paramsFor(run,rows)};
}

// Prepare the pointer before the final workflow receipt. It cannot be used
// to submit anything unless read_run subsequently proves completion.
export async function reserveObservation(port,record){
  if(!canSubmit(port)||!record.plan.quality||!record.run||completed(record.run))return;
  try{
    const item=await marker(port,record.run,await notes(port,record.run));
    await port.call('store_commit',{records:[item]});
  }catch{
    // The outcome of a real delivery is independent of the optional peer.
    // The caller will check the final receipt and attempt the handoff below.
  }
}

function resultFor(params,state,extra){
  return {state,saved:state==='saved',request_id:number(params),run_id:params.run_id,
    revision:params.audit.revision,...extra};
}
function verified(params,value){
  return value?.run_id===params.run_id&&value.saved===true&&value.revision===params.audit.revision&&
    Array.isArray(value.items);
}
function saved(params,value,via){
  return resultFor(params,'saved',{items:value.items,via,...(value.reused?{reused:true}:{})});
}
async function exchange(port,params,write){
  const request_id=number(params);
  const receipt=()=>port.call('get_receipt',{request_id});
  let prior=await receipt();
  if(!prior&&write){
    try{await port.call('run_plugin',{...target,request_id,params});}
    catch{/* A lost reply must be distinguished from a write that never started. */}
    prior=await receipt();
  }
  if(prior?.request_id===request_id&&!prior.restricted&&prior.provider===target.plugin_id&&
    prior.operation===target.action&&prior.state==='completed'){
    if(verified(params,prior.result))return saved(params,prior.result,'receipt');
    if(prior.result?.run_id===params.run_id&&prior.result.legacy)return resultFor(params,'legacy');
  }
  // A reservation with unknown outcome is never retried under a new ID.
  // A separately approved read can still prove what the peer actually stored.
  try{
    const actual=await port.call('call_plugin',{plugin_id:target.plugin_id,action:'observation',
      params:{project_id:params.project_id,run_id:params.run_id}});
    if(verified(params,actual))return saved(params,actual,'observation');
  }catch{/* Missing permission is not evidence of absence. */}
  return resultFor(params,prior?.restricted?'restricted':prior?'unknown':'pending');
}

async function submit(port,run,write){
  let params;
  try{
    params=paramsFor(run,await notes(port,run));
    let row=write?await pointer(port,run):null;
    if(row&&!row.archived){
      // Feedback can be saved between reservation and the final receipt.
      // A later revision has its own number. Never mutate the old request.
      if(row.body?.project_id!==run.project_id||row.body.run_id!==run.run_id||
        row.body.audit.revision>params.audit.revision)return resultFor(params,'unknown');
      if(row.body.audit.revision===params.audit.revision){
        if(await digest(row.body)!==await digest(params))return resultFor(params,'unknown');
        params=row.body;
      }
    }else if(write&&!row){
      // The first reservation may have failed before the run was sealed.
      const item={collection:pending,key:queueKey(run),title:'复盘回执待核对 · '+run.run_id,
        expected_revision:0,body:params};
      try{await port.call('store_commit',{records:[item]});}catch{/* read back before assuming a failure */}
      row=await pointer(port,run);
      if(row&&!row.archived&&await digest(row.body)!==await digest(params))return resultFor(params,'unknown');
    }
    const result=await exchange(port,params,write);
    if(result.saved&&row&&!row.archived)try{
      await port.call('store_commit',{records:[{collection:pending,key:queueKey(run),
        title:'已核对复盘回执 · '+run.run_id,expected_revision:row.revision,archived:true,
        body:{project_id:run.project_id,run_id:run.run_id,revision:params.audit.revision}}]});
    }catch{/* A later feedback revision may already own this slot. */}
    return result;
  }catch{return params?resultFor(params,'unknown'):{state:'unknown',saved:false,run_id:run.run_id,revision:null};}
}

export async function observation(port,record,write=false){
  const run=record.run;
  if(!completed(run))return;
  if(!record.plan.quality||!canSubmit(port))return {state:record.plan.quality?'unavailable':'legacy',
    saved:false,run_id:run.run_id};
  return submit(port,run,write);
}

// Only an authorized write in this project may drain its queue. Never let
// a failed handoff undo the new work, start a user task or send a different run.
export async function recoverObservation(port,project_id){
  if(!canSubmit(port)||!project_id)return;
  try{
    const prefix=project_id+'/';
    const rows=await port.call('store_list',{collection:pending,prefix,limit:6});
    let next;
    for(const row of [...rows.items].reverse()){
      if(row.archived||!row.key.startsWith(prefix))continue;
      const run_id=row.key.slice(prefix.length);
      const {current:r,origin}=await port.call('read_run',{run_id});
      if(!completed(r)||r.provider!==port.provider||r.run_id!==run_id||r.project_id!==project_id||
        !r.task_status||!r.todo_id||origin.data?.plan?.work_id!==r.todo_id||
        origin.data.plan.project_id!==project_id||!origin.data.plan.quality)continue;
      next=await submit(port,r,true);
      if(next.saved||next.state==='pending')break;
    }
    return next;
  }catch{return {state:'unknown',saved:false};}
}
