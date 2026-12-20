// Explicit opt-in for legacy clients. Only stage a workbench review, never write a Skill file.
import {catalog,preferenceName,preferenceText} from './rules.mjs';
import {keys,requireThat} from './record.mjs';
import {items} from './context.mjs';

export async function makeProposal(port,source,skill,p) {
  keys(p,['project_id','preference']);
  const flows=catalog(source);
  const version='v1.0';
  let target='工作台协作.md', content=skill, id;
  if(p.project_id!==undefined||p.preference!==undefined) {
    const rows=await items(port,'list_projects',{});
    const project=rows.find(r=>r.id===p.project_id);
    requireThat(project&&rows.filter(r=>r.name===project.name).length===1,'项目缺失、已归档或同名，不能自动匹配工作流偏好');
    id=project.id;
    target='projects/'+project.name+'/'+preferenceName+'.md';
    content=preferenceText(flows,project.name,p.preference,version);
  }
  const index=await port.read(id?'workbench://project-skills/'+id:'workbench://skills');
  const installed=id?index.includes(preferenceName):index.includes('| 工作台协作 |');
  requireThat(!installed,'已存在同名 Skill，请在工作台复核现有版本，不自动替换。');
  const note=JSON.stringify({version,target,base_sha256:'absent',content,
    reason:'独立插件的可选工作方法。请核对全文，批准后由工作台提供。移走插件不会删除已批准的 Skill。'},null,2);
  const existing=await items(port,'list_backlog',id?{project_id:id}:{});
  const title='Skill 修订：'+(id?preferenceName:'工作台协作')+' '+version;
  const previous=existing.find(t=>!t.done && t.title===title && (t.project_id||null)===(id||null));
  if(previous) {
    requireThat(previous.note===note,'有不同内容的同名待审项，请先核对');
    return {status:'pending',todo_id:previous.id,target};
  }
  const task=await port.call('create_todo',{title,note,...(id?{project_id:id}:{})});
  const saved=await port.call('get_todo',{id:task.id});
  requireThat(saved.note===note&&!saved.done,'待审内容未核实');
  return {status:'pending',todo_id:task.id,target};
}
