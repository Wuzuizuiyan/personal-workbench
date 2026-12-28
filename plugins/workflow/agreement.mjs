// The client supplies the user's actual words or a reference. A matching
// revision protects the sequence, not the authenticity of those statements.
import {digest,keys,requireThat,text,strings,unique} from './record.mjs';
import {executionLimit} from './decision-followup.mjs';
import {dispatchIssue,roles,reusesArtifact} from './collaboration.mjs';
import {intents,outcomeEvidence} from './quality.mjs';

// Bind only the two fields that describe the job. Scheduling, status,
// timestamps and a fresh concurrency token are not scope decisions.
export async function taskStamp(todo){
  const clean=s=>(s||'').trim().replace(/\r\n?/g,'\n');
  return {title:await digest(clean(todo.title)),note:await digest(clean(todo.note))};
}

export async function scopeGuard(todo,record){
  if(!record.plan.task_stamp)return;
  const prior=record.events.findLast(e=>e.task_stamp)?.task_stamp||record.plan.task_stamp;
  const now=await taskStamp(todo);
  const changed=['title','note'].filter(k=>prior[k]!==now[k]);
  if(!changed.length)return;
  const fields=changed.map(k=>k==='title'?'标题':'备注').join('和');
  return {changed,message:'待办'+fields+'已变化。请对照原目标，单独用 progress.correction 登记差异，再核对范围和验收依据。刷新不能代替确认。'};
}

// Read only explicit, bounded requests for full numbered coverage.
// This never grants permission, nor does it infer requirements from a file.
const sectionToken=/第?((?<!\d)\d+|[一二三四五六七八九十])(?:[节章项]?[至到–—~～-]第?(\d+|[一二三四五六七八九十]))?[节章项]/g;
const joined=/^(?:、|和|及|与|以及)+$/;
const excludedBefore=/(?:无需|不用|不必|不要|不再|不需要|不能|不可|不允许|不|别|没|禁止|拒绝|反对|排除|跳过|除外)[^、]{0,14}$/;
const excludedAfter=/^(?:(?:无需|不用|不必|不要求|不需要)(?:覆盖|核对|检查|交付)?|不覆盖|除外|不在范围|跳过|排除)/;

// A predicate on either side governs the whole coordinated list. Any
// intervening predicate starts a new group, even within the same sentence.
function* includedSections(value){
  const tokens=[...value.matchAll(sectionToken)];
  let end=0;
  for(let i=0;i<tokens.length;){
    const start=i;
    const prefix=value.slice(end,tokens[i].index);
    do {
      const token=tokens[i++];
      end=token.index+token[0].length;
    }while(i<tokens.length&&joined.test(value.slice(end,tokens[i].index)));
    // Consume a trailing predicate once. A verb immediately introducing
    // another number (e.g. 跳过第3节) belongs to that next group instead.
    const gap=value.slice(end,tokens[i]?.index);
    const suffix=gap.match(excludedAfter);
    if(suffix&&(i===tokens.length||suffix[0].length<gap.length)){
      end+=suffix[0].length;
      continue;
    }
    if(excludedBefore.test(prefix))continue;
    yield* tokens.slice(start,i);
  }
}

export function sectionRange(...inputs){
  const required=new Set();
  const number=s=>Number(s)||'一二三四五六七八九十'.indexOf(s)+1;
  for(const input of inputs){
    // Keep commas joining numbered items inside the same phrase.
    const line=(input||'').replace(/[\r\n]+/g,'。').replace(/\s+/g,'')
      .replace(/([节章项])[，,](?=第?[\d一二三四五六七八九十])/g,'$1、');
    for(const value of line.split(/[，,。；;！？]|但(?:是)?/)){
      const rest=value.replace(sectionToken,'');
      const explicit=value.startsWith('第')&&(!rest||joined.test(rest));
      if(!explicit&&!/逐节|逐项|每一?节|全文|完整|覆盖|全量|全部|追加|增加|新增|加上|补充|缩[减小][至到]|改为|替换为|[只仅](?:保留|交付|核对|检查|需|要|做|第)|核对第|检查第|交付第|需要第|[节章项]需(?:要)?(?:核对|检查|交付)/.test(value))continue;
      for(const match of includedSections(value)){
        if(!match[2]&&!match[0].startsWith('第')&&match[0].endsWith('项'))continue;
        const first=number(match[1]),last=number(match[2]??match[1]);
        requireThat(Number.isSafeInteger(first)&&Number.isSafeInteger(last),'章节或项目编号超出安全整数范围');
        if(first>0)for(let i=first;i<=last;i++){
          required.add(i);
          checkSectionLimit(required);
        }
      }
    }
  }
  return packSections(required);
}

