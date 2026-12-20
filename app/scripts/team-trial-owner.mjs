// Personal owner workflow. The team does not automatically import private
// decisions. The caller publishes the selected conclusion and edits the two
// team tasks explicitly, then records the resulting public identifiers here.
import assert from 'node:assert/strict';
import {item,record} from './team-trial-fixture.mjs';

export function ownerWorkflow(session){
  const actor='甲的试用核对';
  const work={};
  const at=v=>({...work,actor,head:v.head});
  const moment=(v,summary,deliverable,evidence,next)=>({...at(v),summary,deliverable,evidence,
    alignment:'核对新成员第一次进入工作区，不延伸到未确认的场景。',next});
  let run,scope,question,selected,held;
  const resume=async plugin=>{
    const v=await plugin('resume',work);
    assert.equal(v.run_id,run);
    assert.equal(v.effective.acceptance,scope);
    assert.equal(item(v.decided,question).status,'decided');
    return v;
  };
  async function decide(project,build,trial,proposal){
    return session('owner-scope',async({call,plugin})=>{
      work.project_id=(await call('create_project',{name:project.title+' · 负责人核对',color:'#26595c'})).id;
      const source='团队项目 '+project.id+'，制作 '+build.id+'，试用 '+trial.id;
      work.work_id=(await call('create_todo',{project_id:work.project_id,title:'核对试用范围和实际结果',note:source})).id;
      await plugin('catalog',{project_id:work.project_id});
      const why='让新成员不用向制作者再索要资料就能尝试。';
      const v=await plugin('begin',{...work,actor,goal:project.goal,why,basis:[source],
        stage:'implement',restatement:{why,users:'甲核对，乙交件，丙自主认领并试用',outcome:project.goal,scope:project.exit_criteria},
        confirmation:'受控案例中甲允许准备并核对该项目试用，范围不清时先问甲。',
        acceptance:project.exit_criteria,deliverables:['对齐制作和试用依据','核对接手者实际结果'],
        next:'处理乙报来的范围问题'});
      run=v.run_id;
      const decision=await plugin('ask',{...at(v),timing:'blocking',can_continue:false,deliverable:1,
        question:build.help_needed,background:build.blocked_reason,source,
        options:[{choice:'只验证首次启动',effect:'先脱离账号样本验证新成员首次进入'},
          {choice:'保留重启恢复',effect:'等旧账号数据并追加恢复用例'}],
        recommend:'只验证首次启动',because:'旧账号不能代表第一次使用。',
        change:{field:'acceptance',proposed:proposal,reason:build.blocked_reason,
          impact:'乙只制作首次使用样本，丙只验证首次进入。',source}});
      question=decision.decision_id;
      const check=head=>plugin('check',{...work,head,intent:'write',deliverable:1,action:'调整制作和试用依据'});
      assert.equal((await check(decision.head)).allowed,false);
      const reply=proposal+' 甲同意按这个范围更新两项工作并继续试用。';
      await plugin('answer',{...at(decision),decision_id:question,choice:'adopt',reply,
        rationale:'本次目标关心新成员，旧账号恢复缺少样本且超出当前目标。'});
      scope=proposal;
      const changed=await resume(plugin);
      const row=item(changed.decided,question);
      assert.ok(row.resolution.includes(reply));
      assert.equal(changed.agreement.stage,'align');
      assert.equal((await check(changed.head)).allowed,false);
      // Narrowing the acceptance condition invalidates the prior agreement.
      // The one reply above explicitly authorizes proceeding on this basis.
      const gate=(v,summary,fields)=>plugin('progress',{...at(v),summary,alignment:scope,
        next:'更新交付要求',gate:fields});
      const restated=await gate(changed,'复述收窄后的试用范围',{type:'restate',why,
        users:'乙制作首次使用样本，丙从清单接手，甲核对结果',outcome:project.goal,scope});
      await gate(restated,'按已登记的明确答复继续',{type:'confirm',source:row.resolution,allow:'implement'});
      const verified=await resume(plugin);
      const verdict=await check(verified.head);
      assert.equal(verdict.allowed,true,JSON.stringify(verdict.reasons));
      record('甲的隔离工作流',{...work,run,question,before:v.effective.acceptance,after:verified.effective.acceptance,
        prompt:row.title,afterScopeChange:changed.agreement.stage,afterConfirmation:verified.agreement.stage});
      return {scope:verified.effective.acceptance,reason:build.blocked_reason};
    });
  }
  async function bind(project,build,trial,decision,action){
    await session('owner-bind',async({plugin})=>{
      const original=await resume(plugin);
      for(const val of [project.exit_criteria,build.acceptance,trial.acceptance])assert.ok(val.includes(scope));
      assert.ok(decision.title.includes(scope));
      selected=decision.id;
      const evidence=[decision,project,build,trial].map(row=>row.id+' 第 '+row.version+' 版');
      evidence.push('应用记录 '+action.id);
      await plugin('progress',moment(original,'已手动发布团队决定，并同步制作和试用要求',1,evidence,'核对丙取回的样本'));
    });
  }
  async function closeout(trial,use,project){
    await session('owner-wrapup',async({plugin})=>{
      const previous=await resume(plugin);
      const evidence=['团队决定 '+selected,'团队项目 '+project.id+' 第 '+project.version+' 版',
        '试用任务 '+trial.id+' '+trial.result,'选用 '+use.id+' '+use.material_title+' 第 '+use.material_version+' 版'];
      const progress=await plugin('progress',moment(previous,'已核对丙的实际观察和交接资料',2,evidence,'只核对剩余展示细节'));
      const later=await plugin('ask',{...at(progress),timing:'wrapup',deliverable:2,
        question:'后续试用是否需要录屏随附结果？',background:'当前只有离线试用样本和文字观察，还没有真实设备录屏。',
        options:[{choice:'保留文字',effect:'不增加录屏准备'},{choice:'另附录屏',effect:'需先核对设备和隐私许可'}],
        recommend:'保留文字',because:'当前结果可由相同样本复核。',temporary:'本次仅保留文字、版本和摘要。'});
      const review=await plugin('wrapup',work);
      assert.deepEqual(review.items.map(i=>i.id),[later.decision_id]);
      assert.ok(!review.held.length);
      held=review.next.id;
      const saved=await plugin('hold',{...at(review),decision_id:held,owner:'甲',
        reason:'尚无获准录制的实体设备',trigger:'首台试用设备取得录制许可后'});
      assert.equal(saved.next,null);
      const ready=await resume(plugin);
      const verdict=await plugin('check',{...work,head:ready.head,intent:'deliver',deliverable:2,action:'核对可交付的首次启动结果'});
      assert.equal(verdict.allowed,true,JSON.stringify(verdict.reasons));
      const audit=await plugin('audit',work);
      assert.deepEqual(ready.acceptance_basis,verdict.acceptance_basis);
      assert.deepEqual(ready.acceptance_basis,audit.acceptance_basis);
      assert.equal(audit.acceptance_basis.state,'self_check');
      assert.deepEqual(audit.acceptance_basis.reviewers,[]);
      assert.deepEqual(audit.deliverables,ready.effective.deliverables);
      assert.ok(audit.evidence.some(text=>text.includes(use.id)));
      const final=await plugin('finish',{...at(ready),result:trial.result});
      assert.ok(final.audit.delivered);
      assert.equal(final.audit.acceptance_basis.state,'self_check');
      assert.equal(final.audit.observed_effect,'unknown');
    });
    await session('owner-reopened',async({call,plugin})=>{
      const v=await resume(plugin);
      const review=await plugin('wrapup',work);
      assert.equal(review.next,null);
      assert.deepEqual(review.items,[]);
      assert.deepEqual(review.held.map(i=>i.id),[held]);
      assert.equal(review.held[0].hold.owner,'甲');
      assert.equal((await call('get_todo',{id:work.work_id})).done,true);
      const runs=(await call('list_runs',{todo_id:work.work_id})).items;
      assert.equal(runs.length,1);
      assert.equal(runs[0].state,'completed');
      const rows=(await call('list_decisions',{project_id:work.project_id})).items;
      assert.deepEqual(rows.filter(d=>d.status==='pending').map(d=>d.id),[held]);
      record('负责人换会话',{run:v.run_id,status:runs[0].state,scope:v.effective.acceptance,
        scopeDecision:question,teamDecision:selected,review:review.items.length,held,title:review.held[0].title,
        hold:review.held[0].hold,source:v.acceptance_basis?.state});
    });
  }
  return {decide,bind,closeout};
}
