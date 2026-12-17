/* Skill 审校卡片（设置页可挂载）：window.SkillReview = { init, render }
   显式依赖：init({ host, api })；不使用 MutationObserver、不自动寻找全局节点。
   api 固定接口（由主 agent 在 api.js 注册）：
     listSkillProposals() -> Promise<SkillProposalSummary[]>
     previewSkillRevision(todoId) -> Promise<SkillProposalPreview>
     applySkillRevision(todoId, fingerprint) -> Promise<SkillApplyOutcome>
   批准时只回传预览里实际显示的 todo_id + fingerprint，目标/内容由 Rust 从库内 note 重读。 */
window.SkillReview = (() => {
  'use strict';

  const state = {
    host: null,
    api: null,
    doc: null,
    proposals: [],
    preview: null,
    busy: false,
    error: '',
    notice: '',
    retry: null,
  };

  function msg(e) {
    if (typeof e === 'string') return e;
    if (e && e.message) return String(e.message);
    return String(e);
  }

  function el(tag, cls, text) {
    const n = state.doc.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = String(text);
    return n;
  }

  function clear(node) {
    while (node.firstChild) node.removeChild(node.firstChild);
  }

  function requireApi(api) {
    if (!api || typeof api.listSkillProposals !== 'function'
      || typeof api.previewSkillRevision !== 'function'
      || typeof api.applySkillRevision !== 'function') {
      throw new Error('SkillReview.init 需要 api.{listSkillProposals,previewSkillRevision,applySkillRevision}');
    }
  }

  function init({ host, api } = {}) {
    if (!host || typeof host.appendChild !== 'function') {
      throw new Error('SkillReview.init 需要宿主元素 host（显式传入，不自动查找）');
    }
    requireApi(api);
    const doc = host.ownerDocument || (typeof document !== 'undefined' ? document : null);
    if (!doc || typeof doc.createElement !== 'function') {
      throw new Error('SkillReview 需要可创建节点的 ownerDocument');
    }
    state.host = host;
    state.api = api;
    state.doc = doc;
    state.proposals = [];
    state.preview = null;
    state.busy = false;
    state.error = '';
    state.notice = '';
    state.retry = null;
    return render();
  }

  function render() {
    if (!state.host || !state.api) {
      return Promise.reject(new Error('SkillReview 未初始化：先 init({host, api})'));
    }
    return refresh();
  }

  async function refresh() {
    if (state.busy) return;
    state.busy = true;
    state.error = '';
    state.preview = null;
    state.retry = () => refresh();
    paint();
    try {
      const list = await state.api.listSkillProposals();
      state.proposals = Array.isArray(list) ? list : [];
    } catch (e) {
      state.error = '读取提案失败：' + msg(e);
    } finally {
      state.busy = false;
      paint();
    }
  }

  async function openPreview(todoId) {
    if (state.busy) return;
    state.busy = true;
    state.error = '';
    state.notice = '';
    state.preview = null;
    state.retry = () => openPreview(todoId);
    paint();
    try {
      state.preview = await state.api.previewSkillRevision(todoId);
    } catch (e) {
      state.error = '预览失败：' + msg(e);
    } finally {
      state.busy = false;
      paint();
    }
  }

  async function approve() {
    if (state.busy) return;
    const pv = state.preview;
    // 没有实际显示的预览 / 预览不可应用 → 不提交（绝无默认自动批准）
    if (!pv || !pv.can_apply) return;
    state.busy = true;
    state.error = '';
    state.retry = () => approve();
    paint(); // 立即禁用按钮，重复点击被 busy 与 disabled 双重拦截
    try {
      const out = await state.api.applySkillRevision(pv.todo_id, pv.fingerprint);
      state.notice = (out && out.message) || '已应用修订';
      state.preview = null;
      try {
        const list = await state.api.listSkillProposals();
        state.proposals = Array.isArray(list) ? list : [];
      } catch (e) {
        state.error = '应用已成功，但刷新列表失败：' + msg(e);
      }
    } catch (e) {
      state.error = '应用失败（可重试）：' + msg(e);
    } finally {
      state.busy = false;
      paint();
    }
  }

  function cancel() {
    if (state.busy) return;
    state.preview = null;
    state.error = '';
    state.retry = null;
    paint();
  }

  function button(text, cls, onClick) {
    const b = el('button', cls, text);
    b.type = 'button';
    b.disabled = state.busy;
    b.onclick = (ev) => {
      if (ev && typeof ev.preventDefault === 'function') ev.preventDefault();
      if (b.disabled || state.busy) return undefined;
      return onClick();
    };
    return b;
  }

  function head() {
    const h = el('header', 'sr-head');
    const left = el('div', 'sr-head-left');
    left.appendChild(el('h3', 'sr-title', 'Skill 审校'));
    left.appendChild(el('p', 'sr-sub', '提案来自待办 note；只有人工点击「批准并应用」才会落盘。'));
    h.appendChild(left);
    h.appendChild(button('刷新提案', 'sr-refresh', () => refresh()));
    return h;
  }

  function errorBox() {
    if (!state.error) return null;
    const box = el('div', 'sr-error');
    box.appendChild(el('p', 'sr-error-text', state.error));
    box.appendChild(button('重试', 'sr-retry', () => {
      if (state.retry) return state.retry();
      return refresh();
    }));
    return box;
  }

  function noticeBox() {
    if (!state.notice) return null;
    const box = el('div', 'sr-notice');
    box.appendChild(el('p', 'sr-notice-text', state.notice));
    return box;
  }

  function listView() {
    const wrap = el('div', 'sr-list-wrap');
    if (!state.proposals.length) {
      wrap.appendChild(el('p', 'sr-empty', state.busy ? '读取中…' : '暂无待审 skill 提案。'));
      return wrap;
    }
    const ul = el('ul', 'sr-list');
    state.proposals.forEach((p) => {
      const li = el('li', 'sr-item');
      const b = el('button', 'sr-item-btn');
      b.type = 'button';
      b.disabled = state.busy;
      b.onclick = () => openPreview(p.todo_id);
      b.appendChild(el('span', 'sr-item-title', p.title || p.todo_id));
      b.appendChild(el('span', 'sr-item-meta',
        [p.target, p.version, p.status].filter(Boolean).join(' · ')));
      if (p.reason) b.appendChild(el('span', 'sr-item-reason', p.reason));
      li.appendChild(b);
      ul.appendChild(li);
    });
    wrap.appendChild(ul);
    return wrap;
  }

  function metaRow(dl, label, value, cls) {
    dl.appendChild(el('dt', null, label));
    dl.appendChild(el('dd', cls || null, value === undefined || value === null || value === '' ? '—' : value));
  }

  function previewView(pv) {
    const wrap = el('div', 'sr-preview');
    const headRow = el('div', 'sr-preview-head');
    headRow.appendChild(el('h4', 'sr-preview-title', '审校：' + (pv.todo_title || pv.todo_id)));
    wrap.appendChild(headRow);

    const dl = el('dl', 'sr-meta');
    metaRow(dl, '提案 id', pv.todo_id, 'sr-todo-id');
    metaRow(dl, '目标', pv.target, 'sr-target');
    metaRow(dl, '版本', pv.version + (pv.base_version ? '（基线 ' + pv.base_version + '）' : '（新建）'));
    metaRow(dl, '来源', pv.project_name ? ('项目：' + pv.project_name) : '全局');
    metaRow(dl, '预览指纹', pv.fingerprint, 'sr-fingerprint');
    wrap.appendChild(dl);

    if (Array.isArray(pv.conflicts) && pv.conflicts.length) {
      const box = el('div', 'sr-conflicts');
      box.appendChild(el('p', 'sr-conflicts-title', '阻断应用的冲突'));
      const ul = el('ul');
      pv.conflicts.forEach((c) => ul.appendChild(el('li', null, c)));
      box.appendChild(ul);
      wrap.appendChild(box);
    }
    if (Array.isArray(pv.warnings) && pv.warnings.length) {
      const box = el('div', 'sr-warnings');
      box.appendChild(el('p', 'sr-warnings-title', '提示'));
      const ul = el('ul');
      pv.warnings.forEach((w) => ul.appendChild(el('li', null, w)));
      box.appendChild(ul);
      wrap.appendChild(box);
    }

    const oldSec = el('section', 'sr-pane');
    oldSec.appendChild(el('h5', 'sr-pane-title', '旧文（当前目标）'));
    oldSec.appendChild(el('pre', 'sr-old', pv.old_text === null || pv.old_text === undefined ? '（新文件）' : pv.old_text));
    wrap.appendChild(oldSec);

    const diffSec = el('section', 'sr-pane');
    diffSec.appendChild(el('h5', 'sr-pane-title', '行差异'));
    const ol = el('ol', 'sr-diff');
    const diff = Array.isArray(pv.diff) ? pv.diff : [];
    if (!diff.length) {
      ol.appendChild(el('li', 'sr-diff-same', '（无差异）'));
    }
    diff.forEach((d) => {
      const mark = d.kind === 'add' ? '+ ' : (d.kind === 'remove' ? '- ' : '  ');
      ol.appendChild(el('li', 'sr-diff-' + (d.kind || 'same'), mark + (d.text === undefined ? '' : d.text)));
    });
    diffSec.appendChild(ol);
    wrap.appendChild(diffSec);

    const newSec = el('section', 'sr-pane');
    newSec.appendChild(el('h5', 'sr-pane-title', '新文（完整目标文本）'));
    newSec.appendChild(el('pre', 'sr-new', pv.new_text));
    wrap.appendChild(newSec);

    const foot = el('footer', 'sr-actions');
    const approveBtn = button(pv.can_apply && !state.busy ? '批准并应用' : '不可应用', 'sr-approve', () => approve());
    approveBtn.disabled = state.busy || !pv.can_apply;
    foot.appendChild(approveBtn);
    foot.appendChild(button('取消', 'sr-cancel', () => cancel()));
    wrap.appendChild(foot);
    return wrap;
  }

  function paint() {
    if (!state.host || !state.doc) return;
    clear(state.host);
    const card = el('section', 'sr-card');
    card.appendChild(head());
    const err = errorBox();
    if (err) card.appendChild(err);
    const notice = noticeBox();
    if (notice) card.appendChild(notice);
    const body = el('div', 'sr-body');
    body.appendChild(state.preview ? previewView(state.preview) : listView());
    card.appendChild(body);
    state.host.appendChild(card);
  }

  return { init, render };
})();
