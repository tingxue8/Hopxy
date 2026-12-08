import React, { useMemo, useState } from 'react'
import {
  ChevronDown, FileCode2, FileText, FolderPlus, Pencil, Plus, Search, Trash2,
} from 'lucide-react'
import { desktop, errorMessage } from './desktop.js'
import { ContextMenu } from './CaptureMenu.jsx'
import { IconButton, Switch } from './shared.jsx'
import { ToolDialog } from './ToolSettings.jsx'
import { inspectorJsonText, parseInspectorJson } from './InspectorJson.jsx'
import { statusText } from './mock.js'

const methodChoices = ['', 'GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']
const styleLabels = { exact: '精确匹配', wildcard: '通配符', regex: '正则表达式' }
const defaultMessage = 'HTTP/1.1 200 OK\nContent-Type: application/json; charset=utf-8\n\n{}'
const defaultMapping = {
  name: '', folder: '', method: '', matchStyle: 'wildcard', includeSubpaths: false,
  source: 'file', message: defaultMessage, fileHttp: false, directoryPrefix: '',
}

function seedRule(entry, folder = '') {
  const mapping = { ...defaultMapping, folder }
  const rule = { kind: 'local', enabled: true, pattern: '', target: '', contentType: '', localMapping: mapping }
  if (!entry) return rule
  const url = new URL(entry.url)
  const body = entry.responseRaw ?? entry.body ?? ''
  const json = parseInspectorJson(body)
  const excluded = [
    'content-encoding', 'content-length', 'connection', 'keep-alive', 'transfer-encoding',
    'trailer', 'te', 'upgrade', 'proxy-authenticate', 'proxy-authorization',
  ]
  const headers = (entry.responseHeaders ?? []).filter(([key]) => !key.startsWith(':') && !excluded.includes(key.toLowerCase()))
  const status = entry.status >= 200 ? entry.status : 200
  mapping.message = [
    'HTTP/1.1 ' + status + ' ' + (entry.statusReason || statusText[status] || ''),
    ...headers.map(([key, value]) => key + ': ' + value),
    '', json ? inspectorJsonText(json) : body,
  ].join('\n')
  mapping.name = url.pathname
  mapping.method = entry.method
  mapping.matchStyle = 'exact'
  mapping.source = 'response'
  return { ...rule, pattern: entry.url }
}

const ruleName = (rule) => rule.localMapping?.name || '未命名规则'

function mappingTarget(rule) {
  if (rule.localMapping?.source === 'response') return '内联 HTTP 响应'
  if (!rule.target) return '—'
  return (rule.localMapping?.source === 'directory' ? '目录 · ' : '文件 · ') + rule.target
}

function displayMessageLine(line, type) {
  if (type === 'status') {
    const split = line.indexOf(' ')
    return split < 0 ? line : <>{line.slice(0, split)} <span className="map-token-status">{line.slice(split + 1)}</span></>
  }
  if (type === 'header') {
    const split = line.indexOf(':')
    return split < 0 ? line : <><span className="map-token-key">{line.slice(0, split)}</span>{line.slice(split)}</>
  }
  const parts = []
  let offset = 0
  const tokens = /"(?:\\.|[^"\\])*"|\b(?:true|false|null)\b|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/g
  for (const match of line.matchAll(tokens)) {
    parts.push(line.slice(offset, match.index))
    const token = match[0]
    offset = match.index + token.length
    const type = token.startsWith('"')
      ? (line.slice(offset).trimStart().startsWith(':') ? 'key' : 'string')
      : /^-?\d/.test(token) ? 'number' : 'literal'
    parts.push(<span className={'map-token-' + type} key={match.index}>{token}</span>)
  }
  parts.push(line.slice(offset))
  return parts
}

