/**
 * C 组 · 边界与异常补充测试（test-cases.md C1-C11，C12 跳过）：
 * spawn `workbench.exe --mcp`，JSON-RPC over stdio。
 * C1-C7/C9-C11 用单进程单临时库；C8 WAL 并发用双进程共享同一 DB。
 * S4/C9 错误码分流断言挂在单进程部分末尾（tools/call 的 JSON-RPC error.code）。
 * 用法：node scripts/mcp-edge.mjs [path-to-workbench.exe]
 */
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { isolatedWorkspace, assertBinarySupportsIsolation, startupIsolationChecks } from './isolation.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const exe = process.argv[2]
  || resolve(__dirname, '../src-tauri/target/debug/workbench.exe');

let passed = 0, failed = 0;
const ok = (cond, name) => {
  if (cond) { passed++; console.log(`  ✓ ${name}`); }
  else { failed++; console.error(`  ✗ ${name}`); }
};

/** 一个 MCP stdio 会话（env 由调用方给，默认继承当前进程；DB 路径由 WORKBENCH_DATA_DIR 决定） */
function mcpSession(label, env = process.env) {
  const child = spawn(exe, ['--mcp'], {
    env,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  let buf = '';
  const pending = new Map();
  let nextId = 1;
  child.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let idx;
    while ((idx = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, idx).trim();
      buf = buf.slice(idx + 1);
      if (!line) continue;
      let msg;
      try { msg = JSON.parse(line); } catch { continue; }
      if (msg.id !== undefined && pending.has(msg.id)) {
        pending.get(msg.id)(msg);
        pending.delete(msg.id);
      }
    }
  });
  const req = (method, params = {}) => {
    const id = nextId++;
    return new Promise((res, rej) => {
      pending.set(id, res);
      child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
      setTimeout(() => { if (pending.has(id)) { pending.delete(id); rej(new Error(`timeout[${label}]: ${method}`)); } }, 15000);
    });
  };
  const tool = async (name, args = {}) => {
    const r = await req('tools/call', { name, arguments: args });
    if (r.error) throw new Error(`${name}: ${JSON.stringify(r.error)}`);
    const res = r.result;
    if (res.isError) throw new Error(`${name} isError: ${JSON.stringify(res.content)}`);
    if (res.structuredContent !== undefined) return res.structuredContent;
    const text = (res.content || []).filter(c => c.type === 'text').map(c => c.text).join('');
    try { return JSON.parse(text); } catch { return text; }
  };
  const init = async () => {
    await req('initialize', {
      protocolVersion: '2025-06-18', capabilities: {},
      clientInfo: { name: `mcp-edge-${label}`, version: '0.1.0' },
    });
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\n');
  };
  return { child, req, tool, init, kill: () => child.kill() };
}

const ws = isolatedWorkspace('wb-edge-');
// fail closed：旧 exe 无标识不执行；probe 无 DB 副作用后才 spawn
const probe = assertBinarySupportsIsolation(exe, ws);
const tmp = ws.root;
const dbPath = ws.dbPath;
const S = mcpSession('main', ws.env);
const tool = S.tool;
/** S4/C9：tools/call 的 JSON-RPC 错误码断言（校验类=-32602 / 内部错=-32603） */
const expectErrCode = async (name, args, code, label, msg) => {
  const r = await S.req('tools/call', { name, arguments: args });
  const detail = `（期望 code=${code}，实际 ${JSON.stringify(r.error)}）`;
  ok(!!r.error, `${label}：返回错误${detail}`);
  if (!r.error) return;
  ok(r.error.code === code, `${label}：code=${code}${detail}`);
  if (msg !== undefined) ok(r.error.message === msg, `${label}：消息文本不变（实际 ${JSON.stringify(r.error.message)}）`);
};

