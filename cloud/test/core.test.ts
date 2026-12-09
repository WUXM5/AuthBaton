import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Authority, Fault, hash, identity, type Bundle, type Issuer, type State, type Store } from '../src/core.ts';
import { OfficialIssuer } from '../src/issuer.ts';
import { owner } from '../src/access.ts';

// All values are synthetic. No real transport, file, environment or credential store.
class Memory implements Store {
  value: State | null = null;
  saves = 0;
  fault: ((value: State) => 'before' | 'after' | undefined) | undefined;
  async load(): Promise<State | null> { return structuredClone(this.value); }
  async save(value: State): Promise<void> {
    this.saves++;
    const failure = this.fault?.(value);
    if (failure === 'before') throw new Fault('synthetic_store_failure', 503);
    this.value = structuredClone(value);
    if (failure === 'after') throw new Fault('synthetic_store_ack_failure', 503);
  }
}
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>(r => { resolve = r; });
  return { promise, resolve };
}
function bundle(provider: 'claude' | 'codex' = 'claude', generation = 1, user = 'synthetic-user'): Bundle {
  const expiry = Math.floor(Date.now() / 1000) + 3600;
  if (provider === 'claude') return {
    provider,
    credential: { accessToken: `SYNTHETIC-access-${generation}`, refreshToken: `SYNTHETIC-refresh-${generation}`, expiresAt: expiry * 1000,
      refreshTokenExpiresAt: (expiry + 86400) * 1000, scopes: ['user:inference', 'user:profile'], subscriptionType: 'pro' },
    identity: { accountUuid: user, organizationUuid: 'synthetic-org', emailAddress: 'synthetic@example.invalid' },
  };
  const claims = { email: 'synthetic@example.invalid', exp: expiry, sub: user,
    'https://api.openai.com/auth': { chatgpt_user_id: user, chatgpt_account_id: 'synthetic-workspace', chatgpt_plan_type: 'pro' } };
  const jwt = `${Buffer.from('{"alg":"none"}').toString('base64url')}.${Buffer.from(JSON.stringify(claims)).toString('base64url')}.SYNTHETIC-${generation}`;
  return { provider, credential: { auth_mode: 'chatgpt', tokens: { access_token: jwt, id_token: jwt, refresh_token: `SYNTHETIC-refresh-${generation}`, account_id: 'synthetic-workspace' } }, identity: {} };
}
class SyntheticIssuer implements Issuer {
  refreshes = 0;
  verifies = 0;
  refreshInputs: Bundle[] = [];
  beforeVerify: (() => Promise<void>) | undefined;
  beforeRefresh: (() => Promise<void>) | undefined;
  refreshedUser: string | null = null;
  async verify(_bundle: Bundle): Promise<void> { this.verifies++; await this.beforeVerify?.(); }
  async refresh(value: Bundle): Promise<Bundle> {
    this.refreshes++; this.refreshInputs.push(structuredClone(value)); await this.beforeRefresh?.();
    return bundle(value.provider, this.refreshes + 1, this.refreshedUser ?? (value.provider === 'claude' ? value.identity.accountUuid : 'synthetic-user'));
  }
}
async function pair(authority: Authority, suffix = 'a') {
  const proof = suffix.repeat(64);
  const pending = await authority.run('pair.begin', { proof, label: `synthetic-${suffix}` }, null);
  const proofHash = await hash(proof);
  await authority.run('admin.approve', { id: pending.id, code: pending.code }, null, true);
  const response = await authority.run('pair.poll', { id: pending.id }, proofHash);
  return { id: response.device_id as string, bearer: await hash(response.device_token), pending, proofHash };
}
async function setup(provider: 'claude' | 'codex' = 'claude', issuer: Issuer = new SyntheticIssuer()) {
  const store = new Memory(); let time = Math.floor(Date.now() / 1000);
  const clock = () => time;
  const authority = new Authority(store, issuer, clock);
  const device = await pair(authority);
  const imported = await authority.run('import', { operation: 'synthetic-import', label: 'Synthetic account', bundle: bundle(provider) }, device.bearer);
  const id = imported.id as string;
  const commit = () => authority.run('import.commit', { id, operation: 'synthetic-import' }, device.bearer);
  return { authority, store, issuer, device, id, commit, clock, advance: (seconds: number) => { time += seconds; } };
}
const code = (expected: string) => (error: unknown): boolean => error instanceof Fault && error.message === expected;

test('pairing requires both owner approval and the original private proof', async () => {
  const authority = new Authority(new Memory(), new SyntheticIssuer());
  const proof = 'a'.repeat(64); const p = await authority.run('pair.begin', { proof, label: 'Synthetic' }, null);
  assert.deepEqual(await authority.run('pair.poll', { id: p.id }, await hash(proof)), { state: 'pending' });
  await assert.rejects(authority.run('admin.approve', { id: p.id, code: p.code, admin: true }, null), code('device_unauthorized'));
  await assert.rejects(authority.run('admin.approve', { id: p.id, code: 'WRONG' }, null, true), code('pair_expired'));
  await authority.run('admin.approve', { id: p.id, code: p.code }, null, true);
  await assert.rejects(authority.run('pair.poll', { id: p.id }, await hash(p.code)), code('pair_expired'));
  await assert.rejects(authority.run('pair.poll', { id: p.id }, await hash('b'.repeat(64))), code('pair_expired'));
  assert.equal((await authority.run('pair.poll', { id: p.id }, await hash(proof))).state, 'paired');
});

test('anonymous pairing is limited per network, refusals write nothing, and the owner sees where each request came from', async () => {
  const store = new Memory(); const authority = new Authority(store, new SyntheticIssuer());
  const begin = (n: number, source: string) => authority.run('pair.begin', { proof: n.toString(16).padStart(64, '0'), label: 'MacBook Pro' }, null, false, source);
  for (let n = 0; n < 3; n++) await begin(n, '203.0.113.7');
  // One host rotating addresses inside its IPv6 /48 is still one network.
  for (let n = 3; n < 6; n++) await begin(n, `2001:db8:5:${n}::1`);
  const saves = store.saves;
  await assert.rejects(begin(6, '203.0.113.7'), code('pair_limit'));
  await assert.rejects(begin(7, '2001:db8:5::'), code('pair_limit'));
  assert.equal(store.saves, saves);
  const own = await begin(8, '198.51.100.1');
  const pairs = (await authority.run('admin.pairs', {}, null, true, '198.51.100.1')).pairs;
  assert.deepEqual(pairs.map((p: any) => p.source), [...Array(3).fill('203.0.113.7'), ...Array(3).fill('2001:db8:5::/48'), '198.51.100.1']);
  assert.deepEqual(pairs.filter((p: any) => p.same_network).map((p: any) => p.id), [own.id]);
  // An approved pair no longer holds its network's place.
  await authority.run('admin.approve', { id: pairs[0].id, code: pairs[0].code }, null, true);
  await begin(9, '203.0.113.7');
  // Many networks together are still bounded, which bounds the anonymous writes too.
  for (let n = 10; store.value!.pairs.length < 100; n++) await begin(n, `192.0.2.${n}`);
  await assert.rejects(begin(200, '198.51.100.2'), code('pair_limit'));
});

test('expired pairing cannot release an approved device credential', async () => {
  let time = Math.floor(Date.now() / 1000); const authority = new Authority(new Memory(), new SyntheticIssuer(), () => time);
  const d = await pair(authority); time += 601;
  await assert.rejects(authority.run('pair.poll', { id: d.pending.id }, d.proofHash), code('pair_expired'));
});

test('revocation rejects the device and removes its pending credential retrieval', async () => {
  const f = await setup(); await f.commit();
  await f.authority.run('admin.revoke', { id: f.device.id }, null, true);
  await assert.rejects(f.authority.run('accounts', {}, f.device.bearer), code('device_unauthorized'));
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('device_unauthorized'));
  await assert.rejects(f.authority.run('pair.poll', { id: f.device.pending.id }, f.device.proofHash), code('pair_expired'));
});

test('only importing device can commit handoff; import alone cannot refresh or lease', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); const other = await pair(f.authority, 'b');
  await assert.rejects(f.authority.run('import.commit', { id: f.id, operation: 'synthetic-import' }, other.bearer), code('source_device_required'));
  await assert.rejects(f.authority.run('import.commit', { id: f.id, operation: 'wrong' }, f.device.bearer), code('source_device_required'));
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('handoff_required'));
  await f.authority.run('maintenance', {}, null, true);
  assert.equal(issuer.refreshes, 0);
  assert.equal((await f.commit()).state, 'ready');
});

