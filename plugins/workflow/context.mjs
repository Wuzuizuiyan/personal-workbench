import {acceptanceBasis} from './assessment.mjs';
import {deliveryChangedAt,deliveryRows,lastAction,outcomeEvidence} from './quality.mjs';
// Project-bound views are rebuilt from the workbench on every read.
import {closing,decisionLimits} from './decision-followup.mjs';
import {direction,routeState} from './direction.mjs';
import {collaboration,collaborationNotices} from './collaboration.mjs';
import {agreementOf,awaitsUser,deliveryIssues,scopeGuard} from './agreement.mjs';
import {outside,digest, requireThat, strings, text, unique, keys} from './record.mjs';

export const groups=['todo_ids','decision_ids','link_ids'];
function ids(value) {
  const result=unique(strings(value,'关联编号',48,128),'关联编号');
  for(const v of result) requireThat(/^[A-Za-z0-9_-]+$/.test(v),'无效的关联编号');
  return result;
}

export function references(record) {
  const sets=Object.fromEntries(groups.map(k=>[k,new Set()]));
  for(const e of record.events) {
    for(const k of groups) for(const id of ids(e[k])) sets[k].add(id);
    for(const pair of e.detached||[]) {
      const [key,id]=pair.split('/');
      requireThat(key!=='decision_ids'||!record.events.some(item=>item.change?.decision_id===id||item.timing==='blocking'&&item.decision_ids.includes(id)),
        '方向调整必须保留决定和依据。要修订请另提变更');
      requireThat(groups.includes(key) && sets[key].delete(id),'解除的关联不存在，请先重新读取');
    }
  }
  requireThat(!sets.todo_ids.has(record.plan.work_id),'不能把本次工作关联到自身');
  return Object.fromEntries(groups.map(k=>[k,ids([...sets[k]])]));
}

export function additions(input) {
  return Object.fromEntries(groups.map(k=>[k,ids(input[k])]));
}

export function unlink(input) {
  if(!input.detach) {
    requireThat(input.reason===undefined,'只有解除关联才填写移除依据');
    return {};
  }
  keys(input.detach,groups);
  const detached=groups.flatMap(k=>ids(input.detach[k]).map(id=>k+'/'+id));
  requireThat(detached.length,'请选择要解除的关联');
  return {detached,reason:text(input.reason,'解除关联的依据')};
}

export async function items(port, name, args) {
  const page=await port.call(name,args);
  requireThat(Array.isArray(page.items) && !page.truncated,'列表不完整，请先核对工作台的 '+name+' 返回结果');
  return page.items;
}

// Deliberately do not follow document URLs or reach outside the selected project.
export async function related(port,record) {
  const project_id=record.plan.project_id;
  const ids=references(record);
  const byId=(values,keys,kind,projectCheck) => {
    const rows=new Map(values.filter(projectCheck).map(v=>[v.id,v]));
    return keys.map(id=>{
      const row=rows.get(id);
      if(!row) return {kind,id,status:'missing',title:'原关联已失效或移出项目'};
      const result={kind,id,title:row.title,status:row.status||'linked',updated_at:row.updated_at};
      if(kind==='decision')return {...result,context:row.context,resolution:row.resolution,source_ref:row.source_ref,
        followup_revision:row.followup_revision,hold:row.hold,followup:row.followup};
      if(kind==='link')return {...result,url:row.url,note:row.note};
      return {...result,note:row.note};
    });
  };
  const out=[];
  if(ids.todo_ids.length) {
    const rows=await items(port,'list_todos',{project_id,include_backlog:true});
    out.push(...byId(rows,ids.todo_ids,'todo',t=>t.project_id===project_id));
  }
  const watchCurrent=record.run&&!['finish','stop'].includes(record.events.at(-1).kind);
  if(ids.decision_ids.length||watchCurrent) {
    const rows=await items(port,'list_decisions',{project_id});
    // The desktop can make a ruling directly against the work. Only take
    // exact, live, same-project bindings. Do not import the entire backlog.
    if(watchCurrent)for(const row of rows){
      if(row.project_id===project_id&&row.status==='decided'&&row.followup?.kind==='current'&&
         row.followup.todo_id===record.plan.work_id&&!ids.decision_ids.includes(row.id))ids.decision_ids.push(row.id);
    }
    const decisions=byId(rows,ids.decision_ids,'decision',d=>d.project_id===project_id);
    for(const d of decisions)if(d.followup?.kind==='current')d.resolution_digest=await digest(d.resolution);
    out.push(...decisions);
  }
  if(ids.link_ids.length) {
    const folders=await items(port,'list_link_folders',{project_id});
    const rows=[];
    for(const folder of folders.filter(f=>f.project_id===project_id)) {
      const links=await items(port,'list_links',{folder_id:folder.id});
      rows.push(...links.filter(l=>l.folder_id===folder.id));
    }
    out.push(...byId(rows,ids.link_ids,'link',()=>true));
  }
  return out;
}

