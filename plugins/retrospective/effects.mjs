// A later observation can document change. It cannot establish causality.
// Missing measurements stay absent and a second reviewer is not a second run.
import {check,metrics,required,resolveCase} from './evidence.mjs';
import {collection,decision,editing,update,explain} from './changes.mjs';
import {directory,sameMethod} from './scope.mjs';
import {appliedSkill} from './skill.mjs';

const labels={reminders:'重复提醒',extra_reads:'额外读取',rework:'返工'};
function equal(a,b){
  return a?.source===b?.source&&a?.kind===b?.kind&&a?.id===b?.id;
}
export function comparison(cases,newMetrics){
  const rows=[];
  for(const k of metrics){
    if(!Object.hasOwn(newMetrics,k))continue;
    const values=new Map();
    for(const c of cases){
      if(!Object.hasOwn(c.metrics,k))continue;
      if(!values.has(c.run_id))values.set(c.run_id,new Set());
      values.get(c.run_id).add(c.metrics[k]);
    }
    const comparable=[...values.values()].filter(s=>s.size===1).map(s=>[...s][0]);
    if(!comparable.length)continue;
    const n=comparable.length;
    const before=comparable.reduce((a,b)=>a+b,0)/n;
    rows.push({metric:k,label:labels[k],before,n,after:newMetrics[k],delta:newMetrics[k]-before,
      disputed:values.size-n});
  }
  return rows;
}
export async function adopt(port,p){
  const row=await editing(port,p),b=row.body;
  check(!b.adoption,'已经登记采用时间，请按原记录回查');
  let adoption;
  if(b.skill)adoption=await appliedSkill(port,b);
  else{
    // Record a separately authorized fact. A decision is not permission for
    // this plugin to write a method, activate an extension or change settings.
    const d=await decision(port,b.project_id,p.decision_id||b.request?.id||b.decision?.id);
    const answer=d.resolution.split(/\r?\n/,1)[0].trim();
    const intended=d.source_ref==='工作改进 '+row.key&&answer==='采纳'&&(!b.application||b.request?.id===d.id);
    check(intended||answer==='采纳改进 '+row.key,'需要对应本次改进且明确采纳的决定。暂缓、否决及无关结论不能作为采用依据');
    check(d.resolution===p.resolution,'请原样引用本人结论，不可从建议推断选择');
    adoption={channel:'reported',decision:d,proof:required(p.proof,'实际采用的依据',700),actor:required(p.actor,'核对人',100)};
  }
  if(b.application){
    check(!p.method||sameMethod(b.application.method,p.method),'不能在采用时改变已确认的方法范围');
    if(b.application.method)adoption.method=b.application.method;
  }else if(p.method){
    const m=p.method;
    check(m.object?.source&&m.object?.kind&&m.object?.id&&typeof m.version==='string'&&m.version,'请明确用于以后对比的完整方法及版本');
    adoption.method=m;
  }
  if(p.baseline_method){
    const m=p.baseline_method;
    check(adoption.method&&b.cases.some(c=>c.method&&equal(c.method.object,m.object)&&c.method.version===m.version),
      '跨方法比较需指定已引用的原方法版本，以及实际采用的目标方法版本');
    adoption.baseline_method=m;
  }
  // The immutable row date, not an agent-provided date, is the baseline.
  adoption.revision=row.revision+1;
  if(b.application)return explain(await directory(port,row,{...b,adoption}));
  return update(port,row,{adoption});
}

export async function retire(port,p){
  const row=await editing(port,p),b=row.body;
  check(b.adoption&&b.application&&!b.retired,'只能停用已采用且仍在使用的检查');
  const retired={actor:required(p.actor,'核对人',100),reason:required(p.reason,'停用依据',600),revision:row.revision+1};
  return explain(await directory(port,row,{...b,retired},true));
}

export async function followup(port,p){
  const row=await editing(port,p),b=row.body;
  check(b.adoption,'先核对已采用的改动及依据。提交建议后效果仍为待观察');
  const {source:s,fact:f}=await resolveCase(port,p.case);
  check(s.project_id===b.project_id&&f.scope===b.scope&&f.subject===b.subject,'需要相同项目、适用范围和主题的后续观察');
  check(!b.cases.some(v=>v.run_id===s.run_id)&&!b.followups.some(v=>v.run_id===s.run_id),
    '请保留原始工作，使用另一项尚未计入的后续执行');
  check(f.category!=='unknown'&&f.basis,'后续现象缺少支持依据');
  const since=await port.call('store_get',{collection,key:row.key,revision:b.adoption.revision});
  const run=await port.call('read_run',{run_id:s.run_id});
  check(since&&run.current.created_at>since.updated_at&&run.current.state==='completed',
    '只有采用以后新开始并完成的同类工作才能评价效果');
  const expected=b.adoption.method;
  if(expected)check(equal(s.method?.object,expected.object)&&s.method?.version===expected.version,
    '新工作使用的方法版本不符');
  const baseline=b.adoption.baseline_method||s.method;
  const comparable=b.cases.filter(c=>c.method&&baseline&&equal(c.method.object,baseline.object)&&
    c.method.version===baseline.version);
  const proof=required(p.proof,'本次确实使用了该改进的依据',640);
  const followups=[...b.followups,{run_id:s.run_id,id:f.id,revision:f.revision,at:s.at,proof,
    finding:f.finding,method:s.method,baseline_method:baseline,counterexample:f.counterexample,deltas:comparison(comparable,f.metrics)}];
  return update(port,row,{followups});
}
