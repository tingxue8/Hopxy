import React, { useMemo, useRef, useState } from 'react'
import {
  ArrowRight, Braces, CircleAlert, Code2, FolderOpen, Globe2, Import, Layers3, Plus, Radio, Save, Send, X,
} from 'lucide-react'
import { CodeView, CopyButton, Empty, HeaderTable, IconButton, KeyValueEditor, Method, Status, Tabs, Timing } from './shared.jsx'
import { InspectorHex, previewBytes } from './InspectorBody.jsx'
import { InspectorJson, parseInspectorJson, useStoredInspectorJson } from './InspectorJson.jsx'
import { CapturedMedia, PreviewMediaButton, responseMedia } from './CapturedMedia.jsx'
import { BodyPageBar, storedCaptureText, useStoredCaptureBody } from './StoredCaptureBody.jsx'
import { environmentLabel, methods, newId } from './mock.js'
import { formatDuration } from './format.js'
import MenuSelect from './MenuSelect.jsx'
import { isCurl } from './requestImport.js'

const editorTabs = ['Params', 'Headers', 'Body', 'Auth', 'Pre-script']
const jsonBodyViews = [{ id: 'json', label: 'JSON' }, { id: 'tree', label: 'Tree' }]
const requestBodyViews = [{ id: 'json', label: 'JSON Edit' }, jsonBodyViews[1]]
const responseBodyViews = [...jsonBodyViews, { id: 'text', label: 'Text' }]
const jsonMime = /^[\w.-]+\/(?:json|[\w.-]+\+json)(?:\s*;|$)/i

export function makeTab(from = {}) {
  return {
    id: newId(),
    name: '新建请求',
    method: 'GET',
    url: '',
    params: [],
    headers: [],
    body: '',
    bodyType: from.body ? 'JSON' : 'None',
    authType: 'None',
    token: '',
    script: '',
    editorTab: 'Params',
    responseTab: 'Body',
    response: null,
    error: '',
    sending: false,
    pending: null,
    ...from,
  }
}

function VariableUrl({ value, onChange, onQuickImport, variables }) {
  const display = useRef(null)
  const syncScroll = (event) => { if (display.current) display.current.scrollLeft = event.currentTarget.scrollLeft }
  return <div className="variable-url">
    <div className="url-overlay mono" aria-hidden="true" ref={display}>
      {value.split(/(\{\{\s*[\w.-]+\s*\}\})/g).map((part, index) => index % 2
        ? <mark className={Object.hasOwn(variables, part.slice(2, -2).trim()) ? '' : 'missing-variable'} key={index}>{part}</mark>
        : <React.Fragment key={index}>{part}</React.Fragment>)}
    </div>
    <input type="text" className="mono" aria-label="请求地址" spellCheck="false" autoComplete="off"
      value={value} placeholder="https://api.example.test/resource" onChange={(event) => { onChange(event.target.value); syncScroll(event) }}
      onPaste={(event) => {
        const text = event.clipboardData.getData('text/plain')
        if (!isCurl(text)) return
        event.preventDefault()
        onQuickImport(text)
      }}
      onScroll={syncScroll} onSelect={syncScroll} />
  </div>
}

function ComposerResponseJson({ capture, data, format, paged }) {
  const [loadFull, setLoadFull] = useState(false)
  useEffect(() => setLoadFull(false), [capture?.id])
  const loaded = useStoredInspectorJson(capture, 'response', Boolean(loadFull && paged))
  if (paged && !data && !loadFull) return <div className="body-note">
    <button type="button" className="plain-button json-more" onClick={() => setLoadFull(true)}>解析完整 JSON 结构</button>
  </div>
  if (!data && !loaded) return <p className="body-note" role="status">正在读取完整 JSON…</p>
  const json = data ?? loaded?.data
  if (!json) return <p className="body-note" role="alert">{loaded?.error || '响应正文无法解析为 JSON。'}</p>
  return <InspectorJson key={format} data={json} tree={format === 'tree'} />
}

