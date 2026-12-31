/* 决定与行动分开记录。每次依据准确编号回读，标题只用于提示重复。 */
window.DecisionActions = (() => {
  const drafts = new Map();
  const titles = {current:'改变当前工作',task:'关联已有行动',spawn:'生成未排期任务',rule:'修订规则',record:'仅保留依据'};
  const states = {pending:'待落实',applying:'正在落实',verified:'已验证',recorded:'已留依据'};
  const progress = {todo:'未开始',doing:'进行中',done:'已完成',missing:'关联已失效'};
  const esc = s => U.esc(String(s ?? ''));
  function label(d) {
    if (d.hold && d.status === 'pending') return '暂留';
    const f = d.followup;
    if (!f) return '';
    if (f.kind === 'rule' && !f.version) return '待本人审校';
    if (f.kind === 'rule' && f.state !== 'verified') return '已登记启用，待复验';
    if (f.todo_status === 'done' && f.state !== 'verified') return '行动已完成，待验证';
    return states[f.state] || '待核对';
  }
  function detail(d, readonly = false) {
    const f = d.followup;
    if (d.hold && d.status === 'pending') {
      return `<section class="decision-follow"><h3>暂留 · 仍待本人决定</h3>
        <p>${esc(d.hold.reason)}\n由 ${esc(d.hold.owner)} 补充\n再看条件　${esc(d.hold.trigger)}</p></section>`;
    }
    if (!f || d.status !== 'decided') return '';
    const task = f.todo_id && f.todo_title && f.todo_status !== 'missing';
    const lines = [];
    if (['task','current'].includes(f.kind)) lines.push(task ? `${f.todo_title} · ${progress[f.todo_status] || '待核对'}` : '关联任务已移除或无法读取，原结论保留');
    if (f.rule_ref) lines.push(f.rule_ref);
    if (f.version) lines.push('本人核对的启用版本　' + f.version);
    if (f.activation_evidence) lines.push('启用依据　' + f.activation_evidence);
    if (f.evidence) lines.push('验证依据　' + f.evidence);
    const audit = !readonly && f.kind === 'rule' && !f.version;
    const verify = !readonly && f.state !== 'verified' && (
      f.kind === 'rule' && f.version || task && (f.todo_status === 'done' || f.kind === 'current' && f.todo_status === 'doing')
    );
    const route = f.kind === 'task' ? '后续行动' : titles[f.kind];
    return `<section class="decision-follow"><h3>${esc(route)} · ${label(d)}</h3>
      ${lines.length ? '<p>'+esc(lines.join('\n'))+'</p>' : ''}
      ${task && !readonly ? '<button class="btn" data-task>查看任务</button>' : ''}
      ${audit ? '<button class="btn" data-activate>登记已启用版本</button>' : ''}
      ${verify ? '<button class="btn" data-verify>记录验证结果</button>' : ''}
    </section>`;
  }
  const tasks = async d => (await api.listTodosRange('0001-01-01','9999-12-31',null,true,d.project_id))
    .filter(t => (t.project_id || null) === (d.project_id || null));
  async function writable(d) {
    if (d.project_id) await App.refreshProjects();
    if (App.isProjectHidden(d.project_id)) throw Error('项目已归档，当前只读。恢复项目后可继续处理。');
  }

  function resolve(d, editor, summary, bind, drop) {
    const draft = drafts.get(d.id) || {};
    const remember = get => drafts.set(d.id, Object.fromEntries(
      ['answer','route','taskTitle','existing','ruleRef'].map(k => [k, get(k).value])));
    editor({
      heading:'做出决定', icon:'dec', action:'记录结论', cancel:'收起',
      content:`${summary(d)}
        <label>你的结论<textarea data-key="answer" rows="3" placeholder="这次决定怎么做，依据是什么？"></textarea></label>
        <div class="capture-next">
          <label>接下来做什么<select data-key="route">${['record','current','task','spawn','rule'].map(k=>
            `<option value="${k}">${titles[k]}</option>`).join('')}</select></label>
          <label data-key="selectLabel" hidden>本项目任务<select data-key="existing"></select></label>
          <label data-key="taskLabel" hidden>下一步行动<input data-key="taskTitle" maxlength="200" placeholder="例如，补测两人同时认领"></label>
          <label data-key="ruleLabel" hidden>规则名称和修订位置<input data-key="ruleRef" maxlength="500" placeholder="例如，协作手册第 2 节 · 需求复述"></label>
          <p data-key="effect" class="decision-effect" aria-live="polite"></p>
        </div>`,
      secondary:'<button class="btn ghost" data-key="switch">放弃此项</button>',
      setup({get,close,primary}) {
        bind(get,d);
        get('answer').value = draft.answer || '';
        get('taskTitle').value = draft.taskTitle || '';
        get('ruleRef').value = draft.ruleRef || '';
        get('switch').onclick = () => { close(); drop(); };
        const route = get('route'), target = get('existing'), effect = get('effect');
        route.value = draft.route || 'record';
        let token = 0;
        route.onchange = async () => {
          const selected = route.value, id = ++token;
          const pick = selected === 'task' || selected === 'current';
          get('selectLabel').hidden = !pick;
          get('taskLabel').hidden = selected !== 'spawn';
          get('ruleLabel').hidden = selected !== 'rule';
          primary.textContent = selected === 'record' ? '仅记录结论' : '记录并' + titles[selected];
          effect.textContent = ({
            record:'保留结论和理由，不生成任务。',
            current:'把结论交给当前任务。原工作流会要求核对，确认改变前不能沿用旧安排。',
            task:'用编号关联已有任务，保留原排期和进度。',
            spawn:'请写下一步动作。只有明确要另做一件事时才建单。',
            rule:'仅登记修订对象。由本人审校、启用后再登记版本和使用结果。'
          })[selected];
          if (!pick) return;
          target.replaceChildren(new Option('正在读取…',''));
          try {
            const options = (await tasks(d)).filter(t => !t.done && (selected !== 'current' || t.status === 'doing'));
            if (id !== token || !target.isConnected) return;
            target.replaceChildren(new Option(options.length?'选择一条任务':'没有可关联的任务',''),
              ...options.map(t => new Option(`${t.title} · ${progress[t.status] || '待核对'} · #${t.id.slice(0,8)}`,t.id)));
            if (options.some(t=>t.id === draft.existing)) target.value = draft.existing;
          } catch {
            if (id === token) target.replaceChildren(new Option('读取失败，请重新选择去向',''));
          }
        };
        route.onchange();
        return get('answer');
      },
      remember,
      async save(get,error) {
        const answer = get('answer').value.trim(), k = get('route').value;
        const title = get('taskTitle').value.trim(), target = get('existing').value;
        const ref = get('ruleRef').value.trim();
        if (!answer) return error('请先写下结论。',get('answer'));
        if (k === 'spawn' && (!title || title === d.title.trim() || Array.from(title).length > 200))
          return error('请把原问题改为一条明确的下一步行动。',get('taskTitle'));
        if (k === 'rule' && !ref) return error('请填写要修订的规则和位置。',get('ruleRef'));
        const pick = k === 'current' || k === 'task';
        if (pick && !target) return error('请选择本项目中要关联的任务。',get('existing'));
        await writable(d);
        if (k === 'spawn' && (await tasks(d)).some(t => !t.done && t.title.trim() === title))
          return error('本项目已有同名未完成任务。请选“关联已有行动”核对，或用更明确的标题区分。',get('taskTitle'));
        const followup = {kind:k === 'spawn' ? 'task' : k,
          ...(pick ? {todo_id:target} : {}), ...(k === 'rule' ? {rule_ref:ref} : {})};
        const result = await api.resolveDecision(d.id,answer,k === 'spawn',k === 'spawn' ? title : null,followup);
        drafts.delete(d.id);
        const id = result.followup?.todo_id || result.spawned_todo_id;
        return async () => {
          U.toast(k === 'spawn' ? '已决定，下一步已放入未排期' : '结论已记录', {actions:[id
            ? { label:'打开任务', onClick:() => TaskPanel.open(id) }
            : { label:'查看记录', onClick:() => Views.decisions.show(d.project_id,d.id) }]});
          await App.refreshCurrentView();
        };
      },
    });
  }

  function update(d, op, editor) {
    const defer = op === 'defer', activate = op === 'activate_rule';
    const heading = {defer:'暂留待决定',resume:'恢复核对',activate_rule:'登记已启用版本',verify:'记录验证结果'}[op];
    const body = defer ? `<label>还缺什么<textarea rows="2" data-key="reason"></textarea></label>
      <label>谁能补充<input data-key="owner" maxlength="120"></label>
      <label>什么情况再看<input data-key="trigger" maxlength="500"></label>` :
      op === 'resume' ? '<p>将这条问题放回待核对清单。不会替你做出决定。</p>' :
      `${activate ? '<p>请先在规则原处审校并启用。这里仅登记已发生的事实，不会更改启用状态或增加权限。</p><label>核对过的版本<input data-key="version"></label>' :
        d.followup?.version ? '<p>请核对后续工作实际使用的版本　'+esc(d.followup.version)+'</p>' : ''}
        <label>${activate ? '本人审校与启用依据' : '实际执行、结果及依据'}
          <textarea rows="4" data-key="evidence" placeholder="注明可回查的工作记录或版本位置"></textarea>
        </label>`;
    editor({
      heading,icon:'dec',action:heading,content:'<h3>'+esc(d.title)+'</h3>'+body,
      setup:({get}) => get(defer?'reason':activate?'version':'evidence'),
      async save(get,error) {
        await writable(d);
        const update = {op,expected_revision:d.followup_revision};
        for (const key of ['reason','owner','trigger','version','evidence']) {
          const input = get(key);
          if (!input) continue;
          if (!input.value.trim()) return error('请补全实际依据。',input);
          update[key] = input.value.trim();
        }
        if (op === 'verify' && d.followup?.version) update.version = d.followup.version;
        await api.updateDecision(d.id, update);
        return async () => {
          U.toast(op === 'defer' ? '已暂留，仍待决定' : '已记录');
          await App.refreshCurrentView();
        };
      }
    });
  }

  // A history preview never calls a write API. Similar titles stay separate.
  function preview(rows, editor) {
    const norm = d => [d.project_id || '',d.title.normalize('NFKC').toLowerCase().replace(/[\s？?！!，,。·、]/g,'')].join('/');
    const counts = new Map();
    rows.forEach(d => counts.set(norm(d),(counts.get(norm(d)) || 0)+1));
    const groups = [
      ['仍待核对',rows.filter(d => d.status === 'pending' && !d.hold && d.context?.trim())],
      ['暂留或缺材料',rows.filter(d => d.status === 'pending' && (d.hold || !d.context?.trim()))],
      ['疑似重复',rows.filter(d => counts.get(norm(d)) > 1)],
      ['已有结论',rows.filter(d => d.status === 'decided')],
      ['已放弃',rows.filter(d => d.status === 'dropped')]
    ];
    editor({icon:'dec',heading:'历史核对 · 只读',
      content:`<p>当前范围共 ${rows.length} 条。只提示同一项目下的近似标题，逐条保留原记录。</p>
        ${groups.map(([name,list]) => `<details class="decision-history-group"><summary>${name} · ${list.length}</summary>
          ${list.map(d => `<section><b>${esc(d.title)}</b><small>${esc(App.projectOf(d.project_id)?.name || '未分项目')} · ${esc(d.created_date)} · #${esc(d.id.slice(0,8))}</small>
            <p>${esc(d.resolution || d.hold?.reason || d.context || '暂无背景')}</p></section>`).join('')}</details>`).join('')}`});
  }

  async function reasons(node,t) {
    if (!node) return;
    try {
      const rows = await api.listDecisions('decided', t.project_id);
      if (!node.isConnected) return;
      const linked = rows.filter(d => d.followup?.todo_id === t.id && (d.project_id || null) === (t.project_id || null));
      if (!linked.length) return;
      node.innerHTML = '<h4>为什么做这件事</h4>';
      for (const d of linked) {
        const a = document.createElement('button');
        a.className = 'tp-link';
        a.textContent = d.title + ' · ' + label(d);
        a.onclick = () => Capture.decision(d);
        node.appendChild(a);
      }
      node.hidden = false;
    } catch {
      // The task remains usable when a legacy host cannot provide the lookup.
      if (node.isConnected) node.hidden = true;
    }
  }
  return {resolve,detail,label,update,preview,reasons,writable};
})();
