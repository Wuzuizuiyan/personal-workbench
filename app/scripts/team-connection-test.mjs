/**
 * node scripts/team-connection-test.mjs path/to/workbench.exe [--legacy]
 * 使用新的隔离工作区。申请打开团队页会唤起主窗口，其正反例在
 * mcp/tests.rs 的内存 MCP 中执行。这里不发送打开、登录或授权请求。
 */
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { withMcp } from './desktop-fixture.mjs';
import { assertBinarySupportsIsolation, isolatedWorkspace } from './isolation.mjs';

const [, , program, mode] = process.argv;
assert.ok(program && (mode === undefined || mode === '--legacy') && process.argv.length <= 4,
  '用法 node scripts/team-connection-test.mjs path/to/workbench.exe [--legacy]');
const legacy = mode === '--legacy';
const exe = resolve(program);
const ws = isolatedWorkspace('wb-team-connection-');
const changed = ['team_connection', 'open_team'];
const privateRoutes = ['workspace_team', 'review_mcp_action', 'team_change', 'team_material', 'team_snapshot'];

try {
  // 混用两种入口时必须在打开个人库前退出。无有效授权编号，不会查询任何已发委托。
  assertBinarySupportsIsolation(exe, ws);
  const files = () => readdirSync(ws.root, { recursive: true }).sort();
  const initial = files();
  const mixed = spawnSync(exe, ['--mcp', '--team-mcp', 'malformed'], {
    cwd: ws.root, env: ws.env, windowsHide: true, timeout: 10000, encoding: 'utf8',
  });
  assert.equal(mixed.status, 64);
  assert.equal(mixed.stdout, '');
  assert.deepEqual(files(), initial);
  await withMcp(exe, ws, async (call, tools) => {
    assert.ok(existsSync(ws.dbPath));
    const query = async (action, params = {}) => (await call('desktop_query', { action, params })).result;
    for (const name of ['list_desktop_operations', 'desktop_query', 'desktop_action', 'get_day',
      'create_todo', 'get_todo', 'complete_todo', 'list_plugin_extensions']) assert.ok(tools.has(name), name);
    for (const name of [...changed, ...privateRoutes]) assert.ok(!tools.has(name), name);
    const { items, guide } = (await call('list_desktop_operations', {})).result;
    for (const action of privateRoutes) {
      assert.ok(!items.some(row => row.action === action));
      await assert.rejects(query(action), /list_desktop_operations/);
    }
    const team = items.filter(row => changed.includes(row.action));
    assert.deepEqual(team, legacy ? [] : [
      { action: 'team_connection', tool: 'desktop_query', params: [], review: false },
      { action: 'open_team', tool: 'desktop_action', params: ['server?'], review: true },
    ]);
    const title = '继续处理个人工作';
    assert.deepEqual((await call('list_todos', { include_backlog: true })).items, []);
    const { id } = await call('create_todo', { title });
    const before = await query('get_change_revision');
    let status = 'legacy';
    if (legacy) {
      await assert.rejects(query('team_connection'), /list_desktop_operations/);
    } else {
      assert.ok(guide.some(line => line.includes('team_connection') && line.includes('server_verified')));
      assert.ok(guide.some(line => line.includes('open_team') && line.includes('--team-mcp')));
      const result = await query('team_connection');
      status = result.status;
      assert.ok(['signed_out', 'unavailable'].includes(status), '新工作区不应复用其他登录');
      assert.deepEqual(result, {
        status, signed_in: status === 'signed_out' ? false : null,
        expires_at: null, server_verified: false, next: result.next,
      });
      assert.match(result.next, /本人/);
      assert.deepEqual((await call('desktop_query', { action: 'team_connection' })).result, result);
      for (const params of [{ server: 'https://team.invalid' }, { token: 'test-only' },
        { action: 'snapshot' }, { member_id: 'someone' }, { epoch: 'example' }]) {
        await assert.rejects(query('team_connection', params), /未知参数/);
      }
      await assert.rejects(call('desktop_action', { action: 'team_connection' }), /list_desktop_operations/);
    }
    await assert.rejects(query('open_team'), /list_desktop_operations/);
    assert.deepEqual(await query('get_change_revision'), before);
    assert.equal(existsSync(join(ws.root, 'workbench.mcp-requests')), false);
    assert.equal((await call('get_todo', { id })).title, title);
    assert.equal((await call('complete_todo', { id })).done, true);
    assert.equal((await call('get_todo', { id })).status, 'done');
    // 对照前版输出可核对所有旧工具名、桌面参数和确认要求是否保持一致。
    const previous = items.filter(row => !changed.includes(row.action));
    const signature = createHash('sha256')
      .update(JSON.stringify([[...tools].sort(), previous])).digest('hex');
    console.log(JSON.stringify({ status, mixed_exit: mixed.status, tools: tools.size, operations: items.length,
      previous_operations: previous.length, signature, personal_todo: 'done' }));
  });
} finally {
  assert.equal(dirname(resolve(ws.root)), resolve(tmpdir()));
  assert.match(basename(ws.root), /^wb-team-connection-[a-z0-9]+$/i);
  // Windows 在子进程退出前会持有 cwd。让 withMcp 的 stdin 关闭和退出处理先完成。
  await rm(ws.root, { recursive: true, force: true, maxRetries: 8 });
}
