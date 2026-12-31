// pre-push 校验 Git 对象。以首次公开版本为边界，不允许混入其他根提交或未审阅路径。
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync, mkdirSync, mkdtempSync, copyFileSync, readdirSync } from 'node:fs';
import { join, resolve, dirname } from 'node:path';
import { pathToFileURL } from 'node:url';
import { root, requireSafe, checkText, checkContent, digest, regular, verifyInputs, verifyInstaller, assetDigest } from './release-guard.mjs';

import { debName, verifyDeb } from './linux-deb.mjs';

const base = 'a17dd0cad33070e9035006183060e677e072bacf';
const repo = 'Wuzuizuiyan/personal-workbench';
const opts = {cwd:root, windowsHide:true, maxBuffer:64*1024*1024};
const git = (...args) => execFileSync('git',['--no-replace-objects',...args],opts).toString().trimEnd();
const head = () => git('rev-parse','HEAD');
const validId = id => /^[a-f0-9]{40}$/.test(id);
const pluginFiles = {
  workflow: [
    'manifest.json', 'README.md', 'cli.mjs', 'stdio.mjs',
    'entry.mjs', 'options.mjs', 'record.mjs', 'rules.mjs', 'context.mjs',
    'workflow.mjs', 'view.mjs', 'decisions.mjs', 'decision-followup.mjs', 'proposal.mjs', 'runs.mjs',
    'direction.mjs', 'agreement.mjs', 'collaboration.mjs', 'methods.mjs', 'method-panel.mjs',
    'steps.mjs', 'program.mjs', 'transitions.mjs', 'instances.mjs', 'launcher.mjs',
    'assessment.mjs', 'quality.mjs', 'audit.mjs', 'index.html', 'flows.json', '工作台协作.md', '组合执行.md',
  ],
  library: [
    'manifest.json', 'README.md', 'entry.mjs', 'guide.md', 'index.html',
  ],
  retrospective: [
    'manifest.json', 'README.md', 'entry.mjs', 'evidence.mjs', 'review.mjs',
    'view.mjs', 'changes.mjs', 'skill.mjs', 'effects.mjs', 'scope.mjs', 'outcomes.mjs', 'guide.md', 'index.html',
  ],
};
const kitFiles = [
  'plugins/author-kit/README.md',
  'app/docs/reference/plugin-extensions.md',
  'app/docs/reference/mcp-api.md',
  ...pluginFiles.library.map(name=>'plugins/library/'+name),
];
const pluginPaths = key=>pluginFiles[key].map(name=>'plugins/'+key+'/'+name);
const workflowImages = new Map([
  ['plugins/workflow/images/library.png','918de49cd1f5b5491b929165dceb28ebfbcef76c1135bd18c2a91a9034add72c'],
  ['plugins/workflow/images/project.png','ec31ec8253544ccbb2ebd11519c3de0b68dc40b9fd7d394f50c66aca6b53ee3d'],
]);
const approvedAdditions = [
  // 0.9.1 桌面与 MCP 对照、限定许可、插件升级和隔离测试。
  'app/docs/reference/mcp-parity.md',
  'app/scripts/mcp-parity.mjs',
  'app/scripts/team-home-linked-test.mjs',
  'app/scripts/team-home-ui-test.mjs',
  'app/scripts/update-pair-test.mjs',
  'app/src-tauri/src/desktop/grant.rs',
  'app/src-tauri/src/mcp/extensions/update_tests.rs',
  'app/src-tauri/src/updater/install.rs',
  'app/src-tauri/src/updater/install_tests.rs',
  // 0.9.0 文件重选、报告保护与同步恢复。
  'app/src-tauri/src/commands/reselect.rs',
  'app/src-tauri/src/export/markdown/managed.rs',
  'app/src-tauri/src/sync/recovery.rs',
  // 团队服务 V5 迁移、合成看板与方法版本测试。
  'app/team-server/src/v5.sql',
  'app/scripts/team-board-ui-test.mjs',
  'plugins/workflow/test/method-versions.test.mjs',
  // 桌面更新与离线测试。
  'app/src-tauri/src/updater.rs',
  'app/src-tauri/src/updater/download.rs',
  'app/src-tauri/src/updater/releases.rs',
  'app/src-tauri/src/updater/tests.rs',
  'app/src-tauri/src/startup_linux.rs', 'app/scripts/linux-deb.mjs',
  // 0.8.0 团队共享计划、成员视图与合成测试。
  'app/scripts/team-overview-demo.html',
  'app/src-ui/js/team-overview.js',
  'app/src-ui/css/team-overview.css',
  'app/scripts/team-overview-demo-test.mjs',
  'app/team-server/src/v4.sql',
  'app/team-server/src/planning.rs',
  'app/scripts/team-overview-service-test.mjs',
  'app/src-ui/js/team-planning.js',
  'app/scripts/team-overview-ui-test.mjs',
  'app/scripts/team-overview-linked-test.mjs',
  'app/scripts/team-overview-recovery-test.mjs',
  'app/src-tauri/src/mcp/handoff.rs',
  'app/scripts/workflow-package.ps1',
  ...pluginPaths('workflow'), ...pluginPaths('library'), ...pluginPaths('retrospective'),
  ...workflowImages.keys(), 'plugins/README.md', 'plugins/author-kit/README.md',
  'plugins/workflow/test/collaboration.mjs',
  // 0.7.0 通用团队服务、决定行动、桌面入口及合成测试。
  'app/docs/reference/team-api.md',
  'app/docs/reference/team-materials.md',
  'app/docs/reference/team-service.md',
  'app/scripts/decision-actions-test.mjs',
  'app/scripts/decision-actions-ui.mjs',
  'app/scripts/team-connection-test.mjs',
  'app/scripts/team-decision-application-test.mjs',
  'app/scripts/team-desktop-fixture.mjs',
  'app/scripts/team-desktop-test.mjs',
  'app/scripts/team-fixture.mjs',
  'app/scripts/team-fixture.test.mjs',
  'app/scripts/team-materials-client-test.mjs',
  'app/scripts/team-materials-retry-test.mjs',
  'app/scripts/team-materials-test.mjs',
  'app/scripts/team-materials-ui-test.mjs',
  'app/scripts/team-page-fixture.mjs',
  'app/scripts/team-personal-fixture.mjs',
  'app/scripts/team-personal-test.mjs',
  'app/scripts/team-personal-ui-test.mjs',
  'app/scripts/team-service-test.mjs',
  'app/scripts/team-trial-fixture.mjs',
  'app/scripts/team-trial-owner.mjs',
  'app/scripts/team-trial-test.mjs',
  'app/scripts/team-ui-test.mjs',
  'app/src-tauri/src/team/agent.rs',
  'app/src-tauri/src/team/bridge.rs',
  'app/src-tauri/src/team/delegations.rs',
  'app/src-tauri/src/team/files.rs',
  'app/src-tauri/src/team/mod.rs',
  'app/src-tauri/src/team/network.rs',
  'app/src-tauri/src/team/personal.rs',
  'app/src-tauri/src/team/portal.rs',
  'app/src-tauri/src/team/private.rs',
  'app/src-tauri/src/team/private_tests.rs',
  'app/src-tauri/src/team/vault.rs',
  'app/src-ui/css/team.css',
  'app/src-ui/js/decision-actions.js',
  'app/src-ui/js/team-decisions.js',
  'app/src-ui/js/team-materials.js',
  'app/src-ui/js/team-personal.js',
  'app/src-ui/js/team.js',
  'app/src-ui/js/views/team.js',
  'app/team-server/Cargo.lock',
  'app/team-server/Cargo.toml',
  'app/team-server/receipt-test.mjs',
  'app/team-server/src/db.rs',
  'app/team-server/src/decisions.rs',
  'app/team-server/src/delegation.rs',
  'app/team-server/src/forum.rs',
  'app/team-server/src/main.rs',
  'app/team-server/src/materials.rs',
  'app/team-server/src/projects.rs',
  'app/team-server/src/tests.rs',
  'app/team-server/src/v3.sql',
  'app/team-server/transport-test.mjs',
  'app/workbench-core/src/domain/decisions/followup.rs',
  'app/workbench-core/src/domain/decisions/followup_tests.rs',
  'plugins/workflow/test/acceptance-basis.mjs',
  'plugins/workflow/test/agreement-edges.mjs',
  'plugins/workflow/test/agreement.mjs',
  'plugins/workflow/test/decision-actions.mjs',
  'plugins/workflow/test/doctor.test.mjs',
  'plugins/workflow/test/isolated.mjs',
  'plugins/workflow/test/run-client.mjs',
  'plugins/workflow/test/routing.mjs',
  'plugins/workflow/test/routing.test.mjs',
  // 0.6.0 受复核的工作空间、执行接续、能力发现和插件数据模块。
  'app/src-tauri/src/commands/workspace.rs',
  'app/src-tauri/src/mcp/extensions/contract.rs',
  'app/src-tauri/src/mcp/extensions/data.rs',
  'app/src-tauri/src/mcp/extensions/discovery.rs',
  'app/src-tauri/src/mcp/extensions/exchange.rs',
  'app/src-tauri/src/mcp/extensions/method_tests.rs',
  'app/src-tauri/src/mcp/extensions/procedure_tests.rs',
  'app/src-tauri/src/mcp/extensions/retrospective_tests.rs',
  'app/src-tauri/src/mcp/extensions/workspace_tests.rs',
  'app/src-ui/css/runs.css',
  'app/src-ui/js/runs.js',
  'app/src-ui/js/plugin-actions.js',
  'app/workbench-core/src/domain/catalog/index.rs',
  'app/workbench-core/src/domain/catalog/links.rs',
  'app/workbench-core/src/domain/catalog/lookup.rs',
  'app/workbench-core/src/domain/catalog/mod.rs',
  'app/workbench-core/src/domain/catalog/model.rs',
  'app/workbench-core/src/domain/catalog/register.rs',
  'app/workbench-core/src/domain/catalog/tests.rs',
  'app/workbench-core/src/domain/plugin_data/mod.rs',
  'app/workbench-core/src/domain/plugin_data/receipts.rs',
  'app/workbench-core/src/domain/plugin_data/records.rs',
  'app/workbench-core/src/domain/plugin_data/tests.rs',
  'app/workbench-core/src/domain/runs/mod.rs',
  'app/workbench-core/src/domain/runs/model.rs',
  'app/workbench-core/src/domain/runs/read.rs',
  'app/workbench-core/src/domain/runs/tests.rs',
  'app/workbench-core/src/domain/runs/write.rs',
  'app/workbench-mcp/src/workspace.rs',
  // 本机 MCP 的操作目录和主窗口确认请求，不含运行时申请或回执。
  'app/src-tauri/src/mcp/operations.rs',
  'app/src-tauri/src/mcp/review.rs',
  // 0.5.0 桌面插件扩展。每份文件都按公开源码检查路径、全文和历史。
  'app/docs/reference/plugin-extensions.md',
  'app/scripts/plugin-extension-test.mjs',
  'app/src-tauri/src/mcp/extensions/mod.rs',
  'app/src-tauri/src/mcp/extensions/package.rs',
  'app/src-tauri/src/mcp/extensions/runtime.rs',
  'app/src-tauri/src/mcp/extensions/settings.rs',
  'app/src-tauri/src/mcp/extensions/tests.rs',
  'app/workbench-mcp/src/tools/plugin_port.rs',
  'app/scripts/release-guard.mjs','app/scripts/release-assets.json',
  'app/scripts/publish-check.mjs','app/scripts/release-guard.test.mjs',
  'app/docs/reference/release.md',
];
// 0.4.0 首次提交的新增文件须与已审阅的路径和内容同时匹配。
// 用户配置、部署工具、实际环境验收脚本都不在此列表中。
const reviewed040 = new Set([
  'app/docs/reference/self-hosting.md',
  'app/scripts/revision-test.mjs',
  'app/scripts/workspace-test.mjs',
  'app/scripts/test-shared-rust.mjs',
  'app/src-ui/css/context-menu.css',
  'app/src-ui/css/sync.css',
  'app/src-ui/js/catalog.js',
  'app/src-ui/js/context-menu.js',
  'app/src-ui/js/revision.js',
  'app/src-ui/js/sync.js',
  'app/src-ui/js/workspace.js',
  'app/src-tauri/src/commands/materials.rs',
  'app/src-tauri/src/db/maintenance.rs',
  'app/src-tauri/src/db/revision.rs',
  'app/src-tauri/src/desktop.rs',
  'app/src-tauri/src/export/markdown/refresh.rs',
  'app/src-tauri/src/mcp/tests.rs',
  'app/src-tauri/src/sync/engine.rs',
  'app/src-tauri/src/sync/file_origin.rs',
  'app/src-tauri/src/sync/mod.rs',
  'app/src-tauri/src/sync/network.rs',
  'app/src-tauri/src/sync/pairing.rs',
  'app/src-tauri/src/sync/reconcile.rs',
  'app/src-tauri/src/sync/tests.rs',
  'app/src-tauri/src/sync/tests/file_origin.rs',
  'app/src-tauri/src/sync/tests/ownership.rs',
  'app/src-tauri/src/sync/tests/pairing.rs',
  'app/workbench-core/Cargo.toml',
  'app/workbench-core/Cargo.lock',
  'app/workbench-core/src/lib.rs',
  'app/workbench-core/src/db/clock.rs',
  'app/workbench-core/src/db/context.rs',
  'app/workbench-core/src/db/migrate.rs',
  'app/workbench-core/src/db/mod.rs',
  'app/workbench-core/src/domain/boards.rs',
  'app/workbench-core/src/domain/decisions.rs',
  'app/workbench-core/src/domain/event_stream.rs',
  'app/workbench-core/src/domain/links.rs',
  'app/workbench-core/src/domain/milestones.rs',
  'app/workbench-core/src/domain/mod.rs',
  'app/workbench-core/src/domain/model.rs',
  'app/workbench-core/src/domain/overview.rs',
  'app/workbench-core/src/domain/period.rs',
  'app/workbench-core/src/domain/projects.rs',
  'app/workbench-core/src/domain/quick_notes.rs',
  'app/workbench-core/src/domain/relations.rs',
  'app/workbench-core/src/domain/report.rs',
  'app/workbench-core/src/domain/todos.rs',
  'app/workbench-core/src/domain/todos/focus.rs',
  'app/workbench-core/src/domain/todos/ordering.rs',
  'app/workbench-core/src/domain/todos/query.rs',
  'app/workbench-core/src/markdown.rs',
  'app/workbench-core/src/records.rs',
  'app/workbench-core/src/records/protocol_v1.rs',
  'app/workbench-mcp/Cargo.toml',
  'app/workbench-mcp/Cargo.lock',
  'app/workbench-mcp/src/lib.rs',
  'app/workbench-mcp/src/params.rs',
  'app/workbench-mcp/src/resources.rs',
  'app/workbench-mcp/src/tools.rs',
  'app/server/Cargo.toml',
  'app/server/Cargo.lock',
  'app/server/src/admin.rs',
  'app/server/src/api.rs',
  'app/server/src/approved.rs',
  'app/server/src/db.rs',
  'app/server/src/lib.rs',
  'app/server/src/main.rs',
  'app/server/src/mcp.rs',
  'app/server/src/store.rs',
  'app/server/src/tool_tx.rs',
  'app/server/src/transfer.rs',
  'app/server/tests/independent.py',
  'app/server/tests/resilience.rs',
  'app/server/tests/tool_policy.rs',
]);
const reviewed040Hash = '54469105d3f3908edae3cca017ba73079b16adeeb6ffc4096bc5ce04be94603e';
function verifyFirst040(tree) {
  const files = tree.filter(f => reviewed040.has(f.name));
  if (!files.length) return false;
  const bytes = readBlobs([...new Set(files.map(f => f.id))]);
  const entries = files.map(({name, id}) => {
    const text = bytes.get(id).toString('utf8').replace(/\r\n/g, '\n');
    return name + ' ' + digest(Buffer.from(text));
  });
  requireSafe(files.length === reviewed040.size &&
    digest(Buffer.from(entries.sort().join('\n'))) === reviewed040Hash,
    '新增文件与 0.4.0 已复核源码不一致');
  return true;
}
export function validatePath(name, allowed) {
  requireSafe(allowed.has(name) && !/(?:^|\/)(?:\.env(?:\.|$)|\.git(?:\/|$)|\.codex\/|[.]workbuddy\/|[.]kimi-code\/|AGENTS?(?:\.override)?\.md$|MEMORY\.md$|mcp\.json$)|^skills\/|\.(?:db|sqlite3?|log|key|pem|pfx|pdb|exe|zip)$/i.test(name),
    '非公开清单路径 ' + name);
}
function readTree(ref) {
  return git('ls-tree','-rz',ref).split('\0').filter(Boolean).map(line=>{
    const m = /^100(?:644|755) blob ([a-f0-9]{40})\t([^\r\n\t]+)$/.exec(line);
    requireSafe(m, '禁止链接、子模块或特殊文件名');
    return { id:m[1], name:m[2] };
  });
}
function readBlobs(ids) {
  const map = new Map();
  if (!ids.length) return map;
  const raw = execFileSync('git',['--no-replace-objects','cat-file','--batch'],{...opts,input:ids.join('\n')+'\n'});
  let pos=0;
  for(const id of ids) {
    const end=raw.indexOf(10,pos);
    const [hash,type,size]=raw.toString('ascii',pos,end).split(' ');
    requireSafe(end>pos && hash===id && type==='blob' && Number(size)<=16*1024*1024, '对象异常或文件过大');
    pos=end+1;
    map.set(id,raw.subarray(pos,pos+Number(size)));
    pos+=Number(size)+1;
  }
  return map;
}
function checkMetadata(id) {
  const data = git('cat-file','-p',id);
  checkText('提交或标签说明',data);
  const authors = data.split('\n\n')[0].split('\n').filter(l=>/^(author|committer|tagger) /.test(l));
  for (const a of authors) requireSafe(/<[^<>\s]+@(?:users\.noreply\.github\.com|noreply\.github\.com)>/.test(a), '请为公开提交使用 GitHub 隐私邮箱');
}
export function verifyHistory(refs) {
  requireSafe(git('rev-parse','--is-shallow-repository')==='false', '请在完整公开仓库中核对历史');
  const tips = [];
  for(const ref of refs) {
    requireSafe(validId(ref), '无效提交');
    let id = ref;
    while(git('cat-file','-t',id)==='tag') {
      checkMetadata(id);
      id = git('cat-file','-p',id).split('\n')[0].slice(7);
      requireSafe(validId(id),'未知标签对象');
    }
    requireSafe(git('cat-file','-t',id)==='commit','只能推送提交及其标签');
    tips.push(id);
  }
  if (!tips.length) return;
  const rows = git('rev-list','--reverse','--parents',...tips).split('\n');
  requireSafe(rows.filter(r=>!r.includes(' ')).join()===base,'请使用独立的公开仓库，禁止上传开发历史');
  const original = readTree(base);
  const allowed = new Set([...original.map(x=>x.name), ...approvedAdditions, ...reviewed040]);
  const binary = new Map(original.filter(x=>/\.(png|ico)$/.test(x.name)).map(x=>[x.name,x.id]));
  const contains040 = new Set();
  const checked = new Set();
  const assetHashes = new Map();
  for(const row of rows) {
    const [id, ...parents] = row.split(' ');
    if(id===base) continue;
    checkMetadata(id);
    const tree = readTree(id);
    if (parents.some(p => contains040.has(p)) || verifyFirst040(tree)) contains040.add(id);
    const changed = tree.filter(f=>!checked.has(f.name+'@'+f.id));
    for(const {name,id:blob} of changed) {
      validatePath(name, allowed);
      if(binary.has(name)) requireSafe(binary.get(name)===blob, '图片已更改，须先人工检查像素、元数据和来源 ' + name);
    }
    const blobs = readBlobs([...new Set(changed.map(f=>f.id))]);
    for(const f of changed) {
      checkContent(f.name,blobs.get(f.id));
      if(workflowImages.has(f.name)) requireSafe(digest(blobs.get(f.id))===workflowImages.get(f.name),'插件说明图与人工复核版本不符');
      assetHashes.set(f.id, assetDigest(f.name,blobs.get(f.id)));
      checked.add(f.name+'@'+f.id);
    }
    // 首次引入检查前的过渡提交也会查路径、正文和元数据。
    if (id !== '4958617aa30ab5e5d5b25e3aedf20278a444ba9f') {
      const byPath = new Map(tree.map(f => [f.name,f.id]));
      const policy = byPath.get('app/scripts/release-assets.json');
      requireSafe(policy, '提交缺少发行清单');
      const digests = JSON.parse(readBlobs([policy]).get(policy));
      const embedded = tree.filter(f=>/^app\/(?:templates|src-ui|generated|src-tauri\/(?:icons|capabilities))\/|^plugins\/hello-world\/|^app\/src-tauri\/(?:tauri\.conf\.json|build\.rs)$/.test(f.name));
      requireSafe(embedded.length === Object.keys(digests).length && embedded.length>0, '提交资源数量与清单不符');
      for(const f of embedded) requireSafe(assetHashes.get(f.id)===digests[f.name], '提交含未经复核资源 '+f.name);
    }
  }
  console.log('公开历史检查通过，新增提交数',rows.length-1);
}
function remoteSlug(url) {
  const m=/^(?:https:\/\/github\.com\/|git@github\.com:)([\w.-]+\/[\w.-]+?)\s*(?:\.git)?$/i.exec(url);
  requireSafe(m, '仅允许已登记的 GitHub 仓库地址');
  return m[1];
}
function checkDestination(url) {
  requireSafe(remoteSlug(url).toLowerCase()===repo.toLowerCase(),'目标不是登记的公开仓库');
}
export function pushTips(stdin) {
  const tips = [];
  for (const row of stdin.trim().split(/\r?\n/).filter(Boolean)) {
    const parts = row.split(' ');
    requireSafe(parts.length===4 && validId(parts[1]) && validId(parts[3]),'无法解析待推送引用');
    checkText('分支或标签',parts[2]);
    requireSafe(/^refs\/(heads|tags)\//.test(parts[2]),'只允许上传分支和标签');
    if (!/^0+$/.test(parts[1])) tips.push(parts[1]);
  }
  return tips;
}
function installHook() {
  const configured = spawnSync('git',['config','--get','core.hooksPath'],opts);
  requireSafe(configured.status===1,'已配置其他钩子目录，请先合并检查，保留原钩子');
  const dir = resolve(root,git('rev-parse','--git-path','hooks'));
  const hook = join(dir,'pre-push');
  const remote = remoteSlug(git('remote','get-url','--push','origin'));
  const mode = remote.toLowerCase()===repo.toLowerCase() ? 'pre-push' : 'private-push ' + remote;
  const script = '#!/bin/sh\nset -eu\nexec node app/scripts/publish-check.mjs '+mode+' "$2"\n';
  mkdirSync(dir,{recursive:true});
  if(existsSync(hook)) requireSafe(regular(hook).toString()===script, '已有其他 pre-push，未覆盖');
  else writeFileSync(hook,script,{flag:'wx',mode:0o755});
  console.log('本地 pre-push 已启用',mode.split(' ')[0]);
}
function privatePush(expected, url) {
  requireSafe(remoteSlug(url)===expected && expected.toLowerCase()!==repo.toLowerCase(),'禁止把私有历史推送到其他仓库');
  const visibility = execFileSync('gh',['repo','view',expected,'--json','visibility','--jq','.visibility'],opts).toString().trim();
  requireSafe(visibility==='PRIVATE','未确认远端为私有仓库，已停止推送');
}

// 仅接受干净公开提交和固定发行文件。
function cleanPublic() {
  checkDestination(git('remote','get-url','--push','origin'));
  requireSafe(!git('status','--porcelain','--untracked-files=normal'), '公开工作区有未提交文件');
  const id = head();
  verifyHistory([id]);
  verifyInputs();
  return id;
}
const sumsName='SHA256SUMS.txt';
const winName=version=>'workbench-'+version+'-x64-setup.exe';
const sumLines=items=>items.map(({hash,name})=>hash+'  '+name+'\n').join('');

export function verifySet(folder,items) {
  const names=readdirSync(folder);
  requireSafe(names.length===items.length+1 && names.includes(sumsName) &&
    items.every(({name,hash})=>names.includes(name) && digest(regular(join(folder,name)))===hash) &&
    regular(join(folder,sumsName)).equals(Buffer.from(sumLines(items))), '发行文件、数量或校验值不一致');
}

export function dualInputs(target,id,version,winFolder,winHash,debHash) {
  requireSafe(validId(id) && /^\d+\.\d+\.\d+$/.test(version) &&
    winFolder.startsWith('publish-'+id+'-') && /^publish-[a-f0-9]{40}-[a-zA-Z0-9]{6}$/.test(winFolder) &&
    [winHash,debHash].every(h=>/^[a-f0-9]{64}$/.test(h)) && winHash!==debHash,
    '请提供当前提交的 Windows 暂存目录名和两端独立核对的 SHA-256');
  const items=[
    {folder:join(target,winFolder),name:winName(version),hash:winHash},
    {folder:join(target,'linux-'+id),name:debName(version),hash:debHash},
  ];
  for(const item of items) verifySet(item.folder,[item]);
  return items;
}

function prepare(upload, linuxHash, dual) {
  const app=join(root,'app');
  const run = (...args)=>execFileSync(process.execPath,args,{cwd:app,stdio:'inherit',windowsHide:true});
  run('scripts/mcp-parity.mjs');
  const id=cleanPublic();
  const cfg=JSON.parse(regular(join(app,'src-tauri/tauri.conf.json')));
  const tag='v'+cfg.version;
  requireSafe(!upload || !['v0.9.0','v0.9.1'].includes(tag) || dual,
    tag+' 必须通过 --dual 一次上传两个平台和合并清单');
  if(dual) requireSafe(process.platform==='win32' && dual.length===3, '双端核对需要 Windows 和三个参数');
  const linux=process.platform==='linux' || linuxHash!==undefined;
  if (linuxHash!==undefined) {
    requireSafe(upload && /^[a-f0-9]{64}$/.test(linuxHash), '异机上传须提供构建机独立核对的 SHA-256');
  }
  requireSafe(/^v\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$/.test(tag) &&
    process.arch==='x64' && ['win32','linux'].includes(process.platform), '仅支持 Windows 和 Linux x64 发行包');
  function verifyRemoteTag() {
    const result = execFileSync('gh',['api','repos/'+repo+'/commits/refs/tags/'+tag,'--jq','.sha'],opts).toString().trim();
    requireSafe(result===id,'远端发布标签与本地提交不同，禁止上传');
    if(dual) {
      const release=JSON.parse(execFileSync('gh',['release','view',tag,'--repo',repo,'--json','tagName,assets'],opts));
      requireSafe(release.tagName===tag && Array.isArray(release.assets) && !release.assets.length,
        '双端发行须使用同名且尚无附件的 Release');
    }
  }
  if(upload) verifyRemoteTag();
  run('scripts/generate-skill-reference.mjs','--check');
  run('scripts/build-consistency.test.mjs');
  run('scripts/release-guard.test.mjs');
  if(!dual && linuxHash===undefined) run('scripts/build-review.mjs','--installer');
  requireSafe(cleanPublic()===id, '构建期间源码发生变化');
  const target = resolve(app,process.env.CARGO_TARGET_DIR || 'src-tauri/target','release');
  if(dual) {
    const items=dualInputs(target,id,cfg.version,...dual);
    const folder=mkdtempSync(join(target,'dual-'+id+'-'));
    const files=items.map(({folder:src,name,hash})=>{
      const path=join(folder,name);
      writeFileSync(path,regular(join(src,name)),{flag:'wx'});
      requireSafe(digest(regular(path))===hash,'复制期间发行文件发生变化');
      const verified=name===winName(cfg.version)
        ? verifyInstaller(path,join(target,'workbench.exe')) : verifyDeb(path,cfg.version);
      requireSafe(verified===hash,'解包核对期间发行文件发生变化');
      return path;
    });
    const sums=join(folder,sumsName);
    writeFileSync(sums,sumLines(items),{flag:'wx'});
    requireSafe(cleanPublic()===id,'双端核对期间源码发生变化');
    if(upload) verifyRemoteTag();
    verifySet(folder,items);
    if(upload) execFileSync('gh',['release','upload',tag,...files,sums,'--repo',repo],{...opts,stdio:'inherit'});
    console.log(upload?'已上传':'已核对，未上传',folder);
    return;
  }
  const folder=mkdtempSync(join(target,'publish-'+id+'-'));
  const name=linux ? debName(cfg.version) : winName(cfg.version);
  const setup=join(folder,name), sums=join(folder,'SHA256SUMS.txt');
  // 异机发布只接收相同公开提交下已核验的文件，不向构建机转发发布凭据。
  const input=linuxHash ? join(target,'linux-'+id) : target;
  const file=linux ? join(input,name) : join(target,'bundle/nsis',cfg.productName+'_'+cfg.version+'_x64-setup.exe');
  if(linuxHash) {
    requireSafe(digest(regular(file))===linuxHash &&
      regular(join(input,'SHA256SUMS.txt')).toString()===linuxHash+'  '+name+'\n', '异机发行包校验值不一致');
  }
  copyFileSync(file,setup);
  const hash=linux ? verifyDeb(setup,cfg.version,linuxHash ? undefined : join(target,'workbench'))
    : verifyInstaller(setup,join(target,'workbench.exe'));
  if(linuxHash) requireSafe(hash===linuxHash, '异机发行包复制前后不符');
  const checksum=hash+'  '+name+'\n';
  writeFileSync(sums,checksum,{flag:'wx'});
  if(upload) {
    verifyRemoteTag();
    requireSafe(digest(regular(setup))===hash && regular(sums).toString()===checksum, '上传内容发生变化');
    execFileSync('gh',['release','upload',tag,setup,sums,'--repo',repo],{...opts,stdio:'inherit'});
  }
  console.log(upload?'已上传':'已核对，未上传',folder);
}
// Only explicitly reviewed blobs from the verified public commit enter each ZIP.
// Source-only screenshots, tests and local settings are never copied.
function verifyPlugin(key, entry) {
  const ext=entry.extension;
  requireSafe(entry.name===key && /^\d+\.\d+\.\d+$/.test(entry.version) &&
    ext?.api===2 && Array.isArray(ext.modules) && Array.isArray(ext.assets) &&
    ext.modules.includes(ext.module) && ext.assets.includes(entry.entry) &&
    ext.assets.includes(ext.guide),'插件名称、版本或入口无效');
  const files=['manifest.json','README.md',...ext.modules,...ext.assets];
  if(key==='workflow')files.push('cli.mjs','stdio.mjs');
  requireSafe(files.length===pluginFiles[key].length && new Set(files).size===files.length &&
    files.every(name=>pluginFiles[key].includes(name)), '插件声明与已审核的发行文件不符');
}
function preparePackage(key, upload) {
  const id=cleanPublic();
  const kit=key==='plugin-author-kit';
  const paths=kit?kitFiles:pluginPaths(key);
  const tree=new Map(readTree(id).map(f=>[f.name,f.id]));
  const config='app/src-tauri/tauri.conf.json';
  const sources=kit?[...paths,config]:paths;
  requireSafe(new Set(paths).size===paths.length && sources.every(p=>tree.has(p)), '发行清单缺少文件或存在重复项');
  const blobs=readBlobs([...new Set(sources.map(p=>tree.get(p)))]);
  const bytes=path=>blobs.get(tree.get(path));
  const plugin=kit?'library':key;
  const entry=JSON.parse(bytes('plugins/'+plugin+'/manifest.json'));
  verifyPlugin(plugin,entry);
  const version=kit?JSON.parse(bytes(config)).version:entry.version;
  requireSafe(/^\d+\.\d+\.\d+$/.test(version),'发行版本无效');
  const tag=key+'-v'+version;
  const verifyTag=()=>requireSafe(execFileSync('gh',['api','repos/'+repo+'/commits/refs/tags/'+tag,'--jq','.sha'],opts)
    .toString().trim()===id,'请先核实远端发行标签');
  if(upload)verifyTag();
  const target=join(root,'app/src-tauri/target');
  mkdirSync(target,{recursive:true});
  const source=mkdtempSync(join(target,key+'-input-'));
  const inputs=paths.map(path=>{
    const name=kit?(path==='plugins/author-kit/README.md'?'README.md':path):path.slice('plugins/'.length);
    checkContent(path,bytes(path));
    const out=join(source,name);
    mkdirSync(dirname(out),{recursive:true});
    writeFileSync(out,bytes(path),{flag:'wx'});
    return {path,name,out};
  });
  const folder=mkdtempSync(join(target,key+'-release-'));
  const name=key+'-'+version+'.zip';
  const archive=join(folder,name), sums=join(folder,'SHA256SUMS.txt');
  execFileSync('pwsh',['-NoProfile','-NonInteractive','-File',join(root,'app/scripts/workflow-package.ps1'),
    '-Package',key,'-Root',source,'-Archive',archive,'-Entries',JSON.stringify(inputs.map(i=>i.name))],
    {...opts,windowsHide:true,stdio:'inherit'});
  for(const f of inputs)requireSafe(regular(f.out).equals(bytes(f.path)),'打包输入发生变化');
  const hash=digest(regular(archive)), checksum=hash+'  '+name+'\n';
  writeFileSync(sums,checksum,{flag:'wx'});
  requireSafe(cleanPublic()===id, '打包期间源码发生变化');
  if(upload) {
    verifyTag();
    requireSafe(digest(regular(archive))===hash && regular(sums).toString()===checksum,'上传内容发生变化');
    execFileSync('gh',['release','upload',tag,archive,sums,'--repo',repo],{...opts,stdio:'inherit'});
  }
  console.log(upload?'已上传':'已核对，未上传',folder);
}

if(process.argv[1] && pathToFileURL(resolve(process.argv[1])).href===import.meta.url) {
  const [task, ...args]=process.argv.slice(2);
  switch(task) {
    case 'install': installHook(); break;
    case 'private-push': privatePush(...args); break;
    case 'pre-push': {
      checkDestination(args[0]);
      const tips=pushTips(readFileSync(0,'utf8'));
      if(tips.length) verifyHistory(tips);
      break;
    }
    case 'source': cleanPublic(); break;
    case 'prepare': case 'upload': {
      if(args[0]==='--dual') {
        prepare(task==='upload',undefined,args.slice(1));
        break;
      }
      if(task==='upload' && args.length===2 && args[0]==='--linux') {
        prepare(true,args[1]);
        break;
      }
      requireSafe(!args.length || args.length===1 && ['--workflow','--library','--retrospective','--plugin-author-kit'].includes(args[0]),
        '不支持的发行目标');
      if(args.length)preparePackage(args[0].slice(2),task==='upload');
      else prepare(task==='upload');
      break;
    }
    default: throw new Error('未知的发布检查操作');
  }
}
