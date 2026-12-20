// Synthetic independent personal API. Team reads and writes still run in Rust.
export function personalFixture(title='制作试用包',empty=false) {
  const today=new Date(Date.now()+8*3600*1000).toISOString().slice(0,10);
  const mine={id:'local-task',title,status:'todo',start_date:today,due_date:null,
    done:false,done_at:null,project_id:null,board_id:null,note:'个人任务不应变更',updated_at:today+' 12:00:00'};
  const tasks=empty?[]:[mine];
  const report={layer_a:{range_from:today,range_to:today,todos_done:0,todos_total:tasks.length,
    notes_count:0,completion_rate:0,decisions_resolved:0,milestones_done:0,board_distribution:[],
    project_distribution:[],compare_prev:null},layer_b:[]};
  const calls=[];
  const personal=async(name,a={})=>{
    calls.push([name,a]);
    switch(name){
      case 'list_projects':case 'list_boards':case 'list_decisions':case 'search_notes':
      case 'get_event_stream':case 'list_calendar_note_dates':case 'list_backlog':
      case 'get_upcoming':case 'list_report_completions':return [];
      case 'get_work_focus':return {date:a.date,scheduled:tasks.filter(t=>t.start_date===a.date),deadlines:[],doing:[],recent_done:null};
      case 'get_pano_summary':return {boards:[],pending_decisions:[],today_notes:0};
      case 'get_pano_gantt':return {from:today,to:today,groups:[]};
      case 'get_pano_macro':return {from:today,to:today,lanes:[]};
      case 'list_decisions_page':case 'search_workspace':return {items:[]};
      case 'list_todos_page':return {items:tasks.filter(t=>t.title.includes(a.keyword))};
      case 'get_backlog_count':return 0;
      case 'list_calendar_todos':return tasks;
      case 'list_todos_for_day':case 'list_todos_by_date':return tasks.filter(t=>t.start_date===a.date);
      case 'get_day_bundle':return {todos:tasks.filter(t=>t.start_date===a.date),notes:[],report};
      case 'get_report':return report;
      case 'set_setting':case 'get_setting':return null;
      default:throw Error('个人调用超出预期 '+name);
    }
  };
  return {today,tasks,calls,personal};
}

export async function enablePersonal(u){
  await u.page.evaluate(()=>{
    for(const key of ['pano','day','calendar','report'])Views[key].init();
    FocusDesk.init();
  });
  const go=view=>u.page.evaluate(v=>App.switchView(v),view);
  const today=()=>u.page.evaluate(()=>App.openDay(U.todayStr()));
  const open=(id,scope='#work-focus .ft-list')=>u.el(scope+' [data-pt=open][data-team-id="'+id+'"]');
  const search=async text=>{
    await u.page.evaluate(()=>Find.open());
    await u.el('#find-query').fill(text);
    await u.el('#find-items [role=option]').first().waitFor();
  };
  return {go,today,open,search};
}
