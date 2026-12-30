import assert from 'node:assert/strict';
import test from 'node:test';
import {readFileSync} from 'node:fs';
import {createWorkflow} from '../workflow.mjs';
import {configure} from '../options.mjs';

const assets={'flows.json':readFileSync(new URL('../flows.json',import.meta.url),'utf8')};
const project_id='p',actor='协调',goal='修改按钮文案',authorization='只查阅资料';
const start={project_id,actor,goal,authorization};
const defaults={id:'edit',revision:1,title:'审校'};

// Keep all versions and origins so a read of the wrong revision is observable.
async function fixture(){
  const store=new Map(),runs=new Map();
  const port={provider:'plugin/workflow',read:async()=>'',settings:{methods:{}},
    supports:name=>['read_run','store_get','store_list'].includes(name),
    async call(name,p){
      switch(name){
        case 'list_projects':return {items:[{id:project_id,name:'演练'}]};
        case 'get_todo':return {id:p.id,project_id,title:goal,status:'doing',done:false,note:''};
        case 'list_todos':case 'list_backlog':case 'list_decisions':case 'store_list':return {items:[]};
        case 'describe_object':return {availability:'available',item:{version:'1'}};
        case 'register_object':return {};
        case 'store_get':return structuredClone(store.get(p.collection+p.key)?.at(p.revision?p.revision-1:-1));
        case 'store_commit':return {items:p.records.map(v=>{
          const k=v.collection+v.key,history=store.get(k)||[];
          assert.equal(v.expected_revision,history.length);
          history.push(structuredClone({...v,revision:history.length+1,schema_version:1}));
          store.set(k,history);
          return history.at(-1);
        })};
        case 'list_runs':return {items:[...runs.values()].map(r=>r.current).filter(r=>r.todo_id===p.todo_id)};
        case 'read_run':return structuredClone(runs.get(p.run_id));
        case 'start_run':{
          const run_id='r'+runs.size,current={run_id,project_id,todo_id:p.todo_id,
            revision:1,provider:port.provider,state:p.event.state};
          runs.set(run_id,structuredClone({current,origin:p.origin,history:[p.event],latest:p.event}));
          return current;
        }
        case 'append_run':{
          const run=runs.get(p.run_id);
          assert.equal(p.expected_revision,run.current.revision);
          run.history.push(run.latest=structuredClone(p.event));
          run.current.revision++;
          return run.current;
        }
        default:assert.fail(name);
      }
    }};
  const api=createWorkflow(port,JSON.parse(assets['flows.json']));
  const save=(method_id,more={})=>api.save_method({method_id,title:method_id,source:'原稿',summary:'核对',content:'正文',...more});
  const begin=(work_id,more={})=>api.begin({...start,work_id,why:'复核',acceptance:'回读',next:'交回',...more});
  const launch=(key,more={})=>api.launch({...start,key,...more});
  await save('edit');
  return {port,api,runs,save,begin,launch};
}

test('个人和项目设置只选方法，清空恢复上一级，旧版配置也跟随最新版',async()=>{
  const {port,save,begin,launch,api}=await fixture();
  const set=async(scope,method_id)=>{
    const {save,panel}=await configure(port,assets,{id:'method:'+scope,values:{method_id}});
    port.settings=save;
    assert.doesNotMatch(JSON.stringify(panel),/采用的版本号|vundefined/);
  };
  await set('personal','edit');
  assert.deepEqual(port.settings.methods.personal,{id:'edit',title:'edit'});
  await save('local',{project_id});
  await assert.rejects(set('personal','local'),/只能用于该项目/);
  await set('p','local');
  assert.equal((await begin('a')).plan.method.object.id,'local');
  assert.equal((await launch('a')).method.id,'local');
  await set('p','');
  port.settings.methods.personal=defaults;
  await save('edit',{expected_revision:1,content:'第二版'});
  assert.equal((await begin('b')).plan.method.version,'2');
  assert.equal((await launch('b')).method.revision,2);
  assert.equal((await api.catalog({project_id,goal})).method.revision,undefined);
  assert.equal((await begin('c',{method:null})).plan.method,undefined);
});

