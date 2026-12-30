// The plugin owns the workflow. Its only business-data port is the existing workbench MCP.
import {decode,digest,encode,isWork,keys,outside,relative,requireThat,strings,text,unique} from './record.mjs';
import {additions,groups,items,packet,related,stateOf,unlink} from './context.mjs';
import {auditFacts,auditFor,observation,recoverObservation,reserveObservation,saveFeedback,withAudit} from './audit.mjs';
import {checkedVersion,handoffUpdates,mode,requiredRoles,requireReviewer,reusesArtifact} from './collaboration.mjs';
import {instanceActions} from './launcher.mjs';
import {methodActions,methodPlan,selector,singleChoice} from './methods.mjs';
import {localPreference} from './options.mjs';
import {choiceActions} from './decisions.mjs';
import {catalog as validateCatalog,executionRoute,preferences,selectRoute,snapshot,today,workScope} from './rules.mjs';

import {connection,supportsRuns,readRecord,persist,identity,latest as latestRun,confirmDelivery} from './runs.mjs';
import {bindSolo,consentCovers,correctedRoute,promise,movement,revokeSolo,stepUpdate,transferUpdate} from './direction.mjs';
import {agreementFields,agreementGuide,coverageProof,initialAgreement,preflight,progressRules,revisedSections,sectionRange,stages,taskStamp} from './agreement.mjs';
import {actionEvidence,attachQuality,checkpointData,deliveryEvidence,intents,lastAction,matchQuality,
  outcomeEvidence,qualityIssue,qualityView,requireQuality,resultChecks,taskType,usableEvidence} from './quality.mjs';

const ids=['project_id','work_id','run_id'];
const writing=[...ids,'head','actor'];
const currentFields=['begin','progress','pause'];
const hasWork = todo => isWork(todo) || (todo.note||'').includes('【工作流 v1】');
const cleanPaths=xs=>unique(strings(xs,'改动路径',256,600).map(relative),'改动路径');
const authors=e=>currentFields.includes(e.kind)||e.kind==='request'||
  e.kind==='checkpoint'&&!e.checkpoint.omitted&&['implement','write','publish','deliver'].includes(e.checkpoint.intent);
const same=(a,b)=>a.trim().toLowerCase()===b.trim().toLowerCase();

function describe(row,t,r,view,detail,version){
  const s=view.current, effective=view.effective||r.plan;
  row.connection=connection(version,t.project_id,t,r);
  if(r.run)Object.assign(row,{run_id:r.run.run_id,revision:r.run.revision});
  if(!['stop','finish'].includes(r.events.at(-1).kind)&&(t.done && s.state!=='已交付'||!t.done && t.status!=='doing'))s.state='待核对';
  Object.assign(row,{state:s.state,goal:effective.goal,original_goal:r.plan.goal,profile:effective.name,version:r.plan.version,
    authorization:effective.authorization,stage:view.agreement?.stage,actor:s.actor,latest:s.latest,
    next:s.next,reported_at:s.updated_at,pending:view.pending.map(d=>d.title),assumptions:s.assumptions});
  if(detail)row.detail={method:r.plan.method,method_checks:r.plan.method_checks,authorization:effective.authorization,original_authorization:r.plan.authorization,deliverable:s.deliverable,
    changes:view.changes,observation:view.observation,action:s.action,basis:r.plan.basis,why:r.plan.why,acceptance:effective.acceptance,boundaries:effective.boundaries,
    corrections:s.corrections,alignment:s.alignment,documents:s.documents,checks:effective.checks,route:view.route,
    scope_guard:view.scope_guard,coverage:view.coverage,
    evidence:s.evidence,review:view.review,collaboration:view.collaboration,blockers:view.notices,
    deliverables:effective.deliverables,acceptance_basis:view.acceptance_basis,
    agreement:view.agreement,operation:view.last_operation,quality:view.quality,
    decisions:view.decided.map(d=>d.title+'　'+(d.resolution||d.status)),
    questions:view.pending.map(d=>({title:d.title,context:d.context})),
    materials:view.related.filter(r=>r.kind==='link').map(r=>r.title)};
}

