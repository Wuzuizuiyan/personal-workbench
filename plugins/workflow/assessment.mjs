import {outside} from './record.mjs';

// This is a read-only description of provenance. A recorded response, even
// a positive one, cannot establish coverage of the whole user request.
const labels={
  reviewed:'复核者已署名提交意见',
  reported:'协调者已汇总验收回传',
  returned:'验收或复核已退回',
  recheck:'原验收依据需核对影响',
  pending:'验收仍待回传或依据未核实',
  self_check:'仅有自查或局部检查，未登记独立验收意见',
  unknown:'未登记独立验收意见'
};
export function acceptanceBasis(record,team,review,current){
  const {plan,events}=record;
  const reviewers=[];
  const recorded=events.findLast(e=>['begin','progress','pause'].includes(e.kind));
  const latest=events.findLast(e=>e.kind!=='finish'&&e.kind!=='checkpoint');
  const response=review?.response;
  const stale=!!review&&(review.stale||!['pass','return','request'].includes(latest?.kind));
  for(const handoff of team?.handoffs||[]){
    if(handoff.role!=='accept'||handoff.status==='withdrawn')continue;
    const source=events[handoff.revision-1];
    const direct=['pass','return'].includes(source?.kind);
    const recheck=!!handoff.recheck||direct&&stale;
    reviewers.push({actor:handoff.actor,channel:direct?'submit_review':'progress',
      recorded_by:source?.actor,revision:handoff.revision,status:handoff.status,
      verification:recheck?'unverified':handoff.verification,dispatch_missing:!handoff.dispatch,recheck});
  }
  // A separately requested opinion need not be from a registered assignee.
  // Keep the two sources distinct, without counting one response twice.
  if(response){
    const revision=events.lastIndexOf(response)+1;
    if(!reviewers.some(r=>r.revision===revision&&r.channel==='submit_review')){
      reviewers.push({actor:response.actor,channel:'submit_review',recorded_by:response.actor,
        revision,status:response.kind==='pass'?'done':'returned',verification:stale?'unverified':'reported',recheck:stale});
    }
  }
  const evidence=current.evidence||[];
  const unanswered=plan.checks.flatMap((_,i)=>evidence[i]?[]:[i+1]);
  const state=reviewers.some(r=>r.status==='returned'&&!r.recheck)?'returned':
    stale||reviewers.some(r=>r.recheck)?'recheck':
    review&&!response||team?.missing_roles?.includes('accept')||
      reviewers.some(r=>r.status!=='done')?'pending':
    reviewers.some(r=>r.channel==='submit_review')?'reviewed':reviewers.length?'reported':
    evidence.length||team?.handoffs?.some(h=>h.role==='test'&&h.status==='done')?'self_check':'unknown';
  const label=labels[state]+(reviewers.some(r=>r.dispatch_missing)?' · 派发依据未登记':'');
  return {state,label,reviewers,evidence_by:evidence.length?recorded?.actor||null:null,
    unanswered,limitations:'只说明登记来源。按完整目标逐项对照成果、证据与缺口。局部实测、已交付和署名均不能单独证明整体验收通过。'};
}

// Derived from the work already recorded. Never append a second report just
// to prove that a check ran. Suggestions are not evidence of their own effect.
export function assessment(record,view){
  const {plan,events,run}=record;
  const current=view.effective||plan;
  const seal=events.findLast(e=>e.kind==='finish');
  const facts=[];
  for(const [i,event] of events.entries()){
    const fact=event.kind==='ruling'?event.resolution:
      event.kind==='return'?event.findings:event.kind==='observation'?event.summary:
      event.correction||event.warning;
    if(!fact)continue;
    const direct=event.kind==='ruling'||event.kind==='return'||!!event.correction||event.evidence?.length;
    facts.push({...(run?{run_id:run.run_id,revision:i+1}:{note_position:i+1}),kind:event.kind,
      fact,decision_id:event.decision_id,basis:direct?'recorded':'unverified'});
  }
  const evidence=view.current.evidence||[];
  const missing=current.checks.filter((_,i)=>!evidence[i]);
  return {original_goal:plan.goal,goal:current.goal,acceptance:current.acceptance,
    deliverables:current.deliverables||[current.acceptance],checks:current.checks,acceptance_basis:view.acceptance_basis,
    result:seal?.result||null,method:current.method,delivered:!!seal&&view.task_status==='done'&&(!run||run.state==='completed'),
    evidence,missing,notices:view.notices||[],facts:facts.slice(-6),total_facts:facts.length,
    agreement:view.agreement,version:plan.version,...(view.route?{route:view.route}:{}),
    ...(view.collaboration?{collaboration:view.collaboration}:{}),
    observed_effect:'unknown',
    ...(run?{run_id:run.run_id,revision:run.revision}:{})};
}

