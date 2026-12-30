// The vault holds exact text and material pointers. Discovery gets a compact
// description. Editing never changes a pin, project preference or active run.
import {stepsOf} from './steps.mjs';
import {text,strings,keys,requireThat,digest,unique} from './record.mjs';

const collection='methods';
const idOf=value=>{
  const id=text(value,'方法编号',88);
  requireThat(/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(id),'方法编号只能用字母、数字、点、下划线和连字符');
  return id;
};
export function pin(v,optionalRevision=false){
  const id=idOf(v?.id??v?.method_id);
  const revision=Number(v.revision);
  if(optionalRevision&&(v.revision==null||v.revision===''))return {id};
  requireThat(Number.isSafeInteger(revision)&&revision>0,'请指定已查阅的方法版本');
  return {id,revision};
}
const own=(port,id)=>({source:port.provider,kind:'method',id});
// A saved revision is a legacy preference, never a pin for future work.
export function selector(port,project_id,choice){
  if(choice!==undefined)return choice;
  const saved=port.settings?.methods?.[project_id]??port.settings?.methods?.personal;
  return saved?{id:saved.id,title:saved.title}:null;
}
export function singleChoice(p){
  if(p.method_id){
    requireThat(p.method===undefined,'请只指定一种方法');
    return {id:p.method_id,revision:p.revision};
  }
  requireThat(p.revision==null||p.revision==='','请同时指定方法编号和版本');
  return p.method;
}
export async function readMethod(port,p,allowArchived=false){
  const {id,revision}=pin(p,true);
  const row=await port.call('store_get',{collection,key:id,revision});
  requireThat(row&&row.schema_version===1,'方法或指定版本不存在，请从 methods 核对');
  const body=row.body;
  requireThat(!p.project_id||!body.project_id||p.project_id===body.project_id,'方法不属于该项目');
  if(!allowArchived){
    const latest=revision?await port.call('store_get',{collection,key:id}):row;
    requireThat(latest&&!row.archived&&!latest.archived,'方法已停用，请核对原版或重新选择');
  }
  requireThat(revision===undefined||revision===row.revision,'方法版本不一致，请重新核对');
  return {...body,id,revision:row.revision,archived:row.archived};
}
export async function methodPlan(port,project_id,selected,parameters={}){
  const chosen=selector(port,project_id,selected);
  if(!chosen)return {};
  requireThat(port.supports?.('store_get'),'请使用已启用方法库的工作台');
  const m=await readMethod(port,{...pin(chosen,true),project_id});
  requireThat(parameters&&typeof parameters==='object'&&!Array.isArray(parameters),'方法参数需为对象');
  return {method:{object:own(port,m.id),version:String(m.revision)},method_title:m.title,method_checks:await methodChecks(port,m),
    method_source:m.source,method_action:m.steps?.length?'可用 launch 启动步骤':'用 method 按固定版本读取原文',
    parameters};
}

