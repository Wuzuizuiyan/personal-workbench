// Prepare a proposal in the existing human review channel. This module
// has no filesystem, approval or todo completion capability.
import {check,required} from './evidence.mjs';
import {editing,update} from './changes.mjs';
import {project} from './review.mjs';
import {describe} from './scope.mjs';

function segment(v,label){
  const value=required(v,label,120);
  check(!/[\\/:*?"<>|\u0000-\u001f]/.test(value)&&!/[. ]$/.test(value)&&value!=='.'&&value!=='..','名称无法安全对应本机文件');
  return value;
}
function header(text,key){
  return text.split(/\r?\n/).find(v=>v.startsWith('> '+key+':'))?.split(':').slice(1).join(':').trim();
}
export async function base(port,p){
  const owner=await project(port,p.project_id);
  const name=segment(p.name,'项目 Skill 名称');
  const uri='workbench://project-skill/'+owner.id+'/'+encodeURIComponent(name);
  const content=await port.read(uri);
  check(header(content,'scope')===owner.name,'原文归属与项目不符');
  return {name,scope:owner.name,version:header(content,'version'),base_sha256:workbenchSHA256(content),content};
}
export async function submit(port,p){
  const row=await editing(port,p),b=row.body;
  check(!b.adoption&&!b.skill&&!b.request,'原改进已有申请或采用记录，请回查原审校项');
  const owner=await project(port,b.project_id);
  const peers=await port.call('list_projects',{include_archived:true});
  check(peers.items.filter(x=>x.name===owner.name).length===1,'项目同名，无法可靠匹配工作方法');
  const scope=segment(owner.name,'项目名称'),name=segment(p.name,'项目 Skill 名称');
  const target='projects/'+scope+'/'+name+'.md';
  const content=p.content,version=header(String(content),'version');
  check(typeof content==='string'&&content.trim()&&header(content,'name')===name&&
    header(content,'scope')===scope&&/^v\d+(?:\.\d+)?$/.test(version),'请核对完整 Skill 的名称、项目范围和版本');
  const expected=required(p.base_sha256,'原版摘要或新建标记',64);
  if(expected==='absent'){
    const list=await port.read('workbench://project-skills/'+owner.id);
    check(!list.split('\n').some(line=>line.startsWith('- '+name+'（')||line.startsWith('- '+name+' —')),
      '该项目已经存在同名方法，请先获取当前版本');
  }else{
    const original=await base(port,{name,project_id:owner.id});
    check(original.base_sha256===expected&&original.content!==content,'原文已变化或没有改动，先获取现有版本');
    const [major,minor=0]=version.slice(1).split('.').map(Number);
    const [oldMajor,oldMinor=0]=original.version.slice(1).split('.').map(Number);
    check(major>oldMajor||major===oldMajor&&minor>oldMinor,'新版本号应高于当前版本');
  }
  const reason=[b.subject+' · '+b.scope,'原做法　'+b.before,'建议　'+b.after,'影响　'+b.impact,
    ...(b.application?[describe(b.application)]:[]),
    '依据　'+b.reason,'反例　'+(b.counterexamples.join('、')||'尚无记录'),
    b.decision?'已决定　'+b.decision.id+'　'+b.decision.resolution:'',
    '改进记录　'+row.key,...b.cases.map(c=>c.run_id+' · '+c.revision)].filter(Boolean).join('\n');
  const note=JSON.stringify({target,version,content,base_sha256:expected,reason},null,2);
  const title='Skill 修订：'+name+' '+version;
  const found=await port.call('list_backlog',{project_id:b.project_id});
  check(!found.truncated,'筛选结果不完整，先在工作台核对同名待审项');
  const matches=found.items.filter(t=>t.project_id===b.project_id&&t.title===title&&!t.done);
  check(!matches.length||matches.length===1&&matches[0].note===note,'已有不同的同名提案，请核对原审校项');
  const created=matches[0]||await port.call('create_todo',{project_id:b.project_id,title,note});
  const original=await port.call('get_todo',{id:created.id});
  check(original.project_id===b.project_id&&original.note===note&&!original.done,'请在原工作台核对申请是否已提交');
  return update(port,row,{skill:{todo_id:original.id,name,target,version,base_sha256:expected,
    note_hash:workbenchSHA256(note),content_hash:workbenchSHA256(content)}});
}

export async function appliedSkill(port,b){
  const s=b.skill;
  const task=await port.call('get_todo',{id:s.todo_id});
  check(task.project_id===b.project_id&&task.done&&workbenchSHA256(task.note||'')===s.note_hash,
    '原审校尚未完成或内容已变，不能标记为采用');
  const current=await base(port,{project_id:b.project_id,name:s.name});
  check(current.version===s.version&&current.base_sha256===s.content_hash,'生效内容与审校版本不一致');
  return {channel:'skill',proof:s.target+' · '+s.version+' · '+s.todo_id};
}
