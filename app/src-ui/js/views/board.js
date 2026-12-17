/* 看板是一级入口。boardId=null 汇总所有板块和未分板块的任务；
   里程碑与进度只在选定板块时可操作。跨列拖放、按钮移列共用一个状态写入口。 */
Views.board = (() => {
  const COLS = [
    { key: 'todo', label: '待办', empty: '暂无待办任务' },
    { key: 'doing', label: '进行中', empty: '从待办开始一项任务' },
    { key: 'done', label: '已完成', empty: '完成的任务会显示在这里' },
  ];
  const MIME = 'application/x-todo-status';
  const statusOf = (t) => t.status || (t.done ? 'done' : 'todo');
  const DONE_WINDOW_DAYS = 14;
  const expandedOptions = new Set();
  const pending = new Set();
  let doneExpanded = false;
  let dragCtx = null;
  let deferredRefresh = false;
  let revision = 0;
  let activeScope;
  let picker;
  let manageBoards;
  let addTask;
  let milestoneFold;

  function clearDropPos() {
    document.querySelectorAll('.kb-card.drop-above, .kb-card.drop-below')
      .forEach((x) => x.classList.remove('drop-above', 'drop-below'));
  }
  function setDropPos(el, above) {
    clearDropPos();
    if (el) el.classList.add(above ? 'drop-above' : 'drop-below');
  }

  function current(rev, boardId, projectId) {
    return rev === revision && App.state.boardId === boardId && App.state.currentProjectId === projectId;
  }

  const scopeKey = () => JSON.stringify([App.state.boardId, App.state.currentProjectId]);

  function deferDragRefresh() {
    if (!dragCtx || dragCtx.scope !== scopeKey()) return false;
    deferredRefresh = true;
    return true;
  }

  // 统一处理慢请求的重复提交。接口层显示原始错误，失败后可原地重试。
  async function write(key, fn) {
    if (pending.has(key)) return;
    pending.add(key);
    try {
      await fn();
      if (App.state.view === 'board') await App.refreshCurrentView();
    } catch (error) {
      console.error('看板操作失败', error);
    } finally { pending.delete(key); }
  }

  function clearInput(input, rev) {
    input.value = '';
    if (App.commitDraft) App.commitDraft(input, rev);
  }

  function init() {
    const back = U.$('board-back');
    back.onclick = () => App.state.currentProjectId ? App.openProject(App.state.currentProjectId) : App.switchView('pano');
    const ops = U.$('board-progress-btn').closest('.ops');
    picker = document.createElement('select');
    picker.className = 'select kb-scope';
    picker.setAttribute('aria-label', '选择板块');
    picker.onchange = async () => {
      App.state.boardId = picker.value || null;
      await App.refreshCurrentView();
    };
    ops.prepend(picker);
    manageBoards = document.createElement('button');
    manageBoards.className = 'btn kb-manage';
    manageBoards.textContent = '管理板块';
    manageBoards.hidden = true;
    manageBoards.onclick = async () => {
      await App.switchView('settings');
      if (App.state.view === 'settings') U.$('board-new-name').focus();
    };
    ops.appendChild(manageBoards);
    addTask = document.createElement('button');
    addTask.className = 'btn primary';
    addTask.textContent = '新增任务';
    addTask.onclick = () => window.TaskPanel.create({
      boardId: App.state.boardId, projectId: App.state.currentProjectId, startDate: null,
    });
    ops.appendChild(addTask);

    const input = U.$('mile-input');
    const mileHead = U.$('mile-list').closest('.card').querySelector('.card-h');
    milestoneFold = U.collapsible(mileHead, U.$('mile-list'), { key: 'board-miles', collapsed: true });
    input.setAttribute('aria-label', '新里程碑名称');
    U.$('mile-add-btn').onclick = () => {
      if (!App.state.boardId || App.boardOf(App.state.boardId)?.archived || activeScope !== scopeKey()) return;
      milestoneFold.set(false);
      U.$('mile-add').style.display = '';
      input.focus();
    };
    input.onkeydown = async (e) => {
      if (U.isImeComposing(e)) return;
      const boardId = App.state.boardId;
      const rev = App.draftRevision ? App.draftRevision(input) : 0;
      if (e.key === 'Escape') {
        clearInput(input, rev);
        U.$('mile-add').style.display = 'none';
        return;
      }
      if (e.key !== 'Enter' || !input.value.trim() || !boardId || App.boardOf(boardId)?.archived
        || (activeScope && activeScope !== scopeKey())) return;
      const raw = input.value;
      const scope = activeScope;
      // 里程碑输入框由不同板块复用。提交期间切换板块时，仍然只提交原草稿的修订。
      const submitted = rev && input.cloneNode?.(false);
      await write('mile:' + boardId, async () => {
        await api.createMilestone({ board_id: boardId, title: raw.trim() });
        if (scope === activeScope && input.value === raw) {
          clearInput(input, rev);
          U.$('mile-add').style.display = 'none';
        } else if (submitted) {
          App.commitDraft(submitted, rev);
        }
      });
    };

    U.$('board-progress-btn').onclick = async () => {
      const b = App.boardOf(App.state.boardId);
      if (!b || b.archived || activeScope !== scopeKey()) return;
      const cur = b.manual_progress === null ? '' : String(b.manual_progress);
      const v = await Dialog.prompt(`校准「${b.name}」进度`, '板块总进度（0–100%，留空恢复自动计算）', cur,
        { type: 'number', min: 0, max: 100, hint: '适用于整个板块，包含所有项目。' });
      if (v === null) return;
      const pct = v === '' ? null : Number(v);
      if (pct !== null && (!Number.isInteger(pct) || pct < 0 || pct > 100)) {
        U.toast('请输入 0–100 的整数');
        return;
      }
      await write('progress:' + b.id, () => api.setBoardManualProgress(b.id, pct));
    };
  }

  async function render() {
    if (deferDragRefresh()) return;
    const rev = ++revision;
    const b = App.state.boardId ? App.boardOf(App.state.boardId) : null;
    if (!b) App.state.boardId = null;
    const id = App.state.boardId;
    const pid = App.state.currentProjectId;
    const scope = scopeKey();
    const switching = activeScope !== scope;
    if (switching) {
      activeScope = scope;
      doneExpanded = false;
      U.$('kanban').innerHTML = '';
      U.$('mile-list').innerHTML = '';
      U.$('mile-count').textContent = '';
      U.$('mile-add').style.display = 'none';
      // 静态输入框不能沿用上个板块的修订身份。当前作用域的草稿在 render 末尾恢复。
      const input = U.$('mile-input');
      input.value = '';
      delete input.dataset.draftKeyResolved;
      delete input.dataset.draftRev;
      delete input.dataset.dirty;
    }
    U.$('board-back').textContent = pid ? '‹ 项目' : '‹ 全景';
    if (switching) U.$('board-title').textContent = '全部任务';
    U.$('board-progress-btn').hidden = !b || b.archived;
    addTask.hidden = !!b?.archived;
    const options = App.state.boards.filter((x) => !x.archived || x.id === id);
    picker.hidden = !options.length;
    manageBoards.hidden = !!options.length;
    picker.innerHTML = '<option value="">全部板块</option>' + options
      .map((x) => `<option value="${U.esc(x.id)}">${U.esc(x.name)}${x.archived ? '（已归档）' : ''}</option>`).join('');
    picker.value = id || '';
    const sub = U.$('board-sub');
    sub.textContent = '';
    U.$('mile-list').closest('.card').style.display = b ? '' : 'none';
    U.$('mile-add-btn').hidden = !b || b.archived;
    if (!b || b.archived) U.$('mile-add').style.display = 'none';

    const progress = async () => {
      if (!b) return;
      const data = await api.listBoardsProgress().catch(() => []);
      if (!current(rev, id, pid)) return;
      const bp = data.find((x) => x.id === id);
      sub.textContent = bp ? `板块总进度 ${bp.pct}% · ${bp.manual ? '手动校准' : '按完成率'}` : '';
    };
    try {
      await Promise.all([progress(), renderMilestones(b, rev, pid), renderKanban(b, rev, pid)]);
    } catch (error) {
      if (current(rev, id, pid)) throw error;
      return;
    }
    if (!current(rev, id, pid)) return;
    if (App.restoreDrafts) App.restoreDrafts('board');
    if (b && !b.archived && U.$('mile-input').value) U.$('mile-add').style.display = '';
  }

  async function renderMilestones(b, rev, pid) {
    if (!b) return;
    const miles = await api.listMilestones(b.id);
    if (!current(rev, b.id, pid)) return;
    const count = U.$('mile-count');
    const mileEl = U.$('mile-list');
    const phases = [...new Set(miles.map((m) => (m.phase || '').trim()).filter(Boolean))].sort();
    count.textContent = `${miles.filter((m) => m.done).length} / ${miles.length} 已达成${pid ? ' · 整个板块' : ''}`;
    mileEl.innerHTML = miles.length ? '' : '<div class="empty">还没有里程碑</div>';
    miles.forEach((m) => {
      const row = document.createElement('div');
      row.className = 'mile-row' + (m.done ? ' done' : '');
      row.style.setProperty('--bc', b.color);
      const target = m.done && m.done_date ? `达成于 ${m.done_date}` : m.target_date ? `目标 ${m.target_date}` : '';
      row.innerHTML = `<button class="cb${m.done ? ' on' : ''}" aria-pressed="${!!m.done}" aria-label="${m.done ? '取消达成' : '达成'} ${U.esc(m.title)}">${m.done ? '✓' : ''}</button>
        <span class="t">${U.esc(m.title)}</span>
        <span class="tg">${U.esc([m.phase, target].filter(Boolean).join(' · '))}</span>
        <span class="ops">
          <button class="btn sm" data-act="edit">编辑</button>
          <button class="btn sm" data-act="del">删除</button>
        </span>`;
      row.querySelector('.cb').disabled = !!b.archived;
      row.querySelector('.ops').hidden = !!b.archived;
      row.querySelector('[data-act="edit"]').onclick = async () => {
        const v = await Dialog.form({
          title: '编辑里程碑', okText: '保存',
          fields: [
            { key: 'title', label: '标题', value: m.title, required: true },
            { key: 'target', label: '目标日期', type: 'date', value: m.target_date || '', hint: '留空清除目标日期' },
            { key: 'phase', label: '阶段', value: m.phase || '', placeholder: '留空表示未分期', hint: '用于里程碑时间轴分段' },
          ],
          onReady: (overlay) => {
            if (!phases.length) return;
            const inp = overlay.querySelector('[data-key="phase"]');
            const list = document.createElement('datalist');
            list.id = 'mile-phase-opts';
            list.innerHTML = phases.map((p) => `<option value="${U.esc(p)}"></option>`).join('');
            overlay.querySelector('.dlg-card').appendChild(list);
            inp.setAttribute('list', list.id);
          },
        });
        if (v) await write(m.id, () => api.updateMilestone(m.id, v.title, v.target, v.phase));
      };
      row.querySelector('.cb').onclick = () => write(m.id, () => api.completeMilestone(m.id, !m.done));
      row.querySelector('[data-act="del"]').onclick = () => write(m.id, async () => {
        await api.deleteMilestone(m.id);
        U.toast('已删除里程碑', { actions: [{ label: '撤销', onClick: () => write('restore:' + m.id, () => api.restoreMilestone(m.id)) }] });
      });
      mileEl.appendChild(row);
    });
  }

  function inlineTodo(b, pid) {
    const add = document.createElement('div');
    add.className = 'note-input';
    const input = document.createElement('input');
    input.id = 'kb-todo-input';
    input.placeholder = '输入任务，回车添加';
    input.setAttribute('aria-label', '快速添加未排期任务');
    input.onkeydown = async (e) => {
      if (U.isImeComposing(e)) return;
      const rev = App.draftRevision ? App.draftRevision(input) : 0;
      if (e.key === 'Escape') { clearInput(input, rev); return; }
      if (e.key !== 'Enter' || !input.value.trim() || activeScope !== scopeKey()) return;
      const raw = input.value;
      await write('new:' + activeScope, async () => {
        await api.createTodo({ title: raw.trim(), board_id: b?.id || null, project_id: pid });
        if (input.value === raw) clearInput(input, rev);
      });
    };
    add.appendChild(input);
    return add;
  }

  async function renderKanban(b, rev, pid) {
    const id = b?.id || null;
    const all = await api.listTodosRange('0001-01-01', '9999-12-31', id, true, pid);
    if (!current(rev, id, pid) || deferDragRefresh()) return;
    const visible = all.filter((t) => pid || !App.isProjectHidden(t.project_id));
    const unfinished = visible.filter((t) => !t.done);
    U.$('board-title').textContent = unfinished.length ? `${unfinished.length} 项未完成`
      : visible.length ? '任务已全部完成' : '暂无任务';
    if (!b) {
      const overdue = unfinished.filter((t) => t.due_date && t.due_date < U.todayStr()).length;
      const backlog = unfinished.filter((t) => !t.start_date).length;
      U.$('board-sub').textContent = [
        overdue && `${overdue} 项已逾期`, backlog && `${backlog} 项未排期`,
        picker.hidden && '无需板块也可添加任务',
      ].filter(Boolean).join(' · ');
    }
    const kanban = U.$('kanban');
    const focus = document.activeElement;
    const focusedId = focus?.closest?.('.kb-card')?.dataset.todoId;
    kanban.innerHTML = '';
    COLS.forEach((col) => {
      const items = visible.filter((t) => statusOf(t) === col.key);
      items.sort((a, b) =>
        (col.key === 'done' && (b.done_at || '').localeCompare(a.done_at || '')) ||
        a.sort_order - b.sort_order || (a.created_at || '').localeCompare(b.created_at || ''));
      const context = { col: col.key, items, b, pid };
      const cutoff = U.D(-(DONE_WINDOW_DAYS - 1));
      const olderCount = col.key === 'done' ? items.filter((t) => (t.done_at || '').slice(0, 10) < cutoff).length : 0;
      const shown = olderCount && !doneExpanded ? items.slice(0, -olderCount) : items;
      const section = document.createElement('section');
      section.className = 'kcol';
      section.dataset.status = col.key;
      section.setAttribute('aria-label', col.label);
      const head = document.createElement('div');
      head.className = 'kcol-h';
      head.innerHTML = `<span class="nm">${col.label}</span><span class="cnt">${items.length}</span>`;
      const body = document.createElement('div');
      body.className = 'kcol-b';
      if (!items.length) body.innerHTML = `<div class="kcol-empty">${col.empty}</div>`;
      shown.forEach((t, i) => body.appendChild(kanbanCard(t, i, context)));
      if (olderCount > 0) {
        const fold = document.createElement('button');
        fold.className = 'k-fold';
        fold.textContent = doneExpanded ? '收起较早完成的任务' : `查看更早完成的 ${olderCount} 项`;
        fold.onclick = () => { doneExpanded = !doneExpanded; App.refreshCurrentView(); };
        body.appendChild(fold);
      }
      section.appendChild(head);
      if (col.key === 'todo' && !b?.archived) section.appendChild(inlineTodo(b, pid));
      section.appendChild(body);
      body.ondragover = (e) => {
        if (!e.dataTransfer.types.includes(MIME)) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = 'move';
        section.classList.add('drop');
        if (!e.target.closest('.kb-card')) clearDropPos();
      };
      body.ondragleave = () => section.classList.remove('drop');
      body.ondrop = async (e) => {
        e.preventDefault();
        section.classList.remove('drop');
        clearDropPos();
        if (activeScope !== scopeKey() || id !== App.state.boardId || pid !== App.state.currentProjectId) return;
        const task = visible.find((x) => x.id === e.dataTransfer.getData(MIME));
        if (!task || statusOf(task) === col.key) return;
        await moveTo(task, col.key);
      };
      kanban.appendChild(section);
    });
    // 调整顺序、写回任务状态或同步更新后，让键盘操作留在原卡片。
    if (focus?.id === 'kb-todo-input' && App.state.view === 'board') {
      U.$('kb-todo-input')?.focus({ preventScroll: true });
    } else if (focus?.className === 'k-fold' && App.state.view === 'board') {
      kanban.querySelector('.k-fold')?.focus({ preventScroll: true });
    } else if (focusedId && App.state.view === 'board') {
      const target = Array.from(kanban.querySelectorAll('.kb-card')).find((el) => el.dataset.todoId === focusedId);
      const control = target && Array.from(target.querySelectorAll('button'))
        .find((el) => el.dataset.act === focus.dataset.act && el.tagName === focus.tagName && !el.disabled && el.offsetWidth);
      (control || target?.querySelector('[data-act="open"]'))?.focus({ preventScroll: true });
    }
  }

  async function moveTo(t, status) {
    if (status === statusOf(t)) return;
    await write(t.id, async () => {
      await api.setTodoStatus(t.id, status);
      U.toast(`已移至「${COLS.find((c) => c.key === status).label}」`);
    });
  }

  function cardMeta(t) {
    const date = (s) => s.slice(0, 4) === U.todayStr().slice(0, 4) ? U.dayLabel(s) : s;
    if (t.done) return t.done_at ? U.esc(date(t.done_at.slice(0, 10))) + '完成' : '已完成';
    const start = t.start_date ? U.esc(date(t.start_date)) + '开工' : '未排期';
    if (!t.due_date) return start;
    const overdue = t.due_date < U.todayStr();
    const due = U.esc(date(t.due_date));
    return `${start} · <span class="${overdue ? 'late' : t.due_date === U.todayStr() ? 'today' : ''}">${overdue ? '已逾期 · ' : ''}${due}截止</span>`;
  }

  // 同列拖放和键盘上移/下移都提交当前可见列的完整顺序，已完成列固定按完成时间排列。
  function reorder(ctx, from, to) {
    if (activeScope !== scopeKey()) return;
    if (ctx.col === 'done' || from < 0 || to < 0 || to >= ctx.items.length || from === to) return;
    const ids = ctx.items.map((t) => t.id);
    ids.splice(to, 0, ids.splice(from, 1)[0]);
    return write('order:' + ctx.col, () => api.reorderTodos(ctx.col, ids, ctx.b?.id || null));
  }

  function draggable(el, t, index, ctx) {
    el.draggable = true;
    el.ondragover = (e) => {
      if (!e.dataTransfer.types.includes(MIME)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = 'move';
      if (!dragCtx || dragCtx.id === t.id || dragCtx.status !== ctx.col || ctx.col === 'done') {
        clearDropPos();
        return;
      }
      const rect = el.getBoundingClientRect();
      setDropPos(el, e.clientY < rect.top + rect.height / 2);
    };
    el.ondrop = async (e) => {
      const id = e.dataTransfer.getData(MIME);
      const from = ctx.items.findIndex((x) => x.id === id);
      clearDropPos();
      if (from < 0 || from === index || ctx.col === 'done') return; // 跨列由列容器处理
      e.preventDefault();
      e.stopPropagation();
      el.closest('.kcol').classList.remove('drop');
      const rect = el.getBoundingClientRect();
      const below = e.clientY >= rect.top + rect.height / 2;
      const to = index + Number(below) - Number(from < index);
      await reorder(ctx, from, to);
    };
    el.ondragstart = (e) => {
      e.dataTransfer.setData(MIME, t.id);
      e.dataTransfer.effectAllowed = 'move';
      el.classList.add('dragging');
      dragCtx = { id: t.id, status: ctx.col, scope: activeScope };
    };
    el.ondragend = () => {
      el.classList.remove('dragging');
      clearDropPos();
      dragCtx = null;
      if (deferredRefresh && App.state.view === 'board') App.refreshCurrentView();
      deferredRefresh = false;
    };
  }

  function kanbanCard(t, index, ctx) {
    const st = ctx.col;
    const el = document.createElement('article');
    el.className = 'kb-card' + (t.done ? ' done' : '');
    el.dataset.todoId = t.id;
    const project = t.project_id && !ctx.pid ? App.projectName(t.project_id) : '';
    const board = t.board_id && !ctx.b ? App.boardName(t.board_id) : '';
    const next = st === 'todo' ? 'doing' : st === 'doing' ? 'done' : 'todo';
    const label = t.done ? '重新打开' : st === 'doing' ? '完成' : '开始';
    const expanded = expandedOptions.has(t.id);
    el.style.setProperty('--bc', t.project_id ? App.projectColor(t.project_id) : App.boardColor(t.board_id));
    el.innerHTML = `<div class="kb-title">
        <button class="cb${t.done ? ' on' : ''}" aria-pressed="${!!t.done}" aria-label="${t.done ? '重开' : '完成'} ${U.esc(t.title)}">${t.done ? '✓' : ''}</button>
        <button class="t" data-act="open">${U.esc(t.title)}</button>
        <span class="grip" title="拖动任务" aria-hidden="true"></span>
      </div>
      ${st === 'doing' && t.note?.trim() ? `<p class="kb-progress" title="任务进展">${U.esc(t.note.trim())}</p>` : ''}
      ${project || board ? `<div class="kb-context"><i></i>${[project, board].filter(Boolean).join(' · ')}</div>` : ''}
      <div class="meta">${cardMeta(t)}</div>
      <div class="kb-actions">
        <button class="row-btn" data-act="move">${label}</button>
        ${!t.done ? `<button class="row-btn" data-act="schedule" title="只改开工日，保留截止日">${t.start_date ? '改期' : '排期'}</button>` : ''}
        <button class="row-btn" data-act="more" aria-expanded="${expanded}">更多</button>
      </div>
      <div class="kb-options" ${expanded ? '' : 'hidden'}>
        <div class="kb-actions">
          ${st === 'doing' ? '<button class="row-btn" data-act="return">退回待办</button>' : ''}
          ${t.done ? '' : `<button class="row-btn" data-act="up" ${index === 0 ? 'disabled' : ''}>上移</button>
            <button class="row-btn" data-act="down" ${index === ctx.items.length - 1 ? 'disabled' : ''}>下移</button>`}
          <button class="row-del" data-act="delete">删除</button>
        </div>
      </div>`;
    const button = (k) => el.querySelector(`[data-act="${k}"]`);
    button('open').onclick = () => window.TaskPanel.open(t);
    button('move').onclick = () => moveTo(t, next);
    if (st === 'doing') button('return').onclick = () => moveTo(t, 'todo');
    el.querySelector('.cb').onclick = () => write(t.id, () => api.toggleTodo(t.id));
    if (!t.done) {
      button('schedule').onclick = async () => {
        const date = await Dialog.prompt('安排开工日', '开工日期', t.start_date || U.todayStr(), {
          type: 'date', required: true, okText: '保存',
          hint: t.due_date ? `保留截止日 ${t.due_date}` : '不会改变截止日',
        });
        if (!date) return;
        await write(t.id, async () => {
          await api.scheduleTodo(t.id, date);
          U.toast(`开工日已改为 ${date}`);
        });
      };
      button('up').onclick = () => reorder(ctx, index, index - 1);
      button('down').onclick = () => reorder(ctx, index, index + 1);
    }
    button('more').onclick = () => {
      const panel = el.querySelector('.kb-options');
      panel.hidden = !panel.hidden;
      if (panel.hidden) expandedOptions.delete(t.id); else expandedOptions.add(t.id);
      button('more').setAttribute('aria-expanded', String(!panel.hidden));
    };
    button('delete').onclick = () => write(t.id, async () => {
      await api.deleteTodo(t.id);
      U.toast('已删除任务', { actions: [{ label: '撤销', onClick: () => write('restore:' + t.id, () => api.restoreTodo(t.id)) }] });
    });
    draggable(el, t, index, ctx);
    return el;
  }

  return { init, render };
})();
