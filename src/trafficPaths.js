function pathname({ path, url }) {
  if (path?.startsWith('/')) return path.split(/[?#]/, 1)[0]
  try { return new URL(url).pathname || '/' } catch { return '/' }
}

export function captureMatchesPath(entry, scope) {
  if (scope.path == null) return true
  if (entry.tunnel) return false
  const path = pathname(entry)
  return path === scope.path || (!scope.pathExact && path.startsWith(scope.path + '/'))
}

export function groupCapturePaths(captures) {
  const root = { path: '', children: new Map(), captures: [] }
  for (const capture of captures) {
    if (capture.tunnel) {
      root.captures.push(capture)
      continue
    }
    let parent = root
    for (const segment of pathname(capture).slice(1).split('/')) {
      let child = parent.children.get(segment)
      if (!child) {
        child = { label: segment || '/', path: parent.path + '/' + segment, children: new Map(), captures: [], count: 0 }
        parent.children.set(segment, child)
      }
      child.count++
      parent = child
    }
    parent.captures.push(capture)
  }
  return root
}
