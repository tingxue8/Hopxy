import React, { useMemo, useRef, useState } from 'react'
import {
  Activity, ArrowDown, ArrowUp,
  Copy, GripVertical, ListFilter, LockKeyhole, LockKeyholeOpen, RotateCw, StickyNote, Trash2, X,
} from 'lucide-react'
import { IconButton, Method, Status, Empty, useStored } from './shared.jsx'
import { captureFormat } from './trafficFilters.js'
import { formatDuration, parseSize } from './format.js'
import { captureMatchesPath } from './trafficPaths.js'
import CaptureMenu, { CaptureBatchMenu, ContextMenu } from './CaptureMenu.jsx'
import CaptureInspector from './CaptureInspector.jsx'
import TrafficSidebar, { clientAddress, clientNickname } from './TrafficSidebar.jsx'
import { canReplayCapture, captureHostname, captureKey, responseText, sslProxyEnabled } from './captureActions.js'
import { useStoredResponseMatches } from './StoredCaptureBody.jsx'

import { fixedTrafficColumns, headerColumnValue, isHeaderColumnEnabled, isVisibleTrafficColumn, trafficColumns } from './trafficColumns.js'

const maxColumnWidth = 1400
const minColumnWidth = (key) => key === 'url' ? 130 : 48
const limitColumnWidth = (key, width) => Math.min(maxColumnWidth, Math.max(minColumnWidth(key), Math.round(width)))
const widthKeyFor = (key, header) => header ? `${header.response ? 'response' : 'request'}:${header.header.toLowerCase()}` : key

function sslLabel(entry) {
  if (entry.tunnel) return '隧道'
  return ['https', 'wss'].includes(entry.scheme) ? 'TLS' : ''
}