function checkSectionLimit(required){
  requireThat(required.size<=64,'本次逐项核对超过 64 项，请按可核对的范围拆分工作');
}

function packSections(required){
  if(!required.size)return;
  checkSectionLimit(required);
  const numbers=[...required].sort((a,b)=>a-b);
  const first=numbers[0],last=numbers.at(-1);
  return numbers.length===last-first+1?{first,last}:{first,last,numbers};
}

const numbersOf=range=>range.numbers||Array.from({length:range.last-range.first+1},(_,i)=>range.first+i);
const unionOf=(...ranges)=>packSections(new Set(ranges.filter(Boolean).flatMap(numbersOf)));

// A fresh request can narrow a previous obligation, but descriptive text,
// an inherited restatement and an edited todo cannot revoke it by themselves.
function replacement(value){
  const s=(value||'').replace(/[\r\n]+/g,'。').replace(/\s+/g,'');
  if(/原范围保留|保留原|新增|增加|追加|加上|同时覆盖|一并覆盖/.test(s))return;
  const change=/(?:缩[减小][至到]|改为|替换为|仅|只)(?:保留|交付|完整覆盖|覆盖|核对|检查|做|需|要)?$/;
  for(const token of s.matchAll(sectionToken)){
    const prefix=s.slice(0,token.index);
    const match=prefix.match(change);
    if(!match)continue;
    if(/(?:无需|不|别|没|禁止|拒绝|反对|原先|原本|此前|过去|之前)[^，。；！？]{0,8}$/.test(prefix.slice(0,match.index)))return;
    // Only discard the superseded text before the new scope.
    return sectionRange('覆盖'+s.slice(token.index));
  }
}

export function revisedSections(previous,events,fields,canReplace=true){
  // Consume only deltas recorded since the most recent confirmation. The
  // unmodified title/note may still contain a superseded, wider request.
  let active=previous;
  const start=events.findLastIndex(e=>e.gate?.type==='confirm');
  for(const e of events.slice(start+1)){
    if(!e.task_stamp)continue;
    active=replacement(e.correction)??unionOf(active,e.sections);
  }
  const replacements=fields.map(s=>canReplace?replacement(s):undefined);
  return unionOf(replacements.some(Boolean)?undefined:active,
    ...fields.map((s,i)=>replacements[i]??sectionRange(s)));
}

export function coverageProof(input,range){
  requireThat(range,'当前没有已登记的逐项范围');
  const expected=numbersOf(range);
  requireThat(Array.isArray(input)&&input.length===expected.length,
    '请按编号顺序给出第 '+expected.join('、')+' 项的逐项依据，不能只给样例或通过状态');
  const entries=input.map((row,i)=>{
    requireThat(row?.section===expected[i],'逐项依据须按来源编号 section 逐一对应，不能缺号或重排');
    keys(row,['section','source','requirement','evidence','gap']);
    const source=text(row.source,'逐项依据的来源位置',240);
    const requirement=text(row.requirement,'本项原文要求',360);
    const evidence=text(row.evidence,'本项实物位置与结果',360);
    requireThat([source,requirement,evidence].every(outcomeEvidence)&&requirement!==evidence,
      '逐项依据须保留原文要求和独立的实际证据');
    return {section:row.section,source,requirement,evidence,
      ...(row.gap===undefined?{}:{gap:text(row.gap,'未满足的要求',240)})};
  });
  unique(entries.map(row=>row.source),'来源位置');
  unique(entries.map(row=>row.evidence),'逐项依据');
  return entries;
}

