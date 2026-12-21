import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Authority, type State } from '../src/core.ts';
import type { Grant } from '../src/grok.ts';

const owner='a'.repeat(64);
const original:Grant={owner,access:'fixture-access',renewal:'fixture-private',expires:5000};
async function setup(){
  let now=1000, count=0, fail=false;
  let state:State={schema:1,accounts:[],pairs:[],devices:['alpha','beta','other','pi'].map(id=>({
    id,label:id,revoked:false,last_seen:0,secret_hash:id,...(id==='pi'?{role:'lease' as const}:{})
  }))};
  const auth=new Authority({async load(){return structuredClone(state)},async save(s){state=structuredClone(s)}},
    {async verify(){throw Error('wrong issuer')},async refresh(){throw Error('wrong issuer')}},()=>now);
  const run=(action:string,body:any={},device='alpha')=>auth.run('grok.'+action,body,device);
  const enable=()=>{auth.grokIssuer={
    async verify(grant){return grant.owner},
    async renew(g){count++;if(fail)throw Error('response lost');return {...g,access:'next',renewal:'new-private',expires:now+3600}}
  }};
  const {id}=await run('publish',{owner,label:'A***'});
  const op={id,operation:'test-a'};
  async function ready(){
    enable();await run('import',{...op,grant:original});await run('import.commit',op);
    await run('request',{id},'beta');await run('grant',{id,device:'beta'});
  }
  const lease=(d='beta',v?:number)=>run('lease',{id,owner,consumer:'grokbuild',rejected_version:v},d);
  return {auth,run,id,lease,op,ready,enable,clock:(t:number)=>{now=t},attempts:()=>count,drop:()=>{fail=true}};
}
test('a plain directory and legacy clients cannot use or receive Grok credentials',async()=>{
  const {run,auth,op,lease}=await setup();
  assert.equal((await run('directory')).custody,false);
  await assert.rejects(run('import',{...op,grant:original}),/directory_only/);
  await assert.rejects(run('directory',{},'pi'),/forbidden/);
  assert.equal((await auth.run('accounts',{},'alpha')).accounts.length,0);
  assert.equal((await auth.run('accounts',{},'pi')).accounts.length,0);
  await assert.rejects(lease('beta'),/forbidden/);
});
test('two devices and 20 concurrent renewals use one grant; old rejection is stale',async()=>{
  const {run,lease,ready,clock,attempts}=await setup();await ready();clock(4900);
  const grants=await Promise.all(Array.from({length:20},(_,i)=>lease(i%2?'alpha':'beta',2)));
  assert.equal(attempts(),1);
  assert.ok(grants.every(v=>v.version===3&&v.access==='next'&&!('renewal'in v)));
  assert.equal((await lease('alpha',2)).version,3);
  assert.equal(attempts(),1);
  assert.doesNotMatch(JSON.stringify(await run('directory')),/private|fixture-access|next/);
});
test('revoke, stale permissions, owner and consumer mismatch, no implicit grant',async()=>{
  const {run,id,ready,lease}=await setup();await ready();
  await assert.rejects(lease('other'),/forbidden/);
  await assert.rejects(run('lease',{id,consumer:'unknown',owner}),/forbidden/);
  await assert.rejects(run('lease',{id,consumer:'grokbuild',owner:'bad'}),/forbidden/);
  await assert.rejects(run('export.begin',{id,operation:'b'},'beta'),/forbidden/);
  await run('revoke',{id,device:'beta'});
  await assert.rejects(lease('beta'),/forbidden/);
  assert.equal((await lease('alpha')).access,'fixture-access');
});
test('unknown refresh outcome is durable and never retried by the alarm',async()=>{
  const {auth,run,id,lease,ready,clock,attempts,drop}=await setup();await ready();clock(4900);drop();
  await assert.rejects(lease(),/reauthorize/);
  await auth.run('maintenance',{},null,true);
  await assert.rejects(lease());
  assert.equal((await run('status',{id})).state,'uncertain');
  assert.equal(attempts(),1);
});
test('staged transfer never overlaps issuance and both commits survive a lost reply',async()=>{
  const {run,id,lease,op,enable}=await setup();enable();
  await run('import',{...op,grant:original});await assert.rejects(lease('alpha'));
  await run('import.commit',op);await run('import.commit',op);
  const out={id,operation:'b'};
  assert.equal((await run('export.begin',out)).grant.owner,owner);
  await assert.rejects(lease('alpha'));
  await assert.rejects(run('export.commit',{id,operation:'wrong'}));
  await run('export.commit',out);await run('export.commit',out);
  assert.equal((await run('status',{id})).state,'directory');
  await assert.rejects(lease('alpha'));
});
test('maintenance renews only enabled accounts, import abort is explicit',async()=>{
  const {run,auth,id,op,enable,clock,attempts}=await setup();enable();
  await run('import',{...op,grant:original});await run('import.abort',op);
  assert.equal((await run('status',{id})).state,'directory');
  const next={id,operation:'fresh'};
  await run('import',{...next,grant:original});await run('import.commit',next);
  await run('automatic',{id,enabled:false});clock(4700);await auth.run('maintenance',{},null,true);
  assert.equal(attempts(),0);await run('automatic',{id,enabled:true});await auth.run('maintenance',{},null,true);
  assert.equal(attempts(),1);
});
