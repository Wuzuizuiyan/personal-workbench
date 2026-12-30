/* 日视图：当日待办（勾选/增删）+ 随手记 + 日报双层（A 实时聚合 / B 只追加）
   结构与类名照 design/ui/日视图-day.html：A 层指标网格 / 三卡折叠带计数 / 输入行常驻 / 已完成收起带计数。 */
window.App.registerView('day', (model, App) => {
  // 已完成子区展开态（模块级，重渲染保留；默认收起——主列表只留未完成，折叠态最多预览 3 条）
  let dayDoneExpanded = false;
  // R3 同类链路：请求代次 + 成功呈现日期——快速切日后晚到的旧 bundle 不得覆盖新日期
  let presentedDay = null;
  // 输入草稿：只存本次运行、按呈现日期分键；待办 / 随手记 / 日报追加各一份。
  // 提交 / 切日都不能静默清掉用户新输入；首次绑定保留加载期间已输入的文本。
  const DRAFTS = { todo: new Map(), note: new Map(), report: new Map() };
  let draftDay = null;
  // 三种提交各自去重（同一时刻只允许一份在途）
  let submittingTodo = false;
  let submittingNote = false;
  let submittingReport = false;

  /* 静态骨架兜底（幂等；index.html 已落地的不再重复处理）：
     - 随手记卡头计数 #day-note-count（三卡统一「标题 + 计数」）缺则补；
     - A 层指标网格第 4 格 #stat-milestones（里程碑；稿 4 格 / 静态现为 3 格）缺则补；
     - 输入行常驻（稿）：待办输入行去掉静态 display:none。 */
  function syncSkeleton() {
    const noteHead = U.$('day-note-h');
    if (noteHead && !U.$('day-note-count')) {
      const tag = document.createElement('span');
      tag.className = 'tag';
      tag.id = 'day-note-count';
      noteHead.appendChild(tag);
    }

    const metrics = U.$('day-layer-a').querySelector('.metrics');
    if (metrics && !U.$('stat-milestones')) {
      const cell = document.createElement('div');
      cell.className = 'metric';
      const v = document.createElement('div');
      v.className = 'v';
      v.id = 'stat-milestones';
      const k = document.createElement('div');
      k.className = 'k';
      k.textContent = '里程碑';
      cell.appendChild(v);
      cell.appendChild(k);
      metrics.appendChild(cell);
    }

    U.$('todo-add').style.display = '';
  }

  function draftEls() {
    return {
      todo: U.$('todo-input'),
      note: U.$('note-input'),
      report: U.$('report-b-input'),
    };
  }

  function saveDrafts(day) {
    if (!day) return;
    const els = draftEls();
    Object.keys(DRAFTS).forEach((k) => {
      if (els[k]) DRAFTS[k].set(day, els[k].value);
    });
  }

  // 首次绑定：保留加载期间用户已输入的文本（存进该日草稿），空输入才回填
  function bindFirstDrafts(day) {
    const els = draftEls();
    Object.keys(DRAFTS).forEach((k) => {
      const el = els[k];
      if (!el) return;
      if (el.value) DRAFTS[k].set(day, el.value);
      else el.value = DRAFTS[k].get(day) || '';
    });
  }

  // 切日显示时恢复该日草稿；只动输入值，不碰其他骨架
  function syncDrafts(day) {
    if (draftDay === day) return;
    if (draftDay === null) {
      draftDay = day;
      bindFirstDrafts(day);
      return;
    }
    saveDrafts(draftDay);
    draftDay = day;
    const els = draftEls();
    Object.keys(DRAFTS).forEach((k) => {
      if (els[k]) els[k].value = DRAFTS[k].get(day) || '';
    });
  }

  function init() {
    syncSkeleton();

    U.$('back-to-cal').onclick = () => App.switchView('calendar');
    function shift(n) {
      const d=U.parseDate(model.data.date);
      d.setDate(d.getDate()+n);
      App.openDay(U.fmtDate(d));
    }
    U.$('day-prev').onclick=()=>shift(-1);
    U.$('day-next').onclick=()=>shift(1);
    U.$('day-done-source').onclick=()=>presentedDay && TaskPanel.completions('day',presentedDay,presentedDay+' 完成的任务');
    U.$('todo-add-btn').onclick=()=>presentedDay && TaskPanel.create({startDate:presentedDay});
    U.$('day-note-detail').onclick=()=>presentedDay && Capture.open({date:presentedDay});
    U.$('todo-input').onkeydown = async (e) => {
      // IME 必须最先判定：组合态的 Escape 也不能清掉候选原文
      if (U.isImeComposing(e)) return;
      if (e.key === 'Escape') {
        e.target.value = '';
        if (draftDay) DRAFTS.todo.set(draftDay, '');
        return;
      }
      if (e.key !== 'Enter' || !e.target.value.trim()) return;
      if (submittingTodo) return; // 去重：提交在途时不再发第二条
      // 保存绑定实际呈现日期；未成功呈现时绝不回落到目标日期
      const day = presentedDay;
      if (!day) { U.toast('日视图尚未加载完成'); return; }
      const el = e.target;
      const raw = el.value;
      const submitted = raw.trim();
      const submittedKey = draftDay || day;
      DRAFTS.todo.set(submittedKey, raw);
      submittingTodo = true;
      try {
        await api.createTodo({ title: submitted, start_date: day });
      } catch {
        return; // 失败保留原文与草稿（api 层已 toast）
      } finally {
        submittingTodo = false;
      }
      if (DRAFTS.todo.get(submittedKey) === raw) DRAFTS.todo.delete(submittedKey);
      if (draftDay === submittedKey && el.value === raw) el.value = '';
      App.renderView('day');
    };

    U.$('note-input').onkeydown = async (e) => {
      if (U.isImeComposing(e)) return; // R10
      if (e.key !== 'Enter' || !e.target.value.trim()) return;
      if (submittingNote) return; // 去重
      const day = presentedDay;
      if (!day) { U.toast('日视图尚未加载完成'); return; }
      const el = e.target;
      const raw = el.value;
      const submitted = raw.trim();
      const board = U.$('note-board').value || null;
      const submittedKey = draftDay || day;
      DRAFTS.note.set(submittedKey, raw);
      submittingNote = true;
      try {
        // 可选板块归属（默认无归属 = 未分板块，保持零摩擦）；日期 = 成功呈现日期
        await api.addQuickNote(day, submitted, board);
      } catch {
        return; // 失败保留原文与草稿
      } finally {
        submittingNote = false;
      }
      if (DRAFTS.note.get(submittedKey) === raw) DRAFTS.note.delete(submittedKey);
      if (draftDay === submittedKey && el.value === raw) el.value = '';
      App.renderView('day');
    };

    const addSection = async () => {
      const ta = U.$('report-b-input');
      if (!ta) return;
      const raw = ta.value;
      const submitted = raw.trim();
      if (!submitted) return;
      if (submittingReport) return; // 去重
      // 追加绑定成功呈现的日期：加载失败或切日请求在途时不写到新日期
      const day = presentedDay;
      if (!day) { U.toast('日报尚未加载完成'); return; }
      const submittedKey = draftDay || day;
      DRAFTS.report.set(submittedKey, raw);
      const btn = U.$('report-b-add');
      submittingReport = true;
      if (btn) { btn.disabled = true; btn.textContent = '追加中…'; }
      try {
        await api.appendReportSection('day', day, submitted);
      } catch (err) {
        const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
        U.toast('追加失败：' + (msg || '未知错误'));
        return; // 失败保留原文与草稿
      } finally {
        submittingReport = false;
        if (btn) { btn.disabled = false; btn.textContent = '追加'; }
      }
      if (DRAFTS.report.get(submittedKey) === raw) DRAFTS.report.delete(submittedKey);
      if (draftDay === submittedKey && ta.value === raw) ta.value = '';
      App.renderView('day');
    };
    U.$('report-b-add').onclick = addSection;
    U.$('report-b-input').onkeydown = (e) => {
      if (U.isImeComposing(e)) return; // R10
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) addSection();
    };

    // 草稿随输入写本次运行内存（按呈现日期分键）
    [['todo-input', 'todo'], ['note-input', 'note'], ['report-b-input', 'report']].forEach(([id, k]) => {
      const el = U.$(id);
      if (!el) return;
      el.oninput = (e) => { if (draftDay) DRAFTS[k].set(draftDay, e.target.value); };
    });

    U.$('day-export').onclick = async () => {
      const day = presentedDay;
      if (!day) { U.toast('日报尚未加载完成'); return; }
      try {
        const path = await api.exportReport('day', day);
        U.toast('已导出：' + path);
      } catch { /* api 层已 toast；禁止 unhandled */ }
    };

    // 三张卡接入可折叠（默认展开，录入高频不挡手；收起态会话内保留）
    U.collapsible(U.$('day-todo-h'), [U.$('day-todos'), U.$('todo-add')], { key: 'day-todo' });
    U.collapsible(U.$('day-note-h'), [U.$('day-notes'), U.$('day-note-input')], { key: 'day-note' });
    U.collapsible(U.$('day-report-h'), [U.$('day-layer-a'), U.$('day-layer-b')], { key: 'day-report' });
  }

  function todoRow(t, dateStr) {
    if(t.team)return TeamPersonal.dayRow(t);
    const row = document.createElement('div');
    row.className = 'row' + (t.done ? ' done' : '');
    row.style.setProperty('--bc', App.boardColor(t.board_id));
    const archived=App.isProjectHidden(t.project_id);
    const meta = [
      t.status==='doing' ? '进行中' : '',
      t.project_id ? App.projectName(t.project_id) : '',
      t.board_id ? App.boardName(t.board_id) : '',
      t.done && t.done_at ? '完成于 ' + U.esc(t.done_at.slice(0,10)===dateStr ? U.timeOf(t.done_at) : t.done_at.slice(0,10)) : '',
      !t.done && t.due_date && t.due_date!==dateStr ? U.esc(U.dayLabel(t.due_date))+'截止' : '',
      archived?'已归档':''
    ].filter(Boolean).join(' · ');
    row.innerHTML = `<button class="cb${t.done ? ' on' : ''}" aria-label="${t.done?'重新打开':'标为完成'} ${U.esc(t.title)}" aria-pressed="${t.done}" ${archived?'disabled':''}>${t.done ? '✓' : ''}</button>
      <button class="day-task" title="${U.esc(t.title)}"><span class="t">${U.esc(t.title)}</span>${meta ? `<span class="meta">${meta}</span>` : ''}</button>
      ${t.due_date === dateStr && !t.done ? '<span class="pill danger">当天截止</span>' : ''}
      ${!archived && t.done ? '<button class="btn sm done-stamp">修改完成时间</button>':''}`;
    row.dataset.todoId = t.id;
    row.querySelector('.day-task').onclick = () => TaskPanel.open(t);
    const check = row.querySelector('.cb');
    const refreshTask = () => App.renderView('day');
    check.onclick = async () => {
      if (check.disabled) return;
      check.disabled=true;
      try {
        const {applied}=await api.completeTodo(t,!t.done);
        if (applied) {
          U.toast(t.done?'已重新打开任务':'任务已完成',{actions:[{label:'查看任务',onClick:()=>TaskPanel.open(t.id)}]});
        } else {
          U.toast('任务已是目标状态，已载入最新内容');
        }
      } catch { /* api 已提示，仍刷新过期行 */ }
      finally { await refreshTask(); check.disabled=false; }
    };
    if (!archived && t.done) row.querySelector('.done-stamp').onclick = async () => {
      const value = await Dialog.form({
        title:'修改完成时间',okText:'保存',
        fields:[{key:'done_at',label:'完成时间',value:t.done_at||'',placeholder:'YYYY-MM-DD HH:MM:SS'}]
      });
      if (!value?.done_at || value.done_at===t.done_at) return;
      try { await api.completeTodo(t,true,value.done_at); }
      catch { /* api 已提示，仍刷新过期行 */ }
      finally { await refreshTask(); }
    };
    return row;
  }
  function renderCrossDay(date,scheduled,deadlines) {
    const block=U.$('day-due');
    const ids=new Set(scheduled.map(t=>t.id));
    const other=deadlines.filter(t=>!ids.has(t.id));
    block.hidden=!other.length;
    block.innerHTML='';
    if (!other.length) return;
    const lead=document.createElement('button');
    lead.className='day-due-main';
    lead.innerHTML=ICO.flag+`<span>另外有 <b>${other.length}</b> 项跨日任务在这天截止</span>`;
    lead.onclick=()=>other.length===1?TaskPanel.open(other[0]):TaskPanel.list(date+' 跨日截止',other,
      t=>!t.done && t.due_date===date && t.start_date && t.start_date!==date && !App.isProjectHidden(t.project_id),
      async()=> (await api.getWorkFocus(date,1,false)).deadlines);
    block.appendChild(lead);
    for (const t of other.slice(0,2)) {
      const b=document.createElement('button');
      b.className='day-due-item';
      const twin=other.filter(x=>x.title===t.title);
      const where=App.projectOf(t.project_id)?.name || '未分项目';
      const suffix=twin.filter(x=>x.project_id===t.project_id).length>1 ? ' #'+t.id.slice(0,8) : '';
      b.textContent=twin.length>1 ? where+suffix+' · '+t.title : t.title;
      b.title=where+suffix+' · '+t.title;
      b.onclick=()=>TaskPanel.open(t);
      block.appendChild(b);
    }
    if (other.length>2) lead.append(' · 查看全部');
  }

  async function render(isCurrent = model.begin()) {
    const dateStr = model.data.date;
    // 两路取数先完成再动 DOM（旧代码写了一半才 await decisions，切日时旧响应会覆盖新日期）
    const [bundle, allDecisions, focus] = await Promise.all([
      api.getDayBundle(dateStr),
      api.listDecisions(null).catch(() => null),
      api.getWorkFocus(dateStr,1,false),
    ]);
    if (!isCurrent()) return false; // 已有更新的日期请求
    if (model.data.date !== dateStr) return false; // 切日防御
    presentedDay = dateStr;
    // 切日显示时恢复该日草稿；首次绑定保留加载期间已输入文本
    syncDrafts(dateStr);
    const d = U.parseDate(dateStr);
    const shared=window.TeamPersonal?.byDate(dateStr)||[];
    const todos=[...bundle.todos,...shared.filter(t=>TeamPersonal.workDay(t)===dateStr)];
    const doneTodos = todos.filter((t) => t.done);
    renderCrossDay(dateStr,bundle.todos,focus.deadlines);
    const otherDates=shared.filter(t=>TeamPersonal.workDay(t)!==dateStr);
    if(otherDates.length) {
      const box=U.$('day-due');
      box.hidden=false;
      for(const t of otherDates)box.insertAdjacentHTML('beforeend',TeamPersonal.calendar(t,dateStr));
    }
    // 页头照稿：日期为主，副题带「排期 n 条 · 已完成 m 条」
    U.$('day-title').textContent = `${d.getFullYear()!==new Date().getFullYear()?d.getFullYear()+' 年 ':''}${d.getMonth() + 1} 月 ${d.getDate()} 日`;
    U.$('day-sub').textContent =
      `${dateStr === U.todayStr() ? '今天 · ' : ''}周${U.WEEK_CN[d.getDay()]} · 排期 ${todos.length} 条 · 已完成 ${doneTodos.length} 条`;

    // 随手记可选板块归属下拉（随板块缓存刷新，保留当前选择）
    const nb = U.$('note-board');
    const prevBoard = nb.value;
    nb.innerHTML = '<option value="">未分板块</option>' +
      App.catalog.boards.filter((b) => !b.archived)
        .map((b) => `<option value="${U.esc(b.id)}">${U.esc(b.name)}</option>`).join('');
    if (prevBoard && [...nb.options].some((o) => o.value === prevBoard)) nb.value = prevBoard;

    // ---- 待办卡（稿）：主列表只留未完成，已完成收进「已完成 (n)」折叠行；卡头 tag = 总条数 ----
    U.$('day-todo-count').textContent = String(todos.length);
    const todoEl = U.$('day-todos');
    todoEl.innerHTML = '';
    if (!todos.length) {
      todoEl.innerHTML = '<div class="empty">这天还没有安排任务</div>';
    } else {
      const openRows = document.createElement('div');
      openRows.className = 'rows';
      todos.filter((t) => !t.done).forEach((t) => openRows.appendChild(todoRow(t, dateStr)));
      todoEl.appendChild(openRows);
      if (doneTodos.length) {
        const doneRows = document.createElement('div');
        doneRows.className = 'rows';
        // 折叠态最多预览 3 条（保持后端返回的完成排序），展开态显示全部；展开态仅本次运行记忆
        const PREVIEW = 3;
        const renderDone = () => {
          doneRows.innerHTML = '';
          const shown = dayDoneExpanded ? doneTodos : doneTodos.slice(0, PREVIEW);
          shown.forEach((t) => doneRows.appendChild(todoRow(t, dateStr)));
        };
        if (doneTodos.length <= PREVIEW) {
          // 0/1–3 条：没有「剩余」，直接完整展示，不制造无意义的展开控件
          const head = document.createElement('div');
          head.className = 'fold-sub';
          head.textContent = `已完成 (${doneTodos.length})`;
          renderDone();
          todoEl.appendChild(head);
          todoEl.appendChild(doneRows);
        } else {
          const fold = document.createElement('button');
          fold.className = 'fold-sub';
          const syncFold = () => {
            fold.setAttribute('aria-expanded', String(dayDoneExpanded));
            const rest = doneTodos.length - PREVIEW;
            fold.innerHTML = `已完成 (${doneTodos.length}) <span class="chev">${dayDoneExpanded ? '▾' : '▸'}</span>`
              + (dayDoneExpanded ? ' · 收起' : ` · 预览 ${PREVIEW} 条，剩余 ${rest} 条`);
          };
          fold.onclick = () => { dayDoneExpanded = !dayDoneExpanded; renderDone(); syncFold(); };
          syncFold();
          renderDone();
          todoEl.appendChild(fold);
          todoEl.appendChild(doneRows);
        }
      }
    }

    // ---- 随手记卡（稿）：行 = 时间 / 正文 / 板块 pill / 悬停操作区；卡头 tag = 条数 ----
    const notes = bundle.notes;
    U.$('day-note-count').textContent = String(notes.length);
    const sameVisit = model.guard();
    const noteEl = U.$('day-notes');
    // 全量 decisions 按 source_note_id 建 Set（数据量小；后端另有幂等硬闸）
    const links = allDecisions && U.noteDecisions(allDecisions);
    noteEl.innerHTML = notes.length ? '' : '<div class="empty">还没有随手记</div>';
    notes.forEach((n) => {
      const row = document.createElement('div');
      row.className = 'note-rowx';
      const linked=links?.get(n.id);
      const where=[n.project_id && App.projectName(n.project_id),n.board_id && App.boardName(n.board_id)].filter(Boolean).join(' · ');
      const action=!links||linked?.ambiguous?'核对关联':linked?.status==='pending'?'查看待决定':linked?'查看结果':'转为待决定';
      const archived=App.isProjectHidden(n.project_id);
      row.innerHTML = `<span class="tm">${U.timeOf(n.created_at)}</span>
        <button class="tx">${U.esc(n.content)}${where?`<small>${where}</small>`:''}</button>
        <div class="ops"><button class="btn sm">${action}</button><button class="btn sm" title="删除" aria-label="删除随手记" ${archived?'disabled':''}>×</button></div>`;
      const current = () => sameVisit() && model.active() && row.isConnected !== false;
      const show=()=>current() && Capture.note(n,links?(linked||null):undefined);
      row.querySelector('.tx').onclick=show;
      const convert=row.querySelector('.ops .btn');
      convert.onclick=async()=>{
        if (!current()) return;
        if (linked?.ambiguous) return show();
        if (linked) return Capture.decision(linked);
        if (!links || archived) return show();
        if (convert.disabled) return;
        convert.disabled=true;
        try {
          const decision = await api.noteToDecision(n.id);
          if (sameVisit() && model.active()) await Capture.converted(decision);
        } catch { /* 接口已提示，可重试 */ }
        finally { convert.disabled=false; }
      };
      const remove = row.querySelector('.ops .btn:last-child');
      remove.onclick = async () => {
        if (!current() || remove.disabled || archived) return;
        remove.disabled = true;
        try { await api.deleteQuickNote(n.id); }
        catch { remove.disabled = false; return; }
        U.toast('已删除随手记', { actions: [{ label: '撤销', onClick: async () => { await api.restoreQuickNote(n.id); App.renderView('day'); } }] });
        App.renderView('day');
      };
      noteEl.appendChild(row);
    });

    // ---- 日报 A 层：指标网格（填静态 .metrics / #dist-* 挂载点；口径不变） ----
    const a = bundle.report.layer_a;
    U.$('stat-done').textContent = `${a.todos_done} / ${a.todos_total}`;
    U.$('day-done-source').hidden = !a.todos_done;
    window.TeamPersonal?.report('stat-done',dateStr,dateStr);
    U.$('stat-rate').textContent = a.completion_rate === null ? '—' : a.completion_rate + '%';
    U.$('stat-notes').textContent = String(a.notes_count);
    U.$('stat-milestones').textContent = String(a.milestones_done);
    const dist = a.board_distribution;
    const bar = U.$('dist-bar'), legend = U.$('dist-legend');
    bar.innerHTML = '';
    legend.innerHTML = '';
    if (a.todos_done > 0 && dist.length) {
      bar.innerHTML = dist.map(([bid, n]) =>
        `<i style="width:${(n / a.todos_done) * 100}%;background:${App.boardColor(bid || null)}"></i>`).join('');
      legend.innerHTML = dist.map(([bid, n]) =>
        `<span><i style="background:${App.boardColor(bid || null)}"></i>${App.boardName(bid || null)} <b>${n}</b></span>`).join('');
    } else {
      legend.innerHTML = '<span>完成待办后显示板块分布</span>';
    }

    // ---- 日报 B 层（稿 .b-item / .bm；多 section 按时间拼接，超 4 行截断 + 展开全文） ----
    const b = bundle.report.layer_b;
    // B 层内容按 pre-wrap 呈现（.b-item 保留换行）：本串不换行不留缩进，避免渲染出空行
    U.$('report-b').innerHTML = b.length
      ? b.map((s) => `<div class="b-item"><div class="bm"><span>${U.esc(s.created_at)}</span><span>${s.source === 'ai' ? 'AI' : '手写'}</span></div><div class="b-text">${U.esc(s.content)}</div></div>`).join('')
      : '写下今天的发现，方便下次回看。';
    U.$('report-b').querySelectorAll('.b-text').forEach((el) => U.clamp(el, { lines: 4 }));
    return true;
  }

  return { init, render };
});
