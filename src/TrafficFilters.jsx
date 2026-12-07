import React, { useCallback, useEffect, useId, useRef, useState } from 'react'
import { ChevronRight, CircleEllipsis, ListFilter, Minus, Plus, RotateCcw, Search, X } from 'lucide-react'
import { ContextMenu } from './CaptureMenu.jsx'
import { protocols } from './mock.js'
import { IconButton, Tabs, useStored } from './shared.jsx'
import MenuSelect from './MenuSelect.jsx'
import { filterCombinations, filterFields, filterOperators, formatLabels, formats, newFilterRule, statusClasses } from './trafficFilters.js'

function FilterRow({ rule, position, invalid, change, append, remove }) {
  const label = `条件 ${position}`
  const errorId = useId()
  return <div className="filter-rule">
    <input className="filter-rule-toggle" type="checkbox" checked={rule.enabled} aria-label={`启用${label}`}
      onChange={(event) => change({ enabled: event.target.checked })} />
    <MenuSelect label={`${label}字段`} value={rule.field} choices={filterFields} onChange={(field) => change({ field })} />
    <MenuSelect label={`${label}匹配方式`} value={rule.operator} choices={filterOperators} onChange={(operator) => change({ operator })} />
    <div className="filter-rule-value">
      <Search size={12} aria-hidden="true" />
      <input className="mono" data-filter-field={rule.id} aria-label={`${label}的匹配值`}
        aria-invalid={invalid || undefined} aria-describedby={invalid ? errorId : undefined}
        placeholder={rule.operator === 'regex' ? '正则表达式' : '匹配值'}
        value={rule.value} onChange={(event) => change({ value: event.target.value })} />
      {rule.value && <IconButton icon={X} size={12} label={`清空${label}`} onClick={() => change({ value: '' })} />}
    </div>
    <div className="filter-rule-actions">
      <IconButton icon={Minus} size={13} label={`移除${label}`} onClick={remove} />
      <IconButton icon={Plus} size={13} label={`在${label}后新增`} onClick={append} />
    </div>
    {invalid && <p className="filter-error" id={errorId}>正则表达式无效，此条件暂未应用。</p>}
  </div>
}

