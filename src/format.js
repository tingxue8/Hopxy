const sizeUnits = ['KB', 'MB', 'GB', 'TB']

const trim = (text) => text.includes('.') ? text.replace(/\.?0+$/, '') : text

export function formatBytes(bytes) {
  if (bytes === null || bytes === undefined || bytes === '') return '—'
  const value = Number(bytes)
  if (!Number.isFinite(value) || value < 0) return '—'
  if (value < 1024) return `${Math.round(value)} B`
  let size = value / 1024
  let unit = 0
  while (size >= 1024 && unit < sizeUnits.length - 1) {
    size /= 1024
    unit += 1
  }
  const digits = size < 10 ? 2 : size < 100 ? 1 : 0
  return `${trim(size.toFixed(digits))} ${sizeUnits[unit]}`
}

export function formatDuration(milliseconds) {
  if (milliseconds === null || milliseconds === undefined || milliseconds === '') return '—'
  const value = Number(milliseconds)
  if (!Number.isFinite(value) || value < 0) return '—'
  if (value < 1000) return `${trim((value >= 10 ? Math.round(value) : Math.round(value * 10) / 10).toFixed(1))} ms`
  const seconds = value / 1000
  if (seconds < 10) return `${trim(seconds.toFixed(2))} s`
  if (seconds < 100) return `${trim(seconds.toFixed(1))} s`
  const minutes = Math.floor(seconds / 60)
  const rest = Math.round(seconds % 60)
  return `${minutes}m ${String(rest).padStart(2, '0')}s`
}

const sizeFactors = { B: 1, KB: 1024, MB: 1024 ** 2, GB: 1024 ** 3, TB: 1024 ** 4 }

export function parseSize(text) {
  const match = /^([\d.]+)\s*(B|KB|MB|GB|TB)$/i.exec(String(text ?? '').trim())
  if (!match) return 0
  return Number.parseFloat(match[1]) * sizeFactors[match[2].toUpperCase()]
}
