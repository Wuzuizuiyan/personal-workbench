// Public answers and actual execution are separate facts. No inference of
// permission, identity or activation from free-form question text.
import {today} from './rules.mjs';
import {keys,requireThat,text} from './record.mjs';

export async function decisionPage(port,project_id,modern=false){
  const page=await port.call('list_decisions',{project_id});
  requireThat(Array.isArray(page.items)&&!page.truncated,'决定列表不完整，请核对项目后再操作');
  if(modern)requireThat(page.followup_supported===true,
    '当前宿主不支持决定的行动去向。未写入，请更新工作台后再试');
  return page.items.filter(d=>d.project_id===project_id);
}

export function history(rows){
  const key=d=>d.title.normalize('NFKC').toLowerCase().replace(/[\s？?！!，,。·、]/g,'');
  const count=new Map();
  for(const d of rows)count.set(key(d),(count.get(key(d))||0)+1);
  const result={decided:[],duplicates:[],active:[],missing:[],dropped:[]};
  for(const d of rows){
    if(key(d)&&count.get(key(d))>1)result.duplicates.push(d);
    if(d.status==='pending'){
      if(d.hold||!d.context?.trim())result.missing.push(d);else result.active.push(d);
    }else if(d.status==='decided'||d.status==='dropped')result[d.status].push(d);
  }
  return result;
}

// Questions are scoped by the run's immutable references, never title alone.
// Only identical copies are grouped for reading. Every ID remains available.
export function closing(events,pending){
  const items=[],held=[],groups=new Map();
  for(const row of pending){
    const event=events.find(e=>e.kind==='question'&&e.decision_ids?.includes(row.id));
    const timing=event?.timing||'blocking';
    const item={...row,timing,affects:event?.affects,temporary:event?.temporary};
    if(row.hold){held.push(item);continue;}
    const key=JSON.stringify([row.title,row.context,row.source_ref,timing,item.affects]);
    if(groups.has(key)){
      const first=groups.get(key);
      (first.same_context_ids??=[]).push(row.id);
    }else{
      groups.set(key,item);
      items.push(item);
    }
  }
  items.sort((a,b)=>Number(b.timing==='blocking')-Number(a.timing==='blocking'));
  return {items,next:items[0]||null,held};
}

export function decisionLimits(events,pending,decided,work_id){
  const limits=[];
  const matches=(e,d)=>e.kind==='ruling'&&e.decision_id===d.id&&(e.resolution===d.resolution||
    e.decision_digest&&e.decision_digest===d.resolution_digest);
  for(const e of events){
    if(e.kind!=='question')continue;
    for(const id of e.decision_ids||[]){
      const d=pending.find(r=>r.id===id);
      if(d&&e.timing==='blocking')limits.push({id,title:d.title,affects:e.affects});
      const done=decided.find(r=>r.id===id);
      if(!done||done.status!=='decided')continue;
      // A desktop answer can change a decision before the next plugin call.
      // Until the user motion has been reconciled, do not use the old grant.
      const current=done.followup?.kind==='current'&&done.followup.todo_id===work_id;
      const receipt=events.find(r=>matches(r,done));
      if((current||e.change)&&!receipt)limits.push({id,title:done.title,unconfirmed:true});
    }
  }
  for(const d of decided){
    if(d.followup?.kind!=='current'||d.followup.todo_id!==work_id||limits.some(l=>l.id===d.id))continue;
    if(!events.some(e=>matches(e,d)))
      limits.push({id:d.id,title:d.title,unconfirmed:true});
  }
  return limits;
}

export function executionLimit(v,deliverable){
  if(v.discussion_only)return '原工作已按决定停在讨论，请先登记用户恢复实施的明确依据';
  const d=v.decision_limits?.find(r=>!r.affects||!deliverable||r.affects===deliverable);
  if(d)return (d.unconfirmed?'决定已保存，请先核对原答复和执行回执 · ':'本项依赖尚未决定 · ')+d.title;
}