function MessageEditor({ value, onChange }) {
  const [scroll, setScroll] = useState({ top: 0, left: 0 })
  const lines = useMemo(() => value.split(/\r?\n/), [value])
  const split = lines.findIndex((line) => !line.trim())
  const first = Math.min(Math.max(0, Math.floor(scroll.top / 17) - 2), lines.length - 1)
  const visible = lines.slice(first, first + 70)
  const top = first * 17 - scroll.top
  return <div className="map-message-editor mono">
    <div className="map-message-gutter" aria-hidden="true">
      <div style={{ transform: `translateY(${top}px)` }}>{visible.map((_, index) => <div key={index} data-line-number={first + index + 1} />)}</div>
    </div>
    <div className="map-message-contents">
      <pre aria-hidden="true" style={{ transform: `translate(${-scroll.left}px, ${top}px)` }}>
        {visible.map((line, index) => {
          const number = first + index
          return <span className="map-message-line" key={number}>{displayMessageLine(line, number === 0 ? 'status' : split < 0 || number < split ? 'header' : 'body') || ' '}</span>
        })}
      </pre>
      <textarea aria-label="HTTP 响应消息" spellCheck={false} wrap="off" value={value} onChange={(event) => onChange(event.target.value)}
        onScroll={(event) => setScroll({ top: event.currentTarget.scrollTop, left: event.currentTarget.scrollLeft })} />
    </div>
  </div>
}

function editableRule(rule) {
  if (rule.localMapping) return { ...rule, localMapping: { ...defaultMapping, ...rule.localMapping } }
  const hostOnly = !rule.pattern.includes('/')
  const pattern = hostOnly ? rule.pattern.toLowerCase() : rule.pattern
  const hasWildcard = pattern.includes('*')
  return {
    ...rule,
    pattern: hasWildcard ? pattern.replaceAll('?', '\\?') : pattern,
    localMapping: { ...defaultMapping, matchStyle: hasWildcard ? 'wildcard' : 'exact', includeSubpaths: hostOnly },
  }
}

