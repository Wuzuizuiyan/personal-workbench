/* 共享任务详情：从来源原地打开。任何写入都按真实 ID，关闭后找回来源。 */
window.TaskPanel = (() => {
  const esc = U.esc;
  const states = {todo:'待办',doing:'进行中',done:'已完成'};
  const fields = {title:'任务标题',project_id:'所属项目',board_id:'板块',start_date:'开工日',due_date:'截止日',note:'任务进展'};
  const day = d => d ? esc(d + '  周' + U.WEEK_CN[U.parseDate(d).getDay()]) : '';
  const ico = k => `<span class="ico" aria-hidden="true">${ICO[k]}</span>`;
  const btn = (act,title,cls='btn',attr='') =>
    `<button type="button" class="${cls}" data-tp="${esc(act)}" ${attr}>${title}</button>`;
  const status = t => `<span class="tp-state ${esc(t.status)}">${states[t.status]}</span>`;
  const taskKey = t => esc(t.id.slice(0,8));
  const project = t => `<i class="tp-dot" style="background-color:${esc(App.projectColor(t.project_id))}"></i>${App.projectName(t.project_id)}`;
  let frame = null;
  let epoch = 0;
  const isOpen = () => !!frame;
  const top = () => !document.querySelector('dialog[open],.dlg-overlay,.find-overlay');
  const changed = (t,u) => ['status','title','note','board_id','project_id','milestone_id','assigned_agent_id','start_date','due_date','done_at','updated_at']
    .some(k => (t[k]??null)!==(u[k]??null));

  function mount() {
    if (frame) return frame;
    const layer = document.createElement('div');
    layer.className='task-shade';
    layer.innerHTML = '<section class="task-panel" role="dialog" aria-modal="true" aria-labelledby="task-panel-heading" tabindex="-1"></section>';
    const pane = layer.firstElementChild;
    const origin = document.activeElement;
    const scroll = document.querySelector('body > .main > .content');
    const main = document.querySelector('body > .main');
    const rail = document.querySelector('body > .sidebar');
    const sourceId=origin?.closest('[data-record-id]')?.dataset.recordId;
    const originGroup=origin?.closest('[data-origin]')?.dataset.origin;
    const f = {layer,pane,origin,scroll,sourceId,originGroup,y:scroll?.scrollTop || 0,view:App.view,
      history:null,todo:null,dirty:false,saving:false,confirm:null,notice:'',undo:null,main,rail};
    layer.addEventListener('click', e => {
      if (frame !== f || !top()) return;
      if (e.target === layer) return close();
      const control = e.target.closest('[data-tp]');
      if (control && !control.disabled && !f.saving) handle(f,control.dataset.tp);
    });
    layer.addEventListener('input', e => {
      if (!e.target.closest('.tp-editor')) return;
      f.dirty = true;
      const error = pane.querySelector('.tp-validation');
      if (error) error.textContent='';
    });
    document.body.appendChild(layer);
    if (main) main.inert=true;
    if (rail) rail.inert=true;
    document.addEventListener('keydown',key);
    frame = f;
    pane.focus({preventScroll:true});
    return f;
  }

  function key(e) {
    const f = frame;
    if (!f || !top() || e.defaultPrevented || U.isImeComposing(e)) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      if (f.saving) return;
      if (f.confirm) hideConfirmation(f);
      else if (f.mode === 'edit' || f.mode === 'create') cancelEdit(f);
      else if (f.history && f.mode !== 'list') showList(f);
      else close();
    } else if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && f.pane.querySelector('.tp-editor')) {
      e.preventDefault();
      if (!e.repeat && !f.saving && !f.confirm) save(f);
    } else if (e.key === 'Tab') {
      const choices = [...f.pane.querySelectorAll('button,input,textarea,select,summary')]
        .filter(el=>!el.disabled && !el.closest('[inert]') && el.getClientRects().length);
      if (!choices.length) { e.preventDefault(); return; }
      const edge = e.shiftKey ? choices[0] : choices.at(-1);
      if (document.activeElement === edge || !choices.includes(document.activeElement)) {
        e.preventDefault(); (e.shiftKey ? choices.at(-1) : choices[0]).focus();
      }
    }
  }
  function close() {
    const f=frame;
    if (!f) return true;
    if (f.saving) return false;
    if (f.dirty) {
      confirmAction(f,'要放弃未保存的修改吗？','放弃修改',()=>{f.dirty=false;close()});
      return false;
    }
    ++epoch;
    document.removeEventListener('keydown',key);
    f.layer.remove(); frame=null;
    if (f.main) f.main.inert=false;
    if (f.rail) f.rail.inert=false;
    if (f.view===App.view && f.scroll) f.scroll.scrollTop=f.y;
    const origin=f.origin;
    const related = origin?.dataset?.fn;
    const refocus = origin?.isConnected && origin!==document.body ? origin :
      (related && [...document.querySelectorAll('[data-fn]')].find(el=>el.dataset.fn===related &&
        el.closest('[data-origin]')?.dataset.origin===f.originGroup)) ||
      (f.sourceId && [...document.querySelectorAll('[data-record-id]')].find(el=>el.dataset.recordId===f.sourceId)
        ?.querySelector('.pool-task'));
    if (refocus?.focus) refocus.focus({preventScroll:true});
    else if (f.view===App.view) document.querySelector('.nav.on')?.focus({preventScroll:true});
    return true;
  }
  function shell(f,heading,content,footer='',side='') {
    f.confirm=null;
    f.pane.innerHTML=`<div class="tp-top">
      ${f.history && f.mode!=='list' && f.mode!=='edit' ? btn('return',ico('back'),'tp-icon','aria-label="返回任务列表"') : ''}
      <h2 id="task-panel-heading">${esc(heading)}</h2>${side}
      ${btn('close',ico('close'),'tp-icon','aria-label="关闭任务面板" title="关闭 Esc"')}
      </div><div class="tp-confirm" hidden></div>
      <div class="tp-body">${content}</div>
      ${footer ? `<div class="tp-foot">${footer}</div>` : ''}`;
    if (top()) f.pane.focus({preventScroll:true});
  }
  function hideConfirmation(f) {
    f.confirm=null;
    f.pane.querySelector('.tp-confirm').hidden=true;
    f.pane.querySelector('.tp-top').inert=false;
    f.pane.querySelector('.tp-body').inert=false;
    const foot=f.pane.querySelector('.tp-foot');
    if (foot) foot.inert=false;
    (f.previousFocus?.isConnected ? f.previousFocus : f.pane).focus({preventScroll:true});
    f.previousFocus=null;
  }
  function confirmAction(f,message,yes,fn) {
    const block=f.pane.querySelector('.tp-confirm');
    if (!block) return;
    f.confirm=fn;
    f.previousFocus=document.activeElement;
    block.innerHTML=`<span>${esc(message)}</span><div>${btn('cancel-confirm','取消','btn sm')}${btn('confirm',esc(yes),'btn sm danger')}</div>`;
    block.hidden=false;
    f.pane.querySelector('.tp-top').inert=true;
    f.pane.querySelector('.tp-body').inert=true;
    const foot=f.pane.querySelector('.tp-foot');
    if (foot) foot.inert=true;
    block.querySelector('button').focus();
  }
  // 列表快照也要跟进单条读取与外部刷新。保留原顺序，撤销状态后可回到原位。
  function syncItem(f,todo) {
    const h=f.history;
    if (!h) return;
    const index=h.items.findIndex(item=>item.id===todo.id);
    if (index!==-1) h.items[index]=todo;
    h.unavailable.delete(todo.id);
  }
  function showList(f,reload=true) {
    ++epoch;
    const h=f.history;
    const {title,selected,include}=h;
    const items=h.items.filter(t=>!h.unavailable.has(t.id) && (!include || include(t)));
    f.mode='list'; f.todo=null; f.review=null; f.checked=null;
    const hint=h.unavailable.size ? '<p class="tp-hint">部分任务已移除或暂时无法读取。</p>' : '';
    shell(f,title,hint+(items.map(t=>btn('item:'+t.id,`<span>
      <b>${esc(t.title)}</b>
      <small>${project(t)} · ${App.boardName(t.board_id)} · #${taskKey(t)}</small>
      <small>${t.done && t.done_at ? esc(t.done_at.slice(0,16))+' 完成' : t.due_date ? day(t.due_date)+' 截止' : t.start_date ? day(t.start_date)+' 开工' : '未排期'}</small>
      </span>${status(t)}${ico('right')}`,'tp-item')).join('') || '<p>该列表没有其他任务。</p>'));
    if (top()) {
      const buttons=[...f.pane.querySelectorAll('.tp-item')];
      const target=buttons.find(b=>b.dataset.tp==='item:'+selected) ||
        buttons[Math.min(h.position,buttons.length-1)] || f.pane.querySelector('[data-tp=close]');
      target.focus();
    }
    if (reload && h.read) reloadList(f);
  }
  async function reloadList(f) {
    const h=f.history;
    const serial=++epoch;
    try {
      const items=await h.read();
      if (frame!==f || serial!==epoch || f.mode!=='list') return;
      const active=document.activeElement?.dataset.tp;
      if (active?.startsWith('item:')) {
        h.selected=active.slice(5);
        h.position=[...f.pane.querySelectorAll('.tp-item')].indexOf(document.activeElement);
      }
      h.items=[...items];
      h.unavailable.clear();
      showList(f,false);
      if (active==='close') f.pane.querySelector('[data-tp=close]').focus();
    } catch { /* 保留最近成功读取的列表，接口已提示。 */ }
  }
  function list(title,items,include=null,read=null) {
    if (frame && !close()) return;
    const f=mount();
    f.history={title,items:[...items],include,read,position:0,unavailable:new Set()};
    showList(f,false);
  }
  async function load(f,id,edit=false) {
    const serial=++epoch;
    f.mode='loading'; f.checked=null; f.notice=''; f.undo=null; f.todo=null; f.loadingId=id;
    shell(f,'任务详情','<p class="tp-hint" role="status">正在读取任务…</p>');
    try {
      const todo=await api.getTodo(id);
      if (frame!==f || serial!==epoch) return;
      f.todo=todo;
      syncItem(f,todo);
      if (!App.isProjectHidden(todo.project_id)) App.rememberTaskProject(todo.project_id);
      if (edit && !App.isProjectHidden(todo.project_id)) editor(f,todo);
      else display(f);
    } catch {
      if (frame!==f || serial!==epoch) return;
      f.mode='error';
      f.history?.unavailable.add(id);
      shell(f,'任务详情','<p>无法读取任务。它可能已被删除，请刷新后重试。</p>',btn('reload','重试'));
    }
  }
  function open(todo,opts={}) {
    const id=typeof todo==='string'?todo:todo?.id;
    if (!id || (frame && !close())) return;
    return load(mount(),id,opts.edit);
  }
  async function completions(type,key,label,group=null) {
    const source = App.readPage(type === 'day' ? 'day' : 'report');
    const current = source.current();
    const valid = () => source.active() && current() && (type === 'day'
      ? source.data.date === key : source.data.key === key && source.data.type === type);
    if (frame || !valid()) return;
    try {
      const all=await api.listReportCompletions(type,key);
      if (frame || !valid() || document.querySelector('dialog[open],.dlg-overlay')) return;
      const matches=t=>t.done && t.done_at && U.periodKeyOf(type,t.done_at.slice(0,10))===key &&
        (!group || (t[group.key]||'')===group.id);
      const items=all.filter(matches);
      if (!items.length) {
        U.toast('这段时间没有相应的完成记录');
        App.refreshCurrentView();
      } else if (items.length===1) open(items[0]);
      else list(label,items,matches,()=>api.listReportCompletions(type,key));
    } catch { /* 保留报告，读取错误由 api 提示 */ }
  }
  async function refreshMilestone(f, t) {
    if (!t.milestone_id) return;
    const label = f.pane.querySelector('.tp-milestone');
    if (!label) return;
    const token = f.milestoneRequest = {};
    try {
      const items = await api.listMilestones();
      if (f.milestoneRequest !== token || frame !== f || f.todo !== t) return;
      const match = items.find(m => m.id === t.milestone_id);
      label.textContent = match ? match.title : '已删除，保留历史关联';
    } catch {
      if (f.milestoneRequest === token) label.textContent = '暂时无法读取';
    }
  }

  function display(f,keepPosition=false) {
    const t=f.todo, archive=App.isProjectHidden(t.project_id);
    f.archived=archive;
    const oldY=keepPosition ? f.pane.querySelector('.tp-body')?.scrollTop : 0;
    const focused=keepPosition && top() ? document.activeElement?.dataset.tp : null;
    f.mode='read';f.dirty=false;f.checked=null;f.review=null;
    const led=btn('project',project(t),'tp-link');
    const can='btn primary';
    const due=t.due_date && !t.done ? U.ageOf(t.due_date) : null;
    const urgency=due===null?'':due<0?`还有 ${-due} 天`:due===0?'今天截止':`已逾期 ${due} 天`;
    const dateAction=(v,k)=>v?btn('date:'+v,day(v),'tp-link'):k;
    const stateButtons = t.done ? btn('state:todo','重新打开','btn') :
      (t.status==='todo'?btn('state:doing',ico('play')+'开始处理',can):btn('state:todo','退回待办'))+
      btn('state:done',ico('check')+'标为完成',t.status==='doing'?can:'btn');
    const message = f.notice ? `<div class="tp-feedback" role="status"><span>${esc(f.notice)}</span>${f.undo ? btn('undo','撤销','tp-link') : ''}</div>` : '';
    const content=`${message}<div class="tp-kicker">${status(t)}<span title="${esc(t.id)}">#${taskKey(t)}</span></div>
      <h3 class="tp-title">${esc(t.title)}</h3>
      <div class="tp-meta">
        <div><span>所属项目</span>${t.project_id ? led : '未分项目'}</div>
        <div><span>板块</span>${t.board_id ? btn('board',App.boardName(t.board_id),'tp-link') : '未分板块'}</div>
        ${t.milestone_id ? '<div><span>里程碑</span><strong class="tp-milestone">读取中</strong></div>' : ''}
        <div><span>开工日</span>${dateAction(t.start_date,'未排期')}</div>
        <div><span>截止日</span>${dateAction(t.due_date,'未设置')}
          ${urgency?`<small class="${due>=0?'warn':''}">${urgency}</small>`:''}</div>
        ${t.done_at ? `<div><span>完成时间</span>${esc(t.done_at)}</div>` : ''}
      </div>
      <section class="run-list" hidden></section>
      <section class="tp-reasons" hidden></section>
      <section class="tp-note"><h4>任务进展${archive?'':btn('progress',ico('note')+'记录进展','tp-link')}</h4>
        <p class="${!t.note?'tp-hint':''}">${esc(t.note || '还没有记录')}</p>
      </section>
      <div class="tp-stamp">更新于 ${esc(t.updated_at)}</div>
      ${!archive ? btn('capture',ico('plus')+(t.project_id?'记到项目随手记':'写随手记'),'tp-link') : '<p class="tp-hint">项目已归档，只读查看。</p>'}`;
    shell(f,'任务详情',content,archive ? '' : btn('remove','删除','tp-link tp-remove')+stateButtons,
      archive ? '' : btn('edit',ico('note')+'编辑','btn sm'));
    void refreshMilestone(f,t);
    window.DecisionActions?.reasons(f.pane.querySelector('.tp-reasons'),t);
    window.RunList?.mount(f.pane.querySelector('.run-list'),{todo_id:t.id,project_id:t.project_id});
    if (oldY) f.pane.querySelector('.tp-body').scrollTop=oldY;
    if (focused) [...f.pane.querySelectorAll('[data-tp]')].find(el=>el.dataset.tp===focused)?.focus({preventScroll:true});
  }

  const option = (val,name,current) => `<option value="${esc(val)}"${current===val?' selected':''}>${esc(name)}</option>`;
  function selectOptions(items,value,label) {
    // 项目或板块资料尚未同步时也保留当前 ID，不能让无关编辑清空原来的归属。
    const missing=value && !items.some(p=>p.id===value) ? option(value,'尚未同步 · '+value,value) : '';
    return option('',label,value)+missing+items.filter(p=>!p.archived||p.id===value)
      .map(p=>option(p.id,p.name,value)).join('');
  }
  function editor(f,t,progress=false) {
    const editing = !!t.id;
    f.mode=editing?'edit':'create'; f.dirty=false; f.review=null;
    const content=`<section class="tp-review" hidden></section><form class="tp-editor">
      <label>任务标题<input class="input" name="title" required autocomplete="off" placeholder="这次要完成什么？" value="${esc(t.title)}"></label>
      <div class="tp-pair">
        <label>所属项目<select class="select" name="project_id">${selectOptions(App.catalog.projects,t.project_id,'未分项目')}</select></label>
        <label>板块<select class="select" name="board_id">${selectOptions(App.catalog.boards,t.board_id,'未分板块')}</select></label>
      </div>
      <div class="tp-pair">
        <label>开工日<input type="date" class="input" name="start_date" value="${esc(t.start_date)}"></label>
        <label>截止日<input type="date" class="input" name="due_date" value="${esc(t.due_date)}"></label>
      </div>
      <div class="tp-schedule">${btn('when:0','今天开工','btn sm')}${btn('when:1','明天开工','btn sm')}${btn('when:none','暂不排期','btn sm')}</div>
      <label>任务进展<textarea rows="6" class="textarea" name="note" placeholder="上次做到哪里？接下来做什么？">${esc(t.note)}</textarea></label>
      <div class="tp-hint">留空开工日会放入未排期列表。截止日可以单独设置。</div>
      </form>`;
    shell(f,editing?'编辑任务':'新建任务',content,footer(editing));
    const form=f.pane.querySelector('form');
    form.elements.note.value=t.note||'';
    f.pane.querySelector('.tp-foot').insertAdjacentHTML('beforebegin','<p role="alert" tabindex="-1" class="tp-validation"></p>');
    form.onsubmit = e => {e.preventDefault(); if (!f.saving && !f.confirm) save(f)};
    const focus = form.elements[progress?'note':'title'];
    focus.focus();
    if (progress) focus.setSelectionRange(focus.value.length,focus.value.length);
    else if (editing) focus.select();
  }
  function create({projectId=null,boardId=null,startDate=U.todayStr()}={}) {
    if (frame && !close()) return;
    editor(mount(),{title:'',note:'',start_date:startDate,project_id:projectId,board_id:boardId});
  }
  function cancelEdit(f) {
    const discard=()=>{
      f.dirty=false;
      if (f.checked) {f.todo=f.checked;f.undo=null;f.notice='已同步其他窗口的修改';}
      if (f.todo) {display(f);refresh();} else close();
    };
    if (f.dirty) confirmAction(f,'放弃本次修改？','放弃修改',discard);
    else discard();
  }
  function lock(f,on) {
    f.saving=on;
    f.pane.setAttribute('aria-busy',String(on));
    if (on) {
      f.locked = [...f.pane.querySelectorAll('button,input,select,textarea')].filter(el=>!el.disabled);
      f.locked.forEach(el=>{el.disabled=true});
    } else {
      (f.locked||[]).forEach(el=>{el.disabled=false});
      f.locked=null;
    }
  }
  function update(f,t,notice,undo=null) {
    f.todo=t;f.notice=notice;f.undo=undo;
    syncItem(f,t);
    App.rememberTaskProject(t.project_id);
    display(f);
    App.refreshCurrentView();
  }
  // 内部值按表单等价形式比较，避免只编辑进展时连带改写多行标题或 CRLF。
  function comparable(key,value) {
    const text=value??'';
    if (key==='title') return text.replace(/[\r\n]/g,'').trim();
    if (key==='note') return text.replace(/\r\n?/g,'\n');
    return text;
  }
  function fieldText(key,value) {
    if (key==='project_id') return value ? App.projectOf(value)?.name || value : '未分项目';
    if (key==='board_id') return value ? App.boardOf(value)?.name || value : '未分板块';
    return value || (key==='start_date' ? '未排期' : key==='due_date' ? '未设置' : '（空）');
  }
  function footer(editing) {
    return '<span class="tp-hint">Ctrl + Enter 保存</span>'+btn('cancel','取消')+
      btn('save',editing?'保存修改':'创建任务','btn primary');
  }
  function review(f,current,values,keys,picks) {
    const again=!!f.review;
    f.review={current,values,keys,picks};
    f.dirty=true;
    const pane=f.pane, form=pane.querySelector('.tp-editor'), block=pane.querySelector('.tp-review');
    form.hidden=true;
    block.hidden=false;
    const choice=(k,side,label,text)=>`<label>
      <span><input type="radio" name="${k}" value="${side}" ${picks[k]===side?'checked':''}>${label}</span>
      <span class="tp-value">${esc(fieldText(k,text))}</span></label>`;
    block.innerHTML=`<div class="tp-review-intro">
      <p role="alert">此任务已在其他窗口修改</p>
      <p>${again?'部分内容又有变化，请重新核对未选项。':'逐项选择要保存的内容。'}其他修改会保留。</p>
      </div>
      ${keys.map(k=>`<fieldset data-field="${k}"><legend>${fields[k]}</legend><div>
        ${choice(k,'mine','保留草稿',values[k])}
        ${choice(k,'latest','采用最新',current[k])}
      </div></fieldset>`).join('')}`;
    const foot=pane.querySelector('.tp-foot');
    foot.innerHTML='<span class="tp-hint" role="status"></span>'+btn('edit-again','返回编辑')+
      btn('save','确认并保存','btn primary');
    const sync=()=>{
      const count=keys.filter(k=>picks[k]).length;
      foot.querySelector('.tp-hint').textContent=`已选 ${count} / ${keys.length} 项`;
      foot.querySelector('[data-tp=save]').disabled=count!==keys.length;
    };
    block.onchange=e=>{picks[e.target.name]=e.target.value;sync()};
    sync();
    pane.querySelector('.tp-body').scrollTop=0;
    const missing=keys.find(k=>!picks[k]);
    block.querySelector('input[name="'+missing+'"]').focus({preventScroll:!again});
  }
  function editAgain(f) {
    const pane=f.pane, block=pane.querySelector('.tp-review');
    const key=f.review.keys[0];
    f.review=null;
    block.hidden=true;
    block.onchange=null;
    block.replaceChildren();
    const form=pane.querySelector('.tp-editor');
    form.hidden=false;
    pane.querySelector('.tp-foot').innerHTML=footer(true);
    pane.querySelector('.tp-validation').textContent='';
    form.elements[key].focus();
  }
  function reconcile(f,current,values) {
    const previous=f.review;
    const patch={},keys=[],picks={};
    for (const key of Object.keys(fields)) {
      const draft=values[key], latest=current[key]??'', original=f.todo[key]??'';
      if (draft===comparable(key,original) || draft===comparable(key,latest)) continue;
      const reviewed=previous?.keys.includes(key);
      if (latest!==original || reviewed) {
        keys.push(key);
        // 选择只绑定到用户实际看过的两份内容。即使外部改回原值，也须重新核对。
        if (reviewed && latest===(previous.current[key]??'') && draft===previous.values[key]) {
          picks[key]=previous.picks[key];
        }
        if (picks[key]!=='mine') continue;
      }
      patch[key]=draft;
    }
    if (keys.some(k=>!picks[k])) {
      review(f,current,values,keys,picks);
      return null;
    }
    return patch;
  }
  async function save(f) {
    if (f.saving || f.confirm) return;
    const form=f.pane.querySelector('.tp-editor');
    if (!form) return;
    if (f.review) {
      const missing=f.review.keys.find(k=>!f.review.picks[k]);
      if (missing) { f.pane.querySelector('.tp-review input[name="'+missing+'"]').focus();return; }
    }
    const values=Object.fromEntries(new FormData(form));
    values.title=values.title.trim();
    const fail=(msg,field)=>{
      const error=f.pane.querySelector('.tp-validation');
      error.textContent=msg;
      if (field) f.pane.querySelector('.tp-editor').elements[field].focus();
      else error.focus();
    };
    f.pane.querySelector('.tp-validation').textContent='';
    if (!values.title) { fail('请先填写任务标题。','title');return; }
    if (!f.review && !form.reportValidity()) return;
    const archived='项目已归档，暂时无法写入。你的输入仍保留在这里。';
    if (App.isProjectHidden(f.todo ? f.todo.project_id : values.project_id)) {fail(archived);return;}
    lock(f,true);
    try {
      if (f.todo) {
        const current=await api.getTodo(f.todo.id);
        f.checked=current;
        syncItem(f,current);
        if (App.isProjectHidden(current.project_id)) {fail(archived);return;}
        const patch=reconcile(f,current,values);
        if (!patch) return;
        const merged={...current,...patch};
        // 多字段组合可能与最新排期或里程碑不兼容，把核对结果交还表单继续调整。
        const adjust=(message,field)=>{
          f.todo=current;
          editor(f,merged);
          f.dirty=true;
          fail(message,field);
        };
        if (App.isProjectHidden(merged.project_id)) return adjust(archived,'project_id');
        if (patch.board_id!==undefined && current.milestone_id && patch.board_id!==current.board_id) {
          return adjust('这条任务已关联里程碑。请保留原板块，避免里程碑与任务归属不一致。','board_id');
        }
        const hasChanges=Object.keys(patch).length>0;
        const saved=hasChanges ? await api.updateTodo(current.id,patch,current) : current;
        if (saved === null) return;
        update(f,saved,hasChanges?'已保存修改':'已采用最新内容');
      } else {
        for (const k of ['board_id','project_id','start_date','due_date']) if (!values[k]) values[k]=null;
        const saved=await api.createTodo(values);
        if (saved === null) return;
        update(f,saved,saved.start_date?'任务已创建':'已放入未排期列表');
      }
    } catch (err) {
      fail(String(err?.message || err).includes('任务已被更新') ?
        '任务已被更新。输入和选择已保留，请再次保存以核对最新内容。' :
        '未能保存，已保留输入，请核对后重试。');
    } finally {lock(f,false)}
  }
  async function reloadAfterFailure(f,t) {
    try {
      const latest=await api.getTodo(t.id);
      if (frame===f && f.todo===t) update(f,latest,'操作未完成，已载入最新任务，请核对后再操作');
    } catch { /* api 已提示读取失败，保留当前任务 */ }
  }
  async function transition(f,next,undo=false) {
    if (f.saving) return;
    const t=f.todo;
    if (App.isProjectHidden(t.project_id)) {display(f);return}
    lock(f,true);
    try {
      const {task,applied}=await api.setTodoStatus(t,next);
      if (!applied) {
        update(f,task,'此任务已经是「'+states[task.status]+'」，已载入最新内容');return;
      }
      const tip = undo ? '已撤销上次状态变更' : '状态已更新为「'+states[next]+'」';
      // 已完成任务重开后，撤销会改写原完成时间，因此不提供此操作。
      update(f,task,tip,!undo && !t.done ? t.status : null);
    } catch {
      await reloadAfterFailure(f,t);
    }
    finally {lock(f,false)}
  }
  async function remove(f) {
    const t=f.todo;
    if (App.isProjectHidden(t.project_id)) {display(f);return}
    lock(f,true);
    try {
      await api.deleteTodo(t);
      lock(f,false);
      close();
      U.toast('任务已删除',{actions:[{label:'撤销',onClick:async()=>{
        try {await api.restoreTodo(t.id); await App.refreshCurrentView();U.toast('任务已恢复')}catch{}
      }}]});
      App.refreshCurrentView();
    } catch {
      await reloadAfterFailure(f,t);
    } finally {lock(f,false)}
  }
  function handle(f,action) {
    const [act,arg]=action.split(':');
    const t=f.todo;
    switch (act) {
      case 'close':close();break;
      case 'return':showList(f);break;
      case 'item':
        f.history.selected=arg;
        f.history.position=[...f.pane.querySelectorAll('.tp-item')].findIndex(b=>b.dataset.tp===action);
        load(f,arg);break;
      case 'reload':load(f,f.loadingId);break;
      case 'edit':case 'progress':editor(f,t,act==='progress');break;
      case 'save':save(f);break;
      case 'edit-again':editAgain(f);break;
      case 'cancel':cancelEdit(f);break;
      case 'when': {
        const input=f.pane.querySelector('[name=start_date]');
        input.value = arg==='none'?'':U.D(Number(arg));
        input.dispatchEvent(new Event('input',{bubbles:true}));break;
      }
      case 'confirm': {
        const fn=f.confirm;
        hideConfirmation(f);
        if (fn) fn();
        break;
      }
      case 'cancel-confirm':hideConfirmation(f);break;
      case 'state':transition(f,arg);break;
      case 'undo':if (f.undo) transition(f,f.undo,true);break;
      case 'remove':confirmAction(f,'删除这条任务？删除后可立即撤销。','确认删除',()=>remove(f));break;
      case 'capture':Capture.open({projectId:t.project_id,boardId:t.board_id,date:U.todayStr()});break;
      case 'date':if (close()) App.openDay(arg);break;
      case 'project':if (close()) App.openProject(t.project_id);break;
      case 'board':
        if (!close()) return;
        App.openBoard(t.board_id, t.project_id);
        break;
    }
  }

  // 发生 MCP 或其他窗口刷新时，只更新只读详情，不覆盖输入框。
  async function refresh() {
    const f=frame;
    if (!f || f.saving || f.confirm) return;
    if (f.mode==='list' && f.history.read) return reloadList(f);
    if (f.mode!=='read') return;
    const initial=f.todo;
    try {
      const latest=await api.getTodo(initial.id);
      if (frame!==f || initial!==f.todo || f.saving || f.mode!=='read' || f.confirm) return;
      if (!changed(initial,latest) && f.archived===App.isProjectHidden(latest.project_id)) {
        return refreshMilestone(f,initial);
      }
      syncItem(f,latest);
      f.todo=latest;f.undo=null;f.notice='已同步其他窗口的修改';
      display(f,true);
    } catch {
      if (frame===f && f.todo===initial && f.mode==='read' && !f.saving && !f.confirm) {
        f.history?.unavailable.add(initial.id);
        f.mode='error';f.loadingId=initial.id;
        shell(f,'任务详情','<p>任务已被移除或暂时不可用。</p>',btn('reload','重新读取'));
      }
    }
  }

  return {isOpen,open,list,completions,create,close,refresh};
})();
