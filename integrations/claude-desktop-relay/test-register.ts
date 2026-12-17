// The relay Mod's request hook, run with node against a fake engine, socket and API (synthetic
// tokens only). `node --test integrations/claude-desktop-relay/test-register.ts`
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { register } from './authbaton/hooks/register.ts'

type Lease = Record<string, unknown>
type Hook = (...args: unknown[]) => Promise<{ value?: { status: number }; deny?: string }>

const UID = (account: string) => `user_abc_account_${account}_session_s1`
const A = '00000000-0000-4000-8000-0000000000aa'
const B = '00000000-0000-4000-8000-0000000000bb'
const lease = (id: string, uuid: string, token: string, extra: Lease = {}): Lease => ({
  active: true, id, label: id, account_uuid: uuid, access_token: token, gen: `g-${token}`, ...extra,
})

// Claude Desktop's engine underneath: AuthBaton's socket answers with `leases` in turn, the API
// with `statuses` in turn.
function desk(leases: Lease[], statuses: number[]) {
  let hook: Hook | undefined
  register(((name: string, fn: Hook) => {
    if (name === 'http.fetch') hook = fn
  }) as never)
  const socket: { route: string; body: Record<string, unknown> }[] = []
  const api: { authorization: string; body: string }[] = []
  const env: Record<string, string> = { CLAUDE_CODE_ENTRYPOINT: 'claude-desktop', HOME: '/Users/someone' }
  const $ = {
    env: { get: async (key: string) => env[key] },
    clock: { now: async () => 0 },
    ui: { status: () => {}, toast: () => {} },
    http: {
      fetch: async (url: string, init: { body: string }) => {
        const route = new URL(url).pathname
        socket.push({ route, body: JSON.parse(init.body) })
        const reply = route === '/v1/lease' ? (leases.shift() ?? { active: false }) : { ok: true }
        return { ok: true, status: 200, text: JSON.stringify(reply) }
      },
    },
  }
  const next = Object.assign(
    async (e: { init: { headers: Record<string, string>; body: string } }) => {
      api.push({ authorization: e.init.headers.authorization, body: e.init.body })
      return { value: { status: statuses.shift() ?? 200, headers: {} } }
    },
    { origin: { plugin: 'engine' } },
  )
  const send = (body = JSON.stringify({ model: 'claude-x', metadata: { user_id: UID(A) } })) =>
    hook!($, { url: 'https://api.anthropic.com/v1/messages?beta=true', init: { method: 'POST', headers: { authorization: 'Bearer desk' }, body } }, next)
  const outcomes = () => socket.filter(c => c.route === '/v1/outcome').map(c => c.body)
  const leased = () => socket.filter(c => c.route === '/v1/lease').map(c => c.body)
  return { send, api, outcomes, leased }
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
function terminal(entry: string | undefined, statuses: number[], reachable = true) {
  let hook: Hook | undefined
  register(((name: string, fn: Hook) => {
    if (name === 'http.fetch') hook = fn
  }) as never)
  const order: string[] = []
  const socket: { url: string; socketPath: string; body: unknown }[] = []
  const api: { authorization: string; body: string }[] = []
  const replies: unknown[] = []
  let answer: () => void = () => {}
  const env: Record<string, string | undefined> = { CLAUDE_CODE_ENTRYPOINT: entry, HOME: '/Users/someone' }
  const $ = {
    env: { get: async (key: string) => env[key] },
    http: {
      fetch: async (url: string, init: { socketPath: string; body: string }) => {
        order.push('told')
        socket.push({ url, socketPath: init.socketPath, body: JSON.parse(init.body) })
        if (!reachable) throw new Error('connect ENOENT')
        await new Promise<void>(resolve => { answer = resolve })
        order.push('answered')
        return { ok: true, status: 200, text: '{"settled":true}' }
      },
    },
  }
  const next = Object.assign(
    async (e: { init: { headers: Record<string, string>; body: string } }) => {
      order.push('sent')
      api.push({ authorization: e.init.headers.authorization, body: e.init.body })
      const reply = { value: { status: statuses.shift() ?? 200, headers: {} } }
      replies.push(reply)
      return reply
    },
    { origin: { plugin: 'engine' } },
  )
  const body = JSON.stringify({ model: 'claude-x', metadata: { user_id: UID(A) } })
  const send = () =>
    hook!($, { url: 'https://api.anthropic.com/v1/messages?beta=true', init: { method: 'POST', headers: { authorization: 'Bearer own' }, body } }, next)
  return { send, order, socket, api, replies, body, answer: () => answer() }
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
