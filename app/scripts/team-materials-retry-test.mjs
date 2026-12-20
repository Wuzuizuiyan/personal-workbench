// The provider rejects two uploads from different projects. The loopback
// relay then drops only the response to a committed handoff.
import assert from 'node:assert/strict';
import {writeFileSync} from 'node:fs';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {startTeam} from './team-fixture.mjs';
import {relay} from './team-desktop-fixture.mjs';
import {teamPage,browserForTeam} from './team-page-fixture.mjs';
import {personalFixture,enablePersonal} from './team-personal-fixture.mjs';

const t=await startTeam();
let browser,routed,m;
try {
  routed=await relay(t);
  const wire=routed.wire;
  const alice=await t.login('alice');
  const create=title=>t.change(alice,{op:'project_create',title,goal:'交接给另一位成员',stage:'首屏试用',exit_criteria:'能核对试用清单'});
  const {project_id:first}=await create('一号项目');
  const files={};
  browser=await browserForTeam();
  m=await teamPage(browser,routed,'bob',{...personalFixture(),files});
  const {go}=await enablePersonal(m);
  await m.login();
  const {project_id:second}=await create('二号项目');
  await m.reload();
  const project=m.el('#team-project');
  const open=async(kind,title,body='')=>{
    await m.click('materials');
    await m.click('new-material');
    await m.fill({kind,title,body});
  };
  const retry=id=>m.act('retry',id);
  const latest=()=>wire.writes.at(-1).body;
  const home=async()=>await t.snapshot(alice);
  const queue=async(project_id,filename,title)=>{
    const bytes=Buffer.from(title+' '+randomUUID());
    writeFileSync(join(t.sandbox,filename),bytes,{flag:'wx'});
    files.pick_attachment=filename;
    await open('attachment',title);
    await m.click('pick-attachment');
    await m.el('[data-tm-file]').filter({hasText:filename}).waitFor();
    t.offline(true);
    await m.submit();
    await m.el('.team-intro').waitFor();
    t.offline(false);
    await m.click('reload');
    const upload=latest();
    assert.equal(upload.project_id,project_id);
    assert.equal(wire.writes.at(-1).status,503);
    assert.equal(upload.filename,filename);
    assert.ok(Buffer.from(upload.content_base64,'base64').equals(bytes));
    await retry(upload.request_id).waitFor();
    assert.equal((await home()).materials.length,0);
    return upload;
  };
  assert.equal(await project.inputValue(),first);
  const upload=await queue(first,'清单.txt','原始清单');
  await project.selectOption(second);
  assert.equal(await retry(upload.request_id).count(),1,'切换项目丢失未送达的附件');
  await project.selectOption(first);
  assert.equal(await retry(upload.request_id).count(),1,'返回原项目需能用原编号核对');
  await project.selectOption(second);
  const other=await queue(second,'注意事项.txt','说明材料');
  for(const title of ['一号项目','二号项目','原始清单','说明材料'])
    assert.ok((await m.el('#team-desk').innerText()).includes(title));
  console.log('通过 · 论坛暂不可用时真实上传未送达，重连和切换项目保留核对入口');

  await open('handoff','二号项目交接','已留下本次说明，请仅在二号项目接手。');
  wire.drop=true;
  await m.submit();
  const handoff=latest();
  assert.equal(handoff.project_id,second);
  assert.equal(wire.dropped,1);
  assert.equal(wire.writes.at(-1).status,200);
  await retry(handoff.request_id).waitFor();
  assert.equal(await m.act('retry').count(),3);
  const stored=(await home()).materials;
  assert.equal(stored.length,1);
  assert.equal(stored[0].project_id,second);
  assert.equal(stored[0].title,handoff.title);
  for(const expected of [upload,handoff,other]){
    await retry(expected.request_id).click();
    await retry(expected.request_id).waitFor({state:'detached'});
    await m.el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
    assert.deepEqual(latest(),expected,'重试必须保持原编号、项目和完整内容');
    assert.equal(await project.inputValue(),expected.project_id);
    assert.equal(wire.writes.filter(e=>e.body.request_id===expected.request_id).length,2);
  }
  assert.equal(await m.act('retry').count(),0);
  const final=(await home()).materials;
  assert.equal(final.length,3);
  for(const expected of [upload,other]){
    const attachment=final.find(r=>r.project_id===expected.project_id&&r.kind==='attachment');
    assert.equal(attachment.title,expected.title);
    const result=await t.request('/v1/material',{session:alice,body:{material_id:attachment.id,version:1}});
    assert.equal(result.status,200);
    assert.equal(result.body.content_base64,expected.content_base64);
  }
  assert.equal(final.find(r=>r.kind==='handoff').id,stored[0].id);
  assert.equal((await m.state()).materials.length,3);
  console.log('通过 · 三次操作按原编号分别重试，两个附件各归原项目，已写入但回执丢失的交接未重复');

  await open('handoff','已决定放弃','不再发送。');
  t.offline(true);
  await m.submit();
  await m.el('.team-intro').waitFor();
  t.offline(false);
  await m.click('reload');
  const discarded=latest().request_id;
  await m.click('dismiss',discarded);
  await retry(discarded).waitFor({state:'detached'});
  await m.reload();
  assert.equal(await m.act('retry').count(),0);
  assert.equal((await home()).materials.length,3);
  assert.equal(wire.writes.filter(e=>e.body.request_id===discarded).length,1);
  console.log('通过 · 本人明确放弃的未送达内容不会再次提交');

  // Suspend a real change during forum validation, after the UI has sent
  // it but before the service can acknowledge it. Leave and return through
  // the actual router, keeping the same desktop login throughout.
  const leaveWhileSending=async action=>{
    const hold=t.forum.pauseStatus(m.client.grant);
    let move;
    try{
      await action();
      await hold.reached;
      move=go('pano');
      await m.el('.nav[data-view=pano].on').first().waitFor();
    }finally{hold.release();}
    await move;
    await m.el('#team-desk[aria-busy=true]').waitFor({state:'detached'});
    await go('team');
    await m.el('#team-project').waitFor();
  };
  await open('handoff','切页时提交','等回执时查看个人待办。');
  wire.drop=true;
  await leaveWhileSending(()=>m.el('.team-dialog [type=submit]').click());
  const late=latest();
  assert.equal(late.title,'切页时提交');
  assert.equal(wire.dropped,2);
  await retry(late.request_id).waitFor();
  assert.equal((await home()).materials.filter(v=>v.title===late.title).length,1);
  await leaveWhileSending(()=>retry(late.request_id).click());
  assert.equal(await retry(late.request_id).count(),0);
  assert.deepEqual(latest(),late);
  assert.equal(wire.writes.filter(e=>e.body.request_id===late.request_id).length,2);
  assert.equal((await home()).materials.filter(v=>v.title===late.title).length,1);
  assert.deepEqual(m.errors,[]);
  console.log('通过 · 在途切换到个人页，未收回执的交接仍可核对，重试成功后不再提示且没有重复内容');
}finally{
  t.offline(false);
  try{await m?.close();await browser?.close();}
  finally{try{await routed?.closeRelay();}finally{await t.close();}}
}