export default function TrafficFilters({ filters, setFilters, compiled, onReset, queryActive, focusRequested, onFocusHandled, onColumns, onToolbar, onAppearance }) {
  const [visible, setVisible] = useState(false)
  const [statusExpanded, setStatusExpanded] = useState(false)
  const [moreMenu, setMoreMenu] = useState(null)
  const [name, setName] = useState(null)
  const [presets, setPresets] = useStored('traffic-filter-presets', [])
  const expand = useRef(null)
  const panel = useRef(null)
  const focusId = useRef(null)
  const panelId = useId()
  const statusId = useId()
  const { protocol, format, statuses, rules, combine } = filters
  const active = compiled.count > 0 || protocol !== 'All' || format !== 'All' || statuses.length > 0
  const change = (update) => setFilters((previous) => ({ ...previous, ...update }))

  function toggleMore(event) {
    if (moreMenu) {
      setMoreMenu(null)
      return
    }
    const trigger = event.currentTarget
    const { right, bottom } = trigger.getBoundingClientRect()
    setMoreMenu({ x: right, y: bottom + 4, align: 'end', trigger, keyboard: event.detail === 0 })
  }

  const openPanel = useCallback(() => {
    const field = visible && panel.current?.querySelector('[data-filter-field]')
    if (field) {
      field.focus()
      return
    }
    const first = rules[0] ?? newFilterRule()
    focusId.current = first.id
    if (!rules.length) setFilters((previous) => ({ ...previous, rules: [first] }))
    setVisible(true)
  }, [rules, setFilters, visible])

  useEffect(() => {
    if (!focusRequested) return
    openPanel()
    onFocusHandled(false)
  }, [focusRequested, onFocusHandled, openPanel])

  useEffect(() => {
    if (!visible || !focusId.current) return
    const field = panel.current?.querySelector(`[data-filter-field="${focusId.current}"]`)
    field?.focus()
    focusId.current = null
  }, [rules, visible])

  function append(after = rules.length - 1) {
    const rule = newFilterRule()
    focusId.current = rule.id
    change({ rules: [...rules.slice(0, after + 1), rule, ...rules.slice(after + 1)] })
  }

  function togglePanel() {
    if (!visible) return openPanel()
    setVisible(false)
    setName(null)
  }

  function savePreset(event) {
    event.preventDefault()
    const label = name.trim()
    if (!label || compiled.invalid.size || !active) return
    setPresets((current) => [...current.filter((preset) => preset.label !== label), { label, filters }])
    setName(null)
    expand.current?.focus()
  }

  return <section className="traffic-filter-panel" aria-label="流量筛选条件">
    <div className="filter-bar">
      <div className="quick-filters">
        <Tabs items={protocols} value={protocol} label="按协议筛选" onChange={(protocol) => change({ protocol })} className="protocol-tabs" />
        <span className="filter-divider" aria-hidden="true" />
        <Tabs items={formats} value={format} label="按内容类型筛选" labels={formatLabels} onChange={(format) => change({ format })} className="protocol-tabs" />
      </div>
      <div className="status-filter-controls">
        <button type="button" className="status-disclosure" aria-label="状态码筛选" aria-controls={statusId}
          title={statuses.length ? `状态码筛选（${statuses.join('、')}）` : '状态码筛选'}
          aria-expanded={statusExpanded} data-active={statuses.length > 0}
          onClick={() => setStatusExpanded(!statusExpanded)}>
          <ChevronRight size={13} aria-hidden="true" />
          {!statusExpanded && statuses.length > 0 && <span className="filter-count">{statuses.length}</span>}
        </button>
        <div className="status-filters" id={statusId} role="group" aria-label="按响应代码筛选" hidden={!statusExpanded}>
          {statusClasses.map((code) => <button type="button" key={code} aria-pressed={statuses.includes(code)}
            data-status-class={code} onClick={() => change({
              statuses: statuses.includes(code) ? statuses.filter((value) => value !== code) : [...statuses, code],
            })}>{code}</button>)}
        </div>
      </div>
      <div className="filter-controls">
        <IconButton icon={RotateCcw} size={13} label="重置筛选" disabled={!active && !queryActive && !rules.length} onClick={onReset} />
        <button ref={expand} type="button" className="filter-trigger" aria-controls={panelId} aria-expanded={visible}
          aria-label="高级筛选" aria-keyshortcuts="Meta+F Control+F" title="高级筛选（⌘F / Ctrl+F）"
          data-active={compiled.count > 0} onClick={togglePanel}>
          <ListFilter size={14} aria-hidden="true" /><span>筛选</span>
          {compiled.count > 0 && <span className="filter-count">{compiled.count}</span>}
        </button>
        <IconButton icon={CircleEllipsis} size={15} label="抓包显示选项" aria-haspopup="menu"
          aria-expanded={Boolean(moreMenu)} onClick={toggleMore} />
      </div>
    </div>
    {moreMenu && <ContextMenu target={moreMenu} label="抓包显示选项" className="choice-menu"
      groups={[[{ id: 'columns', label: '自定义列…' }, ...(onToolbar ? [{ id: 'toolbar', label: '自定义工具栏…' }] : []),
        { id: 'appearance', label: '界面配色…' }],
        [{ id: 'filters', label: '自定义过滤器…' }]]}
      onDismiss={(restoreFocus) => { if (restoreFocus) moreMenu.trigger.focus({ preventScroll: true }); setMoreMenu(null) }}
      onAction={(action) => {
        if (action === 'columns') onColumns()
        else if (action === 'toolbar') onToolbar()
        else if (action === 'appearance') onAppearance()
        else openPanel()
      }} />}
    <div ref={panel} id={panelId} className="filter-editor" hidden={!visible}
      onKeyDown={(event) => {
        if (event.key !== 'Escape' || event.defaultPrevented) return
        event.stopPropagation()
        setName(null)
        setVisible(false)
        expand.current?.focus()
      }}>
      <div className="filter-rules">
        {rules.map((rule, index) => <FilterRow key={rule.id} rule={rule} position={index + 1} invalid={compiled.invalid.has(rule.id)}
          change={(patch) => change({ rules: rules.map((row) => row.id === rule.id ? { ...row, ...patch } : row) })}
          append={() => append(index)} remove={() => change({ rules: rules.filter((row) => row.id !== rule.id) })} />)}
      </div>
      <div className="filter-footer">
        <div className="filter-footer-start">
          <MenuSelect label="组合方式" value={combine} choices={filterCombinations} onChange={(combine) => change({ combine })} />
          <button type="button" className="plain-button" onClick={() => append()}><Plus size={13} />添加条件</button>
        </div>
        <div className="filter-presets">
          {presets.length > 0 && <MenuSelect label="已保存的筛选" choices={presets.map((preset, index) => ({ id: String(index), label: preset.label }))}
            align="end" onChange={(id) => setFilters(presets[Number(id)].filters)} />}
          {name === null ? <button type="button" className="outline-button" disabled={!active || Boolean(compiled.invalid.size)}
            onClick={() => setName('')}>保存筛选</button>
            : <form onSubmit={savePreset}>
              <input autoFocus aria-label="筛选名称" placeholder="筛选名称" maxLength={48} value={name}
                onChange={(event) => setName(event.target.value)} />
              <button type="submit" className="outline-button" disabled={!name.trim() || !active || Boolean(compiled.invalid.size)}>保存</button>
              <IconButton icon={X} size={13} label="取消保存筛选" onClick={() => setName(null)} />
            </form>}
        </div>
      </div>
    </div>
  </section>
}
