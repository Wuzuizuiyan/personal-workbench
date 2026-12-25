// node plugins/workflow/test/routing.mjs <workbench executable>
// Stand-in participants exercise registration rules, not human review or dispatch.
import assert from 'node:assert/strict';
import {isolatedSessions} from './run-client.mjs';
const session=isolatedSessions(process.argv[2]);
let project_id,shared,first,selection;
const actor='示例协调人';
const grant=scope=>({scope,reason:'仅本次离线验证样例',source:'示例用户第 3 条回复',quote:'这次允许你单人完成'});
const build={id:'build',version:'fixture-01'};
const verify={id:'check',version:build.version,procedure:'从新窗口打开入口并对照结果',limits:'仅本机自测，未获独立验收'};
const ids=v=>({project_id,work_id:v.work_id});
const at=v=>({...ids(v),actor,head:v.head});
const task=async(call,goal)=>({project_id,work_id:(await call('create_todo',{project_id,title:goal})).id});
const open=async({call,plugin},goal,options={})=>plugin('begin',{...await task(call,goal),actor,goal,
  why:'核对实际交付范围',acceptance:'留存结果与判断依据',next:'记录工作成果',...options});
const step=(plugin,v,step,summary,evidence=[])=>plugin('progress',{...at(v),step,summary,evidence});
const turn=(plugin,v,switch_profile)=>plugin('progress',{...at(v),switch_profile});
const done=(plugin,v)=>plugin('finish',{...at(v),result:'示例交付，覆盖范围已记录',documents:'检查材料保留在执行中'});
const base={stage:'implement',restatement:{why:'让操作可恢复',users:'编辑者保存内容',outcome:'重试不丢稿',scope:'仅编辑器'},
  confirmation:'示例用户允许定位、试做和实施',allowed_paths:['editor'],boundaries:['保留已有草稿']};

await session('selection-and-quick',async({call,plugin,writes})=>{
  project_id=(await call('create_project',{name:'流程示例',color:'#28585c'})).id;
  const goal='只讨论保存失败的原因';
  const work=await task(call,goal);
  const before=writes.length;
  assert.equal((await plugin('catalog',{project_id,goal})).selection.mode,'skip');
  await assert.rejects(plugin('begin',{...work,actor,goal}),/只交流/);
  assert.equal(writes.length,before);
  const edit='把保存按钮改成保存修改';
  const quick=await task(call,edit);
  const choice=await plugin('catalog',quick);
  assert.equal(choice.selection.profile,'quick');
  const v=await plugin('begin',{...quick,actor,goal:edit});
  assert.equal(v.collaboration.mode,'solo');
  assert.equal(v.can_finish,false);
  assert.equal((await plugin('catalog',{...quick,goal:'排查问题'})).selection.mode,'resume');
  await assert.rejects(done(plugin,v),/执行并核对/);
  const checked=await plugin('progress',{...at(v),summary:'已修改文案',evidence:['对照编辑页，按钮显示“保存修改”，操作保持不变']});
  assert.equal(checked.can_finish,true);
  assert.equal(checked.acceptance_basis.state==='reviewed',false);
  await done(plugin,checked);
  assert.equal((await call('get_todo',{id:v.work_id})).done,true);
  const risk=await open({call,plugin},'清空数据库并整理文件',{profile:'quick'});
  assert.equal(risk.agreement.stage,'align');
  assert.equal(risk.route.profile,'development');
  await assert.rejects(turn(plugin,risk,{to:'quick',reason:'仅改名',carry:'尚无修改',source:'假设'}),/不允许/);
  await assert.rejects(turn(plugin,risk,{to:'research',reason:'先比对',carry:'仅有需求'}),/授权|对齐/);
  console.log('通过 · 对话无写入、轻量一次自查、风险拦截和已有任务接续');
});

await session('integration-and-fallback',async ctx=>{
  const {call,plugin}=ctx;
  const goal='给编辑器接入自动存档';
  for(const hint of [{},{profile:'quick'},{routing:{kind:'quick'}},{profile:'general'}]){
    const route=(await plugin('catalog',{project_id,goal,...hint})).selection;
    assert.equal(route.profile,'development');
    const v=await open(ctx,goal,hint);
    assert.equal(v.can_finish,false);
    assert.equal(v.collaboration.mode,'auto');
    assert.deepEqual(v.route.steps.map(s=>s.id),['implement','test','accept']);
    await assert.rejects(step(plugin,v,'check','直接自查',['样例编辑器切换窗口后新档案存在']),/实际派发|真实/);
    await assert.rejects(done(plugin,v),/尚待完成/);
    assert.equal((await call('get_todo',{id:v.work_id})).done,false);
  }
  let v=await open(ctx,'核对交接材料');
  const publish=()=>plugin('check',{...ids(v),head:v.head,intent:'publish',action:'发布核对结果',deliverable:1,publication_source:'示例本人允许发布'});
  const progress=evidence=>plugin('progress',{...at(v),deliverable:1,summary:'核对交接记录',alignment:'接手人能读到原始目标',next:'交付',evidence});
  assert.equal(v.route.profile,'general');
  for(const evidence of [undefined,['已完成'],['wbq1:placeholder']]){
    if(evidence)v=await progress(evidence);
    assert.equal(v.can_finish,false);
    assert.equal((await publish()).allowed,false);
    await assert.rejects(done(plugin,v),/逐项交付依据/);
    assert.equal((await call('get_todo',{id:v.work_id})).done,false);
  }
  const read=await plugin('resume',ids(v));
  assert.equal(read.plan.goal,'核对交接材料');
  v=await progress(['交接记录按原任务重读成功，原始目标为“核对交接材料”']);
  assert.equal((await publish()).allowed,true);
  assert.equal((await done(plugin,v)).audit.delivered,true);
  console.log('通过 · 接入软件能力必须独立开发，通用交付与发布均需实际依据');
});

