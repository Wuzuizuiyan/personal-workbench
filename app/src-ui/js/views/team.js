/* A project should tell its members what is useful now. */
window.App.registerView('team',(model,App)=>{
  const T=window.TeamDesk, root=()=>U.$('team-desk');
  const esc=v=>U.esc(String(v??''));
  const statuses={todo:'待开始',doing:'进行中',done:'已完成'};
  const labels={claimed:'主动认领',assigned:'已指派',unassigned:'待认领'};
  let projectId=null,tab='next',ctx=null,epoch=null,dialog=null,timer=0,signin=0,busy=false;
  const pending=new Map();
  let notice='', loginServer='',attempting=false;
  const button=(name,label,style='',id='')=>`<button type="button" data-team="${name}" data-id="${esc(id)}" class="btn ${style}">${esc(label)}</button>`;
  const selectOption=(id,label,selected)=>`<option value="${esc(id)}" ${selected?'selected':''}>${esc(label)}</option>`;
  const warning=msg=>`<p class="team-warning" role="alert">${esc(msg)}</p>`;
  const area=(name,label,value='',options={})=>`<label>${label}<textarea data-no-draft name="${name}" maxlength="${options.max||2000}" rows="${options.rows||2}" ${options.required?'required':''} placeholder="${esc(options.placeholder)}">${esc(value)}</textarea></label>`;
  const field=(name,label,value='',max=128)=>`<label>${label}<input data-no-draft name="${name}" autocomplete="off" required maxlength="${max}" value="${esc(value)}"></label>`;
  const planning=window.TeamPlanning({esc,button,selectOption,area,field,showDialog,commit});
  let overview={};
  const sharing=window.TeamMaterials({
    T,esc,button,selectOption,area,field,showDialog,commit,time,
    get current(){return ctx;},get dialog(){return dialog;},
    async request(action,fields,refresh=false){
      if(busy||!ctx||!T.isCurrent(epoch))throw Error('请先核对当前登录身份。');
      const saved=epoch,view=dialog;
      busy=true;
      root().setAttribute('aria-busy','true');
      try {
        if(action==='pick_attachment'){
          const keep=Array.from(pending.values()).filter(p=>p.epoch===saved).map(p=>p.data.upload_id).filter(Boolean);
          fields={...fields,retain_uploads:keep};
        }
        const out=await T.request(saved,action,fields);
        if(refresh){
          const result=await T.refresh();
          if(result&&T.isCurrent(saved))ctx=T.context(result,projectId);
        }
        if(!model.active()||!T.isCurrent(saved)||view!==dialog)throw Error('页面已变化，请重新核对团队。');
        return out;
      }finally{busy=false;root()?.removeAttribute('aria-busy');}
    },
    report(msg){notice=msg;paint();}
  });
  function close() {
    if(!dialog)return;
    dialog.close();
    dialog.remove();
    dialog=null;
    if(ctx&&T.data&&ctx.data!==T.data&&model.active())paint();
  }
  function clear() {
    close();
    ctx=projectId=epoch=null;
    overview={};
    pending.clear();
    notice='';
    tab='next';
    planning.releaseBoard();
    root()?.replaceChildren();
  }
  const replace=html=>{planning.releaseBoard();root().innerHTML=html;};
  // A reviewed address is a suggestion for the empty form only. The user
  // submits the form to contact the server and separately chooses to log in.
  function prefillAddress(server) {
    if(!server||!model.active()||T.session||T.error||busy||attempting)return;
    const input=U.$('team-connect')?.elements.server;
    if(!input||input.disabled||input.value)return;
    input.value=loginServer=server;
  }
  function entrance(msg='',inspect=null) {
    const card=inspect?
      `<h2>核对团队和论坛</h2><p>${esc(inspect.team_name)}</p>
       <div class="team-address"><small>团队服务</small>${esc(loginServer)}</div>
       <div class="team-address"><small>登录论坛</small>${esc(inspect.origin)}</div>
       <p>请确认上方地址属于你的团队。授权仅用于读取论坛身份，登录后可访问同队项目。</p>
       <div class="team-line">${button('signin','前往论坛登录','primary')}${button('back','返回','ghost')}</div>` :
      `<h2>加入团队</h2>
       <p>用团队服务接入的论坛账号登录，加入同一个团队。在这里看项目进展、认领工作、交接成果。</p>
       <form id="team-connect"><label>局域网团队服务地址
       <input name="server" data-no-draft autocomplete="off" type="url" required placeholder="https://team.example:9466" value="${esc(loginServer)}"></label>
       <button class="btn primary" type="submit">核对团队</button></form>
       <small>向团队管理员获取地址。个人工作可独立使用，无需登录，笔记和私人安排留在个人侧。</small>`;
    replace(`<section class="team-intro"><div class="team-emblem">${ICO.team}</div>${card}
      ${msg?warning(msg):''}</section>`);
    const form=U.$('team-connect');
    if(form)form.elements.server.oninput=()=>{loginServer=form.elements.server.value;};
    if(form)form.onsubmit=async e=>{
      e.preventDefault();
      if(busy)return;
      const seq=++signin;
      loginServer=form.elements.server.value.trim();
      form.elements.server.disabled=true;
      form.querySelector('button').disabled=true;
      try{
        const info=await T.inspect(loginServer);
        if(seq===signin&&model.active())entrance('',info);
      }catch(error){if(seq===signin&&model.active())entrance(T.message(error));}
    };
    if(inspect)root().querySelector('[data-team="signin"]').onclick=()=>signIn(inspect);
  }
  async function signIn(info) {
    const seq=++signin;
    attempting=true;
    replace(`<section class="team-intro" role="status"><div class="team-emblem">${ICO.team}</div>
      <h2>在浏览器完成授权</h2><p>正在等待 ${esc(info.team_name)} 的论坛返回结果。你可以取消，然后继续个人工作。</p>
      ${button('cancel','取消登录')}</section>`);
    try {
      await T.login(loginServer,info);
      if(seq!==signin||!model.active())return;
      attempting=false;
      loginServer='';
      await App.renderView('team');
    }catch(error){
      if(seq===signin&&model.active())entrance(T.message(error));
    }finally{if(seq===signin)attempting=false;}
  }

  function taskRow(c,t) {
    const waiting=c.waits(t),finished=t.status==='done';
    const owner=t.assignee_id ? c.name(t.assignee_id) : '待认领';
    const info=[];
    if(!finished&&waiting.length)info.push('等 '+waiting.map(id=>c.byId.get(id)?.title||'缺失的前置工作').join('、'));
    if(!finished&&t.blocked_reason)info.push('受阻 · '+t.blocked_reason);
    const action=c.canClaim(t)?button('claim',c.blocked(t)?'预先认领':'认领','sm',t.id):
      c.mine(t)&&!finished&&!c.blocked(t)?button(t.status==='doing'?'complete':'start',t.status==='doing'?'完成':'开始','sm',t.id):'';
    return `<article class="team-row" data-team-task="${esc(t.id)}">
      <button class="team-row-main" type="button" data-team="task" data-id="${esc(t.id)}">
        <span class="team-row-heading"><span class="team-mark ${finished?'done':c.blocked(t)?'blocked':esc(t.status)}"></span>
          <strong>${esc(t.title)}</strong><span class="team-status">${statuses[t.status]}</span></span>
        <span class="team-row-purpose">${esc((finished?t.result:t.progress)||t.purpose||t.acceptance||'查看工作详情')}</span>
        ${info.length?' <span class="team-alert">'+esc(info.join(' · '))+'</span>':''}
        <span class="team-row-meta">${esc(owner)}${t.assignee_id?' · '+esc(labels[t.assignment]):''}${t.due_date?' · '+esc(t.due_date)+' 截止':''}</span>
      </button>
      <div class="team-row-actions">${action}${button('task','详情','sm ghost',t.id)}</div></article>`;
  }

  function projectSummary(c) {
    const p=c.project, alerts=window.TeamOverview.attention(c,overview.today);
    return `<section class="team-objective team-brief">
      <div class="team-line"><span class="team-stage" title="${esc(p.stage)}">${esc(p.stage)}</span>
        <span class="team-goal" title="${esc(p.goal)}">${esc(p.goal)}</span>
        ${button('goal','目标与阶段','sm ghost')}</div>
      ${alerts.items.length?button('attention',alerts.label+' ›','sm ghost team-attention'):''}
    </section>`;
  }
  function goals(c){
    const p=c.project;
    showDialog('目标与阶段',`<h3>${esc(p.title)} · ${esc(p.stage)}</h3>
      <p>负责人　${esc(c.name(p.owner_id))} · 已完成 ${c.tasks.filter(t=>t.status==='done').length} / ${c.tasks.length}</p>
      <section><h3>共同目标</h3><p>${esc(p.goal)}</p></section>
      <section><h3>进入下一阶段的条件</h3><p>${esc(p.exit_criteria)}</p></section>
      ${p.stage_reason?`<section><h3>阶段依据</h3><p>${esc(p.stage_reason)}</p></section>`:''}`);
  }

  function attention(c){
    const {items}=window.TeamOverview.attention(c,overview.today);
    showDialog('需要关注 · '+items.length,items.map(i=>
      `<button type="button" class="team-shortcut" data-team="${i.kind==='task'?'task':'attention-'+i.kind}" data-id="${esc(i.id)}">
        <b>${esc(i.title)}</b><span>${esc(c.name(i.owner))} · ${esc(i.reason)}</span></button>`).join(''));
  }

  function rail(c) {
    const p=c.project, stuck=c.tasks.filter(t=>t.status!=='done'&&t.blocked_reason);
    const events=c.data.events.filter(e=>e.project_id===p.id).slice(0,8);
    const people=Array.from(c.people.values());
    return `<aside class="team-side">
      ${stuck.length?`<section><h3>需要协助 <small>${stuck.length}</small></h3>${stuck.map(t=>
        `<button class="team-shortcut" data-team="task" data-id="${esc(t.id)}"><b>${esc(t.title)}</b><span>${esc(c.name(t.assignee_id))} · ${esc(t.blocked_reason)}</span>${t.help_needed?'<span>需要 '+esc(t.help_needed)+'</span>':''}</button>`).join('')}</section>`:''}
      <section><details data-team-fold="members"><summary>成员分工 · ${people.length}</summary>
        ${people.map(m=>{const tasks=c.tasks.filter(t=>t.assignee_id===m.id&&t.status!=='done');return `<div class="team-person"><b>${esc(c.name(m.id))}${m.id===c.data.me.id?' · 我':''}</b><span>${tasks.length?'负责 '+tasks.length+' 项':'暂无在办'}</span></div>`;}).join('')}
      </details></section>
      <section><details data-team-fold="events"><summary>最近动态 · ${events.length}</summary>
        ${events.map(e=>`<div class="team-event"><b>${esc(e.actor_name)}${e.via==='ai'?' 的 AI':''}</b><time>${esc(time(e.at))}</time>
          <p>${esc(e.summary)}</p></div>`).join('')||'<p>项目进展会出现在这里。</p>'}
      </details></section>
    </aside>`;
  }
  function time(at) {
    const value=new Date(at);
    return Number.isNaN(value.getTime())?'':value.toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});
  }

  const scroller=()=>root().closest('.content');
  function navigate(page,focus){
    const old=overview.page||'home';
    const positions=overview.positions??={};
    positions[old]={y:scroller().scrollTop,x:root().querySelector('.tb-metrics')?.scrollLeft||0};
    if(page==='home'&&overview.fromStrip){
      // Opening a metric is a temporary view. Restore the user's saved
      // board even after a detour via the task's schedule.
      const {id,filters,position}=overview.fromStrip;
      overview.boardFilters=filters;
      positions.board=position;
      delete overview.fromStrip;
      focus=()=>[...root().querySelectorAll('[data-team=open-board]')].find(el=>el.dataset.id===id);
    }
    overview.page=page;
    paint();
    const position=positions[page];
    scroller().scrollTop=position?.y||0;
    const strip=root().querySelector('.tb-metrics');
    if(strip)strip.scrollLeft=position?.x||0;
    const target=focus?.()||root().querySelector('.team-switch [aria-pressed=true]');
    target?.focus({preventScroll:true});
  }

  function paint() {
    if(!model.active()||!T.data||!T.session)return;
    const c=ctx=T.context(T.data,projectId);
    const {data,project:p}=c;
    projectId=p?.id||null;
    epoch=T.session.epoch;
    const hasPlan=p&&planning.supported(c);
    const changing=overview.project!==projectId||overview.epoch!==epoch;
    if(changing){
      overview={project:projectId,epoch};
      scroller().scrollTop=0;
    }
    const supportsBoards=p&&planning.hasBoards(c);
    if(!hasPlan||(!supportsBoards&&overview.page==='board'))overview.page='home';
    const page=overview.page||'home';
    const switcher=(name,label,current)=>`<button type="button" data-team="${name}" aria-pressed="${page===current}">${label}</button>`;
    const links=hasPlan?`<nav class="team-switch" aria-label="团队项目视图">
      ${switcher('home','全景','home')}${supportsBoards?switcher('toggle-board','看板','board'):''}${switcher('schedule','排期','schedule')}
    </nav>`:'';
    const select=p?`<select class="select" aria-label="切换团队项目" id="team-project" data-no-draft>
      ${data.projects.map(row=>selectOption(row.id,row.title,row.id===p.id)).join('')}</select>`:'';
    const header=`<div class="team-header">
      <div class="team-line team-location"><b title="${esc(data.team_name)}">${esc(data.team_name)}</b>${select}${links}</div>
      <div class="team-line team-actions">${p?sharing.toolbar(c):''}
        ${button('reload','刷新','sm ghost')}
        ${p?`<details class="team-more"><summary>更多</summary><div>
          ${p.owner_id===data.me.id?button('edit-project','更新目标与阶段','sm ghost'):''}
          ${button('new-project','新建项目','sm ghost')}
          <small>${esc(c.name(data.me.id))}</small>${button('logout','退出团队账号','sm ghost')}
        </div></details>`:button('logout','退出团队账号','sm ghost')}
      </div>
    </div>`;
    const retryRows=Array.from(pending.values(),(item,index)=>{
      const {request_id:id}=item.data;
      return `<div class="team-banner" role="status">
        <button type="button" class="team-retry-info" data-team="retry-info" data-id="${esc(id)}">
          <strong>尚未确认送达${pending.size>1?' '+(index+1)+'/'+pending.size:''}</strong>
          <span class="team-retry-reason">${esc(item.reason)}</span>
          ${item.project?`<span class="team-retry-project">${esc(item.project)}</span>`:''}
          <span>${esc(item.label)}</span><b>详情 ›</b>
        </button>
        ${button('retry','核对并重试','sm',id)}${button('dismiss','放弃本机重试','sm ghost',id)}</div>`;
    }).join('');
    const reminders=pending.size?`<section class="team-retries" aria-label="尚未确认送达的修改">${retryRows}</section>`:'';
    const message=reminders+(notice?`<div class="team-banner" role="status">${esc(notice)}${button('dismiss','收起','sm ghost')}</div>`:'');
    if(!p){
      replace(header+message+`<section class="team-intro"><div class="team-emblem">${ICO.team}</div>
        <h2>从团队目标开始</h2><p>团队还没有项目。写下要达成的目标、现在的阶段和进入下一阶段的条件，成员就能补充分工、主动认领。</p>
        ${button('new-project','建立第一个项目','primary')}</section>`);
      return;
    }
    overview.today=U.todayStr();
    if(!changing&&root().querySelector('[data-team-fold]')){
      overview.openFolds=[...root().querySelectorAll('[data-team-fold][open]')].map(el=>el.dataset.teamFold);
    }
    const oldStrip=!changing&&root().querySelector(page==='board'?'.tb-board .tb-metrics':'.tb-strip .tb-metrics');
    const stripLeft=oldStrip?.scrollLeft||0;
    if(page==='board'){
      const filters=overview.boardFilters??={};
      replace(header+message+planning.kanban(c,filters));
      planning.bindBoard(c,root(),filters,paint);
    }else if(page==='schedule'){
      replace(header+message+`<div class="team-line">${button('jump-work','任务清单','sm')}${button('new-task','新增工作','sm primary')}</div>`+
        window.TeamOverview.render(c,overview,overview.today,planning.actions(c)));
    }else{
      replace(header+message+projectSummary(c)+planning.strip(c)+workList(c));
      if(supportsBoards)planning.bindBoard(c,root(),{},paint);
      for(const el of root().querySelectorAll('[data-team-fold]'))el.open=overview.openFolds?.includes(el.dataset.teamFold)||false;
    }
    const strip=root().querySelector('.tb-metrics');
    if(strip)strip.scrollLeft=stripLeft;
    const more=root().querySelector('.team-more');
    more.onkeydown=e=>{if(e.key==='Escape'){more.open=false;more.querySelector('summary').focus();e.stopPropagation();}};
    more.onfocusout=e=>{if(e.relatedTarget&&!more.contains(e.relatedTarget))more.open=false;};
    U.$('team-project').onchange=e=>{
      if(busy){e.target.value=projectId;return;}
      projectId=e.target.value;
      tab='next';notice='';
      paint();
    };
  }

  function workList(c){
    const filters=[
      ['next','我的下一步',['doing','mine','waiting','ready','later']],
      ['available','可认领',['ready','later']],
      ['all','全部工作',c.groups.map(g=>g.key)],
      ['done','已交付',['done']]
    ];
    const groups=c.groups.filter(g=>filters.find(([id])=>id===tab)[2].includes(g.key)&&g.rows.length);
    const list=groups.map(g=>`<section class="team-group" data-group="${g.key}"><h3>${g.label} <small>${g.rows.length}</small></h3>
      ${g.rows.map(t=>taskRow(c,t)).join('')}</section>`).join('');
    const empty=tab==='done'?'尚无已完成的成果。':c.tasks.length?'这栏暂时没有工作。查看全部分工，或把刚发现的缺口开成新工作。':'写明需要交付的内容和用途，指派给成员或留给大家认领。';
    return `<div class="team-grid">
      <div class="team-center">
        <div class="team-tools"><div class="team-tabs" role="group" aria-label="团队任务筛选">
          ${filters.map(([id,label,keys])=>{
            const count=c.groups.filter(g=>keys.includes(g.key)).reduce((n,g)=>n+g.rows.length,0);
            return `<button type="button" data-team="tab" data-id="${id}" aria-pressed="${tab===id}">${label} <span>${count}</span></button>`;
          }).join('')}
        </div>${button('new-task','新增工作','primary sm')}</div>
        ${list||`<div class="team-empty"><p>${empty}</p>${tab!=='all'&&c.tasks.length?button('tab','查看全部工作','','all'):''}</div>`}
      </div>
      ${rail(c)}
    </div>`;
  }

  function showDialog(title,body,submit,handle,after='') {
    close();
    const view=dialog=document.createElement('dialog');
    view.className='team-dialog';
    view.setAttribute('aria-labelledby','team-dialog-title');
    view.innerHTML=`<form>
      <header><h2 id="team-dialog-title">${esc(title)}</h2><button type="button" class="btn ghost" data-team="close" aria-label="关闭">×</button></header>
      <div class="team-fields">${body}</div>
      <p class="team-warning" role="alert" hidden></p>
      <footer>${after}${button('close',submit?'取消':'关闭','ghost')}${submit?' <button type="submit" class="btn primary">'+esc(submit)+'</button>':''}</footer>
    </form>`;
    document.body.appendChild(view);
    view.showModal();
    view.oncancel=e=>{e.preventDefault();if(!busy)close();};
    view.addEventListener('keydown',e=>e.stopPropagation());
    view.onclick=onClick;
    const form=view.querySelector('form');
    if(handle)view.dataset.editing='true';
    form.onsubmit=async e=>{
      e.preventDefault();
      if(busy||!handle||view!==dialog)return;
      const values=new FormData(form);
      const fields=Object.fromEntries(Array.from(values,([k,v])=>[k,v.trim()]));
      const warning=view.querySelector('[role="alert"]');
      warning.hidden=true;
      try {await handle(fields,values);}
      catch(err){
        if(dialog===view){
          warning.textContent=T.message(err);
          warning.hidden=false;
        }else if(model.active())U.toast(T.message(err));
      }
    };
    return view;
  }

  function projectForm(edit) {
    const p=edit?ctx.project:{};
    showDialog(edit?'更新目标与阶段':'新建团队项目',
      field('title','项目名称',p.title,160)+area('goal','共同目标',p.goal,{required:true,placeholder:'这次希望为谁解决什么问题？'})+
      field('stage','当前阶段',p.stage,80)+area('exit_criteria','进入下一阶段的条件',p.exit_criteria,{required:true,placeholder:'看到什么结果，才能继续推进？'})+
      (edit?area('reason','调整依据',null,{required:true,placeholder:'说明已取得的结果或调整原因。'}):
        '<p>创建后你是项目负责人。团队成员能看到项目并参与分工。</p>'),
      edit?'保存调整':'创建项目',f=>commit(edit?
        {op:'project_update',project_id:p.id,expected_version:p.version,...f}:{op:'project_create',...f}));
  }
  function members(id) {
    return `<label>交给谁<select name="assignee_id" data-no-draft>${selectOption('','留给团队认领',!id)}
      ${Array.from(ctx.people.values(),m=>selectOption(m.id,ctx.name(m.id),m.id===id)).join('')}</select></label>`;
  }
  function newAssignees(c){
    if(!planning.hasBoards(c))return members();
    const options=Array.from(c.people.keys(),id=>
      `<label class="team-check"><input data-no-draft type="checkbox" name="assignee_ids" value="${esc(id)}">${esc(c.name(id))}</label>`).join('');
    return members()+`<details class="tb-batch"><summary>批量分配 · 多选成员</summary>
      <p>勾选的成员和上方选中的成员各收到一条独立任务，共用下方日期。重复选择只算一次，最多 64 人。</p>
      <fieldset><legend>同时分配给</legend>${options}</fieldset></details>`;
  }
  function taskForm(t) {
    const p=ctx.project;
    const options=ctx.tasks.filter(o=>o.id!==t?.id);
    const dependencies=options.length?`<fieldset><legend>前置工作</legend>
      ${options.map(o=>`<label class="team-check"><input data-no-draft type="checkbox" name="depends_on" value="${esc(o.id)}" ${t?.depends_on.includes(o.id)?'checked':''}>${esc(o.title)} · ${statuses[o.status]}</label>`).join('')}
      </fieldset>`:'';
    showDialog(t?'编辑工作':'新增团队工作',
      field('title','要做什么',t?.title,200)+area('purpose','这件事的用途',t?.purpose,{required:true})+
      area('acceptance','要交回的结果',t?.acceptance,{required:true})+(t?'':newAssignees(ctx))+
      planning.taskFields(ctx,t)+
      dependencies,'保存工作',(f,values)=>{
        f.depends_on=values.getAll('depends_on');
        planning.taskValues(ctx,f);
        if(!t){
          const ids=[...new Set([f.assignee_id,...values.getAll('assignee_ids')].filter(Boolean))];
          if(ids.length>64)throw Error('一次最多分配给 64 位成员。');
          delete f.assignee_ids;
          if(ids.length>1){
            delete f.assignee_id;
            return commit({op:'task_batch_create',project_id:p.id,...f,assignee_ids:ids});
          }
          f.assignee_id=ids[0]||null;
        }
        return commit(t?{op:'task_update',task_id:t.id,expected_version:t.version,...f}:
          {op:'task_create',project_id:p.id,...f});
      });
  }
  function progressForm(t,complete) {
    const status=complete?'done':t.status;
    const form=showDialog(complete?'交付工作':'更新公开进展',
      `<p>${esc(t.title)} · 这里的内容团队可见</p>
        <label>状态<select name="status" data-no-draft>${Object.entries(statuses).map(([k,v])=>selectOption(k,v,k===status)).join('')}</select></label>`+
      area('progress','当前进展',t.progress)+area('result','实际成果或链接',t.result,{placeholder:'接手人可以根据什么继续？'})+
      area('blocked_reason','实际卡点',t.blocked_reason,{placeholder:'已经解决时清空。前置依赖单独显示。'})+
      area('help_needed','需要什么协助',t.help_needed),complete?'提交并完成':'保存进展',
      f=>{
        // A textarea normalizes CRLF. Preserve the original author when a
        // member only confirms delivery of text supplied by someone else.
        for(const key of ['progress','result','blocked_reason','help_needed']){
          if(f[key]===(t[key]||'').replace(/\r\n?/g,'\n').trim())delete f[key];
        }
        return commit({op:'task_update',task_id:t.id,expected_version:t.version,...f});
      });
    if(ctx.waits(t).length){
      const select=form.querySelector('[name=status]');
      for(const option of select.options)option.disabled=option.value!=='todo'&&option.value!==t.status;
      select.after('前置工作尚未完成，可更新文字，暂不能开工或交付。');
    }
    if(complete)form.querySelector('[name="result"]').focus();
  }
  function taskDetail(t) {
    const c=ctx;
    const deps=t.depends_on.map(id=>{
      const prev=c.byId.get(id);
      return prev?button('task',prev.title+' · '+statuses[prev.status],'sm',id):'前置工作暂不可见';
    }).join(' ');
    const source=(label,key)=>{
      const name=t[key+'_name'],via=t[key+'_via'];
      return label+(name&&via?' · '+esc(name)+(via==='ai'?' 委托的 AI':' 本人'):'');
    };
    const lines=[['板块',planning.hasBoards(c)?planning.boardName(c,t):''],['用途',t.purpose],['交付要求',t.acceptance],[source('公开进展','progress'),t.progress],
      ['实际卡点',t.blocked_reason],['需要协助',t.help_needed],[source('成果','result'),t.result]];
    const taskView=showDialog(t.title,`<div class="team-line"><span class="team-stage">${statuses[t.status]}</span>
      <b>${esc(c.name(t.assignee_id))}</b><span>${esc(labels[t.assignment])} · ${t.due_date?esc(t.due_date)+' 截止':'未约定日期'}</span></div>
      ${lines.filter(([,v])=>v).map(([k,v])=>`<section><h3>${k}</h3><p>${esc(v)}</p></section>`).join('')}
      ${planning.supported(c)?window.TeamOverview.details(c,t,U.todayStr()):deps?'<section><h3>前置工作</h3>'+deps+'</section>':''}
      ${sharing.task(c,t)}
      <div class="team-line">${planning.supported(c)?button('locate-task','在时间轴定位','sm',t.id):''}${button('edit-task','编辑工作','sm',t.id)}${button('assign','调整分配','sm',t.id)}</div>`,
      null,null,(c.canClaim(t)?button('claim','认领','',t.id):'')+button('progress','更新进展','primary',t.id));
    taskView.dataset.task=t.id;
  }

  async function commit(data) {
    if(busy)return;
    const savedEpoch=epoch;
    const valid=model.guard();
    const change={request_id:T.uuid(),...data};
    const original=pending.get(change.request_id);
    const labels={project_create:'新建项目',project_update:'项目调整',task_create:'新增工作',task_update:'更新工作',claim:'认领',assign:'分配',
      task_batch_create:'批量分配',board_create:'新建板块',board_update:'编辑板块',board_delete:'删除板块',
      phase_create:'新增阶段',phase_update:'调整阶段',phase_activate:'切换阶段',milestone_create:'新增里程碑',
      milestone_update:'调整里程碑',milestone_finish:'确认达成',milestone_reopen:'重开里程碑',
      decision_apply:'落实关键决定',material_create:'发布资料',material_update:'更新资料',workflow_use:'选用流程',workflow_outcome:'交回结果'};
    const title=change.title||change.name||ctx?.byId.get(change.task_id)?.title||ctx?.data.materials?.find(m=>m.id===change.material_id)?.title||
      ctx?.data.phases?.find(p=>p.id===change.phase_id)?.title||ctx?.data.milestones?.find(m=>m.id===change.milestone_id)?.title;
    const operation=original||{epoch:savedEpoch,data:change,projectId,
      project:change.op==='project_create'?'':ctx?.project?.title,
      label:[labels[change.op],title].filter(Boolean).join(' · ')};
    busy=true;
    root().setAttribute('aria-busy','true');
    try {
      let result,failure;
      try{result=await T.change(savedEpoch,change);}
      catch(error){failure=error;}
      if(!T.isCurrent(savedEpoch)){
        if(valid()&&!T.session){close();entrance(T.message(failure));}
        return;
      }
      // Only the desktop login owns delivery tracking. Changing the active
      // page must not hide a failed write or resurrect a confirmed one.
      const uncertain=['offline','unavailable'].includes(failure?.code);
      if(uncertain)pending.set(change.request_id,{...operation,reason:T.message(failure)});
      else if(!failure||failure.code==='conflict')pending.delete(change.request_id);
      if(!valid()){
        if(model.active()&&!dialog)await App.renderView('team');
        return;
      }
      if(failure){
        const msg=T.message(failure);
        if(failure.code==='conflict'){
          close();
          await T.refresh();
          if(!valid()||!T.isCurrent(savedEpoch)||!T.data)return;
          if(original)projectId=original.projectId;
          const latest=T.context(T.data,projectId);
          const task=latest.byId.get(data.task_id);
          const dates=task&&planning.supported(latest)?` · 预计完成 ${task.planned_end||'未定'} · 截止 ${task.due_date||'未定'}`:'';
          notice=planning.conflict(latest,data)||msg+(task?'。当前归属　'+latest.name(task.assignee_id)+dates:'');
          paint();
          return;
        }
        if(uncertain){
          close();
          // The cause belongs to this request, including after switching projects.
          notice='';
          await App.renderView('team');
          return;
        }
        throw failure;
      }
      close();
      if(original)projectId=original.projectId;
      if(data.op==='project_create'){ projectId=result.project_id; tab='next'; }
      if(['task_create','task_batch_create','assign'].includes(data.op))tab='all';
      if(['task_create','task_batch_create'].includes(data.op))overview.boardFilters={};
      if(data.op==='claim')tab='next';
      if(data.op==='phase_create'||data.op==='phase_activate')overview.phase=result.phase_id;
      if(data.op==='milestone_create'||data.op==='milestone_finish'||data.op==='milestone_reopen')overview.milestone=result.milestone_id;
      notice=data.op==='task_batch_create'?'已分别创建 '+result.task_ids.length+' 条独立任务。':data.kind==='decision'?'已发布关键决定。发布本身不会调整任务或阶段。'+
        (Array.isArray(ctx?.data.decision_actions)?'项目负责人可打开这版资料，预览并落实到选中的工作。':'当前服务仅保存决定资料，请核对后续工作。'):
        ({decision_apply:'已落实关键决定，所选要求已一并更新。可在最近落实的决定中核对前后差异。',project_create:'已创建团队项目',claim:'已认领，已列入我负责的工作',assign:'已更新分配',task_create:'已新增工作',material_create:'已发布资料，团队成员可以查看。',material_update:'已保留旧版本并发布新版。',workflow_use:'已登记所选流程版本。实际执行后，请在资料与交接里交回使用结果。',workflow_outcome:'使用结果已记录，可按当时的版本核对。'})[data.op]||'已保存团队更新';
      await App.renderView('team');
    } finally {busy=false;root().removeAttribute('aria-busy');}
  }
  async function onClick(e) {
    const b=e.target.closest('button[data-team],button[data-overview]');
    const menu=root().querySelector('.team-more[open]');
    if(menu&&(b||!menu.contains(e.target)))menu.open=false;
    if(!b||!model.active()||busy)return;
    if(b.dataset.overview&&ctx&&planning.supported(ctx)){
      if(window.TeamOverview.change(overview,b,U.todayStr())){
        const area=b.closest('.to-tools,.to-filters,.to-focus,.to-scroll,.to-summary');
        const selector=area?'.'+area.classList[0]:'';
        paint();
        const replacement=[...root().querySelectorAll(selector+' button[data-overview]')].find(el=>
          el.dataset.overview===b.dataset.overview&&el.dataset.id===b.dataset.id);
        replacement?.focus({preventScroll:true});
      }
      return;
    }
    const {team:op,id}=b.dataset;
    const t=ctx?.byId.get(id);
    try {
      switch(op){
        case 'close':close();break;
        case 'back':++signin;entrance();break;
        case 'cancel':
          ++signin;attempting=false;await T.cancel();if(model.active())entrance();break;
        case 'reload':await App.renderView('team');break;
        case 'logout':{
          const valid=model.guard();
          loginServer='';
          ++signin;attempting=false;
          const request=T.logout();
          replace('<div role="status" class="team-empty">正在退出团队…</div>');
          try{
            const out=await request;
            if(valid())entrance(out&&!out.remote_revoked?'已从本机退出。服务端注销未确认，请在论坛核对该设备的授权。':'');
          }catch(err){if(valid())entrance(T.message(err));}
          break;
        }
        case 'dismiss':
          if(id){pending.delete(id);notice='已放弃这次本机重试。已送达的修改不会撤回。';}
          else notice='';
          paint();break;
        case 'retry-info':{
          const item=pending.get(id);
          if(item&&T.isCurrent(item.epoch))showDialog('尚未确认送达',`
            <p>${esc(item.reason)}</p>
            ${item.project?`<p>原项目　${esc(item.project)}</p>`:''}
            <p>${esc(item.label)}</p>
            ${item.data.upload_id?'<p>文件选择后仅暂存 30 分钟，超时请先核对该项目是否已有相同附件。</p>':''}
            <p>重试会沿用原请求编号。仅本次登录和程序内保留，放弃重试不会撤回已送达的修改。</p>`);
          break;
        }
        case 'retry':{
          const item=pending.get(id);
          if(item&&T.isCurrent(item.epoch))await commit(item.data);
          break;
        }
        case 'tab':tab=id;paint();break;
        case 'goal':goals(ctx);break;
        case 'attention':attention(ctx);break;
        case 'attention-phase':case 'attention-milestone':{
          close();
          if(!ctx?.project||!planning.supported(ctx))break;
          const phase=op==='attention-phase';
          Object.assign(overview,{phase:phase?id:null,milestone:phase?null:id,member:null,unscheduled:false});
          navigate('schedule');
          root().querySelector(phase?'.to-phase':'.to-focus')?.scrollIntoView({block:'nearest'});
          break;
        }
        case 'home':
          if(overview.page&&overview.page!=='home')navigate('home');
          break;
        case 'schedule':
          if(planning.supported(ctx)&&overview.page!=='schedule')navigate('schedule');
          break;
        case 'open-board':case 'filter-board':
          if(!planning.hasBoards(ctx))break;
          if(op==='open-board'){
            overview.fromStrip={id,filters:overview.boardFilters||{},position:overview.positions?.board};
            overview.boardFilters={board:id};
            if(overview.positions)delete overview.positions.board;
            navigate('board',()=>root().querySelector('[data-board-filter=board]'));
          }else{
            overview.boardFilters.board=id;
            paint();
            root().querySelector('[data-board-filter=board]')?.focus({preventScroll:true});
          }
          break;
        case 'toggle-board':
          if(ctx?.project&&planning.hasBoards(ctx)&&overview.page!=='board')navigate('board');
          break;
        case 'reset-board':overview.boardFilters={};paint();break;
        case 'delete-board':{
          if(!ctx?.project||!planning.hasBoards(ctx)||ctx.project.owner_id!==ctx.data.me.id)break;
          const board=ctx.data.boards.find(row=>row.id===id&&row.project_id===projectId&&!row.deleted);
          if(!board)break;
          const saved=epoch,valid=model.guard();
          const ok=await window.Dialog.confirm({title:'删除板块',message:'删除「'+board.name+'」后，已有任务保留历史归属，无法再将其他任务移入。',okText:'删除板块',danger:true});
          if(ok&&valid()&&T.isCurrent(saved)&&projectId===board.project_id){
            await commit({op:'board_delete',board_id:id,expected_version:board.version});
          }
          break;
        }
        case 'jump-work':{
          if(overview.page!=='home')navigate('home');
          const active=root().querySelector('.team-tabs [aria-pressed=true]');
          active?.scrollIntoView({block:'start'});
          active?.focus({preventScroll:true});
          break;
        }
        case 'new-project':projectForm(false);break;
        case 'edit-project':if(ctx?.project.owner_id===ctx.data.me.id)projectForm(true);break;
        case 'new-task':taskForm();break;
        case 'task':if(t)taskDetail(t);break;
        case 'locate-task':{
          if(!t||!planning.supported(ctx))break;
          close();
          const current=ctx.byId.get(id);
          if(!current)break;
          const {planned_start:start,planned_end:end,due_date:due}=current;
          const today=U.todayStr();
          overview.view='timeline';
          overview.anchor=start&&end&&start<=today&&today<=end?today:start||end||due||today;
          if(overview.member!==(current.assignee_id||''))overview.member=null;
          if(overview.milestone!==current.milestone_id)overview.milestone=null;
          if(start||end)overview.unscheduled=false;
          if(overview.page!=='schedule')navigate('schedule');
          else paint();
          const row=[...root().querySelectorAll('.to-row-link[data-team=task]')].find(el=>el.dataset.id===id);
          row?.scrollIntoView({block:'center',inline:'nearest'});
          row?.focus({preventScroll:true});
          break;
        }
        case 'edit-task':if(t)taskForm(t);break;
        case 'assign':
          if(t)showDialog('调整分配',`<p>${esc(t.title)}</p>`+members(t.assignee_id),'确认分配',
            f=>commit({op:'assign',task_id:id,expected_version:t.version,assignee_id:f.assignee_id||null}));
          break;
        case 'progress':if(t)progressForm(t,false);break;
        case 'complete':if(t&&!ctx.waits(t).length)progressForm(t,true);break;
        case 'reopen-task':if(t?.status==='done')await commit({op:'task_update',task_id:id,expected_version:t.version,status:'todo'});break;
        case 'claim':if(t&&ctx.canClaim(t))await commit({op:'claim',task_id:id,expected_version:t.version});break;
        case 'start':if(t&&!ctx.blocked(t))await commit({op:'task_update',task_id:id,expected_version:t.version,status:'doing'});break;
        default:if(ctx&&!planning.action(ctx,op,id))await sharing.action(op,id,b);
      }
    } catch(err) {
      if(model.active())U.toast(T.message(err));
    }
  }

  function offline(err) {
    close();
    ctx=null;
    if(!T.session){entrance(T.message(err));return;}
    replace(`<section class="team-intro"><h2>暂时无法读取团队</h2>
      ${warning(notice||T.message(err))}<p>个人待办、项目和笔记仍可使用。</p>
      ${pending.size?'<p>有 '+pending.size+' 次团队更新尚未确认。重连后请核对，退出账号或关闭程序会清除本机暂存。</p>':''}
      <div class="team-line">${button('reload','重新连接','primary')}${button('logout','退出团队账号')}</div></section>`);
  }
  function poll() {
    clearTimeout(timer);
    if(!model.active()||!T.session)return;
    timer=setTimeout(async()=>{
      if(!model.active())return;
      if(!busy&&!document.hidden){
        const valid=model.guard();
        try {
          const before=T.data;
          const next=await T.refresh();
          if(valid()&&next&&!dialog&&(overview.today!==U.todayStr()||JSON.stringify(next)!==JSON.stringify(before)))paint();
          if(valid()&&!T.session)entrance();
        }catch(error){
          if(valid()&&dialog?.dataset.editing&&T.isCurrent(epoch)){
            const warning=dialog.querySelector('[role=alert]');
            warning.textContent=T.message(error)+'。输入仍在本窗口中，重连后请核对再提交。';
            warning.hidden=false;
          }else if(valid())offline(error);
        }
      }
      poll();
    },15000);
  }
  function init() {
    root().onclick=onClick;
    window.TeamPersonal?.init();
    T.subscribe(({session})=>{
      if(epoch&&session?.epoch!==epoch)clear();
    });
  }
  function leave() {
    clearTimeout(timer);
    close();
    ++signin;
    if(attempting){attempting=false;T.cancel().catch(()=>{});}
    planning.releaseBoard();
    root().replaceChildren();
  }
  async function render(current=model.begin()) {
    if(attempting)return true;
    if(!root().childElementCount)replace('<div class="team-empty" role="status">正在核对团队…</div>');
    try {
      const data=await T.refresh();
      if(!current())return false;
      if(!data)entrance();
      else if(!dialog)paint();
    }catch(err){if(current())offline(err);}
    if(current())poll();
    return current();
  }
  async function locate(pid,id=null) {
    const wanted=T.session?.epoch;
    if(!wanted)return;
    projectId=pid;
    tab='all';
    if(!await App.switchView('team')||!T.isCurrent(wanted)||ctx?.project?.id!==pid)return;
    if(id&&ctx.byId.has(id))taskDetail(ctx.byId.get(id));
  }
  return {init,render,leave,locate,prefillAddress};
});
