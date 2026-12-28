// The coordinator records reported work. Names and evidence are supplied by
// the external client, never proof of identity, delegation or permission.
import {keys,requireThat,text,unique} from './record.mjs';
import {deliveryChangedAt,outcomeEvidence,usableEvidence} from './quality.mjs';

const name=actor=>actor.trim().toLowerCase();
export const roles={implement:'实现',test:'测试',accept:'验收'};
export const statuses={assigned:'已登记分工',dispatched:'已登记派发',done:'已交回',blocked:'受阻',returned:'需返工',withdrawn:'已撤回',retained:'确认沿用'};
const pending=s=>s==='assigned'||s==='dispatched'||s==='blocked';

export function mode(value='auto'){
  requireThat(['auto','solo'].includes(value),'分工方式请用 auto 或 solo');
  return value;
}

export function requiredRoles(value,agreement,choice){
  if(value===undefined||value===false)return {};
  requireThat(agreement&&choice==='auto','强制独立分工需要选择确认阶段 stage 和优先协作 auto');
  const required=value===true?Object.keys(roles):value;
  requireThat(Array.isArray(required)&&required.length>0&&required.length<=3&&
    required.every(role=>typeof role==='string'&&Object.hasOwn(roles,role)),
    'require_collaboration 请用真假值或所需角色列表 implement、test、accept');
  return {required_roles:unique([...required],'所需独立角色')};
}

// Freeze this policy on the run. A new plugin must not change an older
// agreement. Only a completed, earlier event can open a downstream role.
function sequence(plan,handoffs,updated,ownResult,testRevision,missing){
  const active=role=>handoffs.filter(h=>h.role===role&&h.status!=='withdrawn');
  const complete=rows=>rows.length>0&&rows.every(h=>h.status==='done'&&h.verification==='reported');
  const requested=plan.required_roles;
  const builds=active('implement'),tests=active('test');
  const supplied=!builds.length&&requested&&!requested.includes('implement')&&ownResult>0&&ownResult>=updated;
  const built=!missing.includes('implement')&&(complete(builds)||supplied);
  const tested=!missing.includes('test')&&(complete(tests)||(!tests.length&&requested?.includes('accept')&&!requested.includes('test')&&built));
  const test=built?null:'先交回可核对的实现成果，完成所有实现分工后再派发测试';
  const accept=test||(tested?null:'先取得当前成果的独立测试结果，再派发验收');
  const latest=builds.reduce((last,h)=>!last||last.revision<h.revision?h:last,null);
  return {blocked:{implement:null,test,accept},active:!!requested||handoffs.length>0,
    ...(built&&latest?.version?{version:latest.version}:{}),
    artifact_revision:built?updated:null,test_revision:tested&&tests.length?testRevision:null};
}

export function dispatchIssue(team,role){
  if(!team?.sequence)return;
  if(typeof role!=='string'||!Object.hasOwn(roles,role))return '分阶段派发请用 role 指明 implement、test 或 accept';
  return team.sequence.blocked[role];
}

export function requireReviewer(view,actor){
  const team=view.collaboration;
  if(!team?.sequence)return;
  if(!team.sequence.active&&view.route?.profile!=='development'){
    requireThat(view.current.evidence.some(usableEvidence),'先登记可核对的成果依据再请求独立复核');
    return;
  }
  const issue=dispatchIssue(team,'accept');
  requireThat(!issue,issue);
  requireThat(team.handoffs.some(h=>h.role==='accept'&&h.dispatch&&!h.recheck&&pending(h.status)&&
    (!actor||name(h.actor)===name(actor))),'请由已登记真实派发依据的独立验收者复核');
}

const pathsOf=paths=>paths?.length?JSON.stringify([...paths].sort()):'';

// Only a downstream report can repeat the last artifact's exact file set.
// A direct edit of those same files still needs implementation checks.
export function reusesArtifact(p,team){
  const role=p.handoffs?.[0]?.role??(p.intent==='dispatch'?p.role:undefined);
  return ['test','accept'].includes(role)&&!['implement','write'].includes(p.intent)&&
    !!team?.sequence?.artifact_revision&&(!p.changes?.length||pathsOf(p.changes)===pathsOf(team.sequence.paths));
}

