// Explicit, per-device Grok access. The generic lease endpoint and lease-only
// devices have no implicit access to a Grok authorization.
import { supportsPi } from './grok-issuer.ts';
import { Fault, text, type State, type Store } from './core.ts';
type Device = State['devices'][number];
export type Grant = { owner:string; access:string; expires:number; renewal:string };
export interface GrokIssuer {
  verify(grant:Grant):Promise<string>;
  renew(grant:Grant):Promise<Grant>;
}
export type GrokRecord = {
  id:string; owner:string; label:string; creator:string; allowed:string[]; requests:string[];
  used:Record<string,number>; version:number; automatic:boolean;
  status:'directory'|'importing'|'ready'|'rotating'|'verifying'|'uncertain'|'exporting';
  grant?:Grant; operation?:string; last?:{id:string; result:string}; renewed?:number
};
const matches = (s:unknown) => {
  if (typeof s!=='string'||!/^[a-f0-9]{64}$/.test(s)) throw new Fault('invalid_owner',400);
  return s;
};
const deny = ():never => {throw new Fault('grok_forbidden',403)};
const checked = async(g:Grant,owner:string,now:number,issuer:GrokIssuer):Promise<Grant>=>{
  if(g?.owner!==owner||!Number.isSafeInteger(g.expires)||g.expires<=now+60)throw new Fault('grok_identity');
  const credential={owner,access:text(g.access,32768),expires:g.expires,renewal:text(g.renewal,32768)};
  if(await issuer.verify(credential)!==owner)throw new Fault('grok_identity');
  return credential;
};
// Keep the rotated grant inside the encrypted Vault until the profile can
// be checked. A temporary profile outage must not replay the previous grant.
async function finishRotation(a:GrokRecord,s:State,db:Store,issuer:GrokIssuer,now:number) {
  if(a.status!=='verifying'||!a.grant)throw new Fault('invalid_state');
  try {
    a.grant=await checked(a.grant,a.owner,now,issuer);
  } catch(e) {
    if(e instanceof Fault && e.message==='grok_upstream_unavailable')throw e;
    a.status='uncertain';await db.save(s);throw new Fault('grok_reauthorize');
  }
  a.version++; a.status='ready'; a.renewed=now;
  await db.save(s);
}

