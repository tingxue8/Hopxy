import React, { useEffect, useState } from 'react'
import { AudioLines, Film } from 'lucide-react'
import { previewBytes } from './InspectorBody.jsx'
import { visitStoredBody } from './StoredCaptureBody.jsx'

const previewLimit = 128 * 1024 * 1024
const unavailable = '当前系统无法播放此格式，或捕获的媒体片段不足以播放。'
const fileTypes = new Map([
  ['mp4', 'video/mp4'], ['m4v', 'video/mp4'], ['webm', 'video/webm'], ['mov', 'video/quicktime'], ['ogv', 'video/ogg'],
  ['mp3', 'audio/mpeg'], ['wav', 'audio/wav'], ['m4a', 'audio/mp4'], ['aac', 'audio/aac'], ['flac', 'audio/flac'],
  ['ogg', 'audio/ogg'], ['oga', 'audio/ogg'], ['opus', 'audio/ogg'],
])

export function responseMedia(capture) {
  if (!capture || !(capture.responseBodyStored || capture.responsePreviewBase64 || capture.responseRaw || capture.body)) return null
  const contentType = capture.responseHeaders?.find(([name]) => name.toLowerCase() === 'content-type')?.[1] ?? ''
  let mime = contentType.split(';', 1)[0].trim().toLowerCase()
  if (!mime || mime === 'application/octet-stream') {
    const path = capture.path?.split(/[?#]/, 1)[0] ?? ''
    const extension = /\.([a-z0-9]+)$/i.exec(path)?.[1]
    mime = fileTypes.get(extension?.toLowerCase()) ?? mime
  }
  if (!/^[a-z]+\/[a-z0-9][a-z0-9.+-]*$/.test(mime) || /mpegurl|scpls|xspf/.test(mime)) return null
  if (mime.startsWith('audio/') || mime === 'application/ogg') return { mime, kind: 'audio', label: '音频' }
  if (mime.startsWith('video/') || mime === 'application/mp4') return { mime, kind: 'video', label: '视频' }
  return null
}

async function loadMedia(capture, mime, signal) {
  const chunks = []
  if (capture.responseBodyStored) {
    await visitStoredBody(capture, 'response', (page) => {
      if (page.total > previewLimit) throw new Error('媒体超过 128 MiB 的内置预览上限。')
      if (page.note) throw new Error(page.note)
      chunks.push(previewBytes(page.data, page.binary ? page.data : undefined))
    }, signal)
  } else {
    if (capture.responsePreviewComplete === false || capture.interrupted) throw new Error('媒体正文传输不完整。')
    chunks.push(previewBytes(capture.responseRaw ?? capture.body ?? '', capture.responsePreviewBase64))
  }
  return new Blob(chunks, { type: mime })
}

export function PreviewMediaButton({ media, onClick }) {
  const Icon = media.kind === 'audio' ? AudioLines : Film
  return <div className="media-preview-actions">
    <button className="outline-button" type="button" onClick={onClick}><Icon size={14} aria-hidden="true" />预览{media.label}</button>
  </div>
}

export function CapturedMedia({ capture, media, onClose }) {
  const [result, setResult] = useState(null)
  const [failed, setFailed] = useState(false)
  const { mime, kind, label } = media
  const { id, body, responseRaw, responseBodyStored, responsePreviewBase64, responsePreviewComplete, interrupted } = capture
  const Player = kind === 'audio' ? 'audio' : 'video'
  const range = capture.responseHeaders.find(([name]) => name.toLowerCase() === 'content-range')?.[1]

  useEffect(() => {
    const controller = new AbortController()
    let url
    loadMedia({ id, body, responseRaw, responseBodyStored, responsePreviewBase64, responsePreviewComplete, interrupted }, mime, controller.signal).then((blob) => {
      if (controller.signal.aborted) return
      if (!blob.size) throw new Error('捕获的媒体正文为空。')
      url = URL.createObjectURL(blob)
      setResult({ url })
    }).catch((error) => {
      if (!controller.signal.aborted) setResult({ error: error instanceof Error ? error.message : String(error) })
    })
    return () => {
      controller.abort()
      if (url) URL.revokeObjectURL(url)
    }
  }, [id, body, responseRaw, responseBodyStored, responsePreviewBase64, responsePreviewComplete, interrupted, mime])

  return <div className="captured-media">
    <div className="media-preview-toolbar">
      <span className="mono">{mime}</span>
      <button className="plain-button" type="button" onClick={onClose}>关闭预览</button>
    </div>
    {range && <p className="body-note">分段响应 <span className="mono">{range}</span></p>}
    {!result ? <p role="status" className="body-note">正在读取{label}…</p>
      : result.error || failed ? <p role="alert" className="body-note">{result.error || unavailable}</p>
        : <Player className="media-player" aria-label={`${label}播放器`} src={result.url}
          controls preload="metadata" playsInline={kind === 'video' ? true : undefined}
          onError={() => setFailed(true)} />}
  </div>
}
