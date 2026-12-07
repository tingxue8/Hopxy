import React, { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { Check, ChevronRight, StickyNote } from 'lucide-react'
import { captureColors } from './captureActions.js'
import { ToolDialog } from './ToolSettings.jsx'

const margin = 6
const getItems = (panel) => [...(panel?.querySelectorAll('button[role^="menuitem"]:not(:disabled)') ?? [])]

export function CaptureNote({ entry, onSave, onClose }) {
  const [note, setNote] = useState(entry.note ?? '')
  const submit = (event) => { event.preventDefault(); onSave(note.trim()) }
  return <ToolDialog title="请求备注" icon={StickyNote} onClose={onClose} actions={<>
    <button type="button" className="outline-button" onClick={onClose}>取消</button>
    <button type="submit" form="capture-note-form" className="primary-button">保存</button>
  </>}>
    <form id="capture-note-form" className="capture-note-form" onSubmit={submit}>
      <label className="form-label">备注
        <textarea className="text-editor" rows={3} maxLength={500} autoFocus
          value={note} onChange={(event) => setNote(event.target.value)} />
      </label>
    </form>
  </ToolDialog>
}

export default function CaptureMenu({ target, replayable, pinned, note, highlight, ssl, tools, hasBody, onAction, onDismiss }) {
  const groups = [
    [
      { id: 'copy-url', label: '复制网址' },
      { id: 'copy-curl', label: '复制 cURL', disabled: !replayable },
      { id: 'copy-cell', label: '复制单元格值', disabled: target.cell === '' },
    ],
    [{ id: 'copy-as', label: '复制为', children: [
      { id: 'copy-request', label: 'HTTP 请求文本', disabled: !replayable },
      { id: 'copy-response', label: '响应正文', disabled: !hasBody },
      { id: 'copy-json', label: '抓包 JSON' },
    ] }],
    [
      { id: 'replay', label: '重放', disabled: !replayable },
      { id: 'edit-replay', label: '编辑并重放…', disabled: !replayable },
    ],
    [
      { id: 'pin', label: pinned ? '取消固定' : '固定到文件夹', disabled: !replayable && !pinned },
      { id: 'save', label: '保存此请求', disabled: !replayable },
    ],
    ...(tools.length ? [[{ id: 'tools', label: '工具', children: tools }]] : []),
    [
      { id: 'note', label: note ? '编辑备注…' : '添加备注…' },
      { id: 'highlight', label: '高亮', children: [
        { id: 'clear-highlight', label: '无高亮', checked: !highlight },
        ...captureColors.map(([color, label]) => ({ id: 'highlight-color', value: color, label, color, checked: highlight === color })),
      ] },
    ],
    [{ id: 'export', label: '导出', children: [
      { id: 'export-har', label: 'HAR 文件' },
      { id: 'export-json', label: '抓包 JSON' },
      { id: 'export-body', label: '响应正文', disabled: !hasBody },
    ] }],
    [{ id: 'delete', label: '删除', danger: true }],
    ...(ssl !== undefined ? [[{ id: 'ssl', label: ssl ? '禁用 SSL 代理' : '启用 SSL 代理' }]] : []),
  ]
  return <ContextMenu target={target} label="请求操作" groups={groups} onAction={onAction} onDismiss={onDismiss} />
}

export function CaptureBatchMenu({ target, count, replayable, onAction, onDismiss }) {
  const groups = [
    [{ id: 'copy-urls', label: `复制 ${count} 个网址` }],
    [
      { id: 'replay', label: `重放 ${count} 个请求`, disabled: !replayable },
      { id: 'save', label: `保存 ${count} 个请求`, disabled: !replayable },
    ],
    [{ id: 'highlight', label: '高亮', children: [
      { id: 'clear-highlight', label: '清除高亮' },
      ...captureColors.map(([color, label]) => ({ id: 'highlight-color', value: color, label, color })),
    ] }],
    [{ id: 'export', label: '导出选中请求', children: [
      { id: 'export-har', label: 'HAR 文件' },
      { id: 'export-json', label: '抓包 JSON' },
    ] }],
    [{ id: 'delete', label: `删除 ${count} 个请求`, danger: true }],
  ]
  return <ContextMenu target={target} label="请求批量操作" groups={groups} onAction={onAction} onDismiss={onDismiss} />
}

export function ContextMenu({ target, label, groups, onAction, onDismiss, className = '' }) {
  const main = useRef(null)
  const nested = useRef(null)
  const subTrigger = useRef(null)
  const closeTimer = useRef(null)
  const [submenu, setSubmenu] = useState(null)
  const [position, setPosition] = useState({ left: target.x, top: target.y })
  const [nestedPosition, setNestedPosition] = useState(null)
  const nestedFocus = useRef(false)
  const handleDismiss = useRef(onDismiss)
  handleDismiss.current = onDismiss

  useLayoutEffect(() => {
    const { width, height } = main.current.getBoundingClientRect()
    setPosition({
      left: Math.max(margin, Math.min(target.align === 'end' ? target.x - width : target.x, window.innerWidth - width - margin)),
      top: Math.max(margin, Math.min(target.above != null && target.y + height > window.innerHeight - margin
        ? target.above - height : target.y, window.innerHeight - height - margin)),
    })
    const checked = target.keyboard && main.current.querySelector('button[aria-checked="true"]:not(:disabled)')
    const focus = target.keyboard ? checked || getItems(main.current)[0] : main.current
    focus?.focus({ preventScroll: true })
  }, [target])

  useLayoutEffect(() => {
    if (!submenu || !nested.current) return
    const anchor = subTrigger.current.getBoundingClientRect()
    const { width, height } = nested.current.getBoundingClientRect()
    setNestedPosition({
      left: anchor.right + width <= window.innerWidth - margin ? anchor.right - 3 : Math.max(margin, anchor.left - width + 3),
      top: Math.max(margin, Math.min(anchor.top - 4, window.innerHeight - height - margin)),
    })
    if (nestedFocus.current) getItems(nested.current)[0]?.focus({ preventScroll: true })
  }, [submenu])

  useEffect(() => {
    const inside = (node) => main.current?.contains(node) || nested.current?.contains(node)
    const outside = (event) => { if (!inside(event.target) && !target.trigger?.contains(event.target)) handleDismiss.current(false) }
    const resize = () => handleDismiss.current(false)
    const anchorBounds = target.trigger?.getBoundingClientRect()
    const scroll = (event) => {
      if (inside(event.target)) return
      if (anchorBounds) {
        const current = target.trigger.getBoundingClientRect()
        if (current.left === anchorBounds.left && current.top === anchorBounds.top) return
      }
      handleDismiss.current(false)
    }
    document.addEventListener('pointerdown', outside, true)
    document.addEventListener('focusin', outside)
    document.addEventListener('scroll', scroll, true)
    window.addEventListener('resize', resize)
    window.addEventListener('blur', resize)
    return () => {
      clearTimeout(closeTimer.current)
      document.removeEventListener('pointerdown', outside, true)
      document.removeEventListener('focusin', outside)
      document.removeEventListener('scroll', scroll, true)
      window.removeEventListener('resize', resize)
      window.removeEventListener('blur', resize)
    }
  }, [target.trigger])

  function dismissSubmenu() {
    setSubmenu(null)
    setNestedPosition(null)
  }

  function scheduleClose() {
    clearTimeout(closeTimer.current)
    closeTimer.current = setTimeout(dismissSubmenu, 180)
  }

  function openSubmenu(id, trigger, focus) {
    clearTimeout(closeTimer.current)
    nestedFocus.current = focus
    subTrigger.current = trigger
    if (submenu === id) {
      if (focus) getItems(nested.current)[0]?.focus({ preventScroll: true })
      return
    }
    setNestedPosition(null)
    setSubmenu(id)
  }

  function select(id, value, restoreFocus) {
    onDismiss(restoreFocus)
    onAction(id, value)
  }

  function keys(event, inSubmenu) {
    const list = getItems(event.currentTarget)
    const index = list.indexOf(document.activeElement)
    let targetItem
    switch (event.key) {
      case 'ArrowDown': targetItem = list[(index + 1) % list.length]; break
      case 'ArrowUp': targetItem = list[(index < 0 ? list.length - 1 : (index - 1 + list.length) % list.length)]; break
      case 'Home': targetItem = list[0]; break
      case 'End': targetItem = list.at(-1); break
      case 'ArrowRight':
        if (event.target.dataset.submenu) openSubmenu(event.target.dataset.submenu, event.target, true)
        break
      case 'ArrowLeft':
      case 'Escape':
        if (inSubmenu) {
          dismissSubmenu()
          subTrigger.current?.focus({ preventScroll: true })
        } else onDismiss(true)
        break
      case 'Tab': onDismiss(true); break
      default: return
    }
    event.preventDefault()
    targetItem?.focus()
  }

  const active = groups.flat().find(({ id }) => id === submenu)

  function row(item, checkColumn) {
    const expandable = Boolean(item.children)
    const checkable = item.radio || item.checkbox
    return <button key={item.id + (item.value ?? '')} type="button"
      role={item.radio ? 'menuitemradio' : item.checkbox ? 'menuitemcheckbox' : 'menuitem'}
      aria-checked={checkable ? Boolean(item.checked) : undefined} tabIndex={-1} disabled={item.disabled}
      className={item.danger ? 'capture-menu-danger' : undefined}
      data-submenu={expandable ? item.id : undefined} aria-haspopup={expandable ? 'menu' : undefined}
      aria-expanded={expandable ? submenu === item.id : undefined}
      onPointerEnter={(event) => { if (expandable) openSubmenu(item.id, event.currentTarget, false) }}
      onClick={(event) => expandable ? openSubmenu(item.id, event.currentTarget, true) : select(item.id, item.value, event.detail === 0)}>
      {checkColumn && <span className="capture-menu-check">{item.checked && <Check size={12}
        aria-hidden={checkable || undefined} aria-label={checkable ? undefined : '已选中'} />}</span>}
      {item.color && <span className="capture-color-dot" data-color={item.color} aria-hidden="true" />}
      <span className="capture-menu-label">{item.label}</span>
      {expandable && <ChevronRight size={13} aria-hidden="true" />}
    </button>
  }

  const menuRows = (items) => {
    const checkColumn = items.some((item) => item.checked != null)
    return items.map((item) => row(item, checkColumn))
  }

  return createPortal(<>
    <div className={`capture-menu ${className}`} role="menu" aria-label={label} tabIndex={-1} style={position} ref={main} onKeyDown={(event) => keys(event, false)}>
      {groups.map((group, index) => <div key={group[0].id} className={index ? 'capture-menu-group' : undefined}
        role="group" onPointerOver={(event) => {
          const sub = event.target.closest('[data-submenu]')
          if (!sub && submenu) scheduleClose()
        }}>{menuRows(group)}</div>)}
    </div>
    {active && <div className="capture-menu capture-submenu" role="menu" aria-label={active.label} ref={nested}
      style={nestedPosition ?? { left: position.left, top: position.top, visibility: 'hidden' }} onKeyDown={(event) => keys(event, true)}
      onPointerEnter={() => clearTimeout(closeTimer.current)} onPointerLeave={scheduleClose}>{menuRows(active.children)}</div>}
  </>, target.portal ?? document.body)
}
