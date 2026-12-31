// Audit both the published command set and the fields that reach the MCP router.
// The annotated inventory is independent of the code. A changed route or a new
// permission boundary must be reviewed explicitly, never inferred by subtraction.
import { readFileSync } from 'node:fs';
import { parseTools, parseStructs, readMcpSources } from './generate-skill-reference.mjs';

const read = name => readFileSync(new URL('../' + name, import.meta.url), 'utf8').replace(/\r/g, '');
const rust = name => read('src-tauri/src/' + name + '.rs');
const domain = name => read('workbench-core/src/domain/' + name + '.rs');
const ids = text => Array.from(text.matchAll(/"([a-z][a-z_0-9]*)"/g), m => m[1]);
const fields = text => Array.from(text.replace(/\/\/.*/g, '').matchAll(/\b([a-z]\w*)\s*:\s*(?!:)/g), m => m[1]);
const body = (text, name) => text.split('pub struct ' + name + ' {')[1]?.split('\n}')[0] ?? '';
const issues = [];
const expect = (condition, message) => { if (!condition) issues.push(message); };
const equal = (observed, expected, label) => {
  const a = new Set(observed), b = new Set(expected);
  for (const k of b) expect(a.has(k), label + ' 缺少 ' + k);
  for (const k of a) expect(b.has(k), label + ' 未核对 ' + k);
};

const manifest = read('docs/reference/mcp-parity.md');
function table(title) {
  const rows = new Map();
  for (const line of manifest.split('## ' + title + '\n')[1].split('\n## ')[0].split('\n')) {
    if (!line.startsWith('| ')) continue;
    const [key, purpose, route, rule] = line.split('|').slice(1, -1).map(s => s.trim());
    if (!/^[a-z_]+$/.test(key)) continue;
    expect(!rows.has(key), title + ' 重复 ' + key);
    expect(purpose && route && rule, key + ' 缺少结果、入口或核对方法');
    rows.set(key, route);
  }
  return rows;
}

const inventory = table('桌面命令');
const handlers = rust('lib').split('generate_handler![')[1].split(']')[0]
  .replace(/\/\/.*/g, '').split(',').map(s => s.trim().split('::').at(-1)).filter(Boolean);
equal(handlers, inventory.keys(), 'Tauri 对照表');
expect(handlers.length === inventory.size, 'Tauri 命令重复');
const source = readMcpSources();
const params = parseStructs(source);
const tools = new Map(parseTools(source).map(t => [t.name,
  t.paramStruct ? params.get(t.paramStruct).map(f => f.name) : []]));
const ops = rust('mcp/operations');
const catalog = new Map();
const review = read('src-ui/js/app.js').split('function describeRequest(')[1].split('\n  async function ')[0];
function specs(name) {
  return ops.split('const ' + name + ':')[1].split('= &[')[1].split('];')[0];
}
function add(name, route, args) {
  const rows = catalog.get(name) ?? [];
  expect(!rows.some(r => r.route === route), name + ' 重复入口 ' + route);
  rows.push({route, args});
  catalog.set(name, rows);
}
const reviewActions = [];
for (const [group, route] of [['QUERIES','读'],['ACTIONS','写'],['REVIEW','核对']]) {
  for (const [,spec] of specs(group).matchAll(/"([^"]+)"/g)) {
    const [name, ...args] = spec.split(/\s+/);
    if (group === 'REVIEW') {
      reviewActions.push(name);
      expect(review.includes(name + ':') || review.includes("'" + name + "'"), name + ' 缺主窗口处理');
    }
    if (name === 'create_full_backup') {
      equal(args.map(k=>k.replace(/\?$/, '')), tools.get(name), name);
      add(name, name, tools.get(name));
    } else add(name, route, args.map(k=>k.replace(/\?$/, '')));
  }
}
for (const name of ids(specs('DIRECT'))) add(name, name, tools.get(name));
for (const [,name,tool] of specs('ALIASES').matchAll(/\("(\w+)",\s*"(\w+)"\)/g)) add(name, tool, tools.get(tool));
equal(reviewActions, table('本机核对').keys(), '核对分支');
equal(ids(specs('PRIVATE')), table('受限偏好').keys(), '受限偏好');

const commands = ['commands','commands/materials','commands/reselect','commands/workspace',
  'desktop','backup_commands','skill_commands'].map(rust).join('\n');
