/**
 * D 组静态检查（D2-D13，D1 由 node --check 单独执行）：
 *  D2: api.js call('x') 与 commands.rs pub fn 双向对比
 *  D3: index.html 引用的 js/css 文件都存在
 *  D4: index.html 无内联 <script> 代码块
 *  D5: js 中 U.$('id') / getElementById('id') 在 index.html 存在（动态创建除外）
 *  D6: css 中 var(--x) 引用在 css / index.html 内联样式 / js 动态赋值中有定义
 *  D7: done/status 双写收敛——直写 todos 表 done/done_at/status 列的 UPDATE/INSERT
 *      应用层仅允许 domain/todos.rs 的 transition 统一写入。桌面操作在写事务内核对快照。
 *      白名单例外：db/seed.rs（演示数据 INSERT）、db/migrate.rs（迁移回填，含 V2 status 回填）、
 *      domain/report.rs 的 #[cfg(test)] 模块（统计口径测试的 done_at「时间旅行」夹具，
 *      属测试固件，非运行时写入路径）。
 *      不引入数据库 trigger，靠本检查 + 不变量测试双保险。
 *  D8: 命令名三方一致——commands.rs ⟷ api.js（即 D2 双向）⟷ commands-api.md
 *      （签名表首列 `命令名`，从文档侧再校一遍，防文档漏收/多收）。
 *  D9: MCP 工具名双向一致——MCP 源码（tool_router impl 的 async fn）⟷ mcp-api.md
 *      （### `工具名` 小节标题 + 工具表首列）。
 *  D10: api.js 返回对象字面量无重复键——防「同名方法定义两次、后者静默覆盖前者」
 *      （第二轮评审低-6 / A4 同类：重复键恰好在 D2 命令名维度查不出来）。
 *  D11: MCP resource 模板清单双向一致——MCP 源码（resources::templates 的
 *      ResourceTemplate::new("URI", "name")）⟷ mcp-api.md §9 表格行（URI + name 成对）。
 *  D12: 工作区依赖的脚本顺序、页面注册和共享状态写入边界。
 *  D13: 桌面参数、本人核对、团队请求和 MCP 委托矩阵。
 * 用法：node scripts/static-check.mjs
 */
import { readFileSync, readdirSync, existsSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { MCP_SOURCES, parseTools, readMcpSources } from './generate-skill-reference.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const root = resolve(__dirname, '..');
const uiDir = join(root, 'src-ui');

let passed = 0, failed = 0;
const failures = [];
const ok = (cond, name, detail = '') => {
  if (cond) { passed++; console.log(`  ✓ ${name}`); }
  else { failed++; failures.push({ name, detail }); console.error(`  ✗ ${name}${detail ? ' — ' + detail : ''}`); }
};

const walk = (dir, ext) => {
  const out = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) out.push(...walk(p, ext));
    else if (e.name.endsWith(ext)) out.push(p);
  }
  return out;
};

const jsFiles = walk(join(uiDir, 'js'), '.js');
const cssFiles = walk(join(uiDir, 'css'), '.css');
const indexHtml = readFileSync(join(uiDir, 'index.html'), 'utf8');
const apiJs = readFileSync(join(uiDir, 'js/api.js'), 'utf8');
const rustSrcDir = join(root, 'src-tauri/src');

