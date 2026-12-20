// The plugin records an informed question in the existing decision ledger.
// It cannot tell whether a human understood a question. The caller must wait for
// the user's actual response, and must not manufacture consent from defaults.
import {keys,requireThat,text,unique} from './record.mjs';
import {change,explain} from './direction.mjs';
import {items} from './context.mjs';

const base=['project_id','work_id','run_id','head','actor'];
export function brief(p) {
  keys(p,[...base,'question','background','example','options','recommend','because','source','change']);
  const title=text(p.question,'要让用户决定的问题',200);
  const background=text(p.background,'这件事为何现在要定',650);
  const source=p.source??p.example;
  requireThat(Array.isArray(p.options)&&p.options.length>=2&&p.options.length<=5,'请给出两到五个选择及各自影响');
  const options=p.options.map(o=>{
    keys(o,['choice','effect']);
    return {choice:text(o.choice,'选项',80),effect:text(o.effect,'实际影响',450)};
  });
  const choices=unique(options.map(o=>o.choice),'选项');
  unique(options.map(o=>o.effect),'影响');
  const recommend=text(p.recommend,'建议',80);
  requireThat(choices.includes(recommend),'建议应对应明确的选项');
  const context=[background,...(source?['依据　'+text(source,'相关依据',800)]:[]),...options.map(o=>'· '+o.choice+'　'+o.effect),
    '建议选「'+recommend+'」。'+text(p.because,'推荐理由',450)].join('\n');
  return {title,context};
}

export function choiceActions(port,load,progress,resume,append) {
  const root=p=>({project_id:p.project_id,work_id:p.work_id,...(p.run_id?{run_id:p.run_id}:{})});
  const source=p=>'工作流待办 '+p.work_id;
  async function open(p) {
    text(p.actor,'参与者署名',80);
    const state=await load(p,true);
    requireThat(state.todo.status==='doing'&&state.record.events.at(-1).kind!=='finish','请先核对原任务的进行状态');
    return state.view;
  }

  async function ask(p) {
    const v=await open(p);
    const proposed=p.change?change(p.change,v.effective||v.plan):null;
    if(proposed) {
      requireThat(v.run_id,'旧备注只能保留决定。需要单列改向时请开启新执行');
      requireThat(!v.changes.some(c=>c.field===proposed.field&&['pending','verify'].includes(c.status)&&
        (c.proposed+'')!==(proposed.proposed+'')),'同一约定已有待核对的变更');
    }
    const {title,context:briefing}=brief(p);
    const context=proposed?explain(proposed)+'\n'+briefing:briefing;
    const project_id=p.project_id;
    const rows=await items(port,'list_decisions',{project_id});
    const matches=rows.filter(d=>d.project_id===project_id&&d.title===title);
    const existing=matches.find(d=>d.source_ref===source(p)&&d.context===context&&d.status==='pending');
    requireThat(!matches.length||existing&&matches.length===1,'已有同题记录，请先核对结论或直接关联其编号');
    const decision=existing||await port.call('create_decision',{
      project_id,title,context,source_kind:'session',source_ref:source(p)
    });
    requireThat(decision.status==='pending'&&decision.project_id===project_id,'待决定登记未核实');
    const pending=view=>view.pending.some(d=>d.id===decision.id);
    let view=v;
    if(!pending(v)) {
      try {
        if(v.run_id) {
          view=await append({...p,run_id:v.run_id},()=>({kind:'question',actor:p.actor,at:new Date().toISOString(),
            summary:'等待决定 · '+title,decision_ids:[decision.id],
            ...(proposed?{change:{...proposed,decision_id:decision.id}}:{})}));
        } else view=await progress({...root(p),actor:p.actor,head:v.head,decision_ids:[decision.id],
          summary:v.current.latest,alignment:'已登记可能影响工作方向的选择，先解释后询问。',next:v.current.next,
          paused:v.current.state==='已暂停'});
      } catch(err) {
        throw new Error('待决定已登记 '+decision.id+'，请先核对并补关联。'+err.message);
      }
    }
    requireThat(pending(view),'请核对待决定状态后再询问');
    return {decision_id:decision.id,head:view.head,prompt:context+'\n\n'+title,
      instruction:'先说明当前背景、选项后果与推荐依据，再请用户选择。未收到知情答复前，暂停依赖此决定的工作。'};
  }

  async function answer(p) {
    keys(p,[...base,'decision_id','reply','rationale','choice']);
    const reply=text(p.reply,'用户知情答复的具体内容',800);
    const rationale=text(p.rationale,'结论依据与取舍',900);
    const view=await open(p);
    const proposal=view.changes?.find(c=>c.decision_id===p.decision_id);
    const choice=p.choice;
    if(proposal)requireThat(['adopt','retain','withdrawn'].includes(choice),
      '改向答复需根据用户原话明确 adopt 采纳、retain 保留原约定或 withdrawn 撤回');
    else requireThat(choice===undefined,'普通决定无需改向选择');
    const resolution=(proposal?({adopt:'采纳调整',retain:'沿用原约定',withdrawn:'撤回调整'})[choice]+'\n':'')+
      '用户答复　'+reply+'\n依据与取舍　'+rationale;
    const d=view.pending.find(d=>d.id===p.decision_id);
    // Retry a saved user answer if linking the receipt was interrupted.
    const saved=proposal&&proposal.status==='verify'&&view.decided.find(d=>d.id===p.decision_id&&d.resolution===resolution);
    requireThat((d||saved)?.source_ref===source(p),'只能记录本次工作已登记、已关联且仍待决定的问题');
    if(proposal){
      const before=proposal.field==='priority'?(view.effective.priority||proposal.before):view.effective[proposal.field];
      requireThat(choice!=='adopt'||JSON.stringify(before)===JSON.stringify(proposal.before),
        '原约定已发生变化，请先核对变更的适用范围');
    }
    if(d)await port.call('resolve_decision',{id:d.id,spawn_todo:false,resolution});
    const latest=await resume(root({...p,run_id:view.run_id}));
    requireThat(latest.decided.some(row=>row.id===p.decision_id&&row.status==='decided'&&row.resolution===resolution),
      '请重新核对该决定的结论，不要重复作答');
    if(proposal&&['verify','pending'].includes(proposal.status)){
      return append({...root(p),run_id:view.run_id,head:latest.head,actor:p.actor},()=>({
        kind:'ruling',actor:p.actor,at:new Date().toISOString(),decision_id:p.decision_id,choice,resolution,
        summary:resolution.split('\n')[0]+' · '+reply,decision_ids:[p.decision_id],evidence:[rationale]
      }));
    }
    return latest;
  }
  return {ask,answer};
}