function MappingEditor({ rule, folders, capturedNote, onSave, onClose }) {
  const [draft, setDraft] = useState(() => editableRule(rule))
  const mapping = draft.localMapping
  const [targets, setTargets] = useState(() => ({ [mapping.source]: draft.target }))
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [showTest, setShowTest] = useState(false)
  const [testUrl, setTestUrl] = useState(() => /^https?:\/\/[^*\\(]+$/i.test(rule.pattern) ? rule.pattern : '')
  const [testMethod, setTestMethod] = useState(mapping.method || 'GET')
  const [testResult, setTestResult] = useState(null)
  const update = (field, value) => { setTestResult(null); setDraft((current) => ({ ...current, [field]: value })) }
  const edit = (field, value) => {
    setTestResult(null)
    setDraft((current) => ({ ...current, localMapping: { ...current.localMapping, [field]: value } }))
  }
  const target = targets[mapping.source] || ''
  const getRule = () => ({ ...draft, pattern: draft.pattern.trim(), target, contentType: draft.contentType.trim(),
    localMapping: { ...mapping, name: mapping.name.trim(), directoryPrefix: mapping.directoryPrefix.trim() } })
  const close = () => { if (!busy) onClose() }

  async function save(event) {
    event?.preventDefault()
    if (busy) return
    setError('')
    setBusy(true)
    try {
      if (!draft.pattern.trim()) throw new Error('请输入匹配网址。')
      if (mapping.source !== 'response' && !target.trim()) throw new Error('请选择映射文件或目录。')
      await onSave(getRule())
    } catch (problem) { setError(errorMessage(problem)) }
    finally { setBusy(false) }
  }

  async function pick() {
    setError('')
    try {
      const selected = await desktop.pickToolFile(mapping.source === 'directory' ? 'local-directory' : 'local')
      if (selected) setTargets((current) => ({ ...current, [mapping.source]: selected }))
    } catch (problem) { setError(errorMessage(problem)) }
  }

  async function test() {
    setTestResult(null)
    try {
      const matching = await desktop.testLocalMapping(getRule(), testUrl, testMethod)
      setTestResult({ matching, text: matching ? '匹配此请求' : '不匹配此请求' })
    } catch (problem) { setTestResult({ matching: false, text: errorMessage(problem) }) }
  }

  return <ToolDialog title="本地映射编辑器" icon={FileCode2} className="map-local-dialog map-editor" error={error}
    onClose={close} actions={<>
      <button type="button" className="outline-button" onClick={close} disabled={busy}>取消</button>
      <button type="submit" className="primary-button" form="local-map-form" disabled={busy}>保存规则</button>
    </>}>
    <form id="local-map-form" className="map-editor-form" noValidate onSubmit={save} onKeyDown={(event) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 's') save(event)
    }}>
      <fieldset className="map-rule-fields" disabled={busy}>
        <legend>匹配规则</legend>
        <div className="map-editor-name-row">
          <label className="form-label">名称<input value={mapping.name} maxLength={80} placeholder="未命名规则" onChange={(event) => edit('name', event.target.value)} /></label>
          <label className="form-label">文件夹<select value={mapping.folder} onChange={(event) => edit('folder', event.target.value)}>
            <option value="">未分组</option>{folders.map((folder) => <option key={folder}>{folder}</option>)}
          </select></label>
        </div>
        <label className="form-label">网址<input className="mono" value={draft.pattern} placeholder="https://api.example.test/v1/*"
          spellCheck={false} autoCapitalize="none" onChange={(event) => update('pattern', event.target.value)} /></label>
        <div className="map-match-controls">
          <label className="form-label">方法<select value={mapping.method} onChange={(event) => edit('method', event.target.value)}>
            {[...new Set([...methodChoices, mapping.method])].map((value) => <option key={value} value={value}>{value || '全部方法'}</option>)}
          </select></label>
          <label className="form-label">匹配方式<select value={mapping.matchStyle} onChange={(event) => edit('matchStyle', event.target.value)}>
            {Object.entries(styleLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
          </select></label>
          <label className="map-check"><input type="checkbox" checked={mapping.includeSubpaths}
            onChange={(event) => edit('includeSubpaths', event.target.checked)} />包括所有子路径</label>
          <button type="button" className="outline-button" aria-expanded={showTest} onClick={() => setShowTest(!showTest)}>测试规则</button>
        </div>
        {mapping.matchStyle === 'wildcard' && <p className="map-note"><code>*</code> 匹配任意字符，<code>?</code> 匹配单个字符。用 <code>\?</code> 匹配网址里的问号。</p>}
        {showTest && <div className="map-test-row">
          <label className="form-label">测试网址<input className="mono" type="url" value={testUrl} placeholder="https://api.example.test/v1/item"
            onChange={(event) => { setTestUrl(event.target.value); setTestResult(null) }} /></label>
          <label className="form-label">测试方法<select value={testMethod} onChange={(event) => { setTestMethod(event.target.value); setTestResult(null) }}>
            {[...new Set([...methodChoices.slice(1), testMethod])].map((value) => <option key={value}>{value}</option>)}
          </select></label>
          <button type="button" className="outline-button" disabled={!testUrl.trim()} onClick={test}>检查匹配</button>
          {testResult && <span role="status" className={testResult.matching ? 'map-success' : 'map-no-match'}>{testResult.text}</span>}
        </div>}
      </fieldset>
      <fieldset className="map-rule-fields map-source-fields" disabled={busy}>
        <legend>映射到</legend>
        <div className="map-source-heading">
          <div className="map-source-tabs" role="group" aria-label="映射目标">
            <button type="button" aria-pressed={mapping.source !== 'directory'}
              onClick={() => { if (mapping.source === 'directory') edit('source', 'file') }}>本地文件</button>
            <button type="button" aria-pressed={mapping.source === 'directory'} onClick={() => edit('source', 'directory')}>本地目录</button>
          </div>
          <div className="map-enabled"><span>启用规则</span><Switch label="启用规则" value={draft.enabled} onChange={(value) => update('enabled', value)} /></div>
        </div>
        {mapping.source !== 'directory' && <label className="form-label map-source-select">文件来源
          <select value={mapping.source} onChange={(event) => edit('source', event.target.value)}>
            <option value="file">读取本地文件</option><option value="response">编辑 HTTP 响应</option>
          </select>
        </label>}
        {mapping.source === 'response' ? <>
          {capturedNote && <p className="map-note">抓包正文提示 · {capturedNote}。保存前请确认编辑器里的响应完整。</p>}
          <MessageEditor value={mapping.message} onChange={(value) => edit('message', value)} />
          <p className="map-note">可修改状态码、标头和正文。标头与正文之间留一行空白。</p>
        </> : <>
          <div className="map-path-row">
            <label className="form-label">{mapping.source === 'directory' ? '目录路径' : '文件路径'}
              <input className="mono" spellCheck={false} value={target}
                onChange={(event) => setTargets((current) => ({ ...current, [mapping.source]: event.target.value }))} />
            </label>
            <button type="button" className="outline-button" onClick={pick}>{mapping.source === 'directory' ? '选择目录…' : '选择文件…'}</button>
          </div>
          {mapping.source === 'directory'
            ? <><label className="form-label">URL 路径前缀（可选）
                <input className="mono" value={mapping.directoryPrefix} placeholder="/assets"
                  onChange={(event) => edit('directoryPrefix', event.target.value)} />
              </label><p className="map-note">目录中文件不存在时，请求会继续转发。留空时由匹配规则推导相对路径。</p></>
            : <label className="map-check"><input type="checkbox" checked={mapping.fileHttp}
              onChange={(event) => edit('fileHttp', event.target.checked)} />文件采用 HTTP 消息格式</label>}
          {(mapping.source === 'directory' || !mapping.fileHttp) && <label className="form-label">Content-Type（可选）
            <input className="mono" value={draft.contentType} placeholder="按扩展名识别"
              onChange={(event) => update('contentType', event.target.value)} />
          </label>}
        </>}
      </fieldset>
    </form>
  </ToolDialog>
}

export default function LocalMappingDialog({ config, capture, draftRule, onSave, onClose }) {
  const [editor, setEditor] = useState(() => draftRule ? { index: null, rule: draftRule }
    : capture ? { index: null, rule: seedRule(capture), fromCapture: true } : null)
  const [selected, setSelected] = useState(null)
  const [query, setQuery] = useState('')
  const [folderFilter, setFolderFilter] = useState('')
  const [creatingFolder, setCreatingFolder] = useState(false)
  const [folderName, setFolderName] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [menu, setMenu] = useState(null)
  const local = config.rules.flatMap((rule, index) => rule.kind === 'local' ? [{ rule, index }] : [])
  const folders = [...new Set([...(config.localFolders ?? []), ...local.map(({ rule }) => rule.localMapping?.folder).filter(Boolean)])]
  const active = local.find(({ index }) => selected === index)
  const enabled = !config.disabled.includes('local')
  const visible = local.filter(({ rule }) => (!folderFilter || rule.localMapping?.folder === folderFilter)
    && [ruleName(rule), rule.pattern, rule.localMapping?.method, mappingTarget(rule)].join(' ').toLowerCase().includes(query.trim().toLowerCase()))

  async function update(patch) {
    if (busy) return false
    setBusy(true)
    setError('')
    try {
      await onSave({ ...config, ...patch })
      return true
    } catch (problem) {
      setError(errorMessage(problem))
      return false
    } finally { setBusy(false) }
  }

  async function move(step) {
    const next = local[local.findIndex(({ index }) => index === selected) + step]
    if (!active || !next) return
    const rules = [...config.rules]
    rules[selected] = next.rule
    rules[next.index] = active.rule
    if (await update({ rules })) setSelected(next.index)
  }

  async function createFolder(event) {
    event.preventDefault()
    const name = folderName.trim()
    if (!name || folders.includes(name)) {
      setError(name ? '已存在同名文件夹。' : '请输入文件夹名称。')
      return
    }
    if (await update({ localFolders: [...folders, name] })) {
      setFolderFilter(name)
      setFolderName('')
      setCreatingFolder(false)
    }
  }

  if (editor) return <MappingEditor key={editor.index ?? 'new'} rule={editor.rule} folders={folders}
    capturedNote={editor.fromCapture ? capture?.bodyNote : ''}
    onClose={() => draftRule || editor.fromCapture ? onClose() : setEditor(null)}
    onSave={async (rule) => {
      const rules = [...config.rules]
      const index = editor.index ?? rules.length
      rules[index] = rule
      await onSave({ ...config, rules })
      if (draftRule) onClose()
      else {
        setSelected(index)
        setEditor(null)
      }
    }} />

  const newRule = () => setEditor({ index: null, rule: seedRule(null, folderFilter) })
  const editRule = () => { if (active) setEditor(active) }
  const choices = [
    { id: 'duplicate', label: '复制规则', disabled: !active },
    { id: 'up', label: '提高优先级', disabled: !active || local[0]?.index === selected },
    { id: 'down', label: '降低优先级', disabled: !active || local.at(-1)?.index === selected },
  ]
  return <ToolDialog title="本地映射" icon={FileText} className="map-local-dialog map-list" error={error}
    onClose={() => { if (!busy) onClose() }}>
    <div className="map-list-heading">
      <label className="map-check"><input type="checkbox" checked={enabled} disabled={busy} onChange={(event) => update({
        disabled: event.target.checked ? config.disabled.filter((item) => item !== 'local') : [...config.disabled, 'local'],
      })} />启用本地映射</label>
      <span>规则从上到下匹配</span>
    </div>
    <div className="map-rule-table-scroll">
      <table className="map-rule-table">
        <thead><tr><th>名称</th><th>方法</th><th>匹配规则</th><th>映射来源</th></tr></thead>
        <tbody>{visible.map(({ rule, index }) => <tr key={index} className={selected === index ? 'map-selected' : ''}
          onClick={() => setSelected(index)} onDoubleClick={() => { if (!busy) setEditor({ rule, index }) }}>
          <td><div className="map-rule-name">
            <input type="checkbox" aria-label={`启用规则 ${ruleName(rule)}`} checked={rule.enabled} disabled={busy}
              onChange={(event) => update({ rules: config.rules.map((item, position) => position === index ? { ...item, enabled: event.target.checked } : item) })} />
            <button type="button" title={ruleName(rule)} aria-pressed={selected === index}
              onKeyDown={(event) => { if (event.key === 'Enter' && !busy) { event.preventDefault(); setEditor({ rule, index }) } }}>
              {ruleName(rule)}
              {rule.localMapping?.folder && <small>{rule.localMapping.folder}</small>}
            </button>
          </div></td>
          <td className="mono">{rule.localMapping?.method || '全部'}</td>
          <td className="mono" title={rule.pattern}>{styleLabels[rule.localMapping?.matchStyle ?? 'wildcard']} · {rule.pattern}</td>
          <td className="mono" title={mappingTarget(rule)}>{mappingTarget(rule)}</td>
        </tr>)}</tbody>
      </table>
      {!visible.length && <div className="map-table-empty">{local.length ? '没有符合筛选的规则' : '暂无本地映射规则'}</div>}
    </div>
    {creatingFolder && <form className="map-new-folder" onSubmit={createFolder}>
      <label className="form-label">文件夹名称<input autoFocus value={folderName} maxLength={80} onChange={(event) => setFolderName(event.target.value)} /></label>
      <button className="outline-button" type="button" disabled={busy} onClick={() => { setCreatingFolder(false); setError('') }}>取消</button>
      <button className="primary-button" type="submit" disabled={busy}>创建</button>
    </form>}
    <div className="map-list-toolbar">
      <IconButton icon={Plus} label="新建映射规则" disabled={busy} onClick={newRule} />
      <IconButton icon={Pencil} label="编辑所选规则" disabled={busy || !active} onClick={editRule} />
      <IconButton icon={Trash2} label="删除所选规则" disabled={busy || !active}
        onClick={async () => { if (await update({ rules: config.rules.filter((_, index) => index !== selected) })) setSelected(null) }} />
      <button type="button" className="outline-button" disabled={busy || creatingFolder} onClick={() => setCreatingFolder(true)}><FolderPlus size={13} />新建文件夹</button>
      <div className="map-list-filters">
        {folders.length > 0 && <select aria-label="按文件夹筛选" value={folderFilter} onChange={(event) => { setFolderFilter(event.target.value); setSelected(null) }}>
          <option value="">所有文件夹</option>{folders.map((folder) => <option key={folder}>{folder}</option>)}
        </select>}
        <label className="map-search"><Search size={13} /><input aria-label="筛选映射规则" placeholder="筛选" value={query}
          onChange={(event) => { setQuery(event.target.value); setSelected(null) }} /></label>
        <button type="button" className="outline-button" aria-haspopup="menu" disabled={busy || !active} onClick={(event) => {
          const anchor = event.currentTarget
          const bounds = anchor.getBoundingClientRect()
          setMenu({ x: bounds.right - 190, y: bounds.top - 90, anchor, portal: anchor.closest('dialog') })
        }}>更多<ChevronDown size={12} /></button>
      </div>
    </div>
    {menu && <ContextMenu target={menu} label="本地映射规则操作" groups={[choices]} onDismiss={(focus) => {
      if (focus) menu.anchor.focus()
      setMenu(null)
    }} onAction={(action) => {
      if (action === 'up') move(-1)
      else if (action === 'down') move(1)
      else if (active) {
        const rule = editableRule(active.rule)
        setEditor({ index: null, rule: { ...rule, localMapping: { ...rule.localMapping, name: ruleName(rule) + ' 副本' } } })
      }
    }} />}
  </ToolDialog>
}
