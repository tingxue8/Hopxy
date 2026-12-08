import React, { useEffect, useRef, useState } from 'react'
import { CircleAlert, Plus, Settings2, Trash2, X } from 'lucide-react'
import { desktop, errorMessage } from './desktop.js'
import { IconButton, Switch } from './shared.jsx'

export const toolNames = {
  breakpoint: '断点', local: '本地映射', remote: '远程映射', block: '阻止列表', allow: '允许列表',
  protobuf: 'Protobuf', network: '网络状况', reverse: '反向代理', dns: 'DNS 映射',
}
const descriptions = {
  breakpoint: '暂停命中的代理请求或响应。打开窗口后可编辑、继续或取消，超过 60 秒自动继续。',
  remote: '将命中的请求转发到指定的 HTTP 或 HTTPS 地址。',
  block: '拒绝匹配的请求。域名规则也适用于 HTTPS 隧道。',
  allow: '开启任意允许规则后，只转发匹配的请求。未解密的 HTTPS 需有域名匹配；阻止规则优先。',
  protobuf: '为请求或响应指定 .desc 描述文件和消息类型，在详情中查看解码结果。',
  network: '用延迟、限速和请求失败率模拟弱网。速率为每条请求的传输上限。',
  reverse: '从所选本机端口接收 HTTP 请求，并转发到指定服务。',
  dns: '为经过 Hopxy 的请求指定主机的回环或私有 IP 地址。',
}
const previewOptions = [['Json', '格式化 JSON'], ['Raw', '原始正文'], ['Form', 'Form'], ['Connection', '连接信息']]
const toolbarOptions = [...Object.entries(toolNames), ['cache', '停用缓存'], ['ssl', 'SSL 代理列表']]
const settingsNames = {
  enabled: '启用／禁用工具', previewers: '自定义预览标签',
  toolbar: '自定义工具栏', import: '导入／导出设置', proxy: '代理设置',
}
const initialRule = (kind) => ({ kind, enabled: false, pattern: '', target: '',
  contentType: 'application/json', stage: kind === 'protobuf' ? 'response' : 'request',
  latency: 0, upload: 0, download: 0, failure: 0, port: 0, schema: '' })

export function ToolDialog({ title, error, children, actions, onClose, className = '', icon: Icon = Settings2 }) {
  const dialog = useRef(null)
  useEffect(() => {
    const element = dialog.current
    element.showModal()
    return () => element.close()
  }, [])
  return <dialog ref={dialog} className={`modal tool-dialog ${className}`} aria-label={title}
    onCancel={(event) => { event.preventDefault(); onClose?.() }}>
    <div className="modal-inner">
      <div className="modal-title">
        <div className="heading-icon"><Icon size={17} aria-hidden="true" /></div>
        <h2>{title}</h2>
        {onClose && <IconButton icon={X} label="关闭设置" onClick={onClose} />}
      </div>
      {children}
      {error && <div role="alert" className="request-alert error-alert"><CircleAlert size={15} />{error}</div>}
      {actions && <div className="modal-actions">{actions}</div>}
    </div>
  </dialog>
}

function Field({ label, ...props }) {
  return <label className="form-label">{label}<input className="mono" {...props} /></label>
}

function NumberField({ label, value, onChange, min = 0, max, placeholder }) {
  return <Field label={label} type="number" min={min} max={max} placeholder={placeholder}
    value={value || ''} onChange={(event) => onChange(Number(event.target.value))} />
}

function Options({ items, value, onChange, fixed = [], invert = false }) {
  return <div className="tool-option-list">{items.map(([id, label]) => {
    const enabled = invert ? !value.includes(id) : value.includes(id)
    return <label key={id} className="tool-option">
      <input type="checkbox" checked={enabled} disabled={fixed.includes(id)} onChange={() => {
        onChange(value.includes(id) ? value.filter((item) => item !== id) : [...value, id])
      }} />
      {label}
    </label>
  })}</div>
}

function encodeFile(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onerror = () => reject(new Error('无法读取文件。'))
    reader.onload = () => resolve(String(reader.result).split(',')[1])
    reader.readAsDataURL(file)
  })
}

