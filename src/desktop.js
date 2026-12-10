import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { setTheme } from '@tauri-apps/api/app'
import { formatBytes } from './format.js'

export const isDesktop = isTauri()

export const desktop = {
  setTheme,
  info: () => invoke('proxy_info'),
  mcpInfo: () => invoke('mcp_info'),
  setMcp: (port) => invoke('set_mcp', { port }),
  capture: (active) => invoke('set_capture', { active }),
  setSystemProxy: (enabled) => invoke('set_system_proxy', { enabled }),
  clear: () => invoke('clear_captures'),
  bodyPage: (id, section, offset) => invoke('capture_body_page', { id, section, offset }),
  searchResponseBodies: (ids, keyword) => invoke('search_response_bodies', { ids, keyword }),
  discardCaptures: (ids) => invoke('discard_captures', { ids }),
  send: (request) => invoke('send_request', { request }).then(normalizeCapture),
  exportCertificate: () => invoke('export_certificate'),
  exportCapture: (id, format, content) => invoke('export_capture', { id, format, content }),
  certificateInterfaces: () => invoke('certificate_interfaces'),
  startCertificateShare: (address, platform) => invoke('start_certificate_share', { address, platform }),
  stopCertificateShare: (url) => invoke('stop_certificate_share', { url }),
  networkSnapshot: () => invoke('network_snapshot'),
  tools: () => invoke('tool_config'),
  saveTools: (config, importing = false) => invoke('save_tool_config', { config, importing }),
  externalStatus: () => invoke('external_proxy_status'),
  saveExternal: (settings, passwords) => invoke('save_external_proxy', { settings, passwords }),
  saveProxySettings: ({ bindAddress, port }) => invoke('save_proxy_settings', { bindAddress, port }),
  resolveBreakpoint: (id, decision) => invoke('resolve_breakpoint', { id, decision }),
  protobufTypes: (encoded) => invoke('protobuf_types', { encoded }),
  pickToolFile: (target) => invoke('pick_tool_file', { target }),
  testLocalMapping: (rule, url, method) => invoke('test_local_mapping', { rule, url, method }),
  installRoot: (target = 'system', location = null, password = null) => invoke('install_root_certificate', { target, location, password }),
  openRootInKeychain: () => invoke('open_root_in_keychain'),
  changeRoot: (certificatePem = null, keyPem = null) => invoke('change_root_certificate', { certificatePem, keyPem }),
  syncRootName: (change) => invoke('sync_root_certificate_name', { change }),
  onCapture: (handler) => listen('relay-capture', ({ payload }) => handler(normalizeCapture(payload.capture), payload.generation)),
  onAction: (handler) => listen('relay-action', ({ payload }) => handler(payload)),
  onMcpDraft: (handler) => listen('relay-mcp-draft', ({ payload }) => handler(payload)),
  onProxyInfo: (handler) => listen('relay-proxy-info', ({ payload }) => handler(payload)),
  onBreakpoint: (handler) => listen('relay-breakpoint', ({ payload }) => handler(payload)),
  onToolError: (handler) => listen('relay-tool-error', ({ payload }) => handler(payload)),
  onExternal: (handler) => listen('relay-external-state', ({ payload }) => handler(payload)),
}

export function errorMessage(error) {
  return error instanceof Error ? error.message : String(error)
}

function normalizeCapture(capture) {
  const bodyMs = Math.max(0, capture.total - capture.headerMs)
  return {
    ...capture,
    timestamp: capture.at,
    size: formatBytes(capture.bytes),
    requestSize: capture.requestBytes ? formatBytes(capture.requestBytes) : '',
    outcome: capture.tunnel ? (capture.status === 200 ? '隧道' : '连接失败') : capture.interrupted ? '中断' : '完成',
    at: new Intl.DateTimeFormat('en-GB', {
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
      fractionalSecondDigits: 3,
      hourCycle: 'h23',
    }).format(new Date(capture.at)),
    timing: [
      { name: 'Waiting for headers', short: 'Headers', ms: capture.headerMs, color: 'var(--timing-wait)' },
      { name: 'Receiving body', short: 'Body', ms: bodyMs, color: 'var(--timing-download)' },
    ],
    frames: [],
  }
}
