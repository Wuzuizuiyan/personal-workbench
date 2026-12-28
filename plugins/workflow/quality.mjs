// Only the explicitly approved peer can supply a rule. Keep its initial
// snapshot immutable. A later match can invalidate it, never add obligations.
import {digest,keys,requireThat,strings,text,unique} from './record.mjs';

export const intents={question:'询问',explore:'探索',restate:'复述',plan:'制订计划',write:'写入',
  implement:'实施',dispatch:'派发',publish:'发布',deliver:'交付'};
const relevant=(items,intent)=>items.filter(r=>r.when.includes(intent));
const key=r=>({id:r.change_id,v:r.version});
const method=(plan,port)=>plan.method||{object:{source:port.provider,kind:'profile',id:plan.profile},version:plan.version};

export function taskType(p,plan){
  if(p.task_type!==undefined)return text(p.task_type,'工作类型',80);
  const goal=plan.goal.replace(/\s+/g,'');
  const release=/^(?:(?:请|帮我|按惯例|照常|这次|本次|现在|明确|只|先)[，,]*)*(?:准备(?:下一版|新版|版本)?发布(?:新版本|新版|下一版)?|发布(?:新版本|新版|下一版))(?=$|[。，,、！!；;：:]|并|到|至|材料|安装包)/.test(goal);
  return release?'release':plan.profile;
}

export async function matchQuality(port,plan){
  const {project_id,work_id,task_type,profile}=plan;
  const unavailable={status:'unavailable',items:[]};
  if(!port.supports?.('call_plugin'))return unavailable;
  try{
    const response=await port.call('call_plugin',{plugin_id:'retrospective',action:'match',
      params:{project_id,work_id,task_type,profile,method:method(plan,port)}});
    requireThat(response.project_id===project_id&&response.task_type===task_type&&
      Array.isArray(response.items)&&response.items.length<=12,'无法核对适用范围');
    const items=response.items.map(r=>{
      const when=unique(strings(r.when,'检查时点',9,30),'检查时点');
      const required=unique(strings(r.required,'应核对项',12,100),'应核对项');
      requireThat(when.length&&when.every(v=>Object.hasOwn(intents,v))&&required.length&&
        Number.isSafeInteger(r.version)&&r.version>0,'适用版本或检查时点无效');
      return {change_id:text(r.change_id,'改进编号',128),version:r.version,
        subject:text(r.subject,'改进主题',120),scope:text(r.scope,'适用范围',500),
        after:text(r.after,'应如何做'),basis:text(r.basis,'采用依据'),when,required,
        source:r.source,reason:r.reason,counterexamples:r.counterexamples,adopted_at:r.adopted_at};
    });
    unique(items.map(r=>r.change_id),'改进编号');
    const unresolved=response.unresolved||0;
    return {status:items.length?'matched':unresolved?'unavailable':'none',items,unresolved};
  }catch{return unavailable;}
}

// A checkpoint is an observation, not an approval or a replacement for
// pending review. Its revision is the event number in the original run.
export const lastAction=events=>events.findLast(e=>e.kind!=='checkpoint');
export function deliveryChangedAt(events){
  let revision=0;
  const claims=new Map();
  for(const [i,e] of events.entries()){
    const c=e.checkpoint;
    if(!c||claims.get(c.intent)===c.claim)continue;
    if(c.intent==='deliver'||claims.has(c.intent))revision=i+1;
    claims.set(c.intent,c.claim);
  }
  return revision;
}
export const changed=e=>e.transfer||e.correction&&e.correction_scope!=='detail'||e.kind==='ruling'&&e.choice==='adopt';
export const activePaths=events=>[...new Set(events.slice(events.findLastIndex(changed)+1)
  .flatMap(e=>e.changes||[]))];
const endOf=e=>e.kind==='finish'||e.kind==='stop';
const selected=(q,intent)=>q.checkpoints.findLast(c=>c.intent===intent);
const snapshot=record=>record.events.find(e=>e.recovered)?.recovered||record.plan.quality;

export function deliveryRows(events,plan){
  const scope=plan.deliverables||[plan.acceptance],since=events.findLastIndex(changed);
  return scope.map(item=>{
    const index=events.findLastIndex((e,i)=>i>since&&['progress','pause'].includes(e.kind)&&
      (e.deliverable===item||scope.length===1&&!e.deliverable&&!e.warning)&&
      (e.evidence?.length||e.changes?.length));
    return {revision:index+1,evidence:events[index]?.evidence||[]};
  });
}

