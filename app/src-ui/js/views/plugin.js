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
   只读命令），无远程加载。受控注入方案（解析白名单标签重建 DOM）对本期的
   「自包含 HTML」清单口径复杂度不成比例，且样式隔离反而更差。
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

  async function render(isCurrent = model.begin()) {
    const s = ensureShell();
    if (!s) return false;
    const plugins = App.catalog.plugins || [];
    const p = plugins.find((x) => x.id === model.data.id);
    // 标题、来源目录和正文必须属于同一份清单。换插件时不能沿用旧 iframe。
    if (!p || p !== displayedPlugin) {
      displayedPlugin = null;
      s.frame.style.display = 'none';
      if (s.frame.removeAttribute) s.frame.removeAttribute('srcdoc');
      else s.frame.srcdoc = '';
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
      return true;
    }
    s.name.textContent = p.title;
    s.version.textContent = 'v' + p.version;
    s.src.textContent = p.dir;
    s.src.title = p.dir;
    // 读取失败：api 层 toast + 重抛 → app.js runViewRender 挂视图错误块（可重试）
    let html;
    try {
      html = await api.readPluginEntry(p.id);
    } catch (err) {
      if (!isCurrent()) return false; // 旧插件请求失败不得覆盖新页面
      throw err;
    }
    if (!isCurrent() || model.data.id !== p.id || !App.catalog.plugins.includes(p)) return false;
    s.empty.style.display = 'none';
    s.head.style.display = '';
    s.frame.srcdoc = html;
    displayedPlugin = p;
    s.frame.style.display = '';
    return true;
  }

  return { init() {}, render };
});