export default function Composer({
  tabs, current, selectTab, newTab, closeTab, updateTab, send, continueRequest, cancelRequest,
  environment, environments, setEnvironment, variables, collections, openSaved, saveRequest, onQuickImport, onEnv, collectionName, live,
}) {
  const [collectionOpen, setCollectionOpen] = useState(true)
  const [previewedResponse, setPreviewedResponse] = useState(null)
  const tab = tabs.find(({ id }) => id === current) ?? tabs[0]
  const edit = (patch) => updateTab(tab.id, patch)
  const bodyView = useStoredCaptureBody(tab.response, 'response', tab.responseTab === 'Body')
  const responsePage = bodyView.page
  const responseText = tab.response?.responseRaw ?? tab.response?.body ?? ''
  const paged = Boolean(bodyView.previous || bodyView.next)
  const source = bodyView.stored ? (responsePage && !responsePage.binary && !responsePage.note && !paged ? responsePage.data : '') : responseText
  const declaredJson = tab.response?.responseHeaders?.some(([name, value]) => name.toLowerCase() === 'content-type' && jsonMime.test(value))
  const responseJson = useMemo(() => tab.responseTab === 'Body' && (declaredJson || /^\s*[\[{]/.test(source))
    ? parseInspectorJson(source) : null, [declaredJson, source, tab.responseTab])
  const canViewJson = Boolean(responseJson || (declaredJson && paged && responsePage && !responsePage.binary && !responsePage.note))
  const responseFormat = canViewJson ? tab.responseBodyView ?? (responseJson ? 'json' : 'text') : 'text'
  const requestTree = tab.bodyType === 'JSON' && tab.requestBodyView === 'tree'
  const requestJson = useMemo(() => requestTree && tab.editorTab === 'Body' ? parseInspectorJson(tab.body) : null,
    [requestTree, tab.body, tab.editorTab])
  const media = responseMedia(tab.response)
  const mediaPreview = media && previewedResponse === tab.response?.id
  const methodChoices = (methods.includes(tab.method) ? methods : [tab.method, ...methods]).map((id) => ({ id, label: id }))
  const environmentChoices = [{ id: '', label: '无环境' }, ...environments.map((item) => ({ id: item.id, label: environmentLabel(item) || '未命名环境' }))]
  const activeEnvironment = environmentChoices.some(({ id }) => id === environment) ? environment : ''

  function openImport(text = '') {
    setCollectionOpen(true)
    onQuickImport(text)
  }

  return <div className="workspace-with-sidebar api-view">
    <aside className="simple-sidebar" aria-label="接口集合">
      <div className="side-heading"><span>集合</span><IconButton icon={Import} size={15} label="导入请求" onClick={() => openImport()} /></div>
      <div className="sidebar-inner">
        <button type="button" className="collection-folder" aria-expanded={collectionOpen} onClick={() => setCollectionOpen(!collectionOpen)}>
          <FolderOpen size={15} /><span>{collectionName}</span><span className="host-count mono">{collections.length}</span>
        </button>
        {collectionOpen && collections.map((entry, index) => <button type="button" key={index} title={entry.name}
          className="collection-entry" onClick={() => openSaved(entry)}>
          <Method value={entry.method} /><span>{entry.name}</span>
        </button>)}
      </div>
      <div className="host-footer"><Layers3 size={14} /><span>本地集合</span></div>
    </aside>
    <main className="api-main">
      <div className="workspace-heading">
        <div className="heading-icon"><Layers3 size={20} /></div>
        <div className="min-w-0"><h1>接口集合</h1><div className="heading-subtitle">请求编辑器</div></div>
        <div className="environment-picker">
          <MenuSelect label="当前环境" value={activeEnvironment} choices={environmentChoices} onChange={setEnvironment}
            icon={Globe2} align="end" className="composer-select environment-select" />
          <IconButton icon={ArrowRight} label="管理环境变量" size={14} onClick={onEnv} />
        </div>
      </div>
      <div className="document-bar" aria-label="打开的请求">
        <div className="document-tabs" role="group" aria-label="打开的请求标签">
          {tabs.map((item) => <div key={item.id} className={`document-tab ${item.id === tab.id ? 'active' : ''}`}>
            <button type="button" aria-pressed={item.id === tab.id} title={item.name} onClick={() => selectTab(item.id)}>
              <Method value={item.method} /><span>{item.name}</span>
            </button>
            <IconButton icon={X} size={13} label={`关闭 ${item.name}`} onClick={() => closeTab(item.id)} />
          </div>)}
        </div>
        <IconButton icon={Plus} label="新建请求标签" onClick={() => newTab()} />
      </div>
      <form className="request-composer" onSubmit={(event) => { event.preventDefault(); send(tab) }}>
        <div className="request-line">
          <MenuSelect label="HTTP 方法" value={tab.method} choices={methodChoices} onChange={(method) => edit({ method })}
            className={`composer-select composer-method mono method-${tab.method.toLowerCase()}`} />
          <div className="request-address">
            <VariableUrl value={tab.url} onChange={(url) => edit({ url, error: '' })} onQuickImport={openImport} variables={variables} />
          </div>
          <button type="submit" className="primary-button" disabled={tab.sending || Boolean(tab.pending)}><Send size={15} />{tab.sending ? '发送中…' : '发送'}</button>
          <IconButton icon={Save} label="保存到集合" className="save-button" disabled={!tab.url.trim()} onClick={() => saveRequest(tab)} />
        </div>
        {tab.error && <div role="alert" className="request-alert error-alert"><CircleAlert size={15} /><span>{tab.error}</span></div>}
        {tab.pending && <div role="status" className="request-alert pending-alert">
          <CircleAlert size={15} /><span>命中断点「<strong>{tab.pending.breakpoint}</strong>」</span>
          <button type="button" className="outline-button" onClick={() => continueRequest(tab)}>继续</button>
          <button type="button" className="plain-button" onClick={() => cancelRequest(tab)}>取消</button>
        </div>}
      </form>
      <div className="api-panels">
        <section className="api-panel" aria-label="请求编辑器" data-pane-select-all={tab.editorTab === 'Body' && requestTree ? '' : undefined}>
          <div className="inspector-pane-title"><Code2 size={15} /><strong>Request</strong></div>
          <div className="inspector-pane-tabs"><Tabs items={editorTabs} value={tab.editorTab} label="请求配置" onChange={(editorTab) => edit({ editorTab })} /></div>
          <div className="api-panel-scroll">
            {tab.editorTab === 'Params' && <KeyValueEditor rows={tab.params} label="查询参数" onChange={(params) => edit({ params })} />}
            {tab.editorTab === 'Headers' && <KeyValueEditor rows={tab.headers} label="请求头" onChange={(headers) => edit({ headers })} />}
            {tab.editorTab === 'Body' && <div className="form-stack">
              <div className="composer-body-options">
                <label className="form-label">正文格式
                  <select value={tab.bodyType} onChange={(event) => edit({ bodyType: event.target.value, requestBodyView: 'json' })}><option value="None">无</option><option>JSON</option><option value="Text">文本</option></select>
                </label>
                {tab.bodyType === 'JSON' && <MenuSelect label="请求正文视图" value={requestTree ? 'tree' : 'json'} choices={requestBodyViews}
                  className="composer-body-select" align="end" onChange={(requestBodyView) => edit({ requestBodyView })} />}
              </div>
              {tab.bodyType !== 'None' && !requestTree && <textarea className="text-editor mono" aria-label="请求正文" value={tab.body} data-timestamp-text
                spellCheck="false" placeholder={tab.bodyType === 'JSON' ? '{ }' : '请求正文'} onChange={(event) => edit({ body: event.target.value })} />}
              {requestTree && (requestJson ? <InspectorJson key={tab.id} data={requestJson} tree />
                : <p className="body-note" role="status">{tab.body?.trim() ? '请求正文无法解析为 JSON。' : '没有请求正文。'}</p>)}
              {tab.bodyType === 'None' && <Empty icon={Braces} title="没有请求正文" />}
            </div>}
            {tab.editorTab === 'Auth' && <div className="form-stack">
              <label className="form-label">认证方式
                <select value={tab.authType} onChange={(event) => edit({ authType: event.target.value })}><option value="None">无</option><option>Bearer</option><option value="API Key">API 密钥</option></select>
              </label>
              {tab.authType !== 'None' && <label className="form-label">{tab.authType === 'Bearer' ? '令牌' : 'API 密钥'}
                <input className="mono" spellCheck="false" value={tab.token} placeholder="{{access_token}}" onChange={(event) => edit({ token: event.target.value })} />
              </label>}
              {tab.authType === 'API Key' && <p className="form-note">密钥将随 <code>x-api-key</code> 请求头发送。</p>}
            </div>}
            {tab.editorTab === 'Pre-script' && <div className="form-stack">
              <label className="form-label">请求前执行的命令
                <textarea className="text-editor mono" spellCheck="false" value={tab.script}
                  placeholder={'setHeader("x-workspace-id", "{{workspace_id}}")\nsetParam("locale", "en-US")'}
                  onChange={(event) => edit({ script: event.target.value })} />
              </label>
              <p className="form-note">每行输入一条 <code>setHeader("key", "value")</code> 或 <code>setParam("key", "value")</code> 命令。</p>
            </div>}
          </div>
        </section>
        <section className="api-panel response-panel" aria-label={live ? '响应' : '模拟响应'} aria-busy={tab.sending} data-pane-select-all>
          <div className="inspector-pane-title">
            <Radio size={15} /><strong>Response</strong>
            {tab.response && <div className="response-summary">
              <Status code={tab.response.status} reason={tab.response.statusReason} label /><span className="mono">{formatDuration(tab.response.total)}</span><span className="mono">{tab.response.size}</span>
            </div>}
          </div>
          <div className="inspector-pane-tabs">
            <Tabs items={['Body', 'Headers', 'Timing']} value={tab.responseTab} label="接口响应详情" onChange={(responseTab) => edit({ responseTab })} />
            {tab.response && tab.responseTab !== 'Timing' && <div className="pane-actions">
              {tab.responseTab === 'Body' && canViewJson && <MenuSelect label="响应正文显示格式" value={responseFormat} choices={responseBodyViews}
                className="composer-body-select" align="end" onChange={(responseBodyView) => edit({ responseBodyView })} />}
              <CopyButton value={tab.responseTab === 'Body'
                ? (bodyView.stored ? (responsePage && !responsePage.binary ? () => storedCaptureText(tab.response, 'response') : undefined) : responseText)
                : tab.response.responseHeaders.map((row) => row.join(': ')).join('\n')} />
            </div>}
          </div>
          {tab.response && !tab.sending && <div className="response-metrics mono">
            {tab.response.timing.slice(0, 4).map((phase) => <span key={phase.short}><i style={{ background: phase.color }} />{phase.short} <strong>{formatDuration(phase.ms)}</strong></span>)}
            {tab.response.rewritten && <span className="rewritten-label">已重写</span>}
          </div>}
          <div className="api-panel-scroll" tabIndex={0}>
            {!tab.sending && tab.responseTab === 'Body' && media && !mediaPreview
              && <PreviewMediaButton media={media} onClick={() => setPreviewedResponse(tab.response.id)} />}
            {tab.sending ? <Empty icon={Radio} title={live ? '等待响应…' : '等待模拟响应…'} />
              : !tab.response ? <Empty icon={Send} title="发送请求后即可查看响应">{!live && <p>演示环境会返回模拟响应。</p>}</Empty>
                : tab.responseTab === 'Headers' ? <HeaderTable rows={tab.response.responseHeaders} />
                  : tab.responseTab === 'Timing' ? <Timing timing={tab.response.timing} total={tab.response.total} />
                    : mediaPreview ? <CapturedMedia key={tab.response.id} capture={tab.response} media={media}
                      onClose={() => setPreviewedResponse(null)} />
                    : responseFormat !== 'text' ? <ComposerResponseJson key={tab.response.id} capture={tab.response} data={responseJson} format={responseFormat} paged={paged} />
                    : bodyView.stored ? <>
                      <BodyPageBar view={bodyView} />
                      {responsePage?.note && <p className="body-note">{responsePage.note}</p>}
                      {responsePage && (responsePage.binary
                        ? <InspectorHex key={responsePage.offset} bytes={previewBytes('', responsePage.data)} offset={responsePage.offset} />
                        : <pre className="body-page-text mono" data-selection-scope data-timestamp-text>{responsePage.data}</pre>)}
                    </> : <>{tab.response.bodyNote && <p className="body-note">{tab.response.bodyNote}</p>}
                      {(responseText || !tab.response.bodyNote) && <CodeView value={responseText} raw />}</>}
          </div>
        </section>
      </div>
    </main>
  </div>
}