// A board is one read-only snapshot. Share list reads within this invocation only.
export async function overview(port,p={},detail=false,version) {
  keys(p,['project_id','include_done','offset','limit']);
  requireThat(p.include_done===undefined||typeof p.include_done==='boolean','include_done 必须是真假值');
  if(p.project_id!==undefined) text(p.project_id,'项目编号',128);
  const projects=await items(port,'list_projects',{include_archived:true});
  const names=new Map(projects.map(v=>[v.id,v.name]));
  if(p.project_id) requireThat(names.has(p.project_id),'找不到指定项目，请先核对项目归属');
  // Avoid transferring the notes of unrelated work into the plugin. The host
  // may cap keyword searches. Always retry a truncated result without the cap.
  const filter={...(p.project_id?{project_id:p.project_id}:{}),include_backlog:true};
  const page=await port.call('list_todos',{...filter,keyword:'【工作流 v1】'});
  const rows=page.truncated?await items(port,'list_todos',filter):page.items;
  requireThat(Array.isArray(rows),'工作台未返回有效的待办列表');
  // Dependencies can be ordinary tasks. Only a full response can serve both reads.
  const reads=new Map();
  if(page.truncated)reads.set(JSON.stringify(['list_todos',filter]),{items:rows,truncated:false});
  const shared={
    call(name,args){
      const key=JSON.stringify([name,args]);
      if(!reads.has(key))reads.set(key,port.call(name,args));
      return reads.get(key);
    }
  };
  const result=[];
  for(const t of rows) {
    if(!hasWork(t)||(p.project_id&&t.project_id!==p.project_id)||(t.done&&!p.include_done)) continue;
    const row={project_id:t.project_id,project:names.get(t.project_id),work_id:t.id,title:t.title,
      task_status:t.status,updated_at:t.updated_at};
    try {
      const r=await decode(t);
      if(supportsRuns(port))row.run_id='legacy';
      const view=await packet(t,r,t.done&&!detail?[]:await related(shared,r));
      describe(row,t,r,view,detail,version);
    } catch(err) {
      row.state='待核对';
      row.next=err.message;
    }
    result.push(row);
  }
  if(supportsRuns(port)){
    // Bound the view to one page. Full history and older attempts stay available via read_run.
    const page=await port.call('list_runs',{project_id:p.project_id,provider:port.provider,
      active:!p.include_done,offset:p.offset??0,limit:Math.min(detail?12:40,p.limit??24)});
    let display=page.items;
    if(detail&&p.include_done){
      const active=await port.call('list_runs',{project_id:p.project_id,provider:port.provider,active:true,limit:12});
      display=[...active.items,...page.items.filter(r=>!['running','waiting'].includes(r.state)).slice(0,6)];
      page.truncated=active.truncated;
      page.next_offset=active.next_offset;
    }
    for(const run of display) {
      const instance=!run.todo_id&&run.kind.startsWith('procedure.');
      if(!instance&&(!run.todo_id||!run.task_status))continue;
      const row={project_id:run.project_id,project:names.get(run.project_id),work_id:run.todo_id,run_id:run.run_id,
        title:run.title,task_status:run.task_status,updated_at:run.updated_at,revision:run.revision,
        goal:run.goal,actor:run.actor,latest:run.summary,next:run.next,blockers:run.blockers,authorization:run.authorization,
        state:({running:'进行中',waiting:'待处理',failed:'尝试失败',cancelled:'已中止',completed:'已交付'})[run.state]};
      if(instance){
        Object.assign(row,{instance:true,title:run.goal,profile:'组合执行',reported_at:run.updated_at});
        result.push(row);
        continue;
      }
      try {
        if(detail) {
          const t=await port.call('get_todo',{id:run.todo_id});
          const r=await readRecord(port,t,run.run_id);
          const view=await packet(t,r,await related(shared,r));
          view.quality=await qualityView(r,view);
          describe(row,t,r,view,true,version);
          if(view.quality?.items.length)row.detail.retrospective=await observation(port,r);
        } else {
          const {origin,current,history}=await port.call('read_run',{run_id:run.run_id,after:run.revision-1,limit:1});
          const plan=origin.data?.plan;
          requireThat(current.run_id===run.run_id&&current.provider===port.provider&&current.revision===run.revision&&
            plan?.work_id===run.todo_id&&plan.project_id===run.project_id,'请用 resume 核对原始约定和版本');
          row.connection=connection(version,run.project_id,{id:run.todo_id},{plan,run});
          const status=history?.at(-1)?.details.data?.route_status;
          if(status)Object.assign(row,{profile:status.name,route:status,version:plan.version});
          if(run.state==='waiting'&&status?.state==='待本人选择')row.state=status.state;
          if(plan.task_stamp&&['running','waiting'].includes(run.state)){
            const t=await port.call('get_todo',{id:run.todo_id});
            const prior=history?.at(-1)?.details.data?.bound_task||plan.task_stamp;
            const now=await taskStamp(t);
            if(!t.done&&(prior.title!==now.title||prior.note!==now.note)){
              row.state='待核对目标';
              row.next='标题或备注已变化，先用 resume 核对原目标和本次纠正';
            }
          }
          if(row.connection.conflict){row.state='待核对';row.next=row.connection.next;}
        }
      } catch(err){row.state='待核对';row.next=err.message;}
      result.push(row);
    }
    if(page.truncated&&result.length)result.at(-1).next_offset=page.next_offset;
  }
  return result.sort((a,b)=>String(b.updated_at).localeCompare(String(a.updated_at))||
    String(b.reported_at).localeCompare(String(a.reported_at))||(a.work_id||a.run_id).localeCompare(b.work_id||b.run_id));
}