function CaptureDetailUrl({ url }) {
  const parts = /^([a-z][a-z\d+.-]*:\/\/)([^/?#]+)(.*)$/i.exec(url)
  return <span className="detail-url mono" title={url} data-selection-scope>{parts
    ? <><span className="detail-url-scheme">{parts[1]}</span><span className="detail-url-host">{parts[2]}</span>
      <span className="detail-url-path">{parts[3]}</span></>
    : url}</span>
}

export default function Traffic({
  entries, query, responseKeyword, selection, setSelection, scope, setScope, nicknames, onRename, filters, compiled, layout = 'stacked', onOpenSaved, savedCount,
  onReplay, onRestore, onResetFilters, onSelectRequest, liveAddress, localAddress, columnKeys, headerColumns, previewers, onColumns, onToggleColumn, savingColumns,
  systemProxy, sslHosts = [], onInspectHost, onCaptureAction, onBatchAction, pinnedRequests = [], onOpenPin, onUnpin,
  pinnedClients = [], onToggleClientPin, onSaveRequest, onPinRequest,
}) {
  const { protocol, format, statuses } = filters
  const [hostWidth, setHostWidth] = useState(226)
  const [sort, setSort] = useState({ key: 'id', direction: 1 })
  const [requestTab, setRequestTab] = useState('Query')
  const [responseTab, setResponseTab] = useState('Body')
  const [requestWidth, setRequestWidth] = useState(46)
  const [menuTarget, setMenuTarget] = useState(null)
  const [headerMenu, setHeaderMenu] = useState(null)
  const [columnWidths, setColumnWidths] = useStored('traffic-column-widths', {})
  const [columnDrag, setColumnDrag] = useState(null)
  const pointerDrag = useRef(null)
  const table = useRef(null)
  const customColumns = useMemo(() => (headerColumns ?? []).flatMap((column, index) =>
    isHeaderColumnEnabled(column) ? [[`header-${index}`, column.label, 132, column]] : []), [headerColumns])
  const columns = [...trafficColumns.filter(([key]) => isVisibleTrafficColumn(key, columnKeys)), ...customColumns]
  const sortKey = columns.some(([key]) => key === sort.key) ? sort.key : 'id'
  const direction = sortKey === sort.key ? sort.direction : 1
  function columnSize(key, fallback, header) {
    const saved = columnWidths?.[widthKeyFor(key, header)]
    return columnDrag?.key === key ? columnDrag.width : Number.isFinite(saved) ? limitColumnWidth(key, saved) : fallback
  }
  const fixedUrl = Number.isFinite(columnWidths?.url) || columnDrag?.key === 'url'
  const minimumWidth = columns.reduce((width, [key, , fallback, header]) => width + columnSize(key, fallback, header), 0)
  const { matches: storedMatches, pending: bodySearchPending, error: bodySearchError } = useStoredResponseMatches(entries, responseKeyword)
  const responsePattern = useMemo(() => responseKeyword
    ? new RegExp(responseKeyword.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'iu') : null, [responseKeyword])

  const filtered = useMemo(() => {
    const words = query.toLowerCase().trim().split(/\s+/).filter(Boolean)
    return entries.filter((entry) => {
      if (responsePattern && !(entry.responseBodyStored ? storedMatches?.has(entry.id) : responsePattern.test(responseText(entry)))) return false
      const client = clientAddress(entry)
      const searchable = [entry.url, client, clientNickname(client, nicknames), entry.application?.name,
        entry.method, entry.status, entry.protocol, entry.note].join(' ').toLowerCase()
      return (!scope.host || entry.host === scope.host)
        && (!scope.client || client === scope.client)
        && (!scope.application || entry.application?.id === scope.application)
        && captureMatchesPath(entry, scope)
        && (protocol === 'All' || entry.protocol === protocol)
        && (format === 'All' || captureFormat(entry) === format)
        && (!statuses.length || statuses.includes(String(entry.status)[0] + 'xx'))
        && compiled.matches(entry, client, clientNickname(client, nicknames))
        && words.every((word) => searchable.includes(word) || (/^[1-5]xx$/.test(word) && String(entry.status)[0] === word[0]))
    }).sort((first, second) => {
      const column = customColumns.find(([key]) => key === sortKey)?.[3]
      const sortValue = (entry) => {
        if (column) return headerColumnValue(entry, column)
        if (sortKey === 'client') return clientNickname(clientAddress(entry), nicknames) || clientAddress(entry)
        if (sortKey === 'application') return entry.application?.name ?? ''
        if (sortKey === 'ssl') return sslLabel(entry)
        if (sortKey === 'rewritten') return Number(Boolean(entry.rewritten))
        return entry[sortKey] ?? ''
      }
      const a = sortValue(first)
      const b = sortValue(second)
      if (sortKey === 'size' || sortKey === 'requestSize') {
        return (parseSize(a) - parseSize(b)) * direction
      }
      return (typeof a === 'number' ? a - b : a.localeCompare(b)) * direction
    })
  }, [entries, scope, nicknames, protocol, format, statuses, compiled, query, responsePattern, storedMatches, sortKey, direction, customColumns])
  const selectedRows = filtered.filter((entry) => selection.ids.has(entry.id))
  const selected = selectedRows.length === 1 ? selectedRows[0] : null
  const inspectable = selected?.tunnel && onInspectHost ? captureHostname(selected) : ''
  const isInspected = inspectable && sslProxyEnabled(inspectable, sslHosts)
  const split = selected ? `layout-${layout}${layout.startsWith('split-') ? ' split-layout' : ''}` : ''
  const menuEntry = menuTarget && entries.find((entry) => entry.id === menuTarget.id)
  const menuRows = menuTarget?.ids ? filtered.filter((entry) => menuTarget.ids.has(entry.id)) : []
  const menuSsl = menuEntry && onInspectHost && ['https', 'wss'].includes(menuEntry.scheme)
    ? sslProxyEnabled(captureHostname(menuEntry), sslHosts) : undefined
  const menuTools = onInspectHost && menuEntry ? [
    ...(!menuEntry.tunnel ? [
      { id: 'rule-breakpoint', label: '添加断点…' },
      { id: 'rule-local', label: '本地映射…' },
      { id: 'rule-remote', label: '添加远程映射…' },
    ] : []),
    { id: 'rule-block', label: '添加阻止规则…' },
    { id: 'rule-allow', label: '添加允许规则…' },
  ] : []

  function selectOnly(id) {
    setSelection({ ids: new Set(id == null ? [] : [id]), anchor: id })
  }

  function selectRow(event, id) {
    const additive = event.metaKey || event.ctrlKey
    if (!event.shiftKey && !additive) {
      const text = document.getSelection()
      if (event.detail > 0 && text && !text.isCollapsed && event.currentTarget.contains(text.anchorNode)) return
      selectOnly(id)
    } else {
      const ids = new Set(additive ? selectedRows.map((entry) => entry.id) : [])
      if (event.shiftKey) {
        const index = filtered.findIndex((entry) => entry.id === id)
        const anchorIndex = filtered.findIndex((entry) => entry.id === selection.anchor)
        const start = anchorIndex < 0 ? index : anchorIndex
        for (const entry of filtered.slice(Math.min(start, index), Math.max(start, index) + 1)) ids.add(entry.id)
        setSelection({ ids, anchor: filtered[start].id })
      } else {
        if (ids.has(id)) ids.delete(id)
        else ids.add(id)
        setSelection({ ids, anchor: id })
      }
    }
    event.currentTarget.querySelector('.row-id button')?.focus({ preventScroll: true })
  }

  function closeDetails() {
    const focusedRow = table.current?.querySelector('.selected .row-id button')
    selectOnly(null)
    focusedRow?.focus({ preventScroll: true })
  }

  function deleteSelected() {
    if (selectedRows.length > 1) onBatchAction('delete', selectedRows)
    else if (selected) onCaptureAction('delete', selected)
  }

  function tableKeys(event) {
    if (event.defaultPrevented || !event.target.closest('tbody')) return
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'a') {
      event.preventDefault()
      setSelection({ ids: new Set(filtered.map((entry) => entry.id)), anchor: filtered[0]?.id ?? null })
    } else if ((event.key === 'Delete' || event.key === 'Backspace') && selectedRows.length) {
      event.preventDefault()
      if (!event.repeat) deleteSelected()
    } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'c' && selectedRows.length > 1
      && !window.getSelection()?.toString()) {
      event.preventDefault()
      onBatchAction('copy-urls', selectedRows)
    }
  }

  function openHeaderMenu(event, keyboard = false) {
    event.preventDefault()
    const trigger = event.currentTarget.querySelector('button')
    const bounds = trigger.getBoundingClientRect()
    setHeaderMenu({ x: keyboard ? bounds.left : event.clientX, y: keyboard ? bounds.bottom : event.clientY, trigger, keyboard })
  }

  function saveColumnWidth(widthKey, width) {
    setColumnWidths((current) => {
      const next = { ...current }
      if (width === undefined) delete next[widthKey]
      else next[widthKey] = width
      return next
    })
  }

  function startColumnResize(event, key) {
    if (event.button !== 0 || pointerDrag.current) return
    const handle = event.currentTarget
    handle.setPointerCapture(event.pointerId)
    pointerDrag.current = { id: event.pointerId, x: event.clientX, startWidth: handle.parentElement.offsetWidth, key }
  }

  function moveColumnResize(event) {
    const drag = pointerDrag.current
    if (drag?.id !== event.pointerId || (!drag.width && Math.abs(event.clientX - drag.x) < 2)) return
    drag.width = limitColumnWidth(drag.key, drag.startWidth + event.clientX - drag.x)
    setColumnDrag({ key: drag.key, width: drag.width })
  }

  function finishColumnResize(event, widthKey, save) {
    const drag = pointerDrag.current
    if (drag?.id !== event.pointerId) return
    if (save && drag.width !== undefined) saveColumnWidth(widthKey, drag.width)
    pointerDrag.current = null
    setColumnDrag(null)
  }

  function openCaptureMenu(event, entry, byKeyboard = false) {
    event.preventDefault()
    const row = event.currentTarget
    const focus = row.querySelector('.row-id button')
    const cell = event.target.closest('td')
    const bounds = (cell || row).getBoundingClientRect()
    const value = cell?.dataset.column === 'id' ? String(entry.id)
      : cell?.dataset.column === 'client' ? clientAddress(entry) : cell?.textContent.trim() ?? ''
    const ids = selection.ids.has(entry.id) && selectedRows.length > 1
      ? new Set(selectedRows.map((request) => request.id)) : null
    if (!ids) selectOnly(entry.id)
    setMenuTarget({ id: entry.id, x: byKeyboard ? bounds.left + 10 : event.clientX,
      y: byKeyboard ? bounds.bottom : event.clientY, cell: value, focus, ids })
  }

  function dismissCaptureMenu(restoreFocus) {
    if (restoreFocus) menuTarget?.focus?.focus({ preventScroll: true })
    setMenuTarget(null)
  }

  function startResize(event) {
    const start = event.clientX
    const width = hostWidth
    event.currentTarget.setPointerCapture(event.pointerId)
    const handle = event.currentTarget
    const move = (nextEvent) => setHostWidth(Math.min(390, Math.max(156, width + nextEvent.clientX - start)))
    const stop = () => {
      handle.removeEventListener('pointermove', move)
      handle.removeEventListener('lostpointercapture', stop)
      document.body.classList.remove('resizing')
    }
    document.body.classList.add('resizing')
    handle.addEventListener('pointermove', move)
    handle.addEventListener('lostpointercapture', stop, { once: true })
  }

  function resizeInspectors(event) {
    const handle = event.currentTarget
    const grid = handle.parentElement.getBoundingClientRect()
    handle.setPointerCapture(event.pointerId)
    const move = (pointer) => setRequestWidth(Math.min(70, Math.max(30, Math.round(100 * (pointer.clientX - grid.left) / grid.width))))
    const stop = () => {
      handle.removeEventListener('pointermove', move)
      document.body.classList.remove('resizing')
    }
    document.body.classList.add('resizing')
    handle.addEventListener('pointermove', move)
    handle.addEventListener('lostpointercapture', stop, { once: true })
  }

  return <div className="traffic-view" style={{ '--host-width': `${hostWidth}px` }}>
    <TrafficSidebar entries={entries} scope={scope} setScope={setScope} onOpenSaved={onOpenSaved} savedCount={savedCount}
      selectedId={selected?.id} pinnedRequests={pinnedRequests} onOpenPin={onOpenPin} localAddress={localAddress}
      pinnedClients={pinnedClients} onToggleClientPin={onToggleClientPin} liveAddress={liveAddress}
      onSaveRequest={onSaveRequest} onPinRequest={onPinRequest}
      onUnpin={onUnpin} onSelectRequest={onSelectRequest} nicknames={nicknames} onRename={onRename} />
    <div className="host-resizer" role="separator" aria-label="主机面板宽度" aria-orientation="vertical"
      aria-valuemin={156} aria-valuemax={390} aria-valuenow={hostWidth} tabIndex={0} onPointerDown={startResize}
      onKeyDown={(event) => {
        if (!['ArrowLeft', 'ArrowRight'].includes(event.key)) return
        event.preventDefault()
        setHostWidth((width) => Math.min(390, Math.max(156, width + (event.key === 'ArrowLeft' ? -10 : 10))))
      }}><GripVertical size={12} /></div>
    <main className="traffic-main" onKeyDown={(event) => {
      if (selectedRows.length && event.key === 'Escape' && !event.defaultPrevented) {
        event.preventDefault()
        closeDetails()
      }
    }}>
      <h1 className="sr-only">抓包</h1>
      <div className={`traffic-split ${split}`}>
        <section className="request-list" aria-label="已捕获请求">
          {selectedRows.length > 1 && <div className="capture-selection-bar" role="group" aria-label="已选请求">
            <span role="status">已选 {selectedRows.length} 条请求</span>
            <IconButton icon={Copy} label="复制选中请求的网址" size={13} onClick={() => onBatchAction('copy-urls', selectedRows)} />
            <IconButton icon={Trash2} label="删除选中请求" size={13} onClick={deleteSelected} />
            <IconButton icon={X} label="取消选择" size={13} onClick={closeDetails} />
          </div>}
          <div className="table-scroll" aria-busy={bodySearchPending || undefined}>
            <table className={`traffic-table${columnDrag ? ' column-resizing' : ''}`} style={{ width: fixedUrl ? minimumWidth : '100%', minWidth: minimumWidth }} ref={table} onKeyDown={tableKeys}>
              <colgroup>{columns.map(([key, , width, header]) => <col key={key}
                style={key === 'url' && !fixedUrl ? undefined : { width: columnSize(key, width, header) }} />)}</colgroup>
              <thead><tr>{columns.map(([key, label, defaultWidth, header]) => <th key={key} scope="col" data-column={key} aria-label={label}
                aria-sort={sortKey === key ? (direction === 1 ? 'ascending' : 'descending') : undefined}
                onContextMenu={(event) => openHeaderMenu(event)}
                onKeyDown={(event) => {
                  if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) openHeaderMenu(event, true)
                }}>
                <button type="button" title={header ? `${label} · ${header.response ? '响应头' : '请求头'} ${header.header}` : label}
                  onClick={() => setSort({ key, direction: sortKey === key ? -direction : 1 })}>
                  <span>{label}</span>{sortKey === key && (direction === 1 ? <ArrowDown size={11} /> : <ArrowUp size={11} />)}
                </button>
                <span className="traffic-column-resizer" role="separator" tabIndex={0} aria-orientation="vertical"
                  aria-label={`调整${key === 'id' ? '编号' : label}列宽`} title="拖动调整列宽，双击恢复默认"
                  aria-valuemin={minColumnWidth(key)} aria-valuemax={maxColumnWidth} aria-valuenow={columnSize(key, defaultWidth, header)}
                  data-resizing={columnDrag?.key === key || undefined}
                  onPointerDown={(event) => startColumnResize(event, key)} onPointerMove={moveColumnResize}
                  onPointerUp={(event) => finishColumnResize(event, widthKeyFor(key, header), true)}
                  onLostPointerCapture={(event) => finishColumnResize(event, widthKeyFor(key, header), false)}
                  onDoubleClick={() => saveColumnWidth(widthKeyFor(key, header))}
                  onKeyDown={(event) => {
                    if (!['ArrowLeft', 'ArrowRight', 'Home'].includes(event.key)) return
                    event.preventDefault()
                    const width = event.currentTarget.parentElement.offsetWidth
                    const next = event.key === 'Home' ? undefined : limitColumnWidth(key, width + (event.key === 'ArrowRight' ? 10 : -10))
                    saveColumnWidth(widthKeyFor(key, header), next)
                  }} />
              </th>)}</tr></thead>
              <tbody>{filtered.map((entry) => <tr key={entry.id} data-capture-id={entry.id}
                className={selection.ids.has(entry.id) ? 'selected' : ''} data-color={entry.highlight || undefined}
                onMouseDown={(event) => { if (event.shiftKey && event.button === 0) event.preventDefault() }}
                onClick={(event) => selectRow(event, entry.id)} onContextMenu={(event) => openCaptureMenu(event, entry)}
                onKeyDown={(event) => {
                  if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) openCaptureMenu(event, entry, true)
                }}>
                {columns.map(([key, , , header]) => {
                  if (header) {
                    const value = headerColumnValue(entry, header)
                    return <td key={key} data-column={key} className="mono" title={value} data-selection-scope>{value || '—'}</td>
                  }
                  const nickname = clientNickname(clientAddress(entry), nicknames)
                  const values = {
                    id: [<button type="button" aria-label={`查看 ${entry.method} ${entry.path}`} aria-pressed={selection.ids.has(entry.id)}>
                      <Status code={entry.status} reason={entry.statusReason} appearance="dot" />{String(entry.id).padStart(2, '0')}</button>, 'row-id mono'],
                    url: [<>{entry.url}{entry.note && <StickyNote size={11} className="capture-note-marker" aria-label="有备注" />}</>,
                      'url-value mono', entry.note ? entry.url + '\n' + entry.note : entry.url],
                    client: [nickname || entry.client || '—', nickname ? 'client-value' : 'client-value mono',
                      nickname ? nickname + ' · ' + entry.client : entry.client],
                    method: [<Method value={entry.method} />],
                    outcome: [entry.outcome ?? '完成', 'outcome-value'],
                    status: [<Status code={entry.status} reason={entry.statusReason} appearance="code" />],
                    at: [entry.at, 'time-value mono'],
                    total: [formatDuration(entry.total), 'time-value mono'],
                    requestSize: [entry.requestSize || '—', 'size-value mono'],
                    size: [entry.size, 'size-value mono'],
                    application: [entry.application?.name ? <span className="column-application">
                      {entry.application.icon && <img src={entry.application.icon} alt="" width="14" height="14" />}
                      <span>{entry.application.name}</span>
                    </span> : '—', undefined, entry.application?.name],
                    ssl: [sslLabel(entry) || '—', 'outcome-value'],
                    rewritten: [entry.rewritten ? '是' : '—', 'outcome-value'],
                    serverIp: [entry.serverIp || '—', 'mono', entry.serverIp],
                    note: [entry.note || '—', undefined, entry.note],
                  }
                  const [value, className, title] = values[key]
                  return <td key={key} data-column={key} className={className} title={title}
                    data-selection-scope={key === 'id' ? undefined : ''}>{value}</td>
                })}
              </tr>)}</tbody>
            </table>
            {!filtered.length && <Empty icon={entries.length ? ListFilter : Activity}
              title={bodySearchPending ? '正在搜索响应正文…' : bodySearchError ? '无法搜索完整响应正文'
                : !entries.length ? '暂无抓包记录' : responseKeyword ? '没有匹配的响应正文' : '没有符合筛选条件的请求'}>
              {bodySearchError && <p role="alert">{bodySearchError}</p>}
              {entries.length
                ? <button type="button" className="outline-button" onClick={onResetFilters}>重置筛选</button>
                : systemProxy ? <p>打开浏览器或刷新页面，查看经过 Hopxy 的请求。</p>
                  : liveAddress ? <p>将测试设备的代理设为 <code>{liveAddress}</code>。</p>
                  : <button type="button" className="outline-button" onClick={onRestore}>加载示例流量</button>}
            </Empty>}
          </div>
        </section>
        {selected && <section className="details capture-details" aria-label="请求详情">
            <div className="detail-heading">
              <div className="detail-endpoint">
                <span className="capture-detail-method"><Method value={selected.method} /></span>
                <span className="capture-detail-status"><Status code={selected.status} reason={selected.statusReason} label preferReason /></span>
                <CaptureDetailUrl url={selected.url} />
                <span className="detail-version mono">{['https', 'wss'].includes(selected.scheme) && <LockKeyhole size={11} aria-hidden="true" />}<span>{selected.version}</span></span>
              </div>
              <div className="detail-heading-actions">
                {selected.note && <IconButton icon={StickyNote} label="编辑请求备注" title={selected.note}
                  onClick={() => onCaptureAction('note', selected)} />}
                {inspectable && <button type="button" className="outline-button" disabled={isInspected}
                  onClick={() => onInspectHost(inspectable)}>
                  <LockKeyholeOpen size={13} /> {isInspected ? '已启用 HTTPS 解密' : '启用此主机 HTTPS 解密'}
                </button>}
                {!selected.tunnel && <IconButton icon={RotateCw} label="编辑并重放" className="replay-button" size={14}
                  disabled={!canReplayCapture(selected, liveAddress)}
                  title={selected.requestBodyNote || (liveAddress && selected.protocol === 'WebSocket' ? '仅支持重放 HTTP 和 HTTPS 请求' : '编辑并重放')}
                  onClick={() => onReplay(selected)} />}
              </div>
            </div>
            <div className="detail-grid" style={{ '--capture-request-width': `${requestWidth}%` }}>
              <CaptureInspector item={selected} section="request" tab={requestTab} setTab={setRequestTab} previewers={previewers} />
              <CaptureInspector item={selected} section="response" tab={responseTab} setTab={setResponseTab} previewers={previewers} />
              <div className="capture-detail-resizer" role="separator" aria-label="请求与响应分隔线" aria-orientation="vertical"
                aria-valuenow={requestWidth} aria-valuemin={30} aria-valuemax={70} tabIndex={0} onPointerDown={resizeInspectors}
                onKeyDown={(event) => {
                  if (!['ArrowLeft', 'ArrowRight'].includes(event.key)) return
                  event.preventDefault()
                  setRequestWidth((width) => Math.min(70, Math.max(30, width + (event.key === 'ArrowLeft' ? -3 : 3))))
                }} />
            </div>
        </section>}
      </div>
    </main>
    {headerMenu && <ContextMenu target={headerMenu} label="流量表列" className="column-context-menu"
      groups={[[{ id: 'customize', label: '自定义列…' }, { id: 'reset-widths', label: '恢复默认列宽', disabled: !Object.keys(columnWidths ?? {}).length }],
        trafficColumns.map(([key, label]) => ({ id: key, label: key === 'id' ? '编号' : label, checkbox: true,
          checked: isVisibleTrafficColumn(key, columnKeys), disabled: savingColumns || fixedTrafficColumns.includes(key) }))]}
      onDismiss={(restoreFocus) => { if (restoreFocus) headerMenu.trigger.focus({ preventScroll: true }); setHeaderMenu(null) }}
      onAction={(action) => {
        if (action === 'customize') onColumns()
        else if (action === 'reset-widths') setColumnWidths({})
        else onToggleColumn(action)
      }} />}
    {menuRows.length > 1 ? <CaptureBatchMenu target={menuTarget} count={menuRows.length}
      replayable={menuRows.every((entry) => canReplayCapture(entry, liveAddress))}
      onDismiss={dismissCaptureMenu} onAction={(action, value) => onBatchAction(action, menuRows, value)} />
      : menuEntry && <CaptureMenu key={menuEntry.id} target={menuTarget}
      replayable={canReplayCapture(menuEntry, liveAddress)} note={menuEntry.note} highlight={menuEntry.highlight}
      pinned={pinnedRequests.some((pin) => pin.key === captureKey(menuEntry))}
      ssl={menuSsl} tools={menuTools} hasBody={Boolean(menuEntry.responseBodyStored || responseText(menuEntry))}
      onDismiss={dismissCaptureMenu} onAction={(action, value) => onCaptureAction(action, menuEntry,
        action === 'copy-cell' ? menuTarget.cell : value)} />}
  </div>
}
