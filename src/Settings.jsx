import React from 'react'
import { Braces, Globe2, Plus, SlidersHorizontal, Trash2 } from 'lucide-react'
import { environmentLabel } from './mock.js'
import { Empty, IconButton, KeyValueEditor, Switch } from './shared.jsx'

export function Environments({ entries, active, select, add, change, remove }) {
  const environment = entries.find(({ id }) => id === active)
  return <div className="workspace-with-sidebar">
    <aside className="simple-sidebar" aria-label="环境变量">
      <div className="side-heading"><span>环境变量</span><IconButton icon={Plus} label="添加环境" size={14} onClick={add} /></div>
      <div className="sidebar-inner">
        <button type="button" className="collection-folder" aria-pressed={active === ''} onClick={() => select('')}><Globe2 size={15} /><span>无环境</span></button>
        {entries.map((item) => <button type="button" className="collection-folder" key={item.id} aria-pressed={active === item.id} onClick={() => select(item.id)}>
          <Braces size={15} /><span>{environmentLabel(item) || '未命名环境'}</span>
        </button>)}
      </div>
    </aside>
    <main className="settings-main">
      <div className="workspace-heading">
        <div className="heading-icon"><Braces size={20} /></div>
        <div className="min-w-0"><h1>环境变量</h1><div className="heading-subtitle">在请求之间复用变量</div></div>
        <button type="button" className="outline-button heading-action" onClick={add}><Plus size={14} /> 新建环境</button>
      </div>
      {environment ? <section className="settings-content" aria-label="环境变量">
        <div className="settings-title">
          <label className="form-label">环境名称
            <input value={environmentLabel(environment)} onChange={(event) => change(environment.id, { name: event.target.value })} />
          </label>
          <IconButton icon={Trash2} label="删除环境" onClick={() => remove(environment.id)} />
        </div>
        <p className="form-note">在请求中用 <code>{'{{variable_name}}'}</code> 引用已启用的变量。</p>
        <KeyValueEditor rows={environment.rows} label="环境变量" keyPlaceholder="变量名" onChange={(rows) => change(environment.id, { rows })} />
      </section> : <Empty icon={Globe2} title="未选择环境"><p>选择环境后即可在请求中使用变量。</p></Empty>}
    </main>
  </div>
}

export function Rules({ entries, add, change, remove, live }) {
  return <div className="rules-view">
    <main className="settings-main rules-main">
      <div className="workspace-heading">
        <div className="heading-icon"><SlidersHorizontal size={20} /></div>
        <div className="min-w-0"><h1>规则</h1><div className="heading-subtitle">{live ? '为请求编辑器配置重写和断点' : '为模拟请求配置重写和断点'}</div></div>
        <button type="button" className="outline-button heading-action" onClick={add}><Plus size={14} /> 新建规则</button>
      </div>
      <section className="settings-content rules-content" aria-label="重写和断点规则">
        <div className="rule-grid rule-label"><span>启用</span><span>名称</span><span>类型</span><span>匹配路径</span><span>重写目标</span><span /></div>
        {entries.map((rule, index) => <div className="rule-grid" key={rule.id}>
          <Switch value={rule.enabled} label={`启用 ${rule.name || `规则 ${index + 1}`}`} onChange={(enabled) => change(rule.id, { enabled })} />
          <input aria-label={`规则名称 ${index + 1}`} value={rule.name} placeholder="规则名称" onChange={(event) => change(rule.id, { name: event.target.value })} />
          <select aria-label={`规则类型 ${index + 1}`} value={rule.type} onChange={(event) => change(rule.id, { type: event.target.value })}><option value="Rewrite">重写</option><option value="Breakpoint">断点</option></select>
          <input className="mono" aria-label={`匹配路径 ${index + 1}`} value={rule.pattern} placeholder="/v1/path" onChange={(event) => change(rule.id, { pattern: event.target.value })} />
          <input className="mono" aria-label={`重写目标 ${index + 1}`} disabled={rule.type !== 'Rewrite'}
            value={rule.type === 'Rewrite' ? rule.target : ''} placeholder={rule.type === 'Rewrite' ? '/v1/replacement' : '—'}
            onChange={(event) => change(rule.id, { target: event.target.value })} />
          <IconButton icon={Trash2} label={`删除规则 ${index + 1}`} size={14} onClick={() => remove(rule.id)} />
        </div>)}
        {!entries.length && <Empty icon={SlidersHorizontal} title="暂无规则" />}
      </section>
    </main>
  </div>
}
