import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {active,configure} from '../options.mjs';
import {coverageProof,revisedSections,sectionRange} from '../agreement.mjs';
import {setting,selectRoute,stepsFor,workScope} from '../rules.mjs';
import {bindSolo,correctedRoute,routeState,stepUpdate,transferUpdate} from '../direction.mjs';

const file=name=>readFileSync(new URL('../'+name,import.meta.url),'utf8');
const assets={'flows.json':file('flows.json')};
const flows=active(assets);
const pref=setting(flows);
const select=(goal,options={},prefs=pref,data={})=>selectRoute(flows,prefs,data,{goal,project_id:'A',...options});
const ids=r=>r.steps.map(s=>s.id);

test('增补累积到本轮确认，明确缩减后不再带回无关的旧章节',()=>{
  const before={first:7,last:8};
  const pending=[{task_stamp:{},correction:'保留原范围并增加待办新增章节',sections:{first:2,last:4}}];
  const union={first:2,last:8,numbers:[2,3,4,7,8]};
  assert.deepEqual(revisedSections(before,pending,['保留完整覆盖第7至8节，新增范围以待办为准']),union);
  assert.deepEqual(revisedSections(before,pending,['仅新增第2至4节，原要求不变']),union);
  assert.deepEqual(revisedSections(before,pending,['原本只做第7至8节，现在增加第2至4节']),union);
  assert.deepEqual(revisedSections(before,[],['新增第2节，再新增第4节']),{first:2,last:8,numbers:[2,4,7,8]});
  assert.deepEqual(revisedSections(before,pending,['不能只保留第3节']),union);
  assert.deepEqual(revisedSections(before,pending,['更正前完整覆盖第7至8节，改为第2至4节']),{first:2,last:4});
  const both=[...pending,{task_stamp:{},correction:'追加第5至6节',sections:{first:5,last:6}}];
  assert.deepEqual(revisedSections(before,both,[]),{first:2,last:8});
  const narrowed=revisedSections(before,both,['这次只保留第3节']);
  assert.deepEqual(narrowed,{first:3,last:3});
  assert.deepEqual(revisedSections(narrowed,[...both,{gate:{type:'confirm'}},{task_stamp:{},correction:'补充来源'}],[]),narrowed);
});

test('替换范围按全部并列编号去重后检查上限，纠正事件和复述沿用同一规则',()=>{
  const before={first:1,last:10};
  const revised=s=>revisedSections(before,[],[s]);
  assert.deepEqual(revised('仅第三节'),{first:3,last:3});
  for(const prefix of ['只覆盖','仅覆盖','改为覆盖','替换为','缩减至']){
    const list=prefix+'第1节、第3至5节';
    const expected={first:1,last:5,numbers:[1,3,4,5]};
    assert.deepEqual(revised('原范围第1至10节，'+list),expected);
    assert.deepEqual(revisedSections(before,[{task_stamp:{},correction:list}],[]),expected);
    assert.deepEqual(revised(prefix+'第1至32章及第32至64章'),{first:1,last:64});
    assert.throws(()=>revised(prefix+'第1节、第2至80节'),/64/);
    assert.throws(()=>revised(prefix+'第1至33项与第40至71项'),/64/);
  }
});

test('四位及更长的章节编号按完整数字解析，超限或失去精度时拒绝',()=>{
  const revised=scope=>revisedSections({first:1,last:10},[],[scope]);
  assert.deepEqual(revised('只覆盖第1节、第1000节'),{first:1,last:1000,numbers:[1,1000]});
  assert.throws(()=>revised('只覆盖第1节、第2至1000节'),/64/);
  assert.deepEqual(revised('只覆盖第1节、第999至1000节'),{first:1,last:1000,numbers:[1,999,1000]});
  const max=Number.MAX_SAFE_INTEGER;
  assert.deepEqual(sectionRange('覆盖第'+max+'节'),{first:max,last:max});
  assert.throws(()=>sectionRange('覆盖第1至'+max+'节'),/64/);
  assert.throws(()=>sectionRange('覆盖第9007199254740992节'),/安全整数/);
  assert.throws(()=>sectionRange('覆盖第1至9007199254740992节'),/安全整数/);
});

