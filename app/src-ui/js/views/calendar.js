/* 日历月视图：42 格 + 周序号列（进周报）；每格最多 3 条待办 + 溢出计数；backlog 拖放目标 */
window.App.registerView('calendar', (model, App) => {
  // 抽屉与计数可以独立刷新。打开抽屉后以完整列表的数目为准。
  const drawerReads = model.requests();
  const countReads = model.requests();
  // 抽屉标题栏折叠句柄（每次重新打开整抽屉都恢复展开）
  let backlogFold = null;
  // 拖拽期间不重建日历/抽屉；结束后按需补刷，避免中途抽走拖放目标/正在拖的行
  let draggedTask = null;
  let pendingRender = false;
  let pendingDrawerRefresh = false;

  function backlogPillEl() {
    const toggle = U.$('cal-backlog-toggle');
    if (!toggle) return null;
    let cnt = toggle.querySelector('.pill');
    if (!cnt) {
      cnt = document.createElement('span');
      cnt.className = 'pill';
      toggle.appendChild(cnt);
    }
    return cnt;
  }

  function setBacklogPill(n) {
    const cnt = backlogPillEl();
    if (!cnt) return;
    cnt.textContent = String(n);
    cnt.classList.remove('danger');
    cnt.title = '没有开工日的任务总数，含已完成';
    cnt.onclick = null;
  }

  // 计数失败：明确未知态 + 可重试（pill 自身点按重试，不打开抽屉）
  function setBacklogPillUnknown(msg) {
    const cnt = backlogPillEl();
    if (!cnt) return;
    cnt.textContent = '?';
    cnt.classList.add('danger');
    cnt.title = '未排期计数加载失败，点击重试' + (msg ? '：' + msg : '');
    cnt.onclick = (e) => {
      if (e && e.stopPropagation) e.stopPropagation();
      refreshBacklogCount();
    };
  }

  // 首屏独立计数：只调计数命令，绝不为了显示数字全量读取 backlog 列表
  async function refreshBacklogCount() {
    const current = countReads.begin();
    try {
      const n = await api.getBacklogCount(null);
      if (!current()) return; // 抽屉已给出更新数字 / 已有更新计数
      setBacklogPill(n+(window.TeamPersonal?.backlog().length||0));
    } catch (err) {
      if (!current()) return;
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      setBacklogPillUnknown(msg || '未知错误');
    }
  }

  function setDrawerOpen(open) {
    const d = U.$('backlog-drawer');
    const toggle = U.$('cal-backlog-toggle');
    if (!d || !toggle) return;
    d.style.display = open ? '' : 'none';
    toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    toggle.classList.toggle('on', open);
    if (!open) drawerReads.invalidate();
    if (open) {
      // 抽屉打开：作废在途的独立计数；列表结果随后是更权威的整份数字
      countReads.invalidate();
      // 每次重新打开整抽屉默认展开列表（上次的折叠不跨打开保留）
      if (backlogFold) backlogFold.set(false);
      renderBacklogDrawer();
    }
  }

  function init() {
    U.$('cal-new').onclick = () => TaskPanel.create({startDate:null});
    U.$('cal-prev').onclick = () => { shiftMonth(-1); };
    U.$('cal-next').onclick = () => { shiftMonth(1); };
    U.$('cal-today').onclick = () => {
      const today = new Date();
      model.show(today.getFullYear(), today.getMonth());
      App.renderView('calendar');
    };
    U.$('cal-month-report').onclick = () => {
      App.openReport('month', `${model.data.year}-${U.pad(model.data.month + 1)}`);
    };
    const drawerHead = U.$('backlog-drawer-h');
    if (drawerHead) {
      backlogFold = U.collapsible(drawerHead, U.$('cal-backlog-list'), { key: 'cal-backlog-list' });
    }
    const toggle = U.$('cal-backlog-toggle');
    toggle.setAttribute('aria-expanded', 'false');
    toggle.onclick = () => {
      const open = U.$('backlog-drawer').style.display === 'none';
      setDrawerOpen(open);
    };
  }

  /* backlog 抽屉：从日历内直接拖入日格排期（板块详情里的拖拽无法跨视图，这里是主路径）。
     列表读取是抽屉打开后的独立动作——首屏计数不走这里。 */
  async function renderBacklogDrawer(opts = {}) {
    if (draggedTask) {
      pendingDrawerRefresh = true;
      return;
    }
    const current = drawerReads.begin();
    const el = U.$('cal-backlog-list');
    const hadItems = !!el.querySelector('.bl-row');
    if (!opts.preserve || !hadItems) el.innerHTML = '<div class="empty">加载中…</div>';
    try {
      const personal = await api.listBacklog(null);
      const items = [...(window.TeamPersonal?.backlog()||[]),...personal];
      if (!current()) return; // 已有更新的打开/关闭动作
      if (U.$('backlog-drawer').style.display === 'none') return; // 已关闭
      if (draggedTask) { pendingDrawerRefresh = true; return; } // 拖拽中不替换正在拖的行
      // 抽屉整份列表优先：作废在途计数（含打开后才发出的计数请求），避免旧数字回盖
      countReads.invalidate();
      setBacklogPill(items.length);
      el.innerHTML = items.length ? '' : '<div class="empty">暂无未排期任务</div>';
      items.forEach((t) => {
        if(t.team){el.appendChild(TeamPersonal.drawer(t));return;}
        const item = document.createElement('div');
        item.className = 'bl-row';
        item.dataset.todoId = t.id;
        item.draggable = !t.done && !App.isProjectHidden(t.project_id);
        item.title = t.title + (item.draggable ? ' · 拖至日期排期开工，或打开详情编辑' : '');
        item.innerHTML = `<span class="grip">⋮⋮</span>
          <i class="dot" style="background:${App.boardColor(t.board_id)}"></i>
          <button type="button" class="t">${t.done?'已完成 · ':''}${U.esc(t.title)}</button>
          ${t.board_id ? `<span class="pill">${App.boardName(t.board_id)}</span>` : ''}`;
        item.querySelector('.t').onclick = () => TaskPanel.open(t);
        item.ondragstart = (e) => {
          draggedTask = t;
          e.dataTransfer.setData('application/x-backlog', t.id);
          e.dataTransfer.effectAllowed = 'move';
          item.classList.add('dragging');
        };
        item.ondragend = () => {
          item.classList.remove('dragging');
          draggedTask = null;
          if (pendingRender) {
            pendingRender = false;
            pendingDrawerRefresh = false;
            App.renderView('calendar');
          } else if (pendingDrawerRefresh) {
            pendingDrawerRefresh = false;
            renderBacklogDrawer({ preserve: true });
          }
        };
        el.appendChild(item);
      });
    } catch (err) {
      if (!current()) return;
      // 失败可重试：抽屉就地给出重试入口（api 层已 toast，视图内保留持久错误与入口）
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      el.innerHTML = '';
      const box = document.createElement('div');
      box.className = 'empty';
      box.textContent = `未排期任务加载失败：${msg || '未知错误'}`;
      const retry = document.createElement('button');
      retry.type = 'button';
      retry.className = 'btn sm';
      retry.textContent = '重试';
      retry.onclick = () => renderBacklogDrawer();
      box.appendChild(document.createElement('br'));
      box.appendChild(retry);
      el.appendChild(box);
    }
  }

  async function shiftMonth(delta) {
    let { year: y, month: m } = model.data;
    m += delta;
    if (m < 0) { m = 11; y--; }
    if (m > 11) { m = 0; y++; }
    model.show(y, m);
    // 标题（cal-title）/ 副标题（view-sub）统一由 render 写，此处不再另写一份
    await App.renderView('calendar');
  }

  async function render(isCurrent = model.begin()) {
    if (draggedTask) {
      pendingRender = true;
      refreshBacklogCount();
      return false;
    }
    const { year: y, month: m } = model.data;

    const first = new Date(y, m, 1);
    const start = new Date(first);
    start.setDate(start.getDate() - (first.getDay() + 6) % 7);
    const end = new Date(start);
    end.setDate(end.getDate() + 41);

    // 按可见 42 格窗口取数（list_calendar_todos 严格契约）；include_backlog 语义由该命令内建：
    // start 为空的 due-only 待办也要进格（日视图口径对齐）。计数走独立命令，不读全量列表。
    // 计数与网格并行启动；计数失败会落未知态并可点 pill 重试，不静默保留旧数字。
    refreshBacklogCount();
    const [todos, dates, focus] = await Promise.all([
      api.listCalendarTodos(U.fmtDate(start), U.fmtDate(end)),
      api.listCalendarNoteDates(U.fmtDate(start), U.fmtDate(end)),
      api.getWorkFocus(U.fmtDate(start),42,false),
    ]);
    if (!isCurrent()) return false; // 取数期间又翻了月 → 丢弃过期响应（标题/表头/网格一律不重建）
    if (draggedTask) {
      // 取数期间用户开始拖拽：保留当前 DOM（drop 目标/正在拖的行），dragend 后统一补刷
      pendingRender = true;
      return false;
    }
    // 标题与数据同批上屏：请求失败时不会出现「新月份标题 + 旧月份格子」
    U.$('cal-title').textContent = `${y} 年 ${m + 1} 月`;
    if (model.active()) U.$('view-sub').textContent = '';
    // 表头（首列 = 周序号列占位；类名照稿 week-cell / week-hd）
    U.$('cal-week').innerHTML = '<div class="week-cell">周</div>' + U.WEEK_CN.slice(1).concat(U.WEEK_CN[0])
      .map((w) => `<div class="week-hd">${w}</div>`).join('');
    // 分桶键 = start 优先、start 空认 due（与日视图 list_for_day 同口径）；双 null 真 backlog 落 'null' 键不渲染
    const todosByDate = {};
    todos.forEach((t) => {
      const k = t.start_date || t.due_date;
      (todosByDate[k] = todosByDate[k] || []).push(t);
    });
    const deadlines = new Map();
    for (const t of focus.deadlines) {
      if (!deadlines.has(t.due_date)) deadlines.set(t.due_date,[]);
      deadlines.get(t.due_date).push(t);
    }
    const noteDates = new Set(dates);

    const grid = U.$('cal-grid');
    grid.innerHTML = '';
    for (let i = 0; i < 42; i++) {
      const d = new Date(start);
      d.setDate(d.getDate() + i);
      const dateStr = U.fmtDate(d);

      // 每周首列：周序号 → 周报
      if (i % 7 === 0) {
        const wc = document.createElement('button');
        wc.className = 'week-cell';
        wc.textContent = 'W' + U.pad(U.isoWeek(d).week);
        wc.title = '查看该周周报';
        wc.onclick = () => {
          App.openReport('week', U.weekKeyOf(dateStr));
        };
        grid.appendChild(wc);
      }

      const isToday = dateStr === U.todayStr();
      const isWeekend = d.getDay() === 0 || d.getDay() === 6;
      const cell = document.createElement('div');
      cell.className = 'day-cell'
        + (d.getMonth() !== m ? ' other' : '')
        + (isWeekend ? ' weekend' : '')
        + (isToday ? ' today' : '');
      const dayTodos = [...(todosByDate[dateStr]||[]),...(window.TeamPersonal?.byDate(dateStr)||[])];
      const teamDue=window.TeamPersonal?.dueOn(dateStr).filter(t=>t.start_date&&t.start_date!==dateStr)||[];
      dayTodos.push(...teamDue);
      // 三段式：日期行（今天的数字包 <b> 走稿面反白样式）/ 待办 chip / 溢出按钮
      const due = deadlines.get(dateStr) || [];
      const hasNote = noteDates.has(dateStr);
      cell.dataset.date=dateStr;
      let html = `<div class="day-num">
        <button class="date-open" title="查看 ${dateStr} 日程${hasNote?' · 有随手记':''}" aria-label="${dateStr} 日视图">
          ${isToday ? `<b>${d.getDate()}</b>` : d.getDate()}${hasNote ? '<i class="note-dot"></i>' : ''}</button>
        ${due.length?`<button class="cal-due" title="${U.esc(due.map(t=>t.title).join('、'))}" aria-label="查看 ${dateStr} 截止的 ${due.length} 项任务">${due.length} 截止</button>`:''}
      </div><div class="day-todos">`;
      dayTodos.slice(0, 3).forEach((t,idx) => {
        if(t.team){html+=TeamPersonal.calendar(t,t.start_date&&t.start_date!==dateStr);return;}
        html += `<button class="todo-chip ${t.done ? 'done' : ''}" data-todo-id="${U.esc(t.id)}" data-position="${idx}" title="${U.esc(t.title)}" style="--bc:${U.esc(App.boardColor(t.board_id))}">${U.esc(t.title)}</button>`;
      });
      if (dayTodos.length > 3) html += `<button type="button" class="chip-more" title="查看当日全部 ${dayTodos.length} 项">+${dayTodos.length - 3} 更多</button>`;
      cell.innerHTML = html + '</div>';
      cell.onclick = e => {
        const btn=e.target.closest('button');
        if (btn?.hasAttribute?.('data-pt')) return;
        if (btn?.classList.contains('cal-due')) {
          if (due.length === 1) return TaskPanel.open(due[0]);
          return TaskPanel.list(dateStr+' 截止',due,t=>!t.done && t.due_date===dateStr && !App.isProjectHidden(t.project_id),
            async()=> (await api.getWorkFocus(dateStr,1,false)).deadlines);
        }
        if (btn?.classList.contains('todo-chip')) return TaskPanel.open(dayTodos[+btn.dataset.position]);
        App.openDay(dateStr);
      };
      cell.ondragover = (e) => {
        if (e.dataTransfer.types.includes('application/x-backlog')) {
          e.preventDefault();
          cell.classList.add('drop-hint');
        }
      };
      cell.ondragleave = () => cell.classList.remove('drop-hint');
      cell.ondrop = async (e) => {
        e.preventDefault();
        cell.classList.remove('drop-hint');
        const id = e.dataTransfer.getData('application/x-backlog');
        const before = draggedTask;
        if (!before || before.id !== id) return;
        try {
          if (before.start_date || before.done || App.isProjectHidden(before.project_id)) {
            U.toast('这条任务已发生变化，请刷新后重试');
            return;
          }
          if (before.due_date && dateStr>before.due_date) {
            U.toast('开工日晚于截止日，请先调整日期');
            TaskPanel.open(before,{edit:true});
            return;
          }
          await api.scheduleTodo(before, dateStr);
          U.toast('已安排在 ' + dateStr + ' 开工', {actions:[{label:'查看',onClick:()=>TaskPanel.open(id)}]});
        } catch { /* api 已提示失败，下一次拖拽应以最新列表为准 */ }
        if (model.active()) await App.refreshCurrentView();
      };
      grid.appendChild(cell);
    }
    // 手动刷新 / 外部 revision 走同一 render：已打开抽屉必须重新取数，但不重置本次折叠状态
    if (U.$('backlog-drawer').style.display !== 'none') {
      renderBacklogDrawer({ preserve: true });
    }
    return true;
  }

  return { init, render };
});
