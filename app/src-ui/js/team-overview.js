/* Team plans are shared calendar days. Personal dates and activity never enter this view. */
window.TeamOverview=(()=>{
  const esc=value=>String(value??'').replace(/[&<>"]/g,ch=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;'}[ch]));
  const iso=date=>date.getUTCFullYear()<1||date.getUTCFullYear()>9999?'':date.toISOString().slice(0,10);
  const byDate=(a,b)=>!a&&!b||a===b?0:!a?1:!b?-1:a<b?-1:1;
  const offset=(day,count)=>iso(new Date(Date.parse(day)+count*86400000));
  const monday=day=>offset(day,-((new Date(day).getUTCDay()+6)%7));
  const month=day=>day.slice(0,7)+'-01';
  const short=day=>day?day.slice(5).replace('-','/'): '未定';
  const range=(start,end)=>start&&end?short(start)+' – '+short(end):
    start?'开始 '+short(start):end?'预计 '+short(end):'未排期';
  const statuses={todo:'待开始',doing:'进行中',done:'已交付'};
  const days='一二三四五六日';
  const person=(c,id)=>c.name(id)+(id===c.data.me.id?' · 我':'');
  const unscheduled=t=>!t.planned_start&&!t.planned_end;
  const taskAttrs=t=>`data-team="task" data-id="${esc(t.id)}"`;
  const attrs=(action,id='')=>`data-overview="${action}" data-id="${esc(id)}"`;
  const control=(action,id,label,active)=>`<button type="button" ${attrs(action,id)}
    ${active===undefined?'':'aria-pressed="'+active+'"'}>${esc(label)}</button>`;
  const button=(t,html)=>`<button type="button" ${taskAttrs(t)}>${html}</button>`;

  function change(state,el,today) {
    const {overview:action,id}=el.dataset;
    const anchor=state.anchor||today;
    switch(action){
      case 'prev':case 'next':{
        const calendar=state.view==='calendar';
        const d=new Date(calendar?month(anchor):anchor);
        const n=action==='prev'?-1:1;
        if(calendar)d.setUTCMonth(d.getUTCMonth()+n);
        else d.setUTCDate(d.getUTCDate()+14*n);
        state.anchor=iso(d)||(n<0?'0001-01-01':'9999-12-31');
        break;
      }
      case 'timeline':case 'calendar':state.view=action;break;
      case 'today':state.anchor=null;break;
      case 'phase':case 'member':case 'milestone':state[action]=state[action]===id?null:id;break;
      case 'unscheduled':state.unscheduled=!state.unscheduled;break;
      case 'reset':state.member=null;state.milestone=null;state.unscheduled=false;break;
      default:return false;
    }
    return true;
  }

  function model(c,today) {
    const within=row=>row.project_id===c.project.id;
    const phases=(c.data.phases||[]).filter(within).sort((a,b)=>byDate(a.start_date,b.start_date));
    const milestones=(c.data.milestones||[]).filter(within).sort((a,b)=>byDate(a.target_date,b.target_date));
    const byMilestone=new Map(milestones.map(m=>[m.id,m]));
    const lists=()=>new Map(c.tasks.map(t=>[t.id,[]]));
    const following=lists(),issues=lists(),impact=lists();
    const note=(t,txt)=>issues.get(t.id).push(txt);
    const threatened=new Set(),propagate=new Map(),overdueNotes=new Map();
    const risk=(t,txt)=>{note(t,txt);threatened.add(t);};
    const block=(t,txt)=>{risk(t,txt);propagate.set(t,txt);};
    for(const t of c.tasks){
      const m=byMilestone.get(t.milestone_id);
      const end=t.planned_end;
      for(const dep of t.depends_on)following.get(dep)?.push(t);
      if(t.status==='done')continue;
      if(t.blocked_reason)block(t,'受阻 · '+t.blocked_reason);
      if(t.due_date&&t.due_date<today){
        const over='已过截止日 '+short(t.due_date);
        overdueNotes.set(t.id,over);
        if(!end||end<today)block(t,over);
        else risk(t,over);
      }
      if(end&&t.due_date&&end>t.due_date)risk(t,`预计 ${short(end)} 完成，晚于截止 ${short(t.due_date)}`);
      if(end&&m?.target_date&&!m.done_at&&end>m.target_date)risk(t,`预计 ${short(end)} 完成，晚于「${m.title}」目标日 ${short(m.target_date)}`);
    }
    // A conflict on A → B does not delay A → C. Only B's successors
    // inherit that warning. Keep the source dates, never shift any plan.
    for(const t of c.tasks){
      if(t.status==='done')continue;
      for(const id of t.depends_on){
        const parent=c.byId.get(id);
        if(!parent||parent.status==='done')continue;
        if(parent.planned_end&&t.planned_start&&parent.planned_end>t.planned_start){
          const deadline=parent.due_date?'（截止 '+short(parent.due_date)+'）':'（截止未定）';
          const reason=`${c.name(parent.assignee_id)}「${parent.title}」预计 ${short(parent.planned_end)} 完成${deadline}，晚于 ${c.name(t.assignee_id)}「${t.title}」计划开始 ${short(t.planned_start)}`;
          note(parent,reason);
          impact.get(id).push(t);
          block(t,reason);
        }
      }
    }
    // Map iteration visits newly added successors. Each task propagates
    // once, even when several branches meet or a reference is malformed.
    for(const [parent,source] of propagate){
      const direct=new Set(impact.get(parent.id));
      for(const child of following.get(parent.id)){
        if(child.status==='done'||direct.has(child))continue;
        impact.get(parent.id).push(child);
        risk(child,`等待 ${c.name(parent.assignee_id)}「${parent.title}」，需核对后续安排 · ${source}`);
        if(!propagate.has(child))propagate.set(child,source);
      }
    }
    const affected=new Set(c.tasks.filter(t=>issues.get(t.id).length));
    return {phases,milestones,byMilestone,following,issues,affected,threatened,impact,overdueNotes};
  }

  // One entry per affected task, even if it is both late and blocked.
  // Do not apply schedule filters here. Home should always surface a risk.
  function attention(c,today){
    const {issues,phases,milestones,overdueNotes}=model(c,today);
    const horizon=offset(today,6)||'9999-12-31';
    const items=[];
    let overdue=0,soon=0,blocked=0;
    const add=(kind,id,title,owner,due,reasons=[])=>{
      const dated=due&&due<=horizon;
      if(!dated&&!reasons.length)return;
      if(reasons.length)blocked++;
      if(dated){if(due<today)overdue++;else soon++;}
      const label=dated?[(due<today?'逾期':due===today?'今天截止':'即将截止')+' · '+short(due)]:[];
      items.push({kind,id,title,owner,due,reason:[...label,...reasons].join(' · ')});
    };
    for(const t of c.tasks){
      if(t.status==='done')continue;
      const waiting=c.waits(t);
      const reasons=issues.get(t.id).filter(x=>x!==overdueNotes.get(t.id));
      if(waiting.length)reasons.push('等待 '+waiting.map(id=>c.byId.get(id)?.title||'前置工作').join('、'));
      if(t.help_needed)reasons.push('需要 '+t.help_needed);
      add('task',t.id,t.title,t.assignee_id,t.due_date,reasons);
    }
    for(const m of milestones)if(!m.done_at)add('milestone',m.id,'里程碑 · '+m.title,m.owner_id,m.target_date);
    const active=phases.find(p=>p.id===c.project.current_phase_id);
    if(active)add('phase',active.id,'阶段 · '+active.title,c.project.owner_id,active.due_date);
    const labels=[overdue&&overdue+' 项逾期',blocked&&blocked+' 项受阻或有风险',soon&&soon+' 项近 7 天截止'].filter(Boolean);
    return {items:items.sort((a,b)=>byDate(a.due,b.due)),label:labels.join('　')};
  }

  function details(c,t,today) {
    const {byMilestone,issues,following,impact}=model(c,today);
    const m=byMilestone.get(t.milestone_id);
    const links=items=>items.map(row=>{
      const milestone=byMilestone.get(row.milestone_id);
      const fields=[c.name(row.assignee_id),statuses[row.status],range(row.planned_start,row.planned_end),
        row.due_date?'截止 '+row.due_date:'截止未定'];
      if(milestone)fields.push('◆ '+milestone.title+' · '+(milestone.target_date||'日期未定'));
      return button(row,`<b>${esc(row.title)}</b> · ${esc(fields.join(' · '))}`);
    }).join('');
    const next=following.get(t.id);
    const prev=t.depends_on.map(id=>c.byId.get(id)).filter(Boolean);
    const impacted=new Set(impact.get(t.id));
    for(const child of impacted)for(const row of impact.get(child.id))impacted.add(row);
    const other=next.filter(row=>!impacted.has(row));
    const unclear=prev.some(row=>row.status!=='done'&&(!row.planned_end||!t.planned_start));
    return `<section class="to-detail"><h3>团队计划</h3>
      <p>计划开始 ${esc(t.planned_start||'未定')}　预计完成 ${esc(t.planned_end||'未定')}　截止 ${esc(t.due_date||'未定')}</p>
      ${m?`<p>里程碑 · ${esc(m.title)} · ${esc(c.name(m.owner_id))}　目标日 ${esc(m.target_date||'未定')}${m.done_at?' · 已达成':''}</p>`:''}
      ${issues.get(t.id).map(reason=>`<p class="to-warning">${esc(reason)}</p>`).join('')}
      ${t.depends_on.length?`<h3>前置安排</h3>${links(prev)}`:''}
      ${prev.length<t.depends_on.length?'<p>部分前置工作暂不可见，请核对依赖。</p>':''}
      ${unclear&&t.status!=='done'?'<p>前置预计完成或本项计划开始待明确。</p>':''}
      ${impacted.size?`<h3 class="to-warning">受影响的后续工作</h3>${links([...impacted])}`:''}
      ${other.length?`<h3>后续工作</h3>${links(other)}`:''}</section>`;
  }

  function timeline(c,state,data,tasks,anchor,today) {
    const start=monday(anchor);
    const dates=Array.from({length:14},(_,i)=>offset(start,i));
    const cells=dates.map((date,i)=>`<i style="grid-column:${i+1}" class="${date===today?'today':i%7>4?'off':''}"></i>`).join('');
    function row(header,label,action,from,to,due,tone,extra=''){
      const full=from&&to;
      const first=from||to,last=to||from;
      const left=dates.findIndex(d=>d&&d>=first);
      const right=dates.findLastIndex(d=>d&&d<=last);
      const col=due?dates.indexOf(due):-1;
      const merged=col>=0&&to===due;
      const visible=first&&left>=0&&right>=left;
      const title=esc(label);
      return `<div class="to-row ${tone}"><div class="to-stub">${header}</div>
        <button type="button" class="to-row-link" ${action} title="${title}">${extra}<b>${title}</b>
          <small>${tone.includes('milestone')?'目标 '+esc(short(due)):esc(range(from,to))+(due?' · 截 '+esc(short(due)):'')}</small></button>
        <div class="to-track">${cells}
        ${visible?`<button type="button" ${action} aria-label="${title}" title="${title} · ${esc(range(from,to))}${merged?' · 截止 '+esc(due):''}" class="to-bar ${full?'':'partial'}"
          style="grid-column:${left+1}/${right+2}">${full?(right-left>=2?title:''):(from?'始':'完')}</button>`:''}
        ${merged?`<span class="to-flag" style="grid-column:${col+1}" aria-hidden="true" title="${title} · ${esc(due)}">⚑</span>`:
          col>=0?`<button type="button" ${action} class="to-flag" style="grid-column:${col+1}" title="${title} · ${esc(due)}" aria-label="${title} · ${esc(due)}">${tone.includes('milestone')?'◆':'⚑'}</button>`:''}
        ${!visible&&col<0?`<span class="to-out">${first||due?'此窗口外':'日期待定'}</span>`:''}</div></div>`;
    }
    const rows=[];
    for(const p of data.phases){
      const current=p.id===c.project.current_phase_id;
      rows.push(row(current?'当前阶段':'阶段',p.title,attrs('phase',p.id),p.start_date,p.end_date,p.due_date,current?'current':'phase'));
    }
    for(const m of data.visibleMilestones){
      rows.push(row('里程碑',m.title,attrs('milestone',m.id),null,null,m.target_date,'milestone '+(m.done_at?'done':data.risky(m)?'risk':''),m.done_at?'✓ ':''));
    }
    const byOwner=new Map();
    for(const t of tasks){
      const id=t.assignee_id||'';
      if(!byOwner.has(id))byOwner.set(id,[]);
      byOwner.get(id).push(t);
    }
    for(const [id,group] of [...byOwner].sort(([a],[b])=>Number(!a)-Number(!b))){
      const firstDate=t=>t.planned_start||t.planned_end||t.due_date;
      group.sort((a,b)=>byDate(firstDate(a),firstDate(b)));
      group.forEach((t,i)=>{
        const header=i?'':control('member',id,person(c,id),state.member===id);
        const tone=t.status==='done'?'done':data.affected.has(t)?'risk':t.status;
        rows.push(row(header,t.title,taskAttrs(t),t.planned_start,t.planned_end,t.due_date,
          tone+(i?' continued':''),`<span class="to-state">${esc(statuses[t.status])}</span>`));
      });
    }
    return `<div class="to-scroll" tabindex="0" aria-label="团队时间轴"><div class="to-grid">
      <div class="to-row to-axis"><span>负责人</span><span>计划与截止</span><div class="to-track">
      ${dates.map((date,i)=>`<span class="${date===today?'today':''}" title="${date}">${days[i%7]}<b>${date.slice(8)}</b></span>`).join('')}</div></div>
      ${rows.join('')}</div></div>
      <div class="to-key"><span>━ 计划区间</span><span>始 / 完 单端日期</span><span>◆ 里程碑</span><span>⚑ 截止</span><span class="to-warning">橙色提示风险</span></div>`;
  }

  function calendar(c,state,data,tasks,anchor,today){
    const first=month(anchor), start=monday(first);
    const count=new Date(Date.parse(first)).getUTCMonth();
    const dates=[];
    for(let i=0;i<42;i++){
      const d=offset(start,i);
      if(!d)break;
      if(i%7===0&&d>first&&new Date(d).getUTCMonth()!==count)break;
      dates.push(d);
    }
    const cells=new Map(dates.map(d=>[d,[]]));
    for(const p of data.phases){
      for(const d of new Set([p.start_date,p.end_date,p.due_date])){
        if(!cells.has(d))continue;
        const label=[p.start_date===d?'开始':'',p.end_date===d?'预计完成':'',p.due_date===d?'截止':''].filter(Boolean).join(' / ');
        cells.get(d).push(`<button type="button" ${attrs('phase',p.id)}>阶段${label} · ${esc(p.title)}</button>`);
      }
    }
    for(const m of data.visibleMilestones){
      cells.get(m.target_date)?.push(`<button type="button" class="milestone ${m.done_at?'done':data.risky(m)?'risk':''}" ${attrs('milestone',m.id)}>◆ ${esc(m.title)}<small>${esc(c.name(m.owner_id))}${m.done_at?' · 已达成':''}</small></button>`);
    }
    // Walk only the displayed month, including its adjacent partial weeks.
    for(const t of tasks){
      for(const d of dates){
        const interval=t.planned_start&&t.planned_end&&t.planned_start<d&&d<t.planned_end;
        const label=[t.planned_start===d?'开始':'',interval?'计划中':'',t.planned_end===d?'预计完成':'',t.due_date===d?'截止':''].filter(Boolean).join(' / ');
        if(!label)continue;
        cells.get(d).push(`<button type="button" ${taskAttrs(t)} class="${data.affected.has(t)?'risk':t.status}">
          ${esc(t.title)}<small>${esc(c.name(t.assignee_id))} · ${label}</small></button>`);
      }
    }
    return `<div class="to-scroll" tabindex="0" aria-label="团队月历"><div class="to-calendar">
      ${[...days].map(d=>'<b>周'+d+'</b>').join('')}
      ${dates.map(d=>`<div class="to-day ${d===today?'today':month(d)!==first?'outside':''}" data-date="${d}"><time datetime="${d}">${month(d)===first?d.slice(-2):short(d)}</time>${cells.get(d).join('')}</div>`).join('')}</div></div>`;
  }

  function render(c,state,today,actions={}){
    const data=model(c,today);
    const {milestones,byMilestone,phases,affected,issues,threatened}=data;
    const active=phases.find(p=>p.id===c.project.current_phase_id);
    const phase=phases.find(p=>p.id===state.phase);
    const member=state.member;
    const owners=[...new Set([...c.people.keys(),...c.tasks.map(t=>t.assignee_id||'')])];
    const filtered=byMilestone.get(state.milestone);
    const inScope=c.tasks.filter(t=>(!filtered||t.milestone_id===filtered.id)&&(member==null||(t.assignee_id||'')===member));
    const withoutPlan=inScope.filter(unscheduled);
    const tasks=state.unscheduled?withoutPlan:inScope;
    const visibleIds=new Set(tasks.map(t=>t.milestone_id));
    const linked=new Map(milestones.map(m=>[m.id,[]]));
    for(const t of c.tasks)if(t.status!=='done')linked.get(t.milestone_id)?.push(t);
    data.visibleMilestones=milestones.filter(m=>filtered?m===filtered:
      (member==null&&!state.unscheduled)||visibleIds.has(m.id)||member===m.owner_id);
    data.risky=m=>!m.done_at&&(m.target_date&&m.target_date<today||linked.get(m.id).some(t=>threatened.has(t)));
    const focus=filtered||data.visibleMilestones.find(m=>!m.done_at);
    const calendarMode=state.view==='calendar';
    const anchor=state.anchor||today;
    const first=monday(anchor),last=offset(first,13)||'9999-12-31';
    const heading=calendarMode?month(anchor).slice(0,7).replace('-',' 年 ')+' 月':
      first.slice(0,4)+' 年 '+short(first)+' – '+(first.slice(0,4)===last.slice(0,4)?short(last):last);
    const pending=tasks.filter(t=>t.status!=='done');
    const title=esc(active?.title||c.project.stage);
    const alerts=pending.filter(t=>affected.has(t)||c.waits(t).length);
    const horizon=offset(today,6)||'9999-12-31';
    const due=[],undated=[];
    for(const t of pending){
      if(t.due_date&&t.due_date<=horizon)
        due.push({day:t.due_date,action:taskAttrs(t),label:t.title,owner:c.name(t.assignee_id)});
      if(!t.due_date||unscheduled(t))undated.push(button(t,`<b>${esc(t.title)}</b>
        <small>${esc(c.name(t.assignee_id))} · ${esc(range(t.planned_start,t.planned_end))} · 截止 ${esc(short(t.due_date))}</small>`));
    }
    for(const m of data.visibleMilestones){
      if(m.done_at)continue;
      if(!m.target_date)undated.push(`<button type="button" ${attrs('milestone',m.id)}><b>◆ ${esc(m.title)}</b><small>${esc(c.name(m.owner_id))} · 目标日未定</small></button>`);
      else if(m.target_date<=horizon)due.push({day:m.target_date,action:attrs('milestone',m.id),label:'◆ '+m.title,owner:c.name(m.owner_id)});
    }
    // A prior phase has no implicit completion time. Its dates remain in the timeline.
    if(active&&(member==null||member===c.project.owner_id)&&!filtered&&!state.unscheduled){
      if(!active.due_date)undated.push(`<button type="button" ${attrs('phase',active.id)}><b>阶段 · ${esc(active.title)}</b><small>${esc(c.name(c.project.owner_id))} · 截止未定</small></button>`);
      else if(active.due_date<=horizon)due.push({day:active.due_date,action:attrs('phase',active.id),label:'阶段 · '+active.title,owner:c.name(c.project.owner_id)});
    }
    due.sort((a,b)=>byDate(a.day,b.day));
    const datedue=due.map(item=>`<button type="button" ${item.action}><small class="${item.day<today?'to-warning':''}">${esc(short(item.day))} ${item.day<today?'逾期':item.day===today?'今天截止':'截止'} · ${esc(item.owner)}</small><b>${esc(item.label)}</b></button>`).join('');
    const risk=alerts.map(t=>{
      const m=byMilestone.get(t.milestone_id);
      const waiting=c.waits(t).map(id=>{
        const parent=c.byId.get(id);
        if(!parent)return '前置工作暂不可见';
        const unknown=!parent.planned_end||!t.planned_start;
        return parent.title+(unknown?'（日期待明确）':'');
      });
      return button(t,`<b>${esc(c.name(t.assignee_id))} · ${esc(t.title)}</b>
        ${issues.get(t.id).map(reason=>`<small class="to-warning">${esc(reason)}</small>`).join('')}
        ${waiting.length?`<small>等待 ${esc(waiting.join('、'))}</small>`:''}
        ${m?`<small>关联 ${esc(m.title)} · ${esc(short(m.target_date))}</small>`:''}`);
    }).join('');
    const rail=(cls,label,n,html,empty)=>`<section class="${cls}"><h3>${label} <small>${n}</small></h3>${html||`<p>${empty}</p>`}</section>`;
    const relevant=focus?linked.get(focus.id):[];
    const incomplete=relevant.filter(t=>!t.planned_end).length;
    const latest=relevant.map(t=>t.planned_end).filter(Boolean).sort().at(-1);
    const atRisk=focus&&data.risky(focus);
    const overdue=focus?.target_date&&focus.target_date<today;
    const cause=relevant.find(t=>threatened.has(t));
    const focusPhase=focus&&phases.find(p=>p.id===focus.phase_id);
    return `<section class="to-overview" aria-label="团队全景">
      <div class="to-summary team-objective">
        <div>
          <small>当前阶段 · ${esc(c.name(c.project.owner_id))} · 已完成 ${c.tasks.filter(t=>t.status==='done').length} / ${c.tasks.length}</small>
          <h3>${active?control('phase',active.id,active.title,phase===active):title}
            ${active?`<small>${esc(range(active.start_date,active.end_date))} · 截止 ${esc(active.due_date||'未定')}</small>`:''}</h3>
          <p>${esc(active?.goal||c.project.goal)}</p>
          ${active?.goal&&c.project.goal!==active.goal?`<p>项目目标 · ${esc(c.project.goal)}</p>`:''}
          <p>进入下一阶段 · ${esc(active?.exit_criteria||c.project.exit_criteria)}</p>
          ${c.project.stage_reason?`<p>阶段依据 · ${esc(c.project.stage_reason)}</p>`:''}
        </div>
        <div class="to-focus">${focus?`<small>${filtered?'已选里程碑':'下一里程碑'} · ${esc(c.name(focus.owner_id))}${focusPhase?' · '+esc(focusPhase.title):''}</small>
          <h3>${control('milestone',focus.id,'◆ '+focus.title,!!filtered)} <small>${esc(focus.target_date||'日期未定')}</small></h3>
          <p>${esc(focus.acceptance)}</p>
          ${focus.done_at?`<p>已达成 · ${esc(focus.result)}</p>`:
            `<p class="${atRisk?'to-warning':''}">${overdue?'目标日已过 · ':atRisk?'有延期风险 · ':''}尚缺 ${relevant.length} 项${latest?' · 最晚预计 '+esc(latest):''}${incomplete?' · '+incomplete+' 项预计未定':''}</p>`}
          ${atRisk&&cause?`<p class="to-warning">${esc(cause.title)} · ${esc(issues.get(cause.id)[0])}</p>`:''}
          ${filtered?`<div class="to-list">${pending.map(t=>button(t,esc(t.title+' · '+c.name(t.assignee_id)+' · 预计 '+short(t.planned_end)))).join('')}</div>`:''}
          ${actions.milestone?`<div class="to-actions">${actions.milestone(focus)}</div>`:''}`:'<small>里程碑</small><p>还没有待交付的里程碑</p>'}</div>
      </div>
      <div class="to-tools">
        <div class="to-switch">${control('timeline','','时间轴',!calendarMode)}${control('calendar','','月历',calendarMode)}</div>
        ${actions.create?`<div class="to-actions">${actions.create}</div>`:''}
        <div class="to-nav">${control('prev','','‹')}<strong>${esc(heading)}</strong>${control('next','','›')}${control('today','','今天')}</div>
      </div>
      <div class="to-filters"><span>成员</span>${owners.map(id=>control('member',id,person(c,id),id===member)).join('')}
        ${(withoutPlan.length||state.unscheduled)?control('unscheduled','','未排期 '+withoutPlan.length,!!state.unscheduled):''}
        ${milestones.length?'<span>里程碑</span>':''}${milestones.map(m=>control('milestone',m.id,m.title,m===filtered)).join('')}
        ${member!=null||filtered||state.unscheduled?control('reset','','清除筛选'):''}</div>
      ${phase?`<div class="to-phase"><strong>${esc(phase.title)}</strong> · ${esc(c.name(c.project.owner_id))} · 计划 ${esc(range(phase.start_date,phase.end_date))} · 截止 ${esc(phase.due_date||'未定')}
        ${control('phase',phase.id,'收起')}<p>${esc(phase.goal)} · 阶段条件 ${esc(phase.exit_criteria)}</p>
        ${milestones.some(m=>m.phase_id===phase.id)?`<div class="to-list">交付节点 ${milestones.filter(m=>m.phase_id===phase.id).map(m=>esc(m.title+' · '+short(m.target_date))).join('、')}</div>`:''}
        ${actions.phase?`<div class="to-actions">${actions.phase(phase)}</div>`:''}</div>`:''}
      <div class="to-main"><div class="to-panel">
        ${calendarMode?calendar(c,state,data,tasks,anchor,today):timeline(c,state,data,tasks,anchor,today)}
        ${!tasks.length?'<p class="to-empty">当前范围内没有工作</p>':tasks.every(unscheduled)?'<p class="to-empty">当前工作暂未排期，已约定的截止日仍会显示。</p>':''}
      </div><aside>
        ${rail('to-risks','风险与等待',alerts.length,risk,'暂无已知风险或等待')}
        ${rail('to-due','逾期与近 7 天截止',due.length,datedue,'近期无已约定的交付')}
        ${rail('to-undated','未排期或未定截止',undated.length,undated.join(''),'暂无待确定的日期')}
      </aside></div>
    </section>`;
  }
  return Object.freeze({render,details,change,attention});
})();
