import React, { useRef, useState } from 'react'
import { CirclePause } from 'lucide-react'
import { desktop, errorMessage } from './desktop.js'
import { ToolDialog } from './ToolSettings.jsx'

export default function BreakpointDialog({ hit }) {
  const response = hit.stage === 'response'
  const originalHeaders = hit.headers.map(([name, value]) => `${name}: ${value}`).join('\n')
  const [url, setUrl] = useState(hit.url)
  const [method, setMethod] = useState(hit.method)
  const [status, setStatus] = useState(hit.status)
  const [headers, setHeaders] = useState(originalHeaders)
  const [body, setBody] = useState(hit.body ?? '')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const working = useRef(false)

  async function resolve(mode) {
    if (working.current) return
    working.current = true
    setError('')
    setBusy(true)
    try {
      const decision = { cancel: mode === 'cancel' }
      if (mode === 'edit') {
        if (response && status !== hit.status) decision.status = status
        if (!response && url !== hit.url) decision.url = url
        if (!response && method !== hit.method) decision.method = method
        if (body !== (hit.body ?? '')) decision.body = body
        if (headers !== originalHeaders) {
          decision.headers = headers.split('\n').filter((line) => line.trim()).map((line) => {
            const separator = line.indexOf(':')
            if (separator <= 0) throw new Error('HTTP 标头格式应为「名称: 值」。')
            return [line.slice(0, separator).trim(), line.slice(separator + 1).trim()]
          })
        }
      }
      await desktop.resolveBreakpoint(hit.id, decision)
    } catch (problem) { setError(errorMessage(problem)) }
    finally { working.current = false; setBusy(false) }
  }

  return <ToolDialog title={response ? '响应已暂停' : '请求已暂停'} icon={CirclePause} error={error}
    onClose={() => resolve('pass')} actions={<>
      <button type="button" className="outline-button" disabled={busy} onClick={() => resolve('cancel')}>中止{response ? '响应' : '请求'}</button>
      <button type="button" className="outline-button" disabled={busy} onClick={() => resolve('pass')}>直接继续</button>
      <button type="button" className="primary-button" disabled={busy} onClick={() => resolve('edit')}>应用修改并继续</button>
    </>}>
    <div className="tool-fields">
      {response ? <>
        <p className="breakpoint-url mono">{hit.method} {hit.url}</p>
        <label className="form-label">响应码<input type="number" min="200" max="599" value={status || ''} onChange={(event) => setStatus(Number(event.target.value))} /></label>
      </> : <div className="breakpoint-line">
        <label className="form-label">方法<input className="mono" value={method} onChange={(event) => setMethod(event.target.value)} /></label>
        <label className="form-label">地址<input className="mono" value={url} onChange={(event) => setUrl(event.target.value)} /></label>
      </div>}
      <label className="form-label">HTTP 标头<textarea className="text-editor mono" rows="4" value={headers}
        spellCheck={false} onChange={(event) => setHeaders(event.target.value)} /></label>
      <label className="form-label">正文<textarea className="text-editor mono" rows="5" value={body}
        placeholder={hit.body == null ? '原正文为二进制、流式或超过 64 KB，可输入文本替换' : '暂无正文'}
        spellCheck={false} onChange={(event) => setBody(event.target.value)} /></label>
      <p>超过 60 秒会继续转发原始数据。</p>
    </div>
  </ToolDialog>
}
