// The relay Mod's request hook, run with node against a fake engine, socket and API (synthetic
// tokens only). `node --test integrations/claude-desktop-relay/test-register.ts`
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { register } from './authbaton/hooks/register.ts'

type Lease = Record<string, unknown>
type Headers = Record<string, string>
type Answer = number | { status: number; headers: Headers }
type Hook = (...args: unknown[]) => Promise<{ value?: { status: number; headers?: Headers }; deny?: string }>

const UID = (account: string) => `user_abc_account_${account}_session_s1`
const A = '00000000-0000-4000-8000-0000000000aa'
const B = '00000000-0000-4000-8000-0000000000bb'
const lease = (id: string, uuid: string, token: string, extra: Lease = {}): Lease => ({
  active: true, id, label: id, account_uuid: uuid, access_token: token, gen: `g-${token}`, ...extra,
})

// What next(e) gives for a request of the engine: the body stays there, streaming.
const answer = (a: Answer) => ({
  ...(typeof a === 'number' ? { status: a, headers: {} } : a),
  ok: true, text: '', isStreaming: true, sendIndex: 0,
})

// Claude Desktop's engine underneath: AuthBaton's socket answers with `leases` in turn, the API
// with `statuses` in turn.
function desk(
  leases: Lease[],
  statuses: Answer[],
  { apiMs = 0, leaseMs = 0, promoted, moves }: { apiMs?: number; leaseMs?: number; promoted?: boolean; moves?: boolean } = {},
) {
  let hook: Hook | undefined
  register(((name: string, fn: Hook) => {
    if (name === 'http.fetch') hook = fn
  }) as never)
  const socket: { route: string; body: Record<string, unknown> }[] = []
  const api: { authorization: string; body: string }[] = []
  const notices: string[] = []
  let now = 0
  const env: Record<string, string> = { CLAUDE_CODE_ENTRYPOINT: 'claude-desktop', HOME: '/Users/someone' }
  const $ = {
    env: { get: async (key: string) => env[key] },
    clock: { now: async () => now, sleep: async (ms: number) => { now += ms } },
    ui: { status: () => {}, toast: (text: string) => notices.push(text) },
    http: {
      fetch: async (url: string, init: { body: string }) => {
        const route = new URL(url).pathname
        socket.push({ route, body: JSON.parse(init.body) })
        if (route === '/v1/lease') now += leaseMs
        const reply = route === '/v1/lease' ? (leases.shift() ?? { active: false }) : { ok: true, promoted, moves }
        return { ok: true, status: 200, text: JSON.stringify(reply) }
      },
    },
  }
  const next = Object.assign(
    async (e: { init: { headers: Record<string, string>; body: string } }) => {
      api.push({ authorization: e.init.headers.authorization, body: e.init.body })
      now += apiMs
      return { value: answer(statuses.shift() ?? 200) }
    },
    { origin: { plugin: 'engine' } },
  )
  const send = (body = JSON.stringify({ model: 'claude-x', metadata: { user_id: UID(A) } }), path = '/v1/messages?beta=true') =>
    hook!($, { url: `https://api.anthropic.com${path}`, init: { method: 'POST', headers: { authorization: 'Bearer desk' }, body } }, next)
  const outcomes = () => socket.filter(c => c.route === '/v1/outcome').map(c => c.body)
  const leased = () => socket.filter(c => c.route === '/v1/lease').map(c => c.body)
  return { send, api, outcomes, leased, notices }
}

test('a 429 with no account left to move to is reported once', async () => {
  const d = desk([lease('a', A, 'tok-a', { has_fallback: true })], [429])
  const res = await d.send()
  assert.equal(res.value?.status, 429)
  assert.equal(d.api.length, 1)
  assert.deepEqual(d.outcomes().map(o => [o.id, o.status]), [['a', 429]])
})

