/* 项目总览和项目详情。最近完成只看 done_at，拖拽排序或改期不会制造新的完成记录。 */
window.App.registerView('project', (model, App) => {
  const PRESET_COLORS = ['#5b8def', '#e8833a', '#5dbb6a', '#a678e3', '#d6697f', '#3aa6a0', '#c9a227', '#8a8f98'];
  const COLOR_NAMES = ['蓝', '橙', '绿', '紫', '粉', '青', '金', '灰'];
  const DONE_WINDOW_DAYS = 14;
  const DONE_PREVIEW = 3;
  const NOTE_PREVIEW = 5;
  const collapsedFolders = new Set();
  const expandedDone = new Set();
  const expandedNotes = new Set();
  let newColor = PRESET_COLORS[1];
  let showNewProject;
  let newProject;
  let pendingCard, runsCard;
  let taskFold;
  let noteFold;

  // 加载过程允许切换项目。相同项目的外部刷新也必须以后发请求为准。
  const matchesProject = (isCurrent, id) =>
    isCurrent() && model.active() && model.data.id === id;
  const refresh = () => model.active() && App.refreshCurrentView();
  const day = (date) => date.slice(0, 4) === U.todayStr().slice(0, 4) ? U.dayLabel(date) : date;
  const byRecent = (a, b) => (b.done_at || '').localeCompare(a.done_at || '');
  const byDeadline = (a, b) => (a.due_date || '9999-12-31').localeCompare(b.due_date || '9999-12-31');
  const doing = (t) => t.status === 'doing';

  // 屏蔽双击。业务错误由 api.js 统一提示，失败后保留当前输入。
  function action(button, fn) {
    button.onclick = async () => {
      if (button.disabled) return;
      button.disabled = true;
      try { await fn(); } catch (error) { console.error('项目操作失败', error); }
      finally { button.disabled = false; }
    };
  }

  function init() {
    const dots = U.$('proj-new-colors');
    const input = U.$('proj-new-name');
    const heading = U.$('proj-grid-wrap').querySelector('.phead');
    newProject = input.closest('.proj-new');
    showNewProject = document.createElement('button');
    showNewProject.className = 'btn primary';
    showNewProject.onclick = () => {
      setNewProjectVisible(newProject.hidden);
      if (!newProject.hidden) input.focus();
    };
    heading.appendChild(showNewProject);
    setNewProjectVisible(false);
    input.setAttribute('aria-label', '新项目名称');
    PRESET_COLORS.forEach((color, i) => {
      const d = document.createElement('button');
      d.className = 'color-dot' + (color === newColor ? ' on' : '');
      d.style.backgroundColor = color;
      d.title = COLOR_NAMES[i] + '色';
      d.setAttribute('aria-label', d.title);
      d.setAttribute('aria-pressed', String(color === newColor));
      d.onclick = () => {
        newColor = color;
        dots.querySelectorAll('.color-dot').forEach((x) => {
          x.classList.toggle('on', x === d);
          x.setAttribute('aria-pressed', String(x === d));
        });
      };
      dots.appendChild(d);
    });
    const create = document.createElement('button');
    create.className = 'btn primary';
    create.textContent = '创建项目';
    dots.after(create);
    action(create, async () => {
      const raw = input.value;
      if (!raw.trim()) { input.focus(); U.toast('请输入项目名称'); return; }
      const project = await api.createProject(raw.trim(), newColor, null);
      if (input.value === raw) {
        const focused = newProject.contains(document.activeElement);
        input.value = '';
        setNewProjectVisible(false);
        if (focused) showNewProject.focus();
      }
      await refresh();
      if (model.active() && !model.data.id) {
        U.toast('项目已创建', { actions: [{ label: '进入项目', onClick: () => App.openProject(project.id) }] });
      }
    });
    input.onkeydown = (e) => {
      if (U.isImeComposing(e)) return;
      if (e.key === 'Enter') create.click();
      if (e.key === 'Escape') {
        setNewProjectVisible(false);
        showNewProject.focus();
      }
    };

    U.$('proj-back').onclick = () => App.openProject(null);
    action(U.$('folder-add-btn'), async () => {
      const id = model.data.id;
      const v = await Dialog.prompt('新建文件夹', '文件夹名称', '', { required: true, okText: '创建' });
      if (!id || !v) return;
      await api.createLinkFolder(id, v);
      await refresh();
    });
    U.$('proj-todo-add-btn').onclick = () => window.TaskPanel.create({
      projectId: model.data.id, boardId: null, startDate: null,
    });
    U.$('proj-note-add-btn').onclick = () => window.Capture.open({
      projectId: model.data.id, boardId: null, date: U.todayStr(),
    });

    taskFold = U.collapsible(U.$('proj-todo-h'), U.$('proj-todos'), { key: 'proj-todo' });
    noteFold = U.collapsible(U.$('proj-note-h'), U.$('proj-notes'), { key: 'proj-note' });
    pendingCard = document.createElement('section');
    pendingCard.className = 'card pj-decisions';
    runsCard = document.createElement('section');
    runsCard.className = 'card run-list';
    runsCard.hidden = true;
    U.$('proj-todo-h').closest('.card').before(runsCard);
    U.$('proj-todo-h').closest('.card').before(pendingCard);
  }

  function setNewProjectVisible(open) {
    newProject.hidden = !open;
    showNewProject.textContent = open ? '收起' : '新建项目';
    showNewProject.setAttribute('aria-expanded', String(open));
    showNewProject.classList.toggle('primary', !open);
  }

  async function render(isCurrent = model.begin()) {
    const pid = model.data.id;
    const detail = U.$('proj-detail');
    const grid = U.$('proj-grid-wrap');
    U.$('view-project').classList.toggle('pj-detail-active', !!pid);
    if (pid) {
      grid.style.display = 'none';
      if (detail.dataset.projectId !== pid) detail.style.display = 'none';
    } else {
      grid.style.display = '';
      detail.style.display = 'none';
    }
    try {
      const projects = await api.listProjects(true);
      if (!matchesProject(isCurrent, pid)) return false;
      const p = projects.find((x) => x.id === pid);
      if (p) return await renderDetail(p, isCurrent);
      if (pid) {
        model.clearMissing(pid);
        if (model.filter === pid) {
          await App.setCurrentProject(null, { rerender: false });
        }
        if (!matchesProject(isCurrent, null)) return false;
        grid.style.display = '';
        detail.style.display = 'none';
        U.$('view-project').classList.remove('pj-detail-active');
      }
      return await renderGrid(projects, isCurrent);
    } catch (error) {
      if (isCurrent() && model.active()) throw error;
      return false;
    }
  }

  function editActions(node, p) {
    const edit = node.querySelector('[data-act="edit"]');
    if (edit) action(edit, async () => {
      const v = await Dialog.form({
        title: '编辑项目', okText: '保存',
        fields: [
          { key: 'name', label: '名称', value: p.name, required: true },
          { key: 'color', label: '颜色', type: 'color', value: p.color },
          { key: 'description', label: '描述', type: 'textarea', rows: 3, value: p.description },
        ],
        onSubmit: (_values, changes) => api.updateProject(p, changes),
      });
      if (!v) return;
      await refresh();
    });
    action(node.querySelector('[data-act="archive"]'), async () => {
      const isCurrent = model.current(), archived = !p.archived;
      await api.archiveProject(p.id, archived);
      if (matchesProject(isCurrent, p.id) && model.filter === (archived ? p.id : null)) {
        await App.setCurrentProject(archived ? null : p.id, { rerender: false });
      }
      await refresh();
    });
    const del = node.querySelector('[data-act="delete"]');
    if (del) action(del, async () => {
      if (!await Dialog.confirm({
        title: '删除项目', message: `确定删除「${p.name}」？已有任务、文件夹或记录的项目可以先归档。`,
        okText: '删除', danger: true,
      })) return;
      await api.deleteProject(p.id);
      await refresh();
    });
  }

  function previewLine(label, t, p) {
    const title = U.esc(t.title);
    const caption = t.done && t.done_at ? day(t.done_at.slice(0, 10)) + '完成' : label;
    const text = p.archived ? `<span>${title}</span>`
      : `<button class="pj-task-link" data-task="${U.esc(t.id)}" title="${title}">${title}</button>`;
    return `<div class="pj-preview"><span>${U.esc(caption)}</span>${text}</div>`;
  }

  function projCard(p, topFolders, items) {
    const card = document.createElement('article');
    card.className = 'p-card';
    card.dataset.projectId = p.id;
    card.style.setProperty('--bc', p.color);
    const pending = items.filter((t) => !t.done).sort(byDeadline);
    const started = pending.filter(doing);
    const next = started[0] || pending[0];
    const progress = started[0]?.note?.trim();
    const finished = items.filter((t) => t.done && t.done_at).sort(byRecent)[0];
    const due = pending[0]?.due_date;
    const overdue = pending.filter((t) => t.due_date && t.due_date < U.todayStr()).length;
    const badge = p.archived ? '' : overdue ? `逾期 ${overdue} 项` : due ? day(due) + '截止' : '';
    const waiting = pending.length - started.length;
    const counts = pending.length
      ? [started.length && `进行中 ${started.length}`, waiting && `待办 ${waiting}`].filter(Boolean).join(' · ')
      : items.length ? '已全部完成' : '暂无任务';
    const chips = topFolders.length ? `<div class="fds">${ICO.folder}
      ${topFolders.slice(0, 4).map((f) => `<span title="${U.esc(f.name)}">${U.esc(f.name)}</span>`).join('')}
      ${topFolders.length > 4 ? `<span>+${topFolders.length - 4}</span>` : ''}</div>` : '';
    card.innerHTML = `<div class="top"><i class="dot"></i>
        <button class="nm" data-act="open" title="${U.esc(p.name)}">${U.esc(p.name)}</button>
        ${badge ? `<button class="pj-due${overdue ? ' late' : due === U.todayStr() ? ' today' : ''}" data-task="${U.esc(pending[0].id)}"
          title="最近截止 · ${U.esc(pending[0].title)}" aria-label="${U.esc(badge)}，查看最近截止的任务「${U.esc(pending[0].title)}」">${U.esc(badge)}</button>` : ''}</div>
      ${p.description ? `<div class="ds clamp2">${U.esc(p.description)}</div>` : ''}
      <div class="pj-progress">
        ${next ? previewLine(doing(next) ? '正在做' : '待办', next, p) : ''}
        ${progress ? `<div class="pj-preview"><span>任务进展</span><span>${U.esc(progress)}</span></div>` : ''}
        ${finished ? previewLine('已完成', finished, p) : ''}
        ${!items.length ? `<p>${p.archived ? '没有任务记录。' : '进入项目整理任务、随手记和资料。'}</p>` : ''}
      </div>
      ${chips}
      <div class="ops">
        <span class="pj-counts">${counts}</span>
        <button class="btn sm" data-act="manage" aria-expanded="false">管理</button>
        <button class="btn sm" data-act="enter">进入项目</button>
      </div>
      <div class="pj-manage" hidden>
        ${p.archived ? '' : '<button class="btn sm" data-act="edit">编辑</button>'}
        <button class="btn sm" data-act="archive">${p.archived ? '取消归档' : '归档'}</button>
        <button class="btn sm danger" data-act="delete">删除</button>
      </div>`;
    const open = () => App.openProject(p.id);
    card.onclick = (e) => {
      if (!e.target.closest('button, .ops, .pj-manage')) open();
    };
    card.querySelector('[data-act="open"]').onclick = open;
    card.querySelector('[data-act="enter"]').onclick = open;
    card.querySelectorAll('[data-task]').forEach((btn) => {
      btn.onclick = () => window.TaskPanel.open(items.find((t) => t.id === btn.dataset.task));
    });
    const manage = card.querySelector('[data-act="manage"]');
    manage.onclick = () => {
      const panel = card.querySelector('.pj-manage');
      panel.hidden = !panel.hidden;
      manage.setAttribute('aria-expanded', String(!panel.hidden));
    };
    editActions(card, p);
    return card;
  }

  async function renderGrid(projects, isCurrent) {
    const [todos, materials] = await Promise.all([
      api.listTodosRange('0001-01-01', '9999-12-31', null, true),
      api.getProjectMaterials().catch(() => null),
    ]);
    if (!matchesProject(isCurrent, null)) return false;
    const roots = new Map(projects.map((p) => [p.id, []]));
    materials?.folders.forEach((folder) => roots.get(folder.project_id)?.push(folder));
    const tasksByProject = new Map(projects.map((p) => [p.id, []]));
    todos.forEach((t) => tasksByProject.get(t.project_id)?.push(t));
    const active = projects.filter((p) => !p.archived);
    const activeTasks = active.flatMap((p) => tasksByProject.get(p.id));
    const overdue = activeTasks.filter((t) => !t.done && t.due_date && t.due_date < U.todayStr()).length;
    const line = U.$('proj-grid-wrap').querySelector('.phead .sub');
    line.textContent = [
      `${active.length} 个项目`, `${activeTasks.filter(doing).length} 项任务进行中`,
      overdue && `${overdue} 项已逾期`,
    ].filter(Boolean).join('　·　');
    const grid = U.$('proj-grid');
    const archive = U.$('proj-arch-grid');
    grid.innerHTML = '';
    archive.innerHTML = '';
    projects.forEach((p) => (p.archived ? archive : grid).appendChild(
      projCard(p, roots.get(p.id), tasksByProject.get(p.id))));
    U.$('proj-arch-head').style.display = archive.childElementCount ? '' : 'none';
    if (!grid.childElementCount) grid.innerHTML = '<div class="empty">创建一个项目，把任务、随手记和资料放在一起。</div>';
    // 资料暂时不可用时先显示任务，保留待刷新的版本。
    return materials !== null;
  }

  function linkRow(l, archived) {
    const row = document.createElement('div');
    row.className = 'link-row';
    row.innerHTML = `${ICO.link}
      <div class="main"><button class="t">${U.esc(l.title)}</button>
        <span class="u">${U.esc(l.url)}</span>
        ${l.note ? `<span class="note">${U.esc(l.note)}</span>` : ''}</div>
      ${archived ? '' : `<div class="ops"><button class="btn sm" data-act="edit">编辑</button>
        <button class="btn sm" data-act="del">删除</button></div>`}`;
    if (l.text_only) {
      const label=document.createElement('span');
      label.textContent=l.title+' · 路径仅供查看';
      row.querySelector('.t').replaceWith(label);
      const url=row.querySelector('.u');
      url.style.userSelect='text';
      const copy=document.createElement('button');
      copy.className='btn sm';
      copy.textContent='复制路径';
      action(copy,async()=>{await navigator.clipboard.writeText(l.url); U.toast('路径已复制');});
      url.after(copy);
      if (!archived) {
        const pick=document.createElement('button');
        pick.className='btn sm';
        pick.textContent='重新选择本机文件';
        const delegate=document.createElement('button');
        delegate.className='btn sm';
        delegate.textContent='委托 AI 重选';
        const choose=async (handoff)=>{
          const choice=await api.reselectLinkFile(l);
          if(!choice)return;
          const ok=pick.isConnected && await Dialog.confirm({
            title:handoff?'允许 AI 更换这一条资料的文件？':'将链接改为这个本机文件？',
            message:[l.title,l.url,'改为',choice.url,
              handoff?'许可仅对这两个地址生效，10 分钟内可用一次。':'',
              '更换后可在本机打开。启用同步时，新地址会同步到其他设备，文件内容不会上传。'
            ].filter(Boolean).join('\n'),
            okText:handoff?'生成单次许可':'确认使用此文件'
          });
          const result=await api.reselectLinkFile(l,choice.ticket,!!ok && pick.isConnected,handoff);
          if(!result)return;
          if(!handoff)return refresh();
          U.toast('AI 可在 10 分钟内按此次选择更换文件一次',{
            actions:[{label:'撤销许可', onClick:async()=>{
              await api.reselectLinkFile(l,null,false,false,result.grant_id);
              U.toast('许可已撤销');
            }}]
          });
        };
        action(pick,()=>choose(false));
        action(delegate,()=>choose(true));
        copy.after(pick,delegate);
      }
    } else action(row.querySelector('.t'), () => api.openLink(l.id,l.url));
    if (archived) return row;
    action(row.querySelector('[data-act="edit"]'), async () => {
      const v = await Dialog.form({
        title: '编辑链接', okText: '保存',
        fields: [
          { key: 'title', label: '标题', value: l.title, required: true },
          { key: 'url', label: '链接地址', value: l.url, required: true, placeholder: 'https://…' },
          { key: 'note', label: '备注', value: l.note },
        ],
        onSubmit: (_values, changes) => api.updateLink(l, changes),
      });
      if (!v) return;
      await refresh();
    });
    action(row.querySelector('[data-act="del"]'), async () => {
      await api.deleteLink(l.id);
      U.toast('已删除链接', { actions: [{ label: '撤销', onClick: async () => { await api.restoreLink(l.id); await refresh(); } }] });
      await refresh();
    });
    return row;
  }

  function folderNode(f, links, depth, p, hasChildren) {
    const collapsed = collapsedFolders.has(f.id);
    const node = document.createElement('div');
    node.className = 'folder-c';
    node.style.setProperty('--d', depth - 1);
    node.innerHTML = `<div class="folder-h">
        <button class="pj-folder-name" data-act="toggle" aria-expanded="${!collapsed}">
          <span class="tg" aria-hidden="true">${collapsed ? '▸' : '▾'}</span>
          <span class="nm" title="${U.esc(f.name)}">${U.esc(f.name)}</span>
          <span class="cnt" title="当前文件夹的链接数">${links.length}</span>
        </button>
        ${p.archived ? '' : `<span class="ops"><button class="btn sm" data-act="add-link">+ 链接</button>
          <button class="btn sm" data-act="more" aria-expanded="false">更多</button></span>`}
      </div>
      ${p.archived ? '' : `<div class="pj-manage" hidden>
        ${depth < 3 ? '<button class="btn sm" data-act="add-sub">+ 子文件夹</button>' : ''}
        <button class="btn sm" data-act="rename">改名</button>
        <button class="btn sm danger" data-act="del">删除</button></div>`}
      <div class="folder-b"></div>`;
    const body = node.querySelector('.folder-b');
    body.hidden = collapsed;
    if (!links.length && !hasChildren) body.innerHTML = '<div class="empty">还没有链接</div>';
    links.forEach((l) => body.appendChild(linkRow(l, p.archived)));
    const toggle = node.querySelector('[data-act="toggle"]');
    toggle.onclick = () => {
      body.hidden = !body.hidden;
      if (body.hidden) collapsedFolders.add(f.id);
      else collapsedFolders.delete(f.id);
      toggle.setAttribute('aria-expanded', String(!body.hidden));
      toggle.querySelector('.tg').textContent = body.hidden ? '▸' : '▾';
    };
    if (p.archived) return node;
    const more = node.querySelector('[data-act="more"]');
    more.onclick = () => {
      const panel = node.querySelector('.pj-manage');
      panel.hidden = !panel.hidden;
      more.setAttribute('aria-expanded', String(!panel.hidden));
    };
    action(node.querySelector('[data-act="add-link"]'), async () => {
      const v = await Dialog.form({
        title: `添加链接到「${f.name}」`, okText: '添加',
        fields: [
          { key: 'title', label: '标题', required: true, placeholder: '例如，商店页' },
          { key: 'url', label: '链接地址', required: true, placeholder: 'https://… 或 file:///C:/…' },
          { key: 'note', label: '备注' },
        ],
        onSubmit: values => api.createLink(f.id, values.title, values.url, values.note || null),
      });
      if (!v) return;
      collapsedFolders.delete(f.id);
      await refresh();
    });
    const addSub = node.querySelector('[data-act="add-sub"]');
    if (addSub) action(addSub, async () => {
      const v = await Dialog.prompt('新建子文件夹', `在「${f.name}」内新建（第 ${depth + 1} 层，最多 3 层）`, '', { okText: '创建', required: true });
      if (!v) return;
      await api.createLinkFolder(p.id, v, f.id);
      collapsedFolders.delete(f.id);
      await refresh();
    });
    action(node.querySelector('[data-act="rename"]'), async () => {
      const v = await Dialog.prompt('文件夹改名', '名称', f.name, { okText: '保存', required: true });
      if (!v) return;
      await api.updateLinkFolder(f.id, v);
      await refresh();
    });
    action(node.querySelector('[data-act="del"]'), async () => {
      if (!await Dialog.confirm({
        title: '删除文件夹', message: `确定删除「${f.name}」？只能删除空文件夹。`, okText: '删除', danger: true,
      })) return;
      await api.deleteLinkFolder(f.id);
      await refresh();
    });
    return node;
  }

  function renderFolders(p, { folders, links }) {
    const list = U.$('folder-list');
    list.innerHTML = folders.length ? '' : '<div class="empty">还没有资料文件夹</div>';
    const byId = new Map(folders.map((f) => [f.id, []]));
    links.forEach((link) => byId.get(link.folder_id)?.push(link));
    const kids = new Map();
    folders.forEach((f) => {
      const key = byId.has(f.parent_id) ? f.parent_id : null;
      if (!kids.has(key)) kids.set(key, []);
      kids.get(key).push(f);
    });
    const renderNode = (f, depth, parent) => {
      const node = folderNode(f, byId.get(f.id), depth, p, kids.has(f.id));
      parent.appendChild(node);
      if (depth < 3) (kids.get(f.id) || []).forEach((c) => renderNode(c, depth + 1, node.querySelector('.folder-b')));
    };
    (kids.get(null) || []).forEach((f) => renderNode(f, 1, list));
  }

  function taskRow(t, archived) {
    const row = document.createElement('div');
    row.className = 'pj-task' + (t.done ? ' done' : '');
    row.dataset.todoId = t.id;
    const status = t.done ? '' : doing(t) ? '进行中' : '待办';
    const when = t.done ? t.done_at ? day(t.done_at.slice(0, 10)) + '完成' : '已完成'
      : t.start_date ? day(t.start_date) + '开工' : '未排期';
    const due = t.due_date && !t.done ? day(t.due_date) + '截止' : '';
    const dateClass = t.due_date < U.todayStr() ? 'late' : t.due_date === U.todayStr() ? 'today' : '';
    const caption = `<span class="pj-task-name">${U.esc(t.title)}</span>
      <span class="pj-task-meta">
        ${status ? `<span class="${doing(t) ? 'active' : ''}">${status}</span>` : ''}${t.board_id ? App.boardName(t.board_id) + ' · ' : ''}${U.esc(when)}
        ${due ? `<span class="${dateClass}">${U.esc(due)}</span>` : ''}
      </span>`;
    if (archived) {
      row.innerHTML = `<div>${caption}${t.note ? `<div class="pj-note-text">${U.esc(t.note)}</div>` : ''}</div>`;
      return row;
    }
    row.innerHTML = `<button class="cb${t.done ? ' on' : ''}" aria-pressed="${!!t.done}" aria-label="${t.done ? '重开' : '完成'} ${U.esc(t.title)}">${t.done ? '✓' : ''}</button>
      <button class="pj-open-task">${caption}</button>`;
    row.querySelector('.pj-open-task').onclick = () => window.TaskPanel.open(t);
    action(row.querySelector('.cb'), async () => {
      try { await api.completeTodo(t, !t.done); }
      finally { await refresh(); }
    });
    return row;
  }

  function renderTasks(p, items) {
    const todoEl = U.$('proj-todos');
    const finished = items.filter((t) => t.done).sort(byRecent);
    const pending = items.filter((t) => !t.done).sort((a, b) => Number(doing(b)) - Number(doing(a)) || byDeadline(a, b));
    U.$('proj-todo-count').textContent = `${pending.length} 项未完成 · ${finished.length} 项已完成`;
    todoEl.innerHTML = items.length ? '' : '<div class="empty">这个项目还没有任务</div>';
    const cutoff = U.D(-(DONE_WINDOW_DAYS - 1));
    const recent = finished.filter((t) => (t.done_at || '').slice(0, 10) >= cutoff);
    const older = finished.slice(recent.length);
    const expanded = expandedDone.has(p.id);
    [...pending, ...recent, ...(expanded ? older : older.slice(0, DONE_PREVIEW))]
      .forEach((t) => todoEl.appendChild(taskRow(t, p.archived)));
    if (older.length > DONE_PREVIEW) {
      const fold = document.createElement('button');
      fold.className = 'kb-fold';
      fold.textContent = expanded ? '收起更早完成的任务' : `展开更早完成的 ${older.length - DONE_PREVIEW} 项任务`;
      fold.onclick = () => {
        if (expanded) expandedDone.delete(p.id);
        else expandedDone.add(p.id);
        renderTasks(p, items);
      };
      todoEl.appendChild(fold);
    }
  }

  const readNotes = (id, limit, after = null) =>
    api.searchNotes(null, null, null, null, id, null, { limit, after });

  function renderRecords(p, notes, decisions, more, isCurrent) {
    const pending = decisions.filter((d) => d.status === 'pending');
    pendingCard.hidden = !pending.length;
    pendingCard.innerHTML = `<div class="card-h">待决定 <span class="tag">${pending.length}</span>
      ${!p.archived ? '<span class="ops"><button class="btn sm" data-act="all">查看全部</button></span>' : ''}</div>
      <div class="card-b"></div>`;
    const control = p.archived ? 'div' : 'button';
    (p.archived ? pending : pending.slice(0, 3)).forEach((d) => {
      const el = document.createElement(control);
      el.className = 'pj-decision';
      el.innerHTML = `${ICO.dec}<span>${U.esc(d.title)}</span>${!p.archived ? '<b>去决定</b>' : ''}`;
      if (!p.archived) el.onclick = () => window.Capture.decision(d);
      pendingCard.querySelector('.card-b').appendChild(el);
    });
    if (!p.archived) pendingCard.querySelector('[data-act="all"]').onclick = () => window.Capture.pending(p.id);
    const linked = U.noteDecisions(decisions);
    const wrap = U.$('proj-notes');
    wrap.innerHTML = notes.length ? '' : '<div class="empty">还没有随手记</div>';
    const expanded = expandedNotes.has(p.id);
    (expanded ? notes : notes.slice(0, NOTE_PREVIEW)).forEach((n) => {
      const row = document.createElement(control);
      const d = linked.get(n.id);
      const label = d?.ambiguous ? '待核对主关联' : d?.status === 'decided' ? '已决定' : d?.status === 'dropped' ? '已放弃' : d ? '待决定' : '';
      row.className = 'pj-note';
      row.innerHTML = `<span class="pj-note-meta">${U.esc(day(n.date))} ${U.esc(U.timeOf(n.created_at))}
        ${n.board_id ? ' · ' + App.boardName(n.board_id) : ''} ${label}</span>
        <span class="pj-note-text">${U.esc(n.content)}</span>`;
      if (!p.archived) row.onclick = () => window.Capture.note(n, d);
      wrap.appendChild(row);
    });
    if (notes.length > NOTE_PREVIEW) {
      const fold = document.createElement('button');
      fold.className = 'kb-fold';
      fold.textContent = expanded ? '收起' : `展开其余 ${notes.length - NOTE_PREVIEW} 条随手记`;
      fold.onclick = () => {
        if (expanded) expandedNotes.delete(p.id);
        else expandedNotes.add(p.id);
        renderRecords(p, notes, decisions, more, isCurrent);
      };
      wrap.appendChild(fold);
    }
    if (more && (expanded || notes.length <= NOTE_PREVIEW)) {
      const load = document.createElement('button');
      load.className = 'pj-more-notes';
      load.textContent = '加载更多';
      load.onclick = async () => {
        if (load.disabled || !matchesProject(isCurrent, p.id)) return;
        load.disabled = true;
        try {
          const rows = await readNotes(p.id, 50, notes.at(-1));
          if (!matchesProject(isCurrent, p.id) || !wrap.contains(load)) return;
          expandedNotes.add(p.id);
          renderRecords(p, notes.concat(rows.slice(0, 50)), decisions, rows.length > 50, isCurrent);
        } catch { load.disabled = false; } // API 已提示，原页和游标不动。
      };
      wrap.appendChild(load);
    }
    if (!p.archived && notes.length) {
      const all = document.createElement('button');
      all.className = 'pj-more-notes';
      all.textContent = '在灵感池查看';
      all.onclick = () => window.Capture.notes(p.id);
      wrap.appendChild(all);
    }
  }

  async function renderDetail(p, isCurrent) {
    const id = p.id;
    const limit = expandedNotes.has(id) ? 50 : NOTE_PREVIEW;
    const [todos, notes, decisions, materials] = await Promise.all([
      api.listTodosRange('0001-01-01', '9999-12-31', null, true, id),
      readNotes(id, limit),
      api.listDecisions(null, id),
      api.getProjectMaterials(id),
    ]);
    if (!matchesProject(isCurrent, id)) return false;
    const detail = U.$('proj-detail');
    const entering = detail.dataset.projectId !== id;
    detail.dataset.projectId = id;
    detail.style.display = '';
    detail.style.setProperty('--project-ink', p.color || 'var(--accent)');
    U.$('proj-title').textContent = p.name;
    U.$('proj-sub').textContent = [p.archived ? '已归档 · 仅供查看' : '', p.description].filter(Boolean).join('　');
    U.$('proj-sub').hidden = !U.$('proj-sub').textContent;
    const actions = U.$('proj-actions');
    actions.innerHTML = `${!p.archived ? `<button class="btn" data-act="board">查看看板</button>
      <button class="btn" data-act="edit">编辑</button>` : ''}
      <button class="btn" data-act="archive">${p.archived ? '取消归档' : '归档'}</button>`;
    if (!p.archived) {
      actions.querySelector('[data-act="board"]').onclick = () => App.openBoard(null, id);
    }
    editActions(actions, p);
    ['proj-todo-add-btn', 'proj-note-add-btn', 'folder-add-btn'].forEach((key) => { U.$(key).hidden = p.archived; });
    if (entering) { taskFold.set(false); noteFold.set(false); }
    window.RunList?.mount(runsCard, {project_id:id}, !p.archived);
    renderTasks(p, todos);
    renderRecords(p, notes.slice(0, limit), decisions, notes.length > limit, isCurrent);
    renderFolders(p, materials);
    return true;
  }

  function beginCreate() {
    setNewProjectVisible(true);
    U.$('proj-new-name').focus();
  }
  return { init, render, beginCreate };
});