test('import abort is source-bound and idempotent, and cannot abort an already committed handoff', async () => {
  const f = await setup(); const other = await pair(f.authority, 'b');
  await f.authority.run('import.abort', { operation: 'synthetic-import' }, other.bearer);
  assert.equal(f.store.value!.accounts.length, 1);
  await f.authority.run('import.abort', { operation: 'synthetic-import' }, f.device.bearer);
  assert.equal(f.store.value!.accounts.length, 0);
  assert.deepEqual(await f.authority.run('import.abort', { operation: 'synthetic-import' }, f.device.bearer), { aborted: true });
  const g = await setup(); await g.commit();
  await assert.rejects(g.authority.run('import.abort', { operation: 'synthetic-import' }, g.device.bearer), code('handoff_already_committed'));
  assert.equal(g.store.value!.accounts.length, 1);
});

test('idempotent import preserves source identity and rejects a changed payload or duplicate identity', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer);
  const original = structuredClone(f.store.value!.accounts[0].bundle);
  const repeat = await f.authority.run('import', { operation: 'synthetic-import', label: 'other', bundle: original }, f.device.bearer);
  assert.equal(repeat.id, f.id); assert.equal(issuer.verifies, 1);
  await assert.rejects(f.authority.run('import', { operation: 'synthetic-import', label: 'other', bundle: bundle('claude', 2) }, f.device.bearer), code('import_changed'));
  await assert.rejects(f.authority.run('import', { operation: 'new-operation', label: 'other', bundle: original }, f.device.bearer), code('account_already_registered'));
});

for (const provider of ['claude', 'codex'] as const) {
  test(`${provider}: replacement preserves account ID, commits a new version, and never refreshes the superseded grant`, async () => {
    const issuer = new SyntheticIssuer(); const f = await setup(provider, issuer); await f.commit();
    const original = structuredClone(f.store.value!.accounts[0]);
    const fresh = bundle(provider, 100);
    const request = { operation: 'synthetic-replacement', replace_id: f.id, label: 'Ignored replacement label', bundle: fresh };
    const imported = await f.authority.run('import', request, f.device.bearer);
    assert.equal(imported.id, f.id); assert.equal(imported.label, original.label); assert.equal(imported.version, original.version + 1);
    assert.equal(imported.state, 'awaiting_handoff'); assert.equal(imported.automatic, false);
    assert.deepEqual(f.store.value!.accounts[0].replacement, original);
    assert.equal((await f.authority.run('import', request, f.device.bearer)).version, 2);
    assert.equal(f.store.value!.accounts.length, 1); assert.equal(issuer.refreshes, 0); assert.equal(issuer.verifies, 2);
    await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('handoff_required'));
    await assert.rejects(f.authority.run('import', { ...request, operation: 'overlapping-replacement' }, f.device.bearer), code('handoff_in_progress'));
    await f.authority.run('maintenance', {}, null, true); assert.equal(issuer.refreshes, 0);
    await f.authority.run('import.commit', { id: f.id, operation: request.operation }, f.device.bearer);
    assert.equal('replacement' in f.store.value!.accounts[0], false);
    assert.deepEqual(f.store.value!.accounts[0].bundle, fresh);
    await f.authority.run('lease', { id: f.id, rejected_version: 2 }, f.device.bearer);
    assert.equal(issuer.refreshes, 1); assert.deepEqual(issuer.refreshInputs, [fresh]);
  });
}

test('replacement abort restores the exact original record, including maintenance preference and credential generation', async () => {
  const f = await setup(); await f.commit();
  await f.authority.run('update', { id: f.id, automatic: false, label: 'Keep original' }, f.device.bearer);
  const original = structuredClone(f.store.value!.accounts[0]);
  await f.authority.run('import', { operation: 'replacement-to-abort', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
  await f.authority.run('import.abort', { operation: 'replacement-to-abort' }, f.device.bearer);
  assert.deepEqual(f.store.value!.accounts, [original]);
  await f.authority.run('import.abort', { operation: 'replacement-to-abort' }, f.device.bearer);
  assert.deepEqual(f.store.value!.accounts, [original]);
  assert.deepEqual(await f.authority.run('import.status', { operation: 'replacement-to-abort' }, f.device.bearer), { account: null });
});

test('replacement rejects another identity or provider before verifying and keeps the original untouched', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const original = structuredClone(f.store.value!.accounts);
  for (const fresh of [bundle('claude', 100, 'other-owner'), bundle('codex', 100)]) {
    await assert.rejects(f.authority.run('import', { operation: 'invalid-replacement', replace_id: f.id, label: 'New', bundle: fresh }, f.device.bearer), code('identity_mismatch'));
    assert.deepEqual(f.store.value!.accounts, original);
  }
  await assert.rejects(f.authority.run('import', { operation: 'missing-target', replace_id: 'missing', label: 'New', bundle: bundle() }, f.device.bearer), code('identity_mismatch'));
  assert.equal(issuer.verifies, 1); assert.equal(issuer.refreshes, 0);
});

test('replacement handoff belongs to its new importing device; the former source cannot commit or abort it', async () => {
  const f = await setup(); await f.commit(); const nextSource = await pair(f.authority, 'b');
  await f.authority.run('import', { operation: 'other-device-replacement', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, nextSource.bearer);
  await assert.rejects(f.authority.run('import.commit', { id: f.id, operation: 'other-device-replacement' }, f.device.bearer), code('source_device_required'));
  await f.authority.run('import.abort', { operation: 'other-device-replacement' }, f.device.bearer);
  assert.equal(f.store.value!.accounts[0].state, 'awaiting_handoff');
  await f.authority.run('import.commit', { id: f.id, operation: 'other-device-replacement' }, nextSource.bearer);
  assert.equal(f.store.value!.accounts[0].source, nextSource.id); assert.equal(f.store.value!.accounts[0].state, 'ready');
});

for (const failure of ['before', 'after'] as const) {
  test(`replacement import persistence failure ${failure} commit can be reconciled without duplicating an account`, async () => {
    const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
    const original = structuredClone(f.store.value!.accounts[0]);
    const request = { operation: 'recover-import', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) };
    f.store.fault = value => value.accounts[0].operation === request.operation ? failure : undefined;
    await assert.rejects(f.authority.run('import', request, f.device.bearer));
    if (failure === 'before') assert.deepEqual(f.store.value!.accounts[0], original);
    else assert.equal(f.store.value!.accounts[0].state, 'awaiting_handoff');
    f.store.fault = undefined;
    const restarted = new Authority(f.store, issuer, f.clock);
    const status = await restarted.run('import.status', { operation: request.operation }, f.device.bearer);
    assert.equal(status.account?.id ?? null, failure === 'after' ? f.id : null);
    assert.equal((await restarted.run('import', request, f.device.bearer)).version, 2);
    assert.equal(f.store.value!.accounts.length, 1);
    await restarted.run('import.abort', { operation: request.operation }, f.device.bearer);
    assert.deepEqual(f.store.value!.accounts[0], original); assert.equal(issuer.refreshes, 0);
  });
  test(`replacement handoff commit acknowledgement ${failure} persistence reconciles the correct generation`, async () => {
    const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
    const operation = 'commit-replacement';
    await f.authority.run('import', { operation, replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
    f.store.fault = value => value.accounts[0].operation === operation && value.accounts[0].state === 'ready' ? failure : undefined;
    await assert.rejects(f.authority.run('import.commit', { id: f.id, operation }, f.device.bearer));
    f.store.fault = undefined;
    const restarted = new Authority(f.store, issuer, f.clock);
    const status = await restarted.run('import.status', { operation }, f.device.bearer);
    assert.equal(status.account.state, failure === 'before' ? 'awaiting_handoff' : 'ready');
    assert.equal('replacement' in f.store.value!.accounts[0], failure === 'before');
    if (failure === 'after') await assert.rejects(restarted.run('import.abort', { operation }, f.device.bearer), code('handoff_already_committed'));
    assert.equal((await restarted.run('import.commit', { id: f.id, operation }, f.device.bearer)).version, 2);
    assert.equal('replacement' in f.store.value!.accounts[0], false);
    assert.equal(f.store.value!.accounts[0].bundle.credential.refreshToken, 'SYNTHETIC-refresh-100');
    assert.equal(issuer.refreshes, 0);
  });
}

test('same-identity reauthorization recovers an uncertain account without touching its old grant again', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeRefresh = async () => { throw new Fault('issuer_outcome_unknown', 503); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('refresh_outcome_unknown'));
  assert.equal(f.store.value!.accounts[0].state, 'uncertain');
  await f.authority.run('import', { operation: 'reauthorized', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
  await f.authority.run('import.commit', { id: f.id, operation: 'reauthorized' }, f.device.bearer);
  const result = await f.authority.run('lease', { id: f.id }, f.device.bearer);
  assert.equal(result.version, 2); assert.equal(result.access_token, 'SYNTHETIC-access-100');
  assert.equal(issuer.refreshes, 1); assert.equal('replacement' in f.store.value!.accounts[0], false);
});

test('reauthorization at the account limit does not require an additional account slot', async () => {
  const f = await setup(); await f.commit(); const original = f.store.value!.accounts[0];
  for (let n = 0; n < 99; n++) {
    const value = bundle('claude', 1, `other-synthetic-${n}`);
    f.store.value!.accounts.push({ ...structuredClone(original), id: `other-id-${n}`, operation: `other-operation-${n}`, bundle: value, identity: identity(value) });
  }
  const replaced = await f.authority.run('import', { operation: 'full-directory-replacement', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
  assert.equal(replaced.id, f.id); assert.equal(f.store.value!.accounts.length, 100);
});

test('usage is read on the device: the Worker answers usage_unavailable without calling the issuer or touching the account', async () => {
  for (const provider of ['codex', 'claude'] as const) {
    const issuer = new SyntheticIssuer(); const f = await setup(provider, issuer); await f.commit();
    const before = structuredClone(f.store.value!.accounts); const saves = f.store.saves; const verifies = issuer.verifies;
    await assert.rejects(f.authority.run('usage', { id: f.id, rejected_version: 1 }, f.device.bearer), code('usage_unavailable'));
    assert.equal(issuer.refreshes, 0); assert.equal(issuer.verifies, verifies);
    assert.deepEqual(f.store.value!.accounts, before);
    assert.equal(f.store.saves, saves);
  }
});

test('20 concurrent rejections of one version exchange once and never deliver refresh tokens', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const results = await Promise.all(Array.from({ length: 20 }, () => f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer)));
  assert.equal(issuer.refreshes, 1); assert.deepEqual([...new Set(results.map(r => r.version))], [2]);
  assert.equal(results.some(r => JSON.stringify(r).includes('SYNTHETIC-refresh')), false);
  assert.equal(results.some(r => 'refreshToken' in r.projection.credential), false);
});

test('a revocation queued first cannot be bypassed by a later lease', async () => {
  const f = await setup(); await f.commit();
  const revoke = f.authority.run('admin.revoke', { id: f.device.id }, null, true);
  const lease = f.authority.run('lease', { id: f.id }, f.device.bearer);
  await revoke; await assert.rejects(lease, code('device_unauthorized'));
});

test('awaited issuer work serializes revocation; after acknowledgement no later delivery is permitted', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const entered = deferred(), release = deferred();
  issuer.beforeRefresh = async () => { entered.resolve(); await release.promise; };
  const events: string[] = [];
  const inFlight = f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer).then(result => { events.push('lease'); return result; });
  await entered.promise;
  const revoke = f.authority.run('admin.revoke', { id: f.device.id }, null, true).then(result => { events.push('revoke'); return result; });
  release.resolve(); await inFlight; await revoke;
  assert.deepEqual(events, ['lease', 'revoke']);
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('device_unauthorized'));
  // Revocation is not retroactive: the already-authorized preceding request finished.
});

test('failure before saving refresh intent never reaches the issuer', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  f.store.fault = value => value.accounts[0].state === 'refreshing' ? 'before' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('synthetic_store_failure'));
  assert.equal(issuer.refreshes, 0); assert.equal(f.store.value!.accounts[0].state, 'ready');
});

