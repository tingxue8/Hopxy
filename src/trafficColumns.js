export const trafficColumns = [
  ['id', '#', 62], ['url', 'URL', 236], ['client', '客户端', 106], ['method', '方法', 62],
  ['outcome', '状态', 57], ['status', '响应代码', 78], ['at', '时间', 104],
  ['total', '持续时间', 83], ['requestSize', '请求大小', 82], ['size', '响应大小', 82],
  ['application', '应用程序', 142], ['ssl', 'SSL', 72], ['rewritten', '编辑过', 74],
  ['serverIp', '服务器 IP', 128], ['note', '备注', 152],
]
export const defaultTrafficColumns = trafficColumns.slice(0, 10).map(([key]) => key)
export const fixedTrafficColumns = ['id', 'url']
export const maxHeaderColumns = 12

export const isVisibleTrafficColumn = (key, columns) =>
  fixedTrafficColumns.includes(key) || (columns ?? defaultTrafficColumns).includes(key)

export const toggleTrafficColumn = (key, columns = defaultTrafficColumns) =>
  isVisibleTrafficColumn(key, columns) ? columns.filter((column) => column !== key) : [...columns, key]

export const isHeaderColumnEnabled = (column) => column.enabled !== false

export function headerColumnValue(entry, column) {
  const wanted = column.header.toLowerCase()
  const headers = column.response ? entry.responseHeaders : entry.headers
  return headers.filter(([name]) => name.toLowerCase() === wanted).map(([, value]) => value).join(', ')
}