test('单次指定优先，默认和仅传编号跟随最新版，只有单次可锁版本',async()=>{
  const {port,save,begin,launch}=await fixture();
  await save('other');
  port.settings.methods={personal:{id:'other'},p:defaults};
  await save('edit',{expected_revision:1,title:'新标题'});
  for(const [i,choice,id,v] of [
    [1,{},'edit',2],[2,{method_id:'edit'},'edit',2],[3,{method:defaults},'edit',1],
    [4,{method_id:'edit',revision:'1'},'edit',1],[5,{method:{id:'other'}},'other',1]
  ]){
    const m=(await begin('t'+i,choice)).plan.method;
    assert.deepEqual([m.object.id,m.version],[id,String(v)]);
    const l=await launch('k'+i,choice);
    assert.deepEqual([l.method.id,l.method.revision],[id,v]);
  }
  await assert.rejects(begin('invalid',{method_id:'edit',revision:0}),/版本/);
  await assert.rejects(launch('invalid',{revision:1}),/编号/);
});

test('停用阻止新任务和显式选旧版，原执行、关联发起与接续仍固定开工版',async()=>{
  const {port,runs,api,save,begin,launch}=await fixture();
  port.settings.methods.p=defaults;
  const work_id='a',v=await begin(work_id),a=await launch('a');
  const run_id=a.items[0].run_id;
  assert.equal(runs.get(run_id).origin.method.version,'1');
  assert.equal(runs.get(v.run_id).origin.method.version,'1');
  await save('edit',{expected_revision:1,title:'第二版'});
  assert.equal((await launch('b',{work_id})).method.revision,1);
  assert.equal((await launch('c',{work_id,method_id:'edit'})).method.revision,2);
  await save('edit',{expected_revision:2,archived:true});
  await assert.rejects(begin('new'),/已停用/);
  await assert.rejects(launch('new'),/已停用/);
  await assert.rejects(launch('new',{method:defaults}),/已停用/);
  assert.equal((await api.resume({project_id,work_id})).plan.method.version,'1');
  assert.equal((await launch('d',{work_id})).method.revision,1);
  assert.equal((await api.instance({run_id})).method.revision,1);
  const next=await api.advance({run_id,actor,operation:'claim',step:'apply',expected_revision:1});
  assert.equal(next.method.revision,1);
});

test('新增可用依赖、权限声明和代码仍未获本次授权，组合和批量发起均提示',async()=>{
  const {port,save,begin,launch,api}=await fixture();
  port.settings.methods.p=defaults;
  await save('edit',{expected_revision:1,materials:[{name:'demo.js',content:'throw 1'}],
    dependencies:[{name:'查询',permission:'读资料',executor:'本人',object:{source:'plugin/example',kind:'action',id:'get'}},
      {name:'写入',permission:'写资料'}]});
  const plan=(await begin('a')).plan;
  const batch=await api.launch({...start,items:[{key:'1'},{key:'2'}]});
  await save('parent',{steps:[{id:'check',title:'复核',acceptance:'回读',executor:'method',method:{id:'edit',revision:2}}]});
  const sub=await launch('sub',{method_id:'parent'});
  for(const result of [plan,batch,sub,await api.instance({run_id:sub.items[0].run_id})]){
    const [check]=result.method_checks;
    assert.deepEqual(check.unverified,['查询','写入']);
    assert.deepEqual(check.requirements.map(r=>r.authorized_for_task),[false,false]);
    assert.deepEqual(check.code,['demo.js']);
    assert.match(result.message||check.warning,/未核验，执行前须本人批准/);
    assert.match(check.notice,/不会运行/);
  }
});
