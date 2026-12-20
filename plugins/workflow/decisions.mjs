// The plugin records an informed question in the existing decision ledger.
// It cannot tell whether a human understood a question. The caller must wait for
// the user's actual response, and must not manufacture consent from defaults.
import {keys,requireThat,text,unique} from './record.mjs';
import {items} from './context.mjs';

const base=['project_id','work_id','head','actor'];
export function brief(p) {
  keys(p,[...base,'question','background','example','options','recommend','because']);
  const title=text(p.question,'要让用户决定的问题',200);
  const background=text(p.background,'这件事为何现在要定',650);
  const example=text(p.example,'同一个具体使用场景',450);
  requireThat(Array.isArray(p.options)&&p.options.length>=2&&p.options.length<=5,'请给出两到五个选择及各自影响');
  const options=p.options.map(o=>{
    keys(o,['choice','effect']);
    return {choice:text(o.choice,'选项',80),effect:text(o.effect,'在该场景下的影响',450)};
  });
  const choices=unique(options.map(o=>o.choice),'选项');
  unique(options.map(o=>o.effect),'影响');
  const recommend=text(p.recommend,'建议',80);
  requireThat(choices.includes(recommend),'建议应对应明确的选项');
  const context=[background,'例如，'+example,...options.map(o=>'· '+o.choice+'　'+o.effect),
    '建议选「'+recommend+'」。'+text(p.because,'推荐理由',450)].join('\n');
  return {title,context};
}

export function choiceActions(port,load,progress,resume) {
  const root=p=>({project_id:p.project_id,work_id:p.work_id});
  const source=p=>'工作流待办 '+p.work_id;
  async function open(p) {
    text(p.actor,'参与者署名',80);
    const state=await load(p,true);
    requireThat(state.todo.status==='doing'&&state.record.events.at(-1).kind!=='finish','请先核对原任务的进行状态');
    return state.view;
  }

  async function ask(p) {
    const {title,context}=brief(p);
    const v=await open(p);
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
        view=await progress({...root(p),actor:p.actor,head:v.head,decision_ids:[decision.id],
          summary:v.current.latest,alignment:'已登记可能影响工作方向的选择，先解释后询问。',next:v.current.next,
          paused:v.current.state==='已暂停'});
      } catch(err) {
        throw new Error('待决定已登记 '+decision.id+'，请先核对并补关联。'+err.message);
      }
    }
    requireThat(pending(view),'请核对待决定状态后再询问');
    return {decision_id:decision.id,head:view.head,prompt:context+'\n\n'+title,
      instruction:'先说明背景和例子，再请用户选择。未收到知情答复前，暂停依赖此决定的工作。'};
  }

  async function answer(p) {
    keys(p,[...base,'decision_id','reply','rationale']);
    const reply=text(p.reply,'用户知情答复的具体内容',800);
    const rationale=text(p.rationale,'结论依据与取舍',900);
    const view=await open(p);
    const d=view.pending.find(d=>d.id===p.decision_id);
    requireThat(d&&d.source_ref===source(p),'只能记录本次工作已登记、已关联且仍待决定的问题');
    await port.call('resolve_decision',{id:d.id,spawn_todo:false,
      resolution:'用户答复　'+reply+'\n依据与取舍　'+rationale});
    const latest=await resume(root(p));
    requireThat(latest.decided.some(row=>row.id===d.id&&row.status==='decided'&&row.resolution?.includes(reply)),
      '请重新核对该决定的结论，不要重复作答');
    return latest;
  }
  return {ask,answer};
}