test('a 429 without a fallback is reported once', async () => {
  const d = desk([lease('a', A, 'tok-a')], [429])
  await d.send()
  assert.deepEqual(d.outcomes().map(o => [o.id, o.status]), [['a', 429]])
})

test('a 429 moves the request to the next account, which carries it on', async () => {
  const d = desk([lease('a', A, 'tok-a', { has_fallback: true }), lease('b', B, 'tok-b')], [429, 200])
  const res = await d.send()
  assert.equal(res.value?.status, 200)
  assert.deepEqual(d.api.map(r => r.authorization), ['Bearer tok-a', 'Bearer tok-b'])
  assert.equal(JSON.parse(d.api[1].body).metadata.user_id, UID(B))
  assert.deepEqual(d.outcomes().map(o => [o.id, o.status, o.switched]), [['a', 429, false], ['b', 200, true]])
  assert.deepEqual(d.leased()[1].exclude, ['a'])
})

const queue = (ids: string) =>
  [...ids].map((id, i) => lease(id, i % 2 ? B : A, 'tok-' + id, { has_fallback: i + 1 < ids.length }))

test('a 429 walks the live queue once per id, including beyond three attempts', async () => {
  const ids = 'abcdefg'
  for (const last of [200, 429]) {
    const d = desk(queue(ids), [429, 429, 429, 429, 429, 429, last])
    assert.equal((await d.send()).value?.status, last)
    assert.deepEqual(d.api.map(r => r.authorization), [...ids].map(id => 'Bearer tok-' + id))
    assert.deepEqual(d.outcomes().map(o => o.id), [...ids])
    assert.deepEqual(d.leased().map(l => l.exclude), [...ids].map((_, i) => [...ids.slice(0, i)]))
  }
  const duplicate = desk(queue('abac'), [429, 429, 200])
  assert.equal((await duplicate.send()).value?.status, 429)
  assert.equal(duplicate.api.length, 2)
})

test('the 429 deadline covers later API time, socket waits and 401 renewal, never the first send', async () => {
  const d = desk(queue('abcde'), [429, 429, 429, 429, 200], { apiMs: 4000 })
  assert.equal((await d.send()).value?.status, 429)
  assert.equal(d.api.length, 4)
  assert.equal(d.leased().length, 4)
  const slowLease = desk(queue('abcd'), [429, 429, 200], { leaseMs: 5100 })
  assert.equal((await slowLease.send()).value?.status, 429)
  assert.equal(slowLease.api.length, 2)
  const mixed = desk(queue('abc'), [429, 401, 200], { apiMs: 6000, leaseMs: 2100 })
  assert.ok((await mixed.send()).deny)
  assert.equal(mixed.leased()[2].remaining_ms, 1900)
  assert.equal(mixed.api.length, 2)
})

test('waiters check the queue again without sending a request, with one notice for the winner', async () => {
  for (const promoted of [true, false]) {
    const [a, b] = queue('ab')
    const d = desk([a, { waiting: true }, { waiting: true }, { ...b, probe: 77 }], [429, 200], { promoted })
    assert.equal((await d.send()).value?.status, 200)
    assert.equal(d.api.length, 2)
    assert.deepEqual(d.leased().map(x => x.exclude), [[], ['a'], ['a'], ['a']])
    assert.ok(d.leased().every(l => l.coordinate))
    assert.equal(d.outcomes()[1].probe, 77)
    assert.equal(d.notices.length, Number(promoted))
  }
  const joined = desk([{ waiting: true }, { active: false }], [])
  assert.ok((await joined.send()).deny)
  assert.equal(joined.api.length, 0)
  const stuck = desk([queue('ab')[0], ...Array(200).fill({ waiting: true })], [429])
  assert.equal((await stuck.send()).value?.status, 429)
  assert.equal(stuck.api.length, 1)
  assert.ok(stuck.leased().length < 200)
})

