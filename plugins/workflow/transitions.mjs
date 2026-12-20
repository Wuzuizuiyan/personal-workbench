// Explicit transitions keep one attempt independent of other branches.
// Side effects require a claim in the workbench before an executor runs.
import {text,strings,requireThat,digest} from './record.mjs';
import {items} from './context.mjs';
import {brief} from './decisions.mjs';

const clean=(v,n)=>text(v,n,600);
const answer=r=>r.state==='completed';
export function values(v){
  requireThat(v&&typeof v==='object'&&!Array.isArray(v),'输入或产出需为具名对象');
  return v;
}
async function question(port,plan,run_id,step,p){
  const {title,context}=brief(p.brief);
  const project_id=plan.project_id;
  const source_ref='流程 '+run_id+' · '+step.id;
  const existing=(await items(port,'list_decisions',{project_id})).filter(d=>d.source_ref===source_ref);
  requireThat(!existing.length||existing.length===1&&existing[0].context===context&&existing[0].title===title&&
    existing[0].status==='pending','已有同一执行步骤的决定，请先核对原问题');
  const d=existing[0]||await port.call('create_decision',{project_id,source_ref,source_kind:'session',title,context});
  requireThat(d.id&&d.project_id===project_id&&d.status==='pending','请核对待决定登记结果');
  return {state:'question',decision_id:d.id,reason:title,prompt:context+'\n\n'+title,
    options:p.brief.options.map(o=>o.choice.trim())};
}
function done(step,p,record){
  const outputs=values(p.outputs??{});
  const missing=step.outputs.filter(k=>!Object.hasOwn(outputs,k)||outputs[k]===null||outputs[k]==='');
  requireThat(!missing.length,'缺少约定产出　'+missing.join('、'));
  const evidence=strings(p.evidence,'验收依据',8,800);
  requireThat(evidence.length,'完成步骤需要可回查的验收依据');
  const choice=p.choice===undefined?undefined:text(p.choice,'本次分支取值',160);
  return {...record,state:'completed',result:clean(p.result,'本步实际成果'),outputs,evidence,choice};
}
async function confirm(port,plan,step,current,p){
  const rows=await items(port,'list_decisions',{project_id:plan.project_id});
  const d=rows.find(v=>v.id===current.decision_id&&v.project_id===plan.project_id);
  requireThat(d?.status==='decided'&&d.resolution,'请先取得本人答复、登记结论与依据，再核对原决定');
  requireThat(p.resolution===d.resolution,'答复与原决定不一致，请重新核对');
  const result=done(step,p,{decision_id:d.id,resolution:d.resolution});
  const decision=d.resolution.split(/\r?\n/,1)[0].trim();
  requireThat(current.options.includes(result.choice)&&[result.choice,'选择　'+result.choice].includes(decision),
    '决定首行必须是明确的单个选项，理由另起一行。未采用原选项时保留决定并结束本次流程');
  return result;
}
function matches(step,r,receipt){
  const {object}=step.tool;
  requireThat(receipt?.request_id===r.request_id,'写入需要先用本次请求编号查回执');
  if(object.source.startsWith('plugin/')){
    requireThat(receipt.provider===object.source.slice(7)&&receipt.operation===object.id,'回执与执行操作不符');
  }else requireThat(receipt.provider===object.source&&receipt.operation===object.id,'请核对外部工具回执与来源');
}

export async function verifyWrite(port,step,r,p){
  if(!step.tool?.write)return {};
  const peer=step.tool.channel==='plugin';
  const receipt=peer?await port.call('get_receipt',{request_id:r.request_id}):p.receipt;
  matches(step,r,receipt);
  requireThat(receipt.state==='completed','回执尚未确认成功，请核对真实成果，切勿再次写入');
  return {receipt:{request_id:r.request_id,operation:receipt.operation,provider:receipt.provider,
    state:receipt.state,source:peer?'workbench':'executor',verified_by_host:peer}};
}

// A provider can be changed or removed between attempts. The check before
// claiming, and the second permission check at dispatch, serve different roles.
export async function transition(port,state,p){
  const {plan,run_id,results,ready}=state;
  const step=plan.steps.find(v=>v.id===p.step);
  requireThat(step&&!step.children,'请选择可操作的步骤');
  const current=Object.hasOwn(results,step.id)?results[step.id]:undefined;
  const active=ready.find(v=>v.id===step.id);
  const actor=text(p.actor,'实际参与者',100);
  const attempted=current?.attempt||(Object.hasOwn(state.attempts,step.id)?state.attempts[step.id]:0);
  const attempt=attempted+1;
  const operation=p.operation;
  const write=step.tool?.write;
  const claimed=current?.state==='claimed';
  const unknown=current?.state==='unknown';
  const marker={actor,attempt};
  if(operation==='ask'){
    requireThat(active?.executor==='human','当前没有可以提问的人工步骤');
    return {...marker,...await question(port,plan,run_id,step,p)};
  }
  if(operation==='confirm'){
    requireThat(current?.state==='question','先登记需本人判断的待决定');
    return {actor,attempt:attempted,...await confirm(port,plan,step,current,p)};
  }
  if(operation==='claim'){
    requireThat(active&&active.executor!=='human','请先核对依赖、执行者和待决定');
    const authorization=step.tool?clean(p.authorization,'本次使用工具的授权依据'):undefined;
    const request_id=write?'workflow-'+await digest([run_id,step.id,attempt]):undefined;
    return {...marker,authorization,state:'claimed',request_id,inputs:active.inputs};
  }
  if(operation==='complete'){
    requireThat(claimed||unknown,'步骤尚未领取或已经完成');
    const evidence=await verifyWrite(port,step,current,p);
    return {...done(step,p,current),...evidence,actor};
  }
  if(operation==='fail'||operation==='pause'){
    requireThat(claimed,'只能暂停或报告当前执行中的步骤');
    const reason=clean(p.reason,'受阻情况');
    // Any failure after accepting a write is ambiguous to this plugin.
    return {...current,actor,reason,state:write?'unknown':operation==='pause'?'paused':'failed'};
  }
  if(operation==='reconcile'){
    requireThat((unknown||claimed)&&write&&p.request_id===current.request_id,
      '请先查本次写入的请求编号和实际产物');
    if(step.tool.channel==='plugin'){
      const known=await port.call('get_receipt',{request_id:current.request_id});
      requireThat(!known||!answer(known)&&known.state!=='pending','已有写入回执或仍在处理中，不能重复执行');
    }else{
      matches(step,current,p.receipt);
      requireThat(['absent','unknown'].includes(p.receipt.state),'先查对应外部回执。成功或处理中时不可重试');
    }
    const basis=clean(p.verification,'核实依据');
    requireThat(['applied','not_applied'].includes(p.outcome),'明确核实是否已经生效');
    if(p.outcome==='applied')return {...done(step,p,current),actor,verification:basis};
    return {...current,actor,state:'failed',reason:'已核实未生效',verification:basis};
  }
  throw Error('未知步骤操作');
}
