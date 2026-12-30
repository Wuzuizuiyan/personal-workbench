// Instances are independent project executions, linked to the work that
// requested them. No scheduler, prompt runner or client history is required.
import {requireThat,text,keys} from './record.mjs';
import {frontier,toolInfo} from './program.mjs';
import {items} from './context.mjs';
import {transition,values} from './transitions.mjs';

const terminal=s=>['failed','completed','cancelled'].includes(s);
const objectRef=(kind,id)=>({object:{source:'workbench',kind,id},relation:'related'});
export const tag='procedure/1';
async function read(port,p){
  const run_id=text(p.run_id,'执行编号',128);
  const {current,origin,latest}=await port.call('read_run',{run_id});
  requireThat(current.provider===port.provider&&origin.data?.tag===tag,'请选择本工作流的组合执行');
  requireThat(!p.project_id||current.project_id===p.project_id,'执行不属于当前项目');
  const {steps,method,work_id,key,method_checks}=origin.data;
  const {results,attempts,extra}=latest.details.data;
  const plan={project_id:current.project_id,steps,method,work_id,key,method_checks,goal:origin.goal,
    boundaries:origin.boundaries,authorization:origin.authorization,parameters:{...origin.parameters,...extra}};
  const next=terminal(current.state)?{status:current.state,ready:[],working:[],blocked:[],skipped:latest.details.data.skipped}:
    await frontier(port,plan,results);
  return {plan,results,attempts,extra,run_id,revision:current.revision,...next};
}

const hint=s=>s.status==='completed'?'核对交付物，并在关联工作中收口':
  s.status==='failed'||s.status==='cancelled'?'保留本次结果，需要时另行开始':
  s.ready.map(r=>r.title+(r.executor==='human'?'（待本人判断）':'')).slice(0,4).join('、')||
  s.working.map(r=>r.id+' · '+r.actor).slice(0,4).join('、')||
  s.blocked[0]?.reason||'核对依赖';
export function snapshot(s){
  const {plan,run_id,revision,status,ready,working,blocked,skipped,results}=s;
  const {steps,...context}=plan;
  const message=[context.goal,context.method.title+' · v'+context.method.revision,
    '本次授权　'+context.authorization,...context.boundaries,
    ...(context.method_checks||[]).map(c=>c.warning),'下一步　'+hint(s),
    ...blocked.map(b=>b.id+' · '+b.reason+(b.decision_id?' · '+b.decision_id:'')),
    ...Object.entries(results).filter(([,v])=>v.result).map(([id,v])=>id+' · '+v.result),
    '执行编号　'+run_id+' · 版本 '+revision].join('\n');
  return {run_id,revision,status,...context,ready,working,blocked,skipped,results,message};
}

export function entry(s,actor,operation,summary,refs=[],item={}){
  const {status,results,attempts,extra,skipped}=s;
  const blockers=s.blocked.slice(0,12).map(b=>(b.id+' · '+b.reason).slice(0,140));
  if(item.decision_id)refs.push(objectRef('decision',item.decision_id));
  return {actor,kind:'procedure.'+operation,state:status,summary,
    details:{action:summary,deliverable:item.result||'',next:hint(s),refs,blockers,
      evidence:item.evidence||[item.reason,item.verification].filter(Boolean),
      data:{results,attempts,extra,skipped,operation}}};
}

export async function instance(port,p){
  return snapshot(await read(port,p));
}

async function invokeTool(port,s,step,current){
  requireThat(step?.tool?.channel==='plugin'&&current?.state==='claimed','只能调用已领取、已批准由插件执行的工具');
  const {object,write}=step.tool;
  requireThat(object.source!=='plugin/retrospective','不能通过组合步骤转交或代查工作流审计');
  const payload={plugin_id:object.source.slice(7),action:object.id,params:current.inputs};
  if(write){
    payload.request_id=current.request_id;
    const existing=await port.call('get_receipt',{request_id:current.request_id});
    if(existing)return {receipt:existing,message:'已存在回执，请核对真实结果，不再调用'};
  }
  const check=await toolInfo(port,step,s.plan.project_id);
  requireThat(!check.missing,check.missing);
  const value=await port.call(write?'run_plugin':'call_plugin',payload);
  return {run_id:s.run_id,revision:s.revision,[write?'receipt':'result']:value,
    message:'工具已返回，核对产出和验收依据后再完成步骤'};
}