await session('informal-software-and-content',async ctx=>{
  const {plugin}=ctx;
  for(const goal of ['在编辑器里做一个自动存档','让编辑器每分钟自动保存草稿','给界面补一个取消按钮']){
    for(const hint of [{},{profile:'quick'}]){
      const v=await open(ctx,goal,hint);
      assert.equal(v.route.profile,'development');
      assert.equal(v.collaboration.mode,'auto');
      await assert.rejects(step(plugin,v,'check','跳过分工',['无关材料']),/实际派发|真实/);
      await assert.rejects(done(plugin,v),/尚待完成/);
    }
  }
  const v=await open(ctx,'写作 Skill 和模板',{profile:'quick',routing:{kind:'quick'}});
  assert.equal(v.route.profile,'design');
  assert.deepEqual(v.route.steps.map(s=>s.id),['explore','sample','evaluate']);
  for(const to of ['quick','general'])
    await assert.rejects(turn(plugin,v,{to,reason:'只做核对',carry:'已有草稿',source:'示例授权'}),/不允许/);
  await assert.rejects(done(plugin,v),/尚待完成/);
  console.log('通过 · 软件行为与交互不能降轻量，写作模板不能跳过样稿和场景推演');
});

await session('mixed-targets',async ctx=>{
  const {call,plugin}=ctx;
  const dev='给编辑器接入自动存档',deliverables=['调整按钮文案',dev];
  for(const hint of [{},{profile:'quick'}]){
    for(const goal of ['修改按钮文案，再给编辑器加一个自动存档',dev+'，顺手改下按钮文案',
      dev+'和编写使用说明',dev+'；附一段使用说明','给编辑器加一个自动存档，再补个使用说明',
      '调整按钮文案','整理本次交付清单']){
      const explicit=['调整按钮文案','整理本次交付清单'].includes(goal);
      const options=explicit?{...hint,deliverables}:hint;
      assert.equal((await plugin('catalog',{project_id,goal,...options})).selection.profile,'development');
      let v=await open(ctx,goal,options);
      assert.equal(v.route.profile,'development');
      assert.equal(v.collaboration.mode,'auto');
      for(const deliverable of explicit?[1,2]:[1]){
        v=await plugin('progress',{...at(v),summary:'只看见菜单',alignment:'尚无独立分工',
          next:'核对发布请求',deliverable,evidence:['在本机编辑器的菜单栏已看到新增入口']});
      }
      assert.equal(v.can_finish,false);
      const publish=await plugin('check',{...ids(v),head:v.head,intent:'publish',action:'发布当前成果',
        deliverable:1,publication_source:'本次示例用户同意发布'});
      assert.equal(publish.allowed,false);
      await assert.rejects(done(plugin,v),/尚待完成/);
      assert.equal((await call('get_todo',{id:v.work_id})).done,false);
    }
  }
  let v=await open(ctx,'调整标题文字',{profile:'quick'});
  const update=patch=>plugin('progress',{...at(v),summary:'核对清单',alignment:'需同时满足两项',next:'补齐分工',...patch});
  v=await update({correction:'新增独立软件交付项'});
  v=await update({gate:{type:'restate',why:'原清单不全',users:'编辑人员',scope:'本次清单',outcome:'按清单核对',deliverables}});
  v=await update({gate:{type:'confirm',source:'用户同意这两项交付',allow:'implement'}});
  assert.equal(v.route.profile,'development');
  assert.equal(v.route.next.id,'implement');
  assert.deepEqual(v.effective.deliverables,deliverables);
  console.log('通过 · 混合请求及明示清单逐项选型，补一条无关依据不能发布或交付');
});

await session('effective-delivery-inputs',async ctx=>{
  const {plugin,call}=ctx;
  const goal='调整按钮文案',feature='给编辑器接入自动存档';
  const partial={collaboration:'solo',solo_basis:{...grant(goal),quote:goal+'可以单人执行'}};
  const denyPublish=async v=>{
    const publish=await plugin('check',{...ids(v),head:v.head,intent:'publish',deliverable:1,action:'对外发布',
      publication_source:'示例同意本次发布'});
    assert.equal(publish.allowed,false);
    assert.equal(v.can_finish,false);
    await assert.rejects(done(plugin,v),/尚待完成|逐项依据/);
    assert.equal((await call('get_todo',{id:v.work_id})).done,false);
  };
  const post=(v,patch)=>plugin('progress',{...at(v),summary:'核对实际成果',alignment:'以实际交付约定为准',next:'补充依据',...patch});
  const agreed={why:'减少丢失',users:'编辑者',scope:'本次编辑器',outcome:'可以恢复'};
  for(const field of ['acceptance','scope','outcome','note','deliverables']){
    const t=await call('create_todo',{project_id,title:goal,...(field==='note'?{note:feature}:{})});
    const inputs={project_id,work_id:t.id,goal,profile:'quick',acceptance:field==='acceptance'?feature:goal};
    if(field==='scope'||field==='outcome')inputs.restatement={...agreed,[field]:feature};
    if(field==='deliverables')inputs.deliverables=[feature];
    const begin={...inputs,actor,why:'验收需要核对实际能力',next:'核对',
      ...(inputs.restatement?{stage:'implement',confirmation:'示例用户确认本次范围'}:{})};
    const preview=await plugin('catalog',{...inputs,...partial});
    assert.equal(preview.selection.profile,'development',field);
    assert.match(preview.selection.solo_blocked,/全部工作/,field);
    await assert.rejects(plugin('begin',{...begin,...partial}),/全部工作/);
    let v=await plugin('begin',begin);
    assert.equal(v.route.profile,'development',field);
    assert.equal(v.collaboration.mode,'auto');
    const swap={to:'development',...partial,source:'示例答复',reason:'确认仅允许文案',carry:'没有实现成果'};
    await assert.rejects(turn(plugin,v,swap),/全部工作/);
    v=await post(v,{deliverable:1,evidence:['在编辑器看到按钮已改成指定文字']});
    await denyPublish(v);
  }
  let v=await open(ctx,goal,{stage:'align'});
  v=await post(v,{gate:{type:'restate',...agreed,scope:feature}});
  v=await post(v,{gate:{type:'confirm',source:'示例本人确认新增能力',allow:'implement'}});
  assert.equal(v.route.profile,'development');
  assert.equal(v.route.next.id,'implement');
  await denyPublish(v);
  const range='完整覆盖第2至4节',draft='制作写作 Skill';
  for(const field of ['acceptance','scope','outcome','note','deliverables','confirm']){
    const t=await call('create_todo',{project_id,title:draft,...(field==='note'?{note:range}:{})});
    const inputs={project_id,work_id:t.id,goal:draft,acceptance:field==='acceptance'?range:'覆盖写作要求'};
    if(field==='scope'||field==='outcome')inputs.restatement={...agreed,[field]:range};
    if(field==='deliverables')inputs.deliverables=[range];
    const expected={first:2,last:4};
    if(field!=='confirm')assert.deepEqual((await plugin('catalog',inputs)).selection.sections,expected,field);
    let v=await plugin('begin',{...inputs,actor,why:'完整核对章节',next:'核对',
      ...(field==='confirm'?{stage:'align'}:inputs.restatement?{stage:'implement',confirmation:'已同意'}:{})});
    if(field==='confirm'){
      v=await post(v,{gate:{type:'restate',...agreed,outcome:range}});
      v=await post(v,{gate:{type:'confirm',source:'示例用户确认逐节对照',allow:'implement'}});
    }
    assert.deepEqual(v.effective.sections,expected,field);
    v=await step(plugin,v,'explore','检查章节范围');
    v=await step(plugin,v,'sample','第2节样稿',['只有第二节样例']);
    v=await step(plugin,v,'evaluate','测试样稿',['第2节样稿模拟输入输出符合要求','仅覆盖第2节，其他章节待补']);
    assert.equal(v.coverage.complete,false);
    await denyPublish(v);
  }
  console.log('通过 · 预览、验收、交付清单、备注、初次确认、授权和逐项证据使用相同的有效范围');
});

