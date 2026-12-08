import { formatBytes } from './format.js'

export const methods = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']
export const protocols = ['All', 'HTTP', 'HTTPS', 'WebSocket']

const apiHost = 'api.northstar.dev'
const profile = {
  id: 'usr_8f23a1',
  name: 'Alex Morgan',
  email: 'alex@example.test',
  role: 'developer',
  workspace: { id: 'ws_acme', name: 'Acme Studio' },
  preferences: { theme: 'dark', notifications: true },
}

export const statusText = {
  101: 'Switching Protocols',
  200: 'OK',
  201: 'Created',
  204: 'No Content',
  304: 'Not Modified',
  400: 'Bad Request',
  401: 'Unauthorized',
  404: 'Not Found',
  500: 'Internal Server Error',
}

export function encodeSize(body) {
  const bytes = new TextEncoder().encode(typeof body === 'string' ? body : JSON.stringify(body ?? '')).length
  return formatBytes(bytes)
}

export function makeTiming(total, scheme, protocol) {
  const dns = Math.max(1, Math.round(total * 0.06))
  const tcp = Math.max(1, Math.round(total * 0.12))
  const tls = ['https', 'wss'].includes(scheme) ? Math.max(1, Math.round(total * 0.2)) : 0
  const download = Math.max(1, Math.round(total * 0.09))
  const wait = total - dns - tcp - tls - download
  return [
    { name: 'DNS Lookup', short: 'DNS', ms: dns, color: 'var(--timing-dns)' },
    { name: 'TCP Connect', short: 'TCP', ms: tcp, color: 'var(--timing-tcp)' },
    { name: 'TLS Handshake', short: 'TLS', ms: tls, color: 'var(--timing-tls)' },
    { name: 'Waiting (TTFB)', short: 'TTFB', ms: wait, color: 'var(--timing-wait)' },
    { name: protocol === 'WebSocket' ? 'Upgrade' : 'Download', short: 'Download', ms: download, color: 'var(--timing-download)' },
  ]
}

const samples = [
  { host: apiHost, path: '/v1/users/me', method: 'GET', status: 200, total: 142, at: '14:32:08.241', size: '1.24 KB', body: { data: profile, requestId: 'req_9e2c71' } },
  { host: apiHost, path: '/v1/projects?limit=20', method: 'GET', status: 200, total: 87, at: '14:32:08.366', size: '3.82 KB', body: { data: [{ id: 'proj_0182', name: 'Studio App', archived: false }, { id: 'proj_0184', name: 'Developer Portal', archived: false }], pagination: { limit: 20, cursor: null } } },
  { host: 'auth.northstar.dev', path: '/oauth/token', method: 'POST', status: 200, total: 213, at: '14:32:08.592', size: '684 B', requestBody: { grant_type: 'refresh_token', refresh_token: 'demo_refresh_token' }, body: { access_token: 'demo_access_token', token_type: 'Bearer', expires_in: 3600 } },
  { host: 'cdn.northstar.dev', path: '/assets/workspace.css', method: 'GET', status: 304, total: 26, at: '14:32:08.814', size: '0 B', mime: 'text/css', body: '' },
  { host: apiHost, path: '/v1/projects/proj_0182', method: 'PUT', status: 200, total: 164, at: '14:32:09.102', size: '876 B', requestBody: { name: 'Studio App', archived: false }, body: { data: { id: 'proj_0182', name: 'Studio App', archived: false, updatedAt: '2026-12-04T06:32:09Z' } } },
  { host: 'realtime.northstar.dev', path: '/socket?channel=workspace', scheme: 'wss', method: 'GET', status: 101, total: 48, at: '14:32:09.328', size: '0 B', body: '' },
  { host: apiHost, path: '/v1/invitations/inv_91a', method: 'DELETE', status: 404, total: 102, at: '14:32:10.017', size: '182 B', body: { error: { code: 'invitation_not_found', message: 'This invitation has expired or was removed.' } } },
  { host: 'localhost:3000', path: '/health', scheme: 'http', method: 'GET', status: 500, total: 64, at: '14:32:10.643', size: '326 B', body: { status: 'degraded', checks: { database: 'unavailable', cache: 'ready' } } },
  { host: 'cdn.northstar.dev', path: '/assets/workspace-hero@2x.png', method: 'GET', status: 200, total: 1320, at: '14:32:11.204', size: '2.41 MB', mime: 'image/png', body: '' },
  { host: apiHost, path: '/v1/reports/export?format=csv', method: 'POST', status: 200, total: 2480, at: '14:32:11.918', size: '412 B', requestBody: { format: 'csv', range: 'last-30-days' }, body: { data: { jobId: 'job_7c31', status: 'queued' } } },
]