export function checkedVersion(raw,team){
  if(raw===undefined)return;
  const version=text(raw,'本次核对的实现版本 version',240);
  requireThat(version===team?.sequence?.version,'请核对最新实现交回的 version，测试与验收必须对应同一版本');
  return version;
}

export function collaboration(record){
  if(!record.plan.collaboration)return;
  const {events}=record;
  const start=events.findLastIndex(e=>e.transfer);
  const route=events[start]?.transfer.route||record.plan.route;
  const plan=route?.source==='correction'&&route.profile==='development'&&record.plan.required_roles?
    {...record.plan,required_roles:Object.keys(roles)}:record.plan;
  const choice=route?.collaboration||plan.collaboration;
  const latest=new Map();
  let changed=0,material=0,updated=0,tested=0,ownChange=0,ownResult=0,lastPaths=[];
  const staged=choice==='auto'&&plan.staged_handoffs;
  // A positive result from another participant before a rejection does
  // not resolve it, even if the original participant later withdraws.
  const required=new Map((plan.required_roles||[]).map(role=>[role,0]));
  for(const [i,e] of events.entries()){
    if(i<=start)continue;
    if(e.correction&&e.correction_scope!=='detail'||e.kind==='ruling'&&e.choice==='adopt'){
      changed=i+1;
      ownResult=0;
      lastPaths=[];
      if(plan.task_stamp)material=changed;
    }
    // A handoff-only report can repeat the current paths. A new set of
    // changes, a fresh implementation result, or an explicit work update
    // with changed files calls for a check of prior tests and acceptance.
    if((plan.agreement||staged)&&e.kind==='progress'){
      const paths=pathsOf(e.changes);
      if(staged&&!e.handoffs?.length&&(paths||e.intent==='implement')){
        ownChange=updated=i+1;
        if(e.intent==='implement'&&e.evidence?.some(usableEvidence))ownResult=updated;
      }
      if(paths&&(!e.handoffs?.length||paths!==pathsOf(lastPaths))||
        e.handoffs?.some(h=>h.role==='implement'&&h.status==='done'))updated=i+1;
      if(paths)lastPaths=e.changes;
    }
    for(const h of e.handoffs||[]){
      const key=name(h.actor);
      if(staged&&h.status==='returned')required.set(h.role,i+1);
      if(staged&&h.role==='test'&&['assigned','done','returned'].includes(h.status))tested=i+1;
      if(h.status==='retained'){
        const prior=latest.get(key);
        if(prior)prior.retained={revision:i+1,reason:h.evidence};
      }else latest.set(key,{...h,revision:i+1,at:e.at});
    }
    // An independent acceptance review is already a signed response. Keep
    // that event as the only source so another progress write isn't needed.
    if(['pass','return'].includes(e.kind)){
      const prior=latest.get(name(e.actor));
      if(prior?.role==='accept'&&prior.status!=='withdrawn'){
        if(staged&&e.kind==='return')required.set('accept',i+1);
        latest.set(name(e.actor),{role:prior.role,actor:prior.actor,scope:prior.scope,dispatch:prior.dispatch,
          ...((e.version||prior.version)?{version:e.version||prior.version}:{}),
          status:e.kind==='pass'?'done':'returned',evidence:e.findings,revision:i+1,at:e.at});
      }
    }
  }
  const handoffs=[...latest.values()];
  const claim=deliveryChangedAt(events);
  for(const h of handoffs){
    const upstream=h.role==='accept'?Math.max(updated,tested):h.role==='test'?updated:ownChange;
    const invalidated=h.role!=='implement'&&h.status==='done'?Math.max(changed,upstream,h.role==='accept'?claim:0):
      staged?Math.max(changed,upstream):changed;
    if(staged&&h.status!=='withdrawn'&&h.revision<Math.max(upstream,material))h.obsolete=true;
    if(h.status!=='withdrawn'&&(h.retained?.revision??h.revision)<invalidated)h.recheck=true;
    h.verification=h.dispatch&&h.evidence&&['done','returned'].includes(h.status)&&!h.recheck?'reported':'unverified';
  }
  const required_roles=[...required.keys()];
  const missing_roles=required_roles.filter(role=>!handoffs.some(h=>h.role===role&&h.status==='done'&&
    h.verification==='reported'&&h.revision>required.get(role)));
  return {mode:choice,coordinator:events[0].actor,handoffs,required_roles,missing_roles,
    ...(staged?{sequence:{...sequence(plan,handoffs,updated,ownResult,tested,missing_roles),paths:lastPaths}}:{}),
    guidance:choice==='solo'?'按单人工作方式自查，如实说明缺少的独立验证。':
      route?.steps.length&&route.profile!=='development'&&!plan.required_roles?'按当前流程整理材料与意见，独立复核按需请求，不要求开发三方分工。':
      staged?'主会话统筹。按实现、实测、验收分阶段派发，先用 check 指明 role。验收者按原需求和实际证据用 submit_review 独立交回。':
      '主会话协调完整目标、阶段与交付。可拆且获准时，由不同参与者设计实现、组织测试和独立验收。验收逐项对应实际证据与缺口，已有充分依据的部分不重复设计或复跑。'};
}

