import type { EngineInterface, HttpInit, HttpResponse, Register } from 'claude-code'

// AuthBaton local Unix socket for Claude Desktop Code tab seamless same-Team account switching.
// Requests stay on Claude Desktop's own built-in Bun engine (native TLS/HTTP/proxy stack):
// this mod only leases a short-lived same-Team access token over AuthBaton's 0600 local socket,
// swaps Authorization + metadata.user_id.account_uuid in place, and retries a 429 on eligible
// accounts within one deadline. An inactive relay leaves the original Desktop request alone.
// A 401 on a leased token never reaches Claude Desktop (it would expire its own sign-in and end the
// turn): retry on a renewed token or an eligible same-Team queue member. With neither, do not
// send the user's request on a different, unselected Desktop login: it stops, and says why in
// AuthBaton's words.
//
// A terminal session follows the default login, which AuthBaton may keep as an access-only copy of
// a login that is renewed elsewhere. A renewal refuses the earlier access at once, and Claude Code
// reads the login again after a 401 and sends the request once more, within a second. So a 401 in
// a terminal session is told to AuthBaton, which answers once the stored login is the one in
// force; then the 401 goes back as it came. Nothing of the request is changed there, and no
// credential passes through this mod.
//
// Once an account's quota is used up the API may go on answering for a short while, a grace, and
// says so in headers of a 200. Claude Code then tells the model to wrap up, and the session stops
// although another account could carry it on (12-29); the note is not taken back within the turn,
// so moving the next request is too late. In both kinds of session AuthBaton is asked whether there
// is an account to go on with. Only if there is are those headers, and nothing else of the
// response, left out; with none the session is told, as without this mod.
const DESKTOP = 'claude-desktop'
const TERMINALS = ['cli', 'sdk-cli']
const SOCKET_SUFFIX = '/Library/Application Support/AuthManager/claude-desktop-relay.sock'
const FAILOVER_MS = 10_000
const MAX_AUTH_RETRIES = 2
const REDACTED = '[redacted]'
const GRACE = 'anthropic-ratelimit-unified-grace-'
// For a stop AuthBaton gives no reason for: it went away meanwhile, or the time ran out.
const STOPPED = '暂时拿不到可用的 Claude 登录，请求没有完成。请稍后重试，或在 AuthBaton 换到别的账号。'

type LeaseReply = {
  active?: boolean
  blocked?: boolean
  id?: string
  label?: string
  account_uuid?: string
  access_token?: string
  has_fallback?: boolean
  probe?: number
  waiting?: boolean
  gen?: string
  message?: string
}

type SwapState = {
  entry: string | undefined | null
  socketPath: string | null
  stripRedacted: boolean | null
  statusShown: boolean
}

function getHeader(
  headers: Readonly<Record<string, string>> | undefined,
  name: string,
): string | undefined {
  if (!headers) {
    return undefined
  }
  const target = name.toLowerCase()
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === target) {
      return v
    }
  }
  return undefined
}

function parseFloatHeader(
  headers: Readonly<Record<string, string>> | undefined,
  name: string,
): number | undefined {
  const raw = getHeader(headers, name)
  if (raw === undefined) {
    return undefined
  }
  const parsed = Number.parseFloat(raw)
  return Number.isFinite(parsed) ? parsed : undefined
}

// An answer out of the grace. Claude Code goes by either number being above 0, whatever the
// windows' own utilization says, and not by `grace-status`.
function inGrace(value: HttpResponse | undefined): boolean {
  return (
    value !== undefined &&
    value.status >= 200 &&
    value.status < 300 &&
    ['5h', '7d'].some(w => (parseFloatHeader(value.headers, `${GRACE}${w}-utilization`) ?? 0) > 0)
  )
}

// The same response, its body still streaming from the engine, without the headers of the grace.
function withoutGrace(value: HttpResponse): { value: HttpResponse } {
  const kept = Object.entries(value.headers).filter(([k]) => !k.toLowerCase().startsWith(GRACE))
  return { value: { ...value, headers: Object.fromEntries(kept) } }
}

