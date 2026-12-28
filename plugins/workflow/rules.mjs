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
    if(Array.isArray(required))requireThat(required.length===3&&['implement','test','accept'].every(role=>required.includes(role)),
      '软件开发不能省略独立实现、独立测试或验收');
    requireThat(choice!=='solo'||!required,'已要求独立分工的开发不能降级');
    if(choice==='solo')steps=[
      {id:'build',name:'交回实现',help:'用 step.version 标明可复测的具体版本，附成果位置'},
      {id:'check',name:'单人实测',help:'按同一版本复测，填写 step.version、procedure、limits 和实测依据'}];
  }
  return {...route,collaboration:choice,steps,...(steps[0]?.id==='build'?
    {solo_required:'需提供本人本次明确授权的 solo_basis，单人结果只算自查'}:{})};
}

// Evaluate sibling requests separately. A label or quoted example can
// contain punctuation and imperatives without requesting another action.
const quotations=/“[^”]*”|‘[^’]*’|「[^」]*」|『[^』]*』|"[^"]*"|'[^']*'|`[^`]*`/g;
const reviewIntent=/^(?:请|帮我|先|只读[:：]?|只|仅|本次|这次|对现有|重新|全面|独立|进行|利用工作流)*(?:审查|审计|评估|核查|复盘|阅读|复核|调研|研究|查看|读取|分析)|(?:进行|开展)(?:审查|审计|评估|核查|复盘|复核)/;
const softwareHost=/(?:编辑器|播放器|管理器|浏览器|客户端|服务端|前端|后端|后台|界面|页面|面板|窗口|工具栏|表单|弹窗|列表页|存档页|应用|程序|插件|模块|引擎|网站|数据库|服务器|app|editor|client|frontend|backend)/i;
const capabilityName=/(?:接口|功能|依赖|中间件|缓存|登录|鉴权|认证|支付|导入|导出|同步|存档|存储|保存|推送|通知|埋点|日志|监控|回放|数据源|api|sdk|oauth|webhook)/i;
// Only a complete attribution or a test of a named feature is background.
// A subject such as 测试页面 or 历史记录页面 leaves its predicate intact.
const featureName=new RegExp('^(?:'+softwareHost.source+'的?)?(?:自动|一键|实时|定时)?'+capabilityName.source+'(?:功能|接口)?$','i');
const operationalChange=/迁移数据库|数据库迁移|部署/;
const scriptedOperation=new RegExp('^(?:'+operationalChange.source+')(?:脚本|工具|流程)$');
function historical(s){
  const statement=s.replace(/^背景[:：]/,'');
  if(/^(?:历史(?:执行记录|审计)|(?:原有|已有)实现)$/.test(statement))return true;
  const attribution=statement.match(/^(?:(?:该|本|现有|原有)?(?:功能|插件|工作流|模块|接口|代码|项目))?(?:此前|之前|过去|原先|曾经|原来|上次|已)由[\w.\-\u4e00-\u9fff]{1,32}?(?:实现|开发)了?(.*)$/);
  return !!attribution&&(!attribution[1]||featureName.test(attribution[1]));
}
function verification(s){
  const subject=s.match(/^(?:请|帮我|先|只读[:：]?|只|仅|本次|这次|我)*测试(.+?)(?:是否正常)?$/)?.[1];
  return !!subject&&(featureName.test(subject)||scriptedOperation.test(subject));
}
const directEdit=/^(?:请|帮我|先|本次|这次|实际|直接)*(?:修改|改动|重构|修复|编写|实现|开发|写代码|改代码|发布|上线|部署)/;
const negated=/^(?:请|本次|这次|先|暂时|暂|仅|只)*(?:不用|无需|不必|不要|不需要|不改|不做|不再|不修|不开发|不实现|不接入|不写|不发布|不上线|不部署|别|禁止)/;
const readOnly=s=>!directEdit.test(s)&&(reviewIntent.test(s)||historical(s)||negated.test(s)||verification(s)||
  /^(?:请|帮我|先|只读[:：]?|只|仅|本次|这次|我)*(?:想问|需解释|解释|讨论|聊聊|设计|排查|诊断|定位|翻译|润色|校对|核实|核对|检查|试用|复现|演示)/.test(s));
