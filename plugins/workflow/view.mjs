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
const field=(name,s,limit)=>s?'<dt>'+name+'</dt><dd>'+esc(s,limit)+'</dd>':'';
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
  const requirements=fields('必需分工',team.required_roles?.map(role=>roles[role]))+
    fields('缺少回传',team.missing_roles?.map(role=>roles[role]));
  if(!handoffs.length)return requirements+field('协作方式',mode==='solo'?'单人自查 · '+coordinator:'优先协作 · '+coordinator+' · 未登记独立分工');
  const entries=handoffs.slice(-12).map(h=>'<dt>'+esc(roles[h.role])+'</dt><dd>'+
    esc(h.actor,80)+' · '+esc(statuses[h.status])+(h.recheck?' · 需重新核对':'')+
    (h.status==='withdrawn'?'':h.verification==='reported'?' · 客户端已报送依据':' · 未核实')+
    '<br>'+esc(h.scope,180)+(h.dispatch?'<br>派发　'+esc(h.dispatch,220):'<br>派发依据未登记')+
    (h.evidence?'<br>'+(h.status==='withdrawn'?'撤回原因':'回传')+'　'+esc(h.evidence,240):'')+
    (h.retained?'<br>沿用依据　'+esc(h.retained.reason,220):'')+'</dd>').join('');
  return field('发起协调',coordinator)+requirements+entries+
    (handoffs.length>12?field('完整分工','请在工作流的 resume 查看全部参与者和原始依据。'):'');
}

function acceptanceInfo(d) {
  const b=d.acceptance_basis;
  let html='<h3>验收和依据</h3>';
  if(b) {
    html+='<p>'+esc(b.label)+(b.evidence_by?' · 依据登记人 '+esc(b.evidence_by):'')+'</p>';
    if(b.reviewers.length)html+=bullets(b.reviewers.map(r=>r.actor+' · '+
      (r.channel==='submit_review'?'署名提交复核意见':(r.recorded_by||'登记人待核对')+' 汇总')+
      ' · '+(statuses[r.status]||'待核对')+(r.recheck?' · 需重查':r.verification==='reported'?'':' · 未核实')+
      (r.dispatch_missing?' · 未登记派发依据':'')));
    if(b.unanswered.length)html+='<p>第 '+esc(b.unanswered.join('、'))+' 项尚无登记依据</p>';
    html+='<p class="sub">'+esc(b.limitations)+'</p>';
  }
  return html+bullets(d.checks.map((q,i)=>q+'　'+(d.evidence[i]||'尚未登记')));
}

function agreementInfo(a){
  if(!a)return field('确认记录','未登记确认阶段。按开工时的约定核对用户授权。');
  const s=a.restatement;
  return field('当前阶段',a.label)+field('计划要求',a.plan_required?'先审计划，再确认实施授权':'按用户明确授权推进')+
    (s?field(a.stage==='align'?'待修订复述':'需求复述',s.why,2000)+
      field('谁怎么用',s.users,2000)+field('期望结果',s.outcome,2000)+field('本轮范围',s.scope,2000):'')+
    field('确认依据',a.confirmation,2400)+field('提交计划',a.plan,2400)+field('审批依据',a.plan_approval,2400)+
    field('推进依据',a.authorization_source!==a.confirmation&&a.authorization_source!==a.plan_approval&&a.authorization_source)+
    field('此前确认',a.previous?.confirmation);
}

