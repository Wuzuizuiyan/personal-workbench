// node app/scripts/decision-actions-test.mjs <workbench executable> [--legacy] [--mcp-only]
// Run against a new, probed workspace. No approvals, user settings or fixtures
// from an installed workspace are copied here.
import assert from 'node:assert/strict';
import {resolve} from 'node:path';
import {withMcp} from './desktop-fixture.mjs';
import {isolatedWorkspace} from './isolation.mjs';

const [exe,...flags]=process.argv.slice(2);
assert.ok(exe,'请指定工作台程序路径');
const legacy=flags.includes('--legacy');
await withMcp(resolve(exe),isolatedWorkspace('wb-decision-actions-'),async call=>{
  const project_id=(await call('create_project',{name:'交接测试',color:'#234567'})).id;
  const create=title=>call('create_decision',{project_id,title,context:'仅供隔离验收'});
  const list=()=>call('list_decisions',{project_id});
  const read=async id=>(await list()).items.find(d=>d.id===id);
  const tasks=async()=>(await call('list_todos',{project_id,include_backlog:true})).items;
  const resolveDecision=args=>call('resolve_decision',args);
  const update=(d,op,fields={})=>resolveDecision({id:d.id,update:{op,expected_revision:d.followup_revision,...fields}});
  const page=await list();
  assert.equal(page.followup_supported===true,!legacy,'请核对待测程序版本与 --legacy');

  // The optional new contract must not silently change existing MCP defaults.
  const old=await create('老客户端的问题');
  const oldInput={id:old.id,resolution:'沿用原问题作为待办标题'};
  const first=await resolveDecision(oldInput);
  assert.ok(first.spawned_todo_id);
  await assert.rejects(resolveDecision(oldInput));
  const record=await create('无需行动');
  const saved=await resolveDecision({id:record.id,resolution:'沿用名称',spawn_todo:false});
  assert.ok(!saved.spawned_todo_id);
  assert.deepEqual((await tasks()).map(t=>t.id),[first.spawned_todo_id]);
  console.log('通过 · 旧 MCP 默认生成一次，重复提交被拒绝，明确仅记录时不生成');

  if(!legacy) {
    const d=await create('把认领冲突补进测试吗');
    const request={id:d.id,resolution:'加入并发验证',followup:{kind:'task'},spawn_todo:true,todo_title:'验证两人同时认领'};
    const other=(await call('create_project',{name:'另一个项目',color:'#456789'})).id;
    const foreign=await call('create_todo',{project_id:other,title:request.todo_title});
    for(const invalid of [
      {follow_up:{kind:'record'}},
      {followup:{kind:'typo'}},
      {followup:{kind:'rule',rule_ref:'   '}},
      {followup:{kind:'task'}},
      {followup:{kind:'task'},spawn_todo:true},
      {followup:{kind:'task'},spawn_todo:true,todo_title:d.title},
      {followup:{kind:'task'},spawn_todo:true,todo_title:old.title},
      {followup:{kind:'task',todo_id:foreign.id}},
      {followup:{kind:'current',todo_id:foreign.id}},
      {followup:{kind:'task',todo_id:first.spawned_todo_id},spawn_todo:true},
      {followup:{kind:'record'},spawn_todo:true},
    ])await assert.rejects(resolveDecision({id:d.id,resolution:'不可落定',...invalid}),JSON.stringify(invalid));
    assert.equal((await read(d.id)).status,'pending');
    assert.equal((await tasks()).length,1);
    const original=await resolveDecision(request);
    const replay=await resolveDecision(request);
    assert.equal(replay.spawned_todo_id,original.spawned_todo_id);
    assert.equal(replay.followup_revision,original.followup_revision);
    await assert.rejects(resolveDecision({...request,todo_title:'另一项工作'}));
    await assert.rejects(resolveDecision({...request,resolution:'已改主意'}));
    const action=await call('get_todo',{id:original.spawned_todo_id});
    assert.equal(action.title,request.todo_title);
    assert.equal(action.project_id,project_id);
    assert.equal(action.start_date,null);
    assert.equal(action.due_date,null);
    assert.ok(action.note.includes(d.title)&&action.note.includes(request.resolution));
    assert.equal((await tasks()).length,2);
    const connected=await read(d.id);
    assert.equal(connected.followup.todo_id,action.id);
    assert.equal(connected.followup.todo_title,action.title);
    assert.equal(connected.followup.todo_status,'todo');
    const evidence={evidence:'双人并发测试只产生一个负责人'};
    await assert.rejects(update(connected,'verify',evidence));
    await call('set_todo_status',{id:action.id,status:'doing'});
    assert.equal((await read(d.id)).followup.state,'applying');
    await call('complete_todo',{id:action.id});
    const done=await read(d.id);
    assert.equal(done.followup.todo_status,'done');
    assert.notEqual(done.followup.state,'verified');
    await assert.rejects(update(done,'verify',{evidence:'  '}));
    await update(done,'verify',evidence);
    const verified=await read(d.id);
    assert.equal(verified.followup.state,'verified');
    assert.equal(verified.followup.evidence,evidence.evidence);
    assert.equal(verified.resolution,request.resolution);
    const known=await create('已有测试如何处理');
    const linked=await resolveDecision({id:known.id,resolution:'关联既有验证',followup:{kind:'task',todo_id:action.id}});
    assert.equal(linked.followup.todo_id,action.id);
    assert.ok(!linked.spawned_todo_id);
    assert.equal((await tasks()).length,2);
    await call('complete_todo',{id:action.id,done:false});
    await call('update_todo',{id:action.id,title:'改版后的并发认领测试'});
    await call('complete_todo',{id:action.id});
    const reopened=await read(d.id);
    assert.notEqual(reopened.followup.state,'verified','重新完成不能自动沿用旧版的验证依据');
    assert.ok(!reopened.followup.evidence);
    await call('update_todo',{id:action.id,project_id:other,title:'另一项目的内部说明'});
    const moved=await read(d.id);
    assert.ok(!moved.followup.todo_id&&!moved.followup.todo_title);
    assert.ok(!JSON.stringify(moved).includes('另一项目的内部说明'));
    await call('update_todo',{id:action.id,project_id,title:'已回到原项目'});
    assert.equal((await read(d.id)).followup.todo_id,action.id);
    console.log('通过 · 跨项目与互斥参数不能落定，重试只生成一次，可关联原行动，完成与验证分别回读');

    const wait=await create('需要谁的试用材料');
    const hold={reason:'缺少对照录像',owner:'试用成员',trigger:'下次试用后'};
    assert.equal(wait.followup_revision,0);
    for(const key of Object.keys(hold))await assert.rejects(update(wait,'defer',{...hold,[key]:' '}));
    await update(wait,'defer',hold);
    const held=await read(wait.id);
    assert.deepEqual(held.hold,hold);
    assert.equal(held.status,'pending');
    assert.ok(held.followup_revision>wait.followup_revision);
    await assert.rejects(update(wait,'resume'));
    assert.deepEqual((await read(wait.id)).hold,hold);
    await update(held,'resume');
    const resumed=await read(wait.id);
    assert.ok(!resumed.hold);
    assert.equal(resumed.status,'pending');
    const only=await resolveDecision({id:wait.id,resolution:'无需改动',followup:{kind:'record'}});
    assert.equal(only.followup.state,'recorded');
    assert.ok(!only.spawned_todo_id);
    const rule=await create('需求对齐后应做什么');
    const rule_ref='协作约定提案 7';
    const proposal=await resolveDecision({id:rule.id,resolution:'先复述',followup:{kind:'rule',rule_ref}});
    assert.equal(proposal.followup.rule_ref,rule_ref);
    assert.equal(proposal.followup.state,'pending');
    const activation={version:'2.3',evidence:'模拟本人批准'};
    await assert.rejects(update(proposal,'activate_rule',activation));
    await assert.rejects(update(proposal,'verify',activation));
    assert.deepEqual(await read(rule.id),proposal);
    assert.equal((await tasks()).length,2);
    console.log('通过 · 暂留三要素、过期恢复、只记结论、MCP 不能代用户启用或验证尚未启用的规则');
  }
  if(!flags.includes('--mcp-only')) {
    const {testDecisionUI}=await import('./decision-actions-ui.mjs');
    await testDecisionUI(call,legacy);
  }
});
