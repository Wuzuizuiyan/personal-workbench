// Desktop settings stay outside the installed package. Rules attached to an
// existing task are read from its snapshot, never rebuilt from these controls.
import {chooseMethod,methodTab} from './method-panel.mjs';
import {catalog,setting,stepsFor} from './rules.mjs';
import {mode} from './collaboration.mjs';
import {requireThat,text} from './record.mjs';

const lines = raw => (raw || '').split(/\r?\n/).map(s => s.trim()).filter(Boolean);
const area = (key,label,value,rows,help,required=true) =>
  ({key,label,value,type:'textarea',rows,help,required,max:12000});
const choice = (key,label,value,options) => ({key,label,type:'select',value,options});
const action = (id,label,title,fields,help,primary=false,save) =>
  ({id,label,title,fields,help,primary,save});
const scope = '修改仅用于这台工作台上的新任务，已开始的工作保留原规则。';

export function active(assets, data={}) {
  const base = JSON.parse(assets['flows.json']);
  // Pre-2.5 editors saved the entire library. Preserve the user's edits
  // and append only genuinely new built-ins, never overwrite a named copy.
  const profiles=[...(data.profiles||base.profiles)];
  if(data.profiles)for(const p of base.profiles){
    if(!['quick','diagnosis'].includes(p.id)||profiles.some(v=>v.id===p.id)||profiles.length>=24)continue;
    let name=p.name;
    while(profiles.some(v=>v.name===name))name+='（内置）';
    profiles.push({...p,name});
  }
  return catalog({...base, ...(data.defaults ? {default_profile:data.defaults} : {}),
    ...(data.common ? {common:data.common} : {}),profiles});
}
export function localPreference(port, flows, owner) {
  const saved = port.settings?.projects?.[owner.id];
  if (!saved) return null;
  return {source:'desktop', ...setting(flows,saved)};
}

function describe(flows, settings, projects) {
  const {profiles,common,default_profile} = flows;
  const byId = id => profiles.find(p=>p.id===id);
  const pick = profiles.map(p=>({label:p.name,value:p.id}));
  const profile = byId(default_profile);
  const team=mode(settings.collaboration);
  const edit = (p,copy=false) => action(!p?'new':(copy?'copy:':'edit:')+p.id,
    !p?'＋ 新建流程':copy?'复制':'编辑',!p?'新建工作流':copy?'复制工作流':'编辑工作流',[
      {key:'name',label:'流程名称',value:p?p.name+(copy?' 副本':''):'',required:true,max:40,placeholder:'填写便于查找的名称'},
      area('focus','工作方法',p?.focus || '',4,'说明适用场景、要遵循的步骤和需要请用户决定的事项。'),
      area('checks','交付前核对',p?.checks.join('\n')||'',4,'每行一个问题，最多 12 项。')
    ],scope,!p,copy?'保存为新流程':'保存流程');
  const auto=!settings.defaults;
  const groups = [
    {featured:true,caption:'新工作的选择方式',title:auto?'按交付物自动选择':profile.name,
      info:auto?'根据任务目标、风险和规模选择。已有项目设置优先，难判断时保留通用流程。':profile.focus,actions:[
      action('default','切换默认','选择默认工作流',[choice('profile','新任务默认采用',auto?'auto':default_profile,
        [{label:'按交付物自动选择',value:'auto'},...pick])],scope,true),
      action('collaboration',team==='solo'?'分工 · 单人自查':'分工 · 优先协作','选择新工作的分工方式',[
        choice('mode','默认方式',team,[{label:'优先分工，简单工作可自查',value:'auto'},{label:'单人工作并自查',value:'solo'}])
      ],'优先协作时，主会话整合交付，获准的外部客户端可分派不同参与者设计实现、测试、独立验收。验收按完整目标核对，已充分的证据无需复跑。此处不授予权限，也不会启动模型。'+scope)
    ]},
    {title:'可用流程 · '+profiles.length,info:'展开查看步骤与交付要求。自建流程使用自己的说明和核对问题。',actions:[edit()],
      items:profiles.map(p=>({title:p.name,info:p.focus,badge:p.id===default_profile?(auto?'兜底':'默认'):'',
        details:[...stepsFor(p.id).map(s=>s.name+' · '+s.help),...p.checks],detailLabel:'工作步骤与核对问题',actions:[edit(p),edit(p,true)]}))},
    {title:'共同步骤',info:'每种工作都会采用的协作约定。',actions:[
      action('common','修改步骤','编辑共同步骤',[area('steps','协作约定',common.join('\n'),10,'每行一步，最多 16 步。')],scope)
    ],items:[{title:'从开工到交付',details:common,detailLabel:'查看 '+common.length+' 个步骤'}]}
  ];
  const items=projects.map(project=>{
    const saved=settings.projects?.[project.id];
    const title=saved?.default_profile ? byId(saved.default_profile)?.name : '';
    const profileChoice=choice('profile','这个项目的新任务',saved?.default_profile||'',
      [{label:'跟随默认 · '+(auto?'自动选择':profile.name),value:''},...pick]);
    const review=choice('review','独立复核',saved?.require_review?'yes':'no',
      [{label:'按需提出',value:'no'},{label:'交付前提醒复核',value:'yes'}]);
    const extra=area('extra','项目补充问题',saved?.extra_checks?.join('\n')||'',3,'可留空。每行一项，最多四项。',false);
    return {title:project.name,badge:title || '跟随默认',
      info:[title?'指定采用「'+title+'」':auto?'沿用项目偏好或自动选择':'沿用项目偏好或默认的「'+profile.name+'」',
        saved?.require_review?'提醒独立复核':'', saved?.extra_checks?.length?'补充 '+saved.extra_checks.length+' 项':''].filter(Boolean).join(' · '),
      details:saved?.extra_checks,actions:[action('project:'+project.id,'配置',project.name,[profileChoice,review,extra],
        '保存后优先采用这里的选择。全部恢复为默认时继续使用已批准的项目偏好（如有）。')]};
  });
  return {viewLabel:'工作进展',tabs:[
    {id:'profiles',label:'工作流库',groups,note:'较大或要求先对齐的工作用 stage=align。先复述再停下，获准后推进。实际派发由外部 AI 客户端负责。'+scope},
    {id:'projects',label:'项目设置',groups:[{title:'按项目指定工作流',info:items.length?
      '没有本机单独设置时，先采用已批准的项目偏好，其余项目跟随默认。':'在工作台创建项目后，即可为它指定流程。',items}],note:scope}
  ]};
}

