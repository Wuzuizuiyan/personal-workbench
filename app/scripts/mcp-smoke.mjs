/**
 * MCP 冒烟测试（P0 验收核心 + P1 扩展）：
 * spawn `workbench.exe --mcp`，通过 stdio JSON-RPC 走完整闭环：
 * 读今日 → 写随手记 → 写日报 B 层 → 读报告验证 A/B 层 → resources 读取 → P1 工具链。
 * 用法：node scripts/mcp-smoke.mjs [path-to-workbench.exe]
 */
import { spawn } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync, existsSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { isolatedWorkspace, assertBinarySupportsIsolation, startupIsolationChecks } from './isolation.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const exe = process.argv[2]
  || resolve(__dirname, '../src-tauri/target/debug/workbench.exe');

// 统一数据根在首次 spawn 前就设好（2026-10-21）：DB / skills / 导出 / 插件种子全部临时目录，
// 不先污染真实目录再改 settings。
const ws = isolatedWorkspace('wb-mcp-');
// fail closed：静态标识 → 无 DB 副作用 probe → 路径校验；旧 exe 不执行
const probe = assertBinarySupportsIsolation(exe, ws);
const tmp = ws.root;
const dbPath = ws.dbPath;
// 联动导出统一落临时目录（G2 起冒烟要断言导出文件；同时避免写真实文档目录）
const exportDir = join(tmp, 'exports');

const today = new Date();
const pad = (n) => String(n).padStart(2, '0');
const todayStr = `${today.getFullYear()}-${pad(today.getMonth() + 1)}-${pad(today.getDate())}`;
function weekKey(d) {
  const t = new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));
  const dayNum = t.getUTCDay() || 7;
  t.setUTCDate(t.getUTCDate() + 4 - dayNum);
  const yearStart = new Date(Date.UTC(t.getUTCFullYear(), 0, 1));
  const week = Math.ceil(((t - yearStart) / 86400000 + 1) / 7);
  return `${t.getUTCFullYear()}-W${pad(week)}`;
}

let passed = 0, failed = 0;
const ok = (cond, name) => {
  if (cond) { passed++; console.log(`  ✓ ${name}`); }
  else { failed++; console.error(`  ✗ ${name}`); }
};

const child = spawn(exe, ['--mcp'], {
  env: ws.env,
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

function req(method, params = {}) {
  const id = nextId++;
  return new Promise((resolve, reject) => {
    pending.set(id, resolve);
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    setTimeout(() => { if (pending.has(id)) { pending.delete(id); reject(new Error(`timeout: ${method}`)); } }, 15000);
  });
}
const notify = (method) => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method }) + '\n');

const tool = async (name, args = {}) => {
  const r = await req('tools/call', { name, arguments: args });
  if (r.error) throw new Error(`${name}: ${JSON.stringify(r.error)}`);
  const res = r.result;
  if (res.isError) throw new Error(`${name} isError: ${JSON.stringify(res.content)}`);
  // 优先 structuredContent，退化为解析 text
  if (res.structuredContent !== undefined) return res.structuredContent;
  const text = (res.content || []).filter(c => c.type === 'text').map(c => c.text).join('');
  try { return JSON.parse(text); } catch { return text; }
};

