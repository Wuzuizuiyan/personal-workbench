// Intentionally discard the HTTP response body after the transaction commits.
// All credentials are issued by the loopback fixture in a disposable database.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {request} from 'node:http';
import {startTeam} from '../scripts/team-fixture.mjs';

assert.ok(process.argv[2], '请提供 workbench-team-server 程序路径');
const t = await startTeam(process.argv[2]);
async function dropReply(session, body) {
  const url = new URL('/v1/change', t.origin);
  assert.equal(url.hostname, '127.0.0.1');
  const status = await new Promise((resolve, reject) => {
    const req = request(url, {
      method: 'POST', agent: false, timeout: 8000,
      headers: {'content-type': 'application/json', authorization: 'Bearer ' + session.session_token}
    }, res => {
      res.destroy();
      resolve(res.statusCode);
    });
    req.on('timeout', () => req.destroy(new Error('请求超时')));
    req.on('error', reject);
    req.end(JSON.stringify(body));
  });
  assert.equal(status, 200);
}

try {
  const [alice, bob, carol] = await t.members();
  const create = {
    op: 'project_create', request_id: randomUUID(), title: '传递演练',
    goal: '换设备继续', stage: '演练', exit_criteria: '恢复原回执'
  };
  await dropReply(alice, create);
  await t.stopServer();
  await t.startServer();
  const a2 = await t.login('alice');
  const created = await t.change(a2, create);
  const initial = await t.snapshot(carol);
  assert.equal(initial.projects.length, 1);
  assert.equal(initial.projects[0].id, created.project_id);
  assert.equal(initial.events.length, 1);
  const task = await t.change(alice, {
    op: 'task_create', project_id: created.project_id, title: '确认归属',
    purpose: '认领回执丢失后核实', acceptance: '不误改负责人'
  });
  const claim = {op: 'claim', task_id: task.task_id, expected_version: 1, request_id: randomUUID()};
  await dropReply(bob, claim);
  const b2 = await t.login('bob');
  const before = await t.snapshot(b2);
  assert.equal(before.tasks[0].assignee_id, bob.member.id);
  assert.equal(before.tasks[0].assignment, 'claimed');
  assert.equal(before.tasks[0].version, 2);
  await t.change(a2, {
    op: 'assign', task_id: task.task_id, expected_version: 2, assignee_id: carol.member.id
  });
  const lookup=(session,body)=>t.request('/v1/receipt',{session,body});
  assert.deepEqual((await lookup(carol,claim)).body,{found:false});
  assert.deepEqual((await lookup(b2,{...claim,request_id:randomUUID()})).body,{found:false});
  assert.equal((await lookup(b2,{...claim,expected_version:7})).status,409);
  const confirmed=await lookup(b2,claim);
  assert.equal(confirmed.body.found,true);
  assert.equal(confirmed.body.receipt.version,2);
  const receipt = await t.change(b2, claim);
  assert.equal(receipt.version, 2, '应回读原回执');
  t.revoke(bob);
  assert.equal((await lookup(bob,claim)).status,401);
  const retry = session => t.request('/v1/change', {session, body: claim});
  assert.equal((await retry(bob)).status, 401);
  assert.equal((await retry(carol)).status, 409);
  const latest = await t.snapshot(b2);
  assert.equal(latest.tasks[0].assignee_id, carol.member.id);
  assert.equal(latest.tasks[0].assignment, 'assigned');
  assert.equal(latest.tasks[0].version, 3);
  assert.equal(latest.events.length, 4);
  assert.equal(latest.events.filter(e => e.kind === 'claim').length, 1);
  console.log('通过 · 创建和认领回包丢失后可重试，重启、换设备、改派和撤权时不会重做写入');
} finally {
  await t.close();
}
