/* 插件宿主视图（P2 加载器 hello-world）：把当前选中插件（model.data.id）的入口
   HTML 渲染进 sandbox iframe。外壳照 design/ui/插件宿主-plugin.html 收口——
   宿主外壳卡片化（.plug-card）+ 标题条（.plug-h：名称 / 版本 / 来源目录 / 重新加载），
   iframe 内嵌统一边框（.plug-frame），安全说明常驻底部（.plug-f），空态专页（.plug-empty，
   替代原一行灰字）。卡片骨架在 index.html 静态写好（含既有挂载点 #plugin-frame /
   #plugin-empty，id 与 iframe 属性不动），本视图只补运行期段：页头插件名、标题条版本 pill
   与「重新加载」、空态专页内容；容器退回只有两个挂载点的旧形态时按同一结构建一次卡片。
   声明式入口用 sandbox="" + srcdoc，禁用脚本和同源访问。
   无 allow-same-origin → 不透明源，插件内容访问不到宿主 DOM、window.__TAURI__
   （invoke 桥）与宿主本地存储；入口内容只来自本地 plugins 目录（read_plugin_entry
   只读命令）。可选扩展另经主窗口确认，视图只允许被动标签并禁止网络资源。
   已知限制：宿主 CSP（script-src 'self'）沿承到 srcdoc 文档 → 插件内联脚本 v1
   不执行，插件内容以声明式 HTML/CSS 为限（清单 v1 也只声明 .html 入口）。 */