let expanded;
await session('before-technical-correction',async ctx=>{
  const {call,plugin}=ctx;
  let v=await open(ctx,'修改按钮文案');
  v=await step(plugin,v,'check','按钮文案已更新',['保存按钮文字已对照']);
  assert.equal(v.can_finish,true);
  expanded=ids(v);
  const t=await call('get_todo',{id:v.work_id});
  await call('update_todo',{id:t.id,expected:t,title:'开发数据导出接口',note:'完整数据导出，不止按钮文字'});
});
await session('technical-correction',async({plugin})=>{
  let v=await plugin('resume',expanded);
  assert.equal(v.can_finish,false);
  const update=patch=>plugin('progress',{...at(v),summary:'核对实际请求',alignment:'导出接口超出文案范围',next:'按新目标实施',...patch});
  v=await update({correction:'需要交付可用的数据导出接口'});
  v=await update({gate:{type:'restate',why:'支持导出',users:'业务人员',goal:'开发数据导出接口',
    scope:'导出接口和相关实现',outcome:'导出接口的输入和错误路径通过测试'}});
  v=await update({gate:{type:'confirm',source:'示例用户已同意本次交付导出接口',allow:'implement'}});
  assert.equal(v.plan.goal,'修改按钮文案');
  assert.equal(v.effective.goal,'开发数据导出接口');
  assert.equal(v.route.profile,'development');
  assert.equal(v.collaboration.mode,'auto');
  assert.equal(v.route.next.id,'implement');
  const verify=patch=>plugin('check',{...expanded,head:v.head,action:'核对开发权限',deliverable:1,...patch});
  for(const intent of ['implement','write']){
    assert.equal((await verify({intent})).allowed,false);
    await assert.rejects(update({intent,deliverable:1,changes:['export.mjs'],evidence:['声称已实现']}),/独立派发/);
  }
  await assert.rejects(update({deliverable:1,changes:['export.mjs']}),/独立派发/);
  assert.equal((await verify({intent:'dispatch',role:'implement'})).allowed,true);
  assert.equal((await verify({intent:'dispatch',role:'test'})).allowed,false);
  await assert.rejects(step(plugin,v,'check','沿用旧稿',['保存按钮文字已对照']),/实际派发|真实/);
  v=await update({deliverable:1,evidence:['保存按钮文字已对照']});
  await assert.rejects(done(plugin,v),/尚待完成/);
  const assignment={role:'implement',status:'assigned',actor:'接口开发者',scope:'开发数据导出接口'};
  v=await update({deliverable:1,handoffs:[assignment]});
  assert.equal((await verify({intent:'write'})).allowed,false);
  v=await update({deliverable:1,handoffs:[{...assignment,status:'dispatched',dispatch:'示例派发 1'}]});
  assert.equal((await verify({intent:'write'})).allowed,true);
  console.log('通过 · 轻量任务经纠正转独立开发，原自查、未派发改动和提前测试被阻断');
});

const additions=[];
await session('amend-coverage',async ctx=>{
  const {call}=ctx;
  for(const field of ['note','title'])for(const explicit of [true,false]){
    const v=await open(ctx,'制作写作 Skill',{acceptance:'覆盖写作要求',deliverables:['完整覆盖第7至8节']});
    const original=await call('get_todo',{id:v.work_id});
    await call('update_todo',{id:original.id,expected:original,[field]:'制作写作 Skill，完整覆盖第2至4节'});
    additions.push({field,explicit,work:ids(v)});
  }
});
await session('confirm-expanded-coverage',async({plugin})=>{
  for(const {field,explicit,work} of additions){
    let v=await plugin('resume',work);
    assert.deepEqual(v.scope_guard.changed,[field]);
    const update=patch=>plugin('progress',{...at(v),summary:'增补核对范围',alignment:'原有和新增章节均须保留',next:'逐节核实',...patch});
    v=await update({correction:'原范围保留，添加新范围'});
    const gate={type:'restate',why:'保留新增章节',users:'编写人员',outcome:'逐节完整覆盖新登记范围并核实原文',
      scope:'本轮保留完整覆盖第7至8节，加上待办新登记的全部章节范围'};
    if(explicit)Object.assign(gate,{scope:'严格按待办新登记的全部章节范围检查',deliverables:['完整覆盖第7至8节及待办新增的所有章节']});
    v=await update({gate});
    assert.deepEqual(v.effective.sections,{first:7,last:8});
    v=await update({gate:{type:'confirm',source:'示例用户确认原范围和新增范围一起交付',allow:'implement'}});
    assert.deepEqual(v.effective.sections,{first:2,last:8,numbers:[2,3,4,7,8]});
  }
});
await session('verify-expanded-coverage',async({plugin,call})=>{
  for(const {work} of additions){
    let v=await plugin('resume',work);
    assert.deepEqual(v.coverage.numbers,[2,3,4,7,8]);
    v=await step(plugin,v,'explore','核对新增要求');
    v=await step(plugin,v,'sample','只提交旧范围',['只有第7、8节样稿']);
    const rows=[2,3,4,7,8].map(section=>({section,source:'正文第'+section+'节',
      requirement:'保留原文的输出要求',evidence:'示例第'+section+'节输出与原文对应'}));
    const result=(coverage,evidence)=>plugin('progress',{...at(v),step:'evaluate',summary:'样稿实测',evidence,coverage});
    const partial=['仅第7、8节符合要求','其余章节待补'];
    await assert.rejects(result(rows.slice(-2),partial),/逐项依据/);
    v=await result(undefined,partial);
    assert.equal(v.can_finish,false);
    const publish=await plugin('check',{...work,head:v.head,intent:'publish',deliverable:1,action:'发布旧稿',publication_source:'示例本人授权发布'});
    assert.equal(publish.allowed,false);
    await assert.rejects(done(plugin,v),/逐项依据/);
    assert.equal((await call('get_todo',{id:v.work_id})).done,false);
    v=await result(rows,['五处示例输出逐节对应','范围外章节未纳入本次核对']);
    assert.equal(v.coverage.complete,true);
    assert.equal((await done(plugin,v)).task_status,'done');
  }
  console.log('通过 · 标题与备注新增章节在有无显式清单时均与原范围合并，重连后仍须核对全部五项');
});

