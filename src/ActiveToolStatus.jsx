import React, { useEffect, useState } from 'react'
import { ContextMenu } from './CaptureMenu.jsx'
import { toolNames } from './ToolSettings.jsx'

const ruleToolOrder = ['local', ...Object.keys(toolNames).filter((kind) => kind !== 'local')]

function badgeLimit() {
  if (window.innerWidth <= 360) return 1
  if (window.innerWidth < 620) return 2
  if (window.innerWidth < 850) return 4
  if (window.innerWidth < 1100) return 7
  return Infinity
}

function activeTools(config) {
  const enabledKinds = new Set(config.rules.filter((rule) => rule.enabled).map((rule) => rule.kind))
  const active = ruleToolOrder.filter((kind) => enabledKinds.has(kind) && !config.disabled.includes(kind))
    .map((kind) => ({ id: `tool-${kind}`, label: toolNames[kind] }))

  if (config.cacheDisabled) active.unshift({ id: 'tool-enabled', label: '停用缓存' })
  if (config.externalProxy?.enabled) active.push({ id: 'tool-external', label: '外部代理' })
  return active
}

function MoreToolStatuses({ tools, onOpen }) {
  const [target, setTarget] = useState(null)
  const label = '更多已启用工具'

  return <>
    <button type="button" className="tool-status-badge tool-status-more" aria-label={label}
      title={tools.map((tool) => tool.label).join('、')} aria-haspopup="menu" aria-expanded={Boolean(target)}
      onClick={(event) => {
        if (target) {
          setTarget(null)
          return
        }
        const trigger = event.currentTarget
        const { right, top, bottom } = trigger.getBoundingClientRect()
        setTarget({ x: right, y: bottom + 4, above: top - 4, align: 'end', trigger, keyboard: event.detail === 0 })
      }}>+{tools.length}</button>
    {target && <ContextMenu label={label} target={target} className="choice-menu" groups={[tools]} onAction={onOpen}
      onDismiss={(restoreFocus) => {
        if (restoreFocus) target.trigger.focus({ preventScroll: true })
        setTarget(null)
      }} />}
  </>
}

export default function ActiveToolStatus({ config, onOpen }) {
  const [limit, setLimit] = useState(badgeLimit)
  useEffect(() => {
    const resize = () => setLimit(badgeLimit())
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [])
  const tools = activeTools(config)
  if (!tools.length) return null
  const remaining = tools.slice(limit)
  return <div className="tool-status" role="group" aria-label="已启用工具">
    {tools.slice(0, limit).map(({ id, label }) => <button type="button" className="tool-status-badge"
      key={id} title={`${label}设置`} onClick={() => onOpen(id)}>{label}</button>)}
    {remaining.length > 0 && <MoreToolStatuses tools={remaining} onOpen={onOpen} />}
  </div>
}
