// The desktop view is inert HTML. It neither executes task text nor follows links.
import {roles,statuses} from './collaboration.mjs';
import {intents} from './quality.mjs';
import {stepsFor} from './rules.mjs';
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

const origin={first:'首份方案',self:'自行修正',user:'用户纠正',unknown:'来源未核实',new_request:'新增要求'};
function qualitySummary(q){
  if(!q)return '旧执行未登记经验检查';
  if(q.status==='none')return '开工时没有匹配的经验';
  if(!q.items.length)return '开工时未能核对适用经验';
  if(q.pending.length)return '待核对 · '+q.pending.map(p=>intents[p.intent]+'前'+p.reason).join('、');
  const latest=[...new Map(q.checkpoints.map(c=>[c.intent,c])).values()].filter(c=>!c.omitted);
  if(!latest.length)return '按用户明确的范围排除';
  const missing=latest.filter(c=>!c.action_record?.proof);
  if(missing.length)return missing.map(c=>intents[c.intent]).join('、')+'已检查，缺少行动依据';
  if(q.checkpoints.some(c=>!c.passed&&!c.omitted))return '检查遗漏已补齐，保留首次记录';
  return '已登记检查和行动依据';
}

function receiptText(r){
  if(!r)return '';
  if(r.saved)return '复盘回执已核对 · 反馈第 '+r.revision+' 版。实际效果见工作复盘。';
  if(r.state==='legacy')return '旧执行保留原记录，不补算采用效果。';
  if(r.state==='unknown')return '复盘回执待核对。按原编号回查，不重复提交成果。';
  if(r.state==='unavailable'||r.state==='restricted')return '无法读取原回执。请核对两个插件的版本与本机授权。';
  return '复盘尚未确认。请核对本机授权，同项目下次开工或登记进展时会尝试恢复。';
}

// The host displays this as plain text. Keep the full export in markdown,
// and the selected attempt's receipt separate from the current task outcome.
export function auditMessage(a,r){
  const q=a.task_quality;
  const brief=v=>String(v||'').replace(/\s+/g,' ').slice(0,180).replace(/[\uD800-\uDBFF]$/,'');
  const lines=[brief(a.goal),(a.delivered?'已有交付回执':'尚未核实交付')+' · 共 '+a.attempts_count+' 次执行',
    a.result&&'交付记录　'+brief(a.result),qualitySummary(q),q?.note,...a.gaps];
  for(const item of q?.items||[])lines.push(item.subject+' · 第 '+item.version+' 版 · '+item.change_id,
    '要求　'+brief(item.after),'采用依据　'+brief(item.basis));
  for(const d of Object.values(a.dimensions)){
    const problem=d.violations.at(-1);
    lines.push(d.label+'　'+(problem?'发现 '+d.violations.length+' 处偏差 · '+brief(problem.text):
      d.status==='observed'?'有记录':'证据不足'));
  }
  lines.push(a.user_corrections?'已记录用户纠正 '+a.user_corrections+' 次':'用户提醒次数未核实');
  for(const f of a.feedback.slice(-3))lines.push('反馈 '+f.revision+' · '+origin[f.origin]+
    (f.superseded_by?'（已由反馈 '+f.superseded_by+' 修订）':'')+'　'+brief(f.correction));
  if(a.run_id&&a.run_id!==a.task_run_id)lines.push('上方按最新一次执行汇总。以下只核对所选执行。');
  if(r)lines.push('执行 '+r.run_id,receiptText(r),!r.saved&&r.request_id&&'回执编号　'+r.request_id);
  return lines.filter(Boolean).join('\n');
}

function actionInfo(c){
  const a=c.action_record;
  if(!a)return c.passed?'<br><span class="sub">尚未找到与本次检查对应的行动依据</span>':'';
  return '<br><b>行动 '+a.revision+' · '+esc(timestamp(a.at))+' · '+esc(a.actor)+'</b>　'+
    esc(a.summary,260)+'<br>'+(a.proof?'有登记依据':'行动依据不足')+
    (a.source_revisions.length?' · 进展 '+esc(a.source_revisions.join('、')):'')+
    a.evidence.slice(0,3).map(v=>'<br>'+esc(v,220)).join('')+
    (a.evidence_count>3?'<br>其余依据请按事件编号查原执行。':'');
}

