// One durable reservation for each item, and one independent run per item.
// Re-reading a group finds successes by their explicit keys, even after a crash.
import {text,strings,digest,keys,requireThat,unique} from './record.mjs';
import {pin,selector,readMethod,singleChoice} from './methods.mjs';
import {compile,frontier} from './program.mjs';
import {entry,snapshot,tag,instance,advance} from './instances.mjs';
import {values} from './transitions.mjs';

const collection='launches';
function reuse(port){
  const seen=new Map();
  return {provider:port.provider,supports:n=>port.supports(n),call(name,args){
    if(name!=='describe_object')return port.call(name,args);
    const key=JSON.stringify(args);
    if(!seen.has(key))seen.set(key,port.call(name,args));
    return seen.get(key);
  }};
}
async function resolveProject(port,p){
  if(p.project_id)return text(p.project_id,'项目编号',128);
  const value=text(p.project,'项目名称或编号',128);
  const list=await port.call('list_projects',{});
  const found=list.items.filter(proj=>!proj.archived&&(proj.name===value||proj.id===value));
  requireThat(found.length===1,'请使用唯一的项目名称或编号');
  return found[0].id;
}
async function launch(port,p){
  keys(p,['project_id','project','method','method_id','revision','goal','authorization','key','actor',
    'parameters','items','boundaries','work_id','recovery']);
  const project_id=await resolveProject(port,p);
  let choice=singleChoice(p),continuing=false;
  if(p.work_id&&choice===undefined){
    const history=await port.call('list_runs',{project_id,todo_id:p.work_id,provider:port.provider,active:true,limit:1});
    if(history.items.length){
      const current=await port.call('read_run',{run_id:history.items[0].run_id});
      const selected=current.origin.method;
      requireThat(selected?.object?.kind==='method'&&selected.object.source===port.provider,
        '该任务未选择个人方法，需先明确本次要用的版本');
      choice=pin({id:selected.object.id,revision:selected.version});
      continuing=true;
    }
  }
  const key=selector(port,project_id,choice);
  const root=await readMethod(port,{...pin(key,true),project_id},continuing);
  const method={...pin(root),title:root.title};
  const goal=text(p.goal,'目标',500),actor=text(p.actor,'发起人',100),authorization=text(p.authorization,'本次已确认的授权范围',400);
  const work_id=p.work_id;
  const boundaries=strings(p.boundaries,'边界',12,360);
  const {steps,refs,method_checks}=await compile(port,root,project_id,continuing);
  const common={project_id,work_id,goal,method,authorization,boundaries};
  if(work_id){
    const t=await port.call('get_todo',{id:work_id});
    requireThat(t.project_id===project_id&&!t.done,'请先核对本项目的未完成任务');
    refs.push({object:{source:'workbench',kind:'todo',id:work_id},relation:'related'});
  }
  const entries=p.items??[{key:p.key,parameters:p.parameters}];
  requireThat(Array.isArray(entries)&&entries.length>0&&entries.length<=6,'一次发起 1 至 6 项，更多项目可分次发起');
  if(p.items)requireThat(!p.key&&!p.parameters,'批量执行请逐项提供键和参数');
  const queue=[],records=[],tools=reuse(port);
  for(const item of entries){
    keys(item,['key','parameters']);
    const key=text(item.key,'本次工作名称或唯一编号',120);
    requireThat(!/[\u0000-\u001f]/.test(key),'工作名称请写在一行');
    const parameters=values(item.parameters??{});
    const token=await digest([project_id,key]);
    const object={source:port.provider,kind:'instance',id:token};
    const fingerprint=await digest({...common,parameters,key});
    const prior=await port.call('store_get',{collection,key:token});
    if(prior){
      requireThat(fingerprint===prior.body.fingerprint,'同名工作已有不同的版本、参数或目标，请先核对 '+key);
      const list=await port.call('list_runs',{project_id,provider:port.provider,object,limit:2});
      requireThat(list.items.length<=1,'同名工作存在多次执行，请先核对');
      if(list.items.length){queue.push({key,existing:list.items[0]});continue;}
      if(!p.recovery){queue.push({key,unconfirmed:true});continue;}
      text(p.recovery,'核对过原请求和执行记录的依据',500);
    }
    const plan={...common,key,steps,parameters,method_checks};
    const s={plan,attempts:{},results:{},extra:{},...await frontier(tools,plan,{})};
    requireThat(s.status!=='completed','没有可执行步骤，请核对分支和输入');
    const origin={goal,authorization,boundaries,parameters,why:'按固定版本接续 · '+root.title,
      deliverables:steps.map(x=>x.acceptance),basis:[root.source],
      method:{object:{source:port.provider,kind:'method',id:root.id},version:String(root.revision)},
      data:{tag,key,method,steps,work_id,method_checks}};
    const event=entry(s,actor,'launch',root.title+' · '+key,[...refs,{object,relation:'instance'}]);
    const body={fingerprint,project_id,method:pin(root),recovery:p.recovery};
    records.push({collection,key:token,title:key,expected_revision:prior?.revision??0,body});
    queue.push({key,s,origin,event});
  }
  unique(queue.map(x=>x.key),'同批工作的名称');
  if(records.length)await port.call('store_commit',{records});
  const items=[];
  for(const q of queue){
    if(q.existing)items.push({key:q.key,run_id:q.existing.run_id,status:q.existing.state,revision:q.existing.revision,reused:true});
    else if(q.unconfirmed)items.push({key:q.key,status:'unconfirmed',reason:'存在发起记录，请先核对原请求和已有执行'});
    else try{
      const r=await port.call('start_run',{project_id,origin:q.origin,event:q.event});
      items.push({key:q.key,run_id:r.run_id,revision:r.revision,status:r.state,
        ...(queue.length===1?snapshot({...q.s,run_id:r.run_id,revision:r.revision}):{})});
    }catch(e){items.push({key:q.key,status:'unconfirmed',reason:String(e.message||e)});}
  }
  const message=items.map(v=>v.message||v.key+' · '+(v.run_id||v.reason)).join('\n');
  return {items,method,method_checks,message:queue.length===1&&items[0].message?message:
    [message,...method_checks.map(c=>c.warning)].join('\n')};
}
export const instanceActions=port=>({launch:p=>launch(port,p),instance:p=>instance(port,p),advance:p=>advance(port,p)});