const sequence=/然后|接着|随后|(?<!不)再(?!次)/;
const discussionList=/^(?:请|帮我|本次|这次|我|先|只|仅)*讨论/;
function clauses(value){
  if(!value)return [];
  const line=value.replace(/[\r\n]+/g,'，').replace(/\s+/g,'');
  const unquoted=line.replace(quotations,
    s=>s===line?s.slice(1,-1):'“引用”');
  // Diagnosis followed by its own repair is one established workflow.
  return unquoted.replace(/(排查|定位|诊断)并修复/g,'$1修复').replace(/合并/g,'合入')
    .split(sequence)
    .flatMap(s=>s.split(/(?:[，,；;。！!+&]+|并且|并(?!发|行|列|非|集)|同时|另外|顺手|顺便|顺带|此外|外加|以及|(?:和|与|及|后)(?=给|在|让|把|将|为|替|做|搞|加|补|改|修|新|写|撰写|编写|制作|交付|输出|设计|创作|完成|调整|更新|实际|接入|集成|对接|开发|实现|重构|整理|附|发布|部署|上线|删除|清空))/))
    .flatMap(s=>discussionList.test(s)?[s]:s.split('、'))
    // "Write instructions for A and B" names two subjects of one text.
    // "Connect A and provide documentation" names two distinct outputs.
    .flatMap(s=>/(?:撰写|编写|写一|写份|整理|润色|翻译|调研|设计|排查|讨论|介绍)/.test(s)?
      [s]:s.split(/(?:和|与|及)(?=.{0,10}(?:说明|文档|文案|教程|手册|指南|模板))/))
    .map(s=>s.replace(/^(?:再|也|还要|还需|再来|并且|然后|接着|但需|但要|但|需要|要求|本次需|本次要)+/,'')).filter(Boolean);
}
export function contentDesign(goal){
  return clauses(goal).some(contentItem);
}

// Writing a spec and implementing a feature described by it have different outcomes.
function contentItem(goal){
  if(!/(?:skills?|撰写规范|写作规范|策划规范|文档规范|内容模板|写作模板|策划模板|设计规范|模板.{0,6}规范)/i.test(goal))return false;
  if(/(?:接入|纳入|迁入|放入|集成|部署|安装|打包|推送).{0,16}(?:仓库|项目|系统|插件|skill)|(?:实现|开发|修复|编写|重构|优化|新增|修改|增加).{0,18}(?:代码|逻辑|加载器?|解析器?|脚本|接口|校验器|生成器|工具|插件|功能|程序|命令|引擎|自动化测试)|(?:排查|定位|调研|翻译|润色|重命名|错别字|错字|标点)/i.test(goal))return false;
  return /制定|设计|整理|编写|制作|重整|撰写|改写|优化|完善|创作|编制|编排|拟定|样稿|样例|试稿|小样|草案|写作|策划|做.{0,6}(?:skill|模板)|写.{0,6}skill/i.test(goal);
}

// Classify what the result must do, independently of the caller's label.
// Runtime behaviour, a new control, and a software target are separate
// signals. A request need not use a known verb for an individual feature.
function softwareDelivery(goal){
  if(contentItem(goal))return false;
  if(readOnly(goal))return false;
  if(/^(?:现有|已有|当前|原有|旧版)/.test(goal)&&!/(?:加|改|增|接入|对接|支持|集成|实现|开发|修复|重构)/.test(goal))return false;
  if(/(?:在|用|通过).{0,10}(?:浏览器|编辑器|客户端|页面|网站).{0,6}(?:打开|访问|读取|查看|核对|填写|登录|下载|搜索|撰写)/.test(goal))return false;
  if(/(?:方案|文档|教程|示意图|交互稿|原型图|设计稿|需求分析|可行性|介绍|说明|文案|草案|规范|步骤|建议|对比|调研|调试指南|世界观|策划|脚本大纲)/.test(goal))return false;
  if(/(?:成员|人员|人物|角色|故事|剧情|对白|段落|章节|材料|文字|附件|笔记|模板|邮件|信件|文章)$/.test(goal))return false;
  const host=softwareHost.test(goal);
  const control=/(?:按钮|入口|控件|开关|菜单|选项卡|下拉框|复选框|单选框|输入框|进度条|工具栏|快捷键|滑块|弹窗|组件|导航栏|button|checkbox|shortcut|toggle)/i.test(goal);
  const behavior=/(?:自动|每.{0,6}(?:次|秒|分钟|小时)|一键|实时|定时|触发|点击|双击|按下|长按|拖动|拖拽|拖放|松开|悬停|跳转|回退|撤销|弹出|响应|时就|后就|之后|以后|立即|autosave|onchange|onclick)/i.test(goal);
  const capability=capabilityName.test(goal);
  const connect=/(?:接入|对接|接上|集成|整合到|嵌入|打通|接到|接进|适配|支持|具备|integrate|connect|wireup|addsupportfor)/i.test(goal);
  const request=connect||/(?:给|为|让|把|将|添加|增加|新增|加入|加上|补上|增设|放置|装上|引入|改造|改为|改成|(?:做|补|加|放|搞|弄|整)(?:一|两)?个|add|build|make)/i.test(goal);
  return host&&(behavior||control||capability||request)||
    control&&(behavior||request)||capability&&(behavior||request)||
    behavior&&request&&/(?:游戏|系统|角色|玩家|场景|脚本|项目)/.test(goal)||
    connect&&/(?:服务|游戏|系统|项目|仓库|脚本|代码库)/.test(goal);
}