// Persist intent before the one network operation that may rotate the token.
async function rotate(a:GrokRecord,s:State,db:Store,issuer:GrokIssuer,now:number) {
  if(a.status!=='ready'||!a.grant||!a.automatic)throw new Fault('grok_renewal_paused');
  a.status='rotating';await db.save(s);
  try {
    a.grant=await issuer.renew(a.grant);
  }catch{
    a.status='uncertain';await db.save(s);
    throw new Fault('grok_reauthorize');
  }
  a.status='verifying';await db.save(s);
  await finishRotation(a,s,db,issuer,now);
}
export async function maintainGrok(s:State,db:Store,issuer:GrokIssuer|undefined,now:number) {
  for(const a of s.grok??[]){
    if(a.status==='rotating'){a.status='uncertain';await db.save(s);continue}
    if(issuer&&a.status==='verifying'){
      try{await finishRotation(a,s,db,issuer,now)}catch{/* retry only the read */}
      continue;
    }
    if(issuer&&a.status==='ready'&&a.automatic&&a.grant&&a.grant.expires<=now+600){
      try{await rotate(a,s,db,issuer,now)}catch{/* one account never blocks other providers */}
    }
  }
}
export async function grok(action:string,body:any,s:State,db:Store,d:Device,issuer:GrokIssuer|undefined,now:number){
  if(d.role||d.revoked)deny();
  const rows=s.grok??=[];
  const visible=(a:GrokRecord)=>({
    id:a.id,label:a.label,owner:a.owner,version:a.version,state:a.status,automatic:a.automatic,
    expires:a.grant?.expires,granted:a.allowed.includes(d.id),creator:a.creator===d.id,
    requested:a.requests.includes(d.id),last_used:a.used[d.id],renewed:a.renewed,
    devices:a.creator===d.id?s.devices.filter(v=>!v.revoked&&!v.role).map(v=>({id:v.id,label:v.label,permitted:a.allowed.includes(v.id),pending:a.requests.includes(v.id),last:a.used[v.id]})):undefined,
  });
  if(action==='grok.directory')return {protocol:1,custody:!!issuer,accounts:rows.map(visible)};
  if(action==='grok.publish'){
    const owner=matches(body.owner);
    const existing=rows.find(a=>a.owner===owner);
    if(existing)return visible(existing);
    if(rows.length>=100)throw new Fault('account_limit');
    const a:GrokRecord={id:crypto.randomUUID(),owner,label:text(body.label,80),creator:d.id,allowed:[d.id],requests:[],used:{},version:1,status:'directory',automatic:false};
    rows.push(a);await db.save(s);return visible(a);
  }
  const a=rows.find(x=>x.id===body.id);
  if(!a)throw new Fault('account_missing');
  const creator=a.creator===d.id;
  if(action==='grok.request'){
    if(!a.allowed.includes(d.id)&&!a.requests.includes(d.id)){a.requests.push(d.id);await db.save(s)}
    return visible(a);
  }
  if(action==='grok.grant'||action==='grok.revoke'){
    const device=s.devices.find(z=>!z.role&&!z.revoked&&z.id===body.device);
    if(!creator||!device||device.id===d.id) return deny();
    if(action==='grok.grant'){
      if(!a.requests.includes(device.id))deny();
      if(!a.allowed.includes(device.id))a.allowed.push(device.id);
    }else a.allowed=a.allowed.filter(k=>k!==device.id);
    a.requests=a.requests.filter(k=>k!==device.id);await db.save(s);return visible(a);
  }
  if(!a.allowed.includes(d.id))deny();
  if(action==='grok.status')return {...visible(a),...(creator?{operation:a.operation,last:a.last}:{})};
  if(action==='grok.remove'){
    if(!creator||a.status!=='directory')deny();
    rows.splice(rows.indexOf(a),1);await db.save(s);return {removed:true};
  }
  if(!issuer)throw new Fault('grok_directory_only');
  if(action==='grok.lease'){
    if(!['grokbuild','pi'].includes(body.consumer)||body.owner!==a.owner)return deny();
    if(a.status==='verifying')await finishRotation(a,s,db,issuer,now);
    if(a.status!=='ready'||!a.grant)return deny();
    if(body.rejected_version!=null&&(!Number.isSafeInteger(body.rejected_version)||body.rejected_version<1||body.rejected_version>a.version))throw new Fault('invalid_version');
    if(a.grant.expires<=now+300||body.rejected_version===a.version){
      if(a.renewed!=null&&a.renewed>now-60)throw new Fault('grok_retry_later',429);
      await rotate(a,s,db,issuer,now);
    }
    if(a.grant.expires<=now+60)throw new Fault('grok_expired');
    if(body.consumer==='pi'&&!supportsPi(a.grant.access))return deny();
    a.used[d.id]=now;await db.save(s);
    return {id:a.id,owner:a.owner,version:a.version,access:a.grant.access,expires:a.grant.expires};
  }
  if(!creator)deny();
  if(action==='grok.automatic'){
    if(typeof body.enabled!=='boolean'||a.status!=='ready')throw new Fault('invalid_state');
    a.automatic=body.enabled;await db.save(s);return visible(a);
  }
  const op=text(body.operation,100);
  if(a.last?.id===op&&a.last.result===action)return visible(a);
  if(action==='grok.import'){
    if(a.operation===op&&a.status==='importing')return visible(a);
    if(!['directory','uncertain'].includes(a.status)||a.last?.id===op)throw new Fault('invalid_state');
    a.grant=await checked(body.grant,a.owner,now,issuer);
    a.status='importing';a.operation=op;a.version++;await db.save(s);return visible(a);
  }
  if(action==='grok.export.begin'){
    if(a.status!=='ready'&&!(a.status==='exporting'&&a.operation===op))throw new Fault('invalid_state');
    a.operation=op;a.status='exporting';await db.save(s);
    return {operation:op,grant:a.grant,version:a.version};
  }
  if(a.operation!==op)throw new Fault('operation_mismatch');
  if(a.status==='importing'&&action==='grok.import.commit'){a.status='ready';a.automatic=true}
  else if(a.status==='exporting'&&action==='grok.export.abort')a.status='ready';
  else if((a.status==='importing'&&action==='grok.import.abort')||(a.status==='exporting'&&action==='grok.export.commit')){
    delete a.grant;a.automatic=false;a.status='directory';a.version++;a.allowed=[d.id];a.used={};
  }else throw new Fault('invalid_state');
  delete a.operation;a.last={id:op,result:action};await db.save(s);return visible(a);
}
