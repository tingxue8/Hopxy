import React, { useEffect, useState } from 'react'
import { ArrowDown, ArrowUp } from 'lucide-react'
import { desktop } from './desktop.js'

function formatRate(bytes) {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB/s`
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(1)} MB/s`
  if (bytes >= 1e3) return `${(bytes / 1e3).toFixed(1)} KB/s`
  return `${Math.round(bytes)} B/s`
}

export default function NetworkSpeed() {
  const [rates, setRates] = useState([0, 0])
  useEffect(() => {
    let disposed = false
    let timer
    let previous
    async function sample() {
      try {
        const snapshot = await desktop.networkSnapshot()
        if (disposed) return
        const now = performance.now()
        if (previous) {
          const seconds = (now - previous.at) / 1000
          setRates([
            Math.max(0, snapshot.uploaded - previous.uploaded) / seconds,
            Math.max(0, snapshot.downloaded - previous.downloaded) / seconds,
          ])
        }
        previous = { ...snapshot, at: now }
      } catch {
        if (disposed) return
        setRates([0, 0])
        previous = undefined
      }
      timer = setTimeout(sample, 1000)
    }
    sample()
    return () => {
      disposed = true
      clearTimeout(timer)
    }
  }, [])

  return <div className="network-speed mono" role="group" aria-label="代理实时网络速率">
    {[[ArrowUp, '上传速率', rates[0]], [ArrowDown, '下载速率', rates[1]]].map(([Icon, label, value]) =>
      <span key={label} title={label}>
        <Icon size={12} aria-hidden="true" />
        <span className="sr-only">{label} </span><span>{formatRate(value)}</span>
      </span>)}
  </div>
}