await session('narrow-coverage',async ctx=>{
  const {plugin}=ctx;
  let v=await open(ctx,'制作写作 Skill，完整覆盖第 2 至 4 节');
  const publish=()=>plugin('check',{...ids(v),head:v.head,intent:'publish',action:'发布写作模板',deliverable:1,publication_source:'示例本人允许发布'});
  assert.equal((await publish()).allowed,false);
  const update=patch=>plugin('progress',{...at(v),summary:'收窄模板范围',alignment:'以最新范围为准',next:'重新核对',...patch});
  const confirm=()=>update({gate:{type:'confirm',source:'示例用户已确认缩减范围',allow:'implement'}});
  v=await update({correction:'本人要求缩减到仅第三节'});
  v=await update({gate:{type:'restate',why:'专注关键段落',users:'模板作者',scope:'仅第三节',outcome:'输入输出可查'}});
  assert.deepEqual(v.effective.sections,{first:2,last:4});
  v=await confirm();
  assert.deepEqual(v.effective.sections,{first:3,last:3});
  v=await update({correction:'补充说明，保留编号覆盖'});
  v=await update({gate:{type:'restate',scope:'原来选定的范围',outcome:'含正文和说明'}});
  v=await confirm();
  assert.deepEqual(v.effective.sections,{first:3,last:3});
  v=await update({correction:'本人取消章节要求，改用示例推演'});
  v=await update({gate:{type:'restate',scope:'选取一份自拟示例',outcome:'推演样例输入输出',clear_coverage:'本人确认不再按原文逐节检查'}});
  assert.deepEqual(v.effective.sections,{first:3,last:3});
  v=await confirm();
  assert.equal(v.coverage,undefined);
  assert.equal((await publish()).allowed,false);
  v=await step(plugin,v,'explore','比较两类输入');
  v=await step(plugin,v,'sample','模板稿',['自拟样例结果']);
  assert.equal((await publish()).allowed,false);
  v=await step(plugin,v,'evaluate','样例推演',['自拟样例输入输出相符','只验证示例，不涉及原始章节']);
  assert.equal((await publish()).allowed,true);
  console.log('通过 · 缩减、保留、明确清除章节须经确认，样稿未经推演不能发布');
});

await session('diagnose-and-design',async ctx=>{
  const {plugin}=ctx;
  let v=await open(ctx,'排查编辑器保存报错，验证恢复体验',base);
  first=v;
  assert.equal(v.route.target,'cause');
  await assert.rejects(step(plugin,v,'isolate','猜测网络问题',['未定位']),/核对现象/);
  v=await step(plugin,v,'reproduce','断网时保存失败',['断网，编辑后保存出现错误']);
  v=await step(plugin,v,'hypothesize','区分本地覆盖与网络失败');
  v=await step(plugin,v,'isolate','本地仍有草稿',['断网触发，联网成功','本地草稿完整，未覆盖磁盘故障']);
  assert.equal(v.can_finish,true);
  const draft={to:'design',reason:'现有提示没有恢复入口',carry:'断网后草稿仍在，见复现记录'};
  const check=await plugin('check',{...ids(v),head:v.head,intent:'implement',deliverable:1,action:'比较恢复入口',switch_profile:draft});
  assert.equal(check.allowed,true);
  assert.equal(check.proposed_route.profile,'design');
  const previous=v;
  v=await turn(plugin,v,draft);
  assert.equal(v.route.profile,'design');
  assert.deepEqual(v.route.transfers[0].previous,[2,3,4]);
  assert.equal(v.can_finish,false);
  assert.deepEqual(v.current.evidence,[]);
  assert.deepEqual(v.plan,first.plan);
  await assert.rejects(turn(plugin,previous,draft),/已有变化|重新读取|最新/);
  v=await step(plugin,v,'explore','比较自动重试和手动重试');
  v=await step(plugin,v,'sample','甲稿自动重试',['示例 A · 自动重试提示']);
  v=await step(plugin,v,'evaluate','弱网时重复提交',['弱网下连续重试 3 次','用户无法中止']);
  assert.equal(v.can_finish,true);
  v=await step(plugin,v,'sample','乙稿保留手动操作',['示例 B · 重试按钮和本地状态']);
  assert.equal(v.route.next.id,'evaluate');
  assert.equal(v.can_finish,false);
  assert.equal(v.route.completed.length,2);
  v=await step(plugin,v,'evaluate','离线编辑后可手动恢复',['离线显示本地已保存，联网重试一次','尚未验证多窗口同时编辑']);
  shared=ids(v);
  selection={to:'development',reason:'已选手动恢复，进入实现',carry:'采用乙稿，保留本地草稿与重试按钮'};
  await assert.rejects(turn(plugin,v,selection),/用户依据/);
  console.log('通过 · 从诊断转入设计，退回小样后旧推演失效，开发需说明依据');
});