const textBody = (body) => body === undefined ? '' : JSON.stringify(body, null, 2)

export function buildSamples() {
  return samples.map(({ requestBody, body, mime = 'application/json', scheme = 'https', ...sample }, index) => {
    const isSocket = scheme === 'wss'
    const protocol = isSocket ? 'WebSocket' : scheme.toUpperCase()
    const url = new URL(`${scheme}://${sample.host}${sample.path}`)
    const customHeaders = isSocket
      ? [['connection', 'Upgrade'], ['upgrade', 'websocket'], ['sec-websocket-version', '13']]
      : [['accept', mime === 'text/css' ? 'text/css, */*;q=0.1' : 'application/json'], ['accept-encoding', 'gzip, deflate, br'], ['accept-language', 'en-US,en;q=0.9']]
    if (sample.host === apiHost) customHeaders.push(['authorization', 'Bearer demo_access_token'])
    if (requestBody) customHeaders.push(['content-type', 'application/json'])
    const headers = [
      [':method', sample.method],
      [':scheme', scheme],
      [':authority', sample.host],
      [':path', sample.path],
      ...customHeaders,
      ['user-agent', 'Northstar Studio/2.8.1 (macOS 15.3; arm64)'],
      ['x-request-id', index === 0 ? 'req_9e2c71' : `req_9e2c7${index + 1}`],
    ]
    const responseHeaders = isSocket
      ? [['connection', 'Upgrade'], ['upgrade', 'websocket'], ['sec-websocket-accept', 'ZGVtby1zb2NrZXQtYWNjZXB0']]
      : [['content-type', `${mime}; charset=utf-8`], ['server', 'northstar-edge'], ['cache-control', 'private, max-age=0'], ['date', 'Fri, 04 Dec 2026 06:32:08 GMT'], ['x-request-id', headers.at(-1)[1]]]
    return {
      id: index + 1,
      ...sample,
      client: index < 6 ? '192.0.2.10' : '127.0.0.1',
      ...(index >= 6 && { application: { id: 'demo-northstar-studio', name: 'Northstar Studio' } }),
      requestSize: requestBody ? encodeSize(textBody(requestBody)) : '',
      url: url.href,
      scheme,
      protocol,
      version: scheme === 'https' ? 'HTTP/2' : 'HTTP/1.1',
      headers,
      requestBody: textBody(requestBody),
      body: body === '' ? '' : textBody(body),
      responseHeaders,
      timing: makeTiming(sample.total, scheme, protocol),
      frames: isSocket ? [
        { direction: '发送', at: '14:32:09.377', body: '{"event":"subscribe","channel":"workspace"}' },
        { direction: '接收', at: '14:32:09.410', body: '{"event":"subscribed","channel":"workspace"}' },
      ] : [],
    }
  })
}

