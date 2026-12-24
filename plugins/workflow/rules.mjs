import {keys, requireThat, strings, text, unique} from './record.mjs';

export function catalog(input) {
  keys(input,['version','default_profile','profiles','common']);
  const version=text(input.version,'流程版本',40);
  const common=unique(strings(input.common,'共同步骤',16,600),'共同步骤');
  requireThat(common.length,'至少需要一个共同步骤');
  requireThat(Array.isArray(input.profiles) && input.profiles.length<=24,'工作类型应为列表');
  const profiles=input.profiles.map(raw=>{
    keys(raw,['id','name','focus','checks']);
    const id=text(raw.id,'工作类型编号',40);
    requireThat(/^[a-z][a-z0-9-]*$/.test(id),'工作类型编号使用小写字母、数字和短横线');
    const checks=unique(strings(raw.checks,'验收问题',12,300),'验收问题');
    requireThat(checks.length,'每种类型至少有一项验收要求');
    return {id,name:text(raw.name,'类型名称',40),focus:text(raw.focus,'工作重点',500),checks};
  });
  unique(profiles.map(p=>p.id),'工作类型编号');
  unique(profiles.map(p=>p.name),'工作类型名称');
  requireThat(profiles.some(p=>p.id===input.default_profile),'找不到默认工作类型');
  return {version,common,profiles,default_profile:input.default_profile};
}

export function setting(flows, raw={}) {
  keys(raw,['default_profile','require_review','extra_checks']);
  const id=raw.default_profile??flows.default_profile;
  requireThat(flows.profiles.some(p=>p.id===id),'默认工作类型不存在，请先核对配置');
  const review=raw.require_review??false;
  requireThat(typeof review==='boolean','require_review 只能填 true 或 false');
  const extra=unique(strings(raw.extra_checks,'项目补充问题',4,300),'项目补充问题');
  for(const p of flows.profiles) unique([...p.checks,...extra],'验收问题');
  return {default_profile:id,require_review:review,extra_checks:extra};
}

export const preferenceName='工作流偏好';
const configStart='<!-- workbench-flow-settings:1 -->';
const configEnd='<!-- /workbench-flow-settings -->';

