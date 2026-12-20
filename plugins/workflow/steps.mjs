// Declarative steps are opt-in. Definition order is a topological order.
// The empty predecessor list is deliberately different from an omitted list.
import {text,strings,requireThat,keys,unique} from './record.mjs';

const token=v=>{
  requireThat(typeof v==='string'&&/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$/.test(v)&&
    !['constructor','prototype','toString','valueOf'].includes(v),'请输入不重复的短步骤编号');
  return v;
};
export function stepsOf(steps=[]){
  requireThat(Array.isArray(steps)&&steps.length<=48,'单份方法最多编排 48 步，可拆成子方法');
  const known=new Set();
  return steps.map((s,i)=>{
    keys(s,['id','title','executor','mode','inputs','outputs','acceptance','on_failure','after','when','method','tool','instructions']);
    const id=token(s.id);
    const executor=s.executor??'agent',mode=s.mode??'fixed',on_failure=s.on_failure??'pause';
    requireThat(!known.has(id),'步骤编号重复');
    requireThat(['agent','human','tool','method'].includes(executor)&&['fixed','explore'].includes(mode)&&
      ['pause','retry','stop'].includes(on_failure),'请核对执行者、工作方式或失败处理');
    const after=s.after===undefined?(i?[steps[i-1].id]:[]):unique(strings(s.after,'前置步骤',48,48),'前置步骤');
    if(s.when){
      keys(s.when,['step','equals']);
      text(s.when.equals,'分支取值',160);
      if(!after.includes(s.when.step))after.push(s.when.step);
    }
    requireThat(after.every(a=>known.has(a)),'依赖和分支只能指向已经列出的步骤');
    requireThat(!!s.tool===(executor==='tool')&&!!s.method===(executor==='method'),'执行者与所选工具或子方法不匹配');
    if(s.tool){
      keys(s.tool,['object','version','write','channel']);
      const {object,version,write,channel='external'}=s.tool;
      keys(object,['source','kind','id']);
      text(object.source,'工具来源',80);
      text(object.kind,'工具种类',40);
      text(object.id,'工具编号',128);
      requireThat(typeof write==='boolean'&&['external','plugin'].includes(channel),'需说明工具的读写性质和调用方式');
      text(version,'要使用的工具版本',80);
      if(channel==='plugin')requireThat(object.source.startsWith('plugin/')&&object.kind==='action','插件调用须选择公开的插件操作');
    }
    if(s.method){
      keys(s.method,['id','revision']);
      text(s.method.id,'子方法编号',88);
      requireThat(Number.isSafeInteger(s.method.revision)&&s.method.revision>0,'组合前请固定子方法版本');
    }
    known.add(id);
    return {...s,id,after,executor,mode,on_failure,
      title:text(s.title,'步骤名称',120),acceptance:text(s.acceptance,'完成依据',500),
      inputs:unique(strings(s.inputs,'输入名称',16,60),'输入名称'),
      outputs:unique(strings(s.outputs,'产出名称',16,60),'产出名称'),
      instructions:s.instructions?text(s.instructions,'步骤说明',1200):''};
  });
}