test('验收、清单、确认范围和待办正文共同约束交付，分段范围不能只交第一段',()=>{
  const task={title:'制作写作 Skill',note:'完整覆盖第7至8节'};
  const brief=workScope({goal:task.title,deliverables:['第2至4节完整覆盖'],
    acceptance:'逐项覆盖第1至2节',restatement:{scope:'完整核对第8至9节',outcome:'完整覆盖第9至10节'}},task);
  const range=sectionRange(...brief.facts);
  assert.deepEqual(range,{first:1,last:10,numbers:[1,2,3,4,7,8,9,10]});
  const rows=range.numbers.map(section=>({section,source:'原文第'+section+'节',
    requirement:'保留该节批注',evidence:'第'+section+'节批注已保留'}));
  assert.throws(()=>coverageProof(rows.slice(0,4),range),/逐项依据/);
  assert.deepEqual(coverageProof(rows,range),rows);
  assert.deepEqual(workScope({goal:'修改文案',acceptance:'给编辑器接入自动存档'}).deliverables,['给编辑器接入自动存档']);
});

test('单人答复须覆盖目标以外的交付项、标题和确认范围，客户端不能代为扩大',()=>{
  const a='调整按钮文案',b='给编辑器接入自动存档',both=[a,b],joined=both.join('，再');
  const route={...select(joined),collaboration:'solo'};
  const direct={scope:a,reason:'本人许可本次单人完成文案修改',source:'示例会话第 6 段',quote:a+'可以单人执行'};
  const brief={...direct,question:a+'是否由你单人执行？',quote:'可以'};
  for(const context of [{deliverables:both},{deliverables:[b]},{title:b},{title:joined},{scope:b}]){
    for(const basis of [direct,brief,{...brief,scope:joined},{...direct,reason:'我说的是全部'}])
      assert.throws(()=>bindSolo(route,basis,a,context),/本人/);
    const allow=basis=>bindSolo(route,{...direct,reason:'本人明确允许本次全部交付',...basis},a,context);
    assert.equal(allow({quote:'本次所有工作均由你单人完成'}).solo_basis.covers,'whole_task');
    assert.equal(allow({quote:'同意',question:'本次全部交付项是否允许由我一个人完成？'}).solo_basis.covers,'whole_task');
  }
  const consent=(basis,goal=a)=>bindSolo(route,{...direct,scope:goal,reason:'全项授权',...basis},goal,{deliverables:both});
  assert.equal(consent({quote:'我同意你单人完成'+a+'和'+b}).solo_basis.covers,'named_items');
  assert.equal(consent({quote:'可以',question:'关于'+a+'、'+b+'这两项，是否允许由你单人执行？'}).solo_basis.covers,'named_items');
  assert.equal(consent({quote:joined+'可以单人执行'},joined).solo_basis.covers,'task');
  assert.throws(()=>consent({quote:direct.quote},joined),/本人/);
  assert.throws(()=>consent({quote:'可以',question:brief.question},joined),/本人/);
  assert.throws(()=>consent({quote:'本次全部工作我反对你单人完成'}),/本人/);
  assert.throws(()=>consent({quote:'本次全部工作由你单人完成文案，另请人开发'}),/本人/);
});

test('改字段原文的引号内容不会触发开发，但另有软件需求仍应走独立开发',()=>{
  const label='把设置里“新增功能”这四个字改为“更多选项”';
  assert.equal(select(label).profile,'quick');
  assert.equal(select(label+'，再接入自动存档').profile,'development');
});