export function preferenceText(flows, projectName, raw, version='v1.0') {
  const s=setting(flows,raw);
  const name=flows.profiles.find(p=>p.id===s.default_profile).name;
  requireThat(!/[\\/<>:"|?*\x00-\x1f]/.test(projectName) && !/[. ]$/.test(projectName),
    '项目名不能作为工作台 Skill 目录，先保留通用默认值');
  return [
    '# Skill：'+preferenceName,'',
    '> name: '+preferenceName,'> class: 流程类','> scope: '+projectName,
    '> version: '+version,'> status: active','> updated: '+today(),'> inject: on-demand','',
    '使用已启用的工作流插件时，本项目新工作默认使用「'+name+'」。'+(s.require_review?'交付前提醒独立复核。':'需要时发起复核。'),
    '已经开始的工作继续遵守开工时记录的版本。',...s.extra_checks.map(t=>'- '+t),'',
    configStart,JSON.stringify(s),configEnd,''
  ].join('\n');
}

// Project preferences must come from the approved Skill resource, not a task's free text.
export async function preferences(port,flows,project) {
  const path='workbench://project-skills/'+project.id;
  const index=await port.read(path);
  const uri='workbench://project-skill/'+project.id+'/';
  const exists=index.split('## 未生效')[0].split('\n').some(line=>{
    if(line.startsWith('- '+preferenceName+'（'+project.name+'，'))return true;
    if(!line.startsWith('- '+preferenceName+' — `'+uri))return false;
    const path=line.split('`')[1].slice(uri.length);
    return path===preferenceName || path===encodeURIComponent(preferenceName);
  });
  if(!exists) return {source:'plugin',...setting(flows)};
  const raw=await port.read('workbench://project-skill/'+project.id+'/'+preferenceName);
  requireThat(raw.split(/\r?\n/).includes('> scope: '+project.name) &&
    raw.split(/\r?\n/).includes('> status: active'),'项目工作流偏好尚未批准或归属不匹配');
  const block=raw.split(configStart);
  requireThat(block.length===2 && block[1].split(configEnd).length===2,'无法识别项目偏好，请核对已批准的规则');
  const config=JSON.parse(block[1].split(configEnd)[0].trim());
  return {source:'workbench',...setting(flows,config)};
}

export function snapshot(flows,prefs,profile) {
  const p=flows.profiles.find(p=>p.id===(profile??prefs.default_profile));
  requireThat(p,'找不到指定的工作类型，请用 catalog 查看可选项');
  return {version:flows.version,profile:p.id,name:p.name,focus:p.focus,common:[...flows.common],
    checks:[...p.checks,...prefs.extra_checks],review_rule:prefs.require_review?'建议':'按需'};
}

// These are outcomes, not turns in a conversation. A design can return to
// a prior outcome. Development uses the existing role/receipt state machine.
const paths={
  quick:[['check','执行并核对','说明实际改动和核对结果']],
  development:[['implement','实现','交回成果位置、版本与自测结果'],['test','实测','按实际版本记录操作、结果及未测范围'],
    ['accept','验收','对照已确认的全部交付项独立签回']],
  design:[['explore','探索方向','结合用户期望比较方案与代价'],['sample','制作小样','留下可辨认的样稿、规则或案例'],
    ['evaluate','场景推演','用具体场景检验小样，保留局限与反例'],['decide','本人选择','保留本人选定的方案及答复依据'],
    ['finalize','定稿','把已确认的取舍落实到正式成果']],
  research:[['sources','收集依据','列出来源和可追溯的位置'],['crosscheck','交叉验证','用另一来源、独立测量或反例核对，说明冲突与局限'],
    ['conclude','形成结论','对应来源，区分事实、推断和适用范围']],
  diagnosis:[['reproduce','核对现象','记录复现条件、实际表现或可核实的故障记录'],['hypothesize','提出假设','说明可能原因及如何区分'],
    ['isolate','排除定位','记录对照结果、排除项和仍不确定的部分'],['fix','修复','按授权范围登记修改与版本'],
    ['regression','回归验证','重跑原场景并核对受影响范围']]
};
export function stepsFor(profile,target){
  const steps=Object.hasOwn(paths,profile)?paths[profile]:[];
  const short=profile==='design'&&target==='draft'||profile==='diagnosis'&&target==='cause';
  return steps.slice(0,short?3:steps.length).map(([id,name,help])=>({id,name,help}));
}

export function executionRoute(route,collaboration='auto',required){
  if(route?.mode!=='use')return route;
  const choice=route.profile==='quick'?'solo':collaboration;
  requireThat(['auto','solo'].includes(choice),'分工方式请用 auto 或 solo');
  let steps=route.steps;
  if(route.profile==='development'){
    if(choice==='solo')steps=[{id:'check',name:'实现与自查',help:'提供版本、实际结果和未独立验证的范围'}];
    else if(Array.isArray(required))steps=steps.filter(s=>required.includes(s.id));
  }
  return {...route,collaboration:choice,steps};
}

// The client can identify the deliverable. Text is only a fallback for
// previewing a short goal. Notes, evidence and project descriptions never
// choose a process or authorize an action.
function infer(goal){
  // Keep the subject of a document or a message from becoming the job.
  if(!/并(?:排查|修复|实现|开发|重构)|同时(?:排查|修复|实现|开发|重构)/.test(goal)&&
    (/^(?:请|帮我|先|只|仅|给我)*(?:翻译|润色|重命名|校对|copyedit|rename)/i.test(goal)||
      /(?:修[改正]|替换|改掉|调整|改[一两几个下]*).{0,18}(错别字|错字|标点|字号|排版|按钮文案)|(?:文案|标题|标签|文字|用词).{0,6}改成/.test(goal)))return 'quick';
  if(/^(?:请|帮我|先|只|仅)*(?:调研|做.{0,5}竞品分析|research|compare)/i.test(goal))return 'research';
  if(/排[查错]|诊断|复现|定位.{0,10}(原因|问题|故障)|故障|崩溃|闪退|报错|异常原因|为何.{0,12}(失败|无法)|troubleshoot|diagnos|debug|reproduce/i.test(goal))return 'diagnosis';
  if(/调研|研究|文献|资料搜集|收集.{0,6}来源|竞品分析|技术选型|选型报告|核查来源|调查报告|综合对比|research|compare|investigate/i.test(goal))return 'research';
  if(/^(?:请|帮我|先|只)*(?:实现|开发|编写代码|重构|修[复改].{0,10}(?:逻辑|接口|代码|函数)|implement|refactor)/i.test(goal))return 'development';
  if(/策划|玩法|世界观|规则草案|原型|美术风格|交互稿|概念稿|草图|小样|样稿|界面布局|构思|创意方案|设计.{0,16}(?:方案|系统|页面|玩法|规则|原型|草案)|^.{0,5}设计|方案设计|design|prototype/i.test(goal))return 'design';
  if(/实现|开发|重构|新增功能|新增.{0,10}(?:接口|按钮|入口|视图)|修复|(?:编写|写个|写一个|做个|做一个).{0,8}(?:代码|脚本|工具|网页|程序)|(?:修改|优化|调整).{0,12}(?:代码|逻辑|接口|函数|性能)|编程|自动化测试|功能迭代|添加.{0,12}功能|implement|refactor|bugfix/i.test(goal))return 'development';
  if(/错别字|错字|文案|标点|排版|重命名|改名|整理.{0,10}(?:文档|文件|表格|格式|笔记)|翻译|润色|字号|(?:按钮|标题|标签|文字|用词)(?:名称|文本)?改成|改成[“「『"']|typo|rename|copyedit/i.test(goal))return 'quick';
}
const reasons={quick:'小范围修改，直接执行并核对',development:'需要实现可验证的功能或改动',
  design:'需要比较方案并用小样验证',research:'需要核对来源、对照和结论',diagnosis:'先核实故障现象与原因'};

export function selectRoute(flows,pref,settings,p,fallback=''){
  const input=p.routing===undefined?{}:p.routing;
  keys(input,['kind','target','risk','complexity','reversible','ambiguous']);
  const {kind,target}=input;
  if(kind!==undefined)requireThat(typeof kind==='string'&&(Object.hasOwn(paths,kind)||kind==='conversation'),'请核对交付类型 routing.kind');
  for(const [key,allowed] of [['risk',['low','normal','high']],['complexity',['small','normal','large']]])
    requireThat(input[key]===undefined||allowed.includes(input[key]),'请核对 routing.'+key);
  for(const key of ['reversible','ambiguous'])requireThat(input[key]===undefined||typeof input[key]==='boolean',key+' 需为真假值');
  const goal=(p.goal===undefined?fallback:text(p.goal,'目标',500)).replace(/\s+/g,'');
  const manual=p.profile!==undefined&&p.profile!=='auto';
  const conversation=kind==='conversation'||/仅讨论|只讨论|纯聊天|不用执行|暂不动手|仅需解释|只想问|先聊聊|先讨论一下/.test(goal)||
    (!manual&&!kind&&!p.task_type&&/^(?:请问|解释一下|什么是|聊聊|你觉得|能否解释|why|what(?:is|are))|[？?]$/i.test(goal)&&
      !/(?:请|帮我|能否|麻烦|可以|能不能).{0,16}(?:完成|调研|调查|排查|实现|整理|修复|设计|开发|改成|修改|输出|提供报告)|(?:请|帮我).{0,10}改/.test(goal));
  if(conversation)return {mode:'skip',reason:'本次只交流，直接回答，不创建执行。'};
  if(manual)requireThat(flows.profiles.some(v=>v.id===p.profile),'找不到指定的工作类型，请用 catalog 查看可选项');
  const typed=typeof p.task_type==='string'&&Object.hasOwn(paths,p.task_type)?p.task_type:undefined;
  const fixed=pref.source==='workbench'||settings?.projects?.[p.project_id]?.default_profile||settings?.defaults;
  const suggested=kind||typed||infer(goal);
  const pinned=!manual&&p.profile!=='auto'&&fixed;
  let profile=manual?p.profile:pinned?pref.default_profile:suggested||(p.profile==='auto'?flows.default_profile:pref.default_profile);
  let source=manual?'explicit':pinned?'preference':kind?'kind':typed?'task_type':suggested?'goal':'fallback';
  let reason=manual?'本次明确指定':pinned?'沿用本人指定的默认流程':suggested?reasons[profile]:'交付物尚不明确，沿用默认流程';
  const sensitive=/删除.{0,12}(?:数据|用户|库|全部|备份|线上)|覆盖.{0,8}(?:数据库|生产|备份)|清空|不可逆|生产环境|迁移数据库|数据库迁移|重置权限|真实支付|dropdatabase|eraseall/i.test(goal);
  const risk=sensitive||input.reversible===false?'high':input.risk||'normal';
  const complexity=input.complexity||'normal';
  const align=risk==='high'||complexity==='large'||input.ambiguous===true||/跨模块|跨项目|大规模|全量迁移/.test(goal);
  const avoidQuick=align||p.require_collaboration===true||Array.isArray(p.require_collaboration)||
    (suggested&&suggested!=='quick'&&!manual)||
    /批量|跨模块|上线|发布|部署|权限变更|全量|跨项目|大规模|迁移|覆盖原件|生产库|全站|新版本/.test(goal);
  if((profile==='quick'&&avoidQuick)||(source==='fallback'&&sensitive)){
    profile=suggested&&suggested!=='quick'?suggested:'development';
    source='risk';
    reason='范围、风险或分工要求不适合轻量执行，先核对授权和影响范围';
  }
  if(!flows.profiles.some(v=>v.id===profile)){
    profile='general';
    source='fallback';
    reason='当前流程库缺少对应类型，保留通用约定';
  }
  const end=profile==='design'?target||(!/不(?:要)?(?:定稿|出终稿)|只.{0,4}草案/.test(goal)&&/定稿|终稿|正式策划|finalize/i.test(goal)?'final':'draft'):
    profile==='diagnosis'?target||(!/不(?:要)?修复|仅定位|只查原因|(?:先|暂)?不(?:要)?改|不需要修复/.test(goal)&&/修复|解决故障|修好|修正|fix/i.test(goal)?'repair':'cause'):undefined;
  if(target!==undefined)requireThat(profile==='design'&&['draft','final'].includes(target)||
    profile==='diagnosis'&&['cause','repair'].includes(target),'交付范围与所选流程不符，请核对 profile 和 routing.target');
  return {mode:'use',profile,name:flows.profiles.find(v=>v.id===profile).name,source,reason,risk,complexity,
    requires_alignment:align,...(end?{target:end}:{}),steps:stepsFor(profile,end)};
}

export function today(at=Date.now()) {
  // Current working dates in Asia/Shanghai use UTC+08. Also works in hosts without Intl.
  return new Date(new Date(at).getTime()+8*3600_000).toISOString().slice(0,10);
}
