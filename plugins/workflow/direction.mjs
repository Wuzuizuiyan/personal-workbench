// Direction changes always refer to a real decision. An observation, a path
// check or a free-form alignment sentence cannot change the agreed target.
import {keys,requireThat,strings,text,unique} from './record.mjs';
import {contentDesign,engineering,executionRoute,selectRoute,snapshot,stepsFor,workScope} from './rules.mjs';
import {outcomeEvidence} from './quality.mjs';

// Accept a complete affirmative instruction, never a substring of a
// refusal, a split assignment, or permission for one stage only.
const task='(?:这次|本次|这回|这一回|本轮|这轮|这次的?任务|本次的?任务|这个任务|这项工作|本任务|本次工作|这件事)';
const solo='(?:单人|一个人|独自|自己|单独|独立一人|自行|solo)';
const whole='(?:全程|全部|独立|整个|完整地?)?';
const action='(?:完成|做完|做|执行|处理|搞定|负责到底|完成并自查)';
const permission='(?:(?:我)?(?:同意|允许|授权|批准)|可以|请|就|直接)';
const mode='(?:采用|使用|用|走|按|改用|切换到|改为)?(?:单人模式|单人流程|单人自查模式|solo模式)';
const instruction=new RegExp('^'+task+'?'+permission+'?'+task+'?(?:就)?(?:由|让|交给)?(?:你|AI|主会话)'+
  task+'?(?:就|可以|来|直接)?(?:把'+task+')?'+whole+solo+'(?:来|去)?'+whole+action+task+'?(?:吧|就行了?|即可|就好)?$','i');
const explicitMode=new RegExp('^(?:'+task+permission+'?|'+permission+task+'?)(?:由你|你)?(?:'+mode+'|单人(?:执行|完成|处理|开发))'+task+'?(?:吧|就行|即可)?$','i');
const ask=new RegExp('^(?:关于|针对)?'+task+'?(?:是否(?:同意|允许|可以|授权)?|可否|能否|可以|同意|允许|要不要)'+task+'?(?:由|让)?(?:我|你|AI|主会话)?'+
  '(?:来)?(?:'+mode+'|'+whole+solo+'(?:来)?'+whole+action+')'+task+'?(?:吗|么)?$','i');
const allWork=/(?:本次|这次|本轮|这轮|该任务|本任务|这个任务)(?:的)?(?:所有|全部|整个|完整)(?:的)?(?:工作|任务|范围|交付(?:内容|物|项)?|事项|内容)|(?:本次|这次|本轮|这轮)(?:工作|任务|交付项)(?:全都|全部|所有)|(?:整个|全部|所有)(?:任务|工作|交付项)/;
function explicitConsent(goal,source,quote,question,brief){
  // Derive the scope from the task, not the client's description of why
  // the exception should apply. Never treat a named subset as the whole.
  const compact=s=>s.replace(/[\s「」“”《》]/g,'');
  const label=compact(goal);
  const items=brief.deliverables.map(compact);
  const distinct=s=>s&&!label.includes(s);
  const independent=s=>engineering(s)||contentDesign(s);
  const extra=brief.context.map(compact).filter(s=>distinct(s)&&independent(s));
  const remaining=items.filter(distinct);
  const partial=extra.length||remaining.length&&(items.some(s=>label.includes(s))||
    remaining.some(independent)||items.length>1&&!independent(label));
  const short=/^(?:可以|同意|好|好的|允许|确认|是|是的|yes|ok)[。！.!]*$/i.test(quote);
  if(short&&(!question||source===quote))return;
  let statement=compact(short?question:quote);
  if(!short){
    // Strip only conversational lead-ins. A refusal or a restriction on
    // one stage must never disappear when matching the final instruction.
    statement=statement.replace(/^(?:(?:好[的啊吧]?|可以|行啊?|没问题|(?:这[个项次]|本次)(?:任务|工作)?(?:很|比较|挺)?简单)[，,。！!]+)+/,'');
    if(/^(?:走|采用|使用|用|按|改用|切换到)(?:单人|solo)模式/i.test(statement))statement='本次'+statement;
  }
  const named=statement.includes(label);
  const names=[...new Set([...items,...extra,...(items.length<2||independent(label)?[label]:[])])]
    .filter(s=>s&&!items.concat(extra).some(other=>other!==s&&other.includes(s)));
  const listed=(!named||partial)&&names.length>0&&names.every(s=>statement.includes(s));
  const all=allWork.test(statement);
  if(listed){
    for(const name of names.sort((a,b)=>b.length-a.length))statement=statement.replace(name,'\0');
    statement=statement.replace(/\0(?:(?:[、，,；;和与及]|以及|再|并|然后)*\0)*(?:这[两二三四五六七八九十\d]+项)?/,'本任务');
  }else if(all){
    // Only replace the full-scope expression. Named limits must not vanish.
    statement=statement.replace(allWork,'本任务');
  }else{
    if(short&&!named)return;
    if(partial&&(named||extra.length||!independent(label)||items.some(s=>label.includes(s))))return;
    statement=statement.replace(label,'本任务');
  }
  statement=statement.replace(/[，,]/g,'').replace(/本任务(?:均|都|全都)/,'本任务');
  const allowed=short?ask.test(statement.replace(/[？?]$/,'')):
    [instruction,explicitMode].some(re=>re.test(statement.replace(/[。！.!]+$/,'')));
  if(allowed)return listed?'named_items':all?'whole_task':'task';
}

