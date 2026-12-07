const unix = /^(-?)(\d+)(?:\.(\d+))?$/
const secondsAndNanoseconds = /^(-?\d{9,10}):(\d{1,9})$/
const iso = /^\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})$/i

export function timestampMilliseconds(value) {
  if (typeof value !== 'number' && typeof value !== 'string') return null
  let text = String(value).trim()
  if (text.startsWith('"')) {
    try { text = JSON.parse(text).trim() } catch { return null }
  }
  if (iso.test(text)) {
    const time = Date.parse(text.replace(' ', 'T'))
    return Number.isFinite(time) ? time : null
  }

  const split = secondsAndNanoseconds.exec(text)
  if (split) {
    const [, seconds, nanoseconds] = split
    return Number(seconds) * 1000 + Math.floor(Number(nanoseconds) / 1000000)
  }

  const match = unix.exec(text)
  if (!match) return null
  const [, sign, digits, fraction = ''] = match
  const length = digits.length
  let time
  if (length === 9 || length === 10) {
    time = BigInt(digits) * 1000n + BigInt(fraction.slice(0, 3).padEnd(3, '0'))
  } else if (length === 12 || length === 13) time = BigInt(digits)
  else if (length === 15 || length === 16) time = BigInt(digits) / 1000n
  else if (length === 18 || length === 19) time = BigInt(digits) / 1000000n
  else return null

  return Number(sign ? -time : time)
}

export function localTimestampText(milliseconds) {
  const date = new Date(milliseconds)
  const pad = (number, width = 2) => String(number).padStart(width, '0')
  const day = [pad(date.getFullYear(), 4), pad(date.getMonth() + 1), pad(date.getDate())].join('-')
  const clock = [date.getHours(), date.getMinutes(), date.getSeconds()].map((unit) => pad(unit)).join(':')
  const millisecondsText = date.getMilliseconds() ? '.' + pad(date.getMilliseconds(), 3) : ''
  const offset = -date.getTimezoneOffset()
  const absolute = Math.abs(offset)
  const zone = 'UTC' + (offset < 0 ? '-' : '+') + pad(Math.floor(absolute / 60)) + ':' + pad(absolute % 60)
  return day + ' ' + clock + millisecondsText + ' ' + zone
}