export const agreementFields=['stage','plan_required','restatement','confirmation','plan','plan_approval'];
export const stages={
  align:'仅对齐需求',confirm:'复述待确认',confirmed:'需求已确认，等待下一步授权',
  plan:'仅制定计划',review:'计划待审',approved:'计划已通过，等待实施授权',implement:'已获实施授权',
};
export const agreementGuide={
  when:'较大、跨模块、易误解或用户要求先对齐时，必须用 stage=align。用户要求先看计划时同时传 plan_required=true。',
  stages,progress:'用 progress.gate 依次登记 restate、confirm、submit_plan、approve_plan。推进需有用户依据及明确的 allow。已确认部分不重复询问。',
  check:'提问、探索、改动、派发或交付前用 check 提交 head、intent、action、deliverable。allowed 只核对已登记事实，外部权限仍由客户端核实。',
  collaboration:'明确要求独立分工时用 auto 和 require_collaboration=true 或所需角色列表。派发前用 check 传 role。先实现交回，再实测，最后派验收者独立签回。',
};
const waiting=['confirm','confirmed','review','approved'];
export const awaitsUser=a=>waiting.includes(a?.stage);
const statementKeys={why:'为什么做',users:'谁会怎样用',outcome:'怎样算达成',scope:'本轮允许的范围'};
function statement(value,previous){
  requireThat(value,'请填写复述内容 restatement');
  keys(value,Object.keys(statementKeys));
  requireThat(Object.keys(value).length,'请复述本次理解或修正有变化的部分');
  return Object.fromEntries(Object.entries(statementKeys).map(([key,label])=>
    [key,text(value[key]===undefined?previous?.[key]:value[key],label,1000)]));
}

export function initialAgreement(p,supported){
  if(!agreementFields.some(key=>p[key]!==undefined))return null;
  requireThat(supported,'阶段确认需要支持独立执行记录的工作台，旧备注请按原约定接续');
  const {stage,plan_required=false}=p;
  requireThat(['align','plan','implement'].includes(stage),'请明确开工阶段 stage 为 align、plan 或 implement');
  requireThat(typeof plan_required==='boolean','plan_required 必须为真假值');
  const agreement={stage,plan_required:stage==='plan'||plan_required};
  if(stage==='align'){
    requireThat(p.restatement===undefined&&p.confirmation===undefined,'仅对齐时请先复述，再单独登记确认依据');
  }else{
    agreement.restatement=statement(p.restatement);
    agreement.confirmation=text(p.confirmation,'已确认需求和授权的依据');
    agreement.authorization_source=agreement.confirmation;
  }
  if(stage==='implement'&&plan_required){
    agreement.plan=text(p.plan,'已通过的计划或原文位置');
    agreement.plan_approval=text(p.plan_approval,'计划通过且允许实施的依据');
    agreement.authorization_source=agreement.plan_approval;
  }else requireThat(p.plan===undefined&&p.plan_approval===undefined,'已有计划审批依据时请核对阶段与 plan_required');
  return agreement;
}

// A material correction keeps the last confirmed wording for comparison.
// Do not reuse its approval for the revised scope. The full sequence remains
// available in the immutable event history, including any superseded plan.
function reopen(a){
  const previous=a.confirmation?{restatement:a.restatement,confirmation:a.confirmation,
    plan:a.plan,plan_approval:a.plan_approval}:a.previous;
  return {stage:'align',plan_required:a.plan_required,restatement:a.restatement,previous};
}
function advance(a,g){
  const {type,source,allow}=g;
  if(type==='restate')return {...a,restatement:g.restatement,stage:'confirm'};
  if(type==='submit_plan')return {...a,stage:'review',plan:g.plan};
  const approved=type==='approve_plan';
  const stage=allow==='none'?(approved?'approved':'confirmed'):allow;
  return {...a,stage,plan_required:a.plan_required||stage==='plan',
    ...(type==='confirm'?{confirmation:source}:approved?{plan_approval:source}:{}),
    ...(allow!=='none'?{authorization_source:source}:{})};
}
export function agreementOf(record){
  let a=record.plan.agreement;
  if(!a&&!record.plan.task_stamp)return null;
  for(const e of record.events){
    if(e.gate&&a)a=advance(a,e.gate);
    if(e.correction&&e.correction_scope!=='detail'){
      a=reopen(a||{plan_required:false});
      if(record.plan.task_stamp)a.revised=true;
    }
    if(a&&e.kind==='ruling'&&e.choice==='adopt'&&record.events.some(other=>
      other.change?.decision_id===e.decision_id&&other.change.field!=='priority'))a=reopen(a);
  }
  return a?{...a,label:stages[a.stage]}:null;
}

