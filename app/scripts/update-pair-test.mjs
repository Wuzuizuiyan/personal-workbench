#!/usr/bin/env node
// Run only the isolated, opt-in distribution test. Serve two local extension
// fixtures and a non-executable desktop byte string on a loopback-only port.
// node scripts/update-pair-test.mjs <cargo-lib-test-executable> <old-git-revision> [fixture-zip-directory]
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const [binary, revision, zips] = process.argv.slice(2);
assert.match(revision || '', /^[0-9a-f]{7,40}$/);
const app = fileURLToPath(new URL('../', import.meta.url));
const repo = path.dirname(path.resolve(app));
const executable = path.resolve(binary || '');
assert.match(path.basename(executable), /^workbench_lib-[a-f0-9]+(?:\.exe)?$/);
const git = (...args) => execFileSync('git', args, {cwd:repo, maxBuffer:4*1024*1024});
const temp = fs.mkdtempSync(path.join(os.tmpdir(),'wb-update-pair-'));
const files = new Map(), hits = new Map(), releases=[];
const server = http.createServer((req, res)=>{
  const url = new URL(req.url, 'http://localhost');
  const body = url.pathname.endsWith('/releases') ? Buffer.from(JSON.stringify(releases)) : files.get(url.pathname);
  hits.set(url.pathname,(hits.get(url.pathname)||0)+1);
  if(!body) { res.writeHead(404); res.end(); return; }
  res.writeHead(200,{'Content-Length':body.length});
  res.end(body);
});
try {
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const base = 'http://127.0.0.1:'+server.address().port;
  function release(tag, name, body) {
    const prefix='/'+tag+'/';
    const digest=createHash('sha256').update(body).digest('hex');
    files.set(prefix+name,body);
    files.set(prefix+'SHA256SUMS.txt',Buffer.from(digest+'  '+name+'\n'));
    releases.push({tag_name:tag,body:'隔离升级测试',assets:[name,'SHA256SUMS.txt'].map(n=>({name:n,browser_download_url:base+prefix+n}))});
  }
  release('v9.9.9',process.platform==='win32'?'sample.exe':'sample.deb',Buffer.from('not an executable'));
  for(const [id,previous,version] of [['workflow','2.7.0','2.7.1'],['retrospective','1.1.3','1.1.4']]) {
    const read = (ref,name) => git('show',ref+':plugins/'+id+'/'+name);
    function entries(ref,expected) {
      const manifest=JSON.parse(read(ref,'manifest.json'));
      assert.equal(manifest.name,id);
      assert.equal(manifest.version,expected);
      const names=['manifest.json',...manifest.extension.modules,...manifest.extension.assets];
      for(const name of names) assert.match(name,/^[\p{L}\p{N}_-][\p{L}\p{N}_.-]*$/u);
      return names;
    }
    const old=path.join(temp,id);
    fs.mkdirSync(old);
    for(const name of entries(revision,previous)) fs.writeFileSync(path.join(old,name),read(revision,name));
    const name=id+'-'+version+'.zip';
    // Never use a release build or an application data directory as output.
    const bytes=zips ? fs.readFileSync(path.join(zips,name)) :
      git('archive','--format=zip','HEAD:plugins','--',...entries('HEAD',version).map(file=>id+'/'+file));
    release(id+'-v'+version,name,bytes);
  }
  const child=spawn(executable,['--ignored','upgrade_distribution_pair_through_desktop_and_mcp','--nocapture','--test-threads=1'],{
    cwd:path.join(app,'src-tauri'),stdio:['ignore','pipe','inherit'],
    env:{...process.env,TMP:temp,TEMP:temp,TMPDIR:temp,WORKBENCH_TEST_OLD_PLUGINS:temp,WORKBENCH_UPDATE_API_BASE:base}
  });
  let report='';
  child.stdout.on('data',b=>{report+=b;process.stdout.write(b);});
  const [code]=await once(child,'close');
  assert.equal(code,0);
  assert.match(report,/1 passed; 0 failed/);
  // Direct installation and the preauthorized run must reuse checked copies.
  for(const url of files.keys()) if(url.endsWith('.zip')) assert.equal(hits.get(url),1,url);
  console.log('update-pair-test: both paths passed, one payload per plugin');
} finally {
  server.close();
  fs.rmSync(temp,{recursive:true,force:true});
}
