// Suggestions never grant permission to change working practices. Their
// source references remain stable after later feedback on the same work.
import {check,get,required,resolveCase,save} from './evidence.mjs';
import {project} from './review.mjs';
import {application,describe} from './scope.mjs';
import {coverage,detailFor,linesFor} from './outcomes.mjs';

export const kinds={entry:'补全入口',tool:'修正工具',simplify:'删除重复步骤',merge:'合并方法',
  retire:'停用过时方法',rule:'增加约定',reuse:'保留有效做法'};
export const collection='changes';

export async function decision(port,project_id,id){
  const rows=await port.call('list_decisions',{project_id});
  const d=rows.items.find(v=>v.id===id&&v.project_id===project_id);
  check(d?.status==='decided'&&d.resolution,'请核对本人已作出的项目决定、结论和依据');
  return {id:d.id,title:d.title,resolution:d.resolution,source_ref:d.source_ref,updated_at:d.updated_at};
}

export async function loadChange(port,p){
  const id=required(p.change_id,'改进编号',128);
  const saved=await get(port,collection,id);
  check(saved&&(!p.project_id||saved.body.project_id===p.project_id),'找不到对应范围的改进记录');
  return saved;
}
export async function editing(port,p){
  const row=await loadChange(port,p);
  check(row.revision===p.expected_revision,'记录已有更新，请用 change 查阅最新内容');
  return row;
}
export function explain(row){
  const b=row.body;
  const state=b.retired?'已停用':b.adoption?(b.adoption.channel==='reported'?'已报告采用':'已核对采用'):b.latest_state||
    (b.skill?'已提交审校':b.request?'已登记决定，待核对':'建议，尚未应用');
  const effect=!b.followups.length?'待观察':b.followups.some(v=>v.deltas.length)?'已有可比数据':'已有反馈，计数尚不可比';
  const message=[kinds[b.kind]+' · '+b.subject,state+' · '+effect,
    '适用条件　'+b.scope,'原做法　'+b.before,'建议　'+b.after,
    b.application?describe(b.application):'',
    b.retired?'停用依据　'+b.retired.actor+' · '+b.retired.reason:'',
    '依据　'+b.reason,'影响　'+b.impact,'反例　'+(b.counterexamples.join('、')||'尚未记录'),
    b.decision?'已确认的要求　'+b.decision.resolution:'',
    b.alternatives?'较轻的调整　'+b.alternatives:'',
    ...b.cases.map(x=>'原事件　'+x.run_id+' · '+x.revision+'　发现　'+x.id),
    b.skill?'工作台审校　'+b.skill.todo_id:'',
    b.request&&!b.adoption?'本人决定　'+b.request.id+(b.answer?'　'+b.answer:''):'',
    b.adoption?'采用依据　'+b.adoption.proof:'',
    ...b.followups.map(x=>x.run_id+' · '+x.finding+'　'+x.deltas.map(d=>d.label+' '+d.before+' → '+d.after).join('，')),
    '改进编号　'+row.key+' · v'+row.revision].filter(Boolean).join('\n');
  return {change_id:row.key,revision:row.revision,updated_at:row.updated_at,state,effect,...b,message};
}
export async function currentChange(port,p){
  const row=await loadChange(port,p),b=row.body;
  if(b.adoption){
    const detail=explain(row);
    const version=b.adoption.revision;
    const adopted=Number.isSafeInteger(version)&&version>0&&await get(port,collection,row.key,version);
    detail.adopted_at=adopted?.updated_at||null;
    detail.message+=(b.adoption.channel==='reported'?'\n采用登记时间　':'\n采用核实时间　')+
      (detail.adopted_at||'原记录缺失，时间未知');
    if(!b.application||p.brief)return detail;
    const result=await coverage(port,row,p);
    detail.coverage=result;
    if(result.eligible)detail.effect=linesFor(result)[0];
    detail.message=[...linesFor(result),...result.rows.map(detailFor),
      result.truncated?'本页只统计当前范围，可通过 next_offset 继续核对。':'',detail.message].filter(Boolean).join('\n\n');
    return detail;
  }
  if(b.request){
    const open=await port.call('list_decisions',{project_id:b.project_id});
    const d=open.items.find(v=>v.id===b.request.id&&v.project_id===b.project_id);
    b.latest_state=!d?'原决定待核对':d.status==='pending'?'待本人决定':d.status==='dropped'?'已撤回':'已有结论，未登记采用';
    b.answer=d?.resolution;
  }
  if(b.skill){
    try{
      const t=await port.call('get_todo',{id:b.skill.todo_id});
      b.latest_state=t.done?'审校已结束，需核对生效版本':'已提交审校';
    }catch{b.latest_state='审校记录待核对';}
  }
  return explain(row);
}
export async function update(port,row,changes){
  return explain(await save(port,collection,row.key,row.title,{...row.body,...changes},row));
}

