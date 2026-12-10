import React, { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  Activity, ArrowLeftRight, ArrowRightFromLine, Ban, Braces, Check, CircleAlert, CirclePause, Command,
  FileCode2, FileDown, Gauge, Globe2, Layers3, Monitor, Moon, Network, Palette, PanelBottom, PanelLeft, PanelRight, Pause, Play, Search, ShieldCheck, SwatchBook,
  SlidersHorizontal, SquarePen, SquareStack, Sun, Trash2, X, ZapOff,
} from 'lucide-react'
import Traffic from './Traffic.jsx'
import TrafficFilters from './TrafficFilters.jsx'
import MenuSelect from './MenuSelect.jsx'
import { bindTextSelection } from './textSelection.js'
import { compileTrafficFilters } from './trafficFilters.js'
import { CaptureNote } from './CaptureMenu.jsx'
import { SelectedTimestampMenu, timestampCopyFailedEvent } from './TimestampMenu.jsx'
import {
  archiveForCapture, canReplayCapture, captureCopiedEvent, captureDraft, captureHostname, captureKey, captureReplay, commandForCapture,
  copyCaptureText, downloadCapture, requestText, responseText, sslProxyEnabled,
} from './captureActions.js'
import Composer, { makeTab } from './Composer.jsx'
import { requestDraft } from './requestImport.js'
import CollectionImport from './CollectionImport.jsx'
import { DemoToolsMenu, DesktopDialog } from './DesktopTools.jsx'
import MobileCertificate from './MobileCertificate.jsx'
import NetworkSpeed from './NetworkSpeed.jsx'
import ActiveToolStatus from './ActiveToolStatus.jsx'
import { storedCaptureContent, storedCaptureText } from './StoredCaptureBody.jsx'
import ProxyStatus, { validateProxyBinding } from './ProxyStatus.jsx'
import ToolSettings, { ToolDialog, toolNames } from './ToolSettings.jsx'
import TrafficColumnsDialog from './TrafficColumnsDialog.jsx'
import { defaultTrafficColumns, toggleTrafficColumn } from './trafficColumns.js'
import ExternalProxySettings, { defaultExternalProxy } from './ExternalProxySettings.jsx'
import McpSettings from './McpSettings.jsx'
import LocalMappingDialog from './LocalMapping.jsx'
import CertificateSettings from './CertificateSettings.jsx'
import BreakpointDialog from './BreakpointDialog.jsx'
import { desktop, errorMessage, isDesktop } from './desktop.js'
import { Environments, Rules } from './Settings.jsx'
import { IconButton, Switch, saveStored, useStored } from './shared.jsx'
import {
  buildSamples, initialCollections, initialEnvironments, initialRules, newId, prepareRequest, simulateResponse,
} from './mock.js'

const initialTrafficFilters = { protocol: 'All', format: 'All', statuses: [], rules: [], combine: 'all' }
const trafficSearchScopes = [{ id: 'traffic', label: '流量' }, { id: 'response', label: '响应正文' }]

const layoutChoices = [
  { id: 'focus', icon: SquareStack, label: '专注详情', title: '仅显示详情' },
  { id: 'split-left', icon: PanelLeft, label: '详情在左', title: '详情在左，列表在右' },
  { id: 'stacked', icon: PanelBottom, label: '上下分栏', title: '列表在上，详情在下' },
  { id: 'split-right', icon: PanelRight, label: '详情在右', title: '列表在左，详情在右' },
]

function initialLayout() {
  try {
    const saved = localStorage.getItem('relay-workspace-layout')
    if (saved !== null) {
      const value = JSON.parse(saved)
      if (layoutChoices.some((choice) => choice.id === value)) return value
    }
    const legacy = localStorage.getItem('relay-side-layout')
    if (legacy !== null) return JSON.parse(legacy) ? 'split-right' : 'stacked'
  } catch {
    // 存储不可用时回退到默认布局。
  }
  return 'stacked'
}

function appendRequestDrafts(collection, drafts) {
  const key = (method, name) => JSON.stringify([method, name])
  const usedNames = new Set(collection.map(({ method, name }) => key(method, name)))
  return [...collection, ...drafts.map((draft) => {
    let name = draft.name
    let suffix = 2
    while (usedNames.has(key(draft.method, name))) name = `${draft.name} (${suffix++})`
    usedNames.add(key(draft.method, name))
    return { ...draft, name }
  })]
}

async function withCaptureBodies(entry, request, response) {
  if (request && entry.requestBodyStored) entry = { ...entry, requestBody: await storedCaptureText(entry, 'request') }
  if (response && entry.responseBodyStored) entry = { ...entry, responseRaw: await storedCaptureText(entry, 'response') }
  return entry
}

async function captureForExport(entry) {
  if (entry.requestBodyStored) {
    const { text, base64 } = await storedCaptureContent(entry, 'request')
    entry = { ...entry, requestBody: text ?? '', ...(base64 && { requestPreviewBase64: base64 }) }
  }
  if (entry.responseBodyStored) {
    const { text, base64 } = await storedCaptureContent(entry, 'response')
    entry = { ...entry, responseRaw: text ?? '', ...(base64 && { responsePreviewBase64: base64 }) }
  }
  return entry
}

const navigation = [
  { id: 'traffic', label: '抓包', icon: Activity },
  { id: 'api', label: '接口集合', icon: Layers3 },
  { id: 'rules', label: '规则', icon: SlidersHorizontal },
  { id: 'env', label: '环境变量', icon: Braces },
]
const initialBinding = { bindAddress: '0.0.0.0', port: 8888 }
const initialProxy = { ...initialBinding, active: false, address: '127.0.0.1:8888', ip: '127.0.0.1', serving: false, platform: '' }
const collectionName = isDesktop ? 'Hopxy 请求' : 'Northstar 接口'
const defaultTools = {
  ...initialBinding, rules: [], disabled: [], externalProxy: defaultExternalProxy, columns: defaultTrafficColumns,
  headerColumns: [], previewers: [], toolbar: [], httpsHosts: [], cacheDisabled: false,
}
const shortcutIcons = {
  breakpoint: CirclePause, local: FileDown, remote: ArrowRightFromLine, block: Ban, allow: ShieldCheck,
  protobuf: FileCode2, network: Gauge, reverse: ArrowLeftRight, dns: Globe2, cache: ZapOff, ssl: ShieldCheck,
}