// The kind of model request, or undefined for a request to leave alone. Model requests go to
// /v1/messages (including ?beta=true) and, since Claude Code 2.1.352, some go to paths under it.
// count_tokens and batches are under it too and are left alone. AuthBaton is told the kind and
// never the path, which can hold a message id.
function requestKind(rawUrl: string): 'messages' | 'thread' | 'other' | undefined {
  let path: string
  try {
    path = new URL(rawUrl).pathname
  } catch {
    return undefined
  }
  if (path === '/v1/messages') {
    return 'messages'
  }
  if (!path.startsWith('/v1/messages/') || /^\/v1\/messages\/(count_tokens|batches)(\/|$)/.test(path)) {
    return undefined
  }
  return path.startsWith('/v1/messages/threads/') ? 'thread' : 'other'
}

function skipWs(text: string, i: number): number {
  while (i < text.length) {
    const c = text.charCodeAt(i)
    if (c === 32 || c === 9 || c === 13 || c === 10) {
      i += 1
    } else {
      break
    }
  }
  return i
}

function scanJsonString(text: string, start: number): [number, number] | undefined {
  if (start >= text.length || text.charCodeAt(start) !== 34) {
    return undefined
  }
  let i = start + 1
  while (i < text.length) {
    const c = text.charCodeAt(i)
    if (c === 92) {
      i += 2
    } else if (c === 34) {
      return [start, i + 1]
    } else {
      i += 1
    }
  }
  return undefined
}

function skipJsonValue(text: string, start: number): number | undefined {
  const i = skipWs(text, start)
  if (i >= text.length) {
    return undefined
  }
  const first = text.charCodeAt(i)
  if (first === 34) {
    const span = scanJsonString(text, i)
    return span ? span[1] : undefined
  }
  if (first === 123 || first === 91) {
    let pos = i
    let depth = 0
    while (pos < text.length) {
      const c = text.charCodeAt(pos)
      if (c === 34) {
        const span = scanJsonString(text, pos)
        if (!span) {
          return undefined
        }
        pos = span[1]
      } else if (c === 123 || c === 91) {
        depth += 1
        pos += 1
      } else if (c === 125 || c === 93) {
        depth -= 1
        pos += 1
        if (depth === 0) {
          return pos
        }
      } else {
        pos += 1
      }
    }
    return undefined
  }
  let pos = i
  while (pos < text.length) {
    const c = text.charCodeAt(pos)
    if (
      c === 44 ||
      c === 125 ||
      c === 93 ||
      c === 32 ||
      c === 9 ||
      c === 13 ||
      c === 10
    ) {
      break
    }
    pos += 1
  }
  return pos > i ? pos : undefined
}

// Start of the value of `key` among the members of the JSON object at `start`.
function findMemberValue(text: string, start: number, key: string): number | undefined {
  let i = skipWs(text, start)
  if (i >= text.length || text.charCodeAt(i) !== 123) {
    return undefined
  }
  i = skipWs(text, i + 1)
  while (i < text.length) {
    if (text.charCodeAt(i) === 125) {
      return undefined
    }
    const keySpan = scanJsonString(text, i)
    if (!keySpan) {
      return undefined
    }
    let name: string
    try {
      name = JSON.parse(text.slice(keySpan[0], keySpan[1])) as string
    } catch {
      return undefined
    }
    i = skipWs(text, keySpan[1])
    if (i >= text.length || text.charCodeAt(i) !== 58) {
      return undefined
    }
    i = skipWs(text, i + 1)
    if (name === key) {
      return i
    }
    const nextPos = skipJsonValue(text, i)
    if (nextPos === undefined) {
      return undefined
    }
    i = skipWs(text, nextPos)
    if (i < text.length && text.charCodeAt(i) === 44) {
      i = skipWs(text, i + 1)
    } else {
      return undefined
    }
  }
  return undefined
}

function findStringFieldInObject(
  text: string,
  start: number,
  targetKey: string,
): [number, number] | undefined {
  const at = findMemberValue(text, start, targetKey)
  return at === undefined ? undefined : scanJsonString(text, at)
}

// Finds exact [start, end) span of top-level root["metadata"]["user_id"] JSON string literal.
function findMetadataUserIdSpan(text: string): [number, number] | undefined {
  const at = findMemberValue(text, 0, 'metadata')
  return at === undefined ? undefined : findStringFieldInObject(text, at, 'user_id')
}