export async function suggest(port,p){
  check(Object.hasOwn(kinds,p.kind),'请明确是改入口、工具、精简、合并、停用、复用还是增加约定');
  check(Array.isArray(p.cases)&&p.cases.length>=1&&p.cases.length<=8,'请引用 1 至 8 条有依据的发现');
  const cases=[],counterexamples=new Set();
  let project_id,scope,subject;
  for(const ref of p.cases){
    const {fact:f,source:s}=await resolveCase(port,ref);
    check(f.category!=='unknown'&&f.basis,'依据不足时先保留观察');
    project_id??=s.project_id;scope??=f.scope;subject??=f.subject;
    check(s.project_id===project_id&&f.scope===scope&&f.subject===subject,'请分别处理不同项目、主题和适用范围');
    check(!cases.some(c=>c.id===f.id),'同一发现不可重复计入');
    if(f.counterexample)counterexamples.add(f.counterexample);
    cases.push({run_id:s.run_id,revision:f.revision,id:f.id,method:s.method,metrics:f.metrics,category:f.category});
  }
  check(!p.project_id||p.project_id===project_id,'原始依据的项目不匹配');
  await project(port,project_id);
  const before=required(p.before,'原做法',1200),after=required(p.after,'建议的改动',1200);
  check(before!==after,'改动前后相同，请先明确要解决的困难');
  if(p.counterexample)counterexamples.add(required(p.counterexample,'反例',500));
  const confirmed=p.decision_id?await decision(port,project_id,p.decision_id):null;
  const body={project_id,scope,subject,cases,kind:p.kind,before,after,reason:required(p.reason,'判断依据',800),
    ...(p.application===undefined?{}:{application:application(p.application)}),
    impact:required(p.impact,'行为变化与代价',800),counterexamples:[...counterexamples],
    alternatives:p.kind==='rule'?required(p.alternatives,'为何补入口、改工具或精简仍不够',600):null,
    decision:confirmed,followups:[]};
  const id=workbenchSHA256(JSON.stringify(body)).slice(0,24);
  const existing=await get(port,collection,id);
  return explain(existing||await save(port,collection,id,kinds[p.kind]+' · '+subject.replace(/[\u0000-\u001f]/g,' '),body));
}
export async function requestDecision(port,p){
  const row=await editing(port,p),b=row.body;
  check(!b.skill&&!b.adoption&&!b.request,'这个建议已有待核对记录，请查阅原项');
  const source_ref='工作改进 '+row.key;
  const title='是否采纳「'+b.subject+'」的改进？';
  const context=[explain(row).message,'采纳后　'+b.after,'暂缓时　沿用原做法，不更改设置。',
    '建议及理由　'+b.reason,'明确选择后，结论首行写单独的「采纳」或「暂缓」，下一行保留实际理由。其他答复会原样保留，不推断是否接受。'].join('\n');
  const project_id=b.project_id;
  const page=await port.call('list_decisions',{project_id});
  check(!page.truncated,'现有决定未读完，请先核对原记录');
  const prior=page.items.find(v=>v.source_ref===source_ref&&v.project_id===project_id);
  check(!prior||prior.context===context,'原问题的背景已变化，请回到原决定核对');
  const d=prior||await port.call('create_decision',{project_id,title,context,source_kind:'session',source_ref});
  check(d.id&&d.source_ref===source_ref&&d.project_id===project_id,'请回读决定编号与项目');
  return update(port,row,{request:{id:d.id,title:d.title,context:d.context}});
}

export async function changes(port,p){
  return port.call('store_list',{collection,limit:p.limit??12,offset:p.offset??0});
}
