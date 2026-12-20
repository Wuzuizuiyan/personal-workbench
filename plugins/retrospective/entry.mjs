import {evidence,record,resolveCase,causes} from './evidence.mjs';
import {review} from './review.mjs';
import {suggest,changes,currentChange,requestDecision} from './changes.mjs';
import {adopt,followup,retire} from './effects.mjs';
import {match} from './scope.mjs';
import {observation,observeRun} from './outcomes.mjs';
import {base,submit} from './skill.mjs';
import {view} from './view.mjs';

export async function invoke(port,files,action,p={}){
  if(action==='view')return view(port,files['index.html']);
  if(action==='review')return review(port,p);
  if(action==='record')return record(port,p);
  if(action==='evidence')return evidence(port,p);
  if(action==='finding'){
    const {fact,source}=await resolveCase(port,p);
    return {fact,source,message:[fact.subject+' · '+causes[fact.category],fact.scope,
      '原目标　'+source.original_goal,'当时目标　'+source.goal,'原事件　'+source.summary,source.at+' · '+source.actor,
      '记录人　'+fact.actor,'实际观察　'+fact.finding,'依据　'+(fact.basis||'未知'),
      '计数依据　'+(fact.metrics_basis||'未计数'),'反例　'+(fact.counterexample||'尚未提供')].join('\n')};
  }
  if(action==='request_decision')return requestDecision(port,p);
  if(action==='changes')return changes(port,p);
  if(action==='change')return currentChange(port,p);
  if(action==='suggest')return suggest(port,p);
  if(action==='match')return match(port,p);
  if(action==='observe_run')return observeRun(port,p);
  if(action==='observation')return observation(port,p);
  if(action==='retire')return retire(port,p);
  if(action==='skill_base')return base(port,p);
  if(action==='submit_skill')return submit(port,p);
  if(action==='adopted')return adopt(port,p);
  if(action==='followup')return followup(port,p);
  throw Error('不支持此复盘操作');
}