export function route(p,view){
  const f=p.followup??{kind:'record'};
  keys(f,['kind','todo_id','rule_ref']);
  requireThat(['record','current','task','rule'].includes(f.kind),'请选择仅留依据、当前工作、后续任务或规则');
  if(f.kind!=='rule')requireThat(f.rule_ref===undefined,'只有修订规则才可指定审校对象');
  if(f.kind!=='task'){
    requireThat(p.todo_title===undefined&&p.start_now===undefined,'只有独立任务需要行动标题或开工授权');
    requireThat(f.todo_id===undefined||f.kind==='current'&&f.todo_id===view.work_id,'不能把结论套用到其他人的工作');
  }
  requireThat(p.pause===undefined||p.pause===true&&f.kind==='current','仅当前工作可要求停在讨论');
  if(f.kind==='current'){
    requireThat(p.pause===true,'请明确 pause=true 停在讨论。调整具体目标时请使用 change 与 choice');
    return {followup:{kind:'current',todo_id:view.work_id},spawn_todo:false};
  }
  if(f.kind==='task'){
    requireThat(!view.agreement||view.agreement.stage==='implement','尚未授权创建或开始独立工作');
    requireThat(!view.discussion_only&&view.current.state!=='已暂停','原工作已暂停，不能派生或开始任务');
    requireThat(p.start_now===undefined||typeof p.start_now==='boolean','start_now 必须为真假值');
    if(f.todo_id!==undefined){
      requireThat(p.todo_title===undefined&&f.todo_id!==view.work_id,'关联已有行动请仅提供不同于原工作的准确编号');
      return {followup:{kind:'task',todo_id:text(f.todo_id,'行动编号',128)},spawn_todo:false};
    }
    const todo_title=text(p.todo_title,'下一步行动标题',200);
    requireThat(todo_title!==(p.question??view.pending.find(d=>d.id===p.decision_id)?.title)?.trim(),'请写一条具体行动，不可沿用原问题');
    return {followup:{kind:'task'},spawn_todo:true,todo_title};
  }
  return {followup:f.kind==='rule'?{kind:'rule',rule_ref:text(f.rule_ref,'规则修订与审校位置',500)}:{kind:'record'},spawn_todo:false};
}

export async function verifyTarget(port,p,request,current){
  const f=request.followup;
  if(f.kind!=='task')return;
  if(f.todo_id){
    const t=await port.call('get_todo',{id:f.todo_id});
    requireThat(t.id===f.todo_id&&t.project_id===p.project_id,'请关联当前项目的实际任务');
    if(p.start_now)requireThat(!t.done,'任务已经完成，不能以决定为由重新开工');
  }else if(!current){
    const page=await port.call('list_todos',{project_id:p.project_id,include_backlog:true});
    requireThat(!page.truncated&&Array.isArray(page.items),'任务列表不完整，请核对后再建单');
    requireThat(!page.items.some(t=>!t.done&&t.project_id===p.project_id&&t.title.trim()===request.todo_title),
      '本项目已有同名未完成任务，请核对后使用准确的 todo_id，不能按标题自动合并');
  }
}

// The caller must explicitly request start_now after receiving authority to
// start. Scheduled work keeps its dates. An interrupted write is re-read first.
export async function startAction(port,view,decision){
  const id=decision.followup.todo_id;
  let t=await port.call('get_todo',{id});
  requireThat(t.id===id&&t.project_id===view.project_id&&!t.done,'行动归属或状态已变，未开工');
  const rows=await decisionPage(port,view.project_id,true);
  const actual=rows.find(d=>d.id===decision.id);
  requireThat(actual?.followup_revision===decision.followup_revision&&actual.followup?.action_unchanged===true&&
    actual.followup.todo_id===id,'授权后任务或去向已有变化，请先核对最新状态');
  if(!t.start_date){
    const date=today();
    t=await port.call('update_todo',{id,expected:t,start_date:date});
  }
  requireThat(t.id===id&&t.project_id===view.project_id&&!t.done&&t.start_date,'请核对任务日期后再开工');
  if(t.status!=='doing')await port.call('set_todo_status',{id,status:'doing',expected:t});
  const latest=await port.call('get_todo',{id});
  requireThat(latest.project_id===view.project_id&&latest.status==='doing'&&latest.start_date,'开工状态未核实，请接续原行动');
}