test('the 401 exception renews only its own id and cannot reopen a prior 429', async () => {
  const [a, b] = queue('ab')
  const d = desk([a, b, a], [429, 401, 200])
  assert.ok((await d.send()).deny)
  assert.equal(d.api.length, 2)
  const refused = desk(['t1', 't2', 't3', 't4'].map(t => lease('a', A, t)), [401, 401, 401])
  assert.ok((await refused.send()).deny)
  assert.equal(refused.api.length, 3)
})

test('a 401 names the refused token and goes out again on the one that replaced it', async () => {
  const d = desk([lease('a', A, 'tok-a1'), lease('a', A, 'tok-a2')], [401, 200])
  const res = await d.send()
  assert.equal(res.value?.status, 200)
  assert.deepEqual(d.api.map(r => r.authorization), ['Bearer tok-a1', 'Bearer tok-a2'])
  assert.deepEqual(d.outcomes().map(o => [o.status, o.gen ?? null]), [[401, 'g-tok-a1'], [200, null]])
  assert.deepEqual(d.leased()[1].refused, { id: 'a', gen: 'g-tok-a1' })
})

test('no Desktop sign-in after a leased 401, including when the original lease has expired', async () => {
  const d = desk([lease('a', A, 'tok-a'), { active: false }], [401])
  assert.ok((await d.send()).deny)
  assert.deepEqual(d.api.map(r => r.authorization), ['Bearer tok-a'])
  const blocked = desk([{ active: false, blocked: true }], [])
  assert.ok((await blocked.send()).deny)
  assert.equal(blocked.api.length, 0)
  const off = desk([{ active: false }], [200])
  assert.equal((await off.send()).value?.status, 200)
  assert.deepEqual(off.api.map(r => r.authorization), ['Bearer desk'])
})

test('a request that is stopped says why in the words AuthBaton gives, or in its own', async () => {
  const message = 'b 需要重新登录。'
  const first = desk([{ active: false, blocked: true, message }], [])
  assert.equal((await first.send()).deny, message)
  const after401 = desk([lease('b', B, 'tok-b'), { active: false, blocked: true, message }], [401])
  assert.equal((await after401.send()).deny, message)
  assert.equal(after401.api.length, 1)
  const afterWait = desk([{ waiting: true }, { active: false, blocked: true, message }], [])
  assert.equal((await afterWait.send()).deny, message)
  const older = desk([{ active: false, blocked: true }], [])
  assert.match((await older.send()).deny!, /请求没有完成/)
  // The same token again is no way on, and carries no reason.
  const same = desk([lease('b', B, 'tok-b'), lease('b', B, 'tok-b')], [401])
  assert.match((await same.send()).deny!, /请求没有完成/)
})

test('exhausted retries never submit a fourth request with Desktop credentials', async () => {
  const d = desk([lease('a', A, 'a1', { has_fallback: true }), lease('b', B, 'b1'), lease('b', B, 'b2')], [429, 401, 401])
  assert.ok((await d.send()).deny)
  assert.deepEqual(d.api.map(r => r.authorization), ['Bearer a1', 'Bearer b1', 'Bearer b2'])
})

test('only the top-level metadata.user_id changes, byte for byte elsewhere', async () => {
  const head = '{"messages":[{"role":"user","content":"x","metadata":{"user_id":"' + UID(A) + '"}}],\n "model" : "claude-x",'
  const tail = ',"system":[{"type":"text","text":"\\"metadata\\":","cache_control":{"type":"ephemeral"}}]}'
  const d = desk([lease('b', B, 'tok-b')], [200])
  await d.send(head + '"metadata":{"other":[1,{"user_id":"no"}],"user_id":"' + UID(A) + '"}' + tail)
  assert.equal(d.api[0].body, head + '"metadata":{"other":[1,{"user_id":"no"}],"user_id":"' + UID(B) + '"}' + tail)
  assert.equal(d.leased()[0].model, 'claude-x')
})

