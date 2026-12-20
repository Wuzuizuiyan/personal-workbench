import {causes,check,get,required} from './evidence.mjs';
import {startMatch} from './outcomes.mjs';

const same=(a,b)=>!!a&&!!b&&a.source===b.source&&a.kind===b.kind&&a.id===b.id;
function day(v){
  if(!v)return null;
  check(/^\d{4}-\d\d-\d\d$/.test(v)&&Number.isFinite(Date.parse(v))&&
    new Date(v).toISOString().slice(0,10)===v,'日期请填写真实的年-月-日');
  return v;
}
const fit=(s,from,to)=>(!from||s.slice(0,10)>=from)&&(!to||s.slice(0,10)<=to);
export const suggestions={
  missing_entry:'先补充检索词、来源和可用入口，核对是否能一次找回。',
  not_followed:'核对是否看到了获准版本和适用条件，再定位未执行的具体环节。',
  missing_tool:'先确认工具是否存在、可用、获准及兼容，再考虑替代或补齐能力。',
  excessive:'优先移除重复核对，合并同一依据的步骤，保留实际风险对应的确认。',
  target_changed:'回看原承诺和本人决定，区分已批准改向和执行偏离。',
  effective:'核对不同工作中有效的前提和反例，再考虑复用。',
  other:'核对原始事实、适用条件与反例。',unknown:'先补足可回查的事实。'
};

function group(cases){
  const map=new Map();
  for(const c of cases){
    if(c.category==='unknown')continue;
    const key=JSON.stringify([c.project_id,c.category,c.scope,c.subject]);
    if(!map.has(key))map.set(key,{project_id:c.project_id,category:c.category,scope:c.scope,subject:c.subject,
      suggestion:suggestions[c.category],cases:[],runs:new Set()});
    const g=map.get(key);
    g.cases.push({run_id:c.run_id,id:c.id,revision:c.revision});
    g.runs.add(c.run_id);
  }
  return [...map.values()].filter(g=>g.runs.size>1).map(({runs,...g})=>({...g,count:runs.size})).sort((a,b)=>b.count-a.count);
}

export async function review(port,p={}){
  const from=day(p.from),to=day(p.to),limit=Number(p.limit||12);
  check(Number.isSafeInteger(limit)&&limit>0&&limit<=24,'每页读取 1 至 24 次执行');
  check(!from||!to||from<=to,'请核对回顾的起止日期');
  check(!(p.object&&p.method),'按对象和按方法请分别检索');
  const method=p.method?.object;
  if(p.method)check(method?.source&&method.kind&&method.id,'指定工作方法时请提供完整对象编号');
  const filter={project_id:p.project_id||undefined,provider:p.provider,object:method||p.object};
  const page=await port.call('list_runs',{...filter,limit,offset:p.offset??0});
  const cases=[],runs=[];
  for(const row of page.items){
    if(from&&row.updated_at.slice(0,10)<from||to&&row.created_at.slice(0,10)>to)continue;
    const {origin,history}=await port.call('read_run',{run_id:row.run_id,after:0,limit:1});
    const task_type=row.provider==='plugin/workflow'?startMatch(history?.[0])?.task_type:null;
    if(p.task_type&&task_type!==p.task_type)continue;
    if(method&&(!same(origin.method?.object,method)||p.method.version!=null&&
      String(p.method.version)!==origin.method.version))continue;
    const notes=await get(port,'observations',row.run_id);
    const found=(notes?.body.facts||[]).filter(f=>fit(f.at,from,to));
    for(const f of found)cases.push({project_id:row.project_id,method:origin.method,...f});
    const receipt=row.provider==='plugin/workflow'&&row.kind==='receipt'?
      (await get(port,'outcomes',row.run_id))?.body:null;
    runs.push({project_id:row.project_id,run_id:row.run_id,revision:row.revision,goal:row.goal.slice(0,120),task_type:task_type||null,
      ...(receipt?{received:{revision:receipt.revision,matches:receipt.items.length}}:{}),
      method:origin.method,created_at:row.created_at,updated_at:row.updated_at,state:row.state,
      evidence:found.some(f=>f.category!=='unknown')?'recorded':'unknown'});
  }
  const repeated=group(cases);
  const unknown=runs.filter(r=>r.evidence==='unknown').length;
  const message=['本页 '+runs.length+' 次执行，'+runs.filter(r=>r.received).length+' 次有复盘回执。重复情况按同一项目、适用条件和不同执行统计。',
    ...runs.map(r=>(r.task_type||'类型未知')+' · '+r.goal+' · '+r.run_id),
    ...repeated.map(r=>r.subject+' · '+causes[r.category]+' · '+r.count+' 次\n'+r.suggestion),
    ...cases.slice(0,12).map(r=>r.subject+' · '+causes[r.category]+'\n'+r.finding.slice(0,140)+
      '\n原事件　'+r.run_id+' · '+r.revision+'　发现编号　'+r.id),
    cases.length>12?'这里只展开前 12 条。请用 finding 按编号查看原文。':'',
    page.truncated?'后面还有记录，请沿 next_offset 翻页。':''].filter(Boolean).join('\n\n');
  const pointers=cases.map(({run_id,revision,id,subject,category})=>({run_id,revision,id,subject,category}));
  return {runs,cases:pointers,repeated,unknown,next_offset:page.next_offset,truncated:page.truncated,message};
}
export async function project(port,id){
  const key=required(id,'所属项目',128);
  const {items}=await port.call('list_projects',{include_archived:true});
  const found=items.find(p=>p.id===key);
  check(found&&!found.archived,'请核对当前项目和归档状态');
  return found;
}