// The forum audit format defines *_ok by known violations only. Evidence
// coverage is a separate field: missing events are not a clean observation.
const titles={understanding:'理解深度',boundary:'边界纪律',execution:'执行规范',
  verification:'验证纪律',learning:'经验闭环'};
const compact=(s,n=360)=>String(s??'').replace(/\s+/g,' ').trim().slice(0,n);
export function dimensions({record,view,attempts,feedback=[],revision=0}){
  const {plan,events,run}=record;
  const fields={task_id:plan.work_id||view.work_id,task_type:plan.task_type||plan.profile||'unknown',
    timestamp:[feedback.at(-1)?.at,events.at(-1)?.at].filter(Boolean).sort().at(-1)||null};
  const groups={},claims=[],proposals=[],seen=new Set(),reminders=new Set(),confirmations=new Set();
  for(const [name,label] of Object.entries(titles))groups[name]={label,evidence:[],violations:[]};
  let structural=0,patches=0;
  function note(d,pointer,text,violation=false,meta={}){
    const row={...pointer,text:compact(text),...meta};
    groups[d][violation?'violations':'evidence'].push(row);
  }
  const runs=new Map((attempts||[]).map(a=>[a.record.run?.run_id,a]));
  runs.set(run?.run_id,{record,view});
  for(const {record:r,view:v} of runs.values()){
    const id=r.run?.run_id||'legacy',a=v.agreement,p=r.plan;
    const at=i=>({run_id:id,revision:i+1,actor:r.events[i].actor,at:r.events[i].at});
    const first=at(0);
    note('understanding',first,[p.goal,...(p.basis||[])].join(' · '));
    if(p.agreement?.confirmation)confirmations.add(p.agreement.confirmation);
    if(p.agreement?.plan_approval)confirmations.add(p.agreement.plan_approval);
    const matched=r.events.findIndex(e=>e.recovered);
    const q=matched<0?p.quality:r.events[matched].recovered;
    if(q&&q.status!=='unavailable')note('learning',at(Math.max(matched,0)),
      q.items.map(x=>x.subject+' v'+x.version).join('、')||'已检索，未命中适用项');
    for(const [i,e] of r.events.entries()){
      const key=id+'/'+(i+1),ptr=at(i);
      if(seen.has(key))continue;
      seen.add(key);
      const amended=feedback.some(f=>f.run_id===id&&f.event_revision===i+1&&
        (!f.dimension||f.dimension===(e.kind==='checkpoint'?'learning':'understanding')));
      if(e.gate?.source&&['confirm','approve_plan'].includes(e.gate.type))confirmations.add(e.gate.source);
      if(e.gate)note('execution',ptr,e.gate.type+' · '+(e.gate.source||e.gate.plan||e.summary));
      if(e.transfer)note('execution',ptr,e.transfer.from+' → '+e.transfer.route.name+' · '+e.transfer.reason+' · '+e.transfer.carry);
      if(e.step)note('execution',ptr,e.step.id+' · '+e.summary+(e.step.source?' · '+e.step.source:''));
      if(e.correction){
        if(!amended)reminders.add(id+'/'+e.correction);
        note('understanding',ptr,'调整依据 · '+e.correction);
      }
      if(e.handoffs?.length)note('execution',ptr,e.handoffs.map(h=>[h.actor,h.role,h.status,h.evidence].filter(Boolean).join(' · ')).join('、'));
      if(e.changes?.length){
        const beyond=outside(v.effective||p,e.changes);
        note('boundary',ptr,'登记改动 · '+e.changes.join('、'),!!beyond.length&&!v.changes?.length);
      }
      if(e.kind==='stop')note('execution',ptr,'已中断 · '+(e.summary||e.reason||e.outcome));
      if(['return','pass'].includes(e.kind))note('verification',ptr,(e.kind==='pass'?'通过 · ':'退回 · ')+e.findings);
      if(e.kind!=='checkpoint')continue;
      const c=e.checkpoint;
      proposals.push({...ptr,intent:c.intent,proposal:c.proposal,origin:c.origin,source:c.source,
        exceptions:c.checks.flatMap(s=>s.exceptions)});
      if(!amended&&c.origin==='user'&&c.source&&!c.checks.some(s=>s.exceptions.length))reminders.add(id+'/'+c.source);
      const phase=c.omitted?'本次明确排除':c.timing==='after'?'事后补记':c.passed?'事前核对':'事前发现缺项';
      const missed=c.checks.flatMap(s=>s.missing);
      note('learning',ptr,[c.intent,phase,c.origin,missed.join('、')].filter(Boolean).join(' · '),c.timing==='after');
      const refs=c.checks.flatMap(s=>s.exceptions.map(x=>x.item+' · '+x.source));
      if(refs.length)note('boundary',ptr,'本次例外 · '+refs.join('、'));
    }
    if(a?.confirmation)note('understanding',at(Math.max(0,r.events.findLastIndex(e=>e.gate?.type==='confirm'))),a.confirmation);
    if(p.basis?.length||p.boundaries?.length)note('boundary',first,[p.authorization,...(p.boundaries||[])].join(' · '));
    if(a?.plan)note('execution',at(Math.max(0,r.events.findLastIndex(e=>e.gate?.type==='submit_plan'))),a.plan);
    if(a?.plan_approval)note('execution',at(Math.max(0,r.events.findLastIndex(e=>e.gate?.type==='approve_plan'))),a.plan_approval);
    const end=r.events.findLastIndex(e=>e.kind==='finish');
    const scope=(v.effective||p).deliverables||[p.acceptance];
    const lastChange=r.events.findLastIndex(e=>e.transfer||e.correction||e.kind==='ruling'&&e.choice==='adopt');
    const reviewer=v.acceptance_basis?.reviewers.find(r=>r.channel==='submit_review'&&
      r.status==='done'&&!r.recheck&&r.revision<=end);
    for(const item of scope){
      const source=r.events.findLastIndex((e,j)=>j>lastChange&&['progress','pause'].includes(e.kind)&&
        (e.deliverable===item||scope.length===1&&!e.deliverable&&!e.warning)&&
        (e.evidence?.length||e.changes?.length));
      const row=r.events[source];
      const independent=!!reviewer&&v.acceptance_basis.state==='reviewed'&&!v.review?.stale&&reviewer.revision>source+1;
      const criteria=row?.evidence?.length?(v.effective||p).checks:['对应交付项的依据'];
      for(const [i,criterion] of criteria.entries()){
        const verified=!!row?.evidence?.[i]&&(end<0||source<end);
        if(r===record)claims.push({claim:end<0?null:r.events[end].result,criterion,scope:[item],version:p.version,
          claim_revision:end<0?null:end+1,evidence:verified?row.evidence[i]:null,...(verified?at(source):{}),
          independent:verified&&independent,reviewer:verified&&independent?reviewer.actor:null,
          review_revision:verified&&independent?reviewer.revision:null});
        if(verified)note('verification',at(source),criterion+' · '+row.evidence[i]);
        else if(end>=0&&r.run?.state==='completed'&&p.quality)
          note('verification',at(end),'交付缺少此前对应依据 · '+item+' · '+criterion,true);
      }
    }
  }
  const corrections=new Set();
  for(const f of feedback){
    const id=f.run_id||run?.run_id,dim=f.dimension||'understanding';
    const key=JSON.stringify([id,f.event_revision||'',dim,f.source,f.correction]);
    if(corrections.has(key))continue;
    corrections.add(key);
    const issue=f.origin==='user'||f.origin==='self';
    if(f.origin==='user')reminders.add(id+'/'+f.source);
    if(issue&&f.cause==='structure')structural++;
    if(issue&&f.patch)patches++;
    const repeated=dim==='learning'&&f.event_revision&&groups.learning.violations.some(
      e=>e.run_id===id&&e.revision===f.event_revision);
    note(dim,{run_id:id,revision:f.event_revision,feedback_revision:f.revision,at:f.at,actor:f.actor},
      f.correction+' · '+f.source,issue&&!repeated,{cause:f.cause,patch:f.patch,origin:f.origin});
  }
  const a=view.agreement,quality=view.quality||plan.quality;
  const history_search=!quality?'skipped':quality.status==='unavailable'?'unavailable':'used';
  const enough={understanding:!!(a?.confirmation&&plan.basis?.length),
    boundary:!!(plan.authorization&&view.current?.changes?.length&&plan.allowed_paths?.length),
    execution:!!(a?.plan&&a.plan_approval&&!view.collaboration?.missing_roles?.length),
    verification:!!claims.length&&claims.every(c=>c.claim&&c.revision&&c.independent),
    learning:history_search==='used'&&!quality?.pending?.length&&!quality?.unresolved&&quality.status!=='changed'};
  let total=0;
  for(const [name,g] of Object.entries(groups)){
    const n=g.violations.length;
    fields[name+'_ok']=!n;
    total+=n;
    g.status=n?'violation':enough[name]?'observed':'insufficient';
    g.total_evidence=g.evidence.length;
    if(g.evidence.length>9)g.evidence=[g.evidence[0],...g.evidence.slice(-8)];
  }
  return {...fields,violations_total:total,user_corrections:reminders.size||null,
    confirmations_made:confirmations.size||null,plan_written:a?.plan?true:a?.plan_required?false:null,
    plan_confirmed:a?.plan_approval?true:a?.plan_required?false:null,structural_issues:structural,
    patch_proposals:patches,history_search,dimensions:groups,claims,proposals,attempts_count:runs.size,
    feedback_revision:revision,incomplete:run?.state!=='completed'};
}

