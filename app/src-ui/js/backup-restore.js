/* 完整备份/恢复界面（零构建、显式依赖注入）。
 *
 *   BackupRestore.mount(host, {
 *     api: { createFullBackup, previewBackupFile, restoreFullBackup,
 *            backupProgress, cancelBackupWait },
 *     Dialog: { form },
 *   });
 *
 * 所有后端调用只通过注入的 api；不直接 invoke，不读写 __TAURI__，
 * 不使用 window.prompt/confirm。每次操作有实例代次/operationId，旧响应不能
 * 修改新页面或新操作；进度轮询不重叠；恢复只使用已显示预览的 path+hash。
 */
window.BackupRestore = (() => {
  const OP_POLL_MS = 300;
  const MAX_SAFE = 9007199254740991;

  function randomOperationId() {
    const c = typeof crypto !== 'undefined' && crypto.getRandomValues ? crypto : null;
    if (c) {
      const a = new Uint32Array(2);
      c.getRandomValues(a);
      const v = (a[0] & 0x1fffff) * 4294967296 + a[1];
      if (v > 0 && v <= MAX_SAFE) return v;
    }
    const v = Math.floor(Math.random() * MAX_SAFE);
    return v || 1;
  }

  function el(doc, tag, cls, text) {
    const node = doc.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function mount(host, options = {}) {
    if (!host || !host.ownerDocument) throw new Error('BackupRestore.mount: missing host');
    const deps = options.api || {};
    const Dialog = options.Dialog;
    const onRestored = typeof options.onRestored === 'function' ? options.onRestored : null;
    const required = ['createFullBackup', 'previewBackupFile', 'restoreFullBackup', 'backupProgress', 'cancelBackupWait'];
    required.forEach((key) => {
      if (typeof deps[key] !== 'function') throw new Error('BackupRestore.mount: missing api.' + key);
    });
    if (!Dialog || typeof Dialog.form !== 'function') throw new Error('BackupRestore.mount: Dialog.form is required');

    const doc = host.ownerDocument;
    const root = el(doc, 'div', 'backup-restore');
    host.appendChild(root);

    let destroyed = false;
    let busy = false;
    let opEpoch = 0;
    let previewEpoch = 0;
    let activeOperationId = 0;
    let activeOpEpoch = 0;
    let progressTimer = null;
    let progressPolling = false;
    let preview = null;
    let cancelRequested = false;
    let restoredResult = null;
    let restoredRefreshError = '';
    let restoringAfterRestore = false;

    const head = el(doc, 'div', 'br-head');
    const titleBox = el(doc, 'div');
    titleBox.appendChild(el(doc, 'h2', '', '完整备份与恢复'));
    titleBox.appendChild(el(doc, 'p', 'br-muted',
      '数据库、旧版会话/队列、Skills、插件和讨论存档作为一个可校验整包；先核对再恢复。'));
    head.appendChild(titleBox);
    const createBtn = el(doc, 'button', 'btn sm primary', '创建完整备份');
    createBtn.type = 'button';
    head.appendChild(createBtn);
    root.appendChild(head);

    const pathRow = el(doc, 'div', 'br-row');
    const pathInput = el(doc, 'input', 'br-path');
    pathInput.type = 'text';
    pathInput.placeholder = '备份包路径（.json / .db）';
    pathInput.autocomplete = 'off';
    const previewBtn = el(doc, 'button', 'btn sm', '校验 / 预览');
    previewBtn.type = 'button';
    pathRow.appendChild(pathInput);
    pathRow.appendChild(previewBtn);
    root.appendChild(pathRow);

    const statusEl = el(doc, 'div', 'br-status br-muted');
    statusEl.setAttribute('role', 'status');
    root.appendChild(statusEl);

    const previewPanel = el(doc, 'div', 'br-preview');
    root.appendChild(previewPanel);

    const progress = el(doc, 'div', 'br-progress');
    progress.hidden = true;
    const progressText = el(doc, 'div', 'br-progress-text');
    const progressTrack = el(doc, 'div', 'br-progress-bar');
    const progressBar = el(doc, 'span');
    progressTrack.appendChild(progressBar);
    const progressActions = el(doc, 'div', 'br-actions');
    const cancelBtn = el(doc, 'button', 'btn sm', '取消等待');
    cancelBtn.type = 'button';
    progressActions.appendChild(cancelBtn);
    progress.appendChild(progressText);
    progress.appendChild(progressTrack);
    progress.appendChild(progressActions);
    root.appendChild(progress);

    function setStatus(text, bad) {
      statusEl.textContent = text || '';
      statusEl.classList.toggle('br-error', !!bad);
    }

    function setBusy(next) {
      busy = !!next;
      createBtn.disabled = busy;
      previewBtn.disabled = busy;
      const restoreBtn = previewPanel.querySelector('.br-restore');
      const check = previewPanel.querySelector('.br-confirm-check');
      if (restoreBtn) restoreBtn.disabled = busy || !preview || !preview.can_restore || !check || !check.checked;
    }

    function stopProgress() {
      if (progressTimer) clearInterval(progressTimer);
      progressTimer = null;
      progressPolling = false;
      activeOperationId = 0;
      progress.hidden = true;
      cancelBtn.disabled = false;
    }

    function isCurrent(epoch, id) {
      return !destroyed && epoch === opEpoch && (!id || activeOperationId === id);
    }

    function startProgress(id, epoch, text) {
      activeOperationId = id;
      activeOpEpoch = epoch;
      cancelRequested = false;
      progress.hidden = false;
      progressText.textContent = text || '处理中…';
      progressBar.style.width = '12%';
      cancelBtn.disabled = false;
      if (progressTimer) clearInterval(progressTimer);
      progressTimer = setInterval(async () => {
        if (destroyed || progressPolling || activeOperationId !== id || activeOpEpoch !== epoch) return;
        progressPolling = true;
        try {
          const p = await deps.backupProgress(id);
          if (destroyed || activeOperationId !== id || activeOpEpoch !== epoch) return;
          if (!p) return;
          progressText.textContent = p.message || p.phase || '处理中…';
          if (p.total > 0) {
            const pct = Math.max(5, Math.min(100, Math.round((p.current / p.total) * 100)));
            progressBar.style.width = pct + '%';
          }
          cancelBtn.disabled = !p.cancellable || cancelRequested;
        } catch (e) {
          if (destroyed || activeOperationId !== id || activeOpEpoch !== epoch) return;
          setStatus('进度读取失败，后台操作仍可能继续；可稍后重试或取消等待。'
            + (e && e.message ? '：' + e.message : ''), true);
        } finally {
          if (activeOperationId === id && activeOpEpoch === epoch) progressPolling = false;
        }
      }, OP_POLL_MS);
    }

    function invalidatePreview(message) {
      preview = null;
      previewEpoch++;
      clear(previewPanel);
      if (message) setStatus(message, true);
      setBusy(busy);
    }

    function techRow(parent, label, value) {
      const row = el(doc, 'div', 'br-tech-row');
      row.appendChild(el(doc, 'span', 'br-tech-key', label));
      row.appendChild(el(doc, 'span', 'br-tech-value', value === undefined || value === null ? '—' : value));
      parent.appendChild(row);
    }

    function componentLabel(value) {
      const map = {
        database: '数据库',
        pi_native: '旧版会话正文',
        pi_queue: '旧版队列文件',
        skills: 'Skills',
        plugins: '插件',
        archives: '讨论存档',
      };
      if (map[value]) return map[value];
      if (value.startsWith('table:')) return `数据表 ${value.slice(6)}`;
      if (value.startsWith('unknown_table:')) return `未知数据表 ${value.slice(14)}`;
      return value;
    }

    function coverageText(p) {
      if (p.legacy) {
        return p.kind === 'json'
          ? '旧 JSON 只恢复导出的记录。旧版会话与队列文件、Skills、插件及讨论存档保持不变。'
          : '旧 .db 只恢复数据库。旧版会话与队列文件、Skills、插件及讨论存档保持不变。';
      }
      if (p.kind === 'json') {
        return '替换数据库与旧版会话/队列。Skills、插件、讨论存档保留当前内容，不合并。';
      }
      return '整包替换数据库、旧版会话/队列、Skills、插件和讨论存档（全部管理工作台文件），不合并。';
    }

    function coverageSummary(p) {
      const dbRows = Object.values(p.table_counts || {}).reduce((n, v) => n + (Number(v) || 0), 0);
      const files = p.file_counts || {};
      const pi = Number(files.pi || 0);
      const skills = Number(files.skills || 0);
      const plugins = Number(files.plugins || 0);
      const archives = Number(files.archives || 0);
      const missing = (p.missing_components || []).map(componentLabel);
      const parts = p.legacy && p.kind === 'db'
        ? ['数据库（旧 .db）', '旧版会话不包含', 'Skills 不包含', '插件不包含', '讨论存档不包含']
        : [`数据库 ${dbRows} 行`, `旧版会话/队列 ${pi} 文件`, `Skills ${skills} 文件`,
          `插件 ${plugins} 文件`, `讨论存档 ${archives} 文件`];
      return parts.join(' · ') + (missing.length ? ` · 缺项：${missing.join('、')}` : '');
    }

    function renderPreview(p) {
      clear(previewPanel);
      const card = el(doc, 'div', 'br-card' + (p.legacy ? ' br-legacy' : ''));
      const title = p.kind === 'json' ? 'JSON 全量包'
        : ((p.kind === 'db' || p.legacy) ? '旧数据库备份包' : '完整备份包');
      card.appendChild(el(doc, 'div', 'br-card-title', title));
      card.appendChild(el(doc, 'div', 'br-path-line', p.path || '—'));
      card.appendChild(el(doc, 'div', 'br-coverage', coverageSummary(p)));
      card.appendChild(el(doc, 'p', 'br-warn', coverageText(p)));
      card.appendChild(el(doc, 'p', 'br-muted',
        `创建时间：${p.created_at || '未知'}。恢复前会自动完整备份当前状态；`
        + '恢复后，旧版会话授权和待审批请求将失效，旧版后台任务不会自动运行。认证文件不打包也不删除。'));
      if ((p.external_settings_paths || []).length) {
        card.appendChild(el(doc, 'p', 'br-note',
          '包内旧外部路径不会按原值写回；恢复时按当前管理根/导出位置重新绑定：'
          + p.external_settings_paths.join('；')));
      }
      if ((p.missing_components || []).length) {
        const block = el(doc, 'div', 'br-warn');
        block.appendChild(el(doc, 'div', 'br-label', '缺项（恢复后不会自动补齐）'));
        const ul = el(doc, 'ul');
        p.missing_components.forEach((x) => ul.appendChild(el(doc, 'li', '', componentLabel(x))));
        block.appendChild(ul);
        card.appendChild(block);
      }
      if ((p.warnings || []).length) {
        const block = el(doc, 'div', 'br-warn');
        block.appendChild(el(doc, 'div', 'br-label', '警告'));
        const ul = el(doc, 'ul');
        p.warnings.forEach((x) => ul.appendChild(el(doc, 'li', '', x)));
        block.appendChild(ul);
        card.appendChild(block);
      }

      const details = el(doc, 'details', 'br-details');
      details.appendChild(el(doc, 'summary', 'br-summary', '技术详情（schema / 哈希 / 表与文件计数）'));
      techRow(details, '格式', `${p.format || '—'} / 版本 ${p.format_version ?? '—'}`);
      techRow(details, '包 kind', p.kind || '—');
      techRow(details, '创建时间', p.created_at || '—');
      techRow(details, 'schema', `包 ${p.schema_version ?? '—'} / 当前 ${p.current_schema_version ?? '—'}`);
      techRow(details, '包 SHA-256', p.package_sha256 || '—');
      techRow(details, '业务表计数', Object.entries(p.table_counts || {}).map(([k, v]) => `${k}=${v}`).join(' · ') || '—');
      techRow(details, '管理文件计数', Object.entries(p.file_counts || {}).map(([k, v]) => `${k}=${v}`).join(' · ') || '—');
      techRow(details, '总文件字节', String(p.total_file_bytes ?? '—'));
      techRow(details, '旧外部路径', (p.external_settings_paths || []).join('；') || '—');
      (p.roots || []).forEach((r) => techRow(details, `根目录 ${r.category || '—'}`,
        `${r.path || '—'}（${r.exists ? '存在' : '缺失'}，${r.file_count ?? 0} 文件）`));
      card.appendChild(details);

      const confirmLabel = el(doc, 'label', 'br-confirm');
      const check = el(doc, 'input');
      check.type = 'checkbox';
      check.className = 'br-confirm-check';
      check.dataset.brConfirm = '1';
      check.checked = false;
      confirmLabel.appendChild(check);
      confirmLabel.appendChild(el(doc, 'span', '', '我已核对以上范围，并确认整包替换'));
      card.appendChild(confirmLabel);
      const restoreBtn = el(doc, 'button', 'btn sm danger br-restore', '确认恢复（整包替换）');
      restoreBtn.type = 'button';
      restoreBtn.dataset.brRestore = '1';
      restoreBtn.disabled = true;
      restoreBtn.onclick = () => doRestore();
      card.appendChild(restoreBtn);
      if (!p.can_restore) {
        card.appendChild(el(doc, 'p', 'br-error', '此包不可恢复，请先处理上面的警告/缺项。'));
      }
      check.onchange = () => {
        restoreBtn.disabled = busy || !preview || !preview.can_restore || !check.checked;
      };
      previewPanel.appendChild(card);
      preview = p;
      setBusy(busy);
    }

    function renderCreated(r, fallbackPath) {
      clear(previewPanel);
      const card = el(doc, 'div', 'br-card');
      card.appendChild(el(doc, 'div', 'br-card-title', '备份已创建'));
      card.appendChild(el(doc, 'div', 'br-path-line', r.path || fallbackPath || '—'));
      card.appendChild(el(doc, 'p', 'br-muted', '请点击“校验 / 预览”核对包内容后再决定是否恢复。'));
      const details = el(doc, 'details', 'br-details');
      details.appendChild(el(doc, 'summary', 'br-summary', '技术详情（kind / schema / SHA / 计数）'));
      techRow(details, 'kind', r.kind || '—');
      techRow(details, 'schema', String(r.schema_version ?? '—'));
      techRow(details, '包 SHA-256', r.package_sha256 || '—');
      techRow(details, '业务表计数', Object.entries(r.table_counts || {}).map(([k, v]) => `${k}=${v}`).join(' · ') || '—');
      techRow(details, '管理文件计数', Object.entries(r.file_counts || {}).map(([k, v]) => `${k}=${v}`).join(' · ') || '—');
      techRow(details, '总文件字节', String(r.total_file_bytes ?? '—'));
      card.appendChild(details);
      previewPanel.appendChild(card);
    }

    function renderRestoreResult(result, retryEpoch) {
      if (!result) return;
      clear(previewPanel);
      const card = el(doc, 'div', 'br-card');
      card.appendChild(el(doc, 'div', 'br-card-title', '恢复完成'));
      card.appendChild(el(doc, 'p', 'br-muted',
        '当前数据已替换，恢复前的状态已自动备份。旧版会话授权已撤销，待审批请求已失效。旧版后台任务不会自动运行。'));
      card.appendChild(el(doc, 'div', 'br-path-line', `恢复前备份：${result.auto_backup_path || '—'}`));
      if (restoringAfterRestore) {
        card.appendChild(el(doc, 'p', 'br-note', '正在刷新工作台数据与插件清单…'));
      } else if (restoredRefreshError) {
        card.appendChild(el(doc, 'p', 'br-error', '恢复已完成，但刷新界面失败（可重试）：' + restoredRefreshError));
        const retry = el(doc, 'button', 'btn sm', '重试刷新');
        retry.type = 'button';
        retry.onclick = () => { refreshAfterRestore(retryEpoch); };
        card.appendChild(retry);
      }
      const details = el(doc, 'details', 'br-details');
      details.appendChild(el(doc, 'summary', 'br-summary', '技术详情（包 SHA / revision / 文件与表计数）'));
      techRow(details, '包 SHA-256', result.package_sha256 || '—');
      techRow(details, 'change revision', String(result.change_revision ?? '—'));
      techRow(details, '恢复表数', String(result.restored_tables ?? '—'));
      techRow(details, '恢复文件数', String(result.restored_files ?? '—'));
      (result.warnings || []).forEach((w, i) => techRow(details, `警告 ${i + 1}`, w));
      card.appendChild(details);
      previewPanel.appendChild(card);
    }

    async function refreshAfterRestore(epoch) {
      if (destroyed || !restoredResult || epoch !== opEpoch || restoringAfterRestore) return;
      restoringAfterRestore = true;
      restoredRefreshError = '';
      busy = true;
      setBusy(true);
      renderRestoreResult(restoredResult, epoch);
      try {
        if (onRestored) await onRestored();
        if (destroyed || epoch !== opEpoch || !restoredResult) return;
        restoringAfterRestore = false;
        restoredRefreshError = '';
        renderRestoreResult(restoredResult, epoch);
        setStatus('恢复完成，数据与插件清单已刷新。');
      } catch (e) {
        if (destroyed || epoch !== opEpoch || !restoredResult) return;
        restoringAfterRestore = false;
        restoredRefreshError = e && e.message ? e.message : String(e || '未知错误');
        renderRestoreResult(restoredResult, epoch);
        setStatus('恢复已完成，但界面刷新失败（可重试）；不会再次恢复数据。', true);
      } finally {
        if (!destroyed && epoch === opEpoch) {
          busy = false;
          setBusy(false);
        }
      }
    }

    async function doPreview(path) {
      if (busy || destroyed) return;
      restoredResult = null;
      restoredRefreshError = '';
      restoringAfterRestore = false;
      const epoch = ++previewEpoch;
      busy = true;
      setBusy(true);
      preview = null;
      clear(previewPanel);
      setStatus('正在校验包结构、路径、缺项与哈希…');
      try {
        const p = await deps.previewBackupFile(path);
        if (destroyed || epoch !== previewEpoch) return;
        if (pathInput.value.trim() !== path) {
          setStatus('路径已改变，请重新校验后再恢复。', true);
          return;
        }
        if (!p) {
          setStatus('预览未返回可核对内容，请重试。', true);
          return;
        }
        pathInput.value = p.path || path;
        renderPreview(p);
        setStatus(p.can_restore ? '校验通过，请核对范围并勾选确认。' : '此包不可恢复，请处理警告/缺项。', !p.can_restore);
      } catch (e) {
        if (destroyed || epoch !== previewEpoch) return;
        preview = null;
        clear(previewPanel);
        setStatus('预览失败（可重试）：' + (e && e.message ? e.message : e), true);
      } finally {
        if (!destroyed && epoch === previewEpoch) {
          busy = false;
          setBusy(false);
        }
      }
    }

    async function doRestore() {
      if (busy || destroyed || !preview || !preview.can_restore) return;
      const p = preview;
      const epoch = ++opEpoch;
      const operationId = randomOperationId();
      busy = true;
      setBusy(true);
      startProgress(operationId, epoch, '恢复前自动完整备份当前状态…');
      setStatus('恢复中：先备份当前状态，再校验恢复包并整包替换；失败会回滚。');
      try {
        const result = await deps.restoreFullBackup(p.path, p.package_sha256, operationId);
        if (!isCurrent(epoch, operationId)) return;
        stopProgress();
        preview = null;
        restoredResult = result;
        restoredRefreshError = '';
        renderRestoreResult(result, epoch);
        setStatus('恢复完成；恢复前状态已自动备份。正在刷新界面，请稍候。');
        await refreshAfterRestore(epoch);
      } catch (e) {
        if (!isCurrent(epoch, operationId)) return;
        stopProgress();
        setStatus('恢复失败（未自动重试）：' + (e && e.message ? e.message : e), true);
      } finally {
        if (!destroyed && epoch === opEpoch) {
          busy = false;
          setBusy(false);
        }
      }
    }

    async function doCreate(kind) {
      if (busy || destroyed) return;
      restoredResult = null;
      restoredRefreshError = '';
      restoringAfterRestore = false;
      busy = true;
      setBusy(true);
      let out;
      try {
        out = await Dialog.form({
          title: kind === 'json' ? '导出 JSON 全量数据' : '创建完整备份',
          message: '请选择实际输出位置。操作会等待安全空闲时机；等待期间可以取消。',
          okText: '开始备份',
          fields: [{
            key: 'destination', label: '输出路径', required: true,
            placeholder: kind === 'json' ? '例如 D:\\备份\\workbench-json.json' : '例如 D:\\备份\\workbench-full.json',
          }],
        });
      } catch (e) {
        if (destroyed) return;
        busy = false;
        setBusy(false);
        setStatus('无法打开输出路径对话框：' + (e && e.message ? e.message : e), true);
        return;
      }
      if (destroyed) return;
      if (!out || !String(out.destination || '').trim()) {
        busy = false;
        setBusy(false);
        return;
      }
      const destination = String(out.destination).trim();
      const pathBefore = pathInput.value;
      const epoch = ++opEpoch;
      const operationId = randomOperationId();
      cancelRequested = false;
      startProgress(operationId, epoch, '正在等待安全空闲时机…');
      setStatus(kind === 'json' ? '正在生成 JSON 全量导出…' : '正在创建完整备份…');
      try {
        const r = await deps.createFullBackup(destination, kind, operationId);
        if (!isCurrent(epoch, operationId)) return;
        stopProgress();
        if (pathInput.value === pathBefore) pathInput.value = r.path || destination;
        preview = null;
        previewEpoch++;
        renderCreated(r, destination);
        setStatus('备份完成；请核对路径与预览后再决定是否恢复。');
      } catch (e) {
        if (!isCurrent(epoch, operationId)) return;
        stopProgress();
        setStatus('备份失败（未自动重试）：' + (e && e.message ? e.message : e), true);
      } finally {
        if (!destroyed && epoch === opEpoch) {
          busy = false;
          setBusy(false);
        }
      }
    }

    createBtn.onclick = () => { doCreate('full'); };
    previewBtn.onclick = () => {
      const path = pathInput.value.trim();
      if (!path) { setStatus('请先填写备份包路径。', true); return; }
      doPreview(path);
    };
    pathInput.oninput = () => {
      if (preview && pathInput.value.trim() !== preview.path) {
        invalidatePreview('路径已改变，请重新校验后再恢复。');
      }
    };
    cancelBtn.onclick = async () => {
      if (!activeOperationId || destroyed) return;
      const id = activeOperationId;
      try {
        await deps.cancelBackupWait(id);
        if (!destroyed && activeOperationId === id) {
          cancelRequested = true;
          cancelBtn.disabled = true;
          setStatus('已请求取消等待；当前安全阶段结束后会停止。');
        }
      } catch (e) {
        if (!destroyed && activeOperationId === id) {
          setStatus('取消失败（可重试）：' + (e && e.message ? e.message : e), true);
        }
      }
    };

    function destroy() {
      destroyed = true;
      opEpoch++;
      previewEpoch++;
      activeOperationId = 0;
      activeOpEpoch = 0;
      preview = null;
      restoredResult = null;
      restoredRefreshError = '';
      restoringAfterRestore = false;
      busy = false;
      if (progressTimer) clearInterval(progressTimer);
      progressTimer = null;
      progressPolling = false;
      clear(root);
      if (root.parentNode) root.parentNode.removeChild(root);
    }

    return {
      destroy,
      create: doCreate,
      preview: doPreview,
      getState: () => ({ busy, preview, activeOperationId }),
    };
  }

  return { mount, _randomOperationId: randomOperationId };
})();
