import React, { useEffect, useId, useMemo, useRef, useState } from 'react'
import { CircleEllipsis, Plus } from 'lucide-react'
import { ContextMenu } from './CaptureMenu.jsx'
import { CodeView, CopyButton, DataTable, HeaderTable, IconButton, Status, Tabs, Timing } from './shared.jsx'
import { CapturedMedia, PreviewMediaButton, responseMedia } from './CapturedMedia.jsx'
import { InspectorJson, inspectorJsonText, looksLikeJson, parseInspectorJson, useStoredInspectorJson } from './InspectorJson.jsx'
import { formatsForBody, hexText, InspectorHex, InspectorImage, InspectorMarkup, previewBytes } from './InspectorBody.jsx'
import MenuSelect from './MenuSelect.jsx'
import { BodyPageBar, storedCaptureText, useStoredCaptureBody } from './StoredCaptureBody.jsx'

const labels = {
  RequestHeaders: 'Headers', ResponseHeaders: 'Headers', Query: 'Query', Body: 'Body',
  Cookies: 'Cookies', Raw: 'Raw', Summary: 'Summary', Tree: 'Tree', Timing: 'Timing',
  Json: 'JSON', Form: 'Form', Connection: 'Connection', Protobuf: 'Protobuf', Frames: 'Frames',
}
const requestTabs = ['RequestHeaders', 'Query', 'Body', 'Cookies', 'Raw', 'Summary']
const responseTabs = ['ResponseHeaders', 'Body', 'Raw', 'Tree']
const optionalTabs = ['Cookies', 'Timing', 'Form', 'Connection', 'Json', 'Protobuf']

function headerValues(headers, name) {
  return headers.filter(([key]) => key.toLowerCase() === name).map(([, value]) => value)
}

function splitCookie(value, attributes = '') {
  const index = value.indexOf('=')
  return index > 0 ? [value.slice(0, index).trim(), value.slice(index + 1).trim(), attributes] : null
}

function cookiesFor(headers, response) {
  const values = headerValues(headers, response ? 'set-cookie' : 'cookie')
  if (response) {
    return values.map((value) => {
      const [cookie, ...attributes] = value.split(';')
      return splitCookie(cookie, attributes.map((part) => part.trim()).join('; '))
    }).filter(Boolean)
  }
  return values.flatMap((value) => value.split(';').map((part) => splitCookie(part))).filter(Boolean)
}

function wireText(item, response, headers, body) {
  let start
  if (response) start = [item.version, item.status, item.statusReason].filter(Boolean).join(' ')
  else {
    const url = new URL(item.url)
    const target = item.tunnel ? url.host : url.pathname + url.search
    start = [item.method, target, item.version].join(' ')
  }
  return [start, ...headers.map(([name, value]) => name + ': ' + value), '', body].join('\n')
}

function InspectorEmpty({ children }) {
  return <p className="inspector-empty">{children}</p>
}