// ---------- D2 ----------
console.log('== D2: invoke 命令名与 Rust 命令双向对比 ==');
const jsCalls = [...apiJs.matchAll(/call\('([a-z0-9_]+)'/g)].map(m => m[1]);
// 命令可见性：扫描**全部实际注册的** #[tauri::command]（含 async、含 commands.rs 之外的模块），
// 不再只看 commands.rs。属性行后 8 行内找 fn，避免跨函数误匹配。
const rustFns = [];
const retiredImports = [];
for (const f of walk(rustSrcDir, '.rs')) {
  const source = readFileSync(f, 'utf8');
  if (/\bpi::(?:commands|revision|maintenance)\b/.test(source)) retiredImports.push(f);
  const lines = source.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].trim() !== '#[tauri::command]') continue;
    for (let j = i + 1; j < Math.min(i + 8, lines.length); j++) {
      const m = lines[j].match(/^\s*(?:pub\s+)?(?:async\s+)?fn\s+([a-z0-9_]+)\s*\(/);
      if (m) { rustFns.push(m[1]); break; }
      if (/^\s*(?:pub\s+)?(?:struct|enum|impl|mod)\b/.test(lines[j])) break;
    }
  }
}
const libSrc = readFileSync(join(rustSrcDir, 'lib.rs'), 'utf8');
const handlerStart = libSrc.indexOf('generate_handler![');
const handlerEnd = handlerStart < 0 ? -1 : libSrc.indexOf('])', handlerStart);
const handlerSource = handlerStart < 0 || handlerEnd < 0 ? '' : libSrc.slice(handlerStart, handlerEnd);
const registered = new Set(
  [...handlerSource.matchAll(/::([a-z0-9_]+)\s*,/g)].map((m) => m[1]),
);
// 历史助理仍兼容旧数据，主窗口的命令注册必须独立于旧宿主。
ok(!/\bpi\s*::/.test(handlerSource), '主窗口命令不从历史助理模块注册');
ok(retiredImports.length === 0, '窗口、变更序号和维护锁不再经由 pi 引用', retiredImports.join(', '));
const jsSet = new Set(jsCalls), rustSet = new Set(rustFns);
const declaredOnly = [...rustSet].filter((x) => !registered.has(x));
ok(declaredOnly.length === 0, 'Rust 命令声明均已注册到 invoke_handler', declaredOnly.join(', '));
const jsOnly = [...jsSet].filter(x => !rustSet.has(x));
const rustOnly = [...registered].filter(x => !jsSet.has(x));
ok(jsOnly.length === 0, '前端 call() 的命令在 Rust 均存在', jsOnly.join(', '));
ok(rustOnly.length === 0, 'Rust 命令在前端 api.js 均有封装', rustOnly.join(', '));

// ---------- D3 ----------
console.log('== D3: index.html 引用资源存在性 ==');
const refs = [
  ...[...indexHtml.matchAll(/<script[^>]+src="([^"]+)"/g)].map(m => m[1]),
  ...[...indexHtml.matchAll(/<link[^>]+href="([^"]+)"/g)].map(m => m[1]),
];
for (const r of refs) {
  ok(existsSync(join(uiDir, r)), `资源存在 ${r}`);
}

// ---------- D4 ----------
console.log('== D4: 无内联 <script> 代码块 ==');
const scriptTags = [...indexHtml.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)];
const inlineBlocks = scriptTags.filter(m => !/\bsrc\s*=/.test(m[1]) && m[2].trim().length > 0);
ok(inlineBlocks.length === 0, 'index.html 无内联 <script> 代码块',
  inlineBlocks.length ? `发现 ${inlineBlocks.length} 处内联脚本` : '');

