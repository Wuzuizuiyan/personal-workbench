// Execution plans live in the plugin. The host only sees immutable origins,
// events and references. A submethod is pinned and expanded once at launch.
import {requireThat} from './record.mjs';
import {readMethod,pin,methodChecks} from './methods.mjs';
import {stepsOf} from './steps.mjs';

export async function compile(port,root,project_id,continuing=false){
  const steps=[],refs=[],cache=new Map();
  const method_checks=await methodChecks(port,root);
  async function expand(m,path,trail){
    const version=pin(m), key=version.id+'@'+version.revision;
    requireThat(!trail.includes(key)&&trail.length<6,'子方法循环引用或嵌套过深');
    const block=m.steps.length?stepsOf(m.steps):stepsOf([{
      id:'apply',title:m.title,executor:'agent',mode:'explore',
      acceptance:'按原文执行，核对本次目标、交付物和边界，给出成果与依据'
    }]);
    for(const step of block){
      const full={...step,id:path+step.id,method_ref:version,after:step.after.map(a=>path+a),
        when:step.when?{...step.when,step:path+step.when.step}:undefined};
      if(step.executor==='method'){
        const marker=step.method.id+'@'+step.method.revision;
        if(!cache.has(marker)){
          requireThat(cache.size<12,'一次组合最多引用 12 个不同的子方法版本');
          const child=await readMethod(port,{...step.method,project_id},continuing);
          method_checks.push(...await methodChecks(port,child));
          cache.set(marker,child);
          refs.push({object:{source:port.provider,kind:'method',id:child.id},relation:'includes'});
        }
        const first=steps.length;
        await expand(cache.get(marker),full.id+'/',[...trail,key]);
        full.children=steps.slice(first).map(t=>t.id);
        // Root dependencies and branch guards apply to the entire child.
        for(const child of steps.slice(first)){
          child.parents=[...(child.parents||[]),{after:full.after,inputs:full.inputs}];
          child.after=[...new Set([...full.after,...child.after])];
          if(full.when)child.guards=[...(child.guards||[]),full.when];
        }
      }
      steps.push(full);
      requireThat(steps.length<=64,'组合展开超过 64 步，请分段接续');
    }
  }
  await expand(root,'',[]);
  return {steps,refs,method_checks};
}

export async function toolInfo(port,step,project_id){
  const {object,channel,version,write}=step.tool;
  if(channel==='plugin'&&object.source==='plugin/retrospective')
    return {missing:'复盘互调仅限原工作流核对采用和回执，不能由组合步骤代发',authorized_for_task:false};
  const result=await port.call('describe_object',{object,project_id});
  const cap=result.item?.metadata?.capability;
  const unavailable=!cap||!['available','reported_available'].includes(result.availability);
  let missing;
  if(unavailable)missing='缺少可用工具或依赖';
  else if(result.item.version!==version)missing='工具已更换版本，需要核对差异';
  else if(write!==cap.write)missing='工具读写范围发生变化';
  else if(channel==='plugin'&&(!port.supports?.(write?'run_plugin':'call_plugin')||write&&!port.supports?.('get_receipt')))missing='该插件版本没有申请代调用权限';
  return {missing,entry:cap?.entry,permissions:cap?.permissions,authorized_for_task:false};
}
const finished=r=>r&&['completed','skipped'].includes(r.state);
const take=(step,env)=>Object.fromEntries(step.inputs.filter(k=>Object.hasOwn(env,k)).map(k=>[k,env[k]]));

// Rebuild the runnable frontier from successful facts. Skipped branches have
// no side effects. An unknown write is never considered runnable.
export async function frontier(port,plan,results){
  const {steps,parameters,project_id}=plan;
  const derived=Object.create(null),ready=[],blocked=[],working=[];
  const stop=steps.some(t=>t.on_failure==='stop'&&results[t.id]?.state==='failed');
  for(const s of steps){
    const r=Object.hasOwn(results,s.id)?results[s.id]:null;
    if(r){
      derived[s.id]=r;
      if(['paused','failed','unknown','question'].includes(r.state))blocked.push({id:s.id,step:s,state:r.state,reason:r.reason,decision_id:r.decision_id,on_failure:s.on_failure,can_retry:!stop&&(r.state==='paused'||r.state==='failed')});
      if(r.state==='claimed')working.push({...s,inputs:r.inputs,actor:r.actor,request_id:r.request_id});
      continue;
    }
    if(stop)continue;
    if(!s.after.every(id=>finished(derived[id])))continue;
    const guards=[...(s.guards||[]),...(s.when?[s.when]:[])];
    if(guards.some(g=>derived[g.step]?.choice!==g.equals)){
      derived[s.id]={state:'skipped'};
      continue;
    }
    if(s.parents?.some(parent=>parent.inputs.some(k=>
      !Object.hasOwn(parameters,k)&&!parent.after.some(id=>Object.hasOwn(derived[id]?.outputs||{},k)))))continue;
    const env={...parameters};
    for(const key of s.after)for(const [name,value] of Object.entries(derived[key]?.outputs||{}))
      Object.defineProperty(env,name,{value,configurable:true,enumerable:true});
    const inputs=take(s,env);
    const absent=s.inputs.filter(k=>!Object.hasOwn(inputs,k));
    if(absent.length){blocked.push({id:s.id,reason:'缺少输入　'+absent.join('、')});continue;}
    if(s.children){
      if(!s.children.every(k=>finished(derived[k])))continue;
      const children=s.children.map(k=>derived[k]).filter(c=>c.state==='completed');
      const outputs=Object.fromEntries(children.flatMap(c=>Object.entries(c.outputs||{})));
      if(s.outputs.some(name=>!Object.hasOwn(outputs,name))){
        blocked.push({id:s.id,reason:'子方法没有产出约定结果，核对子方法版本和实际分支'});continue;
      }
      derived[s.id]={state:'completed',outputs,choice:children.at(-1)?.choice};
      continue;
    }
    const capability=s.tool?await toolInfo(port,s,project_id):undefined;
    if(capability?.missing){
      blocked.push({id:s.id,reason:capability.missing});continue;
    }
    ready.push({...s,inputs,capability});
  }
  const skipped=steps.filter(s=>derived[s.id]?.state==='skipped').map(s=>s.id);
  const complete=steps.every(s=>finished(derived[s.id]));
  const status=stop&&!Object.values(results).some(r=>['question','claimed','unknown'].includes(r.state))?'failed':complete?'completed':ready.some(v=>v.executor!=='human')||working.length?'running':'waiting';
  return {ready,working,blocked,skipped,status};
}