await session('reconnect-and-develop',async({plugin})=>{
  let v=await plugin('resume',shared);
  assert.equal(v.run_id,first.run_id);
  assert.equal(v.route.next,null);
  assert.match(v.route.completed[1].summary,/乙稿/);
  assert.equal(v.can_finish,true);
  v=await turn(plugin,v,{...selection,source:'示例用户已选乙稿并允许实施'});
  assert.equal(v.route.next.id,'implement');
  assert.deepEqual(v.route.transfers[1].previous,[6,9,10]);
  assert.deepEqual(v.plan,first.plan);
  assert.deepEqual(v.effective.allowed_paths,['editor']);
  assert.deepEqual(v.effective.boundaries,first.plan.boundaries);
  assert.deepEqual(v.agreement,first.agreement);
  assert.equal(v.effective.profile,'development');
  const listed=(await plugin('list',{project_id})).find(row=>row.run_id===v.run_id);
  assert.equal(listed.profile,'软件开发');
  assert.equal(listed.route.next,'实现');
  assert.equal(v.can_finish,false);
  assert.equal(v.acceptance_basis.state==='reviewed',false);
  const assigned=['implement','test','accept'].map((role,i)=>({role,status:'assigned',actor:['示例甲','示例乙','示例丙'][i],
    scope:['按乙稿实现','实测中断与恢复','复核原始目标'][i],dispatch:'模拟派发回执 '+role}));
  const evidence=['编辑器 v2，断网编辑后草稿可恢复，重试仅一次','单窗口覆盖，多窗口未测'];
  const report=(h,proof=[])=>plugin('progress',{...at(v),deliverable:1,summary:'核对当前版本',
    alignment:'保留中断前草稿并允许重试',next:'核实交付记录',handoffs:h,evidence:proof});
  const early=await plugin('check',{...shared,head:v.head,action:'派验收',deliverable:1,intent:'dispatch',role:'accept'});
  assert.equal(early.allowed,false);
  await assert.rejects(report(assigned),/阶段/);
  await assert.rejects(step(plugin,v,'implement','口头声明',['声称完成']),/真实|实际派发/);
  v=await report([assigned[0]]);
  const downgrade={to:'quick',reason:'缩短测试',carry:'编辑器代码',source:'沿用计划'};
  await assert.rejects(turn(plugin,v,downgrade),/先结清/);
  v=await report([{role:'implement',actor:'示例甲',status:'done',artifact:'editor v2',evidence:'断网自测保留草稿'}]);
  assert.equal(v.route.next.id,'test');
  await assert.rejects(turn(plugin,v,downgrade),/不能通过切换/);
  await assert.rejects(report([assigned[2]]),/测试/);
  v=await report([assigned[1]]);
  await assert.rejects(report([{role:'test',actor:'示例乙',status:'done',procedure:'启动编辑器',evidence:'测试通过'}]),/实际结果/);
  v=await report([{role:'test',actor:'示例乙',status:'done',procedure:'编辑器 v2 断网后再重连',evidence:evidence[0]}]);
  assert.equal(v.route.next.id,'accept');
  v=await report([assigned[2]],evidence);
  assert.equal(v.can_finish,false);
  v=await plugin('request_review',{...at(v),question:'按原要求核实不丢稿和可恢复'});
  const verdict={...at(v),passed:true,findings:'按当前示例证据验证恢复入口可用，多窗口未测'};
  await assert.rejects(plugin('submit_review',{...verdict,actor:'示例丙',findings:'验收通过'}),/复核状态/);
  await assert.rejects(plugin('submit_review',{...verdict,actor:'示例甲'}),/独立验收/);
  v=await plugin('submit_review',{...verdict,actor:'示例丙'});
  assert.equal(v.route.next,null);
  assert.equal(v.can_finish,true,v.delivery_issues.join('；'));
  assert.equal(v.acceptance_basis.state,'reviewed');
  assert.equal(v.run_id,first.run_id);
  assert.equal(v.effective.goal,first.plan.goal);
  await done(plugin,v);
  const tail=await plugin('resume',{...shared,include_history:true});
  assert.equal(tail.history.filter(e=>e.transfer).length,2);
  assert.equal(tail.current.state,'已交付');
  console.log('通过 · 跨进程接手，同一执行完成分阶段实现、实测和签回，拒绝降级绕行与自签');
});

await session('extended-outcomes',async ctx=>{
  const {plugin}=ctx;
  let v=await open(ctx,'设计新手教程草案');
  v=await step(plugin,v,'explore','比较文字引导与直接试用');
  v=await step(plugin,v,'sample','制作两步试用样稿',['样稿第 1 页，单次拖动']);
  v=await step(plugin,v,'evaluate','触屏能完成首次拖动',['首次试用完成','键盘操作需另行验证']);
  const keep=v.route.completed;
  assert.equal(v.can_finish,true);
  const extension={to:'design',target:'final',reason:'用户要求定稿',carry:'沿用两步拖动样稿'};
  await assert.rejects(turn(plugin,v,extension),/用户依据/);
  v=await turn(plugin,v,{...extension,source:'示例用户请继续定稿'});
  assert.equal(v.route.next.id,'decide');
  assert.equal(v.current.state,'待本人选择');
  assert.equal((await plugin('list',{project_id})).find(r=>r.run_id===v.run_id).state,'待本人选择');
  assert.match(await plugin('view',{project_id}),/待本人选择/);
  assert.deepEqual(v.route.completed,keep);
  await assert.rejects(turn(plugin,v,{to:'quick',reason:'只交样稿',carry:'已推演',source:'示例'}),/尚未完成/);
  assert.equal(v.can_finish,false);
  await assert.rejects(step(plugin,v,'decide','自作决定'),/本人选择/);
  await assert.rejects(step(plugin,v,'finalize','直接定稿',['样稿']),/本人选择/);
  await assert.rejects(turn(plugin,v,{...extension,target:'draft'}),/缩减交付/);
  v=await step(plugin,v,{id:'decide',source:'示例用户选择两步试用，见讨论第 3 条'},'确认两步方案');
  v=await step(plugin,v,'finalize','写入正式教程',['教程第 2 页为首次试用','沿用本人选择，键盘路径留作单独验证']);
  assert.equal(v.can_finish,true);
  assert.match(v.route.completed[3].source,/示例用户/);
  await done(plugin,v);
  v=await open(ctx,'排查离线提示重复出现的原因');
  v=await step(plugin,v,'reproduce','反复切换网络触发两次提示',['原页面第 2 次重连重复提示']);
  v=await step(plugin,v,'hypothesize','检查是否重复订阅事件');
  v=await step(plugin,v,'isolate','重复订阅导致',['禁用第二个订阅后恢复','仅覆盖桌面端']);
  const repair={to:'diagnosis',target:'repair',reason:'继续消除重复提醒',carry:'订阅记录第 2 次',source:'示例用户同意消除重复订阅'};
  v=await turn(plugin,v,repair);
  assert.equal(v.route.next.id,'fix');
  assert.equal(v.route.transfers[0].retained,3);
  v=await step(plugin,v,'fix','取消重复订阅',['修复版 v3 的订阅清单']);
  assert.equal(v.can_finish,false);
  await assert.rejects(done(plugin,v),/回归验证/);
  v=await step(plugin,v,'regression','原路径不再重复',['切换网络三次，每次各一条提示','首次进入也正常，未覆盖移动端']);
  assert.equal(v.can_finish,true);
  await done(plugin,v);
  console.log('通过 · 草案继续定稿与定位继续修复都保留前三步，缺本人依据或缺回归不能交付');
});

