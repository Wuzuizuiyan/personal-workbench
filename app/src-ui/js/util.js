/* 日期与通用工具（与原型同名同行为） */
window.Views = window.Views || {};
window.U = (() => {
  const WEEK_CN = ['日', '一', '二', '三', '四', '五', '六'];
  const pad = (n) => String(n).padStart(2, '0');

  const fmtDate = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const todayStr = () => fmtDate(new Date());
  /** 相对今天的偏移日期，原型 D(o) */
  const D = (o) => {
    const d = new Date();
    d.setDate(d.getDate() + o);
    return fmtDate(d);
  };
  const parseDate = (s) => new Date(s + 'T00:00:00');

  const dayLabel = (dateStr) => {
    if (dateStr === D(0)) return '今天';
    if (dateStr === D(-1)) return '昨天';
    const d = parseDate(dateStr);
    return `${d.getMonth() + 1}月${d.getDate()}日`;
  };
  const daySub = (dateStr) => {
    const d = parseDate(dateStr);
    return `${d.getMonth() + 1}月${d.getDate()}日 · 周${WEEK_CN[d.getDay()]}`;
  };
  const ageOf = (dateStr) =>
    Math.round((parseDate(D(0)) - parseDate(dateStr)) / 86400000);

  /** ISO 周：返回 {year, week}（周一为一周起点） */
  const isoWeek = (date) => {
    const d = new Date(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()));
    const dayNum = d.getUTCDay() || 7;
    d.setUTCDate(d.getUTCDate() + 4 - dayNum);
    const yearStart = new Date(Date.UTC(d.getUTCFullYear(), 0, 1));
    const week = Math.ceil(((d - yearStart) / 86400000 + 1) / 7);
    return { year: d.getUTCFullYear(), week };
  };
  const weekKeyOf = (dateStr) => {
    const { year, week } = isoWeek(parseDate(dateStr));
    return `${year}-W${pad(week)}`;
  };
  const monthKeyOf = (dateStr) => dateStr.slice(0, 7);
  /** 季 key（自然季，Q1 = 1–3 月）：2026-10-10 → 2026-Q4 */
  const quarterKeyOf = (dateStr) => {
    const d = parseDate(dateStr);
    return `${d.getFullYear()}-Q${Math.floor(d.getMonth() / 3) + 1}`;
  };
  /** 日期 → 报告视图周期 key（day/week/month/quarter/year，与 Rust key_of 同口径） */
  const periodKeyOf = (type, dateStr) => {
    if (type === 'day') return dateStr;
    if (type === 'week') return weekKeyOf(dateStr);
    if (type === 'quarter') return quarterKeyOf(dateStr);
    if (type === 'year') return dateStr.slice(0, 4);
    return monthKeyOf(dateStr);
  };
  /** 上一期 / 下一期 key（delta = ±1）：报告视图周期导航，口径与 Rust prev_key 一致 */
  const periodShift = (type, key, delta) => {
    if (type === 'year') return String(Number(key) + delta);
    if (type === 'day') {
      const d = parseDate(key);
      d.setDate(d.getDate() + delta);
      return fmtDate(d);
    }
    if (type === 'week') {
      const [y, w] = key.split('-W').map(Number);
      const d = new Date(y, 0, 4); // ISO 第 1 周必含 1/4
      d.setDate(d.getDate() - ((d.getDay() + 6) % 7) + (w - 1 + delta) * 7);
      const iso = isoWeek(d);
      return `${iso.year}-W${pad(iso.week)}`;
    }
    const [y, rest] = key.split('-');
    const year = Number(y);
    if (type === 'quarter') {
      const q = Number(rest.slice(1)) + delta; // 'Q4' → 4
      if (q < 1) return `${year - 1}-Q4`;
      if (q > 4) return `${year + 1}-Q1`;
      return `${year}-Q${q}`;
    }
    const m = Number(rest) + delta;
    if (m < 1) return `${year - 1}-12`;
    if (m > 12) return `${year + 1}-01`;
    return `${year}-${pad(m)}`;
  };

  /** created_at "YYYY-MM-DD HH:MM:SS" → "HH:MM" */
  const timeOf = (ts) => (ts || '').slice(11, 16);

  const esc = (s) =>
    String(s ?? '').replace(/[&<>"']/g, (c) =>
      ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  /* 中文 IME 的真实事件顺序在两处出现：
     - keydown Enter 时 isComposing=true；
     - compositionend 先到，随后才有一个 isComposing=false 的确认 Enter。
     后者不能只看 e.isComposing，否则候选确认会提交；但也不能吞掉用户确认候选后
     真正按下的第二次 Enter。这里按元素记录 composition 生命周期，只消费紧接着
     compositionend 的第一个 Enter 确认键；不靠时长猜测。 */
  const imeStates = new WeakMap();
  const imeHandledEvents = new WeakSet();
  function imeState(el) {
    if (!el || typeof el !== 'object') return null;
    let st = imeStates.get(el);
    if (!st) {
      st = { composing: false, pendingEnter: false, enterDuringComposition: false,
        lastCompositionKey: null, pointerDuringComposition: false };
      imeStates.set(el, st);
    }
    return st;
  }
  const imeKeyIsEnter = (e) => !!(e && (e.key === 'Enter' || e.keyCode === 13));
  const imeSelectionKey = (key) => key === ' ' || key === 'Spacebar' || key === 'Escape' || key === 'Tab'
    || /^[1-9]$/.test(key || '');
  function installImeGuard() {
    if (typeof document === 'undefined' || !document.addEventListener) return;
    document.addEventListener('compositionstart', (e) => {
      const st = imeState(e.target);
      if (!st) return;
      st.composing = true;
      st.pendingEnter = false;
      st.enterDuringComposition = false;
      st.lastCompositionKey = null;
      st.pointerDuringComposition = false;
    }, true);
    document.addEventListener('compositionend', (e) => {
      const st = imeState(e.target);
      if (!st) return;
      st.composing = false;
      // 只有确证的“选择/提交”键（空格）、组合态 Enter、鼠标/失焦才表示这次
      // compositionend 不是候选确认 Enter 的先行事件。普通拼音字母 keyup
      //（例如 ni 的 i）绝不把后续确认 Enter 放行。
      const endedBySelection = imeSelectionKey(st.lastCompositionKey);
      const endedByEnterKey = st.lastCompositionKey === 'Enter';
      if (st.enterDuringComposition || endedByEnterKey || endedBySelection || st.pointerDuringComposition) {
        st.pendingEnter = false;
      } else {
        st.pendingEnter = true;
      }
      st.enterDuringComposition = false;
      st.lastCompositionKey = null;
      st.pointerDuringComposition = false;
    }, true);
    document.addEventListener('keydown', (e) => {
      const st = imeState(e.target);
      if (!st) return;
      if (st.composing) st.lastCompositionKey = e.key || '';
      if (st.pendingEnter && !imeKeyIsEnter(e)) st.pendingEnter = false;
    }, true);
    document.addEventListener('keyup', (e) => {
      const st = imeState(e.target);
      if (st && st.pendingEnter && !imeKeyIsEnter(e)) st.pendingEnter = false;
    }, true);
    document.addEventListener('pointerdown', (e) => {
      const st = imeState(e.target);
      if (!st) return;
      if (st.composing) st.pointerDuringComposition = true;
      st.pendingEnter = false;
    }, true);
    document.addEventListener('blur', (e) => {
      const st = imeState(e.target);
      if (st) st.pendingEnter = false;
    }, true);
  }
  installImeGuard();

  const isImeComposing = (e) => {
    const eventObj = e && typeof e === 'object' ? e : null;
    const st = imeState(e && e.target);
    const enter = imeKeyIsEnter(e);
    const nativeComposing = !!(e && (e.isComposing || e.keyCode === 229));
    if (eventObj && imeHandledEvents.has(eventObj)) return true; // 同一事件多监听器幂等
    if (st && enter && (nativeComposing || st.composing)) st.enterDuringComposition = true;
    if (st && st.composing) return true;
    if (nativeComposing) return true;
    if (st && enter && st.pendingEnter) {
      st.pendingEnter = false; // 这是候选确认 Enter，不是第二次提交
      if (eventObj) imeHandledEvents.add(eventObj);
      return true;
    }
    return false;
  };

  /** 待决定来源标签（固定枚举，中文显示）：只认 source_kind 原值，缺失 / 非法一律 unknown，
      不根据标题 / 正文 / source_note_id 猜历史来源。 */
  const DECISION_SOURCES = [
    ['manual', '手动'],
    ['note', '随手记'],
    ['review', '代码评审'],
    ['gui', 'GUI 走查'],
    ['session', '会话'],
    ['other', '其他'],
    ['unknown', '未知'],
  ];
  const DECISION_SOURCE_CN = Object.fromEntries(DECISION_SOURCES);
  const decisionSourceLabel = (kind) => DECISION_SOURCE_CN[kind] || DECISION_SOURCE_CN.unknown;

  const $ = (id) => document.getElementById(id);

  /** 右下角浮层提示。opts.actions = [{ label, onClick }] 时内嵌操作按钮（如删除后的「撤销」），
      约 5s 自动消失；普通提示 2.6s。样式在 app.css 的 .wb-toast（tokens 变量 + 三主题）。 */
  let toastTimer = null;
  const toast = (msg, opts = {}) => {
    const acts = opts.actions || [];
    let el = document.getElementById('wb-toast');
    if (!el) {
      el = document.createElement('div');
      el.id = 'wb-toast';
      el.className = 'wb-toast';
      el.setAttribute('role','status');
      document.body.appendChild(el);
    }
    const dismiss = () => {
      clearTimeout(toastTimer);
      el.classList.remove('show');
      el.inert = true;
    };
    el.inert = false;
    el.innerHTML = '';
    const span = document.createElement('span');
    span.textContent = msg;
    el.appendChild(span);
    acts.forEach((a) => {
      const b = document.createElement('button');
      b.className = 'wb-toast-act';
      b.textContent = a.label;
      b.onclick = () => { dismiss(); if (a.onClick) a.onClick(); };
      el.appendChild(b);
    });
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(dismiss, acts.length ? 5000 : 2600);
  };

  /** 卡片折叠（A3）：给卡片头注入纯文本 chevron（▾/▸，同 project.js folder-toggle 的克制做法），
      点头部（非按钮区域）或 chevron 切换 bodyEl 显隐。opts.key 标识卡片，收起态模块级保留
      （会话内有效，不持久化）；opts.collapsed 为初始收起（默认展开）。bodyEl 可为元素或数组。
      恢复展开时还原 body 原 inline display（如「+ 待办」输入行的 display:none 不被清掉）。 */
  const foldState = new Map();
  const origDisplay = new WeakMap();
  const collapsible = (headerEl, bodyEl, opts = {}) => {
    const key = opts.key || headerEl.id;
    const bodies = Array.isArray(bodyEl) ? bodyEl : [bodyEl];
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'card-fold';
    headerEl.prepend(btn);
    const apply = (collapsed) => {
      btn.textContent = collapsed ? '▸' : '▾';
      btn.title = collapsed ? '展开' : '收起';
      bodies.forEach((b) => {
        if (!origDisplay.has(b)) origDisplay.set(b, b.style.display);
        b.style.display = collapsed ? 'none' : origDisplay.get(b);
      });
    };
    const toggle = () => {
      const next = !foldState.get(key);
      foldState.set(key, next);
      apply(next);
    };
    if (!foldState.has(key)) foldState.set(key, !!opts.collapsed);
    apply(foldState.get(key));
    headerEl.addEventListener('click', (e) => {
      if (e.target.closest('button')) return;
      toggle();
    });
    btn.onclick = (e) => { e.stopPropagation(); toggle(); };
    // 句柄：调用方可强制展开 / 收起（如日历抽屉每次重新打开都恢复展开），
    // 不改变既有「模块级记忆」语义；既有调用方忽略返回值即可。
    return {
      set(collapsed) { foldState.set(key, !!collapsed); apply(!!collapsed); },
      toggle,
      collapsed: () => !!foldState.get(key),
    };
  };

  /** 长文本截断（A3）：内容超 opts.lines（默认 4）行时 line-clamp 截断 + 「展开全文/收起」小按钮，
      未超行不渲染按钮（scrollHeight 判定）；须在 el 已入 DOM（有布局）后调用。 */
  const clamp = (el, opts = {}) => {
    const n = opts.lines || 4;
    el.classList.add('u-clamp');
    el.style.webkitLineClamp = String(n);
    if (el.scrollHeight - el.clientHeight <= 1) {
      el.classList.remove('u-clamp');
      el.style.webkitLineClamp = '';
      return;
    }
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'u-clamp-btn';
    btn.textContent = '展开全文';
    btn.onclick = (e) => {
      e.stopPropagation();
      const open = el.classList.toggle('open');
      el.style.webkitLineClamp = open ? 'unset' : String(n);
      btn.textContent = open ? '收起' : '展开全文';
    };
    el.insertAdjacentElement('afterend', btn);
  };

  // Duplicate historical conversions must never pick a winner by list order.
  function noteDecisions(items){
    const index=new Map();
    for(const item of items){
      const id=item.source_note_id;
      if(id)index.set(id,index.has(id)?{ambiguous:true}:item);
    }
    return index;
  }

  return { noteDecisions, WEEK_CN, pad, fmtDate, todayStr, D, parseDate, dayLabel, daySub, ageOf, isoWeek, weekKeyOf, monthKeyOf, quarterKeyOf, periodKeyOf, periodShift, timeOf, esc, isImeComposing, DECISION_SOURCES, decisionSourceLabel, $, toast, collapsible, clamp };
})();
