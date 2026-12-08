import React, { useEffect, useState } from 'react'
import { Cable } from 'lucide-react'
import { copyCaptureText } from './captureActions.js'
import { desktop, errorMessage } from './desktop.js'
import { ToolDialog } from './ToolSettings.jsx'

export default function McpSettings({ onClose }) {
  const [service, setService] = useState(undefined)
  const [port, setPort] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [copied, setCopied] = useState('')

  useEffect(() => {
    let active = true
    desktop.mcpInfo().then((result) => {
      if (!active) return
      setService(result)
      setPort(result.port)
    }).catch((problem) => { if (active) setError(errorMessage(problem)) })
    return () => { active = false }
  }, [])

  async function changeService(nextPort) {
    setBusy(true)
    setError('')
    setCopied('')
    try {
      const result = await desktop.setMcp(nextPort)
      setService(result)
      setPort(result.port)
    } catch (problem) {
      setError(errorMessage(problem))
    } finally {
      setBusy(false)
    }
  }

  async function copy(value, label) {
    setError('')
    setCopied('')
    try {
      await copyCaptureText(value)
      setCopied(`已复制${label}`)
    } catch (problem) {
      setError(errorMessage(problem))
    }
  }

  const loaded = service !== undefined
  const connection = service?.connection
  return <ToolDialog title="MCP 服务" icon={Cable} className="mcp-settings" onClose={onClose} error={error || service?.error}
    actions={<>
      {!connection && service?.autoStart && <button className="outline-button" type="button" disabled={busy}
        onClick={() => changeService(null)}>取消自动启动</button>}
      <button className={connection ? 'outline-button' : 'primary-button'} type="submit" form="mcp-settings"
        disabled={!loaded || busy}>{connection ? '停止服务' : '启动服务'}</button>
    </>}>
    <p>通过 Streamable HTTP 读取抓包的请求和响应，包括标头和正文。也可管理本地 Mock 和打开调试草稿。</p>
    <form id="mcp-settings" className="tool-fields" onSubmit={(event) => {
      event.preventDefault()
      changeService(connection ? null : Number(port))
    }} aria-busy={busy}>
      {!loaded ? <p role="status">{error ? '无法读取服务状态' : '正在读取服务状态…'}</p>
        : connection ? <>
          <div className="form-label">
            <label htmlFor="mcp-endpoint">服务地址</label>
            <div className="mcp-connection-field">
              <input id="mcp-endpoint" className="mono" readOnly value={connection.endpoint} />
              <button className="outline-button" type="button" disabled={busy}
                onClick={() => copy(connection.endpoint, '地址')}>复制地址</button>
            </div>
          </div>
          <div className="form-label">
            <label htmlFor="mcp-token">访问令牌</label>
            <div className="mcp-connection-field">
              <input id="mcp-token" className="mono" type="password" readOnly value={connection.token} />
              <button className="outline-button" type="button" disabled={busy}
                onClick={() => copy(connection.token, '令牌')}>复制令牌</button>
            </div>
          </div>
          <p>请求头填写 <code>Authorization: Bearer &lt;令牌&gt;</code>。每次启动生成新令牌。</p>
          <p role="status">{copied || '运行中 · 仅本机可访问'}</p>
        </> : <label className="form-label">本机端口
          <input className="mono" type="number" inputMode="numeric" min="1" max="65535" step="1" required
            value={port} disabled={busy} onChange={(event) => setPort(event.target.value)} />
          <span className="tool-pattern-note">启用后，MCP 服务会随 Hopxy 启动。</span>
        </label>}
    </form>
  </ToolDialog>
}
