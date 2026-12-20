// A standalone extension. Only the published port and approved text assets
// cross this boundary. Locations are never opened or evaluated.
const collection='sources';
export async function configure(port,_files,request){
  const limit=Number(request.values?.limit??port.settings?.limit??20);
  if(![10,20,40].includes(limit))throw Error('请选择列表长度');
  const read={id:'limit',label:'调整显示数量',title:'最近资料',fields:[{
    key:'limit',type:'select',label:'列表长度',value:String(limit),
    options:[10,20,40].map(n=>({value:String(n),label:n+' 条'}))
  }]};
  const panel={viewLabel:'最近资料',tabs:[{id:'display',label:'显示设置',groups:[{
    title:'最近资料',info:'显示最近 '+limit+' 条资料。调整数量不影响历史版本。',actions:[read]
  }]}]};
  if(!request.values)return {panel};
  if(request.id!=='limit')throw Error('设置已改变，请刷新');
  return {panel,save:{limit}};
}
function required(v,name){
  if(typeof v!=='string'||!v.trim())throw Error('请填写'+name);
  return v.trim();
}
const escape=s=>String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
async function view(port,html){
  const page=await port.call('store_list',{collection,limit:port.settings?.limit??20});
  const rows=page.items.map(r=>'<li><strong>'+escape(r.title)+'</strong><small>v'+r.revision+
    ' · '+escape(r.updated_at)+'</small></li>').join('');
  return rows?html.replace('<!-- list -->',()=>'<ul>'+rows+'</ul>'):html;
}
async function identify(port,p){
  const name=required(p.project,'项目名称或编号');
  const list=await port.call('list_projects',{include_archived:true});
  const matches=list.items.filter(v=>v.id===name||v.name===name);
  if(matches.length!==1)throw Error('项目不存在或有重名，请使用准确的项目编号');
  const project=matches[0], locator=required(p.locator,'原始位置');
  return {project,locator,key:workbenchSHA256(JSON.stringify([project.id,locator]))};
}
export async function invoke(port,files,action,p){
  if(action==='view')return view(port,files['index.html']);
  const {project,locator,key}=await identify(port,p);
  const current=await port.call('store_get',{collection,key});
  const object={source:port.provider,kind:'source',id:key};
  if(action==='lookup'){
    if(!current)return {message:'未收录这个位置'};
    return {object,...current.body,revision:current.revision,
      message:[current.title,current.body.purpose,locator,'当前版本　'+current.revision].join('\n')};
  }
  if(action!=='capture'||project.archived)throw Error('只能在未归档的项目收录资料');
  const title=required(p.title,'资料名称'),purpose=required(p.purpose,'用途');
  if(title.length>140||locator.length>480||purpose.length>900)throw Error('请缩短名称、位置或摘要，正文留在原处');
  const body={title,purpose,locator,project_id:project.id};
  const same=current&&current.body.title===title&&current.body.purpose===purpose;
  if(!same&&current&&Number(p.expected_revision)!==current.revision)throw Error('已收录此来源，请查阅并填入现有版本后再修改');
  const revision=same?current.revision:(await port.call('store_commit',{records:[{
     collection,key,title:project.name.slice(0,60)+' · '+title,body,expected_revision:current?.revision??0
  }]})).items[0].revision;
  // Reconcile an interrupted projection from the saved version.
  const before=await port.call('describe_object',{project_id:project.id,object});
  if(before.item&&Number(before.item.version)>revision)throw Error('已有更新版本，请重新查阅');
  const indexed=await port.call('register_object',{project_id:project.id,object,title,locator,
    summary:purpose,version:String(revision),availability:'unknown',expected_revision:before.item?.revision});
  const usage=await port.call('list_runs',{object,provider:port.provider,project_id:project.id,limit:1});
  const label='收录资料 · '+title+' · v'+indexed.version;
  const old=usage.items[0];
  const run=old?.summary===label?old:await port.call('start_run',{project_id:project.id,
    origin:{goal:'保留资料的来源和适用条件',authorization:'整理资料',why:purpose,basis:[locator]},
    event:{actor:'资料索引',kind:'capture',state:'completed',summary:label,
      details:{evidence:[locator,purpose],refs:[{object,relation:'output'}]}}});
  return {object,revision,run_id:run.run_id,message:label+'\n'+purpose};
}