// A lower-assurance profile in an invocation must not downgrade an
// identifiable implementation request. Never treat task text as authorization.
export function engineering(goal){
  return clauses(goal).some(engineeringItem);
}
function engineeringItem(goal){
  if(readOnly(goal))return false;
  if(operationalChange.test(goal)&&highRisk(goal))return true;
  if(!directEdit.test(goal)&&/(?:的实现|实现细节|实现原理|实现方式|实现现状|实现情况|实现记录|实现历史|实现方案|实现审查|代码审查|开发历史|开发记录)$/.test(goal))return false;
  if(/重构$/.test(goal))return true;
  if(/(?:写|改|改动|更改|变更|更新|调整|编辑|修改)(?:一[下些段份]|现有|源|实际|业务|插件|相关|项目的?)?(?:代码|源码|源文件)|(?:实现|开发|修复|重构|编写|修改).{0,16}(?:函数|接口|逻辑|脚本|代码|功能)/.test(goal)&&
    !/(?:文案|说明|方案|指南|示意图|设计稿|教程)$/.test(goal))return true;
  const inferred=infer(goal);
  if(inferred==='quick'&&!/(?:并|同时|然后)(?:接入|对接|集成|开发|实现|编写|修复)/.test(goal)&&
    !/(?:按钮|菜单|控件|开关)改成(?:点击|双击|按下|长按|自动|触发)/.test(goal))return false;
  if(inferred==='development'||!['diagnosis','research','design'].includes(inferred)&&softwareDelivery(goal))return true;
  if(/(?:增加|添加|新增|加入|加上|加一个|补上|支持|附加|配上).{0,20}(?:功能|接口|入口|按钮|加载器|生成器|脚本|插件|一键撤销|一键导出)/.test(goal)&&
    !/(?:功能|按钮|入口|接口)(?:的)?(?:说明|文案|标题|文字|命名|配色|样式|草案|样稿|示意图|方案|设计稿)|(?:策划案|原型图|设计方案|交互稿)/.test(goal))return true;
  return /^(?:请|帮我|先|只|仅)*(?:实现|开发|编写代码|重构|修复|implement|refactor|bugfix)|(?:开发|实现|修改|修复|优化|编写|重构|新增).{0,18}(?:代码|逻辑|脚本|函数|接口|加载器|校验器|生成器|插件|引擎|功能|程序|自动化测试)|(?:接入|纳入|集成|部署).{0,12}(?:正式仓库|代码仓库)/i.test(goal);
}

