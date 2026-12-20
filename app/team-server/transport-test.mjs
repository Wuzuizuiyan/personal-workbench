// Run only against a disposable process and a one-day test certificate.
// Node trusts this certificate only for the individual requests below.
import assert from 'node:assert/strict';
import {spawn, spawnSync} from 'node:child_process';
import {randomBytes} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import {tmpdir} from 'node:os';
import {dirname, basename, join, resolve} from 'node:path';
import {createInterface} from 'node:readline';

assert.ok(process.argv[2], '请提供 workbench-team-server 程序路径');
const exe = resolve(process.argv[2]);
assert.ok(readFileSync(exe).includes('WORKBENCH_TEAM_BIND'), '请指定独立团队服务');
const root = mkdtempSync(join(tmpdir(), 'wb-team-transport-'));
const cert = join(root, 'local.pem'), key = join(root, 'local.key');
const secret = randomBytes(32).toString('base64url');
const system = Object.fromEntries(Object.entries(process.env)
  .filter(([k]) => /^(Path|SystemRoot|WINDIR|PATHEXT|TMP|TEMP)$/i.test(k)));
const options = {cwd: root, windowsHide: true, timeout: 6000, encoding: 'utf8'};
const serverEnv = {
  ...system,
  WORKBENCH_TEAM_BIND: '127.0.0.1:0', WORKBENCH_TEAM_NAME: '隔离 HTTPS',
  WORKBENCH_TEAM_DB: join(root, 'local.db'), WORKBENCH_FORUM_ORIGIN: 'https://127.0.0.1:1',
  WORKBENCH_FORUM_CLIENT_ID: 'test-client', WORKBENCH_FORUM_CLIENT_SECRET: secret
};
function refuses(extra) {
  const result = spawnSync(exe, [], {...options, env: {...serverEnv, ...extra}});
  assert.equal(result.status, 1, '不合规的传输设置应在监听前拒绝');
  assert.equal(result.stdout, '');
  assert.ok(!result.stderr.includes(secret));
}
function get(transport, port, path, extra = {}) {
  return new Promise((accept, reject) => {
    const req = transport.get({
      host: '127.0.0.1', port, path, timeout: 4000, agent: false,
      rejectUnauthorized: true, ...extra
    }, res => {
      let raw = '';
      res.on('data', chunk => { raw += chunk; });
      res.on('end', () => accept({status: res.statusCode, headers: res.headers, raw}));
      res.on('error', reject);
    });
    req.on('error', reject);
    req.on('timeout', () => req.destroy(new Error('请求超时')));
  });
}
let proc, closed, timer;
try {
  const cfg = join(root, 'openssl.cnf');
  writeFileSync(cfg, '[req]\ndistinguished_name = dn\n[dn]\n');
  const command = spawnSync('openssl', [
    'req', '-newkey', 'rsa:2048', '-x509', '-nodes', '-days', '1',
    '-config', cfg, '-subj', '/CN=isolated-test', '-addext', 'subjectAltName=IP:127.0.0.1',
    '-keyout', key, '-out', cert
  ], {...options, env: {...system, OPENSSL_CONF: cfg}});
  assert.equal(command.status, 0, '需要可用的 OpenSSL 命令生成一次性测试证书');
  // Even loopback plaintext is only valid together with a loopback test forum.
  refuses({});
  refuses({WORKBENCH_TEAM_CERT: cert});
  refuses({WORKBENCH_TEAM_CERT: cert, WORKBENCH_TEAM_KEY: cert});
  refuses({WORKBENCH_FORUM_ORIGIN: 'http://not-loopback.invalid'});
  const env = {...serverEnv, WORKBENCH_TEAM_CERT: cert, WORKBENCH_TEAM_KEY: key};
  proc = spawn(exe, [], {cwd: root, env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe']});
  closed = new Promise(resolve => proc.once('close', resolve));
  let errors = '';
  proc.stderr.on('data', chunk => { errors += chunk; });
  const port = await new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new Error('HTTPS 服务未就绪')), 8000);
    proc.once('error', reject);
    proc.once('close', () => reject(new Error('HTTPS 服务意外退出')));
    createInterface({input: proc.stdout}).once('line', line => {
      const match = /^workbench-team-server https:\/\/127\.0\.0\.1:(\d+)$/.exec(line);
      if (!match) reject(new Error('意外的启动信息'));
      else resolve(Number(match[1]));
    });
  });
  clearTimeout(timer);
  const ca = readFileSync(cert);
  await assert.rejects(get(http, port, '/v1/forum'));
  await assert.rejects(get(https, port, '/v1/forum'), /self.signed|certificate/i);
  const info = await get(https, port, '/v1/forum', {ca});
  assert.equal(info.status, 200);
  assert.equal(info.headers['cache-control'], 'no-store');
  assert.equal(JSON.parse(info.raw).client_id, 'test-client');
  assert.ok(!info.raw.includes(secret));
  assert.equal((await get(https, port, '/v1/snapshot', {ca})).status, 401);
  assert.equal((await get(https, port, '/v1/forum', {ca, headers: {Cookie: 'test=test'}})).status, 422);
  assert.equal((await get(https, port, '/v1/forum?debug=true', {ca})).status, 422);
  assert.ok(!errors.includes(secret));
  console.log('通过 · 临时证书可信时 HTTPS 可访问，明文、无效证书和匿名读取均被拒绝');
} finally {
  clearTimeout(timer);
  if (proc && proc.exitCode === null) proc.kill();
  if (closed) await closed;
  assert.equal(dirname(resolve(root)), resolve(tmpdir()));
  assert.match(basename(root), /^wb-team-transport-[a-z0-9_-]+$/i);
  rmSync(root, {recursive: true, force: true, maxRetries: 4, retryDelay: 100});
}