await session('research-and-solo',async ctx=>{
  const {plugin}=ctx;
  let v=await open(ctx,'调研两种恢复策略');
  await assert.rejects(step(plugin,v,'sources','仅有口头判断'),/真实材料/);
  v=await step(plugin,v,'sources','对照产品说明与实测记录',['记录表 R1 和 R2']);
  await assert.rejects(step(plugin,v,'conclude','跳过核实',['照搬 R1']),/交叉验证/);
  v=await step(plugin,v,'crosscheck','核对弱网反例',['R2 记录三次重试，和产品说明有冲突']);
  v=await step(plugin,v,'conclude','保留手动入口',['R1 仅适用于网络稳定时','R2 弱网反例说明重复风险']);
  assert.equal(v.can_finish,true);
  v=await plugin('request_review',{...at(v),question:'核对弱网反例'});
  assert.equal(v.can_finish,false);
  await assert.rejects(turn(plugin,v,{to:'design',reason:'草拟方案',carry:'R2'}),/复核/);
  v=await plugin('submit_review',{...at(v),actor:'示例校对',passed:false,findings:'补充实验边界'});
  assert.equal(v.can_finish,false);
  await assert.rejects(done(plugin,v),/复核/);
  v=await step(plugin,v,'conclude','结论限定桌面端',['桌面端记录 R1 与 R2','未覆盖移动端']);
  assert.equal(v.can_finish,false);
  v=await plugin('request_review',{...at(v),question:'核实适用范围'});
  v=await plugin('submit_review',{...at(v),actor:'示例校对',passed:true,findings:'已标注边界'});
  assert.equal(v.can_finish,true);
  await done(plugin,v);
  const goal='开发新的文件检索入口';
  const restriction={collaboration:'solo',solo_basis:{reason:'user_requested',source:'客户端自称用户要求单人执行'}};
  const preview=(await plugin('catalog',{project_id,goal,...restriction})).selection;
  assert.match(preview.solo_blocked,/本人/);
  assert.deepEqual(preview.steps.map(s=>s.id),['implement','test','accept']);
  await assert.rejects(open(ctx,goal,restriction),/本人/);
  await assert.rejects(open(ctx,goal,{...restriction,profile:'quick',routing:{kind:'quick'}}),/本人/);
  await assert.rejects(open(ctx,goal,{...base,require_collaboration:['test','accept']}),/独立实现/);
  for(const denied of [grant('另一个目标'),{...grant(goal),quote:'用户已同意'},{...grant(goal),quote:'这次不允许单人开发'},
      {...grant(goal),quote:'没有权限，暂由主会话执行'},{...grant(goal),quote:'可以单人执行吗？'}])
    await assert.rejects(open(ctx,goal,{collaboration:'solo',solo_basis:denied}),/本人/);
  await assert.rejects(open(ctx,goal,{...base,require_collaboration:['implement']}),/独立测试/);
  await assert.rejects(open(ctx,goal,{...base,require_collaboration:['accept']}),/独立测试/);
  const locked=await open(ctx,goal,{profile:'general',routing:{kind:'quick'}});
  assert.equal(locked.route.profile,'development');
  const transfer={to:'development',...restriction,reason:'由本人实施',carry:'原有样例',source:'模拟客户端自报理由'};
  await assert.rejects(turn(plugin,locked,transfer),/本人/);
  for(const to of ['quick','general','design'])
    await assert.rejects(turn(plugin,locked,{to,reason:'减少流程',carry:'保留旧要求',source:'声称已获准'}),/不能通过切换/);
  await assert.rejects(done(plugin,locked),/尚待完成/);
  console.log('通过 · 默认拒绝客户端自选单人、伪造本人偏好、裁掉角色与切换降级');
});

await session('consent-extent',async ctx=>{
  const {call,plugin}=ctx;
  const goal='调整按钮文案',feature='给编辑器接入自动存档',deliverables=[goal,feature];
  const partial={...grant(goal),reason:'本人许可本次单人完成文案修改',quote:goal+'可以单人执行'};
  const short={...partial,question:goal+'是否由你单人执行？',quote:'可以'};
  const work=await task(call,goal);
  const input={...work,goal,deliverables,actor,why:'两项均需核实',acceptance:'分别证实文案和存档',next:'按授权范围分派'};
  const solo=solo_basis=>({collaboration:'solo',solo_basis});
  for(const basis of [partial,short,{...partial,scope:deliverables.join('和')}]){
    const check=(await plugin('catalog',{...work,goal,deliverables,...solo(basis)})).selection;
    assert.match(check.solo_blocked,/本人/);
    assert.equal(check.collaboration,'auto');
    await assert.rejects(plugin('begin',{...input,...solo(basis)}),/本人/);
  }
  const rest=await task(call,goal+'，再'+feature);
  await assert.rejects(plugin('begin',{...input,...rest,deliverables:undefined,...solo(short)}),/全部工作/);
  let v=await plugin('begin',input);
  const transfer=basis=>({to:'development',reason:'核实本次例外',carry:'交付两项',source:'本人授权记录',...solo(basis)});
  for(const basis of [partial,short]){
    const preview=await plugin('check',{...work,head:v.head,deliverable:1,intent:'implement',action:'切换模式',switch_profile:transfer(basis)});
    assert.equal(preview.allowed,false);
    await assert.rejects(turn(plugin,v,transfer(basis)),/全部工作/);
  }
  assert.equal((await plugin('resume',work)).collaboration.mode,'auto');
  const whole={...grant(goal),question:'关于'+deliverables.join('、')+'这两项，是否允许由你单人执行？',quote:'可以'};
  v=await plugin('progress',{...at(v),deliverable:1,switch_profile:transfer(whole)});
  assert.equal(v.route.solo_basis.covers,'named_items');
  assert.equal(v.route.next.id,'build');
  const newWork=await task(call,goal);
  const authorized=await plugin('begin',{...input,...newWork,...solo({...grant(goal),quote:'本次所有工作均由你单人完成'})});
  assert.equal(authorized.route.solo_basis.covers,'whole_task');
  assert.equal(authorized.can_finish,false);
  assert.equal((await call('get_todo',{id:newWork.work_id})).done,false);
  console.log('通过 · 局部授权不能扩大到清单或标题中额外开发，直接原话与问答均须覆盖全部工作');
});

