const layerClass = 'selection-layer'
const fieldTags = new Set(['INPUT', 'TEXTAREA'])

let layer = null
let frame = 0

function ensureLayer() {
  if (!layer || !layer.isConnected) {
    layer = document.createElement('div')
    layer.className = layerClass
    layer.setAttribute('aria-hidden', 'true')
    document.body.appendChild(layer)
  }
  return layer
}

function selectionInField() {
  const active = document.activeElement
  return Boolean(active && fieldTags.has(active.tagName))
}

function mergeRects(rects) {
  const lines = rects
    .filter((rect) => rect.width > 0.5 && rect.height > 0.5)
    .sort((first, second) => first.top - second.top || first.left - second.left)
  const merged = []
  for (const rect of lines) {
    const previous = merged[merged.length - 1]
    if (previous && Math.abs(previous.top - rect.top) < 1.5 && Math.abs(previous.height - rect.height) < 1.5 && rect.left <= previous.right + 2) {
      previous.right = Math.max(previous.right, rect.right)
      continue
    }
    merged.push({ top: rect.top, left: rect.left, right: rect.right, height: rect.height })
  }
  return merged
}

function rectsForRange(range) {
  const rects = []
  const root = range.commonAncestorContainer
  const container = root.nodeType === Node.TEXT_NODE ? root.parentNode : root
  if (!container) return rects
  const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT)
  let node = walker.nextNode()
  while (node) {
    if (node.nodeValue && range.intersectsNode(node)) {
      const start = node === range.startContainer ? range.startOffset : 0
      const end = node === range.endContainer ? range.endOffset : node.nodeValue.length
      if (end > start) {
        const slice = document.createRange()
        slice.setStart(node, start)
        slice.setEnd(node, end)
        for (const rect of slice.getClientRects()) rects.push(rect)
      }
    }
    node = walker.nextNode()
  }
  return rects
}

function paint() {
  frame = 0
  const selection = document.getSelection()
  const boxes = []
  if (selection && !selection.isCollapsed && !selectionInField()) {
    for (let index = 0; index < selection.rangeCount; index += 1) {
      for (const rect of rectsForRange(selection.getRangeAt(index))) boxes.push(rect)
    }
  }
  const merged = mergeRects(boxes)
  const target = ensureLayer()
  if (!merged.length) {
    if (target.firstChild) target.replaceChildren()
    return
  }
  const fragment = document.createDocumentFragment()
  for (const box of merged) {
    const mark = document.createElement('i')
    mark.style.cssText = `left:${box.left}px;top:${box.top}px;width:${Math.max(1, box.right - box.left)}px;height:${box.height}px`
    fragment.appendChild(mark)
  }
  target.replaceChildren(fragment)
}

function schedule() {
  if (frame) return
  frame = requestAnimationFrame(paint)
}

export function installSelectionHighlight() {
  document.addEventListener('selectionchange', schedule)
  window.addEventListener('scroll', schedule, true)
  window.addEventListener('resize', schedule)
  window.addEventListener('blur', schedule)
  schedule()
  return () => {
    document.removeEventListener('selectionchange', schedule)
    window.removeEventListener('scroll', schedule, true)
    window.removeEventListener('resize', schedule)
    window.removeEventListener('blur', schedule)
    if (frame) cancelAnimationFrame(frame)
    layer?.remove()
    layer = null
  }
}
