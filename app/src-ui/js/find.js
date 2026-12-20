/* 全局检索。空白只展示快捷操作，搜索结果按类型分组，不改动来源筛选。 */
window.Find = (() => {
  const kinds = {bookmark:'快捷操作',project:'项目',board:'任务',note:'随手记',dec:'决定',objects:'资料与工具'};
  const states = {todo:'待办',doing:'进行中',done:'已完成',pending:'待决定',decided:'已决定',dropped:'已放弃'};
  const context = r => App.projectOf(r.project_id)?.name || '无项目';
  const item = (title,sub,open,icon) => ({title,sub,open,icon});
  const examples = () => [
    item('新建任务','安排在今天',()=>TaskPanel.create({startDate:U.todayStr()}),'plus'),
    item('写随手记','Ctrl + Shift + N',()=>U.$('capture-btn').click(),'note'),
    item('查看今天','日视图',()=>App.openDay(U.todayStr()),'calendar'),
    item('处理待决定','查看全部',()=>Capture.pending(null),'dec')
  ];
  const result = (req,convert) => req.status === 'rejected' ? [] :
    (req.value.items ?? req.value).map(convert);
  async function inspect(match) {
    const {object}=match;
    const detail=await api.searchWorkspace({object},true);
    const entry=detail.item;
    if(!entry){U.toast('该来源已失效或不在当前读取范围');return;}
    const capability=entry.metadata.capability;
    const lines=[entry.summary,'来源　'+object.source+' · '+entry.version,
      '位置　'+entry.locator, '状态　'+(availability[detail.availability]||'需核实')];
    if(capability){
      lines.push('调用方式　'+capability.entry);
      if(capability.scope)lines.push('范围　'+capability.scope);
      if(capability.inputs.length)lines.push('输入　'+capability.inputs.join('、'));
      if(capability.outputs.length)lines.push('输出　'+capability.outputs.join('、'));
      if(capability.permissions.length)lines.push('声明权限　'+capability.permissions.join('、'));
      for(const dep of detail.dependencies)lines.push('依赖　'+(dep.object?.id||'受限')+' · '+(availability[dep.availability]||'需核实'));
    }
    const related=detail.related;
    if(related.items.length)lines.push('关联　'+related.items.map(v=>v.title||'已失效').join('、'));
    for(const run of related.runs)lines.push('相关执行　'+run.goal+' · '+run.summary);
    lines.push(detail.notice);
    const provider=object.source.startsWith('plugin/')&&detail.availability!=='provider_unavailable'?
      object.source.slice(7):null;
    const todo=related.items.find(r=>r.object.source==='workbench'&&r.object.kind==='todo'&&r.title);
    const target=provider?['进入插件',()=>App.openPlugin(provider)]:
      todo?['打开关联任务',()=>TaskPanel.open(todo.object.id)]:
        entry.project_id?['进入项目',()=>App.openProject(entry.project_id)]:null;
    const result=await Dialog.form({title:entry.title,message:lines.join('\n'),fields:[],
      okText:target?.[0]||'关闭',onReady:root=>{root.querySelector('.dlg-message').style.whiteSpace='pre-wrap';}});
    if(result&&target)target[1]();
  }
  const availability={available:'可用',reported_available:'来源报告可用',retired:'已撤下',missing:'失效',
    missing_or_out_of_scope:'缺失或无权查看',dependency_unavailable:'依赖尚未满足',provider_unavailable:'提供方未启用',unknown:'待核实'};
  function open() {
    if (document.querySelector('.find-overlay')) return;
    const dlg = document.createElement('dialog');
    dlg.className = 'find-overlay';
    dlg.setAttribute('aria-label','全局搜索');
    dlg.innerHTML = `<div class="find-h">${ICO.search}
      <input id="find-query" autocomplete="off" role="combobox" aria-expanded="true" aria-controls="find-items" aria-autocomplete="list"
        aria-label="在全部项目中搜索" placeholder="搜索项目、任务、决定、资料或工具" maxlength="200">
      <button class="btn sm" title="关闭搜索" aria-label="关闭搜索">Esc</button>
    </div>
    <div class="find-categories" role="group" aria-label="按类型查看"></div>
    <div id="find-items" role="listbox" aria-label="搜索结果"></div>
    <footer><span role="status"></span><span>↑ ↓ 选择　Enter 打开</span></footer>`;
    const query = dlg.querySelector('input');
    const list = dlg.querySelector('#find-items');
    const categories = dlg.querySelector('.find-categories');
    const notice = dlg.querySelector('[role=status]');
    let timer, seq=0, rows=[], active=-1, filter='', groups={}, warning='';
    const close = () => {
      ++seq;
      if(window.TeamPersonal){
        document.removeEventListener('team-personal-clear',close);
        document.removeEventListener('team-personal-change',refreshTeam);
      }
      clearTimeout(timer);
      dlg.close();
      dlg.remove();
    };
    function refreshTeam(){
      if(dlg.open&&query.value.trim())changed();
    }
    if(window.TeamPersonal){
      document.addEventListener('team-personal-clear',close);
      document.addEventListener('team-personal-change',refreshTeam);
    }
    dlg.querySelector('.find-h button').onclick = close;
    dlg.oncancel = e => { e.preventDefault(); close(); };
    dlg.addEventListener('click', e => {
      if (e.target !== dlg) return;
      const r = dlg.getBoundingClientRect();
      if (e.clientX<r.left || e.clientX>r.right || e.clientY<r.top || e.clientY>r.bottom) close();
    });
    function select(index,scroll=false) {
      if (!rows.length) return;
      list.querySelector('[aria-selected=true]')?.setAttribute('aria-selected','false');
      active = (index+rows.length)%rows.length;
      const row = list.querySelector('#find-'+active);
      row.setAttribute('aria-selected','true');
      query.setAttribute('aria-activedescendant',row.id);
      if (scroll) row.scrollIntoView({block:'nearest'});
    }
    function choose(index) {
      const action = rows[index]?.open;
      if (!action) return;
      close();
      action();
    }
    function render() {
      const keys = Object.keys(groups);
      rows=[];
      active=-1;
      list.replaceChildren();
      query.removeAttribute('aria-activedescendant');
      const total = Object.values(groups).reduce((n,arr)=>n+arr.length,0);
      const empty = !query.value.trim();
      categories.hidden = empty || !keys.length;
      categories.innerHTML = ['',...keys].map(k=>`<button type="button" data-kind="${k}" aria-pressed="${filter===k}">${kinds[k]||'全部'} ${k ? groups[k].length : total}</button>`).join('');
      for (const k of keys) {
        if (filter && k!==filter || !groups[k].length) continue;
        const group = document.createElement('div');
        group.setAttribute('role','group');
        group.setAttribute('aria-label',kinds[k]);
        group.innerHTML = '<h3>'+kinds[k]+'</h3>' + groups[k].map(it => {
          const i = rows.push(it)-1;
          return `<div id="find-${i}" data-index="${i}" role="option" aria-selected="false">
            ${ICO[it.icon||k]}<b>${U.esc(it.title)}</b><small>${U.esc(it.sub)}</small>${ICO.right}
          </div>`;
        }).join('');
        list.append(group);
      }
      if (keys.length && !rows.length) {
        list.innerHTML = '<p class="empty">'+(warning.includes('失败') ? '部分数据未能读取，请稍后重试' : '没有找到匹配项，试试更短的关键词')+'</p>';
      }
      notice.textContent = warning || (empty ? '在全部项目中搜索' : `${rows.length} 条结果`);
      list.scrollTop=0;
      select(0);
    }
    async function search(kw,id) {
      const [tasks,notes,decisions,objects] = await Promise.allSettled([
        api.listTodosPage('0001-01-01','9999-12-31',null,true,null,kw),
        api.searchNotes(kw),
        api.listDecisionsPage(null,null,kw),
        api.searchWorkspace?.({query:kw,limit:16,byte_budget:12288})??Promise.resolve({items:[]})
      ]);
      if (id!==seq || !dlg.open) return;
      warning = [tasks,notes,decisions,objects].some(r=>r.status==='rejected') ? '部分搜索失败，请重试' :
        objects.value.truncated || tasks.value.truncated || decisions.value.truncated || notes.value.length>=500 ? '结果较多，请缩小搜索范围' : '';
      const q=kw.toLowerCase();
      groups = {
        project:App.catalog.projects.filter(p=>[p.name,p.description].some(s=>s?.toLowerCase().includes(q)))
          .map(p=>item(p.name,p.archived?'已归档':'项目概览',()=>App.openProject(p.id))),
        board:[...result(tasks,t=>item(t.title,context(t)+' · '+states[t.status],()=>TaskPanel.open(t))),
          ...(window.TeamPersonal?.search(q)||[])],
        note:result(notes,n=>item(n.content,context(n)+' · '+n.date,()=>Capture.note(n))),
        dec:result(decisions,d=>item(d.title,context(d)+' · '+(states[d.status]||'已处理'),()=>Capture.decision(d))),
        objects:result(objects,v=>v).filter(v=>v.object.source!=='workbench'||!['project','todo','decision','note'].includes(v.object.kind))
          .map(v=>item(v.title,v.reason+' · '+(availability[v.availability]||'待核实'),()=>inspect(v).catch(()=>{}),'search'))
      };
      render();
    }
    function changed() {
      const id=++seq, kw=query.value.trim();
      clearTimeout(timer);
      filter='';
      groups=kw?{}:{bookmark:examples()};
      warning=kw?'正在搜索…':'';
      render();
      if (kw) timer=setTimeout(()=>search(kw,id),140);
    }
    query.oninput = e=>{ if (!e.isComposing) changed(); };
    query.addEventListener('compositionend', changed);
    query.onkeydown = e=>{
      if (U.isImeComposing(e)) return;
      if (e.key==='ArrowDown' || e.key==='ArrowUp') {
        e.preventDefault();
        select(active+(e.key==='ArrowDown'?1:-1),true);
      }
      if (e.key==='Enter' && !e.repeat) { e.preventDefault(); choose(active); }
    };
    categories.onclick = e=>{
      const b=e.target.closest('button[data-kind]');
      if (!b) return;
      filter=b.dataset.kind;
      render();
      query.focus();
    };
    list.onpointermove = e=>{
      const row=e.target.closest('[data-index]');
      if (row && +row.dataset.index!==active) select(+row.dataset.index);
    };
    list.onclick = e=>{
      const row=e.target.closest('[data-index]');
      if (row) choose(+row.dataset.index);
    };
    document.body.append(dlg);
    dlg.showModal();
    changed();
    query.focus();
  }
  return {open};
})();
