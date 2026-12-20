// Only changes with a concrete, reviewed application are executable. The
// directory and the source revision move in the same compare-and-set.
import {check,get,required} from './evidence.mjs';
import {appliedSkill} from './skill.mjs';

const allowed=new Set(['plan','write','implement','dispatch','deliver','question','explore','restate','publish']);
export function application(value){
  check(value&&typeof value==='object'&&!Array.isArray(value)&&
    Object.keys(value).every(k=>['task_type','when','required','method'].includes(k)),'请核对适用范围字段');
  function names(values,label,max){
    check(Array.isArray(values)&&values.length>0&&values.length<=max,'请核对'+label+'数量');
    const items=values.map(v=>required(v,label,100));
    check(new Set(items).size===items.length,'请合并重复的'+label);
    return items;
  }
  const when=names(value.when,'检查时点',allowed.size);
  check(when.every(v=>allowed.has(v)),'不支持的检查时点');
  const result={task_type:required(value.task_type,'工作类型',80),when,required:names(value.required,'应核对项',12)};
  if(value.method!==undefined){
    const {object,version}=value.method||{};
    result.method={object:{source:required(object?.source,'方法来源',128),kind:required(object?.kind,'方法类型',80),
      id:required(object?.id,'方法编号',128)},version:required(version,'方法版本',128)};
  }
  return result;
}
export function describe(a){
  const m=a.method;
  return ['工作类型　'+a.task_type,'检查时点　'+a.when.join('、'),'应核对　'+a.required.join('、'),
    m?'方法　'+[m.object.source,m.object.kind,m.object.id,m.version].join(' · '):'不限方法'].join('　');
}

const prefix=(project,type)=>workbenchSHA256(JSON.stringify([project,type]))+'.';
const collection='applications';
export async function directory(port,row,body,retiring=false){
  const {project_id,application:a}=body;
  const group=prefix(project_id,a.task_type);
  const key=group+row.key;
  if(!retiring){
    const existing=await port.call('store_list',{collection,prefix:group,limit:12});
    check(existing.items.length<12,'请先合并或停用重复检查，再为该工作类型登记新的采用项');
  }
  const index=await get(port,collection,key);
  const pointer={change_id:row.key,version:body.adoption.revision};
  const {items}=await port.call('store_commit',{records:[
    {collection:'changes',key:row.key,title:row.title,expected_revision:row.revision,body},
    {collection,key,title:row.title,expected_revision:index?.revision??0,body:pointer,archived:retiring}
  ]});
  return {...items[0],body};
}
export const sameMethod=(a,b)=>a?.object&&b?.object&&a.object.source===b.object.source&&
  a.object.kind===b.object.kind&&a.object.id===b.object.id&&a.version===b.version;

export async function match(port,p){
  const project_id=required(p.project_id,'所属项目',128);
  const task_type=required(p.task_type||p.profile,'工作类型',80);
  const page=await port.call('store_list',{collection,prefix:prefix(project_id,task_type),limit:12});
  check(!page.truncated,'当前类型启用的改进过多，请先合并或停用重复的检查');
  const items=[];
  let decisions,unresolved=0;
  for(const entry of page.items){
    const change_id=entry.key.slice(entry.key.lastIndexOf('.')+1);
    const row=await get(port,'changes',change_id);
    const b=row?.body,a=b?.adoption;
    check(a&&!b.retired&&b.project_id===project_id&&b.application?.task_type===task_type,'适用依据有变化，请重新核对');
    if(a.method&&!sameMethod(a.method,p.method))continue;
    if(a.channel==='skill'){
      try{await appliedSkill(port,b);}
      catch{unresolved++;continue;}
    }else{
      decisions??=await port.call('list_decisions',{project_id});
      const d=decisions.items.find(v=>v.id===a.decision.id&&v.project_id===project_id);
      if(d?.status!=='decided'||d.resolution!==a.decision.resolution||d.source_ref!==a.decision.source_ref){
        unresolved++;continue;
      }
    }
    items.push({change_id,version:a.revision,subject:b.subject,scope:b.scope,after:b.after,
      source:a.decision?.id||b.skill?.todo_id,
      basis:a.proof,reason:b.reason,counterexamples:b.counterexamples,adopted_at:entry.updated_at,
      when:b.application.when,required:b.application.required});
  }
  return {project_id,task_type,items,unresolved};
}
