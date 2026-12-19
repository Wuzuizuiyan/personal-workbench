/**
 * Windows x64 免安装验收包。只收录指定文件和校验过的样例启动器。
 * 先 npm run build:review，再 npm run pack:review。每次输出到独立目录。
 */
import { verifyInputs, verifyExe, checkText } from './release-guard.mjs';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdtempSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertBinarySupportsIsolation, isolatedWorkspace } from './isolation.mjs';

const scripts = dirname(fileURLToPath(import.meta.url));
const app = resolve(scripts, '..');
const root = join(app, 'src-tauri', 'target');
const exe = join(root, 'release', 'workbench.exe');
// 仅在免安装包造样例/建隔离环境时用 Node。普通构建与安装版没有这些文件。
// 校验值来自官方 v22.22.2 win-x64 发行包，独立于任何本地生成的运行时清单。
const nodeRelease = 'node-v22.22.2-win-x64';
const zipHash = '7c93e9d92bf68c07182b471aa187e35ee6cd08ef0f24ab060dfff605fcc1c57c';
const launcherFiles = {
  'node.exe': 'ae1a50511be58e987483fdbc12125407443926d2d394669ade2352776e920dd3',
  'LICENSE': '8cc9bb466b19fc7e7cc99d03e9df1132021fda8b01eea2624c58bb372dbef576',
};
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const plain = (path) => {
  const file = lstatSync(path);
  assert.ok(file.isFile() && !file.isSymbolicLink() &&
    realpathSync.native(path).toLowerCase() === resolve(path).toLowerCase(), '只收录普通文件 ' + path);
  return file;
};

assert.equal(process.platform, 'win32');
assert.equal(process.arch, 'x64');
verifyInputs();
plain(exe);
verifyExe(readFileSync(exe), true);
const ws = isolatedWorkspace('wb-review-probe-');
assertBinarySupportsIsolation(exe, ws);
const probe = spawnSync(exe, ['--isolation-probe'], {
  cwd: ws.root, env: ws.env, encoding: 'utf8', timeout: 15000, windowsHide: true,
});
assert.equal(probe.status, 0);
assert.ok(probe.stdout.split(/\r?\n/).includes('WORKBENCH_REVIEW_V1'),
  '禁止分发常规版程序。请执行 npm run build:review。');