// Only the private, same-project view receives the submitted text. Shared
// event markers contain the checkpoint pointer and a boolean only.
function actionRecords(checkpoints,record,plan){
  const byRevision=new Map(checkpoints.map(c=>[c.revision,c]));
  for(const [i,e] of record.events.entries())for(const a of e.quality_actions||[]){
    const c=byRevision.get(a.checkpoint);
    if(!c||c.intent!==a.intent||i<a.checkpoint)continue;
    const delivery=a.intent==='deliver';
    const refs=delivery?deliveryRows(record.events.slice(0,i),plan):[];
    const evidence=delivery?refs.flatMap(r=>r.evidence):
      a.intent==='dispatch'?e.handoffs?.map(h=>h.dispatch):
      a.intent==='question'?e.decision_ids:
      a.intent==='restate'?[e.gate?.restatement?.scope]:
      a.intent==='plan'?[e.gate?.plan]:
      a.intent==='write'&&e.changes?.length?e.changes:
      a.intent==='implement'&&!e.evidence?.length?e.handoffs?.filter(h=>h.role==='implement').map(h=>h.evidence):e.evidence;
    const rows=(evidence||[]).filter(usableEvidence);
    c.action_record={revision:i+1,at:e.at,actor:e.actor,summary:e.result||e.summary,
      proof:a.proof===true&&(!delivery||record.run?.state==='completed'&&i===record.events.length-1),
      evidence:rows.slice(0,8).map(s=>s.length>280?s.slice(0,278).replace(/[\uD800-\uDBFF]$/,'')+'…':s),
      evidence_count:rows.length,source_revisions:refs.map(r=>r.revision).filter(Boolean)};
  }
}
export async function qualityView(record,view,current,base=snapshot(record)){
  const {plan,events}=record;
  if(!base)return;
  const state={task_type:plan.task_type,status:base.status,items:[],checkpoints:[],pending:[]};
  if(base.unresolved)state.unresolved=base.unresolved;
  if(!base.items.length){
    if(base.status==='unavailable')state.note=base.unresolved?'开工时有 '+base.unresolved+' 项原采用依据无法核实。':
      '开工时未能核对工作复盘。沿用本次约定，不算作已查无适用经验。';
    return state;
  }
  const now=current||base,ended=endOf(events.at(-1));
  for(const original of base.items){
    const row=now.items.find(r=>r.change_id===original.change_id);
    const active=!!row&&await digest(original)===await digest(row);
    if(!active)state.status=now.status==='unavailable'?'unavailable':'changed';
    state.items.push({...original,active});
  }
  if(!current&&!ended)state.note='按开工时的记录展示，接续和行动前重查适用版本。';
  if(state.status!=='matched')state.note='原采用依据现已变化或无法核实。仅暂停受影响的行动，恢复授权后重查，或按本次用户明确的范围登记例外。';
  const effective=view.effective||plan;
  const scope=await digest([plan.version,plan.method,plan.task_type,effective.goal,effective.acceptance,
    effective.deliverables,effective.boundaries,events.findLastIndex(changed)]);
  const basis=await digest(view.related);
  if(base.unresolved)state.note=(state.note||'')+'开工时另有 '+base.unresolved+' 项原依据待核实，其他有效要求照常核对。';
  const latest=events.findLastIndex(e=>!['checkpoint','request','pass'].includes(e.kind)&&!endOf(e));
  const narrowed=new Map();
  for(const [i,e] of events.entries())for(const s of e.checkpoint?.checks||[]){
    for(const x of s.exceptions)narrowed.set(JSON.stringify([s.change_id,x.item]),i);
  }
  for(const [i,e] of events.entries()){
    if(e.kind!=='checkpoint')continue;
    const c=e.checkpoint;
    const valid=c.scope===scope&&c.checks.every(s=>s.exempt||state.items.find(r=>r.change_id===s.change_id)?.active);
    const overlaps=c.checks.some(s=>s.covered.some(x=>narrowed.get(JSON.stringify([s.change_id,x.item]))>i));
    const fresh=valid&&!overlaps&&i>latest&&(ended||c.basis===basis);
    state.checkpoints.push({...c,revision:i+1,actor:e.actor,at:e.at,valid,fresh});
  }
  actionRecords(state.checkpoints,record,effective);
  for(const intent of new Set(state.items.flatMap(r=>r.when))){
    const cp=selected(state,intent);
    const valid=cp?.valid&&(intent!=='deliver'||cp.fresh);
    if(!(cp?.passed||cp?.omitted)||!valid)state.pending.push({intent,
      reason:!cp?'未登记检查':!valid?'原依据已变化，请重查':cp.timing==='after'?'事后补记，缺少行动前检查':'检查尚有遗漏',
      missing:relevant(state.items,intent).flatMap(r=>valid?cp.checks.find(v=>v.change_id===r.change_id).missing:r.required)});
  }
  return {...state,scope,basis};
}

