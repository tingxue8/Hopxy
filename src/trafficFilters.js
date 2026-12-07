import { newId } from './mock.js'

export const formats = ['All', 'JSON', 'Form', 'XML', 'JS', 'CSS', 'GraphQL', 'Document', 'Media', 'Other']
export const formatLabels = { All: '全部类型', Document: '文档', Media: '媒体', Other: '其他' }
export const statusClasses = ['1xx', '2xx', '3xx', '4xx', '5xx']

export const filterFields = [
  { id: 'url', label: 'URL' },
  { id: 'host', label: '域名' },
  { id: 'method', label: '方法' },
  { id: 'status', label: '响应代码' },
  { id: 'client', label: '客户端' },
  { id: 'application', label: '应用程序' },
  { id: 'mime', label: 'Content-Type' },
  { id: 'requestHeader', label: '请求头' },
  { id: 'responseHeader', label: '响应头' },
]

export const filterOperators = [
  { id: 'contains', label: '包含' },
  { id: 'notContains', label: '不包含' },
  { id: 'equals', label: '等于' },
  { id: 'notEquals', label: '不等于' },
  { id: 'starts', label: '开头是' },
  { id: 'ends', label: '结尾是' },
  { id: 'regex', label: '匹配正则表达式' },
]
export const filterCombinations = [{ id: 'all', label: '匹配全部条件' }, { id: 'any', label: '匹配任一条件' }]

export function newFilterRule() {
  return { id: newId(), field: 'url', operator: 'contains', value: '', enabled: true }
}

function headersText(headers) {
  return headers.map(([key, value]) => `${key}: ${value}`)
}

function headerType(headers) {
  return headers.find(([key]) => key.toLowerCase() === 'content-type')?.[1]
}

export function captureFormat(entry) {
  const type = (headerType(entry.responseHeaders) ?? headerType(entry.headers) ?? '').split(';')[0].trim().toLowerCase()
  if (type.includes('graphql') || /^\/graphql(?:[/?]|$)/i.test(entry.path)) return 'GraphQL'
  if (type.includes('json')) return 'JSON'
  if (type === 'application/x-www-form-urlencoded' || type.startsWith('multipart/')) return 'Form'
  if (/^(image|audio|video|font)\//.test(type)) return 'Media'
  if (type.includes('xml')) return 'XML'
  if (type.includes('javascript') || type.includes('ecmascript')) return 'JS'
  if (type === 'text/css') return 'CSS'
  if (type.startsWith('text/') || type === 'application/pdf') return 'Document'
  return 'Other'
}

const fieldValues = {
  url: (entry) => [entry.url],
  host: (entry) => [entry.host],
  method: (entry) => [entry.method],
  status: (entry) => entry.status ? [String(entry.status), `${String(entry.status)[0]}xx`] : [],
  client: (_entry, client, nickname) => [client, nickname],
  application: (entry) => [entry.application?.name ?? ''],
  mime: (entry) => [headerType(entry.responseHeaders) ?? headerType(entry.headers) ?? ''],
  requestHeader: (entry) => headersText(entry.headers),
  responseHeader: (entry) => headersText(entry.responseHeaders),
}

const operators = {
  contains: (candidate, expected) => candidate.includes(expected),
  notContains: (candidate, expected) => candidate.includes(expected),
  equals: (candidate, expected) => candidate === expected,
  notEquals: (candidate, expected) => candidate === expected,
  starts: (candidate, expected) => candidate.startsWith(expected),
  ends: (candidate, expected) => candidate.endsWith(expected),
}
const regexFor = (value) => new RegExp(value, 'i')

export function compileTrafficFilters(rules, combine) {
  const invalid = new Set()
  const tests = []
  for (const { id, field, operator, value, enabled } of rules) {
    const input = value.trim()
    if (!enabled || !input) continue

    const values = fieldValues[field]
    if (operator === 'regex') {
      try {
        const regex = regexFor(input)
        tests.push((...args) => values(...args).some((candidate) => regex.test(candidate)))
      } catch {
        invalid.add(id)
      }
      continue
    }

    const expected = input.toLowerCase()
    const negative = operator === 'notContains' || operator === 'notEquals'
    tests.push((...args) => values(...args).some((candidate) => operators[operator](candidate.toLowerCase(), expected)) !== negative)
  }

  return {
    invalid,
    count: tests.length,
    matches: tests.length === 0 ? () => true : (...args) =>
      combine === 'any' ? tests.some((test) => test(...args)) : tests.every((test) => test(...args)),
  }
}