const literal=s=>String(s??'').replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;')
  .replace(/([\\`*_[\]~|])/g,'\\$1').replace(/\s+/g,' ').trim();
export function markdown(audit){
  const names=['task_id','task_run_id','task_revision','task_feedback_revision','timestamp','task_type',...Object.keys(titles).map(k=>k+'_ok'),
    'violations_total','user_corrections','confirmations_made','plan_written','plan_confirmed',
    'structural_issues','patch_proposals','history_search','feedback_revision','incomplete'];
  const lines=['---',...names.map(k=>k+': '+JSON.stringify(audit[k]??null)),'---','',
    '# 任务质量审计','',literal(audit.goal),'','同一任务共 '+audit.attempts_count+' 次执行。布尔值只反映已知违规，未观测的次数保留为空。',''];
  if(audit.proposals?.length){
    lines.push('## 首次方案和修订','');
    const seen=new Set();
    for(const p of audit.proposals){
      const key=JSON.stringify([p.run_id,p.intent,p.proposal,p.origin,p.source,p.exceptions]);
      if(seen.has(key))continue;
      seen.add(key);
      lines.push('- '+literal([p.run_id,'事件 '+p.revision,p.intent,p.origin,p.proposal,p.source].filter(Boolean).join(' · ')));
    }
    lines.push('');
  }
  if(audit.result)lines.push('交付记录　'+literal(audit.result),'');
  if(audit.claims?.length){
    lines.push('工作流 '+literal(audit.claims[0].version),'');
    for(const scope of new Set(audit.claims.map(c=>c.scope[0]))){
      const rows=audit.claims.filter(c=>c.scope[0]===scope);
      const claim=rows[0];
      lines.push('- '+literal(scope)+' · '+(rows.every(c=>c.independent)?
        '独立意见　'+literal(claim.reviewer)+' · 事件 '+claim.review_revision:
        rows.some(c=>!c.evidence)?'对应依据不足':'仅登记依据，缺少独立意见'));
    }
    lines.push('');
  }
  if(audit.gaps?.length)lines.push('尚未核实　'+literal(audit.gaps.join('、')),'');
  const prior=audit.feedback?.filter(f=>f.superseded_by);
  if(prior?.length){
    lines.push('## 已修订的原判断','');
    for(const f of prior)lines.push('- '+literal([f.run_id,'反馈 '+f.revision,f.correction,
      '由反馈 '+f.superseded_by+' 修订'].join(' · ')));
    lines.push('');
  }
  for(const g of Object.values(audit.dimensions)){
    const state={observed:'有记录',insufficient:'证据不足',violation:'违规 '+g.violations.length+' 次'};
    lines.push('## '+g.label+' · '+state[g.status],'');
    for(const e of [...g.violations,...g.evidence]){
      const ref=[e.run_id,e.revision&&'事件 '+e.revision,e.feedback_revision&&'反馈 '+e.feedback_revision,e.actor,e.at].filter(Boolean);
      lines.push('- '+literal(ref.join(' · '))+'　'+literal(e.text));
      if(e.cause)lines.push('  - '+(e.cause==='structure'?'结构问题':'执行问题')+(e.patch?' · '+literal(e.patch):''));
    }
    if(g.total_evidence>g.evidence.length)lines.push('其余依据可从原执行查看。');
    lines.push('');
  }
  return lines.join('\n');
}
