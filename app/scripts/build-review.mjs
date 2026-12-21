// 日用、隔离验收和 NSIS 共用路径映射。Rust 会把诊断位置编入 EXE，即使开启 strip。
import { verifyInputs, verifyExe, verifyInstaller } from './release-guard.mjs';
import { buildDeb } from './linux-deb.mjs';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { lstatSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = dirname(dirname(fileURLToPath(import.meta.url)));
const target = process.env.CARGO_TARGET_DIR ? resolve(app, process.env.CARGO_TARGET_DIR) : join(app, 'src-tauri', 'target');
const flags = process.env.CARGO_ENCODED_RUSTFLAGS?.split('\x1f') ||
  process.env.RUSTFLAGS?.split(/\s+/).filter(Boolean) || [];
const privateRoots = [];
for (const [path, alias] of [
  [homedir(), '/home/build'],
  [process.env.CARGO_HOME, '/cargo'],
  [process.env.RUSTUP_HOME, '/rustup'],
  [resolve(app, '..'), '/workbench'],
  [target, '/target'],
]) {
  if (!path) continue;
  const root = resolve(path);
  flags.push('--remap-path-prefix=' + root + '=' + alias);
  for (const spelling of [root, root.replaceAll('\\', '/'), root.replaceAll('\\', '\\\\')]) {
    privateRoots.push(Buffer.from(spelling), Buffer.from(spelling, 'utf16le'));
  }
}
function verifyFile(path) {
  assert.ok(lstatSync(path).isFile() && realpathSync.native(path).toLowerCase() === resolve(path).toLowerCase(),
    '不允许符号链接或重解析路径：' + basename(path));
  const bytes = readFileSync(path);
  assert.ok(privateRoots.every(root => !bytes.includes(root)), '发现本机构建路径，请勿发布 ' + basename(path));
  return bytes;
}

// 前端按目录嵌入 EXE，压缩后再搜索文件名和文本可能漏报。
function verifyFrontend(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    assert.ok(!entry.isSymbolicLink() && !entry.name.startsWith('.'), '禁止嵌入隐藏文件或链接 ' + entry.name);
    if (entry.isDirectory()) {
      assert.ok(!['node_modules', 'pi-runtime', 'target'].includes(entry.name.toLowerCase()));
      verifyFrontend(path);
    } else {
      assert.match(entry.name, /\.(?:html|css|js|svg|png|webp|jpg|jpeg|ico|woff2?)$/i,
        '请先确认前端资源允许随程序分发 ' + entry.name);
      verifyFile(path);
    }
  }
}

const cli = join(app, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
// 无参数保持验收隔离。--daily 和 --installer 均为正式程序。
const args = process.argv.slice(2);
if (args.length > 1 || (args.length && !['--daily', '--installer'].includes(args[0]))) {
  throw Error('只支持 --daily、--installer 或无参数');
}
const installer = args[0] === '--installer';
const review = !args.length;
const features = review ? ['--features', 'desktop-review'] : [];
const linux = process.platform === 'linux';
if (linux && (review || process.arch !== 'x64')) throw Error('Linux 仅支持 x86_64 正式构建');
const bundle = !linux && installer ? ['--bundles', 'nsis'] : ['--no-bundle'];
const config = JSON.parse(readFileSync(join(app, 'src-tauri', 'tauri.conf.json'), 'utf8'));
verifyInputs();
verifyFrontend(resolve(app, 'src-tauri', config.build.frontendDist));
const env = { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f') };
// QuickJS compiles C from Cargo OUT_DIR. Rust's remap flags do not cover
// MSVC __FILE__ in its assertions. Keep the assertions and map their paths.
// cc-rs watches the per-target flag for rebuilds. Use _CL_ for the quoted
// path so that paths with spaces do not get split into multiple CFLAGS.
const archName = { x64: 'x86_64', arm64: 'aarch64', ia32: 'i686' }[process.arch];
if (process.platform === 'win32' && archName) {
  const key = 'CFLAGS_' + archName + '_pc_windows_msvc';
  env[key] = [env[key], '/experimental:deterministic'].filter(Boolean).join(' ');
  env._CL_ = [env._CL_, '"/pathmap:' + target + '=/target"'].filter(Boolean).join(' ');
}
if (linux) {
  // SQLite 和 QuickJS 的 C 源文件路径也需要映射。
  const mappings = [[target, '/target'], [resolve(app, '..'), '/workbench'], [homedir(), '/home/build']];
  env.CFLAGS = [env.CFLAGS, ...mappings.map(([from,to]) => '-ffile-prefix-map=' + from + '=' + to)]
    .filter(Boolean).join(' ');
}
const result = spawnSync(process.execPath, [cli, 'build', ...bundle, ...features, '--', '--locked'], {
  cwd: app, stdio: 'inherit', windowsHide: true, env,
});
if (result.error) throw result.error;
if (result.status !== 0) {
  process.exitCode = result.status ?? 1;
} else {
  const release = join(target, 'release');
  const bytes = linux ? verifyFile(join(release, 'workbench')) : verifyFile(join(release, 'workbench.exe'));
  verifyInputs();
  verifyExe(bytes, review);
  assert.ok(bytes.includes('WORKBENCH_ISOLATION_V1'), '缺少工作台隔离能力标记');
  assert.equal(bytes.includes('WORKBENCH_REVIEW_V1'), review, '验收构建与正式构建不符');
  if (linux && installer) {
    console.log('Debian 安装包已解包核验，SHA-256', buildDeb(release, config.version));
  } else if (installer) {
    const arch = process.arch === 'ia32' ? 'x86' : process.arch;
    const setup = join(release, 'bundle', 'nsis', config.productName + '_' + config.version + '_' + arch + '-setup.exe');
    verifyFile(setup);
    console.log('安装包已解包核验，SHA-256', verifyInstaller(setup, join(release, 'workbench.exe')));
  }
  console.log('已核对前端资源、构建类型和产物中的本机路径。');
}
