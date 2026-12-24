// Direction changes always refer to a real decision. An observation, a path
// check or a free-form alignment sentence cannot change the agreed target.
import {keys,requireThat,strings,text,unique} from './record.mjs';
import {executionRoute,selectRoute,snapshot} from './rules.mjs';
import {outcomeEvidence} from './quality.mjs';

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
    // Only the working method changes. Goal, authority, task type,
    // path limits and the original plan are never supplied by a transfer.
    if(e.transfer){
      const {route,checks,focus}=e.transfer;
      Object.assign(effective,{profile:route.profile,name:route.name,route,checks,focus});
    }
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

// Rebuild each segment against its own frozen steps. Only extending a
// completed draft or diagnosis can retain the common prefix as proof.
export function routeState(record,effective,team){
  const route=effective.route;
  if(!route)return;
  const completed=[],transfers=[];
  let segment=record.plan.route,since=0,worked=false;
  for(const [i,e] of record.events.entries()){
    if(e.transfer){
      const t=e.transfer;
      transfers.push({revision:i+1,from:t.from,to:t.route.profile,name:t.route.name,reason:t.reason,
        carry:t.carry,source:t.source,actor:e.actor,previous:t.previous,
        from_target:segment.target,target:t.route.target,retained:t.retained||0});
      segment=t.route;
      worked=false;
    }
    if(e.transfer||e.correction||e.kind==='ruling'&&e.choice==='adopt'){
      completed.splice(e.transfer?.retained||0);
      since=i+1;
    }
    if(e.kind==='progress'&&(e.step||e.changes?.length||e.intent==='implement'||e.evidence?.length))worked=true;
    if(!e.step&&completed.length&&e.kind==='progress'&&(e.changes?.length||e.intent==='implement')){
      // A reported edit without a new outcome cannot leave prior validation current.
      const redo=segment.profile==='design'?'sample':segment.profile==='diagnosis'?'fix':'crosscheck';
      const start=completed.findIndex(s=>s.id===redo);
      completed.splice(start<0?completed.length-1:start);
    }
    if(!e.step||i+1<=since)continue;
    const index=segment.steps.findIndex(s=>s.id===e.step.id);
    if(index<0)continue;
    completed.splice(index);
    completed.push({id:e.step.id,revision:i+1,summary:e.summary,actor:e.actor,source:e.step.source,
      evidence:e.evidence||[]});
  }
  const development=route.profile==='development';
  const standalone=route.profile==='quick'||development&&team?.mode==='solo';
  const steps=route.steps;
  if(development&&!standalone){
    for(const step of steps){
      const rows=team.handoffs.filter(h=>h.role===step.id&&h.status!=='withdrawn');
      if(!rows.length||team.missing_roles.includes(step.id)||rows.some(h=>h.status!=='done'||h.verification!=='reported'))break;
      const last=rows.reduce((a,b)=>a.revision>b.revision?a:b);
      completed.push({id:step.id,revision:last.revision,summary:last.evidence,actor:last.actor});
    }
  }
  const next=steps[completed.length]||null;
  return {...route,steps,completed,next,since,transfers,standalone,worked};
}

export function stepUpdate(input,view,evidence,preview=false){
  const flow=view.route;
  requireThat(flow?.steps.length,'当前工作没有分步流程，请按原约定接续');
  requireThat(flow.profile!=='development'||flow.standalone,'开发分工由实际派发、交回和独立签回推进');
  const raw=typeof input==='string'?{id:input}:input;
  keys(raw,['id','source']);
  const index=flow.steps.findIndex(s=>s.id===raw.id);
  requireThat(index>=0,'当前流程没有该步骤，请核对 route.steps');
  requireThat(index<=flow.completed.length,'请先完成'+flow.next?.name);
  const step={id:raw.id};
  if(step.id==='decide'){
    if(!preview||raw.source!==undefined)step.source=text(raw.source,'本人选择的原话或决定位置',800);
  }else requireThat(raw.source===undefined,'仅本人选择需要填写 source');
  if(!preview&&!['explore','hypothesize','decide'].includes(step.id))
    requireThat(evidence.some(outcomeEvidence),'请提供本步真实材料、操作或验证依据 evidence');
  return {step,next:flow.steps[index+1]?.help||'核对交付依据与未覆盖部分'};
}

export function transferUpdate(raw,view,flows){
  const flow=view.route;
  requireThat(flow,'旧执行请按原流程接续，不能套用新版分流');
  keys(raw,['to','reason','carry','source','target','collaboration']);
  const to=text(raw.to,'切换到的流程',40);
  const soloBeforeWork=to==='development'&&flow.profile===to&&raw.collaboration==='solo'&&
    !flow.standalone&&!flow.worked&&!view.collaboration?.handoffs.length;
  requireThat(to!==flow.profile||soloBeforeWork||raw.target&&raw.target!==flow.target,'当前已在该流程');
  requireThat(to!=='auto'&&flows.profiles.some(p=>p.id===to),'请选择明确的目标流程');
  requireThat(flows.version===view.plan.version,'流程库版本已变化，请按原版本接续');
  requireThat(!view.decision_limits.length&&!view.discussion_only,'请先核对当前待决定或授权');
  requireThat(!view.review||view.review.response?.kind==='pass'&&!view.review.stale,'请先处理未结复核或退回意见');
  const team=view.collaboration;
  requireThat(!team?.missing_roles.length&&!team?.handoffs.some(h=>h.status!=='withdrawn'&&
    (h.status!=='done'||h.verification!=='reported')),'请先结清分工、退回和必需回传');
  requireThat(!view.plan.required_roles,'已明确要求的独立分工沿用原约定，不能通过切换变更');
  const extending=to===flow.profile&&!soloBeforeWork;
  if(extending)requireThat(flow.target==='draft'&&raw.target==='final'||flow.target==='cause'&&raw.target==='repair',
    '同一流程只可从草案继续定稿，或从定位原因继续修复。缩减交付请先核对原约定');
  if(flow.next&&(flow.worked||flow.completed.length||team?.handoffs.some(h=>h.status!=='withdrawn'))){
    requireThat(flow.profile!=='development','不能通过切换跳过已开始的实现、实测或验收');
    requireThat(!['final','repair'].includes(flow.target),'已承诺的定稿或修复尚未完成，请先核对原交付范围');
  }
  const reason=text(raw.reason,'切换原因',500),carry=text(raw.carry,'沿用的结论、材料或位置',1000);
  const prefs={default_profile:to,extra_checks:view.plan.extra_checks||[]};
  if(raw.collaboration!==undefined)
    requireThat(to==='development'&&raw.collaboration==='solo','切换只允许在开发阶段明确选择单人自查');
  const route=executionRoute(selectRoute(flows,prefs,{},{
    profile:to,routing:{risk:flow.risk,complexity:flow.complexity,target:raw.target}
  },to==='quick'?view.effective.goal:''),raw.collaboration??view.plan.collaboration);
  requireThat(route.profile===to&&!(to==='quick'&&flow.requires_alignment),'风险或范围不允许切入轻量执行');
  route.source='transfer';
  route.reason=reason;
  const implementing=['development','quick'].includes(to)||route.target==='repair';
  const source=implementing||extending||raw.source!==undefined?text(raw.source,'本次实施或扩展交付的用户依据',800):undefined;
  const {checks,focus}=to===flow.profile?view.effective:snapshot(flows,prefs,to);
  if(to===flow.profile)route.name=flow.name;
  return {from:flow.profile,route,checks,focus,reason,carry,source,previous:flow.completed.map(s=>s.revision),
    retained:extending?flow.completed.length:0};
}