test('逐项判定混合目标，文案不能隐藏开发，文本中的引语不产生新任务',()=>{
  const dev='给编辑器接入自动存档';
  for(const hint of [{},{profile:'quick'},{profile:'general'},{routing:{kind:'quick'}}]){
    for(const goal of ['修改按钮文案，再给编辑器加一个自动存档',dev+'，顺手改下按钮文案',
      dev+'和编写使用说明',dev+'；附一段使用说明','给编辑器加一个自动存档，再补个使用说明',
      '先编写使用说明以及'+dev,'补充使用说明\n'+dev,'整理文案并开发导出工具','做写作 Skill，同时'+dev,
      dev+'和制作写作模板','写作 Skill、给编辑器接入自动存档',dev+'并同步编写一份说明',
      dev+'并配上使用说明',dev+'和使用说明','完善按钮文案后给编辑器加一个自动存档',
      '制作一个写作 Skill，附加加载器和脚本'])
      assert.equal(select(goal,hint).profile,'development',goal);
    for(const deliverables of [['调整按钮文案',dev],[dev,'写作 Skill 和模板']])
      assert.equal(select('调整按钮文案',{...hint,deliverables}).profile,'development');
    assert.equal(select('调整按钮文案',{...hint,deliverables:['写作 Skill 和模板','修改按钮文案']}).profile,'design');
    assert.equal(select('修正两个错别字，然后制作写作 Skill',hint).profile,'design');
    assert.equal(select('给编辑器写一份自动存档的使用说明',hint).profile,'general');
    assert.equal(select('给编辑器写一份自动存档和恢复的使用说明',hint).profile,'general');
    assert.equal(select('仅讨论如何'+dev+'，再写说明',hint).mode,'skip');
  }
  for(const goal of ['把取消按钮的文案改成放弃','修改按钮文案，暂不接入自动存档',
    '把标题改成“修改文案，再给编辑器接入自动存档”','修改按钮文案和修正两个错别字'])
    assert.equal(select(goal).profile,'quick',goal);
});

test('按软件目标、交互和能力识别口语请求，轻量提示本身不能证明范围',()=>{
  const hints=[{},{profile:'quick'},{profile:'general'},{routing:{kind:'quick'}},
    {task_type:'quick'},{profile:'quick',routing:{kind:'quick',complexity:'small',risk:'low',reversible:true}}];
  for(const goal of ['在编辑器里做一个自动存档','让编辑器每分钟自动保存草稿','给界面补一个取消按钮',
    '给播放器搞个倍速开关','让游戏每隔10秒写一份快照','表单末尾摆一排复选框','点击菜单之后弹出详情',
    '给界面加按钮，然后改文案','把按钮改成点击后关闭窗口','让角色碰到水以后回出生点']){
    for(const hint of hints)assert.equal(select(goal,hint).profile,'development',goal);
  }
  for(const hint of hints){
    for(const goal of ['写作 Skill 和模板','制定策划规范','绘制编辑器界面草图'])
      assert.equal(select(goal,hint).profile,'design',goal);
    for(const goal of ['帮我看看这个','核对登录入口是否正常','帮我在浏览器打开这个页面','在编辑器里写一封邮件'])
      assert.equal(select(goal,hint).profile,'general',goal);
  }
  for(const goal of ['把存档按钮的文字改为“立即保存”','修正写作 Skill 的两个错别字','整理编辑器文档','修改自动存档按钮文案'])
    assert.equal(select(goal,{profile:'quick'}).profile,'quick',goal);
  assert.equal(select('排查编辑器自动存档失败',{profile:'quick'}).profile,'diagnosis');
  assert.equal(select('研究编辑器的自动保存功能',{profile:'quick'}).profile,'research');
  assert.equal(select('只讨论编辑器自动保存',{profile:'quick'}).mode,'skip');
  const pinned={...pref,source:'workbench',default_profile:'quick'};
  assert.equal(select('暂时目标未知',{},pinned).profile,'general');
  assert.equal(select('写作 Skill 和模板',{},pinned).profile,'design');
});

test('软件能力接入按实际交付物选型，项目文档与内容增补不强制按开发处理',()=>{
  for(const goal of ['给编辑器接入自动存档','客户端对接第三方认证','在服务端集成新的缓存','给播放器接上字幕识别',
    '让编辑器支持快捷键','把离线回放接入游戏','把搜索服务接到后台','给系统新增数据同步','Integrate autosave into the editor',
    '给编辑器接入自动存档并补充操作说明','先更新文案然后对接账户服务','让播放器具备字幕识别能力']){
    for(const hints of [{},{routing:{kind:'quick'}},{profile:'quick'},{profile:'general'}])
      assert.equal(select(goal,hints).profile,'development',goal);
    assert.equal(selectRoute(flows,pref,{}, {goal:'更新一下',profile:'quick'},goal).profile,'development');
  }
  for(const goal of ['给项目增加两名成员','给游戏新增一段剧情','整理接入自动存档的步骤','整理服务端第三方接入文档',
    '修改编辑器中自动存档的按钮文案','设计客户端接入新功能的交互稿','撰写接入支付服务的说明'])
    assert.notEqual(select(goal).profile,'development',goal);
  assert.equal(select('仅讨论如何给编辑器接入自动存档').mode,'skip');
  assert.equal(select('调研编辑器如何接入自动存档').profile,'research');
  assert.equal(select('能否帮我给编辑器接入自动存档？').profile,'development');
});

