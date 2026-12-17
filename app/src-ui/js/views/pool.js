/* 灵感池：随手记、转为待决定、跨类型查找。筛选与决定页互相独立。 */
Views.pool = (() => {
  let scope = 'notes';
  let searchTimer, lastProject;
  let searchSeq = 0;
  const SCOPES = [['notes', '随手记'], ['todos', '待办'], ['decisions', '决定']];
  const SCOPE_PLACEHOLDER = { notes: '搜索随手记……', todos: '搜索待办……', decisions: '搜索决定……' };
  const shortDate = (s) => s.slice(0, 4) === U.todayStr().slice(0, 4) ? s.slice(5) : s;
  function readOnly(record) {
    if (!App.isProjectHidden(record.project_id)) return false;
    U.toast('项目已归档，当前只读。恢复项目后可继续处理。');
    return true;
  }

  /** 截断提示（只信后端 truncated 旗标；绝不以 items.length === 200 猜）：
      切换范围 / 清空搜索 / 普通列表渲染时一并清掉，旧提示不残留。 */
  function syncTruncated(on) {
    const el = U.$('pool-trunc');
    if (!el) return;
    el.style.display = on ? '' : 'none';
    el.textContent = on ? '结果超过 200 条，仅显示前 200 条；请缩小搜索范围或关键词。' : '';
  }

  /** 工具行三段式（稿：左搜索 / 中 chips 独立成区可横向滚动 / 右视图切换）：
      index.html 未落地该结构时由本函数幂等补齐；原生带上 .tools / .chips / .ops 后自动 no-op。 */
  function alignTools() {
    const wrapInOps = (el, mlAuto) => {
      if (!el || el.closest('.ops')) return;
      const ops = document.createElement('span');
      ops.className = mlAuto ? 'ops ml-auto' : 'ops';
      el.parentElement.insertBefore(ops, el);
      ops.appendChild(el);
    };
    const search = U.$('pool-search');
    if (search) {
      search.classList.add('input', 'search');
      // 搜索范围 seg（搜索框旁，照 #pool-seg 同一 .seg 组件；index.html 未落地故在此动态补，幂等）
      if (!U.$('pool-scope')) {
        const seg = document.createElement('span');
        seg.className = 'seg';
        seg.id = 'pool-scope';
        seg.title = '搜索范围';
        seg.innerHTML = SCOPES
          .map(([k, cn]) => `<button${k === scope ? ' class="on"' : ''} data-scope="${k}">${cn}</button>`)
          .join('');
        search.insertAdjacentElement('afterend', seg);
      }
    }
    const chips = U.$('pool-chips');
    if (chips) {
      chips.classList.add('chips');
      chips.parentElement.classList.add('tools');
    }
    wrapInOps(U.$('pool-seg'));
  }

  /** 范围联动：占位符随范围变；「时间流 / 按板块」只对随手记有意义（其余范围隐藏，不留空操作控件） */
  function syncScope() {
    const search = U.$('pool-search');
    if (search) {
      search.placeholder = SCOPE_PLACEHOLDER[scope];
      search.setAttribute('aria-label', search.placeholder.replace(/…/g, ''));
    }
    document.querySelectorAll('#pool-scope button').forEach((b) => {
      const on = b.dataset.scope === scope;
      b.classList.toggle('on', on);
      b.setAttribute('aria-pressed', String(on));
    });
    const seg = U.$('pool-seg');
    const box = seg && seg.closest('.ops');
    if (box) box.style.display = scope === 'notes' ? '' : 'none';
  }

  // 外部定位一律按记录 ID，清理目标视图的旧筛选。
  async function show(tab, projectId = null, id = null, boardId = null) {
    if (tab === 'decisions') return Views.decisions.show(projectId, id, boardId);
    if (window.TaskPanel?.isOpen() && !TaskPanel.close()) return;
    clearTimeout(searchTimer);
    ++searchSeq;
    if (App.state.currentProjectId !== projectId) await App.setCurrentProject(projectId, { rerender: false });
    App.state.poolBoard = boardId;
    scope = 'notes';
    App.state.poolSearch = '';
    const inputId = 'pool-search';
    App.clearDrafts?.('pool', inputId, projectId || '');
    U.$(inputId).value = '';
    await App.switchView('pool');
    const stillHere = () => App.state.view === 'pool' &&
      App.state.currentProjectId === projectId && App.state.poolBoard === boardId;
    if (!id || !stillHere()) return;
    const list = U.$('pool-list');
    const row = Array.from(list.querySelectorAll('[data-record-id]')).find((el) => el.dataset.recordId === id);
    if (row) {
      row.scrollIntoView({ block: 'center' });
      row.focus({ preventScroll: true });
      row.classList.add('pool-found');
    } else if (tab === 'notes') {
      // 旧日期可能在默认 500 条之外，仍按 ID 取回原文。
      const seq = searchSeq;
      const rows = await api.searchNotes(null, null, null, null, null, id).catch(() => null);
      if (!rows || !stillHere() || seq !== searchSeq) return;
      const n = rows.find((item) => item.id === id);
      if (n) Capture.note(n);
      else U.toast('这条随手记已移除或不可用。');
    }
  }

  function refresh() {
    return render().catch((err) => App.renderViewError('pool', err));
  }

  function init() {
    alignTools();
    document.querySelectorAll('#pool-seg button').forEach((b) => {
      b.onclick = () => {
        App.state.poolMode = b.dataset.mode;
        refresh();
      };
    });
    document.querySelectorAll('#pool-scope button').forEach((b) => {
      b.onclick = () => {
        if (b.dataset.scope === scope) return;
        scope = b.dataset.scope;
        refresh();
      };
    });
    const onSearch = () => {
      ++searchSeq; // 从输入时起作废慢响应，不能等到防抖结束。
      App.state.poolSearch = U.$('pool-search').value.trim();
      clearTimeout(searchTimer);
      searchTimer = setTimeout(() => {
        if (App.state.view !== 'pool') return;
        // 仅替换结果，不重建板块、输入框，也不重复请求角标。
        App.clearViewError?.('pool');
        const result = renderList();
        const seq = searchSeq;
        result.catch((err) => {
          if (seq === searchSeq && App.state.view === 'pool') App.renderViewError('pool', err);
        });
      }, 200);
    };
    U.$('pool-search').oninput = onSearch;
    syncScope();
  }

  async function render() {
    clearTimeout(searchTimer);
    ++searchSeq;
    App.clearViewError?.('pool');
    App.updateDecBadge();
    if (lastProject !== App.state.currentProjectId) {
      if (lastProject !== undefined) {
        U.$('pool-search').value = '';
      }
      lastProject = App.state.currentProjectId;
      // 中央草稿按项目保存。取数前先恢复本项目搜索词，框内文字与结果始终一致。
      App.restoreDrafts?.('pool');
    }
    App.state.poolSearch = U.$('pool-search').value.trim();
    if (!App.state.boards.some((b) => b.id === App.state.poolBoard && !b.archived)) App.state.poolBoard = null;
    syncTruncated(false);
    // 板块筛选 chips（三段式中段：独立 chips 区，板块多时横向滚动、不挤压搜索与切换）
    const chips = U.$('pool-chips');
    chips.innerHTML = '';
    const allChip = document.createElement('button');
    allChip.className = 'chip' + (App.state.poolBoard ? '' : ' on');
    allChip.dataset.board = '';
    allChip.textContent = '全部';
    allChip.onclick = () => {
      App.state.poolBoard = null;
      refresh();
    };
    chips.appendChild(allChip);
    App.state.boards.filter((b) => !b.archived).forEach((b) => {
      const c = document.createElement('button');
      c.className = 'chip' + (App.state.poolBoard === b.id ? ' on' : '');
      c.dataset.board = b.id;
      c.innerHTML = `<i class="dot" style="background:${U.esc(b.color)}"></i>${U.esc(b.name)}`;
      c.onclick = () => {
        App.state.poolBoard = App.state.poolBoard === b.id ? null : b.id;
        refresh();
      };
      chips.appendChild(c);
    });
    document.querySelectorAll('#pool-chips button').forEach((b) => {
      b.setAttribute('aria-pressed', String(b.classList.contains('on')));
    });
    document.querySelectorAll('#pool-seg button').forEach((b) => {
      b.classList.toggle('on', b.dataset.mode === App.state.poolMode);
      b.setAttribute('aria-pressed', String(b.dataset.mode === App.state.poolMode));
    });
    syncScope();
    await renderList();
    if (App.restoreDrafts) App.restoreDrafts('pool');
  }

  /** 列表区分发（搜索范围三态共用入口）：取号 → 按范围取数渲染。范围切换 / 防抖重搜 / 重渲染
      都自增序号，在途慢响应据此丢弃——#pool-list 是随手记与待办、决定搜索共用的列表区。 */
  async function renderList() {
    syncTruncated(false); // 范围切换 / 防抖重搜：旧范围的截断提示立即清掉
    const seq = ++searchSeq;
    if (scope === 'todos') return renderTodoResults(seq);
    if (scope === 'decisions') return renderDecisionResults(seq);
    return renderNotes(seq);
  }

  /** 日分组头（稿：今天 · 10-15 周三 / 10-14 · 周二） */
  function dayHead(date) {
    const d = U.parseDate(date);
    const label = `${shortDate(date)} 周${U.WEEK_CN[d.getDay()]}`;
    return date === U.todayStr() ? `今天 · ${label}` : label;
  }

  function noteLine(n, decisions, tm) {
    const row = document.createElement('div');
    row.className = 'n-row';
    row.tabIndex = -1;
    row.dataset.recordId = n.id;
    const dc = decisions && decisions.get(n.id);
    const label = dc ? (dc.status === 'pending' ? '查看待决定' : '查看处理结果') : '转为待决定';
    row.innerHTML = `<span class="tm">${U.esc(tm)}</span>
      <i class="bd" title="${App.boardName(n.board_id)}" style="background:${U.esc(App.boardColor(n.board_id))}"></i>
      <div class="note-copy"><button class="tx u-clamp" style="-webkit-line-clamp:2" title="查看随手记">${U.esc(n.content)}</button></div>
      ${n.project_id ? `<span class="board-tag" title="${App.projectName(n.project_id)}" style="--bc:${U.esc(App.projectColor(n.project_id))}">${App.projectName(n.project_id)}</span>` : ''}
      <span class="ops">
        <button class="btn sm ghost" data-act="to-dec"${decisions ? '' : ' disabled'}>${decisions ? label : '转换状态未知'}</button>
        <button class="btn sm ghost" data-act="del" title="删除随手记" aria-label="删除随手记">×</button>
      </span>`;
    row.querySelector('.tx').onclick = () => Capture.note(n, decisions ? dc || null : undefined);
    const toDec = row.querySelector('[data-act="to-dec"]');
    const del = row.querySelector('[data-act="del"]');
    if (App.isProjectHidden(n.project_id)) {
      del.remove();
      toDec.disabled = false;
      toDec.textContent = '查看记录';
      toDec.onclick = () => Capture.note(n, dc);
      return row;
    }
    toDec.onclick = async () => {
      if (dc) return Capture.decision(dc);
      if (toDec.disabled || readOnly(n)) return;
      toDec.disabled = true;
      try { await Capture.converted(await api.noteToDecision(n.id)); }
      catch { toDec.disabled = false; } // api 已提示，保留原文
    };
    del.onclick = async () => {
      if (del.disabled || readOnly(n)) return;
      del.disabled = true;
      try { await api.deleteQuickNote(n.id); }
      catch { del.disabled = false; return; }
      U.toast('已删除随手记', {
        actions: [{
          label: '撤销',
          onClick: async () => {
            if (readOnly(n)) return;
            try { await api.restoreQuickNote(n.id); refresh(); }
            catch { /* api 已显示失败原因 */ }
          },
        }],
      });
      refresh();
    };
    return row;
  }

  async function renderNotes(seq) {
    const list = U.$('pool-list');
    const [raw, allDecisions] = await Promise.all([
      api.searchNotes(App.state.poolSearch || null, App.state.poolBoard, null, null, App.state.currentProjectId),
      api.listDecisions(null).catch(() => null),
    ]);
    const ns = raw
      // 归档项目的灵感默认隐藏（数据保留）；「全部」下生效，选中具体项目时过滤即已限定
      .filter((n) => App.state.currentProjectId || !App.isProjectHidden(n.project_id));
    const bySource = allDecisions && new Map(allDecisions.filter((d) => d.source_note_id).map((d) => [d.source_note_id, d]));
    if (seq !== searchSeq) return; // 已有更新请求
    list.innerHTML = '';
    if (!ns.length) {
      list.innerHTML = '<div class="empty">没有匹配的随手记</div>';
      return;
    }
    const addRow = (n, tm) => list.appendChild(noteLine(n, bySource, tm));
    if (App.state.poolMode === 'time') {
      let day = null;
      ns.forEach((n) => {
        if (n.date !== day) {
          day = n.date;
          const head = document.createElement('div');
          head.className = 'n-day';
          head.textContent = dayHead(n.date);
          list.appendChild(head);
        }
        addRow(n, U.timeOf(n.created_at) || n.date.slice(5));
      });
    } else {
      const groups = new Map();
      ns.forEach((n) => {
        const k = n.board_id || '';
        if (!groups.has(k)) groups.set(k, []);
        groups.get(k).push(n);
      });
      // 板块顺序按设置排序；悬空 board_id（板块已删）兜底归入「未知板块」组，未分板块最后
      const UNKNOWN_BOARD = '__unknown__';
      const knownIds = new Set(App.state.boards.map((b) => b.id));
      const dangling = [...groups.keys()].filter((k) => k && !knownIds.has(k));
      if (dangling.length) {
        groups.set(UNKNOWN_BOARD, dangling.flatMap((k) => groups.get(k)));
      }
      const orderedKeys = App.state.boards.map((b) => b.id).filter((k) => groups.has(k));
      if (groups.has(UNKNOWN_BOARD)) orderedKeys.push(UNKNOWN_BOARD);
      if (groups.has('')) orderedKeys.push('');
      orderedKeys.forEach((k) => {
        const g = groups.get(k);
        const gt = document.createElement('div');
        gt.className = 'group-title';
        const unknown = k === UNKNOWN_BOARD;
        gt.innerHTML = `<i style="background:${unknown ? App.boardColor(null) : App.boardColor(k || null)}"></i>${unknown ? '未知板块' : App.boardName(k || null)} · ${g.length} 条`;
        list.appendChild(gt);
        g.forEach((n) => addRow(n, shortDate(n.date)));
      });
    }
    // 先写完全部记录，再一次读出溢出的正文，避免默认窗口的 500 行逐条触发布局。
    const text = Array.from(list.querySelectorAll('.tx'));
    const longNotes = new Set(text.filter((el) => el.scrollHeight > el.clientHeight + 1));
    text.forEach((el) => {
      if (!longNotes.has(el)) {
        // 窗口以后缩窄也不应让没有展开按钮的短文丢字。
        el.classList.remove('u-clamp');
        el.style.webkitLineClamp = '';
        return;
      }
      const toggle = document.createElement('button');
      toggle.className = 'u-clamp-btn';
      toggle.setAttribute('aria-expanded', 'false');
      toggle.textContent = '展开全文';
      toggle.onclick = () => {
        const expanded = el.classList.toggle('open');
        el.style.webkitLineClamp = expanded ? 'unset' : '2';
        toggle.setAttribute('aria-expanded', String(expanded));
        toggle.textContent = expanded ? '收起' : '展开全文';
      };
      el.after(toggle);
    });
  }

  // 任务标题进入同一个任务面板，状态按钮独立，避免误触更新。
  function todoRow(t) {
    const done = !!t.done || t.status === 'done';
    const md = (s) => s === U.todayStr() ? '今天' : shortDate(s);
    const row = document.createElement('div');
    row.className = 'row' + (done ? ' done' : '');
    row.dataset.recordId = t.id;
    row.style.setProperty('--bc', App.boardColor(t.board_id));
    const finished = t.done_at ? `完成于 ${md(t.done_at.slice(0, 10))}` : '已完成';
    const when = [t.start_date ? `${md(t.start_date)}开工` : '未排期',
      t.due_date ? `${md(t.due_date)}截止` : ''].filter(Boolean).join(' · ');
    const bits = [
      t.project_id ? App.projectName(t.project_id) : '',
      t.status === 'doing' ? '进行中' : '',
      U.esc(done ? finished : when),
    ].filter(Boolean);
    const overdue = !done && !!t.due_date && t.due_date < U.todayStr();
    row.innerHTML = `<button class="cb${done ? ' on' : ''}" aria-label="${done ? '重新打开' : '标为完成'}">${done ? '✓' : ''}</button>
      <button class="main pool-task" aria-haspopup="dialog"><span class="t">${U.esc(t.title)}</span>
        <span class="meta">${bits.join(' · ')}</span></button>
      ${overdue ? '<span class="pill danger">逾期</span>' : ''}`;
    row.querySelector('.pool-task').onclick = () => TaskPanel.open(t.id);
    row.querySelector('.cb').disabled = App.isProjectHidden(t.project_id);
    row.querySelector('.cb').onclick = async (e) => {
      if (e && e.stopPropagation) e.stopPropagation();
      const toggle = row.querySelector('.cb');
      if (toggle.disabled || readOnly(t)) return;
      toggle.disabled = true;
      try { await api.toggleTodo(t.id); refresh(); }
      catch { toggle.disabled = false; }
    };
    return row;
  }

  /** 待办搜索结果（E1 T1）：keyword 走 list_todos_range 扩参（范围 T2 = title / note），
      分组口径同随手记「按板块」——板块按设置排序、悬空 board_id 归「未知板块」、未分板块最后。 */
  async function renderTodoResults(seq) {
    const list = U.$('pool-list');
    // 全量窗口 + include_backlog，与看板取数同参；关键词面走严格分页契约 {items, truncated}
    const raw = await api.listTodosPage('2000-01-01', '2100-01-01', App.state.poolBoard, true,
      App.state.currentProjectId, App.state.poolSearch || null);
    // 兼容旧数组返回只用于滚动迁移；截断只信对象里的 truncated 旗标
    const page = Array.isArray(raw) ? { items: raw, truncated: false } : (raw || {});
    const ts = (page.items || [])
      // 归档项目的任务默认隐藏（数据保留）；「全部」下生效，选中具体项目时过滤即已限定
      .filter((t) => App.state.currentProjectId || !App.isProjectHidden(t.project_id));
    if (seq !== searchSeq) return; // 已有更新请求
    syncTruncated(page.truncated === true);
    list.innerHTML = '';
    if (!ts.length) {
      list.innerHTML = '<div class="empty">没有匹配的待办</div>';
      return;
    }
    const groups = new Map();
    ts.forEach((t) => {
      const k = t.board_id || '';
      if (!groups.has(k)) groups.set(k, []);
      groups.get(k).push(t);
    });
    const UNKNOWN_BOARD = '__unknown__';
    const knownIds = new Set(App.state.boards.map((b) => b.id));
    const dangling = [...groups.keys()].filter((k) => k && !knownIds.has(k));
    if (dangling.length) groups.set(UNKNOWN_BOARD, dangling.flatMap((k) => groups.get(k)));
    const orderedKeys = App.state.boards.map((b) => b.id).filter((k) => groups.has(k));
    if (groups.has(UNKNOWN_BOARD)) orderedKeys.push(UNKNOWN_BOARD);
    if (groups.has('')) orderedKeys.push('');
    orderedKeys.forEach((k) => {
      const g = groups.get(k);
      const unknown = k === UNKNOWN_BOARD;
      const gt = document.createElement('div');
      gt.className = 'group-title';
      gt.innerHTML = `<i style="background:${unknown ? App.boardColor(null) : App.boardColor(k || null)}"></i>${unknown ? '未知板块' : App.boardName(k || null)} · ${g.length} 条`;
      list.appendChild(gt);
      g.forEach((t) => list.appendChild(todoRow(t)));
    });
  }

  function decCard(dc) {
    const pending = dc.status === 'pending', dropped = dc.status === 'dropped';
    const status = pending ? '待决定' : dropped ? '已放弃' : '已决定';
    // 来源标签只认 source_kind，原随手记的 UUID 由详情里的链接替代。
    const source = U.esc(U.decisionSourceLabel(dc.source_kind));
    const ref = dc.source_ref && dc.source_ref !== dc.source_note_id ? dc.source_ref.trim() : '';
    const date = pending ? (dc.created_date === U.todayStr() ? '今天提出' : `已悬置 ${U.ageOf(dc.created_date)} 天`) :
      `${dropped ? '放弃于' : '决定于'} ${U.esc(dc.decided_date)}`;
    const card = document.createElement('div');
    card.className = `dec-card ${dc.status}`;
    card.tabIndex = -1;
    card.dataset.recordId = dc.id;
    card.innerHTML = `
      <div class="bar"></div>
      <div class="in">
        <div class="dec-top">
          <button class="ttl" title="查看决定详情">${U.esc(dc.title)}</button>
          <span class="pill${dc.status === 'decided' ? ' success' : ''}">${status}</span>
        </div>
        <div class="dec-meta">
          <span>${dc.project_id ? App.projectName(dc.project_id) : '未分项目'}</span>
          <span>${dc.board_id ? App.boardName(dc.board_id) : '跨板块'}</span>
          <span title="提出于 ${U.esc(dc.created_date)}">${date}</span>
          <span title="来源">来源 ${source}${ref ? ` · ${U.esc(ref)}` : ''}</span>
        </div>
        ${dc.context ? `<div class="dec-ctx">${U.esc(dc.context)}</div>` : ''}
        ${dc.resolution ? `<div class="dec-res"><b>${dropped ? '放弃理由' : '结论'}</b>　${U.esc(dc.resolution)}</div>` : ''}
      </div>`;
    const open = () => Capture.decision(dc);
    card.querySelector('.ttl').onclick = open;
    if (pending && !App.isProjectHidden(dc.project_id)) {
      const actions = document.createElement('div');
      actions.className = 'dec-acts';
      actions.innerHTML = '<button class="btn ghost sm">放弃并留痕</button><button class="btn primary sm">做出决定</button>';
      actions.children[0].onclick = () => Capture.decision(dc, true);
      actions.children[1].onclick = open;
      card.querySelector('.in').appendChild(actions);
    } else {
      const detail = document.createElement('button');
      detail.className = 'btn sm ghost';
      detail.textContent = '查看详情';
      detail.onclick = open;
      card.querySelector('.in').appendChild(detail);
    }
    return card;
  }

  /** 决定搜索结果（E1 T1）：卡复用 decCard 三态卡，按状态分组平铺（搜索命中即全部可见，不套折叠）；
      板块 chips 与「待决定」tab 同语义（选中具体板块时无 board_id 的决定随之隐藏）。 */
  async function renderDecisionResults(seq) {
    const list = U.$('pool-list');
    const board = App.state.poolBoard;
    // 决定搜索走严格分页契约（200 + truncated）；普通列表 tab 仍用旧数组接口
    const raw = await api.listDecisionsPage(null, App.state.currentProjectId, App.state.poolSearch || null);
    const page = Array.isArray(raw) ? { items: raw, truncated: false } : (raw || {});
    const ds = App.visibleDecisions(page.items || [])
      .filter((d) => !board || d.board_id === board);
    if (seq !== searchSeq) return; // 已有更新请求
    syncTruncated(page.truncated === true);
    list.innerHTML = '';
    if (!ds.length) {
      list.innerHTML = '<div class="empty">没有匹配的待决定</div>';
      return;
    }
    const GROUPS = [['pending', '悬置中'], ['decided', '已决定'], ['dropped', '已放弃']];
    GROUPS.forEach(([st, label]) => {
      const g = ds.filter((d) => d.status === st);
      if (!g.length) return;
      const gt = document.createElement('div');
      gt.className = 'group-title';
      gt.textContent = `${label}（${g.length}）`;
      list.appendChild(gt);
      g.forEach((dc) => list.appendChild(decCard(dc)));
    });
  }

  return { init, render, show };
})();