function transition(g,a,plan){
  const {stage}=a;
  keys(g,['type','why','users','outcome','scope','goal','deliverables','clear_coverage','plan','source','allow']);
  const {type}=g;
  if(type==='restate'){
    requireThat(stage==='align','仅对齐阶段可复述。收到实质纠正时先登记 correction');
    const {type:_,goal,deliverables,clear_coverage,...fields}=g;
    const updated={type,restatement:statement(fields,a.restatement)};
    if(clear_coverage!==undefined){
      requireThat(a.revised&&plan.sections&&fields.scope&&fields.outcome,'清除原逐项范围须先登记纠正，复述新范围及验收条件');
      updated.clear_coverage=text(clear_coverage,'本人取消原逐项要求的依据',800);
      requireThat(outcomeEvidence(updated.clear_coverage),'请说明取消逐项覆盖的实际依据');
    }
    if(!a.revised){
      requireThat(goal===undefined&&deliverables===undefined,'重新约定目标或交付项前须先登记实质纠正');
      return updated;
    }
    requireThat(fields.scope!==undefined||fields.outcome!==undefined||goal!==undefined||deliverables!==undefined,
      '纠正后请明确受影响的目标、范围、验收条件或交付项');
    if(goal!==undefined)updated.goal=text(goal,'修订后的目标',500);
    if(deliverables!==undefined||plan.deliverables.length>1){
      updated.deliverables=unique(strings(deliverables,'重新核对的交付项',32,1200),'交付项');
      requireThat(updated.deliverables.length,'多项交付在目标纠正后需明确受影响及保留的全部 deliverables');
    }
    return updated;
  }
  if(type==='submit_plan'){
    keys(g,['type','plan']);
    requireThat(stage==='plan','尚未获准制定计划，或计划已提交');
    return {type,plan:text(g.plan,'提交的计划或原文位置')};
  }
  keys(g,['type','source','allow']);
  const {allow='none'}=g;
  requireThat(type==='confirm'&&stage==='confirm'||type==='approve_plan'&&stage==='review'||
    type==='authorize'&&['confirmed','approved'].includes(stage),'该确认或授权与当前阶段不符，请先 resume 核对复述与计划');
  requireThat(['none','plan','implement'].includes(allow)&&!(type==='authorize'&&allow==='none'),'请核对允许推进的阶段 allow');
  requireThat(allow!=='plan'||stage==='confirm'||stage==='confirmed','计划已经通过，请单独核对实施授权');
  requireThat(allow!=='implement'||!a.plan_required||stage==='approved'||stage==='review','用户要求先审计划，通过并明确授权后才能实施');
  return {type,source:text(g.source,'用户确认或授权的实际依据'),allow};
}

function implementationIssue(p,view){
  if(!view.plan.task_stamp||view.route?.profile!=='development'||view.collaboration?.mode!=='auto')return;
  if(p.switch_profile!==undefined||!['implement','write'].includes(p.intent)&&
    (!p.changes?.length||reusesArtifact(p,view.collaboration)))return;
  const active=view.collaboration.handoffs.some(h=>h.role==='implement'&&h.dispatch&&!h.obsolete&&!h.recheck&&
    ['assigned','dispatched'].includes(h.status));
  if(!active)return '请先独立派发实现并登记派发依据，协调者不能直接实施或修改成果';
}

