import { test, type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { Authority, hash, xai, type Bundle, type State } from '../src/core.ts';
import { OfficialIssuer } from '../src/issuer.ts';

// Grok accounts run through the same states as Codex and Claude. All values are synthetic; fetch is replaced.
const profile = { userId: 'synthetic-user', teamId: 'synthetic-team', principalId: 'synthetic-team', principalType: 'Team', organizationId: '' };
const owner = await hash(JSON.stringify({ user: 'synthetic-user', team: 'synthetic-team', principal: 'synthetic-team', kind: 'Team', org: null }));
const token = (exp: number) => `synthetic.${Buffer.from(JSON.stringify({ iss: xai.issuer, aud: xai.client, client_id: xai.client, sub: 'synthetic-user', scope: 'grok-cli:access api:access', exp })).toString('base64url')}.synthetic`;
const grant = (exp: number, renewal = 'private-1'): Bundle => ({ provider: 'xai', credential: { access: token(exp), renewal }, identity: { owner, email: 'synthetic@example.invalid', team: 'Synthetic Team' } });

function setup(t: TestContext, grok?: State['grok']) {
  let now = 1000;
  let state: State = { schema: 1, accounts: [], pairs: [], ...(grok ? { grok } : {}), devices: ['alpha', 'beta', 'borrower'].map(id => ({ id, label: id, secret_hash: id, revoked: false, last_seen: 0, ...(id === 'borrower' ? { role: 'lease' as const } : {}) })) };
  const authority = () => new Authority({ load: async () => structuredClone(state), save: async s => { state = structuredClone(s); } }, new OfficialIssuer(), () => now);
  let auth = authority();
  const sent: string[] = [];
  const upstream = { profile: (): Response => Response.json(profile), token: (): Response => Response.json({ access_token: token(now + 21600), refresh_token: 'private-2' }) };
  t.mock.method(globalThis, 'fetch', async (url: any, init: any) => {
    assert.equal(init.redirect, 'manual');
    if (url === 'https://cli-chat-proxy.grok.com/v1/user') { assert.equal(init.headers['X-XAI-Token-Auth'], 'xai-grok-cli'); return upstream.profile(); }
    assert.equal(url, 'https://auth.x.ai/oauth2/token');
    const body = Object.fromEntries(init.body as URLSearchParams);
    assert.deepEqual({ client_id: body.client_id, grant_type: body.grant_type }, { client_id: xai.client, grant_type: 'refresh_token' });
    sent.push(body.refresh_token); return upstream.token();
  });
  const run = (action: string, body: any = {}, device: string | null = 'alpha') => auth.run(action, body, device, device === null);
  return { run, sent, upstream, state: () => state, at: (t: number) => { now = t; }, restart: () => { auth = authority(); },
    maintain: () => run('maintenance', {}, null),
    async add() { const a = await run('import', { operation: 'op', label: 'Synthetic', bundle: grant(5000) }); await run('import.commit', { id: a.id, operation: 'op' }); return a.id as string; } };
}

test('every paired Mac leases a Grok account, a device that only borrows neither sees nor gets it', async t => {
  const s = setup(t); const id = await s.add();
  const row = (await s.run('accounts', {}, 'beta')).accounts[0];
  assert.deepEqual([row.provider, row.state, row.owner, row.plan, row.automatic], ['xai', 'ready', owner, 'Synthetic Team', true]);
  const lease = await s.run('lease', { id }, 'beta');
  assert.deepEqual(lease, { id, provider: 'xai', label: 'Synthetic', owner, version: 1, expires_at: 5000, access_token: token(5000) });
  assert.deepEqual((await s.run('accounts', {}, 'borrower')).accounts, []);
  await assert.rejects(s.run('lease', { id }, 'borrower'), /role_forbidden/);
  assert.doesNotMatch(JSON.stringify([await s.run('accounts'), lease]), /private-/);
});

test('a sign-in whose profile is another account, or that is not Grok Build\'s, is not taken', async t => {
  const s = setup(t);
  s.upstream.profile = () => Response.json({ ...profile, teamId: 'another' });
  await assert.rejects(s.run('import', { operation: 'op', label: 'x', bundle: grant(5000) }), /identity_mismatch/);
  const other = grant(5000); other.credential.access = 'synthetic.' + Buffer.from(JSON.stringify({ iss: xai.issuer, aud: 'other', client_id: 'other', scope: 'grok-cli:access', exp: 5000 })).toString('base64url') + '.synthetic';
  await assert.rejects(s.run('import', { operation: 'op', label: 'x', bundle: other }), /subscription_required/);
  assert.equal(s.state().accounts.length, 0);
});

for (const [name, failure, code] of [
  ['a lost connection', () => { throw new TypeError('synthetic network failure'); }, 'issuer_outcome_unknown'],
  ['a server error', () => new Response(null, { status: 502 }), 'issuer_unavailable'],
] as [string, () => Response, string][]) test(`${name} while renewing is tried again and recovers without a new sign-in`, async t => {
  const s = setup(t); const id = await s.add(); const renewed = s.upstream.token;
  s.at(4200); s.upstream.token = failure; await s.maintain();
  const failed = (await s.run('accounts')).accounts[0];
  assert.deepEqual([failed.state, failed.error, failed.last_failure], ['uncertain', 'refresh_outcome_unknown', { code, at: 4200 }]);
  s.at(4440); s.upstream.token = renewed; await s.maintain();
  const lease = await s.run('lease', { id }, 'beta');
  assert.deepEqual([lease.version, lease.access_token], [2, token(4440 + 21600)]);
  assert.deepEqual(s.sent, ['private-1', 'private-1']);
  assert.equal(s.state().accounts[0].bundle.credential.renewal, 'private-2');
});

test('rate limited: the account stays ready and is renewed a minute later at the earliest', async t => {
  const s = setup(t); await s.add(); const renewed = s.upstream.token;
  s.at(4200); s.upstream.token = () => new Response(null, { status: 429 }); await s.maintain();
  assert.equal(s.state().accounts[0].state, 'ready');
  s.at(4230); await s.maintain(); assert.equal(s.sent.length, 1);
  s.at(4440); s.upstream.token = renewed; await s.maintain();
  assert.equal(s.state().accounts[0].version, 2);
});

test('a refused renewal asks for a new sign-in and is not sent again', async t => {
  const s = setup(t); const id = await s.add();
  s.at(4200); s.upstream.token = () => Response.json({ error: 'invalid_grant' }, { status: 400 }); await s.maintain();
  for (const at of [4440, 4680]) { s.at(at); await s.maintain(); }
  assert.equal(s.sent.length, 1);
  assert.deepEqual([s.state().accounts[0].state, s.state().accounts[0].error], ['reauthorization_required', 'refresh_rejected']);
  await assert.rejects(s.run('lease', { id }), /refresh_rejected/);
  s.upstream.token = () => assert.fail('the new sign-in needs no renewal');
  const again = await s.run('import', { operation: 'again', label: 'x', bundle: grant(9000, 'private-3'), replace_id: id });
  await s.run('import.commit', { id, operation: 'again' });
  assert.equal(again.id, id);
  assert.equal((await s.run('lease', { id }, 'beta')).access_token, token(9000));
});

test('a rotated login is kept through a profile outage and a restart, and rotated once', async t => {
  const s = setup(t); const id = await s.add(); const known = s.upstream.profile;
  s.at(4200); s.upstream.profile = () => new Response(null, { status: 503 }); await s.maintain();
  assert.deepEqual([s.state().accounts[0].state, s.state().accounts[0].bundle.credential.renewal], ['verification_pending', 'private-2']);
  s.restart(); s.at(4440); s.upstream.profile = known; await s.maintain();
  assert.equal((await s.run('lease', { id })).version, 2);
  assert.equal(s.sent.length, 1);
});

test('20 refusals of one version renew once; xAI keeping the refresh token keeps it here', async t => {
  const s = setup(t); const id = await s.add();
  s.upstream.token = () => Response.json({ access_token: token(30000) });
  const leases = await Promise.all(Array.from({ length: 20 }, (_, i) => s.run('lease', { id, rejected_version: 1 }, i % 2 ? 'alpha' : 'beta')));
  assert.equal(s.sent.length, 1);
  assert.ok(leases.every(l => l.version === 2 && l.access_token === token(30000)));
  assert.equal(s.state().accounts[0].bundle.credential.renewal, 'private-1');
});

test('taking an account back hands over the whole sign-in and the cloud drops its own', async t => {
  const s = setup(t); const id = await s.add(); const op = { id, operation: 'back' };
  const taken = await s.run('export.begin', op);
  assert.deepEqual(taken.bundle.credential, grant(5000).credential);
  await assert.rejects(s.run('lease', { id }, 'beta'), /account_exporting/);
  s.at(4200); await s.maintain(); assert.equal(s.sent.length, 0);
  await s.run('export.commit', op); await s.run('export.commit', op);
  assert.deepEqual(s.state().accounts, []);
});

test('accounts of the former Grok list move over once: a stuck one recovers, a bare name goes', async t => {
  const former = (id: string, status: string, more: object = {}) => ({ id, owner, label: 'S*** · Synthetic Team', creator: 'alpha', allowed: ['alpha'], requests: [], used: { alpha: 900 }, version: 43, automatic: true, status, grant: { owner, access: token(900), expires: 900, renewal: 'private-1' }, ...more });
  const s = setup(t, [former('stuck', 'uncertain'), former('held', 'ready', { grant: { owner, access: token(9000), expires: 9000, renewal: 'private-held' } }), former('name', 'directory', { grant: undefined })]);
  assert.deepEqual((await s.run('accounts')).accounts.map((a: any) => [a.id, a.state, a.version, a.owner]), [['stuck', 'uncertain', 43, owner], ['held', 'ready', 43, owner]]);
  assert.equal(s.state().grok, undefined);
  await s.maintain();
  assert.deepEqual(s.sent, ['private-1']);
  const lease = await s.run('lease', { id: 'stuck' }, 'beta');
  assert.deepEqual([lease.version, lease.access_token], [44, token(1000 + 21600)]);
  assert.equal((await s.run('lease', { id: 'held' }, 'beta')).access_token, token(9000));
});