// Infer a likely deliverable from one statement. This is not permission.
function infer(goal){
  if(reviewIntent.test(goal)&&!directEdit.test(goal))return 'research';
  if(historical(goal)&&!directEdit.test(goal)||negated.test(goal)||/^(?:只|仅)?讨论/.test(goal))return;
  // Keep the subject of a document or a message from becoming the job.
  if(/[”」』"](?:这|那)?(?:[一二三四五六七八九十两\d]+个)?(?:字|词|文本|文字|文案)?(?:改为|改成|替换为|换成)[“「『"]/.test(goal))return 'quick';
  if(!/并(?:排查|修复|实现|开发|重构)|同时(?:排查|修复|实现|开发|重构)/.test(goal)&&
    (/^(?:请|帮我|先|只|仅|给我)*(?:翻译|润色|重命名|校对|copyedit|rename)/i.test(goal)||
      /(?:修[改正]|替换|改掉|调整|改[一两几个下]*).{0,18}(错别字|错字|标点|字号|排版|按钮文案)|(?:文案|标题|标签|文字|文本|用词).{0,6}(?:改成|改为|调整为|换成|替换为)/.test(goal)))return 'quick';
  if(/^(?:请|帮我|先|只|仅)*(?:调研|做.{0,5}竞品分析|research|compare)/i.test(goal))return 'research';
  if(/排[查错]|诊断|复现|定位.{0,10}(原因|问题|故障)|故障|崩溃|闪退|报错|异常原因|为何.{0,12}(失败|无法)|troubleshoot|diagnos|debug|reproduce/i.test(goal))return 'diagnosis';
  if(/调研|研究|文献|资料搜集|收集.{0,6}来源|竞品分析|技术选型|选型报告|核查来源|调查报告|综合对比|research|compare|investigate/i.test(goal))return 'research';
  if(/^(?:请|帮我|先|只)*(?:实现|开发|编写代码|重构|修[复改].{0,10}(?:逻辑|接口|代码|函数)|implement|refactor)/i.test(goal))return 'development';
  if(/策划|玩法|世界观|规则草案|原型|美术风格|交互稿|概念稿|草图|小样|样稿|界面布局|构思|创意方案|设计.{0,16}(?:方案|系统|页面|玩法|规则|原型|草案)|^.{0,5}设计|方案设计|design|prototype/i.test(goal))return 'design';
  if(/(?:实现|开发|重构|修复)(?!$|方案|过程|历史|记录|背景|细节|原理|说明|文档|情况|方式|思路|现状|审查|审计)|新增功能|新增.{0,10}(?:接口|按钮|入口|视图)|(?:编写|写个|写一个|做个|做一个).{0,8}(?:代码|脚本|工具|网页|程序)|(?:修改|优化|调整).{0,12}(?:代码|逻辑|接口|函数|性能)|编程|自动化测试|功能迭代|添加.{0,12}功能|implement|refactor|bugfix/i.test(goal))return 'development';
  if(/错别字|错字|文案|标点|排版|重命名|改名|整理.{0,10}(?:文档|文件|表格|格式|笔记)|翻译|润色|字号|(?:按钮|标题|标签|文字|用词)(?:名称|文本)?改成|改成[“「『"']|typo|rename|copyedit/i.test(goal))return 'quick';
}
const reasons={quick:'小范围修改，直接执行并核对',development:'需要实现可验证的功能或改动',
  design:'需要比较方案并用小样验证',research:'需要核对来源、对照和结论',diagnosis:'先核实故障现象与原因'};

// Use the same task facts at preview, start, confirmation and transfer.
// A note may add a requirement, never an authorization. Explicit changes
// replace only the fields that were actually revised.
export function workScope(p,todo={}){
  const statement=p.restatement??p.agreement?.restatement;
  const goal=p.goal??todo.title,acceptance=p.acceptance;
  const scope=statement?.scope??p.scope,outcome=statement?.outcome;
  const deliverables=strings(p.deliverables??(acceptance===undefined?[]:[acceptance]),'可验收交付项',32,1200);
  const context=[todo.title,todo.note,scope,outcome,acceptance].filter(Boolean);
  requireThat(context.every(v=>typeof v==='string'),'请用文字说明范围和验收条件');
  const facts=[...new Set([goal,...deliverables,...context].filter(Boolean))];
  const fields={goal:p.goal,'todo.title':todo.title,'todo.note':todo.note,scope,outcome,acceptance,
    ...Object.fromEntries(deliverables.map((v,i)=>['deliverables['+i+']',v]))};
  return {goal,deliverables,context,facts,fields};
}

const riskAction=/删除.{0,12}(?:数据|用户|库|全部|备份|线上)|覆盖.{0,8}(?:数据库|生产|备份)|清空|不可逆|生产环境|重置权限|真实支付|发布|上线|dropdatabase|eraseall/i;
const highRisk=part=>(operationalChange.test(part)||riskAction.test(part))&&!readOnly(part)&&!/(?:发布|上线|部署)(?:说明|文案|手册|指南|记录|历史|流程图)/.test(part);
const actionRequested=part=>engineeringItem(part)||highRisk(part)||directEdit.test(part)||
  !readOnly(part)&&(infer(part)==='quick'||/^(?:交付|输出|制作|撰写)/.test(part));
function routeSignals(brief){
  const matches=[];
  for(const value of brief.facts){
    const field=Object.keys(brief.fields||{}).find(k=>brief.fields[k]===value)||'goal';
    for(const part of clauses(value)){
      const record=rule=>{
        if(!matches.some(m=>m.rule===rule))matches.push({field,rule,fragment:part.slice(0,100)});
      };
      if(engineeringItem(part))record('software_delivery');
      else if(reviewIntent.test(part))record('read_only');
      else if(historical(part))record('history');
      if(highRisk(part))record('high_risk');
    }
  }
  return matches;
}

export function selectRoute(flows,pref,settings,p,fallback='',brief=workScope(p,{title:fallback})){
  const input=p.routing===undefined?{}:p.routing;
  keys(input,['kind','target','risk','complexity','reversible','ambiguous']);
  const {kind,target}=input;
  if(kind!==undefined)requireThat(typeof kind==='string'&&(Object.hasOwn(paths,kind)||kind==='conversation'),'请核对交付类型 routing.kind');
  for(const [key,allowed] of [['risk',['low','normal','high']],['complexity',['small','normal','large']]])
    requireThat(input[key]===undefined||allowed.includes(input[key]),'请核对 routing.'+key);
  for(const key of ['reversible','ambiguous'])requireThat(input[key]===undefined||typeof input[key]==='boolean',key+' 需为真假值');
  const goal=(p.goal===undefined?fallback:text(p.goal,'目标',500)).replace(/[\r\n]+/g,'，').replace(/\s+/g,'').replace(quotations,'“引用”');
  const manual=p.profile!==undefined&&p.profile!=='auto';
  const matches=routeSignals(brief);
  const software=matches.some(m=>m.rule==='software_delivery');
  const sensitive=matches.some(m=>m.rule==='high_risk');
  const noChanges=/不做(?:任何)?改动|不改代码|暂不动手|只交流不实施/.test(goal);
  const discussion=/仅讨论|只讨论|纯聊天|不用执行|仅需解释|只想问|先聊聊|先讨论/.test(goal);
  const question=/^(?:请问|解释一下|什么是|聊聊|你觉得|能否解释|why|what(?:is|are))|[？?]$/i.test(goal)&&
    !/(?:请|帮我|能否|麻烦|可以|能不能).{0,16}(?:完成|调研|调查|审查|审计|评估|核查|复盘|阅读|复核|排查|实现|接入|对接|集成|增加|新增|整理|修复|设计|开发|改成|修改|输出|提供报告)|(?:请|帮我).{0,10}改/.test(goal);
  // Only the goal can turn a discussion into an instruction to act.
  // A profile, todo note or proposed deliverable cannot supply that instruction.
  const discussionOnly=noChanges
    ?!goal.split(sequence).slice(1).some(value=>clauses(value).some(actionRequested))
    :discussion&&!clauses(goal).some(actionRequested);
  if(kind==='conversation'||discussionOnly||!manual&&!kind&&!p.task_type&&question&&!discussion)
    return {mode:'skip',reason:'本次只交流，直接回答，不创建执行。',diagnostics:{matches,rule:'conversation'}};
  if(manual)requireThat(flows.profiles.some(v=>v.id===p.profile),'找不到指定的工作类型，请用 catalog 查看可选项');
  const typed=typeof p.task_type==='string'&&Object.hasOwn(paths,p.task_type)?p.task_type:undefined;
  const fixed=pref.source==='workbench'||settings?.projects?.[p.project_id]?.default_profile||settings?.defaults;
  const hint=kind||typed;
  const inferred=infer(goal);
  const content=brief.facts.some(contentDesign);
  const requested=manual?p.profile:kind;
  const readonly=['research','diagnosis','design'].includes(requested);
  const technical=software||!readonly&&(kind==='development'||typed==='development')&&!content&&inferred!=='quick';
  const byContent=!technical&&content&&!readonly;
  const suggested=technical?'development':byContent?'design':hint||(inferred==='development'?undefined:inferred);
  const pinned=!manual&&!readonly&&p.profile!=='auto'&&fixed;
  let profile=manual?p.profile:pinned?pref.default_profile:suggested||(p.profile==='auto'?flows.default_profile:pref.default_profile);
  let source=manual?'explicit':pinned?'preference':kind?'kind':typed?'task_type':suggested?'goal':'fallback';
  let reason=manual?'本次明确指定':pinned?'沿用本人指定的默认流程':suggested?reasons[profile]:'交付物尚不明确，沿用默认流程';
  if(byContent&&(!manual&&!pinned||['quick','general'].includes(profile))){
    profile='design';
    source='content';
    reason='本次交付写作规则、Skill 或模板，需要用样例检验内容是否符合原意';
  }
  if(technical&&profile!=='development'){
    profile='development';
    source='scope';
    reason='目标或待办包含明确的软件实现，不能用其他流程省略开发核对';
  }
  const risk=sensitive||input.reversible===false?'high':input.risk||'normal';
  const complexity=input.complexity||'normal';
  const align=risk==='high'||complexity==='large'||input.ambiguous===true||/跨模块|跨项目|大规模|全量迁移/.test(goal);
  const avoidQuick=align||p.require_collaboration===true||Array.isArray(p.require_collaboration)||
    (suggested&&suggested!=='quick'&&!manual)||
    /批量|跨模块|上线|发布|部署|权限变更|全量|跨项目|大规模|迁移|覆盖原件|生产库|全站|新版本/.test(goal);
  if((profile==='quick'&&avoidQuick)||(source==='fallback'&&sensitive)){
    profile=byContent?'design':inferred&&inferred!=='quick'?inferred:suggested&&suggested!=='quick'?suggested:'development';
    source='risk';
    reason='范围、风险或分工要求不适合轻量执行，先核对授权和影响范围';
  }
  // A requested profile and a low-risk flag do not establish that the
  // deliverable is a small, reversible edit. Unknown work keeps proof checks.
  if(profile==='quick'&&inferred!=='quick'){
    profile=inferred||'general';
    source='scope';
    reason='没有明确的小范围文字或整理任务，按实际交付核对';
  }
  if(profile==='general'&&inferred==='design'){
    profile='design';
    source='scope';
    reason=reasons.design;
  }
  if(!flows.profiles.some(v=>v.id===profile)){
    profile='general';
    source='fallback';
    reason='当前流程库缺少对应类型，保留通用约定';
  }
  const end=profile==='design'?target||(!/不(?:要)?(?:定稿|出终稿)|只.{0,4}草案/.test(goal)&&/定稿|终稿|正式策划|finalize/i.test(goal)?'final':'draft'):
    profile==='diagnosis'?target||(!/不(?:要)?修复|仅定位|只查原因|(?:先|暂)?不(?:要)?改|不需要修复/.test(goal)&&/修复|解决故障|修好|修正|fix/i.test(goal)?'repair':'cause'):undefined;
  const targetProfile=technical&&readonly?requested:profile;
  if(target!==undefined)requireThat(targetProfile==='design'&&['draft','final'].includes(target)||
    targetProfile==='diagnosis'&&['cause','repair'].includes(target),'交付范围与所选流程不符，请核对 profile 和 routing.target');
  const original=requested||(pinned?pref.default_profile:typed||inferred);
  const diagnostics={matches,rule:source,...(original&&original!==profile?{overridden:original,reason}:{})};
  return {mode:'use',profile,name:flows.profiles.find(v=>v.id===profile).name,source,reason,risk,complexity,
    diagnostics,requires_alignment:align,...(end?{target:end}:{}),steps:stepsFor(profile,end)};
}

export function today(at=Date.now()) {
  // Current working dates in Asia/Shanghai use UTC+08. Also works in hosts without Intl.
  return new Date(new Date(at).getTime()+8*3600_000).toISOString().slice(0,10);
}
