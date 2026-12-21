import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { appendFileSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { root, verifyInputs, checkText, checkContent, verifyExe, sameProgram } from './release-guard.mjs';
import { validatePath, pushTips } from './publish-check.mjs';
import { verifyDeb } from './linux-deb.mjs';

test('Debian 包拒绝伪造归档和多余的控制成员', t => {
  const dir = mkdtempSync(join(tmpdir(), 'wb-deb-test-'));
  t.after(() => rmSync(dir, {recursive:true, force:true}));
  const file = join(dir, 'sample.deb');
  for (const data of ['bogus', '!<arch>\n', '!<arch>\npostinst'.padEnd(80)]) {
    writeFileSync(file, data);
    assert.throws(() => verifyDeb(file, '0.8.1'), /发布检查未通过/);
  }
});

test('构建输入与审核清单一致', verifyInputs);
test('阻止私人指令、访问凭据、家目录和非文本伪装',()=>{
  for(const v of ['personal-workbench-'+'sync:start', '工作台自举'+'（红线）',
    'C:' + '/Use'+'rs/example/file', 'C:' + '\\\\Use'+'rs\\\\example\\\\notes',
    'ghp_'+'a'.repeat(36),'sk-'+'z'.repeat(34),'-----BEGIN '+'PRIVATE KEY-----']) {
    assert.throws(()=>checkText('fixture',v),/发布检查未通过/);
  }
  for (const f of ['commands.rs', 'commands/materials.rs']) {
    assert.throws(() => checkText('app/src-tauri/src/' + f, 'D:/' + '文档/a b.html'), /本机路径/);
  }
  assert.throws(()=>checkContent('README.md',Buffer.from('x\0y')),/非 UTF-8/);
  assert.doesNotThrow(()=>checkText('README.md','本机工作台使用说明'));
});
test('程序内各段独立的 URL 片段不能拼成凭据，完整凭据在三种编码对齐下仍被阻止', () => {
  const prefix = 'http' + '://';
  for (const text of ['local\0entry:tag@', 'local:entry\0tag@']) {
    assert.doesNotThrow(() => checkText('workbench.exe', prefix + text));
  }
  for (const scheme of [prefix, 'https' + '://']) {
    const value = scheme + 'reviewer' + ':' + 'fixture' + '@example.invalid';
    assert.throws(() => checkText('test', value), /疑似访问凭据/);
    for (const [encoding, offset] of [['utf8', 0], ['utf16le', 0], ['utf16le', 1]]) {
      const marker = Buffer.from('WORKBENCH_ISOLATION_V1');
      const bytes = Buffer.concat([
        marker, Buffer.alloc(2 + (marker.length % 2) + offset),
        Buffer.from(value, encoding), Buffer.alloc(2),
      ]);
      assert.throws(() => verifyExe(bytes), /疑似访问凭据/);
    }
  }
});
test('禁止清单外文件和个人目录，即使误加到允许列表也拒绝私人文件',()=>{
  for(const name of ['AGENTS.md','nested/AGENT.md','skills/local.md','.env.local',
    'p/.codex/'+'config.toml','p/archive.sqlite','mcp.json','p/user.log']) {
    assert.throws(()=>validatePath(name,new Set([name])),/非公开/);
  }
  assert.throws(()=>validatePath('app/scripts/extra.txt',new Set()),/非公开/);
});
test('推送检查读取每条引用，删除不产生新对象，拒绝非分支或标签对象',()=>{
  const zero='0'.repeat(40), tip='1'.repeat(40), other='2'.repeat(40);
  assert.deepEqual(pushTips([
    'refs/heads/main '+tip+' refs/heads/main '+zero,
    '(delete) '+zero+' refs/heads/old '+tip,
    'refs/tags/v1 '+other+' refs/tags/v1 '+zero
  ].join('\n')),[tip,other]);
  assert.throws(()=>pushTips('HEAD '+tip+' refs/notes/test '+zero),/分支和标签/);
});
test('拒绝带控制文件、伪装的本机路径和模板缺失的二进制',()=>{
  const marker = 'WORKBENCH_ISOLATION_V1';
  assert.throws(()=>verifyExe(Buffer.from(marker+' AGENTS.md')),/私人开发入口/);
  assert.throws(()=>verifyExe(Buffer.from(marker)),/审核资源/);
  assert.throws(()=>verifyExe(Buffer.concat([Buffer.from(marker+' '),Buffer.from('C:'+'/Use'+'rs/example/private','utf16le')])),/本机路径/);
});
test('仅允许唯一的 Tauri 安装类型标记变更，其他字节必须一致',()=>{
  const raw = Buffer.from('abc__TAURI_BUNDLE_TYPE_VAR_UNKxyz');
  const nss = Buffer.from('abc__TAURI_BUNDLE_TYPE_VAR_NSSxyz');
  assert.ok(sameProgram(raw,nss));
  assert.ok(!sameProgram(Buffer.from('abcUNKxyz'),Buffer.from('abcNSSxyz')));
  assert.ok(!sameProgram(Buffer.concat([raw,raw]),Buffer.concat([nss,raw])));
  assert.ok(!sameProgram(raw,Buffer.concat([nss,Buffer.of(1)])));
  nss[0]++;
  assert.ok(!sameProgram(raw,nss));
});
test('使用独立副本验证污染会在构建前失败，永不修改真实模板',t=>{
  const dir=mkdtempSync(join(tmpdir(),'wb-release-test-'));
  t.after(()=>rmSync(dir,{recursive:true,force:true}));
  const policy='app/scripts/release-assets.json';
  const script='app/scripts/release-guard.mjs';
  for(const name of [...Object.keys(JSON.parse(readFileSync(join(root,policy)))),policy,script]){
    mkdirSync(dirname(join(dir,name)),{recursive:true});
    copyFileSync(join(root,name),join(dir,name));
  }
  const roots=['app/src-tauri/src','app/workbench-core/src','app/workbench-mcp/src'];
  for(const src of roots) mkdirSync(join(dir,src),{recursive:true});
  const run=()=>execFileSync(process.execPath,[join(dir,script)],{cwd:dir,stdio:'pipe',windowsHide:true});
  run();
  for(const src of roots){
    const rs=join(dir,src,'example.rs');
    writeFileSync(rs,'const X: &str = include_str!("../../../skills/local.md");');
    assert.throws(run,/禁止嵌入/);
    writeFileSync(rs,'');
  }
  const extra=join(dir,'app/src-ui/example.js');
  writeFileSync(extra,'// extra');
  assert.throws(run,/清单/);
  rmSync(extra);
  appendFileSync(join(dir,'app/templates/讨论存档.md'),'\nprivate example');
  assert.throws(run,/未经复核/);
});
