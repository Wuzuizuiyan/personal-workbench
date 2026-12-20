// Rebuild the observation from host-owned events. The caller cannot supply
// counts, a pass result or an adoption date. Keep one revisioned row per run.
import {check,get,required,save} from './evidence.mjs';
import {sameMethod} from './scope.mjs';
import {comparison} from './effects.mjs';
const owner='plugin/workflow',collection='outcomes';
function marker(e,type){
  for(const s of e?.details.evidence||[]){
    if(!s.startsWith('wbq1:'))continue;
    const m=JSON.parse(s.slice(5));
    if(m.type===type)return m;
  }
}
export const startMatch=head=>head?.kind==='begin'?marker(head,'match'):undefined;
async function history(port,run_id){
  let after=0,current,origin;
  const events=[];
  do{
    const page=await port.call('read_run',{run_id,after,limit:64});
    current=page.current;origin=page.origin;
    check(current.provider===owner&&current.state==='completed'&&current.kind==='receipt',
      '工作流尚未交付，不能计入效果');
    events.push(...page.history);
    if(!page.next_after)break;
    check(page.next_after>after,'请核对原执行分页');
    after=page.next_after;
  }while(true);
  return {current,origin,events};
}
const find=(data,id,v)=>data?.items?.find(x=>x.id===id&&x.v===v);
function summary(events,rule,audit){
  const {id,v}=rule;
  const seal=events.at(-2);
  const result=seal?.kind==='finish'&&find(marker(seal,'result'),id,v);
  // Do not infer an action from a preflight, even a successful one. A
  // single progress event can carry several independently bound actions.
  const actions=new Map();
  for(const e of events){
    for(const s of e.details.evidence){
      if(!s.startsWith('wbq1:'))continue;
      const a=JSON.parse(s.slice(5));
      if(a.type!=='action'||a.proof!==true)continue;
      for(const i of a.checks)if(i<e.revision)
        for(const intent of a.intents)actions.set(i+'/'+intent,e.revision);
    }
  }
  const steps=[];
  for(const e of events){
    if(e.kind!=='checkpoint')continue;
    const m=marker(e,'check'),item=find(m,id,v);
    if(!item)continue;
    const action=actions.get(e.revision+'/'+m.intent);
    steps.push({revision:e.revision,intent:m.intent,origin:m.origin,timing:m.timing,
      covered:item.covered,excluded:item.excluded,passed:item.passed,
      action,occurrence:m.occurrence||e.revision,
      verified:!!(action&&item.passed&&m.timing==='before'&&result?.checks.includes(e.revision))});
  }
  const linked=[];
  for(const f of audit.feedback){
    if(f.change_id){
      if(f.change_id===id&&f.version===v)linked.push(f);
      continue;
    }
    // A single checked change is an unambiguous reference. With multiple
    // changes the event cannot establish which one the author corrected.
    if(!Number.isSafeInteger(f.event_revision)||f.event_revision<1||f.event_revision>events.length)continue;
    const step=steps.find(s=>s.revision===f.event_revision||s.action===f.event_revision);
    if(!step)continue;
    const refs=marker(events[step.revision-1],'check').items;
    const unique=refs.length===1&&(f.event_revision===step.revision||
      events[f.event_revision-1].details.evidence.filter(s=>s.startsWith('wbq1:')&&
        JSON.parse(s.slice(5)).type==='action').length===1);
    linked.push({...f,origin:unique?f.origin:'unknown'});
  }
  const feedback=[...new Map(linked.map(f=>[f.occurrence||f.revision,
    {revision:f.revision,origin:f.origin,event:f.event_revision}])).values()];
  return {id,v,steps,feedback};
}
function facts(a){
  const revision=a?.revision??0,feedback=a?.feedback??[];
  check(Number.isSafeInteger(revision)&&revision>=0&&Array.isArray(feedback)&&feedback.length<=128&&
    feedback.every(f=>Number.isSafeInteger(f.revision)&&f.revision>0&&f.revision<=revision),
    '请沿用本次审计修订与原始反馈');
  return {revision,feedback};
}
export async function observation(port,p){
  const run_id=required(p.run_id,'执行编号',128);
  const row=await get(port,collection,run_id);
  if(!row)return {run_id,saved:false};
  const {project_id,revision,items}=row.body;
  check(project_id===p.project_id,'审计记录与项目不符');
  return {run_id,saved:true,revision,items};
}
const currentFacts=(port,project_id,run_id)=>port.call('call_plugin',{
  plugin_id:'workflow',action:'audit_facts',params:{project_id,run_id}
});
export async function observeRun(port,p){
  const run_id=required(p.run_id,'执行编号',128);
  const {current,events,origin}=await history(port,run_id);
  check(current.project_id===p.project_id,'任务所属项目不符');
  const begin=events[0]?.kind==='begin'&&marker(events[0],'match');
  if(!begin)return {run_id,saved:false,legacy:true,items:[]};
  const recovered=events.slice(1).map(e=>marker(e,'match')).find(m=>m?.recovered);
  const match=recovered||begin;
  // A direct client cannot submit facts on behalf of the workflow.
  const audit=facts(port.supports?.('call_plugin')?await currentFacts(port,p.project_id,run_id):p.audit);
  const items=match.items.map(r=>summary(events,r,audit));
  const body={project_id:current.project_id,revision:audit.revision,run_id,task_type:begin.task_type,
    method:origin.method,started:current.created_at,at:current.updated_at,recovered:!!recovered,items};
  const prior=await get(port,collection,run_id);
  if(prior&&prior.body.revision>=audit.revision)
    return {run_id,saved:true,reused:true,revision:prior.body.revision,items:prior.body.items};
  await save(port,collection,run_id,'核对交付 · '+run_id,body,prior);
  return {run_id,saved:true,revision:audit.revision,items};
}