test('a user_id written as JSON has its account_uuid replaced', async () => {
  const uid = JSON.stringify({ device_id: 'd', account_uuid: A, session_id: 's' })
  const d = desk([lease('b', B, 'tok-b')], [200])
  await d.send(JSON.stringify({ metadata: { user_id: uid }, model: 'claude-x' }))
  assert.equal(JSON.parse(JSON.parse(d.api[0].body).metadata.user_id).account_uuid, B)
})

test('the model is read from the top level only', async () => {
  const d = desk([lease('a', A, 'tok-a')], [200])
  await d.send('{"messages":[{"model":"inner"}],"model":"claude-x","metadata":{}}')
  assert.equal(d.leased()[0].model, 'claude-x')
})

test('nothing changes outside the Code tab', async () => {
  const env = { CLAUDE_CODE_ENTRYPOINT: 'cli' }
  let hook: Hook | undefined
  register(((name: string, fn: Hook) => { if (name === 'http.fetch') hook = fn }) as never)
  const seen: string[] = []
  const next = Object.assign(async (e: { init: { headers: Record<string, string> } }) => {
    seen.push(e.init.headers.authorization)
    return { value: { status: 200, headers: {} } }
  }, { origin: { plugin: 'engine' } })
  const $ = { env: { get: async (k: string) => (env as Record<string, string>)[k] }, http: { fetch: async () => { throw new Error('no socket call expected') } } }
  await hook!($, { url: 'https://api.anthropic.com/v1/messages', init: { method: 'POST', headers: { authorization: 'Bearer desk' }, body: '{}' } }, next)
  assert.deepEqual(seen, ['Bearer desk'])
})

// A terminal session: its own request goes out untouched, to an API that answers with `statuses`
// in turn. AuthBaton's socket answers once `answer` is called.
function terminal(entry: string | undefined, statuses: Answer[], reachable = true, moves?: boolean) {
  let hook: Hook | undefined
  register(((name: string, fn: Hook) => {
    if (name === 'http.fetch') hook = fn
  }) as never)
  const order: string[] = []
  const socket: { url: string; socketPath: string; body: unknown }[] = []
  const api: { authorization: string; body: string }[] = []
  const replies: unknown[] = []
  let settled: () => void = () => {}
  const env: Record<string, string | undefined> = { CLAUDE_CODE_ENTRYPOINT: entry, HOME: '/Users/someone' }
  const $ = {
    env: { get: async (key: string) => env[key] },
    http: {
      fetch: async (url: string, init: { socketPath: string; body: string }) => {
        order.push('told')
        socket.push({ url, socketPath: init.socketPath, body: JSON.parse(init.body) })
        if (!reachable) throw new Error('connect ENOENT')
        await new Promise<void>(resolve => { settled = resolve })
        order.push('answered')
        return { ok: true, status: 200, text: JSON.stringify({ settled: true, moves }) }
      },
    },
  }
  const next = Object.assign(
    async (e: { init: { headers: Record<string, string>; body: string } }) => {
      order.push('sent')
      api.push({ authorization: e.init.headers.authorization, body: e.init.body })
      const reply = { value: answer(statuses.shift() ?? 200) }
      replies.push(reply)
      return reply
    },
    { origin: { plugin: 'engine' } },
  )
  const body = JSON.stringify({ model: 'claude-x', metadata: { user_id: UID(A) } })
  const send = (path = '/v1/messages?beta=true') =>
    hook!($, { url: `https://api.anthropic.com${path}`, init: { method: 'POST', headers: { authorization: 'Bearer own' }, body } }, next)
  return { send, order, socket, api, replies, body, answer: () => settled() }
}
const settle = () => new Promise(resolve => setTimeout(resolve, 20))

