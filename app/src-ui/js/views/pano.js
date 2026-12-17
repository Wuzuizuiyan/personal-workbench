/* 全景首页。处理队列和接续任务见 focus.js。
   日期提醒取自 get_work_focus，未排期不混入今日安排。
   近期安排保留过去两天、未来七天和板块进度。工作历程可切换故事流、
   42 天时间条和里程碑，按实际所选模式取数。项目筛选只在项目、看板、灵感池生效。 */
Views.pano = (() => {
  const UPCOMING_DAYS = 7;
  // 「最近几天」回看窗口：未做 = 前 PAST_DAYS 个往日（不含今天）；已做 = 前 PAST_DAYS 个往日 + 今天
  const PAST_DAYS = 2;
  // 截止密度窗口默认 14 天，可切到 30 天。时间条共用 get_work_focus 的较宽日期范围。
  const DD_DAYS = 14;
  const DD_DAYS_OPTS = [14, 30];
  // 柱高刻度：按稿面示例值反推（1/2/3/4 条 → 15/29/44/58px = round(条数 × 14.5)），
  // 上限 = .dd-wrap 高 92 − 柱底 16；「无截止」柱固定 2px（.zero）
  const DD_BAR = { UNIT: 14.5, H: 76, MIN: 2 };
  // 时间条表头第三行密度刻度带：稿面 1/2/3/4 条 → 3/7/10/13px（round(条数 × 3.25)），带高 22 − 底 2
  const DD_BAND = { UNIT: 3.25, H: 20 };
  // 时间条：天粒度 42 天 = D(-7) → D(+34)；日宽 / 标签列宽对齐稿面（168px + 16px/天）；
  // 行高 / 字号 / 条高为可读性参数（2026-10-14 甘特修正），经 CSS 变量注入 .pg-gantt——调参只改这里
  const GANTT = {
    N: 42, DAYW: 16, LW: 168,
    ROW_MINH: 42,      // 条目行最小高（px）
    LABEL_PAD_Y: 10,   // 标签列纵向内边距（px）
    NAME_FS: 13,       // 条目标题字号（px）
    SUB_FS: 11,        // 日期区间 / 里程碑标签 / 板块组名字号（px）
    DAY_FS: 11,        // 表头日数字字号（px）
    BAR_H: 10,         // 跨度条高（px）
  };
  /* 宏观里程碑（第三模式 macro，2026-10-15 按 design/milestone-macro-view.md v1.1 施工）：
     纵轴 = 方向（板块），横轴 = 月格长窗，节点 = 里程碑；设计稿 §4.4 建议的常量集中点。
     行高 / 左列 / 月格 / 表头三层高经 CSS 变量注入 .pm-macro（调参只改这里，先例同 GANTT） */
  const MACRO = {
    ROWH: 30,   // 泳道行高（px，§3.2）
    LW: 120,    // 左列宽（px，§3.2：比 gantt 的 168 窄——只有名称 + 计数）
    MONW: 52,   // 月格宽（px，§3.3：12 月 ≈ 624px）
    HEAD: 54,   // 表头三层标尺总高（年 18 + 季 16 + 月 20）
    TAGMW: 34,  // 「今天」胶囊与月格的额外让位宽（px，§3.7 段名 chip 同口径）
    SEGMIN: 12, // 单节点阶段段带最小宽（px，§3.7 段带域）
    WINCAP: 36, // 「全部」档自适应上限（月，§4.6）
  };
  // 宏观窗口三档：值 = settings.pano_macro_months（'12' | '24' | 'all'，默认 '12'，§4.6）
  const MACRO_WIN = '12';
  const MACRO_WIN_OPTS = ['12', '24', 'all'];
  // render() 可接受的模式值（旧值 flow|gantt 仍被接受；pano_mode 扩值 macro，§4.6）
  const MACRO_MODES = ['flow', 'gantt', 'macro'];
  // 四态中文名（工具提示用；状态编码由后端直出，前端只取名不重判）
  const MACRO_STATE_CN = { done: '已达成', planned: '计划中', overdue: '逾期', undated: '未定档' };

  // 事件流收起态：模块级，重渲染保留、不持久化（参照 project.js collapsedFolders）。
  // 默认今天展开、往日收起；用户点过标题行的日期记入本集合，取「与默认相反」。
  const toggledDays = new Set();
  const dayCollapsed = (date) => (date !== U.todayStr()) !== toggledDays.has(date);
  // 「最近几天」两区块收起态：模块级，默认 未做 展开、已做 收起（已完成默认收纳）；
  // 今日焦点的「要做」组沿用原 upcomingCollapsed（同默认展开）
  let undoneCollapsed = false;
  let upcomingCollapsed = false;
  let doneCollapsed = true;
  // 故事流「已完成(n)」子区展开态：模块级，默认全部收起（已完成收纳，首屏重构）
  const tlDoneOpen = new Set();
  // 截止密度窗口（0 = 尚未读 settings）：pano.js 只消费这一项设置，故不进 App.state，
  // 首次 render 惰性恢复（惯例同 app.js 读 pano_stream_days / pano_mode）
  let ddDays = 0;
  // 宏观窗口档位（'' = 尚未读 settings；'12' | '24' | 'all'，默认 '12'）——惰性恢复同 ddDays；
  // 后端 REGISTRY 的 pano_macro_months（默认 '12'，校验 12/24/all）与 pano_mode 的 'macro' 扩值
  // 已随 S1 落地；读不到 / 写被拒时一律无害回落默认（§4.6）
  let macroWin = '';
  // 模式兜底恢复是否已尝试（一次性；见 restorePanoMode）
  let modeRestoreTried = false;
  // 最近一次 getPanoMacro 的全量 lanes：'all' 档自适应窗口据此算最早 / 最晚 target（§4.6）
  let macroAllLanes = [];
  // 宏观默认隐藏归档板块（含其里程碑）；开关仅本次运行记忆（不落 settings），
  // 只作用于 macro 模式——故事流 / 时间条 / 侧栏统计的口径不变。
  let macroShowArchived = false;

  // 静态挂点绑定：元素缺失时跳过，不阻断 boot 与整页渲染
  const bind = (id, fn) => {
    const el = U.$(id);
    if (el) el.onclick = fn;
  };

  function init() {
    window.FocusDesk?.init();
    document.querySelectorAll('#pano-days-seg button').forEach((b) => {
      b.onclick = async () => {
        App.state.panoDays = parseInt(b.dataset.days, 10);
        await api.setSetting('pano_stream_days', String(App.state.panoDays)).catch(() => {});
        render();
      };
    });
    document.querySelectorAll('#pano-mode-seg button').forEach((b) => {
      b.onclick = async () => {
        App.state.panoMode = b.dataset.mode;
        await api.setSetting('pano_mode', App.state.panoMode).catch(() => {});
        render();
      };
    });
    // 截止密度窗口 14/30：沿用前端 seg 惯例（持久化 pano_dd_days + 重渲染）
    document.querySelectorAll('#pano-dd-seg button').forEach((b) => {
      b.onclick = async () => {
        const n = parseInt(b.dataset.days, 10);
        ddDays = DD_DAYS_OPTS.includes(n) ? n : DD_DAYS;
        await api.setSetting('pano_dd_days', String(ddDays)).catch(() => {});
        render();
      };
    });
    // 宏观窗口档位 12/24/全部（§4.6）：持久化 pano_macro_months + 重渲染
    document.querySelectorAll('#pano-macro-win-seg button').forEach((b) => {
      b.onclick = async () => {
        macroWin = MACRO_WIN_OPTS.includes(b.dataset.months) ? b.dataset.months : MACRO_WIN;
        await api.setSetting('pano_macro_months', macroWin).catch(() => {});
        render();
      };
    });
    bind('upcoming-head', () => {
      upcomingCollapsed = !upcomingCollapsed;
      render();
    });
    bind('undone-head', () => {
      undoneCollapsed = !undoneCollapsed;
      render();
    });
    bind('done-head', () => {
      doneCollapsed = !doneCollapsed;
      render();
    });
    // 宏观归档板块开关：只改本次运行内存中的显示集合，不写 settings（重启恢复默认隐藏）
    bind('pano-macro-archived', () => {
      macroShowArchived = !macroShowArchived;
      render();
    });
  }

  function syncDaysSeg() {
    document.querySelectorAll('#pano-days-seg button').forEach((b) =>
      b.classList.toggle('on', parseInt(b.dataset.days, 10) === (App.state.panoDays || 7)));
  }

  function syncModeSeg(mode) {
    document.querySelectorAll('#pano-mode-seg button').forEach((b) =>
      b.classList.toggle('on', b.dataset.mode === mode));
  }

  function syncDdSeg(n) {
    document.querySelectorAll('#pano-dd-seg button').forEach((b) =>
      b.classList.toggle('on', parseInt(b.dataset.days, 10) === n));
  }

  // 截止密度窗口：非法 / 缺失回落默认 14（记忆化——只读一次设置）
  async function ddWindowDays() {
    if (!ddDays) {
      const saved = parseInt(await api.getSetting('pano_dd_days').catch(() => null), 10);
      ddDays = DD_DAYS_OPTS.includes(saved) ? saved : DD_DAYS;
    }
    return ddDays;
  }

  // 宏观窗口档位：非法 / 缺失回落默认 12（记忆化同 ddWindowDays；§4.6）
  async function macroWindowMode() {
    if (!macroWin) {
      const saved = await api.getSetting('pano_macro_months').catch(() => null);
      macroWin = MACRO_WIN_OPTS.includes(saved) ? saved : MACRO_WIN;
    }
    return macroWin;
  }

  // 宏观窗口 seg 同步选中态（窗口实际档位 = macroWindowMode 的返回值）
  function syncMacroSeg(w) {
    document.querySelectorAll('#pano-macro-win-seg button').forEach((b) =>
      b.classList.toggle('on', b.dataset.months === w));
  }

  // 模式兜底恢复（只尝试一次）：app.js 的启动链目前只认旧值 flow|gantt（该文件的改动不在本批
  // 所有权内），pano_mode='macro' 重启后会被回落成故事流。这里在首次 render 补读一次——放在 render
  // 主链首次 await 之前，既不覆盖 boot 已恢复的 flow|gantt，也不覆盖用户本次会话的手动切换。
  // 若 app.js 后续自行补上 'macro' 分支，本段自动失效（那时 App.state.panoMode 已非默认值）
  async function restorePanoMode() {
    if (modeRestoreTried) return;
    modeRestoreTried = true;
    if (App.state.panoMode !== 'flow') return;
    const saved = await api.getSetting('pano_mode').catch(() => null);
    if (MACRO_MODES.includes(saved)) App.state.panoMode = saved;
  }

  let renderEpoch = 0;
  async function render() {
    const epoch = ++renderEpoch;
    await restorePanoMode();
    const days = App.state.panoDays || 7;
    const mode = MACRO_MODES.includes(App.state.panoMode) ? App.state.panoMode : 'flow';
    const ddN = await ddWindowDays();
    if (epoch !== renderEpoch) return;
    syncDaysSeg();
    syncModeSeg(mode);
    syncDdSeg(ddN);
    U.$('pano-mode-flow').style.display = mode === 'flow' ? '' : 'none';
    U.$('pano-mode-gantt').style.display = mode === 'gantt' ? '' : 'none';
    U.$('pano-mode-macro').style.display = mode === 'macro' ? '' : 'none';
    // 窗口 seg 只在 macro 模式露出（切走即收起，不占故事流 / 时间条区块头的位置）
    U.$('pano-macro-win-seg').style.display = mode === 'macro' ? '' : 'none';
    const archBtn = U.$('pano-macro-archived');
    if (archBtn) {
      archBtn.style.display = mode === 'macro' ? '' : 'none';
      archBtn.classList.toggle('on', macroShowArchived);
      archBtn.setAttribute('aria-pressed', macroShowArchived ? 'true' : 'false');
      archBtn.textContent = macroShowArchived ? '隐藏归档板块' : '显示归档板块';
    }
    // 取数：今日焦点 = 今天（list_for_day 日视图口径）+ 明天起 7 天（list_upcoming）；未做 = 往日
    // list_for_day；已做 = list_by_date（start_date 排期日单口径）。三口径并存、各带标注，互不混用
    const today = U.todayStr();
    const pastDates = []; // 近 PAST_DAYS 个往日，升序（前天 → 昨天）
    for (let i = PAST_DAYS; i >= 1; i--) pastDates.push(U.D(-i));
    const [summary, upcoming, focus, undoneDays, doneDays, gantt] = await Promise.all([
      api.getPanoSummary(null),
      api.getUpcoming(UPCOMING_DAYS),
      api.getWorkFocus(today, mode === 'gantt' ? Math.max(ddN,GANTT.N) : ddN),
      Promise.all(pastDates.map((d) => api.listTodosForDay(d))),
      Promise.all([...pastDates, today].map((d) => api.listTodosByDate(d))),
      mode === 'gantt' ? api.getPanoGantt(null) : null,
    ]);
    if (epoch !== renderEpoch) return;
    // 只有空白工作日且没有项目或板块时，才额外确认未排期数量。失败仍显示常规首页。
    const quiet = !App.state.projects.length && !App.state.boards.length && !summary.boards.length &&
      !summary.today_notes && !summary.pending_decisions?.length &&
      !focus.scheduled.length && !focus.deadlines.length && !focus.doing.length && !focus.recent_done &&
      !upcoming.length && undoneDays.every(items=>!items.length) && doneDays.every(items=>!items.length) &&
      (await api.getBacklogCount(null).catch(()=>null)) === 0;
    if (epoch !== renderEpoch) return;
    const agg = aggregateDeadlines(focus.deadlines, today);
    renderStrip(summary.boards);
    window.FocusDesk?.render(focus, summary.pending_decisions || [], quiet);
    renderTodayLine(summary, agg, today);
    renderUpcoming(focus.scheduled, upcoming);
    renderDensity(agg, today, ddN);
    const vUn = renderUndone(pastDates.map((d, i) => ({ date: d, items: undoneDays[i].filter((t) => !t.done) })));
    const vDn = renderDone([...pastDates, today].map((d, i) => ({ date: d, items: doneDays[i].filter((t) => t.done) })));
    renderRecentHead(vUn || vDn);
    // 第三模式 macro 的取数独立于「项目节奏」其余两模式（宏观不消费项目过滤，§4.5）：
    // 只在切到该模式时请求 get_pano_macro（无参），非 macro 模式零新增开销
    if (mode === 'gantt') renderGantt(gantt, agg);
    else if (mode === 'macro') {
      const [macro, win] = await Promise.all([api.getPanoMacro(), macroWindowMode()]);
      if (epoch === renderEpoch) renderMacro(macro, win);
    } else {
      const stream = await api.getEventStream(days);
      if (epoch === renderEpoch) renderTimeline(stream);
    }
  }

  // 跳当日日视图（截止密度柱 / 待办行共用同一跳法，与改造前一致）
  function gotoDay(date) {
    App.openDay(date);
  }

  // 全景与日历同源，逾期只在今天的柱中出现。每个截止日保留真实的任务 ID。
  function aggregateDeadlines(tasks, today) {
    const byDate = new Map(), counts = new Map();
    let overdueTotal = 0;
    tasks.forEach(t => {
      const date = t.due_date;
      if (date < today) overdueTotal++;
      counts.set(date, (counts.get(date) || 0) + 1);
      const bucket = date < today ? today : date;
      if (!byDate.has(bucket)) byDate.set(bucket, []);
      byDate.get(bucket).push(t);
    });
    return { counts, overdueTotal, byDate };
  }

  function makeAction(el, handler) {
    el.tabIndex = 0;
    el.setAttribute('role','button');
    el.onclick = handler;
    el.onkeydown = e => {
      if (e.target === el && (e.key === 'Enter' || e.key === ' ')) {
        e.preventDefault();
        el.click();
      }
    };
  }

  function renderStrip(boards) {
    const box = U.$('boards-strip');
    box.innerHTML = '';
    boards.forEach((b) => {
      const group = document.createElement('div');
      group.className = 'board-stat';
      const row = document.createElement('button');
      row.className = 'b-row';
      row.type = 'button';
      row.dataset.fn = 'board-open:' + b.id;
      row.style.setProperty('--bc', b.color);
      row.title = '查看' + b.name + '板块';
      row.innerHTML = `
        <span class="nm"><i class="dot"></i><span>${U.esc(b.name)}</span></span>
        <span class="pct">${b.pct}%</span>
        <span class="bar"><i style="width:${b.pct}%"></i></span>
        <span class="sub">${b.manual ? '手动校准' : '按完成率'}</span>`;
      row.onclick = () => {
        App.state.boardId = b.id;
        App.switchView('board');
      };
      group.append(row);
      if (b.manual) {
        const reset = document.createElement('button');
        reset.className = 'restore-auto';
        reset.textContent = '恢复自动';
        reset.setAttribute('aria-label','恢复' + b.name + '板块的自动进度');
        reset.onclick = async () => {
          if (reset.disabled) return;
          reset.disabled = true;
          try {
            await api.setBoardManualProgress(b.id, null);
            if (App.state.view !== 'pano') return;
            await App.refreshCurrentView();
            if (App.state.view === 'pano' && document.activeElement === document.body) {
              [...box.querySelectorAll('.b-row')].find(n=>n.dataset.fn===row.dataset.fn)?.focus({preventScroll:true});
            }
          } catch { /* api 已提示，保留原控件以便重试 */ }
          finally { reset.disabled = false; }
        };
        group.append(reset);
      }
      box.append(group);
    });
    if (!boards.length) {
      box.innerHTML = `<div class="first-board">
        <span>用板块区分策划、美术、程序等工作，跨项目查看同类任务。</span>
        <button class="btn sm" type="button" data-fn="first-board">${ICO.plus}新建板块</button>
      </div>`;
      box.querySelector('button').onclick = async () => {
        await App.switchView('settings');
        if (App.state.view === 'settings') Views.settings.beginBoard();
      };
    }
    U.$('boards-note').textContent = '统计所有项目';
    U.$('boards-note').closest('.card-f').hidden = !boards.length;
  }

  function renderTodayLine(s, agg, today) {
    U.$('today-line').innerHTML = `
      <span class="d serif">今日记录</span>
      <span class="n">随手记 <b>${s.today_notes}</b> 条</span>
      <span class="ops"><button class="btn sm">查看日报</button></span>`;
    U.$('today-line').querySelector('.ops button').onclick = () => gotoDay(today);
  }

  // 排期跨过截止日也只计为一条工作，截止信息由上方提醒和下方密度图单独呈现。
  function renderUpcoming(todayItems, items) {
    const seen = new Set(todayItems.map(t => t.id));
    const future = [];
    items.forEach(t => {
      const date = upcomingKey(t);
      if (date && !t.done && !seen.has(t.id) && !App.isProjectHidden(t.project_id)) {
        seen.add(t.id);
        future.push(todoRow(t, date, false));
      }
    });
    const box = U.$('upcoming-box');
    box.style.display = future.length ? '' : 'none';
    U.$('today-line').classList.toggle('no-upcoming', !future.length);
    U.$('upcoming-cnt').textContent = future.length;
    U.$('upcoming-chev').textContent = upcomingCollapsed ? '▸' : '▾';
    U.$('upcoming-head').setAttribute('aria-expanded', String(!upcomingCollapsed));
    const body = U.$('upcoming-body');
    body.style.display = upcomingCollapsed ? 'none' : '';
    body.innerHTML = '';
    future.forEach(r => body.appendChild(r));
  }

  function todoRow(t, date, isPast) {
    const row = document.createElement('div');
    row.className = 'up-item' + (t.done ? ' done' : '');
    const dot = t.board_id ? App.boardColor(t.board_id)
      : (t.project_id ? App.projectColor(t.project_id) : 'var(--t3)');
    const overdue = isPast && t.due_date && t.due_date < U.todayStr();
    const meta = `<span class="meta">${U.esc(date.slice(5))}</span>`;
    let tail = '';
    if (t.done) tail = meta;
    else if (isPast) tail = `<span class="meta">原定 ${U.esc(date.slice(5))}</span>` + (overdue ? `<span class="pill danger">逾期 ${U.ageOf(t.due_date)} 天</span>` : '');
    else if (t.due_date === date) tail = meta + '<span class="pill danger">截止</span>';
    else if (date !== U.todayStr()) tail = meta;
    row.innerHTML = `<i class="dot" style="background:${dot}"></i><span class="t">${U.esc(t.title)}</span>${tail}`;
    makeAction(row, () => TaskPanel.open(t));
    return row;
  }

  // 相关日期与后端 list_upcoming 同口径：落在 (今天, 今天+days] 内的 start/due 取早者
  function upcomingKey(t) {
    const today = U.todayStr();
    const to = U.D(UPCOMING_DAYS);
    const hit = (d) => (d && d > today && d <= to ? d : null);
    const s = hit(t.start_date);
    const d = hit(t.due_date);
    return s && d ? (s < d ? s : d) : (s || d);
  }

  /* ---------- 02 截止密度（常驻：未来 N 天柱图） ---------- */

  // 每天一根柱，柱高 = 当天 due_date 截止的未完成待办数（同一待办多源命中已在聚合里去重）。
  // 逾期折进今天柱并挂 overdue（danger）、今天到期挂 today-due（warning）、窗口内峰值 danger
  //（今天柱由 overdue/today-due 定色，不重复挂 peak）、今天虚线（.today）、周末浅底（.we）；
  // 点柱跳当日日视图；窗口内无任何截止且无逾期 = 整块隐藏（含区头）
  function renderDensity(agg, today, n) {
    const sec = U.$('dd-sum').closest('.sec');
    const base = U.parseDate(today);
    const cols = [];
    const axis = [];
    let total = 0;
    let zero = 0;
    let peak = 0;
    let peakDate = '';
    for (let i = 0; i < n; i++) {
      const d = new Date(base);
      d.setDate(base.getDate() + i);
      const date = U.fmtDate(d);
      const we = d.getDay() === 0 || d.getDay() === 6;
      const overdueIn = i === 0 ? agg.overdueTotal : 0;
      const cnt = (agg.counts.get(date) || 0) + overdueIn;
      total += cnt;
      if (!cnt) zero += 1;
      if (cnt > peak) {
        peak = cnt;
        peakDate = date;
      }
      const cls = ['dd-col'];
      if (!i) cls.push('today');
      if (we) cls.push('we');
      if (i === 0 && agg.overdueTotal) cls.push('overdue');
      else if (i === 0 && cnt) cls.push('today-due');
      if (!cnt) cls.push('zero');
      else if (i && date === peakDate) cls.push('peak');
      const h = cnt ? Math.min(DD_BAR.H, Math.max(DD_BAR.MIN, Math.round(cnt * DD_BAR.UNIT))) : DD_BAR.MIN;
      const tip = `${date.slice(5)} · ${cnt} 条截止` + (overdueIn ? `（含逾期 ${overdueIn} 条）` : '');
      cols.push(`<div class="${cls.join(' ')}" data-date="${date}" title="${tip}"><span class="bar" style="height:${h}px"></span><span class="n">${cnt || ''}</span></div>`);
      axis.push(`<span${!i ? ' class="today"' : we ? ' class="we"' : ''}>${d.getDate()}</span>`);
    }
    if (!total) {
      sec.style.display = 'none';
      return;
    }
    sec.style.display = '';
    U.$('dd-sum').innerHTML = `未来 ${n} 天共 <b>${total}</b> 条截止 · 峰值 <b>${peakDate.slice(5)}</b>（${peak} 条） · ${zero} 天无截止`;
    // 列数（14/30）由 JS 内联下发——稿面 CSS 写死 repeat(14)，30 档靠这条 inline 覆盖
    U.$('dd-wrap').style.gridTemplateColumns = `repeat(${n}, minmax(0, 1fr))`;
    U.$('dd-wrap').innerHTML = cols.join('');
    U.$('dd-axis').style.gridTemplateColumns = `repeat(${n}, minmax(0, 1fr))`;
    U.$('dd-axis').innerHTML = axis.join('');
    U.$('dd-wrap').querySelectorAll('.dd-col').forEach((el) => {
      el.setAttribute('aria-label', el.title);
      makeAction(el, () => {
        const date = el.dataset.date;
        const rows = agg.byDate.get(date) || [];
        if (!rows.length) gotoDay(date);
        else if (rows.length === 1) TaskPanel.open(rows[0]);
        else TaskPanel.list(U.daySub(date) + (date === today && agg.overdueTotal ? ' · 截止与逾期' : ' · 截止'), rows,
          t=>!t.done && !App.isProjectHidden(t.project_id) && t.due_date && (date===today ? t.due_date<=date : t.due_date===date),
          async()=> (await api.getWorkFocus(date,1,date===today)).deadlines);
      });
    });
    // 区头小注（#dd-note）：窗口天数随 seg 变，静态初值同期改写，并把逾期口径一并标注
    U.$('dd-note').textContent = `含今天 ${n} 天 · 点柱查看任务`;
  }

  /* ---------- 03 最近几天：未做 / 已做（全量口径，不消费项目过滤） ---------- */

  // 「最近几天」区头：任一区块可见或项目过滤生效时显示；过滤标注对齐板块条「全量口径」先例
  //（区头带 inline display:none 初值，显隐同时管区头与所在 .sec——只剩空区块时不留一段间距）
  function renderRecentHead(anyVisible) {
    const show = anyVisible;
    const head = U.$('recent-head');
    head.style.display = show ? '' : 'none';
    const sec = head.closest('.sec');
    if (sec) sec.style.display = show ? '' : 'none';
    U.$('recent-note').textContent = '所有项目';
  }

  // 折叠：同时走稿面 .card.collapsed 与 body 的 inline display——前者靠 CSS 规则、后者不依赖 CSS 重写
  function setFold(boxId, bodyId, chevId, collapsed) {
    U.$(boxId).classList.toggle('collapsed', collapsed);
    U.$(bodyId).style.display = collapsed ? 'none' : '';
    U.$(chevId).textContent = collapsed ? '▸' : '▾';
  }

  // 「未做」：近 PAST_DAYS 个往日排了期仍未完成（list_for_day 日视图口径，升序：前天 → 昨天）；
  // 改造后收成单组，日期落到行尾（稿面 .up-item 的 原定 + 逾期 pill）
  function renderUndone(daysGroups) {
    const rows = [];
    daysGroups.forEach(({ date, items }) => items.forEach((t) => rows.push(todoRow(t, date, true))));
    if (!rows.length) {
      U.$('undone-box').style.display = 'none';
      return false;
    }
    U.$('undone-box').style.display = '';
    U.$('undone-cnt').textContent = rows.length;
    setFold('undone-box', 'undone-body', 'undone-chev', undoneCollapsed);
    const body = U.$('undone-body');
    body.innerHTML = '';
    rows.forEach((r) => body.appendChild(r));
    return true;
  }

  // 「已做」：近 PAST_DAYS+1 天已完成（list_by_date 排期日口径，头部小字标注），默认收纳可展开；
  // 组序今天在前（最近完成最相关），日期落到行尾
  function renderDone(daysGroups) {
    const rows = [];
    [...daysGroups].reverse().forEach(({ date, items }) =>
      items.forEach((t) => rows.push(todoRow(t, date, false))));
    if (!rows.length) {
      U.$('done-box').style.display = 'none';
      return false;
    }
    U.$('done-box').style.display = '';
    U.$('done-cnt').textContent = rows.length;
    setFold('done-box', 'done-body', 'done-chev', doneCollapsed);
    const body = U.$('done-body');
    body.innerHTML = '';
    rows.forEach((r) => body.appendChild(r));
    return true;
  }

  /* ---------- 04 项目节奏：故事流 ---------- */

  const EVENT_ICON = { done_todo: 'done', note: 'note', milestone: 'mile', decision: 'dec', ai_report: 'ai', ddl: 'flag' };

  // AI 日报摘要：CSS 3 行截断（.ai.clamped），内容超出才挂「展开/收起」切换（scrollHeight 判定；
  // 收起态的日期组不参与测量——display:none 下读不到真实高度，展开后随 render 重测）
  function clampAiBlocks(scope) {
    scope.querySelectorAll('.ai').forEach((el) => {
      el.classList.add('clamped');
      if (el.scrollHeight <= el.clientHeight + 1) return;
      const btn = document.createElement('button');
      btn.className = 'ai-toggle';
      btn.textContent = '展开';
      btn.onclick = (e) => {
        e.stopPropagation();
        btn.textContent = el.classList.toggle('clamped') ? '展开' : '收起';
      };
      el.after(btn);
    });
  }

  // 时间轴（稿 .tl-day / .tl-day-h / .tl-items / .tl-ev）：事件卡化——板块色点（--bc）、
  // 图标 + 正文 + 元信息行（板块 · 时间）+ AI 摘要块；按日折叠（收起态整组不渲染行）、
  // 已完成收进「已完成(n)」子区（默认折叠）
  function renderTimeline(stream) {
    const tl = U.$('timeline');
    tl.innerHTML = '';
    if (!stream.length) {
      tl.innerHTML = `<div class="empty">最近 ${App.state.panoDays || 7} 天还没有事件——完成一条待办或写一条随手记，这里就开始有故事了</div>`;
      return;
    }
    stream.forEach((group) => {
      const collapsed = dayCollapsed(group.date);
      const d = U.parseDate(group.date);
      const lbl = U.dayLabel(group.date);
      const g = document.createElement('div');
      g.className = 'tl-day';
      // 已完成收纳（首屏重构）：done_todo 事件收进「已完成(n)」子区，默认折叠、点击展开；
      // 其余事件（随手记/里程碑/决定/AI 日报/DDL）照常直出，故事流不再被完成记录铺满
      const renderEvt = (e) => {
        const bc = App.boardColor(e.board_id);
        const boardMeta = e.board_id ? App.boardName(e.board_id) : ''; // 已转义（App.boardName）
        const meta = [boardMeta, U.esc(e.meta)].filter(Boolean).map((s) => `<span>${s}</span>`).join('');
        return `<div class="tl-ev${e.kind === 'ddl' ? ' ddl' : ''}" style="--bc:${bc}">
          <span class="ico">${ICO[EVENT_ICON[e.kind]] || ICO.note}</span>
          <div class="bd"><div class="tx">${U.esc(e.text)}</div>
          ${e.block ? `<div class="ai">${U.esc(e.block)}</div>` : ''}
          <div class="mt">${meta}</div></div></div>`;
      };
      const liveEvts = group.events.filter((e) => e.kind !== 'done_todo');
      const doneEvts = group.events.filter((e) => e.kind === 'done_todo');
      const doneOpen = tlDoneOpen.has(group.date);
      const doneBlock = doneEvts.length ? `
        <div class="tl-done-head" style="cursor:pointer" title="${doneOpen ? '收起' : '展开'}当天已完成">
          <span class="chev">${doneOpen ? '▾' : '▸'}</span>已完成<span class="cnt">${doneEvts.length}</span>
        </div>
        <div class="tl-done-items"${doneOpen ? '' : ' style="display:none"'}>${doneEvts.map(renderEvt).join('')}</div>` : '';
      g.innerHTML = `<div class="tl-day-h" title="${collapsed ? '展开' : '收起'}该天">
          <span class="d">${lbl === '今天' || lbl === '昨天' ? `${lbl} · ${group.date.slice(5)}` : lbl}</span>
          <span class="w">周${U.WEEK_CN[d.getDay()]}</span>
          <span class="c">${group.events.length} 条${collapsed ? ' · 已折叠' : ''}</span></div>
        ${collapsed ? '' : `<div class="tl-items">${liveEvts.map(renderEvt).join('')}${doneBlock}</div>`}`;
      g.dataset.date=group.date;
      const restoreFold=selector=>{
        renderTimeline(stream);
        [...tl.querySelectorAll('.tl-day')].find(el=>el.dataset.date===group.date)
          ?.querySelector(selector)?.focus({preventScroll:true});
      };
      const header=g.querySelector('.tl-day-h');
      header.setAttribute('aria-expanded',String(!collapsed));
      makeAction(header, () => {
        if (toggledDays.has(group.date)) toggledDays.delete(group.date);
        else toggledDays.add(group.date);
        restoreFold('.tl-day-h');
      });
      const dh = g.querySelector('.tl-done-head');
      if (dh) {
        dh.setAttribute('aria-expanded',String(doneOpen));
        makeAction(dh, () => {
          if (tlDoneOpen.has(group.date)) tlDoneOpen.delete(group.date);
          else tlDoneOpen.add(group.date);
          restoreFold('.tl-done-head');
        });
      }
      tl.appendChild(g);
      if (!collapsed) clampAiBlocks(g);
    });
  }

  /* ---------- 04 项目节奏：时间条（gantt） ---------- */

  // 日期 → 窗口列号（越界由 clampIdx 裁到窗口内——出窗起止贴边绘制）
  const ganttIdx = (from, date) => Math.round((U.parseDate(date) - U.parseDate(from)) / 86400000);
  const clampIdx = (i) => Math.max(0, Math.min(GANTT.N - 1, i));
  const mdOf = (date) => `${+date.slice(5, 7)}/${+date.slice(8, 10)}`;

  function renderGantt(g, agg) {
    const { N, DAYW, LW } = GANTT;
    const tpl = `${LW}px repeat(${N}, ${DAYW}px)`;
    const head = U.$('pg-head');
    const body = U.$('pg-body');
    const idx = (date) => clampIdx(ganttIdx(g.from, date));

    // 可读性参数注入（2026-10-14 甘特修正）：GANTT 常量 → CSS 变量，组件级内联变量
    // 先例 --bc / --weekcol-w；行高/字号/条高一处可调，视觉重做随美术后置
    const wrap = document.querySelector('.pg-gantt');
    if (wrap) {
      wrap.style.cssText =
        `--pg-row-minh:${GANTT.ROW_MINH}px;--pg-label-pad-y:${GANTT.LABEL_PAD_Y}px;` +
        `--pg-name-fs:${GANTT.NAME_FS}px;--pg-sub-fs:${GANTT.SUB_FS}px;` +
        `--pg-day-fs:${GANTT.DAY_FS}px;--pg-bar-h:${GANTT.BAR_H}px`;
    }

    // 图例来源行：真实窗口与口径 + 过滤可见性（C11：顶栏项目下拉不在全景显示，
    // 过滤生效时在此标注，否则 gantt 被静默裁剪；项目名经既有 projectName 助手转义）
    U.$('pg-src').textContent = `${g.from} 至 ${g.to} · 所有项目`;

    // C10：表头与行体同宽——表头是块级元素，不设宽时宽度只到滚动视口，横滚到右侧
    // 表头 1px 分隔线断档（行体本就设了全宽）
    head.style.width = `${LW + N * DAYW}px`;
    body.style.width = `${LW + N * DAYW}px`;

    if (!g.groups.length) {
      head.style.gridTemplateColumns = '';
      head.innerHTML = '';
      body.innerHTML = `<div class="pg-empty">时间条窗口（${g.from} → ${g.to}）内还没有条目——给待办排个期、给板块定个里程碑，这里就有了节奏</div>`;
      return;
    }

    /* 表头：周标尺（每周一标注 M月D日）+ 日标尺（周末浅底、今天高亮）+ 第三行「DDL 密度刻度带」
       （2026-10-15 新增：与日格逐列对齐、随横向滚动一起走；数据 = 同一份截止聚合取 gantt 42 天
       窗口内 due_date，窗口内峰值日 .peak） */
    head.style.gridTemplateColumns = tpl;
    let weekHtml = '';
    const first = U.parseDate(g.from);
    const last = U.parseDate(g.from);
    last.setDate(last.getDate() + N - 1);
    const firstMon = U.parseDate(g.from);
    firstMon.setDate(firstMon.getDate() - (firstMon.getDay() + 6) % 7);
    while (firstMon <= last) {
      const rawCol = Math.round((firstMon - first) / 86400000) + 2;
      // 左缘部分周：周一起点落在窗口外时贴齐窗口首列（col ≥ 2，负数 grid-column 是 CSS 反向线号）
      const col = Math.max(2, rawCol);
      const span = Math.min(7 - (col - rawCol), N + 2 - col);
      if (span > 0) weekHtml += `<div class="pg-gw" style="grid-column:${col} / span ${span}">${firstMon.getMonth() + 1}月${firstMon.getDate()}日</div>`;
      firstMon.setDate(firstMon.getDate() + 7);
    }
    const tIdx = clampIdx(ganttIdx(g.from, U.todayStr()));
    const cells = [];
    let bandPeak = 0;
    let bandPeakIdx = -1;
    for (let i = 0; i < N; i++) {
      const d = U.parseDate(g.from);
      d.setDate(d.getDate() + i);
      const cnt = agg.counts.get(U.fmtDate(d)) || 0;
      if (cnt > bandPeak) {
        bandPeak = cnt;
        bandPeakIdx = i;
      }
      cells.push({ d, cnt });
    }
    let dayHtml = '';
    let ddHtml = '';
    cells.forEach((c, i) => {
      const we = c.d.getDay() === 0 || c.d.getDay() === 6;
      dayHtml += `<div class="pg-gd${we ? ' we' : ''}${i === tIdx ? ' today' : ''}">${c.d.getDate()}</div>`;
      const h = c.cnt ? Math.min(DD_BAND.H, Math.round(c.cnt * DD_BAND.UNIT)) : 0;
      ddHtml += `<div class="pg-dd${c.cnt ? ' has' : ''}${we ? ' we' : ''}${i === bandPeakIdx ? ' peak' : ''}" title="${c.d.getDate()} 日 ${c.cnt} 条截止"><i style="height:${h}px"></i></div>`;
    });
    head.innerHTML = `<div class="pg-gh-label">板块 / 条目 · 截止密度</div>${weekHtml}${dayHtml}${ddHtml}`;

    /* 行体：周末浅底（逐行复用同一段）+ 分组行 + 条目行（宽度在 renderGantt 开头与表头一起设） */
    let shades = '';
    for (let i = 0; i < N; i++) {
      const d = U.parseDate(g.from);
      d.setDate(d.getDate() + i);
      if (d.getDay() === 0 || d.getDay() === 6) shades += `<i class="pg-shade" style="left:${i * DAYW}px;width:${DAYW}px"></i>`;
    }
    let rows = '';
    g.groups.forEach((grp) => {
      const color = App.boardColor(grp.board_id);
      const name = grp.board_id ? App.boardName(grp.board_id) : '未分板块';
      rows += `<div class="pg-row group" style="grid-template-columns:${tpl}">
        <div class="pg-label"><span class="pg-group-name"><i style="background:${color}"></i>${name}</span></div></div>`;
      grp.milestones.forEach((m) => {
        const tip = `${m.title} · ${m.done ? '已达成' : '里程碑'} · ${m.target}`;
        rows += `<div class="pg-row" style="grid-template-columns:${tpl}">
          <div class="pg-label"><span class="pg-name">${U.esc(m.title)}</span>
            <span class="pg-sub"><span class="pg-tag${m.done ? ' done' : ''}">${m.done ? '已达成' : '里程碑'}</span></span></div>
          <div class="pg-track">${shades}
            <i class="pg-ms${m.done ? ' done' : ''}" style="left:${idx(m.target) * DAYW + DAYW / 2}px" title="${U.esc(tip)}"></i></div></div>`;
      });
      grp.rows.forEach((r) => {
        const s = idx(r.start), e = idx(r.due);
        const left = s * DAYW + 2;
        const width = Math.max(4, (e - s + 1) * DAYW - 4);
        const tip = `${r.title} · ${r.start} → ${r.due}${r.done ? ' · 已完成' : ''}`;
        // 旗标 = due_date 落窗内的未完成待办（硬性截止；退化出的 due 由 ddl 标记排除）
        const flag = !r.done && r.ddl && r.due >= g.from && r.due <= g.to
          ? `<i class="pg-flag" style="left:${(e + 1) * DAYW - 3}px" title="硬性截止 · ${r.due}">${ICO.flag}</i>` : '';
        rows += `<div class="pg-row" data-task="${U.esc(r.id)}" title="${U.esc(tip)}" style="grid-template-columns:${tpl}">
          <div class="pg-label"><span class="pg-name${r.done ? ' done' : ''}">${U.esc(r.title)}</span>
            <span class="pg-sub"><span class="pg-when">${r.start === r.due ? mdOf(r.start) : `${mdOf(r.start)} → ${mdOf(r.due)}`}</span></span></div>
          <div class="pg-track">${shades}
            <i class="pg-bar" style="--bc:${color};left:${left}px;width:${width}px" title="${U.esc(tip)}"></i>
            ${r.done ? `<i class="pg-fill" style="--bc:${color};left:${left}px;width:${width}px" title="${U.esc(tip)}"></i>` : ''}
            ${flag}</div></div>`;
      });
    });
    rows += `<div class="pg-today" style="left:${LW + tIdx * DAYW + DAYW / 2}px"><span class="tag">今天</span></div>`;
    body.innerHTML = rows;
    body.querySelectorAll('.pg-row[data-task]').forEach(row=>{
      makeAction(row,()=>TaskPanel.open(row.dataset.task));
    });
  }

  /* ---------- 04 项目节奏：宏观里程碑（macro，方向泳道 × 月格长窗） ----------
     形态基准 prototype/macro-view.html，视觉语言对齐 design/ui 基线；口径见
     app/docs/design/milestone-macro-view.md §3（形态）/ §3.7（阶段分段）/ §4.5（全量口径）/
     §4.6（窗口三档）。职责边界：后端给什么渲染什么——lanes 含归档 / 已软删板块的泳道也照渲，
     不做过滤；state 由后端直出，前端只取名不重判（防两端口径漂移，§4.3）。 */

  const macroMonth = (y, m) => y * 12 + (m - 1);
  const macroYM = (i) => [Math.floor(i / 12), (i % 12) + 1];
  const macroDaysOf = (y, m) => new Date(y, m, 0).getDate();
  const macroFromMI = (mi) => { const [y, m] = macroYM(mi); return `${y}-${U.pad(m)}-01`; };
  // 归档板块集合 → 过滤泳道（含其全部里程碑）；「未分板块」泳道 board_id 为空，始终保留。
  // 统计与渲染共用这一份过滤结果，保证图例计数与屏幕上的泳道是同一集合。
  const macroVisibleLanes = (lanes) => {
    if (macroShowArchived) return lanes;
    const archived = new Set((App.state.boards || []).filter((b) => b.archived).map((b) => b.id));
    return lanes.filter((l) => !l.board_id || !archived.has(l.board_id));
  };
  // 该月「月末」日期（to 用：含整天）
  const macroToMI = (mi) => { const [y, m] = macroYM(mi); return `${y}-${U.pad(m)}-${U.pad(macroDaysOf(y, m))}`; };
  const macroState = (m) => (MACRO_STATE_CN[m.state] ? m.state : (m.done ? 'done' : (m.target ? 'planned' : 'undated')));
  // 窗口日期 → 时间轴内 x（月内按天折算，减半天避免压住月分隔线）
  const macroX = (date, win) => {
    const d = U.parseDate(date);
    const idx = macroMonth(d.getFullYear(), d.getMonth() + 1) - win.from;
    const dim = macroDaysOf(d.getFullYear(), d.getMonth() + 1);
    return idx * MACRO.MONW + ((d.getDate() - 0.5) / dim) * MACRO.MONW;
  };
  // 同方向同一天多节点 → 合并 1 节点 + n 角标（Q6 拍板 (a)）——按 target 归组再排序
  const macroGroups = (ms) => {
    const by = new Map();
    ms.forEach((m) => {
      if (!by.has(m.target)) by.set(m.target, []);
      by.get(m.target).push(m);
    });
    return [...by.values()].sort((a, b) => (a[0].target < b[0].target ? -1 : 1));
  };
  const macroTipOf = (ms, name) => ms.map((m) => {
    const st = macroState(m);
    return `${m.title} · ${name} · ${m.target || '未定档'} · ${MACRO_STATE_CN[st]}`
      + (m.done && m.done_date ? `（达成 ${m.done_date}）` : '')
      + ` · 阶段 ${m.phase || '未分期'}`;
  }).join(' ｜ ');

  // 窗口档位 → { from, n, tmi }（月序号域）。'12' 恒用后端默认窗口锚点（data.from = 本月首日 − 2 月，
  // §4.6 后端窗口策略）；'24' = 同锚再前推 12 月；'all' = 自适应到全部里程碑（clamp ≤ 36 月，两端留白）。
  // 窗口过滤在前端对 lanes 内里程碑按 target 落窗判断（后端给的是全量，§4.5）
  function macroWindow(w, dataFrom, today) {
    const t = U.parseDate(today);
    const tmi = macroMonth(t.getFullYear(), t.getMonth() + 1);
    if (w === 'all') {
      const tgs = [];
      macroAllLanes.forEach((l) => (l.milestones || []).forEach((m) => {
        if (m.target) tgs.push(macroMonth(+m.target.slice(0, 4), +m.target.slice(5, 7)));
      }));
      const lo = tgs.length ? Math.min(...tgs) : tmi - 1;
      const hi = tgs.length ? Math.max(...tgs) : tmi + 3;
      const from = Math.min(lo, tmi - 1);
      let n = Math.max(hi, tmi + 3) - from + 1;
      if (n > MACRO.WINCAP) n = MACRO.WINCAP; // §4.6：防一年只有一条 5 年前的节点时横轴被拉成一根线
      return { from, n, tmi };
    }
    const d = U.parseDate(dataFrom);
    const t0 = macroMonth(d.getFullYear(), d.getMonth() + 1);
    return w === '24' ? { from: t0 - 12, n: 24, tmi } : { from: t0, n: 12, tmi };
  }

  // 阶段分段（§3.7）：段 = 同方向内 phase 值（trim 后精确匹配）相同的里程碑；「未分期」不画段带。
  // 段带域 = 段内**定档**节点 target 的 [min, max]；越窗贴边节点按未裁剪位置参与计算。
  // 段序：含定档的段按段内最早 target 升序 → 全未定档的段 → 「未分期」恒最后。
  // 返回 { segs, undGroups }（segs 供画带，undGroups 供行尾槽分组；两处共用同一套段归属）
  function macroSegModel(lane, win) {
    const dated = [];
    const und = [];
    // 归属只认 target：有目标日 = 上轴（段带域 / 时间轴节点），无目标日 = 行尾槽。与节点侧同一条判据，
    // 保证每条里程碑恰好落一处（§5 B-4 不丢节点）；phase 不参与归属（分段只在画带与槽内分组生效）
    (lane.milestones || []).forEach((m) => {
      if (m.target) dated.push(m);
      else und.push(m);
    });
    const byPhase = new Map();
    dated.forEach((m) => {
      const k = (m.phase || '').trim();
      if (!byPhase.has(k)) byPhase.set(k, []);
      byPhase.get(k).push(m);
    });
    const segs = [...byPhase.entries()].map(([name, ms]) => {
      const xs = ms.map((m) => macroX(m.target, win)).sort((a, b) => a - b);
      return { name, count: ms.length, x0: xs[0], x1: xs[xs.length - 1], dated: true };
    }).sort((a, b) => (a.x0 - b.x0) || a.name.localeCompare(b.name));
    // 全未定档的段排其后（按段名升序）；「未分期」段只进槽内分组、不进带序
    const undByPhase = new Map();
    und.forEach((m) => {
      const k = (m.phase || '').trim();
      if (!undByPhase.has(k)) undByPhase.set(k, []);
      undByPhase.get(k).push(m);
    });
    undByPhase.forEach((ms, k) => {
      if (k) segs.push({ name: k, count: ms.length, x0: null, x1: null, dated: false });
    });
    const groups = [...undByPhase.entries()].map(([k, ms]) => ({
      name: k || '未分期',
      list: [...ms].sort((a, b) => a.title.localeCompare(b.title)),
    })).sort((a, b) => (a.name === '未分期' ? 1 : 0) - (b.name === '未分期' ? 1 : 0) || a.name.localeCompare(b.name));
    return { dated, und, segs, groups };
  }

  // 表头三层标尺（§3.3）：年格（同年连续合并起止）→ 季格（2026 Q4 / 窗口边缘残季只写 Qn）→ 月格
  function macroHeadHtml(win) {
    const { MONW } = MACRO;
    let year = '';
    for (let i = 0; i < win.n;) {
      const y = macroYM(win.from + i)[0];
      let j = i;
      while (j < win.n && macroYM(win.from + j)[0] === y) j++;
      year += `<div class="pm-sc-y" style="width:${(j - i) * MONW}px">${y}</div>`;
      i = j;
    }
    let quarter = '';
    for (let i = 0; i < win.n;) {
      const [y, m] = macroYM(win.from + i);
      const q = Math.floor((m - 1) / 3);
      let j = i;
      while (j < win.n) {
        const [y2, m2] = macroYM(win.from + j);
        if (y2 !== y || Math.floor((m2 - 1) / 3) !== q) break;
        j++;
      }
      quarter += `<div class="pm-sc-q" style="width:${(j - i) * MONW}px">${j - i >= 2 ? `${y} ` : ''}Q${q + 1}</div>`;
      i = j;
    }
    let month = '';
    for (let i = 0; i < win.n; i++) {
      month += `<div class="pm-sc-m${win.from + i === win.tmi ? ' today' : ''}" style="width:${MONW}px">${macroYM(win.from + i)[1]}月</div>`;
    }
    // 今天胶囊（移植 pg-today .tag 的克制做法）：只画月标尺层，跨全部泳道的竖线在行体侧（macroTodayHTML）
    const tX = macroX(U.todayStr(), win);
    const inWin = tX >= 0 && tX <= win.n * MONW;
    return `<div class="pm-hlabel">方向</div>
      <div class="pm-scale">
        ${year}${quarter}${month}
        ${inWin ? `<span class="pm-today-tag" title="今天 · ${U.todayStr()}" style="left:${(win.tmi-win.from+1)*MONW - 11}px">今天</span>` : ''}
      </div>`;
  }

  // 行体侧的今天竖线（贯穿全部泳道；每屏画一份，随横向滚动一起走）
  function macroTodayHTML(win) {
    const tX = macroX(U.todayStr(), win);
    if (tX < 0 || tX > win.n * MACRO.MONW) return '';
    return `<div class="pm-today" style="left:${tX}px"></div>`;
  }

  // 一条泳道（§3.2 / §3.4 / §3.7）
  function macroRowHTML(boardId, lane, win, shared) {
    const { MONW, SEGMIN, LW } = MACRO;
    const name = boardId ? App.boardName(boardId) : '未分板块'; // App.boardName 已转义
    const color = App.boardColor(boardId);
    const ms = lane.milestones || [];
    const { dated, und, segs, groups } = macroSegModel(lane, win);
    shared.undated += und.length;
    shared.full += ms.length;
    const datedWin = dated.filter((m) => {
      const mi = macroMonth(+m.target.slice(0, 4), +m.target.slice(5, 7));
      return mi >= win.from && mi < win.from + win.n;
    });
    const doneN = ms.filter((m) => m.done).length;

    // 段带（§3.7）：半透明底块 + 带首段名 chip（带宽 < 段名字宽 + 40px 时省略 chip，名称仍在 tooltip）
    let bands = '';
    segs.forEach((s) => {
      if (!s.dated) return; // 全未定档的段不出带（无段域），只在槽内分组
      const left = s.x0 - SEGMIN / 2;
      const width = Math.max(SEGMIN, s.x1 - s.x0);
      const room = width > s.name.length * 13 + 40;
      const tip = `${s.name} · ${s.count} 个节点 · ${U.esc(macroTipOf(dated.filter((m) => (m.phase || '').trim() === s.name), name))}`;
      bands += `<i class="pm-seg" style="left:${left}px;width:${width}px;background:${color}" title="${tip}"></i>`;
      if (room) bands += `<span class="pm-seg-tag" style="left:${left + 4}px" title="${tip}">${U.esc(s.name)}</span>`;
    });

    // 节点（§3.4）：横向位置由 target 定（落窗 = 月内精确日位；越界 = 贴边 + 左右三角，真实日期留 tooltip）；
    // 状态编码由后端 state 定（done / planned / overdue）；同日照会合并 + n 角标
    let nodes = '';
    macroGroups(dated).forEach((g) => {
      const mi = macroMonth(+g[0].target.slice(0, 4), +g[0].target.slice(5, 7));
      const out = mi < win.from ? 'l' : (mi >= win.from + win.n ? 'r' : '');
      const x = out ? (out === 'l' ? 8 : win.n * MONW - 8) : macroX(g[0].target, win);
      const tip = U.esc(macroTipOf(g, name) + (out ? ` · 出窗（${out === 'l' ? '早于' : '晚于'}窗口）` : ''));
      const st = macroState(g[0]);
      nodes += `<i class="pm-ms ${st}${out ? ' out' : ''}" style="left:${x}px" title="${tip}"></i>`
        + (out ? `<i class="pm-arr ${out}" style="left:${out === 'l' ? x - 18 : x + 5}px" title="${tip}"></i>` : '')
        + (g.length > 1 ? `<span class="pm-n" style="left:${x + 6}px" title="${tip}">${g.length}</span>` : '');
    });

    // 行尾粘性槽（§3.4 / §3.7）：未定档恒进槽、不受窗口档位影响；槽内按段分组「段名 · n」，
    // 全库 phase 全空时退化为单一「未定档 n」（= 现状数据的显示，零加工）
    let undSlot = '';
    if (und.length) {
      const tip = U.esc(`未定档 · ${und.map((m) => m.title).join(' / ')} · ${name}`);
      const gTxt = groups.length > 1 || groups[0].name !== '未分期'
        ? groups.map((g) => `${U.esc(g.name)} · ${g.list.length}`).join('　')
        : '';
      undSlot = `<span class="pm-und" title="${tip}"><i class="pm-und-dot"></i>未定档 ${und.length}${gTxt ? `　${gTxt}` : ''}</span>`;
    }

    // 来源行计数（§3.5）：只数**落窗**的定档节点——贴边节点是出窗项的指示器，不重复计入 n；
    // 未定档单列 c（两处口径有意不同：左列分母是该方向全部里程碑，含未定档，§3.2）
    shared.nodes += datedWin.length;
    const tipLane = U.esc(`${name} · 达成 ${doneN} / 共 ${ms.length}（含未定档 ${und.length}）· 进入板块详情`);
    return `<div class="pm-row" style="grid-template-columns:${LW}px ${win.n * MONW}px">
      <div class="pm-lw clickable" data-board="${U.esc(boardId || '')}" title="${tipLane}">
        <i class="pm-dot" style="background:${color}"></i>
        <span class="pm-name">${name}</span>
        <span class="pm-cnt">${doneN}/${ms.length}</span>
      </div>
      <div class="pm-track" style="--bc:${color}">
        ${macroTodayHTML(win)}${bands}${nodes}
        ${ms.length ? '' : '<span class="pm-none">暂无里程碑</span>'}
        ${undSlot}
      </div>
    </div>`;
  }

  function renderMacro(data, w) {
    const { MONW, LW, ROWH } = MACRO;
    const allLanes = data.lanes || [];
    // 默认隐藏归档板块（开关仅本次运行记忆）；窗口自适应、泳道行、图例统计全部消费同一过滤集合
    const lanes = macroVisibleLanes(allLanes);
    macroAllLanes = lanes; // 'all' 档自适应窗口的取数点（macroWindow 读它）
    const win = macroWindow(w, data.from, U.todayStr());
    const totalW = LW + win.n * MONW;
    const head = U.$('pm-head');
    const body = U.$('pm-body');
    const legend = U.$('pm-legend');
    syncMacroSeg(w);
    // 可读性参数注入（同 GANTT 做法）：行高 / 左列 / 月格 / 表头三层高一处可调
    const wrap = document.querySelector('.pm-macro');
    if (wrap) {
      wrap.style.cssText =
        `--pm-rowh:${ROWH}px;--pm-lw:${LW}px;--pm-monw:${MONW}px;--pm-head-h:${MACRO.HEAD}px`;
    }
    // C10 纪律：表头与行体同宽（同宽才不错位）；表头单元本身就是「左列 + 时间轴」的 grid
    head.style.width = `${totalW}px`;
    head.style.gridTemplateColumns = `${LW}px ${win.n*MONW}px`;
    body.style.width = `${totalW}px`;

    // 全库无方向（板块全删 / 空库）：整块空态——不画表头与图例（§3.6）
    if (!allLanes.length) {
      head.innerHTML = '';
      body.innerHTML = '<div class="pm-empty">还没有方向——去设置页建一个板块，这里就有了方向的地图</div>';
      legend.style.display = 'none';
      return;
    }
    // 有方向但全部是归档板块且默认隐藏：给出可逆提示，不伪装成空库
    if (!lanes.length) {
      head.innerHTML = '';
      body.innerHTML = '<div class="pm-empty">归档板块已隐藏——打开上方「显示归档板块」可回看</div>';
      legend.style.display = 'none';
      return;
    }
    legend.style.display = '';
    head.innerHTML = macroHeadHtml(win);

    // 泳道（§3.2）：方向序 = 后端 lanes 序（板块 sort_order）；空方向占行 + 行内灰字；
    // 今天竖线每行一份（贯穿全部泳道，随横向滚动一起走）
    const shared = { nodes: 0, undated: 0, full: 0 };
    let rows = '';
    lanes.forEach((lane) => {
      rows += macroRowHTML(lane.board_id, lane, win, shared);
    });
    body.innerHTML = rows;
    // 整库无里程碑（方向都在、节点一条没有）：行体之上再叠一句总空态（方向行保留，§3.6 两态并存）
    if (!shared.full) {
      body.insertAdjacentHTML('afterbegin',
        '<div class="pm-empty">还没有里程碑——去任一板块详情定一个节点，这里就有了方向的地图</div>');
    }

    // 图例（pg-legend 同款）：四态形状 + 今天线 + 来源行。来源行计数走**落窗定档节点数**
    // n（越窗项只作贴边指示、不重复计入；未定档单列 c，§3.5 拍板 2026-10-15）+ 窗口区间 +
    // 全量口径标注（Q5 拍板 (a)：不消费项目过滤，取数与标题行一致）
    let doneF = 0; let overF = 0;
    lanes.forEach((l) => (l.milestones || []).forEach((m) => {
      const st = macroState(m);
      if (st === 'done') doneF++;
      else if (st === 'overdue') overF++;
    }));
    const winLbl = `${macroFromMI(win.from)} → ${macroToMI(win.from + win.n - 1)}`;
    legend.innerHTML = `
      <span class="li"><i class="pm-lg-dm done"></i>已达成</span>
      <span class="li"><i class="pm-lg-dm planned"></i>计划中</span>
      <span class="li"><i class="pm-lg-dm overdue"></i>逾期</span>
      <span class="li"><i class="pm-lg-dot"></i>未定档</span>
      <span class="li"><i class="ln"></i>今天</span>
      <span class="src">里程碑 ${shared.nodes} · 达成 ${doneF} · 逾期 ${overF} · 未定档 ${shared.undated} · 窗口 ${winLbl}（${win.n} 月） · 所有项目</span>`;

    // 行 / 节点点击 → 板块详情（§3.2 / §3.4；全景只读，不在此处编辑）
    body.querySelectorAll('.pm-lw.clickable').forEach((el) => {
      makeAction(el, () => {
        App.state.boardId = el.dataset.board || null;
        App.switchView('board');
      });
    });
    body.querySelectorAll('.pm-ms, .pm-arr, .pm-n').forEach((el) => {
      const row = el.closest('.pm-row');
      const lw = row ? row.querySelector('.pm-lw') : null;
      if (!lw) return;
      el.onclick = (e) => { e.stopPropagation(); lw.onclick(); };
    });
  }

  return { init, render };
})();
