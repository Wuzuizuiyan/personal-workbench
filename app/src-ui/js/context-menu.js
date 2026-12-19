// 主工作区共用菜单。所有业务操作复用已有视图，不从行标题推断记录。
(() => {
  let current;
  function close(restore = false) {
    if (!current) return;
    const { menu, origin } = current;
    current = null;
    menu.remove();
    if (restore && origin?.isConnected) origin.focus({ preventScroll: true });
  }

  function actions(target) {
    const list = [];
    function add(label, icon, run, disabled = false) {
      list.push({ label, icon, run, disabled });
    }
    const field = target.closest('textarea,input:not([type]),input:is([type=text],[type=search],[type=url],[type=password],[type=tel],[type=email])');
    if (field && !field.disabled) {
      const hidden = field.type === 'password';
      const selected = field.selectionStart !== field.selectionEnd;
      const command = name => () => {
        field.focus();
        if (!document.execCommand(name)) U.toast('请使用键盘快捷键');
      };
      if (!hidden) {
        add('剪切', '', command('cut'), !selected || field.readOnly);
        add('复制', '', command('copy'), !selected);
      }
      if (!field.readOnly) add('粘贴', '', async () => {
        const before = field.value;
        try {
          const text = await navigator.clipboard.readText();
          if (!field.isConnected || field.value !== before || document.activeElement !== field) return;
          if (text && !document.execCommand('insertText', false, text)) U.toast('请按 Ctrl + V 粘贴');
        } catch { U.toast('请按 Ctrl + V 粘贴'); }
      });
      add('全选', '', () => field.select(), !field.value);
      return list;
    }
    const selection = window.getSelection();
    if (selection?.toString() && selection.containsNode(target, true)) {
      const text = selection.toString();
      add('复制选中文字', '', () => navigator.clipboard.writeText(text));
    }
    const modal = target.closest('[aria-modal=true],.capture-overlay,.find-overlay,.dlg-mask,.tp-overlay,dialog');
    if (modal) {
      const text = target.closest('p,h2,h3,pre,code,button,li')?.innerText?.trim();
      if (text && !list.length) add('复制文字', '', () => navigator.clipboard.writeText(text));
      if (!list.length) add('返回当前窗口', 'back', () => {});
      return list;
    }

    const row = target.closest('[data-todo-id],[data-task],[data-fn^="task:"],[data-fn^="due:"]');
    const id = row?.dataset.todoId || row?.dataset.task || row?.dataset.fn?.split(':')[1];
    if (id) {
      add('查看任务', 'board', () => TaskPanel.open(id));
      add('编辑任务', 'note', () => TaskPanel.open(id, { edit: true }));
      add('复制任务标题', 'link', async () => navigator.clipboard.writeText((await api.getTodo(id)).title));
      return list;
    }
    const date = target.closest('[data-date]')?.dataset.date;
    const targetScope = App.captureTarget();
    const day = date || targetScope.date;
    const { projectId, boardId } = targetScope;
    const note = target.closest('.n-row[data-record-id]');
    const decision = target.closest('#view-decisions [data-record-id]');
    if (note) {
      const action = note.querySelector('[data-act=to-dec]');
      add('查看随手记', 'note', () => note.querySelector('button.tx')?.click());
      if (action && !action.disabled) add(action.textContent, 'dec', () => action.click());
    } else if (decision) {
      add('查看决定', 'dec', () => decision.click());
    } else if (date) {
      add('打开这一天', 'calendar', () => App.openDay(date));
    }
    add('新建任务', 'plus', () => TaskPanel.create({ projectId, boardId, startDate: day }));
    add('写随手记', 'note', () => Capture.open({ date: day, projectId, boardId }));
    add('新增待决定', 'dec', () => Capture.createDecision({ projectId, boardId }));
    add('查找', 'search', () => U.$('find-btn').click());
    return list;
  }

  function open(target, x, y, keyboard) {
    close();
    const items = actions(target);
    const menu = document.createElement('div');
    menu.className = 'wb-context';
    menu.setAttribute('role', 'menu');
    menu.setAttribute('aria-label', '工作台操作');
    const origin = target.closest('input,textarea,button,a,[tabindex]') || document.activeElement;
    current = { menu, origin };
    for (const item of items) {
      const b = document.createElement('button');
      b.type = 'button';
      b.setAttribute('role', 'menuitem');
      b.disabled = item.disabled;
      b.tabIndex = -1;
      if (item.icon) b.innerHTML = ICO[item.icon] || '';
      b.append(document.createTextNode(item.label));
      b.onmousedown = e => e.preventDefault();
      b.onclick = async () => {
        close(true);
        if (!target.isConnected) return U.toast('内容已更新，请重新选择');
        try { await item.run(); } catch { U.toast('操作未完成，请重试'); }
      };
      menu.append(b);
    }
    document.body.append(menu);
    menu.style.left = Math.max(6, Math.min(x, innerWidth - menu.offsetWidth - 6)) + 'px';
    menu.style.top = Math.max(6, Math.min(y, innerHeight - menu.offsetHeight - 6)) + 'px';
    if (keyboard) menu.querySelector('button:enabled')?.focus();
  }

  window.addEventListener('contextmenu', e => {
    e.preventDefault();
    if (current?.menu.contains(e.target)) return;
    open(e.target, e.clientX, e.clientY, false);
  }, true);
  window.addEventListener('keydown', e => {
    if (e.isComposing) return;
    if (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (current) return close(true);
      const r = e.target.getBoundingClientRect();
      return open(e.target, r.left + 8, r.bottom, true);
    }
    if (!current) return;
    const buttons = [...current.menu.querySelectorAll('button:enabled')];
    const i = buttons.indexOf(document.activeElement);
    if (e.key === 'Tab') return close(true);
    if (!['Escape', 'ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' '].includes(e.key)) return close();
    e.preventDefault();
    e.stopImmediatePropagation();
    if (e.key === 'Escape') return close(true);
    if (!buttons.length) return;
    if (e.key === 'Enter' || e.key === ' ') return buttons[Math.max(i, 0)].click();
    const n = buttons.length;
    const next = e.key === 'Home' ? 0 : e.key === 'End' ? n - 1 :
      e.key === 'ArrowDown' ? (i + 1) % n : (i < 0 ? n - 1 : (i + n - 1) % n);
    buttons[next].focus({ preventScroll: true });
  }, true);
  window.addEventListener('pointerdown', e => { if (!current?.menu.contains(e.target)) close(); }, true);
  window.addEventListener('scroll', e => { if (!current?.menu.contains(e.target)) close(); }, true);
  for (const event of ['resize', 'blur']) window.addEventListener(event, () => close());
})();
