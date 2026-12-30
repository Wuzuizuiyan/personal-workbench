/* 随手记与决定共用的就地编辑器。草稿仅存于当前 WebView，业务数据只走 api。 */
window.Capture = (() => {
  const noteDrafts = new Set();
  const decisionDrafts = new Map();
  const resolutions = new Map();
  const createdTasks = new Map();
  const archiveNotice = '项目已归档，当前只读。恢复项目后可继续处理。';
  const archiveHint = `<p class="capture-archive">${archiveNotice}</p>`;
  const projectLabel = (id) => id ? App.projectOf(id)?.name || '未知项目' : '未分项目';
  const short = (s, limit = 22) => {
    const chars = Array.from(String(s || '').trim().replace(/\s+/g, ' '));
    return chars.slice(0, limit).join('') + (chars.length > limit ? '…' : '');
  };
  const openTask = (id) => window.TaskPanel.open(id);
  const notes = (projectId = null) => Views.pool.show('notes', projectId);
  const pending = (projectId = null) => Views.decisions.show(projectId);

  // HTML dialog 负责焦点圈定与背景隔离。提交失败保留内容，落库后的刷新失败不重复写。
  function editor({ heading, icon, content, action, hint = '', cancel = '取消', destructive = false, extra = '',
    secondary = '', setup, save, remember }) {
    if (document.querySelector('.capture-overlay')) return;
    const layer = document.createElement('dialog');
    layer.className = 'capture-overlay';
    layer.setAttribute('aria-labelledby', 'capture-title');
    layer.innerHTML = `
      <header class="capture-head">
        <span class="capture-icon" aria-hidden="true">${ICO[icon]}</span>
        <h2 id="capture-title">${heading}</h2>
        ${extra}
        <button class="btn ghost capture-x" data-close title="关闭 (Esc)" aria-label="关闭">×</button>
      </header>
      <div class="capture-body">${content}</div>
      <div class="capture-error" role="alert" hidden></div>
      <footer class="capture-foot">
        ${secondary}
        <span class="capture-hint">${hint}</span>
        <button class="btn ghost" data-close>${action ? cancel : '关闭'}</button>
        ${action ? `<button class="btn ${destructive ? 'danger' : 'primary'}" data-save>${action}</button>` : ''}
      </footer>`;
    const get = (key) => layer.querySelector(`[data-key="${key}"]`);
    const alert = layer.querySelector('.capture-error');
    const primary = layer.querySelector('[data-save]');
    let busy = false;
    function error(message, input) {
      alert.hidden = false;
      alert.textContent = message;
      input?.focus();
    }
    function close() {
      if (busy || !layer.open) return;
      remember?.(get);
      layer.close();
      layer.remove();
    }
    async function submit() {
      if (!save || busy || primary.disabled || !layer.open) return;
      alert.hidden = true;
      busy = true;
      const enabled = layer.querySelectorAll('button:enabled, select:enabled, textarea:enabled, input:enabled');
      const focused = document.activeElement;
      const label = primary.textContent;
      enabled.forEach((el) => { el.disabled = true; });
      primary.textContent = '处理中…';
      let after, invalid;
      try {
        after = await save(get, (message, input) => { invalid = { message, input }; });
      } catch (e) {
        invalid = { message: e?.message || String(e), input: focused };
      } finally {
        busy = false;
        enabled.forEach((el) => { el.disabled = false; });
        primary.textContent = label;
      }
      if (invalid) return error(invalid.message, invalid.input);
      layer.close();
      layer.remove();
      if (after) {
        try { await after(); }
        catch { U.toast('已保存，未能刷新显示。请重新加载当前页面。'); }
      }
    }
    layer.querySelectorAll('[data-close]').forEach((el) => { el.onclick = close; });
    if (primary) primary.onclick = submit;
    // 防止组合键误提交，或同时关闭下层任务侧栏。
    layer.addEventListener('keydown', (e) => {
      e.stopPropagation();
      if (U.isImeComposing(e)) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        close();
      } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && save) {
        e.preventDefault();
        if (!e.repeat) submit();
      }
    });
    layer.oncancel = (e) => { e.preventDefault(); };
    // 拖选文字时指针可能移到遮罩上。只有起点和落点都在遮罩时才收起。
    let outsideStart = false;
    const outside = (e) => {
      if (e.target !== layer || e.button !== 0) return false;
      const r = layer.getBoundingClientRect();
      return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
    };
    layer.onpointerdown = (e) => { outsideStart = outside(e); };
    layer.onclick = (e) => { if (outsideStart && outside(e)) close(); outsideStart = false; };
    layer.oninput = () => { alert.hidden = true; };
    document.body.appendChild(layer);
    const focus = setup?.({ get, layer, primary, close, error });
    layer.showModal();
    layer.querySelectorAll('.capture-summary h3, .capture-summary p').forEach((el) => {
      U.clamp(el, { lines: el.tagName === 'H3' || window.innerHeight <= 680 ? 2 : 3 });
    });
    if (focus) focus.focus({ preventScroll: true });
    layer.querySelector('.capture-body').scrollTop = 0;
  }

  const ownership = `
    <div class="capture-fields">
      <label>所属项目<select data-key="project"></select></label>
      <label>所属板块<select data-key="board"></select></label>
    </div>`;

  function setScope(get, projectId, boardId) {
    const populate = (el, items, selected, empty) => {
      el.replaceChildren(new Option(empty, ''));
      for (const item of items) {
        if (!item.archived) el.add(new Option(item.name, item.id));
      }
      if (selected && !items.some((i) => i.id === selected && !i.archived)) {
        const unavailable = new Option('归属已停用，请重新选择', selected);
        unavailable.disabled = true;
        el.add(unavailable);
      }
      el.value = selected || '';
    };
    populate(get('project'), App.catalog.projects, projectId, '未分项目');
    populate(get('board'), App.catalog.boards, boardId, '未分板块');
  }

  function validScope(get, error) {
    const project = get('project'), board = get('board');
    if (project.value && !App.catalog.projects.some((p) => p.id === project.value && !p.archived)) {
      error('项目已归档或移除，请重新选择所属项目。', project);
      return false;
    }
    if (board.value && !App.catalog.boards.some((b) => b.id === board.value && !b.archived)) {
      error('板块已归档或移除，请重新选择所属板块。', board);
      return false;
    }
    return true;
  }

  // 归属下拉只改变本条的去处。切换正文须明确使用草稿菜单，因此改到已有草稿的
  // 项目，也不会覆盖写了一半的另一条。每次打开按日期和项目找上次未完成的草稿。
  function open(options = {}) {
    const defaults = App.captureTarget();
    const scope = {
      date: options.date || defaults.date,
      projectId: options.projectId !== undefined ? options.projectId : defaults.projectId,
      boardId: options.boardId !== undefined ? options.boardId : defaults.boardId,
    };
    const saved = Array.from(noteDrafts).reverse().find((d) => d.date === scope.date &&
      d.projectId === scope.projectId && (!scope.boardId || d.boardId === scope.boardId));
    let draft = saved || { ...scope, text: '' };

    function remember(get) {
      draft.text = get('content').value;
      draft.projectId = get('project').value || null;
      draft.boardId = get('board').value || null;
      noteDrafts.delete(draft);
      if (draft.text.trim()) noteDrafts.add(draft);
    }

    editor({
      heading: '随手记', icon: 'note', action: '保存随手记', cancel: '收起',
      extra: `<span class="capture-date" data-key="date"></span>
        <select class="capture-drafts" aria-label="草稿" title="切换草稿或新写一条。退出工作台后清空草稿。" data-key="drafts"></select>`,
      content: `<textarea class="capture-note" data-key="content" aria-label="内容"
        placeholder="记下一个想法、问题，或下一步要做的事…" rows="5" autofocus></textarea>${ownership}`,
      hint: 'Esc 保留草稿 · Ctrl + Enter 保存',
      remember,
      setup({ get, layer }) {
        const body = get('content'), menu = get('drafts');
        let drafts;
        function drawMenu() {
          drafts = Array.from(noteDrafts).reverse();
          menu.hidden = !drafts.length;
          menu.replaceChildren(new Option(`草稿 ${drafts.length}`, ''), new Option('新写一条', 'new'));
          menu.options[0].disabled = true;
          drafts.forEach((d, index) => {
            const label = `${d === draft ? '当前 · ' : ''}${d.date} · ${projectLabel(d.projectId)} · ${short(d.text)}`;
            menu.add(new Option(label, String(index)));
          });
          menu.value = '';
        }
        function load() {
          setScope(get, draft.projectId, draft.boardId);
          get('date').textContent = draft.date === U.todayStr() ? '今天' : draft.date;
          body.value = draft.text;
          drawMenu();
          body.focus();
          body.setSelectionRange(body.value.length, body.value.length);
        }
        menu.onchange = () => {
          const next = menu.value === 'new'
            ? { ...scope, projectId: draft.projectId, boardId: draft.boardId, text: '' }
            : drafts[Number(menu.value)];
          remember(get);
          draft = next;
          load();
        };
        body.oninput = () => {
          const hadText = noteDrafts.has(draft);
          remember(get);
          if (hadText !== noteDrafts.has(draft)) drawMenu();
        };
        // 仅在文本框失焦时重绘摘要，避免在输入时重建长菜单。
        body.onblur = () => { if (layer.open && !body.disabled) drawMenu(); };
        get('project').onchange = get('board').onchange = () => { remember(get); drawMenu(); };
        load();
        return body;
      },
      async save(get, error) {
        remember(get);
        if (!draft.text.trim()) return error('请先写下要保存的内容。', get('content'));
        if (!validScope(get, error)) return;
        const n = await api.addQuickNote(draft.date, draft.text.trim(), draft.boardId, draft.projectId);
        noteDrafts.delete(draft);
        return async () => {
          U.toast(`已保存到灵感池 · ${short(projectLabel(n.project_id))}`, { actions: [
            { label: '查看记录', onClick: () => Views.pool.show('notes', n.project_id, n.id) },
          ] });
          await App.refreshCurrentView();
        };
      },
    });
  }

  function createDecision(target = App.captureTarget()) {
    // 按打开表单时的筛选范围找回草稿，表单内改过的归属单独保留。
    const { projectId: currentProjectId, boardId: decisionBoard } = target;
    const key = JSON.stringify([currentProjectId, decisionBoard]);
    const draft = decisionDrafts.get(key);
    editor({
      heading: '新建待决定', icon: 'dec', action: '创建待决定', cancel: '收起',
      content: `
        <label>需要决定什么<input data-key="title" placeholder="例如，要保留旧版布局吗？" autofocus></label>
        <label>背景（选填）<textarea rows="3" data-key="context" placeholder="为什么需要决定，有哪些选择？"></textarea></label>
        ${ownership}
        <details data-key="more"><summary>补充来源</summary>
          <div class="capture-fields">
            <label>来源<select data-key="source_kind">
              ${U.DECISION_SOURCES.map(([k, v]) => `<option value="${k}">${U.esc(v)}</option>`).join('')}
            </select></label>
            <label>出处（选填）<input data-key="source_ref" placeholder="评审文档、会话标识…"></label>
          </div>
        </details>`,
      hint: draft ? '已恢复草稿 · Ctrl + Enter 创建' : 'Esc 保留草稿 · Ctrl + Enter 创建',
      setup({ get }) {
        setScope(get, draft ? draft.project : currentProjectId, draft ? draft.board : decisionBoard);
        get('source_kind').value = draft?.source_kind || 'manual';
        if (draft) {
          for (const field of ['title', 'context', 'source_ref']) get(field).value = draft[field];
          get('more').open = draft.more;
        }
        return get('title');
      },
      remember(get) {
        const value = { more: get('more').open };
        for (const field of ['title', 'context', 'source_kind', 'source_ref', 'project', 'board']) {
          value[field] = get(field).value;
        }
        if (value.title.trim() || value.context.trim() || value.source_ref.trim()) decisionDrafts.set(key, value);
        else decisionDrafts.delete(key);
      },
      async save(get, error) {
        const title = get('title').value.trim();
        if (!title) return error('请先写下需要决定的问题。', get('title'));
        if (!validScope(get, error)) return;
        const d = await api.createDecision({
          title, context: get('context').value.trim(),
          project_id: get('project').value || null, board_id: get('board').value || null,
          source_kind: get('source_kind').value, source_ref: get('source_ref').value.trim() || null,
        });
        decisionDrafts.delete(key);
        return async () => {
          U.toast('已创建待决定 · ' + short(projectLabel(d.project_id)));
          // 全部范围内新建不收窄列表。若显式改了归属，保持结果可见。
          const project = currentProjectId ? d.project_id : null;
          const board = decisionBoard ? d.board_id : null;
          await Views.decisions.show(project, d.id, board);
        };
      },
    });
  }

  function meta(record, when) {
    return `<div class="capture-meta">
      <span>${U.esc(projectLabel(record.project_id))}</span>
      <span>${App.boardName(record.board_id)}</span>
      <span>${U.esc(when)}</span>
    </div>`;
  }

  function note(n, linked) {
    const archived = App.isProjectHidden(n.project_id);
    editor({
      heading: '随手记', icon: 'note', action: archived ? '' : '转为待决定',
      content: `${archived ? archiveHint : ''}${meta(n, n.date)}<div class="capture-original">${U.esc(n.content)}</div>`,
      secondary: archived ? '<button class="btn" data-key="linked" hidden>查看关联决定</button>' : '',
      setup({ primary, layer, error, get, close }) {
        // 从项目直接打开时没有来源映射。查清是否已转换，再开放操作。
        const sync = () => {
          if (linked?.ambiguous) {
            if(primary){primary.disabled=true;primary.textContent='待核对主关联';}
            error('这条随手记关联了多条历史决定。请到设置的「数据与同步」中核对主关联。');
            return;
          }
          if (archived) {
            if (linked) {
              get('linked').hidden = false;
              get('linked').onclick = () => { close(); decision(linked); };
            }
            return;
          }
          primary.textContent = !linked ? '转为待决定' :
            linked.status === 'pending' ? '查看待决定' : '查看处理结果';
          primary.disabled = false;
        };
        if (linked !== undefined) {
          sync();
        } else {
          if (primary) {
            primary.disabled = true;
            primary.textContent = '正在查询…';
          }
          api.listDecisions().then((items) => {
            if (layer.open) {
              linked = U.noteDecisions(items).get(n.id);
              sync();
            }
          }).catch(() => {
            if (!layer.open || !primary) return;
            primary.textContent = '暂不可用';
            error('暂时无法确认这条随手记的转换状态，请稍后重试。');
          });
        }
      },
      save: archived ? null : async (get, error) => {
        if (linked) return () => decision(linked);
        if (App.isProjectHidden(n.project_id)) return error(archiveNotice);
        const d = await api.noteToDecision(n.id);
        return () => converted(d);
      },
    });
  }

  async function converted(d) {
    U.toast('已转为待决定，原记录已保留', { actions: [
      { label: '查看待决定', onClick: () => decision(d) },
    ] });
    await App.refreshCurrentView();
  }

  function decisionSummary(d) {
    const sourceRef = d.source_ref && d.source_ref !== d.source_note_id ? ` · ${U.esc(d.source_ref)}` : '';
    return `<section class="capture-summary">
      ${meta(d, d.created_date)}
      <h3>${U.esc(d.title)}</h3>
      ${d.context ? `<p>${U.esc(d.context)}</p>` : ''}
      <div class="capture-source">来源 ${U.esc(U.decisionSourceLabel(d.source_kind))}${sourceRef}</div>
      ${d.source_note_id ? `<details data-key="original"><summary>查看原始随手记</summary>
        <div class="capture-original">正在读取…</div></details>` : ''}
    </section>`;
  }

  // 来源按 ID 精确查询，不能用标题猜测，也不能依赖最近 500 条的默认窗口。
  function bindOriginal(get, d) {
    if (!d.source_note_id) return;
    const details = get('original'), content = details.querySelector('div');
    let loading = false;
    details.ontoggle = async () => {
      if (!details.open || loading) return;
      loading = true;
      try {
        const notes = await api.searchNotes(null, null, null, null, null, d.source_note_id);
        const n = notes.find((n) => n.id === d.source_note_id);
        content.textContent = n ? `${n.date} · ${projectLabel(n.project_id)}\n${n.content}` : '原始随手记已移除或不可用。';
      } catch {
        content.textContent = '暂时无法读取，收起后可重试。';
      } finally { loading = false; }
    };
  }

  function reviseDecision(d, op) { DecisionActions.update(d, op, editor); }
  function decisionHistory(rows) { DecisionActions.preview(rows, editor); }

  function decision(d, drop = false) {
    const taskId = d.followup?.todo_id || d.spawned_todo_id || createdTasks.get(d.id);
    const archived = App.isProjectHidden(d.project_id);
    if (archived || d.status !== 'pending') {
      const title = d.status === 'pending' ? '待决定' : d.status === 'decided' ? '已决定' : '已放弃';
      const result = d.status === 'pending' ? '' : `<div class="capture-result">
        <b>${d.status === 'decided' ? '结论' : '放弃理由'} · ${U.esc(d.decided_date)}</b>
        <div>${U.esc(d.resolution)}</div></div>`;
      editor({
        heading: title, icon: 'dec',
        content: `${archived ? archiveHint : ''}${decisionSummary(d)}${result}${DecisionActions.detail(d,true)}`,
        secondary: taskId ? '<button class="btn" data-key="task">查看后续任务</button>' : '',
        setup({ get, close }) {
          bindOriginal(get, d);
          if (taskId) get('task').onclick = () => { close(); openTask(taskId); };
        },
      });
      return;
    }

    if (!drop && Number.isInteger(d.followup_revision)) {
      DecisionActions.resolve(d, editor, decisionSummary, bindOriginal, () => decision(d,true));
      return;
    }
    const key = `${d.id}:${drop}`;
    const remembered = resolutions.get(key);
    // 保留生成待办的原有默认值。任务标题若未改，交给领域层沿用完整原题。
    const original = d.title.replace(/[\r\n]/g, '').trim();
    editor({
      heading: drop ? '放弃决定' : '做出决定', cancel: '收起',
      icon: 'dec', action: drop ? '确认放弃' : '记录并生成任务', destructive: drop,
      content: `${decisionSummary(d)}
        <label>${drop ? '放弃理由' : '你的结论'}
          <textarea data-key="answer" rows="3" placeholder="${drop ? '记录不再继续的原因…' : '写下选择和理由…'}" autofocus></textarea>
        </label>
        ${drop ? '<p class="capture-sub">放弃后保留问题和理由，移出待决定列表。</p>' :
          `<div class="capture-next">
            <label class="capture-check"><input type="checkbox" data-key="spawn" checked>同时生成一条未排期任务</label>
            <label data-key="taskLabel">任务标题（可改为下一步动作）
              <input data-key="taskTitle" placeholder="例如，移除旧版布局入口">
            </label>
          </div>`}`,
      secondary: `<button class="btn ghost" data-key="switch">${drop ? '返回决定' : '放弃此项'}</button>`,
      setup({ get, close, primary }) {
        bindOriginal(get, d);
        get('answer').value = remembered?.answer || '';
        get('switch').onclick = () => { close(); decision(d, !drop); };
        if (!drop) {
          const spawn = get('spawn');
          spawn.checked = remembered?.spawn ?? true;
          get('taskTitle').value = remembered?.taskTitle ?? original;
          spawn.onchange = () => {
            get('taskLabel').hidden = !spawn.checked;
            primary.textContent = spawn.checked ? '记录并生成任务' : '仅记录结论';
          };
          spawn.onchange();
        }
        return get('answer');
      },
      remember(get) {
        resolutions.set(key, {
          answer: get('answer').value,
          spawn: get('spawn')?.checked,
          taskTitle: get('taskTitle')?.value,
        });
      },
      async save(get, error) {
        await DecisionActions.writable(d);
        const answer = get('answer').value.trim();
        if (!answer) return error(drop ? '请填写放弃理由。' : '请先填写结论。', get('answer'));
        const spawn = !drop && get('spawn').checked;
        const title = spawn ? get('taskTitle').value.trim() : null;
        if (spawn && (!title || (title !== original && Array.from(title).length > 200))) {
          return error('任务标题请使用 1 到 200 个字符。', get('taskTitle'));
        }
        const result = drop ? await api.dropDecision(d.id, answer) :
          await api.resolveDecision(d.id, answer, spawn, title === original ? null : title);
        resolutions.delete(`${d.id}:true`);
        resolutions.delete(`${d.id}:false`);
        const id = result.spawned_todo_id;
        if (id) createdTasks.set(d.id, id);
        return async () => {
          const message = drop ? '已放弃，理由已保留' : spawn ? '已记录结论并生成未排期任务' : '结论已记录';
          U.toast(message, { actions: [id ? { label: '打开任务', onClick: () => openTask(id) }
            : { label: '查看记录', onClick: () => decision(result) }] });
          await App.refreshCurrentView();
        };
      },
    });
  }

  return { open, note, converted, decision, createDecision, notes, pending, bindOriginal, reviseDecision, decisionHistory };
})();
