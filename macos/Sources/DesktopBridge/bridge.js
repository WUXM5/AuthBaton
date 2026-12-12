// Runs only in the inspected Codex primary renderer. Never logs credentials.
(async (loadModule = src => import(src)) => {
  const key = '__authManagerDesktopV1';
  const revision = 16;
  if (globalThis[key]?.revision===revision) return true;

  // The desktop's entry module exports its runtime. Read the already loaded service
  // registry, never execute module factories or depend on a build's chunk/module IDs.
  async function serviceModule() {
    for (const {src} of [...document.querySelectorAll('script[type="module"][src]')].reverse()) {
      if (!/^app:\/\/-\/assets\/[\w.-]+\.js$/.test(src)) continue;
      const cache = (await loadModule(src)).__webpack_require__?.c;
      if (!cache) continue;
      const matches = Object.values(cache).filter(({exports: api}) =>
        api && Object.hasOwn(api,'appHost') && Object.hasOwn(api,'appServices'));
      return matches.length===1 ? matches[0].exports : null;
    }
  }
  // The entry module is loaded before the desktop sets appServices, even
  // after document.readyState is complete. No request can be sent until then.
  if (document.readyState==='loading') return 'bridge_not_ready';
  const registry = await serviceModule();
  if (registry && !registry.appServices) return 'bridge_not_ready';
  const server = registry?.appServices?.appServer;
  if (typeof server?.request!=='function' ||
      typeof registry.appServices.appServerManagers?.subscribe!=='function') return 'bridge_incompatible';

  const pending = new Map();
  let serial = 0, binding = null, completed = null, updated = false;
  const instance = crypto.randomUUID();
  let observedOwner=null, usageObservation=null;
  // Most replies arrive as window events. A request refused synchronously by
  // the desktop instead resolves to the same envelope on the request itself.
  function response(envelope) {
    if (envelope?.type!=='mcp-response' || envelope.hostId!=='local') return;
    const m=envelope.message, p=pending.get(m?.id);
    if (!p) return;
    clearTimeout(p.timer);
    pending.delete(m.id);
    if (m.error) p.reject(Error(/unauthorized \(401\)/.test(m.error.message??'')?'account_unauthorized':'rpc_failed'));
    else p.resolve(m.result);
  }
  const rpc = (method, params) => new Promise((resolve, reject) => {
    const id = `authmanager:${instance}:${++serial}`;
    // A status read can wait behind app-server's 10 second renewal window.
    const timeout = ['getAuthStatus','account/read'].includes(method) ? 11000 : 4500;
    const timer = setTimeout(() => { pending.delete(id); reject(Error('rpc_timeout')); }, timeout);
    pending.set(id, {resolve, reject, timer});
    Promise.resolve().then(() => server.request({hostId:'local',request:{id,method,params}}))
      .then(reply => { if (reply?.message?.id===id) response(reply); })
      .catch(() => {clearTimeout(timer); pending.delete(id); reject(Error('rpc_delivery_failed'));});
  });
  function identity(token) {
    const payload = token.split('.')[1];
    const claims = JSON.parse(new TextDecoder().decode(Uint8Array.from(atob(payload.replace(/-/g,'+').replace(/_/g,'/')), c => c.charCodeAt(0))));
    const a = claims['https://api.openai.com/auth'];
    const user = a?.chatgpt_user_id ?? a?.user_id;
    const workspace = a?.chatgpt_account_id;
    if (!user || !workspace) throw Error('identity_missing');
    return {owner:`codex:${user}:${workspace}`, workspace, expiresAt:claims.exp};
  }
  async function status() {
    const value = await rpc('getAuthStatus', {includeToken:true, refreshToken:false});
    // Signed out: Codex has no login it can use (it ignores a chatgptAuthTokens file on start). Reported, so
    // AuthBaton can log it in; any other kind of login is still refused.
    if (value.authMethod==null && value.requiresOpenaiAuth!==false) {
      observedOwner=null;usageObservation=null;
      return {owner:null, workspace:null, expiresAt:null, mode:null, hash:null, signedOut:true};
    }
    if (!['chatgpt','chatgptAuthTokens'].includes(value.authMethod) || !value.authToken) throw Error('unsupported_auth');
    const hash = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',new TextEncoder().encode(value.authToken))), b=>b.toString(16).padStart(2,'0')).join('');
    const owner=identity(value.authToken).owner;
    if(observedOwner!==owner)usageObservation=null;
    observedOwner=owner;
    return {...identity(value.authToken), mode:value.authMethod, hash};
  }
  const {background} = globalThis.__authManagerTasksV1;
  // systemError only records that the latest turn hit an error and lasts until the next turn starts,
  // so for it the turn itself says whether anything is still running.
  async function running(threadId, thread) {
    const status=thread?.status;
    if (background(thread) || ['idle','notLoaded'].includes(status?.type)) return false;
    if (status?.type!=='systemError') return true;
    const page = await rpc('thread/turns/list', {threadId, limit:1, sortDirection:'desc', itemsView:'notLoaded'});
    if (!Array.isArray(page.data)) throw Error('task_probe_failed');
    return page.data[0]?.status==='inProgress';
  }
  // Preflight names up to three blockers. The final check before a switch
  // stops at the first one, with exactly the same rules and transport.
  async function idle(describe=false) {
    const busy=[];
    let cursor = null;
    for (let page=0; page<100; page++) {
      const list = await rpc('thread/loaded/list', {cursor, limit:100});
      if (!Array.isArray(list.data)) throw Error('task_probe_failed');
      for (const threadId of list.data) {
        const {thread} = await rpc('thread/read', {threadId, includeTurns:false});
        if (!await running(threadId, thread)) continue;
        if (!describe) throw Error('tasks_active');
        busy.push({id:String(threadId),name:String(thread?.name || thread?.preview || '').slice(0,40),
          status:String(thread?.status?.type),flags:thread?.status?.activeFlags ?? [],source:thread?.threadSource ?? null});
        if (busy.length===3) return busy;
      }
      if (!list.nextCursor) return busy;
      cursor = list.nextCursor;
    }
    throw Error('task_probe_failed');
  }
  // Whether Codex can read the account of the login it holds: unknown when the read neither succeeds nor is refused.
  async function readable() {
    try {return (await rpc('account/read',{refreshToken:false})).account?.type==='chatgpt'?'ok':'unknown';}
    catch(e) {return e.message==='account_unauthorized'?'unauthorized':'unknown';}
  }
  const automatic=globalThis.__authManagerTasksV1({rpc,status,idle,instance});
  function notification(m) {
    if (m.method==='account/login/completed' && m.params?.loginId==null) completed=m.params.success===true;
    if (m.method==='account/updated') {updated=true;usageObservation=null;observedOwner=null;}
    if(m.method==='account/rateLimits/updated' && observedOwner) {
      const p=m.params;
      const bucket=p?.rateLimitsByLimitId?.codex ?? p?.rateLimits;
      if(bucket && (!bucket.limitId || bucket.limitId==='codex')) {
        const windows=[bucket.primary,bucket.secondary].filter(Boolean);
        if(windows.length && windows.every(w=>Number.isFinite(w.usedPercent) && w.usedPercent>=0 && w.usedPercent<=100 && Number.isFinite(w.resetsAt) && w.resetsAt*1000>Date.now()))
          usageObservation={owner:observedOwner,checked_at:Math.floor(Date.now()/1000),remaining:Math.min(...windows.map(w=>100-w.usedPercent)),expires_at:Math.min(...windows.map(w=>w.resetsAt))};
      }
    }
  }

  // With a host manager, account notifications are delivered to subscribers.
  // A signed-out desktop has no manager yet. Follow replacements after login.
  let hostLease, events, generation=0;
  function stopEvents() {
    ++generation;
    events?.[Symbol.dispose]();
    events=null;
  }
  function managerChanged(state) {
    stopEvents();
    usageObservation=null;
    if (state.status!=='ready') return;
    const current=generation;
    const watch=state.manager.subscribe({
      type:'notification',key:{hostId:'local'},
      methods:['account/login/completed','account/updated','account/rateLimits/updated'],
      listener:m=>{if (generation===current) notification(m);}
    });
    watch.then(lease=>{
      if (generation===current) events=lease;
      else lease[Symbol.dispose]();
    },()=>{if (generation===current) stopEvents();});
  }
  async function listen() {
    if (hostLease) return;
    hostLease=await registry.appServices.appServerManagers.subscribe('local',managerChanged);
  }
  window.addEventListener('message', (event) => {
    const m=event.data;
    if (!m || m.hostId!=='local') return;
    if (m.type==='mcp-response') return response(m);
    if (m.type==='mcp-notification') return notification(m);
  });
  // Codex rebuilds its own page on account/updated. When its online account check fails it reports
  // success:false and sends no account/updated, yet keeps the new tokens: the page would go on showing
  // the old account, so it reloads onto the one the app-server holds. After the bridge has answered.
  async function settle(previousOwner) {
    if (updated) return;
    let changed=true;
    try {changed=(await status()).owner!==previousOwner;} catch {}
    if (changed) setTimeout(() => location.reload(), 200);
  }
  globalThis[key] = {
    revision,
    async call(input) {
      let previousOwner=null, loginSent=false;
      try {
        if (input.operation!=='release') await listen();
        if(input.operation.startsWith('auto_')) {
          return {ok:true,...await automatic(input.operation,input.params)};
        }
        if (input.operation==='probe' || input.operation==='preflight') {
          const current=await status();
          if (input.operation==='preflight') {
            const tasks=await idle(true);
            if (tasks.length) return {ok:false,code:'tasks_active',tasks};
          }
          return {ok:true,instance,boundOwner:binding?.owner??null,...current};
        }
        if (input.operation==='bind') {
          const current=await status();
          if (current.owner!==input.params.owner || current.mode!=='chatgptAuthTokens') throw Error('identity_changed');
          binding={owner:current.owner,workspace:current.workspace};
          const account=await readable();
          const checked=await status();
          if (checked.owner!==input.params.owner || checked.mode!=='chatgptAuthTokens') throw Error('identity_changed');
          return {ok:true,instance,...checked,boundOwner:binding.owner,confirmed:true,account};
        }
        if (input.operation==='apply') {
          const before=await status(), p=input.params;
          previousOwner=before.owner;
          if (before.owner!==null && before.owner!==p.previousOwner && before.owner!==p.owner) throw Error('identity_changed');
          await idle();
          const tokenIdentity=identity(p.auth.accessToken);
          if (tokenIdentity.owner!==p.owner || tokenIdentity.workspace!==p.auth.chatgptAccountId) throw Error('identity_mismatch');
          binding={...tokenIdentity}; completed=null; updated=false;
          loginSent=true;
          const result=await rpc('account/login/start',{type:'chatgptAuthTokens',...p.auth});
          if (result?.type!=='chatgptAuthTokens') throw Error('invalid_login');
          // RPC ack precedes routing validation. Failure is a partially applied operation.
          // Completion waits for Codex to read the account online: 0.9–1.95 s in ten real switches.
          for (let i=0; i<160 && completed===null; i++) await new Promise(r=>setTimeout(r,50));
          const account=await rpc('account/read',{refreshToken:false});
          const current=await status();
          const confirmed=current.owner===p.owner && current.mode==='chatgptAuthTokens' && completed===true && updated && account.account?.type==='chatgpt';
          if (!confirmed) await settle(before.owner);
          return {ok:true, instance, ...current, boundOwner:binding.owner, confirmed};
        }
        if (input.operation==='poll') {
          const current=await status();
          return {ok:true,instance,...current,boundOwner:binding?.owner??null,usageObservation};
        }
        if (input.operation==='release') {
          stopEvents();
          hostLease?.[Symbol.dispose]();
          hostLease=null;
          binding=null;
          return {ok:true};
        }
        throw Error('unknown_operation');
      } catch(e) {
        if (loginSent) await settle(previousOwner);
        const known=['tasks_active','tasks_waiting','tasks_changed','pause_unconfirmed','resume_unconfirmed','batch_unavailable','batch_busy','invalid_batch','task_probe_failed','identity_changed','identity_mismatch','unsupported_auth','account_unauthorized'];
        return {ok:false,code:[...known,'rpc_timeout','rpc_failed','rpc_delivery_failed'].includes(e.message)?e.message:'bridge_failed'};
      }
    }
  };
  return true;
})
