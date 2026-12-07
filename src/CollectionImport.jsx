import React, { useRef, useState } from 'react'
import { FileUp, Import } from 'lucide-react'
import { ToolDialog } from './ToolSettings.jsx'
import { Tabs } from './shared.jsx'
import { importSizeLimit, parseRequestImport } from './requestImport.js'

const sources = { paste: '粘贴内容', file: '导入文件' }

export default function CollectionImport({ initialText, onImport, onClose }) {
  const [mode, setMode] = useState('paste')
  const [text, setText] = useState(initialText)
  const [file, setFile] = useState(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const picker = useRef(null)

  async function submit(event) {
    event.preventDefault()
    if (busy) return
    setError('')
    setBusy(true)
    try {
      if (mode === 'file' && file.size > importSizeLimit) throw new Error('单次导入上限为 8 MiB。')
      onImport(parseRequestImport(mode === 'file' ? await file.text() : text))
      onClose()
    } catch (problem) {
      setError(problem.message)
    } finally {
      setBusy(false)
    }
  }

  return <ToolDialog title="导入请求" icon={Import} className="request-import-dialog" error={error}
    onClose={busy ? undefined : onClose} actions={<>
      <button type="button" className="plain-button" disabled={busy} onClick={onClose}>取消</button>
      <button type="submit" form="request-import-form" className="primary-button"
        disabled={busy || (mode === 'paste' ? !text.trim() : !file)}>{busy ? '正在导入…' : '导入'}</button>
    </>}>
    <Tabs items={Object.keys(sources)} value={mode} label="导入方式" panelId="request-import-source"
      labels={sources} onChange={(source) => { if (!busy) { setMode(source); setError('') } }} />
    <form id="request-import-form" className="request-import-form" onSubmit={submit}>
      <div id="request-import-source" role="tabpanel" aria-labelledby={'request-import-source-' + mode}>
        {mode === 'paste' ? <textarea className="text-editor mono request-import-text" aria-label="cURL、网址或请求 JSON"
          placeholder="cURL、网址或请求 JSON" value={text} disabled={busy} spellCheck={false} autoFocus
          onChange={(event) => { setText(event.target.value); setError('') }} />
          : <div className="request-import-file">
            <input ref={picker} type="file" hidden accept=".har,.json,.txt,.curl,application/json,text/plain"
              onChange={(event) => {
                if (event.target.files[0]) { setFile(event.target.files[0]); setError('') }
                event.target.value = ''
              }} />
            <button className="outline-button" type="button" onClick={() => picker.current?.click()} disabled={busy}>
              <FileUp size={14} aria-hidden="true" />选择文件
            </button>
            {file && <span className="mono" title={file.name}>{file.name}</span>}
            <p className="form-note">支持 HAR、Postman Collection JSON、Hopxy 请求 JSON 和 cURL 文本文件。</p>
          </div>}
      </div>
    </form>
  </ToolDialog>
}