test('an ambiguous intent-save acknowledgement is reconciled by granting the unchanged credential', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  f.store.fault = value => value.accounts[0].state === 'refreshing' ? 'after' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer));
  f.store.fault = undefined;
  assert.equal(issuer.refreshes, 0);
  const restarted = new Authority(f.store, issuer, f.clock);
  assert.equal((await restarted.run('lease', { id: f.id }, f.device.bearer)).version, 2);
  assert.equal(issuer.refreshes, 1);
  assert.equal(issuer.refreshInputs[0].credential.refreshToken, 'SYNTHETIC-refresh-1');
});
test('a rotation lost before it was saved is reconciled by re-granting the credential that was sent', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  f.store.fault = value => value.accounts[0].state === 'verification_pending' ? 'before' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('synthetic_store_failure'));
  assert.equal(f.store.value!.accounts[0].state, 'refreshing');
  assert.equal(f.store.value!.accounts[0].version, 1);
  assert.equal(issuer.verifies, 1, 'Only initial import verified; the unsaved rotation must not reach verify');
  f.store.fault = undefined;
  const result = await new Authority(f.store, issuer, f.clock).run('lease', { id: f.id }, f.device.bearer);
  assert.equal(result.version, 2); assert.equal(f.store.value!.accounts[0].state, 'ready');
  assert.equal(issuer.refreshes, 2);
  assert.deepEqual(issuer.refreshInputs.map(b => b.credential.refreshToken), ['SYNTHETIC-refresh-1', 'SYNTHETIC-refresh-1']);
});
test('verification_pending persisted with a lost acknowledgement resumes verification of the new version', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  f.store.fault = value => value.accounts[0].state === 'verification_pending' ? 'after' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer));
  assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
  assert.equal(f.store.value!.accounts[0].bundle.credential.refreshToken, 'SYNTHETIC-refresh-2');
  assert.equal(issuer.verifies, 1);
  f.store.fault = undefined;
  const result = await new Authority(f.store, issuer, f.clock).run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
  assert.equal(result.version, 2); assert.equal(issuer.refreshes, 1);
  assert.equal(issuer.verifies, 2); assert.equal(f.store.value!.accounts[0].state, 'ready');
});

test('new grant is durable before verify awaits; a failed verify survives restart and only re-verifies', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const entered = deferred(), release = deferred();
  issuer.beforeVerify = async () => { entered.resolve(); await release.promise; throw new Fault('issuer_network_error', 503); };
  const operation = f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
  await entered.promise;
  assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
  assert.equal(f.store.value!.accounts[0].version, 2);
  assert.equal(f.store.value!.accounts[0].bundle.credential.refreshToken, 'SYNTHETIC-refresh-2');
  release.resolve(); await assert.rejects(operation, code('verification_pending'));
  issuer.beforeVerify = undefined; f.advance(61);
  const result = await new Authority(f.store, issuer, f.clock).run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
  assert.equal(result.version, 2); assert.equal(issuer.refreshes, 1); assert.equal(issuer.verifies, 3);
});

test('a failed verification keeps the rotated grant pending and verifies it again only after backoff', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeVerify = async () => { throw new Fault('issuer_network_error', 503); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('verification_pending'));
  issuer.beforeVerify = undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('verification_pending'));
  await f.authority.run('maintenance', {}, null, true);
  assert.equal(issuer.verifies, 2); assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
  f.advance(61);
  assert.equal((await f.authority.run('lease', { id: f.id }, f.device.bearer)).version, 2);
  assert.equal(issuer.verifies, 3); assert.equal(issuer.refreshes, 1);
});

for (const refusal of ['issuer_unauthorized', 'identity_mismatch']) {
  test(`verification refused with ${refusal} after a rotation requires reauthorization instead of staying pending`, async () => {
    const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
    issuer.beforeVerify = async () => { throw new Fault(refusal, refusal === 'identity_mismatch' ? 409 : 503); };
    await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code(refusal));
    const account = f.store.value!.accounts[0];
    assert.equal(account.state, 'reauthorization_required'); assert.equal(account.version, 2);
    assert.equal(account.bundle.credential.refreshToken, 'SYNTHETIC-refresh-2', 'The rotated grant is kept; the old one is never restored');
    for (let n = 0; n < 3; n++) { f.advance(240); await f.authority.run('maintenance', {}, null, true); }
    await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code(refusal));
    assert.equal(issuer.refreshes, 1); assert.equal(issuer.verifies, 2);
    issuer.beforeVerify = undefined;
    await f.authority.run('import', { operation: 'reauthorized', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
    await f.authority.run('import.commit', { id: f.id, operation: 'reauthorized' }, f.device.bearer);
    assert.equal((await f.authority.run('lease', { id: f.id }, f.device.bearer)).access_token, 'SYNTHETIC-access-100');
  });
}

