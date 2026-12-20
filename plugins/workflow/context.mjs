// Project-bound views are rebuilt from the workbench on every read.
import {direction} from './direction.mjs';
import {collaboration,collaborationNotices} from './collaboration.mjs';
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
      requireThat(key!=='decision_ids'||!record.events.some(item=>item.change?.decision_id===id),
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
      if(kind==='decision')return {...result,context:row.context,resolution:row.resolution,source_ref:row.source_ref};
      if(kind==='link')return {...result,url:row.url,note:row.note};
      return {...result,note:row.note};
    });
  };
  const out=[];
  if(ids.todo_ids.length) {
    const rows=await items(port,'list_todos',{project_id,include_backlog:true});
    out.push(...byId(rows,ids.todo_ids,'todo',t=>t.project_id===project_id));
  }
  if(ids.decision_ids.length) {
    const rows=await items(port,'list_decisions',{project_id});
    out.push(...byId(rows,ids.decision_ids,'decision',d=>d.project_id===project_id));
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
  const last=events.at(-1);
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
  const {plan,events}=record, last=events.at(-1);
  const current=stateOf(record);
  const team=collaboration(record);
  const request=events.findLast(e=>e.kind==='request');
  const review=events.findLast(e=>e.kind==='return'||e.kind==='pass');
  const basis=await digest(refs);
  const stale=['pass','request'].includes(last.kind) && basis!==last.basis;
  const blockers=[];
  const change=record.run?direction(record,refs):null;
  if(last.kind!=='finish') {
    blockers.push(...collaborationNotices(team));
    if(current.warning)blockers.push(current.warning);
    if(current.blockers)blockers.push(...current.blockers);
    if(change?.changes.some(c=>c.status==='verify'))blockers.push('改向结论与原决定尚未核实，继续沿用原约定');
    if(todo.status!=='doing') blockers.push('工作台待办状态为 '+todo.status+'，请人工核对实际进度');
    if(current.state==='已暂停')blockers.push('这项工作已暂停，请先重新核对目标');
    if(current.assumptions.length)blockers.push('还有未验证的假设');
    if(current.evidence.length!==plan.checks.length)blockers.push('请按验收问题逐项给出证据');
    const extra=outside(plan,current.changes);
    if(extra.length) blockers.push('核对范围外的改动 · '+extra.join('、'));
    if(plan.allowed_paths?.length&&!current.changes.length)blockers.push('请列明本次实际改动路径');
    for(const r of refs) {
      if(r.status==='missing') blockers.push('请核对失效的关联 '+r.id);
      else if(r.kind==='decision'&&r.status==='pending') blockers.push('待决定 · '+r.title);
      else if(r.kind==='todo'&&r.status!=='done') blockers.push('待办尚未完成 · '+r.title);
    }
    if(stale) {
      current.state='需修正';
      current.next='关联内容已变化，请重新送审';
      blockers.push(current.next);
    } else if(last.kind==='return') blockers.push('复核要求修正，请先更新进展');
    else if(last.kind==='request') blockers.push('等待独立复核');
    else if((request||['建议','必须'].includes(plan.review_rule))&&last.kind!=='pass')blockers.push('建议对当前成果进行独立复核');
    if(todo.done)current.state='待核对';
  } else if(!todo.done) {
    current.state='待收口';
    current.next=last.basis===basis?'核对原待办状态后按原参数重试交付':'交付时资料有变化，请用 progress 重新核对原目标、证据与复核要求';
  }
  if(last.kind==='finish'&&todo.done&&record.run?.state==='waiting'){
    current.state='待收口';current.next='请核对当日报告并按相同参数重试交付';
  }
  const decided=refs.filter(r=>r.kind==='decision' && ['decided','dropped'].includes(r.status));
  const pending=refs.filter(r=>r.kind==='decision' && r.status==='pending');
  return {
    project_id:todo.project_id,work_id:todo.id,title:todo.title,head:await digest(record.run?[todo,refs,record.run.run_id,record.run.revision]:[todo,refs]),
    ...(record.run?{run_id:record.run.run_id,revision:record.run.revision,...change}:{}),
    plan,decided,pending,current,related:refs,blockers,
    ...(team?{collaboration:team}:{}),
    notices:last.kind==='finish'?(last.notices||[]):blockers,
    ready:!blockers.length,can_finish:!['finish','stop'].includes(last.kind)&&todo.status==='doing',
    review:request?{request,response:review&&events.lastIndexOf(review)>events.lastIndexOf(request)?review:null,
      stale:stale || !['pass','request','return','finish'].includes(last.kind)}:null,
    task_status:todo.status,original_note:record.original,
    ...(history?{history:events}:{}),
  };
}