function outcome(item,b){
  if(!item)return {state:'未送达',outcome:'unknown',missing:true};
  const steps=item.steps;
  const first=steps[0];
  const corrected=item.feedback;
  const latest=b.application.when.map(intent=>steps.findLast(e=>e.intent===intent));
  const exempt=s=>s?.timing==='before'&&s.excluded.length===b.application.required.length;
  const allExempt=latest.every(exempt);
  const checked=!allExempt&&latest.every(s=>exempt(s)||s?.verified);
  const original=steps.filter(s=>!corrected.some(f=>f.event===s.revision||s.action&&f.event===s.action));
  function occurrences(origin){
    const seen=new Set(original.filter(s=>s.origin===origin&&!s.excluded.length).map(s=>s.occurrence));
    return seen.size+corrected.filter(f=>f.origin===origin).length;
  }
  const user=occurrences('user'),self=occurrences('self');
  const uncertain=corrected.some(f=>f.origin==='unknown');
  const initial=!uncertain&&b.application.when.every(intent=>{
    const c=steps.find(s=>s.intent===intent);
    return c?.passed&&c.origin==='first'&&!c.excluded.length;
  });
  const outcome=user?'user':self?'self':checked&&initial?'first':'unknown';
  const state=allExempt?'本次明确排除':!checked?'已送达，执行证据不足':
    user?'已执行，用户纠正':self?'已执行，自行修正':initial?'首次覆盖':'已执行，首次表现未知';
  return {state,outcome,checked,uncertain,exempt:allExempt,first_event:first?.revision,
    reminders:user||null,rework:null,steps,feedback:corrected};
}

// A recorded correction gives a lower bound, never an implicit zero.
// Compare explicit measurements only, scoped to the same subject and method.
async function measured(port,b,run_id,method,result){
  const notes=await get(port,'observations',run_id);
  const metrics={},conflicts=[];
  const related=(notes?.body.facts||[]).filter(f=>f.scope===b.scope&&f.subject===b.subject&&f.metrics_basis);
  for(const k of ['reminders','extra_reads','rework']){
    const values=new Set(related.map(f=>f.metrics[k]).filter(Number.isSafeInteger));
    if(values.size===1&&!(result[k]>[...values][0]))metrics[k]=[...values][0];
    else if(values.size)conflicts.push(k);
  }
  if(result.outcome==='first'&&(metrics.reminders>0||metrics.rework>0))conflicts.push('first');
  const base=b.adoption.baseline_method||method;
  const earlier=b.cases.filter(c=>sameMethod(c.method,base));
  const deltas=result.checked&&!result.uncertain&&!conflicts.length?comparison(earlier,metrics):[];
  return {metrics,conflicts,deltas};
}