test('a failed error-state save after verify failure still retains the rotated credential for recovery', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeVerify = async () => { throw new Fault('issuer_network_error', 503); };
  f.store.fault = value => value.accounts[0].error === 'verification_pending' ? 'before' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('synthetic_store_failure'));
  assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
  assert.equal(f.store.value!.accounts[0].bundle.credential.refreshToken, 'SYNTHETIC-refresh-2');
  issuer.beforeVerify = undefined; f.store.fault = undefined;
  assert.equal((await new Authority(f.store, issuer, f.clock).run('lease', { id: f.id }, f.device.bearer)).version, 2);
  assert.equal(issuer.refreshes, 1);
});

for (const failure of ['before', 'after'] as const) {
  test(`verified-ready save failure ${failure} persistence recovers without another grant`, async () => {
    const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
    f.store.fault = value => value.accounts[0].state === 'ready' && value.accounts[0].version === 2 ? failure : undefined;
    await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer));
    assert.equal(f.store.value!.accounts[0].state, failure === 'before' ? 'verification_pending' : 'ready');
    f.store.fault = undefined;
    const result = await new Authority(f.store, issuer, f.clock).run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
    assert.equal(result.version, 2); assert.equal(issuer.refreshes, 1);
    assert.equal(issuer.verifies, failure === 'before' ? 3 : 2);
  });
}

test('alarm maintenance recovers verification_pending without another grant', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeVerify = async () => { throw new Fault('issuer_network_error', 503); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('verification_pending'));
  issuer.beforeVerify = undefined; f.advance(61);
  await new Authority(f.store, issuer, f.clock).run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'ready'); assert.equal(f.store.value!.accounts[0].version, 2);
  assert.equal(issuer.refreshes, 1); assert.equal(issuer.verifies, 3);
});

test('one account failing pending verification cannot starve another due account', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeVerify = async () => { throw new Fault('issuer_network_error', 503); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('verification_pending'));
  issuer.beforeVerify = undefined;
  const secondBundle = bundle('claude', 1, 'second-synthetic-user'); secondBundle.credential.expiresAt = (f.clock() + 100) * 1000;
  const second = await f.authority.run('import', { operation: 'second-operation', label: 'Second', bundle: secondBundle }, f.device.bearer);
  await f.authority.run('import.commit', { id: second.id, operation: 'second-operation' }, f.device.bearer);
  issuer.verify = async value => { issuer.verifies++; if (value.identity.accountUuid === 'synthetic-user') throw new Fault('issuer_network_error', 503); };
  f.advance(61); await new Authority(f.store, issuer, f.clock).run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
  assert.equal(f.store.value!.accounts[1].state, 'ready'); assert.equal(f.store.value!.accounts[1].version, 2);
  assert.equal(issuer.refreshes, 2);
});

test('issuer identity changes cannot replace the bound account and require reauthorization', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const oldOwner = identity(f.store.value!.accounts[0].bundle).owner; issuer.refreshedUser = 'different-synthetic-user';
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('identity_mismatch'));
  assert.equal(identity(f.store.value!.accounts[0].bundle).owner, oldOwner);
  assert.equal(f.store.value!.accounts[0].state, 'reauthorization_required');
  assert.equal(f.store.value!.accounts[0].version, 1); assert.equal(issuer.refreshes, 1);
  f.advance(61); await f.authority.run('maintenance', {}, null, true);
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('identity_mismatch'));
  assert.equal(issuer.refreshes, 1);
});

test('a refused grant requires reauthorization, is never retried, and reauthorization replaces it', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeRefresh = async () => { throw new Fault('refresh_rejected'); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('refresh_rejected'));
  assert.equal(f.store.value!.accounts[0].state, 'reauthorization_required');
  f.advance(61); await f.authority.run('maintenance', {}, null, true);
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('refresh_rejected'));
  assert.equal(issuer.refreshes, 1);
  await f.authority.run('import', { operation: 'reauthorized', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
  await f.authority.run('import.commit', { id: f.id, operation: 'reauthorized' }, f.device.bearer);
  assert.equal((await f.authority.run('lease', { id: f.id }, f.device.bearer)).access_token, 'SYNTHETIC-access-100');
});

test('an unanswered grant is retried with the same credential once retry_at passes', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  issuer.beforeRefresh = async () => { if (issuer.refreshes === 1) throw new Fault('issuer_outcome_unknown', 503); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('refresh_outcome_unknown'));
  assert.equal(f.store.value!.accounts[0].state, 'uncertain');
  await f.authority.run('maintenance', {}, null, true);
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('retry_later'));
  assert.equal(issuer.refreshes, 1);
  f.advance(61); await f.authority.run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'ready'); assert.equal(f.store.value!.accounts[0].version, 2);
  assert.deepEqual(issuer.refreshInputs.map(b => b.credential.refreshToken), ['SYNTHETIC-refresh-1', 'SYNTHETIC-refresh-1']);
});

for (const [provider, status, error, expected] of [
  ['claude', 400, { error: 'invalid_grant' }, 'refresh_rejected'],
  ['claude', 400, { error: { type: 'invalid_grant' } }, 'refresh_rejected'],
  ['codex', 401, { error: { code: 'refresh_token_reused' } }, 'refresh_rejected'],
  ['claude', 400, { error: 'invalid_request' }, 'issuer_unavailable'],
  ['claude', 500, { error: 'invalid_grant' }, 'issuer_unavailable'],
] as const) {
  test(`${provider}: token endpoint ${status} ${JSON.stringify(error)} is classified as ${expected}`, async () => {
    const originalFetch = globalThis.fetch;
    globalThis.fetch = (async () => Response.json(error, { status })) as typeof fetch;
    try { await assert.rejects(new OfficialIssuer().refresh(bundle(provider)), code(expected)); }
    finally { globalThis.fetch = originalFetch; }
  });
}
// Codex rotations are checked from the token claims alone (see the next test), so only Claude has a remote verification.
for (const provider of ['claude'] as const) {
  test(`${provider}: a verification 429 AFTER a successful grant must never make the OLD grant retryable`, async t => {
    const originalFetch = globalThis.fetch;
    let exchanging = false; const posted: string[] = [];
    let durable: Memory | undefined;
    const verifySawRotatedSaved: boolean[] = [];
    globalThis.fetch = (async (url: any, options: any = {}) => {
      const address = String(url);
      if (options.method === 'POST') {
        posted.push(JSON.parse(options.body).refresh_token);
        exchanging = true;
        if (provider === 'claude') return Response.json({ access_token: 'SYNTHETIC-rotated-access', refresh_token: 'SYNTHETIC-rotated-refresh', expires_in: 3600, scope: 'user:inference user:profile' });
        const c = bundle('codex', 2).credential;
        return Response.json({ access_token: c.tokens.access_token, refresh_token: c.tokens.refresh_token, id_token: c.tokens.id_token });
      }
      if (exchanging) {
        const c = durable?.value?.accounts[0]?.bundle.credential;
        verifySawRotatedSaved.push(provider === 'claude' ? c?.refreshToken === 'SYNTHETIC-rotated-refresh' : c?.tokens?.refresh_token === 'SYNTHETIC-refresh-2');
        return new Response('{}', { status: 429 });
      }
      if (address.includes('/api/oauth/profile')) return Response.json({ account: { uuid: 'synthetic-user' }, organization: { uuid: 'synthetic-org' } });
      return Response.json({ rate_limit: {} });
    }) as typeof fetch;
    try {
      const f = await setup(provider, new OfficialIssuer()); durable = f.store; await f.commit();
      await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer));
      f.advance(61);
      await f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer).catch(() => {});
      t.diagnostic(JSON.stringify({ provider, syntheticTokenPosts: posted.length, oldGrantReplays: Math.max(0, posted.filter(token => token === 'SYNTHETIC-refresh-1').length - 1), verifySawRotatedSaved, realNetworkRequests: 0 }));
      assert.equal(posted.length, 1, 'A token exchange already succeeded; a later verify 429 must not replay its old refresh token');
      assert.deepEqual(verifySawRotatedSaved, [true, true], 'Both initial verification and verification retry must use already committed new credentials');
      assert.equal(f.store.value!.accounts[0].state, 'verification_pending');
      assert.equal(f.store.value!.accounts[0].version, 2);
    } finally { globalThis.fetch = originalFetch; }
  });
}