await session('short-consent',async ctx=>{
  const {plugin}=ctx;
  const goal='开发自动填充入口';
  const reply={...grant(goal),quote:'可以'};
  const question='关于'+goal+'，是否允许本次由你单人执行？';
  const permit=solo_basis=>open(ctx,goal,{collaboration:'solo',solo_basis,deliverables:['输入','保存']});
  await assert.rejects(permit(reply),/本人/);
  await assert.rejects(permit({...reply,question:'另一个入口是否允许本次单人执行？'}),/本人/);
  let v=await permit({...reply,question});
  assert.equal(v.route.solo_basis.quote,'可以');
  const update=patch=>plugin('progress',{...at(v),summary:'扩大范围',alignment:'原例外只覆盖旧版',next:'核对',...patch});
  v=await update({correction:'增加自动检查'});
  assert.equal(v.agreement.stage,'align');
  assert.equal(v.collaboration.mode,'auto');
  assert.deepEqual(v.route.steps.map(s=>s.id),['implement','test','accept']);
  assert.equal(v.route.solo_basis,undefined);
  const gate={type:'restate',why:'减少误填',users:'数据录入员',scope:'编辑器',outcome:'完整核对第 4 至 6 项后保存'};
  await assert.rejects(update({gate}),/全部 deliverables/);
  const deliverables=['输入','自动检查','保存'];
  v=await update({gate:{...gate,deliverables}});
  v=await update({gate:{type:'confirm',source:'示例用户确认新增检查',allow:'implement'}});
  assert.equal(v.effective.goal,goal);
  assert.equal(v.effective.scope,gate.scope);
  assert.deepEqual(v.effective.deliverables,deliverables);
  assert.deepEqual(v.effective.sections,{first:4,last:6});
  await assert.rejects(turn(plugin,v,{to:'development',reason:'继续',carry:'已有入口',source:'原问题',
    collaboration:'solo',solo_basis:{...reply,question}}),/原单人授权已失效/);
  console.log('通过 · 原问题及回复可核对短答，实质纠正撤回单人例外并重核多个交付项');
});

await session('permitted-solo',async ctx=>{
  const {plugin}=ctx;
  await assert.rejects(open(ctx,'实现一个新入口',{collaboration:'solo'}),/solo_basis/);
  await assert.rejects(open(ctx,'开发本机入口',{collaboration:'solo',solo_basis:{reason:'easy',source:'省时间'}}),/单人依据/);
  let v=await open(ctx,'实现一个新入口',{collaboration:'solo',solo_basis:grant('实现一个新入口')});
  assert.equal(v.route.next.id,'build');
  await assert.rejects(step(plugin,v,verify,'提前自测',['编辑页可打开']),/交回实现/);
  v=await step(plugin,v,build,'提交编辑器入口',['编辑器目录内的示例文件']);
  assert.equal(v.route.next.id,'check');
  await assert.rejects(step(plugin,v,{...verify,version:'fixture-02'},'换版本',['检查了其他版本']),/同一版本/);
  await assert.rejects(step(plugin,v,verify,'重复实现依据',['编辑器目录内的示例文件']),/实测结果/);
  v=await step(plugin,v,verify,'本机自测',['编辑页可打开']);
  assert.equal(v.can_finish,false);
  v=await step(plugin,v,verify,'说明覆盖范围',['桌面版编辑页可打开','仅自测，缺少独立验收']);
  assert.equal(v.acceptance_basis.state,'self_check');
  assert.equal(v.can_finish,true);
  await done(plugin,v);
  console.log('通过 · 研究须核对反例，已发起的复核不能跳过，单人开发只能认定自查');
});

await session('multiple-deliverables',async ctx=>{
  const {plugin}=ctx;
  let v=await open(ctx,'开发两个导入入口',{collaboration:'solo',solo_basis:grant('开发两个导入入口'),deliverables:['从菜单导入','从工具栏导入']});
  const make=()=>plugin('progress',{...at(v),deliverable:1,step:build,summary:'两个入口',evidence:['导入窗口菜单和工具栏']});
  const report=(n,summary)=>plugin('progress',{...at(v),step:verify,deliverable:n,summary,evidence:[summary,'离线自查，未独立验收']});
  v=await make();
  v=await report(1,'菜单导入了三行数据');
  assert.deepEqual(v.route.missing_deliverables,[2]);
  assert.equal(v.can_finish,false);
  await assert.rejects(done(plugin,v),/第 2 项/);
  v=await report(2,'工具栏能导入同一份文件');
  assert.deepEqual(v.route.missing_deliverables,[]);
  assert.equal(v.can_finish,true);
  v=await make();
  v=await report(2,'工具栏能导入同一份文件');
  assert.equal(v.can_finish,false,'新实现不能沿用旧版本的第一项自查');
  v=await report(1,'菜单重新导入了三行数据');
  await done(plugin,v);
  console.log('通过 · 只验证一项不能代替整项交付');
});

await session('capability-before-work',async ctx=>{
  const {plugin}=ctx;
  const goal='开发资料检索入口';
  const preview=(await plugin('catalog',{project_id,goal,collaboration:'solo',solo_basis:grant(goal)})).selection;
  assert.deepEqual(preview.steps.map(s=>s.id),['build','check']);
  const first=await open(ctx,goal,{collaboration:'auto'});
  const solo={to:'development',collaboration:'solo',reason:'当前环境不支持真实分派',
    carry:'原授权和检索要求',source:'示例用户允许在本机自行验证'};
  await assert.rejects(turn(plugin,first,solo),/solo_basis/);
  solo.solo_basis=grant(goal);
  let v=await turn(plugin,first,solo);
  assert.equal(v.run_id,first.run_id);
  assert.equal(v.route.collaboration,'solo');
  assert.deepEqual(v.route.steps,preview.steps);
  v=await step(plugin,v,build,'交回检索入口',['本地资料页的搜索框']);
  v=await step(plugin,v,verify,'核对检索结果',['命中三条本地记录','只在本机自查']);
  await done(plugin,v);
  const locked=await open(ctx,'开发多人协作入口',{...base,collaboration:'auto',require_collaboration:true});
  await assert.rejects(turn(plugin,locked,solo),/分工/);
  const normal=await open(ctx,'开发新的按钮',{collaboration:'auto'});
  const self=await plugin('progress',{...at(normal),summary:'只有自己的检查',deliverable:1,
    alignment:'检查可点击',next:'需要独立实测',evidence:['按钮存在','仅检查显示']});
  await assert.rejects(plugin('request_review',{...at(self),question:'跳过分工直接通过吗'}),/先交回/);
  await assert.rejects(turn(plugin,self,solo),/当前已在该流程|不能通过切换/);
  console.log('通过 · 开工前核对分派能力，明确要求或已经进入实施后不可改成自查绕行');
},{collaboration:'solo'});