try {
  await S.init();

  console.log('== 隔离（能力闸 + 统一数据根） ==');
  for (const c of startupIsolationChecks(ws, probe)) ok(c.cond, c.name);

  // 外部工作流完整，内置助理不再接收请求。
  console.log('== MCP 能力面 ==');
  const edgeTools = (await S.req('tools/list', {})).result?.tools || [];
  const edgeNames = edgeTools.map(t => t.name);
  for (const n of ['get_work_focus', 'get_todo']) ok(edgeNames.includes(n), '工作接续接口 ' + n);
  ok(edgeNames.length === 49, `工具总数=49（实际 ${edgeNames.length}）`);
  for (const n of ['assign_todo_agent','dispatch_task','dispatch_business_task']) {
    ok(!edgeNames.includes(n), '派发工具已撤下 ' + n);
  }
  const schema = name => edgeTools.find(t => t.name === name)?.inputSchema?.properties;
  ok(schema('resolve_decision')?.todo_title && schema('search_notes')?.note_id, '落定标题和来源查询字段可发现');
  for (const n of ['list_agents','list_agent_tasks','get_agent_task','cancel_task']) {
    ok(edgeNames.includes(n), '历史兼容接口 ' + n);
  }
  const forbiddenEdge = edgeNames.filter(n => /approve|grant|create_agent|update_agent|delete_agent|set_agent/i.test(n));
  ok(forbiddenEdge.length === 0, `MCP 无批准/授权/roster 写工具（实际 ${forbiddenEdge.join(',') || '无'}）`);

  // ---------- C5 空库板块进度（须最先执行） ----------
  // 默认种子板块已留空（2026-10-11 A5）：先断言空库 list_boards 为空数组不报错，
  // 再通过 MCP 新建板块，核验初始进度。
  console.log('== C5 空库板块进度 ==');
  const boardsEmpty = (await tool('list_boards')).items;
  ok(Array.isArray(boardsEmpty) && boardsEmpty.length === 0,
    `C5 空库 list_boards 返回空数组（默认种子留空；实际 ${boardsEmpty.length}）`);
  for (const [name,color] of [['程序','#5b8def'],['美术','#e8833a'],['关卡','#5dbb6a'],['音乐','#a678e3']]) {
    await tool('create_board',{name,color});
  }
  const boards0 = (await tool('list_boards')).items;
  ok(boards0.length === 4 && boards0.every(b => b.pct === 0 && b.manual === false),
    `C5 预置板块（无待办）全部 pct=0 manual=false（${boards0.length} 个板块）`);

  // ---------- C1 跨年周报告（跳过：MCP complete_todo 无法回填 done_at，无法通过公共接口构造数据；聚合与跨年周口径已由 A 组单测 weekly_aggregation_with_compare 直接覆盖，见 docs/history/test-cases.md） ----------
  console.log('== C1 跨年周 == [跳过] A 组单测已覆盖（MCP 无法回填 done_at）');

  // ---------- C2 月报环比（跳过：同 C1 根因；环比口径 compare_prev 已由 A 组单测覆盖） ----------
  console.log('== C2 月报环比 == [跳过] A 组单测已覆盖（MCP 无法回填 done_at）');

  // ---------- C3 B 层只追加 ----------
  console.log('== C3 B 层只追加 ==');
  await tool('write_report_section', { period_type: 'day', period_key: '2026-10-10', content: 'C3 第一条' });
  await tool('write_report_section', { period_type: 'day', period_key: '2026-10-10', content: 'C3 第二条' });
  const dRep = await tool('read_report', { period_type: 'day', period_key: '2026-10-10' });
  ok(dRep.layer_b.length === 2, `C3 layer_b 长度=2（实际 ${dRep.layer_b.length}）`);
  ok(dRep.layer_b[0]?.content === 'C3 第一条' && dRep.layer_b[1]?.content === 'C3 第二条',
    'C3 layer_b 顺序为写入顺序');
  // 隔离验收：未设置 export_dir 时，联动导出必须落统一数据根（忽略显式根会写真实文档目录）
  const edgeExportFile = join(ws.homeDir, 'reports', 'daily', '2026-10-10.md');
  ok(existsSync(edgeExportFile) && readFileSync(edgeExportFile, 'utf8').includes('C3 第一条'),
    '隔离：联动导出真实文件落统一数据根且内容正确（reports/daily/2026-10-10.md）');

  // ---------- C4 update_todo 传 due_date="" 清除 ----------
  console.log('== C4 due_date 空串清除 ==');
  const t4 = await tool('create_todo', { title: 'C4 待办', start_date: '2026-10-10', due_date: '2026-10-15' });
  for (const [action, params] of [['schedule_todo', {date:'2026-10-16'}], ['update_todo', {start_date:'2026-10-17'}]]) {
    let denied = false;
    const old = await tool('get_todo', {id:t4.id});
    try { await tool(action, {id:t4.id, ...params}); } catch (e) { denied = String(e).includes('allow_after_due'); }
    const same = await tool('get_todo', {id:t4.id});
    ok(denied && same.start_date === old.start_date && same.due_date === old.due_date, action + ' 未确认不改期');
    const moved = await tool(action, {id:t4.id, ...params, allow_after_due:true});
    ok(moved.start_date === (params.date || params.start_date) && moved.due_date === old.due_date, action + ' 保留截止日');
  }
  await tool('schedule_todo', {id:t4.id, date:t4.start_date});
  const t4u = await tool('update_todo', { id: t4.id, due_date: '' });
  const t4v = await tool('update_todo', {id:t4.id, expected:t4u, note:'已核对进度'});
  ok(t4v.note==='已核对进度', 'C4 快照一致时允许写入');
  let rejected=false;
  try { await tool('update_todo', {id:t4.id, expected:t4u, note:'过时内容'}); }
  catch (err) { rejected=String(err).includes('任务已被更新'); }
  ok(rejected, 'C4 旧快照写入被拒绝且解释冲突');
  ok((await tool('get_todo',{id:t4.id})).note===t4v.note, 'C4 冲突不覆盖最新内容');
  ok(t4u.due_date === null || t4u.due_date === undefined, `C4 due_date 被清除（实际 ${JSON.stringify(t4u.due_date)}）`);

  // ---------- C6 list_todos 不传日期区间 ----------
  console.log('== C6 list_todos 无区间返回全部排期待办 ==');
  const all = (await tool('list_todos', {})).items;
  const scheduledCount = 1; // C4×1（C1/C2 已跳过，不再产生排期待办）
  ok(all.length === scheduledCount && all.every(t => t.start_date),
    `C6 返回全部 ${scheduledCount} 条排期待办且 start_date 非空（实际 ${all.length}）`);

  // ---------- C7 search_notes 全空参数 ----------
  console.log('== C7 search_notes 全空参数 ==');
  await tool('add_quick_note', { date: '2026-10-09', content: 'C7 较早的随手记' });
  await tool('add_quick_note', { date: '2026-10-10', content: 'C7 较晚的随手记' });
  const notes = (await tool('search_notes', {})).items;
  ok(notes.length === 2, `C7 返回全部随手记（实际 ${notes.length}）`);
  ok(notes[0]?.date >= notes[1]?.date, `C7 按日期倒序（${notes[0]?.date} ≥ ${notes[1]?.date}）`);

  // ---------- C9 非法周 key ----------
  console.log('== C9 非法周 key ==');
  try { await tool('read_report', { period_type: 'week', period_key: '2026-W54' }); ok(false, 'C9 2026-W54 应报错'); }
  catch { ok(true, 'C9 2026-W54 返回错误'); }
  try { await tool('read_report', { period_type: 'week', period_key: '2026-41' }); ok(false, 'C9 2026-41 应报错'); }
  catch { ok(true, 'C9 2026-41（缺 W 前缀）返回错误'); }

  // ---------- C10 已落定决定再次 resolve ----------
  console.log('== C10 状态机保护：decided 再 resolve ==');
  const dec = await tool('create_decision', { title: 'C10 待决定' });
  await tool('resolve_decision', { id: dec.id, resolution: '做', spawn_todo: false });
  try { await tool('resolve_decision', { id: dec.id, resolution: '再改', spawn_todo: false }); ok(false, 'C10 二次 resolve 应报错'); }
  catch { ok(true, 'C10 decided 项再次 resolve 返回错误'); }

  // ---------- C11 drop_decision 空理由 ----------
  console.log('== C11 drop_decision 空理由 ==');
  const dec2 = await tool('create_decision', { title: 'C11 待决定' });
  try { await tool('drop_decision', { id: dec2.id, reason: '' }); ok(false, 'C11 空理由应报错'); }
  catch { ok(true, 'C11 空理由 drop 返回错误'); }

  // ---------- V2 三态 / 项目 / 链接边界 ----------
  console.log('== V2 边界：三态 / 项目 / 链接 ==');
  try { await tool('set_todo_status', { id: 'no-such-id', status: 'done' }); ok(false, 'V2 不存在 id 三态切换应报错'); }
  catch { ok(true, 'V2 set_todo_status 不存在 id 返回错误'); }
  try { await tool('set_todo_status', { id: t4.id, status: 'wip' }); ok(false, 'V2 非法 status 应报错'); }
  catch { ok(true, 'V2 非法 status 返回错误'); }
  const t4chk = (await tool('list_todos', {})).items.find(t => t.id === t4.id);
  ok(t4chk && t4chk.status === 'todo', `V2 非法 status 不改变原状态（实际 ${t4chk?.status}）`);
  try { await tool('create_project', { name: '  ', color: '#fff' }); ok(false, 'V2 空项目名应报错'); }
  catch { ok(true, 'V2 空项目名返回错误'); }
  try { await tool('create_project', { name: 'x', color: 'blue' }); ok(false, 'V2 非法项目颜色应报错'); }
  catch { ok(true, 'V2 非法项目颜色返回错误'); }
  try { await tool('list_link_folders', { project_id: 'no-such' }); ok(false, 'V2 不存在项目列文件夹应报错'); }
  catch { ok(true, 'V2 list_link_folders 不存在项目返回错误'); }
  try { await tool('add_link', { folder_id: 'no-such', title: 'x', url: 'https://a.io' }); ok(false, 'V2 不存在文件夹加链接应报错'); }
  catch { ok(true, 'V2 add_link 不存在文件夹返回错误'); }
  const ltNone = (await tool('list_todos', { project_id: 'no-such' })).items;
  ok(ltNone.length === 0, `V2 list_todos 不存在项目过滤 → 空（实际 ${ltNone.length}）`);
  const snNone = (await tool('search_notes', { project_id: 'no-such' })).items;
  ok(snNone.length === 0, `V2 search_notes 不存在项目过滤 → 空（实际 ${snNone.length}）`);

  // ---------- 批 1 补全边界：写工具项目维度校验 ----------
  console.log('== 批 1 补全边界：项目维度校验 ==');
  try { await tool('create_todo', { title: 'x', project_id: 'no-such' }); ok(false, '批1 create_todo 不存在项目应报错'); }
  catch { ok(true, '批1 create_todo 不存在项目返回错误'); }
  try { await tool('update_todo', { id: t4.id, project_id: 'no-such' }); ok(false, '批1 update_todo 不存在项目应报错'); }
  catch { ok(true, '批1 update_todo 不存在项目返回错误'); }
  try { await tool('add_quick_note', { date: '2026-10-10', content: 'x', project_id: 'no-such' }); ok(false, '批1 add_quick_note 不存在项目应报错'); }
  catch { ok(true, '批1 add_quick_note 不存在项目返回错误'); }
  try { await tool('create_decision', { title: 'x', project_id: 'no-such' }); ok(false, '批1 create_decision 不存在项目应报错'); }
  catch { ok(true, '批1 create_decision 不存在项目返回错误'); }
  const lbNone = (await tool('list_backlog', { project_id: 'no-such' })).items;
  ok(lbNone.length === 0, `批1 list_backlog 不存在项目过滤 → 空（实际 ${lbNone.length}）`);
  const ldNone = (await tool('list_decisions', { project_id: 'no-such' })).items;
  ok(ldNone.length === 0, `批1 list_decisions 不存在项目过滤 → 空（实际 ${ldNone.length}）`);

  console.log('== 旧助理记录兼容边界 ==');
  ok((await tool('list_agents', {})).items.length === 0, 'V3 list_agents 空库 → 空');
  ok((await tool('list_agent_tasks', {})).items.length === 0, 'V3 list_agent_tasks 空库 → 空');
  try { await tool('get_agent_task', { id: 'no-such' }); ok(false, 'V3 get_agent_task 不存在应报错'); }
  catch { ok(true, 'V3 get_agent_task 不存在返回错误'); }
  try { await tool('cancel_task', { id: 'no-such' }); ok(false, 'V3 cancel_task 不存在应报错'); }
  catch { ok(true, 'V3 cancel_task 不存在返回错误'); }
  try { await tool('list_agent_tasks', { status: 'bogus' }); ok(false, 'V3 非法任务状态应报错'); }
  catch { ok(true, 'V3 非法任务状态返回错误'); }
  const tUnassigned = await tool('create_todo', { title: 'V3 未指派待办' });
  // 旧名册仅回摘要，不下发 config_json。
  const tsV3 = '2026-10-11 10:00:00';
  const seed = new DatabaseSync(dbPath);
  seed.exec('PRAGMA busy_timeout = 5000');
  seed.prepare(
    `INSERT INTO agent_roster (id, name, kind, config_json, enabled, sort_order, created_at, updated_at, deleted)
     VALUES ('a-off', 'OffBot', 'cli', '{"api_key_env":"WB_TOKEN"}', 0, 0, ?, ?, 0)`
  ).run(tsV3, tsV3);
  seed.prepare(
    `INSERT INTO todos (id, board_id, milestone_id, title, note, start_date, due_date, done, done_at,
                        status, project_id, assigned_agent_id, sort_order, created_at, updated_at, deleted)
     VALUES ('t-off', NULL, NULL, 'V3 停用 agent 待办', '', NULL, NULL, 0, NULL, 'todo', NULL, 'a-off', 0, ?, ?, 0)`
  ).run(tsV3, tsV3);
  seed.close();
  const offAgents = (await tool('list_agents', {})).items;
  ok(offAgents.length === 1 && offAgents[0].enabled === false && offAgents[0].role === null,
    'V3 list_agents 含停用 agent（无 role 键 → null）');
  ok(!('config_json' in offAgents[0]), 'V3 list_agents 不下发 config_json（环境变量名引用串也不下发）');
  await expectErrCode('dispatch_task', {id:'t-off'}, -32602, '停用助理不能派发', 'tool not found');

  // ---------- Slice 1 skill 资源边界 ----------
  console.log('== Slice 1 skill 资源边界 ==');
  const tplsEdge = await S.req('resources/templates/list', {});
  ok((tplsEdge.result?.resourceTemplates || []).length === 9, 'resource 模板 = 9');
  // 未配置 skills.dir：读索引不报错、恒出表头（目录内容不参与断言）
  const idxDefault = await S.req('resources/read', { uri: 'workbench://skills' });
  ok((idxDefault.result?.contents?.[0]?.text || '').includes('| 名称 | 类 | scope | 版本 | 状态 | inject |'),
    '未配置 skills.dir：索引仍出表头');
  // skills.dir 指向空目录 → 空索引（不报错，不种子——种子只在进程首启且目录为空时写）
  const emptySkills = mkdtempSync(join(tmpdir(), 'wb-edge-skills-'));
  {
    const s = new DatabaseSync(dbPath);
    s.exec('PRAGMA busy_timeout = 5000');
    s.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)").run(emptySkills);
    s.close();
  }
  const idxEmpty = await S.req('resources/read', { uri: 'workbench://skills' });
  const tEmpty = idxEmpty.result?.contents?.[0]?.text || '';
  ok(tEmpty.includes('共 0 个') && tEmpty.includes('暂无 skill 文件'),
    '空 skill 目录：索引 0 个 + 空提示');
  // 未知 name / 未知 URI：同为校验类错误 -32602，消息文本与领域层一致
  const rUnknownSkill = await S.req('resources/read', { uri: 'workbench://skill/不存在' });
  ok(rUnknownSkill.error?.code === -32602 && rUnknownSkill.error?.message === '未知 skill: 不存在',
    `未知 skill name → invalid_params(-32602)（实际 ${JSON.stringify(rUnknownSkill.error)}）`);
  const rUnknownProjectSkills = await S.req('resources/read', { uri: 'workbench://project-skills/no-such-project' });
  ok(rUnknownProjectSkills.error?.code === -32602,
    `未知 project-skills 项目 id → invalid_params(-32602)（实际 ${JSON.stringify(rUnknownProjectSkills.error)}）`);
  const rUnknownUri = await S.req('resources/read', { uri: 'workbench://bogus' });
  ok(rUnknownUri.error?.code === -32602, `未知 resource URI → invalid_params(-32602)（实际 ${JSON.stringify(rUnknownUri.error)}）`);
  // 概览 resource：空库可读（四段齐出，无数据段以占位符呈现）
  const stEdge = await S.req('resources/read', { uri: 'workbench://status' });
  const tStatusEdge = stEdge.result?.contents?.[0]?.text || '';
  ok(tStatusEdge.includes('# 工作台概览') && tStatusEdge.includes('## 进行中任务（0）')
    && tStatusEdge.includes('## 最近 7 天事件流'), '概览 resource 空库可读（无数据段占位）');

  // ---------- MCP 补全 P0 边界（G1/G2/G3） ----------
  console.log('== P0 补全边界：list_links / write_report_section 非 day / get_upcoming ==');
  // G1：不存在文件夹列链接 → 校验类错误
  await expectErrCode('list_links', { folder_id: 'no-such' }, -32602, 'G1 list_links 不存在文件夹');
  // G2：非 day 周期非法 key 仍是校验类错误（导出链路不改变错误码口径）
  await expectErrCode('write_report_section', { period_type: 'week', period_key: '2026-W54', content: 'x' }, -32602, 'G2 非法周 key 写 B 层');
  await expectErrCode('write_report_section', { period_type: 'year', period_key: '26', content: 'x' }, -32602, 'G2 短年 key 写 B 层');
  // G3：days=0 → 空窗口（今天排除、今天+0 不含）；省略 days 不报错
  const upZero = (await tool('get_upcoming', { days: 0 })).items;
  ok(Array.isArray(upZero) && upZero.length === 0, `G3 get_upcoming days=0 → 空（实际 ${upZero.length}）`);
  const upDefault = (await tool('get_upcoming', {})).items;
  ok(Array.isArray(upDefault), `G3 get_upcoming 省略 days 正常返回（实际 ${upDefault.length} 条）`);

  // ---------- MCP 补全 P1 边界（G4–G8） ----------
  console.log('== P1 补全边界：update_quick_note / 项目写面 / update_milestone / source_note_id ==');
  await expectErrCode('update_quick_note', { id: 'no-such', content: 'x' }, -32602, 'G4 不存在随手记');
  await expectErrCode('update_project', { id: 'no-such', name: 'x' }, -32602, 'G6 update_project 不存在项目');
  await expectErrCode('archive_project', { id: 'no-such', archived: true }, -32602, 'G6 archive_project 不存在项目');
  await expectErrCode('update_milestone', { id: 'no-such', title: 'x' }, -32602, 'G7 不存在里程碑');
  await expectErrCode('create_decision', { title: 'x', source_note_id: 'no-such' }, -32602, 'G8 不存在随手记转化');
  // G6 非法颜色 / G7 非法日期 / G4 空内容（真实对象先行创建）
  const eProj = await tool('create_project', { name: 'P1 边界项目', color: '#5b8def' });
  await expectErrCode('update_project', { id: eProj.id, color: 'red' }, -32602, 'G6 非法颜色');
  const eNote = await tool('add_quick_note', { date: '2026-10-10', content: 'P1 边界随手记' });
  await expectErrCode('update_quick_note', { id: eNote.id, content: '  ' }, -32602, 'G4 空白内容', '随手记内容不能为空');
  await expectErrCode('list_report_completions',{period_type:'day',period_key:'2026-02-30'}, -32602, '无效报告日期不产生来源');
  await expectErrCode('create_board', { name:'  ',color:'#112233' }, -32602, '拒绝空白板块名');
  await expectErrCode('create_board', { name:'错误',color:'red' }, -32602, '拒绝无效板块颜色');
  const eMs = await tool('create_milestone', { board_id: boards0[0].id, title: 'P1 边界里程碑', target_date: '2026-11-01' });
  await expectErrCode('update_milestone', { id: eMs.id, target_date: 'bad' }, -32602, 'G7 非法目标日期');
  const eMsKeep = await tool('update_milestone', { id: eMs.id, title: 'P1 边界里程碑 V2' });
  ok(eMsKeep.target_date === '2026-11-01', 'G7 省略 target_date 保留原值');
  const eMsClear = await tool('update_milestone', { id: eMs.id, target_date: '' });
  ok(eMsClear.target_date === null || eMsClear.target_date === undefined, 'G7 空串清除目标日期');

  // ---------- MCP 补全 P2 边界（G9/G10/G11） ----------
  console.log('== P2 补全边界：list_boards include_archived / get_setting 白名单 / status 段 ==');
  // G10：白名单外键（注册内用户键 / internal 键 / 未知键）一律 -32602
  await expectErrCode('get_setting', { key: 'backup.enabled' }, -32602, 'G10 非白名单注册键');
  await expectErrCode('get_setting', { key: 'seed_version' }, -32602, 'G10 internal 键');
  await expectErrCode('get_setting', { key: 'no.such' }, -32602, 'G10 未知键');
  // G10：白名单键未设置 → null（不报错）
  const gsTheme = (await tool('get_setting', { key: 'theme' })).value;
  ok(gsTheme === null || gsTheme === undefined, 'G10 白名单键未设置 → null');
  // G9：归档板块放行（直写库预置；b-edge-4 归档后默认 3 / include_archived 4）
  {
    const s9 = new DatabaseSync(dbPath);
    s9.exec('PRAGMA busy_timeout = 5000');
    s9.prepare(`UPDATE boards SET archived=1 WHERE id=?`).run(boards0[3].id);
    s9.close();
  }
  const bActive = (await tool('list_boards', {})).items;
  ok(bActive.length === 3 && bActive.every(b => !b.archived), `G9 默认过滤归档（实际 ${bActive.length}）`);
  const bAll = (await tool('list_boards', { include_archived: true })).items;
  ok(bAll.length === 4 && bAll.some(b => b.id === boards0[3].id && b.archived),
    `G9 include_archived 放行归档板块（实际 ${bAll.length}）`);
  // G11：status resource 含板块进度 / 悬置决定段
  const stG11 = await S.req('resources/read', { uri: 'workbench://status' });
  const tG11 = stG11.result?.contents?.[0]?.text || '';
  ok(tG11.includes('## 板块进度与悬置决定') && tG11.includes('- 悬置决定：'),
    'G11 status 含板块进度与悬置决定段');

  // ---------- V6 / E1 边界：phase 哨兵 + keyword 未检索 / 上限与截断 ----------
  console.log('== V6 / E1 边界（phase 哨兵 + keyword 上限） ==');
  {
    const seedMb = new DatabaseSync(dbPath);
    seedMb.exec('PRAGMA busy_timeout = 5000');
    seedMb.prepare(
      `INSERT INTO boards (id, name, color, sort_order, archived, created_at, updated_at, deleted)
       VALUES ('b-e1', 'E1 边界板块', '#a678e3', 9, 0, '2026-01-01 00:00:00', '2026-01-01 00:00:00', 0)`
    ).run();
    seedMb.close();
  }
  const em = await tool('create_milestone', { board_id: 'b-e1', title: '边界里程碑', phase: '   ' });
  ok(em.phase === null || em.phase === undefined, 'V6 纯空白 phase 归 NULL（未分期）');
  const em2 = await tool('update_milestone', { id: em.id, title: '边界里程碑 V2' });
  ok(em2.phase === null || em2.phase === undefined, 'V6 省略 phase = 不改（仍为 NULL）');
  // E1：空串 / 纯空白关键词 = 未检索（等价于不带关键词，且不触发上限）
  const baseList = (await tool('list_todos', {})).items.length;
  for (const kw of ['', '   ']) {
    const r = await tool('list_todos', { keyword: kw });
    ok(r.items.length === baseList && r.truncated === false,
      `E1 keyword ${JSON.stringify(kw)} 按未检索处理（与不带同集）`);
  }
  // E1：上限 200 + truncated（直写库预置 205 条命中，避免 205 次工具调用）
  {
    const seedK = new DatabaseSync(dbPath);
    seedK.exec('PRAGMA busy_timeout = 5000');
    const ins = seedK.prepare(
      `INSERT INTO todos (id, board_id, milestone_id, title, note, start_date, due_date, done, done_at,
                          status, project_id, assigned_agent_id, sort_order, created_at, updated_at, deleted)
       VALUES (?, NULL, NULL, ?, '', NULL, NULL, 0, NULL, 'todo', NULL, NULL, 0, '2026-10-11 10:00:00', '2026-10-11 10:00:00', 0)`
    );
    for (let i = 0; i < 205; i++) ins.run(`k-${i}`, `边界批量命中 ${String(i).padStart(3, '0')}`);
    seedK.close();
  }
  const kAll = await tool('list_todos', { keyword: '边界批量命中', include_backlog: true });
  ok(kAll.items.length === 200 && kAll.truncated === true,
    `E1 keyword 上限 200 + truncated=true（实际 ${kAll.items.length}/${kAll.truncated}）`);
  const kNoKw2 = await tool('list_todos', { include_backlog: true });
  ok(kNoKw2.truncated === false && kNoKw2.items.length > 200,
    'E1 未带关键词不设上限、truncated 恒 false（旧行为不变）');

  // ---------- S4/C9 错误码分流：校验类 → invalid_params(-32602) ----------
  console.log('== S4 错误码分流（C9） ==');
  // 典型非法参数调用全部命中 invalid_params；消息文本与领域层一致
  await expectErrCode('create_todo', { title: '  ' }, -32602, '空标题', '待办标题不能为空');
  await expectErrCode('get_day', { date: 'not-a-date' }, -32602, '非法日期');
  for (const name of ['plugin_query','plugin_action']) {
    await expectErrCode(name, {plugin_id:'hello-world',action:'test',params:{}}, -32602, '静态插件没有扩展操作');
    await expectErrCode(name, {plugin_id:'../other',action:'test',params:{}}, -32602, '插件编号限本地目录名');
  }
  await expectErrCode('list_plugin_extensions', {plugin_id:'hello-world'}, -32602, '不向外部客户端交付静态插件资料');
  await expectErrCode('list_todos', { from: '2026-10-01' }, -32602, '单边区间', 'from 与 to 必须同时提供');
  await expectErrCode('set_todo_status', { id: t4.id, status: 'wip' }, -32602, '非法 status');
  await expectErrCode('complete_todo', { id: t4.id, done_at: '2999-01-01' }, -32602, '未来 done_at');
  await expectErrCode('complete_todo', { id: 'no-such-id' }, -32602, '不存在 id');
  await expectErrCode('create_project', { name: 'x', color: 'blue' }, -32602, '非法颜色');
  // P2 首项：季/年报同样只有合法 key 才放行（无效 key 仍归校验类）
  await expectErrCode('read_report', { period_type: 'quarter', period_key: '2026-Q5' }, -32602, '非法季度 key');
  await expectErrCode('read_report', { period_type: 'year', period_key: '2026-13' }, -32602, '非法年 key');
  // 非法 URL（先备真实项目 + 文件夹，URL 校验在文件夹存在性之后）
  const s4proj = await tool('create_project', { name: 'S4 链接项目', color: '#5b8def' });
  const s4folder = await tool('create_link_folder', { project_id: s4proj.id, name: 'S4 文件夹' });
  await expectErrCode('add_link', { folder_id: s4folder.id, title: 'x', url: 'ftp://bad' }, -32602, '非法 URL');
  // 用临时库模拟升级前曾经启用的配置和未结束记录。
  const seed2 = new DatabaseSync(dbPath);
  seed2.exec('PRAGMA busy_timeout = 5000');
  seed2.prepare(
    `INSERT INTO agent_roster (id, name, kind, config_json, enabled, sort_order, created_at, updated_at, deleted)
     VALUES ('a-on', 'OnBot', 'pi', '{"role":"S4 Pi"}', 1, 1, ?, ?, 0)`
  ).run(tsV3, tsV3);
  seed2.prepare(
    `INSERT INTO todos (id, board_id, milestone_id, title, note, start_date, due_date, done, done_at,
                        status, project_id, assigned_agent_id, sort_order, created_at, updated_at, deleted)
     VALUES ('t-on', NULL, NULL, 'S4 派发待办', '', NULL, NULL, 0, NULL, 'todo', NULL, 'a-on', 0, ?, ?, 0)`
  ).run(tsV3, tsV3);
  const legacyTask = seed2.prepare(
    `INSERT INTO agent_tasks(id, agent_id, prompt, status, created_at, updated_at)
     VALUES (?, 'a-on', '旧任务', ?, ?, ?)`
  );
  for (const state of ['queued','running','awaiting_approval']) {
    legacyTask.run('old-'+state,state,tsV3,tsV3);
  }
  seed2.close();
  const countLegacy = () => {
    const d = new DatabaseSync(dbPath, { readOnly: true });
    try {
      return ['agent_tasks','sessions','approval_requests','pi_turns','session_grants'].map(table =>
        d.prepare('SELECT COUNT(*) AS n FROM ' + table).get().n
      ).join(',');
    } finally { d.close(); }
  };
  const legacyCounts = countLegacy();
  const legacyAgents = (await tool('list_agents', {})).items;
  ok(legacyAgents.find(a => a.id === 'a-on')?.enabled === false, '旧名册不能让外部客户端误以为还有可用助理');
  await expectErrCode('dispatch_task', {id:'t-on'}, -32602, '已指派旧待办也不接收派发', 'tool not found');
  await expectErrCode('assign_todo_agent', {todo_id:tUnassigned.id, agent_id:'a-on'}, -32602, '拒绝旧客户端指派', 'tool not found');
  await expectErrCode('dispatch_business_task', {agent_id:'a-on', prompt:'历史请求', scopes:['reports']},
    -32602, '拒绝新建独立任务', 'tool not found');
  ok((await tool('get_todo', {id:tUnassigned.id})).assigned_agent_id == null, '撤下的工具不能指派待办');
  const beforeStatus = (await S.req('resources/read', {uri:'workbench://status'})).result.contents[0].text;
  ok(!beforeStatus.includes('OnBot') && !beforeStatus.includes('旧任务'), '历史助理作业不进入工作台状态');
  const changed = await tool('set_todo_status', {id:'t-on',status:'doing'});
  ok(changed.status === 'doing', '旧指派待办可以继续由用户处理');
  const activity = (await S.req('resources/read', {uri:'workbench://status'})).result.contents[0].text;
  ok(activity.includes('`t-on`') && !activity.includes('OnBot'), '进行中区域显示普通待办和来源 ID');
  await tool('set_todo_status', {id:'t-on',status:'todo'});
  ok(countLegacy() === legacyCounts, '已移除工具和普通状态变更未生成任务、会话、审批、轮次或授权');
  const audit = new DatabaseSync(dbPath, { readOnly: true });
  ok(audit.prepare("SELECT enabled FROM agent_roster WHERE id='a-on'").get()?.enabled === 1,
    '历史配置原值保留，不写回停用标记');
  audit.close();

  await expectErrCode('cancel_task', {id:'no-such'}, -32602, '取消不存在任务', '任务不存在或已删除');
  for (const state of ['queued','running','awaiting_approval']) {
    const id = 'old-' + state;
    const cancelled = await tool('cancel_task', {id});
    const expected = state === 'awaiting_approval' ? 'cancelled' : 'failed';
    ok(cancelled.previous_status === state && cancelled.status === expected, '历史任务可取消 ' + state);
    ok((await tool('get_agent_task', {id})).status === expected, '取消后的终态可回读 ' + state);
    await expectErrCode('cancel_task', {id}, -32602, '终态任务再次取消 ' + state);
  }
  ok(countLegacy() === legacyCounts, '历史取消保留记录，无执行副作用');

  // 全景：同名跨日、来源回查和按需派生，所有业务操作经过 stdio。
  {
    const p = await tool('create_project', {name:'体验复验', color:'#126355'});
    const input = {project_id:p.id, title:'提交试用包', start_date:'2026-12-16'};
    const t = await tool('create_todo', {...input, due_date:'2026-12-18'});
    await tool('create_todo', {...input, due_date:'2026-12-22'});
    const f = await tool('get_work_focus', {project_id:p.id, date:'2026-12-18', days:1, include_overdue:false});
    ok(f.scheduled.length === 0 && f.deadlines.length === 1 && f.deadlines[0].id === t.id, '跨日同名任务精确命中');
    const note = await tool('add_quick_note', {project_id:p.id,date:'2026-12-16',content:'走查问题'});
    const d = await tool('create_decision', {source_note_id:note.id,title:'采用新版？'});
    const args = {id:d.id,resolution:'采用',spawn_todo:true,todo_title:'替换旧版入口'};
    const result = await tool('resolve_decision', args);
    const action = await tool('get_todo', {id:result.spawned_todo_id});
    ok(action.project_id === p.id && action.title === args.todo_title && !action.start_date, '落定并按指定行动标题生成未排期待办，继承归属');
    try { await tool('resolve_decision', args); ok(false,'重复落定应拒绝'); }
    catch { ok((await tool('list_backlog', {project_id:p.id})).items.length === 1,'重复落定不产生第二项'); }
    const pure = await tool('create_decision', {project_id:p.id,title:'保留历史？'});
    const only = await tool('resolve_decision', {id:pure.id,resolution:'保留',spawn_todo:false});
    ok(!only.spawned_todo_id && (await tool('list_backlog',{project_id:p.id})).items.length === 1,'只记结论无派生');
    await tool('archive_project', {id:p.id,archived:true});
    const archived = await tool('get_work_focus', {project_id:p.id, date:'2026-12-16'});
    ok(!archived.scheduled.length && !archived.deadlines.length, '归档项目离开全景');
  }

} catch (e) {
  failed++;
  console.error('C 组单进程部分异常：', e);
} finally {
  S.kill();
}