export function stateOf(record) {
  const events=record.events;
  const last=lastAction(events);
  const point=events.findLast(e=>['begin','pause','progress'].includes(e.kind));
  const sealed=last.kind==='finish';
  const stopped=last.kind==='stop';
  const [state,next]=({
    stop:[last.outcome==='failed'?'尝试失败':'已中止',last.next],
    pause:['已暂停',point.next],request:['待复核','将工作编号交给独立复核者'],
    pass:['已复核','核对证据并交付'],return:['需修正','根据复核意见修正并重新送审'],
    finish:['已交付','回看交付记录'],
  })[last.kind]||[point.kind==='pause'?'已暂停':'进行中',point.next];
  return {
    state,actor:last.actor,latest:sealed?last.result:stopped?last.summary:point.summary,next,
    action:point.action,deliverable:point.deliverable,warning:point.warning,blockers:point.blockers,
    reported_at:sealed?last.at:point.at,updated_at:last.at,
    alignment:point.alignment,corrections:events.filter(e=>e.correction).map(e=>e.correction),
    assumptions:point.assumptions||[], evidence:point.evidence||[],changes:point.changes||[],
    documents:sealed?last.documents:undefined,
  };
}

export async function packet(todo,record,refs,history=false) {
  const {plan,events}=record, last=lastAction(events);
  const current=stateOf(record);
  const team=collaboration(record);
  let agreement=agreementOf(record);
  const last_operation={kind:last.kind,actor:last.actor,at:last.at,
    summary:last.summary||last.findings||last.question||last.result||current.latest};
  const decided=refs.filter(r=>r.kind==='decision' && ['decided','dropped'].includes(r.status));
  const pending=refs.filter(r=>r.kind==='decision' && r.status==='pending');
  const decision_limits=decisionLimits(events,pending,decided,todo.id);
  const discussion_only=events.findLast(e=>e.discussion_only||e.resume_authorization)?.discussion_only===true;
  if(discussion_only){
    if(agreement)agreement={...agreement,prior_stage:agreement.stage,stage:'discussion',label:'只继续讨论'};
    current.state='已暂停';
    current.next='只继续讨论。重新获准实施后，单独登记恢复依据';
  }
  const start=events.findLastIndex(e=>e.transfer);
  const request=events.findLast((e,i)=>i>start&&e.kind==='request');
  const review=events.findLast((e,i)=>i>start&&(e.kind==='return'||e.kind==='pass'));
  const basis=await digest(refs);
  const stale=['pass','request'].includes(last.kind)&&(basis!==last.basis||
    request&&deliveryChangedAt(events)>events.lastIndexOf(request)+1);
  const reviewPending=request&&!['finish','stop'].includes(last.kind)&&(stale||last.kind!=='pass');
  const delivery_issues=deliveryIssues(agreement,team,current,reviewPending);
  if(!agreement&&!team?.sequence?.active&&reviewPending&&(plan.quality?.items.length||events.some(e=>e.recovered||e.transfer)||plan.route?.steps.length))
    delivery_issues.push('已发起的复核尚未通过或依据已失效，请先取得针对当前成果的复核');
  for(const limit of decision_limits)delivery_issues.push((limit.unconfirmed?'待核对已决定的行动 · ':'交付依赖未决定 · ')+limit.title);
  if(discussion_only)delivery_issues.push('按用户决定只继续讨论');
  if(todo.done&&!['finish','stop'].includes(last.kind))
    delivery_issues.unshift('待办已勾选完成，执行尚未交付。请核实实际成果，不能据此认定已验收。');
  const blockers=[];
  const change=record.run||agreement?direction(record,refs):null;
  const effective=change?.effective||plan;
  const route=routeState(record,effective,team);
  const ended=['finish','stop'].includes(last.kind);
  const scope_guard=last.kind==='stop'||last.kind==='finish'&&todo.done?undefined:await scopeGuard(todo,record);
  const proof_issues=[];
  let coverage;
  if(effective.sections){
    const lastProof=events.findLast(e=>e.correction||e.transfer||e.kind==='ruling'&&e.choice==='adopt'||
      e.kind==='progress'&&(e.step||e.changes?.length||e.evidence?.length||e.intent==='implement'));
    const {first,last:through,numbers}=effective.sections;
    const entries=lastProof?.coverage||[];
    const gaps=entries.filter(row=>row.gap).map(row=>row.section);
    coverage={...effective.sections,entries,gaps,complete:entries.length===(numbers?.length??through-first+1)&&!gaps.length};
    if(!ended&&!coverage.complete)proof_issues.push(gaps.length?'范围仍有缺口 · 第 '+gaps.join('、')+' 项':
      '请按顺序提交第 '+(numbers?.join('、')??first+' 至 '+through)+' 项的逐项依据 coverage');
  }
  if(plan.task_stamp&&!ended){
    const corrected=events.findLastIndex(e=>e.task_stamp);
    if(corrected>=0&&!events.some((e,i)=>i>corrected&&e.kind==='progress'&&
      (e.evidence?.some(outcomeEvidence)||e.handoffs?.some(h=>h.status==='done'&&outcomeEvidence(h.evidence)))))
      proof_issues.push('请按纠正后的范围和验收目标重新提交实际依据');
    if(route?.profile==='development'&&route.solo_basis){
      const build=route.completed[0]?.revision;
      const missing=effective.deliverables.flatMap((item,i)=>{
        const proof=events.findLast((e,j)=>j+1>build&&e.deliverable===item&&e.step?.id==='check');
        return proof&&effective.checks.every((_,k)=>outcomeEvidence(proof.evidence[k]))?[]:[i+1];
      });
      if(missing.length)proof_issues.push('当前实现版本缺少单人实测依据 · 第 '+missing.join('、')+' 项');
      route.missing_deliverables=missing;
    }
  }
  if(route?.steps.length&&!ended){
    if(route.next?.id==='decide'&&current.state==='进行中'&&!decision_limits.length&&(!agreement||agreement.stage==='implement')){
      current.state='待本人选择';
      current.next='请本人选定方案，再保留实际答复或决定位置';
    }
    if(route.next)delivery_issues.push('工作流尚待完成 · '+route.next.name+' · '+route.next.help);
    else if(effective.checks.some((_,i)=>!outcomeEvidence(current.evidence[i])))
      delivery_issues.push('请按当前流程的交付问题逐项提供可回查的依据');
    if(current.state==='已暂停'&&!agreement)delivery_issues.push('请先核对并恢复暂停的工作');
  }
  // A fallback profile has no ordered steps. It must still prove each
  // promised result, including the common case of just one deliverable.
  const fallback=plan.task_stamp&&route&&!route.steps.length;
  if(!ended&&(fallback||effective.deliverables?.length>1&&(route?.steps.length||plan.task_stamp))){
    const missing=deliveryRows(events,effective).flatMap((row,i)=>
      !row.evidence.some(outcomeEvidence)||effective.checks.some((_,j)=>!outcomeEvidence(row.evidence[j]))?[i+1]:[]);
    if(route)route.missing_deliverables??=missing;
    if(missing.length)proof_issues.push('缺少逐项交付依据 · 第 '+missing.join('、')+' 项');
  }
  delivery_issues.push(...proof_issues);
  if(agreement){
    change.effective.agreement=agreement;
    change.effective.authorization=agreement.label;
    if(awaitsUser(agreement)&&current.state!=='已暂停'&&!['finish','stop'].includes(last.kind)){
      current.state=agreement.label;
      current.next=({confirm:'等待用户确认复述，收到纠正只修订受影响部分',confirmed:'等待用户明确下一步授权',
        review:'等待用户审阅计划和明确实施授权',approved:'等待用户明确允许实施'})[agreement.stage];
    }
  }
  const unread=decision_limits.find(d=>d.unconfirmed);
  if(unread&&change&&!discussion_only&&!['stop','finish'].includes(last.kind)){
    change.effective.authorization='有已决定的调整，核对后再行动';
    current.state='待核对决定';
    if(agreement){
      agreement={...agreement,prior_stage:agreement.stage,stage:'reconcile',label:change.effective.authorization};
      change.effective.agreement=agreement;
    }
    current.next='先核对已决定的行动 · '+unread.title;
  }
  if(discussion_only&&change)change.effective.authorization='只继续讨论，用户重新授权前暂停实施';
  if(scope_guard){
    delivery_issues.unshift(scope_guard.message);
    if(current.state!=='已暂停')current.state='待核对目标';
    current.next=scope_guard.message;
  }else if(agreement?.revised&&agreement.stage==='align'&&!ended){
    current.next='按用户纠正重新说明范围和验收条件，原确认与成果不能替代本次核对';
  }
  if(last.kind!=='finish') {
    blockers.push(...delivery_issues);
    blockers.push(...collaborationNotices(team));
    if(current.warning)blockers.push(current.warning);
    if(current.blockers)blockers.push(...current.blockers);
    if(change?.changes.some(c=>c.status==='verify'))blockers.push('改向结论与原决定尚未核实，请先核对回执');
    // The initial event is saved before the guarded transition. All reads
    // after start_run have a run ID and must check the actual todo again.
    const opening=last.kind==='begin'&&!record.run&&plan.entry_version===1&&todo.status==='todo';
    if(!opening&&todo.status!=='doing') blockers.push('工作台待办状态为 '+todo.status+'，请人工核对实际进度');
    if(current.state==='已暂停')blockers.push('这项工作已暂停，请先重新核对目标');
    if(current.assumptions.length)blockers.push('还有未验证的假设');
    if(current.evidence.length!==effective.checks.length)blockers.push('请按验收问题逐项给出证据');
    const extra=outside(plan,current.changes);
    if(extra.length) blockers.push('核对范围外的改动 · '+extra.join('、'));
    if(plan.allowed_paths?.length&&!current.changes.length)blockers.push('请列明本次实际改动路径');
    for(const r of refs) {
      if(r.status==='missing') blockers.push('请核对失效的关联 '+r.id);
      else if(r.kind==='decision'&&r.status==='pending'&&!r.hold&&!decision_limits.some(d=>d.id===r.id))blockers.push('待决定 · '+r.title);
      else if(r.kind==='todo'&&r.status!=='done') blockers.push('待办尚未完成 · '+r.title);
    }
    if(stale) {
      current.state='需修正';
      current.next='关联内容已变化，请重新送审';
      blockers.push(current.next);
    } else if(last.kind==='return') blockers.push('复核要求修正，请先更新进展');
    else if(last.kind==='request') blockers.push('等待独立复核');
    else if((request||['建议','必须'].includes(plan.review_rule))&&last.kind!=='pass')blockers.push('建议对当前成果进行独立复核');
    if(todo.done&&last.kind!=='stop'){
      current.state='待核对';
      current.next=delivery_issues[0];
    }
  } else if(!todo.done&&record.run?.state==='completed'){
    current.next='本次已有交付回执。原待办现已重开，按执行编号核对后续工作。';
  } else if(!todo.done) {
    current.state='待收口';
    current.next=last.basis===basis?'核对原待办状态后按原参数重试交付':'交付时资料有变化，请用 progress 重新核对原目标、证据与复核要求';
  }
  if(last.kind==='finish'&&todo.done&&record.run?.state==='waiting'){
    current.state='待收口';current.next='请核对当日报告并按相同参数重试交付';
  }
  const reviewInfo=request?{request,response:review&&events.lastIndexOf(review)>events.lastIndexOf(request)?review:null,
    stale:stale || !['pass','request','return','finish'].includes(last.kind)}:null;
  return {
    closing:closing(events,pending),discussion_only,decision_limits,scope_guard,coverage,proof_issues,
    project_id:todo.project_id,work_id:todo.id,title:todo.title,head:await digest(record.run?[todo,refs,record.run.run_id,record.run.revision]:[todo,refs]),
    ...(record.run?{run_id:record.run.run_id,revision:record.run.revision,...change}:{}),
    plan,decided,pending,current,related:refs,blockers,agreement,last_operation,delivery_issues,
    ...(team?{collaboration:team}:{}),...(route?{route}:{}),
    notices:last.kind==='finish'?(last.notices||[]):blockers,
    ready:!blockers.length,can_finish:!delivery_issues.length&&!['finish','stop'].includes(last.kind)&&todo.status==='doing',
    review:reviewInfo,acceptance_basis:acceptanceBasis({...record,plan:effective},team,reviewInfo,current),
    task_status:todo.status,original_note:record.original,
    ...(history?{history:events}:{}),
  };
}
