/* 乙稿：首页分开呈现需要人处理的事项、正在做的工作和今天的安排。
   API 给出日期和状态集合。提醒与任务可以指向同一个 ID，但不重复统计今日任务。 */
window.FocusDesk = (() => {
  const $ = U.$;
  const esc = U.esc;
  const states = {todo:'待办', doing:'进行中', done:'已完成'};
  let filter = 'all', expanded = false, showAll = false, snapshot = null;
  const deferred = new Set();
  const icon = k => `<span class="ico" aria-hidden="true">${ICO[k]}</span>`;
  const act = (key, content, cls = '', label = '') =>
    `<button type="button" class="${cls}" data-fn="${esc(key)}"${label ? ' aria-label="' + esc(label) + '"' : ''}>${content}</button>`;
  const meta = t => [t.project_id ? App.projectName(t.project_id) : '未分项目', t.board_id && App.boardName(t.board_id)].filter(Boolean).join(' · ');
  const fmt = date => date.slice(0,4) !== U.todayStr().slice(0,4) ? date : `${+date.slice(5,7)} 月 ${+date.slice(8)} 日`;
  const dueMeta = t => {
    const d = t.due_date;
    if (!d) return '';
    const n = U.ageOf(d);
    return n > 0 ? `逾期 ${n} 天` : n === 0 ? '今天截止' : n === -1 ? '明天截止' :
      `${U.daySub(d)}截止`;
  };
  function issue(kind, t, sub, action, allowLater) {
    if(t.team)return `<div class="focus-issue due" data-team-private>
      <button type="button" class="focus-open" ${TeamPersonal.attrs(t)}>
        <span class="focus-sign">${icon('flag')}</span><span class="focus-line"><b>${esc(t.title)}</b>
        <small>${esc(dueMeta(t)+' · 团队 · '+t.project_title)}</small></span>
        <span class="focus-action"><span>查看任务</span>${icon('right')}</span></button>
    </div>`;
    const later = deferred.has(kind + t.id);
    const id = kind + ':' + t.id;
    const text = esc(t.title);
    const sign = {due:'flag', decision:'dec'}[kind];
    return `<div class="focus-issue ${kind}${later ? ' later' : ''}">
      ${act(id, `<span class="focus-sign">${icon(sign)}</span><span class="focus-line"><b>${text}</b>
        <small>${later ? '稍后 · ' : ''}${sub}</small></span>
        <span class="focus-action"><span>${action}</span>${icon('right')}</span>`, 'focus-open')}
      ${allowLater ? act('later:' + kind + t.id, later ? '恢复' : '稍后','focus-later', (later ? '恢复提醒 ' : '本次稍后处理 ') + t.title) : ''}
    </div>`;
  }

  function needsAttention(focus, decisions) {
    const soon = focus.deadlines.filter(t => t.due_date <= U.D(2));
    const pending = decisions.filter(d => !App.isProjectHidden(d.project_id));
    const groups = [];
    for (const t of soon) groups.push({
      kind:'due',item:t,subtitle:dueMeta(t)+' · '+App.projectName(t.project_id),action:'查看任务',
      urgent:t.due_date <= focus.date
    });
    for (const t of window.TeamPersonal?.dueThrough(U.D(2))||[])groups.push({
      kind:'due',item:t,urgent:t.due_date<=focus.date
    });
    for (const d of pending) groups.push({
      kind:'decision',item:d,subtitle:'待决定 · '+App.projectName(d.project_id),action:'去决定'
    });
    // 当天与逾期任务在前。若没有紧急截止，首屏为待决定和近期截止各留一个位置。
    const postponed = g => deferred.has(g.kind + g.item.id) && !g.urgent;
    const rank = g => g.urgent ? 0 : g.kind === 'decision' ? 1 : 2;
    const waiting = groups.filter(g => !postponed(g)).sort((a,b) => rank(a)-rank(b));
    const later = groups.filter(postponed);
    const preview = waiting.slice(0, 2);
    if (preview.length === 2 && preview[0].kind === 'decision') {
      const due = waiting.find(g => g.kind === 'due');
      if (due) preview[1] = due;
    }
    const rows = expanded ? [...waiting,...later] : preview;
    const count = waiting.length;
    const entries = rows.map(g => issue(g.kind,g.item,g.subtitle,g.action,!g.urgent)).join('');
    const msg = later.length ? '其余事项已留到稍后，可在下方恢复。' : '没有待决定项或近三天的截止任务';
    const extra = waiting.length > preview.length || later.length;
    if (!extra) expanded = false;
    return `<section class="focus-block focus-attention">
      <div class="focus-label">${icon('inbox')}<h2>需要你处理</h2><span>${count} 项${later.length ? ' · 稍后 '+later.length : ''}</span></div>
      <div class="focus-issues${expanded ? ' is-expanded' : ''}">${entries || `<div class="focus-empty">${icon('done')}${msg}</div>`}</div>
      ${extra ? act('expand',(expanded ? '收起' : '查看全部 '+(count+later.length)+' 项')+icon('down'),'focus-expand') : ''}
    </section>`;
  }

  const stamp = str => str ? U.dayLabel(str.slice(0,10)) + ' ' + U.timeOf(str) : '';
  function continueWork(focus) {
    const {doing,scheduled,recent_done} = focus;
    const active=window.TeamPersonal?.focus(focus.date).filter(t=>!t.done&&!t.waits.length&&!t.task.blocked_reason&&!t.pending)||[];
    const next=active.find(t=>t.status==='doing')||active[0];
    if(next&&!doing.length&&(next.status==='doing'||!scheduled.some(t=>!t.done))) {
      return `<section class="focus-block focus-resume" data-origin="resume" data-team-private>
        <div class="focus-label">${icon('clock')}<h2>${next.status==='doing'?'接着上次做':'可以开始'}</h2></div>
        <div class="focus-copy"><h3>${esc(next.title)}</h3>
          <div class="resume-context">团队 · ${esc(next.project_title)}</div>
          <p>${esc(next.task.progress||next.task.acceptance||next.task.purpose)}</p></div>
        <div class="focus-bottom"><button type="button" class="btn primary" ${TeamPersonal.attrs(next)}>查看团队任务${icon('forward')}</button></div>
      </section>`;
    }
    const current = doing[0] || scheduled.find(t => !t.done) || recent_done;
    const last = current?.done;
    const headline = doing.length ? '接着上次做' : current ? (last ? '最近完成' : '可以开始') : '今天从这里开始';
    const date = current && (last ? current.done_at : current.updated_at);
    const description = current?.note?.trim();
    const context = current ? meta(current) : '记录一件要做的事，或者安排已有任务。';
    const btnText = last ? '回看任务' : doing.length ? '继续工作' : '查看任务';
    return `<section class="focus-block focus-resume" data-origin="resume">
      <div class="focus-label">${icon('clock')}<h2>${headline}</h2><span>${esc(stamp(date))}</span></div>
      <div class="focus-copy">
        <h3>${current ? esc(current.title) : '安排第一件工作'}</h3>
        ${description ? `<div class="resume-context"><i style="background-color:${esc(App.projectColor(current.project_id))}"></i><span>${context}</span></div>` : ''}
        <p>${description ? esc(description) : current ? context + (current.due_date && !last ? ' · '+dueMeta(current) : '') : context}</p>
      </div>
      <div class="focus-bottom">
        ${current ? act('task:'+current.id, btnText+icon('forward'),'btn primary') : act('new',icon('plus')+'新建任务','btn primary')}
        ${doing.length>1 ? act('doing','在做 '+doing.length+' 项'+icon('down'),'focus-more') :
           !current ? act('calendar','前往日历'+icon('right'),'focus-more') : ''}
      </div>
    </section>`;
  }

  function row(t) {
    const near = !t.done && t.due_date && t.due_date <= U.D(2);
    const due = t.due_date ? fmt(t.due_date) : '—';
    const color = App.projectColor(t.project_id);
    const text = `<span class="ft-title"><i></i><span>${esc(t.title)}</span></span>
      <span class="ft-project"><i style="background-color:${esc(color)}"></i><span>${App.projectName(t.project_id)}</span></span>
      <span class="ft-status">${states[t.status]}</span>
      <span class="ft-due ${near ? 'near' : ''}">${esc(due)}</span>${icon('right')}`;
    return act('task:' + t.id, text, 'ft-row ' + t.status);
  }
  function tasks(focus) {
    const shared=window.TeamPersonal?.focus(focus.date)||[];
    // Keep team commitments visible even when they have no private date.
    const items = [...shared.filter(t=>!t.done),...focus.scheduled,...shared.filter(t=>t.done)];
    const filtered = items.filter(t => filter==='all' || t.status===filter);
    const filters = ['all','doing','todo','done'].map(k => {
      const n = items.filter(t => t.status === k).length;
      return `<button type="button" data-fn="filter:${k}" aria-pressed="${k===filter}">${k==='all'?'全部':states[k]+' '+n}</button>`;
    }).join('');
    const shown = showAll ? filtered : filtered.slice(0,10);
    const done = items.filter(t => t.done).length;
    const meter = items.length ? `<span class="ft-meter" role="img" aria-label="${shared.length?'当前待办的':'今天安排的'} ${items.length} 项中已完成 ${done} 项" title="已完成 ${done} / ${items.length}" style="--portion:${100*done/items.length}%"></span>` : '';
    const empty = !items.length ? '今天还没有安排任务' : '当前筛选下没有任务';
    return `<section class="focus-tasks" data-origin="today">
      <div class="ft-header"><h2>${shared.length?'我的待办':'今日任务'} <small>${items.length}</small></h2>
        ${meter}<div class="ft-filters" role="group" aria-label="按任务状态筛选">${filters}</div>
        ${act('new',icon('plus')+'新任务','btn ft-new','新建任务')}
      </div>
      ${shown.length ? `<div class="ft-labels" aria-hidden="true"><span>任务</span><span>所属项目</span><span>状态</span><span>截止日</span></div>
        <div class="ft-list">${shown.map(t=>t.team?TeamPersonal.focusRow(t):row(t)).join('')}</div>` : `<div class="ft-empty">${empty} ${filter!=='all'?act('filter:all','显示全部','focus-more'):act('board','查看看板','focus-more')}</div>`}
      ${filtered.length>10 ? act('showall',(showAll?'收起':'查看全部 '+filtered.length+' 项任务')+icon('down'),'focus-expand') : ''}
    </section>`;
  }
  function startHere() {
    const jump = (key, glyph, title, text) => act(key, icon(glyph) +
      `<span><b>${title}</b><small>${text}</small></span>` + icon('right'), 'first-link');
    return `<section class="first-work" data-origin="start" aria-labelledby="first-title">
      ${$('first-harbor').innerHTML}
      <div class="first-copy">
        <p class="focus-label">${icon('calendar')}今天还没有安排任务</p>
        <h2 id="first-title">从一件想做的事开始</h2>
        <p>直接记下今天的任务，或先建一个项目，<br>把相关的任务、想法和资料放在一起。</p>
        <div class="first-actions">
          ${act('new',icon('plus')+'新建任务','btn primary')}
          ${act('project',icon('folder')+'新建项目','btn')}
        </div>
      </div>
    </section>
    <div class="first-links" data-origin="shortcuts">
      ${jump('note','note','随手记','留个想法，稍后决定')}
      ${jump('calendar','calendar','日历','按日期安排工作')}
      ${jump('board','board','看板','按进度整理任务')}
    </div>`;
  }

  function paint() {
    const {focus,decisions} = snapshot;
    const root = $('work-focus');
    const old = root.querySelector('.focus-issues');
    const scroll = old?.scrollTop || 0;
    const active = root.contains(document.activeElement) && document.activeElement?.dataset.fn;
    const from = active && document.activeElement.closest('[data-origin]')?.dataset.origin;
    const today = U.parseDate(focus.date);
    if (App.view === 'pano') {
      $('view-title').innerHTML = `<span>${today.getMonth()+1}</span><em>月</em><span>${today.getDate()}</span><em>日</em>`;
      $('view-sub').textContent = '周' + U.WEEK_CN[today.getDay()] + ' · 今天';
    }
    const notice=window.TeamPersonal?.notice()||'';
    const empty=snapshot.quiet&&!window.TeamPersonal?.count;
    root.innerHTML = notice+(empty ? startHere() :
      `<div class="focus-pair">${needsAttention(focus,decisions)}${continueWork(focus)}</div>${tasks(focus)}`);
    const list = root.querySelector('.focus-issues');
    if (expanded && list) list.scrollTop = scroll;
    if (active) [...root.querySelectorAll('[data-fn]')].find(b=>b.dataset.fn===active &&
      b.closest('[data-origin]')?.dataset.origin===from)?.focus({preventScroll:true});
  }
  function render(focus,decisions,quiet=false) {
    if (snapshot?.focus.date !== focus.date) { deferred.clear(); filter='all'; showAll=false; expanded=false; }
    snapshot = {focus,decisions,quiet};
    paint();
  }
  async function go(e) {
    const b = e.target.closest('[data-fn]');
    if (!b || !snapshot) return;
    const [a,key] = b.dataset.fn.split(':');
    const f = snapshot.focus;
    if (a==='new') return TaskPanel.create({startDate:U.todayStr()});
    if (a==='project') {
      await App.openProject(null);
      const project = App.readPage('project');
      if (project.active() && !project.data.id) Views.project.beginCreate();
      return;
    }
    if (a==='note') return Capture.open({date:U.todayStr(),projectId:null,boardId:null});
    if (a==='task' || a==='due') return TaskPanel.open(key);
    if (a==='decision') return Capture.decision(snapshot.decisions.find(x=>x.id===key));
    if (a==='doing') return TaskPanel.list('进行中的任务',f.doing,
      t=>t.status==='doing' && !App.isProjectHidden(t.project_id), async()=> (await api.getWorkFocus(f.date,1,false)).doing);
    if (a==='calendar' || a==='board') return App.switchView(a);
    if (a==='filter') { filter=key; showAll=false; }
    if (a==='expand') expanded = !expanded;
    if (a==='showall') showAll = !showAll;
    if (a==='later') {
      if (deferred.has(key)) deferred.delete(key);
      else { deferred.add(key); U.toast('已移至稍后，今天关闭工作台前可随时恢复'); }
    }
    paint();
  }
  function init() {
    $('work-focus').addEventListener('click',go);
    $('overview-tabs').addEventListener('click',e=>{
      const btn = e.target.closest('[data-overview]');
      if (!btn) return;
      const history = btn.dataset.overview==='history';
      $('overview-plan').hidden=history;
      $('overview-history').hidden=!history;
      $('overview-tabs').querySelectorAll('button').forEach(el=>{
        el.classList.toggle('on',el===btn);
        el.setAttribute('aria-pressed',String(el===btn));
      });
      if (history) App.renderView('pano');
    });
  }
  return {init,render};
})();
