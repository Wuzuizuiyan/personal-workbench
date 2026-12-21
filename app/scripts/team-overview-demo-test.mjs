// node scripts/team-overview-demo-test.mjs. Uses the synthetic demo only.
// Supply Playwright via NODE_PATH, CHROME_PATH for a local Chromium build,
// and optionally WORKBENCH_TEAM_SHOTS for screenshots and diagnostics.
import assert from 'node:assert/strict';
import {mkdirSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {browserForTeam} from './team-page-fixture.mjs';

const out=process.env.WORKBENCH_TEAM_SHOTS;
const url=new URL('./team-overview-demo.html',import.meta.url).href;
const browser=await browserForTeam();
const errors=[],records=[];
if(out)mkdirSync(out,{recursive:true});

async function exercise(width,height,dark){
  const page=await browser.newPage({viewport:{width,height},timezoneId:'Asia/Shanghai',reducedMotion:'reduce'});
  page.setDefaultTimeout(4000);
  page.on('pageerror',e=>errors.push(e.message));
  page.on('console',e=>{if(e.type()==='error')errors.push(e.text());});
  await page.route(/^https?:/,route=>{errors.push('原型意外访问网络');return route.abort();});
  const view=page.locator('.to-overview');
  const action=(name,id)=>view.locator('[data-overview="'+name+'"]'+(id?'[data-id="'+id+'"]':''));
  const tasks=(container,id)=>container.locator('[data-team="task"][data-id="'+id+'"]');
  const grid=view.locator('.to-grid');
  const bar=id=>grid.locator('.to-bar[data-id="'+id+'"]');
  const risks=view.locator('.to-risks');
  const shot=async name=>{
    if(out)await page.screenshot({fullPage:true,path:join(out,'demo-'+width+'-'+name+'.png')});
  };
  const date=async(id,value)=>{
    const field=page.locator('#demo-'+id);
    await field.fill('2027-01-'+value);
    await field.blur();
  };
  const fit=async name=>{
    const layout=await view.evaluate(host=>{
      const root=document.documentElement;
      const clipped=[host,...host.querySelectorAll('.to-risks,.to-filters,.to-undated,.to-focus')].filter(el=>
        el.clientWidth&&el.scrollWidth>el.clientWidth+2&&!['auto','scroll'].includes(getComputedStyle(el).overflowX)
      ).map(el=>el.className);
      return {viewport:root.clientWidth,document:root.scrollWidth,clipped};
    });
    records.push({width,height,dark,name,...layout});
    assert.ok(layout.document<=layout.viewport+2,'页面整体横向溢出 '+JSON.stringify(layout));
    assert.deepEqual(layout.clipped,[],'关键区域被裁切');
  };
  try{
    await page.goto(url);
    if(dark)await page.locator('#demo-dark').click();
    await view.waitFor();
    const initial=await view.innerText();
    for(const word of ['试玩制作','交付试玩包','提交配置','集成试玩包','试玩验证','待认领'])assert.ok(initial.includes(word),word);
    assert.equal(await tasks(view.locator('.to-undated'),'idea').count(),1);
    assert.equal(await bar('idea').count(),0,'无日期工作不应形成时间条');
    assert.ok(await tasks(view,'done').count(),'已交付仍能回查');
    for(const id of ['start','end'])assert.ok(await bar(id).evaluate(el=>el.classList.contains('partial')),id);
    for(const id of ['config','icons'])assert.ok(await bar(id).evaluate(el=>!el.classList.contains('partial')),id);
    await fit('initial');
    await shot('initial');
    assert.match(await risks.innerText(),/等待配乐授权/);
    assert.doesNotMatch(await view.locator('.to-due').innerText(),/原型走查/);
    for(const name of ['玩法验证','试用复查'])assert.ok((await grid.innerText()).includes(name));
    await grid.locator('.to-row-link[data-overview="phase"][data-id="check"]').click();
    assert.match(await view.locator('.to-phase').innerText(),/完成复查/);
    await view.locator('.to-phase button').click();
    const before=await risks.innerText();
    await date('end','15');
    const delayed=await risks.innerText();
    assert.notEqual(delayed,before,'延期后风险未更新');
    for(const word of ['提交配置','集成试玩包','13','14','15'])assert.ok(delayed.includes(word),'风险缺少 '+word);
    assert.match(await tasks(risks,'play').innerText(),/集成试玩包/);
    assert.match(await view.locator('.to-focus').innerText(),/风险/);
    assert.match(await grid.locator('.to-flag[data-id="config"]').getAttribute('title'),/2027-01-13/);
    await grid.locator('.to-row-link[data-id="integrate"]').click();
    const detail=page.locator('dialog[open]');
    await detail.waitFor();
    const body=await detail.innerText();
    for(const word of ['乙','提交配置','甲','试玩验证','丙','2027-01-14','交付试玩包'])assert.ok(body.includes(word),word);
    await tasks(detail,'config').click();
    assert.match(await detail.locator('h2').innerText(),/提交配置/);
    assert.match(await detail.innerText(),/2027-01-15.*2027-01-13/s);
    await detail.locator('form button').click();
    const [config,icons]=await Promise.all(['config','icons'].map(id=>bar(id).boundingBox()));
    assert.ok(config.x<icons.x+icons.width&&icons.x<config.x+config.width,'同一成员两项工作在时间轴上有重叠');
    assert.ok(config.y+config.height<=icons.y+1||icons.y+icons.height<=config.y+1,'并行任务条互相遮挡');
    records.push({width,before,delayed,config,icons});
    const alignment=await grid.evaluate(host=>{
      const heads=[...host.querySelectorAll('.to-axis .to-track > span')];
      const rows=[...host.querySelectorAll('.to-row:not(.to-axis) .to-track')];
      const offsets=[];
      for(const row of rows){
        const days=[...row.querySelectorAll('i')];
        if(days.length!==heads.length)throw Error('日期列数不一致');
        days.forEach((day,i)=>{
          const title=heads[i];
          if(title.classList.contains('today')!==day.classList.contains('today'))throw Error('今天标注错位');
          offsets.push(Math.abs(day.getBoundingClientRect().left-title.getBoundingClientRect().left));
        });
      }
      return {columns:heads.length,rows:rows.length,maxOffset:Math.max(...offsets)};
    });
    records.push({width,...alignment});
    assert.equal(alignment.columns,14);
    assert.ok(alignment.rows>0&&alignment.maxOffset<=1,'时间条背景日期与表头错位 '+JSON.stringify(alignment));
    await fit('delayed');
    await shot('delayed');
    await action('member','a').first().click();
    assert.equal(await bar('config').count(),1);
    assert.equal(await bar('integrate').count(),0,'成员筛选不应混入队友的时间条');
    assert.ok(await view.locator('.to-filters [aria-pressed=true]').count());
    await action('reset').first().click();
    await bar('integrate').waitFor();
    await action('milestone','demo').first().click();
    const focus=view.locator('.to-focus');
    await focus.waitFor();
    assert.match(await focus.innerText(),/交付试玩包/);
    assert.equal(await bar('icons').count(),0);
    assert.equal(await bar('config').count(),1);
    assert.match(await focus.innerText(),/提交配置/);
    await fit('filtered');
    await action('reset').first().click();
    await action('calendar').first().click();
    const day=n=>view.locator('.to-day[data-date="2027-01-'+n+'"]');
    for(const [n,id] of [['13','config'],['14','integrate'],['15','play']])
      assert.equal(await tasks(day(n),id).count(),1,'月历 '+n+' 日 '+id);
    assert.equal(await tasks(day('15'),'config').count(),1,'预计日更新，原截止日仍在');
    await fit('calendar');
    await shot('calendar');
    await action('timeline').first().click();
    await date('end','13');
    assert.equal(await risks.innerText(),before,'还原预计日期后不应残留过期预警');
    await date('today','14');
    assert.match(await tasks(view.locator('.to-due'),'config').innerText(),/逾期/);
    await date('today','13');
    await action('calendar').first().click();
    assert.equal(await tasks(day('13'),'config').count(),1,'同日完成与截止不得重复');
    assert.equal(await tasks(day('15'),'config').count(),0,'清除旧预计日期');
    const merged=await tasks(day('13'),'config').innerText();
    assert.match(merged,/预计完成/);
    assert.match(merged,/截止/);
    await action('prev').click();
    assert.equal(await view.locator('.to-day[data-date="2026-12-20"]').count(),1);
    await action('next').click();
    await action('next').click();
    assert.equal(await view.locator('.to-day[data-date="2027-02-20"]').count(),1);
    await action('today').click();
    await day('13').waitFor();
    if(width===1440)await checkUnknownDates(page);
    assert.deepEqual(errors,[]);
    console.log('通过',width,height,dark?'暗色':'浅色','阶段、里程碑、任务日期、排期重叠、风险、筛选和月历');
  }catch(error){
    await shot('failure');
    if(out)writeFileSync(join(out,'demo-'+width+'-failure.txt'),[error.stack,errors,await page.locator('body').innerText()].join('\n'));
    throw error;
  }finally{await page.close();}
}

async function checkUnknownDates(page){
  // A second project and undated work must not hide the next dated commitment.
  const result=await page.evaluate(()=>{
    const me={id:'a',name:'成员甲'};
    const projects=[{id:'p',title:'本项目',stage:'开发',owner_id:'a'}];
    const milestones=[
      {id:'m1',title:'另一个项目',project_id:'q',owner_id:'a',target_date:'2027-01-14'},
      {id:'m2',title:'日期未定',project_id:'p',owner_id:'a',target_date:null},
      {id:'m3',title:'即将交付',project_id:'p',owner_id:'a',target_date:'2027-01-15'}
    ];
    const ctx=TeamDesk.context({projects,me,members:[me],tasks:[],milestones,phases:[]},'p');
    const el=document.createElement('div');
    el.innerHTML=TeamOverview.render(ctx,{},'2027-01-13');
    return {focus:el.querySelector('.to-focus').textContent,body:el.textContent};
  });
  assert.doesNotMatch(result.body,/另一个项目/);
  assert.match(result.focus,/即将交付/);
}

try{
  console.log('Chromium',browser.version());
  await exercise(1440,920,false);
  await exercise(900,600,true);
  await exercise(680,630,false);
}finally{
  await browser.close();
  if(out)writeFileSync(join(out,'demo-report.json'),JSON.stringify({records,errors},null,2));
}
