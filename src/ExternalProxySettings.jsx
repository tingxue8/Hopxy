import React, { useEffect, useState } from 'react'
import { Network } from 'lucide-react'
import { desktop, errorMessage } from './desktop.js'
import { Switch } from './shared.jsx'
import { ToolDialog } from './ToolSettings.jsx'

export const defaultExternalProxy = {
  enabled: false, protocol: 'http', host: '', port: 8080, username: '',
  bypassLocalhost: true, bypass: [], include: [], profiles: null, pacEnabled: false, pacUrl: '',
}

const protocolRows = [
  ['pac', '自动代理配置', 'PAC'],
  ['http', '网页代理', 'HTTP'],
  ['https', '安全网页代理', 'HTTPS'],
  ['socks5', 'SOCKS 代理', 'SOCKS5'],
]

function profilesFrom(settings) {
  const profiles = Object.fromEntries([
    ['http', 8080], ['https', 8080], ['socks5', 1080],
  ].map(([kind, port]) => {
    const saved = settings.profiles?.[kind]
    return [kind, { enabled: false, host: '', port, username: '', ...saved,
      ...(kind !== 'socks5' && { transport: saved ? saved.transport ?? kind : 'http' }) }]
  }))
  // Legacy profiles applied to both HTTP and HTTPS destinations.
  if (!settings.profiles && settings.host) {
    const kinds = settings.protocol === 'socks5' ? ['socks5'] : ['http', 'https']
    for (const kind of kinds) {
      profiles[kind] = { enabled: true, host: settings.host, port: settings.port, username: settings.username,
        ...(kind !== 'socks5' && { transport: settings.protocol }) }
    }
  }
  return profiles
}

const parseRules = (value) => value.split(/[\n,，]/).map((entry) => entry.trim()).filter(Boolean)