export const initialEnvironments = [
  { id: 'development', name: '开发环境', rows: [
    { id: 'dev-url', key: 'base_url', value: 'https://api.northstar.dev', enabled: true },
    { id: 'dev-token', key: 'access_token', value: 'demo_access_token', enabled: true },
    { id: 'dev-workspace', key: 'workspace_id', value: 'ws_acme', enabled: true },
  ] },
  { id: 'staging', name: '预发布环境', rows: [
    { id: 'staging-url', key: 'base_url', value: 'https://staging-api.northstar.dev', enabled: true },
    { id: 'staging-token', key: 'access_token', value: 'demo_staging_token', enabled: true },
  ] },
  { id: 'local', name: '本地环境', rows: [
    { id: 'local-url', key: 'base_url', value: 'http://localhost:3000', enabled: true },
  ] },
]

export function environmentLabel(item) {
  const previous = { development: 'Development', staging: 'Staging', local: 'Local' }
  return previous[item.id] === item.name ? initialEnvironments.find(({ id }) => id === item.id).name : item.name
}

export const initialRules = [
  { id: 'rewrite', name: '项目预览', type: 'Rewrite', pattern: '/v1/projects-preview', target: '/v1/projects', enabled: true },
  { id: 'breakpoint', name: '暂停邀请请求', type: 'Breakpoint', pattern: '/v1/invitations', target: '', enabled: false },
]

export const initialCollections = [
  { name: '获取当前用户', method: 'GET', url: '{{base_url}}/v1/users/me' },
  { name: '列出项目', method: 'GET', url: '{{base_url}}/v1/projects', params: [{ id: 'limit', key: 'limit', value: '20', enabled: true }] },
  { name: '新建项目', method: 'POST', url: '{{base_url}}/v1/projects', body: '{\n  "name": "Studio App",\n  "archived": false\n}' },
]

export function newId() {
  if (typeof crypto.randomUUID === 'function') return crypto.randomUUID()
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, '0')).join('')
}

export function rowsFrom(entries) {
  return entries.map(([key, value]) => ({ id: newId(), key, value, enabled: true }))
}

export function resolveVariables(value, variables, missing) {
  return value.replace(/\{\{\s*([\w.-]+)\s*\}\}/g, (token, key) => {
    if (Object.hasOwn(variables, key)) return variables[key]
    missing?.add(key)
    return token
  })
}

export function prepareRequest(tab, variables, rules) {
  const missing = new Set()
  const resolve = (value) => resolveVariables(value, variables, missing)
  const rawUrl = resolve(tab.url.trim())
  if (missing.size) throw new Error(`请在当前环境中定义 ${[...missing].join('、')}。`)
  let url
  try {
    url = new URL(rawUrl)
    if (!['http:', 'https:', 'ws:', 'wss:'].includes(url.protocol)) throw new Error()
  } catch {
    throw new Error('请输入完整的 HTTP、HTTPS、WS 或 WSS 地址。')
  }

  const headers = new Map()
  const setHeader = (key, value) => headers.set(key.toLowerCase(), value)
  tab.params.filter((row) => row.enabled && row.key.trim()).forEach(({ key, value }) => url.searchParams.append(resolve(key.trim()), resolve(value)))
  tab.headers.filter((row) => row.enabled && row.key.trim()).forEach(({ key, value }) => setHeader(resolve(key.trim()), resolve(value)))
  if (tab.authType === 'Bearer' && tab.token.trim()) setHeader('authorization', `Bearer ${resolve(tab.token.trim())}`)
  if (tab.authType === 'API Key' && tab.token.trim()) setHeader('x-api-key', resolve(tab.token.trim()))
  for (const [index, line] of tab.script.split('\n').entries()) {
    const statement = line.trim()
    if (!statement || statement.startsWith('//')) continue
    const match = /^(setHeader|setParam)\((.*)\);?$/.exec(statement)
    try {
      if (!match) throw new Error()
      const args = JSON.parse(`[${match[2]}]`)
      if (args.length !== 2 || args.some((arg) => typeof arg !== 'string') || !args[0].trim()) throw new Error()
      const [key, value] = args.map(resolve)
      if (match[1] === 'setHeader') setHeader(key, value)
      else url.searchParams.set(key, value)
    } catch {
      throw new Error(`前置脚本第 ${index + 1} 行需使用 setHeader 或 setParam，并传入两个带双引号的字符串。`)
    }
  }

  const body = tab.bodyType === 'None' ? '' : resolve(tab.body)
  if (missing.size) throw new Error(`请在当前环境中定义 ${[...missing].join('、')}。`)
  if (body && tab.bodyType === 'JSON') {
    try {
      JSON.parse(body)
    } catch {
      throw new Error('请求正文的 JSON 格式有误。')
    }
  }
  if (body && !headers.has('content-type')) {
    setHeader('content-type', tab.bodyType === 'JSON' ? 'application/json' : 'text/plain')
  }

  let rewritten = false
  for (const rule of rules.filter((item) => item.enabled && item.type === 'Rewrite' && item.pattern.trim() && item.target.trim())) {
    if (!url.pathname.includes(rule.pattern.trim())) continue
    url.pathname = url.pathname.replace(rule.pattern.trim(), rule.target.trim())
    rewritten = true
  }
  const breakpoint = rules.find((rule) => rule.enabled && rule.type === 'Breakpoint' && rule.pattern.trim() && url.pathname.includes(rule.pattern.trim()))
  return { method: tab.method, url: url.href, headers: [...headers], body, rewritten, breakpoint: breakpoint?.name }
}