export function progressRules(p,view,motion,violations){
  const a=view.agreement;
  if(view.scope_guard)requireThat(p.correction&&p.correction_scope!=='detail',view.scope_guard.message);
  requireThat(!violations.length,'改动超出已确认的路径范围，请先停止越界分支');
  if(!a||a.stage==='implement'){
    const issue=implementationIssue(p,view);
    if(issue)throw Error(issue);
  }
  if(view.plan.task_stamp&&p.correction!==undefined){
    requireThat(!p.gate&&!p.handoffs&&!p.changes?.length&&!p.evidence?.length&&!p.todo_ids?.length&&
      !p.detach&&p.paused===undefined&&!p.step&&!p.intent&&!p.coverage,'用户纠正须单独登记，不能夹带实施或提交成果');
    requireThat(outcomeEvidence(text(p.correction,'用户纠正')),'请明确用户纠正的内容或可核对的来源');
    if(!a){
      requireThat(p.correction_scope===undefined||['material','detail'].includes(p.correction_scope),'请核对纠正范围');
      return {correction_scope:p.correction_scope??'material'};
    }
  }
  if(view.discussion_only||p.resume_authorization!==undefined){
    requireThat(view.discussion_only&&p.paused===false&&p.correction===undefined&&p.gate===undefined&&
      !p.handoffs&&!p.changes?.length&&!p.todo_ids?.length&&!p.evidence?.length&&!p.detach,
      '原工作停在讨论。重新授权后请单独传 paused=false 和 resume_authorization');
    return {resume_authorization:text(p.resume_authorization,'用户重新授权的原话或位置',800)};
  }
  const blocked=executionLimit(view,motion.deliverable);
  if(blocked&&!p.paused&&!p.correction)requireThat(false,blocked);
  const paused=view.current.state==='已暂停';
  const resume=paused&&p.paused===false;
  if(paused)requireThat(p.gate===undefined&&
    (resume?p.correction===undefined:p.correction!==undefined||p.paused),
    '当前工作已暂停，请核对后单独传 paused=false 恢复');
  if(p.gate!==undefined||p.correction!==undefined||p.paused||resume){
    requireThat(!p.handoffs&&!p.changes?.length&&!p.todo_ids?.length&&!p.evidence?.length&&!p.detach,
      '确认、纠正或暂停时请单独登记，不可同时分工、回传、关联实施任务或提交改动');
    requireThat(p.deliverable===undefined||!motion.warning,motion.warning);
    requireThat(a||p.gate===undefined,'本次未登记确认阶段，按开工时的原约定接续');
    if(p.gate!==undefined){
      requireThat(p.correction===undefined&&p.correction_scope===undefined&&!p.paused,'阶段确认与用户纠正、暂停须分开登记');
      return {gate:transition(p.gate,a,view.effective)};
    }
    if(p.correction!==undefined){
      const scope=p.correction_scope===undefined?'material':p.correction_scope;
      requireThat(['material','detail'].includes(scope),'纠正范围请用 material 或 detail');
      return {correction_scope:scope};
    }
  }
  requireThat(p.correction_scope===undefined,'请先填写用户纠正');
  if(!a||p.paused||resume)return {};
  requireThat(a.stage==='implement',a.label+'，暂不能登记实施、派发或交付，请先核对授权阶段');
  requireThat(!motion.warning,motion.warning);
  return {};
}

export function deliveryIssues(a,team,current,reviewPending,violations=[]){
  const issues=[];
  if(violations.length)issues.push('改动路径越界 · '+violations.join('、'));
  if(a&&a.stage!=='implement')issues.push(a.label+'，尚未获准实施或交付');
  if(current.state==='已暂停')issues.push('当前工作已暂停，请核对后恢复');
  if(reviewPending)issues.push('已发起的复核尚未通过或依据已失效，请先取得针对当前成果的复核');
  if(team?.missing_roles?.length)issues.push('独立分工缺少有效回传 · '+team.missing_roles.map(role=>roles[role]).join('、'));
  const pending=team?.handoffs.some(h=>h.status!=='withdrawn'&&
    (h.recheck||h.status!=='done'||h.verification!=='reported'));
  if(pending)issues.push('分工尚未核实，请核对派发、回传和返工，必要时说明原因并撤回');
  return issues;
}

