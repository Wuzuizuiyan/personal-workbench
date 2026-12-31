/* Shared handoff is separate from the member's private plan. Nothing in team
 * text becomes a link, executable instruction, command or input to a plugin. */
window.TeamMaterials = h => {
  const {T,esc,button,selectOption,field,area,showDialog,commit,time}=h;
  const decisions=window.TeamDecisions(h,detail);
  const kinds={handoff:'交接说明',result:'工作成果',decision:'关键决定',resource:'参考资料',workflow:'工作流',attachment:'文件附件'};
  const scopes={read:'查看项目、任务、文字资料和动态',files:'下载附件，配合发布权限可上传',materials:'发布资料、更新本人首发资料、选用流程及交回结果',progress:'更新我负责的任务进展和成果',complete:'完成或重新打开我负责的任务'};
  const extended={
    assign:'认领、分派、改派和解除已有任务的分配',
    tasks:'创建任务、批量分配、编辑任务要求、排期、依赖、板块和卡点。配合进展或完成权限，可更新全项目对应字段；配合完成权限还可开工。',
    manage:'仅项目负责人有效。维护项目、板块、阶段和里程碑，落实决定。配合资料权限可更新他人发布的资料。'
  };
  const labels={title:'标题',body:'内容',url:'公开链接',scenario:'适用场景',inputs:'所需输入',outputs:'应交回',filename:'文件',sha256:'文件摘要',flagged:'可用性'};
  const actor=(name,via)=>esc(name)+(via==='ai'?' 委托的 AI':' 本人');
  const enabled=c=>Array.isArray(c?.data.materials)&&Array.isArray(c.data.uses)&&Array.isArray(c.data.delegations);
  const entries=c=>(c.data.materials||[]).filter(m=>m.project_id===c.project.id);
  const uses=c=>(c.data.uses||[]).filter(u=>u.project_id===c.project.id);
  const grants=c=>(c.data.delegations||[]).filter(g=>g.project_id===c.project.id);
  const active=g=>!g.revoked&&Date.parse(g.expires_at)>Date.now();
  const pick=(c,id)=>entries(c).find(m=>m.id===id);
  const target=(c,t)=>t?(c.byId.get(t)?.title||'原任务暂无信息'):'整个项目';
  const attr=(name,html)=>html?`<section><h3>${esc(name)}</h3><p>${html}</p></section>`:'';
  const flag=m=>m.flagged?'<span class="tm-flag">不可用 · 请核对</span>':'';
  const when=at=>new Date(at).toLocaleString('zh-CN',{hour12:false});
  const validity=at=>Date.parse(at)===Date.UTC(9999,11,31)?'无固定期限':'有效至 '+esc(when(at));
  const warn=msg=>`<div class="tm-hint">${esc(msg)}</div>`;
  const size=bytes=>bytes<1024?bytes+' B':bytes<1048576?(bytes/1024).toFixed(1)+' KiB':(bytes/1048576).toFixed(2)+' MiB';
  const version=m=>'第 '+m.version+' 版';
  const owned=(c,m)=>m.author_id===c.data.me.id||c.project.owner_id===c.data.me.id;
  const scoped=(view,id)=>{view.dataset.scope=id||'';return view;};
  const scope=()=>h.dialog?.dataset.scope||'';
  const available=c=>uses(c).filter(u=>u.actor_id===c.data.me.id&&!u.outcome);
  function toolbar(c){
    if(!enabled(c))return '<p class="tm-hint">当前服务未提供共享资料和项目委托。请联系管理员核对团队服务版本。</p>';
    const m=entries(c), count=available(c).length, grantCount=grants(c).filter(active).length;
    return `<section class="tm-toolbar">
      <div class="team-line">${button('materials','资料与交接 · '+m.length,'sm ghost')}${decisions.toolbar(c)}
        ${count?`<span class="tm-flag">${count} 次待交回</span>`:''}
      </div><div class="team-line">${button('delegations','我的 AI 授权'+(grantCount?' · '+grantCount:''),'ghost sm')}</div>
    </section>`;
  }
  function task(c,t){
    const fact=t.status==='done'&&t.completed_by?`<p>完成记录　${actor(c.name(t.completed_by),t.completed_via)} · ${esc(when(t.done_at))}</p>`:'';
    if(!enabled(c))return fact;
    const own=entries(c).filter(m=>m.task_id===t.id);
    const upstream=entries(c).filter(m=>t.depends_on.includes(m.task_id));
    const waiting=available(c).filter(u=>u.task_id===t.id);
    return fact+`<section class="tm-task"><div class="team-line">${button('materials','资料与交接','sm',t.id)}
      <span>本任务 ${own.length} 份 · 前置工作 ${upstream.length} 份</span></div>
      ${decisions.task(c,t)}
      ${[...own,...upstream].slice(0,3).map(m=>card(c,m)).join('')}
      ${waiting.length?warn('你选用的 '+waiting.length+' 份流程尚未填写使用结果。'):''}
    </section>`;
  }
  function card(c,m){
    return `<button type="button" class="tm-card" data-team="material" data-id="${esc(m.id)}">
      <span class="tm-meta">${esc(kinds[m.kind])} · ${version(m)} ${flag(m)}</span>
      <strong>${esc(m.title)}</strong>
      <span class="tm-preview">${esc(m.scenario||m.body||m.filename||m.url)}</span>
      <small>${actor(m.actor_name,m.via)} · ${esc(time(m.updated_at))} · ${esc(target(c,m.task_id))}</small>
    </button>`;
  }
  function adoption(c,u){
    const m=pick(c,u.material_id),old=m?.version!==u.material_version;
    return `<article class="tm-use"><h3>${esc(u.material_title||m?.title||'已选流程')} · 第 ${esc(u.material_version)} 版</h3>
      <small>${actor(u.actor_name,u.via)}选用 · ${esc(target(c,u.task_id))} · ${esc(time(u.at))}</small>
      ${u.outcome?`<p>${esc(u.outcome)}</p><small>${actor(u.outcome_actor_name||u.actor_name,u.outcome_via)}交回 · ${esc(time(u.outcome_at))}</small>`:'<p>已选用，尚未交回实际结果。</p>'}
      <div class="team-line">${m?button('used-version',old?'核对所用版本与新版':'查看所用版本','sm ghost',u.id):''}
      ${!u.outcome&&c.data.me.id===u.actor_id?button('workflow-outcome','交回使用结果','sm',u.id):''}</div></article>`;
  }
  function list(scopeId=''){
    const c=h.current,t=c.byId.get(scopeId);
    const body=`<p>${entries(c).filter(m=>m.kind==='workflow').length} 份工作流 · ${available(c).length} 次选用待交回结果</p>
      <div class="team-line tm-filters">
        <label>归属<select data-no-draft name="filter_task">${selectOption('','整个项目及所有工作',!t)}
          ${c.tasks.map(row=>selectOption(row.id,row.title,t?.id===row.id)).join('')}</select></label>
        <label>内容<select data-no-draft name="filter_kind">${selectOption('','全部资料',true)}
          ${Object.entries(kinds).map(([key,v])=>selectOption(key,v,false)).join('')}</select></label></div>
        <div class="tm-sections"></div>`;
    const view=scoped(showDialog('资料与交接',body,null,null,button('new-material','发布资料','primary')),scopeId);
    view.classList.add('tm-wide');
    const taskFilter=view.querySelector('[name=filter_task]'),kindFilter=view.querySelector('[name=filter_kind]');
    const render=()=>{
      const task=c.byId.get(taskFilter.value);
      view.dataset.scope=task?.id||'';
      const selected=entries(c).filter(m=>!kindFilter.value||m.kind===kindFilter.value);
      const blocks=[];
      const group=(label,rows,fold=false)=>{
        if(!rows.length)return;
        const cards=`<div class="tm-list">${rows.map(m=>card(c,m)).join('')}</div>`;
        blocks.push(fold?`<details><summary>${esc(label)} · ${rows.length}</summary>${cards}</details>`:
          `<section><h3>${esc(label)} · ${rows.length}</h3>${cards}</section>`);
      };
      const records=uses(c).filter(u=>!task||u.task_id===task.id).sort((a,b)=>Number(!!a.outcome)-Number(!!b.outcome));
      if(records.length&&(!kindFilter.value||kindFilter.value==='workflow')){
        blocks.push(`<section><h3>流程使用与结果</h3>${records.map(u=>adoption(c,u)).join('')}</section>`);
      }
      if(task){
        group('本任务',selected.filter(m=>m.task_id===task.id));
        group('来自前置工作',selected.filter(m=>task.depends_on.includes(m.task_id)));
        group('本项目共用',selected.filter(m=>!m.task_id));
        group('其他工作中的资料',selected.filter(m=>m.task_id&&m.task_id!==task.id&&!task.depends_on.includes(m.task_id)),true);
      }else group('团队资料',selected);
      view.querySelector('.tm-sections').innerHTML=blocks.join('')||'<p>还没有这类资料。可补充交接说明、决定依据、成果、附件或共用工作流。</p>';
    };
    taskFilter.onchange=kindFilter.onchange=render;
    render();
  }
  function editor(m=null){
    const c=h.current,id=scope();
    let upload=null;
    const body=(m?`<p>${esc(kinds[m.kind])} · ${esc(target(c,m.task_id))} · 以${version(m)}为基础</p>`:
      `<div class="team-line tm-filters"><label>资料类型<select name="kind" data-no-draft>${Object.entries(kinds).map(([k,v])=>selectOption(k,v,k==='handoff')).join('')}</select></label>
      <label>归属<select name="task_id" data-no-draft>${selectOption('','整个项目',!id)}${c.tasks.map(t=>selectOption(t.id,t.title,t.id===id)).join('')}</select></label></div>`)+
      field('title','<span data-tm-title>标题</span>',m?.title,240)+
      `<div class="tm-flow" hidden>${area('scenario','适用场景',m?.scenario,{max:4000})}${area('inputs','开始前要准备什么',m?.inputs,{max:4000})}${area('outputs','执行后要交回什么',m?.outputs,{max:4000})}</div>`+
      area('body','<span data-tm-body>交接内容</span>',m?.body,{rows:4,max:4000})+
      `<label>相关链接（选填）<input name="url" data-no-draft type="url" maxlength="4000" placeholder="https://" value="${esc(m?.url)}"></label>
      <div class="tm-attachment" hidden><div class="team-line">${button('pick-attachment',m?'更换文件':'选择文件','sm')}<span>单个文件最多 4 MiB</span></div>
      <p>选择后在本机暂存 30 分钟，未确认附件合计最多 32 MiB。退出账号、切换成员或重启程序后要重新选择。</p>
      <p data-tm-file>${m?.filename?'沿用 '+esc(m.filename)+' · '+size(m.size):'尚未选择文件'}</p></div>`+
      (m?`<label class="team-check"><input name="flagged" type="checkbox" data-no-draft ${m.flagged?'checked':''}>标记为不可用（如链接失效或缺少访问权限）</label>`:'')+
      '<p>所有团队成员可见，旧版本会保留。请检查是否含有个人笔记、密钥或本机路径。</p>';
    const view=scoped(showDialog(m?'发布新版本':'发布团队资料',body,m?'发布新版':'发布到团队',(f,values)=>{
      const kind=m?.kind||f.kind;
      if(kind!=='attachment'&&!f.body&&!f.url)throw Error('请写下接手需要的内容，或填写可共享的链接。');
      if(f.url){
        let link;
        try{link=new URL(f.url);}catch{}
        if(!link||!['https:','http:'].includes(link.protocol)||link.username||link.password||/\s|\\/.test(f.url))
          throw Error('只能分享不含登录凭据的 HTTP 或 HTTPS 链接。');
      }
      const data={title:f.title,body:f.body,url:f.url};
      if(kind==='workflow')Object.assign(data,{scenario:f.scenario,inputs:f.inputs,outputs:f.outputs});
      if(kind==='attachment'){
        if(!upload&&!m)throw Error('请先选择要共享的文件。');
        if(upload)data.upload_id=upload.upload_id;
      }
      if(m)return commit({op:'material_update',material_id:m.id,expected_version:m.version,flagged:values.has('flagged'),...data});
      return commit({op:'material_create',project_id:c.project.id,task_id:f.task_id||null,kind,...data});
    }),id);
    const controls=view.querySelector('form').elements;
    const render=()=>{
      const kind=m?.kind||controls.kind.value;
      view.querySelector('[data-tm-title]').textContent=kind==='decision'?'决定的结论':'标题';
      view.querySelector('[data-tm-body]').textContent=({decision:'依据与影响',workflow:'具体操作步骤',handoff:'已完成什么、剩余工作和注意事项',result:'实际交回的内容',attachment:'文件用途（选填）'})[kind]||'内容或用途';
      controls.body.required=['workflow','decision'].includes(kind);
      view.querySelector('.tm-flow').hidden=kind!=='workflow';
      for(const k of ['scenario','inputs','outputs'])controls[k].required=kind==='workflow';
      view.querySelector('.tm-attachment').hidden=kind!=='attachment';
    };
    if(!m)controls.kind.onchange=render;
    view.querySelector('[data-team="pick-attachment"]').onclick=async e=>{
      e.stopPropagation();
      try{
        upload=await h.request('pick_attachment',{});
        view.querySelector('[data-tm-file]').textContent=upload.filename+' · '+size(upload.size)+'\nSHA-256 '+upload.sha256;
      }catch(error){if(error?.code!=='cancelled')problem(view,T.message(error));}
    };
    render();
  }
  function problem(view,text){
    const area=view.querySelector('[role=alert]');
    area.hidden=false;
    area.textContent=text;
  }

  function value(m,key){
    if(key==='flagged')return m.flagged?'标记为不可用':'未标记';
    return m[key]||'（空）';
  }
  function comparison(a,b){
    const keys=Object.keys(labels).filter(k=>a[k]!==b[k]);
    return `<section class="tm-diff"><h3>${version(a)}与${version(b)}的差异</h3>${keys.map(k=>
      `<article><b>${labels[k]}</b><div class="tm-pair">
        <div><small>${version(a)}</small><p>${esc(value(a,k))}</p></div>
        <div><small>${version(b)}</small><p>${esc(value(b,k))}</p></div>
      </div></article>`).join('')||'<p>资料字段相同。可按各版的来源和时间进一步核对。</p>'}</section>`;
  }
  const fetchMaterial=async(id,v)=>(await h.request('material',{material_id:id,version:v})).material;
  async function detail(m,v=m.version,scopeId=scope()){
    const c=h.current;
    const old=v!==m.version;
    const selected=old?await fetchMaterial(m.id,v):m;
    const compare=old?comparison(selected,m):'';
    const rows=uses(c).filter(u=>u.material_id===m.id);
    const versions=Array.from({length:Math.min(m.version,250)},(_,i)=>m.version-i);
    if(!versions.includes(v))versions.push(v);
    const select=m.version>1?`<div class="team-line"><label>查看版本<select data-no-draft name="version">
      ${versions.map(rev=>selectOption(rev,'第 '+rev+' 版'+(rev===m.version?' · 最新':'（与最新比较）'),rev===v)).join('')}
      </select></label>${!old?button('previous-version','比较上一版','sm',m.id):button('latest-version','回到最新版','sm',m.id)}
      ${m.version>250?`<label>按编号查看<input data-no-draft type="number" name="version_number" min="1" max="${m.version}" value="${v}"></label>`:''}
      </div>`:'';
    const body=`<div class="team-line"><span class="team-stage">${esc(kinds[selected.kind])} · ${version(selected)}</span>${flag(selected)}
        <span>${actor(selected.actor_name,selected.via)} · ${esc(when(selected.updated_at))}</span></div>
        <p>${esc(target(c,m.task_id))} · 首发人 ${esc(c.name(m.author_id))}</p>${select}
        ${m.flagged||selected.flagged?warn('成员已标记资料不可用。请先核对访问权限或与发布人确认替代资料。'):''}
        ${compare}
        ${attr('适用场景',esc(selected.scenario))}${attr('所需输入',esc(selected.inputs))}
        ${attr(({workflow:'操作步骤',decision:'决定依据',handoff:'交接说明',result:'交付内容'})[m.kind]||'内容',esc(selected.body))}
        ${decisions.material(c,selected,m)}
        ${attr('需交回的结果',esc(selected.outputs))}
        ${attr('链接 · 请核对来源后自行访问',esc(selected.url))}
        ${selected.kind==='attachment'?`<section class="tm-file"><h3>${esc(selected.filename)} · ${size(selected.size)}</h3>
          <p>SHA-256 ${esc(selected.sha256)}</p>
          <p>只保存经校验的版本。打开文件前请自行确认来源。</p>
          ${button('download-attachment','另存附件','primary sm',m.id)}</section>`:''}
        ${m.kind==='workflow'?`<section><div class="team-line">${button('use-workflow','选用这一版','primary sm',m.id)}
          <span>仅记录使用的版本，不自动执行。</span></div>
          ${rows.map(u=>adoption(c,u)).join('')}</section>`:''}`;
    const view=scoped(showDialog(selected.title,body,null,null,
      button('materials','资料列表','ghost',scopeId)+(!old&&owned(c,m)?button('edit-material','发布新版','',m.id):'')),scopeId);
    view.classList.add('tm-wide');
    view.dataset.version=String(v);
    view.dataset.materialTitle=selected.title;
    for(const el of view.querySelectorAll('[name="version"],[name="version_number"]')){
      el.onchange=async()=>{
        if(!el.checkValidity())return;
        const chosen=Number(el.value);
        el.value=String(v);
        try{await detail(m,chosen,scopeId);}
        catch(error){if(h.dialog===view)problem(view,T.message(error));}
      };
    }
  }
  function use(m){
    const c=h.current,task=scope(),v=Number(h.dialog.dataset.version);
    const options=c.tasks.map(t=>selectOption(t.id,t.title,t.id===task)).join('');
    if(!options)throw Error('请先建立本项目内的工作，再为它选用流程。');
    const body=`<p>${esc(h.dialog.dataset.materialTitle||m.title)} · 第 ${v} 版${v<m.version?'（旧版）':''}</p>
       <label>用于哪项工作<select name="task_id" required data-no-draft>
       ${selectOption('','请选择工作',!task)}${options}</select></label>
       ${m.flagged?warn('该流程已标记为不可用。请先核对能否继续使用。'):''}
       <p>仅记录你选定的版本，不改动个人方法、任务状态或 AI 权限。实际执行后再交回结果。</p>`;
    showDialog('选用工作流',body,'确认选用',f=>commit({op:'workflow_use',task_id:f.task_id,material_id:m.id,material_version:v}));
  }
  function report(u){
    const c=h.current,m=pick(c,u.material_id);
    if(u.actor_id!==c.data.me.id||u.outcome)throw Error('只能补交自己选用且尚无结果的记录。');
    showDialog('交回使用结果',`<p>${esc(target(c,u.task_id))} · ${esc(u.material_title||m?.title)} · 第 ${u.material_version} 版</p>`+
      area('outcome','实际执行了什么？得到什么结果？','',{required:true,rows:5,max:4000})+
      '<p>提交后保留本次结果。可另发布新的成果资料补充后续变化。</p>',
      '交回结果',f=>commit({op:'workflow_outcome',use_id:u.id,outcome:f.outcome}));
  }
  function delegationList(){
    const c=h.current,all=grants(c),ongoing=all.filter(active),past=all.filter(g=>!active(g));
    const line=g=>`<article class="tm-use"><h3>${esc(g.label)}</h3>
      <small>${active(g)?validity(g.expires_at):'已撤销或过期'}</small>
      <p>${g.scopes.map(scope=>esc(scopes[scope]||extended[scope]||scope)).join('、')}</p>
      ${active(g)?`<div class="team-line">${button('agent-setup','查看本机接入参数','sm',g.id)}
      ${button('revoke-delegation','撤销授权','sm ghost',g.id)}</div>`:''}</article>`;
    showDialog('我的 AI 授权',`<p>${esc(c.project.title)} · 由你决定亲自完成，或让自己的 AI 协助。别人不能替你授权。</p>
      ${ongoing.map(line).join('')||'<p>当前项目没有生效的委托。你可以直接完成任务和交接。</p>'}
      ${past.length?`<details><summary>已失效 · ${past.length}</summary>${past.map(line).join('')}</details>`:''}`,
      null,null,button('new-delegation','授权我的 AI','primary'));
  }
  function delegationForm(){
    const c=h.current;
    const modern=Array.isArray(c.data.boards);
    const available=modern?{...scopes,read:'查看本项目、任务、排期、文字资料和动态',...extended}:scopes;
    const owner=c.data.me.id===c.project.owner_id;
    const body=`<p>仅限「${esc(c.project.title)}」，操作会标为「${esc(c.name(c.data.me.id))} 委托的 AI」。</p>
      ${field('label','便于辨认的名称','',80)}
      ${modern?button('all-scopes','一键全选当前项目操作权限','sm'):''}
      ${modern&&!owner?'<p>你不是项目负责人，全选仅勾选当前身份可用的权限。</p>':''}
      <div class="tm-checks">${Object.entries(available).map(([k,text])=>`<label class="team-check">
        <input data-no-draft type="checkbox" name="scopes" value="${k}" ${k==='read'?'checked disabled':k==='manage'&&!owner?'disabled':''}>${esc(text)}</label>`).join('')}</div>
      <p>授权跟随本次登录，${validity(T.session.expires_at)}。仅限本机接入。撤销授权或退出本次登录后，AI 将无法继续使用。</p>
      ${warn('请先确认你的外部 AI 客户端可以接触项目内容。不会改动它的配置，也不授予个人工作台访问权。')}`;
    const view=showDialog('为我的 AI 选择权限',body,'确认并生成接入参数',async(f,values)=>{
      try{
        const out=await h.request('delegate',{project_id:c.project.id,label:f.label,scopes:['read',...values.getAll('scopes').filter(v=>v!=='read')]},true);
        h.report('已签发项目授权，仍需在本机可信客户端中接入。');
        setup(out,out.grant);
      }catch(e){
        if(['offline','unavailable','delegation'].includes(e?.code)){
          view.querySelector('button[type=submit]').disabled=true;
          throw Error(T.message(e)+'。签发结果尚未确认。请先刷新授权清单，撤销无法使用的委托后再试。');
        }
        throw e;
      }
    });
    const all=view.querySelector('[data-team="all-scopes"]');
    if(all)all.onclick=()=>{
      for(const input of view.querySelectorAll('input[name=scopes]:enabled'))input.checked=true;
    };
  }
  function setup(out,g){
    const body=`<p>${esc(g.label)} · ${esc(h.current.project.title)} · ${validity(g.expires_at)}</p>
      <p>将下面的命令和两个独立参数填入本机可信客户端的标准输入输出 MCP 服务。程序需要与当前系统用户相同的身份。</p>
      <label>程序（command）<input readonly data-no-draft value="${esc(out.command)}"></label>
      <label>参数（args）<input readonly data-no-draft value="${esc(JSON.stringify(out.args))}"></label>
      <p>连接后先调用 team_snapshot，核对成员、项目和授权。只使用这个独立入口，不要一并授予个人 MCP 权限。</p>
      ${warn('同一系统用户下知道这些参数的本机进程也能使用此委托。仅交给你信任的客户端，不要发到团队资料中。')}`;
    const view=showDialog('连接自己的 AI',body,null,null,button('revoke-delegation','撤销授权','ghost',g.id));
    view.querySelectorAll('input[readonly]').forEach(el=>el.onfocus=()=>el.select());
  }
  async function action(op,id){
    const c=h.current,view=h.dialog;
    if(!enabled(c))return;
    const m=pick(c,id),u=uses(c).find(u=>u.id===id);
    try{
      switch(op){
        case 'apply-decision':case 'decision-record':case 'decision-source':await decisions.action(op,id,m);break;
        case 'materials':list(id);break;
        case 'new-material':editor();break;
        case 'material':if(m)await detail(m,m.version,scope()||view?.dataset.task||'');break;
        case 'edit-material':if(m&&owned(c,m))editor(m);break;
        case 'latest-version':if(m)await detail(m);break;
        case 'previous-version':if(m)await detail(m,m.version-1);break;
        case 'download-attachment':if(m){
          const file=await h.request('save_attachment',{material_id:id,version:Number(view.dataset.version)});
          if(file.saved){
            const msg=document.createElement('p');
            msg.setAttribute('role','status');
            msg.textContent='已核对摘要并保存第 '+view.dataset.version+' 版。';
            view.querySelector('.tm-file').append(msg);
          }
        }break;
        case 'use-workflow':if(m)use(m);break;
        case 'workflow-outcome':if(u)report(u);break;
        case 'used-version':if(u&&pick(c,u.material_id))await detail(pick(c,u.material_id),u.material_version,u.task_id);break;
        case 'delegations':delegationList();break;
        case 'new-delegation':delegationForm();break;
        case 'agent-setup':{
          const g=grants(c).find(g=>g.id===id&&active(g));
          if(g)setup(await h.request('delegation_setup',{delegation_id:id}),g);
          break;
        }
        case 'revoke-delegation':{
          const g=grants(c).find(g=>g.id===id);
          if(!g)return;
          await h.request('revoke',{delegation_id:id},true);
          h.report('已撤销授权。此前提交的资料和操作来源会保留。');
          delegationList();
          break;
        }
      }
    }catch(e){
      if(e?.code==='cancelled')return;
      if(view&&h.dialog===view)problem(view,T.message(e)+(op==='revoke-delegation'?'。服务端撤销尚未确认，请重连刷新并核对。':''));
      else throw e;
    }
  }
  return {toolbar,task,action};
};
