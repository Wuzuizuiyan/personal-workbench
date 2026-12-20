import {causes} from './evidence.mjs';
import {changes,currentChange} from './changes.mjs';
import {review} from './review.mjs';
const esc=v=>String(v??'').replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;');
const row=(title,body)=>'<details><summary>'+esc(title)+'</summary>'+body+'</details>';
export async function view(port,template){
  const {runs,cases,repeated,unknown,truncated}=await review(port);
  let html='<section><b>最近 '+runs.length+' 次执行</b><p>'+unknown+' 次依据不足。'+
    (truncated?'更多工作可用「回顾工作」按项目和日期查看。':'')+'</p></section>';
  html+='<h2>在不同工作中重复出现</h2>';
  html+=repeated.map(g=>row(g.subject+' · '+g.count+' 次',
    '<p>'+esc(causes[g.category])+'　'+esc(g.scope)+'</p><p>'+esc(g.suggestion)+'</p>')).join('')||
    '<p>本页暂时没有足够依据归纳重复现象。</p>';
  const proposals=await changes(port,{limit:6});
  if(proposals.items.length){
    html+='<h2>建议和实际效果</h2>';
    for(const p of proposals.items){
      const v=await currentChange(port,{change_id:p.key});
      html+=row(v.subject+' · '+v.state+' · '+v.effect,'<p>'+esc(v.message)+'</p>');
    }
  }
  html+='<h2>从工作回查依据</h2>';
  html+=runs.map(r=>row(r.goal,'<p>'+esc(r.updated_at)+' · 第 '+r.revision+' 次记录</p><code>'+esc(r.run_id)+'</code>'+
    (cases.filter(c=>c.run_id===r.run_id).map(c=>'<p>'+esc(c.subject)+' · '+esc(causes[c.category])+
       ' · 第 '+c.revision+' 次记录<br><code>'+esc(c.id)+'</code></p>').join('')||
    '<p>暂无复核依据。需要时再补充。</p>'))).join('')||'<p>当前没有可回顾的执行。</p>';
  return template.replace(/<!-- review -->[\s\S]*?<!-- end -->/,()=>html);
}
