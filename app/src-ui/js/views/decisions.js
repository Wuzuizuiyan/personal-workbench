/* 待决定：左侧浏览，右侧核对。仅显式操作写入，按 ID 维持选中与外部更新。 */
Views.decisions = (() => {
  const $ = id => U.$(id);
  const labels = {pending:'待决定', decided:'已决定', dropped:'已放弃'};
  const active = () => App.state.view === 'decisions';
  const tabs = () => [...document.querySelectorAll('.decision-status button')];
  let sequence = 0, timer, composing = false;
  let records = null, visible = [], truncated = false;
  const project = d => d.project_id ? App.projectName(d.project_id) : '未分项目';
  const dateOf = d => d.decided_date || d.created_date;
  function when(d) {
    const date = dateOf(d);
    if (!date) return '';
    if (date === U.todayStr()) return '今天';
    return date.startsWith(U.todayStr().slice(0, 4)) ? date.slice(5).replace('-', ' / ') : date;
  }

  function init() {
    $('dec-new').onclick = () => Capture.createDecision();
    for (const tab of tabs()) tab.onclick = () => {
      App.state.decisionStatus = tab.dataset.status;
      App.state.decisionId = null;
      paint();
    };
    $('decision-board').onchange = e => {
      App.state.decisionBoard = e.target.value || null;
      App.state.decisionId = null;
      paint();
    };
    const input = $('decision-search');
    input.addEventListener('compositionstart', () => { composing = true; });
    input.oninput = e => {
      if (e.isComposing || composing) return;
      clearTimeout(timer);
      ++sequence;
      const term = input.value.trim();
      if (term !== App.state.decisionSearch.trim()) {
        App.state.decisionStatus = term ? 'all' : 'pending';
        App.state.decisionId = null;
      }
      App.state.decisionSearch = input.value;
      timer = setTimeout(() => {
        if (active()) refresh();
      }, 180);
    };
    input.addEventListener('compositionend', () => {
      composing = false;
      input.oninput({isComposing:false});
    });
    $('decision-reset').onclick = () => {
      reset();
      refresh();
      input.focus();
    };
    $('dec-list').onkeydown = e => {
      if (e.isComposing || e.altKey || e.metaKey || e.ctrlKey || !visible.length) return;
      const i = visible.findIndex(d => d.id === App.state.decisionId);
      const at = {ArrowUp:i-1, ArrowDown:i+1, Home:0, End:visible.length-1}[e.key];
      if (at == null) return;
      e.preventDefault();
      select(visible[Math.max(0, Math.min(at,visible.length-1))], true);
    };
  }

  function reset(id=null, board=null) {
    Object.assign(App.state, {decisionId:id, decisionBoard:board, decisionSearch:'', decisionStatus:'pending'});
  }

  async function show(projectId=null, id=null, board=null) {
    if (window.TaskPanel?.isOpen() && !TaskPanel.close()) return;
    clearTimeout(timer);
    if (App.state.currentProjectId !== projectId) App.setCurrentProject(projectId, {rerender:false});
    reset(id,board);
    await App.switchView('decisions');
    if (!active() || !id || App.state.decisionId !== id) return;
    const found = $('dec-list').querySelector('[aria-current="true"]');
    if (found) { found.focus({preventScroll:true}); found.scrollIntoView({block:'nearest'}); }
  }

  // 跨项目时即刻移除旧项目的操作。载入期间不能通过状态筛选重新画出旧记录。
  function invalidateProject() {
    ++sequence;
    clearTimeout(timer);
    records = null;
    visible = [];
    truncated = false;
    const desk = $('decision-desk');
    if (!desk) return;
    desk.classList.add('is-empty');
    $('dec-list').replaceChildren();
    const detail = $('decision-detail');
    delete detail.dataset.id;
    detail.innerHTML = '<div class="decision-empty" role="status"><p>正在读取决定…</p></div>';
    $('decision-notice').hidden = true;
    for (const tab of tabs()) tab.querySelector('span').textContent = '–';
  }

  // 只在当前检索仍有效时处理响应。引导性空状态必须来自成功的查询。
  async function refresh() {
    App.clearViewError('decisions');
    try { await render(); }
    catch (error) { if (active()) App.renderViewError('decisions',error); }
  }

  async function render() {
    clearTimeout(timer);
    const seq = ++sequence;
    const {currentProjectId:pid, decisionSearch:term} = App.state;
    const input = $('decision-search');
    if (!composing && input.value !== term) input.value = term;
    const boards = App.state.boards.filter(b => !b.archived);
    if (!boards.some(b => b.id === App.state.decisionBoard)) App.state.decisionBoard = null;
    const board = $('decision-board');
    board.replaceChildren(new Option('全部板块',''), ...boards.map(b=>new Option(b.name,b.id)));
    board.value = App.state.decisionBoard || '';
    board.hidden = !boards.length;
    const current = () => active() && seq === sequence && pid === App.state.currentProjectId;
    let page;
    try {
      page = term.trim() ? await api.listDecisionsPage(null, pid, term.trim())
        : {items:await api.listDecisions(null,pid)};
    } catch (error) {
      if (!current()) return;
      invalidateProject();
      $('decision-detail').replaceChildren();
      throw error;
    }
    if (!current()) return;
    records = App.visibleDecisions(page.items || []);
    truncated = !!page.truncated;
    paint();
  }

  function paint() {
    if (!records) return;
    const state = App.state;
    const subset = records.filter(d => !state.decisionBoard || d.board_id === state.decisionBoard);
    const status = state.decisionStatus;
    const results = status === 'all' ? subset : subset.filter(d => d.status === status);
    const oldIndex = visible.findIndex(d => d.id === state.decisionId);
    const filtered = !!(state.decisionBoard || state.decisionSearch.trim());
    $('decision-reset').hidden = !filtered;
    for (const tab of tabs()) {
      const key = tab.dataset.status;
      tab.setAttribute('aria-pressed',String(status === key));
      tab.querySelector('span').textContent = key === 'all' ? subset.length : subset.filter(d=>d.status===key).length;
    }
    const notice = $('decision-notice');
    notice.hidden = !truncated;
    notice.textContent = truncated ? '匹配超过 200 条，以下计数只含前 200 条。请缩小关键词范围。' : '';
    const list = $('dec-list');
    const scroll = list.scrollTop;
    const focused = list.contains(document.activeElement);
    const detail = $('decision-detail');
    const wanted = state.decisionId;
    visible = results;
    $('decision-desk').classList.toggle('is-empty',!results.length);
    list.replaceChildren();
    if (!results.length) {
      state.decisionId = null;
      const message = filtered ? '没找到匹配的记录' :
        status === 'pending' ? '暂时没有需要拍板的问题' : '暂无' + (labels[status] || '') + '记录';
      const hint = filtered ? '换个关键词，或清除筛选再看。' :
        status === 'pending' ? '可以直接新建，也可以从灵感池把一条随手记转为待决定。' :
        '处理过的问题会保留结论或放弃理由，方便日后查找。';
      delete detail.dataset.id;
      detail.innerHTML = `<div class="decision-empty">${ICO.dec}<h2>${message}</h2><p>${hint}</p></div>`;
      return;
    }
    const selected = results.find(d => d.id === wanted) || results[Math.max(0,Math.min(oldIndex,results.length-1))];
    for (const d of results) {
      const row = document.createElement('button');
      row.className = 'decision-row';
      row.dataset.recordId = row.dataset.id = d.id;
      row.title = d.title;
      row.innerHTML = `<span class="decision-row-meta"><span>${project(d)}</span><time>${U.esc(when(d))}</time></span>
        <span class="decision-question">${U.esc(d.title)}</span>
        ${status === 'all' ? '<small>'+U.esc(labels[d.status] || '')+'</small>' : ''}`;
      row.onclick = () => select(d, false);
      list.appendChild(row);
    }
    list.scrollTop = wanted ? scroll : 0;
    select(selected,focused);
  }

  function select(d, focus) {
    const list = $('dec-list');
    for (const row of list.children) {
      const selected = row.dataset.recordId === d.id;
      row.setAttribute('aria-current',String(selected));
      row.tabIndex = selected ? 0 : -1;
      if (selected && focus) { row.focus({preventScroll:true}); row.scrollIntoView({block:'nearest'}); }
    }
    const detail = $('decision-detail');
    const same = detail.dataset.id === d.id;
    const reading = detail.querySelector('.decision-reading');
    const scroll = same ? reading?.scrollTop || 0 : 0;
    const expanded = same && detail.querySelector('details')?.open;
    const focused = detail.contains(document.activeElement) && document.activeElement;
    const keep = same && focused && detail.dataset.status === d.status &&
      ['summary', '.decision-reading', '[data-drop]', '[data-open]', '[data-step="-1"]', '[data-step="1"]']
        .find(selector => focused.matches(selector));
    detail.dataset.status = d.status;
    detail.dataset.id = App.state.decisionId = d.id;
    const pending = d.status === 'pending', dropped = d.status === 'dropped';
    const source = d.source_ref && d.source_ref !== d.source_note_id ? d.source_ref : '';
    const index = visible.indexOf(d);
    detail.innerHTML = `
      <div class="decision-strip">
        <strong class="${pending ? 'is-pending' : ''}">${labels[d.status]}</strong>
        <time>${U.esc(d.created_date)} 提出</time>
        <div class="decision-step">
          <button aria-label="上一条决定" data-step="-1" ${index ? '' : 'disabled'}>${ICO.back}</button>
          <span>${index+1} / ${visible.length}</span>
          <button aria-label="下一条决定" data-step="1" ${index+1 === visible.length ? 'disabled' : ''}>${ICO.forward}</button>
        </div>
      </div>
      <div class="decision-reading" tabindex="0">
        <h2>${U.esc(d.title)}</h2>
        <div class="decision-meta"><span>${project(d)}</span>${d.board_id ? '<span>'+App.boardName(d.board_id)+'</span>' : ''}</div>
        ${d.resolution ? `<section class="decision-verdict"><h3>${dropped ? '放弃理由' : '结论'} · ${U.esc(d.decided_date)}</h3><p>${U.esc(d.resolution)}</p></section>` : ''}
        ${d.context ? `<section><h3>背景</h3><p>${U.esc(d.context)}</p></section>` : ''}
        <section class="decision-source"><h3>来源</h3><p>${U.esc(U.decisionSourceLabel(d.source_kind))}${source ? ' · '+U.esc(source) : ''}</p>
          ${d.source_note_id ? '<details><summary>查看原始随手记</summary><div>正在读取…</div></details>' : ''}
        </section>
      </div>
      <div class="decision-actions">
        ${pending ? '<button class="btn ghost" data-drop>放弃并留痕</button>' : ''}
        <button class="btn primary" data-open>${pending ? '做出决定' : '查看记录'}${ICO.right}</button>
      </div>`;
    detail.querySelector('[data-open]').onclick = () => Capture.decision(d);
    const drop = detail.querySelector('[data-drop]');
    if (drop) drop.onclick = () => Capture.decision(d,true);
    const original = detail.querySelector('details');
    if (original) {
      Capture.bindOriginal(() => original, d);
      if (expanded) original.open = true;
    }
    detail.querySelector('.decision-reading').scrollTop = scroll;
    if (focused) {
      const target = keep && detail.querySelector(keep);
      const fallback = list.querySelector('[aria-current="true"]');
      (target && !target.disabled ? target : fallback)?.focus({preventScroll:true});
    }
    for (const b of detail.querySelectorAll('[data-step]')) b.onclick = () => {
      select(visible[index+Number(b.dataset.step)], true);
    };
  }

  return {init, render, show, invalidateProject};
})();
