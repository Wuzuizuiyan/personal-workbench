import {causes} from './evidence.mjs';
import {changes,currentChange,loadChange} from './changes.mjs';
import {review} from './review.mjs';
import {coverage,detailFor,linesFor} from './outcomes.mjs';
const esc=v=>String(v??'').replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const row=(title,body)=>'<details><summary>'+esc(title)+'</summary>'+body+'</details>';
function trend(rows,weekly){
  const periods=new Map();
  for(const r of rows){
    let key=r.at.slice(0,7);
    if(weekly){
      const d=new Date(r.at.slice(0,10)+'T00:00:00Z');
      d.setUTCDate(d.getUTCDate()-(d.getUTCDay()+6)%7);
      key=d.toISOString().slice(0,10)+' 起';
    }
    key+=' · '+(r.method?.version||'版本未知');
    if(!periods.has(key))periods.set(key,[]);
    periods.get(key).push(r);
  }
  return [...periods].map(([k,rs])=>'<p>'+esc(k)+'　行动有据 '+rs.filter(r=>r.checked).length+
    '/'+rs.length+'　用户纠正 '+rs.filter(r=>r.outcome==='user').length+
    '　未知 '+rs.filter(r=>r.outcome==='unknown'&&!r.exempt).length+'</p>').join('');
}
export async function view(raw,template){
  // Several changes can apply to the same execution. Share one page and
  // one read per source for this render, never across grants or renders.
  const reads=new Map();
  const port={call(name,p){
    const id=JSON.stringify([name,p]);
    if(!reads.has(id))reads.set(id,raw.call(name,p));
    return reads.get(id);
  }};
  const {runs,cases,repeated,truncated}=await review(port,{limit:8});
  let html='<section><b>最近 '+runs.length+' 次执行</b><p>'+runs.filter(r=>r.received).length+' 次有复盘回执。'+
    (truncated?'更多工作可用「回顾工作」按项目和日期查看。':'')+'</p></section>';
  if(repeated.length)html+='<h2>在不同工作中重复出现</h2>'+repeated.map(g=>row(g.subject+' · '+g.count+' 次',
    '<p>'+esc(causes[g.category])+'　'+esc(g.scope)+'</p><p>'+esc(g.suggestion)+'</p>')).join('');
  const proposals=await changes(port,{limit:6});
  if(proposals.items.length){
    html+='<h2>建议和实际效果</h2>';
    let window;
    for(const p of proposals.items){
      const v=await currentChange(port,{change_id:p.key,brief:true});
      let title=v.effect,more='';
      if(v.application&&v.adoption){
        try{
          window??=await port.call('list_runs',{provider:'plugin/workflow',limit:8});
          const c=await coverage(port,await loadChange(port,{change_id:p.key}),{},window);
          const [line,...rest]=linesFor(c);
          title=line;
          more='<p>'+esc(rest.join('\n'))+'</p>';
          if(c.rows.length){
            more+=row('按周查看',trend(c.rows,true))+row('按月查看',trend(c.rows,false));
            for(const r of c.rows)more+=row(r.at+' · '+r.state,'<p>'+esc(detailFor(r))+'</p>');
          }
          if(window.truncated)more+='<small>仅核对最近 8 次工作流执行，更早记录可按改进编号查阅。</small>';
        }catch{title='效果暂时无法核实';}
      }
      html+=row(v.subject+' · '+v.state+' · '+title,more+row('适用范围和采用依据','<p>'+esc(v.message)+'</p>'));
    }
  }
  html+='<h2>从工作回查依据</h2>';
  html+=runs.map(r=>row(r.goal,'<p>'+esc(r.updated_at)+' · 第 '+r.revision+' 次记录</p><code>'+esc(r.run_id)+'</code>'+
    (r.received?'<p>已收到反馈第 '+r.received.revision+' 版 · '+
      (r.received.matches?'核对 '+r.received.matches+' 项改进':'未匹配改进，不计为有效样本')+'</p>':'')+
    (cases.filter(c=>c.run_id===r.run_id).map(c=>'<p>'+esc(c.subject)+' · '+esc(causes[c.category])+
       ' · 第 '+c.revision+' 次记录<br><code>'+esc(c.id)+'</code></p>').join('')||
    '<p>通过「回顾工作」打开原任务，查看审计和行动依据。</p>'))).join('')||'<p>当前没有可回顾的执行。</p>';
  return template.replace(/<!-- review -->[\s\S]*?<!-- end -->/,()=>html);
}