export function createWorkflow(port, input, clock=()=>new Date()) {
  const flows=validateCatalog(input);
  const call=(name,args)=>port.call(name,args);
  const time=()=>clock().toISOString();
  const event=(kind,p)=>({kind,at:time(),actor:text(p.actor,'参与者署名',80)});
  const task=async (p)=>{
    const t=await call('get_todo',{id:text(p.work_id,'工作编号',128)});
    requireThat(t.id===p.work_id&&t.project_id===p.project_id,'工作编号与所选项目不匹配');
    return t;
  };
  async function project(id,write=false) {
    text(id,'项目编号',128);
    const rows=await items(port,'list_projects',{include_archived:true});
    const p=rows.find(p=>p.id===id);
    requireThat(p,'找不到指定项目，请先核对项目归属');
    requireThat(!write||!p.archived,'归档的项目只可回看');
    return p;
  }
  async function catalog(p) {
    keys(p,['project_id','work_id','goal','acceptance','restatement','deliverables','routing','profile','task_type','require_collaboration','collaboration','solo_basis']);
    const owner=await project(p.project_id);
    const preference=localPreference(port,flows,owner) || await preferences(port,flows,owner);
    const todo=p.work_id===undefined?null:await task(p);
    const status=(record,external)=>connection(flows.version,owner.id,todo,record,external);
    const assess=async()=>{
      if(!todo)return status();
      let outside;
      try{
        if(supportsRuns(port)&&port.provider!=='client')
          outside=await latestRun(port,todo,'client',true)??await latestRun(port,todo,'client');
        const own=await latestRun(port,todo);
        const record=own||hasWork(todo)?await readRecord(port,todo,own?.run_id):undefined;
        return status(record,outside);
      }catch{return {...status(undefined,outside),...status(undefined,null)};}
    };
    const entry=await assess();
    let selection;
    if(todo&&(entry.state!=='available'||entry.external_run_id||todo.done))
      selection={mode:['connected','legacy'].includes(entry.state)?'resume':'inspect',reason:entry.next};
    else {
      const brief=workScope(p,todo||{});
      const route=selectRoute(flows,preference,port.settings,p,todo?.title,brief);
      try{
        selection=bindSolo(executionRoute(route,mode(p.collaboration),p.require_collaboration),p.solo_basis,
          brief.goal?.trim(),brief);
      }catch(err){
        if(p.collaboration!=='solo')throw err;
        selection={...executionRoute(route,'auto',p.require_collaboration),solo_blocked:err.message};
      }
      if(selection.mode==='use')selection.sections=sectionRange(...brief.facts);
    }
    return {project_id:owner.id,project:owner.name,preference,version:flows.version,
      connection:entry,selection,
      common:flows.common,profiles:flows.profiles,method:selector(port,owner.id),
      ...(supportsRuns(port)?{collaboration:'auto',agreement:agreementGuide}:{})};
  }

  async function load(p,write=false,retryFinish=false) {
    const owner=await project(p.project_id,write);
    const todo=await task(p);
    const record=await readRecord(port,todo,p.run_id);
    const refs=await related(port,record);
    const view=await packet(todo,record,refs,p.include_history===true);
    await attachQuality(port,record,view);
    view.connection=connection(flows.version,owner.id,todo,record);
    if(write) {
      if(p.run_id==='legacy')requireThat(!await latestRun(port,todo),'旧备注已作为历史保留，不能覆盖新执行');
      requireThat(record.events.at(-1).kind!=='stop','这次执行已经结束，请保留历史并重新开工');
      const receipt=retryFinish&&record.run?.state==='completed'&&p.head&&p.head===record.events.at(-1).request_head;
      requireThat(p.head===view.head||receipt,'记录或关联材料已有变化，请先 resume 重新核对，再用新版本提交');
      requireThat(!todo.done||record.events.at(-1).kind==='finish','此任务已在工作台完成，请核对后再处理');
    }
    return {owner,todo,record,refs,view};
  }
  async function resume(p) {
    keys(p,[...ids,'include_history']);
    const state=await load(p);
    const last=state.record.events.at(-1);
    return ['finish','stop'].includes(last.kind)||last.correction||last.checkpoint&&['user','self'].includes(last.checkpoint.origin)?
      withAudit(port,state):state.view;
  }

  const list=(p={})=>overview(port,p,false,flows.version);

  async function audit(p) {
    keys(p,ids);
    // Desktop controls submit an empty optional field as an empty string.
    const state=await load({...p,run_id:typeof p.run_id==='string'?p.run_id.trim()||undefined:p.run_id});
    return auditFor(port,state,await observation(port,state.record));
  }

  async function feedback(p){
    const state=await load(p);
    requireThat(!state.owner.archived,'归档的项目只可回看');
    const saved=await saveFeedback(port,p,state.record,time());
    const {audit,retrospective}=await withAudit(port,state,true);
    return {feedback_id:saved.feedback_id,revision:saved.revision,audit,retrospective};
  }

  async function check(p) {
    keys(p,[...ids,'changes','deliverable','action','head','intent','role','step','switch_profile','can_continue','requested','on_topic','publication_source']);
    const {view,todo}=await load({project_id:p.project_id,work_id:p.work_id,run_id:p.run_id});
    const plan=view.effective||view.plan;
    const motion=view.run_id&&p.action?movement({...p,summary:p.action},{plan}):null;
    const changes=cleanPaths(p.changes);
    const violations=outside(plan,changes);
    const verdict=preflight({...p,changes},view,motion,violations);
    if(p.switch_profile!==undefined||p.step!==undefined){
      try{
        requireThat(p.intent==='implement'&&p.head===view.head&&view.current.state!=='已暂停','请使用最新 head 在获准实施后检查步骤');
        requireThat(p.step===undefined||p.switch_profile===undefined,'切换流程和完成步骤需分开核对');
        if(p.switch_profile!==undefined){
          requireThat(!p.changes?.length,'切换流程和提交改动请分开核对');
          const proposed=transferUpdate(p.switch_profile,view,flows,todo);
          verdict.proposed_route={...proposed.route,retained:proposed.retained};
        }
        else stepUpdate(p.step,view,[],true);
      }catch(err){verdict.allowed=false;verdict.reasons.push(err.message);}
    }
    // Switching the recorded method performs no implementation or dispatch.
    // The next action must check its own updated scope, including all standing rules.
    const issue=p.switch_profile===undefined&&qualityIssue(view,p.intent,motion,p);
    if(issue){verdict.allowed=false;verdict.reasons.push(issue);}
    return {...verdict,head:view.head,version:plan.version,goal:plan.goal,original_goal:view.plan.goal,why:plan.why,boundaries:plan.boundaries||[],
      deliverables:plan.deliverables,authorization:plan.authorization,original_authorization:view.plan.authorization,changes:view.changes,
      deviation:motion?.warning??(motion?undefined:view.current.warning),
      corrections:view.current.corrections,acceptance:plan.acceptance,violations,decision_limits:view.decision_limits,discussion_only:view.discussion_only,
      pending:view.pending,assumptions:view.current.assumptions,next:view.current.next,acceptance_basis:view.acceptance_basis,
      quality:view.quality,scope_guard:view.scope_guard,coverage:view.coverage,...(view.route?{route:view.route}:{}),
      ...(view.collaboration?{collaboration:view.collaboration}:{}),
      question:'即使下一步完全成功，能证明用户原目标的哪一部分？',
      instruction:verdict.reasons[0]||(view.agreement?'仅核对本次提交的事实，实际权限、目标关联和外部操作由客户端核实。':
        '未登记确认阶段，仍按原约定核实权限。路径检查只覆盖提交的路径。')};
  }

  async function save(todo,record,refs) {
    if(record.run||record.plan.deliverables){
      await persist(port,todo,record,refs);
      return todo;
    }
    const note=await encode(record,stateOf(record),record.original);
    const saved=await call('update_todo',{id:todo.id,expected:todo,note});
    requireThat(saved.id===todo.id && saved.note===note,'进展写入后不一致，请重新读取');
    const after=await task({project_id:todo.project_id,work_id:todo.id});
    requireThat(after.note===note,'其他会话已更新，重新读取核对，勿重复写入');
    return after;
  }

  async function begin(p) {
    keys(p,[...ids,'actor','goal','why','acceptance','boundaries','allowed_paths','profile','routing','task_type','assumptions','next','deliverables','authorization','basis','retry','method','method_id','revision','parameters','collaboration','require_collaboration','solo_basis',...agreementFields,...groups]);
    // Reuse a real deliverable. Creating and scheduling a new one remains the normal
    // workbench action, so an already registered task never needs a shadow task.
    const owner=await project(p.project_id,true);
    const todo=await task(p);
    requireThat(!todo.done,'已完成的待办不能重复开工');
    const separate=supportsRuns(port);
    const pref=localPreference(port,flows,owner) || await preferences(port,flows,owner);
    const brief=separate?workScope(p,todo):null;
    const route=separate?selectRoute(flows,pref,port.settings,p,todo.title,brief):null;
    requireThat(!route||route.mode==='use',route?.reason);
    requireThat(separate||p.routing===undefined,'按交付物选型需要支持独立执行记录的工作台');
    if(route?.requires_alignment&&p.stage===undefined)p={...p,stage:'align'};
    if(route?.profile==='quick'){
      p={why:'完成已明确的小范围修改',acceptance:p.goal,next:'执行并核对实际结果',...p};
    }
    const agreement=initialAgreement(p,separate);
    const collaboration=separate?mode(p.collaboration):undefined;
    const required=requiredRoles(p.require_collaboration,agreement,collaboration);
    const commitment=agreement&&p.authorization===undefined?{...p,authorization:stages[agreement.stage]}:p;
    requireThat(separate||p.collaboration===undefined,'选择分工方式需要支持独立执行记录的工作台');
    requireThat(!p.run_id,'开工会建立新执行，请用 resume 接续指定的执行');
    const prior=await latestRun(port,todo);
    if(hasWork(todo)&&!prior&&separate&&p.retry===true) {
      const old=await decode(todo);
      requireThat(old.events.at(-1)?.kind==='finish','原工作还在进行，请用 resume 接续，不能另开执行');
    }
    if(prior||hasWork(todo))requireThat(separate&&p.retry===true&&(!prior||['failed','cancelled','completed'].includes(prior.state)),
      '当前待办已有工作流记录，请用 resume 接续。已结束的尝试可用 retry 明确重开');
    requireThat(!/^Skill 修订/.test(todo.title) && !/^\s*\{[\s\S]*"base_sha256"/.test(todo.note||''),'不能改写 Skill 审校提案');
    const goal=text(p.goal,'用户最初目标',500);
    const args={project_id:p.project_id};
    const planned=await items(port,'list_todos',args);
    const pool=await items(port,'list_backlog',args);
    for(const t of [...planned,...pool]) if(t.id!==p.work_id && !t.done && isWork(t)) {
      const other=await decode(t).catch(()=>null);
      requireThat(other?.plan.goal!==goal,'已有同目标工作，请先核对 '+t.id);
    }
    const record={original:todo.note||'',plan:{
      project_id:owner.id,work_id:todo.id,goal,why:text(p.why,'动机'),acceptance:text(p.acceptance,'验收场景'),
      boundaries:strings(p.boundaries,'已确认边界'),allowed_paths:cleanPaths(p.allowed_paths),
      ...snapshot(flows,pref,route?.profile??p.profile),...(agreement?{agreement}:{}),
      ...(route?{route:bindSolo(executionRoute(route,collaboration,required.required_roles),p.solo_basis,goal,brief),
        task_stamp:await taskStamp(todo),
        sections:sectionRange(...brief.facts),extra_checks:pref.extra_checks}:{}),
      ...(separate?{entry_version:1,...promise(commitment),collaboration,...required}:{}),
      ...(separate?{staged_handoffs:true}:{}),
      ...await methodPlan(port,owner.id,singleChoice(p),p.parameters),
    },events:[{...event('begin',p),summary:'已登记目标',next:text(p.next,'下一步'),
      assumptions:strings(p.assumptions,'待验证假设'),...additions(p)}]};
    if(separate){
      record.plan.task_type=route.source==='content'?'design':taskType(p,record.plan);
      record.plan.quality=await matchQuality(port,record.plan);
    }
    const refs=await related(port,record);
    requireThat(!refs.some(r=>r.status==='missing'),'只能关联本项目现有的记录');
    const updated=await save(todo,record,refs);
    if(updated.status==='todo'){
      try{await call('set_todo_status',{id:updated.id,status:'doing',...(separate?{expected:updated}:{})});}
      catch(err){throw Error('开工记录已保存，待办状态尚未确认。请先用 resume 核对原执行。'+err.message);}
    }
    const read=await resume(identity(todo,record.run));
    requireThat(read.task_status==='doing','开工记录已保存，请核对原待办状态');
    return read;
  }

  async function append(p,build) {
    const state=await load(p,true);
    const {record,todo,refs}=state;
    const seal=record.events.at(-1);
    if(seal.kind==='finish') {
      requireThat(!todo.done&&p.alignment&&(await digest(refs)!==seal.basis||state.view.scope_guard),
        '已交付的记录只能回看。若仅完成备注，请先按原参数重试交付。');
      // A decision or evidence changed between sealing the note and completing the task.
      // Preserve the previous attempt and require fresh evidence and review.
      seal.kind='interrupted';
    }
    requireThat(todo.status==='doing','请先核对并开始原待办');
    const next=await build(state);
    if(state.view.scope_guard)requireThat(['stop','return'].includes(next.kind)||next.correction&&next.correction_scope!=='detail',
      state.view.scope_guard.message);
    if(record.plan.task_stamp&&next.correction&&next.correction_scope!=='detail'){
      next.task_stamp=await taskStamp(todo);
      // Unchanged task text can still describe the original, wider brief.
      const changed=state.view.scope_guard?.changed||[];
      next.sections=sectionRange(next.correction,...changed.map(key=>todo[key]));
    }
    if(state.view.route?.solo_basis&&(next.task_stamp||next.kind==='ruling'&&next.choice==='adopt'))
      next.transfer=revokeSolo(state.view);
    if(record.plan.task_stamp&&next.gate?.type==='restate'){
      const fresh=workScope({...next.gate,restatement:p.gate}).facts;
      requireThat(!(next.gate.clear_coverage&&sectionRange(...fresh)),'复述仍要求逐项覆盖，不能同时清除范围');
      if(!next.gate.clear_coverage)
        next.gate.sections=revisedSections(state.view.effective.sections,record.events,fresh,
          state.view.agreement.revised===true);
    }
    if(record.plan.task_stamp&&next.gate?.type==='confirm'){
      const revision=record.events.findLast(e=>e.gate?.type==='restate')?.gate;
      const effective=state.view.effective;
      const target=state.view.agreement.revised?{...revision,goal:revision.goal??effective.goal,acceptance:revision.restatement.outcome}:
        {...effective,restatement:revision.restatement};
      const brief=workScope(target,todo);
      const transfer=correctedRoute(state.view,revision,todo.title,flows,brief);
      if(transfer)next.transfer=transfer;
      else if(state.view.route?.solo_basis&&!consentCovers(state.view.route.solo_basis,brief))
        next.transfer=revokeSolo(state.view);
    }
    if(record.plan.task_stamp&&next.kind==='ruling'&&next.choice==='adopt'){
      const change=record.events.findLast(e=>e.change?.decision_id===next.decision_id)?.change;
      if(change&&['goal','acceptance','deliverables'].includes(change.field)){
        const revised={[change.field]:change.proposed};
        const brief=workScope({...state.view.effective,...revised},todo);
        const transfer=correctedRoute(state.view,revised,todo.title,flows,brief);
        if(transfer)next.transfer=transfer;
        const fields=workScope(revised).facts;
        next.sections=revisedSections(state.view.effective.sections,[],fields);
      }
    }
    if(state.view.quality?.recovery_pending)next.recovered={status:'matched',
      items:state.view.quality.items.map(({active,...r})=>r)};
    record.events.push(next);
    const updated=await related(port,record);
    requireThat(!updated.some(r=>r.status==='missing'&&!refs.some(old=>old.kind===r.kind&&old.id===r.id&&old.status==='missing')),
      '新增关联无效或不属于本项目');
    for(const previous of refs) {
      const current=updated.find(r=>r.kind===previous.kind&&r.id===previous.id);
      if(current)requireThat(await digest(current)===await digest(previous),'关联材料已变，请重新核对');
    }
    await save(todo,record,updated);
    return resume(identity(todo,record.run));
  }

  async function checkpoint(p){
    keys(p,[...writing,'intent','role','action','deliverable','proposal','checks','origin','source','timing',
      'can_continue','requested','on_topic','publication_source']);
    return append(p,async ({record,view})=>{
      requireThat(record.run&&view.quality?.items.length,'本次没有已匹配的适用经验');
      const motion=movement(p,{plan:view.effective});
      const checkpoint=checkpointData(p,view,motion);
      // A draft can be prepared for review. It grants no right to deliver.
      const verdict=preflight(p,{...view,delivery_issues:[],review:null},motion,[]);
      requireThat(checkpoint.omitted||view.current.state!=='已暂停','请先核对并恢复原工作');
      requireThat(checkpoint.omitted||verdict.allowed,verdict.reasons.join('。'));
      checkpoint.claim=await digest([checkpoint.deliverable,checkpoint.proposal,checkpoint.checks]);
      return {...event('checkpoint',p),checkpoint,summary:intents[p.intent]+'前检查 · '+
        (checkpoint.omitted?'按用户范围不执行':checkpoint.passed?'已登记依据':checkpoint.timing==='after'?'事后补记':'尚有缺项')};
    });
  }

  async function progress(p) {
    keys(p,[...writing,'summary','alignment','next','correction','assumptions','verified','changes','step','switch_profile',
      'evidence','coverage','paused','detach','reason','deliverable','action','blockers','handoffs','gate','correction_scope','resume_authorization','intent','publication_source',...groups]);
    return append(p,({record,view,todo})=>{
      const previous=view.current;
      if(p.switch_profile!==undefined){
        keys(p,[...writing,'switch_profile','deliverable']);
        const transfer=transferUpdate(p.switch_profile,view,flows,todo);
        requireThat(previous.state!=='已暂停','当前执行已暂停，请先核对并恢复');
        const summary='转入'+transfer.route.name+' · '+transfer.reason;
        const motion=movement({summary,deliverable:p.deliverable??(view.effective.deliverables.length===1?1:undefined)},
          {plan:view.effective});
        requireThat(!motion.warning,motion.warning);
        progressRules(p,view,motion,[]);
        return {...event('progress',p),...motion,transfer,summary,alignment:transfer.carry,
          assumptions:previous.assumptions,next:transfer.route.steps[transfer.retained]?.help||transfer.focus};
      }
      const assumptions=p.assumptions===undefined?previous.assumptions:strings(p.assumptions,'假设');
      const verified=p.verified===undefined?undefined:text(p.verified,'验证说明');
      if(previous.assumptions.some(a=>!assumptions.includes(a))) requireThat(verified,'移除假设前请说明验证依据');
      const evidence=strings(p.evidence,'验收证据',16,1800);
      const changes=cleanPaths(p.changes);
      const ordinary=p.gate===undefined&&p.correction===undefined&&p.paused===undefined&&!p.handoffs;
      if(view.route?.profile==='development'&&view.route.solo_basis&&ordinary&&(changes.length||evidence.length||p.intent==='implement')){
        requireThat(p.step?.id==='build'||p.step?.id==='check','单人开发须先交回实现版本，再按同一版本单独实测');
        if(p.step.id==='check')requireThat(!changes.length,'自查不能同时改动实现，请先登记新版本');
      }
      const via=p.step??(view.route?.standalone&&ordinary&&evidence.length?'check':undefined);
      let coverage;
      if(p.coverage!==undefined){
        requireThat(!p.gate&&!p.correction&&p.paused===undefined&&evidence.some(outcomeEvidence),
          '请将逐项依据随本次实际成果一起交回');
        coverage=coverageProof(p.coverage,view.effective.sections);
      }
      let step;
      if(via!==undefined){
        requireThat(ordinary&&previous.state!=='已暂停','步骤交回须与分工、纠正、暂停和授权分开登记');
        const update=stepUpdate(via,view,evidence);
        step=update.step;
        p={deliverable:view.effective.deliverables.length===1?1:undefined,
          alignment:view.effective.acceptance,next:update.next,...p};
      }
      const motion=record.run?movement(p,{plan:view.effective}):{};
      if(step)requireThat(!motion.warning,motion.warning);
      const violations=outside(view.effective||record.plan,changes);
      if(p.changes!==undefined)p={...p,changes};
      const update=progressRules(p,view,motion,violations);
      const downstream=reusesArtifact(p,view.collaboration);
      const edits=changes.length>0&&!downstream;
      const reported=downstream||!edits&&view.collaboration?.sequence?.artifact_revision&&
        view.route?.profile==='development'&&!p.handoffs&&!p.intent;
      const affected=new Set();
      if(p.gate?.type==='restate')affected.add('restate');
      if(p.gate?.type==='submit_plan')affected.add('plan');
      if(p.handoffs?.some(h=>['assigned','dispatched'].includes(h.status)||h.dispatch&&
        !view.collaboration?.handoffs.some(old=>old.actor===h.actor&&old.dispatch===h.dispatch)))affected.add('dispatch');
      if(edits||p.todo_ids?.length)affected.add('write');
      if(edits||evidence.length&&!reported||p.handoffs?.some(h=>h.role==='implement'&&h.status==='done'))affected.add('implement');
      if(p.intent!==undefined||p.publication_source!==undefined){
        requireThat(['implement','write','dispatch','publish'].includes(p.intent),'请核对实际实施动作 intent');
        requireThat(!p.gate&&!p.correction&&p.paused===undefined,'实施动作与确认、纠正、暂停或恢复请分开登记');
        const verdict=preflight({...p,action:motion.action},view,motion,violations);
        requireThat(verdict.allowed,verdict.reasons.join('。'));
        affected.add(p.intent);
      }
      for(const intent of affected)requireQuality(view,intent,motion,p);
      const stage=update.gate?.type==='restate'?'restate':update.gate?.type==='submit_plan'?'plan':null;
      const checked=stage&&view.quality?.checkpoints.findLast(c=>c.intent===stage);
      if(checked)requireThat(checked.proposal===(stage==='plan'?update.gate.plan:update.gate.restatement.scope),
        '复述范围或提交计划已变化，请先用 checkpoint 核对本次原文');
      const paused=p.paused||view.current.state==='已暂停'&&p.paused!==false;
      if((view.agreement||view.plan.task_stamp&&p.correction)&&(p.gate||p.correction||p.paused!==undefined)&&p.deliverable===undefined)delete motion.warning;
      requireThat(p.paused===undefined||typeof p.paused==='boolean','暂停标记必须是真假值');
      const team=handoffUpdates(p,record,view.collaboration);
      const actual=evidence.some(usableEvidence);
      const proofs={restate:stage==='restate',plan:stage==='plan',
        dispatch:team.handoffs?.some(h=>h.dispatch&&!view.collaboration.handoffs.some(old=>
          old.actor===h.actor&&old.dispatch===h.dispatch)),
        write:edits||p.intent==='write'&&actual,
        implement:actual&&!reported&&(!p.intent||p.intent==='implement'||edits)||
          team.handoffs?.some(h=>h.role==='implement'&&h.status==='done'&&h.dispatch&&usableEvidence(h.evidence)),
        publish:p.intent==='publish'&&!!p.publication_source&&actual};
      const actions=actionEvidence(view,motion,Object.fromEntries([...affected].map(k=>[k,proofs[k]])));
      return {...event(paused?'pause':'progress',p),summary:text(p.summary,'进展'),
        alignment:text(p.alignment,'这一步如何证明目标或哪里偏离'),next:text(p.next,'下一步'),
        correction:p.correction===undefined?undefined:text(p.correction,'用户纠正'),assumptions,verified,
        ...motion,...update,...team,...actions,...(step?{step}:{}),intent:p.intent,publication_source:p.publication_source,
        changes:downstream?[]:changes,evidence,coverage,...additions(p),...unlink(p)};
    });
  }

  async function observe(p){
    keys(p,[...writing,'finding','source','impact','intent','requested','action','deliverable',...groups]);
    return append(p,({record,view})=>{
      requireThat(record.run,'旧记录可通过 progress 补充依据');
      const source=text(p.source,'事实来源');
      let action={};
      if(p.intent!==undefined){
        requireThat(p.intent==='explore','探索结果请用 intent=explore 登记');
        const motion=movement(p,{plan:view.effective});
        const verdict=preflight(p,view,motion,[]);
        requireThat(verdict.allowed,verdict.reasons.join('。'));
        requireQuality(view,p.intent,motion,p);
        action={...motion,intent:p.intent,...actionEvidence(view,motion,{explore:usableEvidence(source)})};
      }
      return {...event('observation',p),...action,summary:text(p.finding,'新发现'),source,evidence:[source],
        impact:text(p.impact,'对当前工作的影响'),...additions(p)};
    });
  }

  async function stop(p){
    keys(p,[...writing,'outcome','reason','next']);
    return append(p,({record,view})=>{
      requireThat(record.run&&['failed','cancelled'].includes(p.outcome),'仅新执行支持标记 failed 或 cancelled');
      return {...event('stop',p),...resultChecks(view),outcome:p.outcome,summary:text(p.reason,'本次停止原因'),next:text(p.next,'后续安排')};
    });
  }

  async function requestReview(p) {
    keys(p,[...writing,'question']);
    return append(p,async ({record,refs,view})=>{
      requireThat(!view.agreement||view.agreement.stage==='implement','当前阶段尚未获准实施或请求独立复核');
      requireThat(view.current.state!=='已暂停','当前工作已暂停，请先核对后恢复');
      requireReviewer(view);
      const last=lastAction(record.events);
      requireThat(['begin','progress'].includes(last.kind)||view.review?.stale&&['pass','request'].includes(last.kind),
        '请先更新进展，不能对同一阶段重复送审');
      return {...event('request',p),question:text(p.question,'复核问题'),basis:await digest(refs)};
    });
  }

  async function submitReview(p) {
    keys(p,[...writing,'passed','findings','version']);
    return append(p,({record,view})=>{
      requireThat(!view.agreement||view.agreement.stage==='implement','当前阶段尚未获准实施或独立复核');
      const request=lastAction(record.events);
      requireThat(request.kind==='request'&&!view.review.stale,'没有有效的复核请求，请重新核对并送审');
      requireThat(typeof p.passed==='boolean','请明确复核是否通过');
      const result=event(p.passed?'pass':'return',p);
      requireReviewer(view,result.actor);
      if(p.version!==undefined)result.version=checkedVersion(p.version,view.collaboration);
      if(p.passed){
        requireThat(!view.scope_guard,view.scope_guard?.message);
        requireThat(!view.proof_issues.length,view.proof_issues.join('。'));
      }
      if(view.route?.steps.length){
        requireThat(outcomeEvidence(text(p.findings,'复核依据')),'请说明实际核对的成果、结果或具体缺口，不能只写复核状态');
        if(p.passed)requireThat(!view.route.missing_deliverables?.length,'请先核对各交付项的依据，缺失时应退回');
      }
      if(p.passed&&view.collaboration?.sequence?.active){
        const valid=view.route?.steps.length?outcomeEvidence:usableEvidence;
        requireThat(view.effective.checks.every((_,i)=>valid(view.current.evidence[i])),
          '验收问题缺少对应证据，请退回补充或更新进展后重新送审');
      }
      const reviewer=view.collaboration?.handoffs.find(h=>same(h.actor,result.actor));
      if(view.agreement&&reviewer)requireThat(reviewer.role==='accept'&&reviewer.dispatch&&!reviewer.recheck&&
        ['assigned','dispatched','blocked'].includes(reviewer.status),'请先核对验收者的真实派发依据和当前职责');
      requireThat(!record.events.some(e=>authors(e)&&same(result.actor,e.actor)||
        e.handoffs?.some(h=>h.role!=='accept'&&same(result.actor,h.actor))),
        '请由未参与实现、测试和送审的独立复核者填写');
      return {...result,findings:text(p.findings,'复核依据'),basis:request.basis};
    });
  }

  // Each operation is observable and retryable. The stock host has no multi-tool
  // transaction. The sealed note is the recovery point if the next call fails.
  async function finish(p) {
    keys(p,[...writing,'result','documents']);
    const initial=await load(p,true,true);
    const {todo,record,view,refs}=initial;
    requireThat(!view.scope_guard,view.scope_guard?.message);
    const result=text(p.result,'交付结果'), documents=text(p.documents??'未登记额外资料','文档复筛说明');
    const actor=text(p.actor,'参与者署名',80);
    let seal=record.events.at(-1);
    if(seal.kind!=='finish') {
      requireThat(todo.status==='doing','请先核对原待办，只有进行中的工作可提交交付');
      requireThat(!view.delivery_issues.length,view.delivery_issues.join('。'));
      const checked=view.quality?.checkpoints.findLast(c=>c.intent==='deliver');
      requireThat(!checked||checked.proposal===result,'交付内容与本次检查的方案不符，请先用 checkpoint 核对本次交付原文');
      seal={...event('finish',p),...resultChecks(view),...deliveryEvidence(view,record),...(record.run?{request_head:p.head}:{}),
        result,documents,...(view.notices.length?{notices:view.notices}:{}),basis:await digest(refs)};
      record.events.push(seal);
      await save(todo,record,refs);
    } else {
      requireThat(seal.actor===actor&&seal.result===result&&seal.documents===documents,'已登记交付，不能改写，重试请使用相同参数');
      if(record.run?.state==='completed')return {...await withAudit(port,initial,!initial.owner.archived),
        report:{period_type:'day',period_key:today(seal.at)}};
    }
    const id=identity(todo,record.run);
    let latest=await load(id);
    requireThat(!latest.view.scope_guard,latest.view.scope_guard?.message);
    requireThat(await digest(latest.record.events.at(-1))===await digest(seal),'交付过程发生变化，请先重新核对');
    if(!latest.todo.done) {
      requireThat(latest.todo.status==='doing' && !latest.owner.archived,'请先核对工作台原待办状态');
      requireThat(await digest(latest.refs)===seal.basis,'关联记录在交付过程中变化，请重新核对');
      await call('complete_todo',{id:todo.id});
      latest=await load(id);
      requireThat(latest.todo.done && (record.run?
        await digest(latest.record.events.at(-1))===await digest(seal):latest.todo.note===await encode(record,stateOf(record),record.original)),
        '完成后记录不一致，请先核对工作台');
    }
    const period={period_type:'day',period_key:today(seal.at)};
    const marker='〔工作流 '+(record.run?.run_id||todo.id)+'〕';
    const body='\n'+seal.result+'\n资料整理　'+seal.documents+(seal.notices?.length?'\n交付时提醒　'+seal.notices.join('、'):'');
    const reportText=marker+' '+todo.title+body;
    const present=async()=>{
      const entries=(await call('read_report',period)).layer_b.filter(s=>s.content.startsWith(marker+' '));
      if(!entries.length)return false;
      // A user may rename a completed task. Keep the original report heading.
      requireThat(entries.length===1&&entries[0].content.endsWith(body),'当日报告中已有不同的交付记录，请核对原文，避免重复登记');
      return true;
    };
    if(!await present()) await call('write_report_section',{...period,content:reportText});
    requireThat(await present(),'已交付，日报尚未核实，请按原参数重试');
    await reserveObservation(port,latest.record);
    await confirmDelivery(port,latest,seal);
    const delivered=record.run?await load(id):latest;
    return {...await withAudit(port,delivered,true),report:period};
  }

  const api={...methodActions(port),...instanceActions(port),audit,feedback,audit_facts:p=>auditFacts(port,p),
    catalog,list,begin,resume,check,checkpoint,progress,observe,stop,...choiceActions(port,load,progress,resume,append),
    request_review:requestReview,submit_review:submitReview,finish};
  // Only outer writes drain this project's queue. Internal resume calls
  // and renders stay read-only, and preserve the original write result.
  for(const name of ['begin','progress','checkpoint','observe','stop','request_review','submit_review',
    'ask','answer','conclude','reconcile','hold']){
    const action=api[name];
    api[name]=async p=>{
      const result=await action(p);
      const recovered=await recoverObservation(port,p.project_id);
      return recovered?{...result,recovered_observation:recovered}:result;
    };
  }
  return Object.freeze(api);
}