test('原文中的否定或劝阻不能把全文要求缩成一节',()=>{
  assert.deepEqual(sectionRange('第2至4节完整覆盖，不能只做第3节'),{first:2,last:4});
  assert.equal(sectionRange('不允许仅保留第3节'),undefined);
  assert.deepEqual(sectionRange('范围改为仅第三节'),{first:3,last:3});
});

test('整项单人执行要有明确肯定的原话，不从拒绝、反问或局部授权中截取关键字',()=>{
  const scope='开发导出接口';
  const route={...select(scope),collaboration:'solo'};
  const consent=(quote,question)=>bindSolo(route,{scope,reason:'本次按本人选择执行',source:'示例会话第 4 条',quote,question},scope);
  for(const quote of ['我反对这次单人开发','你们这次别一个人做','这次我自己验收，你找另一个人开发。',
    '你就单独派一个子助手开发，另请人测试','本次允许开发人员自己先验证一遍，但仍需要独立验收',
    '这次我自己完成','你自己完成测试','同意你单独做开发，另请人验收','你一个人做吗？','这次别让你一个人做',
    '可以','这次我没有同意你单人完成','拒绝这次单人执行','你自己完成另外一件事','同意单人测试','用户已同意单人完成'])
    assert.throws(()=>consent(quote),/本人/,quote);
  for(const question of ['开发导出接口是否坚持独立测试，每个角色都单独派人？','开发导出接口是否由我单人测试？',
    '开发导出接口是否允许单人处理还是请同事验收？','这次能否由我自己完成开发另一个入口？'])
    assert.throws(()=>consent('可以',question),/本人/,question);
  for(const quote of ['这个简单，你一个人做完就行','好的，走单人模式吧','这次允许你单人完成','你自己做吧','这次你一个人做就行','我同意本次由你独自完成',
    '可以用单人模式','开发导出接口，这次由你单人完成','本次同意单人执行'])
    assert.equal(consent(quote).solo_basis.quote,quote);
  for(const question of ['关于开发导出接口，是否允许本次由你单人执行？','开发导出接口可以由我一个人完成吗？'])
    assert.equal(consent('可以',question).solo_basis.question,question);
});

test('给现有页面增加功能不能被轻量提示或常规偏好降级',()=>{
  for(const goal of ['给存档页增加一键撤销功能','在编辑器加一个撤销按钮','为文件列表加入批量导出功能','添加数据导出接口']){
    assert.equal(select(goal).profile,'development',goal);
    assert.equal(select(goal,{profile:'quick'}).profile,'development',goal);
    assert.equal(select(goal,{profile:'general'}).profile,'development',goal);
  }
  assert.equal(select('只讨论给存档页增加一键撤销功能').mode,'skip');
  assert.equal(select('设计新增撤销功能的交互稿').profile,'design');
  assert.equal(select('修改增加一键撤销功能的按钮文案').profile,'quick');
  for(const profile of ['quick','general','design']){
    const view={plan:{},route:{profile,completed:[]},effective:{goal:'整理素材'}};
    const revision={restatement:{scope:'整理素材',outcome:'样稿可核对'}};
    assert.equal(correctedRoute(view,revision,'整理素材',flows),undefined);
    if(profile!=='design')
      assert.equal(correctedRoute(view,{...revision,goal:'写作 Skill 和模板'},'整理素材',flows).route.profile,'design');
    for(const key of ['scope','outcome']){
      const changed={restatement:{...revision.restatement,[key]:'开发数据导出接口'}};
      const {route}=correctedRoute(view,changed,'整理素材',flows);
      assert.equal(route.collaboration,'auto');
      assert.deepEqual(ids(route),['implement','test','accept']);
    }
  }
});