function extractModel(body: HttpInit['body']): string | undefined {
  if (typeof body !== 'string') {
    return undefined
  }
  const span = findStringFieldInObject(body, 0, 'model')
  if (!span) {
    return undefined
  }
  try {
    const parsed = JSON.parse(body.slice(span[0], span[1])) as unknown
    return typeof parsed === 'string' && parsed.length <= 128 ? parsed : undefined
  } catch {
    return undefined
  }
}

// Rewrites only top-level metadata.user_id.account_uuid in place, keeping thinking blocks,
// signatures, system/tools, and cache_control byte-for-byte intact.
function rewriteMetadataUserId(
  body: HttpInit['body'],
  targetAccountUuid: string,
): { body: HttpInit['body']; rewritten: boolean } {
  if (typeof body !== 'string' || !targetAccountUuid) {
    return { body, rewritten: false }
  }
  const span = findMetadataUserIdSpan(body)
  if (!span) {
    return { body, rewritten: false }
  }
  let userId: string
  try {
    const parsed = JSON.parse(body.slice(span[0], span[1])) as unknown
    if (typeof parsed !== 'string') {
      return { body, rewritten: false }
    }
    userId = parsed
  } catch {
    return { body, rewritten: false }
  }

  let updated: string | undefined
  if (userId.trimStart().startsWith('{')) {
    try {
      const uidObj = JSON.parse(userId) as Record<string, unknown>
      if (typeof uidObj.account_uuid === 'string' && uidObj.account_uuid !== targetAccountUuid) {
        uidObj.account_uuid = targetAccountUuid
        updated = JSON.stringify(uidObj)
      }
    } catch {
      return { body, rewritten: false }
    }
  } else {
    const acctIdx = userId.indexOf('_account_')
    if (acctIdx >= 0) {
      const afterAcct = acctIdx + '_account_'.length
      const sessIdx = userId.indexOf('_session_', afterAcct)
      if (sessIdx >= 0) {
        const current = userId.slice(afterAcct, sessIdx)
        if (current !== targetAccountUuid) {
          updated = `${userId.slice(0, afterAcct)}${targetAccountUuid}${userId.slice(sessIdx)}`
        }
      }
    }
  }

  if (updated === undefined) {
    return { body, rewritten: false }
  }
  const newLiteral = JSON.stringify(updated)
  return {
    body: body.slice(0, span[0]) + newLiteral + body.slice(span[1]),
    rewritten: true,
  }
}

function buildSwappedHeaders(
  headers: Readonly<Record<string, string>> | undefined,
  accessToken: string,
  stripRedacted: boolean,
): Record<string, string> {
  const out: Record<string, string> = {}
  if (headers) {
    for (const [k, v] of Object.entries(headers)) {
      const lower = k.toLowerCase()
      if (lower === 'authorization' || lower === 'x-api-key') {
        continue
      }
      if (stripRedacted && v === REDACTED) {
        continue
      }
      out[k] = v
    }
  }
  out['authorization'] = `Bearer ${accessToken}`
  return out
}

async function resolveEntry(state: SwapState, $: EngineInterface): Promise<string | undefined> {
  if (state.entry === null) {
    state.entry = await $.env.get('CLAUDE_CODE_ENTRYPOINT')
  }
  return state.entry
}

async function resolveSocket(state: SwapState, $: EngineInterface): Promise<string | undefined> {
  if (state.socketPath === null) {
    const home = await $.env.get('HOME')
    state.socketPath = home ? `${home}${SOCKET_SUFFIX}` : ''
  }
  return state.socketPath || undefined
}

async function resolveStripRedacted(state: SwapState, $: EngineInterface): Promise<boolean> {
  if (state.stripRedacted === null) {
    const flag = await $.env.get('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC')
    state.stripRedacted = flag === '1' || flag === 'true'
  }
  return state.stripRedacted
}

function setStatus(state: SwapState, $: EngineInterface, label?: string) {
  if (label) {
    $.ui.status(`当前账号：${label}`)
    state.statusShown = true
  } else if (state.statusShown) {
    $.ui.status(undefined)
    state.statusShown = false
  }
}

async function readLease(
  $: EngineInterface,
  socketPath: string,
  exclude: string[],
  model?: string,
  refused?: { id: string; gen?: string },
  remainingMs?: number,
): Promise<LeaseReply | undefined> {
  try {
    const res = await $.http.fetch('http://authbaton/v1/lease', {
      method: 'POST',
      socketPath,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ exclude, model, refused, coordinate: true, remaining_ms: remainingMs }),
    })
    if (!res.ok) {
      return undefined
    }
    return JSON.parse(res.text) as LeaseReply
  } catch {
    return undefined
  }
}