for (const entry of ['cli', 'sdk-cli']) {
  test(`a 401 in a terminal session (${entry}) goes back only once AuthBaton has answered`, async () => {
    const t = terminal(entry, [401])
    let back: Awaited<ReturnType<Hook>> | undefined
    const pending = t.send().then(res => { back = res })
    await settle()
    assert.deepEqual(t.order, ['sent', 'told'])
    assert.equal(back, undefined, 'handed back before AuthBaton answered')
    t.answer()
    await pending
    // The very response the API gave, and the request as Claude Code wrote it.
    assert.equal(back, t.replies[0])
    assert.equal(back?.value?.status, 401)
    assert.deepEqual(t.api, [{ authorization: 'Bearer own', body: t.body }])
    // AuthBaton is told which kind of session, and nothing of the request.
    assert.deepEqual(t.socket, [{
      url: 'http://authbaton/v1/refused',
      socketPath: '/Users/someone/Library/Application Support/AuthManager/claude-desktop-relay.sock',
      body: { entry },
    }])
  })
}

test('a terminal request that is served tells AuthBaton nothing', async () => {
  const t = terminal('cli', [200])
  const res = await t.send()
  assert.equal(res.value?.status, 200)
  assert.deepEqual(t.order, ['sent'])
})

test('with AuthBaton not running a terminal 401 goes back at once', async () => {
  const t = terminal('cli', [401], false)
  const res = await t.send()
  assert.equal(res, t.replies[0])
  assert.deepEqual(t.order, ['sent', 'told'])
})

test('a 401 in any other kind of session is not held', async () => {
  for (const entry of ['sdk-ts', 'claude-vscode', undefined]) {
    const t = terminal(entry, [401])
    const res = await t.send()
    assert.equal(res.value?.status, 401)
    assert.deepEqual(t.order, ['sent'])
  }
})

// The changelog of Claude Code 2.1.352 asks to match the /v1/messages prefix and lists no paths. The
// 2.1.358 program holds two for model requests: this one, with a message id in it, and
// evaluate_safeguards.
const UNDER = '/v1/messages/threads/msg_1/messages?beta=true'

test('a model request under /v1/messages/ goes out on the selected account, and only its kind is told', async () => {
  for (const [path, kind] of [
    ['/v1/messages?beta=true', 'messages'], [UNDER, 'thread'], ['/v1/messages/evaluate_safeguards?beta=true', 'other'],
  ]) {
    const d = desk([lease('b', B, 'tok-b')], [200])
    await d.send(undefined, path)
    assert.equal(d.api[0].authorization, 'Bearer tok-b', path)
    assert.equal(JSON.parse(d.api[0].body).metadata.user_id, UID(B), path)
    assert.deepEqual(d.outcomes().map(o => [o.id, o.status, o.kind]), [['b', 200, kind]])
    assert.ok(!JSON.stringify([d.leased(), d.outcomes()]).includes('msg_1'), path)
  }
})

test('a 429 under /v1/messages/ moves to the next account', async () => {
  const d = desk([lease('a', A, 'tok-a', { has_fallback: true }), lease('b', B, 'tok-b')], [429, 200])
  const res = await d.send(undefined, UNDER)
  assert.equal(res.value?.status, 200)
  assert.deepEqual(d.api.map(a => a.authorization), ['Bearer tok-a', 'Bearer tok-b'])
})

test('a 404 under /v1/messages/ goes back to Claude Code as it came', async () => {
  const d = desk([lease('b', B, 'tok-b')], [404])
  const res = await d.send(undefined, UNDER)
  assert.equal(res.value?.status, 404)
  assert.deepEqual(d.api.map(a => a.authorization), ['Bearer tok-b'])
})

test('token counting, batches and other paths are left alone', async () => {
  for (const path of [
    '/v1/messages/count_tokens?beta=true', '/v1/messages/batches', '/v1/messages/batches/b_1/results', '/v1/messages_other',
  ]) {
    const d = desk([lease('b', B, 'tok-b')], [200])
    await d.send(undefined, path)
    assert.deepEqual(d.api.map(a => a.authorization), ['Bearer desk'], path)
    assert.equal(d.leased().length, 0, path)
  }
})

