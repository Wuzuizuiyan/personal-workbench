/* 个人工作与共享工作分别取数。只保存本次已核对的团队快照，换号即丢弃。 */
window.TeamDesk = (() => {
  const send = request => api.workspaceTeam(request);
  const listeners = new Set();
  let session = null, snapshot = null, revision = 0, error = null;
  const isCurrent = epoch => !!epoch && session?.epoch === epoch;
  const message = err => err?.message || (typeof err === 'string' ? err : '暂时无法读取团队，请稍后重试。');
  const invalid = err => ['expired','account','vault','response'].includes(err?.code);
  function publish() {
    for (const fn of listeners) fn({session,snapshot,error});
  }
  function clear(problem=null) {
    ++revision;
    session = snapshot = null;
    error = problem;
    publish();
  }
  function accept(next) {
    if (session?.epoch !== next.epoch) {
      snapshot = null;
      session = next;
      publish();
    }
  }
  async function refresh() {
    const seq = ++revision;
    try {
      const local = await send({action:'status'});
      if (seq !== revision) return null;
      if (!local.signed_in) {
        clear();
        return null;
      }
      accept(local);
      const data = await send({action:'snapshot',epoch:local.epoch});
      if (seq !== revision || !isCurrent(local.epoch)) return null;
      snapshot = data;
      error = null;
      publish();
      return data;
    } catch (e) {
      if (seq !== revision) return null;
      if (invalid(e) || e?.code === 'forbidden') clear(e);
      else {
        error = e;
        snapshot = null;
        publish();
      }
      throw e;
    }
  }
  async function request(epoch, action, fields={}) {
    if (!isCurrent(epoch)) throw Error('团队账号已经变化，请先刷新。');
    ++revision;
    try {
      const receipt = await send({...fields,action,epoch});
      if (!isCurrent(epoch)) throw Error('账号已变化，未显示旧账号的结果。');
      return receipt;
    } catch (e) {
      if (isCurrent(epoch) && invalid(e)) clear(e);
      throw e;
    }
  }
  const change=(epoch,change)=>request(epoch,'change',{change});
  async function logout() {
    const epoch = session?.epoch;
    clear();
    if (epoch) return send({action:'logout',epoch});
  }
  function uuid() {
    const b = crypto.getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    const hex = Array.from(b, v=>v.toString(16).padStart(2,'0')).join('');
    return [hex.slice(0,8),hex.slice(8,12),hex.slice(12,16),hex.slice(16,20),hex.slice(20)].join('-');
  }

  // A dependency and an author-reported blocker are distinct. Missing
  // references cannot silently turn dependent work into ready work.
  function context(data,projectId) {
    const project = data.projects.find(p=>p.id===projectId) || data.projects[0];
    const tasks = data.tasks.filter(t=>t.project_id===project?.id);
    const people = new Map(data.members.map(m=>[m.id,m]));
    const names = new Map();
    for (const m of people.values()) names.set(m.name,(names.get(m.name)||0)+1);
    function name(id) {
      if (!id) return '待认领';
      const m=people.get(id);
      return !m ? '未在团队的成员' : names.get(m.name)>1 ? m.name+' @'+m.username : m.name;
    }
    const byId = new Map(tasks.map(t=>[t.id,t]));
    const waits = t => t.depends_on.filter(id=>byId.get(id)?.status!=='done');
    const blocked = t => !!t.blocked_reason || !!waits(t).length;
    const mine = t => t.assignee_id===data.me.id;
    const canClaim = t => t.status!=='done' && !t.assignee_id;
    const groups = [
      {label:'我正在做',key:'doing',rows:tasks.filter(t=>mine(t)&&t.status==='doing'&&!blocked(t))},
      {label:'轮到我了',key:'mine',rows:tasks.filter(t=>mine(t)&&t.status==='todo'&&!blocked(t))},
      {label:'我在等什么',key:'waiting',rows:tasks.filter(t=>mine(t)&&t.status!=='done'&&blocked(t))},
      {label:'可以认领',key:'ready',rows:tasks.filter(t=>canClaim(t)&&!blocked(t))},
      {label:'可提前认领',key:'later',rows:tasks.filter(t=>canClaim(t)&&blocked(t))},
      {label:'队友负责',key:'others',rows:tasks.filter(t=>t.assignee_id&&!mine(t)&&t.status!=='done')},
      {label:'已交付',key:'done',rows:tasks.filter(t=>t.status==='done')},
    ];
    return {data,project,tasks,byId,people,name,waits,blocked,mine,canClaim,groups};
  }
  return Object.freeze({
    get session() {return session;}, get data() {return snapshot;}, get error() {return error;},
    subscribe(fn) {listeners.add(fn);return ()=>listeners.delete(fn);},
    isCurrent,refresh,logout,change,uuid,message,context,request,
    inspect:server=>send({action:'inspect',server}),
    login:(server,expected)=>send({action:'login',server,expected}),
    cancel:()=>send({action:'cancel'}),
  });
})();