test('codex: import and a rotation are checked from the token claims; the Worker never calls chatgpt.com', async () => {
  // Workers egress gets a 403 page from chatgpt.com (2026-11-25). Any request other than the token exchange is answered that way.
  const originalFetch = globalThis.fetch; const urls: string[] = [];
  globalThis.fetch = (async (url: any, options: any = {}) => {
    urls.push(String(url));
    if (String(url) === 'https://auth.openai.com/oauth/token' && options.method === 'POST') {
      const c = bundle('codex', 2).credential;
      return Response.json({ access_token: c.tokens.access_token, refresh_token: c.tokens.refresh_token, id_token: c.tokens.id_token });
    }
    return new Response('<html>Sorry, you have been blocked</html>', { status: 403, headers: { 'content-type': 'text/html' } });
  }) as typeof fetch;
  try {
    const f = await setup('codex', new OfficialIssuer()); await f.commit();
    assert.deepEqual(urls, [], 'Importing a Codex account reaches no issuer');
    const lease = await f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
    assert.equal(lease.version, 2);
    assert.equal(f.store.value!.accounts[0].state, 'ready');
    assert.deepEqual(urls, ['https://auth.openai.com/oauth/token']);
  } finally { globalThis.fetch = originalFetch; }
});

test('explicit 429 at the token endpoint can retry after backoff; no credential exchange occurred', async () => {
  const issuer = new SyntheticIssuer(); let calls = 0;
  issuer.refresh = async value => { calls++; if (calls === 1) throw new Fault('issuer_rate_limited', 503); return bundle(value.provider, 2); };
  const f = await setup('claude', issuer); await f.commit();
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('issuer_rate_limited'));
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('retry_later'));
  assert.equal(calls, 1); f.advance(61);
  assert.equal((await f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer)).version, 2);
  assert.equal(calls, 2);
});

test('owner Access JWT requires a finite expiry, in addition to a valid issuer signature', async () => {
  const key = await crypto.subtle.generateKey({ name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, true, ['sign', 'verify']);
  const jwk = { ...await crypto.subtle.exportKey('jwk', key.publicKey), kid: 'synthetic-key' };
  const env = { ACCESS_TEAM: 'synthetic-team', ACCESS_AUD: 'synthetic-audience', OWNER_EMAIL: 'synthetic@example.invalid' };
  const fetcher = (async () => Response.json({ keys: [jwk] })) as typeof fetch;
  async function signed(exp: unknown, include = true, extra: Record<string, unknown> = {}): Promise<Request> {
    const head = Buffer.from(JSON.stringify({ alg: 'RS256', kid: jwk.kid })).toString('base64url');
    const payload = Buffer.from(JSON.stringify({ iss: 'https://synthetic-team.cloudflareaccess.com', aud: [env.ACCESS_AUD], email: env.OWNER_EMAIL, ...(include ? { exp } : {}), ...extra })).toString('base64url');
    const sig = await crypto.subtle.sign('RSASSA-PKCS1-v1_5', key.privateKey, new TextEncoder().encode(`${head}.${payload}`));
    return new Request('https://synthetic.invalid/admin', { headers: { 'Cf-Access-Jwt-Assertion': `${head}.${payload}.${Buffer.from(sig).toString('base64url')}` } });
  }
  await owner(await signed(Math.floor(Date.now() / 1000) + 600), env, fetcher);
  await assert.rejects(owner(await signed(undefined, false), env, fetcher), code('owner_unauthorized'));
  await assert.rejects(owner(await signed('not-a-time'), env, fetcher), code('owner_unauthorized'));
  const expiry = Math.floor(Date.now() / 1000) + 600;
  await assert.rejects(owner(await signed(expiry, true, { nbf: 'not-a-time' }), env, fetcher), code('owner_unauthorized'));
  await assert.rejects(owner(await signed(expiry, true, { nbf: null }), env, fetcher), code('owner_unauthorized'));
  await assert.rejects(owner(await signed(expiry, true, { nbf: expiry + 1 }), env, fetcher), code('owner_unauthorized'));
  await assert.rejects(owner(await signed(expiry, true, { email: 'different@example.invalid' }), env, fetcher), code('owner_unauthorized'));
  await assert.rejects(owner(await signed(expiry, true, { aud: ['different-audience'] }), env, fetcher), code('owner_unauthorized'));
});

test('Claude millisecond expiries with nonzero subsecond parts are projected as integer seconds', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const value = bundle('claude', 100);
  const accessSeconds = f.clock() + 3600;
  const refreshSeconds = f.clock() + 86400;
  value.credential.expiresAt = accessSeconds * 1000 + 987;
  value.credential.refreshTokenExpiresAt = refreshSeconds * 1000 + 654;
  const metadata = identity(value);
  assert.equal(metadata.expires_at, accessSeconds); assert.equal(metadata.refresh_expires_at, refreshSeconds);
  const operation = 'fractional-ms-reauthorization';
  const imported = await f.authority.run('import', { operation, replace_id: f.id, label: 'New', bundle: value }, f.device.bearer);
  assert.equal(imported.expires_at, accessSeconds); assert.equal(imported.refresh_expires_at, refreshSeconds);
  await f.authority.run('import.commit', { id: f.id, operation }, f.device.bearer);
  const response = JSON.parse(JSON.stringify(await f.authority.run('lease', { id: f.id }, f.device.bearer)));
  assert.equal(response.expires_at, accessSeconds); assert(Number.isInteger(response.expires_at));
  assert.equal(response.projection.credential.expiresAt, value.credential.expiresAt, 'Native credential keeps its original millisecond timestamp');
  assert.equal(issuer.refreshes, 0);
});

test('alarm reconciles a persisted interrupted refresh by re-granting the credential that was sent', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  f.store.fault = value => value.accounts[0].state === 'verification_pending' ? 'before' : undefined;
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('synthetic_store_failure'));
  assert.equal(f.store.value!.accounts[0].state, 'refreshing'); assert.equal(issuer.refreshes, 1);
  const previousBundle = structuredClone(f.store.value!.accounts[0].bundle);
  f.store.fault = undefined;
  const restarted = new Authority(f.store, issuer, f.clock);
  await restarted.run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'uncertain');
  assert.equal(f.store.value!.accounts[0].error, 'refresh_outcome_unknown');
  assert.equal(f.store.value!.accounts[0].version, 1);
  assert.deepEqual(f.store.value!.accounts[0].bundle, previousBundle);
  await restarted.run('maintenance', {}, null, true);
  assert.equal(issuer.refreshes, 2); assert.deepEqual(issuer.refreshInputs[1], previousBundle);
  assert.equal(f.store.value!.accounts[0].state, 'ready'); assert.equal(f.store.value!.accounts[0].version, 2);
  assert.equal((await restarted.run('lease', { id: f.id }, f.device.bearer)).version, 2);
  assert.equal(issuer.refreshes, 2);
});

test('export.begin gives one device the full credential, and a repeated begin returns the same one without extending it', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit(); const other = await pair(f.authority, 'b');
  const stored = structuredClone(f.store.value!.accounts[0].bundle);
  const request = { id: f.id, operation: 'synthetic-export' };
  const begun = await f.authority.run('export.begin', request, f.device.bearer);
  assert.deepEqual(begun, { id: f.id, owner: 'claude:synthetic-user:synthetic-org', version: 1, bundle: stored });
  assert.equal(begun.bundle.credential.refreshToken, 'SYNTHETIC-refresh-1');
  assert.deepEqual(f.store.value!.accounts[0].export, { device: f.device.id, operation: 'synthetic-export', at: f.clock() });
  const saves = f.store.saves; f.advance(30);
  assert.deepEqual(await f.authority.run('export.begin', request, f.device.bearer), begun);
  assert.equal(f.store.saves, saves);
  await assert.rejects(f.authority.run('export.begin', { ...request, operation: 'another-export' }, f.device.bearer), code('export_in_progress'));
  await assert.rejects(f.authority.run('export.begin', request, other.bearer), code('export_in_progress'));
  assert.equal((await f.authority.run('accounts', {}, other.bearer)).accounts[0].state, 'exporting');
  assert.equal(issuer.refreshes, 0);
});