export async function configure(port, assets, request) {
  const projects=(await port.call('list_projects',{})).items.filter(p=>!p.archived);
  const data={...port.settings};
  const flows=active(assets,data);
  if (!request.values) return {panel:await methodTab(port,data,projects,describe(flows,data,projects))};
  const {id,values:v}=request;
  if (id.startsWith('method:')) await chooseMethod(port,data,projects,id,v);
  else if (id==='default') {
    if(v.profile==='auto')delete data.defaults;
    else data.defaults=text(v.profile,'默认流程',40);
  }
  else if (id==='collaboration') data.collaboration=mode(v.mode);
  else if (id==='common') data.common=lines(v.steps);
  else if (id.startsWith('project:')) {
    const key=id.slice(8);
    requireThat(projects.some(p=>p.id===key),'项目已归档或不存在');
    const prefs={require_review:v.review==='yes',extra_checks:lines(v.extra)};
    if (v.profile) prefs.default_profile=v.profile;
    setting(flows,prefs);
    data.projects={...data.projects};
    if (!prefs.default_profile && !prefs.require_review && !prefs.extra_checks.length) delete data.projects[key];
    else data.projects[key]=prefs;
  } else {
    const [kind,source]=id.split(':');
    const profiles=flows.profiles.slice();
    const index=profiles.findIndex(p=>p.id===source);
    requireThat(id==='new'||(['edit','copy'].includes(kind)&&index>=0),'请重新选择要编辑的流程');
    const value={name:v.name,focus:v.focus,checks:lines(v.checks)};
    if(kind==='edit') profiles[index]={...value,id:source};
    else {
      let n=profiles.length+1;
      while(profiles.some(p=>p.id==='custom-'+n))n++;
      profiles.push({...value,id:'custom-'+n});
    }
    data.profiles=profiles;
  }
  const next=active(assets,data);
  for (const prefs of Object.values(data.projects||{})) setting(next,prefs);
  return {save:data,panel:await methodTab(port,data,projects,describe(next,data,projects))};
}
