export function bindTextSelection() {
  let surface = null
  let pane = null

  function closestCell(node) {
    const element = node instanceof Element ? node : node?.parentElement
    return element?.closest?.('[data-cell]') ?? null
  }

  function trackStart(event) {
    const target = event.button === 0 && event.target instanceof Element ? event.target : null
    surface = target?.closest('[data-selection-scope]') ?? null
    pane = target?.closest('[data-pane-select-all]') ?? null
  }

  function selectPane(event) {
    if (event.defaultPrevented || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey
      || event.key.toLowerCase() !== 'a' || document.querySelector('dialog[open]')) return
    const focus = event.target instanceof Element ? event.target : document.activeElement
    if (focus?.closest('input, textarea, select, [contenteditable], audio, video')) return
    const focusedPane = focus?.closest('[data-pane-select-all]')
    const active = focusedPane ?? (focus === document.body || focus === document.documentElement ? pane : null)
    if (!active?.isConnected) return

    event.preventDefault()
    const content = surface?.isConnected && active.contains(surface) ? surface : active.querySelector('[data-selection-scope]')
    surface = content ?? null
    const selection = document.getSelection()
    if (!selection) return
    if (content) selection.selectAllChildren(content)
    else selection.removeAllRanges()
  }

  function constrainSelection() {
    if (!surface?.isConnected) return
    const selection = document.getSelection()
    if (!selection || selection.isCollapsed || !surface.contains(selection.anchorNode)
      || surface.contains(selection.focusNode)) return

    // Keep the browser's anchor and direction, even when the drag ends in another pane.
    const bounds = document.createRange()
    bounds.selectNodeContents(surface)
    const before = bounds.comparePoint(selection.focusNode, selection.focusOffset) < 0
    selection.extend(surface, before ? 0 : surface.childNodes.length)
  }

  // Grid rows keep text selection tight, so copy the covered cells as TSV by hand.
  function copyCells(event) {
    const selection = document.getSelection()
    if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return
    const start = closestCell(selection.anchorNode)
    const end = closestCell(selection.focusNode)
    if (!start || !end || start === end) return
    const table = start.closest('.data-table')
    if (!table || table !== end.closest('.data-table')) return
    const lines = []
    for (const row of table.querySelectorAll('.data-row')) {
      if (!selection.containsNode(row, true)) continue
      const cells = [...row.querySelectorAll('[data-cell]')].filter((cell) => selection.containsNode(cell, true))
      if (cells.length) lines.push(cells.map((cell) => cell.textContent).join('\t'))
    }
    if (!lines.length) return
    event.clipboardData.setData('text/plain', lines.join('\n'))
    event.preventDefault()
  }

  document.addEventListener('pointerdown', trackStart, true)
  document.addEventListener('pointerup', constrainSelection, true)
  document.addEventListener('selectionchange', constrainSelection)
  document.addEventListener('keydown', selectPane, true)
  document.addEventListener('copy', copyCells)
  return () => {
    document.removeEventListener('pointerdown', trackStart, true)
    document.removeEventListener('pointerup', constrainSelection, true)
    document.removeEventListener('selectionchange', constrainSelection)
    document.removeEventListener('keydown', selectPane, true)
    document.removeEventListener('copy', copyCells)
  }
}
