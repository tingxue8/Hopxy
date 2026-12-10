import React, { useMemo, useState } from 'react'
import {
  AppWindow, Archive, ChevronDown, ChevronRight, Ellipsis, FileCode2, Folder, Globe2, Monitor, Pencil, Pin, PinOff, Smartphone,
} from 'lucide-react'
import { ContextMenu } from './CaptureMenu.jsx'
import { canReplayCapture, captureKey } from './captureActions.js'
import { IconButton } from './shared.jsx'
import { ToolDialog } from './ToolSettings.jsx'
import { groupCapturePaths } from './trafficPaths.js'

export const clientAddress = (entry) => entry.client || '未知客户端'
export const clientNickname = (client, nicknames) => Object.hasOwn(nicknames, client) ? nicknames[client] : ''

function groupBy(items, key) {
  const groups = new Map()
  for (const item of items) {
    const name = key(item)
    if (!groups.has(name)) groups.set(name, [])
    groups.get(name).push(item)
  }
  return groups
}

function ClientNameDialog({ client, nickname, onClose, onSave }) {
  const [value, setValue] = useState(nickname)
  return <ToolDialog title="重命名客户端" icon={Pencil} onClose={onClose} actions={<>
    <button type="button" className="outline-button" onClick={onClose}>取消</button>
    <button type="submit" className="primary-button" form="client-name-form">保存</button>
  </>}>
    <p className="mono">{client}</p>
    <form className="client-name-form" id="client-name-form" onSubmit={(event) => {
      event.preventDefault()
      onSave(value.trim())
    }}>
      <label className="form-label">设备昵称
        <input autoFocus value={value} maxLength={48} placeholder="例如 测试 iPhone"
          onChange={(event) => setValue(event.target.value)} />
      </label>
      {nickname && <p>留空可恢复为 IP 显示。</p>}
    </form>
  </ToolDialog>
}

const groupKey = (kind, name) => JSON.stringify([kind, name])
const hostKey = ({ client, application, host }) => JSON.stringify(['host', client, application, host])
const pathKey = (hostScope, path) => groupKey('path', [hostKey(hostScope), path])
const isLocalClient = (client, address) => client === address || client === '本机' || client === '::1' || client.startsWith('127.')

function TreeRow({ label, title = label, icon: Icon, iconSource, count, open, onToggle, active, onSelect, onKeyDown, onContextMenu, trailing, detail, pinned }) {
  const Disclosure = open ? ChevronDown : ChevronRight
  return <div className={`sidebar-tree-row${active ? ' sidebar-tree-active' : ''}`} onContextMenu={onContextMenu}>
    {onToggle ? <button type="button" className="tree-toggle" aria-label={`${open ? '收起' : '展开'} ${label}`}
      aria-expanded={open} onClick={onToggle}><Disclosure size={12} /></button>
      : <span className="sidebar-tree-spacer" />}
    <button type="button" className="sidebar-tree-label" title={title} aria-label={title}
      aria-pressed={active} aria-expanded={onSelect ? undefined : open} onClick={onSelect ?? onToggle} onKeyDown={onKeyDown}>
      {iconSource ? <img className="sidebar-tree-icon" src={iconSource} alt="" width="14" height="14" />
        : <Icon className="sidebar-tree-icon" size={14} aria-hidden="true" />}
      <span className="sidebar-tree-text">
        <span className="sidebar-tree-name">{label}</span>
        {pinned && <Pin className="sidebar-tree-pin" size={10} aria-hidden="true" />}
        {detail && <small className="sidebar-tree-detail mono">{detail}</small>}
      </span>
      {count != null && <span className="sidebar-tree-count">{count}</span>}
    </button>
    {trailing}
  </div>
}

