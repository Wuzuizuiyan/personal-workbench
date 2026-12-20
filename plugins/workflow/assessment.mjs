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
  const latest=events.findLast(e=>e.kind!=='finish');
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
    agreement:view.agreement,version:plan.version,
    ...(view.collaboration?{collaboration:view.collaboration}:{}),
    observed_effect:'unknown',
    ...(run?{run_id:run.run_id,revision:run.revision}:{})};
}