export async function attachQuality(port,record,view){
  let base=snapshot(record);
  if(!base)return;
  const recover=!base.items.length&&base.status==='unavailable';
  const current=(base.items.length||recover)&&!endOf(record.events.at(-1))?await matchQuality(port,record.plan):null;
  // Host timestamps have second precision. Equal timestamps cannot establish order.
  const second=at=>Math.floor(Date.parse(String(at).replace(' ','T'))/1000);
  if(recover&&current?.items.length){
    const began=second(record.run.created_at);
    const items=current.items.filter(r=>second(r.adopted_at)<began);
    if(items.length)base={...current,items};
  }
  const q=view.quality=await qualityView(record,view,current,base);
  if(recover&&current&&current.status!=='unavailable'){
    q.recovery_pending=!!base.items.length;
    q.note=base.items.length?'接续时恢复了开工前已启用的要求，未补算此前的检查。':
      '已重查，未能确认开工前的有效要求。同秒或后启用的规则不补入旧工作。';
  }
  if(snapshot(record)!==record.plan.quality)q.recovered=true;
  if(!q.items.length)return;
  view.head=await digest([view.head,q.status,q.items.map(r=>[r.change_id,r.version,r.active])]);
  if(q.pending.length&&!endOf(record.events.at(-1))){
    const issues=q.pending.map(p=>'经验检查 · '+intents[p.intent]+'前'+p.reason+
      (p.missing.length?' · '+p.missing.join('、'):''));
    view.delivery_issues.push(...issues);
    view.notices.push(...issues);
    view.can_finish=view.ready=false;
  }
}

function checkRule(r,input){
  if(input){
    keys(input,['change_id','version','covered','exceptions']);
    requireThat(r.version===input.version,'采用版本已变化，请按原记录核对');
  }
  const list=(values,key)=>{
    requireThat(Array.isArray(values)&&values.length<=r.required.length,'请按原应核对项逐一登记');
    return values.map(v=>{
      keys(v,['item',key]);
      requireThat(r.required.includes(v.item),'应核对项不在本次采用范围');
      return {item:v.item,[key]:text(v[key],key==='source'?'用户明确缩小范围的原话或位置':'该项事实依据',700)};
    });
  };
  const covered=list(input?.covered??[],'evidence'),exceptions=list(input?.exceptions??[],'source');
  const done=unique([...covered,...exceptions].map(v=>v.item),'核对项或例外');
  requireThat(r.active||!covered.length,'原依据现已变化或无法核实，不能继续按原版签回');
  const missing=r.required.filter(item=>!done.includes(item));
  return {change_id:r.change_id,version:r.version,covered,exceptions,missing,exempt:exceptions.length===r.required.length};
}

export function checkpointData(p,view,motion){
  const q=view.quality;
  const rules=relevant(q?.items||[],p.intent);
  requireThat(rules.length,'本次没有在该时点采用的经验，请先核对原约定');
  requireThat(Array.isArray(p.checks)&&p.checks.length<=rules.length,'请按适用经验填写 checks');
  const ids=unique(p.checks.map(v=>v.change_id),'改进编号');
  requireThat(ids.every(id=>rules.some(r=>r.change_id===id)),'该项改进不适用于此次行动');
  const checks=rules.map(r=>checkRule(r,p.checks.find(v=>v.change_id===r.change_id)));
  const {origin='unknown',timing='before'}=p;
  requireThat(['before','after'].includes(timing),'请核对检查发生在行动之前 before 还是之后 after');
  requireThat(['first','self','user','unknown'].includes(origin)&&
    !(origin==='first'&&selected(q,p.intent)),'请如实区分首次方案、自行修正或用户纠正');
  const source=p.source!==undefined||origin==='user'?text(p.source,'实际纠正依据',700):undefined;
  const omitted=timing==='before'&&p.intent!=='deliver'&&checks.every(v=>v.exempt);
  requireThat(motion.deliverable&&!motion.warning&&p.on_topic!==false,'请对应原交付项核对行动');
  return {intent:p.intent,action:motion.action,deliverable:motion.deliverable,
    proposal:text(p.proposal,'本次实际方案或成果',1800),origin,source,timing,checks,
    ...(p.intent==='publish'&&!omitted?{publication_source:text(p.publication_source,'本次发布授权依据')}:{}),
    omitted,passed:!omitted&&timing==='before'&&checks.every(v=>!v.missing.length),scope:q.scope,basis:q.basis};
}

