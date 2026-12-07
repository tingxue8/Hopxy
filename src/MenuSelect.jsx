import React, { useRef, useState } from 'react'
import { ChevronDown } from 'lucide-react'
import { ContextMenu } from './CaptureMenu.jsx'

export default function MenuSelect({
  label, value, choices, onChange, className = '', align = 'start', after, icon: Icon,
}) {
  const [target, setTarget] = useState(null)
  const trigger = useRef(null)
  const selected = choices.find(({ id }) => id === value)

  function open(keyboard) {
    const { left, right, bottom, top } = trigger.current.getBoundingClientRect()
    setTarget({ x: align === 'end' ? right : left, y: bottom + 4, above: top - 4, align, keyboard, trigger: trigger.current })
  }

  function dismiss(restoreFocus) {
    setTarget(null)
    if (restoreFocus) trigger.current?.focus({ preventScroll: true })
  }

  return <>
    <button ref={trigger} type="button" className={`menu-select ${className}`}
      aria-label={label} aria-haspopup="menu" aria-expanded={Boolean(target)}
      title={selected?.label || label}
      onClick={(event) => target ? dismiss(false) : open(event.detail === 0)}
      onKeyDown={(event) => {
        if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
        event.preventDefault()
        open(true)
      }}>
      {Icon && <Icon size={13} aria-hidden="true" />}
      <span>{selected?.label || label}</span>
      <ChevronDown className="menu-select-chevron" size={11} aria-hidden="true" />
    </button>
    {target && <ContextMenu target={target} label={label} className="choice-menu"
      groups={[choices.map((choice) => ({ ...choice, radio: value != null, checked: value == null ? undefined : choice.id === value })), ...(after ?? [])]}
      onAction={onChange} onDismiss={dismiss} />}
  </>
}