// ---------- D5 ----------
console.log('== D5: DOM id 引用一致性 ==');
// index.html 中的静态 id
const htmlIds = new Set([...indexHtml.matchAll(/\bid="([^"]+)"/g)].map(m => m[1]));
// js 中动态创建的 id（.id = 'x'、id="x"/id='x' 出现在 innerHTML 字符串、U.el 等）
const allJs = jsFiles.map(f => readFileSync(f, 'utf8')).join('\n');
const dynamicIds = new Set();
for (const m of allJs.matchAll(/\.id\s*=\s*'([^']+)'/g)) dynamicIds.add(m[1]);
for (const m of allJs.matchAll(/\bid=\\?"([^"\\]+)"/g)) dynamicIds.add(m[1]);
for (const m of allJs.matchAll(/\bid='([^']+)'/g)) dynamicIds.add(m[1]);
// querySelector('#x') 也算引用
const refIds = new Set();
for (const m of allJs.matchAll(/U\.\$\('([^']+)'\)/g)) refIds.add(m[1]);
for (const m of allJs.matchAll(/getElementById\('([^']+)'\)/g)) refIds.add(m[1]);
for (const m of allJs.matchAll(/getElementById\("([^"]+)"\)/g)) refIds.add(m[1]);
for (const m of allJs.matchAll(/querySelector\('#([a-zA-Z0-9_-]+)'\)/g)) refIds.add(m[1]);
let missing = [], dynamic = [];
for (const id of refIds) {
  if (htmlIds.has(id)) continue;
  if (dynamicIds.has(id)) dynamic.push(id);
  else missing.push(id);
}
if (dynamic.length) console.log(`  · 动态创建（js 内生成，视为合理）：${[...new Set(dynamic)].join(', ')}`);
ok(missing.length === 0, `U.$/getElementById 引用的 id 均存在（共 ${refIds.size} 个引用）`,
  missing.join(', '));

// ---------- D6 ----------
console.log('== D6: CSS 变量引用均有定义 ==');
const allCss = cssFiles.map(f => readFileSync(f, 'utf8')).join('\n');
const defined = new Set(
  [...(allCss + '\n' + indexHtml + '\n' + allJs).matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map(m => m[1]));
const used = new Set([...allCss.matchAll(/var\((--[a-zA-Z0-9-]+)/g)].map(m => m[1]));
const undef = [...used].filter(v => !defined.has(v));
ok(undef.length === 0, `var(--x) 引用共 ${used.size} 个，均已定义`, undef.join(', '));

// ---------- D7 ----------
console.log('== D7: done/status 双写收敛（transition 单一写入点） ==');
const rustRoots = ['src-tauri/src', 'workbench-core/src', 'workbench-mcp/src', 'server/src'];
// 整文件白名单：seed.rs 演示数据 INSERT、migrate.rs 迁移回填（含 V2 status 回填），二者非运行时写入路径
const D7_WHITELIST = ['src-tauri/src/db/seed.rs', 'workbench-core/src/db/migrate.rs'];
// report.rs 仅豁免 #[cfg(test)] 模块：统计口径测试的 done_at「时间旅行」夹具（测试固件，非运行时写入路径）
const D7_TEST_ONLY = ['workbench-core/src/domain/report.rs'];
// 判定「语句写入了 done/done_at/status 列」：SET 子句的 `col=` 或 INSERT 列名单的 `col,` / `col)`
const D7_COL_RE = /(?:\bdone_at\b|\bdone\b|\bstatus\b)\s*[=,)]/;
// 提取 SQL 语句：从 UPDATE todos / INSERT INTO todos 起，到语句结束（; 或字符串收尾 "）
const D7_STMT_RE = /(?:UPDATE\s+todos\b|INSERT\s+INTO\s+todos\b)[^";]*/gs;

/** 定位 src 中若干函数的字符区间（本代码库函数体以行首 `}` 收尾） */
function fnSpans(src, names) {
  return names.map((name) => {
    const m = src.match(new RegExp(`^(?:pub(?:\\(crate\\))? )?fn ${name}\\s*\\(`,'m'));
    if (!m || m.index === undefined) return null;
    const end = src.indexOf('\n}', m.index);
    return [m.index, end === -1 ? src.length : end + 2];
  }).filter(Boolean);
}

const d7Violations = [];
for (const f of rustRoots.flatMap(dir => walk(join(root, dir), '.rs'))) {
  const rel = f.slice(root.length + 1).split(/[\\/]/).join('/');
  if (D7_WHITELIST.includes(rel)) continue;
  const src = readFileSync(f, 'utf8');
  let allowed = rel === 'workbench-core/src/domain/todos.rs' ? fnSpans(src, ['transition']) : [];
  if (D7_TEST_ONLY.includes(rel)) {
    // 测试模块区间：从 #[cfg(test)] 到文件末尾
    const t = src.indexOf('#[cfg(test)]');
    if (t !== -1) allowed = [...allowed, [t, src.length]];
  }
  for (const m of src.matchAll(D7_STMT_RE)) {
    const stmt = m[0];
    if (!D7_COL_RE.test(stmt)) continue; // 只写 title/start_date/deleted 等的语句合法
    const inAllowedFn = allowed.some(([s, e]) => m.index >= s && m.index < e);
    if (!inAllowedFn) {
      d7Violations.push(`${rel}: ${stmt.replace(/\s+/g, ' ').trim().slice(0, 90)}`);
    }
  }
}
ok(d7Violations.length === 0, '直写 todos done/done_at/status 的 SQL 仅存在于 transition（seed/migrate 白名单豁免）',
  d7Violations.join(' | '));

// ---------- D8 ----------
console.log('== D8: 命令名三方一致（commands.rs ⟷ api.js ⟷ commands-api.md） ==');
const commandsMd = readFileSync(join(root, 'docs/reference/commands-api.md'), 'utf8');
// 签名表首列：| `命令名` | …（分组索引表首列是中文组名，不匹配本模式）
const mdCmdSet = new Set(
  [...commandsMd.matchAll(/^\| `([a-z0-9_]+)` \|/gm)].map(m => m[1]));
const cmdOnlyInMd = [...mdCmdSet].filter(x => !rustSet.has(x));
const cmdMissingInMd = [...rustSet].filter(x => !mdCmdSet.has(x));
ok(cmdOnlyInMd.length === 0, 'commands-api.md 中的命令在 Rust 均存在', cmdOnlyInMd.join(', '));
ok(cmdMissingInMd.length === 0, 'Rust 命令在 commands-api.md 均有签名文档', cmdMissingInMd.join(', '));
ok(mdCmdSet.size === rustSet.size && rustSet.size === jsSet.size,
  `命令数三方一致：rust=${registered.size} / api.js=${jsSet.size} / md=${mdCmdSet.size}`);

// ---------- D9 ----------
console.log('== D9: MCP 工具名双向一致（MCP 源码 ⟷ mcp-api.md） ==');
const mcpRs = readMcpSources(resolve(root, '..'));
const mcpApiMd = readFileSync(join(root, 'docs/reference/mcp-api.md'), 'utf8');
const rustToolSet = new Set(parseTools(mcpRs).map(t => t.name));
// Fail if a newly split Rust file would not be read by the reference generator.
const knownSources = new Set(MCP_SOURCES.map(rel => resolve(root, '..', rel)));
const omitted = rustRoots.flatMap(dir => walk(join(root, dir), '.rs'))
  .filter(file => !knownSources.has(file) && /^\s*#\[\s*tool\b|ResourceTemplate::new\(/m.test(readFileSync(file, 'utf8')));
ok(!omitted.length, '工具和资源声明全都参与接口参考生成', omitted.join(', '));
// 文档侧：### `工具名` 小节 + 工具表首列 | `工具名` |
const mdToolSet = new Set([
  ...[...mcpApiMd.matchAll(/^### `([a-z0-9_]+)`/gm)].map(m => m[1]),
  ...[...mcpApiMd.matchAll(/^\| `([a-z0-9_]+)` \|/gm)].map(m => m[1]),
]);
const toolOnlyInMd = [...mdToolSet].filter(x => !rustToolSet.has(x));
const toolMissingInMd = [...rustToolSet].filter(x => !mdToolSet.has(x));
ok(toolOnlyInMd.length === 0, 'mcp-api.md 中的工具在 MCP 源码中均存在', toolOnlyInMd.join(', '));
ok(toolMissingInMd.length === 0, 'MCP 源码 工具在 mcp-api.md 均有文档', toolMissingInMd.join(', '));
ok(mdToolSet.size === rustToolSet.size, `MCP 工具数两侧一致：rust=${rustToolSet.size} / md=${mdToolSet.size}`);

// ---------- D10 ----------
console.log('== D10: api.js 返回对象无重复键 ==');
// 第二轮评审低-6 / A4 同类：同一对象字面量里同名方法定义两次，后者静默覆盖前者，
// 且重复键恰好都在 D2 命令名维度上「合法」，命令名双向对比查不出来。
const apiKeyRe = /^ {4}([A-Za-z_$][\w$]*)\s*:/gm;
const apiKeys = [...apiJs.matchAll(apiKeyRe)].map((m) => m[1]);
const seenKeys = new Set(), dupKeys = new Set();
for (const k of apiKeys) { if (seenKeys.has(k)) dupKeys.add(k); seenKeys.add(k); }
ok(dupKeys.size === 0, `api.js 对象键共 ${apiKeys.length} 个、无重复`, [...dupKeys].join(', '));

// ---------- D11 ----------
console.log('== D11: MCP resource 模板清单双向一致（MCP 源码 ⟷ mcp-api.md §9） ==');
// 按 URI 和模板名成对校验，避免漏掉同一 URI 的改名。
const rustTplSet = new Set(
  [...mcpRs.matchAll(/ResourceTemplate::new\(\s*"([^"]+)",\s*"([^"]+)"\s*\)/g)]
    .map(m => `${m[1]}|${m[2]}`));
const tplSection = mcpApiMd.slice(
  mcpApiMd.indexOf('## 9. Resource 模板'),
  mcpApiMd.indexOf('## 10.'),
);
const mdTplSet = new Set(
  [...tplSection.matchAll(/^\| `([^`]+)` \| `([^`]+)` \|/gm)].map(m => `${m[1]}|${m[2]}`));
const tplOnlyInMd = [...mdTplSet].filter(x => !rustTplSet.has(x));
const tplMissingInMd = [...rustTplSet].filter(x => !mdTplSet.has(x));
ok(tplOnlyInMd.length === 0, 'mcp-api.md §9 中的 resource 模板在 MCP 源码中均存在', tplOnlyInMd.join(', '));
ok(tplMissingInMd.length === 0, 'MCP 源码的 resource 模板在 mcp-api.md §9 均有文档', tplMissingInMd.join(', '));
ok(mdTplSet.size === rustTplSet.size, `resource 模板数两侧一致：rust=${rustTplSet.size} / md=${mdTplSet.size}`);

// ---------- D12 ----------
console.log('== D12: 工作区与页面的边界 ==');
const scripts = refs.filter(ref => ref.endsWith('.js'));
const host = scripts.indexOf('js/app.js');
const models = ['util', 'api', 'revision', 'workspace', 'catalog'];
ok(host !== -1 && models.every(name => {
  const index = scripts.indexOf('js/' + name + '.js');
  return index !== -1 && index < host;
}), '工具、接口和状态模型在应用外壳之前加载');
const viewFiles = scripts.filter(ref => ref.startsWith('js/views/'));
ok(viewFiles.length > 0 && viewFiles.every(ref => scripts.indexOf(ref) > host),
  '所有页面在应用外壳之后注册');
const legacyState = /\bApp\s*(?:(?:\?\.|\.)\s*(?:state|pages)\b|(?:\?\.)?\s*\[\s*['"](?:state|pages)['"]\s*\])/;
const violations = jsFiles.filter(file => legacyState.test(readFileSync(file, 'utf8')));
ok(!violations.length, '正式脚本不再通过 App.state 或 App.pages 共享写接口', violations.join(', '));
const pageGlobals = viewFiles.filter(ref =>
  /\b(?:createWorkspace|createCatalog)\s*\(|\bViews\.\w+\s*=(?!=)/.test(readFileSync(join(uiDir, ref), 'utf8')));
ok(!pageGlobals.length, '页面由应用外壳注册，不另建目录或工作区', pageGlobals.join(', '));

console.log('== D13: 桌面和团队操作与 MCP 逐项对照 ==');
try {
  await import('./mcp-parity.mjs');
  ok(true, '命令、参数、核对分支和团队委托范围均已登记');
} catch (e) {
  ok(false, '桌面与 MCP 覆盖不一致', e.message);
}
console.log(`\nD2-D13 结果：${passed} 通过，${failed} 失败`);
process.exitCode = failed ? 1 : 0;
