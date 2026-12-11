// The extension's service worker under node, against a fake Chrome (cookie jar, tabs, native port)
// and a fake claude.ai. Synthetic cookies only.
// node --test integrations/chrome-sync/test-background.ts
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { test } from 'node:test'

type Cookie = { name: string; value: string; domain: string; path: string; secure: boolean; hostOnly: boolean; storeId?: string }
const tick = () => new Promise(resolve => setTimeout(resolve, 1))
let instance = 0

// Who claude.ai says is signed in follows the sessionKey cookie.
const ACCOUNTS: Record<string, string> = { 'key-x': 'uuid-x', 'key-y': 'uuid-y' }

async function chrome(options: { fetch?: (url: string, init: RequestInit) => Promise<Response> } = {}) {
  const jar = new Map<string, Cookie>()
  const posted: Record<string, unknown>[] = []
  const listeners: ((msg: unknown) => void)[] = []
  const fetches: RequestInit[] = []
  const noop = { addListener: () => {} }
  ;(globalThis as Record<string, unknown>).chrome = {
    runtime: {
      getManifest: () => ({ version: 'test' }),
      id: 'ext',
      lastError: undefined,
      onStartup: noop, onInstalled: noop, onMessage: noop,
      connectNative: () => ({
        postMessage: (m: Record<string, unknown>) => posted.push(m),
        disconnect: () => {},
        onMessage: { addListener: (fn: (msg: unknown) => void) => listeners.push(fn) },
        onDisconnect: noop,
      }),
    },
    alarms: { create: () => {}, onAlarm: noop },
    cookies: {
      getAll: async () => { await tick(); return [...jar.values()] },
      set: async (d: Cookie & { url: string }) => { await tick(); jar.set(d.name, { ...d, domain: d.domain ?? 'claude.ai', hostOnly: !d.domain }) },
      remove: async (d: { name: string }) => { await tick(); jar.delete(d.name) },
      onChanged: noop,
    },
    storage: { session: { set: async () => {}, get: async () => ({}), remove: async () => {} } },
    management: { get: async () => { throw new Error('not installed') }, setEnabled: async () => {} },
    browsingData: { remove: async () => {} },
    tabs: { query: async () => [], reload: async () => {}, update: async () => {}, create: async () => {}, remove: async () => {}, onUpdated: noop },
  }
  ;(globalThis as Record<string, unknown>).fetch = async (url: string, init: RequestInit) => {
    fetches.push(init)
    if (options.fetch) return options.fetch(url, init)
    await tick()
    const uuid = ACCOUNTS[jar.get('sessionKey')?.value ?? '']
    const body = uuid ? { account: { uuid, email_address: uuid + '@example.invalid', memberships: [] } } : {}
    return new Response(JSON.stringify(body), { status: 200 })
  }
  // A fresh service worker each time: the file is evaluated as a new module.
  const source = await readFile(new URL('./background.js', import.meta.url), 'utf8')
  await import('data:text/javascript,' + encodeURIComponent(source + '\n// ' + instance++))
  await tick()
  const send = (msg: Record<string, unknown>) => listeners.forEach(fn => fn(msg))
  const results = async (type: string, n: number) => {
    for (let i = 0; i < 2000 && posted.filter(m => m.type === type).length < n; i++) await tick()
    return posted.filter(m => m.type === type)
  }
  return { jar, send, results, fetches }
}

const cookie = (name: string, value: string): Cookie => ({ name, value, domain: '.claude.ai', path: '/', secure: true, hostOnly: false })
const switchTo = (id: string, key: string, extra: Cookie[] = []) => ({
  type: 'switch_account', request_id: id, target_account_uuid: ACCOUNTS[key], target_org_uuid: '',
  cookies: [cookie('sessionKey', key), ...extra], reset_claude_ext: false, arm_oauth: false,
})

test('two switches sent together change cookies one after the other', async () => {
  const c = await chrome()
  c.send(switchTo('r1', 'key-x', [cookie('routingHint', 'hint-x')]))
  c.send(switchTo('r2', 'key-y'))
  const done = await c.results('switch_result', 2)
  assert.deepEqual(done.map(r => [r.request_id, r.ok]), [['r1', true], ['r2', true]])
  // The second switch removed what the first one wrote before writing its own.
  assert.deepEqual([...c.jar.values()].map(k => [k.name, k.value]), [['sessionKey', 'key-y']])
})

test('clearing for a sign-in waits for a switch in progress', async () => {
  const c = await chrome()
  c.send(switchTo('r1', 'key-x', [cookie('routingHint', 'hint-x')]))
  c.send({ type: 'clear_for_login', request_id: 'r2' })
  const switched = await c.results('switch_result', 1)
  const cleared = await c.results('clear_result', 1)
  assert.equal(switched[0].ok, true)
  assert.equal(cleared[0].ok, true)
  assert.equal(c.jar.size, 0)
})

test('a switch that cannot reach claude.ai says so, not that the session expired', async () => {
  const c = await chrome({ fetch: async () => { throw new TypeError('fetch failed') } })
  c.send(switchTo('r1', 'key-x'))
  const [result] = await c.results('switch_result', 1)
  assert.equal(result.ok, false)
  assert.equal(result.error, '没能连上 claude.ai 核对登录，请稍后再同步一次')
})

test('every claude.ai check can time out, so the queue never waits on one forever', async () => {
  const c = await chrome({
    fetch: (_url, init) => new Promise((_resolve, reject) => {
      init.signal?.addEventListener('abort', () => reject(init.signal?.reason))
    }),
  })
  assert.ok(c.fetches.every(init => init.signal instanceof AbortSignal))
  assert.ok(c.fetches.length > 0)
})