export function bindSolo(route,basis,goal,context={}){
  if(route?.mode!=='use'||route.collaboration!=='solo'||route.profile!=='development'){
    requireThat(basis===undefined,'只有单人开发需要提供 solo_basis');
    return route;
  }
  requireThat(basis,'单人例外需用 solo_basis 登记本人本次明确授权，缺少分派条件时保留待核验状态');
  keys(basis,['reason','source','scope','quote','question']);
  const reason=text(basis.reason,'单人依据的具体原因',500);
  requireThat(outcomeEvidence(reason)&&!['no_permission','unavailable','easy'].includes(reason),
    '单人依据须为本次明确例外，缺权限或图方便不能代替本人授权');
  const scope=text(basis.scope,'本人授权的本次范围，请填当前目标原文',500);
  requireThat(scope===goal,'本人单人授权仅适用于当前目标，不能跨范围引用');
  const source=text(basis.source,'本人明确同意单人完成的原话或可核对的位置',800);
  const quote=basis.quote===undefined?source:text(basis.quote,'本人同意单人完成的原话',800);
  const question=basis.question===undefined?undefined:text(basis.question,'用户答复所针对的原问题',1000);
  const brief=context.facts?context:workScope({...context,goal},context);
  const covers=explicitConsent(goal,source,quote,question,brief);
  requireThat(outcomeEvidence(source)&&covers,
    '本人单人授权须覆盖本次全部工作。请提供实际原话或完整问题及答复，不能用局部授权或客户端结论代替');
  const {solo_required,...assigned}=route;
  return {...assigned,solo_basis:{reason,scope,source,quote,question,covers,origin:'client_reported'}};
}

export function consentCovers(basis,brief){
  return basis.scope===brief.goal&&!!explicitConsent(brief.goal,basis.source,basis.quote,basis.question,brief);
}

// An exception belongs only to the approved scope. Changing that scope
// starts a fresh segment; an explicit new exception can be recorded later.
export function revokeSolo(view){
  const {solo_basis,completed,next,worked,standalone,since,transfers,missing_deliverables,...route}=view.route;
  const reason='目标已纠正，原单人例外不再有效';
  const restored=executionRoute({...route,source:'correction',reason,steps:stepsFor(route.profile,route.target)},'auto');
  return {from:route.profile,route:restored,reason,carry:'保留原目标与历史，不保留原单人授权或验证',
    checks:view.effective.checks,focus:view.effective.focus,previous:completed.map(s=>s.revision),retained:0};
}

// A corrected deliverable may need sample-based review or implementation.
// Start a fresh sequence, with no inherited self-check or receipts.
export function correctedRoute(view,revision,title,flows,brief){
  if(!view.route||view.route.profile==='development'||!revision)return;
  const {facts}=brief??workScope({...revision,goal:revision.goal??view.effective.goal},{title});
  const development=facts.some(engineering);
  if(!development&&(!['quick','general'].includes(view.route.profile)||!facts.some(contentDesign)))return;
  const profile=development?'development':'design';
  const prefs={default_profile:profile,extra_checks:view.plan.extra_checks||[]};
  const {risk,complexity}=view.route;
  const route=executionRoute(selectRoute(flows,prefs,{},{
    profile,routing:{risk,complexity}
  }));
  const {checks,focus}=snapshot(flows,prefs,route.profile);
  const reason=development?'纠正后的交付涉及软件实现，按新结果重新派发实现、实测与验收':
    '纠正后交付写作规则或模板，重新用样稿和场景推演核对';
  return {from:view.route.profile,route:{...route,source:'correction',reason},checks,focus,reason,
    carry:'原目标与旧材料仅供追溯',previous:view.route.completed.map(s=>s.revision),retained:0};
}

