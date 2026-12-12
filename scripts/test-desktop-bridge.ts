// Synthetic renderer + protocol peer; uses the exact JavaScript shipped in the helper.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { webcrypto } from 'node:crypto';

const source=readFileSync(new URL('../macos/Sources/DesktopBridge/bridge.js',import.meta.url),'utf8');
const automatic=readFileSync(new URL('../macos/Sources/DesktopBridge/automatic.js',import.meta.url),'utf8');
function jwt(user:string,generation=1):string {
    return `header.${Buffer.from(JSON.stringify({exp:2000000000,generation,'https://api.openai.com/auth':{chatgpt_user_id:user,chatgpt_account_id:`workspace-${user}`}})).toString('base64url')}.synthetic`;
}
function fixture(readyState='complete') {
    let token=jwt('a'),mode:string|null='chatgpt',active=false,success=true,readFails=false,readMessage='synthetic-private-error',completionDelay=0,landed=true;
    // Latest turn status of a thread in systemError; null when the thread is not in that state.
    let errored:string|null=null;
    // How the thread was started: a background generation is ephemeral with its own source.
    let origin:{ephemeral?:boolean,threadSource?:string|null}={};
    let reloads=0;
    const listeners:((e:{data:any})=>void)[]=[];
    let injections=0;
    const emit=(data:any)=>listeners.forEach(l=>l({data}));
    const subscriptions=new Set<(m:any)=>void>();
    const notify=(method:string,params:any)=>subscriptions.forEach(fn=>fn({method,params}));
    const calls:string[]=[];
    const request=async(message:any):Promise<any>=>{
        assert.equal(message.hostId,'local');
        assert.equal(message.type,undefined);
        const {id,method,params}=message.request;
        calls.push(method);
        let result:any;
        switch(method) {
            // Signed out, Codex reports no method and no token.
            case 'getAuthStatus': result=mode?{authMethod:mode,authToken:token}:{authMethod:null,authToken:null,requiresOpenaiAuth:true};break;
            case 'thread/loaded/list':result={data:['synthetic-thread'],nextCursor:null};break;
            case 'thread/read':result={thread:{name:'合成任务',status:{type:active?'active':errored?'systemError':'idle',activeFlags:[]},...origin}};break;
            case 'thread/turns/list':assert.equal(params.limit,1);result={data:[{id:'synthetic-turn',status:errored??'completed',items:[]}],nextCursor:null};break;
            case 'account/login/start':injections++;if(landed){token=params.accessToken;mode='chatgptAuthTokens';}result={type:'chatgptAuthTokens'};break;
            case 'account/read':result={account:{type:'chatgpt'}};break;
            default:throw Error('unexpected fixture method');
        }
        queueMicrotask(()=>{
            emit({type:'mcp-response',hostId:'local',message:{id,...readFails&&method==='account/read'?{error:{code:-32603,message:readMessage}}:{result}}});
            if(method==='account/login/start') {
                // Codex reads the account online before it reports completion.
                const complete=()=>{notify('account/login/completed',{loginId:null,success:success&&landed});if(success&&landed)notify('account/updated',{authMode:mode});};
                if(completionDelay)setTimeout(complete,completionDelay);else complete();
            }
        });
    };
    const server={request};
    const manager={async subscribe(options:any){
        assert.equal(options.type,'notification');
        assert.equal(options.key.hostId,'local');
        const handler=(m:any)=>{ if(options.methods.includes(m.method)) options.listener(m); };
        subscriptions.add(handler);
        return {[Symbol.dispose](){subscriptions.delete(handler);}};
    }};
    let changeManager:(active:boolean)=>void=()=>{};
    const appServerManagers={async subscribe(host:string,listener:(s:any)=>void){
        assert.equal(host,'local');
        changeManager=active=>listener(active?{status:'ready',manager}:{status:'unavailable'});
        changeManager(true);
        return {[Symbol.dispose](){changeManager=()=>{};}};
    }};
    const registry={appHost:{},appServices:{appServer:server,appServerManagers}};
    const cache={synthetic:{exports:registry},other:{exports:{}}};
    const document={readyState,querySelectorAll:()=>[
        {src:'app://-/assets/entry.fixture.js'},{src:'app://-/assets/dependency.js'},{src:'https://example.invalid/entry.js'}
    ]};
    const load=async (url:string)=>{
        assert.ok(url.startsWith('app://-/assets/'));
        return url.endsWith('entry.fixture.js')?{__webpack_require__:{c:cache}}:{};
    };
    const context=vm.createContext({window:{electronBridge:{sendMessageFromView:()=>{throw Error('not implemented in Electron')}},
        addEventListener:(_:string,l:(e:any)=>void)=>listeners.push(l)},document,location:{reload:()=>{reloads++}},crypto:webcrypto,TextEncoder,TextDecoder,Uint8Array,atob,Date,setTimeout,clearTimeout});
    vm.runInContext(automatic,context);
    const install=()=>vm.runInContext(source,context)(load);
    const ready=install();
    const call=async(operation:string,params:any={}):Promise<any>=>{
        assert.equal(await ready,true);
        return context.__authManagerDesktopV1.call({operation,params});
    };
    const auth=(user:string,generation=1)=>({accessToken:jwt(user,generation),chatgptAccountId:`workspace-${user}`,chatgptPlanType:'pro'});
    const apply=(user:string)=>call('apply',{previousOwner:'codex:a:workspace-a',owner:`codex:${user}:workspace-${user}`,auth:auth(user)});
    return {ready,call,auth,apply,notify,server,cache,document,install,calls,subscriptions,changeManager:(active:boolean)=>changeManager(active),
        bridge:()=>context.__authManagerDesktopV1,listenerCount:()=>listeners.length,state:()=>({token,mode,injections,reloads}),setActive:(v:boolean)=>{active=v},setOrigin:(v:{ephemeral?:boolean,threadSource?:string|null})=>{origin=v},setErrored:(v:string|null)=>{errored=v},setSuccess:(v:boolean)=>{success=v},setReadFails:(v:boolean,message?:string)=>{readFails=v;if(message)readMessage=message},setCompletionDelay:(ms:number)=>{completionDelay=ms},setLanded:(v:boolean)=>{landed=v},setSignedOut:()=>{mode=null}};
}
// A reload is scheduled 200 ms after the bridge answers.
const settled=()=>new Promise(resolve=>setTimeout(resolve,250));
let passed=0;
async function test(name:string,run:()=>Promise<void>):Promise<void>{await run();passed++;console.log(`PASS ${name}`);}
await test('only a unique, complete app-server service is accepted, with a separate startup state',async()=>{
    const missing=fixture();
    Reflect.deleteProperty(missing.server,'request');
    assert.equal(await missing.ready,'bridge_incompatible');
    assert.equal(missing.listenerCount(),0);
    const ambiguous=fixture();
    ambiguous.cache.other.exports=ambiguous.cache.synthetic.exports;
    assert.equal(await ambiguous.ready,'bridge_incompatible');
    const loading=fixture('loading');
    const registry=loading.cache.synthetic.exports;
    assert.equal(await loading.ready,'bridge_not_ready');
    loading.document.readyState='complete';
    const services=registry.appServices;
    registry.appServices=undefined as any;
    assert.equal(await loading.install(),'bridge_not_ready');
    registry.appServices=services;
    assert.equal(await loading.install(),true);
    assert.equal(await loading.install(),true);
    assert.equal(loading.listenerCount(),1);
});
await test('direct replies and asynchronous events both finish the matching local request',async()=>{
    const f=fixture();
    f.server.request=async({request:{id}}:any)=>({type:'mcp-response', hostId:'local',message:{id,result:{authMethod:null,requiresOpenaiAuth:true}}});
    assert.equal((await f.call('poll')).signedOut,true);
    f.server.request=async({request:{id}}:any)=>({type:'mcp-response',hostId:'local',message:{id,error:{message:'synthetic-private-error'}}});
    const error=await f.call('probe');
    assert.equal(error.code,'rpc_failed');
    assert.ok(!JSON.stringify(error).includes('synthetic-private-error'));
    f.server.request=async()=>{throw Error('synthetic transport rejection')};
    assert.equal((await f.call('poll')).code,'rpc_delivery_failed');
    assert.equal(f.state().injections,0);
});
await test('automatic batch and preflight use the same installed app-server connection',async()=>{
    const f=fixture();
    const {owner,instance}=await f.call('preflight');
    const p={owner,instance,batchId:'synthetic-batch',targetOwner:'codex:b:workspace-b'};
    const prepared=await f.call('auto_prepare',p);
    assert.equal(prepared.ok,true);
    assert.equal(prepared.tasks.length,0);
    assert.equal((await f.call('auto_verify',p)).ok,true);
    assert.equal((await f.call('auto_cancel',p)).cancelled,true);
    assert.equal(f.calls.filter(m=>m==='thread/loaded/list').length,3);
    assert.equal(f.state().injections,0);
});
await test('the local manager owns one account subscription until replacement or release',async()=>{
    const f=fixture();
    await f.call('poll');
    const retired=[...f.subscriptions][0];
    f.changeManager(false);
    assert.equal(f.subscriptions.size,0);
    f.changeManager(true);
    await f.call('poll');
    assert.equal(f.subscriptions.size,1);
    const usage={rateLimits:{primary:{usedPercent:20,resetsAt:Math.floor(Date.now()/1000)+600}}};
    retired({method:'account/rateLimits/updated',params:usage});
    assert.equal((await f.call('poll')).usageObservation,null);
    f.notify('account/rateLimits/updated',usage);
    assert.equal((await f.call('poll')).usageObservation.remaining,80);
    await f.call('release');
    assert.equal(f.subscriptions.size,0);
    await f.call('poll');
    assert.equal(f.subscriptions.size,1);
});
await test('preflight reads identity and idle status without injecting credentials',async()=>{
    const f=fixture();
    await f.ready;
    const bridge=f.bridge(), listeners=f.listenerCount();
    assert.equal((await f.call('preflight')).mode,'chatgpt');
    assert.equal(f.bridge(),bridge);
    assert.equal(f.listenerCount(),listeners);
    assert.equal(f.state().injections,0);
    assert.equal(f.state().token,jwt('a'));
    f.setActive(true);
    const refused=await f.call('preflight');
    assert.equal(refused.code,'tasks_active');
    assert.equal(JSON.stringify(refused.tasks),JSON.stringify([{id:'synthetic-thread',name:'合成任务',status:'active',flags:[],source:null}]));
    assert.equal(f.bridge(),bridge);
    assert.equal(f.listenerCount(),listeners);
    assert.equal(f.state().injections,0);
    assert.equal(f.state().mode,'chatgpt');
});
await test('systemError blocks preflight and apply only while the latest turn is still in progress',async()=>{
    const f=fixture();
    f.setErrored('failed');
    assert.equal((await f.call('preflight')).mode,'chatgpt');
    f.setErrored('inProgress');
    const refused=await f.call('preflight');
    assert.equal(refused.code,'tasks_active');
    assert.equal(JSON.stringify(refused.tasks),JSON.stringify([{id:'synthetic-thread',name:'合成任务',status:'systemError',flags:[],source:null}]));
    assert.equal((await f.apply('b')).code,'tasks_active');
    assert.equal(f.state().injections,0);
    f.setErrored('interrupted');
    assert.equal((await f.apply('b')).ok,true);
    assert.equal(f.state().injections,1);
});
await test('same process switch and account confirmation; Codex rebuilds its own page',async()=>{
    const f=fixture();assert.equal((await f.apply('b')).confirmed,true);
    const result=await f.call('apply',{previousOwner:'codex:b:workspace-b',owner:'codex:a:workspace-a',auth:f.auth('a')});
    assert.equal(result.confirmed,true);assert.equal(f.state().injections,2);
    assert.ok(!JSON.stringify(result).includes('accessToken'));
    await settled();assert.equal(f.state().reloads,0);
});
await test('same-account adoption and rebinding do not issue a second login',async()=>{
    const f=fixture();assert.equal((await f.apply('a')).confirmed,true);
    assert.equal((await f.call('bind',{owner:'codex:a:workspace-a'})).confirmed,true);
    assert.equal(f.state().injections,1);
    await settled();assert.equal(f.state().reloads,0);
});
await test('active task blocks injection, including empty active flags',async()=>{
    const f=fixture();f.setActive(true);assert.equal((await f.apply('b')).code,'tasks_active');assert.equal(f.state().injections,0);
});
// Use the sources from the shared production predicate.
const backgroundSources=():string[]=>{
    return automatic.match(/const background = thread =>[^[]*\[([^\]]*)\]\.includes/)?.[1].match(/'[a-z_]+'/g)?.map(s=>s.slice(1,-1)) ?? [];
};
await test('preflight, apply and the automatic carry-over skip the same background sources',async()=>{
    const list=backgroundSources();
    assert.equal(list.length,15);
    const f=fixture();f.setActive(true);f.setOrigin({ephemeral:true,threadSource:list[0]});
    const {owner,instance}=await f.call('preflight');
    const p={owner,instance,batchId:'synthetic-batch',targetOwner:'codex:b:workspace-b'};
    assert.equal((await f.call('auto_prepare',p)).tasks.length,0);
    assert.equal((await f.call('auto_cancel',p)).cancelled,true);
});
await test("the desktop's own background generations never block a switch; a side chat still does",async()=>{
    // 2026-10-15: an ambient-suggestions thread refused two switches while the person had nothing running.
    // The next-message prediction (composer_predictions) runs after every turn: 108 times in 3.2 days.
    for(const origin of [...backgroundSources().map(threadSource=>({ephemeral:true,threadSource})),{ephemeral:true,threadSource:null},{ephemeral:true}]) {
        const f=fixture();f.setActive(true);f.setOrigin(origin);
        assert.equal((await f.call('preflight')).mode,'chatgpt',JSON.stringify(origin));
        assert.equal((await f.apply('b')).confirmed,true,JSON.stringify(origin));
    }
    // A side chat is ephemeral but carries `user`; an unknown source and a saved thread count as tasks.
    for(const origin of [{ephemeral:true,threadSource:'user'},{ephemeral:true,threadSource:'chatgpt_hidden'},{ephemeral:false,threadSource:'ambient_suggestions'},{threadSource:'automation'}]) {
        const f=fixture();f.setActive(true);f.setOrigin(origin);
        const refused=await f.call('preflight');
        assert.equal(refused.code,'tasks_active',JSON.stringify(origin));
        assert.equal(refused.tasks[0].source,origin.threadSource);
        assert.equal((await f.apply('b')).code,'tasks_active',JSON.stringify(origin));
        assert.equal(f.state().injections,0);
    }
});
await test('a login Codex completes after 2.5 seconds is still confirmed',async()=>{
    // Ten real switches took 0.9–1.95 s from the ack to completion; the old 2 s wait had no margin.
    const f=fixture();f.setCompletionDelay(2500);
    const result=await f.apply('b');
    assert.equal(result.confirmed,true);
    await settled();assert.equal(f.state().reloads,0);
});
await test('a login Codex kept without telling its page reloads the page and leaves only a bind',async()=>{
    // Codex keeps the tokens when its online account check fails (success:false, no account/updated):
    // its page still shows a, so it reloads onto the account the app-server holds.
    const f=fixture();f.setSuccess(false);const r=await f.apply('b');assert.equal(r.confirmed,false);assert.equal(r.owner,'codex:b:workspace-b');
    await settled();assert.equal(f.state().reloads,1);
    // The desktop is on b's login: the service binds it instead of logging in again.
    const bound=await f.call('bind',{owner:'codex:b:workspace-b'});
    assert.equal(bound.confirmed,true);assert.equal(bound.boundOwner,'codex:b:workspace-b');
    assert.equal(f.state().injections,1);
});
await test('a login that never landed leaves the page alone',async()=>{
    const f=fixture();f.setLanded(false);const r=await f.apply('b');assert.equal(r.confirmed,false);assert.equal(r.owner,'codex:a:workspace-a');
    await settled();assert.equal(f.state().reloads,0);
});
await test('post-install account read failure is a partial operation; the page follows account/updated',async()=>{
    const f=fixture();f.setReadFails(true);const r=await f.apply('b');assert.equal(r.ok,false);assert.equal(f.state().token,jwt('b'));assert.ok(!JSON.stringify(r).includes('synthetic-private-error'));
    // Codex announced the new account, so its page rebuilds by itself.
    await settled();assert.equal(f.state().reloads,0);
    const g=fixture();g.setReadFails(true);g.setSuccess(false);assert.equal((await g.apply('b')).ok,false);
    await settled();assert.equal(g.state().reloads,1);
});
await test('a login OpenAI refuses is named as such, not as a refused request',async()=>{
    // 2026-12-03: a cloud row's access OpenAI no longer took left Codex unable to read the account.
    const refused='workspace routing discovery unauthorized (401)';
    const f=fixture();f.setReadFails(true,refused);const r=await f.apply('b');
    assert.equal(r.ok,false);assert.equal(r.code,'account_unauthorized');assert.ok(!JSON.stringify(r).includes(refused));
    const g=fixture();g.setReadFails(true);assert.equal((await g.apply('b')).code,'rpc_failed');
});
await test('bind reports whether Codex can read the account, and binds either way',async()=>{
    const f=fixture();await f.apply('b');await f.call('release');
    const ok=await f.call('bind',{owner:'codex:b:workspace-b'});
    assert.equal(ok.confirmed,true);assert.equal(ok.account,'ok');
    f.setReadFails(true,'workspace routing discovery unauthorized (401)');
    const refused=await f.call('bind',{owner:'codex:b:workspace-b'});
    assert.equal(refused.confirmed,true);assert.equal(refused.account,'unauthorized');assert.equal(refused.boundOwner,'codex:b:workspace-b');
    f.setReadFails(true,'synthetic-private-error');
    assert.equal((await f.call('bind',{owner:'codex:b:workspace-b'})).account,'unknown');
});
await test('a signed-out desktop is reported, not refused, and can be logged in',async()=>{
    // 2026-11-25: a cloud row's access-only file left the desktop signed out, and the bridge refused to take it over.
    const f=fixture();f.setSignedOut();
    const seen=await f.call('poll');
    assert.equal(seen.ok,true);assert.equal(seen.signedOut,true);assert.equal(seen.owner,null);assert.equal(seen.mode,null);
    assert.equal((await f.call('preflight')).signedOut,true);
    assert.equal((await f.call('bind',{owner:'codex:b:workspace-b'})).code,'identity_changed');
    assert.equal(f.state().injections,0);
    const r=await f.apply('b');
    assert.equal(r.confirmed,true);assert.equal(r.owner,'codex:b:workspace-b');assert.equal(r.mode,'chatgptAuthTokens');
    await settled();assert.equal(f.state().reloads,0);
});
await test('unrelated identity never injected, and the page is left alone',async()=>{
    const f=fixture();const r=await f.call('apply',{previousOwner:'other',owner:'codex:b:workspace-b',auth:f.auth('b')});assert.equal(r.code,'identity_changed');assert.equal(f.state().injections,0);
    await settled();assert.equal(f.state().reloads,0);
});
await test('an active task permits binding but never a second login to push a new generation',async()=>{
    const f=fixture();await f.apply('b');f.setActive(true);
    assert.equal((await f.call('bind',{owner:'codex:b:workspace-b'})).confirmed,true);
    assert.equal((await f.call('update',{previousOwner:'codex:b:workspace-b',owner:'codex:b:workspace-b',auth:f.auth('b',2)})).ok,false);
    assert.equal((await f.call('apply',{previousOwner:'codex:b:workspace-b',owner:'codex:b:workspace-b',auth:f.auth('b',2)})).code,'tasks_active');
    assert.equal(f.state().injections,1);
});
await test('reopening manager explicitly reconfirms the desktop login',async()=>{
    const f=fixture();await f.apply('b');await f.call('release');
    assert.equal((await f.call('poll')).boundOwner,null);
    assert.equal((await f.call('bind',{owner:'codex:a:workspace-a'})).ok,false);
    assert.equal((await f.call('bind',{owner:'codex:b:workspace-b'})).confirmed,true);
    const p=await f.call('poll');assert.equal(p.boundOwner,'codex:b:workspace-b');
});
await test('quota notifications use core windows and are discarded when identity changes',async()=>{
    const f=fixture();await f.call('poll');
    const expiry=Math.floor(Date.now()/1000)+3000;
    f.notify('account/rateLimits/updated',{rateLimits:{limitId:'review',primary:{usedPercent:100,resetsAt:expiry}}});
    assert.equal((await f.call('poll')).usageObservation,null);
    f.notify('account/rateLimits/updated',{rateLimitsByLimitId:{codex:{limitId:'codex',primary:{usedPercent:98,resetsAt:expiry},secondary:{usedPercent:20,resetsAt:expiry+300}}}});
    const observation=(await f.call('poll')).usageObservation;
    assert.equal(observation.remaining,2);assert.equal(observation.expires_at,expiry);
    assert.equal(observation.owner,'codex:a:workspace-a');
    f.notify('account/updated',{authMode:'chatgpt'});
    assert.equal((await f.call('poll')).usageObservation,null);
    f.notify('account/rateLimits/updated',{rateLimits:{primary:{usedPercent:101,resetsAt:expiry}}});
    assert.equal((await f.call('poll')).usageObservation,null);
    assert.equal(f.state().injections,0);
});
console.log(JSON.stringify({passed,realCredentials:0,realDesktopMutations:0}));
