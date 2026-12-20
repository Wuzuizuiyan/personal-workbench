import test from 'node:test';
import assert from 'node:assert/strict';
import {diagnoseWorkflow} from '../stdio.mjs';

const keys=['list_plugin_extensions','plugin_query','plugin_action'];
const work={project_id:'project',work_id:'task'};
const newPort=(overrides={})=>({
  toolNames:keys,
  async call(name,p) {
    if(name==='list_plugin_extensions')return {result:{items:[{plugin_id:'workflow',version:'2.2.0'}]}};
    if(name==='get_todo')return {project_id:'project'};
    assert.equal(name,'plugin_query','must never issue an action');
    assert.equal(p.plugin_id,'workflow');
    if(p.action==='catalog')return {result:{preference:{default_profile:'general'},collaboration:'auto'}};
    assert.equal(p.action,'resume');
    return {result:{...work,run_id:'original',plan:{version:'2.1.0'},current:{state:'进行中'},
      collaboration:{handoffs:[{actor:'private name',status:'assigned',role:'test'}]}}};
  },
  ...overrides
});
test('reconnect reads the original version, never treats a reported client or handoff as verified',async()=>{
  const v=await diagnoseWorkflow(newPort(),{...work,client_tools:['get_day']});
  assert.deepEqual(v.client_missing,keys);
  assert.equal(v.version,'2.2.0');
  assert.equal(v.run_version,'2.1.0');
  assert.equal(v.execution,'resumed');
  assert.deepEqual(v.handoffs,[{status:'assigned',role:'test',verification:'unverified'}]);
  assert.equal((await diagnoseWorkflow(newPort(),{project_id:'project'})).execution,'not_checked');
});
test('old server, disabled plugin, changed files and indeterminate status remain distinguishable',async()=>{
  const old=await diagnoseWorkflow(newPort({toolNames:[]}),work);
  assert.equal(old.extension,'unsupported');
  for(const state of ['disabled','changed','unavailable']){
    const p=newPort({
      async call(name){assert.equal(name,'list_plugin_extensions');return {result:{items:[]}};},
      async inspectWorkflow(){if(state==='unavailable')throw Error();return {enabled:false,changed:state==='changed'};}
    });
    const v=await diagnoseWorkflow(p,work);
    assert.equal(v.extension,state);
    assert.equal(v.execution,'unverified');
  }
});
test('successful read is independent of permission stage and pause state',async()=>{
  const v=await diagnoseWorkflow(newPort({async call(name,p){
    const response=await newPort().call(name,p);
    if(p?.action==='resume')Object.assign(response.result,{
      agreement:{stage:'implement'},current:{state:'已暂停',next:'等待资料'},ready:false
    });
    return response;
  }}),work);
  assert.equal(v.stage,'implement');
  assert.equal(v.state,'已暂停');
  assert.equal(v.next,'等待资料');
  assert.equal(v.ready,false);
  assert.match(v.hints.join(' '),/不会自动恢复/);
});
test('no implicit begin for failed resume, missing action or wrong project',async()=>{
  for(const state of ['unverified','not_started','mismatch']){
    const p=newPort({async call(name,params){
      if(name==='get_todo'&&state==='mismatch')return {project_id:'other'};
      if(params?.action==='resume')throw Error(state==='not_started'?'当前任务还没有工作流记录':'通道不可用');
      return newPort().call(name,params);
    }});
    assert.equal((await diagnoseWorkflow(p,work)).execution,state);
  }
  await assert.rejects(diagnoseWorkflow(newPort(),{...work,client_tools:'untrusted'}),/client_tools/);
});
