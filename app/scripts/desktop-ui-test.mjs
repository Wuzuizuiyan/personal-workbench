/* 原生桌面回归，按进程句柄限定到本次隔离启动的 Tauri 窗口。
   Windows: node scripts/desktop-ui-test.mjs [exe]。WB_SCREEN_DIR 可选。 */
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync, existsSync, readFileSync } from 'node:fs';
import { resolve, join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isolatedWorkspace, assertBinarySupportsIsolation, startupIsolationChecks } from './isolation.mjs';
import { seedDesktop, withMcp } from './desktop-fixture.mjs';

const exe = process.argv[2] ? resolve(process.argv[2]) :
  fileURLToPath(new URL('../src-tauri/target/debug/workbench.exe',import.meta.url));
const script=fileURLToPath(new URL('./desktop-window-test.ps1',import.meta.url));
const ws=isolatedWorkspace('wb-view-');
const dir=process.env.WB_SCREEN_DIR || join(ws.root,'shots');
mkdirSync(dir,{recursive:true});
const probe=assertBinarySupportsIsolation(exe,ws);

async function run(call) {
  for (const check of startupIsolationChecks(ws,probe)) assert.ok(check.cond,check.name);
  const ids=await seedDesktop(call);
  const profile=join(ws.root,'webview');
  const log=join(ws.root,'view.log');
  const env={...ws.env,WEBVIEW2_USER_DATA_FOLDER:profile,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--force-renderer-accessibility --enable-logging --log-file="'+log+'"'};
  // 使用同一套隔离根模拟系统登录，后续手动打开必须唤回该 PID。
  const child=spawn(exe,['--login','--tray'],{cwd:dirname(exe),env,windowsHide:true,stdio:['ignore','ignore','inherit']});
  await new Promise((resolve,reject)=>child.once('error',reject).once('spawn',resolve));
  function verify(stage) {
    const test=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-File',script,
      '-WindowId',String(child.pid),'-Executable',exe,'-Root',ws.root,'-Today',ids.today,'-OutputDir',dir,'-Stage',stage],
      {env:process.env,encoding:'utf8',timeout:150000,windowsHide:true});
    console.log(test.stdout);
    if (test.error) throw test.error;
    if (test.status!==0) throw new Error(test.stderr);
  }
  try {
    writeFileSync(join(ws.root,'test-'+child.pid+'.marker'),'isolated');
    const reopen = (...args) => {
      const result=spawnSync(exe,args,{cwd:dirname(exe),env,windowsHide:true,timeout:12000});
      if (result.error) throw result.error;
      assert.equal(result.status,0);
    };
    assert.equal((await call('get_setting',{key:'ui.launch'})).value,'unavailable');
    verify('hidden');
    reopen();
    verify('minimize');
    reopen();
    verify('restored');
    verify('close');
    reopen('--login','--tray');
    verify('hidden');
    reopen();
    verify('restored');
    assert.equal((await call('get_setting',{key:'ui.minimize_to_tray'})).value,'0');
    console.log('登录时隐藏，最小化留任务栏，关闭隐藏，两次手动启动都唤回同一进程');
    if (process.env.WB_WINDOW_ONLY==='1') return;
    const data=await call('get_work_focus',{date:ids.today});
    assert.equal(data.doing[0].id,ids.todos.resume);
    if (!process.env.WB_DECISIONS_ONLY) {
      verify('home');
      assert.equal((await call('get_setting',{key:'ui.style'})).value,'spectrum');
      assert.equal((await call('get_todo',{id:ids.todos.due})).status,'doing');
      assert.equal((await call('get_todo',{id:ids.todos.twin})).status,'todo');
      console.log('桌面修改与 MCP 回读一致，未误操作同名任务');
      verify('pages');
      assert.equal((await call('get_setting',{key:'ui.minimize_to_tray'})).value,'0');
      assert.equal((await call('list_projects',{include_archived:true})).items.length,3);
      verify('draft');
      await call('update_todo',{id:ids.todos.resume,title:'补充靠岸手柄反馈'});
      verify('conflict');
      assert.equal((await call('get_todo',{id:ids.todos.resume})).title,'复测靠岸手柄反馈');
      console.log('MCP 修改在桌面生效，编辑中的草稿保留且不会静默覆盖外部变更');
    }
    // 核对来源及归属时用夹具真实 ID。由操作前后的 ID 差集识别生成任务，不按标题猜测。
    const before = new Set((await call('list_backlog',{})).items.map(t=>t.id));
    verify('decide');
    const decisions = new Map((await call('list_decisions',{})).items.map(d=>[d.id,d]));
    const resolved = decisions.get(ids.decisions.harbor);
    assert.equal(resolved.status,'decided');
    assert.equal(resolved.resolution,'回港时只展示邮戳，保留安静的结尾。');
    assert.equal(resolved.source_note_id,ids.notes.harbor);
    assert.equal(resolved.project_id,ids.projects.harbor);
    assert.equal(resolved.board_id,ids.boards.design);
    assert.equal(decisions.get(ids.decisions.garden).status,'pending');
    const backlog = (await call('list_backlog',{})).items;
    const added = backlog.filter(t=>!before.has(t.id));
    assert.equal(added.length,1);
    assert.equal(backlog.length,before.size+1);
    const action=await call('get_todo',{id:added[0].id});
    assert.equal(resolved.followup.kind,'task');
    assert.equal(resolved.followup.todo_id,action.id);
    assert.equal(action.title,'制作回港邮戳动效');
    assert.equal(action.project_id,resolved.project_id);
    assert.equal(action.board_id,resolved.board_id);
    assert.equal(action.status,'todo');
    assert.equal(action.start_date,null);
    assert.equal(action.due_date,null);
    assert.ok(action.note.includes(resolved.title) && action.note.includes(resolved.resolution));
    console.log('独立待决定页保留来源与结论，仅生成一条正确归属的未排期任务');
    verify('record-only');
    const garden=(await call('list_decisions',{project_id:ids.projects.garden,status:'decided'}))
      .items.find(d=>d.id===ids.decisions.garden);
    assert.equal(garden.resolution,'保留手动微调，暂不增加吸附。');
    assert.equal(garden.followup.kind,'record');
    assert.equal(garden.source_note_id,ids.notes.garden);
    assert.deepEqual(new Set((await call('list_backlog',{})).items.map(t=>t.id)),new Set(backlog.map(t=>t.id)));
    assert.equal((await call('list_decisions',{status:'pending'})).items.length,0);
    console.log('仅记录结论未创建额外任务，两个项目均可按 ID 核对');
    if (existsSync(log)) assert.doesNotMatch(readFileSync(log,'utf8'),/Uncaught |violates the following Content Security Policy|视图 \S+ 渲染失败/);
    console.log('Windows 工作台实机联测通过。截图目录',dir);
  } finally {
    if (child.exitCode===null) child.kill();
  }
}
await withMcp(exe,ws,run);
