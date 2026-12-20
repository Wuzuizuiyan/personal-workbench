// Quick checks for the synthetic forum before pairing it with the real Rust
// server and desktop callback. No port is reserved for a desktop here.
import {test} from 'node:test';
import assert from 'node:assert/strict';
import {startForum,callbackURI} from './team-fixture.mjs';

test('forum rejects incomplete consent, wrong callback or missing PKCE before issuing a code',async t=>{
  const f=await startForum();
  t.after(()=>f.close());
  const valid={client_id:f.client_id,scope:'profile',response_type:'code',redirect_uri:callbackURI,
    state:'local-state',code_challenge_method:'S256',code_challenge:'a'.repeat(43)};
  for(const patch of [{state:''},{code_challenge_method:'plain'},{code_challenge:''},
    {scope:'extra'},{redirect_uri:callbackURI+'/other'},{client_id:'unknown'}]){
    const p=new URLSearchParams({...valid,...patch});
    const response=await fetch(f.origin+'/oauth/authorize?'+p,{headers:{'x-fixture-user':'alice'},redirect:'manual'});
    assert.equal(response.status,400);
    assert.equal(response.headers.get('location'),null);
    await response.text();
  }
  const link=await f.authorize(f.origin+'/oauth/authorize?'+new URLSearchParams(valid),'alice',{follow:false});
  const address=new URL(link.callback);
  assert.equal(address.origin+address.pathname,callbackURI);
  assert.equal(address.searchParams.get('state'),valid.state);
  assert.ok(address.searchParams.has('code'));
});

test('forum uses one-time codes, separate grants and temporary status outages',async t=>{
  const f=await startForum();
  t.after(()=>f.close());
  const form=(path,props)=>fetch(f.origin+'/oauth/'+path,{method:'POST',body:new URLSearchParams({
    client_id:f.client_id,client_secret:f.client_secret,...props})});
  const token=({code,verifier})=>form('token',{code,code_verifier:verifier,redirect_uri:callbackURI,grant_type:'authorization_code'});
  const status=(grant,sub='test-alice')=>form('session-status',{grant_id:grant.grant_id,sub});
  const active=async(grant,sub)=>(await (await status(grant,sub)).json()).active;
  const rejected=await f.issue('alice'),a=await f.issue('alice'),b=await f.issue('alice');
  assert.equal((await token({...rejected,verifier:b.verifier})).status,401);
  const granted=await token(a);
  assert.equal(granted.status,200);
  assert.equal((await token(a)).status,401);
  assert.equal((await token(b)).status,200);
  const {access_token}=await granted.json();
  const userinfo=()=>fetch(f.origin+'/oauth/userinfo',{headers:{authorization:'Bearer '+access_token}});
  const profile=await (await userinfo()).json();
  assert.equal(profile.sub,'test-alice');
  assert.ok(profile.grant_id===a.grant_id);
  assert.equal(await active(a,'test-bob'),false);
  assert.equal(await active(a),true);
  const pause=f.pauseStatus(a);
  const held=active(a);
  try{
    await pause.reached;
    assert.equal(await active(b),true,'另一授权保持可用');
  }finally{pause.release();}
  assert.equal(await held,true);
  f.offline();
  assert.equal((await status(a)).status,503);
  f.offline(false);
  assert.ok(f.revoke(a));
  assert.equal(await active(a),false);
  assert.equal((await userinfo()).status,401);
  assert.equal(await active(b),true);
});
