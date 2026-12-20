// Host-neutral entry point. A host supplies approved text assets and an MCP data port.
// Desktop and command-line invocations use the same code and the same records.
import {createWorkflow,overview} from './workflow.mjs';
import {makeProposal} from './proposal.mjs';
import {render} from './view.mjs';
import {active} from './options.mjs';
export {configure} from './options.mjs';
import {keys,requireThat} from './record.mjs';
import {clientEntries} from './runs.mjs';

export async function invoke(port,assets,action,params={}) {
  const flows=active(assets,port.settings);
  if(action==='procedure_help')return assets['组合执行.md'];
  if(action==='view') {
    keys(params,['project_id']);
    const rows=await overview(port,{...params,include_done:true},true,flows.version);
    const clients=await clientEntries(port,params.project_id,rows,flows.version);
    return render(assets['index.html'],flows,rows,clients);
  }
  if(action==='propose_preferences') {
    requireThat(params?.project_id&&params.preference,'需要项目编号与明确的项目偏好');
    return makeProposal(port,flows,assets['工作台协作.md'],params);
  }
  const workflow=createWorkflow(port,flows);
  requireThat(Object.hasOwn(workflow,action),'没有这个工作流操作');
  return workflow[action](params);
}
