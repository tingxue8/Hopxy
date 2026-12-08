import React, { useLayoutEffect, useRef, useState } from 'react'

function findScroller(element) {
  let node = element?.parentElement
  while (node && node !== document.body) {
    const overflow = getComputedStyle(node).overflowY
    if (overflow === 'auto' || overflow === 'scroll' || overflow === 'overlay') return node
    node = node.parentElement
  }
  return null
}

export function VirtualRows({ count, rowHeight, overscan = 10, minWidth, className, children, ...rest }) {
  const anchor = useRef(null)
  const [view, setView] = useState({ scroll: 0, height: 0, top: 0 })

  useLayoutEffect(() => {
    const element = anchor.current
    const scroller = findScroller(element)
    if (!scroller) return undefined
    let frame = 0
    const measure = () => {
      if (frame) return
      frame = requestAnimationFrame(() => {
        frame = 0
        const offset = element.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop
        const scroll = Math.max(0, scroller.scrollTop - offset)
        setView({ scroll, height: scroller.clientHeight, top: offset })
      })
    }
    measure()
    scroller.addEventListener('scroll', measure, { passive: true })
    const observer = new ResizeObserver(measure)
    observer.observe(scroller)
    return () => {
      scroller.removeEventListener('scroll', measure)
      observer.disconnect()
      if (frame) cancelAnimationFrame(frame)
    }
  }, [count])

  const visible = view.height || 600
  const start = Math.max(0, Math.floor(view.scroll / rowHeight) - overscan)
  const end = Math.min(count, Math.ceil((view.scroll + visible) / rowHeight) + overscan)
  const rows = []
  for (let index = start; index < end; index += 1) rows.push(children(index))

  return <div ref={anchor} className={className} style={{ position: 'relative', minWidth }} {...rest}>
    <div aria-hidden="true" style={{ height: start * rowHeight }} />
    {rows}
    <div aria-hidden="true" style={{ height: (count - end) * rowHeight }} />
  </div>
}