const accentChoices = [
  ['#79a9ee', '雾蓝'], ['#a393ed', '淡紫'], ['#64b5a9', '青绿'], ['#d1a367', '暖金'],
]
const defaultAccent = accentChoices[0][0]
const isAccent = (color) => /^#[0-9a-f]{6}$/i.test(color)
const themeChoices = [
  ['system', '跟随系统', Monitor], ['light', '浅色', Sun], ['dark', '深色', Moon], ['graphite', '石墨灰', SwatchBook],
]

function AppearanceDialog({ theme, onThemeChange, accent, onAccentChange, onClose }) {
  const choice = accentChoices.find(([color]) => color === accent)
  return <ToolDialog title="界面配色" icon={Palette} className="appearance-dialog" onClose={onClose}
    actions={<button type="button" className="outline-button" onClick={onClose}>完成</button>}>
    <fieldset className="appearance-section">
      <legend>主题</legend>
      <div className="appearance-modes">
        {themeChoices.map(([value, label, Icon]) => <label key={value}>
          <input className="sr-only" type="radio" name="appearance-theme" checked={theme === value}
            onChange={() => onThemeChange(value)} />
          <Icon size={14} aria-hidden="true" />{label}
        </label>)}
      </div>
    </fieldset>
    <fieldset className="appearance-section">
      <legend>强调色</legend>
      <div className="appearance-options">
        {accentChoices.map(([color, label]) => <button type="button" key={color}
          aria-pressed={choice?.[0] === color} onClick={() => onAccentChange(color)}>
          <span className="accent-swatch" style={{ backgroundColor: color }} />{label}
          {choice?.[0] === color && <Check size={13} aria-hidden="true" />}
        </button>)}
        <label className="appearance-custom"><input type="color" value={accent} aria-label="自定义强调色"
          onChange={(event) => onAccentChange(event.target.value)} />自定义颜色
          {!choice && <Check size={13} aria-hidden="true" />}
        </label>
      </div>
    </fieldset>
  </ToolDialog>
}

function CertificateDialog({ address, installed, onInstall, onClose }) {
  const dialog = useRef(null)
  useEffect(() => {
    const node = dialog.current
    node.showModal()
    return () => node.close()
  }, [])
  return <dialog ref={dialog} className="modal" onCancel={(event) => { event.preventDefault(); onClose() }}
    onClick={(event) => { if (event.target === event.currentTarget) onClose() }} aria-labelledby="certificate-title">
    <div className="modal-inner">
      <div className="modal-title">
        <div className="heading-icon"><ShieldCheck size={19} /></div>
        <h2 id="certificate-title">配置演示证书</h2>
        <IconButton icon={X} label="关闭证书设置" onClick={onClose} />
      </div>
      <p>为 <code>{address}</code> 的模拟代理配置演示证书。</p>
      <div className="modal-actions">
        <button type="button" className="outline-button" onClick={onClose}>关闭</button>
        <button type="button" className="primary-button" onClick={onInstall} disabled={installed}>
          {installed ? <Check size={15} /> : <ShieldCheck size={15} />}{installed ? '已配置' : '配置证书'}
        </button>
      </div>
    </div>
  </dialog>
}

