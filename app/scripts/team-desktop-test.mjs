import {startTeam} from './team-fixture.mjs';
import {desktop} from './team-desktop-fixture.mjs';
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';

const t=await startTeam();
const clients=[];
try {
  for(const name of ['alice','bob','carol'])clients.push(await desktop(t,name));
  const [a,b,c]=clients;
  assert.equal((await a.call({action:'status'})).signed_in,false);
  const info=await a.call({action:'inspect',server:t.origin});
  await assert.rejects(a.call({action:'login',server:t.origin,expected:{...info,client_id:'different'}}),e=>e.code==='changed');
  const alice=await a.login(),bob=await b.login(),carol=await c.login();
  assert.equal(new Set([alice,bob,carol].map(u=>u.member_id)).size,3);
  assert.equal(new Set([alice,bob,carol].map(u=>u.team_id)).size,1);
  const snapshot=(client,s)=>client.call({action:'snapshot',epoch:s.epoch});
  const act=(client,s,change)=>client.call({action:'change',epoch:s.epoch,change:{request_id:randomUUID(),...change}});
  const {project_id}=await act(a,alice,{op:'project_create',title:'小版本试用',goal:'新成员能独立首次启动',stage:'试制',exit_criteria:'拿到首次启动反馈'});
  assert.ok((await snapshot(c,carol)).projects.some(p=>p.id===project_id));
  await assert.rejects(act(b,bob,{op:'project_update',project_id,expected_version:1,goal:'其他目标',reason:'无此权限'}),e=>e.code==='forbidden');
  const {task_id}=await act(b,bob,{op:'task_create',project_id,title:'认领试用',purpose:'检查能否上手',acceptance:'提交启动结果'});
  const change={op:'claim',task_id,expected_version:1};
  const both=await Promise.allSettled([act(a,alice,change),act(c,carol,change)]);
  assert.equal(both.filter(r=>r.status==='fulfilled').length,1);
  assert.equal(both.find(r=>r.status==='rejected').reason.code,'conflict');
  const fresh=await snapshot(b,bob);
  assert.ok([alice.member_id,carol.member_id].includes(fresh.tasks.find(d=>d.id===task_id).assignee_id));
  console.log('通过 · 三个独立 Rust 客户端经论坛登录，同队项目可读，普通成员不能改目标，并发认领只有一个负责人');
  t.offline(true);
  await assert.rejects(snapshot(b,bob),e=>['offline','unavailable'].includes(e.code));
  t.offline(false);
  assert.ok((await snapshot(b,bob)).me.id===bob.member_id);
  t.revoke(b.grant);
  await assert.rejects(snapshot(b,bob),e=>['expired','forbidden'].includes(e.code));
  assert.equal((await b.call({action:'status'})).signed_in,false);
  const switched=await b.login('carol');
  assert.equal(switched.member_id,carol.member_id);
  await assert.rejects(act(b,bob,change),e=>e.code==='account');
  const out=await b.call({action:'logout',epoch:switched.epoch});
  assert.ok(out.remote_revoked);
  await assert.rejects(snapshot(b,switched),e=>e.code==='account');
  console.log('通过 · 门户不可用、重连、撤权、同机换人、旧窗口迟到的操作与退出');
} finally {
  await Promise.all(clients.map(c=>c.close()));
  await t.close();
}