export default function TrafficSidebar({
  entries, scope, setScope, selectedId, pinnedRequests, pinnedClients = [], onOpenPin, onUnpin, onToggleClientPin,
  onOpenSaved, savedCount, onSaveRequest, onPinRequest, onSelectRequest, nicknames, onRename, localAddress, liveAddress,
}) {
  const [expanded, setExpanded] = useState(() => new Set([
    'applications', pinnedRequests.length && 'pins', pinnedClients.length && 'device-pins',
    scope.client && groupKey('client', scope.client),
    scope.application && groupKey('application', scope.application),
    !scope.client && !scope.application && scope.host && 'domains', scope.host && hostKey(scope),
    ...(scope.path == null ? [] : scope.path.slice(1).split('/').map((_, index, segments) =>
      pathKey(scope, '/' + segments.slice(0, index + 1).join('/')))),
  ].filter(Boolean)))
  const [menu, setMenu] = useState(null)
  const [renameClient, setRenameClient] = useState(null)
  const { clients, applications, domains } = useMemo(() => ({
    clients: groupBy(entries, clientAddress),
    applications: groupBy(entries.filter((entry) => entry.application?.id), (entry) => entry.application.id),
    domains: groupBy(entries, (entry) => entry.host),
  }), [entries])
  const clientGroups = useMemo(() => {
    const pinned = new Set(pinnedClients)
    return [...clients].sort(([first], [second]) => Number(pinned.has(second)) - Number(pinned.has(first)))
  }, [clients, pinnedClients])

  function toggle(key, forceOpen = false) {
    setExpanded((current) => {
      const next = new Set(current)
      if (!forceOpen && next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })
  }

  function openClientMenu(event, client, anchored = false) {
    event.preventDefault()
    const source = event.currentTarget
    const focus = source.closest('.sidebar-tree-row')?.querySelector('.sidebar-tree-label') ?? source
    const bounds = source.getBoundingClientRect()
    setMenu({ client, focus, x: anchored ? bounds.left : event.clientX, y: anchored ? bounds.bottom : event.clientY })
  }

  function closeClientMenu(restoreFocus) {
    if (restoreFocus) menu?.focus.focus({ preventScroll: true })
    setMenu(null)
  }

  function clientName(client) {
    const nickname = clientNickname(client, nicknames)
    return { nickname, name: nickname || client, title: nickname ? `${nickname} · ${client}` : client }
  }

  function clientKeys(event, client) {
    if (event.key === 'F2') {
      event.preventDefault()
      setRenameClient(client)
    } else if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
      openClientMenu(event, client, true)
    }
  }

  function requestNode(request, nextScope, active, parentPath = '/') {
    const label = request.tunnel ? 'HTTPS 隧道' : request.method
    const name = request.tunnel ? label : label + ' ' + request.path
    const path = (request.path ?? '').split(/[?#]/, 1)[0] || '/'
    const shownPath = path === parentPath ? '/' : path.startsWith(parentPath + '/') ? path.slice(parentPath.length) : path
    const pinned = pinnedRequests.some((pin) => pin.key === captureKey(request))
    const replayable = canReplayCapture(request, liveAddress)
    return <div className="path-request-row" key={request.id}>
      <button className="path-request" type="button" title={request.url}
        aria-label={name}
        aria-current={active && selectedId === request.id ? 'true' : undefined}
        onClick={() => onSelectRequest(request, nextScope)}>
        <FileCode2 size={12} aria-hidden="true" /><span className="path-request-label mono">{label}</span>
        {!request.tunnel && <small className="path-query mono">{shownPath}</small>}
      </button>
      {(onPinRequest || onSaveRequest) && <span className="path-request-actions">
        {onPinRequest && <IconButton icon={pinned ? PinOff : Pin} size={12} disabled={!replayable && !pinned}
          label={pinned ? `取消固定 ${name}` : `固定 ${name}`}
          onClick={() => { onPinRequest(request); toggle('pins', true) }} />}
        {onSaveRequest && <IconButton icon={Archive} size={12} disabled={!replayable}
          label={`保存 ${name}`} onClick={() => onSaveRequest(request)} />}
      </span>}
    </div>
  }

  function pathNodes(node, hostScope, activeHost) {
    return [...node.children.values()].map((branch) => {
      const key = pathKey(hostScope, branch.path)
      const hasChildren = branch.children.size > 0
      const expandable = hasChildren || branch.captures.length > 1
      const request = branch.captures[0]
      const open = expandable && expanded.has(key)
      const exactScope = { ...hostScope, path: branch.path, pathExact: true }
      const active = activeHost && (scope.path === branch.path || (!expandable && request.id === selectedId))
      return <div key={key} className="sidebar-path-node">
        <TreeRow label={branch.label} title={branch.path} icon={hasChildren ? Folder : FileCode2}
          count={expandable ? branch.count : undefined} detail={expandable ? undefined : request.method}
          active={active} open={open} onToggle={expandable ? () => toggle(key) : undefined}
          onSelect={() => {
            if (!expandable) onSelectRequest(request, exactScope)
            else {
              setScope({ ...exactScope, pathExact: !hasChildren })
              toggle(key, true)
            }
          }} />
        {open && <div className="sidebar-tree-children sidebar-path-children">
          {branch.captures.map((item) => requestNode(item, exactScope, activeHost, branch.path))}
          {pathNodes(branch, hostScope, activeHost)}
        </div>}
      </div>
    })
  }

  function hostNodes(groups, parent = {}) {
    return [...groups].map(([host, requests]) => {
      const nextScope = { ...parent, host }
      const key = hostKey(nextScope)
      const open = expanded.has(key)
      const active = scope.client === parent.client && scope.application === parent.application && scope.host === host
      const paths = open ? groupCapturePaths(requests) : null
      return <div key={key}>
        <TreeRow label={host} icon={Globe2} count={requests.length} open={open}
          active={active && scope.path == null} onSelect={() => { setScope(nextScope); toggle(key, true) }} onToggle={() => toggle(key)} />
        {paths && <div className="sidebar-tree-children sidebar-path-children">
          {paths.captures.map((request) => requestNode(request, nextScope, active, '/'))}
          {pathNodes(paths, nextScope, active)}
        </div>}
      </div>
    })
  }

  function clientNode(client, requests) {
    const key = groupKey('client', client)
    const open = expanded.has(key)
    const { nickname, name, title } = clientName(client)
    const pinned = pinnedClients.includes(client)
    return <div key={client} data-client={client}>
      <TreeRow label={name} title={title} detail={nickname && client} count={requests.length}
        icon={isLocalClient(client, localAddress) ? Monitor : Smartphone} open={open} pinned={pinned}
        active={scope.client === client && !scope.host} onToggle={() => toggle(key)}
        onContextMenu={(event) => openClientMenu(event, client)}
        onSelect={() => { setScope({ client }); toggle(key, true) }}
        onKeyDown={(event) => clientKeys(event, client)}
        trailing={<IconButton icon={Ellipsis} size={13} label={`客户端 ${title} 的操作`} className="client-group-menu"
          aria-haspopup="menu" aria-expanded={menu?.client === client} onClick={(event) => openClientMenu(event, client, true)} />} />
      {open && <div className="sidebar-tree-children">
        {hostNodes(groupBy(requests, (entry) => entry.host), { client })}
      </div>}
    </div>
  }

  function applicationNode(application, requests) {
    const key = groupKey('application', application)
    const open = expanded.has(key)
    const metadata = requests.find((entry) => entry.application.icon)?.application ?? requests[0].application
    return <div key={application}>
      <TreeRow label={metadata.name} icon={AppWindow} iconSource={metadata.icon} count={requests.length} open={open}
        active={scope.application === application && !scope.host} onToggle={() => toggle(key)}
        onSelect={() => { setScope({ application }); toggle(key, true) }} />
      {open && <div className="sidebar-tree-children">
        {hostNodes(groupBy(requests, (entry) => entry.host), { application })}
      </div>}
    </div>
  }

  return <aside className="host-panel" aria-label="流量导航">
    <div className="host-list sidebar-tree">
      <section aria-label="收藏夹">
        <h2 className="host-group-label">收藏夹</h2>
        <TreeRow label="固定请求" icon={Pin} count={pinnedRequests.length} open={expanded.has('pins')} onToggle={() => toggle('pins')} />
        {expanded.has('pins') && <div className="sidebar-tree-children" role="region" aria-label="固定请求">
          {pinnedRequests.map((pin) => <div className="capture-pin-row" key={pin.key}>
            <button type="button" title={pin.draft.url} onClick={() => {
              const latest = entries.findLast((entry) => captureKey(entry) === pin.key)
              if (latest) onSelectRequest(latest, {})
              else onOpenPin(pin)
            }}><Pin size={12} /><span className="mono">{pin.draft.method} {pin.label}</span></button>
            <IconButton icon={PinOff} size={13} label={`取消固定 ${pin.label}`} onClick={() => onUnpin(pin.key)} />
          </div>)}
          {!pinnedRequests.length && <p className="host-empty">暂无固定请求</p>}
        </div>}
        <TreeRow label="固定设备" icon={Monitor} count={pinnedClients.length} open={expanded.has('device-pins')}
          onToggle={() => toggle('device-pins')} />
        {expanded.has('device-pins') && <div className="sidebar-tree-children" role="region" aria-label="固定设备">
          {pinnedClients.map((client) => {
            const { nickname, name, title } = clientName(client)
            return <div className="capture-pin-row" key={client}>
              <button type="button" title={title} aria-label={title} onClick={() => setScope({ client })}
                onContextMenu={(event) => openClientMenu(event, client)} onKeyDown={(event) => clientKeys(event, client)}>
                <Monitor size={12} aria-hidden="true" /><span className={nickname ? undefined : 'mono'}>{name}</span>
              </button>
              <IconButton icon={PinOff} size={13} label={`取消固定设备 ${title}`} onClick={() => onToggleClientPin(client)} />
            </div>
          })}
          {!pinnedClients.length && <p className="host-empty">暂无固定设备</p>}
        </div>}
        <TreeRow label="已保存请求" icon={Archive} count={savedCount} onSelect={onOpenSaved} />
      </section>
      <section aria-label="设备">
        <h2 className="host-group-label">设备</h2>
        {clientGroups.map(([client, requests]) => clientNode(client, requests))}
        {!clients.size && <p className="host-empty">暂无设备流量</p>}
      </section>
      <section aria-label="全部流量分组">
        <button type="button" className="host-group-label sidebar-clear-scope" aria-label="全部流量"
          aria-pressed={!scope.client && !scope.application && !scope.host} onClick={() => setScope({})}>全部</button>
        <TreeRow label="应用程序" icon={Folder} count={applications.size} open={expanded.has('applications')}
          onToggle={() => toggle('applications')} />
        {expanded.has('applications') && <div className="sidebar-tree-children">
          {[...applications].map(([id, requests]) => applicationNode(id, requests))}
          {!applications.size && <p className="host-empty">暂无已识别的本机应用</p>}
        </div>}
        <TreeRow label="域名" icon={Globe2} count={domains.size} open={expanded.has('domains')} onToggle={() => toggle('domains')} />
        {expanded.has('domains') && <div className="sidebar-tree-children">
          {hostNodes(domains)}
          {!domains.size && <p className="host-empty">暂无域名</p>}
        </div>}
      </section>
    </div>
    {menu && <ContextMenu target={menu} label="客户端操作" groups={[[
      { id: 'rename', label: '重命名客户端…' },
      ...(clientNickname(menu.client, nicknames) ? [{ id: 'reset', label: '恢复默认名称' }] : []),
    ], [
      { id: 'pin', label: pinnedClients.includes(menu.client) ? '取消固定设备' : '固定设备' },
    ]]} onDismiss={closeClientMenu} onAction={(action) => {
      if (action === 'rename') setRenameClient(menu.client)
      if (action === 'reset') onRename(menu.client, '')
      if (action === 'pin') {
        onToggleClientPin(menu.client)
        toggle('device-pins', true)
      }
    }} />}
    {renameClient && <ClientNameDialog key={renameClient} client={renameClient}
      nickname={clientNickname(renameClient, nicknames)} onClose={() => setRenameClient(null)}
      onSave={(name) => { onRename(renameClient, name); setRenameClient(null) }} />}
  </aside>
}