export function simulateResponse(request, id) {
  const url = new URL(request.url)
  const scheme = url.protocol.slice(0, -1)
  const protocol = scheme.startsWith('ws') ? 'WebSocket' : scheme.toUpperCase()
  const match = samples.find((sample) => sample.path.split('?')[0] === url.pathname && sample.method === request.method)
  const requestId = `req_${id.toString(16).padStart(6, '0')}`
  const total = match?.total ?? 78 + (url.href.length * 13) % 130
  const configuredStatus = Number(/^\/status\/(200|201|204|400|401|404|500)$/.exec(url.pathname)?.[1])
  const defaultStatus = { POST: 201, DELETE: 204 }[request.method] ?? 200
  const status = protocol === 'WebSocket' ? 101 : (configuredStatus || match?.status || defaultStatus)
  const body = [101, 204, 304].includes(status) || request.method === 'HEAD' ? '' : textBody(match?.body
    ?? (status >= 400 ? { error: { code: status, message: statusText[status] }, requestId } : {
      data: {
        method: request.method,
        url: url.href,
        query: Object.fromEntries(url.searchParams),
        ...(request.body ? { body: request.body.startsWith('{') || request.body.startsWith('[') ? tryJson(request.body) : request.body } : {}),
      },
      requestId,
    }))
  const capture = {
    id,
    url: url.href,
    client: '本机',
    requestSize: request.body ? encodeSize(request.body) : '',
    host: url.host,
    path: url.pathname + url.search,
    method: request.method,
    protocol,
    scheme,
    version: scheme === 'https' ? 'HTTP/2' : 'HTTP/1.1',
    status,
    at: new Intl.DateTimeFormat('en-GB', { hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3, hourCycle: 'h23' }).format(new Date()),
    total,
    size: body ? encodeSize(body) : '0 B',
    headers: [[':method', request.method], [':scheme', scheme], [':authority', url.host], [':path', url.pathname + url.search], ...request.headers],
    requestBody: request.body,
    body,
    responseHeaders: protocol === 'WebSocket'
      ? [['connection', 'Upgrade'], ['upgrade', 'websocket'], ['x-request-id', requestId]]
      : [['content-type', 'application/json; charset=utf-8'], ['x-request-id', requestId], ['x-relay-mode', 'mock']],
    timing: makeTiming(total, scheme, protocol),
    frames: [],
    rewritten: request.rewritten,
  }
  return capture
}

function tryJson(body) {
  try {
    return JSON.parse(body)
  } catch {
    return body
  }
}
