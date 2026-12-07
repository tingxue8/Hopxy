import React, { useRef, useState } from 'react'
import { ShieldCheck } from 'lucide-react'
import { desktop, errorMessage } from './desktop.js'
import { ToolDialog } from './ToolSettings.jsx'

const titles = {
  system: '安装 Hopxy 根证书',
  java: '在 Java VM 上安装证书',
  simulator: '安装开发证书',
  firefox: '在 Firefox 中安装证书',
  custom: '添加自定义证书',
  reset: '重置 Hopxy 根证书',
  sync: '同步 Hopxy 根证书名称',
  restore: '恢复旧版根证书',
}

export default function CertificateSettings({ mode, platform, onClose, onSuccess }) {
  const [location, setLocation] = useState('')
  const [password, setPassword] = useState('')
  const [certificate, setCertificate] = useState(null)
  const [key, setKey] = useState(null)
  const [error, setError] = useState('')
  const [keychainPresent, setKeychainPresent] = useState(null)
  const [busy, setBusy] = useState(false)
  const working = useRef(false)
  const close = () => { if (!working.current) onClose() }
  const change = mode === 'reset' || mode === 'custom'
  const sync = mode === 'sync' || mode === 'restore'
  const needsLocation = mode === 'java' || (mode === 'firefox' && platform !== 'windows')

  async function run() {
    if (working.current) return
    working.current = true
    setBusy(true)
    setError('')
    try {
      if (mode === 'custom') {
        if (certificate.size > 64 * 1024 || key.size > 64 * 1024) throw new Error('证书或私钥文件超过 64 KB。')
        const info = await desktop.changeRoot(await certificate.text(), await key.text())
        onSuccess('已启用自定义根证书，请在调试设备上重新安装。', info)
      } else if (mode === 'reset') {
        const info = await desktop.changeRoot()
        onSuccess('已生成新的 Hopxy 根证书，请在调试设备上重新安装。', info)
      } else if (sync) {
        const info = await desktop.syncRootName(mode)
        onSuccess(mode === 'sync' ? '当前根证书为 Hopxy Local Debug Root。' : '已恢复旧版根证书。', info)
      } else {
        await desktop.installRoot(mode, location || null, mode === 'java' ? (password || 'changeit') : null)
        onSuccess('已安装 Hopxy 根证书')
      }
    } catch (problem) {
      setError(errorMessage(problem))
    } finally {
      working.current = false
      setBusy(false)
    }
  }

  async function pickLocation() {
    setError('')
    try {
      const selected = await desktop.pickToolFile(mode)
      if (selected) setLocation(selected)
    } catch (problem) { setError(errorMessage(problem)) }
  }

  async function openKeychain() {
    if (working.current) return
    working.current = true
    setBusy(true)
    setError('')
    try {
      setKeychainPresent(await desktop.openRootInKeychain())
    } catch (problem) {
      setError(errorMessage(problem))
    } finally {
      working.current = false
      setBusy(false)
    }
  }

  const unsupported = mode === 'simulator' && platform !== 'macos'
  const ready = !busy && !unsupported && (!needsLocation || location) && (mode !== 'custom' || (certificate && key))
  return <ToolDialog title={titles[mode]} icon={ShieldCheck} error={error} onClose={close} className="certificate-settings"
    actions={<>
      <button type="button" className="outline-button" disabled={busy} onClick={close}>取消</button>
      {mode === 'system' && platform === 'macos' &&
        <button type="button" className="outline-button" disabled={busy} onClick={openKeychain}>在钥匙串中打开证书</button>}
      <button type="button" className="primary-button" disabled={!ready} onClick={run}>
        {busy ? '正在处理…' : ({ reset: '重置并生成新证书', custom: '导入并启用', sync: '生成并启用 Hopxy 证书', restore: '恢复旧版证书' })[mode] ?? '安装并信任'}
      </button>
    </>}>
    {mode === 'system' && <>
      <p>将 Hopxy 根证书直接安装到{platform === 'macos' ? ' macOS 系统钥匙串' : platform === 'windows' ? ' Windows 当前用户的根证书库' : '系统信任库'}。请按系统提示授权。</p>
      {platform === 'macos' && <p>首次安装时，macOS 可能分别要求授权写入钥匙串和信任证书。请在系统窗口中确认。</p>}
      <p>安装后可从「工具 → SSL 代理列表」选择需要解密的测试主机。</p>
      {keychainPresent !== null && <p role="status">
        {keychainPresent ? '证书已在系统钥匙串中。' : '请在系统窗口里将证书添加到「系统」钥匙串。'}
        双击 Hopxy Local Debug Root（旧版证书显示为 Relay Local Debug Root），在「信任」中将「安全套接字层（SSL）」设为「始终信任」。
      </p>}
    </>}
    {mode === 'java' && <p>请选择测试应用使用的 Java 信任库。Hopxy 会通过 JDK 的 keytool 安装根证书。</p>}
    {mode === 'firefox' && <p>{platform === 'windows' ? '证书会加入 Windows 信任库，Firefox 可通过系统信任使用它。'
      : '请选择包含 cert9.db 的 Firefox 配置文件夹。可通过 about:profiles 找到该文件夹。本机需安装 NSS certutil。'}</p>}
    {mode === 'simulator' && <p>{unsupported ? 'iOS 模拟器证书安装适用于 macOS。' : '启动 Xcode 的 iOS 模拟器后，Hopxy 会将根证书直接加入模拟器钥匙串。'}</p>}
    {needsLocation && !unsupported && <div className="tool-fields">
      <label className="form-label">{mode === 'java' ? 'Java 信任库' : 'Firefox 配置文件夹'}
        <span className="tool-file-row">
          <input value={location} readOnly className="mono" placeholder="尚未选择" />
          <button type="button" className="outline-button" disabled={busy} onClick={pickLocation}>选择…</button>
        </span>
      </label>
      {mode === 'java' && <label className="form-label">信任库密码
        <input type="password" value={password} placeholder="默认密码 changeit" autoComplete="off"
          onChange={(event) => setPassword(event.target.value)} />
      </label>}
    </div>}
    {mode === 'custom' && <div className="tool-fields">
      <label className="form-label">PEM 根证书<input type="file" accept=".pem,.crt,.cer" onChange={(event) => setCertificate(event.target.files[0])} /></label>
      <label className="form-label">匹配的 PEM 私钥<input type="file" accept=".pem,.key" onChange={(event) => setKey(event.target.files[0])} /></label>
    </div>}
    {change && <p>当前代理会切换到新根证书。已安装旧证书的设备需重新安装并信任新证书。</p>}
    {mode === 'sync' && <p>生成并启用 Hopxy Local Debug Root，并备份原来的 Relay 根证书。本机和手机需要安装并信任新证书后，才能继续解密 HTTPS。</p>}
    {mode === 'restore' && <p>将代理切回备份的 Relay 根证书。使用该证书的设备可以沿用原有信任设置。</p>}
  </ToolDialog>
}
