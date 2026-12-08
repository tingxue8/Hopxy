import { rowsFrom } from './mock.js'

export const importSizeLimit = 8 * 1024 * 1024
export const isCurl = (text) => /^curl(?:\.exe)?(?:\s|$)/i.test(text.trim())

const contentType = 'content-type'
const formMime = 'application/x-www-form-urlencoded'
const generated = new Set(['host', 'content-length', 'transfer-encoding', 'connection', 'proxy-connection', 'proxy-authorization', 'keep-alive', 'upgrade', 'te', 'trailer'])
const urlToken = (value) => /^\{\{[\w.-]+\}\}$/.test(value) ? value : encodeURIComponent(value)

function draft({ url, method = 'GET', name, headers = [], params = [], body = '', mime = '', script = '', authType = 'None', token = '' }) {
  url = String(url ?? '').trim()
  const resolved = url.replace(/^\{\{[^{}]+\}\}(?=:\/\/)/, 'https')
    .replace(/^\{\{[^{}]+\}\}/, 'https://relay.invalid').replace(/\{\{[^{}]+\}\}/g, 'variable')
  let address
  try { address = new URL(resolved) } catch { throw new Error('请输入完整的网址或使用 Hopxy 环境变量。') }
  if (!['http:', 'https:', 'ws:', 'wss:'].includes(address.protocol)) throw new Error('仅支持 HTTP、HTTPS、WS 和 WSS 请求。')
  method = String(method).toUpperCase()
  if (!/^[!#$%&'*+.^_`|~0-9A-Z-]+$/.test(method) || method === 'CONNECT') throw new Error('请求方法无效或不支持。')
  headers = headers.filter(([key]) => key && !key.startsWith(':') && !generated.has(key.toLowerCase()))
  let type = headers.find(([key]) => key.toLowerCase() === contentType)?.[1]
  if (!type && body && mime) {
    headers = [...headers, [contentType, mime]]
    type = mime
  }
  let bodyType = body ? 'Text' : 'None'
  if (body && type?.toLowerCase().includes('json')) {
    try { JSON.parse(body); bodyType = 'JSON' } catch { /* Preserve raw payloads, including templates. */ }
  }
  const importRows = (rows) => rowsFrom(rows.map(([key, value]) => [key, value]))
    .map((row, index) => ({ ...row, enabled: rows[index][2] !== false }))
  return {
    name: String(name || (address.pathname === '/' ? url : address.pathname)), url, method, body, bodyType,
    headers: importRows(headers), params: importRows(params), script, authType, token,
  }
}

export { draft as requestDraft }

function tokenizeCurl(source) {
  const tokens = []
  let word = ''
  let quote = ''
  let started = false
  function finishWord() {
    if (started) tokens.push(word)
    word = ''
    started = false
  }
  for (let index = 0; index < source.length; index++) {
    const char = source[index]
    const next = source[index + 1]
    if (char === '\\' && quote !== "'") {
      if (next === '\n' || (next === '\r' && source[index + 2] === '\n')) {
        index += next === '\r' ? 2 : 1
        continue
      }
      if (next === undefined) throw new Error('cURL 命令以未完成的转义结尾。')
      if (quote === 'ansi') {
        const escaped = /^(?:x([a-f0-9]{1,2})|u([a-f0-9]{4})|U([a-f0-9]{8})|([0-7]{1,3}))/i.exec(source.slice(index + 1))
        if (escaped) {
          const code = Number.parseInt(escaped[1] ?? escaped[2] ?? escaped[3] ?? escaped[4], escaped[4] ? 8 : 16)
          if (code > 0x10ffff) throw new Error('cURL 包含无效的字符编码。')
          word += String.fromCodePoint(code)
          index += escaped[0].length
          continue
        }
        word += ({ n: '\n', r: '\r', t: '\t', b: '\b', f: '\f', v: '\v', "'": "'", '"': '"', '\\': '\\' })[next] ?? '\\' + next
      } else word += quote === '"' && !['$', '\x60', '"', '\\'].includes(next) ? '\\' + next : next
      started = true
      index++
    } else if (quote) {
      if (char === quote || (quote === 'ansi' && char === "'")) quote = ''
      else if (quote === '"' && (char === '\x60' || (char === '$' && ['(', '{'].includes(next)))) {
        throw new Error('请将 shell 替换表达式换成实际值或 Hopxy 环境变量。')
      } else word += char
    } else if (char === '$' && next === "'") {
      quote = 'ansi'
      started = true
      index++
    } else if (char === '"' || char === "'") {
      quote = char
      started = true
    } else if (/\s/.test(char)) finishWord()
    else {
      if (';|&<>`'.includes(char) || (char === '$' && ['(', '{'].includes(next))) {
        throw new Error('请粘贴一条 cURL 命令，并为含特殊字符的网址或正文加引号。')
      }
      word += char
      started = true
    }
  }
  if (quote) throw new Error('cURL 命令中有未闭合的引号。')
  finishWord()
  return tokens
}

const shortValues = { X: 'request', H: 'header', d: 'data', b: 'cookie', A: 'user-agent', e: 'referer', u: 'user' }
const valueOptions = new Set([...Object.values(shortValues), 'url', 'data-ascii', 'data-raw', 'data-binary', 'data-urlencode', 'json', 'oauth2-bearer'])
const transportOptions = new Set(['compressed', 'globoff', 'location', 'silent', 'show-error', 'fail', 'insecure', 'verbose', 'http1.0', 'http1.1', 'http2', 'http3', 'path-as-is'])

function basicAuth(value) {
  if (!value.includes(':')) throw new Error('Basic 认证需要完整的用户名和密码。')
  if (value.includes('{{')) throw new Error('暂不支持导入含变量的 Basic 认证。')
  const bytes = new TextEncoder().encode(value)
  return 'Basic ' + btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(''))
}

function encodedData(value) {
  const equals = value.indexOf('=')
  if (equals < 0 && value.includes('@')) throw new Error('文件正文需先转换为文本再导入。')
  if (equals < 0) return encodeURIComponent(value)
  return (equals ? value.slice(0, equals + 1) : '') + encodeURIComponent(value.slice(equals + 1))
}

function addQuery(url, data) {
  if (!data) return url
  const hash = url.indexOf('#')
  const base = hash < 0 ? url : url.slice(0, hash)
  return base + (base.includes('?') ? '&' : '?') + data + (hash < 0 ? '' : url.slice(hash))
}

function headerValue(value) {
  const colon = value.indexOf(':')
  if (colon > 0) return [value.slice(0, colon), value.slice(colon + 1).trimStart()]
  if (value.endsWith(';') && value.length > 1) return [value.slice(0, -1), '']
  throw new Error('cURL 请求头格式无效。')
}

function curlRequest(source) {
  const [, ...args] = tokenizeCurl(source)
  const headers = []
  const data = []
  let url, method, mime
  let head = false
  let get = false
  const setUrl = (value) => {
    if (url) throw new Error('每次粘贴一条 cURL 请求。')
    url = value
  }
  for (let index = 0; index < args.length; index++) {
    const argument = args[index]
    if (!argument.startsWith('-')) {
      setUrl(argument)
      continue
    }
    if (argument === '-G' || argument === '--get') { get = true; continue }
    if (argument === '-I' || argument === '--head') { head = true; continue }
    const long = argument.startsWith('--')
    const equals = long ? argument.indexOf('=') : -1
    const option = long ? argument.slice(2, equals < 0 ? undefined : equals) : shortValues[argument[1]]
    if (transportOptions.has(option) || (!long && /^-[sSLfkgv]+$/.test(argument))) continue
    if (!valueOptions.has(option)) throw new Error('这个 cURL 选项暂无法导入：' + argument.split('=', 1)[0] + '。')
    const value = equals >= 0 ? argument.slice(equals + 1) : !long && argument.length > 2 ? argument.slice(2) : args[++index]
    if (value === undefined) throw new Error('cURL 选项缺少参数：' + argument + '。')
    switch (option) {
      case 'url': setUrl(value); break
      case 'request': method = value; break
      case 'header': headers.push(headerValue(value)); break
      case 'cookie':
        if (!value.includes('=') && value) throw new Error('请粘贴 Cookie 值，而不是本机 Cookie 文件。')
        headers.push(['cookie', value])
        break
      case 'user-agent': headers.push(['user-agent', value]); break
      case 'referer': headers.push(['referer', value]); break
      case 'user': headers.push(['authorization', basicAuth(value)]); break
      case 'oauth2-bearer': headers.push(['authorization', 'Bearer ' + value]); break
      default:
        if (value.startsWith('@') && !['data-raw', 'data-urlencode'].includes(option)) throw new Error('文件正文需先转换为文本再导入。')
        if (option === 'json') {
          mime = 'application/json'
          if (!headers.some(([key]) => key.toLowerCase() === 'accept')) headers.push(['accept', mime])
        } else mime ??= formMime
        data.push(option === 'data-urlencode' ? encodedData(value) : value)
        break
    }
  }
  if (!url) throw new Error('cURL 命令中没有请求网址。')
  const body = data.join('&')
  return draft({ method: method || (head ? 'HEAD' : get || !data.length ? 'GET' : 'POST'),
    url: get ? addQuery(url, body) : url, headers, body: get ? '' : body, mime })
}

const formBody = (rows) => new URLSearchParams(rows.map(({ key, name, value }) => [key ?? name ?? '', value ?? ''])).toString()
const pairs = (rows) => (rows ?? []).map((row) => Array.isArray(row)
  ? [String(row[0] ?? ''), String(row[1] ?? '')]
  : [String(row.key ?? row.name ?? ''), String(row.value ?? ''), row.enabled !== false && !row.disabled])

function harRequest(entry) {
  const { method, url, headers, postData, _bodyBase64, queryString } = entry.request
  if (_bodyBase64 && !postData?.text) throw new Error('二进制请求正文暂不支持导入。')
  if (postData?.params?.length && postData.text == null
    && (postData.mimeType?.startsWith('multipart/') || postData.params.some(({ fileName }) => fileName))) {
    throw new Error('缺少原始文本的 multipart 正文暂不支持导入。')
  }
  return draft({ method, url, headers: pairs(headers), params: url?.includes('?') ? [] : pairs(queryString), mime: postData?.mimeType,
    body: postData?.text ?? (postData?.params?.length ? formBody(postData.params) : '') })
}

function postmanRequests(root) {
  function* walk(items, auth) {
    for (const item of items) {
      if (Array.isArray(item?.item)) yield* walk(item.item, item.auth ?? auth)
      else if (item?.request) yield { ...item, inheritedAuth: auth }
    }
  }
  return [...walk(root.item, root.auth)]
}

function postmanUrl(source) {
  if (typeof source === 'string' || !source) return source
  const join = (value, delimiter) => Array.isArray(value) ? value.join(delimiter) : value ?? ''
  const host = join(source.host, '.')
  const path = join(source.path, '/')
  const port = source.port ? ':' + source.port : ''
  const base = source.protocol ? source.protocol + '://' + host : host
  const url = source.raw || (base ? base + port + (path ? '/' + path.replace(/^\//, '') : '') : '')
  const values = new Map((source.variable ?? []).filter(({ value }) => value != null && value !== '').map(({ key, value }) => [key, value]))
  return url.replace(/\/:([\w.-]+)(?=\/|[?#]|$)/g, (segment, key) => values.has(key) ? '/' + urlToken(values.get(key)) : segment)
}

function postmanRequest(item) {
  const req = typeof item.request === 'string' ? { url: item.request } : item.request
  let url = postmanUrl(req.url)
  const query = pairs(req.url?.query)
  const params = url?.includes('?') ? [] : query
  if (url?.includes('?') && query.some(([, , enabled]) => enabled === false)) {
    const disabled = query.filter(([, , enabled]) => enabled === false)
    url = url.replace(/\?([^#]*)/, (_, search) => {
      const parts = search.split('&').filter((part) => {
        const [entry] = new URLSearchParams(part)
        return !entry || !disabled.some(([key, value]) => entry[0] === key && entry[1] === value)
      })
      return parts.length ? '?' + parts.join('&') : ''
    })
  }
  const headers = typeof req.header === 'string' ? req.header.split(/\r?\n/).filter(Boolean).map(headerValue) : pairs(req.header)
  const auth = req.auth ?? item.inheritedAuth
  if (auth?.type && auth.type !== 'noauth') {
    const values = Object.fromEntries((auth[auth.type] ?? []).map(({ key, value }) => [key, value]))
    const hasHeader = (name) => headers.some(([key, , enabled]) => enabled !== false && key.toLowerCase() === name.toLowerCase())
    if (auth.type === 'bearer' && !hasHeader('authorization')) headers.push(['authorization', 'Bearer ' + (values.token ?? '')])
    else if (auth.type === 'basic' && !hasHeader('authorization')) headers.push(['authorization', basicAuth((values.username ?? '') + ':' + (values.password ?? ''))])
    else if (auth.type === 'apikey' && values.key) {
      if (values.in === 'query') params.push([values.key, values.value ?? ''])
      else if (!hasHeader(values.key)) headers.push([values.key, values.value ?? ''])
    } else if (!['bearer', 'basic', 'apikey'].includes(auth.type) && !hasHeader('authorization')) {
      throw new Error('请求的认证方式暂不支持导入。')
    }
  }
  const mode = req.body?.disabled ? undefined : req.body?.mode
  if (mode && !['raw', 'urlencoded'].includes(mode)) throw new Error('请求的正文模式暂不支持导入。')
  let body = '', mime = ''
  if (mode === 'raw') {
    body = req.body.raw ?? ''
    if (req.body.options?.raw?.language === 'json') mime = 'application/json'
  } else if (mode === 'urlencoded') {
    body = formBody((req.body.urlencoded ?? []).filter((row) => !row.disabled))
    mime = formMime
  }
  return draft({ method: req.method, url, name: item.name, headers, params, body, mime })
}

function relayRequest(record) {
  if (!record || typeof record.url !== 'string') throw new Error('请求缺少网址。')
  const capture = Object.hasOwn(record, 'requestBody') || Object.hasOwn(record, 'responseHeaders')
  if (record.tunnel || record.requestBodyNote || (capture && record.requestPreviewBase64 && !record.requestBody)) {
    throw new Error('此捕获记录无可导入的文本请求。')
  }
  return draft({ url: record.url, method: record.method, name: record.name,
    headers: pairs(record.headers), params: pairs(record.params), body: String((capture ? record.requestBody : record.body) ?? ''),
    mime: record.bodyType === 'JSON' ? 'application/json' : '', script: String(record.script ?? ''),
    authType: ['Bearer', 'API Key'].includes(record.authType) ? record.authType : undefined, token: String(record.token ?? ''),
  })
}

function importRows(records, parse) {
  const requests = []
  let skipped = 0
  let firstError
  for (const record of records) {
    try { requests.push(parse(record)) } catch (error) { skipped++; firstError ??= error }
  }
  if (!requests.length) throw new Error(firstError?.message ?? '文件里没有可导入的请求。')
  return { requests, skipped }
}

export function parseRequestImport(input) {
  const text = input.trim()
  if (!text) throw new Error('请粘贴 cURL、网址或请求文件内容。')
  if (new TextEncoder().encode(text).length > importSizeLimit) throw new Error('单次导入上限为 8 MiB。')
  if (isCurl(text)) return { requests: [curlRequest(text)], skipped: 0 }
  if ((text[0] !== '{' && text[0] !== '[') || text.startsWith('{{')) {
    return importRows(text.split(/\r?\n/).filter((line) => line.trim()), (url) => draft({ url }))
  }
  let json
  try { json = JSON.parse(text) } catch { throw new Error('无法解析 JSON，请检查文件或粘贴的内容。') }
  if (Array.isArray(json?.log?.entries)) return importRows(json.log.entries, harRequest)
  if (Array.isArray(json?.item)) return importRows(postmanRequests(json), postmanRequest)
  const records = Array.isArray(json) ? json : json?.requests ?? json?.collections ?? [json]
  if (!Array.isArray(records)) throw new Error('请选择 HAR、Postman Collection JSON 或 Hopxy 请求 JSON。')
  return importRows(records, relayRequest)
}