test('a terminal 401 under /v1/messages/ is told to AuthBaton', async () => {
  const t = terminal('cli', [401], false)
  const res = await t.send(UNDER)
  assert.equal(res, t.replies[0])
  assert.deepEqual(t.order, ['sent', 'told'])
})

// 12-29: once its quota was used up an account went on answering for a while, with a 200 that says
// so; Claude Code told the model to wrap up, although another account could carry the session on.
const LIMIT = 'anthropic-ratelimit-unified-'
const PLAIN = { [LIMIT + 'status']: 'allowed', [LIMIT + '5h-utilization']: '1.0', [LIMIT + '7d-utilization']: '0.5', 'request-id': 'req_1' }
const graced = (used = '0.2', status = 200) => ({
  status,
  headers: { ...PLAIN, [LIMIT + 'grace-status']: 'active', [LIMIT + 'grace-5h-utilization']: used, [LIMIT + 'grace-7d-utilization']: '0.0' },
})

test('an answer out of the grace says so only when no account can go on', async () => {
  for (const moves of [true, false, undefined]) {
    const given = graced()
    const d = desk([lease('a', A, 'tok-a', { has_fallback: true })], [given], { moves })
    const res = await d.send()
    // Nothing but those headers is left out, and the body still streams from the engine.
    assert.deepEqual(res.value, answer(moves ? { status: 200, headers: PLAIN } : given))
    assert.equal(d.api.length, 1)
    assert.deepEqual(d.outcomes().map(o => [o.id, o.status, o.grace, o.rl_5h]), [['a', 200, true, 1]])
  }
})

test('an account taken over from tells of its own grace as well', async () => {
  const d = desk([...queue('ab')], [429, graced()], { promoted: true, moves: false })
  const res = await d.send()
  assert.ok(res.value?.headers?.[LIMIT + 'grace-5h-utilization'])
  assert.deepEqual(d.outcomes().map(o => [o.id, o.grace ?? false]), [['a', false], ['b', true]])
  assert.equal(d.notices.length, 1)
})

test('what is no grace to Claude Code is reported as none', async () => {
  for (const plain of [graced('0.0'), graced('0.2', 400), { status: 200, headers: { ...PLAIN, [LIMIT + 'grace-status']: 'active' } }]) {
    const d = desk([lease('a', A, 'tok-a')], [plain], { moves: true })
    assert.deepEqual((await d.send()).value, answer(plain))
    assert.equal(d.outcomes()[0].grace, undefined)
    const t = terminal('cli', [plain], true, true)
    assert.equal(await t.send(), t.replies[0])
    assert.deepEqual(t.order, ['sent'])
  }
})

test('a terminal session is kept from the grace only once AuthBaton says the login moves', async () => {
  for (const entry of ['cli', 'sdk-cli']) {
    for (const moves of [true, false]) {
      const given = graced()
      const t = terminal(entry, [given], true, moves)
      const pending = t.send()
      await settle()
      assert.deepEqual(t.order, ['sent', 'told'])
      t.answer()
      const res = await pending
      assert.deepEqual(res.value, answer(moves ? { status: 200, headers: PLAIN } : given))
      // The request as Claude Code wrote it, and nothing of it or of the account told.
      assert.deepEqual(t.api, [{ authorization: 'Bearer own', body: t.body }])
      assert.deepEqual(t.socket.map(s => [s.url, s.body]), [['http://authbaton/v1/grace', { entry }]])
    }
  }
  const gone = terminal('cli', [graced()], false)
  assert.equal(await gone.send(), gone.replies[0])
  const other = terminal('claude-vscode', [graced()], true, true)
  assert.equal(await other.send(), other.replies[0])
  assert.deepEqual(other.order, ['sent'])
})