const out = mkdtempSync(join(root, 'review-'));
const zip = join(out, 'Workbench-Review-Windows-x64.zip');
const unpacked = join(out, 'unpacked');
const entries = [];
const names = new Set();
const privateRoots = [homedir(), resolve(app, '..')].flatMap(path => [
  Buffer.from(path), Buffer.from(path, 'utf16le'), Buffer.from(path.replaceAll('\\', '/')),
  Buffer.from(path.replaceAll('\\', '\\\\')),
]);
function include(src, name, expected) {
  assert.ok(!name.split('/').some(part => !part || part === '..' || part === '.' ||
    /[\\:*?"<>|\x00-\x1f]|[. ]$/.test(part)), '无效压缩路径 ' + name);
  assert.doesNotMatch(name, /(?:^|\/)(?:\.env(?:\..*)?|\.npmrc|auth\.json|\.git|workbench\.log)(?:\/|$)|\.(?:sqlite3?|db|key|pem|p12|pfx|pdb)$/i);
  assert.ok(!names.has(name.toLowerCase()), '重复压缩路径 ' + name);
  names.add(name.toLowerCase());
  plain(src);
  const bytes = readFileSync(src);
  assert.ok(privateRoots.every(path => !bytes.includes(path)), '含构建机路径，停止打包 ' + name);
  if (!expected && name !== 'app/workbench.exe') checkText(name, bytes.toString('utf8'));
  const hash = sha256(bytes);
  if (expected) assert.equal(hash, expected, name);
  entries.push({ src, name, hash });
}
function command(name, mode, mcp = false) {
  const prefix = mcp ? '%~dp0' : '%~dp0app\\';
  const line = '"' + prefix + 'launcher\\node.exe" "' + prefix +
    'trial-launch.mjs" ' + mode + (mcp ? ' --mcp' : '');
  const text = ['@echo off', 'setlocal DisableDelayedExpansion', 'set "NODE_OPTIONS="', 'set "NODE_PATH="',
    'set "NODE_NO_WARNINGS="', line, 'set "WB_RESULT=%ERRORLEVEL%"',
    ...(mcp ? [] : ['if not "%WB_RESULT%"=="0" pause']), 'exit /b %WB_RESULT%', ''].join('\r\n');
  const script = join(out, basename(name));
  writeFileSync(script, text, { encoding: 'ascii', flag: 'wx' });
  include(script, name);
}
include(exe, 'app/workbench.exe');
for (const file of ['trial-launch.mjs', 'desktop-fixture.mjs', 'isolation.mjs']) {
  include(join(scripts, file), 'app/' + file);
}
include(join(scripts, 'review-guide.html'), '验收说明.html');
command('开始验收.cmd', 'sample');
command('空白体验.cmd', 'empty');
command('app/sample-mcp.cmd', 'sample', true);
command('app/empty-mcp.cmd', 'empty', true);
async function launcherSource() {
  // 可复用已下载的两个发行文件，每个仍须通过独立哈希检查。
  const existing = join(app, 'pi-runtime', 'runtime', 'node');
  if (Object.keys(launcherFiles).every(name => existsSync(join(existing, name)))) return existing;
  const source = join(out, nodeRelease + '.zip');
  const cached = join(app, 'pi-runtime', '.cache', nodeRelease + '.zip');
  let bytes;
  if (existsSync(cached)) {
    plain(cached);
    bytes = readFileSync(cached);
  } else {
    const response = await fetch('https://nodejs.org/dist/v22.22.2/' + nodeRelease + '.zip', {
      signal: AbortSignal.timeout(120000),
    });
    assert.ok(response.ok, '下载验收启动器所需 Node 失败：' + response.status);
    bytes = Buffer.from(await response.arrayBuffer());
  }
  assert.equal(sha256(bytes), zipHash, '验收启动器 Node 发行包校验失败');
  writeFileSync(source, bytes, { flag: 'wx' });
  const extracted = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', `
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($env:WB_NODE_ARCHIVE)
    try {
      foreach ($name in @('node.exe','LICENSE')) {
        $entry = $zip.GetEntry($env:WB_NODE_RELEASE + '/' + $name)
        if ($null -eq $entry) { throw "Missing Node file $name" }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $env:WB_NODE_OUTPUT $name))
      }
    } finally { $zip.Dispose() }
  `], {
    env: { ...process.env, WB_NODE_ARCHIVE: source, WB_NODE_RELEASE: nodeRelease, WB_NODE_OUTPUT: out },
    encoding: 'utf8', windowsHide: true, timeout: 60000,
  });
  if (extracted.error) throw extracted.error;
  assert.equal(extracted.status, 0, extracted.stderr);
  return out;
}
const launcher = await launcherSource();
for (const [name, expected] of Object.entries(launcherFiles)) {
  include(join(launcher, name), 'app/launcher/' + name, expected);
}
assert.equal(entries.length, 11, '请核对隔离验收包的文件白名单');

// 归档由显式清单驱动，不递归加入工作区、数据库或编译目录。使用 UTF-8 保存中文入口。
const list = join(out, 'files.json');
writeFileSync(list, JSON.stringify(entries), { flag: 'wx' });
const archive = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', `
  $ErrorActionPreference = 'Stop'
  [Console]::OutputEncoding = [Text.Encoding]::UTF8
  Add-Type -AssemblyName System.IO.Compression
  Add-Type -AssemblyName System.IO.Compression.FileSystem
  $files = [IO.File]::ReadAllText($env:WB_INPUT_LIST) | ConvertFrom-Json
  $zip = [IO.Compression.ZipFile]::Open($env:WB_OUTPUT_ZIP, [IO.Compression.ZipArchiveMode]::Create, [Text.Encoding]::UTF8)
  try {
    foreach ($file in $files) {
      $null = [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.src, $file.name, [IO.Compression.CompressionLevel]::Optimal)
    }
  } finally { $zip.Dispose() }
  [IO.Compression.ZipFile]::ExtractToDirectory($env:WB_OUTPUT_ZIP, $env:WB_EXTRACT, [Text.Encoding]::UTF8)
`], {
  env: { ...process.env, WB_INPUT_LIST: list, WB_OUTPUT_ZIP: zip, WB_EXTRACT: unpacked },
  encoding: 'utf8', timeout: 600000, windowsHide: true,
});
if (archive.error) throw archive.error;
assert.equal(archive.status, 0, archive.stderr);
const actual = new Map(entries.map(({ name, hash }) => [name, hash]));
for (const file of readdirSync(unpacked, { recursive: true, withFileTypes: true })) {
  if (file.isDirectory()) continue;
  const target = join(file.parentPath, file.name);
  plain(target);
  const name = relative(unpacked, target).split(sep).join('/');
  assert.equal(sha256(readFileSync(target)), actual.get(name), '解压后校验不一致 ' + name);
  actual.delete(name);
}
assert.equal(actual.size, 0, '缺少解压文件 ' + actual.keys().next().value);
const hash = sha256(readFileSync(zip));
writeFileSync(join(out, 'SHA256SUMS.txt'), hash + '  ' + basename(zip) + '\n', { flag: 'wx' });
console.log(JSON.stringify({ out, zip, unpacked, entries: entries.length, bytes: lstatSync(zip).size, sha256: hash }));
