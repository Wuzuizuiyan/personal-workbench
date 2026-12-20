/* 报告视图（周/月/季/年报；按 design/ui/报告-report.html 改造）：
   静态骨架（.rp-head 标题区 / .rp-tool 周期工具条 / A 层 .metrics 指标网格 / B 层段落卡）由
   index.html 承担，本文件只负责取值与 class：A 层六张指标卡（环比只吃 compare_prev）+
   板块 / 项目分布（图例带条数与占比）+ B 层段落卡片（时间 + 来源 + 正文，超 4 行可展开）。
   周期切换口径（periodKeyOf / periodShift / 切换类型回当前期）与取数方式一律不动。
   页级样式（.rp-head / .rp-tool / .b-card / .dist-legend .pct）已收录进 app.css「页面 04」段。 */
window.App.registerView('report', (model, App) => {
  const LABEL = { week: '周报', month: '月报', quarter: '季报', year: '年报' };
  const PREV_LABEL = { week: '较上周', month: '较上月', quarter: '较上季', year: '较上年' };
  // R3：请求代次 + 「成功呈现周期」——快速翻页时晚到的旧响应直接丢弃；标题 / 数据 / 追加 / 导出
  // 一律绑定最后一次成功呈现的 { type, key }，加载失败绝不把旧数据写到新周期名下。
  let presented = null;
  // B 层草稿：本次运行内存 Map（按周期分键），不做 localStorage / 跨重启持久化。
  // 折叠只动显隐，不碰 textarea 值，也不清 Map。
  const drafts = new Map();
  let draftPeriod = null;
  // 追加 / 导出串行闸（防重复提交）；按钮状态在 finally 恢复，失败不清原文。
  let submitting = false;
  let exporting = false;
  // 报告需要同时显示请求周期与已呈现周期，保留这一页的专用错误提示。
  let errorBox = null;

  const draftId = (type, key) => `${type}|${key}`;

  function setBStatus(text, isError = false) {
    const el = U.$('rp-b-status');
    if (!el) return;
    el.textContent = text || '';
    el.style.display = text ? '' : 'none';
    el.style.color = isError ? 'var(--danger)' : '';
  }

  function clearError() {
    if (errorBox) {
      errorBox.remove();
      errorBox = null;
    }
  }

  function showError(msg) {
    clearError();
    const page = U.$('view-report') && U.$('view-report').querySelector('.page');
    if (!page) return;
    const box = document.createElement('div');
    box.className = 'view-error';
    box.id = 'rp-error';
    box.innerHTML = `<span class="ve-msg">加载失败：${U.esc(msg)}</span>
      <button class="ve-retry" title="重新加载报告">重试</button>`;
    box.querySelector('.ve-retry').onclick = () => { App.renderView('report'); };
    page.prepend(box);
    errorBox = box;
  }

  // 切换呈现周期时才换草稿；同周期重渲染（追加后）保留用户正在输入的文本。
  // 首次绑定（draftPeriod === null）时，加载期间用户已输入的文本必须保留，不能静默清掉。
  function syncDraft(type, key) {
    const ta = U.$('rp-b-input');
    if (!ta) return;
    const id = draftId(type, key);
    if (draftPeriod === id) return;
    if (draftPeriod === null) {
      draftPeriod = id;
      if (ta.value) drafts.set(id, ta.value);
      else ta.value = drafts.get(id) || '';
      return;
    }
    drafts.set(draftPeriod, ta.value);
    draftPeriod = id;
    ta.value = drafts.get(id) || '';
  }

  /* 指标卡副行元素（稿面 .metric .d）：按需在 .metric 内建行，已有则复用 */
  function metricNoteEl(id) {
    const card = U.$(id).parentElement;
    let el = card.querySelector('.d');
    if (!el) { el = document.createElement('div'); el.className = 'd'; card.append(el); }
    return el;
  }

  /* 环比副行：d = null（无环比来源）则整行移除 */
  function setMetricDelta(id, d, unit, note) {
    if (d === null || d === undefined) {
      const old = U.$(id).parentElement.querySelector('.d');
      if (old) old.remove();
      return;
    }
    const el = metricNoteEl(id);
    const tail = note ? ' · ' + note : '';
    el.className = 'd' + (d > 0 ? ' up' : d < 0 ? ' dn' : '');
    el.textContent = d === 0 ? `持平${tail}` : `${d > 0 ? '↑' : '↓'} ${Math.abs(d)}${unit || ''}${tail}`;
  }

  function shift(delta) {
    const { type, key } = model.data;
    model.show(type, U.periodShift(type, key, delta));
    App.renderView('report');
  }

  function init() {
    U.$('report-back').onclick = () => App.switchView('calendar');
    U.$('report-done-source').onclick = () => {
      if (presented) TaskPanel.completions(presented.type,presented.key,presented.key+' 完成的任务');
    };
    U.$('report-type-seg').querySelectorAll('button').forEach((b) => {
      b.onclick = () => {
        if (b.dataset.ptype === model.data.type) return;
        const type = b.dataset.ptype;
        // 拍板（2026-10-14）：切换周期类型 = 回当前期（今天/本周/本月/本季/今年）；历史浏览由「上一期/下一期」承担
        model.show(type, U.periodKeyOf(type, U.todayStr()));
        App.renderView('report');
      };
    });
    U.$('report-prev').onclick = () => shift(-1);
    U.$('report-next').onclick = () => shift(1);
    // 「当前期」：回到今天所属周期（与切换周期类型同一口径），不再需要逐期翻回
    U.$('report-current').onclick = () => {
      model.show(model.data.type, U.periodKeyOf(model.data.type, U.todayStr()));
      App.renderView('report');
    };
    U.$('report-export').onclick = async () => {
      // 导出绑定成功呈现的周期：报告请求在途时按钮导出的仍是屏幕上的那一期
      if (!presented) { U.toast('报告尚未加载完成'); return; }
      if (exporting) return;
      const period = { type: presented.type, key: presented.key };
      const btn = U.$('report-export');
      exporting = true;
      if (btn) { btn.disabled = true; btn.textContent = '导出中…'; }
      try {
        const path = await api.exportReport(period.type, period.key);
        U.toast('已导出：' + path);
      } catch (err) {
        const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
        // 导出失败不清报告内容 / 草稿；按钮在 finally 恢复，禁止 unhandled rejection
        U.toast('导出失败：' + (msg || '未知错误'));
      } finally {
        exporting = false;
        if (btn) { btn.disabled = false; btn.textContent = '导出 Markdown'; }
      }
    };
    const addSection = async () => {
      const ta = U.$('rp-b-input');
      if (!ta) return;
      // 捕获提交瞬间的原文、周期与 draft key——await 期间用户可继续输入或翻周期
      const raw = ta.value;
      const submitted = raw.trim();
      if (!submitted) return;
      if (submitting) return; // 防重复提交
      // 追加同样绑定成功呈现的周期；请求在途时新周期尚未上屏，不能提前写过去
      if (!presented) { U.toast('报告尚未加载完成'); return; }
      const period = { type: presented.type, key: presented.key };
      const submittedKey = draftPeriod || draftId(period.type, period.key);
      // 提交内容就是该周期当前草稿：先落 Map，成功时据此判断「仍等于提交文本」
      drafts.set(submittedKey, raw);
      const btn = U.$('rp-b-add');
      submitting = true;
      if (btn) { btn.disabled = true; btn.textContent = '追加中…'; }
      try {
        await api.appendReportSection(period.type, period.key, submitted);
      } catch (err) {
        const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
        // 失败保留原文与草稿，按钮恢复，禁止 unhandled rejection
        setBStatus('追加失败：' + (msg || '未知错误') + '（内容已保留，可重试）', true);
        U.toast('追加失败：' + (msg || '未知错误'));
        return;
      } finally {
        submitting = false;
        if (btn) { btn.disabled = false; btn.textContent = '追加'; }
      }
      // 只清仍等于提交文本的那份草稿；用户已改写则保留
      if (drafts.get(submittedKey) === raw) drafts.delete(submittedKey);
      // 当前 UI 仅在仍是同一 key 且值未变时清；切周期 / 继续输入都保留
      if (draftPeriod === submittedKey && ta.value === raw) ta.value = '';
      setBStatus('');
      // render 自带守卫与错误兜底，不会向外抛；用户已切周期时只呈现最新请求
      await App.renderView('report');
    };
    U.$('rp-b-add').onclick = addSection;
    U.$('rp-b-input').onkeydown = (e) => {
      if (U.isImeComposing(e)) return; // R10：IME 合成中的 Enter 不是提交
      if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) addSection();
    };
    // 草稿随输入写本次运行内存（按周期分键）；折叠 / 切周期都不清它
    U.$('rp-b-input').oninput = (e) => {
      if (draftPeriod) drafts.set(draftPeriod, e.target.value);
    };
    // B 层默认展开、折叠态仅本次运行记忆；折叠只改显隐，输入框值与草稿不受影响
    U.collapsible(U.$('rp-b-head'), [U.$('rp-b'), U.$('rp-b-foot')], { key: 'report-b' });
  }

  async function render(isCurrent = model.begin()) {
    const type = model.data.type;
    if (!model.data.key) model.show(type, U.periodKeyOf(type, U.todayStr()));
    const key = model.data.key;
    clearError(); // 新一次尝试清掉旧错误；旧失败晚到时因代次不符不会再挂回来
    try {
      await renderOnce(isCurrent, type, key);
      return isCurrent() && model.data.type === type && model.data.key === key;
    } catch (err) {
      // 旧失败不得盖掉新成功；只有「最新一次且仍是当前周期」的失败才呈现。
      // 返回 false 让宿主保留重试机会。
      if (!isCurrent()) return false;
      if (model.data.type !== type || model.data.key !== key) return false;
      const msg = typeof err === 'string' ? err : (err && err.message) || String(err ?? '');
      const shown = presented
        ? `当前显示 ${LABEL[presented.type] || '报告'} ${presented.key}`
        : '当前尚无成功加载的周期';
      showError(`${msg || '未知错误'} · ${shown}（请求 ${LABEL[type] || '报告'} ${key}）`);
      return false;
    }
  }

  async function renderOnce(isCurrent, type, key) {
    const rep = await api.getReport(type, key);
    if (!isCurrent()) return; // 已有更新的请求（快速翻页）
    if (model.data.type !== type || model.data.key !== key) return; // 错期防御
    syncDraft(type, key);
    setBStatus('');
    const a = rep.layer_a;

    // 周期 seg 与标题 / 数据同批上屏：失败时控件也不会先跳到未加载成功的周期
    U.$('report-type-seg').querySelectorAll('button').forEach((b) => {
      b.classList.toggle('on', b.dataset.ptype === type);
    });
    U.$('report-title').textContent = `${LABEL[type] || '报告'} ${key}`;
    U.$('report-sub').textContent = `${a.range_from} ~ ${a.range_to}`;

    // A 层指标卡（稿面 .metrics）：数值文案沿用原口径（含分母 / 单位）
    U.$('rp-done').textContent = `${a.todos_done} / ${a.todos_total}`;
    U.$('report-done-source').hidden = !a.todos_done;
    window.TeamPersonal?.report('rp-done',a.range_from,a.range_to);
    U.$('rp-rate').textContent = a.completion_rate === null ? '—' : a.completion_rate + '%';
    U.$('rp-notes').textContent = a.notes_count + ' 条';
    U.$('rp-miles').textContent = a.milestones_done + ' 个';
    U.$('rp-decs').textContent = a.decisions_resolved + ' 项';
    U.$('rp-prev-label').textContent = PREV_LABEL[type] || '较上一周期';

    // 环比（日报无；周/月/季/年报分别标上周/上月/上季/上年）——仍只消费 compare_prev。
    // 副行只挂「待办完成 / 完成率 / 较上一周期」三卡：A 层没有随手记 / 里程碑 / 决定的环比来源
    if (a.compare_prev) {
      const [prevDone, prevRate] = a.compare_prev;
      const prevLabel = PREV_LABEL[type] || '较上一周期';
      setMetricDelta('rp-done', a.todos_done - prevDone, ' 项', prevLabel);
      setMetricDelta('rp-rate',
        a.completion_rate === null || prevRate === null ? null : a.completion_rate - prevRate,
        ' 个百分点', prevLabel);
      // 第 6 卡：完成数的相对变化（上期 0 项时百分比无意义，落 '—'），副行给出上期基数
      const pct = prevDone > 0 ? Math.round(((a.todos_done - prevDone) / prevDone) * 100) : null;
      U.$('rp-prev').textContent = pct === null ? '—' : `${pct > 0 ? '+' : ''}${pct}%`;
      const el = metricNoteEl('rp-prev');
      el.className = 'd' + (pct > 0 ? ' up' : pct < 0 ? ' dn' : '');
      el.textContent = `上期 ${prevDone} 项`;
    } else {
      setMetricDelta('rp-done', null);
      setMetricDelta('rp-rate', null);
      setMetricDelta('rp-prev', null);
      U.$('rp-prev').textContent = '—';
    }

    // 板块 / 项目分布（同口径：done_at ∈ 区间的完成项分组；空串组 = 未分板块 / 无项目）。
    // 条段用 <i>（app.css 已有段间 1px 底缝），图例 = 色块 + 名称 + 条数 + 占比（分母 = 本期完成数）
    const renderDist = (barId, legendId, dist, colorFn, nameFn, emptyText) => {
      const bar = U.$(barId), legend = U.$(legendId);
      bar.innerHTML = '';
      if (a.todos_done > 0 && dist.length) {
        legend.innerHTML = dist.map(([id, n], i) => {
          const color = colorFn(id || null);
          const pct = Math.round((n / a.todos_done) * 100);
          const seg = document.createElement('i');
          seg.style.cssText = `width:${(n / a.todos_done) * 100}%;background:${color}`;
          bar.appendChild(seg);
          return `<button type="button" class="rp-source" data-group="${i}" title="查看完成的任务"><i style="background:${U.esc(color)}"></i><span>${nameFn(id || null)}</span><b>${n}</b> <em class="pct">${pct}%</em></button>`;
        }).join('');
        legend.querySelectorAll('button[data-group]').forEach(button=>{
          const [id]=dist[+button.dataset.group];
          const group={key:barId==='rp-proj-bar'?'project_id':'board_id',id:id||''};
          button.onclick=()=>TaskPanel.completions(type,key,button.querySelector('span').textContent+' · 已完成',group);
        });
      } else {
        legend.innerHTML = `<span>${emptyText}</span>`;
      }
    };
    renderDist('rp-dist-bar', 'rp-dist-legend', a.board_distribution, App.boardColor, App.boardName, '本期无完成待办');
    renderDist('rp-proj-bar', 'rp-proj-legend', a.project_distribution || [], App.projectColor, App.projectName, '本期无完成待办');

    // B 层：段落卡片（时间 + 来源 + 正文；超 4 行截断 + 展开全文，与日视图同一 U.clamp 机制）
    const b = rep.layer_b;
    U.$('rp-b').innerHTML = b.length
      ? b.map((s) => `<div class="b-card"><div class="bm"><span>${U.esc((s.created_at || '').slice(0, 16))}</span><span class="pill${s.source === 'ai' ? ' accent' : ''}">${s.source === 'ai' ? 'AI' : '手写'}</span></div><div class="bt">${U.esc(s.content)}</div></div>`).join('')
      : '<div class="empty">写下这段时间做成的事、遇到的阻碍和下次要继续的工作。</div>';
    U.$('rp-b').querySelectorAll('.bt').forEach((el) => U.clamp(el, { lines: 4 }));
    // 全部呈现内容写成功后，才把该周期记作「成功呈现周期」——追加/导出据此绑定
    presented = { type, key };
  }

  return { init, render };
});
