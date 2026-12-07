import React, { useEffect, useRef, useState } from 'react'
import { Pencil } from 'lucide-react'
import { errorMessage } from './desktop.js'

export function validateProxyBinding(bindAddress, port) {
  const address = String(bindAddress).trim()
  const parts = address.split('.')
  if (parts.length !== 4 || parts.some((part) => !/^\d{1,3}$/.test(part) || Number(part) > 255)) {
    throw new Error('请输入有效的 IPv4 监听地址。')
  }
  const normalized = parts.map(Number)
  const [a, b] = normalized
  if (!(normalized.every((part) => part === 0) || a === 127 || a === 10 ||
    (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168))) {
    throw new Error('请输入 0.0.0.0、本机回环地址或局域网 IPv4 地址。')
  }
  const number = Number(port)
  if (!/^\d+$/.test(String(port)) || !Number.isInteger(number) || number < 1 || number > 65535) {
    throw new Error('端口须为 1–65535 之间的整数。')
  }
  return { bindAddress: normalized.join('.'), port: number }
}

export default function ProxyStatus({ info, active, feedback, onOpen, onSave, onAdvanced, systemBusy, onSystemProxy }) {
  const [open, setOpen] = useState(false)
  const [editing, setEditing] = useState(false)
  const [port, setPort] = useState('')
  const [bindAddress, setBindAddress] = useState('')
  const [error, setError] = useState('')
  const [saving, setSaving] = useState(false)
  const container = useRef(null)
  const trigger = useRef(null)
  const edit = useRef(null)
  const input = useRef(null)
  const listening = active ? '监听中' : info.error ? '监听失败' : '已暂停'

  function close(restoreFocus) {
    setOpen(false)
    setEditing(false)
    setError('')
    if (restoreFocus) trigger.current?.focus()
  }

  useEffect(() => {
    if (!open) return undefined
    function outside(event) {
      if (!container.current?.contains(event.target) && !saving) close(false)
    }
    document.addEventListener('pointerdown', outside)
    return () => document.removeEventListener('pointerdown', outside)
  }, [open, saving])

  useEffect(() => {
    if (!open) return
    if (editing) {
      input.current?.focus()
      input.current?.select()
    } else {
      edit.current?.focus()
    }
  }, [open, editing])

  function startEditing() {
    setPort(String(info.port))
    setBindAddress(info.bindAddress)
    setError('')
    setEditing(true)
  }

  async function save(event) {
    event.preventDefault()
    if (saving) return
    setSaving(true)
    setError('')
    try {
      await onSave(validateProxyBinding(bindAddress, port))
      setEditing(false)
    } catch (problem) {
      setError(errorMessage(problem))
    } finally {
      setSaving(false)
    }
  }

  return <div ref={container} className="proxy-status" data-tauri-drag-region="false">
    <button ref={trigger} type="button" className={`proxy-button${active ? ' on' : ''}${feedback ? ' copied' : ''}`} aria-label={`代理状态，${listening} ${info.address}`}
      aria-haspopup="dialog" aria-expanded={open} aria-controls="proxy-status-panel" data-tauri-drag-region="false"
      title="代理设置" onClick={() => {
        if (saving) return
        if (open) close(false)
        else { setOpen(true); onOpen() }
      }}>
      <span className="proxy-light" aria-hidden="true" /><span className="proxy-state-label">{listening}</span><span className="proxy-address mono">{info.address}</span>
    </button>
    <span className="proxy-copy-feedback" role="status">{feedback}</span>
    {open && <div id="proxy-status-panel" className="proxy-popover" role="dialog" aria-label="代理设置"
      data-tauri-drag-region="false" onKeyDown={(event) => {
        if (event.key !== 'Escape' || saving) return
        event.stopPropagation()
        if (editing) { setEditing(false); setError('') } else close(true)
      }}>
      <form onSubmit={save} noValidate>
        <div className="proxy-details">
          <span>连接 IP</span><span className="mono">{info.ip}</span>
          <label htmlFor={editing ? 'proxy-listen-port' : undefined}>监听端口</label>
          {editing
            ? <input id="proxy-listen-port" ref={input} className="mono" inputMode="numeric" value={port} disabled={saving}
              onChange={(event) => { setPort(event.target.value); setError('') }} />
            : <span className="proxy-port"><span className="mono">{info.port}</span>
              <button ref={edit} className="icon-button" type="button" aria-label="编辑代理设置" title="编辑代理设置" onClick={startEditing}><Pencil size={13} /></button>
            </span>}
          <label htmlFor={editing ? 'proxy-bind-address' : undefined}>监听地址</label>
          {editing
            ? <input id="proxy-bind-address" className="mono" value={bindAddress} spellCheck={false} disabled={saving}
              onChange={(event) => { setBindAddress(event.target.value); setError('') }} />
            : <span className="mono">{info.bindAddress}</span>}
          {typeof info.systemProxy === 'boolean' && <>
            <span>系统代理</span><span>{info.systemProxy
              ? info.systemProxyCanRestore ? '已接管' : '已指向 Hopxy'
              : '未接管'}</span>
          </>}
        </div>
        {(error || info.error || info.systemProxyError) &&
          <p role="alert" className="proxy-popover-error">{error || info.error || info.systemProxyError}</p>}
        <div className="proxy-popover-actions">
          {editing ? <>
            <button className="outline-button" type="button" disabled={saving} onClick={() => { setEditing(false); setError('') }}>取消</button>
            <button className="primary-button" type="submit" disabled={saving}>{saving ? '正在应用…' : '保存'}</button>
          </> : <>
            {info.systemProxyCanRestore &&
              <button className="outline-button" type="button" disabled={systemBusy} onClick={() => onSystemProxy(false)}>恢复系统代理</button>}
            {active && info.systemProxy === false && !info.systemProxyCanRestore &&
              <button className="outline-button" type="button" disabled={systemBusy} onClick={() => onSystemProxy(true)}>接管系统代理</button>}
            <button className="outline-button" type="button" onClick={() => { close(true); onAdvanced() }}>高级设置…</button>
          </>}
        </div>
      </form>
    </div>}
  </div>
}
