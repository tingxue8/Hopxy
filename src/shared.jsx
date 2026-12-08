import React, { useEffect, useMemo, useState } from 'react'
import { Braces, Check, Clock3, Copy, FileCode2, List, Plus, Trash2 } from 'lucide-react'
import { newId, statusText } from './mock.js'
import { formatDuration } from './format.js'
import { VirtualRows } from './VirtualRows.jsx'
import { copyCaptureText } from './captureActions.js'

export function saveStored(key, value) {
  localStorage.setItem(`relay-${key}`, JSON.stringify(value))
}

export function useStored(key, initial) {
  const [value, setValue] = useState(() => {
    try {
      const saved = localStorage.getItem(`relay-${key}`)
      return saved === null ? initial : JSON.parse(saved)
    } catch {
      return initial
    }
  })
  useEffect(() => {
    try {
      saveStored(key, value)
    } catch {
      // The workspace still works when storage is unavailable.
    }
  }, [key, value])
  return [value, setValue]
}

export function IconButton({ icon: Icon, label, size = 15, className = '', ...props }) {
  return <button type="button" title={label} aria-label={label} className={`icon-button ${className}`} {...props}><Icon size={size} aria-hidden="true" /></button>
}

export function Switch({ value, onChange, label, disabled }) {
  return <button type="button" role="switch" aria-checked={value} aria-label={label} title={label}
    disabled={disabled} className="switch" onClick={() => onChange(!value)}><span /></button>
}

const tabLabels = { All: '全部', Headers: 'Headers', Body: 'Body', Frames: 'Frames', Timing: 'Timing', Params: 'Params', Auth: 'Auth', 'Pre-script': 'Pre-script' }

export function Tabs({ items, value, onChange, label, className = '', labels, panelId }) {
  return (
    <div className={`tabs ${className}`} role="tablist" aria-label={label}>
      {items.map((item, index) => <button key={item} type="button" role="tab" aria-selected={value === item}
        id={panelId ? `${panelId}-${item}` : undefined} aria-controls={panelId}
        tabIndex={value === item ? 0 : -1}
        onKeyDown={(event) => {
          const next = { ArrowLeft: (index - 1 + items.length) % items.length, ArrowRight: (index + 1) % items.length, Home: 0, End: items.length - 1 }[event.key]
          if (next === undefined) return
          event.preventDefault()
          onChange(items[next])
          event.currentTarget.parentElement.children[next].focus()
        }}
        onClick={() => onChange(item)}>{labels?.[item] ?? tabLabels[item] ?? item}</button>)}
    </div>
  )
}

const statusLabels = { 101: '切换协议', 200: '成功', 201: '已创建', 204: '无内容', 301: '永久重定向', 302: '临时重定向', 304: '未修改', 400: '请求有误', 401: '未认证', 403: '禁止访问', 404: '未找到', 429: '请求过多', 500: '服务器内部错误', 502: '网关错误', 503: '服务不可用', 504: '网关超时' }

const statusGroups = {
  1: 'informational',
  2: 'success',
  3: 'redirect',
  4: 'warning',
  5: 'failure',
}

export function Status({ code, reason, label = false, appearance = 'badge', preferReason = false }) {
  const group = statusGroups[Math.trunc(code / 100)] ?? 'neutral'
  const description = (preferReason && reason) || statusLabels[code] || reason || statusText[code]
  const fullStatus = description ? `${code} ${description}` : String(code)

  if (appearance === 'dot') {
    return <span className={`status-code status-marker ${group}`} aria-hidden="true" title={fullStatus} />
  }

  return <span className={`status-code ${group}`} title={fullStatus}>
    {appearance === 'badge' && <i aria-hidden="true" />}{label ? fullStatus : code}
  </span>
}

export function Method({ value }) {
  return <span className={`method method-${value.toLowerCase()}`}>{value}</span>
}

export function Empty({ icon: Icon = FileCode2, title, children }) {
  return <div className="empty"><Icon size={24} strokeWidth={1.5} /><strong>{title}</strong>{children}</div>
}

export function HeaderTable({ rows }) {
  return <DataTable rows={rows} columns="minmax(0, 35%) minmax(0, 1fr)" empty={<Empty title="没有标头" icon={List} />} />
}

// A grid instead of a table: WebKit paints a fully selected table cell as one solid block,
// which looks like whole rows are selected. Grid rows only paint the text itself.
export function DataTable({ headers, rows, empty = null, columns = 'minmax(0, 33%) minmax(0, 1fr)', className = '' }) {
  if (!rows.length) return empty
  const width = headers?.length ?? rows[0]?.length ?? 2
  return <div className={`data-table mono${className ? ' ' + className : ''}`} role="table" data-selection-scope
    style={{ '--data-columns': columns }}>
    {headers && <div className="data-row data-head" role="row">
      {headers.map((header) => <span className="data-cell" role="columnheader" key={header}>{header}</span>)}
    </div>}
    {rows.map((row, index) => <div className="data-row" role="row" key={index}>
      {row.slice(0, width).map((value, column) => <span key={column} data-cell=""
        className={column === 0 ? 'data-cell data-key' : 'data-cell'}
        role={column === 0 ? 'rowheader' : 'cell'}>{value}</span>)}
    </div>)}
  </div>
}