export function qualityIssue(view,intent,motion,p){
  const q=view.quality;
  if(!q?.items.length)return;
  if(!intent)return '请声明 intent 核对当前动作适用的经验';
  if(!relevant(q.items,intent).length)return;
  if(p.head!==view.head)return '请先 resume 获取与本次目标和版本相同的 head';
  const cp=selected(q,intent);
  if(!cp?.passed||!cp.fresh||cp.action!==motion?.action||cp.deliverable!==motion?.deliverable||
     intent==='publish'&&cp.publication_source!==p.publication_source?.trim())
    return intents[intent]+'前请用 checkpoint 核对本次行动、交付项和适用经验';
}
export function requireQuality(view,intent,motion,p){
  const issue=qualityIssue(view,intent,motion,p);
  requireThat(!issue,issue);
}

// Bind the action when it happens, before appending it invalidates the
// checkpoint. Never use a later inspection as proof of an earlier action.
export function actionEvidence(view,motion,proofs){
  const q=view.quality;
  if(!q?.items.length)return {};
  const quality_actions=[];
  for(const [intent,proof] of Object.entries(proofs)){
    const c=selected(q,intent);
    if(!c?.fresh||!c.passed||c.timing!=='before'||c.omitted||
        motion&&(c.action!==motion.action||c.deliverable!==motion.deliverable))continue;
    quality_actions.push({intent,checkpoint:c.revision,proof:proof===true});
  }
  return quality_actions.length?{quality_actions}:{};
}

export const usableEvidence=s=>!!s&&!s.trimStart().startsWith('wbq1:');
// These exact placeholders describe a status only. This is a minimal
// completeness check, not verification of the supplied facts or identity.
export const outcomeEvidence=s=>usableEvidence(s)&&
  !/^(?:(?:已|全部|全都)?(?:测试|自测|实测|复测|验收|检查|复核|验证)?(?:已)?(?:通过|完成|成功|完毕|合格|正常|无误|没问题|无问题|符合预期)|同上|见上|略|无|待补|ok|pass(?:ed)?|done|n\/?a|todo|[.。…—-]+)[。.!！]*$/i.test(s.replace(/\s+/g,''));
export function deliveryEvidence(view,record){
  if(!view.quality?.items.length)return {};
  const plan=view.effective||record.plan;
  const deliver=!view.review?.stale&&plan.checks.length>0&&deliveryRows(record.events,plan).every(row=>
    plan.checks.every((_,i)=>usableEvidence(row.evidence[i])));
  return actionEvidence(view,null,{deliver});
}

// The peer may read these indexes but cannot see the private proposal,
// source text or exception evidence. Never pass on a caller-supplied marker.
export function evidenceFor(record,e,raw,port){
  const plain=raw.filter(usableEvidence);
  const {plan}=record;
  if(!plan.quality)return plain;
  const base=snapshot(record),rules=base.items;
  let data;
  if(e.kind==='begin'||e.recovered)plain.push('wbq1:'+JSON.stringify({type:'match',status:base.status,
    task_type:plan.task_type,profile:plan.profile,recovered:!!e.recovered,method:method(plan,port),items:rules.map(key)}));
  if(e.kind==='checkpoint'){
    const c=e.checkpoint;
    const occurrence=c.source?record.events.findIndex(x=>x.checkpoint?.origin===c.origin&&
      x.checkpoint.source===c.source)+1:record.events.length;
    data={type:'check',intent:c.intent,deliverable:plan.deliverables.indexOf(c.deliverable)+1,
      origin:c.origin,occurrence,timing:c.timing,omitted:c.omitted,items:c.checks.map(s=>{
        const r=rules.find(r=>r.change_id===s.change_id);
        const indexes=rows=>rows.map(v=>r.required.indexOf(v.item));
        return {...key(s),covered:indexes(s.covered),excluded:indexes(s.exceptions),
          passed:!c.omitted&&c.timing==='before'&&!s.missing.length};
      })};
  }
  if(endOf(e))data={type:'result',items:e.quality_result||[]};
  if(data)plain.push('wbq1:'+JSON.stringify(data));
  for(const {intent,checkpoint,proof} of e.quality_actions||[]){
    plain.push('wbq1:'+JSON.stringify({type:'action',intents:[intent],checks:[checkpoint],proof}));
  }
  return plain;
}

export function resultChecks(view){
  const q=view.quality;
  return q?.items.length?{quality_result:q.items.map(r=>({...key(r),checks:r.when.flatMap(intent=>{
    const c=selected(q,intent);
    return c?.valid&&c.passed&&(intent!=='deliver'||c.fresh)?[c.revision]:[];
  })}))}:{};
}
