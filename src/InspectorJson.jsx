import React, { useEffect, useMemo, useState } from 'react'
import { ChevronDown, ChevronRight, Clock3 } from 'lucide-react'
import { localTimestampText, timestampMilliseconds } from './localTimestamp.js'
import { TimestampMenu } from './TimestampMenu.jsx'
import { storedCaptureText } from './StoredCaptureBody.jsx'
import { VirtualRows } from './VirtualRows.jsx'

const tokens = /"(?:\\.|[^"\\])*"|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null|[{}\[\],:]/g
const maxDepth = 96

export function looksLikeJson(source, mime = '') {
  if (!source) return false
  if (/json/i.test(mime)) return true
  return /^\s*[\[{]/.test(source)
}

export function parseInspectorJson(source) {
  if (!source) return null
  try {
    JSON.parse(source)
    const parts = source.match(tokens)
    let cursor = 0

    function node(depth) {
      if (depth > maxDepth) throw new Error()
      const id = cursor
      const text = parts[cursor++]
      if (text !== '{' && text !== '[') {
        const kind = text[0] === '"' ? 'string' : text === 'true' || text === 'false' || text === 'null' ? 'literal' : 'number'
        return { id, kind, text }
      }
      const object = text === '{'
      const close = object ? '}' : ']'
      const children = []
      while (parts[cursor] !== close) {
        const name = object ? parts[cursor] : null
        if (object) cursor += 2
        children.push({ name, node: node(depth + 1) })
        if (parts[cursor] === ',') cursor++
      }
      cursor++
      return { id, kind: object ? 'object' : 'array', text, close, children }
    }

    return node(0)
  } catch {
    return null
  }
}

export function useStoredInspectorJson(capture, section, enabled) {
  const [result, setResult] = useState(null)
  const current = result?.capture === capture && result?.section === section ? result : null

  useEffect(() => {
    if (!enabled || current) return undefined
    const controller = new AbortController()
    storedCaptureText(capture, section, controller.signal).then((source) => {
      if (!controller.signal.aborted) setResult({ capture, section, data: parseInspectorJson(source) })
    }).catch((error) => {
      if (!controller.signal.aborted) setResult({ capture, section, error: String(error.message ?? error) })
    })
    return () => controller.abort()
  }, [capture, section, enabled, current])

  return enabled ? current : null
}

function codeRows(root) {
  const lines = []
  function add(node, name, depth, suffix) {
    const list = node.children
    if (!list?.length) {
      lines.push({ name, depth, suffix, node, text: list ? node.text + node.close : node.text })
      return
    }
    const opening = { name, depth, node, text: node.text, foldSuffix: suffix }
    lines.push(opening)
    list.forEach((entry, index) => add(entry.node, entry.name, depth + 1, index + 1 === list.length ? '' : ','))
    opening.end = lines.length
    lines.push({ depth, suffix, text: node.close })
  }
  add(root, null, 0, '')
  return lines
}

export function inspectorJsonText(root) {
  return root ? codeRows(root).map(({ depth, name, text, suffix = '' }) =>
    '  '.repeat(depth) + (name ? name + ': ' : '') + text + suffix).join('\n') : ''
}

function FoldButton({ expanded, name, onClick }) {
  return <button type="button" className="json-fold" aria-expanded={expanded}
    aria-label={`${expanded ? '折叠' : '展开'} ${name}`} onClick={onClick}>
    {expanded ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
  </button>
}

function treeLineWidth(node, depth) {
  let widest = depth * 15 + String(node.text ?? '').length
  for (const entry of node.children ?? []) widest = Math.max(widest, treeLineWidth(entry.node, depth + 1))
  return widest
}

export function InspectorJson({ data, tree = false, initiallyCollapsed = tree }) {
  const lines = useMemo(() => tree ? [] : codeRows(data), [data, tree])
  const [overrides, setOverrides] = useState({})
  const [displayedTimes, setDisplayedTimes] = useState({})
  const [timestamp, setTimestamp] = useState(null)
  const showOpen = (node, depth) => overrides[node.id] ?? (!initiallyCollapsed || depth === 0)
  const flip = (node, depth) => setOverrides((previous) => ({ ...previous, [node.id]: !showOpen(node, depth) }))
  const visible = useMemo(() => {
    const rows = []
    if (tree) {
      function add(node, label, depth) {
        rows.push({ node, label, depth })
        if (node.children?.length && showOpen(node, depth)) {
          for (const [index, entry] of node.children.entries()) {
            add(entry.node, entry.name ?? '[' + index + ']', depth + 1)
          }
        }
      }
      add(data, '根节点', 0)
    } else {
      let index = 0
      while (index < lines.length) {
        const line = lines[index]
        const collapsed = line.end !== undefined && !showOpen(line.node, line.depth)
        rows.push({ ...line, lineNumber: index + 1, collapsed })
        index = collapsed ? line.end + 1 : index + 1
      }
    }
    return rows
  }, [data, lines, tree, overrides, initiallyCollapsed])

  const widest = useMemo(() => tree ? treeLineWidth(data, 0) : lines.reduce((max, line) =>
    Math.max(max, line.depth * 2 + (line.name?.length ?? 0) + (line.text?.length ?? 0) + 4), 0), [data, lines, tree])
  const minWidth = `calc(${Math.min(widest + 12, 12000)}ch + 90px)`

  function renderValue(node, text, suffix, depth) {
    const value = <span className={`json-${node?.kind ?? 'bracket'}`} data-depth={depth}>{text}</span>
    const time = node?.kind === 'number' || node?.kind === 'string' ? timestampMilliseconds(node.text) : null
    if (time === null) return <>{value}{suffix}</>

    const localTime = displayedTimes[node.id] === node.text ? localTimestampText(time) : ''
    function openMenu(event, trigger, atPointer) {
      const { left, top, bottom } = trigger.getBoundingClientRect()
      setTimestamp({ node, time, target: {
        x: atPointer && event.clientX ? event.clientX : left,
        y: atPointer && event.clientY ? event.clientY : bottom + 3,
        above: top - 3,
        keyboard: !atPointer && event.detail === 0,
        trigger,
        portal: trigger.closest('dialog[open]'),
      } })
    }

    return <span onContextMenu={(event) => {
      event.preventDefault()
      openMenu(event, event.currentTarget.querySelector('button'), true)
    }}>{value}{suffix}<button type="button" className="json-timestamp-button" aria-label="时间戳转换" title="查看本地时间"
      aria-haspopup="menu" aria-expanded={timestamp?.node === node} onClick={(event) => openMenu(event, event.currentTarget, false)}>
      <Clock3 size={11} aria-hidden="true" />
    </button>{localTime && <span className="json-local-timestamp" data-local-time={localTime}
      role="note" aria-label={'本地时间 ' + localTime} />}</span>
  }

  const timestampShown = timestamp && displayedTimes[timestamp.node.id] === timestamp.node.text
  const timestampMenu = timestamp && <TimestampMenu target={timestamp.target} time={timestamp.time} shown={timestampShown}
    onToggle={() => setDisplayedTimes((previous) => ({ ...previous, [timestamp.node.id]: timestampShown ? undefined : timestamp.node.text }))}
    onDismiss={(restoreFocus) => {
      setTimestamp(null)
      if (restoreFocus) timestamp.target.trigger.focus({ preventScroll: true })
    }} />

  if (tree) return <div className="inspector-json inspector-json-tree mono" style={{ minWidth }}>
    <VirtualRows count={visible.length} rowHeight={17} role="group" aria-label="JSON 树视图" data-selection-scope>
      {(index) => {
        const { node, label, depth } = visible[index]
        const name = label.startsWith('"') ? JSON.parse(label) : label
        const count = node.children?.length
        const summary = count == null ? '' : `${node.kind === 'object' ? 'Object' : 'Array'}(${count} ${count === 1 ? 'item' : 'items'})`
        return <div className="inspector-json-row json-tree-row" key={node.id} style={{ '--json-indent': depth }}>
          {count > 0
            ? <FoldButton expanded={showOpen(node, depth)} name={name || '空键名'} onClick={() => flip(node, depth)} />
            : <span className="json-fold-spacer" aria-hidden="true" />}
          <code className="json-tree-value">
            <span className={depth > 0 ? 'json-key' : undefined}>{name || '""'}</span>{': '}
            {summary ? <span className="json-tree-summary">{summary}</span> : renderValue(node, node.text)}
          </code>
        </div>
      }}
    </VirtualRows>
    {timestampMenu}
  </div>

  return <div className="inspector-json mono inspector-json-code" style={{ minWidth }}>
    <VirtualRows count={visible.length} rowHeight={17} data-selection-scope>
      {(index) => {
        const { node, name, text, depth, lineNumber, end, suffix, foldSuffix, collapsed } = visible[index]
        const roleName = name?.startsWith('"') ? JSON.parse(name) : name || '根节点'
        return <div className="inspector-json-row" key={lineNumber} style={{ '--json-indent': depth }}>
          <span className="json-source-line" data-line-number={lineNumber} aria-hidden="true" />
          {end !== undefined
            ? <FoldButton expanded={!collapsed} name={roleName} onClick={() => flip(node, depth)} />
            : <span className="json-fold-spacer" aria-hidden="true" />}
          <code className="json-source-value">
            {'  '.repeat(depth)}
            {name && <><span className="json-key">{name}</span>{': '}</>}
            {renderValue(node, text, collapsed
              ? <><span className="json-fold-summary">{` … ${node.children.length} `}</span>{node.close}{foldSuffix}</>
              : suffix, depth % 3)}
          </code>
        </div>
      }}
    </VirtualRows>
    {timestampMenu}
  </div>
}