test('only a ready account can be taken back', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer);
  await assert.rejects(f.authority.run('export.begin', { id: f.id, operation: 'synthetic-export' }, f.device.bearer), code('account_not_ready'));
  await f.commit();
  issuer.beforeRefresh = async () => { throw new Fault('refresh_rejected'); };
  await assert.rejects(f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer), code('refresh_rejected'));
  await assert.rejects(f.authority.run('export.begin', { id: f.id, operation: 'synthetic-export' }, f.device.bearer), code('account_not_ready'));
  assert.equal(f.store.value!.accounts[0].state, 'reauthorization_required');
  await assert.rejects(f.authority.run('export.begin', { id: 'missing', operation: 'synthetic-export' }, f.device.bearer), code('account_missing'));
});

test('while an account is taken back nothing renews it, and only the device taking it is given its current access', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  f.advance(2800); // Access expires within 15 minutes: a ready account is renewed now.
  await f.authority.run('maintenance', {}, null, true);
  await assert.rejects(f.authority.run('lease', { id: f.id }, other.bearer), code('account_exporting'));
  await assert.rejects(f.authority.run('check', { id: f.id }, other.bearer), code('account_exporting'));
  const lease = await f.authority.run('lease', { id: f.id, rejected_version: 1 }, f.device.bearer);
  assert.equal(lease.access_token, 'SYNTHETIC-access-1'); assert.equal(lease.version, 1);
  assert.equal(issuer.refreshes, 0); assert.equal(f.store.value!.accounts[0].state, 'exporting');
  // Abandoned, the account is renewed again.
  await f.authority.run('export.abort', request, f.device.bearer);
  await f.authority.run('maintenance', {}, null, true);
  assert.equal(issuer.refreshes, 1);
  assert.equal((await f.authority.run('lease', { id: f.id }, other.bearer)).version, 2);
});

test('the device taking an account back is not given an access about to expire', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  await f.authority.run('export.begin', { id: f.id, operation: 'synthetic-export' }, f.device.bearer);
  f.advance(3550);
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('account_exporting'));
  assert.equal(issuer.refreshes, 0);
});

test('export.commit deletes the account only for the device and operation that began it, and a repeated commit succeeds', async () => {
  const f = await setup(); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await assert.rejects(f.authority.run('export.commit', request, f.device.bearer), code('export_not_active'));
  await f.authority.run('export.begin', request, f.device.bearer);
  await assert.rejects(f.authority.run('export.commit', request, other.bearer), code('export_in_progress'));
  await assert.rejects(f.authority.run('export.commit', { ...request, operation: 'another-export' }, f.device.bearer), code('export_in_progress'));
  assert.equal(f.store.value!.accounts.length, 1);
  f.store.fault = value => value.accounts.length === 0 ? 'after' : undefined; // The deletion is stored, its reply lost.
  await assert.rejects(f.authority.run('export.commit', request, f.device.bearer));
  f.store.fault = undefined;
  assert.deepEqual(f.store.value!.accounts, []);
  assert.deepEqual(await f.authority.run('export.commit', request, f.device.bearer), { removed: true });
  await assert.rejects(f.authority.run('lease', { id: f.id }, other.bearer), code('account_missing'));
});

test('export.abort returns the account to cloud renewal only for the device that began it, and repeats harmlessly', async () => {
  const f = await setup(); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  await assert.rejects(f.authority.run('export.abort', request, other.bearer), code('export_in_progress'));
  await assert.rejects(f.authority.run('export.abort', { ...request, operation: 'another-export' }, f.device.bearer), code('export_in_progress'));
  assert.equal(f.store.value!.accounts[0].state, 'exporting');
  assert.deepEqual(await f.authority.run('export.abort', request, f.device.bearer), { aborted: true });
  assert.equal(f.store.value!.accounts[0].state, 'ready'); assert.equal('export' in f.store.value!.accounts[0], false);
  assert.deepEqual(await f.authority.run('export.abort', request, f.device.bearer), { aborted: true });
  await assert.rejects(f.authority.run('export.commit', request, f.device.bearer), code('export_not_active'));
  assert.equal((await f.authority.run('lease', { id: f.id }, other.bearer)).version, 1);
  await f.authority.run('export.begin', { ...request, operation: 'other-export' }, other.bearer);
  assert.equal(f.store.value!.accounts[0].export!.device, other.id);
});

test('maintenance abandons an export not committed within an hour, whatever the maintenance setting', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  await f.authority.run('update', { id: f.id, automatic: false }, f.device.bearer);
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  f.advance(3000); await f.authority.run('export.begin', request, f.device.bearer);
  f.advance(599); await f.authority.run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'exporting');
  f.advance(1); await f.authority.run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].state, 'ready'); assert.equal('export' in f.store.value!.accounts[0], false);
  await f.authority.run('update', { id: f.id, automatic: true }, f.device.bearer);
  await f.authority.run('maintenance', {}, null, true);
  assert.equal(issuer.refreshes, 1); assert.equal(f.store.value!.accounts[0].version, 2);
});