const jsonTokens = /"(?:\\.|[^"\\])*"(?=\s*:)|"(?:\\.|[^"\\])*"|\b(?:true|false|null)\b|-?\b\d+(?:\.\d+)?(?:e[+-]?\d+)?\b/gi
function HighlightedLine({ line }) {
  const parts = []
  let offset = 0
  for (const match of line.matchAll(jsonTokens)) {
    parts.push(line.slice(offset, match.index))
    const token = match[0]
    const type = token.startsWith('"') ? (/^\s*:/.test(line.slice(match.index + token.length)) ? 'key' : 'string') : 'literal'
    parts.push(<span key={match.index} className={`token-${type}`}>{token}</span>)
    offset = match.index + token.length
  }
  parts.push(line.slice(offset))
  return parts
}

export function CodeView({ value, raw = false, renderLine }) {
  if (!value) return <Empty icon={Braces} title="没有正文" />
  const lines = useMemo(() => value.split('\n'), [value])
  // 原始正文（Raw / Text）允许长行自动折行，保证压缩成一行的响应也能看全。
  // 这种场景每行通常就是一个 DOM 节点，浏览器负责折行，不需要虚拟滚动。
  if (raw) return <div className="code-view code-view-wrap mono" data-selection-scope data-timestamp-text>
    {lines.map((line, index) => <div className="code-line" key={index}>
      <span className="line-number" data-line-number={index + 1} aria-hidden="true" />
      <code>{line}{line ? null : ' '}</code>
    </div>)}
  </div>
  const isJson = /^\s*[\[{]/.test(value)
  const longest = useMemo(() => lines.reduce((max, line) => Math.max(max, line.length), 0), [lines])
  return <VirtualRows count={lines.length} rowHeight={19} className="code-view mono" minWidth={`calc(${longest + 4}ch + 52px)`}
    data-selection-scope data-timestamp-text>
    {(index) => <div className="code-line" key={index}>
      <span className="line-number" data-line-number={index + 1} aria-hidden="true" />
      <code>{renderLine ? renderLine(lines[index]) : isJson ? <HighlightedLine line={lines[index]} /> : lines[index]}{lines[index] ? null : ' '}</code>
    </div>}
  </VirtualRows>
}

export function CopyButton({ value }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return undefined
    const timeout = setTimeout(() => setCopied(false), 950)
    return () => clearTimeout(timeout)
  }, [copied])
  return <IconButton label={copied ? '已复制' : '复制内容'} icon={copied ? Check : Copy} size={14} disabled={!value}
    onClick={async () => {
      try {
        await copyCaptureText(typeof value === 'function' ? await value() : value)
        setCopied(true)
      } catch {
        setCopied(false)
      }
    }} />
}

export function Timing({ timing, total }) {
  return <div className="timing" data-selection-scope>
    <div className="timing-intro"><Clock3 size={15} /><strong>Total</strong><span className="mono">{formatDuration(total)}</span></div>
    <div className="timing-track" aria-hidden="true">
      {timing.map((phase) => phase.ms > 0 && <i key={phase.short} style={{ width: `${100 * phase.ms / total}%`, background: phase.color }} />)}
    </div>
    <div className="timing-labels">
      {timing.map((phase) => <div key={phase.short}><i style={{ background: phase.color }} /><span>{phase.name}</span><span className="mono">{formatDuration(phase.ms)}</span></div>)}
    </div>
  </div>
}

export function KeyValueEditor({ rows, onChange, label, keyPlaceholder = '键', valuePlaceholder = '值' }) {
  function edit(id, patch) {
    onChange(rows.map((row) => row.id === id ? { ...row, ...patch } : row))
  }
  return <div className="key-value-editor" aria-label={label}>
    <div className="kv-grid kv-label"><span /><span>{keyPlaceholder}</span><span>{valuePlaceholder}</span><span /></div>
    {rows.map((row, index) => <div className="kv-grid" key={row.id}>
      <input type="checkbox" aria-label={`启用第 ${index + 1} 行`} checked={row.enabled}
        onChange={(event) => edit(row.id, { enabled: event.target.checked })} />
      <input className="mono" aria-label={`${keyPlaceholder} ${index + 1}`} placeholder={keyPlaceholder} value={row.key}
        onChange={(event) => edit(row.id, { key: event.target.value })} />
      <input className="mono" aria-label={`${valuePlaceholder} ${index + 1}`} placeholder={valuePlaceholder} value={row.value}
        onChange={(event) => edit(row.id, { value: event.target.value })} />
      <IconButton icon={Trash2} label={`删除第 ${index + 1} 行`} size={13} onClick={() => onChange(rows.filter((item) => item.id !== row.id))} />
    </div>)}
    <button className="plain-button kv-add" type="button" onClick={() => onChange([...rows, { id: newId(), key: '', value: '', enabled: true }])}>
      <Plus size={14} /> 添加一行
    </button>
  </div>
}
