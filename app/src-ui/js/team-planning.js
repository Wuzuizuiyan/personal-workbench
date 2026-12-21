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
  function taskFields(c,t){
    if(!supported(c))return date('due_date','团队约定日期（选填）',t?.due_date);
    return `<fieldset class="to-schedule"><legend>团队计划（选填）</legend>
      ${dates(t,'planned_start','planned_end','团队约定截止日')}
      ${select(c,'milestones','milestone_id','关联里程碑',t?.milestone_id,'不关联里程碑')}
      <small>以上日期对团队公开。修改预计完成日不会改变截止日或个人安排。</small></fieldset>`;
  }
  function taskValues(c,f){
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
    if(data.op.startsWith('phase_')){
      const p=inProject(c,'phases').find(row=>row.id===data.phase_id);
      current='当前阶段「'+c.project.stage+'」';
      if(p)current+=` · 「${p.title}」第 ${p.version} 版，阶段截止 ${p.due_date||'未定'}`;
    }else if(data.op.startsWith('milestone_')){
      const m=inProject(c,'milestones').find(row=>row.id===data.milestone_id);
      current=m?`里程碑「${m.title}」第 ${m.version} 版 · ${m.done_at?'已达成':'待达成'} · 目标日 ${m.target_date||'未定'}`:'里程碑信息已更新';
    }else return '';
    return '本次修改未保存。'+current+'，请核对后重新提交。';
  }
  return {supported,taskFields,taskValues,actions,action,conflict};
};
