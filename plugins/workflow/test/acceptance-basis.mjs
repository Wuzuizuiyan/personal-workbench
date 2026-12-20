// Read-only compatibility checks. No desktop, account or persistent data.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
import {packet} from '../context.mjs';
import {assessment} from '../assessment.mjs';
import {digest} from '../record.mjs';
import {render} from '../view.mjs';
import {active} from '../options.mjs';

const read=file=>readFileSync(new URL('../'+file,import.meta.url),'utf8');
const flows=active({'flows.json':read('flows.json')});
const todo={id:'T',project_id:'P',status:'doing',title:'接手'};
const old={goal:'换设备完成工作',acceptance:'能接手并交回',collaboration:'auto',version:'2.1.0',
  deliverables:['读资料','交回结果'],checks:['原问题甲','原问题乙'],boundaries:[],review_rule:'按需'};
const begin={kind:'begin',actor:'协调者'};
const assignment={actor:'验收甲',role:'accept',scope:'核对完整目标',status:'assigned'};
const progress={kind:'progress',actor:'协调者',evidence:['实测仅能读资料'],handoffs:[assignment]};
const basis=await digest([]);
const request={kind:'request',actor:'协调者',question:'完整目标是否有缺口？',basis};
const pass={kind:'pass',actor:assignment.actor,findings:'<署名意见>',basis};
const record={plan:old,events:[begin,progress,request,pass]};
const readView=(events,plan=old)=>packet(todo,{plan,events},[]);

test('旧执行的署名复核与派发依据分开，原问题与缺口保留',async()=>{
  const before=structuredClone(record);
  const v=await readView(record.events);
  const a=assessment(record,v), b=a.acceptance_basis;
  assert.deepEqual(record,before);
  assert.equal(a.version,old.version);
  assert.deepEqual(a.deliverables,old.deliverables);
  assert.deepEqual(a.checks,old.checks);
  assert.deepEqual(a.missing,[old.checks[1]]);
  assert.deepEqual(b.unanswered,[2]);
  assert.equal(b.state,'reviewed');
  assert.equal(b.evidence_by,'协调者');
  assert.equal(b.reviewers.length,1);
  assert.deepEqual(b.reviewers[0],{actor:'验收甲',channel:'submit_review',recorded_by:'验收甲',
    revision:4,status:'done',verification:'unverified',dispatch_missing:true,recheck:false});
  const html=render(read('index.html'),flows,[{...todo,version:old.version,state:'已复核',
    detail:{...old,...v,evidence:v.current.evidence}}]);
  for(const expected of ['署名提交复核意见','未登记派发依据','原问题乙','交回结果','&lt;署名意见&gt;'])assert.ok(html.includes(expected),expected);
  assert.ok(!html.includes('<署名意见>'));
});

test('协调者汇总与独立提交分开，退回、变更及局部自查不冒充完成',async()=>{
  const handoff={...assignment,dispatch:'独立会话',status:'done',evidence:'见乙的回传'};
  const sent={...progress,handoffs:[{...assignment,dispatch:handoff.dispatch}]};
  const report={...progress,handoffs:[handoff]};
  const view=await readView([begin,sent,report]);
  assert.equal(view.acceptance_basis.state,'reported');
  assert.equal(view.acceptance_basis.reviewers[0].channel,'progress');
  assert.equal(view.acceptance_basis.reviewers[0].recorded_by,'协调者');
  assert.equal(view.acceptance_basis.reviewers[0].verification,'reported');
  const state=async events=>(await readView(events)).acceptance_basis.state;
  assert.equal(await state([begin]),'unknown');
  assert.equal(await state([begin,{...progress,handoffs:[]}]),'self_check');
  assert.equal(await state([begin,progress]),'pending');
  assert.equal(await state([begin,sent,request,{...pass,kind:'return'}]),'returned');
  assert.equal(await state([...record.events,{kind:'progress',actor:'协调者',correction:'修改交付条件'}]),'recheck');
  assert.equal(await state([begin,request,pass]),'reviewed');
});

test('新版默认问题强调完整目标与证据，原有自定义规则由本人选择',()=>{
  const development=flows.profiles.find(p=>p.id==='development');
  assert.match(development.checks.join(' '),/完整目标/);
  assert.match(development.checks.join(' '),/自查/);
  assert.match(flows.common.join(' '),/能证明用户想要的什么/);
  const custom=structuredClone(flows.profiles);
  custom.find(p=>p.id==='development').checks=['自定义验收'];
  const customized=active({'flows.json':read('flows.json')},{profiles:custom});
  assert.deepEqual(customized.profiles,custom);
});