export async function advance(port,p){
  keys(p,['run_id','project_id','expected_revision','actor','operation','step','authorization','reason',
    'result','evidence','outputs','inputs','choice','brief','resolution','receipt','request_id','outcome','verification']);
  const s=await read(port,p);
  requireThat(s.revision===p.expected_revision&&!terminal(s.status),'执行已更新或已结束，请按 instance 重新核对');
  const {plan,results,attempts,extra}=s, actor=text(p.actor,'参与者',100);
  const op=p.operation,step=plan.steps.find(v=>v.id===p.step);
  const current=step&&Object.hasOwn(results,step.id)?results[step.id]:null;
  if(op==='invoke')return invokeTool(port,s,step,current);
  const refs=step?.tool?[{object:step.tool.object,relation:'tool'}]:[];
  let item={},summary;
  if(op==='cancel'){
    requireThat(!Object.entries(results).some(([k,v])=>v.state==='unknown'||v.state==='claimed'&&plan.steps.find(z=>z.id===k)?.tool?.write),
      '存在未核实的写入，先查回执和实际成果');
    const open=Object.values(results).filter(v=>v.state==='question');
    if(open.length){
      const decisions=await items(port,'list_decisions',{project_id:plan.project_id});
      for(const q of open){
        const d=decisions.find(v=>v.id===q.decision_id&&v.project_id===plan.project_id);
        requireThat(d&&['dropped','decided'].includes(d.status),'请先在待决定中处理或撤下原问题，记录实际理由');
        q.state='closed';q.resolution=d.resolution;q.disposition=d.status;
        refs.push(objectRef('decision',q.decision_id));
      }
    }
    summary='本次已停止 · '+text(p.reason,'停止原因',500);s.status='cancelled';
  }else if(op==='supply'){
    const payload=values(p.inputs);
    for(const [key,value] of Object.entries(payload)){
      requireThat(plan.steps.some(t=>t.inputs.includes(key))&&!Object.hasOwn(plan.parameters,key),'只能补充未提供的声明输入');
      Object.defineProperty(extra,key,{value,enumerable:true});
    }
    plan.parameters={...plan.parameters,...extra};
    summary='补充本次输入 · '+text(p.reason,'输入依据',400);
  }else if(op==='retry'){
    requireThat(current&&s.blocked.some(b=>b.id===step?.id&&b.can_retry),'仅重试已确认失败或暂停的当前步骤');
    summary='单独恢复 '+step.title+' · '+text(p.reason,'重试依据',400);
    delete results[step.id];
  }else{
    item=await transition(port,s,p);
    if(item.state==='completed'&&plan.steps.some(t=>t.when?.step===step.id)){
      requireThat(item.choice,'后续步骤按本步结果分支，请填写本次实际 choice');
    }
    results[step.id]=item;
    attempts[step.id]=item.attempt;

    const label={claim:'已领取',complete:'已完成',ask:'等待本人判断',confirm:'已确认',pause:'暂停',fail:'受阻',reconcile:'已核实写入'}[op];
    summary=[label,step.title,item.result||item.reason].filter(Boolean).join(' · ');
  }
  if(!terminal(s.status))Object.assign(s,await frontier(port,plan,results));
  else {s.ready=[];s.working=[];s.blocked=[];}
  const event=entry(s,actor,op,summary,refs,item);
  const latest=await port.call('append_run',{run_id:s.run_id,expected_revision:s.revision,event});
  s.revision=latest.revision;
  return snapshot(s);
}
