// 在写出安装包前检查可嵌入的输入，交付前再检查压缩包里真正的程序。
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, readFileSync, realpathSync, readdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const assetFile = 'app/scripts/release-assets.json';
const assets = JSON.parse(readFileSync(join(root, assetFile), 'utf8'));
export const digest = bytes => createHash('sha256').update(bytes).digest('hex');
export function requireSafe(ok, message) {
  if (!ok) throw new Error('发布检查未通过 · ' + message);
}
export function regular(path) {
  requireSafe(lstatSync(path).isFile() &&
    realpathSync.native(path).toLowerCase() === resolve(path).toLowerCase(), '非常规文件或路径链接 ' + relative(root, path));
  return readFileSync(path);
}
const privateMarkers = [
  'personal-workbench-' + 'sync:', '个人工作台' + '同步约定', '工作台自举' + '（红线）',
  'workbench-' + 'loop', 'dsh-' + 'flash.patch', '模型选择是' + '成本决策',
  '窗口制' + '排期', '工作时主动' + '同步约定',
];
const localRoots = [root, homedir(), process.env.CARGO_HOME, process.env.RUSTUP_HOME]
  .filter(Boolean).map(x => resolve(x).replaceAll('\\','/').toLowerCase());
export function checkText(name, text) {
  // 历史宿主单测的合成值，限定到文件和完整字面量。
  if (name === 'app/src-tauri/src/pi/host.rs') text = text.replaceAll('"sk-test-real-flow"', '""');
  const norm = text.normalize('NFKC').replace(/\\+/g,'/').toLowerCase();
  requireSafe(!privateMarkers.some(x => norm.includes(x.normalize('NFKC').toLowerCase())) &&
    !localRoots.some(x => norm.includes(x)) &&
    !/(?:[a-z]:\/(?:users|documents and settings)\/|\/(?:home|users)\/(?!(?:build|u)\/)[^/\s]+\/|[a-z]:\/(?:workbonus|个人工作台|个人工作区|文档)\/|[.]workbuddy\/|[.]kimi-code\/|\.codex\/(?:agents|auth|config)\.)/i.test(norm),
    '本机路径或私人协作内容 ' + name);
  // 可执行文件里的 URL 用户信息必须在同一段文字内。NUL 终止该段，
  // 不能把另一段里的冒号和 @ 拼成凭据。宽字符另按两种对齐读取。
  requireSafe(!/(?:-----BEGIN [A-Z ]*PRIVATE KEY-----|(?:gh[pousr]_|github_pat_|sk-(?:proj-|ant-)?)[a-zA-Z0-9_-]{28,}|AKIA[A-Z0-9]{16}|https?:\/\/[^/\s:@\x00]+:[^/\s@\x00]+@|(?:api[_-]?key|access[_-]?token|password|secret)["']?\s*[:=]\s*["'][^\s"']{16,}["'])/i.test(text),
    '疑似访问凭据 ' + name);
}
const image = /\.(?:png|ico)$/i;
export function assetDigest(name, bytes) {
  if (image.test(name)) return digest(bytes);
  let text = bytes.toString('utf8').replace(/\r\n/g,'\n');
  // 两个代码库的来源文档散列各异，候选的所有正文必须一致。
  if (name === 'app/generated/工作台接口参考.md') {
    text = text.replace(/(> 溯源：源码 SHA-256 .)[a-f0-9]{64}/, '$1');
  }
  return digest(text);
}
export function checkContent(name, bytes) {
  if (!image.test(name)) {
    requireSafe(!bytes.includes(0) && Buffer.from(bytes.toString()).equals(bytes), '非 UTF-8 文本 ' + name);
    checkText(name, bytes.toString());
  }
}
function entries(dir) {
  const names = [];
  for (const d of readdirSync(join(root, dir), { withFileTypes:true })) {
    const name = dir + '/' + d.name;
    requireSafe(!d.isSymbolicLink() && !d.name.startsWith('.') && (d.isDirectory() || d.isFile()), '隐藏文件或链接 ' + name);
    if (d.isDirectory()) names.push(...entries(name));
    else names.push(name);
  }
  return names;
}
export function verifyInputs() {
  const dirs = ['app/templates','app/generated','app/src-ui','app/src-tauri/icons',
    'app/src-tauri/capabilities','plugins/hello-world'];
  const files = dirs.flatMap(entries);
  const tauri = 'app/src-tauri/';
  const config = tauri + 'tauri.conf.json';
  files.push(config, tauri + 'build.rs');
  requireSafe(files.length === Object.keys(assets).length, '发行资源清单与实际文件数不一致');
  for (const f of files) {
    const bytes = regular(join(root,f));
    checkContent(f, bytes);
    requireSafe(Object.hasOwn(assets,f) && assets[f] === assetDigest(f, bytes), '未经复核的资源 ' + f);
  }
  const conf = JSON.parse(regular(join(root,config)));
  requireSafe(conf.build.frontendDist === '../src-ui' && !conf.bundle.resources && !conf.bundle.externalBin &&
    !conf.bundle.windows.nsis.installerHooks && !conf.bundle.windows.nsis.template, '不允许额外打包目录或安装脚本');
  requireSafe(!readdirSync(join(root,tauri)).some(f => /^tauri\..*\.conf\.|^Tauri.*\.toml$/i.test(f)), '存在平台覆盖配置');
  // 除两个固定的合成测试样本外，编译期包含项必须来自已审核的资源。
  const rustSources = [tauri + 'src', 'app/workbench-core/src', 'app/workbench-mcp/src'];
  for (const f of rustSources.flatMap(entries).filter(x => x.endsWith('.rs'))) {
    const src = regular(join(root,f)).toString('utf8');
    checkText(f,src);
    for (const m of src.replace(/^\s*\/\/.*$/gm,'').matchAll(/\binclude(?:_str|_bytes)?\s*!\s*\(([^)]*)\)/g)) {
      const arg = /^\s*"([^"]+)"\s*,?\s*$/.exec(m[1]);
      requireSafe(arg, '无法静态确定嵌入路径 ' + f);
      const p = relative(root, resolve(root, dirname(f),arg[1])).split(sep).join('/');
      requireSafe(Object.hasOwn(assets,p) || (f === tauri + 'src/pi/native.rs' &&
        /^app\/src-tauri\/src\/pi\/fixtures\/sdk-session-(v3|with-turns)\.jsonl$/.test(p)), '禁止嵌入 ' + p);
    }
  }
}
export function verifyExe(bytes, review=false) {
  requireSafe(bytes.includes('WORKBENCH_ISOLATION_V1') && bytes.includes('WORKBENCH_REVIEW_V1') === review, '工作台类型不符');
  for (const [enc,offset] of [['utf8',0],['utf16le',0],['utf16le',1]]) {
    const txt = bytes.toString(enc,offset);
    checkText('workbench.exe',txt);
    requireSafe(!/(?:\bagents?\.md\b|[.]workbuddy\b|[.]kimi-code\b)/i.test(txt), '程序含私人开发入口');
  }
  for (const f of Object.keys(assets).filter(x=>/^app\/(?:templates|generated)\//.test(x))) {
    const b = regular(join(root,f));
    requireSafe(bytes.includes(b) || bytes.includes(b.toString().replace(/\r\n/g,'\n')) ||
      bytes.includes(b.toString().replace(/\r?\n/g,'\r\n')), '程序内置说明与当前审核资源不符 ' + f);
  }
}
function sevenZip(...args) {
  const installed = join(process.env.ProgramFiles || '', '7-Zip','7z.exe');
  return execFileSync(existsSync(installed) ? installed : '7z',args,
    {windowsHide:true, maxBuffer: 128 * 1024 * 1024});
}
// Tauri 在 NSIS 副本内把唯一的包类型从 UNK 标为 NSS，构建目录里的原件保留 UNK。
export function sameProgram(raw, packed) {
  if (raw.equals(packed)) return true;
  const prefix = '__TAURI_BUNDLE_TYPE_VAR_';
  const pos = raw.indexOf(prefix + 'UNK');
  if (pos < 0 || pos !== raw.lastIndexOf(prefix + 'UNK')) return false;
  const expected = Buffer.from(raw);
  expected.write('NSS', pos + prefix.length, 'ascii');
  return expected.equals(packed);
}
export function verifyInstaller(file, executable) {
  const zip = regular(file);
  const list = sevenZip('l','-slt','-ba','-sccUTF-8',file).toString('utf8');
  const names = [...list.matchAll(/^Path = (.+)$/gm)].map(m=>m[1].trim().replaceAll('\\','/'));
  const allowed = ['workbench.exe','$TEMP/MicrosoftEdgeWebview2Setup.exe',
    ...['System.dll','modern-wizard.bmp','nsDialogs.dll','nsis_tauri_utils.dll','StartMenu.dll'].map(x=>'$PLUGINSDIR/'+x)];
  requireSafe(names.length === allowed.length && allowed.every(x=>names.includes(x)), '安装包出现额外文件、缺项或无法解包');
  const exe = sevenZip('x','-so',file,'workbench.exe');
  requireSafe(sameProgram(regular(executable),exe), '安装包中的程序与当前构建不一致');
  verifyExe(exe);
  requireSafe(digest(regular(file))===digest(zip),'检查过程中安装包发生变化');
  return digest(zip);
}
if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href===import.meta.url) {
  if (process.argv[2]==='hash') {
    const name = process.argv[3]?.replaceAll('\\','/');
    requireSafe(name && !name.split('/').some(x=>x.startsWith('.')||!x) &&
      /^(?:app\/(?:src-ui|templates|generated|src-tauri\/(?:capabilities|icons))\/[^:]+|app\/src-tauri\/(?:build\.rs|tauri\.conf\.json)|plugins\/hello-world\/[^:]+)$/.test(name),
      '请指定一项发行资源的仓库相对路径');
    const bytes = regular(join(root,name));
    checkContent(name,bytes);
    console.log(JSON.stringify(name)+': '+JSON.stringify(assetDigest(name,bytes)));
  } else {
    verifyInputs();
    console.log('已核对构建资源和编译期嵌入路径。');
  }
}