export default function App() {
  const [view, setView] = useState('traffic')
  const [entries, setEntries] = useState(() => isDesktop ? [] : buildSamples())
  const [selection, setSelection] = useState(() => ({ ids: new Set(), anchor: null }))
  const [trafficScope, setTrafficScope] = useState({})
  const [clientNicknames, setClientNicknames] = useStored('client-nicknames', {})
  const [trafficFilters, setTrafficFilters] = useState(initialTrafficFilters)
  const [filterFocusRequested, setFilterFocusRequested] = useState(false)
  const [searchScope, setSearchScope] = useState('traffic')
  const searchingResponse = searchScope === 'response'
  const compiledFilters = useMemo(() => compileTrafficFilters(trafficFilters.rules, trafficFilters.combine), [trafficFilters.rules, trafficFilters.combine])
  const [query, setQuery] = useState('')
  const [proxy, setProxy] = useState(!isDesktop)
  const [proxyInfo, setProxyInfo] = useState(initialProxy)
  const [demoProxy, setDemoProxy] = useStored('demo-proxy-settings', initialBinding)
  const [proxyBusy, setProxyBusy] = useState(false)
  const [system, setSystem] = useState(false)
  const [layout, setLayout] = useState(initialLayout)
  useEffect(() => { saveStored('workspace-layout', layout) }, [layout])
  const [savedTheme, setTheme] = useStored('workspace-theme', 'system')
  const theme = themeChoices.some(([value]) => value === savedTheme) ? savedTheme : 'system'
  const [savedAccent, setAccent] = useStored('workspace-accent', defaultAccent)
  const accent = isAccent(savedAccent) ? savedAccent : defaultAccent
  const [certificate, setCertificate] = useStored('certificate', false)
  const [modal, setModal] = useState(false)
  const [desktopDialog, setDesktopDialog] = useState(null)
  const [httpsHosts, setHttpsHosts] = useStored('https-hosts', [])
  const [browserColumns, setBrowserColumns] = useStored('traffic-columns', {})
  const [tools, setTools] = useState(() => isDesktop ? defaultTools : { ...defaultTools, ...demoProxy, ...browserColumns })
  const [savingColumns, setSavingColumns] = useState(false)
  const [breakpoints, setBreakpoints] = useState([])
  const [mcpRuleDrafts, setMcpRuleDrafts] = useState([])
  const [environments, setEnvironments] = useStored('environments', isDesktop ? initialEnvironments.filter(({ id }) => id === 'local').map((item) => ({
    ...item, rows: [{ ...item.rows[0], value: 'http://127.0.0.1:3000' }],
  })) : initialEnvironments)
  const [environment, setEnvironment] = useStored('active-env', isDesktop ? 'local' : 'development')
  const [rules, setRules] = useStored('rules', isDesktop ? [] : initialRules)
  const [collections, setCollections] = useStored('collections', isDesktop ? [] : initialCollections)
  const [importSource, setImportSource] = useState(null)
  const [pinnedRequests, setPinnedRequests] = useStored('pinned-requests', [])
  const [pinnedClients, setPinnedClients] = useStored('pinned-clients', [])
  const [noteEntry, setNoteEntry] = useState(null)
  const [suggestedPattern, setSuggestedPattern] = useState('')
  const [localMappingCapture, setLocalMappingCapture] = useState(null)
  const [tabs, setTabs] = useState(() => [makeTab(isDesktop ? undefined : initialCollections[0])])
  const [current, setCurrent] = useState(tabs[0].id)
  const [notice, setNotification] = useState(null)
  const search = useRef(null)
  const sequence = useRef(9)
  const proxyState = useRef(proxy)
  const timers = useRef(new Map())
  const nativeAction = useRef(null)
  const nativeDraft = useRef(null)
  const batchReplayBusy = useRef(false)
  const oldHttpsHosts = useRef(httpsHosts)
  const clearedGeneration = useRef(0)
  const nativeTheme = useRef('system')
  const activeTimers = timers.current
  const macTitlebar = isDesktop && (proxyInfo.platform === 'macos' || /Macintosh|Mac OS/.test(navigator.userAgent))
  const variables = useMemo(() => Object.fromEntries(
    (environments.find((item) => item.id === environment)?.rows ?? [])
      .filter((item) => item.enabled && item.key.trim()).map((item) => [item.key.trim(), item.value]),
  ), [environment, environments])

  function setNotice(message, isError = false) {
    setNotification({ message, isError })
  }

  useEffect(bindTextSelection, [])

  useEffect(() => {
    const showCopied = () => setNotification({ placement: 'proxy', message: '已拷贝' })
    const showCopyError = () => setNotification({ message: '无法拷贝本地时间。', isError: true })
    window.addEventListener(captureCopiedEvent, showCopied)
    window.addEventListener(timestampCopyFailedEvent, showCopyError)
    return () => {
      window.removeEventListener(captureCopiedEvent, showCopied)
      window.removeEventListener(timestampCopyFailedEvent, showCopyError)
    }
  }, [])

  useLayoutEffect(() => {
    const root = document.documentElement
    root.style.setProperty('--accent-source', accent)
    return () => root.style.removeProperty('--accent-source')
  }, [accent])

  useLayoutEffect(() => {
    const root = document.documentElement
    const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
    const apply = () => { root.dataset.theme = theme === 'system' ? (systemTheme.matches ? 'dark' : 'light') : theme }
    apply()
    if (theme === 'system') systemTheme.addEventListener('change', apply)
    return () => systemTheme.removeEventListener('change', apply)
  }, [theme])

  useEffect(() => {
    if (!isDesktop || nativeTheme.current === theme) return
    nativeTheme.current = theme
    desktop.setTheme(theme === 'system' ? null : theme === 'graphite' ? 'dark' : theme).catch((error) => setNotice(errorMessage(error)))
  }, [theme])

  useEffect(() => {
    const listener = (event) => {
      if (!(event.metaKey || event.ctrlKey)) return
      const key = event.key.toLowerCase()
      if (key === 'f' && !event.shiftKey && !event.altKey && !event.defaultPrevented && !document.querySelector('dialog[open]')) {
        event.preventDefault()
        openTrafficFilters()
        return
      }
      if (key === 'k') {
        event.preventDefault()
        search.current?.focus()
        search.current?.select()
      }
    }
    window.addEventListener('keydown', listener)
    return () => window.removeEventListener('keydown', listener)
  }, [])

  useEffect(() => () => { if (!isDesktop) activeTimers.forEach(clearTimeout) }, [activeTimers])
  useEffect(() => {
    if (!isDesktop) return undefined
    let mounted = true
    function report(error) { if (mounted) setNotice(errorMessage(error)) }
    const proxySubscription = desktop.onProxyInfo((info) => { if (mounted) updateProxyInfo(info) })
    proxySubscription.catch(report).then(() => desktop.info()).then((info) => {
      if (mounted) updateProxyInfo(info)
    }).catch(report)
    desktop.tools().then(async (config) => {
      if (!mounted) return
      if (!config.httpsHosts.length && oldHttpsHosts.current.length) {
        config = { ...config, httpsHosts: oldHttpsHosts.current }
        await desktop.saveTools(config)
      }
      if (mounted) setTools(config)
    }).catch(report)
    const subscriptions = [
      desktop.onCapture((capture, generation) => {
        if (mounted) {
          setEntries((list) => {
            if (generation < clearedGeneration.current) return list
            const next = [...list, { ...capture, captureGeneration: generation }]
            return list.at(-1)?.id > capture.id ? next.sort((a, b) => a.id - b.id) : next
          })
        }
      }),
      desktop.onAction((action) => { if (mounted) nativeAction.current?.(action) }),
      desktop.onMcpDraft((draft) => { if (mounted) nativeDraft.current?.(draft) }),
      proxySubscription,
      desktop.onBreakpoint(({ id, breakpoint }) => {
        if (mounted) setBreakpoints((pending) => breakpoint ? [...pending, breakpoint] : pending.filter((hit) => hit.id !== id))
      }),
      desktop.onToolError(report),
      desktop.onExternal(({ settings }) => {
        if (mounted) setTools((current) => ({ ...current, externalProxy: settings }))
      }),
    ]
    for (const subscription of subscriptions) subscription.catch(report)
    return () => {
      mounted = false
      for (const subscription of subscriptions) subscription.then((unlisten) => unlisten()).catch(() => {})
    }
  }, [])

  useEffect(() => {
    if (mcpRuleDrafts.length && !desktopDialog && !modal && importSource === null && !noteEntry && !breakpoints.length) {
      setDesktopDialog('mcp-rule')
    }
  }, [mcpRuleDrafts, desktopDialog, modal, importSource, noteEntry, breakpoints])
  useEffect(() => {
    if (!notice) return undefined
    const timeout = setTimeout(() => setNotification((current) => current === notice ? null : current), notice.placement === 'proxy' ? 1600 : 2600)
    return () => clearTimeout(timeout)
  }, [notice])

  async function toggleProxy() {
    if (proxyBusy) return
    const next = !proxy
    if (isDesktop) {
      setProxyBusy(true)
      try {
        updateProxyInfo(await desktop.capture(next))
      } catch (error) {
        setNotice(errorMessage(error))
        try { updateProxyInfo(await desktop.info()) } catch { /* Keep the last known state. */ }
      } finally {
        setProxyBusy(false)
      }
      return
    }
    proxyState.current = next
    setProxy(next)
    if (!next) setSystem(false)
  }

  function resetFilters() {
    setQuery('')
    setTrafficScope({})
    setTrafficFilters(initialTrafficFilters)
  }

  function openTrafficFilters() {
    setView('traffic')
    setFilterFocusRequested(true)
  }

  function renameClient(client, name) {
    setClientNicknames((current) => {
      const next = { ...current }
      if (name) next[client] = name
      else delete next[client]
      return next
    })
  }

  function toggleClientPin(client) {
    const pinned = pinnedClients.includes(client)
    setPinnedClients((list) => pinned ? list.filter((item) => item !== client) : [...list, client])
    setNotice(pinned ? '已取消固定设备' : '已固定设备')
  }

  async function clearTraffic() {
    if (isDesktop) {
      try {
        const generation = await desktop.clear()
        clearedGeneration.current = Math.max(clearedGeneration.current, generation)
      } catch (error) {
        setNotice(errorMessage(error))
        return
      }
    }
    setEntries((current) => isDesktop ? current.filter((entry) => entry.captureGeneration >= clearedGeneration.current) : [])
    selectRequest(null)
    resetFilters()
    setNotice('已清空抓包记录')
  }

  async function handleDesktopAction(action) {
    if (action === 'find-traffic') {
      if (!document.querySelector('dialog[open]')) openTrafficFilters()
      return
    }
    if (action === 'toggle-capture') return toggleProxy()
    if (action === 'clear-capture') return clearTraffic()
    if (action === 'new-request') return newTab()
    if (action === 'open-rules') return setView('rules')
    if (action === 'cache-disabled' || action === 'cache-enabled') {
      const disabled = action === 'cache-disabled'
      setTools((config) => ({ ...config, cacheDisabled: disabled }))
      return setNotice(disabled ? '已停用缓存' : '已恢复缓存')
    }
    if (action === 'export-certificate') {
      try {
        if (await desktop.exportCertificate()) setNotice('已导出根证书')
      } catch (error) {
        setNotice(errorMessage(error))
      }
      return
    }
    if (action === 'tool-local') setLocalMappingCapture(null)
    setDesktopDialog(action)
  }
  nativeAction.current = handleDesktopAction

  function updateProxyInfo(info) {
    setProxyInfo(info)
    setProxy(info.active)
  }

  async function saveTools(config, importing = false) {
    const binding = validateProxyBinding(config.bindAddress ?? initialBinding.bindAddress, config.port)
    config = { ...config, ...binding }
    if (isDesktop) {
      updateProxyInfo(await desktop.saveTools(config, importing))
      if (importing) config = await desktop.tools()
      setTools((current) => importing ? config : { ...config, externalProxy: current.externalProxy })
    } else {
      setDemoProxy(binding)
      setTools(config)
      setBrowserColumns({ columns: config.columns, headerColumns: config.headerColumns })
    }
    setHttpsHosts(config.httpsHosts)
    setNotice('已保存调试工具设置')
  }

  async function saveTrafficColumns(patch) {
    setSavingColumns(true)
    try {
      await saveTools({ ...tools, ...patch })
    } finally {
      setSavingColumns(false)
    }
  }

  function changeTrafficColumn(key) {
    if (savingColumns) return
    saveTrafficColumns({ columns: toggleTrafficColumn(key, tools.columns) }).catch((error) => setNotice(errorMessage(error)))
  }

  async function saveExternal(settings, passwords) {
    const result = await desktop.saveExternal(settings, passwords)
    setTools((current) => ({ ...current, externalProxy: result.settings }))
    setNotice(result.settings.enabled ? '已启用外部代理' : '已保存外部代理设置')
  }

  async function saveProxySettings(binding) {
    if (isDesktop) {
      try {
        updateProxyInfo(await desktop.saveProxySettings(binding))
      } catch (error) {
        try { updateProxyInfo(await desktop.info()) } catch { /* Keep the last known state. */ }
        throw error
      }
    } else {
      setDemoProxy((current) => ({ ...current, ...binding }))
    }
    setTools((current) => ({ ...current, ...binding }))
  }

  async function changeSystemProxy(enabled) {
    if (proxyBusy || (enabled && !proxy)) return
    setProxyBusy(true)
    try {
      updateProxyInfo(await desktop.setSystemProxy(enabled))
    } catch (error) {
      setNotice(errorMessage(error))
      try { updateProxyInfo(await desktop.info()) } catch { /* Keep the last known state. */ }
    } finally {
      setProxyBusy(false)
    }
  }

  async function inspectHost(host, enabled = true) {
    try {
      const hosts = tools.httpsHosts.filter((rule) => {
        const value = rule.trim().toLowerCase().replace(/\.$/, '')
        return value !== host && value !== '!' + host
      })
      if (enabled && !sslProxyEnabled(host, hosts)) hosts.push(host)
      if (!enabled && sslProxyEnabled(host, hosts)) hosts.push('!' + host)
      await saveTools({ ...tools, httpsHosts: hosts })
      setNotice(enabled ? `已为 ${host} 启用 SSL 代理，下次请求生效` : `已为 ${host} 禁用 SSL 代理，下次请求生效`)
    } catch (error) { setNotice(errorMessage(error)) }
  }

  async function toggleTool(kind) {
    if (kind === 'ssl') return setDesktopDialog('https-hosts')
    const config = kind === 'cache' ? { ...tools, cacheDisabled: !tools.cacheDisabled }
      : { ...tools, disabled: tools.disabled.includes(kind) ? tools.disabled.filter((key) => key !== kind) : [...tools.disabled, kind] }
    try { await saveTools(config) }
    catch (error) { setNotice(errorMessage(error)) }
  }

  function newTab(from) {
    const tab = makeTab(from)
    setTabs((list) => [...list, tab])
    setCurrent(tab.id)
    setView('api')
    return tab
  }

  nativeDraft.current = ({ kind, draft }) => {
    if (kind === 'rule') {
      const id = newId()
      setMcpRuleDrafts((drafts) => [...drafts, { id, rule: draft }])
      return
    }
    const { method, url, headers, body } = draft
    try {
      newTab(requestDraft({ name: 'MCP 请求', method, url, headers: Object.entries(headers), body }))
      setNotice('已打开 MCP 请求草稿。检查地址、请求头和正文后可发送。')
    } catch (error) {
      setNotice(errorMessage(error), true)
    }
  }

  function updateTab(id, patch) {
    setTabs((list) => list.map((tab) => tab.id === id ? { ...tab, ...patch } : tab))
  }

  function closeTab(id) {
    if (!isDesktop) clearTimeout(timers.current.get(id))
    timers.current.delete(id)
    const remaining = tabs.filter((tab) => tab.id !== id)
    if (!remaining.length) remaining.push(makeTab())
    if (current === id) setCurrent(remaining[Math.max(0, tabs.findIndex((tab) => tab.id === id) - 1)]?.id ?? remaining[0].id)
    setTabs(remaining)
  }

  function replay(entry) {
    return newTab(captureDraft(entry))
  }

  function selectRequest(id) {
    setSelection({ ids: new Set(id == null ? [] : [id]), anchor: id })
  }

  async function deleteRequests(entries) {
    const ids = new Set(entries.map((entry) => entry.id))
    if (isDesktop && ids.size) await desktop.discardCaptures([...ids])
    setEntries((list) => list.filter((entry) => !ids.has(entry.id)))
    setSelection((current) => ({
      ids: new Set([...current.ids].filter((id) => !ids.has(id))),
      anchor: ids.has(current.anchor) ? null : current.anchor,
    }))
  }

  function updateCapture(id, patch) {
    setEntries((list) => list.map((entry) => entry.id === id ? { ...entry, ...patch } : entry))
  }

  async function captureAction(action, entry, value) {
    const clipboard = {
      'copy-url': () => entry.url,
      'copy-curl': () => commandForCapture(entry),
      'copy-cell': () => value,
      'copy-request': () => requestText(entry),
      'copy-response': () => responseText(entry),
      'copy-json': () => JSON.stringify(entry, null, 2),
    }
    const copying = Object.hasOwn(clipboard, action)
    try {
      const needsRequest = ['replay', 'edit-replay', 'save', 'pin', 'copy-curl', 'copy-request', 'export-har', 'export-json', 'copy-json'].includes(action)
      const needsResponse = ['copy-response', 'export-body', 'export-har', 'export-json', 'copy-json', 'rule-local'].includes(action)
      if (entry.requestBodyStored || entry.responseBodyStored) entry = await withCaptureBodies(entry, needsRequest, needsResponse)
      if (copying) {
        await copyCaptureText(clipboard[action]())
        return
      }
      if (action.startsWith('export-')) {
        const format = { 'export-har': 'har', 'export-json': 'json', 'export-body': 'txt' }[action]
        const content = format === 'txt' ? responseText(entry) : JSON.stringify(format === 'har' ? archiveForCapture(entry) : entry, null, 2)
        if (isDesktop) {
          if (!await desktop.exportCapture(entry.id, format, content)) return
        } else downloadCapture(entry.id, format, content)
        setNotice('已导出捕获请求')
        return
      }
      if (action.startsWith('rule-')) {
        const type = action.slice(5)
        if (type === 'local') setLocalMappingCapture(entry)
        else setSuggestedPattern(entry.tunnel ? captureHostname(entry) : entry.url)
        setDesktopDialog('tool-' + type)
        return
      }
      switch (action) {
        case 'replay': deliver(replay(entry), captureReplay(entry)); break
        case 'edit-replay': replay(entry); break
        case 'save': saveToCollection({ ...captureDraft(entry), name: entry.url }); break
        case 'pin': {
          const key = captureKey(entry)
          const pinned = pinnedRequests.some((item) => item.key === key)
          const data = pinned ? null : { key, label: entry.path, draft: captureDraft(entry) }
          setPinnedRequests((items) => data
            ? [...items.filter((item) => item.key !== key), data]
            : items.filter((item) => item.key !== key))
          setNotice(pinned ? '已取消固定' : '已固定到「固定请求」')
          break
        }
        case 'note': setNoteEntry(entry); break
        case 'highlight-color': updateCapture(entry.id, { highlight: value }); break
        case 'clear-highlight': updateCapture(entry.id, { highlight: '' }); break
        case 'delete':
          await deleteRequests([entry])
          break
        case 'ssl': {
          const name = captureHostname(entry)
          await inspectHost(name, !sslProxyEnabled(name, tools.httpsHosts))
          break
        }
      }
    } catch (error) {
      const message = errorMessage(error)
      setNotice(copying ? `复制失败。${message}` : message, copying)
    }
  }

  async function replaySelected(entries) {
    if (batchReplayBusy.current) return
    batchReplayBusy.current = true
    setNotice(`正在重放 ${entries.length} 个请求`)
    let failures = 0
    try {
      for (const entry of entries) {
        try {
          const request = captureReplay(await withCaptureBodies(entry, true, false))
          if (isDesktop) {
            await desktop.send(request)
          } else if (proxyState.current) {
            const capture = simulateResponse(request, sequence.current++)
            setEntries((list) => [...list, capture])
          }
        } catch {
          failures++
        }
      }
      setNotice(`已重放 ${entries.length - failures} 个请求${failures ? `，失败 ${failures} 个` : ''}`)
    } finally {
      batchReplayBusy.current = false
    }
  }

  async function batchCaptureAction(action, entries, value) {
    if (!entries.length) return
    try {
      switch (action) {
        case 'copy-urls':
          await copyCaptureText(entries.map((entry) => entry.url).join('\n'))
          break
        case 'delete':
          await deleteRequests(entries)
          setNotice(`已删除 ${entries.length} 个请求`)
          break
        case 'replay':
          if (entries.every((entry) => canReplayCapture(entry, isDesktop))) await replaySelected(entries)
          break
        case 'save': {
          if (!entries.every((entry) => canReplayCapture(entry, isDesktop))) return
          const drafts = []
          for (const entry of entries) {
            drafts.push({ ...captureDraft(await withCaptureBodies(entry, true, false)), name: entry.url })
          }
          setCollections((list) => appendRequestDrafts(list, drafts))
          setNotice(`已保存 ${drafts.length} 个请求到「${collectionName}」`)
          break
        }
        case 'highlight-color':
        case 'clear-highlight': {
          const selected = new Set(entries.map((entry) => entry.id))
          setEntries((list) => list.map((entry) => selected.has(entry.id)
            ? { ...entry, highlight: action === 'clear-highlight' ? '' : value } : entry))
          break
        }
        case 'export-har':
        case 'export-json': {
          const records = []
          for (const entry of entries) records.push(await captureForExport(entry))
          const format = action === 'export-har' ? 'har' : 'json'
          let payload = records
          if (format === 'har') {
            const archives = records.map(archiveForCapture)
            payload = { log: { ...archives[0].log, entries: archives.flatMap(({ log }) => log.entries) } }
          }
          const content = JSON.stringify(payload, null, 2)
          if (isDesktop) {
            if (!await desktop.exportCapture(entries[0].id, format, content)) return
          } else downloadCapture(entries[0].id, format, content)
          setNotice(`已导出 ${entries.length} 个请求`)
          break
        }
        default: break
      }
    } catch (error) {
      const copying = action === 'copy-urls'
      const message = errorMessage(error)
      setNotice(copying ? `复制失败。${message}` : message, copying)
    }
  }

  function deliver(tab, request) {
    if (timers.current.has(tab.id)) return
    updateTab(tab.id, { sending: true, response: null, error: '', pending: null })
    if (isDesktop) {
      timers.current.set(tab.id, true)
      desktop.send(request).then((response) => updateTab(tab.id, { sending: false, response }))
        .catch((error) => updateTab(tab.id, { sending: false, error: errorMessage(error) }))
        .finally(() => timers.current.delete(tab.id))
      return
    }
    const timer = setTimeout(() => {
      timers.current.delete(tab.id)
      const capture = simulateResponse(request, sequence.current++)
      updateTab(tab.id, { sending: false, response: capture })
      if (proxyState.current) setEntries((list) => [...list, capture])
    }, 280)
    timers.current.set(tab.id, timer)
  }

  function send(tab) {
    if (tab.pending || timers.current.has(tab.id)) return
    try {
      const request = prepareRequest(tab, variables, rules)
      if (request.breakpoint) updateTab(tab.id, { pending: request, error: '', response: null })
      else deliver(tab, request)
    } catch (error) {
      updateTab(tab.id, { error: error.message, response: null })
    }
  }

  function saveRequest(tab) {
    const name = tab.name === '新建请求' ? tab.url : tab.name
    const { method, url, params, headers, body, bodyType, authType, token, script } = tab
    const record = { name, method, url, params, headers, body, bodyType, authType, token, script }
    saveToCollection(record)
    updateTab(tab.id, { name })
  }

  function saveToCollection(record) {
    const matches = (item) => item.name === record.name && item.method === record.method
    setCollections((list) => list.some(matches)
      ? list.map((item) => matches(item) ? record : item)
      : [...list, record])
    setNotice(`已保存到「${collectionName}」`)
  }

  function importRequests({ requests, skipped }) {
    const next = appendRequestDrafts(collections, requests)
    try { saveStored('collections', next) }
    catch { throw new Error('无法保存接口集合。请减少导入内容后重试。') }
    setCollections(next)
    newTab(next[collections.length])
    setNotice(`已导入 ${requests.length} 个请求${skipped ? `，跳过 ${skipped} 个无法导入的请求` : ''}`)
  }

  function addEnvironment() {
    const id = newId()
    setEnvironments((list) => [...list, { id, name: '新建环境', rows: [] }])
    setEnvironment(id)
  }

  const demoIp = demoProxy.bindAddress === '0.0.0.0' ? '127.0.0.1' : demoProxy.bindAddress
  const displayProxyInfo = isDesktop ? { ...initialProxy, ...proxyInfo } : {
    ...demoProxy, ip: demoIp, address: `${demoIp}:${demoProxy.port}`,
  }
  const mobilePlatform = { 'mobile-ios': 'iOS', 'mobile-android': 'Android' }[desktopDialog]
  const certificateMode = desktopDialog === 'install-certificate' ? 'system'
    : desktopDialog?.startsWith('cert-') ? desktopDialog.slice(5) : null
  const mcpRule = desktopDialog === 'mcp-rule' ? mcpRuleDrafts[0] : null
  const toolMode = mcpRule?.rule.kind ?? (desktopDialog?.startsWith('tool-') ? desktopDialog.slice(5) : null)
  const closeDesktopDialog = () => {
    if (mcpRule) setMcpRuleDrafts((drafts) => drafts.slice(1))
    setSuggestedPattern('')
    setLocalMappingCapture(null)
    setDesktopDialog(null)
  }
  return <div className={`app-shell${view === 'traffic' ? ' has-filters' : ''}${macTitlebar ? ' mac-titlebar' : ''}`}>
    <SelectedTimestampMenu />
    <header className="titlebar" aria-label="工具栏" data-tauri-drag-region={isDesktop ? 'deep' : undefined}>
      {!isDesktop && <div className="window-dots" aria-hidden="true"><i /><i /><i /></div>}
      <div className="toolbar-start" data-tauri-drag-region={isDesktop ? 'deep' : undefined}>
        <IconButton icon={proxy ? Pause : Play} label={proxy ? '暂停代理' : '启动代理'} className="proxy-toggle"
          data-tauri-drag-region="false" disabled={proxyBusy} onClick={toggleProxy} />
        <IconButton icon={SquarePen} label="新建请求" onClick={() => newTab()} />
        <IconButton icon={Trash2} label="清空流量" disabled={!entries.length} onClick={clearTraffic} />
      </div>
      <ProxyStatus info={displayProxyInfo} active={proxy} feedback={notice?.placement === 'proxy' ? notice.message : ''} onSave={saveProxySettings}
        onOpen={() => { if (isDesktop && !proxyBusy) desktop.info().then(updateProxyInfo).catch(() => {}) }}
        systemBusy={proxyBusy} onSystemProxy={changeSystemProxy}
        onAdvanced={() => setDesktopDialog('tool-proxy')} />
      <div className="toolbar-end">
        <nav className="workspace-nav" aria-label="工作区视图" data-tauri-drag-region="false">
          {navigation.map(({ id, label, icon }) => <IconButton key={id} icon={icon} label={label} size={16}
            data-tauri-drag-region="false" aria-current={view === id ? 'page' : undefined} onClick={() => setView(id)} />)}
        </nav>
        {!isDesktop && <div className="system-control"><Network size={14} aria-hidden="true" /><Switch value={system} label="系统代理" onChange={setSystem} disabled={!proxy} /></div>}
        {isDesktop && tools.toolbar.length > 0 && <div className="tool-shortcuts" aria-label="已选工具快捷按钮">
          {tools.toolbar.map((kind) => {
            const icon = shortcutIcons[kind]
            if (!icon) return null
            const label = toolNames[kind] ?? (kind === 'cache' ? '停用缓存' : 'SSL 代理列表')
            const active = kind === 'cache' ? tools.cacheDisabled : kind === 'ssl' ? undefined : !tools.disabled.includes(kind)
            return <IconButton key={kind} icon={icon} label={label} aria-pressed={active} onClick={() => toggleTool(kind)} />
          })}
        </div>}
        <div className="layout-switcher" role="group" aria-label="工作区布局">
          {layoutChoices.map(({ id, icon, label, title }) => <IconButton key={id} icon={icon} label={label} className="layout-toggle"
            aria-pressed={layout === id} title={title} onClick={() => setLayout(id)} />)}
        </div>
        {!isDesktop && <DemoToolsMenu onOpen={() => setModal(true)} />}
      </div>
    </header>
    {view === 'traffic' && <TrafficFilters filters={trafficFilters} setFilters={setTrafficFilters} compiled={compiledFilters}
      onReset={resetFilters} queryActive={Boolean(query)} focusRequested={filterFocusRequested} onFocusHandled={setFilterFocusRequested}
      onColumns={() => setDesktopDialog('tool-columns')} onAppearance={() => setDesktopDialog('appearance')}
      onToolbar={isDesktop ? () => setDesktopDialog('tool-toolbar') : undefined} />}
    <div className="view-area">
      {view === 'traffic' && <Traffic entries={entries} query={searchingResponse ? '' : query}
        responseKeyword={searchingResponse ? query.trim() : ''} selection={selection} setSelection={setSelection}
        scope={trafficScope} setScope={setTrafficScope} onOpenSaved={() => setView('api')} savedCount={collections.length}
        nicknames={clientNicknames} onRename={renameClient}
        filters={trafficFilters} compiled={compiledFilters} layout={layout}
        onReplay={(entry) => captureAction('edit-replay', entry)} onRestore={isDesktop ? undefined : () => { resetFilters(); setEntries(buildSamples()); selectRequest(null) }} onResetFilters={resetFilters}
        liveAddress={isDesktop && displayProxyInfo.address} localAddress={isDesktop && displayProxyInfo.ip}
        systemProxy={displayProxyInfo.systemProxy} sslHosts={tools.httpsHosts} onInspectHost={isDesktop ? inspectHost : undefined}
        onCaptureAction={captureAction} onBatchAction={batchCaptureAction} pinnedRequests={pinnedRequests} onOpenPin={(pin) => newTab(pin.draft)}
        pinnedClients={pinnedClients} onToggleClientPin={toggleClientPin}
        onSaveRequest={(entry) => captureAction('save', entry)} onPinRequest={(entry) => captureAction('pin', entry)}
        onUnpin={(key) => setPinnedRequests((items) => items.filter((item) => item.key !== key))}
        columnKeys={tools.columns} headerColumns={tools.headerColumns} previewers={tools.previewers}
        onColumns={() => setDesktopDialog('tool-columns')} onToggleColumn={changeTrafficColumn} savingColumns={savingColumns}
        onSelectRequest={(request, scope) => { resetFilters(); setTrafficScope(scope); selectRequest(request.id) }} />}
      {view === 'api' && <Composer tabs={tabs} current={current} selectTab={setCurrent} newTab={newTab} closeTab={closeTab}
        updateTab={updateTab} send={send} continueRequest={(tab) => deliver(tab, tab.pending)}
        cancelRequest={(tab) => updateTab(tab.id, { pending: null })} environment={environment} environments={environments}
        setEnvironment={setEnvironment} variables={variables} collections={collections} openSaved={newTab}
        collectionName={collectionName} live={isDesktop}
        saveRequest={saveRequest} onQuickImport={setImportSource} onEnv={() => setView('env')} />}
      {view === 'rules' && <Rules entries={rules} live={isDesktop}
        add={() => setRules((items) => [...items, { id: newId(), name: '', type: 'Rewrite', pattern: '', target: '', enabled: false }])}
        change={(id, patch) => setRules((items) => items.map((item) => item.id === id ? { ...item, ...patch } : item))}
        remove={(id) => setRules((items) => items.filter((item) => item.id !== id))} />}
      {view === 'env' && <Environments entries={environments} active={environment} select={setEnvironment} add={addEnvironment}
        change={(id, patch) => setEnvironments((items) => items.map((item) => item.id === id ? { ...item, ...patch } : item))}
        remove={(id) => { setEnvironments((items) => items.filter((item) => item.id !== id)); if (environment === id) setEnvironment('') }} />}
    </div>
    <footer className="statusbar">
      <div className="traffic-search" role="search" aria-label="流量筛选">
        <MenuSelect label="搜索范围" value={searchScope} choices={trafficSearchScopes} icon={Search}
          className="traffic-search-scope" onChange={(scope) => { setSearchScope(scope); setView('traffic'); search.current?.focus() }} />
        <input ref={search} aria-label={searchingResponse ? '搜索响应正文关键字' : '按 URL、客户端、昵称或状态码筛选流量'}
          placeholder={searchingResponse ? '搜索正文关键字…' : '筛选流量…'} value={query}
          onChange={(event) => { setQuery(event.target.value); setView('traffic') }}
          onKeyDown={(event) => { if (event.key === 'Escape') { setQuery(''); event.currentTarget.blur() } }} />
        {query ? <IconButton icon={X} label="清空筛选" size={13} onClick={() => { setQuery(''); search.current.focus() }} />
          : <kbd title="按 Command 或 Control + K 聚焦筛选"><Command size={10} /> K</kbd>}
      </div>
      <span className="footer-count">已捕获 <b className="mono">{entries.length}</b> 条</span>
      <span className="footer-mock"><span />{isDesktop ? '本地会话' : '模拟会话'}</span>
      {isDesktop && <NetworkSpeed />}
      <ActiveToolStatus config={tools} onOpen={handleDesktopAction} />
    </footer>
    {notice && notice.placement !== 'proxy' && <div role={notice.isError ? 'alert' : 'status'} className="toast" data-error={notice.isError || undefined}>
      {notice.isError ? <CircleAlert size={15} aria-hidden="true" /> : <Check size={15} aria-hidden="true" />}
      <span>{notice.message}</span>
    </div>}
    {importSource !== null && <CollectionImport initialText={importSource} onImport={importRequests} onClose={() => setImportSource(null)} />}
    {desktopDialog === 'appearance' && <AppearanceDialog theme={theme} onThemeChange={setTheme}
      accent={accent} onAccentChange={setAccent} onClose={closeDesktopDialog} />}
    {modal && <CertificateDialog address={displayProxyInfo.address} installed={certificate} onInstall={() => {
      setCertificate(true); setNotice('已配置演示证书')
    }} onClose={() => setModal(false)} />}
    {mobilePlatform && <MobileCertificate key={mobilePlatform} platform={mobilePlatform} proxyInfo={proxyInfo} onClose={closeDesktopDialog} />}
    {certificateMode && <CertificateSettings key={certificateMode} mode={certificateMode} platform={proxyInfo.platform}
      onClose={closeDesktopDialog} onSuccess={(message, info) => {
        if (info) updateProxyInfo(info)
        closeDesktopDialog(); setNotice(message)
      }} />}
    {toolMode === 'external' || toolMode === 'external-enable'
      ? <ExternalProxySettings key={toolMode} settings={tools.externalProxy ?? defaultExternalProxy}
        enableOnOpen={toolMode === 'external-enable'} onSave={saveExternal} onClose={closeDesktopDialog} />
      : toolMode === 'mcp' ? <McpSettings onClose={closeDesktopDialog} />
      : toolMode === 'local' ? <LocalMappingDialog key={mcpRule?.id ?? localMappingCapture?.id ?? 'local-mapping'} config={tools}
        capture={localMappingCapture} draftRule={mcpRule?.rule} onSave={saveTools} onClose={closeDesktopDialog} />
      : toolMode === 'columns' ? <TrafficColumnsDialog entries={entries} config={tools} onSave={saveTrafficColumns} onClose={closeDesktopDialog} />
      : toolMode && <ToolSettings key={mcpRule?.id ?? toolMode} mode={toolMode} config={tools}
        suggestedPattern={suggestedPattern} draftRule={mcpRule?.rule} onSave={saveTools} onClose={closeDesktopDialog} />}
    {noteEntry && <CaptureNote entry={noteEntry} onClose={() => setNoteEntry(null)} onSave={(note) => {
      updateCapture(noteEntry.id, { note })
      setNoteEntry(null)
    }} />}
    {desktopDialog === 'https-hosts' && <DesktopDialog hosts={tools.httpsHosts} onClose={closeDesktopDialog}
      saveHosts={(hosts) => saveTools({ ...tools, httpsHosts: hosts })} />}
    {breakpoints.length > 0 && <BreakpointDialog key={breakpoints[0].id} hit={breakpoints[0]} />}
  </div>
}