test('an account being taken back cannot be replaced by a new sign-in until the export ends', async () => {
  const f = await setup(); await f.commit();
  await f.authority.run('export.begin', { id: f.id, operation: 'synthetic-export' }, f.device.bearer);
  await assert.rejects(f.authority.run('import', { operation: 'synthetic-replacement', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer), code('handoff_in_progress'));
  assert.equal(f.store.value!.accounts[0].state, 'exporting');
});

test('accounts lists the devices that leased or checked each account in the last 30 days, newest first', async () => {
  const f = await setup(); await f.commit(); const b = await pair(f.authority, 'b'); const c = await pair(f.authority, 'c');
  const usedBy = async () => (await f.authority.run('accounts', {}, f.device.bearer)).accounts[0].used_by;
  assert.deepEqual(await usedBy(), []);
  await f.authority.run('lease', { id: f.id }, f.device.bearer); const first = f.clock();
  f.advance(10); await f.authority.run('check', { id: f.id }, b.bearer);
  f.advance(10); await f.authority.run('lease', { id: f.id }, c.bearer);
  assert.deepEqual(await usedBy(), [
    { device_id: c.id, label: 'synthetic-c', at: first + 20 },
    { device_id: b.id, label: 'synthetic-b', at: first + 10 },
    { device_id: f.device.id, label: 'synthetic-a', at: first },
  ]);
  await f.authority.run('admin.revoke', { id: c.id }, null, true);
  f.advance(2591985); // 30 days after the first lease, not yet after the check.
  assert.deepEqual((await usedBy()).map((u: any) => u.device_id), [b.id]);
});

test('a device using an account is recorded at most once every five minutes', async () => {
  const f = await setup(); await f.commit();
  const listed = async () => await f.authority.run('accounts', {}, f.device.bearer);
  await f.authority.run('lease', { id: f.id }, f.device.bearer); const first = f.clock(); const saves = f.store.saves;
  f.advance(299);
  await f.authority.run('lease', { id: f.id }, f.device.bearer); await f.authority.run('check', { id: f.id }, f.device.bearer);
  assert.equal(f.store.saves, saves); assert.equal((await listed()).accounts[0].used_by[0].at, first);
  f.advance(1); await f.authority.run('check', { id: f.id }, f.device.bearer);
  assert.equal(f.store.saves, saves + 1); assert.equal((await listed()).accounts[0].used_by[0].at, first + 300);
  assert.equal((await listed()).devices[0].last_seen, first + 300);
});

test('a new sign-in keeps the record of the devices using the account', async () => {
  const f = await setup(); await f.commit();
  await f.authority.run('lease', { id: f.id }, f.device.bearer);
  const before = (await f.authority.run('accounts', {}, f.device.bearer)).accounts[0].used_by;
  await f.authority.run('import', { operation: 'synthetic-replacement', replace_id: f.id, label: 'New', bundle: bundle('claude', 100) }, f.device.bearer);
  await f.authority.run('import.commit', { id: f.id, operation: 'synthetic-replacement' }, f.device.bearer);
  assert.equal(before.length, 1);
  assert.deepEqual((await f.authority.run('accounts', {}, f.device.bearer)).accounts[0].used_by, before);
});

test('a device can leave by itself, a repeated leave succeeds, and its pairing cannot hand its credential out again', async () => {
  const f = await setup(); await f.commit(); const other = await pair(f.authority, 'b');
  await f.authority.run('lease', { id: f.id }, f.device.bearer);
  assert.deepEqual(await f.authority.run('leave', {}, f.device.bearer), { revoked: true });
  await assert.rejects(f.authority.run('accounts', {}, f.device.bearer), code('device_unauthorized'));
  await assert.rejects(f.authority.run('lease', { id: f.id }, f.device.bearer), code('device_unauthorized'));
  await assert.rejects(f.authority.run('pair.poll', { id: f.device.pending.id }, f.device.proofHash), code('pair_expired'));
  assert.deepEqual(await f.authority.run('leave', {}, f.device.bearer), { revoked: true });
  const listed = await f.authority.run('accounts', {}, other.bearer);
  assert.deepEqual(listed.devices.map((d: any) => d.id), [other.id]); assert.deepEqual(listed.accounts[0].used_by, []);
  await assert.rejects(f.authority.run('leave', {}, await hash('unknown')), code('device_unauthorized'));
  await assert.rejects(f.authority.run('leave', {}, null), code('device_unauthorized'));
});

test('a device cannot leave while it is taking an account back; another device taking one back does not stop it', async () => {
  const f = await setup(); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  await assert.rejects(f.authority.run('leave', {}, f.device.bearer), code('export_in_progress'));
  assert.equal(f.store.value!.devices[0].revoked, false);
  await f.authority.run('export.abort', request, f.device.bearer);
  await f.authority.run('export.begin', request, other.bearer);
  await f.authority.run('leave', {}, f.device.bearer);
  assert.equal(f.store.value!.devices[0].revoked, true);
});

for (const [failure, state] of [['issuer_rate_limited', 'ready'], ['refresh_rejected', 'reauthorization_required'], ['issuer_outcome_unknown', 'uncertain']] as const) {
  test(`after an abandoned export the device's commit still deletes the account when the Worker's renewal ends ${state}`, async () => {
    // The device renewed the account itself first, so the Worker's renewal is refused or unanswered; the version stays.
    const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit(); const other = await pair(f.authority, 'b');
    const request = { id: f.id, operation: 'synthetic-export' };
    await f.authority.run('export.begin', request, f.device.bearer);
    issuer.beforeRefresh = async () => { throw new Fault(failure, 503); };
    f.advance(3600); await f.authority.run('maintenance', {}, null, true);
    assert.equal(issuer.refreshes, 1); assert.equal(f.store.value!.accounts[0].state, state); assert.equal(f.store.value!.accounts[0].version, 1);
    await assert.rejects(f.authority.run('export.commit', { ...request, operation: 'another-export' }, f.device.bearer), code('export_not_active'));
    await assert.rejects(f.authority.run('export.commit', request, other.bearer), code('export_not_active'));
    assert.deepEqual(await f.authority.run('export.commit', request, f.device.bearer), { removed: true });
    assert.deepEqual(f.store.value!.accounts, []);
  });
}

test('after an abandoned export the Worker renewed, the device commit is refused for good', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit();
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  f.advance(3600); await f.authority.run('maintenance', {}, null, true);
  assert.equal(f.store.value!.accounts[0].version, 2);
  for (let n = 0; n < 2; n++) await assert.rejects(f.authority.run('export.commit', request, f.device.bearer), code('export_not_active'));
  assert.equal(f.store.value!.accounts.length, 1);
});

test('a new export clears what an abandoned one left, so its commit no longer deletes the account', async () => {
  const issuer = new SyntheticIssuer(); const f = await setup('claude', issuer); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  issuer.beforeRefresh = async () => { throw new Fault('issuer_rate_limited', 503); };
  f.advance(3600); await f.authority.run('maintenance', {}, null, true);
  await f.authority.run('export.begin', { ...request, operation: 'other-export' }, other.bearer);
  await assert.rejects(f.authority.run('export.commit', request, f.device.bearer), code('export_in_progress'));
  await f.authority.run('export.abort', { ...request, operation: 'other-export' }, other.bearer);
  await assert.rejects(f.authority.run('export.commit', request, f.device.bearer), code('export_not_active'));
  assert.equal(f.store.value!.accounts.length, 1);
});

test('nobody can remove an account while it is being taken back', async () => {
  const f = await setup(); await f.commit(); const other = await pair(f.authority, 'b');
  const request = { id: f.id, operation: 'synthetic-export' };
  await f.authority.run('export.begin', request, f.device.bearer);
  for (const device of [other, f.device]) await assert.rejects(f.authority.run('remove', { id: f.id }, device.bearer), code('export_in_progress'));
  assert.equal(f.store.value!.accounts.length, 1);
  await f.authority.run('export.abort', request, f.device.bearer);
  assert.deepEqual(await f.authority.run('remove', { id: f.id }, other.bearer), { removed: true });
});

async function pairLease(authority: Authority, suffix = 'c') {
  const proof = suffix.repeat(64);
  const pending = await authority.run('pair.begin', { proof, label: `synthetic-${suffix}`, role: 'lease' }, null);
  await authority.run('admin.approve', { id: pending.id, code: pending.code }, null, true);
  const response = await authority.run('pair.poll', { id: pending.id }, await hash(proof));
  return { id: response.device_id as string, bearer: await hash(response.device_token), role: response.role as string };
}

test('pairing shows the owner the role a device asks for, and refuses an unknown one', async () => {
  const authority = new Authority(new Memory(), new SyntheticIssuer());
  await assert.rejects(authority.run('pair.begin', { proof: 'a'.repeat(64), label: 'Synthetic', role: 'admin' }, null), code('invalid_role'));
  await authority.run('pair.begin', { proof: 'a'.repeat(64), label: 'Synthetic full' }, null);
  await authority.run('pair.begin', { proof: 'b'.repeat(64), label: 'Synthetic lease', role: 'lease' }, null);
  const { pairs } = await authority.run('admin.pairs', {}, null, true);
  assert.deepEqual(pairs.map((p: any) => [p.label, p.role]), [['Synthetic full', 'full'], ['Synthetic lease', 'lease']]);
  const full = await pair(authority, 'd');
  assert.equal((await authority.run('pair.poll', { id: full.pending.id }, full.proofHash)).role, 'full');
  assert.equal((await pairLease(authority)).role, 'lease');
  const { devices } = await authority.run('admin.devices', {}, null, true);
  assert.deepEqual(devices.map((d: any) => d.role), ['full', 'lease']);
});

test('a lease-only device lists accounts and leases one, and is refused everything else', async () => {
  const { authority, id, commit } = await setup(); await commit();
  const lease = await pairLease(authority);
  const listed = await authority.run('accounts', {}, lease.bearer);
  assert.deepEqual(Object.keys(listed), ['accounts']);
  assert.equal(listed.accounts[0].id, id);
  const leased = await authority.run('lease', { id }, lease.bearer);
  assert.equal(leased.access_token, 'SYNTHETIC-access-1');
  assert.equal(JSON.stringify(leased).includes('SYNTHETIC-refresh'), false);
  const refused: [string, any][] = [
    ['export.begin', { id, operation: 'synthetic-export' }], ['export.commit', { id, operation: 'synthetic-export' }],
    ['export.abort', { id, operation: 'synthetic-export' }], ['remove', { id }], ['update', { id, automatic: false }],
    ['check', { id }], ['usage', { id }], ['import', { operation: 'synthetic-other', label: 'Other', bundle: bundle('claude', 1, 'synthetic-other') }],
    ['import.status', { operation: 'synthetic-import' }], ['import.abort', { operation: 'synthetic-import' }],
    ['import.commit', { id, operation: 'synthetic-import' }],
  ];
  for (const [action, body] of refused) await assert.rejects(authority.run(action, body, lease.bearer), code('role_forbidden'), action);
  assert.equal((await authority.run('accounts', {}, lease.bearer)).accounts[0].automatic, true);
  // It can still unpair itself; after that it is given nothing.
  assert.deepEqual(await authority.run('leave', {}, lease.bearer), { revoked: true });
  await assert.rejects(authority.run('lease', { id }, lease.bearer), code('device_unauthorized'));
});