// This preflight is read-only. It cannot observe client conversations,
// verify who granted access or infer intent from arbitrary natural language.
export function preflight(p,view,motion,violations){
  const a=view.agreement;
  const reasons=[];
  const {intent}=p;
  if(view.scope_guard&&intent!=='question')reasons.push(view.scope_guard.message);
  const implementation=implementationIssue(p,view);
  if(implementation)reasons.push(implementation);
  for(const key of ['can_continue','requested','on_topic']){
    requireThat(p[key]===undefined||typeof p[key]==='boolean',key+' 必须为真假值');
  }
  if(a&&p.head===undefined)reasons.push('请先 resume 获取最新 head，核对当前授权和纠正');
  else if(p.head!==undefined&&p.head!==view.head)reasons.push('已有纠正或其他变化，请先 resume 获取最新 head');
  if(violations.length)reasons.push('改动路径越界，请停下该分支');
  if(motion?.warning)reasons.push(motion.warning);
  if(p.on_topic===false)reasons.push('行动偏离当前目标，请回到原交付项');
  if(intent!==undefined){
    requireThat(typeof intent==='string'&&Object.hasOwn(intents,intent),'请核对行动类型 intent');
    if(!p.action||!motion?.deliverable)reasons.push('请说明行动及其直接对应的交付项');
    if(!view.current||view.task_status!=='doing'||['已中止','尝试失败','已交付','待收口'].includes(view.current.state))
      reasons.push('本次执行未在进行中，请先核对原任务');
    if(intent==='question'&&p.can_continue!==false)reasons.push('能继续完成时不要追问，仅询问影响当前工作的必要问题');
    if(intent==='explore'&&p.requested!==true)reasons.push('用户未明确要求发散，请停止无关探索');
    if(intent==='dispatch'&&view.collaboration?.mode!=='auto')reasons.push('本次未选择协作分工');
    if(intent==='dispatch'){
      const issue=dispatchIssue(view.collaboration,p.role??p.handoffs?.[0]?.role);
      if(issue)reasons.push(issue);
    }
    if(['question','explore','restate'].includes(intent)&&p.changes?.length)reasons.push('讨论或复述不能同时提交改动');
    if(intent==='publish'&&!(typeof p.publication_source==='string'&&p.publication_source.trim()))
      reasons.push('请提供用户本次明确允许发布的依据 publication_source，既往经验不授予发布权限');
    if(intent==='publish'&&view.review&&(view.review.stale||view.review.response?.kind!=='pass'))
      reasons.push('本次成果的独立复核尚未通过或已失效，暂不能发布');
    if(intent==='publish'&&view.plan.task_stamp){
      reasons.push(...(view.proof_issues||[]));
      if(view.route?.next)reasons.push('当前流程尚未完成'+view.route.next.name+'，不能发布');
      if(view.route?.steps.length&&view.effective.checks.some((_,i)=>!outcomeEvidence(view.current.evidence[i])))
        reasons.push('请先按当前流程的交付问题补齐发布依据');
    }
    if(['implement','dispatch','write','publish'].includes(intent)){
      const limit=executionLimit(view,motion?.deliverable);
      if(limit)reasons.push(limit);
    }
    if(intent==='deliver')reasons.push(...view.delivery_issues);
    else if(view.current.state==='已暂停'&&intent!=='question')
      reasons.push('当前工作已暂停，请核对后恢复');
  }
  if(a){
    const permitted={reconcile:['question'],discussion:['question'],align:['question','explore','restate'],plan:['question','explore','plan'],
      implement:['question','explore','write','implement','dispatch','publish','deliver']};
    if(!intent)reasons.push('请声明 intent 再检查本步是否获准');
    else if(!permitted[a.stage]?.includes(intent))reasons.push(a.label+'，当前阶段未授权这一步');
  }
  return {allowed:!reasons.length,reasons,stage_checked:!!a,agreement:a};
}
