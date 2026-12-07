import React, { useEffect, useRef, useState } from 'react'
import { CircleAlert, Copy, QrCode, ShieldCheck, Smartphone, X } from 'lucide-react'
import QRCode from 'qrcode'
import { desktop, errorMessage } from './desktop.js'
import { IconButton } from './shared.jsx'

function releaseShare(url) {
  desktop.stopCertificateShare(url).catch(() => {})
}

export default function MobileCertificate({ platform, proxyInfo, onClose }) {
  const dialog = useRef(null)
  const urlInput = useRef(null)
  const activeShare = useRef(null)
  const mounted = useRef(false)
  const [interfaces, setInterfaces] = useState(null)
  const [address, setAddress] = useState('')
  const [share, setShare] = useState(null)
  const [qr, setQr] = useState('')
  const [showQr, setShowQr] = useState(true)
  const [feedback, setFeedback] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const ios = platform === 'iOS'
  const proxyPort = proxyInfo.port
  const available = proxyInfo.serving && !!address &&
    (proxyInfo.bindAddress === '0.0.0.0' || proxyInfo.bindAddress === address)
  const networkIssue = proxyInfo.serving
    ? address && !available ? 'Hopxy 当前未监听所选局域网地址。请先在标题栏的监听设置中调整地址。' : ''
    : '请先启动 Hopxy 监听，再配置手机的 Wi‑Fi 代理。'

  useEffect(() => {
    mounted.current = true
    let loading = true
    const node = dialog.current
    node.showModal()
    desktop.certificateInterfaces().then((items) => {
      if (!loading) return
      setInterfaces(items)
      setAddress(items.find((item) => item.address === proxyInfo.ip)?.address ?? items[0]?.address ?? '')
    }).catch((error) => { if (loading) setError(errorMessage(error)) })
    return () => {
      loading = false
      mounted.current = false
      if (activeShare.current) releaseShare(activeShare.current)
      node.close()
    }
  }, [])

  useEffect(() => {
    if (!share) return undefined
    const timer = setTimeout(() => {
      activeShare.current = null
      setShare(null)
      setQr('')
      setFeedback('下载地址已过期，可重新生成。')
    }, share.expiresIn * 1000)
    return () => clearTimeout(timer)
  }, [share])

  async function start() {
    setBusy(true)
    setError('')
    setFeedback('')
    try {
      const result = await desktop.startCertificateShare(address, platform.toLowerCase())
      if (!mounted.current) return releaseShare(result.url)
      activeShare.current = result.url
      setShare(result)
      setShowQr(true)
      const image = await QRCode.toDataURL(result.url, { width: 196, margin: 4 })
      if (mounted.current && activeShare.current === result.url) setQr(image)
    } catch (error) {
      if (mounted.current) setError(errorMessage(error))
    } finally {
      if (mounted.current) setBusy(false)
    }
  }

  async function stop() {
    setError('')
    setBusy(true)
    try {
      await desktop.stopCertificateShare(share.url)
      if (!mounted.current) return
      activeShare.current = null
      setShare(null)
      setQr('')
      setFeedback('证书共享已结束。')
    } catch (error) {
      if (mounted.current) setError(errorMessage(error))
    } finally {
      if (mounted.current) setBusy(false)
    }
  }

  async function copy(value, label, input) {
    try {
      await navigator.clipboard.writeText(value)
      if (mounted.current) setFeedback(`已复制${label}。`)
    } catch {
      input?.current?.select()
      if (mounted.current) setFeedback(input ? '已选中下载地址，可使用键盘快捷键复制。' : '无法访问剪贴板，请手动填写。')
    }
  }

  return <dialog ref={dialog} className="modal desktop-dialog mobile-certificate" aria-labelledby="mobile-certificate-title"
    onCancel={(event) => { event.preventDefault(); onClose() }}
    onClick={(event) => { if (event.target === event.currentTarget) onClose() }}>
    <div className="modal-inner">
      <div className="modal-title">
        <div className="heading-icon"><Smartphone size={18} aria-hidden="true" /></div>
        <h2 id="mobile-certificate-title">{platform} 设置指南</h2>
        <IconButton icon={X} label="关闭证书窗口" onClick={onClose} />
      </div>
      <p className="mobile-guide-intro">确认手机能连接这台电脑的代理地址，再按以下步骤配置。</p>
      <ol className="mobile-guide">
        <li>
          <h3>配置手机的 Wi‑Fi 代理</h3>
          <p>{ios ? '设置 → Wi‑Fi → 当前网络 → 配置代理 → 手动。'
            : '设置 → Wi‑Fi → 编辑当前网络 → 高级选项 → 代理 → 手动。'}</p>
          <div className="mobile-guide-network">
            <label className="form-label">服务器
              <select className="mono" value={address} onChange={(event) => setAddress(event.target.value)}
                disabled={busy || !!share || !interfaces?.length}>
                {!interfaces?.length && <option value="">{interfaces ? '未找到局域网地址' : '正在读取局域网地址…'}</option>}
                {interfaces?.map(({ name, address }) => <option key={`${name}/${address}`} value={address}>{address} · {name}</option>)}
              </select>
            </label>
            <IconButton icon={Copy} label="复制服务器地址" disabled={!address} onClick={() => copy(address, '服务器地址')} />
            <div className="mobile-guide-value"><span>端口</span><code>{proxyPort}</code></div>
            <IconButton icon={Copy} label="复制监听端口" onClick={() => copy(String(proxyPort), '监听端口')} />
            <div className="mobile-guide-value"><span>认证</span><strong>关闭</strong></div>
          </div>
          {networkIssue && <p className="mobile-guide-note">{networkIssue}</p>}
        </li>
        <li>
          <h3>{ios ? '在 Safari 下载描述文件' : '在手机浏览器下载根证书'}</h3>
          {!share && <>
            <p>{ios ? '生成下载地址后，用相机扫码，并允许 Safari 下载描述文件。'
              : '生成下载地址后，用相机扫码，在浏览器保存 Hopxy-Local-Root.cer。'}</p>
            <button type="button" className="primary-button" disabled={!address || busy} onClick={start}><QrCode size={15} />生成下载地址和二维码</button>
          </>}
          {share && <div className="certificate-share mobile-guide-share">
            <div id="certificate-qr" className="certificate-qr" hidden={!qr || !showQr}>
              {qr && <img src={qr} alt="Hopxy 根证书下载二维码" width="196" height="196" />}
            </div>
            <div className="mobile-guide-download">
              <label className="form-label" htmlFor="certificate-url">临时下载地址</label>
              <div className="certificate-url-row">
                <input ref={urlInput} id="certificate-url" className="mono" readOnly value={share.url} onFocus={(event) => event.target.select()} />
                <IconButton icon={Copy} label="复制下载地址" onClick={() => copy(share.url, '下载地址', urlInput)} />
                <IconButton icon={QrCode} label={showQr ? '隐藏二维码' : '查看二维码'}
                  aria-controls="certificate-qr" aria-expanded={showQr} disabled={!qr} onClick={() => setShowQr(!showQr)} />
              </div>
              <p>下载地址 10 分钟内有效，关闭此窗口会结束共享。</p>
            </div>
          </div>}
        </li>
        <li>
          <h3>安装并信任 Hopxy 根证书</h3>
          {ios ? <div className="mobile-guide-trust">
            <div><strong>安装描述文件</strong><p>设置 → 已下载描述文件 → Hopxy Local Debug Root → 安装。</p></div>
            <div><strong>开启完全信任</strong><p>设置 → 通用 → 关于本机 → 证书信任设置 → 启用调试根证书。旧版证书显示为 Relay Local Debug Root。</p></div>
          </div> : <p>设置 → 安全与隐私 → 加密与凭据 → 安装证书 → CA 证书。选择刚下载的文件。不同设备的菜单名称可能不同。</p>}
          <p className="mobile-guide-note"><ShieldCheck size={14} aria-hidden="true" />
            {ios ? '回到 Hopxy，按主机启用 HTTPS 解密，即可查看该主机的请求正文。'
              : '测试应用需信任用户安装的 CA。回到 Hopxy 后，按主机启用 HTTPS 解密。'}</p>
        </li>
      </ol>
      {error && <div role="alert" className="request-alert error-alert"><CircleAlert size={15} />{error}</div>}
      {feedback && <p role="status">{feedback}</p>}
      <div className="modal-actions">
        {share && <button type="button" className="outline-button" disabled={busy} onClick={stop}>结束共享</button>}
        <button type="button" className="outline-button" onClick={onClose}>关闭</button>
      </div>
    </div>
  </dialog>
}