test('a lease asking for longer validity renews the account in that reply, an hour ahead at most', async () => {
  const { authority, id, commit, device, issuer, advance } = await setup(); await commit();
  const synthetic = issuer as SyntheticIssuer;
  // An hour is left: neither 25 minutes nor a day (held to an hour) asks for more than there is.
  assert.equal((await authority.run('lease', { id, min_validity_s: 1500 }, device.bearer)).version, 1);
  assert.equal((await authority.run('lease', { id, min_validity_s: 86400 }, device.bearer)).version, 1);
  advance(2200);
  assert.equal((await authority.run('lease', { id }, device.bearer)).version, 1);
  assert.equal(synthetic.refreshes, 0);
  const renewed = await authority.run('lease', { id, min_validity_s: 1500 }, device.bearer);
  assert.equal(renewed.version, 2);
  assert.equal(renewed.access_token, 'SYNTHETIC-access-2');
  assert.equal(synthetic.refreshes, 1);
});

test('with cloud renewal off, asking for longer validity still hands out an access that has ten minutes left', async () => {
  const { authority, id, commit, device, issuer, advance } = await setup(); await commit();
  await authority.run('update', { id, automatic: false }, device.bearer);
  advance(2200);
  assert.equal((await authority.run('lease', { id, min_validity_s: 1500 }, device.bearer)).version, 1);
  advance(900);
  await assert.rejects(authority.run('lease', { id, min_validity_s: 1500 }, device.bearer), code('maintenance_disabled'));
  assert.equal((issuer as SyntheticIssuer).refreshes, 0);
});


// Antigravity: kept and handed to the owner's devices only. Synthetic sign-in records.
function agCredential(refresh = 'SYNTHETIC-ag-refresh-1', access = 'SYNTHETIC-ag-access-1', email = 'Nova@Example.invalid') {
  return { token: { access_token: access, token_type: 'Bearer', refresh_token: refresh, expiry: '2026-12-09T15:00:00+08:00', expires_in: 3599 },
    auth_method: 'consumer', id_token_email: email, writer_id: 'synthetic-writer' };
}
async function leaseDevice(authority: Authority) {
  const proof = 'c'.repeat(64);
  const pending = await authority.run('pair.begin', { proof, label: 'synthetic-lease', role: 'lease' }, null);
  await authority.run('admin.approve', { id: pending.id, code: pending.code }, null, true);
  const response = await authority.run('pair.poll', { id: pending.id }, await hash(proof));
  return await hash(response.device_token);
}

test('an Antigravity account is kept once per email, and only a new refresh token makes a new version', async () => {
  const store = new Memory(); const issuer = new SyntheticIssuer(); const authority = new Authority(store, issuer);
  const a = await pair(authority, 'a'), b = await pair(authority, 'b');
  const first = await authority.run('sync.put', { label: 'nova', credential: agCredential() }, a.bearer);
  assert.equal(first.changed, true); assert.equal(first.version, 1); assert.equal(first.provider, 'antigravity'); assert.equal(first.state, 'ready');
  assert.equal(first.automatic, false);
  // Another Mac's renewal changed only the access: nothing to store.
  const renewed = await authority.run('sync.put', { label: 'nova', credential: agCredential('SYNTHETIC-ag-refresh-1', 'SYNTHETIC-ag-access-2', 'nova@example.invalid') }, b.bearer);
  assert.equal(renewed.changed, false); assert.equal(renewed.id, first.id); assert.equal(renewed.version, 1);
  const again = await authority.run('sync.put', { label: 'nova', credential: agCredential('SYNTHETIC-ag-refresh-2') }, b.bearer);
  assert.equal(again.changed, true); assert.equal(again.id, first.id); assert.equal(again.version, 2);
  const got = await authority.run('sync.get', { id: first.id }, a.bearer);
  assert.equal(got.version, 2); assert.equal(got.owner, 'antigravity:nova@example.invalid'); assert.equal(got.credential.token.refresh_token, 'SYNTHETIC-ag-refresh-2');
  const listed = (await authority.run('accounts', {}, a.bearer)).accounts;
  assert.equal(listed.length, 1); assert.equal(listed[0].identity, 'n***@example.invalid'); assert.equal(listed[0].version, 2);
  assert.deepEqual(listed[0].used_by.map((u: any) => u.label).sort(), ['synthetic-a', 'synthetic-b']);
  assert.equal(JSON.stringify(listed).includes('SYNTHETIC-ag'), false, 'the directory never carries the sign-in');
  assert.equal(issuer.verifies + issuer.refreshes, 0, 'nothing is sent anywhere');
});

test('an Antigravity account is never renewed, leased, checked, imported or taken back', async () => {
  const store = new Memory(); const issuer = new SyntheticIssuer(); let time = Math.floor(Date.now() / 1000);
  const authority = new Authority(store, issuer, () => time);
  const a = await pair(authority, 'a');
  const kept = await authority.run('sync.put', { label: 'nova', credential: agCredential() }, a.bearer);
  const codex = await authority.run('import', { operation: 'synthetic-codex', label: 'Synthetic', bundle: bundle('codex') }, a.bearer);
  const sent = issuer.refreshes + issuer.verifies;
  for (const action of ['lease', 'check', 'usage', 'export.begin', 'export.abort', 'import.commit'])
    await assert.rejects(authority.run(action, { id: kept.id, operation: 'synthetic-op' }, a.bearer), code('sync_only'), action);
  await assert.rejects(authority.run('import', { operation: 'synthetic-op', label: 'x', bundle: { provider: 'antigravity', credential: agCredential(), identity: null } }, a.bearer), code('sync_only'));
  time += 86400 * 30;
  await authority.run('maintenance', {}, null, true);
  assert.equal(issuer.refreshes + issuer.verifies, sent, 'maintenance leaves the Antigravity account alone (the Codex one was never committed)');
  assert.equal((await authority.run('sync.get', { id: kept.id }, a.bearer)).version, 1);
  await assert.rejects(authority.run('sync.put', { label: 'x', credential: { token: { refresh_token: 'r' } } }, a.bearer), code('invalid_input'));
  await assert.rejects(authority.run('sync.put', { label: 'x', credential: agCredential('r', 'a', 'no-at-sign') }, a.bearer), code('invalid_credential'));
  await assert.rejects(authority.run('sync.get', { id: codex.id }, a.bearer), code('sync_only'));
});

test('a lease-only device neither sees nor gets Antigravity accounts', async () => {
  const authority = new Authority(new Memory(), new SyntheticIssuer());
  const a = await pair(authority, 'a'); const borrower = await leaseDevice(authority);
  const kept = await authority.run('sync.put', { label: 'nova', credential: agCredential() }, a.bearer);
  assert.deepEqual((await authority.run('accounts', {}, borrower)).accounts, []);
  await assert.rejects(authority.run('sync.get', { id: kept.id }, borrower), code('role_forbidden'));
  await assert.rejects(authority.run('sync.put', { label: 'x', credential: agCredential('SYNTHETIC-ag-refresh-9') }, borrower), code('role_forbidden'));
  await assert.rejects(authority.run('lease', { id: kept.id }, borrower), code('sync_only'));
});

test('an Antigravity account can be renamed and removed by the owner, and removal is final', async () => {
  const authority = new Authority(new Memory(), new SyntheticIssuer());
  const a = await pair(authority, 'a'), b = await pair(authority, 'b');
  const kept = await authority.run('sync.put', { label: 'nova', credential: agCredential() }, a.bearer);
  assert.equal((await authority.run('update', { id: kept.id, label: 'work' }, b.bearer)).label, 'work');
  // Renewal cannot be turned on for it, so maintenance never sends it anywhere.
  assert.equal((await authority.run('update', { id: kept.id, automatic: true }, b.bearer)).automatic, false);
  await authority.run('maintenance', {}, null, true);
  assert.deepEqual(await authority.run('remove', { id: kept.id }, b.bearer), { removed: true });
  await assert.rejects(authority.run('sync.get', { id: kept.id }, a.bearer), code('account_missing'));
  assert.deepEqual((await authority.run('accounts', {}, a.bearer)).accounts, []);
  // Kept again afterwards, it is a new account.
  const back = await authority.run('sync.put', { label: 'nova', credential: agCredential() }, a.bearer);
  assert.notEqual(back.id, kept.id); assert.equal(back.version, 1);
});
