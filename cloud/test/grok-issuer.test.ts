import {test} from 'node:test';
import assert from 'node:assert/strict';
import {Authority,hash,type State} from '../src/core.ts';
import {XaiIssuer} from '../src/grok-issuer.ts';

const client='b1a00492-073a-47ea-816f-4c329264a828';
const owner=await hash(JSON.stringify({user:'u',team:'t',principal:'p',kind:'Team',org:null}));
const profile={userId:'u',teamId:'t',principalId:'p',principalType:'Team'};
const token=(exp:number,extra={})=>'synthetic.'+Buffer.from(JSON.stringify({
  sub:'u',iss:'https://auth.x.ai',client_id:client,aud:client,scope:'grok-cli:access api:access',
  exp,principal_type:'Team',team_id:'t',principal_id:'p',...extra,
})).toString('base64url')+'.fixture';
const original={access:token(2000),renewal:'private-old',expires:2000,owner};

test('the personal Worker checks the original OAuth client, upstream identity and expiry',async t=>{
  const fetcher=t.mock.method(globalThis,'fetch',async()=>Response.json(profile));
  const issuer=new XaiIssuer();
  assert.equal(await issuer.verify(original),owner);
  for(const extra of [{iss:'https://other.example.invalid'},{aud:'third-party'},{client_id:'other'},{scope:'api:access'}])
    await assert.rejects(issuer.verify({...original,access:token(2000,extra)}),/grok_identity/);
  await assert.rejects(issuer.verify({...original,expires:9000}),/expiry/);
  assert.equal(fetcher.mock.calls.length,1);
  assert.equal(fetcher.mock.calls[0].arguments[0],'https://cli-chat-proxy.grok.com/v1/user');
  await assert.rejects(issuer.verify({...original,access:token(2000,{team_id:'x'})}),/identity/);
  fetcher.mock.mockImplementation(async()=>new Response(null,{status:302,headers:{Location:'https://example.invalid'}}));
  await assert.rejects(issuer.verify(original),/reauthorize/);
  assert.equal(fetcher.mock.calls.at(-1)?.arguments[1]?.redirect,'manual');
});

test('xAI refresh without rotation keeps the prior refresh grant and uses only the official endpoint',async t=>{
  t.mock.method(globalThis,'fetch',async (url,init)=>{
    assert.equal(url,'https://auth.x.ai/oauth2/token');
    assert.equal(init?.method,'POST');
    assert.equal(init?.redirect,'manual');
    assert.deepEqual(Object.fromEntries(new URLSearchParams(String(init?.body))),
      {grant_type:'refresh_token',refresh_token:original.renewal,client_id:client});
    return Response.json({access_token:token(8000)});
  });
  assert.deepEqual(await new XaiIssuer().renew(original),{...original,access:token(8000),expires:8000});
});

test('alarm rotation survives profile outage and restart, Pi and Grok share one verified grant',async t=>{
  let now=1000, rotations=0, online=true;
  let state:State={schema:1,devices:['desktop','other','lease'].map(id=>({id,label:id,secret_hash:id,revoked:false,last_seen:0,
    ...(id==='lease'?{role:'lease' as const}:{})})),pairs:[],accounts:[]};
  const start=()=>{
    const a=new Authority({load:async()=>structuredClone(state),save:async s=>{state=structuredClone(s)}},
      {verify:async()=>{throw Error()},refresh:async()=>{throw Error()}},()=>now);
    a.grokIssuer=new XaiIssuer();return a;
  };
  let a=start();
  t.mock.method(globalThis,'fetch',async(url)=>{
    if(String(url).endsWith('/token')){
      rotations++;return Response.json({access_token:token(9000),refresh_token:'private-new'});
    }
    return online?Response.json(profile):new Response(null,{status:503});
  });
  const run=(op:string,params:any,who='desktop')=>a.run('grok.'+op,params,who);
  const {id}=await run('publish',{label:'Fixture',owner});
  const op={id,operation:'a'};
  await run('import',{...op,grant:original});await run('import.commit',op);
  const pi={id,owner,consumer:'pi'};
  await assert.rejects(run('lease',pi,'lease'),/forbidden/);
  await assert.rejects(run('lease',pi,'other'),/forbidden/);
  await run('request',{id},'other');await run('grant',{id,device:'other'});
  now=1500;online=false;await a.run('maintenance',{},null,true);
  assert.equal(state.grok?.[0].status,'verifying');
  assert.equal(state.grok?.[0].grant?.renewal,'private-new');
  a=start();
  await assert.rejects(run('lease',pi),/unavailable/);
  online=true;await a.run('maintenance',{},null,true);
  for(const consumer of ['pi','grokbuild']){
    const lease=await run('lease',{...pi,consumer},'other');
    assert.equal(lease.access,token(9000));
    assert.deepEqual(Object.keys(lease).sort(),['access','expires','id','owner','version']);
  }
  assert.equal(rotations,1);
  await run('revoke',{id,device:'other'});
  await assert.rejects(run('lease',pi,'other'),/forbidden/);
  assert.doesNotMatch(JSON.stringify(await run('directory',{})),/private-new|synthetic\./);
});
