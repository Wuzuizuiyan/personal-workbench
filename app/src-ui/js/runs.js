// Shared read-only handoff. Never evaluate a provider's content or open a reference.
window.RunList = (() => {
  const states = {running:'进行中', waiting:'待处理', completed:'已完成', failed:'失败', cancelled:'已中止'};
  const node = (tag,cls,content) => {
    const el=document.createElement(tag);
    el.className=cls;
    if(content!=null) el.textContent=content;
    return el;
  };
  const text = value => Array.isArray(value)?value.join('\n'):value;
  function field(container,label,value) {
    if(!text(value))return;
    const row=node('div','run-field');
    row.append(node('span','',label),node('div','',text(value)));
    container.append(row);
  }
  const button = (label,run) => {
    const b=node('button','btn sm',label);
    b.type='button';
    b.onclick=run;
    return b;
  };

  // A run proves who registered it, not what a different client did. Read
  // installation state on demand, even when a provider has been disabled.
  function connection(filter) {
    const panel=node('details','run-connection');
    const body=node('div','');
    panel.append(node('summary','','查看接入情况'),body);
    let seq=0;
    panel.ontoggle=async()=>{
      const request=++seq;
      if(!panel.open)return;
      body.textContent='正在核对…';
      try{
        const plugins=(await api.listPlugins()).filter(p=>p.has_extension);
        const results=await Promise.all(plugins.map(async p=>{
          try{
            const ext=await api.inspectPluginExtension(p.id);
            if(!ext.write.includes('start_run'))return null;
            const {items}=await api.listRuns({...filter,provider:'plugin/'+p.id,limit:1});
            const current=ext.enabled?'已启用':ext.changed?'版本已变，暂停使用':'未启用';
            const last=items[0];
            return [p.title,[ext.version||p.version,current,
              last?'本插件最近登记于 '+last.updated_at:'本插件未登记执行'].filter(Boolean).join(' · ')];
          }catch{return [p.title,'无法核对，重新展开可重试'];}
        }));
        if(request!==seq)return;
        body.replaceChildren();
        for(const result of results)if(result)field(body,...result);
        if(!results.some(Boolean))body.append(node('div','','未找到可登记执行的插件'));
        body.append(node('small','','仅显示本机记录。未上报的外部操作无法判断。'));
      }catch{if(request===seq)body.textContent='无法读取接入情况，重新展开可重试';}
    };
    return panel;
  }

  function card(item,project) {
    const root=node('details','run-row');
    const head=node('summary','');
    const meta=node('div','run-meta');
    const tag=node('span','run-state',states[item.state]||item.state);
    tag.dataset.status=item.state;
    meta.append(tag,node('span','',item.actor),node('time','','登记于 '+item.updated_at));
    if(item.provider?.startsWith('plugin/'))meta.append(node('span','run-source','插件 · '+item.provider.slice(7)));
    else if(item.provider==='client')meta.append(node('span','run-source','客户端直接登记'));
    head.append(meta,node('strong','',project&&item.title?item.title:item.goal));
    if(project&&item.title!==item.goal)field(head,'目标',item.goal);
    field(head,'最近',item.summary);
    if(['running','waiting'].includes(item.state)) {
      if(item.task_status==='done')field(head,'待核对','待办已勾选，执行尚无交付回执');
      field(head,'待处理',item.blockers.slice(0,1));
      field(head,'下一步',item.next);
    }
    const body=node('div','run-detail');
    root.append(head,body);
    let loaded=false;
    root.ontoggle=async()=>{
      if(!root.open||loaded)return;
      loaded=true;
      body.textContent='读取中…';
      try{
        const {origin,current,latest}=await api.readRun({run_id:item.run_id});
        body.replaceChildren();
        if(current.revision!==item.revision) {
          root.replaceWith(card(current,project));
          return;
        }
        if(origin.goal!==current.goal)field(body,'原始目标',origin.goal);
        field(body,'动机',origin.why);
        if(origin.authorization!==current.authorization)field(body,'原始授权',origin.authorization);
        field(body,'授权阶段',current.authorization);
        field(body,'原定交付',origin.deliverables);
        field(body,'边界',origin.boundaries);
        field(body,'原始依据',origin.basis);
        field(body,'当前行动',current.action);
        field(body,'对应交付',current.deliverable);
        field(body,'待处理',current.blockers);
        field(body,'最新依据',latest.details.evidence);
        const method=origin.method;
        if(method?.object)field(body,'采用方法',[method.object.id,method.version].filter(Boolean).join(' · '));
        field(body,'提供方',current.provider);
        field(body,'执行编号',current.run_id);
        if(project&&current.task_status)body.append(button('打开任务',()=>window.TaskPanel.open(current.todo_id)));
        const events=node('div','run-events');
        let after=0;
        const more=button('查看执行历史',async()=>{
          more.disabled=true;
          try{
            const batch=await api.readRun({run_id:item.run_id,after,limit:8});
            for(const e of batch.history) {
              const event=node('div','run-event');
              event.append(node('small','',e.at+' · '+e.actor+' · '+states[e.state]),node('p','',e.summary));
              field(event,'依据',e.details.evidence);
              field(event,'关联',e.details.refs.map(r=>r.object.kind+' · '+r.object.id));
              field(event,'下一步',e.details.next);
              events.append(event);
            }
            after=batch.next_after;
            if(after==null)more.remove();
            else more.textContent='继续查看';
          }catch {more.textContent='重新读取历史';}
          finally {more.disabled=false;}
        });
        body.append(events,more);
      }catch {body.textContent='读取失败，重新展开可重试';loaded=false;}
    };
    return root;
  }

  const latestRequest=new WeakMap();
  async function mount(container,filter,active=false){
    if(!container||!api.listRuns)return;
    const token={};
    latestRequest.set(container,token);
    const current=()=>latestRequest.get(container)===token;
    const project=!filter.todo_id;
    container.hidden=true;
    const heading=node('div','run-title');
    heading.append(node('strong','',project?'项目执行':'执行记录'));
    const rows=node('div','run-rows');
    const next=button('查看更多',()=>read(false));
    const switcher=button(active?'含历史':'只看进行中',()=>{active=!active;read(true);});
    if(project)heading.append(switcher);
    container.replaceChildren(heading,rows,next);
    let offset=0;
    async function read(reset){
      if(reset)offset=0;
      switcher.disabled=next.disabled=true;
      try{
        const response=await api.listRuns({...filter,active,offset,limit:4});
        if(!current())return;
        if(reset)rows.replaceChildren();
        if(reset&&active&&!response.items.length){
          active=false;
          return await read(true);
        }
        switcher.textContent=active?'含历史':'只看进行中';
        switcher.hidden=!active&&!response.items.some(r=>['running','waiting'].includes(r.state));
        if(!response.items.length&&reset&&!project){
          if(filter.project_id&&api.listPlugins&&api.inspectPluginExtension){
            container.replaceChildren(connection(filter));
            container.hidden=false;
          }
          return;
        }
        if(reset&&api.listPlugins&&api.inspectPluginExtension){
          heading.querySelector('.run-connection')?.remove();
          heading.append(connection(filter));
        }
        for(const item of response.items)rows.append(card(item,project));
        offset=response.next_offset;
        next.hidden=offset==null;
        container.hidden=false;
      } catch {
        if(current()){rows.textContent='未能读取执行记录';next.textContent='重试';container.hidden=false;}
      } finally {switcher.disabled=next.disabled=false;}
    }
    await read(true);
  }
  return {mount};
})();