test('写作 Skill 看内容交付，客户端误报开发不跳过样稿，保持明确偏好和实际工程边界',()=>{
  const hint={routing:{kind:'development'},task_type:'development'};
  for(const goal of ['制作写作 Skill 和内容模板，交付审阅样例','按参考文档完整优化项目 Skill、模板和样例',
    '拟定策划写作规范','制定技能撰写规范','完善文档规范与样稿']){
    assert.equal(select(goal).profile,'design',goal);
    assert.equal(select(goal,hint).profile,'design',goal);
    assert.equal(select(goal,{...hint,profile:'development'}).profile,'development');
    assert.equal(select(goal,hint,{...pref,source:'workbench',default_profile:'research'}).profile,'research');
  }
  for(const goal of ['实现 Skill 加载器','优化写作 Skill 校验脚本','将写作 Skill 接入正式仓库','新增模板生成器功能'])
    assert.equal(select(goal,hint).profile,'development',goal);
  assert.equal(select('只讨论写作规范').mode,'skip');
  assert.equal(select('修正写作规范里的错别字').profile,'quick');
  assert.equal(select('排查 Skill 加载失败').profile,'diagnosis');
});

test('按交付物初选，疑问语气不覆盖明确请求',()=>{
  for(const [goal,profile,target] of [
    ['把保存按钮改成保存修改','quick'],['整理文件名','quick'],['帮我改两个错别字好吗？','quick'],
    ['修改策划案里的三个错别字','quick'],['帮我润色调研报告','quick'],['修改报错按钮文案','quick'],
    ['调研竞品的报错页面','research'],['优化导入逻辑','development'],['写一个计时脚本','development'],
    ['设计一套战斗机制','design','draft'],['给我策划草案，先不定稿','design','draft'],
    ['完成玩法策划定稿','design','final'],['开发设计稿里的按钮','development'],
    ['重构文件管理器','development'],['可以帮我调研同类产品吗？','research'],
    ['技术选型报告','research'],['排查打开项目闪退，暂不修复','diagnosis','cause'],
    ['定位并修复启动时崩溃','diagnosis','repair'],['内容待补','general']
  ]){
    const r=select(goal);
    assert.equal(r.profile,profile,goal);
    assert.equal(r.target,target,goal);
  }
  for(const goal of ['什么是自动化测试？','我只想问为什么启动报错','仅讨论设计思路','这个方向好吗？'])
    assert.equal(select(goal).mode,'skip',goal);
  assert.equal(select('设计下一关',{routing:{kind:'conversation'},profile:'development'}).mode,'skip');
  assert.equal(select('内容待补',{task_type:'diagnosis'}).profile,'diagnosis');
  assert.equal(select('改文案',{routing:{kind:'research'}}).profile,'research');
});

test('识别风险和复杂度，轻量偏好不能掩盖危险操作',()=>{
  for(const [goal,routing] of [
    ['删除生产环境全部数据',{}],['改文案',{risk:'high'}],['整理文件',{reversible:false}],
    ['整理文档',{complexity:'large'}],['改标点',{ambiguous:true}]
  ]){
    const r=select(goal,{routing,profile:'quick'});
    assert.equal(r.profile,'development');
    assert.equal(r.requires_alignment,true);
    assert.equal(r.source,'risk');
  }
  assert.equal(select('清空数据库').profile,'development');
  assert.equal(select('批量重命名用户文件').profile,'development');
  assert.equal(select('跨模块重构').requires_alignment,true);
  assert.equal(select('改文案',{require_collaboration:true}).profile,'development');
  assert.equal(select('调研生产环境可用性').profile,'research');
  assert.equal(select('整理文件',{routing:{complexity:'small',reversible:true,risk:'low'}}).profile,'quick');
  for(const routing of [{target:'ship'},{kind:'unknown'},{risk:'very'},{reversible:1},{ambiguous:null},{complexity:'other'},{bogus:true}])
    assert.throws(()=>select('设计主页',{routing}));
});