try {
  console.log('== initialize ==');
  const init = await req('initialize', {
    protocolVersion: '2025-06-18',
    capabilities: {},
    clientInfo: { name: 'mcp-smoke', version: '0.1.0' },
  });
  ok(init.result?.serverInfo?.name !== undefined, `initialize → serverInfo.name=${init.result?.serverInfo?.name}`);
  ok(init.result?.capabilities?.tools !== undefined, '声明 tools 能力');
  ok(init.result?.capabilities?.resources !== undefined, '声明 resources 能力');
  await notify('notifications/initialized');

  console.log('== 隔离（能力闸 + 统一数据根） ==');
  for (const c of startupIsolationChecks(ws, probe)) ok(c.cond, c.name);

  console.log('== tools/list ==');
  const list = await req('tools/list', {});
  const names = (list.result?.tools || []).map(t => t.name);
  const expectP0 = ['get_todo', 'get_work_focus', 'get_day','list_todos','create_todo','update_todo','complete_todo','add_quick_note','read_report','list_report_completions','write_report_section','list_boards','create_board'];
  const expectP1 = ['list_backlog','schedule_todo','unschedule_todo','list_milestones','create_milestone','update_milestone','complete_milestone','get_event_stream','get_upcoming','list_decisions','create_decision','resolve_decision','drop_decision','search_notes','update_quick_note','get_setting'];
  const expectV2 = ['set_todo_status','list_projects','create_project','update_project','archive_project','list_link_folders','list_links','create_link_folder','add_link'];
  const history = ['list_agents','list_agent_tasks','get_agent_task','cancel_task'];
  const removed = ['dispatch_task','assign_todo_agent','dispatch_business_task'];
  expectP0.forEach(n => ok(names.includes(n), `P0 工具 ${n}`));
  expectP1.forEach(n => ok(names.includes(n), `P1 工具 ${n}`));
  expectV2.forEach(n => ok(names.includes(n), `V2 工具 ${n}`));
  history.forEach(n => ok(names.includes(n), '历史兼容工具 ' + n));
  removed.forEach(n => ok(!names.includes(n), '已撤下内置派发工具 ' + n));
  const forbiddenApprovalTools = names.filter(n => /approve|grant|create_agent|update_agent|delete_agent|set_agent/i.test(n));
  ok(forbiddenApprovalTools.length === 0,
    `MCP 无批准/授权/agent 名册写工具（实际 ${forbiddenApprovalTools.join(',') || '无'}）`);
  ok(names.length === 49, `工具总数=49（实际 ${names.length}）`);
  const tools = list.result?.tools || [];
  ok(tools.every(t => typeof t.annotations?.readOnlyHint === 'boolean') &&
    tools.filter(t => t.annotations.readOnlyHint).length === 24, '所有工具声明读写类型，桌面共 24 个只读工具');
  for (const [name, readOnly] of [['list_plugin_extensions',true],['plugin_query',true],['plugin_action',false]]) {
    ok(tools.find(t=>t.name===name)?.annotations.readOnlyHint===readOnly, '插件操作权限 '+name);
  }
  const catalog = (await tool('list_desktop_operations', {})).result;
  ok(catalog.items.some(item => item.action === 'delete_todo' && item.tool === 'desktop_action'),
    '桌面目录可发现带冲突检查的待办删除');
  const saved = (await tool('create_full_backup', {})).result;
  const preview = (await tool('desktop_query', {action:'preview_backup_file', params:{path:saved.path}})).result;
  ok(saved.can_restore && preview.can_restore && preview.package_sha256 === saved.package_sha256,
    '完整备份已生成并能回读');
  const extensions = await tool('list_plugin_extensions', {});
  ok(extensions.result.items.length === 0, '新工作台不自动启用扩展');
  ok(tools.every(t => !t.inputSchema?.properties?.request_id), '桌面工具不注入服务端 request_id');

  // 真实空库经 MCP 建立板块，确保新装桌面无需预置种子。
  for (const [name,color] of [['程序','#5b8def'],['美术','#e8833a'],['关卡','#5dbb6a'],['音乐','#a678e3']]) {
    const board = await tool('create_board', {name:' '+name+' ',color});
    ok(board.id && board.name === name && board.color === color, 'create_board → ' + name);
  }
  {
    const seedB = new DatabaseSync(dbPath);
    seedB.exec('PRAGMA busy_timeout = 5000');
    seedB.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES ('export_dir', ?1)").run(exportDir);
    seedB.close();
  }

  console.log('== P0 闭环：读今日 → 写随手记 → 写日报 B 层 ==');
  const boards = (await tool('list_boards')).items;
  ok(Array.isArray(boards) && boards.length === 4, `list_boards → 4 个预置板块（MCP 创建；实际 ${boards.length}）`);
  const prog = boards.find(b => b.name === '程序');

  const day0 = await tool('get_day', { date: todayStr });
  ok(day0.date === todayStr && Array.isArray(day0.todos), 'get_day 结构正确');
  ok(day0.report.layer_a.todos_total === 0, '初始 A 层 todos_total=0');

  const todo = await tool('create_todo', { title: '冒烟测试待办', board_id: prog.id, start_date: todayStr, due_date: todayStr });
  ok(todo.id && todo.start_date === todayStr, 'create_todo');
  const focus = await tool('get_work_focus', { date: todayStr, days: 1, include_overdue:false });
  ok(focus.scheduled.some(t => t.id === todo.id) && focus.deadlines.some(t => t.id === todo.id), '同日开工和截止引用同一任务');
  const original = await tool('get_todo', {id:todo.id});
  ok(original.title === todo.title && original.id === todo.id, '按编号取任务');
  const done = await tool('complete_todo', { id: todo.id });
  ok(done.done === true && done.done_at, 'complete_todo 写入 done_at');
  const completed = await tool('list_report_completions',{period_type:'day',period_key:todayStr});
  ok(completed.items.length===1 && completed.items[0].id===todo.id, '报告来源回到原任务');

  const note = await tool('add_quick_note', { date: todayStr, content: '冒烟：跳跃手感还要再磨', board_id: prog.id });
  ok(note.content.includes('冒烟'), 'add_quick_note');

  const lookup = await tool('search_notes', {note_id:note.id});
  ok(lookup.items.length === 1 && lookup.items[0].id === note.id, '按来源精确找回随手记');
  const sec = await tool('write_report_section', { period_type: 'day', period_key: todayStr, content: '今日完成冒烟闭环。' });
  ok(sec.source === 'ai', 'write_report_section source=ai');

  const rep = await tool('read_report', { period_type: 'day', period_key: todayStr });
  ok(rep.layer_a.todos_done === 1 && rep.layer_a.todos_total === 1, 'A 层：完成 1/1');
  ok(rep.layer_a.notes_count === 1, 'A 层：随手记 1 条');
  ok(rep.layer_b.length === 1 && rep.layer_b[0].content.includes('冒烟闭环'), 'B 层包含 AI 写入内容');

  // G2：非 day 周期 B 层写入 → 按 period_key 直接导出对应周期文件（周/月/季/年落各自子目录）
  const wk = weekKey(today);
  await tool('write_report_section', { period_type: 'week', period_key: wk, content: '本周冒烟：周报 B 层可写。' });
  const weekFile = join(exportDir, 'reports', 'weekly', `${wk}.md`);
  ok(existsSync(weekFile) && readFileSync(weekFile, 'utf8').includes('本周冒烟'),
    'G2 周报 B 层写入联动导出 weekly 文件');
  const dayFile = join(exportDir, 'reports', 'daily', `${todayStr}.md`);
  ok(existsSync(dayFile) && readFileSync(dayFile, 'utf8').includes('冒烟闭环'),
    'G2 日报 B 层写入仍走日链路导出（旧行为不变）');

  console.log('== 错误路径 ==');
  try { await tool('get_day', { date: 'not-a-date' }); ok(false, '非法日期应报错'); }
  catch { ok(true, '非法日期返回错误'); }
  try { await tool('write_report_section', { period_type: 'day', period_key: todayStr, content: '  ' }); ok(false, '空白内容应报错'); }
  catch { ok(true, '空白 B 层内容返回错误'); }
  try { await tool('complete_todo', { id: 'no-such-id' }); ok(false, '不存在 id 应报错'); }
  catch { ok(true, '不存在 id 返回错误'); }

  console.log('== resources ==');
  // P2 首项：季/年报 key（本块 resource 与下文 P2 全链路块共用）
  const qKey = `${today.getFullYear()}-Q${Math.floor(today.getMonth() / 3) + 1}`;
  const yKey = String(today.getFullYear());
  const tpls = await req('resources/templates/list', {});
  ok((tpls.result?.resourceTemplates || []).length === 9, 'resource 模板 = 9');
  const rc1 = await req('resources/read', { uri: `workbench://calendar/${todayStr}` });
  const text1 = rc1.result?.contents?.[0]?.text || '';
  ok(text1.includes('冒烟测试待办') && text1.includes('## A 层统计'), 'calendar resource 含待办与 A 层');
  const rc2 = await req('resources/read', { uri: `workbench://report/day/${todayStr}` });
  ok((rc2.result?.contents?.[0]?.text || '').includes('冒烟闭环'), 'report resource 含 B 层');
  const rc3 = await req('resources/read', { uri: `workbench://report/week/${weekKey(today)}` });
  ok((rc3.result?.contents?.[0]?.text || '').includes('周报'), '周报 resource');
  const rcQ = await req('resources/read', { uri: `workbench://report/quarter/${qKey}` });
  ok((rcQ.result?.contents?.[0]?.text || '').includes('季报'), '季报 resource');

  // skill 资源（Slice 1）：skills.dir 指到临时目录 + 放一份样机 skill——
  // 断言不依赖开发机真实文档目录的内容；样机正文取仓库 app/templates/讨论存档.md（全文逐字比对）
  const skillsDir = join(tmp, 'skills');
  mkdirSync(skillsDir, { recursive: true });
  const skillText = readFileSync(resolve(__dirname, '../templates/讨论存档.md'), 'utf8');
  writeFileSync(join(skillsDir, '讨论存档.md'), skillText, 'utf8');
  {
    const seedS = new DatabaseSync(dbPath);
    seedS.exec('PRAGMA busy_timeout = 5000');
    seedS.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES ('skills.dir', ?1)").run(skillsDir);
    seedS.close();
  }
  const rcSkills = await req('resources/read', { uri: 'workbench://skills' });
  const tSkills = rcSkills.result?.contents?.[0]?.text || '';
  ok(tSkills.includes('| 名称 | 类 | scope | 版本 | 状态 | inject |') && tSkills.includes('讨论存档'),
    'skills resource 含索引表（表头 + 讨论存档行）');
  ok(tSkills.includes('| 讨论存档 | 流程类 | global | v1.0 | active | on-demand |'),
    'skills 索引行含全部元信息列（类/scope/版本/状态/inject）');
  const rcSkill = await req('resources/read', { uri: 'workbench://skill/讨论存档' });
  const tSkill = rcSkill.result?.contents?.[0]?.text || '';
  ok(tSkill.trim() === skillText.trim(), 'skill resource 全文直读（与文件逐字一致）');
  const rcNoSkill = await req('resources/read', { uri: 'workbench://skill/不存在' });
  ok(!!rcNoSkill.error, 'skill resource 未知 name 返回错误');

  console.log('== P1 工具链 ==');
  const dec = await tool('create_decision', { title: '冒烟：做不做 Boss 战', board_id: prog.id });
  ok(dec.status === 'pending', 'create_decision → pending');
  const resolved = await tool('resolve_decision', { id: dec.id, resolution: '做，但砍规模', spawn_todo: true });
  ok(resolved.status === 'decided', 'resolve_decision');
  const backlog = (await tool('list_backlog', { board_id: prog.id })).items;
  ok(backlog.length === 1 && backlog[0].title.includes('Boss 战'), '决定联动生成 backlog');
  const scheduled = await tool('schedule_todo', { id: backlog[0].id, date: todayStr });
  ok(scheduled.start_date === todayStr, 'schedule_todo 排期');
  const unsched = await tool('unschedule_todo', { id: backlog[0].id });
  ok(unsched.start_date === null, 'unschedule_todo 退回 backlog');

  const ms = await tool('create_milestone', { board_id: prog.id, title: '冒烟里程碑', target_date: todayStr });
  const msDone = await tool('complete_milestone', { id: ms.id });
  ok(msDone.done === true && msDone.done_date === todayStr, 'complete_milestone');

  const stream = (await tool('get_event_stream', { days: 7 })).items;
  const todayGroup = stream.find(g => g.date === todayStr);
  const kinds = (todayGroup?.events || []).map(e => e.kind);
  ['done_todo', 'note', 'milestone', 'decision', 'ai_report'].forEach(k =>
    ok(kinds.includes(k), `事件流含 ${k}`));

  const hits = (await tool('search_notes', { keyword: '跳跃' })).items;
  ok(hits.length === 1, 'search_notes 关键词命中');

  // G3：「接下来 N 天」——start 或 due 落（今天, 今天+days] 的未完成待办，与 GUI 全景同口径
  const tomorrow = new Date(today); tomorrow.setDate(tomorrow.getDate() + 1);
  const tomorrowStr = `${tomorrow.getFullYear()}-${pad(tomorrow.getMonth() + 1)}-${pad(tomorrow.getDate())}`;
  const upStart = await tool('create_todo', { title: '冒烟：明天排期', start_date: tomorrowStr });
  const upDue = await tool('create_todo', { title: '冒烟：明天 DDL', due_date: tomorrowStr });
  const upcoming = (await tool('get_upcoming', {})).items;
  ok(upcoming.some(t => t.id === upStart.id) && upcoming.some(t => t.id === upDue.id),
    'G3 get_upcoming 默认 7 天命中明日排期与明日 DDL');
  ok(upcoming.every(t => !t.done), 'G3 get_upcoming 只回未完成待办');
  const upNone = (await tool('get_upcoming', { days: 0 })).items;
  ok(upNone.length === 0, `G3 get_upcoming days=0 空窗口（实际 ${upNone.length}）`);

  const weekRep = await tool('read_report', { period_type: 'week', period_key: weekKey(today) });
  ok(weekRep.layer_a.todos_done === 1, `周报 A 层完成数=1（实际 ${weekRep.layer_a.todos_done}）`);
  ok(weekRep.layer_a.milestones_done === 1, '周报 A 层里程碑=1');
  ok(weekRep.layer_a.decisions_resolved === 1, '周报 A 层决定=1');

  console.log('== P2：季/年报全链路 ==');
  const qSec = await tool('write_report_section', { period_type: 'quarter', period_key: qKey, content: '本季冒烟：季报 B 层可写。' });
  ok(qSec.period_type === 'quarter' && qSec.source === 'ai', 'write_report_section 季报可写');
  const qRep = await tool('read_report', { period_type: 'quarter', period_key: qKey });
  ok(qRep.layer_a.period_type === 'quarter' && qRep.layer_a.todos_done === 1,
    `季报 A 层与日/周同口径（完成数=1，实际 ${qRep.layer_a.todos_done}）`);
  ok(qRep.layer_b.some(s => s.content.includes('本季冒烟')), '季报 B 层含写入内容');
  const qFile = join(exportDir, 'reports', 'quarterly', `${qKey}.md`);
  ok(existsSync(qFile) && readFileSync(qFile, 'utf8').includes('本季冒烟'),
    'G2 季报 B 层写入联动导出 quarterly 文件');
  const yRep = await tool('read_report', { period_type: 'year', period_key: yKey });
  ok(yRep.layer_a.period_type === 'year' && yRep.layer_a.range_from === `${yKey}-01-01` && yRep.layer_a.range_to === `${yKey}-12-31`,
    `年报区间=自然年（${yRep.layer_a.range_from} ~ ${yRep.layer_a.range_to}）`);
  ok(Array.isArray(yRep.layer_a.compare_prev), '年报有环比（上一年同口径）');

  console.log('== V2 项目 / 链接 / 三态工具 ==');
  // 项目分布：与板块分布同口径（done_at ∈ 区间）；冒烟待办无项目 → 空串组计数 1
  ok(JSON.stringify(rep.layer_a.project_distribution) === JSON.stringify([['', 1]]),
    `A 层项目分布=[["",1]]（实际 ${JSON.stringify(rep.layer_a.project_distribution)}）`);

  ok((await tool('list_projects', {})).items.length === 0, '初始无项目');
  const proj = await tool('create_project', { name: '冒烟项目', color: '#c2843a', description: 'MCP 冒烟' });
  ok(proj.id && proj.name === '冒烟项目' && proj.color === '#c2843a', 'create_project');
  ok((await tool('list_projects', {})).items.length === 1, 'list_projects 含新项目');

  // 项目级 skill 送达资源：目录 = skills/projects/{项目名}（项目名不是 id）
  const projSkillDir = join(skillsDir, 'projects', '冒烟项目');
  mkdirSync(projSkillDir, { recursive: true });
  const projSkillText = `# Skill：项目规矩\n\n> name: 项目规矩\n> class: 约定类\n> scope: 冒烟项目\n> version: v1.0\n> status: active\n> updated: 2026-10-21\n> inject: always\n\n## 用途\n\n该项目专用规矩。\n\n## 边界\n\n只在本项目生效。\n`;
  writeFileSync(join(projSkillDir, '项目规矩.md'), projSkillText, 'utf8');
  const rcProjSkills = await req('resources/read', { uri: `workbench://project-skills/${proj.id}` });
  const tProjSkills = rcProjSkills.result?.contents?.[0]?.text || '';
  ok(tProjSkills.includes('项目规矩'), 'project-skills 索引含项目 skill');
  const rcProjSkill = await req('resources/read', { uri: `workbench://project-skill/${proj.id}/项目规矩` });
  const tProjSkill = rcProjSkill.result?.contents?.[0]?.text || '';
  ok(tProjSkill.trim() === projSkillText.trim(), 'project-skill 全文直读（与项目文件逐字一致）');
  const rcProjSkillMissing = await req('resources/read', { uri: 'workbench://project-skills/no-such-project' });
  ok(!!rcProjSkillMissing.error, 'project-skills 未知项目 id 返回错误');

  ok((await tool('list_link_folders', { project_id: proj.id })).items.length === 0, '新项目无链接文件夹');
  const folder = await tool('create_link_folder', { project_id: proj.id, name: '参考资料' });
  ok(folder.project_id === proj.id && folder.name === '参考资料', 'create_link_folder');
  const link = await tool('add_link', { folder_id: folder.id, title: 'itch.io', url: 'https://itch.io', note: '发行平台' });
  ok(link.folder_id === folder.id && link.url === 'https://itch.io' && link.note === '发行平台', 'add_link');
  ok((await tool('list_link_folders', { project_id: proj.id })).items.length === 1, 'list_link_folders 含新文件夹');
  // G1：链接条目读面——add_link 后可回读核对
  const links = (await tool('list_links', { folder_id: folder.id })).items;
  ok(links.length === 1 && links[0].id === link.id && links[0].title === 'itch.io',
    `G1 list_links 回读链接条目（实际 ${links.length} 条）`);
  const changed = (await tool('desktop_action', { action:'update_link', params:{
    id:link.id, expected:links[0], note:'发布参考'
  }})).result;
  ok(changed.note === '发布参考' && changed.url === link.url && changed.title === link.title,
    'MCP 编辑资料只改指定字段，原记录用于检查冲突');

  // 三态往返：doing 清完成态、done 重写 done_at；完成后计数仍为 1（只改 done_at 不改口径）
  const s1 = await tool('set_todo_status', { id: todo.id, status: 'doing' });
  ok(s1.status === 'doing' && s1.done === false && !s1.done_at, 'set_todo_status → doing 清完成态');
  const s2 = await tool('set_todo_status', { id: todo.id, status: 'done' });
  ok(s2.status === 'done' && s2.done === true && !!s2.done_at, 'set_todo_status → done 写 done_at');
  const repAfter = await tool('read_report', { period_type: 'day', period_key: todayStr });
  ok(repAfter.layer_a.todos_done === 1, '三态往返后完成数仍为 1');

  // project_id 过滤参数
  const ltProj = (await tool('list_todos', { project_id: proj.id })).items;
  ok(ltProj.length === 0, `list_todos project_id 过滤（实际 ${ltProj.length} 条）`);
  const snProj = (await tool('search_notes', { project_id: proj.id })).items;
  ok(snProj.length === 0, `search_notes project_id 过滤（实际 ${snProj.length} 条）`);

  console.log('== V2 错误路径 ==');
  try { await tool('set_todo_status', { id: todo.id, status: 'bogus' }); ok(false, '非法 status 应报错'); }
  catch { ok(true, '非法 status 返回错误'); }
  try { await tool('create_project', { name: 'x', color: 'red' }); ok(false, '非法颜色应报错'); }
  catch { ok(true, '非法项目颜色返回错误'); }
  try { await tool('add_link', { folder_id: folder.id, title: 'x', url: 'ftp://bad' }); ok(false, '非法 URL 应报错'); }
  catch { ok(true, '非法链接地址返回错误'); }
  try { await tool('create_link_folder', { project_id: 'no-such', name: 'x' }); ok(false, '不存在项目建文件夹应报错'); }
  catch { ok(true, '不存在项目建文件夹返回错误'); }

  console.log('== 批 1 补全：写工具项目维度 + 决定项目过滤 ==');
  // create_todo 带 project_id（不再硬编码 None）
  const pt = await tool('create_todo', { title: '批1：项目待办', project_id: proj.id });
  ok(pt.project_id === proj.id, 'create_todo project_id 透传');
  try { await tool('create_todo', { title: 'x', project_id: 'no-such' }); ok(false, '不存在项目建待办应报错'); }
  catch { ok(true, 'create_todo 不存在项目返回错误'); }
  // update_todo project_id：设置 / 空串清除
  const ptu = await tool('update_todo', { id: todo.id, project_id: proj.id });
  ok(ptu.project_id === proj.id, 'update_todo 设置 project_id');
  const ptc = await tool('update_todo', { id: todo.id, project_id: '' });
  ok(ptc.project_id === null || ptc.project_id === undefined, 'update_todo 空串清除 project_id');
  try { await tool('update_todo', { id: todo.id, project_id: 'no-such' }); ok(false, 'update_todo 不存在项目应报错'); }
  catch { ok(true, 'update_todo 不存在项目返回错误'); }
  // update_todo milestone_id（既有债 #2 清偿）
  const ms2 = await tool('create_milestone', { board_id: prog.id, title: '批1里程碑' });
  const tm = await tool('update_todo', { id: todo.id, milestone_id: ms2.id });
  ok(tm.milestone_id === ms2.id, 'update_todo 补 milestone_id');
  const tmc = await tool('update_todo', { id: todo.id, milestone_id: '' });
  ok(tmc.milestone_id === null || tmc.milestone_id === undefined, 'update_todo 空串清除 milestone_id');
  // add_quick_note 带 project_id
  const pn = await tool('add_quick_note', { date: todayStr, content: '批1：项目随手记', project_id: proj.id });
  ok(pn.project_id === proj.id, 'add_quick_note project_id 透传');
  const snp = (await tool('search_notes', { project_id: proj.id })).items;
  ok(snp.length === 1 && snp[0].id === pn.id, `search_notes 命中项目随手记（实际 ${snp.length}）`);
  // create_decision 带 project_id + list_decisions 项目过滤（A1）
  const pdec = await tool('create_decision', { title: '批1：项目决定', project_id: proj.id });
  ok(pdec.project_id === proj.id, 'create_decision project_id 透传');
  const dProj = (await tool('list_decisions', { project_id: proj.id })).items;
  ok(dProj.length === 1 && dProj[0].id === pdec.id && dProj[0].status === 'pending',
    `list_decisions project_id 过滤（实际 ${dProj.length}）`);
  const dPending = (await tool('list_decisions', { status: 'pending' })).items;
  ok(dPending.some((d) => d.id === pdec.id), 'list_decisions status+project 组合过滤');
  // list_backlog 项目维度（A2）：pt 未排期即在 backlog 中
  const blProj = (await tool('list_backlog', { project_id: proj.id })).items;
  ok(blProj.length === 1 && blProj[0].id === pt.id,
    `list_backlog project_id 过滤（实际 ${blProj.length}）`);
  const blTodo = await tool('create_todo', { title: '批1：项目 backlog', project_id: proj.id });
  ok(blTodo.start_date === null || blTodo.start_date === undefined, '批1 backlog 待办未排期');
  const blProj2 = (await tool('list_backlog', { project_id: proj.id })).items;
  ok(blProj2.length === 2 && blProj2.some((t) => t.id === blTodo.id), 'list_backlog 项目维度命中');

  console.log('== 批 3：complete_todo done_at 回填（C2 / 开放问题 #10） ==');
  // 历史时间回填 → 落入对应周期 A 层（done_at 口径）
  const bt = await tool('create_todo', { title: '批3：回填待办', start_date: '2026-10-05' });
  const bd = await tool('complete_todo', { id: bt.id, done_at: '2026-10-05 14:30:00' });
  ok(bd.done === true && bd.done_at === '2026-10-05 14:30:00', 'complete_todo 回填 done_at');
  const bdRep = await tool('read_report', { period_type: 'day', period_key: '2026-10-05' });
  ok(bdRep.layer_a.todos_done === 1, `回填计入 10-05 A 层完成数=1（实际 ${bdRep.layer_a.todos_done}）`);
  // 日期简写补 12:00:00
  await tool('complete_todo', { id: bt.id, done: false });
  const bd2 = await tool('complete_todo', { id: bt.id, done_at: '2026-10-06' });
  ok(bd2.done_at === '2026-10-06 12:00:00', 'done_at 日期简写补 12:00:00');
  // 未来日期 / 非法格式拒绝，且不产生写入
  await tool('complete_todo', { id: bt.id, done: false });
  try { await tool('complete_todo', { id: bt.id, done_at: '2999-01-01' }); ok(false, '未来日期应报错'); }
  catch { ok(true, '未来日期返回错误'); }
  try { await tool('complete_todo', { id: bt.id, done_at: '2026-10-06 25:00:00' }); ok(false, '非法时间格式应报错'); }
  catch { ok(true, '非法时间格式返回错误'); }
  const btChk = (await tool('list_todos', { from: '2026-10-05', to: '2026-10-05' })).items;
  ok(btChk.length === 1 && btChk[0].done === false && !btChk[0].done_at,
    '拒绝后 done/done_at 无写入');
  // 省略 done_at = 当前时间（现状不变）
  const bd3 = await tool('complete_todo', { id: bt.id });
  ok(bd3.done === true && (bd3.done_at || '').slice(0, 10) === todayStr,
    `省略 done_at = 现在（实际 ${bd3.done_at}）`);

  console.log('== 历史助理记录兼容与外部工作流 ==');
  // 仅隔离测试库模拟升级前已有的配置和记录。所有产品操作都使用 MCP。
  ok((await tool('list_agents', {})).items.length === 0, 'list_agents 初始为空');
  const ts = `${todayStr} 10:00:00`;
  const seed = new DatabaseSync(dbPath);
  seed.exec('PRAGMA busy_timeout = 5000');
  const insAgent = seed.prepare(
    `INSERT INTO agent_roster (id, name, kind, config_json, enabled, sort_order, created_at, updated_at, deleted)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)`
  );
  insAgent.run('a-smoke', 'SmokeBot', 'pi', '{"role":"冒烟角色"}', 1, 0, ts, ts);
  insAgent.run('a-cli-legacy', 'OldCli', 'cli', '{"role":"旧CLI"}', 0, 1, ts, ts);
  insAgent.run('a-http-legacy', 'OldHttp', 'http', '{"role":"旧HTTP"}', 0, 2, ts, ts);
  seed.prepare(
    `INSERT INTO todos (id, board_id, milestone_id, title, note, start_date, due_date, done, done_at,
                        status, project_id, assigned_agent_id, sort_order, created_at, updated_at, deleted)
     VALUES ('t-smoke', NULL, NULL, '冒烟派发待办', '', ?, NULL, 0, NULL, 'todo', NULL, 'a-smoke', 0, ?, ?, 0)`
  ).run(todayStr, ts, ts);
  seed.prepare(
    `INSERT INTO todos (id, board_id, milestone_id, title, note, start_date, due_date, done, done_at,
                        status, project_id, assigned_agent_id, sort_order, created_at, updated_at, deleted)
     VALUES ('t-assign', NULL, NULL, '核对待办的来历', '', NULL, NULL, 0, NULL, 'todo', NULL, NULL, 1, ?, ?, 0)`
  ).run(ts, ts);
  seed.prepare(
    `INSERT INTO agent_tasks (id, todo_id, agent_id, prompt, status, created_at, updated_at)
     VALUES ('task-legacy', 't-smoke', 'a-smoke', '升级前的任务', 'awaiting_approval', ?, ?)`
  ).run(ts, ts);
  seed.close();

  const agents = (await tool('list_agents', {})).items;
  ok(agents.length === 3, 'list_agents 含 Pi + 旧 HTTP/CLI 留档行');
  const a0 = agents.find(a => a.id === 'a-smoke');
  const oldCli = agents.find(a => a.id === 'a-cli-legacy');
  const oldHttp = agents.find(a => a.id === 'a-http-legacy');
  ok(a0?.name === 'SmokeBot' && a0?.kind === 'pi' && a0?.enabled === false,
    '历史名册保留来源，原先启用的助理也不可指派');
  ok(oldCli?.kind === 'cli' && oldCli?.enabled === false && oldHttp?.kind === 'http' && oldHttp?.enabled === false,
    '旧 HTTP/CLI agent 停用留档，不可派发');
  ok(a0?.role === '冒烟角色', 'list_agents 下发 Pi role 摘要');
  ok(agents.every(a => !('config_json' in a) && !('card_json' in a)),
    'config_json / card_json 原文不下发（S6 §9 收敛）');

  // 旧客户端即使知道工具名也不能派发，或借此修改待办归属。
  for (const [name,args] of [
    ['dispatch_task', {id:'t-smoke'}],
    ['assign_todo_agent', {todo_id:'t-assign', agent_id:'a-smoke'}],
    ['dispatch_business_task', {agent_id:'a-smoke', prompt:'旧客户端请求'}],
  ]) {
    const r = await req('tools/call', {name, arguments:args});
    ok(!!r.error, '直接调用已撤下工具返回错误 ' + name);
  }
  const at = await tool('get_agent_task', {id:'task-legacy'});
  ok(at.status === 'awaiting_approval' && at.prompt === '升级前的任务', '旧任务仍可追溯');
  ok((await tool('list_agent_tasks', {})).items.length === 1, '未生成额外助理任务');

  // list / get：awaiting_approval 是第八态且可过滤
  let tasks = (await tool('list_agent_tasks', { status: 'awaiting_approval', todo_id: 't-smoke' })).items;
  ok(tasks.length === 1 && tasks[0].id === at.id, 'list_agent_tasks awaiting_approval+todo_id 组合过滤');
  ok((await tool('list_agent_tasks', { status: 'done' })).items.length === 0, 'list_agent_tasks 过滤空集');
  try { await tool('list_agent_tasks', { status: 'bogus' }); ok(false, '非法任务状态应报错'); }
  catch { ok(true, '非法任务状态返回错误'); }
  const got = await tool('get_agent_task', { id: at.id });
  ok(got.id === at.id && 'run_log' in got && (got.result_text === null || got.result_text === undefined),
    'get_agent_task 返回全文（含 run_log/result_text 字段）');
  try { await tool('get_agent_task', { id: 'no-such' }); ok(false, '不存在任务应报错'); }
  catch { ok(true, 'get_agent_task 不存在返回错误'); }

  const unassigned = await tool('get_todo', {id:'t-assign'});
  ok(unassigned.assigned_agent_id == null, '旧指派工具没有改动归属');
  await tool('set_todo_status', {id:unassigned.id, status:'doing'});
  const focal = await tool('get_work_focus', {date:todayStr, days:1});
  ok(focal.doing.some(t => t.id === unassigned.id), '未排期进行中任务可通过 get_work_focus 找回');

  // 状态资源对应首页实际工作，不展示历史执行队列。
  const rcStatus = await req('resources/read', { uri: 'workbench://status' });
  const tStatus = rcStatus.result?.contents?.[0]?.text || '';
  ok(tStatus.includes('## 当前项目') && tStatus.includes('冒烟项目'), 'status resource 含当前项目');
  ok(tStatus.includes('## 进行中任务（' + focal.doing.length + '）') &&
    tStatus.includes('核对待办的来历 · 未分项目 · `t-assign`'), 'status resource 与首页 doing 一致，含任务 ID');
  ok(!tStatus.includes('SmokeBot') && !tStatus.includes('升级前的任务'), '状态摘要不混入旧任务或模型名称');
  ok(tStatus.includes(`## 今日（${todayStr}）`) && tStatus.includes('- 待办：完成') && tStatus.includes('- 今日 DDL：'),
    'status resource 含今日日历摘要');
  ok(tStatus.includes('## 最近 7 天事件流') && tStatus.includes('完成待办'),
    'status resource 含事件流摘要');

  // cancel_task：awaiting 立即标 cancelled；不伪造执行终态。
  const cr = await tool('cancel_task', { id: at.id });
  ok(cr.task_id === at.id && cr.status === 'cancelled' && cr.previous_status === 'awaiting_approval',
    'cancel_task awaiting 立即取消');
  const after = await tool('get_agent_task', { id: at.id });
  ok(after.status === 'cancelled', '取消后库态 cancelled');
  try { await tool('cancel_task', { id: at.id }); ok(false, '终态任务再取消应报错'); }
  catch { ok(true, '终态任务再取消返回错误'); }
  try { await tool('cancel_task', { id: 'no-such' }); ok(false, '不存在任务取消应报错'); }
  catch { ok(true, '不存在任务取消返回错误'); }
  ok((await tool('list_agent_tasks', {})).items.length === 1, '普通待办转为进行中不会再产生派发记录');
  await tool('set_todo_status', {id:unassigned.id, status:'todo'});

  console.log('== MCP 补全 P1（G4–G8） ==');
  // G4 update_quick_note：自纠内容；日期/归属不变
  const un = await tool('update_quick_note', { id: note.id, content: '冒烟：跳跃手感已调好' });
  ok(un.content === '冒烟：跳跃手感已调好' && un.date === todayStr && un.board_id === prog.id,
    'G4 update_quick_note 改内容、日期与板块归属不变');
  // G7 update_milestone：改标题 + 改期；空串清除目标日期（空串哨兵，约定 2）
  const msu = await tool('update_milestone', { id: ms.id, title: '冒烟里程碑 V2', target_date: '2026-12-31' });
  ok(msu.title === '冒烟里程碑 V2' && msu.target_date === '2026-12-31', 'G7 update_milestone 改标题与目标日期');
  const msc = await tool('update_milestone', { id: ms.id, target_date: '' });
  ok(msc.target_date === null || msc.target_date === undefined, 'G7 update_milestone 空串清除目标日期');
  // G6 update_project / archive_project
  const pu = await tool('update_project', { id: proj.id, name: '冒烟项目 V2', description: '' });
  ok(pu.name === '冒烟项目 V2' && pu.color === '#c2843a', 'G6 update_project 改名、未触碰颜色保留');
  const pa = await tool('archive_project', { id: proj.id, archived: true });
  ok(pa.archived === true, 'G6 archive_project 归档');
  ok((await tool('list_projects', {})).items.length === 0, 'G6 归档后默认列表隐藏');
  ok((await tool('list_projects', { include_archived: true })).items.length === 1, 'G6 include_archived 仍可见');
  await tool('archive_project', { id: proj.id, archived: false });
  // G8 create_decision source_note_id：继承随手记的项目归属；同一随手记仅可转化一次
  const dn = await tool('create_decision', { title: '批1随手记其实是个决定', source_note_id: pn.id });
  ok(dn.source_note_id === pn.id && dn.project_id === proj.id, 'G8 source_note_id 继承随手记项目归属');
  try { await tool('create_decision', { title: '再转一次', source_note_id: pn.id }); ok(false, 'G8 重复转化应报错'); }
  catch { ok(true, 'G8 同一随手记重复转化被拒'); }
  // G5 list_todos session_id 过滤（会话析出查询面；会话行直写库预置，同 agent_roster 预置模式）
  {
    const seedS5 = new DatabaseSync(dbPath);
    seedS5.exec('PRAGMA busy_timeout = 5000');
    seedS5.prepare(
      `INSERT INTO sessions (id, agent_id, title, status, created_at, updated_at)
       VALUES ('s-smoke', 'a-smoke', '冒烟会话', 'active', ?, ?)`
    ).run(ts, ts);
    seedS5.prepare(`UPDATE todos SET session_id='s-smoke' WHERE id=?`).run(pt.id);
    seedS5.close();
  }
  const bySession = (await tool('list_todos', { session_id: 's-smoke', include_backlog: true })).items;
  ok(bySession.length === 1 && bySession[0].id === pt.id, `G5 list_todos session_id 过滤（实际 ${bySession.length}）`);
  const bySessionNone = (await tool('list_todos', { session_id: 'no-such' })).items;
  ok(bySessionNone.length === 0, 'G5 不存在会话 id 过滤 → 空集');

  console.log('== MCP 补全 P2（G9–G11） ==');
  // G9 list_boards include_archived?（默认 false 旧行为不变；归档板块直写库预置）
  {
    const seedB9 = new DatabaseSync(dbPath);
    seedB9.exec('PRAGMA busy_timeout = 5000');
    seedB9.prepare(`UPDATE boards SET archived=1 WHERE id=?`).run(boards[3].id);
    seedB9.close();
  }
  const boardsActive = (await tool('list_boards', {})).items;
  ok(boardsActive.length === 3 && boardsActive.every(b => !b.archived),
    `G9 默认不含归档板块（实际 ${boardsActive.length}）`);
  const boardsAll = (await tool('list_boards', { include_archived: true })).items;
  ok(boardsAll.length === 4 && boardsAll.some(b => b.id === boards[3].id && b.archived),
    `G9 include_archived=true 含归档板块（实际 ${boardsAll.length}）`);
  ok(boardsAll.every(b => typeof b.pct === 'number' && typeof b.manual === 'boolean'),
    'G9 归档分支同样返回进度字段（pct/manual）');
  {
    const seedB9r = new DatabaseSync(dbPath);
    seedB9r.exec('PRAGMA busy_timeout = 5000');
    seedB9r.prepare(`UPDATE boards SET archived=0 WHERE id=?`).run(boards[3].id);
    seedB9r.close();
  }
  // G10 get_setting 白名单只读：白名单键可读（export_dir 已在夹具中写入 → 回读一致；theme 未设置 → null）
  const gsExport = (await tool('get_setting', { key: 'export_dir' })).value;
  ok(gsExport === exportDir, 'G10 get_setting 回读白名单键（export_dir）');
  ok((await tool('get_setting', { key: 'ui.style' })).value === null, '视觉风格未指定时返回 null');
  ok((await tool('get_setting', { key: 'ui.launch' })).value === 'unavailable', '隔离工作台不访问登录项');
  ok((await tool('get_setting', { key: 'ui.minimize_to_tray' })).value === '0', '旧托盘偏好兼容读取反映最小化保留任务栏');
  const gsTheme = (await tool('get_setting', { key: 'theme' })).value;
  ok(gsTheme === null || gsTheme === undefined, 'G10 白名单键未设置 → null（用默认）');
  try { await tool('get_setting', { key: 'backup.enabled' }); ok(false, 'G10 非白名单键应报错'); }
  catch { ok(true, 'G10 注册内但非白名单键被拒'); }
  try { await tool('get_setting', { key: 'seed_version' }); ok(false, 'G10 internal 键应报错'); }
  catch { ok(true, 'G10 internal 键被拒'); }
  // G11 status resource：板块进度 / 悬置决定计数（resource 面扩行）
  const rcStatus2 = await req('resources/read', { uri: 'workbench://status' });
  const tStatus2 = rcStatus2.result?.contents?.[0]?.text || '';
  ok(tStatus2.includes('## 板块进度与悬置决定'), 'G11 status 含板块进度段');
  ok(tStatus2.includes('- 悬置决定：2 项'), `G11 status 悬置决定计数=2（实际片段：${(tStatus2.match(/- 悬置决定：[^\n]*/) || ['?'])[0]}）`);
  ok(tStatus2.includes('程序'), 'G11 status 板块进度含板块名');

  console.log('== V6（phase）/ E1（keyword 跨实体检索） ==');
  // V6：MCP 两里程碑工具的 phase 往返（省略 = 不改、空串 = 清除、值 trim）
  const msp = await tool('create_milestone', { board_id: prog.id, title: '阶段里程碑', phase: '  P2  ' });
  ok(msp.phase === 'P2', `V6 create_milestone 带 phase（trim 落库，实际 ${JSON.stringify(msp.phase)}）`);
  const mspu = await tool('update_milestone', { id: msp.id, phase: 'P3' });
  ok(mspu.phase === 'P3', 'V6 update_milestone 改 phase');
  const mspn = await tool('update_milestone', { id: msp.id, target_date: todayStr });
  ok(mspn.phase === 'P3', 'V6 update_milestone 省略 phase = 不改');
  const mspc = await tool('update_milestone', { id: msp.id, phase: '' });
  ok(mspc.phase === null || mspc.phase === undefined, 'V6 update_milestone 空串清除 phase');

  // E1：list_todos keyword（T2 = title/note；与既有过滤 AND；转义；truncated 恒定下发）
  const kt1 = await tool('create_todo', { title: 'E1 检索甲', note: '跳跃手感', start_date: '2026-09-20' });
  const kt2 = await tool('create_todo', { title: 'E1 检索乙 跳跃', note: '', start_date: '2026-10-05' });
  const kt3 = await tool('create_todo', { title: 'E1 检索丙', note: '无关内容' });
  const kTodos = await tool('list_todos', { keyword: '跳跃', include_backlog: true });
  ok(typeof kTodos.truncated === 'boolean', 'E1 list_todos 响应恒定含 truncated 字段');
  ok(
    kTodos.items.some((t) => t.id === kt1.id) &&
      kTodos.items.some((t) => t.id === kt2.id) &&
      !kTodos.items.some((t) => t.id === kt3.id),
    'E1 list_todos keyword 命中 title/note 两字段、不命中无关项'
  );
  const kRange = await tool('list_todos', { from: '2026-10-01', to: '2026-10-31', keyword: '跳跃' });
  ok(
    kRange.items.some((t) => t.id === kt2.id) && !kRange.items.some((t) => t.id === kt1.id),
    'E1 keyword 与区间过滤 AND（窗内命中保留、窗外排除）'
  );
  const kBlank = await tool('list_todos', { include_backlog: true, keyword: '   ' });
  const kNoKw = await tool('list_todos', { include_backlog: true });
  ok(
    kBlank.items.length === kNoKw.items.length && kBlank.truncated === false,
    'E1 空白关键词按未检索处理（与不带关键词同集）'
  );
  const kEsc = await tool('create_todo', { title: 'E1 100% 完成度', start_date: todayStr });
  const kPct = await tool('list_todos', { keyword: '100%' });
  ok(kPct.items.length === 1 && kPct.items[0].id === kEsc.id,
    `E1 LIKE 转义：% 作字面量（实际 ${kPct.items.length}）`);

  // E1：list_decisions keyword（T2 = title/context/resolution；与 status AND）
  const kd = await tool('create_decision', { title: 'E1 决定甲', context: '跳跃相关的背景' });
  const kDec = await tool('list_decisions', { keyword: '跳跃' });
  ok(typeof kDec.truncated === 'boolean' && kDec.items.some((d) => d.id === kd.id),
    'E1 list_decisions keyword 覆盖 context 且响应含 truncated');
  const kdRes = await tool('resolve_decision', { id: kd.id, resolution: '结论：跳跃留到下一版', spawn_todo: false });
  const kDecRes = await tool('list_decisions', { status: 'decided', keyword: '下一版' });
  ok(kDecRes.items.some((d) => d.id === kdRes.id),
    'E1 list_decisions 覆盖 resolution + status AND（命中所属状态）');
  const kDecPending = await tool('list_decisions', { status: 'pending', keyword: '下一版' });
  ok(kDecPending.items.length === 0, 'E1 list_decisions status 过滤与 keyword AND（他状态排除）');

  console.log(`\n结果：${passed} 通过，${failed} 失败`);
  process.exitCode = failed ? 1 : 0;
} catch (e) {
  console.error('冒烟测试异常：', e);
  process.exitCode = 1;
} finally {
  child.kill();
}