function card(row) {
  const done=row.state==='已交付', pending=row.pending||[], d=row.detail;
  const state=row.state==='进行中'&&pending.length?'待决定':row.state;
  const tone=done?'quiet':['进行中','已复核'].includes(state)?'':'warn';
  const heading='<div class="tagline"><span class="project">'+esc(row.project||'原项目待核对',80)+'</span>'+
    '<span>'+esc(row.actor||'待核对',80)+'</span><span>'+esc(row.profile)+(row.version?' · '+esc(row.version):'')+'</span>'+
    '<time>'+esc(timestamp(row.reported_at))+'</time></div>';
  const line=(name,value,kind='')=>'<div class="row '+kind+'"><span class="label">'+name+'</span><span>'+esc(value,280)+'</span></div>';
  const people=d?.collaboration?.handoffs.filter(h=>h.status!=='withdrawn')||[];
  const missing=d?.collaboration?.missing_roles||[];
  const summary=heading+'<div class="line"><strong>'+esc(row.title,150)+'</strong><span class="badge '+tone+'">'+esc(state)+'</span></div>'+
    (d&&state!==d.agreement?.label?line('授权',d.agreement?.label||'未登记确认阶段，按原约定核对'):'')+
    line('目标',row.goal||'待核对')+line(done?'交付':'进展',row.latest||'记录无法解析')+
    (people.length?line('分工',people.map(h=>roles[h.role]+' '+h.actor+' · '+statuses[h.status]+
      (h.verification==='reported'?'':'（未核实）')).join('、')):'')+
    (missing.length?line('待回传',missing.map(role=>roles[role]).join('、')+' · 未核实','decision'):'')+
    (pending.length?line('待决定',pending[0]+(pending.length>1?' 等 '+pending.length+' 项':''),'decision'):'')+
    (done?'':line('下一步',row.next,'next'));
  let body='';
  if(d) {
    body='<dl>'+field('原始目标',row.original_goal||row.goal)+field('动机',d.why)+fields('确认边界',d.boundaries)+
      agreementInfo(d.agreement)+field(d.agreement?'开工约定':'原授权',d.agreement?d.original_authorization:d.authorization)+
      field('最初授权',!d.agreement&&d.original_authorization!==d.authorization&&d.original_authorization)+
      fields('原始依据',d.basis)+field('最近登记',d.operation&&d.operation.actor+' · '+d.operation.summary)+
      field('当前行动',d.action)+field('对应交付',d.deliverable)+fields('全部交付项',d.deliverables)+
      teamInfo(d.collaboration)+
      field('最新发现',d.observation&&[d.observation.summary,d.observation.source,d.observation.impact].join(' · '))+
      fields('方向调整',d.changes?.map(c=>[c.before+' → '+c.proposed,c.reason,c.impact,c.resolution||'待决定'].join(' · ')))+
      corrections(d.corrections)+field('验收目标',d.acceptance)+field('本次核对',d.alignment)+
      fields('已有决定',d.decisions)+fields('待验证',row.assumptions)+fields('项目资料',d.materials)+field('资料整理',d.documents)+'</dl>';
    if(d.review) body+='<h3>独立复核'+(d.review.stale?' · 需重查':'')+'</h3><p>'+esc(d.review.request.question)+'</p>'+
      (d.review.response?'<p>'+esc(d.review.response.actor)+' · '+esc(d.review.response.findings)+'</p>':'');
    body+=questions(d.questions);
    const blockers=d.blockers.filter(b=>!d.questions?.some(q=>b==='待决定 · '+q.title));
    if(blockers.length)body+='<div class="alert">'+(done?'交付时提醒':'交付前提醒')+'<br>'+blockers.slice(0,5).map(s=>esc(s,160)).join('<br>')+'</div>';
    body+=acceptanceInfo(d);
  } else body='<div class="alert">'+esc(row.next)+'</div>';
  const ids={project_id:row.project_id,work_id:row.work_id,run_id:row.run_id};
  const handoff=row.instance?'请用工作流的 instance 读取本次执行。按原目标、固定版本、未决问题和上一步回执继续。':d?'请先读工作流插件说明，用 resume 核对原目标、复述、授权阶段、决定、纠正和未结分工。对照完整目标核实验收意见和缺口，已有充分且仍适用的证据直接沿用。用 check 核对下一步，未获明确授权不得实施。':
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
  const attention=live.filter(r=>r.pending?.length||r.detail?.collaboration?.missing_roles?.length||
    !['进行中','已复核'].includes(r.state)).length;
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
