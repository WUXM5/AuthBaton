import { Fault, hash, text } from './core.ts';
import type { Grant, GrokIssuer } from './grok.ts';

// The public OAuth client used by both Grok Build and Pi's xAI subscription
// provider. Never accept endpoints, arbitrary clients or secrets from a device.
const client = 'b1a00492-073a-47ea-816f-4c329264a828';
const issuer = 'https://auth.x.ai';
const profile = 'https://cli-chat-proxy.grok.com/v1/user';

function claims(access:string):Record<string, unknown> {
  try {
    const parts=access.split('.');
    if(parts.length!==3)throw Error();
    const payload=Uint8Array.from(atob(parts[1].replaceAll('-','+').replaceAll('_','/')), c=>c.charCodeAt(0));
    const c=JSON.parse(new TextDecoder('utf-8',{fatal:true}).decode(payload));
    if(c.iss!==issuer||c.aud!==client||c.client_id!==client||!Number.isSafeInteger(c.exp)||
       typeof c.scope!=='string'||!c.scope.split(' ').includes('grok-cli:access'))throw Error();
    return c;
  } catch { throw new Fault('grok_identity',400); }
}

// This is only a scope check for a grant already verified by xAI.
export function supportsPi(access:string):boolean {
  return (claims(access).scope as string).split(' ').includes('api:access');
}

async function upstream(url:string,init:RequestInit):Promise<any> {
  let r:Response;
  try {
    r=await fetch(url,{...init,redirect:'manual',signal:AbortSignal.timeout(12000)});
  } catch { throw new Fault('grok_upstream_unavailable',503); }
  if(!r.ok) {
    if(r.status===429||r.status>=500)throw new Fault('grok_upstream_unavailable',503);
    throw new Fault('grok_reauthorize',409);
  }
  try {return await r.json()} catch {throw new Fault('grok_upstream_unavailable',503)}
}

export class XaiIssuer implements GrokIssuer {
  async verify(g:Grant):Promise<string> {
    // Decoding a token cannot authenticate it. Require the upstream profile
    // fetched with that exact bearer before saving or releasing any lease.
    const c=claims(g.access);
    if(Math.abs((c.exp as number)-g.expires)>5)throw new Fault('grok_invalid_expiry',400);
    const p=await upstream(profile,{headers:{Authorization:'Bearer '+g.access,'X-XAI-Token-Auth':'xai-grok-cli'}});
    const opt=(v:unknown)=>v==null||v===''?null:text(v,160);
    // Field order and explicit nulls match Identity::owner in the desktop service.
    const identity={user:text(p.userId,160),team:opt(p.teamId),principal:opt(p.principalId),
      kind:opt(p.principalType),org:opt(p.organizationId)};
    if(c.sub!==identity.user||(identity.kind==='Team'&&!identity.team)||
       (c.team_id??null)!==identity.team||(c.principal_id??null)!==identity.principal||
       (c.principal_type??null)!==identity.kind)throw new Fault('grok_identity',400);
    return hash(JSON.stringify(identity));
  }

  async renew(g:Grant):Promise<Grant> {
    const data=await upstream(issuer+'/oauth2/token',{
      method:'POST',headers:{'Content-Type':'application/x-www-form-urlencoded',Accept:'application/json'},
      body:new URLSearchParams({client_id:client,grant_type:'refresh_token',refresh_token:g.renewal})
    });
    const access=text(data.access_token,32768);
    const renewal=data.refresh_token===undefined?g.renewal:text(data.refresh_token,32768);
    return {owner:g.owner,access,renewal,expires:claims(access).exp as number};
  }
}