export default function ExternalProxySettings({ settings, enableOnOpen, onSave, onClose }) {
  const [draft, setDraft] = useState(() => ({ ...settings, enabled: enableOnOpen || settings.enabled, profiles: profilesFrom(settings) }))
  const [protocol, setProtocol] = useState(() => settings.pacEnabled ? 'pac'
    : Object.entries(profilesFrom(settings)).find(([, entry]) => entry.enabled)?.[0] ?? 'http')
  const [include, setInclude] = useState(() => (settings.include ?? []).join('\n'))
  const [bypass, setBypass] = useState(() => (settings.bypass ?? []).join('\n'))
  const [passwords, setPasswords] = useState({})
  const [status, setStatus] = useState(null)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const close = () => { if (!busy) onClose() }
  const selectedEndpoint = draft.profiles[protocol]

  useEffect(() => {
    let active = true
    desktop.externalStatus()
      .then((result) => { if (active) setStatus(result) })
      .catch((problem) => { if (active) setError(errorMessage(problem)) })
    return () => { active = false }
  }, [])

  function change(field, value) {
    setError('')
    setDraft((current) => ({ ...current, [field]: value }))
  }

  function changeEndpoint(kind, field, value) {
    setError('')
    setDraft((current) => ({ ...current, profiles: {
      ...current.profiles, [kind]: { ...current.profiles[kind], [field]: value },
    } }))
  }

  async function save(event) {
    event.preventDefault()
    const profiles = Object.fromEntries(Object.entries(draft.profiles).map(([kind, value]) => [kind, {
      ...value, host: value.host.trim(), port: Number(value.port), username: value.username.trim(),
    }]))
    setError('')
    if (draft.pacEnabled && !draft.pacUrl.trim()) {
      setProtocol('pac')
      setError('请填写 PAC 配置网址。')
      return
    }
    for (const [kind, entry] of Object.entries(profiles)) {
      if (!entry.enabled) continue
      if (!entry.host || !Number.isInteger(entry.port) || entry.port < 1 || entry.port > 65535) {
        setProtocol(kind)
        setError('请填写服务器地址与有效端口。')
        return
      }
    }
    setBusy(true)
    try {
      await onSave({
        ...defaultExternalProxy,
        ...draft,
        profiles,
        pacUrl: draft.pacUrl.trim(),
        include: parseRules(include),
        bypass: parseRules(bypass),
      }, Object.fromEntries(Object.entries(passwords).filter(([kind, value]) => value && profiles[kind].username)))
      onClose()
    } catch (problem) {
      setError(errorMessage(problem))
    } finally {
      setBusy(false)
    }
  }

  return <ToolDialog title="外部代理设置" icon={Network} className="external-proxy-settings" error={error} onClose={close}
    actions={<>
      <button type="button" className="outline-button" disabled={busy} onClick={close}>取消</button>
      <button type="submit" className="primary-button" form="external-proxy-form" disabled={busy}>保存</button>
    </>}>
    <form id="external-proxy-form" onSubmit={save} noValidate>
      <fieldset className="tool-fields external-proxy-fields" disabled={busy}>
        <div className="external-proxy-option">
          <span>启用外部代理</span>
          <Switch value={draft.enabled} onChange={(value) => change('enabled', value)} label="启用外部代理" />
        </div>
        <div className="external-proxy-matrix">
          <div className="external-protocol-list" aria-label="代理协议">
            {protocolRows.map(([kind, label, tag]) => {
              const enabled = kind === 'pac' ? draft.pacEnabled : draft.profiles[kind].enabled
              return <div key={kind} className="external-protocol-row" data-selected={kind === protocol}>
                <input type="checkbox" checked={enabled} aria-label={`启用 ${tag}`}
                  disabled={kind === 'pac' && !enabled && status?.pacSupported !== true} onChange={(event) => {
                    setProtocol(kind)
                    if (kind === 'pac') change('pacEnabled', event.target.checked)
                    else changeEndpoint(kind, 'enabled', event.target.checked)
                  }} />
                <button type="button" aria-pressed={kind === protocol} onClick={() => setProtocol(kind)}>
                  <span>{label}</span><code>{tag}</code>
                </button>
              </div>
            })}
          </div>
          <section className="external-proxy-editor" aria-label={protocolRows.find(([kind]) => kind === protocol)[1]}>
            {protocol === 'pac' ? <>
              <label className="form-label">代理配置网址
                <input className="mono" type="url" value={draft.pacUrl} placeholder="https://proxy.example.com/config.pac"
                  onChange={(event) => change('pacUrl', event.target.value)} disabled={status?.pacSupported !== true} />
              </label>
              <p className="tool-pattern-note">{status?.pacSupported === false
                ? '自动代理配置由 macOS 客户端提供。' : '启用后由 PAC 决定使用代理还是直连。'}</p>
            </> : <>
              <div className="external-endpoint-fields">
                <label className="form-label">服务器
                  <input className="mono" value={selectedEndpoint.host} placeholder="proxy.example.com" spellCheck={false}
                    autoCapitalize="none" onChange={(event) => changeEndpoint(protocol, 'host', event.target.value)} />
                </label>
                <label className="form-label">端口
                  <input className="mono" type="number" min="1" max="65535" value={selectedEndpoint.port}
                    onChange={(event) => changeEndpoint(protocol, 'port', event.target.value)} />
                </label>
              </div>
              {protocol !== 'socks5' && <label className="form-label">到代理的连接方式
                <select value={selectedEndpoint.transport} onChange={(event) => changeEndpoint(protocol, 'transport', event.target.value)}>
                  <option value="http">HTTP</option>
                  <option value="https">通过 TLS 连接代理</option>
                </select>
              </label>}
              <div className="tool-number-grid">
                <label className="form-label">用户名（可选）
                  <input className="mono" value={selectedEndpoint.username} autoComplete="off" spellCheck={false}
                    onChange={(event) => changeEndpoint(protocol, 'username', event.target.value)} />
                </label>
                <label className="form-label">密码
                  <input className="mono" type="password" autoComplete="new-password" value={passwords[protocol] ?? ''}
                    placeholder={status?.passwordsRequired?.includes(protocol) ? '请输入本次运行密码' : '仅本次运行'}
                    disabled={!selectedEndpoint.username.trim()} onChange={(event) => setPasswords((current) => ({
                      ...current, [protocol]: event.target.value,
                    }))} />
                </label>
              </div>
            </>}
          </section>
        </div>
        <label className="form-label">包含列表
          <textarea className="text-editor mono" rows={2} value={include} spellCheck={false}
            placeholder="api.example.com, dev.example.com:3000" onChange={(event) => setInclude(event.target.value)} />
          <span className="tool-pattern-note">留空时，所有目标都可使用已启用的代理。</span>
        </label>
        <label className="form-label">绕过列表
          <textarea className="text-editor mono" rows={2} value={bypass} spellCheck={false}
            placeholder="*.internal.example.com, 192.168.1.10" onChange={(event) => setBypass(event.target.value)} />
          <span className="tool-pattern-note">绕过规则优先。支持 * 和 ?，以逗号或换行分隔。</span>
        </label>
        <div className="external-proxy-option">
          <span>始终直连本机回环地址</span>
          <Switch value={draft.bypassLocalhost} onChange={(value) => change('bypassLocalhost', value)} label="始终直连本机回环地址" />
        </div>
      </fieldset>
    </form>
  </ToolDialog>
}
