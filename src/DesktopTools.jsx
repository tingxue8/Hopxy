import React, { useEffect, useRef, useState } from 'react'
import { Globe2, Settings2 } from 'lucide-react'
import { errorMessage } from './desktop.js'
import { ToolDialog } from './ToolSettings.jsx'

export function DemoToolsMenu({ onOpen }) {
  const wrapper = useRef(null)
  const trigger = useRef(null)
  const [open, setOpen] = useState(false)
  useEffect(() => {
    if (!open) return undefined
    const outside = (event) => {
      if (!wrapper.current?.contains(event.target)) setOpen(false)
    }
    const escape = (event) => {
      if (event.key !== 'Escape') return
      setOpen(false)
      trigger.current?.focus()
    }
    document.addEventListener('pointerdown', outside)
    document.addEventListener('keydown', escape)
    return () => {
      document.removeEventListener('pointerdown', outside)
      document.removeEventListener('keydown', escape)
    }
  }, [open])

  return <div className="toolbar-menu" ref={wrapper}>
    <button ref={trigger} type="button" className="icon-button tools-button" aria-expanded={open}
      aria-controls="tool-actions" aria-label="工具" title="工具" onClick={() => setOpen(!open)}><Settings2 size={15} aria-hidden="true" /></button>
    <div id="tool-actions" className="toolbar-menu-items" role="group" aria-label="工具菜单" hidden={!open}>
      <button type="button" onClick={() => {
        setOpen(false)
        trigger.current?.focus()
        onOpen()
      }}>配置演示证书…</button>
    </div>
  </div>
}

export function DesktopDialog({ hosts, saveHosts, onClose }) {
  const [draft, setDraft] = useState(hosts.join('\n'))
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const close = () => { if (!busy) onClose() }
  return <ToolDialog title="HTTPS 抓包主机" icon={Globe2} className="certificate-settings" error={error} onClose={close}
    actions={<>
      <button type="button" className="outline-button" disabled={busy} onClick={close}>取消</button>
      <button type="submit" className="primary-button" disabled={busy} form="https-host-form">保存主机</button>
    </>}>
    <form id="https-host-form" onSubmit={async (event) => {
      event.preventDefault()
      setBusy(true)
      setError('')
      try {
        await saveHosts(draft.split(/[\n,]/).map((host) => host.trim()).filter(Boolean))
        onClose()
      } catch (problem) { setError(errorMessage(problem)) }
      finally { setBusy(false) }
    }}>
      <label className="form-label">主机名或 IP 地址
        <textarea className="text-editor mono https-host-editor" value={draft} onChange={(event) => setDraft(event.target.value)}
          placeholder={'localhost\napi.example.test'} spellCheck="false" />
      </label>
      <p>每行填写一个主机名、IP 地址或通配域名。用 <code>!api.example.test</code> 排除一个主机。</p>
    </form>
  </ToolDialog>
}
