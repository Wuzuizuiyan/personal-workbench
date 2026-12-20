// Direction changes always refer to a real decision. An observation, a path
// check or a free-form alignment sentence cannot change the agreed target.
import {keys,requireThat,strings,text,unique} from './record.mjs';

export function promise(p){
  const deliverables=unique(strings(p.deliverables??[p.acceptance],'可验收交付项',32,1200),'交付项');
  requireThat(deliverables.length,'请至少说明一项可验收结果');
  return {deliverables,authorization:text(p.authorization??'未说明授权阶段，行动前核对用户原话','授权阶段',500),
    basis:strings(p.basis,'约定的原始依据',16,1000)};
}

export function movement(p,record){
  const {deliverables}=record.plan;
  const requested=p.deliverable;
  const value=Number.isInteger(requested)?deliverables[requested-1]:requested;
  const deliverable=deliverables.includes(value)?value:null;
  const warning=deliverable?undefined:'当前行动未对应已约定的交付项。请先核对原目标，恢复相关工作。确需改向再提出变更。';
  return {action:text(p.action??p.summary,'本步行动'),deliverable,warning,
    blockers:strings(p.blockers,'实际阻塞',12,400)};
}

export function change(p,plan){
  keys(p,['field','proposed','reason','impact','source']);
  const fields={goal:plan.goal,authorization:plan.authorization,deliverables:plan.deliverables,
    boundaries:plan.boundaries,priority:plan.priority||'沿用上次已确认的优先顺序',acceptance:plan.acceptance};
  requireThat(Object.hasOwn(fields,p.field),'请明确改变的是目标、验收、交付、边界、优先级还是授权');
  const before=fields[p.field];
  const proposed=Array.isArray(before)?unique(strings(p.proposed,'拟调整内容',32,1200),'拟调整内容'):text(p.proposed,'拟调整内容',p.field==='authorization'?500:1200);
  requireThat(proposed.length&&JSON.stringify(proposed)!==JSON.stringify(before),'请说明本次拟调整的具体差异');
  return {field:p.field,before,proposed,reason:text(p.reason,'调整理由',500),impact:text(p.impact,'调整影响',500),
    source:text(p.source,'提出调整的事实依据',500)};
}
const show=v=>Array.isArray(v)?v.join('、'):v;
export function explain(c){
  return ['原约定　'+show(c.before),'拟调整　'+show(c.proposed),'原因　'+c.reason,'影响　'+c.impact,'依据　'+c.source].join('\n');
}
export function direction(record,refs){
  const effective={...record.plan};
  const changes=[];
  for(const e of record.events){
    if(!e.change)continue;
    const d=refs.find(d=>d.kind==='decision'&&d.id===e.change.decision_id);
    const response=record.events.find(r=>r.decision_id===e.change.decision_id&&r.kind==='ruling');
    const confirmed=d?.status==='decided'&&response&&d.resolution===response.resolution;
    const status=confirmed?response.choice:d?.status==='dropped'?'withdrawn':d?.status==='pending'?'pending':'verify';
    if(status==='adopt')effective[e.change.field]=e.change.proposed;
    changes.push({...e.change,status,resolution:d?.resolution});
  }
  const observation=record.events.findLast(e=>e.kind==='observation');
  return {effective,changes,observation};
}