function qualityInfo(q,receipt) {
  if(!q||q.status==='none')return '';
  if(!q.items.length)return '<details><summary>开工时未能核对适用经验</summary><p>'+esc(q.note)+
    ' 可在「查看任务审计」回查，或核对本机两个插件的版本与授权。</p></details>';
  const history=q.checkpoints;
  const visible=history.length>6?[history[0],...history.slice(-5)]:history;
  return '<details class="common"><summary>这次用了哪些经验 · '+esc(qualitySummary(q))+'</summary><div class="inner">'+
    (q.note?'<p>'+esc(q.note)+'</p>':'')+
    q.pending.filter(p=>p.missing.length).map(p=>'<p>'+esc(intents[p.intent])+'前待核对　'+esc(p.missing.join('、'))+'</p>').join('')+
    q.items.map(r=>'<p><b>'+esc(r.subject)+' · 第 '+esc(r.version)+' 版</b><br>'+esc(r.after)+
      (r.reason?'<br>适用理由　'+esc(r.reason):'')+
      '<br>适用范围　'+esc(q.task_type)+' · '+esc(r.scope)+'<br>依据　'+esc(r.basis)+
      '<br>核对　'+esc(r.when.map(v=>intents[v]).join('、'))+'前 · '+esc(r.required.join('、'))+
      '<br><span class="sub">改进 '+esc(r.change_id)+(r.source?' · 原依据 '+esc(r.source):'')+'</span></p>').join('')+
    visible.map(c=>'<p><b>第 '+c.revision+' 条 · '+esc(timestamp(c.at))+' · '+esc(intents[c.intent])+
      ' · '+esc(origin[c.origin])+'</b><br>'+esc(c.proposal)+'<br>'+esc(c.actor)+' · '+
      (!c.valid?'原依据已变化':c.omitted?'按用户范围不执行':c.timing==='after'?'事后补记':c.passed?'已列明依据':'仍有缺项')+
      (c.source?' · '+esc(c.source):'')+c.checks.map(s=>
        s.covered.map(v=>'<br>'+esc(v.item)+'　'+esc(v.evidence,220)).join('')+
        s.exceptions.map(v=>'<br>例外　'+esc(v.item)+' · '+esc(v.source,220)).join('')+
        (s.missing.length?'<br>缺少　'+esc(s.missing.join('、')):'')).join('')+actionInfo(c)+'</p>').join('')+
    (history.length>visible.length?'<p>节选首条和最近五条，请在原任务查看完整执行。</p>':'')+
    (receipt?'<p>'+esc(receiptText(receipt))+'</p>':'')+
    '<p class="sub">按交接文字中的编号打开「查看任务审计」。实际结果与授权仍需对照原材料核实。</p></div></details>';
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
    (h.artifact?'<br>实现成果　'+esc(h.artifact,240):'')+
    (h.procedure?'<br>实测操作　'+esc(h.procedure,240):'')+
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

const targetNames={draft:'草案',final:'正式定稿',cause:'查明原因',repair:'修复并回归'};
function routeLine(route){
  if(!route?.steps.length)return '';
  const label=targetNames[route.target]||route.name;
  return '<div class="trail" aria-label="'+esc(label)+'">'+route.steps.map((step,i)=>{
    const done=route.completed[i],current=route.next?.id===step.id;
    return '<span'+(done?' class="done"':current?' aria-current="step"':'')+'>'+
      (done?'✓ ':current?'待做 · ':'')+esc(step.name)+'</span>';
  }).join('')+'</div>';
}
function routeInfo(route){
  if(!route)return '';
  const target=targetNames[route.target];
  const steps=route.completed.map((s,i)=>'<p><b>'+esc(route.steps[i].name)+'</b>　'+esc(s.summary,240)+
    '<br><small>'+esc(s.actor)+' · 记录 '+esc(s.revision)+(s.source?' · '+esc(s.source,240):'')+'</small>'+
    (s.evidence?.length?'<br>'+esc(s.evidence.join(' · '),360):'')+'</p>').join('');
  const history=route.transfers.slice(-5).map(t=>'<p><b>转入'+esc(t.name)+
    (t.target?' · '+esc(targetNames[t.target]):'')+'</b>　'+esc(t.reason,200)+'<br>沿用　'+esc(t.carry,400)+
    (t.source?'<br>依据　'+esc(t.source,280):'')+'<br><small>记录 '+esc(t.revision)+
    (t.retained?' · 延续 '+esc(t.retained)+' 步':'')+'</small></p>').join('');
  return '<details class="common"><summary>流程选择与依据'+(target?' · '+esc(target):'')+
    (route.transfers.length?' · 已切换 '+route.transfers.length+' 次':'')+'</summary><div class="inner">'+
    '<p>'+esc(route.name)+'　'+esc(route.reason)+'</p>'+history+
    (route.transfers.length>5?'<p>这里只显示最近五次切换，可从原执行回看全部记录。</p>':'')+steps+'</div></details>';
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
    routeLine(d?.route)+
    (d&&state!==d.agreement?.label?line('授权',d.agreement?.label||'未登记确认阶段，按原约定核对'):'')+
    line('目标',row.goal||'待核对')+line(done?'交付':'进展',row.latest||'记录无法解析')+
    (people.length?line('分工',people.map(h=>roles[h.role]+' '+h.actor+' · '+statuses[h.status]+
      (h.verification==='reported'?'':'（未核实）')).join('、')):'')+
    (missing.length?line('待回传',missing.map(role=>roles[role]).join('、')+' · 未核实','decision'):'')+
    (pending.length?line('待决定',pending[0]+(pending.length>1?' 等 '+pending.length+' 项':''),'decision'):'')+
    (done?'':line('下一步',row.next,'next'));
  let body='';
  if(d) {
    const entry=row.connection;
    body=routeInfo(d.route)+qualityInfo(d.quality,d.retrospective)+'<dl>'+field('工作流接入',entry&&[entry.label,entry.run_version,
      entry.started_at&&'开工 '+timestamp(entry.started_at),entry.revision&&'执行记录第 '+entry.revision+' 版'].filter(Boolean).join(' · '))+
      field('参考方法',d.method&&d.method.object.id+' · v'+d.method.version)+
      fields('依赖与权限',d.method_checks?.map(check=>check.warning))+
      field('原始目标',row.original_goal||row.goal)+field('动机',d.why)+fields('确认边界',d.boundaries)+
      field('需核对目标',d.scope_guard?.message)+
      field('本次单人例外（客户端登记，未核实原话）',d.route?.solo_basis&&[d.route.solo_basis.scope,
        d.route.solo_basis.reason,d.route.solo_basis.source,d.route.solo_basis.quote].filter(Boolean).join(' · '))+
      field('实测版本',d.route?.completed?.find(s=>s.id==='check')?.version)+
      field('实测操作',d.route?.completed?.find(s=>s.id==='check')?.procedure)+
      field('未独立验证',d.route?.completed?.find(s=>s.id==='check')?.limits)+
      field('逐项核对',d.coverage&&('第 '+(d.coverage.numbers?.join('、')??d.coverage.first+' 至 '+d.coverage.last)+' 项 · '+(d.coverage.complete?'已登记':'尚缺依据')))+
      fields('逐项依据',d.coverage?.entries.map(s=>[s.section,s.source,s.requirement,s.evidence,s.gap&&'缺口 · '+s.gap].filter(Boolean).join('　')))+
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

function accessInfo(version,clients) {
  const outside=clients?.items||[];
  const label=outside.length?(outside.some(x=>x.connection.state==='unknown')?'外部执行待核对':'外部执行未接入工作流')+' · '+outside.length+' 项':'哪些工作能在这里看见？';
  return '<details class="common"><summary>'+label+'</summary><div class="inner">'+
    '<p>本机工作流 '+esc(version)+' 可用。已接入的任务展开可查开工时间和原版本。旧版记录沿用原约定，不补算新检查。</p>'+
    '<p>只列已绑定待办的外部执行。只能检查通过插件提交的动作。普通手动工作不计入，外部对话和绕过工作台的行动无法观察。</p>'+
    (outside.length?'<p>同一待办可以有多次执行。请按编号和时间分别核对，不能据此认定已接续。确有新的获准工作，再用原待办开工。</p>'+
      outside.map(({title,connection:c})=>'<p><b>'+esc(title,160)+'</b><br><span class="sub">项目 '+esc(c.project_id)+
        ' · 待办 '+esc(c.work_id)+' · 外部执行 '+esc(c.external_run_id)+' · '+esc(timestamp(c.external_started_at))+
        (c.workflow_run_id?'<br>同一待办另有'+(c.workflow_run_id==='legacy'?'旧版备注':'工作流 '+esc(c.workflow_run_id))+
          (c.workflow_started_at?' · '+esc(timestamp(c.workflow_started_at)):''):'')+'</span></p>').join(''):'')+
    (clients?.unavailable?'<p>无法核对外部执行，接入情况未知。</p>':'')+
    (clients?.truncated?'<p>仅核对最近部分外部执行。用 catalog 指定项目和待办查看单项。</p>':'')+'</div></details>';
}

// Replace only fixed template regions, never interpret data as a replacement pattern.
export function render(template,flows,rows,clients) {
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
    '<details><summary>步骤与交付要求</summary>'+bullets([...stepsFor(p.id).map(s=>s.name+' · '+s.help),...p.checks])+'</details></div>').join('');
  return template.replace('<details class="guide" open>','<details class="guide">')
    .replace(/<!-- profiles:start -->[\s\S]*?<!-- profiles:end -->/,()=>profiles)
    .replace('<!-- checks -->',()=>'<details class="common"><summary>共同步骤 · '+esc(flows.version)+'</summary>'+bullets(flows.common)+'</details>')
    .replace(/<!-- workspace:start -->[\s\S]*?<!-- workspace:end -->/,()=>top+accessInfo(flows.version,clients)+ledger+history);
}
