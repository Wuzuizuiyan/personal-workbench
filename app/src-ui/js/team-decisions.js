/* Public decisions can remain reference material. Only the project owner
 * can preview and submit specific changes to the team's acceptance criteria. */
window.TeamDecisions = (h,detail) => {
  const {esc,area,button,showDialog,commit}=h;
  const supported=c=>Array.isArray(c.data.decision_actions);
  const actions=c=>(c.data.decision_actions||[]).filter(a=>a.project_id===c.project.id);
  const owner=c=>c.project.owner_id===c.data.me.id;
  const version=m=>'第 '+m.version+' 版';
  const taskTitle=(c,t)=>esc(t.title)+' · '+esc(c.name(t.assignee_id));
  const label=a=>a.material_title+' · 第 '+a.material_version+' 版';
  const stamp=a=>esc(a.actor_name)+(a.via==='ai'?' 委托的 AI':' 本人')+' · '+esc(new Date(a.at).toLocaleString('zh-CN',{hour12:false}));
  function links(rows) {
    return rows.map(a=>`<div class="team-line">
      ${button('decision-record','核对落实前后','sm',a.id)}<span>${esc(label(a))} · ${stamp(a)}</span>
    </div>`).join('');
  }
  function toolbar(c) {
    if(!supported(c))return '';
    const latest=actions(c)[0];
    return latest?button('decision-record','最近落实的决定','sm ghost',latest.id):'';
  }
  function task(c,t) {
    const rows=actions(c).filter(a=>a.tasks.some(r=>r.task_id===t.id));
    if(!rows.length)return '';
    return `<section><h3>影响这项工作的决定</h3>${links(rows.slice(0,1))}
      ${rows.length>1?`<details><summary>此前的决定 · ${rows.length-1}</summary>${links(rows.slice(1))}</details>`:''}
    </section>`;
  }
  function material(c,m,latest) {
    if(m.kind!=='decision')return '';
    if(!supported(c))return '<p>当前服务仅保存决定资料。请核对团队服务版本和实际行动。</p>';
    const rows=actions(c).filter(a=>a.material_id===m.id&&a.material_version===m.version);
    const apply=owner(c)&&!m.flagged&&m.version===latest.version;
    return `<section class="tm-use"><h3>实际落实</h3>
      ${rows.length?links(rows):'<p>本版尚无关联更新记录。发布决定不会自动修改阶段条件或任务。</p>'}
      ${apply?`<div class="team-line">${button('apply-decision','落实到阶段和任务','primary sm',m.id)}
         <small>选择受影响的内容，核对前后差异后再确认。</small></div>`:
         '<small>仅项目负责人或其获授权的 AI 可将最新且可用的决定落实到阶段条件或任务。</small>'}
    </section>`;
  }
  function diff(title,before,after,from,current) {
    return `<article><h3>${title}</h3><div class="tm-pair">
      <div><small>原要求 · v${esc(from)}</small><p>${esc(before)}</p></div>
      <div><small>更新后 · v${esc(from+1)}</small><p>${esc(after)}</p></div></div>
      ${current!==undefined&&current!==after?`<p class="tm-hint">其后又有调整，当前要求为 ${esc(current)}</p>`:''}
    </article>`;
  }
  function record(a) {
    const c=h.current;
    const m=c.data.materials.find(row=>row.project_id===c.project.id&&row.id===a.material_id);
    const s=a.stage;
    const body=`<p>${esc(a.project_title)} · ${esc(label(a))}</p><p>${stamp(a)}</p>
      <section class="tm-diff">
      ${s?diff('阶段条件 · '+esc(s.name),s.before,s.after,s.from_version,c.project.exit_criteria)+
        (s.previous_reason?`<p>原阶段依据　${esc(s.previous_reason)}</p>`:'')+`<p>此次依据　${esc(s.reason)}</p>`:''}
      ${a.tasks.map(t=>diff(taskTitle(c,t),t.before,t.after,t.from_version,c.byId.get(t.task_id)?.acceptance)).join('')}
      </section><small>这里保留当时的工作名称、分配和修改前后的内容。任务进度与试用结果另行记录。</small>`;
    const view=showDialog('决定落实记录',body,null,null,m?button('decision-source','查看当时的决定','primary',a.id):'');
    view.classList.add('tm-wide');
  }
  function edit(m,c=h.current,draft=null) {
    if(!supported(c)||!owner(c)||m.kind!=='decision'||m.flagged)return;
    const p=c.project;
    const targets=c.tasks.filter(t=>t.status!=='done');
    const row=(t,index)=>{
      const stage=!t;
      const key=stage?'exit_criteria':'acceptance_'+t.id;
      const original=stage?p.exit_criteria:t.acceptance;
      const include=stage?'include_stage':'include_task';
      const chosen=draft?.selected.includes(key)||false;
      return `<article class="tm-use"><label class="team-check">
        <input type="checkbox" data-no-draft name="${include}" value="${esc(t?.id||p.id)}" ${chosen?'checked':''}>
        ${stage?'阶段条件 · '+esc(p.stage):taskTitle(c,t)}</label>
        <small>原要求 · v${esc(t?.version||p.version)}</small><p>${esc(original)}</p>
        <div data-decision-input="${index}" ${chosen?'':'hidden'}>
          ${area(esc(key),stage?'新的阶段条件':'新的验收要求',draft?.values[key]??original,{max:4000})}
          <button type="button" class="btn sm ghost" data-adopt>采用决定结论</button>
        </div></article>`;
    };
    const body=`<p>关键决定　${esc(m.title)} · ${version(m)}</p><p>依据　${esc(m.body)}</p>
      <p>仅勾选需要调整的公开要求，保留仍适用的内容。每次最多选 32 项未完成的任务。不会代替成员更新进度、重开任务或修改私人安排。</p>
      ${row(null,0)}${targets.map((t,i)=>row(t,i+1)).join('')}`;
    const view=showDialog('落实到阶段和任务',body,'预览差异',(f,values)=>{
      const selected=[],tasks=[];
      const next={op:'decision_apply',project_id:p.id,project_version:p.version,material_id:m.id,expected_version:m.version,tasks};
      const changes=[];
      if(values.has('include_stage')){
        if(!f.exit_criteria||f.exit_criteria===p.exit_criteria)throw Error('请修改阶段条件，或取消这一项。');
        selected.push('exit_criteria');
        next.exit_criteria=f.exit_criteria;
        changes.push(diff('阶段条件 · '+esc(p.stage),p.exit_criteria,f.exit_criteria,p.version));
      }
      for(const id of values.getAll('include_task')){
        const t=c.byId.get(id),key='acceptance_'+id;
        if(!t||!f[key]||f[key]===t.acceptance)throw Error('请修改所选任务的验收要求，或取消未调整的项目。');
        selected.push(key);
        tasks.push({task_id:id,expected_version:t.version,acceptance:f[key]});
        changes.push(diff(taskTitle(c,t),t.acceptance,f[key],t.version));
      }
      if(!changes.length)throw Error('请先勾选要调整的阶段条件或任务。');
      if(tasks.length>32)throw Error('一次最多调整 32 项任务。');
      const preview=showDialog('确认公开更新',
        `<p>${esc(p.title)} · ${esc(m.title)} · ${version(m)}</p>
         <p>以下 ${changes.length} 处变化将一并提交给团队，保留原始依据。未列出的内容不变。</p>
         <section class="tm-diff">${changes.join('')}</section>`,
        '确认更新',()=>commit(next),button('edit-diff','返回修改','ghost'));
      preview.classList.add('tm-wide');
      preview.querySelector('[data-team="edit-diff"]').onclick=e=>{
        e.stopPropagation();
        if(h.dialog===preview)edit(m,c,{selected,values:f});
      };
    });
    view.classList.add('tm-wide');
    for(const panel of view.querySelectorAll('[data-decision-input]')){
      const box=panel.parentElement.querySelector('input'),input=panel.querySelector('textarea');
      box.onchange=()=>{panel.hidden=!box.checked;input.required=box.checked;};
      box.onchange();
      panel.querySelector('[data-adopt]').onclick=()=>{input.value=m.title;input.focus();};
    }
  }
  async function action(op,id,m) {
    if(op==='apply-decision'&&m)return edit(m);
    const c=h.current,a=actions(c).find(r=>r.id===id);
    if(!a)return;
    if(op==='decision-record')return record(a);
    const source=c.data.materials.find(row=>row.project_id===c.project.id&&row.id===a.material_id);
    if(op==='decision-source'&&source)await detail(source,a.material_version);
  }
  return {toolbar,task,material,action};
};
