import React, { useEffect, useState } from 'react'
import { ContextMenu } from './CaptureMenu.jsx'
import { copyCaptureText } from './captureActions.js'
import { localTimestampText, timestampMilliseconds } from './localTimestamp.js'

export const timestampCopyFailedEvent = 'relay:timestamp-copy-failed'

export function TimestampMenu({ target, time, shown, onToggle, onDismiss }) {
  const formatted = localTimestampText(time)
  const copy = { id: 'copy', label: '拷贝 ' + formatted }
  const groups = onToggle
    ? [[{ id: 'toggle', label: shown ? '隐藏本地时间' : '显示本地时间' }], [copy]]
    : [[copy]]
  return <ContextMenu target={target} label="时间戳" className="timestamp-menu" groups={groups} onDismiss={onDismiss}
    onAction={(action) => {
      if (action === 'toggle') onToggle()
      else copyCaptureText(formatted).catch(() => window.dispatchEvent(new Event(timestampCopyFailedEvent)))
    }} />
}

export function SelectedTimestampMenu() {
  const [menu, setMenu] = useState(null)

  useEffect(() => {
    function inspectSelection(event) {
      if (event.defaultPrevented || !(event.target instanceof Element)) return
      const body = event.target.closest('[data-timestamp-text]')
      if (!body) return
      let text
      if (body instanceof HTMLTextAreaElement) {
        text = body.value.slice(body.selectionStart, body.selectionEnd)
      } else {
        const selection = document.getSelection()
        if (!selection || !body.contains(selection.anchorNode) || !body.contains(selection.focusNode)) return
        text = selection.toString()
      }
      const time = timestampMilliseconds(text)
      if (time === null) return
      event.preventDefault()
      const { left, top } = body.getBoundingClientRect()
      setMenu({ time, target: { x: event.clientX || left, y: event.clientY || top, trigger: body, portal: body.closest('dialog[open]') } })
    }

    document.addEventListener('contextmenu', inspectSelection)
    return () => document.removeEventListener('contextmenu', inspectSelection)
  }, [])

  return menu && <TimestampMenu {...menu} onDismiss={() => setMenu(null)} />
}
