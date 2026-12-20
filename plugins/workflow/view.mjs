// The desktop view is inert HTML. It neither executes task text nor follows links.
import {roles,statuses} from './collaboration.mjs';
const entities={'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'};
function esc(v,limit=600) {
  const s=String(v??'');
  return (s.length>limit?s.slice(0,limit).replace(/[\uD800-\uDBFF]$/,'')+'…':s).replace(/[&<>"']/g,c=>entities[c]);
}
function timestamp(at) {
  if(!at||Number.isNaN(Date.parse(at)))return '';
  return new Date(Date.parse(at)+8*3600_000).toISOString().slice(5,16).replace('T',' ');
}
const bullets=values=>'<ol>'+values.map(s=>'<li>'+esc(s)+'</li>').join('')+'</ol>';
const field=(name,s)=>s?'<dt>'+name+'</dt><dd>'+esc(s)+'</dd>':'';
const fields=(name,xs)=>xs?.length?field(name,xs.join('\n')):'';

// A choice is useful only with the complete comparison. Do not cut a prompt
// before its last alternative or recommendation to fit a compact card.
function questions(values=[]) {
  let html='';
  for(const q of values.slice(0,5)) {
    const context=q.context&&q.context.length<=10000?esc(q.context,10000):'';
    const detail=context && html.length+context.length<=24000 ? context :
      '这里没有展示完整背景。请先在工作台「待决定」按标题查看原文，再做决定。';
    html+='<details class="question"><summary>'+esc(q.title,400)+'</summary><p>'+detail+'</p></details>';
  }
  if(values.length>5)html+='<p class="sub">另有 '+(values.length-5)+' 项，请到工作台「待决定」查看完整记录。</p>';
  return html;
}

function corrections(values=[]) {
  if(!values.length)return '';
  const latest=esc(values.at(-1),2400);
  const more=values.length>1?'\n此前还有 '+(values.length-1)+' 次纠正，可在本次执行历史中回看。':'';
  return '<dt>最新纠正</dt><dd>'+latest+more+'</dd>';
}

function teamInfo(team) {
  if(!team)return '';
  const {mode,coordinator,handoffs}=team;
  if(!handoffs.length)return mode==='solo'?field('协作方式','单人自查 · '+coordinator):'';
  const entries=handoffs.slice(-12).map(h=>'<dt>'+esc(roles[h.role])+'</dt><dd>'+
    esc(h.actor,80)+' · '+esc(statuses[h.status])+(h.recheck?' · 需重新核对':'')+
    '<br>'+esc(h.scope,180)+(h.evidence?'<br>回传　'+esc(h.evidence,240):'')+'</dd>').join('');
  return field('发起协调',coordinator)+entries+
    (handoffs.length>12?field('完整分工','请在工作流的 resume 查看全部参与者和原始依据。'):'');
}

function card(row) {
  const done=row.state==='已交付', pending=row.pending||[], d=row.detail;
  const state=row.state==='进行中'&&pending.length?'待决定':row.state;
  const tone=done?'quiet':['进行中','已复核'].includes(state)?'':'warn';
  const heading='<div class="tagline"><span class="project">'+esc(row.project||'原项目待核对',80)+'</span>'+
    '<span>'+esc(row.actor||'待核对',80)+'</span><span>'+esc(row.profile)+'</span>'+
    '<time>'+esc(timestamp(row.reported_at))+'</time></div>';
  const line=(name,value,kind='')=>'<div class="row '+kind+'"><span class="label">'+name+'</span><span>'+esc(value,280)+'</span></div>';
  const summary=heading+'<div class="line"><strong>'+esc(row.title,150)+'</strong><span class="badge '+tone+'">'+esc(state)+'</span></div>'+
    line('目标',row.goal||'待核对')+line(done?'交付':'进展',row.latest||'记录无法解析')+
    (pending.length?line('待决定',pending[0]+(pending.length>1?' 等 '+pending.length+' 项':''),'decision'):'')+
    (done?'':line('下一步',row.next,'next'));
  let body='';
  if(d) {
    body='<dl>'+field('原始目标',row.original_goal||row.goal)+field('动机',d.why)+fields('确认边界',d.boundaries)+
      field('授权阶段',d.authorization)+field('最初授权',d.original_authorization!==d.authorization&&d.original_authorization)+fields('原始依据',d.basis)+field('当前行动',d.action)+field('对应交付',d.deliverable)+
      teamInfo(d.collaboration)+
      field('最新发现',d.observation&&[d.observation.summary,d.observation.source,d.observation.impact].join(' · '))+
      fields('方向调整',d.changes?.map(c=>[c.before+' → '+c.proposed,c.reason,c.impact,c.resolution||'待决定'].join(' · ')))+
      corrections(d.corrections)+field('验收场景',d.acceptance)+field('本次核对',d.alignment)+
      fields('已有决定',d.decisions)+fields('待验证',row.assumptions)+fields('项目资料',d.materials)+field('资料整理',d.documents)+'</dl>';
    if(d.review) body+='<h3>独立复核'+(d.review.stale?' · 需重查':'')+'</h3><p>'+esc(d.review.request.question)+'</p>'+
      (d.review.response?'<p>'+esc(d.review.response.actor)+' · '+esc(d.review.response.findings)+'</p>':'');
    body+=questions(d.questions);
    const blockers=d.blockers.filter(b=>!d.questions?.some(q=>b==='待决定 · '+q.title));
    if(blockers.length)body+='<div class="alert">'+(done?'交付时提醒':'交付前提醒')+'<br>'+blockers.slice(0,5).map(s=>esc(s,160)).join('<br>')+'</div>';
    body+='<h3>验收和依据</h3>'+bullets(d.checks.map((q,i)=>q+'　'+(d.evidence[i]||'尚未登记')));
  } else body='<div class="alert">'+esc(row.next)+'</div>';
  const ids={project_id:row.project_id,work_id:row.work_id,run_id:row.run_id};
  const handoff=row.instance?'请用工作流的 instance 读取本次执行。按原目标、固定版本、未决问题和上一步回执继续。':d?'请读取工作台的工作流插件说明，用 resume 核对下列工作。先对齐原目标、已决定与待决定事项、纠正、未结分工与下一步。已有回传按需核实，按最新授权继续。':
    '请先用 get_todo 查看工作台原待办并核对项目与备注，不覆盖原记录。';
  return '<details class="work"><summary><div class="sheet">'+summary+'</div></summary><div class="inner">'+
    body+'<h3>交给下一个会话</h3><p class="sub">选中下方文字复制。接手方从工作台取回完整记录。</p>'+
    '<div tabindex="0" class="copy">'+esc(handoff+'\n'+JSON.stringify(ids))+'</div></div></details>';
}

function section(rows,limit) {
  let result='', shown=0;
  for(const row of rows) {
    const next=card(row);
    if(result.length+next.length>limit)break;
    result+=next;shown++;
  }
  if(shown<rows.length)result+='<p class="sub">还有 '+(rows.length-shown)+' 项。通过 list 按项目查看完整清单。</p>';
  return result;
}

// Replace only fixed template regions, never interpret data as a replacement pattern.
export function render(template,flows,rows) {
  const finished=r=>['已交付','已中止','尝试失败'].includes(r.state);
  const done=rows.filter(finished);
  const live=rows.filter(r=>!finished(r));
  const attention=live.filter(r=>r.pending?.length||!['进行中','已复核'].includes(r.state)).length;
  const top='<header><div><h1>各会话的工作进展</h1>'+
    '<p class="sub">'+(rows.some(r=>r.next_offset)?'仅显示最近部分工作 · 可按项目查看 · ':'')+'最近登记在前 · 上海时间 · 展开查看目标、验收依据和交接内容</p></div>'+
    '<div class="line"><span class="badge">未完成 '+live.length+'</span>'+
    (attention?'<span class="badge warn">需关注 '+attention+'</span>':'')+'</div></header>';
  const ledger=live.length?section(live,95000):'<section class="block"><h2>目前没有接入工作流的进行中任务</h2>'+
    '<p>请外部 Agent 先核对项目和现有待办，再对需要交付的工作使用 begin。已有普通待办保留原样。</p></section>';
  const history=done.length?'<details class="history"><summary>已结束的执行　'+done.length+' 项</summary>'+
    section(done.slice(0,8),28000)+(done.length>8?'<p class="sub">显示最近 8 项。其余可在已完成待办中查阅。</p>':'')+'</details>':'';
  const profiles=flows.profiles.map(p=>'<div class="type"><b>'+esc(p.name)+'</b><p>'+esc(p.focus)+'</p>'+
    '<details><summary>验收问题</summary>'+bullets(p.checks)+'</details></div>').join('');
  return template.replace('<details class="guide" open>','<details class="guide">')
    .replace(/<!-- profiles:start -->[\s\S]*?<!-- profiles:end -->/,()=>profiles)
    .replace('<!-- checks -->',()=>'<details class="common"><summary>共同步骤 · '+esc(flows.version)+'</summary>'+bullets(flows.common)+'</details>')
    .replace(/<!-- workspace:start -->[\s\S]*?<!-- workspace:end -->/,()=>top+ledger+history);
}