export function promise(p){
  const deliverables=unique(workScope(p).deliverables,'交付项');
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
  let revising=false,revision,pendingSections;
  for(const e of record.events){
    if(e.task_stamp){
      revising=true;
      revision=undefined;
      pendingSections=e.sections;
    }
    if(e.gate?.type==='restate')revision=e.gate;
    if(e.kind==='ruling'&&e.choice==='adopt'&&e.sections)effective.sections=e.sections;
    if(!revising&&e.gate?.type==='confirm'&&revision?.sections)effective.sections=revision.sections;
    if(revising&&e.gate?.type==='confirm'&&revision){
      const {scope,outcome,why}=revision.restatement;
      if(revision.goal)effective.goal=revision.goal;
      if(revision.clear_coverage)delete effective.sections;
      else if(revision.sections||pendingSections)effective.sections=revision.sections||pendingSections;
      effective.scope=scope;
      effective.why=why;
      effective.deliverables=revision.deliverables||[outcome];
      effective.acceptance=outcome;
      revising=false;
    }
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
        from_target:segment.target,target:t.route.target,retained:t.retained||0,
        revoked_source:segment.solo_basis?.source});
      segment=t.route;
      worked=false;
    }
    if(e.transfer||e.correction&&e.correction_scope!=='detail'||e.kind==='ruling'&&e.choice==='adopt'){
      completed.splice(e.transfer?.retained||0);
      since=i+1;
    }
    if(e.kind==='progress'&&(e.step||e.changes?.length||['implement','write'].includes(e.intent)||e.evidence?.length))worked=true;
    if(!e.step&&completed.length&&e.kind==='progress'&&(e.changes?.length||e.intent==='implement')){
      // A reported edit without a new outcome cannot leave prior validation current.
      const redo=segment.profile==='design'?'sample':segment.profile==='diagnosis'?'fix':'crosscheck';
      const start=completed.findIndex(s=>s.id===redo);
      completed.splice(segment.solo_basis?0:start<0?completed.length-1:start);
    }
    if(!e.step||i+1<=since)continue;
    const index=segment.steps.findIndex(s=>s.id===e.step.id);
    if(index<0)continue;
    completed.splice(index);
    completed.push({...e.step,revision:i+1,summary:e.summary,actor:e.actor,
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
  const solo=flow.profile==='development'&&flow.solo_basis;
  keys(raw,solo?['id','version','procedure','limits']:['id','source']);
  const index=flow.steps.findIndex(s=>s.id===raw.id);
  requireThat(index>=0,'当前流程没有该步骤，请核对 route.steps');
  requireThat(index<=flow.completed.length,'请先完成'+flow.next?.name);
  const step={id:raw.id};
  if(solo&&!preview){
    step.version=text(raw.version,'本次实际复测的版本 step.version',240);
    requireThat(outcomeEvidence(step.version)&&!/^(?:最新版?|当前|同上|本次|latest|head)$/i.test(step.version),'请指定固定版本或可定位的成果');
    if(step.id==='check'){
      const build=flow.completed[0];
      requireThat(build?.version===step.version,'自查必须复测已交回的同一版本，版本变化请重新交回实现');
      step.procedure=text(raw.procedure,'实测操作 step.procedure',600);
      step.limits=text(raw.limits,'未覆盖和未独立验证的范围 step.limits',600);
      requireThat(outcomeEvidence(step.procedure)&&outcomeEvidence(step.limits)&&
        step.procedure!==step.limits&&evidence.some(s=>outcomeEvidence(s)&&!build.evidence.includes(s)),
        '自查需给出不同于实现记录的实测结果，写明操作和未独立验证的范围');
    }else requireThat(raw.procedure===undefined&&raw.limits===undefined,'先交回实现，下一步单独报告实测');
  }
  if(step.id==='decide'){
    if(!preview||raw.source!==undefined)step.source=text(raw.source,'本人选择的原话或决定位置',800);
  }else requireThat(raw.source===undefined,'仅本人选择需要填写 source');
  if(!preview&&!['explore','hypothesize','decide'].includes(step.id))
    requireThat(evidence.some(outcomeEvidence),'请提供本步真实材料、操作或验证依据 evidence');
  return {step,next:flow.steps[index+1]?.help||'核对交付依据与未覆盖部分'};
}

export function transferUpdate(raw,view,flows,todo={title:view.title,note:view.original_note}){
  const flow=view.route;
  requireThat(flow,'旧执行请按原流程接续，不能套用新版分流');
  keys(raw,['to','reason','carry','source','target','collaboration','solo_basis']);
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
  const brief=workScope(view.effective,todo);
  if(view.plan.task_stamp&&flow.profile==='development'&&flow.next&&!soloBeforeWork){
    requireThat(to!=='quick'||!flow.requires_alignment,'风险或范围不允许切入轻量执行');
    requireThat(!view.agreement||view.agreement.stage==='implement','请先对齐需求并核对授权');
    requireThat(!flow.worked&&!flow.completed.length&&!team?.handoffs.some(h=>h.status!=='withdrawn'||h.dispatch)&&
      !brief.facts.some(engineering),'不能通过切换跳过已约定的开发、独立测试或验收');
    requireThat(outcomeEvidence(text(raw.source,'纠正误选流程的用户原话或位置',800)),
      '请提供用户纠正误选流程的具体依据');
  }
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
  const route=bindSolo(executionRoute(selectRoute(flows,prefs,{},{
    profile:to,routing:{risk:flow.risk,complexity:flow.complexity,target:raw.target}
  },view.effective.goal,brief),raw.collaboration??'auto'),raw.solo_basis,brief.goal,brief);
  if(route.solo_basis)requireThat(!flow.transfers.some(t=>t.revoked_source===route.solo_basis.source),
    '原单人授权已失效，请登记针对本次范围的新答复位置及原话');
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
