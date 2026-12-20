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
    result:seal?.result||null,method:current.method,delivered:!!seal&&view.task_status==='done'&&(!run||run.state==='completed'),
    evidence,missing,notices:view.notices||[],facts:facts.slice(-6),total_facts:facts.length,
    ...(view.collaboration?{collaboration:view.collaboration}:{}),
    observed_effect:'unknown',
    ...(run?{run_id:run.run_id,revision:run.revision}:{})};
}