test('个人选择、项目偏好、指定自动选择和旧的自定义流程库',async()=>{
  const pinned={...pref,source:'workbench',default_profile:'design'};
  assert.equal(select('调研可选方案',{},pinned).source,'preference');
  assert.equal(select('调研可选方案',{},pinned).profile,'design');
  assert.equal(select('调研可选方案',{profile:'auto'},pinned).profile,'research');
  assert.equal(select('待补',{profile:'auto'},pinned).profile,'general');
  assert.equal(select('调研可选方案',{profile:'development'},pinned).source,'explicit');
  assert.equal(select('修复登录逻辑',{}, {...pinned,default_profile:'quick'}).profile,'development');
  assert.equal(select('整理笔记',{},pinned,{projects:{A:{default_profile:'design'}}}).profile,'design');
  const profiles=flows.profiles.filter(p=>!['diagnosis','quick'].includes(p.id));
  profiles.push({id:'custom-a',name:'轻量执行',checks:['项目核对项'],focus:'项目独有说明'});
  const old={defaults:'custom-a',profiles};
  const upgraded=active(assets,old);
  assert.deepEqual(upgraded.profiles.slice(0,profiles.length),profiles);
  assert.equal(upgraded.profiles.length,profiles.length+2);
  assert.equal(selectRoute(upgraded,setting(upgraded),old,{goal:'调研'}).profile,'custom-a');
  const port={settings:old,call:async()=>({items:[]})};
  const saved=await configure(port,assets,{id:'default',values:{profile:'auto'}});
  assert.equal(saved.save.defaults,undefined);
  assert.equal(old.defaults,'custom-a');
});

test('各类步骤有独立次序，保留通用流程和旧版执行',()=>{
  assert.deepEqual(ids(select('整理文件')),['check']);
  assert.deepEqual(ids(select('实现筛选器')),['implement','test','accept']);
  assert.deepEqual(ids(select('设计交互稿')),['explore','sample','evaluate']);
  assert.deepEqual(ids(select('策划定稿')),['explore','sample','evaluate','decide','finalize']);
  assert.deepEqual(ids(select('研究资料')),['sources','crosscheck','conclude']);
  assert.deepEqual(ids(select('排查报错')),['reproduce','hypothesize','isolate']);
  assert.deepEqual(ids(select('排查并修复')),['reproduce','hypothesize','isolate','fix','regression']);
  assert.deepEqual(stepsFor('general'),[]);
  assert.equal(routeState({plan:{},events:[]},{},{}),undefined);
  assert.throws(()=>transferUpdate({}, {}, flows),/旧执行/);
});

test('新改动和用户纠正使推演失效，不接受跳步或把工作台检查码当作证据',()=>{
  const route=select('设计玩法'),plan={route};
  const events=route.steps.map((step,i)=>({kind:'progress',step,summary:step.name,evidence:['材料 '+i]}));
  const state=()=>routeState({plan,events},plan,{});
  assert.equal(state().next,null);
  events.push({kind:'progress',changes:['demo.md']});
  assert.equal(state().next.id,'sample');
  assert.throws(()=>stepUpdate('evaluate',{route:state()},['记录']),/先完成/);
  assert.throws(()=>stepUpdate('sample',{route:state()},['wbq1:abc']),/真实材料/);
  events.push({kind:'progress',correction:'重新考虑场景'});
  assert.equal(state().next.id,'explore');
});

test('工作流与复盘声明彼此真实版本，并遵守宿主的扩展容量',()=>{
  const flow=JSON.parse(file('manifest.json')),retro=JSON.parse(file('../retrospective/manifest.json'));
  assert.deepEqual([flow.version,retro.version],['2.7.1','1.1.4']);
  for(const s of [flow.extension.hint,flows.common.join(''),file(flow.extension.guide),file('README.md')]){
    for(const word of ['端到端主路径','有出处','backlog','已核实事实、推断、示意例和未知项'])assert.ok(s.includes(word),word);
  }
  assert.equal(flow.version,flows.version);
  for(const [source,target] of [[flow,retro],[retro,flow]]){
    const imports=source.extension.imports.filter(row=>row.plugin_id===target.name);
    assert.ok(imports.length);
    for(const row of imports)assert.equal(row.version,target.version,row.action);
  }
  assert.ok(flow.extension.modules.length<=24&&flow.extension.actions.length<=32);
  assert.ok(Buffer.byteLength(flow.extension.hint)<=720);
  assert.ok(Buffer.byteLength(file(flow.extension.guide))<=65536);
});

