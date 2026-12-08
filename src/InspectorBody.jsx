import React, { useState } from 'react'
import { CodeView } from './shared.jsx'

const rowsPerPage = 128
const bytesPerRow = 16
const hex = (byte) => byte.toString(16).padStart(2, '0').toUpperCase()
const ascii = (byte) => byte >= 32 && byte < 127 ? String.fromCharCode(byte) : '.'
const imageType = /^image\/(?:avif|bmp|gif|jpeg|png|webp)$/
const markupTokens = /<!--[\s\S]*?-->|<![^<>]*>|<\/?[\w:.-]+|\/?>|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g

export function formatsForBody({ mime, json, source, form, protobuf, encoded, complete, media }) {
  const types = []
  if (json) types.push({ id: 'tree', label: 'Tree' })
  if (json || (source && (mime.endsWith('/json') || mime.endsWith('+json')))) types.push({ id: 'json', label: 'JSON' })
  if (form) types.push({ id: 'form', label: 'Form' })
  if (protobuf) types.push({ id: 'protobuf', label: 'Protobuf' })
  if (encoded && complete && imageType.test(mime)) types.push({ id: 'image', label: 'Image' })
  if (source && (mime.endsWith('/xml') || mime.endsWith('+xml'))) types.push({ id: 'xml', label: 'XML' })
  if (source && mime === 'text/html') types.push({ id: 'html', label: 'HTML' })
  if (source || encoded) types.push({ id: 'hex', label: 'Hex' })
  if (source) types.push({ id: 'text', label: 'Text' })

  const preferred = types.find(({ id }) => id !== 'tree' && id !== 'hex')?.id ?? (encoded ? 'hex' : 'text')
  if (media) types.push({ id: 'media', label: media.kind === 'audio' ? 'Audio' : 'Video' })
  return { types, preferred }
}

export function previewBytes(source, encoded) {
  return encoded ? Uint8Array.from(atob(encoded), (character) => character.charCodeAt(0)) : new TextEncoder().encode(source)
}

function* hexRows(bytes, limit = Infinity, base = 0) {
  for (let offset = 0; offset < bytes.length && offset / bytesPerRow < limit; offset += bytesPerRow) {
    const line = bytes.subarray(offset, offset + bytesPerRow)
    yield {
      offset: (offset + base).toString(16).toUpperCase().padStart(6, '0'),
      hex: Array.from(line, hex).join(' '),
      ascii: Array.from(line, ascii).join(''),
    }
  }
}

export function hexText(bytes, offset) {
  return Array.from(hexRows(bytes, Infinity, offset), (row) => `${row.offset}  ${row.hex.padEnd(47)}  ${row.ascii}`).join('\n')
}

export function InspectorHex({ bytes, offset }) {
  const [limit, setLimit] = useState(rowsPerPage)
  return <div className="body-hex-scroll mono">
    <table className="body-hex-table">
      <thead><tr><th scope="col">偏移</th><th scope="col">十六进制</th><th scope="col">ASCII</th></tr></thead>
      <tbody data-selection-scope>{Array.from(hexRows(bytes, limit, offset), (row) => <tr key={row.offset}>
        <th scope="row" data-line-number={row.offset} aria-label={row.offset} /><td>{row.hex}</td><td>{row.ascii}</td>
      </tr>)}</tbody>
    </table>
    {bytes.length > limit * bytesPerRow && <button type="button" className="plain-button json-more"
      onClick={() => setLimit((count) => count + rowsPerPage)}>显示更多</button>}
  </div>
}

function markupLine(line) {
  const chunks = []
  let cursor = 0
  for (const match of line.matchAll(markupTokens)) {
    const token = match[0]
    if (match.index > cursor) chunks.push(line.slice(cursor, match.index))
    const className = token.startsWith('"') || token.startsWith("'") ? 'token-string' : 'token-key'
    chunks.push(<span key={match.index} className={className}>{token}</span>)
    cursor = match.index + token.length
  }
  chunks.push(line.slice(cursor))
  return chunks
}

export function InspectorMarkup({ source }) {
  return <CodeView value={source} renderLine={markupLine} />
}

export function InspectorImage({ encoded, mime }) {
  const [failed, setFailed] = useState(false)
  if (failed) return <p className="inspector-empty">无法显示这张图片，可切换到十六进制查看。</p>
  return <div className="body-image"><img alt="响应正文图片" src={`data:${mime};base64,${encoded}`} onError={() => setFailed(true)} /></div>
}
