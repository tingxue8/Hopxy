import React, { useEffect, useMemo, useRef, useState } from 'react'
import { ChevronLeft, ChevronRight } from 'lucide-react'
import { desktop } from './desktop.js'
import { IconButton } from './shared.jsx'

const isStored = (capture, section) => Boolean(capture?.[section + 'BodyStored'])

export function useStoredCaptureBody(capture, section, enabled = true) {
  const key = isStored(capture, section) && enabled ? `${capture.id}:${section}` : null
  const id = capture?.id
  const [cursor, setCursor] = useState(null)
  const offsets = cursor?.key === key ? cursor.offsets : [0]
  const offset = offsets.at(-1)
  const [result, setResult] = useState(null)
  const current = result?.key === key && result.offset === offset ? result : null

  useEffect(() => {
    if (!key) return undefined
    let active = true
    desktop.bodyPage(id, section, offset).then((page) => {
      if (active) setResult({ key, offset, page })
    }).catch((error) => {
      if (active) setResult({ key, offset, error: String(error) })
    })
    return () => { active = false }
  }, [id, key, section, offset])

  const page = current?.page
  return {
    stored: Boolean(key),
    page,
    loading: Boolean(key) && !current,
    error: current?.error,
    previous: offsets.length > 1 ? () => setCursor({ key, offsets: offsets.slice(0, -1) }) : null,
    next: page?.next < page?.total ? () => setCursor({ key, offsets: [...offsets, page.next] }) : null,
  }
}

export function BodyPageBar({ view }) {
  if (!view.stored) return null
  if (view.loading) return <p className="body-note" role="status">正在读取正文…</p>
  if (view.error) return <p className="body-note" role="alert">{view.error}</p>
  const { page } = view
  if (!view.previous && !view.next) return null
  return <div className="body-page-bar" aria-label="完整正文分页">
    <span className="mono">{(page.offset + 1).toLocaleString()}–{page.next.toLocaleString()} / {page.total.toLocaleString()} B</span>
    <IconButton icon={ChevronLeft} label="正文上一段" size={13} disabled={!view.previous} onClick={view.previous ?? undefined} />
    <IconButton icon={ChevronRight} label="正文下一段" size={13} disabled={!view.next} onClick={view.next ?? undefined} />
  </div>
}

export function useStoredResponseMatches(entries, keyword) {
  const [result, setResult] = useState(null)
  const work = useRef(null)
  const current = result?.keyword === keyword ? result : null
  const remaining = useMemo(() => keyword ? entries
    .filter(({ id, responseBodyStored }) => responseBodyStored && !current?.checked.has(id))
    .map(({ id }) => id) : [], [current, entries, keyword])

  useEffect(() => () => {
    clearTimeout(work.current?.timer)
    work.current = null
  }, [keyword])

  useEffect(() => {
    if (!remaining.length || current?.error || work.current) return
    const ids = remaining.slice(0, 16)
    const job = { timer: setTimeout(async () => {
      let next
      try {
        const matches = await desktop.searchResponseBodies(ids, keyword)
        next = { keyword, checked: new Set([...(current?.checked ?? []), ...ids]),
          matches: new Set([...(current?.matches ?? []), ...matches]) }
      } catch (error) {
        next = { keyword, checked: current?.checked ?? new Set(), matches: current?.matches, error: String(error) }
      }
      if (work.current !== job) return
      work.current = null
      setResult(next)
    }, current ? 0 : 140) }
    work.current = job
  }, [current, keyword, remaining])

  return { matches: current?.matches, pending: !current?.error && remaining.length > 0, error: current?.error }
}

export async function storedCaptureText(capture, section, signal) {
  if (!isStored(capture, section)) {
    return section === 'request' ? capture.requestBody : capture.responseRaw ?? capture.body
  }
  const chunks = []
  await visitStoredBody(capture, section, (page) => {
    if (page.binary) throw new Error('这是二进制正文，可在详情中以十六进制查看。')
    chunks.push(page.data)
  }, signal)
  return chunks.join('')
}

export async function visitStoredBody(capture, section, visit, signal) {
  let offset = 0
  while (true) {
    if (signal?.aborted) return
    const page = await desktop.bodyPage(capture.id, section, offset)
    if (signal?.aborted) return
    visit(page)
    if (page.next >= page.total) return
    if (page.next <= offset) throw new Error('无法继续读取正文。')
    offset = page.next
  }
}

export async function storedCaptureContent(capture, section) {
  const pages = []
  await visitStoredBody(capture, section, (page) => pages.push(page))
  if (!pages.some((page) => page.binary)) return { text: pages.map(({ data }) => data).join('') }

  const blockSize = 8192
  const encoder = new TextEncoder()
  const chunks = []
  for (const { data, binary } of pages) {
    if (binary) {
      chunks.push(atob(data))
      continue
    }
    const bytes = encoder.encode(data)
    for (let index = 0; index < bytes.length; index += blockSize) {
      chunks.push(String.fromCharCode(...bytes.subarray(index, index + blockSize)))
    }
  }
  return { base64: btoa(chunks.join('')) }
}