window.App.registerView('plugin', (model, App) => {
  // 空态图标与侧栏导航同形（app.js PLUGIN_ICON）：同一个插件在侧栏与本页是同一张脸
  const EMPTY_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">'
    + '<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/>'
    + '<rect x="3" y="14" width="7" height="7" rx="1.5"/><path d="M14 17.5h7M17.5 14v7"/></svg>';
  // 底栏常驻：sandbox 隔离边界与内容来源（安全口径在本页的唯一可见出口；index.html 静态同文案）
  const SAFETY = '插件在隔离环境中运行，不能直接访问主窗口数据；内容来自本地插件目录';
  const EMPTY_DESC = '点击打开插件目录查看实际位置；放入完整插件后点击重新加载。';
  const UNSELECTED_DESC = '从列表选择一个本地插件。添加新插件后，点击重新加载即可查看。';

  let ui = null;   // 外壳元素引用（首渲染补齐一次，之后各次 render 只填内容）
  let displayedPlugin = null;
  let reloadSeq = 0; // 插件重新加载请求代次：连点/离开插件页后旧响应不得刷新新视图

  function ensureShell() {
    if (ui) return ui;
    const host = U.$('view-plugin');
    const page = host && host.querySelector('.page');
    const frame = U.$('plugin-frame');
    const empty = U.$('plugin-empty');
    if (!page || !frame || !empty) return null;   // 容器不符：不渲染（render 主链错误块兜底）

    // 页头（.phead）：插件名是运行期值，随视图输出；已在 index.html 静态写好则复用同一处
    if (!page.querySelector('.phead')) {
      const ph = document.createElement('div');
      ph.className = 'phead';
      ph.id = 'plugin-phead';
      ph.innerHTML = '<div class="crumb">个人工作台 › 插件</div><h1 class="serif"></h1>'
        + '<div class="sub">插件在隔离环境中运行 · 不能直接访问主窗口数据</div>';
      page.insertBefore(ph, page.firstChild);
    }

    // 旧容器（只有两个挂载点）按稿建卡片，顺序同静态容器：标题条 → iframe → 空态 → 底栏
    let card = page.querySelector('.plug-card');
    if (!card) {
      card = document.createElement('div');
      card.className = 'plug-card';
      card.id = 'plugin-card';
      card.innerHTML = '<div class="plug-h"><span class="nm"></span><span class="src"></span></div>'
        + `<div class="plug-f">${SAFETY}</div>`;
      const foot = card.querySelector('.plug-f');
      frame.classList.add('plug-frame');
      empty.classList.add('plug-empty');
      card.insertBefore(frame, foot);
      card.insertBefore(empty, foot);
      page.appendChild(card);
    }

    const head = card.querySelector('.plug-h');
    // 版本 pill：静态容器只给名称与来源，pill 插在两者之间（稿面次序 .nm / .pill / .src / .ops）
    let pill = head.querySelector('.pill');
    if (!pill) {
      pill = document.createElement('span');
      pill.className = 'pill';
      pill.id = 'plugin-version';
      head.insertBefore(pill, head.querySelector('.src'));
    }
    let ops = head.querySelector('.ops');
    if (!ops) {
      ops = document.createElement('span');
      ops.className = 'ops';
      head.appendChild(ops);
    }
    let reload = ops.querySelector('button');
    if (!reload) {
      reload = document.createElement('button');
      reload.className = 'btn sm';
      reload.id = 'plugin-reload';
      reload.title = '插件文件有更新时点此重新加载';
      reload.textContent = '重新加载';
      ops.appendChild(reload);
    }
    // 重新加载 = 重读插件清单 + 顶栏「刷新」同一条主链；选中插件消失时自然回到未选择空态
    reload.onclick = async () => {
      if (reload.disabled) return;
      const seq = ++reloadSeq;
      const sameVisit = model.guard();
      // 旧页的清单即使内容未变，也会替换新页读取正文时持有的插件对象。
      const current = () => seq === reloadSeq && sameVisit() && model.active();
      reload.disabled = true;
      try {
        const ok = App.reloadPlugins ? await App.reloadPlugins(current) : true;
        if (!current()) return;
        if (ok === false) {
          U.toast('插件清单加载失败，可重试');
          return;
        }
        await App.refreshCurrentView();
      } finally {
        if (seq === reloadSeq) reload.disabled = false;
      }
    };

    // 空态专页由 render 按「无可用插件 / 未选择插件」两态分别填充（不是一句灰字）
    ui = {
      title: page.querySelector('.phead h1'),
      head,
      name: head.querySelector('.nm'),
      version: pill,
      src: head.querySelector('.src'),
      frame,
      empty,
    };
    return ui;
  }

  /** 空态两态之辨：没有任何可用插件 ≠ 有插件但没选中。
      两态都提供「打开插件目录」按钮（走 GUI 专用命令；失败由 api 层 toast）。 */
  function renderEmpty(kind) {
    const empty = U.$('plugin-empty');
    if (!empty) return;
    const none = kind === 'none';
    empty.innerHTML = '';
    const wrap = document.createElement('div');
    const ic = document.createElement('div');
    ic.className = 'ic';
    ic.innerHTML = EMPTY_ICON;
    const title = document.createElement('div');
    title.className = 'et';
    title.textContent = none ? '暂无可用插件' : '选择要打开的插件';
    const desc = document.createElement('div');
    desc.className = 'ed';
    desc.innerHTML = none ? EMPTY_DESC : UNSELECTED_DESC;
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'btn sm';
    btn.id = 'plugin-open-dir';
    btn.textContent = '打开插件目录';
    // 失败提示统一走 api.js（toast）；这里只兜住 promise，不吞掉用户可见反馈
    btn.onclick = async () => { try { await api.openPluginsDir(); } catch { /* 已 toast */ } };
    wrap.appendChild(ic);
    wrap.appendChild(title);
    wrap.appendChild(desc);
    if (!none) {
      const choices=document.createElement('div');
      choices.className='plug-choices';
      for (const p of App.catalog.plugins) {
        const b=document.createElement('button');
        b.type='button';
        b.innerHTML='<b>'+U.esc(p.title)+'</b><small>'+ (p.id==='hello-world'?'内置示例':'v'+U.esc(p.version))+'</small>'+(window.ICO?.right || '');
        b.onclick = () => App.openPlugin(p.id);
        choices.appendChild(b);
      }
      wrap.appendChild(choices);
    }
    wrap.appendChild(btn);
    empty.appendChild(wrap);
  }

  // Extension pages can contain data from the workbench. Keep the opaque sandbox,
  // use an inert template, and retain only passive HTML and local styles. No
  // external links, form actions, SVG, subframes, scripts, or resource requests.
  function passivePage(source) {
    const t = document.createElement('template');
    t.innerHTML = source;
    const tags = new Set(('main article header footer section div span strong b em i small mark p pre code '
      + 'dl dt dd ul ol li time br hr blockquote h1 h2 h3 h4 h5 h6 details summary style '
      + 'table caption thead tbody tfoot tr th td').split(' '));
    const attributes = new Set(['class', 'lang', 'dir', 'open', 'title', 'tabindex', 'role',
      'aria-label', 'aria-hidden', 'colspan', 'rowspan', 'datetime']);
    for (const element of t.content.querySelectorAll('*')) {
      if (element.namespaceURI !== 'http://www.w3.org/1999/xhtml' || !tags.has(element.localName)) {
        element.remove();
        continue;
      }
      for (const a of [...element.attributes]) {
        if (!attributes.has(a.name)) element.removeAttribute(a.name);
      }
    }
    return '<!doctype html><html><head><meta charset="utf-8">'
      + '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; style-src \'unsafe-inline\'; base-uri \'none\'; form-action \'none\'">'
      + '</head><body>' + t.innerHTML + '</body></html>';
  }

  const rights = {
    discover:'搜索可见对象和工具', describe_object:'对象来源、依赖和关联', register_object:'登记可检索的公开摘要',
    list_runs:'项目执行与进展摘要', read_run:'执行历史与依据', start_run:'新建执行', append_run:'续写自身执行',
    store_get:'本插件记录及旧版',store_list:'本插件目录',store_commit:'保存或升级本插件数据',
    call_plugin:'查询获准的其他插件',run_plugin:'向获准的其他插件提交写入',get_receipt:'查询本插件调用回执',
    get_todo: '待办详情和备注', list_todos: '待办列表和备注', list_backlog: '未排期待办',
    list_projects: '项目列表', list_decisions: '决定和背景', list_link_folders: '项目资料分组',
    list_links: '资料地址和备注', read_report: '报告', 'project-skills': '项目规则索引',
    'project-skill': '项目规则原文', create_todo: '新建待办', update_todo: '修改待办内容和安排',
    set_todo_status: '改变待办状态', complete_todo: '完成待办', create_decision: '登记待决定',
    resolve_decision: '记录决定并可生成待办', write_report_section: '追加报告',
  };
  let consentPane = null;
  function clearConsent() {
    if (consentPane) consentPane.remove();
    consentPane = null;
  }

  function showConsent(s, plugin, preview, isCurrent) {
    clearConsent();
    const panel = document.createElement('details');
    panel.className = 'plug-consent';
    consentPane = panel;
    const add = (parent, tag, text) => {
      const el = document.createElement(tag);
      el.textContent = text;
      parent.appendChild(el);
      return el;
    };
    const status = !preview ? '扩展内容无效' : preview.enabled ? '扩展已启用'
      : preview.changed ? '内容有变，已暂停' : '扩展未启用';
    panel.dataset.state = preview?.enabled ? 'on' : 'off';
    const label = add(panel, 'summary', status);
    add(label, 'span', '查看权限与说明');
    const body = add(panel, 'div', '');
    body.className = 'plug-review';
    s.head.parentNode.insertBefore(panel, s.frame);
    if (!preview) {
      add(body, 'p', '扩展未运行。请先检查插件目录和文件，再重新加载。');
    } else {
      add(body, 'p', '只有信任来源时才启用。已连接这台工作台的外部客户端将能读取下方说明并调用插件。权限适用于本机工作台的所有项目。');
      if (preview.enabled) {
        const status = add(body, 'details', '');
        add(status, 'summary', '核对外部客户端与执行记录');
        add(status, 'p', '本机已授权此版本。请在使用中的客户端核对 list_plugin_extensions、plugin_query 和 plugin_action。缺少入口时先刷新工具或重新连接。');
        const result = add(status, 'p', '');
        result.setAttribute('role', 'status');
        let sequence = 0;
        status.ontoggle = async () => {
          const request = ++sequence;
          if (!status.open || consentPane !== panel) return;
          result.textContent = '正在查找此插件登记的执行…';
          try {
            const {items} = await api.listRuns({provider:'plugin/'+plugin.id, limit:1});
            if (!current() || sequence !== request) return;
            const r = items[0];
            result.textContent = r
              ? '最近一次登记于 ' + r.updated_at + ' · ' + (r.title || r.goal) + '。可在对应任务查看执行详情。其他会话是否调用仍需分别核对。'
              : '还没有此插件登记的执行。仅查询或未登记的操作无法从这里核实。';
          } catch {
            if (current() && sequence === request) result.textContent = '暂时无法核实。重新展开可重试。';
          }
        };
      }
      add(body, 'p', '本机目录　' + plugin.dir);
      if (preview.settings) add(body, 'p', '插件能读取本机保存的设置。仅在这里提交表单时保存，设置不会随工作台同步。');
      if (preview.hint) {
        const hint = add(body, 'p', '');
        add(hint, 'b', '交给客户端的入口提示');
        add(hint, 'span', preview.hint);
      }
      const list = (name, items) => {
        const group = add(body, 'p', '');
        add(group, 'b', name);
        add(group, 'span', items.map(k => rights[k] || k).join('、') || '无');
      };
      list('可读取', preview.read);
      list('可写入', preview.write);
      if(preview.storage_version) add(body,'p','本插件可独立保存资料。存储格式 v'+preview.storage_version+'，停用后仍可导出。');
      for(const entry of preview.imports||[])add(body,'p','可向 '+entry.plugin_id+' v'+entry.version+
        (entry.write?' 提交写入 ':' 发起查询 ')+entry.action+'。需要双方均已获准。');
      for(const a of preview.actions)if(a.callers?.length)add(body,'p','允许 '+a.callers.join('、')+' 调用 '+a.name+'，'+(a.write?'可写入':'只读')+'。');
      add(body, 'p', preview.write.length
        ? '打开页面只允许读取。外部客户端发起写入时，工作台不会逐次弹窗。停用后，已写入的记录会保留。'
        : '此版本没有申请写入权限。停用后，将撤下插件操作和说明。');
      const actions = add(body, 'details', '');
      add(actions, 'summary', '操作清单和技术权限');
      for (const a of preview.actions) add(actions, 'p', (a.write ? '写入' : '查询') + ' · ' + a.name + '　' + a.description);
      add(actions, 'pre', '读取　' + preview.read.join(' / ') + '\n写入　' + preview.write.join(' / ')
        + '\n版本指纹　' + preview.fingerprint);
      const guide = add(body, 'details', '');
      add(guide, 'summary', '发给外部 Agent 的完整说明');
      add(guide, 'pre', preview.guide);
    }
    const enable = !!preview && !preview.enabled;
    const toggle = add(body, 'button', enable ? '核对并启用扩展' : '撤销本机授权');
    toggle.className = enable ? 'btn primary sm' : 'btn sm';
    toggle.type = 'button';
    const current = () => isCurrent() && model.active() && consentPane === panel
      && model.data.id === plugin.id && App.catalog.plugins.includes(plugin);
    toggle.onclick = async () => {
      if (toggle.disabled || !current()) return;
      toggle.disabled = true;
      try {
        const ok = await Dialog.confirm({
          title: (enable ? '启用' : '停用') + '「' + plugin.title + '」的扩展？',
          message: enable
            ? (preview.write.length
              ? '外部客户端可通过这个插件读取和修改本机工作台记录，写入时不会逐次询问。确认信任此版本及所列权限后再启用。'
              : '外部客户端可以读取插件说明，并按所列权限查询本机工作台。确认信任此版本后再启用。')
            : '工作台将撤下此插件的操作和说明。插件文件和已写入的资料都会保留。',
          okText: enable ? '启用此版本' : '确认停用',
        });
        if (!ok || !current()) return;
        await api.setPluginExtension(plugin.id, preview?.fingerprint || '', enable);
        if (!current()) return;
        clearFrame(s);
        await App.refreshCurrentView();
      } catch { /* api provides feedback, an outdated preview must be reloaded */ }
      finally { toggle.disabled = false; }
    };
  }

  // The extension supplies text, field values and action identifiers. Host
  // controls own the submit event. No HTML or commands cross this boundary.
  let panelRoot, navigation, selectedTab, tabOwner, editor;
  function add(parent, tag, text, cls = '') {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = String(text);
    parent.appendChild(node);
    return node;
  }
  function button(parent, label, fn, cls = 'btn sm') {
    const node = add(parent, 'button', label, cls);
    node.type = 'button';
    node.onclick = fn;
    return node;
  }
  function removePanel() {
    panelRoot?.remove();
    navigation?.remove();
    panelRoot = navigation = null;
  }
  function editSettings(p, preview, revision, spec) {
    if (editor || !spec.id) return;
    const dialog = editor = add(document.body, 'dialog', null, 'plug-editor');
    dialog.onclose = () => { dialog.remove(); editor = null; };
    const form = add(dialog, 'form');
    const title = add(form, 'header');
    add(title, 'small', p.title + '  /  本机设置');
    add(title, 'h2', spec.title || spec.label);
    if (spec.help) add(title, 'p', spec.help);
    const body = add(form, 'div', null, 'plug-fields');
    const controls = new Map();
    for (const f of spec.fields || []) {
      const label = add(body, 'label');
      add(label, 'span', f.label);
      const input = add(label, ['select', 'textarea'].includes(f.type) ? f.type : 'input');
      if (f.type === 'select') {
        for (const o of f.options || []) add(input, 'option', o.label).value = o.value;
      } else {
        input.maxLength = Math.min(16000, Number(f.max) || 1000);
        if (f.type === 'textarea') input.rows = Math.min(10, Number(f.rows) || 3);
        input.placeholder = f.placeholder || '';
      }
      input.value = f.value ?? '';
      input.required = !!f.required;
      if (f.help) add(label, 'small', f.help);
      controls.set(f.key, input);
    }
    const feedback = add(form, 'div', '', 'plug-error');
    feedback.setAttribute('role', 'alert');
    const foot = add(form, 'footer');
    const cancel = button(foot, controls.size ? '取消' : '关闭', () => dialog.close(), 'btn');
    if (controls.size) {
      const save = add(foot, 'button', spec.save || '保存设置', 'btn primary');
      save.type = 'submit';
      const current = () => model.active() && model.data.id === p.id && dialog.open;
      dialog.oncancel = e => { if (save.disabled) e.preventDefault(); };
      form.onsubmit = async e => {
        e.preventDefault();
        if (!current() || save.disabled) return;
        const values = Object.fromEntries([...controls].map(([k, input]) => [k, input.value]));
        save.disabled = cancel.disabled = true;
        try {
          await api.pluginSettings(p.id, preview.fingerprint, revision, { id: spec.id, values });
          if (!current()) return;
          dialog.close();
          U.toast('本机设置已保存');
          await App.refreshCurrentView();
        } catch (e) {
          feedback.textContent = String(e.message || e).replace(/^.*?扩展执行失败 · (Error: )?/, '');
        } finally { save.disabled = cancel.disabled = false; }
      };
    } else form.onsubmit = ev => ev.preventDefault();
    dialog.showModal();
  }

  function showPanel(s, p, preview, { panel, revision }) {
    const tabs = Array.isArray(panel.tabs) ? panel.tabs.slice(0, 8) : [];
    if (!tabs.length) throw Error('配置缺少分组');
    if (tabOwner !== p.id || ![...tabs.map(t => t.id), '@view'].includes(selectedTab)) {
      tabOwner = p.id;
      selectedTab = tabs[0].id;
    }
    navigation = document.createElement('nav');
    navigation.className = 'plug-tabs';
    navigation.setAttribute('aria-label', '插件分区');
    s.head.parentNode.insertBefore(navigation, s.frame);
    for (const tab of [...tabs, {id:'@view', label:panel.viewLabel || '详情'}]) {
      const b = button(navigation, tab.label, async () => {
        if (selectedTab === tab.id) return;
        selectedTab = tab.id;
        await App.refreshCurrentView();
      }, 'plug-tab');
      if (tab.id === selectedTab) b.setAttribute('aria-current', 'page');
    }
    if (selectedTab === '@view') return false;
    const current = tabs.find(t => t.id === selectedTab);
    const wrap = panelRoot = document.createElement('div');
    wrap.className = 'plug-options';
    s.head.parentNode.insertBefore(wrap, s.frame);
    const actions = (parent, list) => {
      if (!list?.length) return;
      const group = add(parent, 'div', null, 'plug-actions');
      for (const spec of list) button(group, spec.label, () => editSettings(p, preview, revision, spec),
        spec.primary ? 'btn primary sm' : 'btn sm');
    };
    for (const section of current.groups) {
      const block = add(wrap, 'section', null, section.featured ? 'plug-feature' : '');
      const head = add(block, 'header');
      const text = add(head, 'div');
      if (section.caption) add(text, 'small', section.caption);
      add(text, 'h2', section.title);
      if (section.info) add(text, 'p', section.info);
      actions(head, section.actions);
      for (const [i, item] of (section.items || []).entries()) {
        const row = add(block, 'div', null, 'plug-option');
        add(row, 'small', String(i + 1).padStart(2, '0'), 'plug-num');
        const area = add(row, 'div', null, 'plug-desc');
        const line = add(area, 'div');
        add(line, 'strong', item.title);
        if (item.badge) add(line, 'span', item.badge, 'pill');
        if (item.info) add(area, 'p', item.info);
        if (item.details?.length) {
          const details = add(area, 'details');
          add(details, 'summary', item.detailLabel || '查看详情');
          const list = add(details, 'ol');
          for (const s of item.details) add(list, 'li', s);
        }
        actions(row, item.actions);
      }
    }
    if (current.note) add(wrap, 'p', current.note, 'plug-tip');
    return true;
  }

  function themePage(html) {
    const computed = getComputedStyle(document.documentElement);
    const props = ['bg','surface','surface2','t1','t2','t3','accent','on-accent','success','danger','sand','warning','line','line2','r-lg','r-sm','font-sans','wash'];
    const vars = props.map(k => '--wb-' + k + ':' + computed.getPropertyValue('--' + k)).join(';');
    return html.replace('</head>', () => '<style>:root{'+vars+'}</style></head>');
  }

  function clearFrame(s) {
    const old = s.frame;
    old.style.display = 'none';
    // Discard the previous browsing context on revocation or refresh. Reusing
    // it can race about:blank against the next sandboxed srcdoc navigation.
    if (old.cloneNode && old.hasAttribute('srcdoc')) {
      const fresh = old.cloneNode(false);
      fresh.removeAttribute('srcdoc');
      old.replaceWith(fresh);
      s.frame = fresh;
    } else if (old.removeAttribute) old.removeAttribute('srcdoc');
    else old.srcdoc = '';
  }

  async function render(isCurrent = model.begin()) {
    const s = ensureShell();
    if (!s) return false;
    removePanel();
    window.PluginActions?.clear();
    const plugins = App.catalog.plugins || [];
    const p = plugins.find((x) => x.id === model.data.id);
    // 标题、来源目录和正文必须属于同一份清单。换插件时不能沿用旧 iframe。
    clearConsent();
    if (!p || p !== displayedPlugin || p.has_extension) {
      displayedPlugin = null;
      clearFrame(s);
      s.empty.style.display = 'none';
    }
    if (s.title) s.title.textContent = p ? p.title : '插件';
    if (!p) {
      // 空态/未选择仍保留标题条与「重新加载」，否则用户没有恢复路径。
      s.name.textContent = '插件';
      s.version.textContent = '';
      s.src.textContent = '';
      s.src.title = '';
      s.head.style.display = '';
      s.empty.style.display = '';
      renderEmpty(plugins.length ? 'unselected' : 'none');
      window.PluginActions?.show(s,null,null,isCurrent,App);
      return true;
    }
    s.name.textContent = p.title;
    s.version.textContent = 'v' + p.version;
    s.src.textContent = p.has_extension ? '本机插件' : p.dir;
    s.src.title = p.dir;
    let preview = null;
    if (p.has_extension) {
      try {
        preview = await api.inspectPluginExtension(p.id);
      } catch { /* A broken update leaves a way to revoke the previous grant. */ }
      if (!isCurrent() || model.data.id !== p.id || !App.catalog.plugins.includes(p)) return false;
      showConsent(s, p, preview, isCurrent);
    }
    window.PluginActions?.show(s,p,preview,isCurrent,App);
    if (preview?.enabled && preview.settings) {
      try {
        const reply = await api.pluginSettings(p.id, preview.fingerprint);
        if (!isCurrent() || p !== App.catalog.plugins.find(x => x.id === p.id)) return false;
        if (showPanel(s, p, preview, reply)) {
          s.empty.style.display = 'none';
          s.head.style.display = '';
          displayedPlugin = p;
          return true;
        }
      } catch (error) {
        if (!isCurrent()) return false;
        removePanel();
        U.toast('未能载入配置，保留原设置。' + String(error.message || error));
      }
    }
    // 静态插件读取失败时沿用通用重试入口。扩展页失败时保留上方授权控制。
    let html;
    try {
      html = await api.readPluginEntry(p.id, preview?.enabled ? preview.fingerprint : null);
    } catch (err) {
      if (!isCurrent()) return false; // 旧插件请求失败不得覆盖新页面
      if (!p.has_extension) throw err;
      // A broken extension must never hide the permissions or the revoke button.
      html = '<p>插件页面加载失败。请核对扩展文件后重新加载，或在上方撤销授权。</p>';
    }
    if (!isCurrent() || model.data.id !== p.id || !App.catalog.plugins.includes(p)) return false;
    s.empty.style.display = 'none';
    s.head.style.display = '';
    s.frame.srcdoc = p.has_extension ? themePage(passivePage(html)) : html;
    displayedPlugin = p;
    s.frame.style.display = '';
    return true;
  }

  return { init() {}, render };
});
