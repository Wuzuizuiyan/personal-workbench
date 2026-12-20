import {readFile} from 'node:fs/promises';
import {stdin} from 'node:process';
import {withWorkbench,diagnoseWorkflow} from './stdio.mjs';
import {today} from './rules.mjs';
import {makeProposal} from './proposal.mjs';

const source=async name=>readFile(new URL(name,import.meta.url),'utf8');
const commands=[...JSON.parse(await source('manifest.json')).extension.actions.map(v=>v.name),'propose','doctor'];
const [cmd,flag,exe,...rest]=process.argv.slice(2);
try {
  if(!cmd||cmd==='--help'){
    console.log('node cli.mjs <操作> --exe <工作台绝对路径>\n'+commands.join(' | ')+'\n参数从标准输入读取 JSON。所有写入都通过现有工作台 MCP。');
  }else{
    if(!commands.includes(cmd)||flag!=='--exe'||!exe||rest.length)throw Error('参数无效，请执行 node cli.mjs --help');
    stdin.setEncoding('utf8');
    let raw='';
    for await (const chunk of stdin) {
      raw+=chunk;
      if(Buffer.byteLength(raw,'utf8')>512*1024)throw Error('输入过长，请将大材料留在来源处');
    }
    const params=JSON.parse(raw.trim()||'{}');
    const value=await withWorkbench(exe,async port=>{
      if(cmd==='doctor')return diagnoseWorkflow(port,params);
      if(cmd==='propose')return makeProposal(port,JSON.parse(await source('flows.json')),await source('工作台协作.md'),params);
      if(cmd==='begin') {
        await port.read('workbench://status');
        await port.call('get_day',{date:today()});
      }
      const plugin_id='workflow';
      const catalog=await port.call('list_plugin_extensions',{});
      const installed=catalog.result.items.find(v=>v.plugin_id===plugin_id);
      if(!installed)throw Error('当前工作台尚未启用工作流，未修改任务。请先核对插件与授权');
      const action=installed.actions.find(a=>a.name===cmd);
      if(!action)throw Error('当前获准版本不支持 '+cmd);
      const reply=await port.call(action.write?'plugin_action':'plugin_query',{plugin_id,action:cmd,params});
      return reply.result;
    });
    console.log(cmd==='view'?value:JSON.stringify(value,null,2));
  }
} catch(err) {
  console.error(err.message);
  process.exitCode=1;
}