function checkInputs(materials,dependencies){
  requireThat(Array.isArray(materials)&&materials.length<=64,'单份方法最多收录 64 份材料，较大的材料请保留原始位置');
  unique(materials.map(a=>{
    keys(a,['name','locator','content','sha256','kind']);
    requireThat(typeof a.content==='string'||typeof a.locator==='string'&&a.locator.trim(),'附属材料需要原文或来源');
    if(a.sha256&&typeof a.content==='string')requireThat(a.sha256===globalThis.workbenchSHA256(a.content),'附属材料内容与摘要不一致');
    return text(a.name,'材料名称',240);
  }),'附属材料名称');
  requireThat(Array.isArray(dependencies)&&dependencies.length<=16,'请精简直接依赖');
  for(const d of dependencies){
    keys(d,['name','executor','object','version','permission']);
    text(d.name,'依赖名称',120);
    if(d.object){
      keys(d.object,['source','kind','id']);
      for(const k of ['source','kind','id'])text(d.object[k],'依赖编号',k==='kind'?20:k==='source'?32:90);
    }
    if(d.executor)text(d.executor,'执行者',200);
  }
}
async function inspect(port,m){
  const requirements=[];
  for(const d of m.dependencies){
    const found=d.object?await port.call('describe_object',{object:d.object,project_id:m.project_id}):null;
    const status=!d.object?'unverified':!found?.item?'missing':
      d.version!=null&&String(d.version)!==String(found.item.version)?'version_changed':found.availability;
    requirements.push({...d,executor:d.executor||'待指定',status,authorized_for_task:false});
  }
  const code=m.materials.filter(a=>a.kind==='code'||/\.(?:m?js|cjs|ts|lua|cmd|ps1|exe|sh|py|rb|bat|wasm)$/i.test(a.name));
  return {requirements,code:code.map(a=>a.name),unverified:requirements.filter(r=>r.status!=='available'||r.executor==='待指定'||!r.authorized_for_task).map(r=>r.name),
    notice:code.length?'附带代码仅作资料。需另核对依赖、执行者与运行权限，插件不会运行。':'正文和附件作为资料读取，遇到外部操作先核对授权。'};
}
// Only retain the checks, never the method body or executable materials.
export async function methodChecks(port,m){
  const check=await inspect(port,m);
  if(!check.requirements.length&&!check.code.length)return [];
  const warning=[m.title+' · v'+m.revision,check.notice,
    ...check.requirements.map(d=>[d.name,d.status,d.permission||'权限范围待说明','未核验，执行前须本人批准'].join(' · ')),
    ...check.code.map(name=>'代码材料　'+name)].join('\n');
  return [{...pin(m),...check,warning}];
}
async function show(port,p){
  const m=await readMethod(port,p,true);
  const check=await inspect(port,m);
  const message=[m.title+' · '+m.id+' · v'+m.revision+(m.archived?' · 已停用':''),
    m.summary,'来源　'+m.source,check.notice,...check.requirements.map(d=>[d.name,d.executor,d.status,d.permission||'权限范围待说明','执行前核对授权'].join(' · ')),
    m.content||'原文保留在来源处',...m.materials.map(a=>'材料　'+a.name)].join('\n');
  return {...m,...check,message};
}

export async function indexMethod(port,m){
  const {id,revision,title,summary,project_id,archived}=m;
  const object=own(port,id);
  const prior=await port.call('describe_object',{object,project_id});
  requireThat(!prior.item||Number(prior.item.version)<=revision,'索引已有更新版本，请读取最新版');
  const refs=m.dependencies.filter(d=>d.object).map(d=>({object:d.object,relation:'requires'}));
  if(m.copied_from)refs.push({object:own(port,m.copied_from.id),relation:'derived'});
  await port.call('register_object',{object,project_id,title,summary,
    locator:'method '+id+' · v'+revision,version:String(revision),expected_revision:prior.item?.revision,
    availability:archived?'retired':m.content||m.steps?.length?'available':'unknown',
    metadata:{refs,keywords:m.keywords}});
  return {id,object,revision,title,archived,message:title+' · '+id+' · v'+revision+(archived?' · 已停用':'\n用「查看方法」核对正文。在「个人方法」中可选为默认。')};
}

