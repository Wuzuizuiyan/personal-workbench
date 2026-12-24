import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {active,configure} from '../options.mjs';
import {setting,selectRoute,stepsFor} from '../rules.mjs';
import {routeState,stepUpdate,transferUpdate} from '../direction.mjs';

const file=name=>readFileSync(new URL('../'+name,import.meta.url),'utf8');
const assets={'flows.json':file('flows.json')};
const flows=active(assets);
const pref=setting(flows);
const select=(goal,options={},prefs=pref,data={})=>selectRoute(flows,prefs,data,{goal,project_id:'A',...options});
const ids=r=>r.steps.map(s=>s.id);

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