test('审查对象和历史说明不算实施，显式只读目标保留，实际开发不能降级',()=>{
  for(const verb of ['审查','审计','评估','核查','复盘','阅读','复核'])
    assert.equal(select(verb+'工作流实现代码').profile,'research',verb);
  const todo={title:'审查工作流实现',note:'此前由 Codex 实现导出功能'};
  for(const [profile,target] of [['research'],['design','final'],['diagnosis','cause']]){
    const p={goal:'查阅使用记录',routing:{kind:profile,target}};
    const route=selectRoute(flows,pref,{},p,todo.title,workScope(p,todo));
    assert.equal(route.profile,profile);
    assert.equal(route.target,target);
    assert.ok(route.diagnostics.matches.some(m=>m.field==='todo.note'&&m.rule==='history'));
    const dev=select(p.goal,{profile,routing:{target},deliverables:['修改代码实现导出功能']});
    assert.equal(dev.profile,'development');
    assert.equal(dev.target,undefined);
    assert.equal(dev.diagnostics.overridden,profile);
    assert.equal(dev.diagnostics.matches[0].field,'deliverables[0]');
  }
  for(const goal of ['修复‘只讨论’误判','修复“仅讨论”误判','先讨论一下，然后实现导出','审查实现，并写代码','修改此前实现的代码'])
    assert.equal(select(goal).profile,'development',goal);
  for(const goal of ['审查现有工作流实现，此前由 Codex 实现','只读检查历史执行记录',
    '之前由团队开发导出功能','原有实现','已有实现','历史审计'])
    assert.equal(select(goal,{profile:'research'}).profile,'research',goal);
});

test('历史和测试作为业务对象时保留开发与部署信号',()=>{
  for(const item of ['历史记录页面新增导出功能','历史订单重构','测试页面新增导出功能','测试订单重构',
    '测试页面加入导出按钮','测试表单放置提交按钮','测试环境迁移数据库','测试环境部署新版本',
    '此前的页面加入导出按钮','背景：历史记录页面新增导出功能']){
    assert.equal(select(item,{profile:'research'}).profile,'development',item);
    const route=select('修改按钮文案',{profile:'quick',deliverables:[item]});
    assert.equal(route.profile,'development',item);
    assert.ok(route.diagnostics.matches.some(m=>m.rule==='software_delivery'&&m.field==='deliverables[0]'));
  }
  for(const item of ['测试环境部署新版本','测试环境迁移数据库','历史数据库迁移']){
    const deploy=select('修改按钮文案',{profile:'quick',routing:{risk:'low'},deliverables:[item]});
    assert.equal(deploy.profile,'development');
    assert.equal(deploy.risk,'high');
    assert.equal(deploy.requires_alignment,true);
    assert.ok(deploy.diagnostics.matches.some(m=>m.rule==='high_risk'&&m.field==='deliverables[0]'));
  }
  assert.equal(select('测试编辑器自动保存',{profile:'research'}).profile,'research');
  assert.equal(select('测试部署脚本').requires_alignment,false);
});

test('纯讨论优先于客户端提示，引语与后续实施动作仍按实际任务判定',()=>{
  for(const hint of [{profile:'quick'},{profile:'development'},{routing:{kind:'research'}},{task_type:'development'}]){
    const topics='编辑器自动保存、编辑器一键导出';
    for(const goal of ['只讨论编辑器自动保存','仅讨论方案','先聊聊不做改动','仅讨论实现方案',
      '只讨论'+topics,'仅讨论'+topics,'只讨论'+topics+'，不做任何改动',
      ...['不做任何改动','不改代码','暂不动手','只交流不实施'].map(stop=>topics+'，'+stop)])
      assert.equal(select(goal,hint).mode,'skip',goal);
    for(const goal of ['修复“只讨论”误判','先讨论一下，然后实现导出功能','先讨论再实现导出',
      '暂不动手，先讨论方案，随后实现导出','先讨论，不改代码，然后给编辑器接入自动存档'])
      assert.equal(select(goal,hint).profile,'development',goal);
  }
  assert.equal(select('先讨论一下，然后修改按钮文案').mode,'use');
  assert.equal(select('先讨论一下，然后清空数据库').requires_alignment,true);
  assert.equal(select('只讨论方案',{profile:'development',deliverables:['实现导出功能']}).mode,'skip');
});

test('发布风险扫描整个约定，读取生产资料和否定操作不触发高风险',()=>{
  const p={goal:'整理文件',routing:{risk:'low'}};
  for(const action of ['发布新版本','部署服务','上线','清空数据库','先查看生产环境再部署']){
    const route=selectRoute(flows,pref,{},p,'',workScope(p,{note:action}));
    assert.equal(route.requires_alignment,true,action);
    assert.equal(route.diagnostics.matches.find(m=>m.rule==='high_risk').field,'todo.note');
    assert.equal(select(p.goal,{deliverables:[action]}).risk,'high');
  }
  for(const goal of ['调研生产环境','查看生产环境','审查部署脚本','仅查看生产环境，不发布'])
    assert.equal(select(goal).requires_alignment,false,goal);
});

