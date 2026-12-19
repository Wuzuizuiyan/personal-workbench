// Prove that neither library nor the portable server needs desktop sources.
// Stage each crate only when its own tests are about to run. Reuse compiled
// dependencies, never a source tree, user database or running application.
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const root = mkdtempSync(join(tmpdir(), 'wb-crates-'));
const target = join(app, 'server', 'target');

function copySources(from, to) {
  mkdirSync(to, { recursive: true });
  for (const item of readdirSync(from, { withFileTypes: true })) {
    const src = join(from, item.name);
    const dest = join(to, item.name);
    if (item.isDirectory()) copySources(src, dest);
    else if (item.isFile() && item.name.endsWith('.rs')) copyFileSync(src, dest);
  }
}

function verify(name, flags = []) {
  const src = join(app, name);
  const cwd = join(root, name);
  mkdirSync(cwd);
  for (const file of ['Cargo.toml', 'Cargo.lock']) copyFileSync(join(src, file), join(cwd, file));
  for (const dir of ['src', 'tests']) {
    if (existsSync(join(src, dir))) copySources(join(src, dir), join(cwd, dir));
  }
  const opts = { cwd, windowsHide: true, encoding: 'utf8' };
  const tree = execFileSync('cargo', ['tree', '--locked', '--prefix', 'none', ...flags], opts);
  if (/^tauri(?:-| )/m.test(tree) || (name === 'workbench-core' && /^rmcp[ -]/m.test(tree))) {
    throw new Error(`${name} contains an unexpected host dependency`);
  }
  console.log(`Testing ${name} without desktop sources`);
  execFileSync('cargo', [
    'test', '--locked', '--target-dir', target, ...flags, '--', '--quiet',
  ], { ...opts, stdio: 'inherit' });
}

try {
  verify('workbench-core');
  verify('workbench-mcp');
  verify('server', ['--no-default-features']);
} finally {
  rmSync(root, { recursive: true, force: true });
}
