/* A team commitment is projected beside personal work. Team and personal
   identifiers are never interchangeable. No notes or steps enter a change. */
window.TeamPersonal = (() => {
  const T=window.TeamDesk;
  const {esc}=U;
  const current=()=>!!epoch && T.isCurrent(epoch);
  const writable=()=>current()&&!!T.data;
  const relevant=new Set(['pano','calendar','day','report']);
  let epoch=null, rows=new Map(), revision=0, offline=false, stamp=null;
  let timer=0, checking=null, dialog=null, initDone=false, saving=false, issue='';
  const status={todo:'待办',doing:'进行中',done:'已完成'};
  const strip=t=>String(t??'').trim();
  const send=request=>api.workspaceTeam(request);
  const dateOf=ts=>ts&&Number.isFinite(Date.parse(ts))?U.fmtDate(new Date(ts)):null;
  const all=()=>current()?[...rows.values()]:[];
  const owned=()=>all().filter(t=>t.assigned&&t.task);
  // A task has one row in the daily work list. Other calendar dates link
  // back to that same task without contributing additional completions.
  const workDay=t=>t.start_date||t.task.planned_start||t.task.planned_end||t.due_date;
  const backlog=()=>owned().filter(t=>!workDay(t));
  const ready=t=>t.assigned&&t.task&&!t.pending&&!saving&&(t.done||(!t.waits.length&&!t.task.blocked_reason));
  function normalize(row) {
    const t=row.task;
    return {...row,title:t?.title||row.old_title||'之前的团队任务 '+row.task_id.slice(0,8),status:t?.status,
      done:t?.status==='done',done_date:dateOf(t?.done_at),due_date:t?.due_date||null,
      start_date:row.private.date||null,epoch,team:true};
  }
  const byDate=date=>owned().filter(t=>date&&
    [t.start_date,t.task.planned_start,t.task.planned_end,t.due_date].includes(date));
  const dueOn=date=>owned().filter(t=>!t.done&&t.due_date===date);
  const dueThrough=date=>owned().filter(t=>!t.done&&t.due_date&&t.due_date<=date)
    .sort((a,b)=>a.due_date.localeCompare(b.due_date));
  function focus(date) {
    return owned().filter(t=>t.pending ||
      (t.done ? (t.done_date||t.start_date||t.due_date)===date :
        !t.start_date||t.start_date<=date||t.due_date&&t.due_date<=date||t.status==='doing'));
  }
  function close(){
    if(!dialog)return;
    dialog.close();
    dialog.remove();
    dialog=null;
  }
  function repaint(){
    if(!initDone)return;
    document.dispatchEvent(new CustomEvent('team-personal-change'));
    if(relevant.has(App.view))App.renderView(App.view).catch(()=>{});
  }
  function reset(){
    ++revision;
    const hadRows=rows.size||issue||offline;
    close();
    rows.clear();
    epoch=stamp=null;
    issue='';
    offline=false;
    if(!hadRows)return;
    // Hidden views are retained by the shell. Remove their old identity's
    // text immediately, including private panels and open find results.
    document.querySelectorAll('[data-team-private]').forEach(node=>node.remove());
    document.dispatchEvent(new CustomEvent('team-personal-clear'));
    repaint();
  }
  function accept(local,identity,isOffline){
    if(!T.isCurrent(identity)||epoch!==identity)return;
    const previous=JSON.stringify([...rows.values()]);
    const was=offline, hadIssue=issue;
    rows=new Map(local.rows.map(v=>[v.task_id,normalize(v)]));
    stamp=local.as_of;
    issue='';
    offline=isOffline;
    const changed=previous!==JSON.stringify([...rows.values()]);
    if(changed||was!==offline||hadIssue) {
      if(dialog)refreshDetail();
      repaint();
    }
  }
  function fail(e,identity){
    if(!T.isCurrent(identity))return;
    if(['expired','account','forbidden','vault','response'].includes(e?.code)){
      reset();
      if(App.view==='team')App.renderView('team');
      return;
    }
    const msg=T.message(e);
    if(msg!==issue){ issue=msg; repaint(); }
  }
  async function read(identity,isOffline=false){
    const seq=++revision;
    try{
      const result=await send({action:'personal',epoch:identity});
      if(seq===revision)accept(result,identity,isOffline);
    }catch(e){if(seq===revision)fail(e,identity);}
  }
  function init(){
    if(initDone)return;
    initDone=true;
    T.subscribe(({session,snapshot,error})=>{
      if(session?.epoch!==epoch){
        reset();
        epoch=session?.epoch||null;
      }
      if(!epoch)return;
      if(snapshot||['offline','unavailable'].includes(error?.code)){
        read(epoch,!snapshot);
      }else if(error)fail(error,epoch);
    });
    document.addEventListener('click',e=>{
      const b=e.target.closest('button[data-pt]');
      if(!b||b.disabled)return;
      e.preventDefault();
      const t=rows.get(b.dataset.teamId);
      const action=b.dataset.pt;
      if(action==='reload')return verify();
      if(action==='history')return history();
      if(!current()||!t||t.epoch!==b.dataset.epoch)return;
      if(action==='open')return detail(t.task_id);
      if(action==='mark')return mark(t);
      if(action==='retry'||action==='discard')return pending(action,t);
    });
    document.addEventListener('visibilitychange',()=>{if(!document.hidden)enter(App.view);});
  }
  // Never hold up rendering, editing or saving an independent personal task.
  async function verify(){
    if(checking)return checking;
    if(App.view==='team')return App.renderView('team');
    checking=T.refresh().catch(()=>null);
    try {await checking;} finally {checking=null;}
  }
  function enter(view) {
    if(!initDone)return;
    clearTimeout(timer);
    if(view==='team')return;
    const tick=async()=>{
      if(!document.hidden && !saving && App.view!=='team')await verify();
      if(App.view!=='team' && (T.session || dialog)){
        clearTimeout(timer);
        timer=setTimeout(tick,15000);
      }
    };
    tick();
  }
  const prompt=t=>({pending:'未确认送达',sent:'已送达，待核对',conflict:'分工或进度已变化',other_session:'旧会话的提交尚未确认'})[t.pending?.state]||'';
  function label(t){
    return prompt(t)||(t.done?status.done:t.waits.length?'等前置':t.task?.blocked_reason?'遇到卡点':status[t.status]||'已改派');
  }
  function schedule(t){
    const {planned_start:a,planned_end:b}=t.task||{};
    if(a&&b)return '团队计划 '+a+' 至 '+b;
    return a?'计划开始 '+a:b?'预计完成 '+b:'';
  }
  function extra(t){
    return [t.task?.assignment==='claimed'?'主动认领':'已指派',
      !t.start_date?'未排私人日程':('我的安排 '+t.start_date),
      schedule(t),t.due_date?'团队截止 '+t.due_date:'',
      t.waits.length&&!t.done?'等 '+t.waits.join('、'):'',
      t.task?.blocked_reason&&!t.done?'卡点 '+t.task.blocked_reason:'',
      t.done&&t.done_date?'完成于 '+t.done_date:'',
      offline?'离线副本':'',prompt(t)].filter(Boolean).join(' · ');
  }
  function attrs(t,action='open'){
    return `data-team-private data-pt="${action}" data-epoch="${esc(t.epoch)}" data-team-id="${esc(t.task_id)}"`;
  }
  function checkbox(t) {
    const title=t.pending?prompt(t):!ready(t)?'请先在团队中核对卡点和前置工作':t.done?'重新打开团队任务':'完成团队任务，队友可见';
    return `<button type="button" class="cb pt-check${t.done?' on':''}" ${attrs(t,'mark')}
      aria-label="${esc(title+' '+t.title)}" title="${esc(title)}" aria-pressed="${!!t.done}" ${ready(t)?'':'disabled'}>${t.done?'✓':''}</button>`;
  }
  function focusRow(t){
    const sub=offline&&!t.pending?' · 离线':'';
    const dates=[schedule(t),t.start_date?'我的安排 '+t.start_date:'',t.due_date?'团队截止 '+t.due_date:''].filter(Boolean).join(' · ');
    return `<div data-team-private class="ft-row pt-focus ${esc(t.status)}" title="${esc(extra(t))}">
      ${checkbox(t)}
      <button type="button" class="pt-focus-body" ${attrs(t)}>
        <span class="ft-title"><span>${esc(t.title)}</span>${dates?`<small>${esc(dates)}</small>`:''}</span>
        <span class="ft-project"><b class="pt-tag">团队</b><span>${esc(t.project_title)}</span></span>
        <span class="ft-status ${t.pending?'pt-warning':''}">${esc(label(t)+sub)}</span>
        <span class="ft-due ${t.due_date&&t.due_date<=U.todayStr()&&!t.done?'near':''}">${esc(t.due_date||'—')}</span>
        <span class="ico">${ICO.right}</span>
      </button>
    </div>`;
  }
  function dayRow(t){
    if(!current()||t.epoch!==epoch)return document.createDocumentFragment();
    const el=document.createElement('div');
    el.dataset.teamPrivate='';
    el.className='row pt-day'+(t.done?' done':'');
    el.innerHTML=checkbox(t)+`<button class="day-task" ${attrs(t)}>
      <span class="t">${esc(t.title)}</span><span class="meta"><b class="pt-tag">团队</b> ${esc(t.project_title+' · '+extra(t))}</span></button>`;
    return el;
  }
  function notice(){
    if(!current())return '';
    const old=all().filter(t=>!t.assigned), wait=all().filter(t=>t.pending);
    const message=issue||(offline?'团队暂时离线，显示'+(stamp?' '+new Date(stamp).toLocaleString('zh-CN'):'')+' 的个人副本。完成状态以团队核对结果为准。':'');
    if(!message&&!old.length&&!wait.length)return '';
    return `<div data-team-private class="pt-banner" role="status">
      ${message?'<span>'+esc(message)+'</span><button class="btn sm" data-pt="reload">重新核对</button>':''}
      ${old.length||wait.length?`<button class="btn sm" data-pt="history">${esc([wait.length?wait.length+' 项提交待核对':'',old.length?old.length+' 项历史记录':''].filter(Boolean).join(' · '))}</button>`:''}</div>`;
  }

  function create(title) {
    close();
    const d=dialog=document.createElement('dialog');
    d.className='team-dialog pt-dialog';
    d.setAttribute('aria-labelledby','pt-heading');
    d.innerHTML=`<form><header><h2 id="pt-heading">${esc(title)}</h2>
      <button class="btn ghost" type="button" aria-label="关闭" data-pt-close>×</button></header>
      <div class="team-fields"></div><p role="alert" class="team-warning" hidden></p><footer></footer></form>`;
    d.querySelector('[data-pt-close]').onclick=close;
    d.oncancel=e=>{e.preventDefault();close();};
    d.onkeydown=e=>e.stopPropagation();
    document.body.appendChild(d);
    return d;
  }
  function history(){
    if(!current())return;
    const d=create('我的团队记录');
    d.dataset.history='1';
    refreshDetail();
    d.showModal();
  }
  const pendingButtons=t=>t.pending?`<div class="pt-pending">
        <p>${esc(prompt(t))} · ${t.pending.status==='done'?'申请完成':'申请重新打开'}。${
          t.pending.state==='conflict'?'已保留当前团队安排。请核对后清除此条提交记录。':
          t.pending.state==='other_session'?'当前登录不会发送上次的操作。请先核对最新分工。':
          t.pending.state==='sent'?'等待最新团队进度。':'恢复连接后先核对负责人和版本，再按原请求重试。'}</p>
        <div class="team-line"><button type="button" data-pt="reload" class="btn sm">重新核对</button>
        ${t.assigned&&t.pending.state==='pending'?`<button type="button" ${attrs(t,'retry')} class="btn sm">核对并重试</button>`:''}
        <button type="button" ${attrs(t,'discard')} class="btn sm ghost" title="只清除本机提交记录，不撤回已送达的操作">清除本机提交记录</button></div></div>`:'';
  function refreshDetail(){
    const d=dialog;
    if(!d||!current())return;
    if(d.dataset.history){
      d.querySelector('.team-fields').innerHTML=all().filter(t=>!t.assigned||t.pending).map(t=>
        `<button type="button" ${attrs(t)} class="team-shortcut"><b>${esc(t.title)}</b>
          <span>${esc(t.project_title)} · ${esc(prompt(t)||'已改派，个人记录已保留')}</span></button>`
      ).join('')||'<p>没有待核对的记录。</p>';
      return;
    }
    const t=rows.get(d.dataset.id);
    if(!t){close();return;}
    d.querySelector('#pt-heading').textContent=t.title;
    const project=T.data?.projects.find(p=>p.id===t.project_id);
    const info=d.querySelector('[data-pt-info]');
    info.innerHTML=`<div class="team-line"><b class="pt-tag">团队</b><strong>${esc(t.project_title)}</strong>
        ${t.assigned?'<span>'+esc(label(t))+'</span>':''}
        ${writable()?'<button type="button" class="btn sm" data-pt-go>回到团队项目</button>':''}</div>
      ${t.assigned?`<p>${esc(extra(t))}</p>
        ${project?'<p>项目目标　'+esc(project.goal)+'</p>':''}
        <p>交付要求　${esc(t.task.acceptance)}</p>`:
        '<p>工作已改派。在这里仍能查看和整理你自己的记录。</p>'}
      ${pendingButtons(t)}`;
    const jump=info.querySelector('[data-pt-go]');
    if(jump)jump.onclick=()=>{
      if(!current()||epoch!==t.epoch)return;
      close();
      Views.team.locate(t.project_id,t.assigned?t.task_id:null);
    };
    if(!t.assigned)d.querySelector('[data-pt-info]').classList.add('pt-archived');
  }
  function step(block,item={title:'',done:false}) {
    const row=document.createElement('div');
    row.className='pt-step';
    row.innerHTML=`<input type="checkbox" aria-label="完成私人步骤" ${item.done?'checked':''}>
      <input type="text" data-no-draft autocomplete="off" placeholder="写下一个步骤" maxlength="240" aria-label="私人步骤" value="${esc(item.title)}">
      <button class="btn sm ghost" type="button" aria-label="移除这一步">移除</button>`;
    row.querySelector('button').onclick=()=>row.remove();
    block.appendChild(row);
    return row.querySelector('input[type=text]');
  }
  function detail(id) {
    const t=rows.get(id);
    if(!t||!current())return;
    const d=create(t.title);
    d.dataset.id=id;
    d.querySelector('.team-fields').innerHTML=`<section data-pt-info></section>
      <section class="pt-private"><h3>只留在本机</h3>
        <p>安排、笔记和步骤仅你可见。勾选私人步骤不会改变团队进度。</p>
        <label>我的安排<input data-no-draft name="date" type="date" value="${esc(t.private.date)}"></label>
        <label>私人笔记<textarea name="note" data-no-draft rows="3" maxlength="4000">${esc(t.private.note)}</textarea></label>
        <div class="team-line"><h3>私人步骤</h3><button type="button" class="btn sm" data-pt-add>添加步骤</button></div>
        <div class="pt-steps"></div></section>`;
    const block=d.querySelector('.pt-steps');
    t.private.steps.forEach(v=>step(block,v));
    d.querySelector('[data-pt-add]').onclick=()=>step(block).focus();
    d.querySelector('footer').innerHTML='<button type="button" class="btn ghost" data-pt-cancel>取消</button><button type="submit" class="btn primary">保存我的安排和笔记</button>';
    d.querySelector('[data-pt-cancel]').onclick=close;
    const form=d.querySelector('form');
    form.onsubmit=async e=>{
      e.preventDefault();
      if(!current()||epoch!==t.epoch||saving||d!==dialog)return;
      const steps=[...block.children].map(el=>({
        done:el.querySelector('input[type=checkbox]').checked,
        title:strip(el.querySelector('input[type=text]').value)
      })).filter(v=>v.title);
      const personal={note:form.elements.note.value,date:form.elements.date.value||null,steps};
      const success=await update('save_personal',t,{expected_version:t.version,private:personal});
      if(success&&d===dialog) {
        close();
        U.toast('已保存到本机，团队进度未变');
      }
    };
    refreshDetail();
    d.showModal();
  }

  async function update(action,t,fields) {
    if(saving||!current()||t.epoch!==epoch)return false;
    const identity=t.epoch, seq=++revision, previous=dialog;
    saving=true;
    let err=null;
    try{
      const data=await send({action,epoch:identity,project_id:t.project_id,task_id:t.task_id,...fields});
      if(identity!==epoch||!T.isCurrent(identity))return false;
      if(seq===revision)accept(data,identity,offline);
      return true;
    } catch(e) {
      err=e;
      if(identity!==epoch)return false;
      if(['expired','account','vault','response','forbidden'].includes(e?.code))fail(e,identity);
      return false;
    } finally {
      saving=false;
      if(identity===epoch){
        if(err){
          if(previous&&dialog===previous) {
            const alert=dialog.querySelector('[role=alert]');
            alert.textContent=T.message(err);
            alert.hidden=false;
          }else U.toast(T.message(err));
        }
        if(action!=='save_personal'&&action!=='discard_personal'){
          await verify();
        }
        if(identity===epoch){
          await read(identity,!T.data);
          repaint();
        }
      }
    }
  }
  async function mark(t){
    if(!ready(t)||!current())return;
    const action=t.done?'todo':'done';
    const ok=await update('mark_personal',t,{expected_version:t.task.version,status:action,request_id:T.uuid()});
    if(!ok||t.epoch!==epoch)return;
    const latest=rows.get(t.task_id);
    if(latest?.pending){
      U.toast(prompt(latest)+'，请在团队任务详情中核对');
    }else if(latest?.assigned&&latest.status===action){
      U.toast(t.done?'团队任务已重新打开':'团队任务已完成，队友可见');
    }else U.toast('分工或进度发生了变化，请核对最新状态');
  }
  async function pending(action,t) {
    if(!t.pending)return;
    const ok=await update(action+'_personal',t,{request_id:t.pending.request_id});
    if(ok&&t.epoch===epoch){
      const now=rows.get(t.task_id);
      U.toast(now?.pending?prompt(now):action==='retry'?'已核对团队状态':'已清除本机提交记录');
    }
  }
  function search(q) {
    return all().filter(t=>[t.title,t.project_title,t.private.note,...t.private.steps.map(s=>s.title)]
      .some(v=>v.toLowerCase().includes(q))).map(t=>({
        title:t.title,icon:'team',sub:'团队 · '+t.project_title+' · '+(t.assigned?label(t):'原负责人的私人记录'),
        open:()=>{if(t.epoch===epoch)detail(t.task_id);}
      }));
  }
  function report(metric,from,to) {
    const anchor=U.$(metric)?.closest('.metrics');
    if(!anchor)return;
    anchor.parentElement.querySelector('[data-team-report]')?.remove();
    const done=owned().filter(t=>t.done&&t.done_date&&t.done_date>=from&&t.done_date<=to)
      .sort((a,b)=>b.done_date.localeCompare(a.done_date));
    if(!done.length)return;
    const el=document.createElement('details');
    el.dataset.teamPrivate=el.dataset.teamReport='';
    el.className='pt-review';
    el.innerHTML=`<summary>团队交付　${done.length} 项${offline?' · 离线副本':''}</summary>
      <p>按实际完成日列出当前归我负责的团队工作。个人统计和导出保持独立。</p>
      ${done.map(t=>`<button class="team-shortcut" ${attrs(t)}><b>${esc(t.title)}</b>
        <span>${esc(t.project_title)} · ${esc(t.done_date)}</span></button>`).join('')}`;
    anchor.after(el);
  }
  function calendar(t,date) {
    const deadline=t.due_date===date;
    const tags=[t.task.planned_start===date?'计划开始':'',t.task.planned_end===date?'预计完成':'',
      deadline?'团队截止':'',t.start_date===date?'我的安排':''].filter(Boolean);
    const title=t.title+' · '+tags.join(' / ');
    const details=title+' · '+t.project_title+' · '+extra(t);
    return `<button type="button" class="pt-calendar ${t.done?'done':''} ${deadline?'due':''}" ${attrs(t)}
      title="${esc(details)}" aria-label="${esc(details)}">${esc(title)}</button>`;
  }
  function drawer(t) {
    const el=document.createElement('div');
    el.className='bl-row pt-backlog';
    el.dataset.teamPrivate='';
    el.innerHTML=`<b class="pt-tag">团队</b><button type="button" class="t" ${attrs(t)}
      title="打开个人安排">${esc((t.done?'已完成 · ':'')+t.title+' · '+t.project_title)}</button>`;
    return el;
  }
  return Object.freeze({init,enter,verify,focus,notice,focusRow,attrs,byDate,workDay,dueOn,dueThrough,dayRow,backlog,drawer,
    calendar,report,search,detail,get count(){return owned().length;}});
})();