test('否定的范围不触发上限，正向单节、分段和上限仍生效',()=>{
  assert.equal(sectionRange('无需完整覆盖第1至100节'),undefined);
  assert.equal(sectionRange('完整交付一项功能'),undefined);
  assert.deepEqual(sectionRange('第5节'),{first:5,last:5});
  assert.deepEqual(sectionRange('不用覆盖第1节至第100节，只核对第3节'),{first:3,last:3});
  assert.deepEqual(sectionRange('完整覆盖第2章到第4章、第6～7章'),{first:2,last:7,numbers:[2,3,4,6,7]});
  assert.throws(()=>sectionRange('完整覆盖第1至100节'),/64/);
});

test('否定覆盖延续到所有并列范围，转折和新句恢复正向核对',()=>{
  assert.equal(sectionRange('无需覆盖第1节、第2节'),undefined);
  assert.equal(sectionRange('无需覆盖第1至3节、第5至100节'),undefined);
  assert.deepEqual(sectionRange('第1节，第2节'),{first:1,last:2});
  for(const prefix of ['无需覆盖','不用核对','不必检查','不需要包含','不要求覆盖','跳过','排除']){
    const excluded=prefix+'第1节，第2节和第3节及第4节与第5节,第6节';
    assert.equal(sectionRange(excluded),undefined,prefix);
    assert.deepEqual(sectionRange(excluded+'，但需要覆盖第8节、第10节'),{first:8,last:10,numbers:[8,10]});
  }
  for(const turn of ['但覆盖','仅核对','只检查','需要','改为','要求覆盖','。','；'])
    assert.deepEqual(sectionRange('无需覆盖第1节、第2节'+turn+'第4节'),{first:4,last:4},turn);
  assert.deepEqual(sectionRange('覆盖第1节、跳过第2节和第3节，改为覆盖第5节'),{first:1,last:5,numbers:[1,5]});
  assert.throws(()=>sectionRange('无需覆盖第1节、第2节，但要求覆盖第5至100节'),/64/);
});

test('后置否定作用于整组编号，独立的肯定要求保留',()=>{
  for(const join of ['、','和','及','与','以及','，']){
    for(const suffix of ['无需覆盖','不用核对','不要求覆盖','跳过','排除']){
      const excluded='第1至100节'+join+'第102节'+suffix;
      assert.equal(sectionRange(excluded),undefined,excluded);
      for(const boundary of ['。','；','，','、'])
        assert.deepEqual(sectionRange('第7节需要覆盖'+boundary+excluded+'；覆盖第9节'),{first:7,last:9,numbers:[7,9]});
    }
  }
  assert.deepEqual(sectionRange('第1节需要核对、第2节与第3节不用核对'),{first:1,last:1});
  assert.deepEqual(sectionRange('第1至100节、第102节无需覆盖以及第3节需要覆盖'),{first:3,last:3});
  assert.deepEqual(sectionRange('覆盖第1节和第2节跳过第3节'),{first:1,last:2});
  assert.throws(()=>sectionRange('第1至100节需要覆盖、第102节无需覆盖'),/64/);
});

test('非开发单人设计可登记本人选择，细节纠正保留步骤，实质纠正重核',()=>{
  const route=bindSolo({...select('设计玩法定稿'),collaboration:'solo'},undefined,'设计玩法定稿');
  const plan={route},events=[];
  const state=()=>routeState({plan,events},plan,{});
  for(const {id} of route.steps){
    const evidence=['样例第二段的操作结果'];
    const raw=id==='decide'?{id,source:'本人选第二稿'}:id;
    const {step}=stepUpdate(raw,{route:state()},evidence);
    events.push({kind:'progress',step,evidence});
  }
  events.push({kind:'progress',correction:'标点统一',correction_scope:'detail'});
  assert.equal(state().completed[3].source,'本人选第二稿');
  assert.equal(state().next,null);
  events.push({kind:'progress',correction:'更换受众'});
  assert.equal(state().next.id,'explore');
});
