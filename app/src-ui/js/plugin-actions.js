/* All event handlers are owned by the host. An extension supplies text only. */
window.PluginActions = (() => {
  let toolbar;
  function clear(){
    toolbar?.remove();
    toolbar=null;
  }
  function button(root,title,action){
    const b=document.createElement('button');
    b.type='button'; b.textContent=title; b.className='btn sm';
    b.onclick=async()=>{
      b.disabled=true;
      try {await action();} catch { /* the shared API surfaces the error */ }
      finally {b.disabled=false;}
    };
    root.append(b);
  }
  const present=(title,message,runs=[])=>Dialog.form({title,message,fields:[],okText:'关闭',
    onReady:root=>{
      Object.assign(root.querySelector('.dlg-message').style,{
        whiteSpace:'pre-wrap',overflowWrap:'anywhere',maxHeight:'55vh',overflow:'auto',userSelect:'text'
      });
      root.querySelector('[data-act="cancel"]').hidden=true;
      const body=root.querySelector('.dlg-message');
      for(const row of runs.slice(0,12)){
        const link=document.createElement('div');
        button(link,'打开原任务 · '+String(row.goal||row.at||row.run_id).slice(0,46),async()=>{
          const {current}=await api.readRun({run_id:row.run_id});
          if(!current.todo_id||!current.task_status){
            link.textContent='原任务已不可用，保留执行记录';
            return;
          }
          root.querySelector('[data-act="cancel"]').click();
          await window.TaskPanel.open(current.todo_id);
        });
        body.append(link);
      }
    }});

  async function invoke(plugin,preview,control,action,live,App){
    const write=action.write;
    const values=await Dialog.form({title:control.label,
      message:(write?'将写入 · ':'只读查询 · ')+plugin.title+'　'+action.description,
      fields:control.fields.map(f=>({key:f.key,label:f.label,required:f.required,type:f.multiline?'textarea':'text',preserveWhitespace:f.multiline})),
      okText:write?'确认并执行':'查询'});
    if(!values||!live())return;
    const request={plugin_id:plugin.id,expected:preview.fingerprint,action:control.action,params:values};
    if(write)request.request_id=crypto.randomUUID();
    let result;
    try {result=(await api.executePlugin(request,write)).result;}
    catch {
      if(write)await present('请先核对写入结果','未能确认本次操作是否完成。请用工作台的 plugin_receipt 查询回执，核对成果后再决定是否重试。\n请求编号　'+request.request_id);
      return;
    }
    if(write&&live())await App.refreshCurrentView();
    const summary=typeof result==='string'?result:result?.message||JSON.stringify(result,null,2);
    const rows=plugin.id==='retrospective'&&!write?(result?.coverage?.rows||result?.runs):null;
    await present(control.label,String(summary||'操作完成')+(write?'\n\n请求编号　'+request.request_id:''),
      Array.isArray(rows)?rows.filter(r=>typeof r?.run_id==='string'):[]);
  }

  async function show(shell,plugin,preview,isCurrent,App){
    if(!api.pluginInventory)return;
    const bar=document.createElement('div');
    bar.className='plug-h plug-tools';
    bar.style.flexWrap='wrap';
    bar.style.maxHeight='24vh';
    bar.style.overflow='auto';
    toolbar=bar;
    const live=()=>isCurrent()&&toolbar===bar;
    shell.frame.before(bar);
    if(preview?.enabled)for(const control of preview.controls||[]){
      const action=preview.actions.find(a=>a.name===control.action);
      if(action)button(bar,control.label,()=>invoke(plugin,preview,control,action,live,App));
    }
    bar.style.display=bar.childElementCount?'':'none';
    let list;
    try{list=(await api.pluginInventory()).items;}catch{return;}
    if(!live())return;
    const owners=new Set(list.map(v=>v.plugin_id));
    for(const id of owners){
      if(plugin&&plugin.id!==id)continue;
      const label=plugin?.title||id;
      button(bar,'导出'+(plugin?'资料':' · '+label),async()=>{
        const ok=await Dialog.confirm({title:'导出 '+label+' 的资料',
          message:'将全部记录和历史版本保存到本机导出目录。导出文件可能包括私人资料，请妥善保管。',okText:'保存 JSON'});
        if(!ok||!live())return;
        const saved=await api.exportPluginData(id);
        await present('资料已导出',saved.versions+' 个版本\n'+saved.path);
      });
    }
    bar.style.display=bar.childElementCount?'':'none';
  }
  return {clear,show};
})();
