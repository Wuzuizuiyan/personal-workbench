// The plugin records an informed question in the existing decision ledger.
// It cannot tell whether a human understood a question. The caller must wait for
// the user's actual response, and must not manufacture consent from defaults.
import {keys,requireThat,text,unique} from './record.mjs';
import {change,explain,movement} from './direction.mjs';
import {preflight} from './agreement.mjs';
import {actionEvidence,requireQuality} from './quality.mjs';
import {decisionPage,history,route,verifyTarget,startAction,executionLimit} from './decision-followup.mjs';

const base=['project_id','work_id','run_id','head','actor'];
export function brief(p) {
  keys(p,[...base,'question','background','example','options','recommend','because','source','change','can_continue','deliverable','on_topic','timing','temporary']);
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
    const later=p.timing==='wrapup';
    requireThat(p.timing===undefined||later||p.timing==='blocking','请指定 blocking 或 wrapup');
    requireThat(!p.timing||v.run_id,'收尾分组需要独立执行记录');
    requireThat(!later||!p.change&&p.on_topic!==false,'影响工作方向的变更不能作为收尾细节');
    requireThat(later||p.temporary===undefined,'临时做法只用于收尾核对');
    const motion=v.run_id?movement({...p,action:p.question},{plan:v.effective}):null;
    requireQuality(v,'question',motion,p);
    if(p.timing||v.agreement)requireThat(motion?.deliverable,'请注明问题直接影响哪一项交付');
    if(!later&&(v.agreement||p.can_continue!==undefined||p.on_topic!==undefined)){
      const query={...p,intent:'question',action:p.question};
      const verdict=preflight(query,v,motion,[]);
      requireThat(verdict.allowed,verdict.reasons.join('。'));
    }
    const proposed=p.change?change(p.change,v.effective||v.plan):null;
    if(proposed) {
      requireThat(!v.agreement||proposed.field!=='authorization','确认阶段的变更请通过纠正和 progress.gate 登记用户授权');
      requireThat(v.run_id,'旧备注只能保留决定。需要单列改向时请开启新执行');
      requireThat(!v.changes.some(c=>c.field===proposed.field&&['pending','verify'].includes(c.status)&&
        (c.proposed+'')!==(proposed.proposed+'')),'同一约定已有待核对的变更');
    }
    const {title,context:briefing}=brief(p);
    const temporary=later?text(p.temporary,'临时做法和影响',500):undefined;
    const checked=v.quality?.checkpoints.findLast(c=>c.intent==='question');
    const scope=checked?'本次核对范围　'+checked.proposal+'\n':'';
    const context=scope+(proposed?explain(proposed)+'\n'+briefing:later?'收尾核对 · 暂按以下做法，尚未得到确认\n'+temporary+'\n'+briefing:briefing);
    const project_id=p.project_id;
    const rows=await decisionPage(port,project_id,!!p.timing);
    const matches=rows.filter(d=>d.project_id===project_id&&d.title===title);
    const existing=matches.find(d=>d.source_ref===source(p)&&d.context===context&&d.status==='pending');
    requireThat(!matches.length||existing&&matches.length===1,'已有同题记录，请先核对结论或直接关联其编号');
    if(existing&&p.timing){
      const prior=v.closing.items.concat(v.closing.held).find(d=>d.id===existing.id);
      requireThat(!prior||prior.timing===p.timing&&prior.affects===motion.deliverable,'请核对原问题的处理时机和相关交付');
    }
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
            summary:(later?'收尾核对 · ':'等待决定 · ')+title,decision_ids:[decision.id],
            ...(checked?{question_draft:{title,context,checkpoint:checked.revision}}:{}),
            ...actionEvidence(v,motion,{question:!later&&!existing&&!!decision.id&&
              decision.title===title&&decision.context===context}),
            ...(p.timing||v.agreement?{timing:p.timing||'blocking',temporary,affects:motion.deliverable}:{}),
            ...(proposed?{change:{...proposed,decision_id:decision.id}}:{})}));
        } else view=await progress({...root(p),actor:p.actor,head:v.head,decision_ids:[decision.id],
          summary:v.current.latest,alignment:'已登记可能影响工作方向的选择，先解释后询问。',next:v.current.next,
          paused:v.current.state==='已暂停'});
      } catch(err) {
        throw new Error('待决定已登记 '+decision.id+'，请先核对并补关联。'+err.message);
      }
    }
    requireThat(pending(view),'请核对待决定状态后再询问');
    if(later)return {decision_id:decision.id,head:view.head,timing:p.timing,instruction:'已记入本次收尾。先完成不受影响的工作，不要现在追问。'};
    return {decision_id:decision.id,head:view.head,prompt:context+'\n\n'+title,
      instruction:'先说明当前背景、选项后果与推荐依据，再请用户选择。未收到知情答复前，暂停依赖此决定的工作。'};
  }

  const actionFields=['followup','start_now','todo_title','pause'];
  const instant=v=>'工作流即时 '+v.run_id;
  const answered=p=>{
    const reply=text(p.reply,'用户知情答复的具体内容',800);
    const rationale=text(p.rationale,'结论依据与取舍',900);
    return {reply,rationale};
  };

  async function answer(p) {
    keys(p,[...base,'decision_id','reply','rationale','choice',...actionFields]);
    const {reply,rationale}=answered(p);
    const view=await open(p);
    const proposal=view.changes?.find(c=>c.decision_id===p.decision_id);
    const choice=p.choice;
    if(proposal){
      requireThat(['adopt','retain','withdrawn'].includes(choice),'请明确采纳调整、保留原约定或撤回');
      requireThat(!actionFields.some(k=>p[k]!==undefined),'改向单独核对，不可同时生成其他行动');
    }else requireThat(choice===undefined,'普通决定无需改向选择');
    const modern=actionFields.some(k=>p[k]!==undefined);
    const args=modern?route(p,view):{spawn_todo:false};
    let resolution=(proposal?({adopt:'采纳调整',retain:'沿用原约定',withdrawn:'撤回调整'})[choice]+'\n':'')+
      '用户答复　'+reply+'\n依据与取舍　'+rationale+(p.start_now?'\n开工授权　用户已明确要求立即开始。':'');
    const pending=view.pending.find(d=>d.id===p.decision_id);
    const saved=view.decided.find(d=>d.id===p.decision_id&&d.status==='decided');
    const row=pending||saved;
    requireThat(row&&(row.source_ref===source(p)||row.source_ref===instant(view))&&
      (pending||modern||proposal?.status==='verify'),'只能记录本次工作已登记、已关联且仍待决定的问题');
    if(modern){
      requireThat(view.run_id&&Number.isInteger(row.followup_revision),'此宿主尚不支持决定的行动去向，未执行');
      if(!saved||!p.pause){
        const affects=view.closing.items.find(d=>d.id===row.id)?.affects;
        const blocked=executionLimit({...view,decision_limits:view.decision_limits.filter(d=>d.id!==row.id)},affects);
        if(args.followup.kind==='task')requireThat(!blocked,blocked);
      }
      await verifyTarget(port,p,args,saved);
    }
    if(saved){
      // A decision made using the desktop has a plain, user-authored resolution.
      // Reconcile only its exact text. Do not manufacture a second answer.
      if(!p.start_now&&saved.resolution===reply&&!saved.resolution.startsWith('用户答复　'))resolution=reply;
      requireThat(saved.resolution===resolution,'结论已经不同，请先核对原决定');
    }
    if(proposal){
      const before=proposal.field==='priority'?(view.effective.priority||proposal.before):view.effective[proposal.field];
      requireThat(choice!=='adopt'||JSON.stringify(before)===JSON.stringify(proposal.before),
        '原约定已发生变化，请先核对变更的适用范围');
    }
    // Modern hosts verify the target as well as the saved text on exact retries.
    if(pending||modern)await port.call('resolve_decision',{id:row.id,resolution,...args});
    const target={...root(p),run_id:view.run_id};
    let latest=await resume(target);
    const decision=latest.decided.find(d=>d.id===row.id&&d.status==='decided'&&d.resolution===resolution);
    requireThat(decision,'请重新核对该决定的结论，不要重复作答');
    if(modern){
      requireThat(decision.followup?.kind===args.followup.kind,'去向尚未核实，请重新读取原决定');
      if(p.start_now){
        // Never start a second time on a replay. A person may have changed
        // the state after the first receipt (or while that receipt was lost).
        const {record}=await load(target);
        const started=record.events.some(e=>e.kind==='ruling'&&e.started_action===decision.id);
        if(!started){
          requireThat(decision.followup?.action_unchanged===true,'授权后任务或去向已有变化，请核对最新状态再决定是否开工');
          await startAction(port,latest,decision);
          latest=await resume(target);
          requireThat(latest.decided.some(d=>d.id===decision.id&&d.followup?.todo_status==='doing'),
            '开工后状态已变化，请重新核对行动');
          latest=await append({...target,head:latest.head,actor:p.actor},()=>({
            kind:'ruling',actor:p.actor,at:new Date().toISOString(),started_action:decision.id,
            decision_id:decision.id,decision_ids:[decision.id],summary:'核对后续行动已开工 · '+decision.title,
            evidence:[decision.followup.todo_id]
          }));
        }
      }
    }
    const needsRuling=proposal&&['verify','pending'].includes(proposal.status)||
      p.pause&&latest.decision_limits.some(d=>d.unconfirmed&&d.id===row.id);
    if(needsRuling){
      latest=await append({...target,head:latest.head,actor:p.actor},()=>({
        kind:'ruling',actor:p.actor,at:new Date().toISOString(),decision_id:row.id,choice,resolution,
        ...(p.pause?{discussion_only:true}:{}),
        summary:(p.pause?'只继续讨论':resolution.split('\n')[0])+' · '+reply,decision_ids:[row.id],evidence:[rationale]
      }));
    }
    return modern?{...latest,decision_id:decision.id,followup:latest.decided.find(d=>d.id===row.id).followup}:latest;
  }

  async function conclude(p){
    keys(p,[...base,'question','reply','rationale',...actionFields]);
    const v=await open(p);
    requireThat(v.run_id,'当场处理需要独立执行记录');
    const question=text(p.question,'原问题',200);
    const {rationale}=answered(p);
    const options={...p,followup:p.followup??{kind:'record'}};
    const request=route(options,v);
    const project_id=v.project_id;
    const rows=await decisionPage(port,project_id,true);
    const matches=rows.filter(d=>d.title===question);
    const existing=matches.find(d=>d.source_ref===instant(v)||d.source_ref===source(p)&&
      [...v.pending,...v.decided].some(r=>r.id===d.id));
    requireThat(!matches.length||existing&&matches.length===1,'已有同题问题，请核对项目、来源和原结论后按编号操作');
    requireThat(!existing||existing.status!=='dropped','原问题已放弃，请先核对');
    if(request.followup.kind==='task'){
      const other={...v,decision_limits:v.decision_limits.filter(limit=>limit.id!==existing?.id)};
      const affected=v.closing.items.find(d=>d.id===existing?.id)?.affects;
      const blocked=executionLimit(other,affected);
      requireThat(!blocked,blocked);
    }
    requireThat(!existing||!v.changes?.some(c=>c.decision_id===existing.id),'原问题涉及改向，请使用 answer 和 choice 核对');
    await verifyTarget(port,p,request,existing?.status==='decided');
    const row=existing||await port.call('create_decision',{project_id,title:question,context:rationale,source_kind:'session',source_ref:instant(v)});
    requireThat(row.project_id===project_id&&Number.isInteger(row.followup_revision),'当场结论的来源未核实');
    let state=v;
    if(![...v.decided,...v.pending].some(d=>d.id===row.id)){
      state=await append({...root(p),actor:p.actor,head:v.head,run_id:v.run_id},()=>({
        kind:'question',actor:p.actor,at:new Date().toISOString(),summary:'当场确认 · '+question,
        timing:'blocking',decision_ids:[row.id]
      }));
    }
    delete options.question;
    return answer({...options,run_id:v.run_id,head:state.head,decision_id:row.id});
  }

  async function wrapup(p){
    keys(p,['project_id','work_id','run_id']);
    const v=await resume(p);
    return {...v.closing,head:v.head,run_id:v.run_id,delivery_issues:v.delivery_issues,
      instruction:v.task_status==='done'?'原工作已交付。按编号在决定页恢复暂留或答复细节，原执行无需重开。':
        '逐项核对 next。答复后重新读取。已暂留的问题只有在补齐条件后才恢复。'};
  }
  async function hold(p){
    keys(p,[...base,'decision_id','reason','owner','trigger','resume']);
    text(p.actor,'参与者署名',80);
    const state=await load(p,true);
    const {view}=state;
    const delivered=state.todo.done&&state.record.events.at(-1).kind==='finish';
    requireThat(state.todo.status==='doing'||delivered&&p.resume===true,'已交付的工作只允许恢复原暂留项，请在决定页处理');
    const row=view.pending.find(d=>d.id===p.decision_id);
    if(delivered)requireThat(row?.hold,'只有原暂留问题可恢复');
    requireThat(row&&Number.isInteger(row.followup_revision),'本次执行中没有可暂留的问题，或宿主不支持');
    requireThat(p.resume===undefined||p.resume===true,'恢复请传 resume=true');
    const update=p.resume?{op:'resume'}:{op:'defer',reason:text(p.reason,'缺什么',500),owner:text(p.owner,'谁能补充',120),trigger:text(p.trigger,'何时再看',500)};
    await port.call('resolve_decision',{id:row.id,update:{...update,expected_revision:row.followup_revision}});
    return wrapup(root(p));
  }
  async function decision_history(p){
    keys(p,['project_id']);
    const project_id=text(p.project_id,'项目编号',128);
    return history(await decisionPage(port,project_id));
  }
  // A decision recorded directly in the desktop has no plugin receipt.
  // Only tighten the grant. The previous implementation approval cannot be
  // borrowed for a changed scope, nor can evidence be inferred from the text.
  async function reconcile(p){
    keys(p,[...base,'decision_id','reply','pause','correction']);
    const v=await open(p);
    const row=v.decided.find(d=>d.id===p.decision_id);
    requireThat(v.run_id&&row?.followup?.kind==='current'&&row.followup.todo_id===v.work_id&&
      v.decision_limits.some(l=>l.id===row.id&&l.unconfirmed),'没有待核对的当前工作调整');
    requireThat(!v.changes?.some(c=>c.decision_id===row.id),'改向请以 answer 和 choice 明确处理原提案');
    requireThat(typeof p.reply==='string'&&p.reply===row.resolution,'请先核对决定原文');
    const pause=p.pause===true;
    requireThat(pause?p.correction===undefined:p.pause===undefined&&v.agreement&&p.correction,
      '请传 pause=true 限于讨论，或在分阶段工作里明确要重新核对的 correction');
    const change=pause?{discussion_only:true}:{correction:text(p.correction,'需重新核对的范围')};
    return append({...root(p),run_id:v.run_id,head:v.head,actor:p.actor},()=>({
      kind:'ruling',actor:p.actor,at:new Date().toISOString(),decision_id:row.id,decision_digest:row.resolution_digest,
      ...change,summary:(pause?'只继续讨论':'回到需求对齐')+' · '+row.title,decision_ids:[row.id]
    }));
  }
  return {ask,answer,conclude,wrapup,hold,decision_history,reconcile};
}
