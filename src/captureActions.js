import { rowsFrom, statusText } from './mock.js'

export const captureCopiedEvent = 'relay:clipboard-copied'

const generatedHeaders = new Set([
  'host', 'content-length', 'transfer-encoding', 'connection', 'proxy-connection',
  'proxy-authorization', 'keep-alive', 'upgrade', 'te', 'trailer',
])

function editableHeaders(entry) {
  return entry.headers.filter(([name]) => !name.startsWith(':') && !generatedHeaders.has(name.toLowerCase()))
}

export function captureDraft(entry) {
  const url = new URL(entry.url)
  const params = rowsFrom([...url.searchParams])
  url.search = ''
  const hasJson = entry.headers.some(([key, value]) => key.toLowerCase() === 'content-type' && value.includes('json'))
  return {
    name: entry.path.split('?')[0],
    method: entry.method,
    url: url.href,
    params,
    headers: rowsFrom(editableHeaders(entry)),
    body: entry.requestBody,
    bodyType: !entry.requestBody ? 'None' : hasJson ? 'JSON' : 'Text',
  }
}

export function captureReplay(entry) {
  return { method: entry.method, url: entry.url, headers: editableHeaders(entry), body: entry.requestBody || '', rewritten: false }
}

export function captureKey(entry) {
  return JSON.stringify([entry.method, entry.url])
}

export function canReplayCapture(entry, live) {
  return !entry.tunnel && !entry.requestBodyNote && !(live && entry.protocol === 'WebSocket')
}

export function commandForCapture(entry) {
  const quote = (value) => "'" + String(value).replaceAll("'", "'\\''") + "'"
  const argumentsForCurl = ['curl', '--request ' + quote(entry.method), '--url ' + quote(entry.url)]
  if (entry.method === 'HEAD') argumentsForCurl.push('--head')
  for (const [name, value] of editableHeaders(entry)) {
    argumentsForCurl.push('--header ' + quote(name + ': ' + value))
  }
  if (entry.requestBody) argumentsForCurl.push('--data-binary ' + quote(entry.requestBody))
  return argumentsForCurl.join(' ')
}

export function requestText(entry) {
  const url = new URL(entry.url)
  const lines = [
    entry.method + ' ' + url.pathname + url.search + ' ' + entry.version,
    ...entry.headers.filter(([name]) => !name.startsWith(':')).map(([name, value]) => name + ': ' + value),
  ]
  return [...lines, '', entry.requestBody || ''].join('\r\n')
}

export function responseText(entry) {
  return entry.responseRaw ?? entry.body ?? ''
}

export function archiveForCapture(entry) {
  const headers = (rows) => rows.filter(([name]) => !name.startsWith(':')).map(([name, value]) => ({ name, value }))
  const first = (rows, name) => rows.find(([key]) => key.toLowerCase() === name)?.[1] ?? ''
  const url = new URL(entry.url)
  const text = responseText(entry)
  const type = first(entry.responseHeaders, 'content-type')
  const requestBody = entry.requestBody
  const wait = Number.isFinite(entry.headerMs) ? Math.min(entry.total, entry.headerMs) : -1
  const timestamp = new Date(entry.timestamp ?? Date.now()).toISOString()
  return { log: { version: '1.2', creator: { name: 'Hopxy', version: '0.2.3' }, entries: [{
    startedDateTime: timestamp,
    time: entry.total,
    request: {
      method: entry.method, url: entry.url, httpVersion: entry.version, cookies: [],
      headers: headers(entry.headers), queryString: [...url.searchParams].map(([name, value]) => ({ name, value })),
      headersSize: -1, bodySize: entry.requestBytes ?? -1,
      ...(requestBody && { postData: { mimeType: first(entry.headers, 'content-type'), text: requestBody } }),
      ...(entry.requestPreviewBase64 && { _bodyBase64: entry.requestPreviewBase64 }),
    },
    response: {
      status: entry.status, statusText: entry.statusReason ?? statusText[entry.status] ?? '', httpVersion: entry.version,
      cookies: [], headers: headers(entry.responseHeaders), headersSize: -1, bodySize: entry.bytes ?? -1,
      content: {
        size: text && !entry.bodyNote ? new TextEncoder().encode(text).length : entry.bytes ?? 0,
        mimeType: type || 'application/octet-stream', ...(text && { text }),
        ...(!text && entry.responsePreviewBase64 && { text: entry.responsePreviewBase64, encoding: 'base64' }),
        ...(entry.bodyNote && { comment: entry.bodyNote }),
      },
      redirectURL: first(entry.responseHeaders, 'location'),
    },
    cache: {},
    timings: { send: 0, wait, receive: wait < 0 ? entry.total : Math.max(0, entry.total - wait) },
    ...(entry.note && { comment: entry.note }),
  }] } }
}

export const captureColors = [
  ['blue', '蓝色'], ['green', '绿色'], ['yellow', '黄色'], ['purple', '紫色'], ['red', '红色'],
]

export function captureHostname(entry) {
  return new URL(entry.url).hostname.toLowerCase().replace(/^\[|\]$/g, '').replace(/\.$/, '')
}

export function sslProxyEnabled(host, rules) {
  const normalized = rules.map((rule) => rule.trim().toLowerCase().replace(/\.$/, ''))
  return !normalized.includes('!' + host) && normalized.some((rule) => rule === host ||
    (rule.startsWith('*.') && host.length > rule.length - 1 && host.endsWith(rule.slice(1))))
}

export async function copyCaptureText(text) {
  try {
    await navigator.clipboard.writeText(text)
  } catch {
    const field = document.createElement('textarea')
    const focused = document.activeElement
    field.style.position = 'fixed'
    field.style.opacity = '0'
    field.value = text
    field.readOnly = true
    const scope = focused?.closest('dialog[open]') ?? document.body
    scope.append(field)
    try {
      field.select()
      if (!document.execCommand('copy')) throw new Error('无法访问剪贴板。')
    } finally {
      field.remove()
      focused?.focus()
    }
  }
  window.dispatchEvent(new Event(captureCopiedEvent))
}

export function downloadCapture(id, format, content) {
  const type = format === 'txt' ? 'text/plain' : 'application/json'
  const url = URL.createObjectURL(new Blob([content], { type }))
  const link = document.createElement('a')
  link.href = url
  link.download = 'relay-request-' + id + '.' + format
  link.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}
