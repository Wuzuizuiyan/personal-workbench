// Portable, readable task notes. A checksum catches accidental edits, not identity.
// State is never read from a client session, local cache or a private database.
export function requireThat(test, message) {
  if (!test) throw new Error(message);
}
export function text(value, name, limit = 1200) {
  requireThat(typeof value === 'string' && value.trim() && !value.includes('\0') &&
    [...value].length <= limit, name + '需填写 1 到 ' + limit + ' 个字符');
  return value.trim().replace(/\r\n?/g, '\n');
}
export function strings(value, name, max = 24, limit = 500) {
  if (value === undefined) return [];
  requireThat(Array.isArray(value) && value.length <= max, name + '应为最多 ' + max + ' 项的列表');
  return value.map(v => text(v, name, limit));
}
export function unique(items, label) {
  requireThat(new Set(items).size === items.length, label + '不能重复');
  return items;
}
export function keys(value, allowed) {
  requireThat(value && typeof value === 'object' && !Array.isArray(value), '需要对象参数');
  for (const key of Object.keys(value)) requireThat(allowed.includes(key), '不支持的字段 ' + key);
}
// Clients and hosts may serialize object keys in different orders.
function canonical(_key, v) {
  if(v===null || typeof v!=='object' || Array.isArray(v)) return v;
  return Object.fromEntries(Object.keys(v).sort().map(k=>[k,v[k]]));
}
export async function digest(value) {
  const source=typeof value==='string'?value:JSON.stringify(value,canonical);
  if(typeof globalThis.workbenchSHA256==='function')return globalThis.workbenchSHA256(source);
  const bytes = new TextEncoder().encode(source);
  const hash = await globalThis.crypto.subtle.digest('SHA-256', bytes);
  return Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2, '0')).join('');
}

const begin = '【工作流 v1】';
const end = '【工作流结束 ';
export const isWork = todo => (todo.note || '').split(/\r?\n/, 2)[1] === begin;
const labels = {
  project_id:'项目编号', work_id:'工作编号', goal:'原始目标', why:'动机', acceptance:'验收场景',
  boundaries:'已确认边界', allowed_paths:'允许目录', version:'流程版本', profile:'类型标识', name:'工作类型',
  focus:'工作重点', common:'共同步骤', checks:'验收要求', review_rule:'复核规则',
  actor:'署名', summary:'进展', alignment:'目标核对', next:'下一步', correction:'用户纠正',
  assumptions:'未验证假设', verified:'假设验证', todo_ids:'关联待办', decision_ids:'关联决定',
  link_ids:'关联资料', detached:'解除关联', reason:'移除依据', evidence:'验收证据', changes:'改动路径',
  notices:'交付时提醒',question:'复核问题', basis:'送审版本', findings:'复核依据', documents:'资料复筛', result:'交付结果',
};
const plural = new Set(['boundaries','allowed_paths','common','checks','assumptions','todo_ids',
  'decision_ids','link_ids','detached','evidence','changes','notices']);
const eventLabels = {begin:'开工',progress:'阶段进展',pause:'暂停核对',request:'提交复核',
  pass:'复核通过',return:'复核退回',interrupted:'中断的交付',finish:'交付'};
const reverse = dict => Object.fromEntries(Object.entries(dict).map(([key,name])=>[name,key]));
const fieldKeys = reverse(labels), eventKinds = reverse(eventLabels);
const token = '｜';
function fields(values) {
  const result = [];
  for (const [key,value] of Object.entries(values)) {
    if (value == null) continue;
    requireThat(Object.hasOwn(labels,key), '未知记录字段 ' + key);
    const entries = plural.has(key) ? value : [value];
    for (const v of entries) result.push(labels[key] + token + v.replaceAll('\n','\n　'));
  }
  return result;
}
export function preview(s) {
  const single = (v,n) => {
    const a = [...String(v).replace(/\s+/g,' ').trim()];
    return a.length <= n ? a.join('') : a.slice(0,n).join('')+'…';
  };
  return single(s.actor,22)+' · '+s.state+'｜'+single(s.latest,72)+'　下一步｜'+single(s.next,60);
}

export async function encode(record, summary, original) {
  const lines = [begin,...fields(record.plan)];
  for (const {kind,at,...body} of record.events) {
    requireThat(Object.hasOwn(eventLabels,kind), '进展类型无效');
    lines.push('◇ '+eventLabels[kind]+' · '+at, ...fields(body));
  }
  const content = lines.join('\n');
  requireThat(content.length <= 80000, '单项记录过长，请按独立成果拆分。原记录不会被覆盖。');
  const heading = preview(summary);
  const check = (await digest(heading+'\n'+content)).slice(0,16);
  return heading+'\n'+content+'\n'+end+check+'】'+(original?'\n'+original:'');
}

export async function decode(todo) {
  requireThat(isWork(todo), '当前任务还没有工作流记录，请先确认工作编号');
  const lines = todo.note.split('\n');
  const stop = lines.findIndex((s,i)=>i>1 && s.trimEnd().startsWith(end));
  const error = '工作流记录有手动改动或不完整，请先用 get_todo 核对原文，不覆盖现有内容';
  requireThat(stop>1,error);
  const content = lines.slice(1,stop).map(s=>s.replace(/\r$/,'')).join('\n');
  const check = (await digest(lines[0].replace(/\r$/,'')+'\n'+content)).slice(0,16);
  requireThat(lines[stop].trimEnd()===end+check+'】', error);
  const result = {plan:{}, events:[], original:lines.slice(stop+1).join('\n')};
  let current = result.plan;
  for (const line of content.slice(begin.length+1).replaceAll('\n　','\r').split('\n')) {
    if (line.startsWith('◇ ')) {
      const [label,at] = line.slice(2).split(' · ');
      requireThat(Object.hasOwn(eventKinds,label) && at && !Number.isNaN(Date.parse(at)),error);
      current = {kind:eventKinds[label],at};
      result.events.push(current);
      continue;
    }
    const cut = line.indexOf(token), label=line.slice(0,cut);
    requireThat(cut>0 && Object.hasOwn(fieldKeys,label),error);
    const key=fieldKeys[label], value=line.slice(cut+1).replaceAll('\r','\n');
    requireThat(value.trim(),error);
    if(plural.has(key)) (current[key]??=[]).push(value);
    else {
      requireThat(!Object.hasOwn(current,key),error);
      current[key]=value;
    }
  }
  const {plan,events}=result;
  requireThat(plan.project_id===todo.project_id && plan.work_id===todo.id,'记录归属已变化，请核对任务及项目编号');
  requireThat(plan.goal && plan.why && plan.acceptance && plan.version && plan.name &&
    plan.checks?.length && plan.common?.length && ['按需','建议','必须'].includes(plan.review_rule) &&
    events[0]?.kind==='begin' && events.every((e,i)=>e.actor && (i===0||e.kind!=='begin') &&
      (e.kind!=='finish'||i===events.length-1)),error);
  return result;
}

// A path check is an aid to a review. It neither grants access nor reads the file.
export function relative(path) {
  const v=text(path,'项目相对路径',600).replaceAll('\\','/').replace(/\/+$/,'');
  requireThat(v && !/[:\x00-\x1f]/.test(v) && v.split('/').every(part=>
    part && part!=='.' && part!=='..' && !/[ .]$/.test(part)), '需要无上级跳转的项目相对路径');
  return v;
}
export function outside(plan, paths) {
  if(!plan.allowed_paths?.length) return [];
  return paths.filter(path=>!plan.allowed_paths.some(root=>path===root || path.startsWith(root+'/')));
}