// Look up the denominator independently of delivery receipts. Only the
// original begin can establish the work type, provider, method and date.
export async function coverage(port,row,p={},window){
  const b=row.body,a=b.adoption;
  if(!a||!b.application)return;
  const since=await get(port,'changes',row.key,a.revision);
  const until=b.retired&&await get(port,'changes',row.key,b.retired.revision);
  const page=window||await port.call('list_runs',{project_id:b.project_id,provider:owner,
    limit:Math.min(Number(p.limit)||12,12),offset:Number(p.offset)||0});
  const rows=[];
  const counts={eligible:0,matched:0,checked:0,first:0,self:0,user:0,unknown:0,exempt:0,missing:0,pending:0};
  const groups=new Map();
  for(const r of page.items){
    if(r.provider!==owner||r.project_id!==b.project_id||r.state!=='completed'||r.kind!=='receipt'||
      r.created_at<=since.updated_at||until&&r.created_at>=until.updated_at||
      b.cases.some(c=>c.run_id===r.run_id))continue;
    const date=r.updated_at.slice(0,10);
    if(p.from&&date<p.from||p.to&&date>p.to)continue;
    const run_id=r.run_id;
    const {origin,history}=await port.call('read_run',{run_id,after:0,limit:1});
    const m=startMatch(history[0]);
    if(!m||m.task_type!==b.application.task_type||a.method&&!sameMethod(a.method,origin.method))continue;
    const receipt=(await get(port,collection,run_id))?.body;
    const started=!!find(m,row.key,a.revision);
    const item=receipt?.items.find(x=>x.id===row.key&&x.v===a.revision);
    let fresh=false;
    if(receipt)try{
      fresh=(await currentFacts(port,b.project_id,run_id)).revision===receipt.revision;
    }catch{/* Missing grants and unreadable feedback are not a clean result. */}
    const result=fresh?outcome(item,b):{state:'结果待恢复',pending:true,outcome:'unknown'};
    const method=origin.method;
    if(fresh){
      Object.assign(result,await measured(port,b,run_id,method,result));
      result.rework=result.metrics.rework??null;
    }
    if(result.conflicts?.length){
      result.state='计数冲突，待核对';
      result.outcome='unknown';
    }
    const key=JSON.stringify([method?.object.source,method?.object.kind,method?.object.id,method?.version]);
    if(!groups.has(key))groups.set(key,{method,count:0,first:0,user:0,self:0,unknown:0,exempt:0,
      reminder_rate:{observed:0,corrected:0}});
    const group=groups.get(key);
    for(const v of [group,counts]){
      if(!result.exempt)v[result.outcome]++;
    }
    group.count++;
    const reminders=result.metrics?.reminders??result.reminders;
    if(!result.exempt&&!result.uncertain&&Number.isSafeInteger(reminders)&&!result.conflicts.length){
      group.reminder_rate.observed++;
      if(reminders>0)group.reminder_rate.corrected++;
    }
    counts.eligible++;
    if(started)counts.matched++;
    else counts.missing++;
    if(result.checked)counts.checked++;
    if(result.pending)counts.pending++;
    if(result.exempt){counts.exempt++;group.exempt++;}
    rows.push({run_id,at:r.updated_at,method,matched:started,revision:receipt?.revision,...result});
  }
  for(const g of groups.values())if(!g.reminder_rate.observed)g.reminder_rate=null;
  return {...counts,rows,groups:[...groups.values()],truncated:page.truncated,next_offset:page.next_offset};
}

// Totals always describe the visible slice. Unmeasured reminders and
// unobserved actions have their own labels instead of a fabricated zero.
export function linesFor(c){
  const lines=['适用 '+c.eligible+' 次 · 开工送达 '+c.matched+' 次 · 有行动依据 '+c.checked+' 次'];
  if(!c.eligible)return ['本页暂无符合采用时间及范围的交付，效果待观察'];
  lines.push('首次覆盖 '+c.first+' · 自行修正 '+c.self+' · 用户纠正 '+c.user+
    ' · 未知 '+c.unknown+(c.exempt?' · 本次排除 '+c.exempt:''));
  if(c.pending)lines.push(c.pending+' 次待恢复，暂不评价');
  for(const g of c.groups){
    const r=g.reminder_rate;
    lines.push([g.method?.object?.id,g.method?.version,r?'明确需用户纠正 '+r.corrected+'/'+r.observed+' 次':
      '提醒次数依据不足'].filter(Boolean).join(' · '));
  }
  const deltas=c.rows.flatMap(r=>r.deltas||[]);
  lines.push(deltas.length?'对照仅描述已有样本，不推断因果':'暂无可比计数，不能判断是否减少提醒或返工');
  return lines;
}
export function detailFor(r){
  const line=[r.at+' · '+r.state+' · '+r.run_id];
  if(r.matched===false&&r.checked)line.push('开工未送达，接续后已补查');
  if(r.steps?.length){
    const s=r.steps[0];
    line.push('首次核对 '+s.covered.length+' 项 · 明确排除 '+s.excluded.length+' 项 · 事件 '+s.revision);
    const events=r.steps.map(s=>s.revision+(s.action?' → '+s.action:'')).join('、');
    line.push('检查与行动事件　'+events);
  }
  if(r.revision>0)line.push('反馈修订 '+r.revision);
  for(const d of r.deltas||[])line.push(d.label+'　此前 '+d.n+' 次均值 '+d.before.toFixed(1)+' → 本次 '+d.after);
  return line.join('\n');
}