async function reportOutcome(
  $: EngineInterface,
  socketPath: string,
  payload: Record<string, unknown>,
): Promise<{ promoted?: boolean; moves?: boolean } | undefined> {
  try {
    const res = await $.http.fetch('http://authbaton/v1/outcome', {
      method: 'POST',
      socketPath,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    })
    if (res.ok) return JSON.parse(res.text)
  } catch {
    // Non-fatal: AuthBaton may have stopped while the turn was running.
  }
}

// Tells AuthBaton that a terminal request was refused; it answers once the default login in the
// native store has been brought up to date, a second or two, and in 15 seconds whatever happens.
async function reportRefused(
  $: EngineInterface,
  socketPath: string | undefined,
  entry: string,
): Promise<void> {
  if (!socketPath) {
    return
  }
  try {
    await $.http.fetch('http://authbaton/v1/refused', {
      method: 'POST',
      socketPath,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ entry }),
    })
  } catch {
    // AuthBaton is not running: the 401 goes back at once.
  }
}

// Tells AuthBaton that a terminal request was answered out of the grace, and asks whether the
// default login moves to an account with quota left. It has that account's quota queried first; a
// second or two, and 15 seconds at most. False when it does not, or AuthBaton is not running.
async function asksToMove(
  $: EngineInterface,
  socketPath: string | undefined,
  entry: string,
): Promise<boolean> {
  if (!socketPath) {
    return false
  }
  try {
    const res = await $.http.fetch('http://authbaton/v1/grace', {
      method: 'POST',
      socketPath,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ entry }),
    })
    return res.ok && JSON.parse(res.text).moves === true
  } catch {
    return false
  }
}

function stop(reply?: LeaseReply): { deny: string } {
  return { deny: reply?.message || STOPPED }
}

