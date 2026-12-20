import {keys, requireThat, strings, text, unique} from './record.mjs';

export function catalog(input) {
  keys(input,['version','default_profile','profiles','common']);
  const version=text(input.version,'流程版本',40);
  const common=unique(strings(input.common,'共同步骤',16,600),'共同步骤');
  requireThat(common.length,'至少需要一个共同步骤');
  requireThat(Array.isArray(input.profiles) && input.profiles.length<=24,'工作类型应为列表');
  const profiles=input.profiles.map(raw=>{
    keys(raw,['id','name','focus','checks']);
    const id=text(raw.id,'工作类型编号',40);
    requireThat(/^[a-z][a-z0-9-]*$/.test(id),'工作类型编号使用小写字母、数字和短横线');
    const checks=unique(strings(raw.checks,'验收问题',12,300),'验收问题');
    requireThat(checks.length,'每种类型至少有一项验收要求');
    return {id,name:text(raw.name,'类型名称',40),focus:text(raw.focus,'工作重点',500),checks};
  });
  unique(profiles.map(p=>p.id),'工作类型编号');
  unique(profiles.map(p=>p.name),'工作类型名称');
  requireThat(profiles.some(p=>p.id===input.default_profile),'找不到默认工作类型');
  return {version,common,profiles,default_profile:input.default_profile};
}

export function setting(flows, raw={}) {
  keys(raw,['default_profile','require_review','extra_checks']);
  const id=raw.default_profile??flows.default_profile;
  requireThat(flows.profiles.some(p=>p.id===id),'默认工作类型不存在，请先核对配置');
  const review=raw.require_review??false;
  requireThat(typeof review==='boolean','require_review 只能填 true 或 false');
  const extra=unique(strings(raw.extra_checks,'项目补充问题',4,300),'项目补充问题');
  for(const p of flows.profiles) unique([...p.checks,...extra],'验收问题');
  return {default_profile:id,require_review:review,extra_checks:extra};
}

export const preferenceName='工作流偏好';
const configStart='<!-- workbench-flow-settings:1 -->';
const configEnd='<!-- /workbench-flow-settings -->';

export function preferenceText(flows, projectName, raw, version='v1.0') {
  const s=setting(flows,raw);
  const name=flows.profiles.find(p=>p.id===s.default_profile).name;
  requireThat(!/[\\/<>:"|?*\x00-\x1f]/.test(projectName) && !/[. ]$/.test(projectName),
    '项目名不能作为工作台 Skill 目录，先保留通用默认值');
  return [
    '# Skill：'+preferenceName,'',
    '> name: '+preferenceName,'> class: 流程类','> scope: '+projectName,
    '> version: '+version,'> status: active','> updated: '+today(),'> inject: on-demand','',
    '使用已启用的工作流插件时，本项目新工作默认使用「'+name+'」。'+(s.require_review?'交付前提醒独立复核。':'需要时发起复核。'),
    '已经开始的工作遵守原任务备注中保留的版本。',...s.extra_checks.map(t=>'- '+t),'',
    configStart,JSON.stringify(s),configEnd,''
  ].join('\n');
}

// Project preferences must come from the approved Skill resource, not a task's free text.
export async function preferences(port,flows,project) {
  const path='workbench://project-skills/'+project.id;
  const index=await port.read(path);
  const uri='workbench://project-skill/'+project.id+'/';
  const exists=index.split('## 未生效')[0].split('\n').some(line=>{
    if(line.startsWith('- '+preferenceName+'（'+project.name+'，'))return true;
    if(!line.startsWith('- '+preferenceName+' — `'+uri))return false;
    const path=line.split('`')[1].slice(uri.length);
    return path===preferenceName || path===encodeURIComponent(preferenceName);
  });
  if(!exists) return {source:'plugin',...setting(flows)};
  const raw=await port.read('workbench://project-skill/'+project.id+'/'+preferenceName);
  requireThat(raw.split(/\r?\n/).includes('> scope: '+project.name) &&
    raw.split(/\r?\n/).includes('> status: active'),'项目工作流偏好尚未批准或归属不匹配');
  const block=raw.split(configStart);
  requireThat(block.length===2 && block[1].split(configEnd).length===2,'无法识别项目偏好，请核对已批准的规则');
  const config=JSON.parse(block[1].split(configEnd)[0].trim());
  return {source:'workbench',...setting(flows,config)};
}

export function snapshot(flows,prefs,profile) {
  const p=flows.profiles.find(p=>p.id===(profile??prefs.default_profile));
  requireThat(p,'找不到指定的工作类型，请用 catalog 查看可选项');
  return {version:flows.version,profile:p.id,name:p.name,focus:p.focus,common:[...flows.common],
    checks:[...p.checks,...prefs.extra_checks],review_rule:prefs.require_review?'建议':'按需'};
}

export function today(at=Date.now()) {
  // Current working dates in Asia/Shanghai use UTC+08. Also works in hosts without Intl.
  return new Date(new Date(at).getTime()+8*3600_000).toISOString().slice(0,10);
}