let changedTask,oldHead;
await session('goal-change',async ctx=>{
  const {call,plugin}=ctx;
  let v=await open(ctx,'制作写作 Skill 与内容模板，交付可审阅样例',
    {task_type:'development',routing:{kind:'development'}});
  assert.equal(v.plan.task_type,'design');
  v=await step(plugin,v,'explore','比较全文与精简样例');
  v=await step(plugin,v,'sample','示例稿',['只挑了三节制作']);
  v=await step(plugin,v,'evaluate','旧样例实测',['读者可查看三节','未覆盖全文']);
  assert.equal(v.can_finish,true);
  changedTask=ids(v);
  oldHead=v.head;
  const t=await call('get_todo',{id:v.work_id});
  await call('update_todo',{id:t.id,expected:t,title:'完整制作写作 Skill',note:'按第 1–17 节逐项覆盖，不能只选三节'});
});

await session('resume-pending-correction',async({plugin,call})=>{
  let v=await plugin('resume',changedTask);
  assert.notEqual(v.head,oldHead);
  assert.deepEqual(v.scope_guard.changed,['title','note']);
  assert.equal(v.can_finish,false);
  assert.equal((await plugin('list',{project_id})).find(t=>t.work_id===v.work_id).state,'待核对目标');
  for(const intent of ['implement','write','dispatch','publish','deliver']){
    const check=await plugin('check',{...changedTask,head:v.head,intent,action:'按旧稿交付',deliverable:1});
    assert.equal(check.allowed,false);
    assert.match(check.reasons.join(' '),/待办/);
  }
  const update=(props)=>plugin('progress',{...at(v),summary:'补齐遗漏章节',alignment:'原先只核对样例',next:'重新核对覆盖范围',...props});
  const correction='用户改为全文核对，要求覆盖第1至17节';
  await assert.rejects(done(plugin,v),/待办/);
  await assert.rejects(update({correction,correction_scope:'detail'}),/待办/);
  await assert.rejects(update({correction,changes:['sample.md']}),/单独/);
  await assert.rejects(step(plugin,v,'evaluate','直接交付',['沿用旧稿']),/待办/);
  await assert.rejects(turn(plugin,v,{to:'quick',reason:'减少校验',carry:'旧稿',source:'示例'}));
  assert.equal((await call('get_todo',{id:v.work_id})).done,false);
  v=await update({correction});
  assert.equal(v.agreement.stage,'align');
  assert.equal(v.route.completed.length,0);
  assert.equal(v.can_finish,false);
  await assert.rejects(update({deliverable:1,changes:['sample.md']}),/授权|对齐/);
  const scope='制作第 1 至 17 节的完整写作模板',outcome='每节内容和证据可查';
  const goal='让所有模板条目和原文逐一对应';
  v=await update({gate:{type:'restate',goal,scope,outcome,why:'避免选择性引用',users:'模板作者'}});
  await assert.rejects(done(plugin,v),/确认|授权/);
  v=await update({gate:{type:'confirm',source:'示例用户明确确认按 17 节完整制作',allow:'implement'}});
  assert.equal(v.effective.goal,goal);
  assert.equal(v.effective.scope,scope);
  assert.equal(v.effective.acceptance,outcome);
  assert.deepEqual(v.effective.deliverables,[outcome]);
  assert.notEqual(v.plan.goal,v.effective.goal);
  v=await step(plugin,v,'explore','建立逐节对照方案');
  v=await step(plugin,v,'sample','全文版',['完整模板第二版']);
  const result={step:'evaluate',deliverable:1,evidence:['对照第二版模板和输入','仅限示例资料']};
  v=await update(result);
  assert.equal(v.can_finish,false);
  await assert.rejects(done(plugin,v),/逐项依据/);
  const coverage=Array.from({length:17},(_,i)=>({section:i+1,source:'原文段落 '+(i+1),
    requirement:'保留第 '+(i+1)+' 节的必填项',evidence:'模板第 '+(i+1)+' 节已逐项对照'}));
  await assert.rejects(update({...result,coverage:coverage.slice(0,3)}),/逐项依据/);
  await assert.rejects(update({...result,coverage:Array(17).fill('检查通过')}),/重复|逐项/);
  await assert.rejects(update({...result,coverage:coverage.map(c=>c.evidence)}),/逐项/);
  await assert.rejects(update({...result,coverage:coverage.map(c=>({...c,source:'统一来源'}))}),/重复/);
  v=await update({...result,coverage:[{...coverage[0],gap:'缺少原文说明'},...coverage.slice(1)]});
  assert.equal(v.can_finish,false);
  const publish=await plugin('check',{...changedTask,head:v.head,intent:'publish',action:'发布样例',deliverable:1,publication_source:'本人允许发布'});
  assert.equal(publish.allowed,false);
  v=await plugin('request_review',{...at(v),question:'核对每节原始要求'});
  const response={...at(v),actor:'示例验收人',findings:'第一节尚未对照'};
  await assert.rejects(plugin('submit_review',{...response,passed:true}),/缺口/);
  v=await plugin('submit_review',{...response,passed:false});
  v=await update({...result,coverage});
  v=await plugin('request_review',{...at(v),question:'重新核对每节原始要求'});
  v=await plugin('submit_review',{...at(v),actor:'示例验收人',passed:true,findings:'第一节补齐，逐节来源及结果已核对'});
  assert.equal(v.can_finish,true);
  assert.equal(v.coverage.entries.length,17);
  assert.equal((await done(plugin,v)).task_status,'done');
  console.log('通过 · 更改待办后跨会话重读、跳过纠正、复用旧验收与选择性覆盖均被阻断');
});