function RuleEditor({ item, number, change, remove, report }) {
  const [messages, setMessages] = useState([])
  const [loading, setLoading] = useState(false)
  const file = useRef(null)
  const kind = item.kind
  const edit = (name, value) => change({ [name]: value })
  const text = (label, name, placeholder) => <Field label={label} value={item[name]}
    placeholder={placeholder} onChange={(event) => edit(name, event.target.value)} />
  const numberField = (label, name, max, placeholder, min) => <NumberField label={label}
    value={item[name]} onChange={(value) => edit(name, value)} max={max} min={min} placeholder={placeholder} />

  useEffect(() => {
    if (kind !== 'protobuf' || !item.schema) return undefined
    let active = true
    setLoading(true)
    desktop.protobufTypes(item.schema).then((names) => { if (active) setMessages(names) })
      .catch((error) => { if (active) report(errorMessage(error)) })
      .finally(() => { if (active) setLoading(false) })
    return () => { active = false }
  }, [item.schema, kind, report])

  return <section className="tool-rule" aria-label={`规则 ${number}`}>
    <div className="tool-rule-head">
      <Switch value={item.enabled} onChange={(value) => edit('enabled', value)} label={`启用规则 ${number}`} />
      <span>{item.enabled ? '已启用' : '已停用'}</span>
      <IconButton icon={Trash2} label={`删除规则 ${number}`} onClick={remove} />
    </div>
    <div className="tool-fields">
      {kind !== 'reverse' && text(kind === 'dns' ? '准确主机名' : '匹配域名、路径或 URL', 'pattern',
        kind === 'dns' ? 'api.example.test' : '/v1/*')}
      {(kind === 'remote' || kind === 'reverse') && text('目标 URL', 'target', 'https://api.example.test/')}
      {kind === 'reverse' && numberField('本机端口', 'port', 65535, '10000', 1)}
      {kind === 'dns' && text('目标 IP', 'target', '127.0.0.1')}
      {kind === 'network' && <div className="tool-number-grid">
        {numberField('延迟（ms）', 'latency', 10000, '0')}
        {numberField('上传（KiB/s）', 'upload', 1000000, '不限速')}
        {numberField('下载（KiB/s）', 'download', 1000000, '不限速')}
        {numberField('请求失败率（%）', 'failure', 100, '0')}
      </div>}
      {['breakpoint', 'protobuf'].includes(kind) && <label className="form-label">{kind === 'breakpoint' ? '暂停阶段' : '消息方向与编码'}
        <select value={item.stage} onChange={(event) => edit('stage', event.target.value)}>
          <option value="request">请求</option><option value="response">响应</option>
          {kind === 'breakpoint' ? <option value="both">请求和响应</option> : <>
            <option value="request-delimited">请求 · 长度前缀</option><option value="response-delimited">响应 · 长度前缀</option>
          </>}
        </select>
      </label>}
      {kind === 'protobuf' && <>
        <div className="tool-file-row">
          <input type="file" ref={file} accept=".desc,.protoset,.bin" hidden onChange={async (event) => {
            const selected = event.target.files?.[0]
            if (!selected) return
            try {
              if (selected.size > 3 * 1024 * 1024) throw new Error('描述文件超过 3 MB。')
              const schema = await encodeFile(selected)
              const names = await desktop.protobufTypes(schema)
              if (!names.length) throw new Error('描述文件中没有消息定义。')
              change({ schema, target: names[0] })
              report('')
            } catch (error) { report(errorMessage(error)) }
            finally { event.target.value = '' }
          }} />
          <button type="button" className="outline-button" onClick={() => file.current.click()}>选择描述文件…</button>
          {item.schema && <span>{loading ? '正在读取…' : '已加载描述文件'}</span>}
        </div>
        <label className="form-label">消息类型
          <select className="mono" value={item.target} disabled={!item.schema || loading}
            onChange={(event) => edit('target', event.target.value)}>
            {!messages.includes(item.target) && <option value={item.target}>{item.target || '先选择描述文件'}</option>}
            {messages.map((message) => <option key={message}>{message}</option>)}
          </select>
        </label>
      </>}
    </div>
  </section>
}