async function save(port,p){
  keys(p,['project_id','method_id','expected_revision','title','summary','source','source_version','content','skill',
    'materials','dependencies','copy_from','keywords','steps','archived']);
  const base=p.copy_from?await readMethod(port,{...pin(p.copy_from),project_id:p.project_id},true):null;
  const id=idOf(p.method_id||('m-'+(await digest([p.project_id??null,p.source||p.skill||base?.id,p.title])).slice(0,20)));
  const current=await port.call('store_get',{collection,key:id});
  if(base)requireThat(!current&&id!==base.id,'请给副本一个新编号');
  const prior=current?.body||base||{};
  const project_id=p.project_id||prior.project_id||undefined;
  requireThat(!current||(prior.project_id||undefined)===project_id,'不能更改已有方法的归属');
  if(project_id)requireThat((await port.call('list_projects',{})).items.some(x=>x.id===project_id&&!x.archived),'请核对所属项目');
  let source=p.source??prior.source, content=p.content??prior.content??'';
  if(p.skill){
    requireThat(project_id&&!p.source&&p.content===undefined,'需要所属项目和已批准的项目 Skill 名称，不可同时覆盖原文');
    source='workbench://project-skill/'+project_id+'/'+encodeURIComponent(text(p.skill,'项目 Skill 名称',160));
    content=await port.read(source);
    const status=typeof content==='string'&&content.match(/^>\s*status:\s*(\S+)/m);
    requireThat(status&&status[1]==='active','没有读到已生效的项目 Skill，不能按当前方法采用');
  }
  requireThat(typeof content==='string','方法正文需要文本，二进制材料请保留位置');
  const title=text(p.title??prior.title,'方法名称',140);
  requireThat(!/[\u0000-\u001f]/.test(title),'请将名称写在一行');
  const body={project_id,title,summary:text(p.summary??prior.summary,'适用情况',900),source:text(source,'原始来源',500),
    source_version:p.source_version??prior.source_version??'',content,materials:p.materials??prior.materials??[],
    dependencies:p.dependencies??prior.dependencies??[],keywords:strings(p.keywords??prior.keywords,'检索词',16,48),
    steps:stepsOf(p.steps??prior.steps),copied_from:base?{id:base.id,revision:base.revision}:prior.copied_from};
  checkInputs(body.materials,body.dependencies);
  if(p.archived!==undefined)requireThat(typeof p.archived==='boolean','停用标记需为布尔值');
  const archived=p.archived??current?.archived??false;
  const expected=Number(p.expected_revision||0);
  const same=current&&await digest(current.body)===await digest(body)&&archived===current.archived;
  if(!same)requireThat((current?.revision??0)===expected,'请先查看当前方法，传入对应 expected_revision 或新建个人副本');
  const row=same?current:(await port.call('store_commit',{records:[{collection,key:id,expected_revision:expected,title,body,archived}]})).items[0];
  return indexMethod(port,{id,revision:row.revision,archived,...body});
}

export function delta(before,after){
  const result=[];
  for(const key of new Set([...Object.keys(before),...Object.keys(after)])){
    const a=before[key],b=after[key];
    if(JSON.stringify(a)===JSON.stringify(b))continue;
    if(key==='content'&&a&&b){
      const old=a.split('\n'),now=b.split('\n');
      let i=0,n=0;
      while(i<Math.min(old.length,now.length)&&old[i]===now[i])i++;
      while(n<Math.min(old.length,now.length)-i&&old[old.length-1-n]===now[now.length-1-n])n++;
      result.push({key,line:i+1,before:old.slice(i,old.length-n),after:now.slice(i,now.length-n)});
    }else result.push({key,before:a,after:b});
  }
  return result;
}
async function compare(port,p){
  keys(p,['before','after','project_id']);
  const before=await readMethod(port,{...pin(p.before),project_id:p.project_id},true);
  const after=await readMethod(port,{...pin(p.after),project_id:p.project_id},true);
  return {before:pin(before),after:pin(after),changes:delta(before,after).filter(c=>!['id','revision'].includes(c.key))};
}
async function list(port,p={}){
  keys(p,['project_id','offset','limit','include_archived']);
  const page=await port.call('store_list',{collection,offset:p.offset,limit:Math.min(24,p.limit??12),include_archived:p.include_archived});
  if(!p.project_id)return page;
  const items=[];
  for(const item of page.items){
    const row=await readMethod(port,{id:item.key,revision:item.revision},true);
    if(!row.project_id||row.project_id===p.project_id)items.push(item);
  }
  // The cursor belongs to the source page even if no method in it applies here.
  return {...page,items};
}
export function methodActions(port){
  return {save_method:p=>save(port,p),method:p=>show(port,p),compare_methods:p=>compare(port,p),
    methods:p=>list(port,p)};
}
