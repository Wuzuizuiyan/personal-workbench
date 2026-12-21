// 只打包已检查的原生程序、桌面入口和图标。安装时没有维护脚本。
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { gunzipSync } from 'node:zlib';
import { digest, regular, requireSafe, root, verifyExe } from './release-guard.mjs';

const options = {cwd: root, windowsHide: true, maxBuffer: 128 * 1024 * 1024};
const git = (...args) => execFileSync('git', args, options).toString().trim();
const exe = './usr/bin/workbench';
const desktop = './usr/share/applications/com.workbench.app.desktop';
const icon = './usr/share/icons/hicolor/128x128/apps/com.workbench.app.png';
const launcher = Buffer.from(`[Desktop Entry]
Type=Application
Name=Personal Workbench
Name[zh_CN]=个人工作台
Exec=/usr/bin/workbench
Icon=com.workbench.app
Terminal=false
Categories=Office;ProjectManagement;
StartupWMClass=workbench
`);

export const debName = version => 'workbench-' + version + '-amd64.deb';
function control(version) {
  requireSafe(/^\d+\.\d+\.\d+$/.test(version), '无效的 Debian 版本号');
  return Buffer.from(`Package: personal-workbench
Version: ${version}
Architecture: amd64
Maintainer: Wuzuizuiyan <278775051+Wuzuizuiyan@users.noreply.github.com>
Section: utils
Priority: optional
Depends: libc6 (>= 2.36), libgcc-s1, libgtk-3-0, libwebkit2gtk-4.1-0, libssl3, libxdo3, libayatana-appindicator3-1, librsvg2-2, xdg-utils
Recommends: gnome-keyring | org.freedesktop.secrets, fonts-noto-cjk
Homepage: https://github.com/Wuzuizuiyan/personal-workbench
X-Source-Commit: ${git('rev-parse', 'HEAD')}
Description: Personal Workbench desktop and stdio MCP
 Local projects, tasks, decisions and reports.
`);
}

const artwork = () => regular(join(root, 'app/src-tauri/icons/128x128.png'));
export function buildDeb(release, version) {
  requireSafe(process.platform === 'linux' && process.arch === 'x64', '需要 Linux x86_64 构建环境');
  const stage = mkdtempSync(join(release, 'debian-'));
  chmodSync(stage, 0o755);
  for (const [path, bytes] of [['DEBIAN/control', control(version)], [desktop, launcher],
    [icon, artwork()], [exe, regular(join(release, 'workbench'))]]) {
    const file = join(stage, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, bytes, { flag: 'wx' });
    chmodSync(file, path === exe ? 0o755 : 0o644);
  }
  execFileSync('desktop-file-validate', [join(stage, desktop)], options);
  const output = join(release, debName(version));
  execFileSync('dpkg-deb', ['--build', '--root-owner-group', '--uniform-compression',
    '-Zgzip', stage, output], { ...options, env: { ...process.env,
      SOURCE_DATE_EPOCH: git('show', '-s', '--format=%ct', 'HEAD') } });
  return verifyDeb(output, version, join(release, 'workbench'));
}

// 在 Linux 构建机及发布机上逐一核对 ar 和 tar 成员，不向文件系统展开未知内容。
function readMember(bytes, name) {
  const files = ['debian-binary', 'control.tar.gz', 'data.tar.gz'];
  let offset = 8, result;
  requireSafe(bytes.subarray(0, 8).toString() === '!<arch>\n', '非 Debian 归档');
  for (const key of files) {
    const header = bytes.subarray(offset, offset + 60).toString('ascii');
    const size = Number(header.slice(48, 58).trim());
    requireSafe(header.slice(0, 16).trim() === key && header.slice(58) === '\u0060\n' &&
      Number.isSafeInteger(size) && size > 0 && offset + 60 + size <= bytes.length, '发行包成员异常');
    offset += 60;
    const part = bytes.subarray(offset, offset + size);
    if (key === 'debian-binary') requireSafe(part.toString() === '2.0\n', 'Debian 格式异常');
    if (name === key) result = part;
    offset += size + size % 2;
  }
  requireSafe(offset === bytes.length && result, '发行包有额外内容');
  return gunzipSync(result, {maxOutputLength: options.maxBuffer});
}

function checkedArchive(input, files) {
  const tar = (...args) => execFileSync('tar', args, {...options, input});
  const paths = new Set(['./']);
  for (const file of files) {
    for (let i = file.indexOf('/'); i >= 0; i = file.indexOf('/', i + 1)) paths.add(file.slice(0, i + 1));
    paths.add(file);
  }
  const names = tar('-tf', '-').toString().trimEnd().split(/\r?\n/);
  const modes = tar('-tvf', '-').toString().trimEnd().split(/\r?\n/);
  requireSafe(modes.length === names.length && names.every((name,i) => paths.delete(name) &&
    modes[i].startsWith(name.endsWith('/') ? 'drwxr-xr-x' : name === exe ? '-rwxr-xr-x' : '-rw-r--r--'))
    && !paths.size, 'Debian 包中发现多余、缺失或权限异常的成员');
  return name => tar('-xOf', '-', name);
}

export function verifyDeb(path, version, original) {
  const bytes = regular(path);
  const meta = checkedArchive(readMember(bytes, 'control.tar.gz'), ['./control']);
  const data = checkedArchive(readMember(bytes, 'data.tar.gz'), [exe, desktop, icon]);
  requireSafe(meta('./control').equals(control(version)) && data(desktop).equals(launcher) &&
    data(icon).equals(artwork()), 'Debian 控制文件、桌面入口或图标不符');
  const program = data(exe);
  requireSafe(program.subarray(0, 6).equals(Buffer.from([127,69,76,70,2,1])) &&
    program.readUInt16LE(18) === 62, '不是 x86_64 ELF 程序');
  if (original) requireSafe(program.equals(regular(original)), '打包的程序和构建原件不符');
  verifyExe(program);
  requireSafe(digest(regular(path)) === digest(bytes), '检查期间发行包发生变化');
  return digest(bytes);
}