export default function CaptureInspector({ item, section, tab, setTab, previewers }) {
  const [bodyChoice, setBodyChoice] = useState(null)
  const [addedTabs, setAddedTabs] = useState([])
  const [menu, setMenu] = useState(null)
  const [fold, setFold] = useState({ generation: 0, collapse: false })
  const tabStrip = useRef(null)
  const panelId = useId()
  const response = section === 'response'
  const title = response ? 'Response' : 'Request'
  const paneName = response ? '响应' : '请求'
  const headerTab = response ? 'ResponseHeaders' : 'RequestHeaders'
  const headers = response ? item.responseHeaders : item.headers
  const bodyView = useStoredCaptureBody(item, section)
  const page = bodyView.page
  const paged = Boolean(bodyView.previous || bodyView.next)
  const source = (bodyView.stored ? (page?.binary ? '' : page?.data) : response ? item.responseRaw ?? item.body : item.requestBody) || ''
  const encoded = bodyView.stored ? (page?.binary ? page.data : undefined) : response ? item.responsePreviewBase64 : undefined
  const mime = headerValues(headers, 'content-type')[0]?.split(';')[0].trim().toLowerCase() ?? ''
  const media = response ? responseMedia(item) : null
  const bodyNote = bodyView.stored ? page?.note : response ? item.bodyNote : item.requestBodyNote
  const protobuf = response ? item.responseProtobuf : item.requestProtobuf
  const frames = item.frames ?? []
  const defaults = response ? responseTabs : requestTabs
  const extensions = [...(previewers ?? []), ...addedTabs].filter((entry) =>
    optionalTabs.includes(entry) && (entry !== 'Protobuf' || protobuf))
  const currentTabs = [...new Set([...defaults, ...extensions, ...(response && item.protocol === 'WebSocket' ? ['Frames'] : []),
    ...(protobuf ? ['Protobuf'] : [])])]
  const active = currentTabs.includes(tab) ? tab : 'Body'
  const query = useMemo(() => [...new URL(item.url).searchParams], [item.url])
  const cookies = useMemo(() => cookiesFor(headers, response), [headers, response])
  const isForm = mime === 'application/x-www-form-urlencoded'
  const form = useMemo(() => isForm && !paged ? [...new URLSearchParams(source)] : [], [isForm, paged, source])
  const tabLabels = isForm && !currentTabs.includes('Form') ? { ...labels, Body: 'Form' } : labels
  const pagedJson = paged && !encoded && !bodyNote && (mime.endsWith('/json') || mime.endsWith('+json'))
  const looksJson = looksLikeJson(source, mime)
  const { types, preferred } = formatsForBody({ mime: paged ? '' : mime, source, json: looksJson, form: !paged && isForm && source, protobuf, encoded,
    complete: bodyView.stored ? Boolean(page && !paged && !bodyNote) : item.responsePreviewComplete, media })
  const previewTab = ['Body', 'Json', 'Tree'].includes(active) || (paged && active === 'Form')
  const explicit = bodyChoice?.capture === item.id && types.some(({ id }) => id === bodyChoice.mode)
  const structuredTab = (!paged || pagedJson) && (active === 'Tree' ? 'tree' : active === 'Json' ? 'json' : null)
  const automatic = pagedJson ? 'text' : preferred
  const bodyMode = structuredTab || (active === 'Body' && explicit ? bodyChoice.mode : automatic)
  const structured = bodyMode === 'tree' || bodyMode === 'json'
  const inlineJson = useMemo(() => structured && !paged && looksJson ? parseInspectorJson(source) : null,
    [structured, paged, looksJson, source])
  const [loadFullJson, setLoadFullJson] = useState(false)
  const jsonKey = `${item.id}:${section}`
  const lastJsonKey = useRef(jsonKey)
  if (lastJsonKey.current !== jsonKey) {
    lastJsonKey.current = jsonKey
    setLoadFullJson(false)
  }
  const readingStoredJson = Boolean(loadFullJson) && previewTab && pagedJson && structured
  const loadedJson = useStoredInspectorJson(item, section, readingStoredJson)
  const json = inlineJson ?? loadedJson?.data
  const mediaPreview = active === 'Body' && bodyMode === 'media' && media
  const bytes = useMemo(() => previewTab && bodyMode === 'hex' ? previewBytes(source, encoded) : null, [bodyMode, encoded, previewTab, source])
  const canFold = previewTab && Boolean(json) && structured
  const raw = active === 'Raw' ? wireText(item, response, headers, source) : ''
  const headerText = headers.map(([name, value]) => name + ': ' + value).join('\n')
  const summary = [
    ['Method', item.method], ['URL', item.url], ['HTTP Version', item.version], ['Client', item.client || '—'],
    ['Host', item.host], ['Request Size', item.requestSize || '—'], ['Response Size', item.size || '—'],
  ]
  const tabText = {
    [headerTab]: headerText, Query: query.map((row) => row.join('\t')).join('\n'),
    Cookies: cookies.map((row) => row.filter(Boolean).join('\t')).join('\n'), Raw: raw,
    Form: form.map((row) => row.join('\t')).join('\n'), Protobuf: protobuf,
    Frames: frames.map(({ body }) => body).join('\n'),
    Connection: summary.map((row) => row.join('\t')).join('\n'),
  }
  const bodyCopy = canFold ? () => inspectorJsonText(json) : bytes ? () => hexText(bytes, page?.offset)
    : bodyMode === 'protobuf' ? protobuf : bodyMode === 'image' || mediaPreview ? undefined
      : bodyView.stored && source ? () => storedCaptureText(item, section) : source
  const copy = previewTab ? bodyCopy : active === 'Raw' && bodyView.stored && source
    ? async () => wireText(item, response, headers, await storedCaptureText(item, section)) : tabText[active]

  useEffect(() => {
    const strip = tabStrip.current
    const activeTab = strip.querySelector('[aria-selected="true"]')
    if (!activeTab) return
    const bounds = strip.getBoundingClientRect()
    const button = activeTab.getBoundingClientRect()
    if (button.right > bounds.right) strip.scrollLeft += button.right - bounds.right
    else if (button.left < bounds.left) strip.scrollLeft += button.left - bounds.left
  }, [active])

  const extraOptions = optionalTabs.filter((entry) => !currentTabs.includes(entry) && (entry !== 'Protobuf' || protobuf))
    .map((entry) => ({ id: entry, label: labels[entry] }))
  const panelOptions = [
    ...(canFold ? [{ id: 'expand', label: '展开全部节点' }, { id: 'collapse', label: '折叠到一级' }] : []),
    ...(addedTabs.includes(active) ? [{ id: 'remove', label: '移除当前标签' }] : []),
    ...(previewTab && source && bodyMode !== 'text' ? [{ id: 'text', label: '按文本显示' }] : []),
  ]
  const menuOptions = menu?.kind === 'add' ? extraOptions : panelOptions

  function openMenu(event, kind) {
    const anchor = event.currentTarget
    const bounds = anchor.getBoundingClientRect()
    setMenu({ kind, x: bounds.left, y: bounds.bottom + 3, anchor })
  }

  function closeMenu(focus) {
    if (focus) menu.anchor.focus({ preventScroll: true })
    setMenu(null)
  }

  function pickFormat(mode) {
    setBodyChoice(mode === 'auto' ? null : { capture: item.id, mode })
    setTab('Body')
  }

  function menuAction(id) {
    if (menu.kind === 'add') {
      setAddedTabs((tabs) => [...tabs, id])
      setTab(id)
    } else if (id === 'remove') {
      setAddedTabs((tabs) => tabs.filter((name) => name !== active))
      setTab('Body')
    } else if (id === 'text') {
      pickFormat('text')
    } else {
      setFold((state) => ({ generation: state.generation + 1, collapse: id === 'collapse' }))
    }
  }

  return <section className="inspector-pane capture-inspector" aria-label={`${paneName}检视器`} data-pane-select-all>
    <div className="capture-inspector-toolbar">
      <strong className="capture-inspector-title">{title}</strong>
      <div className="capture-inspector-tabs" ref={tabStrip}>
        <Tabs items={currentTabs} value={active} label={`${paneName}标签`} labels={tabLabels} onChange={setTab} panelId={panelId} />
      </div>
      <IconButton icon={Plus} label={`添加${paneName}标签`} size={13} className="capture-inspector-add"
        aria-haspopup="menu" aria-expanded={menu?.kind === 'add'} disabled={!extraOptions.length}
        onClick={(event) => openMenu(event, 'add')} />
      <div className="capture-inspector-actions">
        {previewTab && types.length > 0 && <MenuSelect label={`${paneName}正文显示格式`} value={bodyMode} choices={types}
          className="capture-body-format" align="end" onChange={pickFormat}
          after={explicit || active !== 'Body' ? [[{ id: 'auto', label: '恢复自动识别' }]] : undefined} />}
        {copy != null && <CopyButton value={copy} />}
        <IconButton icon={CircleEllipsis} label={`${paneName}显示选项`} size={13}
          aria-haspopup="menu" aria-expanded={menu?.kind === 'options'} disabled={!panelOptions.length}
          onClick={(event) => openMenu(event, 'options')} />
      </div>
    </div>
    {!mediaPreview && !readingStoredJson && (previewTab || active === 'Raw' || active === 'Form') && <BodyPageBar view={bodyView} />}
    <div className="inspector-scroll capture-inspector-content" role="tabpanel" id={panelId}
      aria-labelledby={`${panelId}-${active}`} tabIndex={0} key={mediaPreview ? 'media' : page?.offset ?? 'inline'}>
      {active === headerTab && <DataTable headers={['Name', 'Value']} rows={headers} empty={<InspectorEmpty>没有标头</InspectorEmpty>} />}
      {active === 'Query' && (query.length ? <DataTable headers={['Name', 'Value']} rows={query} />
        : <InspectorEmpty>没有查询参数</InspectorEmpty>)}
      {active === 'Cookies' && <DataTable headers={response ? ['Name', 'Value', 'Attributes'] : ['Name', 'Value']}
        columns={response ? 'minmax(0, 22%) minmax(0, 38%) minmax(0, 1fr)' : 'minmax(0, 33%) minmax(0, 1fr)'}
        rows={cookies} empty={<InspectorEmpty>没有 Cookies</InspectorEmpty>} />}
      {active === 'Form' && !paged && !bodyView.loading && <DataTable headers={['Field', 'Value']} rows={form}
        empty={<InspectorEmpty>没有 URL 编码的表单数据</InspectorEmpty>} />}
      {mediaPreview && <CapturedMedia key={item.id} capture={item} media={mediaPreview} onClose={() => pickFormat('auto')} />}
      {media && active === 'Body' && !mediaPreview && <PreviewMediaButton media={media} onClick={() => pickFormat('media')} />}
      {previewTab && !mediaPreview && !bodyView.loading && !bodyView.error && <>
        {bodyNote && bodyMode !== 'image' && <p className="body-note">{bodyNote}</p>}
        {pagedJson && structured && !loadFullJson && <div className="body-note">
          <button type="button" className="plain-button json-more" onClick={() => setLoadFullJson(true)}>解析完整 JSON 结构</button>
        </div>}
        {readingStoredJson && !loadedJson && <p className="body-note" role="status">正在读取完整 JSON…</p>}
        {readingStoredJson && loadedJson && !json && <p className="body-note" role="alert">{loadedJson.error || '正文无法解析为 JSON。'}</p>}
        {!readingStoredJson && !json && source && bodyMode === 'json' && <p className="body-note">正文无法解析为 JSON。</p>}
        {canFold ? <InspectorJson key={`${item.id}:${bodyMode}:${fold.generation}`} data={json}
          tree={bodyMode === 'tree'} initiallyCollapsed={fold.collapse} />
          : !readingStoredJson && bodyMode === 'tree' && !bodyNote && <InspectorEmpty>没有可查看的 JSON</InspectorEmpty>}
        {bytes && <InspectorHex key={item.id} bytes={bytes} offset={page?.offset} />}
        {bodyMode === 'image' && <InspectorImage key={item.id} encoded={encoded} mime={mime} />}
        {bodyMode === 'form' && <DataTable headers={['Field', 'Value']} rows={form} empty={<InspectorEmpty>没有表单字段</InspectorEmpty>} />}
        {bodyMode === 'protobuf' && <CodeView value={protobuf} />}
        {(bodyMode === 'xml' || bodyMode === 'html') && <InspectorMarkup source={source} />}
        {(bodyMode === 'text' || (bodyMode === 'json' && !json && !readingStoredJson)) && (source
          ? (paged ? <pre className="body-page-text mono" data-selection-scope data-timestamp-text>{source}</pre> : <CodeView value={source} raw />)
          : !bodyNote && <InspectorEmpty>没有正文</InspectorEmpty>)}
      </>}
      {active === 'Raw' && !bodyView.loading && !bodyView.error && <>
        {bodyNote && <p className="body-note">{bodyNote}</p>}
        {response && source && headerValues(headers, 'content-encoding').some((encoding) => encoding.toLowerCase() !== 'identity')
          && <p className="body-note">正文为解码后的捕获文本。标头保留原值。</p>}
        {paged ? <pre className="body-page-text mono" data-selection-scope data-timestamp-text>{raw}</pre> : <CodeView value={raw} raw />}
        {encoded && <InspectorHex key={page?.offset ?? item.id} bytes={previewBytes('', encoded)} offset={page?.offset} />}
      </>}
      {active === 'Summary' && <>
        <div className="capture-summary-status"><span>Status</span><Status code={item.status} reason={item.statusReason} label /></div>
        <HeaderTable rows={summary} />
        <Timing timing={item.timing} total={item.total} />
      </>}
      {active === 'Connection' && <HeaderTable rows={summary.slice(2, 5)} />}
      {active === 'Timing' && <Timing timing={item.timing} total={item.total} />}
      {active === 'Protobuf' && <CodeView value={protobuf} />}
      {active === 'Frames' && <DataTable headers={['Direction', 'Time', 'Body']}
        columns="minmax(0, 15%) minmax(0, 20%) minmax(0, 1fr)"
        rows={frames.map(({ direction, at, body }) => [direction, at, body])}
        empty={<InspectorEmpty>没有 WebSocket 消息</InspectorEmpty>} />}
    </div>
    {menu && menuOptions.length > 0 && <ContextMenu target={menu} label={menu.kind === 'add' ? `添加${title}标签` : `${title}显示选项`}
      groups={[menuOptions]} onDismiss={closeMenu} onAction={menuAction} />}
  </section>
}
