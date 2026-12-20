// Only the host's approved settings route changes a future default.
import {requireThat} from './record.mjs';
import {pin,readMethod} from './methods.mjs';

export async function chooseMethod(port,data,projects,id,v){
  const scope=id.slice('method:'.length);
  const target=projects.find(p=>p.id===scope);
  requireThat(target||scope==='personal','找不到有效设置范围');
  data.methods={...data.methods};
  if(!v.method_id&&!v.revision){delete data.methods[scope];return;}
  const selection=pin(v);
  const m=await readMethod(port,selection);
  requireThat(!m.project_id||m.project_id===target?.id,'项目内的方法只能用于该项目');
  data.methods[scope]={...selection,title:m.title};
}

export async function methodTab(port,data,projects,panel){
  if(!port.supports?.('store_list'))return panel;
  const {items,truncated}=await port.call('store_list',{collection:'methods',limit:12});
  const saved=(data.methods||{});
  const groups=[{title:'设置新工作的参考方法',info:'先查看正文。填写方法编号和版本，两个都清空可取消。更换版本只影响今后开始的工作。',
    items:[{id:'personal',name:'个人默认'},...projects].map(p=>{
      const current=saved[p.id];
      return {title:p.name,badge:current?.title||(p.id==='personal'?'未选择':'跟随个人默认'),
        info:current?current.id+' · v'+current.revision:'',actions:[{
          id:'method:'+p.id,label:'选择版本',title:'参考方法 · '+p.name,
          help:'收藏与修改不自动切换默认。项目设置优先于个人设置，单次选择优先于二者。',
          fields:[{key:'method_id',label:'方法编号',value:current?.id||''},
            {key:'revision',label:'采用的版本号',value:String(current?.revision||'')}]
        }]};
    })}];
  groups.unshift({title:'最近收藏和修订',info:items.length?'在「查看方法」输入编号可读原文。'+(truncated?'更多条目请搜索名称或用途。':''):
    '用「收藏方法」保留原文或指向来源。核对适用条件后，再决定是否用作默认。',
    items:items.map(m=>({title:m.title,badge:'v'+m.revision,info:m.key}))});
  panel.tabs.push({id:'methods',label:'个人方法',groups,note:'正文可原样保存。索引只提供名称、用途和检索入口。'});
  return panel;
}