export const register: Register = on => {
  const state: SwapState = {
    entry: null,
    socketPath: null,
    stripRedacted: null,
    statusShown: false,
  }

  on('http.fetch', async ($, e, next) => {
    if (next.origin.plugin !== 'engine') {
      return next(e)
    }
    if ((e.init?.method ?? 'GET').toUpperCase() !== 'POST') {
      return next(e)
    }
    const kind = requestKind(e.url)
    if (!kind) {
      return next(e)
    }
    const entry = await resolveEntry(state, $)
    if (entry !== DESKTOP) {
      const res = await next(e)
      const value = 'value' in res ? res.value : undefined
      if (value === undefined || entry === undefined || !TERMINALS.includes(entry)) {
        return res
      }
      if (value.status === 401) {
        await reportRefused($, await resolveSocket(state, $), entry)
      } else if (inGrace(value) && (await asksToMove($, await resolveSocket(state, $), entry))) {
        return withoutGrace(value)
      }
      return res
    }
    const socketPath = await resolveSocket(state, $)
    if (!socketPath) {
      return next(e)
    }

    const model = extractModel(e.init?.body)
    const tried: string[] = []
    let deadline: number | undefined
    const canRetry = async () =>
      !next.signal?.aborted && (deadline === undefined || (await $.clock.now()) < deadline)
    // Wait outside the socket so other sessions can always report the result of a probe.
    // Once a managed handoff has started, a lost broker must not expose Desktop's login.
    const fetchLease = async (
      exclude: string[],
      refused?: { id: string; gen?: string },
    ): Promise<LeaseReply | undefined> => {
      const read = async () => {
        const remaining = deadline === undefined ? undefined : Math.max(0, deadline - (await $.clock.now()))
        return readLease($, socketPath, exclude, model, refused, remaining)
      }
      let reply = await read()
      if (!reply?.waiting) return reply
      deadline ??= (await $.clock.now()) + FAILOVER_MS
      while (reply?.waiting && (await canRetry()) && (next.budget?.remainingMs ?? Infinity) > 100) {
        try {
          await $.clock.sleep(60, { signal: next.signal })
        } catch {
          break
        }
        if (!(await canRetry())) break
        reply = await read()
      }
      return reply?.active && (await canRetry()) ? reply : { blocked: true, message: reply?.message }
    }
    const firstLease = await fetchLease(tried)
    if (firstLease?.blocked) {
      setStatus(state, $, undefined)
      return stop(firstLease)
    }
    if (!firstLease?.active || !firstLease.id || !firstLease.access_token || !firstLease.account_uuid) {
      setStatus(state, $, undefined)
      return next(e)
    }

    const stripRedacted = await resolveStripRedacted(state, $)
    let lease: LeaseReply = firstLease
    const firstLabel = firstLease.label || '当前账号'
    let leftRefused = false
    let authRetries = 0

    for (;;) {
      const accountId = lease.id!
      const label = lease.label || '当前账号'
      const switched = accountId !== firstLease.id
      if (!tried.includes(accountId)) {
        tried.push(accountId)
      }
      setStatus(state, $, label)

      const { body: nextBody, rewritten } = rewriteMetadataUserId(e.init?.body, lease.account_uuid!)
      const headers = buildSwappedHeaders(e.init?.headers, lease.access_token!, stripRedacted)
      const started = await $.clock.now()
      const res = await next({
        url: e.url,
        init: {
          ...e.init,
          headers,
          body: nextBody,
        },
      })
      const finished = await $.clock.now()
      const elapsedMs = Math.max(0, finished - started)
      const value = 'value' in res ? res.value : undefined
      const status = value?.status ?? 0
      const rlStatus = getHeader(value?.headers, 'anthropic-ratelimit-unified-status')
      const rl5h = parseFloatHeader(value?.headers, 'anthropic-ratelimit-unified-5h-utilization')
      const rl7d = parseFloatHeader(value?.headers, 'anthropic-ratelimit-unified-7d-utilization')
      const grace = inGrace(value)
      const outcome = reportOutcome($, socketPath, {
        id: accountId,
        status,
        kind,
        model,
        ms: elapsedMs,
        uid_rewritten: rewritten,
        switched,
        switched_from: switched ? firstLabel : undefined,
        probe: lease.probe,
        gen: status === 401 ? lease.gen : undefined,
        rl_status: rlStatus,
        rl_5h: rl5h,
        rl_7d: rl7d,
        grace: grace || undefined,
      })

      // The API refused this token: the login was renewed (its earlier token stops working at
      // once) or is no longer good. AuthBaton is told, and the next lease names the refused one:
      // it brings the token that replaced it (AuthBaton waits for that), or another account.
      if (status === 401) {
        await outcome
        let again: LeaseReply | undefined
        if (authRetries < MAX_AUTH_RETRIES && (await canRetry())) {
          authRetries += 1
          again = await fetchLease(
            tried.filter(id => id !== accountId),
            { id: accountId, gen: lease.gen },
          )
          if (
            again?.active &&
            again.id &&
            again.access_token &&
            again.account_uuid &&
            again.access_token !== lease.access_token &&
            (again.id === accountId || !tried.includes(again.id)) &&
            (await canRetry())
          ) {
            leftRefused = leftRefused || again.id !== accountId
            lease = again
            continue
          }
        }
        setStatus(state, $, undefined)
        return stop(again)
      }

      // One clock for the whole chain, including the time spent on other accounts and probes.
      // Only a 401 renewal may reuse an id. Never interrupt a response already in progress.
      if (status === 429) {
        deadline ??= finished + FAILOVER_MS
        await outcome
        if (!lease.has_fallback || !(await canRetry())) return res
        const fallback = await fetchLease(tried)
        if (
          fallback?.active && fallback.id && !tried.includes(fallback.id) &&
          fallback.access_token && fallback.account_uuid && (await canRetry())
        ) {
          lease = fallback
          continue
        }
        return res
      }

      if (switched || lease.probe !== undefined) {
        // One notice per actual handoff, even when several sessions reach the same destination.
        // An older broker does not return the promotion flag.
        const promoted = (await outcome)?.promoted
        if ((promoted ?? switched) && status >= 200 && status < 300) {
          $.ui.toast(
            leftRefused
              ? `原账号暂时用不了，已无感切到 ${label}，对话继续`
              : `原账号额度已满，已无感切到 ${label}，对话继续`,
          )
        }
      }
      if (grace && value !== undefined && (await outcome)?.moves) {
        return withoutGrace(value)
      }
      return res
    }
  })
}