export function handoffUpdates(p,record,team){
  if(p.handoffs===undefined)return {};
  requireThat(team?.mode==='auto','仅支持分工的新执行可登记独立参与者。单人工作请用进展记录自查。');
  requireThat(Array.isArray(p.handoffs)&&p.handoffs.length>0&&p.handoffs.length<=12,'一次登记 1 到 12 条分工或回传');
  const staged=team.sequence;
  if(staged){
    const role=p.handoffs[0]?.role;
    requireThat(role&&p.handoffs.every(h=>h?.role===role),'一次只登记一个阶段的分工或回传，不可跨阶段派发');
    if(role!=='implement'&&p.handoffs.some(h=>h.status!=='withdrawn')){
      const issue=dispatchIssue(team,role);
      requireThat(!issue,issue);
      requireThat(reusesArtifact(p,team),
        '成果有新改动，请先单独登记后重新核对派发');
    }
  }
  const participants=new Map(team.handoffs.map(h=>[name(h.actor),h]));
  const recorder=name(text(p.actor,'协调者署名',80));
  requireThat(!participants.has(recorder),'请由协调者汇总分工，参与者通过原渠道交回证据');
  const seen=new Set();
  const handoffs=p.handoffs.map(raw=>{
    keys(raw,['actor','role','scope','status','evidence','dispatch',...(staged?['artifact','procedure','version']:[])]);
    const actor=text(raw.actor,'参与者署名',80),key=name(actor);
    const {role,status}=raw;
    requireThat(typeof role==='string'&&Object.hasOwn(roles,role),'角色请用 implement、test 或 accept');
    requireThat(typeof status==='string'&&Object.hasOwn(statuses,status),'请核对分工状态');
    requireThat(!seen.has(key),'同一参与者一次只登记一项职责或结果');
    seen.add(key);
    requireThat(key!==recorder&&!record.events.some(e=>name(e.actor)===key&&
      (role!=='accept'||!['pass','return'].includes(e.kind))),'独立参与者不能与协调者、执行记录人或冲突角色同名');
    const prior=participants.get(key);
    requireThat(!prior||role===prior.role,'实现、测试与验收应由不同参与者独立承担');
    const version=role==='implement'?raw.version===undefined?undefined:text(raw.version,'实现版本 version',240):
      checkedVersion(raw.version,team)??(status==='assigned'?undefined:prior?.version);
    const stamp=version?{version}:{};
    if(staged){
      requireThat(role!=='implement'||!version||status==='done'&&outcomeEvidence(version)&&
        !/^(?:最新版?|当前|同上|本次|latest|head)$/i.test(version),'仅实现交回时登记固定版本 version');
      requireThat(raw.artifact===undefined||role==='implement'&&status==='done','只在实现交回时登记成果');
      requireThat(raw.procedure===undefined||role==='test'&&['done','returned'].includes(status),'只在实测交回时登记操作');
      requireThat(role!=='accept'||status!=='done','请由验收者用 submit_review 独立签回，不可代签');
      requireThat(status!=='retained'||!prior?.obsolete,'上游成果或实测已变化，请重新派发，不能沿用旧回传');
    }
    if(status==='retained'){
      requireThat(prior?.recheck&&raw.scope===undefined&&raw.dispatch===undefined,'仅可沿用待核对的原职责与回传');
      return {actor:prior.actor,role,status,evidence:text(raw.evidence,'不受本次变化影响的依据',800)};
    }
    if(status==='assigned'){
      requireThat(!prior||!pending(prior.status)||prior.recheck,'已有未结束的分工，请先回传结果或撤回');
      requireThat(raw.evidence===undefined,'分工时请只写职责，取得真实结果后再提供回传依据');
      return {actor,role,status,...stamp,scope:text(raw.scope,'职责范围和交回要求',500),
        ...(raw.dispatch!==undefined?{dispatch:text(raw.dispatch,'真实派发依据',800)}:{})};
    }
    requireThat(prior&&(pending(prior.status)||status==='withdrawn'&&(prior.recheck||prior.status==='returned')),
      '请按原分工回传。已结束的职责需先重新分派，再登记新结果');
    requireThat(!prior.recheck||status==='withdrawn','原约定已调整，请说明沿用依据或重新分工、撤回');
    requireThat(raw.scope===undefined||raw.scope===prior.scope,'回传不可自行改变职责范围');
    requireThat(!prior.dispatch||raw.dispatch===undefined||prior.dispatch===raw.dispatch,'派发依据发生变化，请核对原分工');
    const dispatch=raw.dispatch===undefined?prior.dispatch:text(raw.dispatch,'真实派发依据',800);
    const entry={actor:prior.actor,role,status,...stamp,scope:prior.scope,...(dispatch?{dispatch}:{})};
    if(status==='dispatched'){
      requireThat(prior.status==='assigned'&&!prior.dispatch&&dispatch&&raw.evidence===undefined,
        '请为已登记但尚未派发的职责单独补充真实派发依据');
      return entry;
    }
    if((record.plan.agreement||staged)&&['done','returned'].includes(status))
      requireThat(dispatch,'派发尚未核实，请提供真实派发依据再登记回传');
    const evidence=text(raw.evidence,'回传依据或撤回原因',800);
    if(staged&&['done','returned'].includes(status)){
      const valid=record.plan.route?.steps.length||record.events.some(e=>e.transfer)?outcomeEvidence:usableEvidence;
      requireThat(valid(evidence),'请提供可回查的实际结果');
      if(role==='implement'&&status==='done')entry.artifact=text(raw.artifact,'实现成果位置及版本',500);
      if(role==='test')entry.procedure=text(raw.procedure,'实测环境和操作',500);
      if(entry.artifact||entry.procedure)requireThat(valid(entry.artifact||entry.procedure),'请具体说明版本位置或实测环境和操作');
    }
    return {...entry,evidence};
  });
  if(record.plan.agreement||staged){
    const dispatched=new Map();
    for(const h of [...record.events.flatMap(e=>e.handoffs||[]),...handoffs]){
      if(!h.dispatch)continue;
      const id=name(h.dispatch);
      requireThat(!dispatched.has(id)||dispatched.get(id)===name(h.actor),
        '独立参与者不能共用同一派发依据，同一批次请附可核对的个人分支或回执');
      dispatched.set(id,name(h.actor));
    }
  }
  return {handoffs};
}

export function collaborationNotices(team){
  const notices=[];
  for(const h of team?.handoffs||[]){
    if(h.status==='withdrawn')continue;
    const issue=h.recheck?'原约定已调整，请核对职责与依据':
      ['assigned','dispatched'].includes(h.status)?(h.dispatch?'等待回传，结果未核实':'派发未核实，等待回传'):
        h.status==='blocked'?'受阻':h.status==='returned'?'需定向返工':'';
    if(issue)notices.push(roles[h.role]+' · '+h.actor+' · '+issue);
  }
  return notices;
}
