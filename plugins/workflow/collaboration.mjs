// The coordinator records reported work. Names and evidence are supplied by
// the external client, never proof of identity, delegation or permission.
import {keys,requireThat,text} from './record.mjs';

const name=actor=>actor.trim().toLowerCase();
export const roles={implement:'实现',test:'测试',accept:'验收'};
export const statuses={assigned:'已分工',done:'已交回',blocked:'受阻',returned:'需返工',withdrawn:'已撤回',retained:'确认沿用'};
const pending=s=>s==='assigned'||s==='blocked';

export function mode(value='auto'){
  requireThat(['auto','solo'].includes(value),'分工方式请用 auto 或 solo');
  return value;
}

export function collaboration(record){
  if(!record.plan.collaboration)return;
  const {events,plan}=record;
  const latest=new Map();
  let changed=0;
  for(const [i,e] of events.entries()){
    if(e.correction||e.kind==='ruling'&&e.choice==='adopt')changed=i+1;
    for(const h of e.handoffs||[]){
      const key=name(h.actor);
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
        latest.set(name(e.actor),{role:prior.role,actor:prior.actor,scope:prior.scope,
          status:e.kind==='pass'?'done':'returned',evidence:e.findings,revision:i+1,at:e.at});
      }
    }
  }
  const handoffs=[...latest.values()];
  for(const h of handoffs)if(h.status!=='withdrawn'&&(h.retained?.revision??h.revision)<changed)h.recheck=true;
  return {mode:plan.collaboration,coordinator:events[0].actor,handoffs,
    guidance:plan.collaboration==='solo'?'按单人工作方式自查，如实说明缺少的独立验证。':
      '协调者核对总目标、阶段和交付。可拆且获准时优先分派独立实现、测试和验收，按回传依据推进，只重做受影响部分。'};
}

export function handoffUpdates(p,record,team){
  if(p.handoffs===undefined)return {};
  requireThat(team?.mode==='auto','仅支持分工的新执行可登记独立参与者。单人工作请用进展记录自查。');
  requireThat(Array.isArray(p.handoffs)&&p.handoffs.length>0&&p.handoffs.length<=12,'一次登记 1 到 12 条分工或回传');
  const participants=new Map(team.handoffs.map(h=>[name(h.actor),h]));
  const recorder=name(text(p.actor,'协调者署名',80));
  requireThat(!participants.has(recorder),'请由协调者汇总分工，参与者通过原渠道交回证据');
  const seen=new Set();
  const handoffs=p.handoffs.map(raw=>{
    keys(raw,['actor','role','scope','status','evidence']);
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
    if(status==='retained'){
      requireThat(prior?.recheck&&raw.scope===undefined,'仅可沿用待核对的原职责与回传');
      return {actor:prior.actor,role,status,evidence:text(raw.evidence,'不受本次变化影响的依据',800)};
    }
    if(status==='assigned'){
      requireThat(!prior||!pending(prior.status)||prior.recheck,'已有未结束的分工，请先回传结果或撤回');
      requireThat(raw.evidence===undefined,'分工时请只写职责，取得真实结果后再提供回传依据');
      return {actor,role,status,scope:text(raw.scope,'职责范围和交回要求',500)};
    }
    requireThat(prior&&(pending(prior.status)||status==='withdrawn'&&(prior.recheck||prior.status==='returned')),
      '请按原分工回传。已结束的职责需先重新分派，再登记新结果');
    requireThat(!prior.recheck||status==='withdrawn','原约定已调整，请说明沿用依据或重新分工、撤回');
    requireThat(raw.scope===undefined||raw.scope===prior.scope,'回传不可自行改变职责范围');
    return {actor:prior.actor,role,status,scope:prior.scope,evidence:text(raw.evidence,'回传依据或撤回原因',800)};
  });
  return {handoffs};
}

export function collaborationNotices(team){
  const notices=[];
  for(const h of team?.handoffs||[]){
    if(h.status==='withdrawn')continue;
    const issue=h.recheck?'原约定已调整，请核对职责与依据':
      h.status==='assigned'?'等待回传':h.status==='blocked'?'受阻':h.status==='returned'?'需定向返工':'';
    if(issue)notices.push(roles[h.role]+' · '+h.actor+' · '+issue);
  }
  return notices;
}