function exportConfig(config) {
  const blob = new Blob([JSON.stringify({ format: 'relay-tools', version: 1, config }, null, 2)], { type: 'application/json' })
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = 'Hopxy-Settings.json'
  link.click()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export default function ToolSettings({ mode, config, suggestedPattern, draftRule, onSave, onClose }) {
  const [draft, setDraft] = useState(() => {
    const rule = draftRule ?? (suggestedPattern && Object.hasOwn(toolNames, mode)
      ? { ...initialRule(mode), pattern: suggestedPattern } : null)
    return rule ? { ...config, rules: [...config.rules, rule] } : config
  })
  const [error, setError] = useState('')
  const [importName, setImportName] = useState('')
  const [busy, setBusy] = useState(false)
  const file = useRef(null)
  const ruleKeys = useRef(new WeakMap())
  const nextKey = useRef(1)
  const change = (field, value) => setDraft((current) => ({ ...current, [field]: value }))
  const ruleMode = Object.hasOwn(toolNames, mode)
  const title = draftRule?.kind === 'breakpoint' ? '响应断点' : toolNames[mode] ?? settingsNames[mode]
  const close = () => { if (!busy) onClose() }
  function alterRule(index, patch) {
    const next = { ...draft.rules[index], ...patch }
    ruleKeys.current.set(next, ruleKeys.current.get(draft.rules[index]))
    change('rules', draft.rules.map((row, position) => position === index ? next : row))
  }

  async function save() {
    setError('')
    setBusy(true)
    try { await onSave(draft, mode === 'import'); onClose() }
    catch (problem) { setError(errorMessage(problem)) }
    finally { setBusy(false) }
  }

  return <ToolDialog title={title} error={error} onClose={close} actions={<>
    <button type="button" className="outline-button" onClick={close} disabled={busy}>取消</button>
    <button type="button" className="primary-button" onClick={save} disabled={busy || (mode === 'import' && !importName)}>
      {mode === 'import' ? '应用导入设置' : '保存'}
    </button>
  </>}>
    {ruleMode && <>
      <p>{descriptions[mode]}</p>
      {mode !== 'dns' && mode !== 'reverse' && <p className="tool-pattern-note">使用 <code>*</code> 匹配任意字符，例如 <code>*.example.test</code> 或 <code>/v1/*</code>。</p>}
      <div className="tool-rule-list">{draft.rules.map((rule, index) => {
        if (rule.kind !== mode) return null
        if (!ruleKeys.current.has(rule)) ruleKeys.current.set(rule, nextKey.current++)
        return <RuleEditor key={ruleKeys.current.get(rule)} item={rule} number={index + 1}
          change={(patch) => alterRule(index, patch)} remove={() => change('rules', draft.rules.filter((_, i) => i !== index))}
          report={setError} />
      })}</div>
      <button type="button" className="plain-button tool-add" onClick={() => change('rules', [...draft.rules, initialRule(mode)])}>
        <Plus size={14} />添加规则
      </button>
    </>}
    {mode === 'enabled' && <>
      <Options items={Object.entries(toolNames)} value={draft.disabled} onChange={(items) => change('disabled', items)} invert />
      <Options items={[[true, '停用缓存']]} value={draft.cacheDisabled ? [true] : []} onChange={(items) => change('cacheDisabled', !!items.length)} />
    </>}
    {mode === 'previewers' && <Options items={previewOptions} value={draft.previewers} onChange={(items) => change('previewers', items)} />}
    {mode === 'toolbar' && <Options items={toolbarOptions} value={draft.toolbar} onChange={(items) => change('toolbar', items)} />}
    {mode === 'proxy' && <div className="tool-fields">
      <Field label="监听地址" value={draft.bindAddress ?? '0.0.0.0'} placeholder="0.0.0.0"
        onChange={(event) => change('bindAddress', event.target.value)} />
      <NumberField label="本机监听端口" value={draft.port} onChange={(value) => change('port', value)} min={1} max={65535} />
    </div>}
    {mode === 'import' && <>
      <p>导入 Hopxy 导出的 JSON 配置。应用后将替换当前的工具规则与显示偏好。</p>
      <div className="tool-file-row tool-import">
        <input type="file" ref={file} accept=".json,application/json" hidden onChange={async (event) => {
          const selected = event.target.files?.[0]
          if (!selected) return
          try {
            if (selected.size > 8 * 1024 * 1024) throw new Error('配置文件超过 8 MB。')
            const parsed = JSON.parse(await selected.text())
            if (parsed.format !== 'relay-tools' || parsed.version !== 1 || !Array.isArray(parsed.config?.rules)) {
              throw new Error('请选择 Hopxy 导出的设置文件。')
            }
            const { externalProxy, upstream, ...imported } = parsed.config
            setDraft({ ...config, ...imported, externalProxy: upstream && !externalProxy ? undefined : externalProxy ?? config.externalProxy, upstream })
            setImportName(selected.name)
            setError('')
          } catch (problem) { setImportName(''); setError(errorMessage(problem)) }
          finally { event.target.value = '' }
        }} />
        <button type="button" className="outline-button" onClick={() => file.current.click()}>选择设置文件…</button>
        <button type="button" className="outline-button" onClick={() => exportConfig(config)}>导出当前设置</button>
        {importName && <span>{importName}</span>}
      </div>
    </>}
  </ToolDialog>
}
