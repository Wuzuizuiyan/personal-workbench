// Only run new copies of the workbench in a fresh, verified temporary workspace.
import {spawnSync} from 'node:child_process';
import {existsSync,mkdirSync,mkdtempSync,readFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import assert from 'node:assert/strict';
import {withWorkbench} from '../stdio.mjs';
import {createWorkflow} from '../workflow.mjs';

export const flows=JSON.parse(readFileSync(new URL('../flows.json',import.meta.url),'utf8'));
export function isolated(executable) {
  assert.ok(executable,'请提供待测试工作台可执行文件路径');
  const exe=resolve(executable);
  assert.ok(readFileSync(exe).includes('WORKBENCH_ISOLATION_V1'),'只允许运行支持测试隔离的工作台');
  const root=mkdtempSync(join(tmpdir(),'wb-plugin-'));
  const dir=name=>{const path=join(root,name);mkdirSync(path,{recursive:true});return path;};
  const home=dir('home'), temp=dir('temp');
  const env={...process.env,WORKBENCH_DATA_DIR:root,WORKBENCH_DB_PATH:join(root,'workbench.db'),
    WORKBENCH_REVIEW_ENTRY:'20261217',WORKBENCH_PI_ROOT:join(root,'pi'),
    WORKBENCH_ARCHIVE_ROOT:join(root,'个人工作台','archives'),WEBVIEW2_USER_DATA_FOLDER:join(root,'webview'),
    USERPROFILE:home,HOME:home,APPDATA:dir('appdata'),LOCALAPPDATA:dir('localappdata'),
    DOCUMENTS:dir('home/Documents'),TEMP:temp,TMP:temp,TMPDIR:temp};
  for(const key of Object.keys(env))if(key.startsWith('WORKBENCH_')&&!['WORKBENCH_DATA_DIR',
    'WORKBENCH_DB_PATH','WORKBENCH_REVIEW_ENTRY','WORKBENCH_PI_ROOT','WORKBENCH_ARCHIVE_ROOT'].includes(key))delete env[key];
  const probe=spawnSync(exe,['--isolation-probe'],{env,cwd:root,encoding:'utf8',timeout:15000,windowsHide:true});
  assert.equal(probe.status,0,probe.stderr);
  assert.ok(probe.stdout.includes('WORKBENCH_ISOLATION_V1'));
  const paths=Object.fromEntries(probe.stdout.split(/\r?\n/).filter(s=>s.includes('=')).map(s=>
    [s.slice(0,s.indexOf('=')),s.slice(s.indexOf('=')+1)]));
  const base=join(root,'个人工作台');
  for(const [k,v] of Object.entries({data_root:root,db_path:env.WORKBENCH_DB_PATH,skills_root:join(base,'skills'),
    plugins_root:join(base,'plugins'),export_root:base}))assert.equal(resolve(paths[k]),v,k);
  assert.ok(!existsSync(env.WORKBENCH_DB_PATH),'隔离探针不能创建数据');
  function client(clientName,callback) {
    return withWorkbench(exe,port=>callback(createWorkflow(port,flows),port),{env,cwd:root,clientName});
  }
  return {root,exe,env,paths,client};
}