const signatures = new Map(Array.from(commands.matchAll(
  /#\[tauri::command\]\s*(?:#\[allow\([^\]]+\)\]\s*)?pub\s+(?:async\s+)?fn\s+(\w+)\s*\(([^)]*)\)/g
), m => [m[1], fields(m[2]).filter(k => !['state','window','app','selection','client'].includes(k))]));
equal(signatures.keys(), handlers, '桌面签名');
const flatten = {
  create_todo:['input','todos','NewTodo'], update_todo:['patch','model','TodoPatch'],
  create_decision:['input','decisions','NewDecision'], create_milestone:['input','milestones','NewMilestone'],
  list_runs:['filter','runs/model','Filter'], read_run:['query','runs/model','Read'],
  search_notes:['page','quick_notes','NotePage'],
};
// Explicit differences in representation or authority. Never permit an
// arbitrary local path, fabricated session, approval flag or delegation token.
const adapters = {
  execute_plugin:['request write','plugin_id action params request_id expected'],
  restore_full_backup:['path package_sha256 operation_id','path package_sha256'],
  create_full_backup:['destination kind operation_id','operation_id'],
  install_plugin_update:['request','request_id expected'],
  workspace_sync:['request','action details address name preview token choice patch offline keep_local'],
  reselect_link_file:['id expected_url ticket confirm delegate revoke_grant','id expected_url target_url'],
};
for (const name of handlers) {
  const route = inventory.get(name);
  const rows = catalog.get(name) ?? [];
  if (['workspace_team','review_mcp_action'].includes(name)) {
    expect(!rows.length && route === (name === 'workspace_team' ? '团队' : '本人'), name + ' 暴露本人通道');
    continue;
  }
  expect(rows.length && rows.map(r=>r.route).join('/') === route, name + ' 路由与对照表不符');
  let args = signatures.get(name) ?? [];
  const wire = rows.flatMap(r => r.args ?? []);
  if (Object.hasOwn(flatten,name)) {
    const [wrapper, file, type] = flatten[name];
    const nested = fields(body(domain(file),type));
    expect(args.includes(wrapper) && nested.length, name + ' 缺少字段展开 ' + type);
    args = args.filter(k=>k !== wrapper).concat(nested);
    if (name === 'create_todo') {
      expect(!wire.includes('session_id'), '禁止自行指定来源会话');
      args = args.filter(k=>k !== 'session_id');
    }
  }
  if (Object.hasOwn(adapters,name)) {
    const [gui, mcp] = adapters[name];
    equal(args,gui.split(' '),name + ' 桌面');
    equal(wire,mcp.split(' '),name + ' MCP');
  } else {
    for (const key of args) expect(wire.includes(key), name + ' 缺少参数 ' + key);
  }
}
for (const name of ['complete_todo','schedule_todo','unschedule_todo','update_project']) {
  expect(tools.get(name)?.includes('expected'), name + ' 缺少快照核对');
}
for (const key of ['items','truncated','next_cursor']) {
  expect(fields(body(source,'NoteResults')).includes(key),'随手记缺少返回字段 ' + key);
}
const team = table('团队窗口');
const bridge = rust('team/mod').split('pub enum Request {')[1].split('\n}')[0];
const requests = [...bridge.matchAll(/^    ([A-Z]\w*)[,{ ]/gm)].map(m => m[1].replace(/[A-Z]/g, c=>'_'+c.toLowerCase()).slice(1));
equal(requests, team.keys(),'团队窗口');
const operations = table('团队变更');
const agent = rust('team/agent');
const advertised = ids(agent.split('"op":')[1].split('"enum":')[1].split(']')[0]);
const server = read('team-server/src/projects.rs').split('let result = match op {')[1].split('_ =>')[0];
equal(ids(server),operations.keys(),'团队服务变更');
equal(advertised, [...operations].filter(([,r])=>r==='team_change').map(([n])=>n),'团队委托变更');
const teamTools = [...agent.matchAll(/\{"name":"(team_\w+)","description"/g)].map(m=>m[1]);
equal(teamTools,['team_snapshot','team_material','team_change'],'团队入口');
const validator = rust('team/personal').split('let fields: &[&str] = match data["op"].as_str() {')[1].split('_ =>')[0];
const clauses = [...validator.matchAll(/Some\(([^)]+)\)(?: if !agent)? => &\[([\s\S]*?)\],/g)];
equal(clauses.flatMap(m=>ids(m[1])),operations.keys(),'团队本地校验');
const schema = agent.split('fn tools()')[1].split('"tools":')[0];
for (const [,names,params] of clauses) {
  if (names.includes('"project_create"')) continue;
  for (const key of ids(params)) {
    if (key === 'op' || key === 'task_batch_create') continue;
    for (const field of key === 'upload_id' ? ['filename','content_base64'] : [key]) {
      expect(schema.includes('"'+field+'"'), '团队变更缺字段 ' + names + '/' + field);
    }
  }
}
if (issues.length) throw Error(issues.join('\n'));
console.log('桌面 ' + handlers.length + ' 项，核对分支 ' + reviewActions.length + ' 项，团队窗口 ' +
  requests.length + ' 项，团队变更 ' + operations.size + ' 项，其中项目内可委托 ' + advertised.length + ' 项。');
