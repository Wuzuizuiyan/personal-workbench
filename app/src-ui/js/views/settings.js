/* 设置：板块管理（增删改色/归档）+ 主题 + 逾期提醒 + 导出目录 + Pi 引导 + 历史迁移报告 + 备份/演示数据
   页体结构（.phead / .sec + .sec-h / .set-row 定义列表 / .card-f）由 index.html 提供
   （照 design/ui/设置-settings.html）；本文件只产 render 的动态片段——板块行照稿用 .b-line
   （色点 + 名称 + .tag 状态 + .ops 显式操作）。完整备份/恢复由 BackupRestore 挂载到设置页。 */
window.App.registerView('settings', (model, App) => {
  const PRESET_COLORS = ['#5b8def', '#e8833a', '#5dbb6a', '#a678e3', '#d6697f', '#3aa6a0', '#c9a227', '#8a8f98'];
  let newColor = PRESET_COLORS[0];
  const migrationReads = model.requests();
  let skillMounted = false;
  let backupRestore = null;
  const COLOR_NAMES = ['蓝色','橙色','绿色','紫色','玫红色','青色','金色','灰色'];
  // Only the native scheduler checks in the background. A status read is local.
  let updatesMounted = false, busy = false, refreshPending = false, updateSeq = 0;
  let updateState;
  function updateMessage(id, text, error = false) {
    const el = U.$(id);
    el.textContent = text;
    el.classList.toggle('error', error);
  }

  function setUpdateBusy(value) {
    busy = value;
    U.$('update-check').disabled = value;
    U.$('update-auto').disabled = value || !updateState;
    for (const button of U.$('update-list').querySelectorAll('button')) button.disabled = value;
  }

  async function runUpdate(action) {
    if (busy) return;
    ++updateSeq;
    setUpdateBusy(true);
    try { await action(); }
    catch (e) { updateMessage('update-result', e.message || String(e), true); }
    finally {
      setUpdateBusy(false);
      if (refreshPending) {
        refreshPending = false;
        await refreshUpdates();
      }
    }
  }

  function confirmDownload(item, label, linux) {
    return runUpdate(async () => {
      const next = linux ? '校验通过后打开下载目录，并显示安装命令。' : '校验通过后将启动 Windows 安装程序，请先保存工作。';
      if (!await Dialog.confirm({
        title: label + ' ' + item.version,
        message: '从 GitHub 下载 ' + item.file_name + ' 并核对同一版本的 SHA-256。' + next,
        okText: label,
      })) return;
      updateMessage('update-result', '正在下载并校验 ' + item.file_name + '…');
      const saved = await api.downloadDesktopUpdate(item.version, item.file_name);
      updateMessage('update-result', saved.message + '\n' + saved.path);
    });
  }

  const pluginNames = { workflow: '工作流', retrospective: '工作复盘', library: '资料索引' };
  function describeUpdates(plan) {
    return plan.items.map(x => {
      const p = x.permissions;
      return [
        (pluginNames[x.plugin_id] || x.plugin_id) + '　' + x.current_version + ' → ' + x.version,
        '读取　' + (p.read.join('、') || '无'),
        '写入　' + (p.write.join('、') || '无'),
        '调用　' + (p.imports.map(i=>i.plugin_id+' '+i.version+' · '+i.action+(i.write?'（写）':'（读）')).join('、') || '无'),
        '允许调用　' + (p.callers.map(i=>i.action+(i.write?'（写）':'（读）')+' ← '+i.callers.join('、')).join('、') || '无'),
        '本机设置　' + (p.settings ? '可读取' : '不可读取'),
        '扩展接口　' + p.api + '　存储版本　' + (p.storage_version ?? '无'),
        'SHA-256　' + x.sha256,
      ].join('\n');
    }).join('\n\n') + '\n\n来源　' + plan.source;
  }

  function pluginUpdate(item, prepared) {
    return runUpdate(async () => {
      updateMessage('update-result', '正在核对版本、配套插件和 SHA-256…');
      const plan = prepared || await api.installPluginUpdate({
        op:'prepare', plugin_id:item.plugin_id, version:item.version, file_name:item.file_name,
      });
      const request = {request_id:plan.request_id, expected:plan.expected};
      if (plan.status === 'authorized') {
        refreshPending = true;
        if (!prepared) {
          updateMessage('update-result','已找到本机 AI 的本次委托，可在此撤销。');
          return;
        }
        const outcome=await api.installPluginUpdate({...request, op:'revoke'});
        if(outcome.status==='installed') {
          await App.reloadPlugins?.();
          updateMessage('update-result','更新已经完成，本次委托已使用。');
        } else updateMessage('update-result', '已撤销此次委托，原插件保持启用。');
        return;
      }
      let delegate = false;
      const accepted = await Dialog.confirm({
        title:plan.items.length > 1 ? '一起更新并启用配套插件' : '更新并启用插件',
        message:'已核验以下版本。启用后，已连接的 AI 可按所列权限访问本机所有项目。\n\n'+describeUpdates(plan),
        okText:'更新并启用',
        onReady(overlay) {
          const msg = overlay.querySelector('.dlg-message');
          Object.assign(msg.style,{whiteSpace:'pre-wrap', maxHeight:'48vh', overflow:'auto', userSelect:'text'});
          const label=document.createElement('label'), box=document.createElement('input');
          box.type='checkbox';
          label.append(box,' 仅授权本机 AI 在 10 分钟内执行以上更新一次');
          msg.after(label);
          box.onchange=()=>{
            delegate=box.checked;
            overlay.querySelector('[data-act=ok]').textContent=delegate?'仅授权一次':'更新并启用';
          };
        },
      });
      refreshPending = true;
      if (!accepted) {
        updateMessage('update-result','已保留核验结果，尚未安装。');
        return;
      }
      updateMessage('update-result',delegate?'正在登记本次授权…':'正在安装并核对启用状态…');
      const result = await api.installPluginUpdate({...request,op:delegate?'grant':'apply'});
      if (result.status==='authorized') {
        updateMessage('update-result','本机 AI 已获本次更新许可，10 分钟内有效。可在此撤销。');
        return;
      }
      if (result.status!=='installed') throw Error('未核实安装结果，请刷新后重试');
      if(await App.reloadPlugins?.()===false) throw Error('已安装并启用，但侧栏刷新失败，请重新打开工作台。');
      updateMessage('update-result','已更新并启用　'+result.items.map(x=>(pluginNames[x.plugin_id]||x.plugin_id)+' '+x.version).join(' · '));
    });
  }

  function displayUpdates(state) {
    updateState = state;
    const items = [state.desktop_update, ...state.plugin_updates].filter(Boolean);
    const name = id => Object.hasOwn(pluginNames, id) ? pluginNames[id] : id;
    const installed = Object.entries(state.enabled_plugins).map(([id, v]) => name(id) + ' ' + v);
    U.$('update-version').textContent = '个人工作台 ' + state.current_version;
    U.$('update-plugins').textContent = installed.length ? '已启用插件　' + installed.join(' · ') : '暂无已启用插件';
    const toggle = U.$('update-auto');
    toggle.disabled = busy;
    toggle.setAttribute('aria-checked', String(state.auto_check));
    toggle.textContent = state.auto_check ? '已开启' : '已关闭';
    U.$('update-last').textContent = state.last_checked_at == null ? '尚未检查更新' :
      '上次检查　' + new Date(state.last_checked_at * 1000).toLocaleString('zh-CN');
    U.$('update-dot').hidden = U.$('update-tab-dot').hidden = !items.length;
    const title = items.length ? '设置，有 ' + items.length + ' 项更新' : '设置';
    U.$('settings-nav').title = title;
    U.$('settings-nav').setAttribute('aria-label', title);
    U.$('updates-tab').setAttribute('aria-label', items.length ? '版本与更新，有可用更新' : '版本与更新');
    updateMessage('update-status', state.last_error || (items.length ? '有 ' + items.length + ' 项可用更新' :
      state.last_checked_at == null ? '' : '暂未发现可用更新'), !!state.last_error);
    const linux = state.platform === 'linux';
    U.$('update-list').replaceChildren(...items.map(item => {
      const article = document.createElement('article');
      const title = document.createElement('h3');
      title.textContent = (item.plugin_id ? name(item.plugin_id) : '桌面版') + '　' +
        item.current_version + ' → ' + item.version;
      const notes = document.createElement('p');
      notes.textContent = item.notes || '此版本未提供更新日志。';
      const button = document.createElement('button');
      button.className = item.plugin_id ? 'btn' : 'btn primary';
      if (item.plugin_id) {
        const plan = state.prepared_updates?.find(p=>p.items.some(x=>x.plugin_id===item.plugin_id && x.version===item.version && x.current_version===item.current_version));
        button.textContent = plan?.status==='authorized'?'撤销本次 AI 更新授权':plan?'继续安装':'下载并核对更新';
        button.onclick = () => pluginUpdate(item,plan);
      } else {
        button.textContent = linux ? '下载安装包' : '下载并安装';
        button.onclick = () => confirmDownload(item, button.textContent, linux);
      }
      article.append(title, notes, button);
      return article;
    }));
  }

  async function refreshUpdates() {
    if (busy) { refreshPending = true; return; }
    const mine = ++updateSeq;
    try {
      const state = await api.getUpdateStatus();
      if (mine === updateSeq) displayUpdates(state);
    } catch (e) {
      if (mine === updateSeq) updateMessage('update-status', '读取更新状态失败。' + (e.message || String(e)), true);
    }
  }

  let watchingGrant = false;
  async function watchDelegatedUpdate() {
    if (busy || watchingGrant || document.hidden) return;
    const active = updateState?.prepared_updates?.find(item=>item.status==='authorized');
    if (!active) return;
    watchingGrant=true;
    try {
      const outcome=await api.installPluginUpdate({op:'preview',request_id:active.request_id});
      if (busy || outcome.status==='authorized' || !updateState?.prepared_updates?.includes(active)) return;
      if(outcome.status==='installed') {
        await App.reloadPlugins?.();
        if(App.view==='plugin') await App.refreshCurrentView?.();
        updateMessage('update-result','本机 AI 已更新并启用　'+outcome.items.map(x=>(pluginNames[x.plugin_id]||x.plugin_id)+' '+x.version).join(' · '));
      } else {
        updateMessage('update-result',outcome.error || '本次更新许可已失效，请重新核对。',true);
      }
      await refreshUpdates();
    } catch { /* The installation may temporarily hold the maintenance lock. */ }
    finally { watchingGrant=false; }
  }

  async function mountUpdates() {
    if (updatesMounted) return;
    updatesMounted = true;
    U.$('update-auto').onclick = () => runUpdate(async () => {
      displayUpdates(await api.setUpdateAutoCheck(!updateState.auto_check));
      updateMessage('update-result', '');
    });
    U.$('update-check').onclick = () => runUpdate(async () => {
      updateMessage('update-result', '正在检查更新…');
      displayUpdates(await api.checkForUpdates());
      updateMessage('update-result', '');
    });
    try { await window.__TAURI__?.event?.listen('workbench:updates', refreshUpdates); }
    catch { /* Opening the tab also refreshes local state. */ }
    await refreshUpdates();
  }

  function initGroups() {
    const tabs=[...document.querySelectorAll('#view-settings [data-preference]')];
    const panels=[...document.querySelectorAll('#settings-page [data-group]')];
    tabs.forEach((tab,i)=>{
      tab.onclick=()=>{
        for (const b of tabs) b.setAttribute('aria-pressed',String(b===tab));
        for (const p of panels) p.hidden=p.dataset.group!==tab.dataset.preference;
        if (tab.dataset.preference==='updates') void refreshUpdates();
        if (tab.dataset.preference==='legacy') loadMigrationReport();
        if (tab.dataset.preference==='sync') WorkbenchSync.show();
        else WorkbenchSync.hide();
        if (tab.dataset.preference==='skills') { mountSkillReview(); loadSkillLibrary(); }
        const scroll=document.querySelector('body > .main > .content');
        if (scroll) scroll.scrollTop=0;
      };
      tab.onkeydown=e=>{
        if (e.altKey || e.ctrlKey || U.isImeComposing(e)) return;
        const target={ArrowLeft:(i+tabs.length-1)%tabs.length,ArrowRight:(i+1)%tabs.length,Home:0,End:tabs.length-1}[e.key];
        if (target===undefined) return;
        e.preventDefault();tabs[target].click();tabs[target].focus();
      };
    });
  }

  async function refreshAfterRestore() {
    if (typeof App.reloadPlugins === 'function') {
      const ok = await App.reloadPlugins();
      if (ok === false) throw new Error('插件清单刷新失败');
    }
    if (typeof App.refreshBoards === 'function') await App.refreshBoards();
    if (typeof App.refreshProjects === 'function') await App.refreshProjects();
    if (typeof App.refreshCurrentView === 'function') {
      const ok = await App.refreshCurrentView();
      if (ok === false) throw new Error('当前页面刷新失败');
    }
  }

  function mountBackupRestore() {
    const host = U.$('backup-restore-host');
    if (!host) return;
    if (backupRestore) {
      if (host.querySelector('.backup-restore')) return; // 设置页保持同一持久实例
      backupRestore.destroy();
      backupRestore = null;
    }
    if (!window.BackupRestore) {
      host.textContent = '完整备份与恢复组件未加载。';
      return;
    }
    try {
      backupRestore = window.BackupRestore.mount(host, {
        api: {
          createFullBackup: api.createFullBackup,
          previewBackupFile: api.previewBackupFile,
          restoreFullBackup: api.restoreFullBackup,
          backupProgress: api.backupProgress,
          cancelBackupWait: api.cancelBackupWait,
        },
        Dialog,
        onRestored: refreshAfterRestore,
      });
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      host.textContent = '完整备份与恢复暂不可用：' + (msg || '未知错误');
    }
  }

  function setSkillStatus(text, isError = false) {
    const el = U.$('skill-tools-status');
    if (!el) return;
    el.textContent = text || '';
    el.style.color = isError ? 'var(--danger)' : '';
  }

  let loadingLibrary = false;
  async function loadSkillLibrary() {
    const host = U.$('skill-library');
    if (loadingLibrary || host.childElementCount) return;
    loadingLibrary = true;
    const status = U.$('skill-library-status');
    try {
      const { help, templates } = await api.skillCatalog();
      const fragment = document.createDocumentFragment();
      for (const [group, items] of [['帮助', help], ['可选模板', templates]]) {
        for (const [name, text] of items) {
          const detail = document.createElement('details');
          const summary = document.createElement('summary');
          const label = document.createElement('span');
          label.textContent = group;
          summary.append(label, name);
          const body = document.createElement('pre');
          body.textContent = text.slice(text.indexOf('## 用途')).replace(/^## /gm, '').replaceAll(String.fromCharCode(96), '');
          detail.append(summary, body);
          if (items === templates) {
            const button = document.createElement('button');
            button.className = 'btn sm';
            button.textContent = '生成待审提案';
            button.onclick = async () => {
              button.disabled = true;
              try {
                await api.proposeSkillTemplate(name);
                status.textContent = '已生成「' + name + '」提案。请在下方预览，确认后再批准。';
                detail.open = false;
                summary.focus();
              } catch (err) {
                status.textContent = err.message || String(err);
              } finally {
                button.disabled = false;
                if (skillMounted) await window.SkillReview.render();
              }
            };
            detail.append(button);
          }
          fragment.append(detail);
        }
      }
      host.replaceChildren(fragment);
      status.textContent = '';
    } catch (err) {
      status.textContent = '无法加载模板，请重新进入此页。' + (err.message || String(err));
    } finally {
      loadingLibrary = false;
    }
  }

  async function mountSkillReview() {
    if (skillMounted) return;
    const host = U.$('skill-review-host');
    if (!host) return;
    if (!window.SkillReview) {
      setSkillStatus('Skill 审校暂时不可用', true);
      return;
    }
    try {
      await window.SkillReview.init({
        host,
        api: {
          listSkillProposals: api.listSkillProposals,
          previewSkillRevision: api.previewSkillRevision,
          applySkillRevision: api.applySkillRevision,
        },
      });
      skillMounted = true;
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      setSkillStatus('Skill 审校暂时不可用：' + (msg || '请稍后重试'), true);
    }
  }

  async function recoverSkillTransactions() {
    const btn = U.$('skill-recover');
    if (btn) btn.disabled = true;
    setSkillStatus('正在检查上次未完成的审校…');
    try {
      const reports = await api.recoverSkillTransactions();
      if (!Array.isArray(reports) || !reports.length) {
        setSkillStatus('没有需要恢复的未完成审校');
      } else {
        const actionCN = { completed: '已完成', rolled_forward: '已继续完成', rolled_back: '已回退', conflict: '需人工确认' };
        setSkillStatus(reports.map((r) =>
          `${actionCN[r.action] || '已恢复'}${r.detail ? ' · ' + r.detail : ''}`).join('；'));
      }
    } catch (err) {
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      setSkillStatus('恢复失败（可重试）：' + (msg || '未知错误'), true);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async function ensureReferenceProposal() {
    const btn = U.$('skill-ref-proposal');
    if (btn) btn.disabled = true;
    setSkillStatus('正在生成工具说明提案…');
    try {
      const out = await api.ensureSkillReferenceProposal();
      const msg = (out && out.message) || (out && out.status) || '已处理';
      setSkillStatus(out && out.todo_id ? `${msg} · 提案已生成，可在下方查看` : msg);
      if (skillMounted && window.SkillReview) await window.SkillReview.render();
    } catch (err) {
      const e = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      setSkillStatus('生成说明提案失败（可重试）：' + (e || '未知错误'), true);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async function loadMigrationReport() {
    const current = migrationReads.begin();
    const el = U.$('migration-report');
    if (!el) return;
    el.innerHTML = '<div class="empty">加载中…</div>';
    let rep;
    try {
      rep = await api.getMigrationReport();
    } catch (err) {
      if (!current()) return;
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      el.innerHTML = '';
      const box = document.createElement('div');
      box.className = 'view-error';
      box.innerHTML = `<span class="ve-msg">历史日期检查加载失败：${U.esc(msg || '未知错误')}</span>
        <button class="ve-retry">重试</button>`;
      box.querySelector('.ve-retry').onclick = () => loadMigrationReport();
      el.appendChild(box);
      return;
    }
    if (!current()) return;
    const normalized = rep && Array.isArray(rep.normalized) ? rep.normalized : [];
    const issues = rep && Array.isArray(rep.issues) ? rep.issues : [];
    el.innerHTML = '';
    const summary = document.createElement('div');
    summary.className = 'stat-note';
    summary.textContent = `已规范化 ${Number(rep && rep.normalized_count) || normalized.length} 条；需人工核对 ${issues.length} 条。`
      + '查看规范化记录与需人工核对的日期。';
    el.appendChild(summary);
    if (normalized.length) {
      const h = document.createElement('div');
      h.className = 'migration-meta';
      h.textContent = '已规范化';
      el.appendChild(h);
      normalized.forEach((n) => {
        const row = document.createElement('div');
        row.className = 'migration-row';
        row.textContent = `${n.todo_id || '—'} · ${n.raw || ''} → ${n.canonical || ''}`;
        el.appendChild(row);
      });
    }
    if (issues.length) {
      const h = document.createElement('div');
      h.className = 'migration-meta bad';
      h.textContent = '需人工核对的日期';
      el.appendChild(h);
      issues.forEach((n) => {
        const row = document.createElement('div');
        row.className = 'migration-row bad';
        row.textContent = `${n.todo_id || '—'} · ${n.raw || ''}`;
        el.appendChild(row);
      });
    }
    if (!normalized.length && !issues.length) {
      const empty = document.createElement('div');
      empty.className = 'empty';
      empty.textContent = '没有需要人工核对的历史日期。';
      el.appendChild(empty);
    }
  }

  // 由原生端回读生效值。重新进入设置页时也重新检查本机登录项。
  function desktopPreference(id, key, normalize, descriptions) {
    const buttons = [...U.$(id).querySelectorAll('button')];
    let revision = 0, saving = false;
    async function refresh() {
      if (saving) return;
      const seq = ++revision;
      let value;
      try { value = normalize(await api.getSetting(key)); }
      catch { value = 'error'; }
      if (seq !== revision) return;
      const enabled = buttons.some(b => b.dataset.mode === value);
      for (const button of buttons) {
        const on = button.dataset.mode === value;
        button.classList.toggle('on', on);
        button.setAttribute('aria-pressed', String(on));
        button.disabled = !enabled;
      }
      if (descriptions) U.$('launch-note').textContent = descriptions[value] || '暂时无法读取启动项，请重新进入设置。';
    }
    for (const button of buttons) button.onclick = async () => {
      if (saving || button.getAttribute('aria-pressed') === 'true') return;
      saving = true;
      ++revision;
      buttons.forEach(b => { b.disabled = true; });
      try { await api.setSetting(key, button.dataset.mode); }
      catch { /* api 已提示错误，重新核对原值 */ }
      finally { saving = false; await refresh(); }
    };
    return refresh;
  }

  let refreshLaunch;
  function init() {
    initGroups();
    void mountUpdates();
    WorkbenchSync.init();
    const linux = /^Linux/i.test(globalThis.navigator?.platform || '');
    if (linux) {
      const launch = U.$('launch-seg').closest('.set-row');
      launch.querySelector('.lb').textContent = '窗口与同步';
      launch.querySelector('.ct').hidden = true;
      U.$('launch-note').textContent = '最小化后继续运行，关闭窗口会退出工作台并暂停同步。如需登录时启动，请在桌面环境中设置。';
      U.$('window-behavior').hidden = true;
    }
    refreshLaunch = linux ? () => {} : desktopPreference('launch-seg', 'ui.launch', v => v, {
      off: '登录 Windows 后不自动启动，手动打开时显示主窗口。',
      window: '当前用户登录 Windows 后自动显示主窗口。',
      tray: '登录 Windows 后在后台运行，点托盘图标即可打开。',
      unavailable: '隔离体验和开发环境不会修改 Windows 启动项。',
      conflict: '同名启动项属于其他安装，请先核对 Windows 启动应用。'
    });
    // 新板块颜色预设
    const dots = U.$('board-new-colors');
    PRESET_COLORS.forEach((c, i) => {
      const d = document.createElement('button');
      d.type='button';
      d.title=COLOR_NAMES[i];
      d.setAttribute('aria-label',COLOR_NAMES[i]);
      d.setAttribute('aria-pressed',String(i===0));
      d.className = 'color-dot' + (i === 0 ? ' on' : '');
      d.style.background = c;
      d.onclick = () => {
        newColor = c;
        dots.querySelectorAll('.color-dot').forEach(x=>{
          x.classList.toggle('on',x===d);
          x.setAttribute('aria-pressed',String(x===d));
        });
      };
      dots.appendChild(d);
    });
    U.$('board-new-add').onclick = async () => {
      const input = U.$('board-new-name');
      const raw = input.value;
      const name = raw.trim();
      if (!name) { U.toast('请先填写板块名称');input.focus();return }
      const add=U.$('board-new-add');
      if (add.disabled) return;
      const rev = App.draftRevision ? App.draftRevision(input) : 0;
      add.disabled=true;
      try { await api.createBoard(name, newColor); }
      catch {return}
      finally {add.disabled=false}
      if (input.value === raw) {
        input.value = '';
        if (App.commitDraft) App.commitDraft(input, rev);
      }
      U.toast('已添加板块「'+name+'」');
      await App.renderView('settings');
      if (model.active()) input.focus({preventScroll:true});
    };
    U.$('board-new-name').onkeydown = (e) => {
      if (U.isImeComposing(e)) return; // R10
      if (e.key === 'Enter') U.$('board-new-add').click();
    };

    U.$('overdue-hour').onchange = async (e) => {
      const v = Number(e.target.value);
      const rev = App.draftRevision ? App.draftRevision(e.target) : 0;
      if (!e.target.value || !Number.isInteger(v) || v<0 || v>23) {
        U.toast('请输入 0 到 23 的整数');
        if (App.commitDraft) App.commitDraft(e.target,rev);
        await App.renderView('settings');
        return;
      }
      await api.setSetting('overdue_hour', String(v));
      if (e.target.value === String(v) && App.commitDraft) App.commitDraft(e.target, rev); // 期间又改：保留新修订
      U.toast('已保存');
    };

    U.$('export-dir-set').onclick = async () => {
      const cur = await api.getExportDir();
      const v = await Dialog.prompt('导出目录', 'Markdown 导出根目录', cur, { okText: '保存' });
      if (!v) return;
      await api.setExportDir(v);
      U.toast('已保存');
      App.renderView('settings');
    };

    U.$('migration-retry').onclick = () => loadMigrationReport();
    U.$('skill-open-dir').onclick = async () => {
      try { await api.openSkillsDir(); }
      catch (err) { setSkillStatus(err.message || String(err), true); }
    };
    U.$('skill-recover').onclick = recoverSkillTransactions;
    U.$('skill-ref-proposal').onclick = ensureReferenceProposal;
    mountSkillReview();
    mountBackupRestore();

    U.$('seed-demo-btn').onclick = async () => {
      const button=U.$('seed-demo-btn');
      if (button.disabled) return;
      button.disabled=true;
      try {
        if (!await Dialog.confirm({
          title:'添加示例数据？',
          message:'《星屑旅人》的任务、记录和里程碑会写入当前工作台，也会出现在你的报告里。',
          okText:'确认添加',
        })) return;
        const n = await api.seedDemo();
        U.toast(`已添加 ${n} 条示例数据`);
        await App.refreshCurrentView();
      } catch { /* api 已提供反馈 */ }
      finally { button.disabled=false; }
    };

    U.$('export-now-btn').onclick = async () => {
      const paths = await api.exportToday();
      U.toast('已导出 ' + paths.length + ' 个文件');
    };

    U.$('export-all-btn').onclick = async () => {
      if (!backupRestore) { U.toast('备份恢复组件未加载'); return; }
      await backupRestore.create('json');
    };

    // C7 滚动备份：开关（backup.enabled 缺省开）+ 立即备份（不读开关，显式触发）
    U.$('backup-toggle').onclick = async () => {
      const btn = U.$('backup-toggle');
      const on = !btn.classList.contains('on');
      await api.setSetting('backup.enabled', on ? '1' : '0');
      U.toast(on ? '启动备份已开启' : '启动备份已关闭');
      App.renderView('settings');
    };

    U.$('backup-now-btn').onclick = async () => {
      if (!backupRestore) { U.toast('备份恢复组件未加载'); return; }
      await backupRestore.create('full');
    };
  }

  async function render(isCurrent = model.begin()) {
    if (!U.$('updates-panel').hidden) void refreshUpdates();
    void refreshLaunch();
    await App.refreshBoards();
    if (!isCurrent()) return false;
    // 板块未完成数 = 后端统计（todo/doing，含排期与 backlog，排除 done/deleted）。
    // 前端只展示，不在这里拼口径；命令失败时整页仍可渲染，只是不显示计数。
    let openCounts = new Map();
    try {
      const rows = await api.listBoardOpenCounts();
      openCounts = new Map((rows || []).map((r) => [r.board_id, r.count]));
    } catch { /* 已由 api 层提示；不阻塞其余设置 */ }

    if (!isCurrent()) return false;
    // 所有板块操作都可直接用键盘找到。
    const el = U.$('settings-boards');
    el.innerHTML = App.catalog.boards.length ? '' : '<div class="empty">还没有板块</div>';
    const shownBoards = App.catalog.boards;
    shownBoards.forEach((b,index) => {
      const row = document.createElement('div');
      row.className = 'b-line';
      row.dataset.boardId=b.id;
      if (b.archived) row.classList.add('archived');
      const openN = openCounts.has(b.id) ? openCounts.get(b.id) : null;
      row.innerHTML = `<i class="dot lg" style="background-color:${U.esc(b.color)}"></i>
        <span class="nm">${U.esc(b.name)}</span>
        ${b.archived ? '<span class="tag">已归档</span>' : ''}
        ${openN === null ? '' : `<span class="tag" data-open-count="${openN}">未完成 ${openN}</span>`}
        <span class="ops">
          <button class="btn sm" data-act="up" title="上移" ${index===0?'disabled':''}>↑</button>
          <button class="btn sm" data-act="down" title="下移" ${index===App.catalog.boards.length-1?'disabled':''}>↓</button>
          <button class="btn sm" data-act="rename">改名</button>
          <button class="btn sm" data-act="color">换色</button>
          <button class="btn sm" data-act="archive">${b.archived ? '取消归档' : '归档'}</button>
          <button class="btn sm danger" data-act="delete">删除</button>
        </span>`;
      row.querySelectorAll('.ops .btn').forEach((btn) => {
        const act = btn.dataset.act;
        btn.setAttribute('aria-label',(btn.title || btn.textContent)+' '+b.name);
        btn.onclick = async () => {
          if (act === 'rename') {
            const v = await Dialog.prompt('板块改名', '板块名称', b.name);
            if (!v?.trim() || v.trim()===b.name) return;
            await api.updateBoard(b, v.trim(), null);
          } else if (act === 'color') {
            const v = await Dialog.prompt('板块换色', '颜色', b.color, { hint: '格式 #rrggbb，如 #5b8def' });
            if (!v || v===b.color) return;
            if (!/^#[0-9a-f]{6}$/i.test(v.trim())) {U.toast('颜色应为六位色值，如 #327665');return}
            await api.updateBoard(b, null, v.trim());
          } else if (act === 'archive') {
            await api.archiveBoard(b, !b.archived);
          } else if (act === 'up' || act === 'down') {
            const ids = shownBoards.map((x) => x.id);
            const i = ids.indexOf(b.id);
            if (i<0) return;
            const j = act === 'up' ? i - 1 : i + 1;
            if (j < 0 || j >= ids.length) return;
            [ids[i], ids[j]] = [ids[j], ids[i]];
            await api.reorderBoards(ids, shownBoards);
          } else if (act === 'delete') {
            const okDel = await Dialog.confirm({
              title: '删除板块',
              message: `确定删除板块「${b.name}」？（板块下还有待办或里程碑时会被拒绝，建议先归档）`,
              okText: '删除',
              danger: true,
            });
            if (!okDel) return;
            await api.deleteBoard(b);
          }
          await App.renderView('settings');
          if (!model.active()) return;
          const current=[...el.querySelectorAll('.b-line')].find(r=>r.dataset.boardId===b.id);
          const next=current?.querySelector('[data-act="'+act+'"]:not(:disabled)')||current?.querySelector('button:not(:disabled)')||U.$('board-new-name');
          next?.focus?.({preventScroll:true});
        };
      });
      el.appendChild(row);
    });

    // 偏好
    const [hour,dir,backup]=await Promise.all([api.getSetting('overdue_hour'),api.getExportDir(),api.getSetting('backup.enabled')]);
    if (!isCurrent()) return false;
    U.$('overdue-hour').value = hour || '21';
    U.$('export-dir-val').textContent = dir;
    // 历史日期迁移报告：只读，失败可重试；不阻塞其余设置渲染
    loadMigrationReport();

    // 备份开关（缺省开；"0"/"false" 为关）
    const backupOn = !['0','false'].includes(backup);
    U.$('backup-toggle').setAttribute('aria-pressed',String(backupOn));
    U.$('backup-toggle').classList.toggle('on', backupOn);
    U.$('backup-toggle').textContent = backupOn ? '已开启' : '已关闭';
    if (App.restoreDrafts) App.restoreDrafts('settings');
    return true;
  }

  function beginBoard() {
    document.querySelector('#view-settings [data-preference="general"]').click();
    U.$('board-new-name').focus();
  }
  return { init, render, beginBoard, describeUpdates, refreshUpdates, watchDelegatedUpdate };
});
