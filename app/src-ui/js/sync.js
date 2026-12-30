// Network and credentials stay in Rust. Only unsent merge text persists here.
window.WorkbenchSync = (() => {
  const types = {
    projects:'项目', boards:'板块', milestones:'里程碑', todos:'任务',
    quick_notes:'随手记', decisions:'待决定', report_sections:'报告段落',
    link_folders:'链接文件夹', links:'链接'
  };
  const fields = {
    title:'标题', name:'名称', note:'备注', content:'正文', context:'背景', description:'说明',
    status:'状态', done:'完成', done_at:'完成时间', done_date:'完成日期', deleted:'删除',
    start_date:'开始日期', due_date:'截止日期', target_date:'目标日期', date:'日期', color:'颜色',
    project_id:'项目', board_id:'板块', milestone_id:'里程碑', folder_id:'文件夹', parent_id:'上级',
    sort_order:'顺序', phase:'阶段', archived:'归档', manual_progress:'进度', resolution:'结论',
    source_note_id:'来源随手记', source_kind:'来源类型', source_ref:'来源说明', url:'链接地址',
    created_at:'创建时间', updated_at:'更新时间', created_date:'创建日期', decided_date:'决定日期',
    id:'记录编号', source:'来源', period_type:'报告周期', period_key:'报告日期'
  };
  const $ = id => U.$('replica-'+id);
  function el(tag,text,cls) {
    const item=document.createElement(tag);
    if (cls) item.className=cls;
    if (text!=null) item.textContent=text;
    return item;
  }
  function action(title,act,style='') {
    const item=el('button',title,('btn '+style).trim());
    item.type='button';
    item.dataset.sync=act;
    return item;
  }
  const row=(...elements)=>{
    const node=el('div',null,'replica-actions');
    node.append(...elements);
    return node;
  };
  function more(label,...nodes) {
    const d=el('details');
    d.append(el('summary',label),...nodes);
    return d;
  }
  function group(title) {
    const box=el('div',null,'replica-box card');
    box.append(el('h3',title));
    return box;
  }
  const note = text => el('p',text,'replica-note');
  let current, busy=false, polling=false, serial=0, loaded='', preview=null, feedback='';
  let reviewItems=[], initialized=false;
  const edits=new Map();
  const prefix=scope=>'workbench.merge.v1.'+scope+'.';
  const recordKey=item=>prefix(item.scope)+JSON.stringify([item.kind,item.id]);
  const mergeFields=['name','title','content','note','context','description'];
  function storageError(){
    feedback='无法读写本机合并草稿，请先复制未提交的文字。';
    $('alert').textContent=feedback;
    $('alert').hidden=false;
  }
  function persist(item){
    if(!item.scope)return;
    const key=recordKey(item), versions=edits.get(key);
    try{
      if(versions?.size)localStorage.setItem(key,JSON.stringify([...versions].map(([token,values])=>[token,[...values]])));
      else localStorage.removeItem(key);
    }catch{storageError();}
  }
  function restoreText(item){
    const key=recordKey(item);
    if(!item.scope || edits.has(key))return;
    try{
      const raw=localStorage.getItem(key);
      if(!raw)return;
      const versions=new Map();
      for(const [token,pairs] of JSON.parse(raw)){
        const values=new Map(pairs.filter(([field,text])=>mergeFields.includes(field) && typeof text==='string'));
        if(typeof token==='string' && values.size)versions.set(token,values);
      }
      if(versions.size)edits.set(key,versions);
    }catch{storageError();}
  }
  function removeResolved(scope,pending){
    if(!scope)return;
    try{
      for(let i=localStorage.length-1;i>=0;i--){
        const key=localStorage.key(i);
        if(key?.startsWith(prefix(scope)) && !pending.has(key))localStorage.removeItem(key);
      }
    }catch{storageError();}
  }

  function trackText(item,field,input,original) {
    const key=recordKey(item);
    input.value=edits.get(key)?.get(item.token)?.get(field) ?? original;
    input.addEventListener('input',()=>{
      if(!input.isConnected)return;
      let versions=edits.get(key);
      if(!versions)edits.set(key, versions=new Map());
      let values=versions.get(item.token);
      if(!values)versions.set(item.token, values=new Map());
      if(input.value===original)values.delete(field);
      else values.set(field,input.value);
      if(!values.size)versions.delete(item.token);
      if(!versions.size)edits.delete(key);
      persist(item);
    });
  }

  function previousText(item,container) {
    const versions=edits.get(recordKey(item));
    if(!versions)return;
    for(const [token,values] of versions) {
      if(item.token===token)continue;
      const text=[...values].map(([field,value])=>(fields[field]||field)+'\n'+value).join('\n\n');
      const old=more('版本已变化，查看上次未提交的文字',note('请重新核对后复制需要的内容。'),el('pre',text));
      old.className='replica-previous';
      const copy=action('复制旧稿','copy-old','sm');
      const clear=action('清空旧稿','clear-old','sm');
      clear.dataset.version=token;
      old.append(row(copy,clear));
      container.append(old);
    }
  }
  const inPanel=()=>App.view==='settings' && !$('panel').hidden;

  function identity(s){
    if (s.conflicts) return ['需核对 '+s.conflicts+' 项','warn'];
    if (s.phase==='local') return ['仅在本机保存','local'];
    if (s.phase==='preview') return ['等待确认','warn'];
    if (s.phase==='paused') return ['已暂停','warn'];
    if (s.error) return [s.blocked?'需检查连接':'同步未完成','warn'];
    if (s.phase==='initializing') return ['正在首次同步','working'];
    if (s.confirming) return ['等待回执','working'];
    if (s.pending) return ['待上传 '+s.pending+' 项','working'];
    return s.last ? ['已同步','ok'] : ['正在核对','working'];
  }

  function enrollment(){
    const box=group('连接自己的服务器');
    box.append(note('桌面可以离线编辑。配对后先核对两端的数据范围和数量，确认后才会上传本机内容。'));
    const form=el('form',null,'replica-form');
    form.autocomplete='off';
    function field(name,title,type,placeholder){
      const label=el('label',title);
      const input=el('input');
      input.id='replica-'+name;
      input.type=type;
      input.placeholder=placeholder;
      input.autocomplete=type==='password'?'new-password':'off';
      input.required=true;
      input.dataset.noDraft='';
      input.spellcheck=false;
      label.append(input);
      form.append(label);
      return input;
    }
    field('address','服务器地址','url','https://你的服务器地址').maxLength=512;
    field('name','本机名称','text','便于识别这台电脑').maxLength=64;
    field('ticket','一次性配对信息','password','粘贴服务器管理员签发的配对信息').maxLength=32768;
    const start=action('配对并预览','pair','primary');
    start.type='submit';
    form.append(row(start,action('取消','cancel')));
    form.onsubmit=e=>{e.preventDefault(); handle('pair');};
    box.append(form,note('请只连接你信任的服务器。配对会向它发送本机名称和新设备编号，并下载空间预览。'));
    return box;
  }

  // Keep both lists unselected. A source can be on either side of the pair.
  const chosenActions=new Map();
  function picker(title,rows){
    const label=el('label',title), select=el('select'), detail=el('pre');
    select.dataset.noDraft='';
    const option=(id,text)=>{
      const entry=el('option',text);
      entry.value=id;
      select.append(entry);
    };
    option('','请选择');
    for(const [id,[side,item]] of rows)option(id,side+' · '+item.title+' · '+id);
    select.onchange=()=>{
      const record=rows.get(select.value)?.[1];
      detail.hidden=!record;
      detail.textContent=record?Object.entries(record).map(([key,value])=>
        (fields[key]||key)+'　'+(value??'—')).join('\n'):'';
    };
    select.onchange();
    label.append(select);
    return {label,select,detail};
  }

  function candidates(box,v){
    const decisions=new Map(Object.entries(v.candidates?.decisions||{}));
    const todos=Object.entries(v.candidates?.todos||{});
    if(!decisions.size || !todos.length)return;
    const section=more('核对旧决定与行动任务的来源',
      note('只列出缺少明确关联的记录。先选决定，再核对同项目任务的编号和备注。可以跳过，未选中的记录仍分别保留。'));
    const decision=picker('原决定',decisions), task=el('div'), list=el('div');
    section.append(decision.label,decision.detail,task,list);
    function show(){
      list.replaceChildren();
      for(const [d,t] of chosenActions){
        const remove=el('button','取消关联','btn sm');
        remove.type='button';
        remove.onclick=()=>{if(!busy){chosenActions.delete(d);show();}};
        list.append(row(el('span',d+' → '+t),remove));
      }
    }
    decision.select.addEventListener('change',()=>{
      task.replaceChildren();
      const id=decision.select.value;
      if(!id)return;
      const project=decisions.get(id)[1].project_id;
      const choices=new Map(todos.filter(([, [,item]])=>item.project_id===project));
      if(!choices.size){task.append(note('同项目没有可选任务。'));return;}
      const todo=picker('行动任务',choices);
      const add=el('button','加入本次关联','btn sm');
      add.type='button';
      add.disabled=true;
      todo.select.addEventListener('change',()=>{add.disabled=!todo.select.value;});
      add.onclick=()=>{
        if(busy || !todo.select.value)return;
        for(const [d,t] of chosenActions)if(t===todo.select.value && d!==id){
          U.toast('这项任务已选给其他决定，请先取消原选择。');return;
        }
        chosenActions.set(id,todo.select.value);
        show();
        task.replaceChildren();
        decision.select.value='';
        decision.select.onchange();
      };
      task.append(todo.label,todo.detail,row(add),note('加入后仍需确认同步才会保存本机关联。'));
    });
    show();
    box.append(section);
  }

  function renderSources(v,waiting){
    const box=group('选择随手记的主关联');
    box.append(note('同一条随手记有多条历史决定。请逐条核对，其他决定将保留原文、结论和来源说明。'));
    for(const [id,group] of Object.entries(v.sources)){
      box.append(el('h4','随手记 · '+id));
      for(const {side,row} of group.notes)box.append(el('pre',side+' · '+row.content));
      const choices=new Map();
      for(const {side,row} of group.decisions){
        const previous=choices.get(row.id);
        choices.set(row.id,[previous?'两端':side,row]);
        box.append(more(side+' · '+row.title+' · '+row.id,
          el('pre',Object.entries(row).map(([k,value])=>(fields[k]||k)+'　'+(value??'—')).join('\n'))));
      }
      const select=picker('主关联',choices);
      select.select.dataset.source=id;
      box.append(select.label,select.detail);
    }
    box.append(row(action(waiting?'预览选择结果':'确认主关联',waiting?'stage-primary':'choose_primary','primary'),
      action('取消选择','cancel-primary')));
    return box;
  }

  function renderPreview(v){
    if(v.sources)return renderSources(v,true);
    const box=group('确认首次同步');
    const table=el('table',null,'replica-table');
    function line(titles,head=false){
      const r=el('tr');
      for(const text of titles) r.append(el(head?'th':'td',text));
      table.append(r);
    }
    line(['业务内容','本机','服务器'],true);
    for(const [key,title] of Object.entries(types)){
      line([title,v.local.counts[key]||0,v.remote.counts[key]||0]);
    }
    line(['合计',v.local.total,v.remote.total]);
    line(['其中已删除',v.local.deleted,v.remote.deleted]);
    box.append(el('p','本机新增 '+v.incoming+' 项，服务器新增 '+v.outgoing+' 项。相同 '+v.same+' 项，需核对 '+v.conflicts+' 项。'),table);
    if(v.same_labels)box.append(note('有 '+v.same_labels+' 项同名但编号不同，会分别保留。'));
    if(v.details?.length){
      const content=el('ul',null,'replica-preview-list');
      const section=more('查看变动清单',content);
      section.ontoggle=()=>{
        if(!section.open || content.childElementCount)return;
        const items=document.createDocumentFragment();
        for(const item of v.details){
          items.append(el('li',item.direction+' · '+types[item.kind]+' · '+item.label+(item.deleted?'（已删除）':'')));
        }
        content.append(items);
      };
      box.append(section);
    }
    if(v.primary)box.append(note('以下随手记和主决定将在确认后关联。其余历史决定保留来源说明，两端的关联改动将同步。'),el('pre',pairs(v.primary)));
    candidates(box,v);
    const links=v.local.file_links+v.remote.file_links;
    if(links){
      const list=el('ul',null,'replica-preview-list');
      for(const link of v.file_paths||[])list.append(el('li',link));
      box.append(more('含本机路径的链接共 '+links+' 条，点击核对',list));
    }
    box.append(note('范围包括历史记录、删除标记、备注、来源及链接地址，可能含有私人信息。不会上传链接指向的文件、插件、旧会话、设备设置或密钥。'),
      note('确认后先在本机创建并校验完整备份。两端的差异会保留待核对的草稿。'),
      row(action('确认并开始同步','confirm','primary'),action('重新预览','preview'),action('取消配对','detach','ghost')));
    return box;
  }

  const pairs=entries=>Object.entries(entries).map(([from,to])=>from+' → '+to).join('\n');
  let historyReview=null;

  function device(s){
    const box=group('当前设备');
    const dl=el('dl');
    for(const [key,value] of [
      ['服务器',s.address || '需要重新配对'],['工作空间',s.workspace],['本机',s.name||'此电脑'],
      ['设备编号',s.device],['业务时区','北京时间（UTC+8）'],['已接收版本',s.cursor]
    ]){dl.append(el('dt',key),el('dd',value));}
    box.append(dl);
    if(s.phase!=='preview'){
      box.append(row(action('核对两端数据','verify'),action('解除绑定','detach','ghost')));
      box.append(note('要更换服务器，请先解除绑定。其他设备的撤权由服务器管理员按设备编号处理。'));
    }
    box.append(more('服务器不可用时',note('离线解绑只清理本机连接。请在服务器上撤销上方设备编号，防止旧授权继续生效。'),action('离线解除绑定','forget','danger')));
    return box;
  }

  function startup(){
    const host=el('div',null,'replica-start');
    if (/^Linux/i.test(globalThis.navigator?.platform || '')) {
      host.append(note('工作台运行期间自动同步。最小化可继续同步，退出后下次启动会自动补齐。'));
      return host;
    }
    host.append(note('登录 Windows 后自动补齐，需要工作台随系统启动。关闭主窗口后，托盘运行期间仍可同步。'),
      action('查看启动设置','startup','sm'));
    return host;
  }

  function render(s,force=false){
    const [label,tone]=identity(s);
    $('badge').hidden=s.phase==='local' && !s.conflicts;
    $('badge').dataset.tone=tone;
    $('badge').textContent=label;
    $('badge').title=s.error||'打开数据与同步';
    $('state').textContent=label;
    $('state').dataset.tone=tone;
    const local=s.phase==='local';
    const waiting=s.phase==='preview';
    $('detail').textContent=local?'未启用多端同步，不会连接服务器。':
      waiting?'已经配对。本机业务数据尚未上传。':
      [s.last?'上次成功 '+s.last:'尚未完成本次连接',s.pending?'本机已保存，待上传 '+s.pending+' 项':'本机已保存',
        s.confirming?'有写入等待回执':''].filter(Boolean).join(' · ');
    $('alert').textContent=feedback||s.error||'';
    $('alert').hidden=!$('alert').textContent;
    const key=JSON.stringify([s.scope,s.workspace,s.device,s.phase,!!s.conflicts,!!s.needs_primary]);
    if(!s.conflicts && (current?.scope!==s.scope || current?.conflicts))removeResolved(s.scope,new Set());
    if(!s.conflicts || (current && (current.scope!==s.scope || current.workspace!==s.workspace))) {
      reviewItems=[];
      edits.clear();
      $('review').replaceChildren();
    }
    if(current && (current.scope!==s.scope || current.device!==s.device)){
      historyReview=null;
      if(preview?.scope!==s.scope || preview?.workspace!==s.workspace){preview=null;chosenActions.clear();}
    }
    current=s;
    if(!force && loaded===key)return;
    loaded=key;
    const body=$('body'),controls=$('controls');
    controls.replaceChildren();
    body.replaceChildren();
    if(s.conflicts)controls.append(action('处理冲突','conflicts','primary'));
    if(!waiting && s.needs_primary){
      controls.append(action('核对同源决定','sources','primary'));
      if(historyReview)body.append(renderSources(historyReview,false));
    }
    if(local){
      if(!s.conflicts)controls.append(action('连接服务器','open','primary'));
      body.append(note('连接后，服务器上的工作台可在这台电脑关机时独立读写。其他设备需单独配对。'));
    }else{
      if(waiting){
        if(preview && preview.workspace===s.workspace) body.append(renderPreview(preview));
        else controls.append(action('查看预览','preview','primary'),action('取消配对','detach'));
      }else if(s.phase==='paused')controls.append(action('恢复同步','resume','primary'));
      else{
        controls.append(action('立即同步','run',s.conflicts?'':'primary'));
        if(s.phase==='ready')controls.append(action('暂停','pause'));
      }
      body.append(device(s));
    }
    body.append(startup());
    const check=body.querySelector('[data-sync=verify]');
    if(check)check.disabled=s.phase!=='ready' || !!s.conflicts;
  }

  function review({items:rows,scope}){
    if(scope!==current.scope){feedback='工作空间已改变，请重新打开冲突清单。';return;}
    rows=rows.map(item=>({...item,scope}));
    const host=$('review');
    host.replaceChildren();
    reviewItems=rows;
    const pending=new Set(rows.map(recordKey));
    for(const key of edits.keys())if(!pending.has(key))edits.delete(key);
    removeResolved(scope,pending);
    for(const item of rows)restoreText(item);
    if(!rows.length)return;
    const box=group('需要你核对的修改');
    box.append(note('同步时保留了本机草稿。请对比后再选择。处理一项后，会重新读取剩余内容。'));
    for(const [i,item] of rows.entries()){
      const mine=item.local||{},cloud=item.remote||{},base=item.base||{};
      const other=item.detached?'本机当前':'服务器';
      const title=mine.title||mine.name||mine.content||item.id;
      const comparison=el('div',null,'replica-compare');
      const keys=new Set([...Object.keys(mine),...Object.keys(cloud),...Object.keys(base)]);
      for(const key of keys){
        if(['id','updated_at','created_at'].includes(key))continue;
        if(mine[key]===cloud[key] && cloud[key]===base[key])continue;
        const line=el('div',null,'replica-field');
        line.append(el('strong',fields[key]||key));
        for(const [label,side] of [['修改前',base],['本机草稿',mine],[other,cloud]]){
          const c=el('div');
          c.append(el('small',label),el('p',side[key]==null?'—':String(side[key])||'（空）'));
          line.append(c);
        }
        comparison.append(line);
      }
      const transcript=JSON.stringify({修改前:item.base,本机草稿:mine,[other]:item.remote,
        本机派生任务:item.derived,更早的草稿:item.earlier},null,2);
      const d=more(types[item.kind]+' · '+String(title).slice(0,65),
        note(item.reason),comparison,more('查看完整记录',el('pre',transcript)));
      d.dataset.reviewIndex=i;
      d.open=i===0 || edits.has(recordKey(item));
      previousText(item,d);
      if(item.kind==='links' && mine.url?.startsWith('file://') && item.local_file_text_only!==false)
        d.append(note('无法确认本机文件来源。采用草稿后路径仅供查看，请到项目资料中重新选择本机文件并确认。'));
      if(item.derived)d.append(note('本机还派生了任务「'+item.derived.title+'」。为防止重复，它保存在完整记录里。'));
      const locked=item.kind==='report_sections' ||
        (item.kind==='decisions' && (cloud.status!=='pending' || !!item.derived));
      const commands=row(action('复制完整记录','copy','sm'));
      if(!locked){
        const keys=mergeFields.filter(k=>
          Object.hasOwn(cloud,k) && cloud[k]!==mine[k]);
        if(keys.length && !cloud.deleted){
          const form=el('div',null,'replica-merge');
          for(const key of keys){
            const label=el('label',fields[key]);
            const input=el('textarea');
            trackText(item,key,input,mine[key]||'');
            input.rows=key==='title'||key==='name'?2:4;
            input.dataset.field=key;
            input.dataset.noDraft='';
            label.append(input);
            form.append(label);
          }
          form.append(note('仅改写以上文字，其他字段采用'+other+'版本。'),row(action('保存合并结果','merge','primary'),action('清空合并文字','clear-edit')));
          const editor=more('手动合并文字',form);
          editor.open=!!edits.get(recordKey(item))?.has(item.token);
          d.append(editor);
        }
        commands.append(action(cloud.deleted&&!mine.deleted?'恢复本机版本':'采用本机草稿','local'));
      }else{
        d.append(note('为保留已提交的结论和报告，请先复制仍需使用的文字，再关闭这份草稿。'));
      }
      commands.append(action(item.remote?'采用'+other+'版本':'关闭本机草稿','remote'));
      d.append(commands);
      box.append(d);
    }
    host.append(box);
    host.scrollIntoView({block:'nearest'});
  }

  async function refresh(force=false){
    if(polling || busy || document.hidden)return;
    const token=++serial;
    polling=true;
    try{
      const s=await api.workspaceSync({action:'status'});
      if(token===serial)render(s,force);
    }catch(e){
      if(token!==serial)return;
      $('state').textContent='暂时无法读取同步状态';
      $('detail').textContent=String(e);
      $('controls').replaceChildren(action('重试','retry'));
      if(current && current.phase!=='local'){$('badge').textContent='待核对';$('badge').dataset.tone='warn';}
      loaded='';
    }finally{polling=false;}
  }

  async function handle(act,target){
    if(busy || !current && act!=='retry')return;
    if(act==='retry')return refresh(true);
    if(act==='open'){
      $('body').replaceChildren(enrollment(),startup());
      $('controls').replaceChildren();
      $('address').focus();
      return;
    }
    if(act==='cancel'){feedback='';render(current,true);return;}
    if(act==='startup'){
      document.querySelector('#view-settings [data-preference=general]').click();
      U.$('launch-seg').scrollIntoView({block:'center'});
      U.$('launch-seg').querySelector('button[aria-pressed=true]')?.focus({preventScroll:true});
      return;
    }
    if(act==='cancel-primary'){
      preview=historyReview=null;
      render(current,true);
      return;
    }
    const request={action:act};
    if(act==='pair'||act==='preview')request.details=true;
    let updatedReview=false, result, refreshView=false;
    let resolving=null;
    busy=true;
    ++serial;
    feedback='';
    $('alert').hidden=true;
    const panel=$('panel');
    try{
      if(act==='pair'){
        Object.assign(request,{address:$('address').value.trim(),name:$('name').value.trim(),ticket:$('ticket').value.trim()});
        $('ticket').value='';
      }else if(act==='stage-primary'||act==='choose_primary'){
        const waiting=act==='stage-primary', source=waiting?preview:historyReview;
        const selects=[...$('body').querySelectorAll('select[data-source]')];
        if(!source || !selects.length || selects.some(s=>!s.value)){U.toast('请为每条随手记选择主关联');return;}
        request.primary=Object.fromEntries(selects.map(s=>[s.dataset.source,s.value]));
        request.source_token=source.source_token;
        if(waiting)Object.assign(request,{action:'preview',details:true});
        else{
          if(!await Dialog.confirm({title:'确认主关联？',message:pairs(request.primary)+'\n其余决定保留为历史记录，启用同步时会发送这次修改。',okText:'确认主关联'}))return;
          refreshView=true;
        }
      }else if(act==='confirm'){
        if(preview?.primary)Object.assign(request,{primary:preview.primary,source_token:preview.source_token});
        if(chosenActions.size)request.actions=Object.fromEntries(chosenActions);
        if(!preview || !await Dialog.confirm({
          title:'开始双向同步？',message:'这台设备会与 '+current.address+' 共享已预览的九类业务数据。服务器上的授权用户可以读写这些内容。'+
            (request.primary?'\n随手记 → 主决定\n'+pairs(request.primary):'')+
            (request.actions?'\n本机补认的决定 → 任务\n'+pairs(request.actions):''),
          okText:'确认同步'
        }))return;
        request.preview=preview.preview;
        refreshView=true;
      }else if(act==='detach'||act==='forget'){
        const offline=act==='forget';
        const warning=(current.pending||current.confirming?'还有未确认的内容，将仅保留本机副本。':'两端已有的业务数据都会保留。')+
          (offline&&current.conflicts?'冲突草稿会留在本机，重新配对前需要逐项核对。':'');
        if(!await Dialog.confirm({title:offline?'仅在本机解除绑定？':'解除当前设备的绑定？',
          message:warning+(offline?'还需在服务端撤销此设备的授权。':'这台电脑会停止与服务器交换数据。'),
          okText:offline?'离线解除':'解除绑定',danger:true}))return;
        Object.assign(request,{action:'detach',keep_local:true,offline});
      }else if(['local','remote','merge','copy','clear-edit','clear-old','copy-old'].includes(act)){
        const d=target.closest('[data-review-index]');
        const item=reviewItems[Number(d.dataset.reviewIndex)];
        if(!item || !d.isConnected)return;
        if(act==='copy-old'){
          await navigator.clipboard.writeText(target.closest('.replica-previous').querySelector('pre').textContent);
          U.toast('已复制旧稿');
          return;
        }
        if(act==='clear-edit'||act==='clear-old'){
          if(!await Dialog.confirm({title:target.textContent+'？',message:'只删除这个版本的未提交文字，冲突记录仍保留。',okText:'清空',danger:true}))return;
          const key=recordKey(item),versions=edits.get(key);
          versions?.delete(act==='clear-old'?target.dataset.version:item.token);
          if(!versions?.size)edits.delete(key);
          persist(item);
          review({items:reviewItems,scope:current.scope});
          return;
        }
        if(act==='copy'){
          await navigator.clipboard.writeText(d.querySelector('pre').textContent);
          U.toast('已复制这项记录');
          return;
        }
        const patch={};
        if(act==='merge')for(const input of d.querySelectorAll('[data-field]'))patch[input.dataset.field]=input.value;
        if(!await Dialog.confirm({title:target.textContent+'？',
          message:act==='remote'?'这会关闭本机草稿及其早期版本。请先复制需要保留的内容。':
          item.detached?'核对通过后将修改本机内容，当前未连接服务器。':'核对通过后将保存为一次新的修改，并在同步时传到服务器。',
          okText:target.textContent,danger:act==='remote'}))return;
        resolving={key:recordKey(item),item,fields:[...d.querySelectorAll('textarea')]};
        for(const input of resolving.fields)input.readOnly=true;
        Object.assign(request,{action:'resolve',choice:act,token:item.token,scope:item.scope,patch});
        refreshView=updatedReview=true;
      }
      panel.setAttribute('aria-busy','true');
      $('detail').textContent=act==='confirm'?'正在校验备份并同步，请稍候…':'正在处理，请稍候…';
      result=await api.workspaceSync(request);
      if(resolving){edits.delete(resolving.key);persist(resolving.item);}
      if(act==='sources')historyReview=result;
      if(act==='choose_primary')historyReview=null;
      if(request.action==='pair'||request.action==='preview'){preview=result;chosenActions.clear();}
      if(act==='confirm' && request.actions)feedback='已核对本机关联　'+pairs(request.actions);
      if(request.action==='detach'||act==='confirm')preview=null;
      if(request.action==='detach' && current.conflicts){render(result,true);updatedReview=true;}
      if(act==='verify')U.toast('已核对 '+result.summary.total+' 项内容，两端一致');
      if(act==='conflicts')review(result);
      if(updatedReview)review(await api.workspaceSync({action:'conflicts'}));
      if(refreshView || act==='run'||act==='resume')await App.refreshCurrentView();
    }catch(e){
      feedback=String(e);
      if(act==='confirm'||act==='stage-primary')preview=null;
      if(act==='choose_primary')historyReview=null;
    }finally{
      if(resolving)for(const input of resolving.fields)input.readOnly=false;
      delete request.ticket;
      panel.removeAttribute('aria-busy');
      busy=false;
      try{
        const next=await api.workspaceSync({action:'status'});
        if(!busy)render(next,!!result && !['copy','conflicts'].includes(act) || ['confirm','stage-primary','choose_primary'].includes(act));
      }catch{
        $('alert').textContent=feedback||'操作完成后无法读取状态，请重试。';
        $('alert').hidden=false;
      }
    }
  }

  function hide(){
    if($('ticket'))$('ticket').value='';
  }
  function init(){
    if(initialized)return;
    initialized=true;
    $('panel').addEventListener('click',e=>{
      const b=e.target.closest('button[data-sync]');
      if(b && b.type!=='submit')handle(b.dataset.sync,b);
    });
    $('badge').onclick=async()=>{
      if(App.view!=='settings')await App.switchView('settings');
      if(App.view==='settings')document.querySelector('#view-settings [data-preference=sync]').click();
    };
    document.addEventListener('visibilitychange',()=>{if(document.hidden)hide();else refresh();});
    document.addEventListener('click',e=>{
      if(e.target.closest('.nav[data-view]:not([data-view=settings])'))hide();
    },true);
    refresh();
    setInterval(()=>{if(inPanel()||current?.phase!=='local')refresh();},3000);
  }
  return {init,show:()=>refresh(),hide};
})();
