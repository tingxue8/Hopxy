import React, { useEffect, useId, useMemo, useRef, useState } from 'react'
import { Columns3, Minus, Pencil, Plus } from 'lucide-react'
import { ToolDialog } from './ToolSettings.jsx'
import { IconButton, Tabs } from './shared.jsx'
import { errorMessage } from './desktop.js'
import {
  defaultTrafficColumns, fixedTrafficColumns, isHeaderColumnEnabled, isVisibleTrafficColumn,
  maxHeaderColumns, toggleTrafficColumn, trafficColumns,
} from './trafficColumns.js'

const presets = {
  request: ['Accept', 'Authorization', 'Content-Length', 'Content-Type', 'Cookie', 'Host', 'If-Modified-Since', 'User-Agent'],
  response: ['Cache-Control', 'Connection', 'Content-Encoding', 'Content-Length', 'Content-Type', 'ETag', 'Last-Modified', 'Server', 'Set-Cookie', 'Vary'],
}
const headerNamePattern = /^[!#$%&'*+.^_\x60|~0-9a-z-]+$/i
const labels = { headers: 'HTTP 标头', builtIn: '内置列' }

function catalog(entries, response) {
  const names = new Map(presets[response ? 'response' : 'request'].map((header) => [header.toLowerCase(), header]))
  for (const entry of entries) {
    for (const [name] of response ? entry.responseHeaders : entry.headers) {
      const key = name.toLowerCase()
      if (headerNamePattern.test(key) && !names.has(key)) names.set(key, name)
    }
  }
  return [...names.values()].sort((a, b) => a.localeCompare(b, 'en', { sensitivity: 'base' }))
}

function HeaderList({ response, candidates, columns, onEdit, onChange, limitReached, disabled }) {
  const title = response ? '响应头' : '请求头'
  const [selected, setSelected] = useState(null)
  const configured = new Set()
  const saved = columns.flatMap((column, index) => {
    if (column.response !== response) return []
    const name = column.header.toLowerCase()
    const key = configured.has(name) ? `duplicate-${index}-${name}` : `header-${name}`
    configured.add(name)
    return [{ key, index, column }]
  })
  const items = [
    ...saved,
    ...candidates.filter((name) => !configured.has(name.toLowerCase()))
      .map((header) => ({ key: `header-${header.toLowerCase()}`, column: { header, label: header, response, enabled: false } })),
  ].sort((a, b) => a.column.header.localeCompare(b.column.header, 'en', { sensitivity: 'base' }))
  const named = items.find(({ key }) => key === selected)
  const choice = named?.index != null ? named : null
  function toggle(item) {
    const { index, column } = item
    if (index == null) {
      onChange([...columns, { ...column, enabled: true }])
    } else {
      onChange(columns.map((row, position) => position === index ? { ...row, enabled: !isHeaderColumnEnabled(row) } : row))
    }
  }

  return <section className="column-header-list" aria-label={title}>
    <h3>{title}</h3>
    <div className="column-choices">
      {items.map((item) => <div key={item.key} className="column-choice" data-column-selected={item.key === selected}
        title={item.column.header} onClick={() => setSelected(item.key)}>
        <input type="checkbox" aria-label={item.column.label} checked={isHeaderColumnEnabled(item.column)}
          disabled={disabled || (item.index == null && limitReached)} onFocus={() => setSelected(item.key)} onChange={() => toggle(item)} />
        <span>{item.column.label}</span>
        {item.column.label !== item.column.header && <small>{item.column.header}</small>}
      </div>)}
    </div>
    <div className="column-list-actions">
      <IconButton icon={Plus} size={14} label={`添加${title}列`} disabled={disabled || limitReached} onClick={() => {
        onEdit({ response, index: null, header: '', label: '' })
      }} />
      <IconButton icon={Minus} size={14} label={`移除所选${title}列`} disabled={disabled || !choice} onClick={() => {
        onChange(columns.filter((_, index) => index !== choice.index))
        setSelected(null)
      }} />
      <IconButton icon={Pencil} size={13} label={`编辑所选${title}列`} disabled={disabled || !choice}
        onClick={() => onEdit({ ...choice.column, index: choice.index })} />
    </div>
  </section>
}

function HeaderEditor({ edit, onEdit, columns, onSave }) {
  const name = edit.header.trim()
  const label = edit.label.trim()
  const duplicate = columns.some((item, index) => index !== edit.index && item.response === edit.response
    && item.header.toLowerCase() === name.toLowerCase())
  const error = name && !headerNamePattern.test(name) ? '请输入有效的 HTTP 标头名称。'
    : duplicate ? '此来源已添加同名标头。'
    : new TextEncoder().encode(label || name).length > 80 ? '列名不能超过 80 字节。' : ''
  const field = useRef(null)
  useEffect(() => { field.current?.focus() }, [edit.response, edit.index])
  return <form className="column-editor" onSubmit={(event) => {
    event.preventDefault()
    if (name && !error) onSave({ header: name, label: label || name, response: edit.response, enabled: edit.enabled !== false })
  }}>
    <div className="column-editor-fields">
      <label className="form-label">{edit.response ? '响应头名称' : '请求头名称'}
        <input ref={field} value={edit.header} placeholder="X-Request-Id" aria-invalid={Boolean(error)}
          onChange={(event) => onEdit({ ...edit, header: event.target.value })} />
      </label>
      <label className="form-label">列名
        <input value={edit.label} placeholder="默认使用标头名称" maxLength={80}
          onChange={(event) => onEdit({ ...edit, label: event.target.value })} />
      </label>
      <div className="column-editor-actions">
        <button type="button" className="plain-button" onClick={() => onEdit(null)}>取消</button>
        <button type="submit" className="outline-button" disabled={!name || Boolean(error)}>应用</button>
      </div>
    </div>
    {error && <p className="column-editor-error" role="status">{error}</p>}
  </form>
}

export default function TrafficColumnsDialog({ entries, config, onSave, onClose }) {
  const [page, setPage] = useState('headers')
  const [builtIn, setBuiltIn] = useState(config.columns ?? defaultTrafficColumns)
  const [headers, setHeaders] = useState(config.headerColumns ?? [])
  const [edit, setEdit] = useState(null)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')
  const tabId = useId()
  const candidates = useMemo(() => [catalog(entries, false), catalog(entries, true)], [entries])
  const full = headers.length >= maxHeaderColumns

  async function save() {
    setError('')
    setSaving(true)
    try {
      await onSave({ columns: builtIn, headerColumns: headers })
      onClose()
    } catch (problem) {
      setError(errorMessage(problem))
      setSaving(false)
    }
  }

  return <ToolDialog title="自定义列" className="traffic-columns-dialog" icon={Columns3} error={error}
    onClose={() => { if (!saving) onClose() }} actions={<>
      <button type="button" className="outline-button" disabled={saving} onClick={onClose}>取消</button>
      <button type="button" className="primary-button" disabled={saving || Boolean(edit)} onClick={save}>{saving ? '保存中…' : '保存'}</button>
    </>}>
    <div className="column-dialog-tabs">
      <Tabs items={['headers', 'builtIn']} value={page} label="列类型" labels={labels} panelId={tabId}
        onChange={(next) => { if (!saving) { setPage(next); setEdit(null) } }} />
    </div>
    <div role="tabpanel" id={tabId} aria-labelledby={`${tabId}-${page}`}>
      {page === 'headers' ? <>
        <p className="column-dialog-description">勾选要显示在流量表中的请求头或响应头。</p>
        <div className="column-header-grid">
          {[false, true].map((response, index) => <HeaderList key={String(response)} response={response}
            columns={headers} candidates={candidates[index]} onEdit={setEdit} onChange={setHeaders}
            limitReached={full} disabled={saving || Boolean(edit)} />)}
        </div>
        {edit && <HeaderEditor edit={edit} onEdit={setEdit} columns={headers} onSave={(column) => {
          setHeaders(edit.index == null ? [...headers, column] : headers.map((existing, index) => index === edit.index ? column : existing))
          setEdit(null)
        }} />}
        <p className="column-dialog-limit">{headers.length} / {maxHeaderColumns} 自定义列</p>
      </> : <>
        <p className="column-dialog-description">选择要显示的流量信息。也可右键单击流量表的表头来切换。</p>
        <div className="column-builtin-grid">{trafficColumns.map(([key, label]) => <label className="column-choice" key={key}>
          <input type="checkbox" checked={isVisibleTrafficColumn(key, builtIn)} disabled={saving || fixedTrafficColumns.includes(key)}
            onChange={() => setBuiltIn((columns) => toggleTrafficColumn(key, columns))} />
          <span>{key === 'id' ? '编号' : label}</span>
        </label>)}</div>
      </>}
    </div>
  </ToolDialog>
}
