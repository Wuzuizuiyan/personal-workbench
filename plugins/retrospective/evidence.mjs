// Only public execution facts and this plugin's own records are read. A
// participant's interpretation is separate from the original event.
export const causes={
  missing_entry:'没找到入口',not_followed:'已有方法未遵循',missing_tool:'缺少工具',
  excessive:'约束过多',target_changed:'目标变化',effective:'有效做法',other:'其他',unknown:'依据不足'
};
export const metrics=['reminders','extra_reads','rework'];
export function check(ok,message){if(!ok)throw Error(message);}
export function required(v,label,max=360){
  check(typeof v==='string'&&v.trim()&&v.length<=max&&!v.includes('\0'),'请填写'+label+'，最多 '+max+' 字');
  return v.trim();
}
export const get=(port,collection,key,revision)=>port.call('store_get',{collection,key,revision});
export async function save(port,collection,key,title,body,prior=null){
  const {items}=await port.call('store_commit',{records:[{collection,key,title,body,expected_revision:prior?.revision??0}]});
  return {...items[0],body};
}
export function count(v){
  const out={};
  if(v!==undefined){
    check(v&&typeof v==='object'&&!Array.isArray(v),'计数须按指标分别记录');
    for(const [k,n] of Object.entries(v)){
      check(metrics.includes(k)&&Number.isSafeInteger(n)&&n>=0,'只接受可核实的提醒、额外读取和返工次数');
      out[k]=n;
    }
  }
  return out;
}
export function pointer(p){
  const run_id=required(p.run_id,'执行编号',128),revision=Number(p.revision);
  check(Number.isSafeInteger(revision)&&revision>0,'请给出原事件版本');
  return {run_id,revision};
}
export async function evidence(port,p){
  const {run_id,revision}=pointer(p);
  const run=await port.call('read_run',{run_id,after:revision-1,limit:1});
  const item=run.history?.[0];
  check(item?.revision===revision,'原事件不存在，先核对执行记录');
  const {current,origin}=run;
  if(p.project_id)check(current.project_id===p.project_id,'原事件的项目不符');
  return {run_id,revision,project_id:current.project_id,method:origin.method,
    at:item.at,actor:item.actor,summary:item.summary,kind:item.kind,original_goal:origin.goal,goal:item.details.current_goal||origin.goal,
    evidence:item.details.evidence,refs:item.details.refs,state:item.state};
}

export async function record(port,p){
  const source=await evidence(port,p);
  const actor=required(p.actor,'记录人',100);
  const role=p.role||'self';
  check(['self','reviewer','feedback'].includes(role),'请说明是自审、外部复核还是后续反馈');
  if(role==='reviewer')check(actor!==source.actor,'独立复核人不能与原事件参与者同名');
  const category=Object.hasOwn(causes,p.category)?p.category:Object.keys(causes).find(k=>causes[k]===p.category);
  check(category,'请核对原因分类，无法判断时选「依据不足」');
  const finding=required(p.finding,'实际观察',700);
  const subject=required(p.subject,'便于再次找到的问题或做法',120);
  const scope=required(p.scope,'适用条件');
  let basis='';
  if(p.evidence_index!==undefined){
    const n=Number(p.evidence_index);
    check(Number.isInteger(n)&&n>0&&source.evidence[n-1]?.trim(),'请核对原事件证据在列表中的位置');
    basis=source.evidence[n-1].slice(0,640);
  }else if(p.basis)basis=required(p.basis,'支持该判断的原始依据',640);
  const metrics_basis=p.metrics_basis?required(p.metrics_basis,'计数来源',500):'';
  if(p.metrics!==undefined)check(basis&&metrics_basis,'提供次数时请同时说明观察依据和各项计数的可查来源');
  const cause=basis?category:'unknown';
  const fact={...pointer(source),subject,scope,finding,category:cause,actor,role,at:source.at,
    basis,evidence_index:p.evidence_index?Number(p.evidence_index):undefined,metrics_basis,counterexample:p.counterexample?required(p.counterexample,'反例',500):null,
    metrics:basis?count(p.metrics):{}};
  const id=workbenchSHA256(JSON.stringify(fact)).slice(0,24);
  const key=source.run_id,prior=await get(port,'observations',key);
  const facts=prior?.body.facts||[];
  const existing=facts.find(f=>f.id===id);
  if(!existing){
    check(facts.length<24,'单次工作已有 24 项发现，请优先复用或合并');
    const body={project_id:source.project_id,method:source.method,facts:[...facts,{...fact,id}]};
    await save(port,'observations',key,'复核 · '+key,body,prior);
  }
  return {case:{run_id:key,id},category:cause,source:source.revision,reused:!!existing,
    message:causes[cause]+' · '+subject+'\n依据　'+(basis||'尚无可核实的依据，本条不计入重复问题')+'\n原事件　'+key+' · '+source.revision};
}

export async function resolveCase(port,p){
  const run_id=required(p.run_id,'执行编号',128);
  const record=await get(port,'observations',run_id);
  const fact=record?.body.facts.find(f=>f.id===p.id);
  check(fact,'请先按原始记录核对这条发现');
  const source=await evidence(port,fact);
  return {fact,source};
}
