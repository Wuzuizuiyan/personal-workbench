/* Shared planning forms use the same versioned change queue as projects and tasks. */
window.TeamPlanning=({esc,button,selectOption,field,area,showDialog,commit})=>{
  const supported=c=>Array.isArray(c.data.phases)&&Array.isArray(c.data.milestones);
  const owner=c=>c.project.owner_id===c.data.me.id;
  const inProject=(c,kind)=>c.data[kind].filter(item=>item.project_id===c.project.id);
  const date=(key,label,v)=>`<label>${label}<input type="date" data-no-draft name="${key}" value="${esc(v)}" min="0001-01-01" max="9999-12-31"></label>`;
  const dates=(row,start,end,due)=>`<div class="to-dates">${date(start,'计划开始',row?.[start])}${date(end,'预计完成',row?.[end])}${date('due_date',due,row?.due_date)}</div>`;
  const select=(c,kind,key,label,selected,empty)=>`<label>${label}<select data-no-draft name="${key}">
    ${selectOption('',empty,!selected)}${inProject(c,kind).map(row=>selectOption(row.id,row.title+(row.done_at?' · 已达成':''),selected===row.id)).join('')}
    </select></label>`;
  const reason=()=>area('reason','调整依据','',{required:true,placeholder:'说明已取得的结果或调整原因。'});
  function normalize(f,keys){
    for(const key of keys)f[key]=f[key]||null;
    const [start,end]=keys;
    if(end&&f[start]&&f[end]&&f[start]>f[end])throw Error('计划开始不能晚于预计完成。请核对起止日期。');
  }
  const hasBoards=c=>supported(c)&&Array.isArray(c.data.boards);
  const boards=c=>inProject(c,'boards');
  const boardLabel=b=>b.name+(b.deleted?'（已删除）':'');
  const boardName=(c,t)=>t.board_id?boardLabel(boards(c).find(b=>b.id===t.board_id)||{name:'历史板块'}):'未分组';
  function boardSelect(c,t){
    if(!hasBoards(c))return '';
    const choices=boards(c).filter(b=>!b.deleted||b.id===t?.board_id);
    return `<label>所属板块<select name="board_id" data-no-draft>
      ${selectOption('','未分组',!t?.board_id)}
      ${choices.map(b=>selectOption(b.id,boardLabel(b),b.id===t?.board_id)).join('')}
    </select></label>`;
  }
  function boardForm(c,b){
    const dialog=showDialog(b?'编辑板块':'新建板块',field('name','板块名称',b?.name,80)+
      `<div class="to-dates"><label>颜色<input type="color" data-no-draft name="color" value="${esc(b?.color||'#5263c4')}"></label>
       <label>排序（小号在前）<input type="number" data-no-draft name="sort_order" value="${esc(b?.sort_order??0)}" min="-2147483648" max="2147483647" required></label></div>
       <label>手动校准完成率（%）<input type="number" data-no-draft name="manual_progress" value="${esc(b?.manual_progress)}" min="0" max="100" step="1" placeholder="留空按任务数自动计算"></label>
       <div class="team-line">${b?.manual_progress!=null?'<button type="button" class="btn sm" data-board-auto>恢复自动</button>':''}
       <p>填 0 到 100 的整数，清空后恢复自动计算。校准只影响这个板块的显示。</p></div>`,
      '保存板块',f=>{
        f.sort_order=Number(f.sort_order);
        f.manual_progress=f.manual_progress===''?null:Number(f.manual_progress);
        return commit(b?{op:'board_update',board_id:b.id,expected_version:b.version,...f}:
          {op:'board_create',project_id:c.project.id,...f});
      });
    const auto=dialog.querySelector('[data-board-auto]');
    if(auto)auto.onclick=()=>{
      const input=dialog.querySelector('[name=manual_progress]');
      input.value='';
      input.focus();
    };
  }
  const percent=(done,total)=>total?Math.round(100*done/total):0;
  // The strip and the board share a single project-wide denominator.
  // Member, phase and board filters only change the cards below it.
  function progress(c){
    const all=boards(c), active=all.filter(b=>!b.deleted);
    const count=new Map();
    let done=0;
    for(const t of c.tasks){
      const key=t.board_id||'';
      if(!count.has(key))count.set(key,{done:0,total:0});
      const group=count.get(key);
      group.total++;
      if(t.status==='done'){group.done++;done++;}
    }
    const groups=[...active,{id:'',name:'未分组'},...all.filter(b=>b.deleted&&count.has(b.id)).map(b=>({...b,manual_progress:null}))];
    return {done,groups:groups.map(b=>{
      const {done,total}=count.get(b.id)||{done:0,total:0};
      return {...b,done,total,value:b.manual_progress??percent(done,total)};
    })};
  }
  function metric(c,b,compact){
    const manage=owner(c)&&b.id&&!b.deleted;
    const action=compact?'open-board':'filter-board';
    const label=boardLabel(b);
    return `<article data-group-id="${esc(b.id)}"><button type="button" class="tb-stat" data-team="${action}" data-id="${esc(b.id||'~')}" title="查看${esc(label)}的任务">
      <span><b>${esc(label)}</b><strong>${esc(b.value)}%</strong></span>
      <progress aria-label="${esc(label)}完成率" max="100" value="${esc(b.value)}"></progress>
      <small>已完成 ${b.done} / ${b.total}${b.manual_progress!=null?' · 手动校准':''}</small>
      </button>${manage&&!compact?`<div>${button('edit-board','编辑与校准','sm ghost',b.id)}${button('delete-board','删除','sm ghost',b.id)}</div>`:''}</article>`;
  }
  function metrics(c,groups,compact){
    return `<div class="tb-window">
      <button type="button" data-board-step="-1" aria-label="上一组板块" hidden>‹</button>
      <div class="tb-metrics" role="group" aria-label="按板块查看任务">${groups.map(b=>metric(c,b,compact)).join('')}</div>
      <button type="button" data-board-step="1" aria-label="下一组板块" hidden>›</button>
    </div>`;
  }
  function strip(c){
    if(!hasBoards(c))return '<p class="tb-unavailable">当前团队服务不提供板块状态，仍可查看任务清单。</p>';
    const {done,groups}=progress(c);
    return `<section class="tb-strip" aria-label="板块状态">
      <h3>板块状态 <small>全项目已完成 ${done} / ${c.tasks.length} · ${percent(done,c.tasks.length)}%</small></h3>
      ${metrics(c,groups,true)}
    </section>`;
  }
  function kanban(c,filters){
    const {done,groups}=progress(c);
    const byBoard=new Map(groups.map(b=>[b.id,b]));
    const phases=inProject(c,'phases');
    const phaseOf=new Map(inProject(c,'milestones').map(m=>[m.id,m.phase_id]));
    function filter(key,label,choices){
      if(!choices.some(([id])=>id===filters[key]))filters[key]='';
      return `<label>${label}<select data-no-draft data-board-filter="${key}">
        ${selectOption('','全部'+label,!filters[key])}
        ${choices.map(([id,name])=>selectOption(id,name,id===filters[key])).join('')}</select></label>`;
    }
    const controls=filter('board','板块',groups.map(b=>[b.id||'~',boardLabel(b)]))+
      filter('member','成员',[['~','待认领'],...Array.from(c.people.keys(),id=>[id,c.name(id)])])+
      filter('phase','阶段',[['~','未关联阶段'],...phases.map(p=>[p.id,p.title])]);
    const match=(key,id)=>!filters[key]||filters[key]===(id||'~');
    const visible=c.tasks.filter(t=>match('board',t.board_id)&&match('member',t.assignee_id)&&match('phase',phaseOf.get(t.milestone_id)));
    function card(t){
      const finished=t.status==='done',waiting=c.waits(t);
      const blockers=[waiting.length?'等待 '+waiting.map(id=>c.byId.get(id)?.title||'缺失的前置工作').join('、'):'',t.blocked_reason,t.help_needed?'需要 '+t.help_needed:''].filter(Boolean);
      const plan=[t.planned_start&&'开始 '+t.planned_start,t.planned_end&&'预计 '+t.planned_end,t.due_date&&'截止 '+t.due_date].filter(Boolean);
      const b=byBoard.get(t.board_id);
      const action=(op,label)=>button(op,label,'sm',t.id);
      return `<article class="tb-card" data-team-task="${esc(t.id)}" data-group-id="${esc(t.board_id)}">
        <button type="button" class="team-row-main" data-team="task" data-id="${esc(t.id)}">
          <small>${esc(b?boardLabel(b):'未分组')} · ${esc(c.name(t.assignee_id))}</small>
          <strong>${esc(t.title)}</strong>
          <span>${esc(plan.join(' · ')||'日期未定')}</span>
          ${!finished&&blockers.length?`<span class="team-alert">${esc(blockers.join(' · '))}</span>`:''}
        </button>
        <div class="team-line">${finished?action('reopen-task','重开'):
          (c.canClaim(t)?action('claim','认领'):'')+
          (c.blocked(t)?action('progress','更新进展'):t.status==='todo'?action('start','开始'):action('complete','完成'))}
          ${button('task','详情','sm ghost',t.id)}</div></article>`;
    }
    const column=(key,label)=>{
      const rows=visible.filter(t=>t.status===key);
      return `<section data-column="${key}"><h3>${label}<small>${rows.length}</small></h3>
        ${rows.map(card).join('')||'<p>暂无任务</p>'}</section>`;
    };
    return `<section class="tb-board">
      <div class="team-tools"><div><h3>${esc(c.project.title)} · 项目完成率 ${percent(done,c.tasks.length)}%</h3>
        <p>已完成 ${done} / ${c.tasks.length} · 项目与板块排期完成率按全部任务统计</p></div>
        <div class="team-line">${owner(c)?button('new-board','新建板块','sm'):''}${button('new-task','新增工作','primary sm')}</div></div>
      ${metrics(c,groups,false)}
      <div class="tb-filters">${controls}${button('reset-board','清除筛选','sm ghost')}<small>显示 ${visible.length} 项</small></div>
      <div class="tb-columns">${column('todo','待开始')}${column('doing','进行中')}${column('done','已完成')}</div>
    </section>`;
  }
  let boardResize;
  function releaseBoard(){
    boardResize?.disconnect();
    boardResize=null;
  }
  function bindBoard(c,root,filters,paint){
    const strip=root.querySelector('.tb-metrics');
    const prev=root.querySelector('[data-board-step="-1"]'),next=root.querySelector('[data-board-step="1"]');
    const style=getComputedStyle(strip),gap=parseFloat(style.columnGap);
    const capacity=width=>Math.max(1,Math.floor((width+gap)/(parseFloat(style.getPropertyValue('--tb-min'))+gap)));
    function edges(){
      prev.disabled=strip.scrollLeft<1;
      next.disabled=strip.scrollLeft+strip.clientWidth>=strip.scrollWidth-1;
    }
    function measure(){
      prev.hidden=next.hidden=capacity(strip.parentElement.clientWidth)>=strip.children.length;
      // Fit whole metrics between the buttons even after resizing the window.
      const width=strip.clientWidth;
      strip.style.setProperty('--tb-item',Math.max(0,(width+gap)/capacity(width)-gap)+'px');
      edges();
    }
    for(const el of [prev,next])el.onclick=()=>strip.scrollBy({left:Number(el.dataset.boardStep)*(strip.clientWidth+gap)});
    strip.onscroll=edges;
    boardResize=new ResizeObserver(measure);
    boardResize.observe(strip.parentElement);
    measure();
    const colors=new Map(boards(c).map(b=>[b.id,b.color]));
    for(const el of root.querySelectorAll('[data-group-id]')){
      const color=colors.get(el.dataset.groupId);
      if(/^#[a-f0-9]{6}$/i.test(color))el.style.setProperty('--tb-color',color);
    }
    for(const el of root.querySelectorAll('[data-board-filter]')){
      el.onchange=()=>{
        filters[el.dataset.boardFilter]=el.value;
        paint();
        root.querySelector('[data-board-filter="'+el.dataset.boardFilter+'"]')?.focus({preventScroll:true});
      };
    }
  }

  function taskFields(c,t){
    if(!supported(c))return date('due_date','团队约定日期（选填）',t?.due_date);
    return `<fieldset class="to-schedule"><legend>团队计划（选填）</legend>
      ${boardSelect(c,t)}
      ${dates(t,'planned_start','planned_end','团队约定截止日')}
      ${select(c,'milestones','milestone_id','关联里程碑',t?.milestone_id,'不关联里程碑')}
      <small>以上日期对团队公开。修改预计完成日不会改变截止日或个人安排。</small></fieldset>`;
  }
  function taskValues(c,f){
    if(hasBoards(c))f.board_id=f.board_id||null;
    if(supported(c))normalize(f,['planned_start','planned_end','due_date','milestone_id']);
    else f.due_date=f.due_date||null;
  }

  function phaseForm(c,p){
    const editing=!!p;
    const current=editing&&p.id===c.project.current_phase_id;
    showDialog(editing?'编辑阶段':'新增阶段',
      field('title','阶段名称',p?.title,80)+area('goal','阶段目标',p?.goal,{required:true})+
      area('exit_criteria','进入下一阶段的条件',p?.exit_criteria,{required:true})+
      dates(p,'start_date','end_date','阶段截止日')+
      (current?'<p>当前阶段的名称和条件也会同步到项目。</p>':'<p>日期可以留空。保存后仍需手动切换当前阶段。</p>')+
      (editing?reason():''),'保存阶段',f=>{
        normalize(f,['start_date','end_date','due_date']);
        return commit(editing?{op:'phase_update',phase_id:p.id,expected_version:p.version,...f}:
          {op:'phase_create',project_id:c.project.id,...f});
      });
  }
  function activate(c,p){
    showDialog('切换当前阶段',`<p>${esc(c.project.stage)} → <b>${esc(p.title)}</b></p>
      <p>阶段目标　${esc(p.goal)}</p><p>进入下一阶段的条件　${esc(p.exit_criteria)}</p>`+reason(),
      '确认切换',f=>commit({op:'phase_activate',phase_id:p.id,expected_version:p.version,project_version:c.project.version,...f}));
  }
  function milestoneForm(c,m){
    const who=m?.owner_id||c.project.owner_id;
    const phase=m?m.phase_id:c.project.current_phase_id;
    showDialog(m?'编辑里程碑':'新增里程碑',field('title','里程碑名称',m?.title,160)+
      area('acceptance','达成条件',m?.acceptance,{required:true,placeholder:'交付什么，怎样核对？'})+
      `<label>负责人<select name="owner_id" data-no-draft required>
        ${Array.from(c.people.keys(),id=>selectOption(id,c.name(id),who===id)).join('')}</select></label>`+
      select(c,'phases','phase_id','所属阶段',phase,'独立里程碑')+date('target_date','目标日（选填）',m?.target_date),
      '保存里程碑',f=>{
        f.phase_id=f.phase_id||null;
        f.target_date=f.target_date||null;
        return commit(m?{op:'milestone_update',milestone_id:m.id,expected_version:m.version,...f}:
          {op:'milestone_create',project_id:c.project.id,...f});
      });
  }
  function milestoneStatus(c,m){
    const reopen=!!m.done_at;
    const pending=c.tasks.filter(t=>t.milestone_id===m.id&&t.status!=='done');
    showDialog(reopen?'重开里程碑':'确认达成里程碑',`<p><b>${esc(m.title)}</b> · ${esc(c.name(m.owner_id))}</p>
      <p>达成条件　${esc(m.acceptance)}</p>`+
      (reopen?`<p>原达成依据　${esc(m.result)}</p><p>确认后清除达成状态，历史依据保留在动态中。</p>`+reason():
        (pending.length?`<p>尚有 ${pending.length} 项关联工作未交付。确认达成不会改变这些工作的状态。</p>`:'')+
        area('result','达成依据','',{required:true,placeholder:'记录已交付的成果和核对结果。'})),
      reopen?'确认重开':'确认达成',f=>commit({op:reopen?'milestone_reopen':'milestone_finish',milestone_id:m.id,expected_version:m.version,...f}));
  }

  function actions(c){
    if(!owner(c))return {};
    const link=(op,label,id)=>button(op,label,'sm ghost',id);
    return {
      phase:p=>link('edit-phase','编辑阶段',p.id)+(p.id!==c.project.current_phase_id?link('activate-phase','设为当前阶段',p.id):''),
      milestone:m=>m.done_at?link('reopen-milestone','重开里程碑',m.id):
        link('edit-milestone','编辑里程碑',m.id)+link('finish-milestone','确认达成',m.id),
      create:link('new-phase','＋ 新增阶段')+link('new-milestone','＋ 新增里程碑')
    };
  }
  function action(c,op,id){
    if(!supported(c)||!owner(c))return false;
    const phase=()=>inProject(c,'phases').find(p=>p.id===id);
    const milestone=()=>inProject(c,'milestones').find(m=>m.id===id);
    switch(op){
      case 'new-board':if(hasBoards(c))boardForm(c);break;
      case 'edit-board':{
        const b=hasBoards(c)&&boards(c).find(row=>row.id===id&&!row.deleted);
        if(b)boardForm(c,b);
        break;
      }
      case 'new-phase':phaseForm(c);break;
      case 'new-milestone':milestoneForm(c);break;
      case 'edit-phase':case 'activate-phase':{
        const p=phase();
        if(p&&op==='edit-phase')phaseForm(c,p);
        else if(p&&p.id!==c.project.current_phase_id)activate(c,p);
        break;
      }
      case 'edit-milestone':case 'finish-milestone':case 'reopen-milestone':{
        const m=milestone();
        if(!m||!!m.done_at!==(op==='reopen-milestone'))break;
        if(op==='edit-milestone')milestoneForm(c,m);
        else milestoneStatus(c,m);
        break;
      }
      default:return false;
    }
    return true;
  }
  function conflict(c,data){
    if(!supported(c)||!c.project)return '';
    let current;
    if(data.op.startsWith('board_')&&hasBoards(c)){
      const b=boards(c).find(row=>row.id===data.board_id);
      current=b&&!b.deleted?'板块「'+b.name+'」已更新到第 '+b.version+' 版':'板块已删除或不可用';
    }else if(data.op.startsWith('phase_')){
      const p=inProject(c,'phases').find(row=>row.id===data.phase_id);
      current='当前阶段「'+c.project.stage+'」';
      if(p)current+=` · 「${p.title}」第 ${p.version} 版，阶段截止 ${p.due_date||'未定'}`;
    }else if(data.op.startsWith('milestone_')){
      const m=inProject(c,'milestones').find(row=>row.id===data.milestone_id);
      current=m?`里程碑「${m.title}」第 ${m.version} 版 · ${m.done_at?'已达成':'待达成'} · 目标日 ${m.target_date||'未定'}`:'里程碑信息已更新';
    }else return '';
    return '本次修改未保存。'+current+'，请核对后重新提交。';
  }
  return {supported,hasBoards,strip,kanban,bindBoard,releaseBoard,boardName,taskFields,taskValues,actions,action,conflict};
};