// ---------- C8 WAL 并发（双进程同一 DB） ----------
console.log('== C8 WAL 并发写 ==');
const ws8 = isolatedWorkspace('wb-edge-wal-');
const probe8 = assertBinarySupportsIsolation(exe, ws8);
const A = mcpSession('A', ws8.env);
const B = mcpSession('B', ws8.env);
try {
  await A.init();
  await B.init();
  for (const c of startupIsolationChecks(ws8, probe8)) ok(c.cond, c.name);
  let c8ok = true;
  for (let i = 0; i < 5; i++) {
    try {
      await A.tool('create_todo', { title: `C8-A-${i}`, start_date: '2026-10-10' });
      await B.tool('create_todo', { title: `C8-B-${i}`, start_date: '2026-10-10' });
    } catch (e) {
      c8ok = false;
      console.error(`  C8 第 ${i} 轮写入失败：${e.message}`);
    }
  }
  ok(c8ok, 'C8 两进程交替各写 5 条均成功');
  const la = (await A.tool('list_todos', {})).items;
  const lb = (await B.tool('list_todos', {})).items;
  ok(la.length === 10, `C8 进程 A 看到总数=10（实际 ${la.length}）`);
  ok(lb.length === 10, `C8 进程 B 看到总数=10（实际 ${lb.length}）`);
} catch (e) {
  failed++;
  console.error('C8 异常：', e);
} finally {
  A.kill();
  B.kill();
}

console.log(`\nC 组结果：${passed} 通过，${failed} 失败`);
process.exitCode = failed ? 1 : 0;
