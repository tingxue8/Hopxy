#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod application;
mod body_preview;
mod captured_body;
mod certificate;
mod external_proxy;
mod local_mapping;
mod mcp;
mod mobile_certificate;
mod network;
mod pac;
mod system_proxy;
mod tooling;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
};

use certificate::{Authority, RootNameChange, CERTIFICATE_NAME};
use external_proxy::{ExternalProxy, Protocol as ProxyProtocol};
use mobile_certificate::{CertificateShare, Interface, Platform, ShareInfo};
use network::{ApiRequest, Capture, ReverseServer, Server, Shared};
use serde::{Deserialize, Serialize};
use tauri::{
    menu::{AboutMetadata, CheckMenuItem, MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    AppHandle, Emitter, Manager, State,
};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::Mutex;
use tooling::{Breakpoint, Decision, Rule, RuntimeTools, ToolConfig, ToolKind};

struct Desktop {
    network: Arc<Shared>,
    server: Mutex<Option<Server>>,
    mcp: Mutex<mcp::Service>,
    proxy_enabled: AtomicBool,
    proxy_error: RwLock<Option<String>>,
    system_proxy: Arc<system_proxy::Manager>,
    system_proxy_error: RwLock<Option<String>>,
    exit_pending: AtomicBool,
    exit_ready: AtomicBool,
    certificate_share: Mutex<Option<CertificateShare>>,
    client: reqwest::Client,
    data: PathBuf,
    tool_lock: Mutex<()>,
    reverse: Mutex<HashMap<u16, ReverseServer>>,
    cache_menu: CheckMenuItem<tauri::Wry>,
    external_menu: CheckMenuItem<tauri::Wry>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProxyInfo {
    active: bool,
    address: String,
    serving: bool,
    platform: &'static str,
    ip: Ipv4Addr,
    bind_address: Ipv4Addr,
    port: u16,
    error: Option<String>,
    system_proxy: Option<bool>,
    system_proxy_can_restore: bool,
    system_proxy_error: Option<String>,
}

async fn info(state: &Desktop) -> ProxyInfo {
    let server = state.server.lock().await;
    let live = server.as_ref().filter(|server| !server.finished());
    let tools = state.network.tools();
    let bind_address = tools.config.bind_address;
    let ip = if bind_address.is_unspecified() {
        mobile_certificate::interface_address().unwrap_or(Ipv4Addr::LOCALHOST)
    } else {
        bind_address
    };
    ProxyInfo {
        active: live.is_some() && state.network.capturing.load(Ordering::Acquire),
        address: SocketAddr::from((ip, tools.config.port)).to_string(),
        serving: live.is_some(),
        platform: std::env::consts::OS,
        ip,
        bind_address,
        port: tools.config.port,
        error: state.proxy_error.read().expect("proxy error lock").clone(),
        system_proxy: state.system_proxy.status(tools.config.listen_address()),
        system_proxy_can_restore: state.system_proxy.can_restore(&state.data).unwrap_or(false),
        system_proxy_error: state
            .system_proxy_error
            .read()
            .expect("system proxy error lock")
            .clone(),
    }
}

async fn launch_proxy(state: &Desktop, address: SocketAddr) -> Result<Server, String> {
    let authority = Authority::load(&state.data)?;
    network::launch(state.network.clone(), authority, address).await
}

fn set_proxy_error(state: &Desktop, error: Option<String>) {
    *state.proxy_error.write().expect("proxy error lock") = error;
}

#[tauri::command]
async fn proxy_info(state: State<'_, Desktop>) -> Result<ProxyInfo, String> {
    Ok(info(&state).await)
}

#[tauri::command]
async fn mcp_info(state: State<'_, Desktop>) -> Result<mcp::Status, String> {
    Ok(state.mcp.lock().await.status())
}

#[tauri::command]
async fn set_mcp(
    app: AppHandle,
    state: State<'_, Desktop>,
    port: Option<u16>,
) -> Result<mcp::Status, String> {
    state
        .mcp
        .lock()
        .await
        .change(
            &state.data,
            state.network.clone(),
            port,
            mcp_draft_sender(app),
        )
        .await
}

fn mcp_draft_sender(
    app: AppHandle,
) -> impl Fn(mcp::DesktopDraft) -> Result<(), String> + Send + Sync + 'static {
    move |draft| {
        let window = app.get_webview_window("main").ok_or("找不到主窗口。")?;
        window
            .emit("relay-mcp-draft", draft)
            .map_err(|error| error.to_string())
    }
}

#[tauri::command]
async fn set_capture(state: State<'_, Desktop>, active: bool) -> Result<ProxyInfo, String> {
    set_proxy_running(&state, active).await?;
    Ok(info(&state).await)
}

#[tauri::command]
async fn set_system_proxy(state: State<'_, Desktop>, enabled: bool) -> Result<ProxyInfo, String> {
    let _settings = state.tool_lock.lock().await;
    let address = if enabled {
        let server = state.server.lock().await;
        if server.as_ref().is_none_or(Server::finished) {
            return Err("请先启动 Hopxy 监听。".into());
        }
        Some(state.network.tools().config.listen_address())
    } else {
        None
    };
    sync_system_proxy(&state, address).await?;
    Ok(info(&state).await)
}

async fn sync_system_proxy(state: &Desktop, address: Option<SocketAddr>) -> Result<(), String> {
    let manager = state.system_proxy.clone();
    let data = state.data.clone();
    let result = tokio::task::spawn_blocking(move || match address {
        Some(address) => manager.enable(&data, address),
        None => manager.restore(&data),
    })
    .await
    .map_err(|error| error.to_string())?;
    *state
        .system_proxy_error
        .write()
        .expect("system proxy error lock") = result.as_ref().err().cloned();
    result
}

async fn set_proxy_running(state: &Desktop, active: bool) -> Result<(), String> {
    let _settings = state.tool_lock.lock().await;
    set_proxy_error(state, None);
    if active {
        state.proxy_enabled.store(true, Ordering::Release);
        let address = state.network.tools().config.listen_address();
        let mut server = state.server.lock().await;
        if server.as_ref().is_none_or(Server::finished) {
            match launch_proxy(state, address).await {
                Ok(running) => *server = Some(running),
                Err(error) => {
                    state.network.capturing.store(false, Ordering::Release);
                    set_proxy_error(state, Some(error.clone()));
                    return Err(error);
                }
            }
        }
        state.network.capturing.store(true, Ordering::Release);
    } else {
        // Keep serving until the system has finished switching back to its previous proxy.
        sync_system_proxy(state, None).await?;
        state.proxy_enabled.store(false, Ordering::Release);
        let mut server = state.server.lock().await;
        state.network.capturing.store(false, Ordering::Release);
        state.network.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(previous) = server.take() {
            previous.shutdown().await;
        }
    }
    Ok(())
}

fn finish_macos_exit(app: &AppHandle, code: i32) {
    if app
        .state::<Desktop>()
        .exit_pending
        .swap(true, Ordering::AcqRel)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<Desktop>();
        match set_proxy_running(&state, false).await {
            Ok(()) => {
                state.exit_ready.store(true, Ordering::Release);
                app.exit(code);
            }
            Err(error) => {
                state.exit_pending.store(false, Ordering::Release);
                let _ = app.emit_to("main", "relay-tool-error", error);
                let _ = app.emit_to("main", "relay-proxy-info", info(&state).await);
            }
        }
    });
}

const TOOL_CONFIG_FILE: &str = "tools.json";

fn decode_tool_config(bytes: &[u8]) -> Option<ToolConfig> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value.get("bindAddress").is_none()
        && value.get("port").and_then(serde_json::Value::as_u64) == Some(9090)
    {
        let config: ToolConfig = serde_json::from_value(value.clone()).ok()?;
        if !config.rules.iter().any(|rule| {
            rule.kind == ToolKind::Reverse && rule.enabled && rule.port == network::PORT
        }) {
            value["port"] = network::PORT.into();
        }
    }
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod proxy_config_tests {
    use super::*;

    #[test]
    fn migrates_the_old_default_and_preserves_saved_bindings() {
        let default = ToolConfig::default();
        assert_eq!(default.listen_address(), "0.0.0.0:8888".parse().unwrap());
        let old_default = decode_tool_config(br#"{"port":9090}"#).unwrap();
        assert_eq!(old_default.listen_address(), default.listen_address());
        let previous_custom_port = decode_tool_config(br#"{"port":8123}"#).unwrap();
        assert_eq!(previous_custom_port.port, 8123);
        let explicit_binding =
            decode_tool_config(br#"{"port":9090,"bindAddress":"127.0.0.1"}"#).unwrap();
        assert_eq!(
            explicit_binding.listen_address(),
            "127.0.0.1:9090".parse().unwrap()
        );
    }
}

fn write_tools(data: &Path, config: &ToolConfig) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("调试工具配置超过 8 MB。".into());
    }
    write_data_file(data, TOOL_CONFIG_FILE, &bytes).map_err(|error| error.to_string())
}

fn write_data_file(data: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    fs::create_dir_all(data)?;
    let mut temporary = tempfile::NamedTempFile::new_in(data)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(data.join(name))?;
    Ok(())
}

fn configured_tools(state: &Desktop) -> ToolConfig {
    let mut config = state.network.tools().config.clone();
    config.cache_disabled = state.network.disable_cache.load(Ordering::Acquire);
    config
}

#[tauri::command]
fn tool_config(state: State<'_, Desktop>) -> ToolConfig {
    configured_tools(&state)
}

#[tauri::command]
async fn save_tool_config(
    state: State<'_, Desktop>,
    mut config: ToolConfig,
    importing: Option<bool>,
) -> Result<ProxyInfo, String> {
    let _settings = state.tool_lock.lock().await;
    if !importing.unwrap_or(false) {
        config.upstream.clear();
        config.external_proxy = configured_tools(&state).external_proxy;
    }
    apply_tool_config(&state, config).await
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExternalStatus {
    settings: ExternalProxy,
    password_required: bool,
    passwords_required: Vec<ProxyProtocol>,
    pac_supported: bool,
}

#[tauri::command]
fn external_proxy_status(state: State<'_, Desktop>) -> ExternalStatus {
    external_status(&state)
}

fn external_status(state: &Desktop) -> ExternalStatus {
    let tools = state.network.tools();
    let passwords_required = tools.external_passwords_required();
    ExternalStatus {
        settings: tools.config.external_proxy.clone(),
        password_required: !passwords_required.is_empty(),
        passwords_required,
        pac_supported: cfg!(target_os = "macos"),
    }
}

#[tauri::command]
async fn save_external_proxy(
    app: AppHandle,
    state: State<'_, Desktop>,
    settings: ExternalProxy,
    passwords: BTreeMap<ProxyProtocol, String>,
) -> Result<ExternalStatus, String> {
    let _settings = state.tool_lock.lock().await;
    let mut config = configured_tools(&state);
    config.external_proxy = settings;
    apply_tool_config_with_password(&state, config, passwords, true).await?;
    let status = external_status(&state);
    let _ = app.emit_to("main", "relay-external-state", &status);
    Ok(status)
}

#[tauri::command]
async fn save_proxy_settings(
    state: State<'_, Desktop>,
    bind_address: Ipv4Addr,
    port: u16,
) -> Result<ProxyInfo, String> {
    let _settings = state.tool_lock.lock().await;
    let mut config = configured_tools(&state);
    config.bind_address = bind_address;
    config.port = port;
    apply_tool_config(&state, config).await
}

async fn prepare_proxy_config(
    state: &Desktop,
    server: &mut Option<Server>,
    config: &ToolConfig,
) -> Result<Option<Server>, String> {
    let next_address = config.listen_address();
    let old_address = state.network.tools().config.listen_address();
    let restart = state.proxy_enabled.load(Ordering::Acquire) && next_address != old_address;
    let move_system_proxy = restart && state.system_proxy.owns_address(&state.data, old_address)?;
    let mut replaced = None;
    if restart
        && server
            .as_ref()
            .is_some_and(|live| live.address.port() == config.port && !live.finished())
    {
        if let Some(previous) = server.take() {
            replaced = Some(previous.address);
            previous.shutdown().await;
        }
    }
    let result = async {
        let next = if restart {
            Some(launch_proxy(state, next_address).await?)
        } else {
            None
        };
        let applied = async {
            if move_system_proxy {
                sync_system_proxy(state, Some(next_address)).await?;
            }
            write_tools(&state.data, config)
        }
        .await;
        if let Err(error) = applied {
            if move_system_proxy
                && state
                    .system_proxy
                    .owns_address(&state.data, next_address)
                    .unwrap_or(false)
            {
                let _ = sync_system_proxy(state, Some(old_address)).await;
            }
            if let Some(next) = next {
                next.shutdown().await;
            }
            return Err(error);
        }
        Ok(next)
    }
    .await;
    if result.is_err() {
        if let Some(address) = replaced {
            match launch_proxy(state, address).await {
                Ok(restored) => *server = Some(restored),
                Err(error) => {
                    state.network.capturing.store(false, Ordering::Release);
                    set_proxy_error(state, Some(error));
                }
            }
        }
    }
    result
}

async fn apply_tool_config(state: &Desktop, config: ToolConfig) -> Result<ProxyInfo, String> {
    apply_tool_config_with_password(state, config, BTreeMap::new(), false).await
}

async fn apply_tool_config_with_password(
    state: &Desktop,
    config: ToolConfig,
    passwords: BTreeMap<ProxyProtocol, String>,
    require_password: bool,
) -> Result<ProxyInfo, String> {
    let mut tools = RuntimeTools::new(config)?;
    tools.set_proxy_passwords(&state.network.tools(), passwords)?;
    let external_enabled = tools.config.external_proxy.enabled;
    if require_password
        && external_enabled
        && !tools.config.external_proxy.pac_enabled
        && !tools.external_passwords_required().is_empty()
    {
        return Err("请填写本次运行的外部代理密码。".into());
    }
    let hosts = Shared::validate_hosts(&tools.config.https_hosts)?;
    let mut reverse = state.reverse.lock().await;
    let ports: Vec<_> = tools
        .rules(ToolKind::Reverse)
        .map(|rule| rule.port)
        .collect();
    let mut additions = HashMap::new();
    for &port in &ports {
        if !reverse.contains_key(&port) {
            additions.insert(
                port,
                ReverseServer::open(state.network.clone(), port).await?,
            );
        }
    }
    let mut server = state.server.lock().await;
    let next_server = prepare_proxy_config(state, &mut server, &tools.config).await?;
    let disabled = tools.config.cache_disabled;
    state
        .network
        .disable_cache
        .store(disabled, Ordering::Release);
    state.network.replace_hosts(hosts);
    state.network.set_tools(tools);
    let _ = state.cache_menu.set_checked(disabled);
    let _ = state.external_menu.set_checked(external_enabled);
    if let Some(next) = next_server {
        if let Some(previous) = server.replace(next) {
            previous.shutdown().await;
        }
        state.network.capturing.store(true, Ordering::Release);
        set_proxy_error(state, None);
    }
    reverse.retain(|port, _| ports.contains(port));
    reverse.extend(additions);
    drop(server);
    Ok(info(state).await)
}

#[tauri::command]
fn resolve_breakpoint(
    state: State<'_, Desktop>,
    id: u64,
    decision: Decision,
) -> Result<(), String> {
    state.network.resume(id, decision)
}

#[tauri::command]
fn protobuf_types(encoded: String) -> Result<Vec<String>, String> {
    let pool = tooling::schema(&encoded)?;
    let mut messages: Vec<_> = pool
        .all_messages()
        .map(|descriptor| descriptor.full_name().to_owned())
        .collect();
    messages.sort();
    Ok(messages)
}

#[tauri::command]
async fn pick_tool_file(app: AppHandle, target: String) -> Result<Option<String>, String> {
    let picker = app.dialog().file();
    let location = match target.as_str() {
        "firefox" => picker
            .set_title("选择 Firefox 配置文件夹")
            .blocking_pick_folder(),
        "java" => picker.set_title("选择 Java 信任库").blocking_pick_file(),
        "local" => picker.set_title("选择本地映射文件").blocking_pick_file(),
        "local-directory" => picker.set_title("选择本地映射目录").blocking_pick_folder(),
        _ => return Err("无法打开该类型的文件选择器。".into()),
    };
    location
        .map(|location| {
            location
                .into_path()
                .map_err(|error| error.to_string())
                .map(|path| path.to_string_lossy().into_owned())
        })
        .transpose()
}

#[tauri::command]
fn test_local_mapping(rule: Rule, url: String, method: String) -> Result<bool, String> {
    let uri = tooling::http_uri(&url)?;
    let method = method.parse().map_err(|_| "请输入有效的 HTTP 方法。")?;
    Ok(match local_mapping::Matcher::compile(&rule)? {
        Some(matcher) => matcher.matched(&method, &uri).is_some(),
        None => rule.matches(&uri),
    })
}

#[tauri::command]
async fn install_root_certificate(
    state: State<'_, Desktop>,
    target: String,
    location: Option<PathBuf>,
    password: Option<String>,
) -> Result<(), String> {
    let _settings = state.tool_lock.lock().await;
    let authority = Authority::load(&state.data)?;
    tokio::task::spawn_blocking(move || {
        certificate::install(
            &authority,
            &target,
            location.as_deref(),
            password.as_deref(),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn open_root_in_keychain(state: State<'_, Desktop>) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let _settings = state.tool_lock.lock().await;
        let data = state.data.clone();
        tokio::task::spawn_blocking(move || {
            certificate::open_system_certificate(&Authority::load(&data)?, &data)
        })
        .await
        .map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = state;
        Err("钥匙串访问仅适用于 macOS。".into())
    }
}

#[tauri::command]
async fn change_root_certificate(
    state: State<'_, Desktop>,
    certificate_pem: Option<String>,
    key_pem: Option<String>,
) -> Result<ProxyInfo, String> {
    let imported = match (certificate_pem, key_pem) {
        (Some(certificate), Some(key))
            if certificate.len() <= 64 * 1024 && key.len() <= 64 * 1024 =>
        {
            Some((certificate, key))
        }
        (None, None) => None,
        _ => return Err("请选择匹配的 PEM 根证书和私钥文件。".into()),
    };
    let _settings = state.tool_lock.lock().await;
    let mut share = state.certificate_share.lock().await;
    let previous = Authority::load(&state.data)?;
    if imported.is_none() {
        tokio::task::spawn_blocking(move || certificate::remove_system(&previous))
            .await
            .map_err(|error| error.to_string())??;
    }
    let replacement = Authority::replace(&state.data, imported)?;
    share.take();
    state.network.set_certificate_download(None);
    let mut server = state.server.lock().await;
    if let Some(previous) = server.take() {
        let was_capturing = state.network.capturing.load(Ordering::Acquire);
        let address = previous.address;
        previous.shutdown().await;
        *server = Some(network::launch(state.network.clone(), replacement, address).await?);
        state
            .network
            .capturing
            .store(was_capturing, Ordering::Release);
    }
    drop(server);
    Ok(info(&state).await)
}

#[tauri::command]
async fn sync_root_certificate_name(
    state: State<'_, Desktop>,
    change: RootNameChange,
) -> Result<ProxyInfo, String> {
    let _settings = state.tool_lock.lock().await;
    let mut share = state.certificate_share.lock().await;
    let previous = Authority::load(&state.data)?;
    let Some(replacement) = previous.for_name_change(&state.data, change)? else {
        return Ok(info(&state).await);
    };
    let mut server = state.server.lock().await;
    replacement.save(&state.data)?;
    if let Some(active) = server.take() {
        let address = active.address;
        let was_capturing = state.network.capturing.load(Ordering::Acquire);
        active.shutdown().await;
        match network::launch(state.network.clone(), replacement, address).await {
            Ok(next) => *server = Some(next),
            Err(error) => {
                let recovery = async {
                    previous.save(&state.data)?;
                    network::launch(state.network.clone(), previous, address).await
                }
                .await;
                return match recovery {
                    Ok(restored) => {
                        *server = Some(restored);
                        state
                            .network
                            .capturing
                            .store(was_capturing, Ordering::Release);
                        Err(format!("证书切换失败，已恢复原证书：{error}"))
                    }
                    Err(recovery_error) => {
                        let message =
                            format!("证书切换失败：{error}。恢复代理失败：{recovery_error}");
                        set_proxy_error(&state, Some(message.clone()));
                        Err(message)
                    }
                };
            }
        }
        state
            .network
            .capturing
            .store(was_capturing, Ordering::Release);
        set_proxy_error(&state, None);
    }
    share.take();
    state.network.set_certificate_download(None);
    drop(server);
    Ok(info(&state).await)
}

#[tauri::command]
fn clear_captures(state: State<'_, Desktop>) -> u64 {
    state.network.clear_captures()
}

#[tauri::command]
async fn capture_body_page(
    state: State<'_, Desktop>,
    id: u64,
    section: captured_body::Section,
    offset: u64,
) -> Result<captured_body::BodyPage, String> {
    let network = Arc::clone(&state.network);
    tokio::task::spawn_blocking(move || network.body_page(id, section, offset))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn search_response_bodies(
    state: State<'_, Desktop>,
    ids: Vec<u64>,
    keyword: String,
) -> Result<Vec<u64>, String> {
    let network = Arc::clone(&state.network);
    tokio::task::spawn_blocking(move || network.matching_response_bodies(&ids, &keyword))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
fn discard_captures(state: State<'_, Desktop>, ids: Vec<u64>) {
    state.network.discard_captures(&ids);
}

#[tauri::command]
fn network_snapshot(state: State<'_, Desktop>) -> network::NetworkSnapshot {
    state.network.snapshot()
}

#[tauri::command]
fn certificate_interfaces() -> Result<Vec<Interface>, String> {
    mobile_certificate::interfaces()
}

#[tauri::command]
async fn start_certificate_share(
    state: State<'_, Desktop>,
    address: Ipv4Addr,
    platform: Platform,
) -> Result<ShareInfo, String> {
    let mut active = state.certificate_share.lock().await;
    let certificate = Authority::load(&state.data)?.public_der()?;
    let share = CertificateShare::start(address, platform, certificate).await?;
    let info = share.info.clone();
    state
        .network
        .set_certificate_download(Some(share.download.clone()));
    *active = Some(share);
    Ok(info)
}

#[tauri::command]
async fn stop_certificate_share(state: State<'_, Desktop>, url: String) -> Result<(), String> {
    let mut active = state.certificate_share.lock().await;
    if active.as_ref().is_some_and(|share| share.info.url == url) {
        state.network.set_certificate_download(None);
        active.take();
    }
    Ok(())
}

#[tauri::command]
async fn send_request(state: State<'_, Desktop>, request: ApiRequest) -> Result<Capture, String> {
    network::send(&state.network, &state.client, request).await
}

#[tauri::command]
async fn export_certificate(app: AppHandle, state: State<'_, Desktop>) -> Result<bool, String> {
    let bytes = Authority::load(&state.data)?.public_der()?;
    let location = app
        .dialog()
        .file()
        .set_title("导出 Hopxy 根证书")
        .add_filter("X.509 证书", &["cer"])
        .set_file_name(CERTIFICATE_NAME)
        .blocking_save_file();
    let Some(location) = location else {
        return Ok(false);
    };
    let path = location.into_path().map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())?;
    Ok(true)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum CaptureExportFormat {
    Har,
    Json,
    Txt,
}

#[tauri::command]
async fn export_capture(
    app: AppHandle,
    id: u64,
    format: CaptureExportFormat,
    content: String,
) -> Result<bool, String> {
    if content.len() > 8 * 1024 * 1024 {
        return Err("导出内容超过 8 MB。".into());
    }
    let (extension, label) = match format {
        CaptureExportFormat::Har => ("har", "HAR 文件"),
        CaptureExportFormat::Json => ("json", "JSON 文件"),
        CaptureExportFormat::Txt => ("txt", "文本文件"),
    };
    let location = app
        .dialog()
        .file()
        .set_title("导出捕获请求")
        .add_filter(label, &[extension])
        .set_file_name(format!("relay-request-{id}.{extension}"))
        .blocking_save_file();
    let Some(location) = location else {
        return Ok(false);
    };
    let path = location.into_path().map_err(|error| error.to_string())?;
    fs::write(path, content).map_err(|error| error.to_string())?;
    Ok(true)
}

#[derive(Clone, Serialize)]
struct CaptureEvent<'a> {
    capture: &'a Capture,
    generation: u64,
}

#[derive(Clone, Serialize)]
struct BreakpointEvent {
    id: u64,
    breakpoint: Option<Breakpoint>,
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data = app.path().app_data_dir()?;
            let tools = fs::read(data.join(TOOL_CONFIG_FILE))
                .ok()
                .and_then(|bytes| decode_tool_config(&bytes))
                .and_then(|config| RuntimeTools::new(config).ok())
                .unwrap_or_else(|| {
                    RuntimeTools::new(ToolConfig::default()).expect("default tool configuration")
                });
            let disabled = tools.config.cache_disabled;
            let disable_cache = CheckMenuItem::with_id(
                app,
                "disable-cache",
                "停用缓存",
                true,
                disabled,
                None::<&str>,
            )?;
            let external_menu = CheckMenuItem::with_id(
                app,
                "toggle-external-proxy",
                "使用外部代理",
                true,
                tools.config.external_proxy.enabled,
                Some("CmdOrCtrl+Alt+E"),
            )?;
            let handle = app.handle().clone();
            let breakpoint_handle = handle.clone();
            let network = Shared::new(move |capture, generation| {
                let _ = handle.emit_to(
                    "main",
                    "relay-capture",
                    CaptureEvent {
                        capture: &capture,
                        generation,
                    },
                );
            })
            .with_breakpoints(move |breakpoint, id| {
                let _ = breakpoint_handle.emit_to(
                    "main",
                    "relay-breakpoint",
                    BreakpointEvent { id, breakpoint },
                );
            });
            network.disable_cache.store(disabled, Ordering::Release);
            let _ = network.set_hosts(tools.config.https_hosts.clone());
            network.set_tools(tools);
            app.manage(Desktop {
                network: Arc::new(network),
                server: Mutex::new(None),
                mcp: Mutex::new(mcp::Service::load(&data)),
                proxy_enabled: AtomicBool::new(true),
                proxy_error: RwLock::new(None),
                system_proxy: Arc::new(system_proxy::Manager::default()),
                system_proxy_error: RwLock::new(None),
                exit_pending: AtomicBool::new(false),
                exit_ready: AtomicBool::new(false),
                certificate_share: Mutex::new(None),
                client: network::api_client()?,
                data,
                tool_lock: Mutex::new(()),
                reverse: Mutex::new(HashMap::new()),
                cache_menu: disable_cache.clone(),
                external_menu: external_menu.clone(),
            });
            let state = app.state::<Desktop>();
            if let Err(error) = tauri::async_runtime::block_on(set_proxy_running(&state, true)) {
                eprintln!("Hopxy proxy could not start: {error}");
            }
            tauri::async_runtime::block_on(async {
                state
                    .mcp
                    .lock()
                    .await
                    .restore(
                        state.network.clone(),
                        mcp_draft_sender(app.handle().clone()),
                    )
                    .await;
            });
            let restored = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = restored.state::<Desktop>();
                let _settings = state.tool_lock.lock().await;
                let tools = state.network.tools();
                let mut active = state.reverse.lock().await;
                for rule in tools.rules(ToolKind::Reverse) {
                    match ReverseServer::open(state.network.clone(), rule.port).await {
                        Ok(server) => {
                            active.insert(rule.port, server);
                        }
                        Err(error) => {
                            let _ = restored.emit_to("main", "relay-tool-error", error);
                        }
                    }
                }
            });

            let about = AboutMetadata {
                name: Some("Hopxy".into()),
                version: Some(app.package_info().version.to_string()),
                icon: app.default_window_icon().cloned(),
                ..Default::default()
            };
            let menu = MenuBuilder::new(app);
            #[cfg(target_os = "macos")]
            let menu = menu.item(
                &SubmenuBuilder::new(app, "Hopxy")
                    .about_with_text("关于 Hopxy", Some(about.clone()))
                    .text("appearance", "界面配色…")
                    .separator()
                    .services_with_text("服务")
                    .separator()
                    .hide_with_text("隐藏 Hopxy")
                    .hide_others_with_text("隐藏其他应用")
                    .show_all_with_text("显示全部")
                    .separator()
                    .quit_with_text("退出 Hopxy")
                    .build()?,
            );
            let menu = menu.items(&[
                &SubmenuBuilder::new(app, "编辑")
                    .undo_with_text("撤销")
                    .redo_with_text("重做")
                    .separator()
                    .cut_with_text("剪切")
                    .copy_with_text("复制")
                    .paste_with_text("粘贴")
                    .select_all_with_text("全选")
                    .build()?,
                &SubmenuBuilder::new(app, "抓包")
                    .text("toggle-capture", "启动或暂停代理")
                    .text("clear-capture", "清空流量")
                    .item(
                        &MenuItemBuilder::with_id("find-traffic", "高级筛选")
                            .accelerator("CmdOrCtrl+F")
                            .build(app)?,
                    )
                    .build()?,
                &SubmenuBuilder::new(app, "工具")
                    .text("https-hosts", "SSL 代理列表…")
                    .text("new-request", "撰写请求…")
                    .separator()
                    .text("tool-breakpoint", "断点…")
                    .text("tool-local", "本地映射…")
                    .text("tool-remote", "远程映射…")
                    .text("tool-block", "阻止列表…")
                    .text("tool-allow", "允许列表…")
                    .item(&disable_cache)
                    .separator()
                    .text("tool-protobuf", "Protobuf…")
                    .text("tool-network", "网络状况…")
                    .separator()
                    .text("tool-previewers", "自定义预览标签…")
                    .text("tool-columns", "自定义列…")
                    .text("tool-toolbar", "自定义工具栏…")
                    .separator()
                    .text("tool-enabled", "启用／禁用工具…")
                    .text("tool-import", "导入／导出设置…")
                    .text("tool-mcp", "MCP 服务…")
                    .item(
                        &SubmenuBuilder::new(app, "代理设置")
                            .text("tool-proxy", "监听设置…")
                            .separator()
                            .item(&external_menu)
                            .text("tool-external", "外部代理设置…")
                            .build()?,
                    )
                    .separator()
                    .text("tool-reverse", "反向代理…")
                    .text("tool-dns", "DNS 映射…")
                    .build()?,
                &SubmenuBuilder::new(app, "证书")
                    .text("install-certificate", "在本机安装根证书…")
                    .text("mobile-ios", "在 iOS 上安装根证书…")
                    .text("mobile-android", "在 Android 上安装根证书…")
                    .separator()
                    .text("cert-java", "在 Java VM 上安装证书…")
                    .text("cert-simulator", "安装开发证书（iOS 模拟器）…")
                    .text("cert-firefox", "在 Firefox 中安装证书…")
                    .separator()
                    .text("cert-custom", "添加自定义证书…")
                    .text("export-certificate", "导出根证书…")
                    .text("cert-sync", "同步 Hopxy 根证书名称…")
                    .text("cert-restore", "恢复旧版根证书…")
                    .text("cert-reset", "重置 Hopxy 根证书…")
                    .build()?,
                &SubmenuBuilder::new(app, "窗口")
                    .minimize_with_text("最小化")
                    .maximize_with_text("缩放")
                    .close_window_with_text("关闭窗口")
                    .build()?,
            ]);
            #[cfg(not(target_os = "macos"))]
            let menu = menu.item(
                &SubmenuBuilder::new(app, "帮助")
                    .about_with_text("关于 Hopxy", Some(about))
                    .build()?,
            );
            app.set_menu(menu.build()?)?;
            app.on_menu_event(move |app, event| {
                let action = event.id().as_ref();
                if action == "toggle-external-proxy" {
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let state = handle.state::<Desktop>();
                        let _settings = state.tool_lock.lock().await;
                        let status = external_status(&state);
                        let enabling = !status.settings.enabled;
                        if enabling
                            && (!status.settings.configured()
                                || (!status.settings.pac_enabled && status.password_required))
                        {
                            let _ = state.external_menu.set_checked(false);
                            let _ = handle.emit_to("main", "relay-action", "tool-external-enable");
                            return;
                        }
                        let mut config = configured_tools(&state);
                        config.external_proxy.enabled = enabling;
                        match apply_tool_config(&state, config).await {
                            Ok(_) => {
                                let _ = handle.emit_to(
                                    "main",
                                    "relay-external-state",
                                    external_status(&state),
                                );
                            }
                            Err(error) => {
                                let _ = state.external_menu.set_checked(status.settings.enabled);
                                let _ = handle.emit_to("main", "relay-tool-error", error);
                            }
                        }
                    });
                    return;
                }
                if action == "disable-cache" {
                    if let Ok(disabled) = disable_cache.is_checked() {
                        app.state::<Desktop>()
                            .network
                            .disable_cache
                            .store(disabled, Ordering::Release);
                        let _ = app.emit_to(
                            "main",
                            "relay-action",
                            if disabled {
                                "cache-disabled"
                            } else {
                                "cache-enabled"
                            },
                        );
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let state = handle.state::<Desktop>();
                            let _settings = state.tool_lock.lock().await;
                            if let Err(error) = write_tools(&state.data, &configured_tools(&state))
                            {
                                let _ = handle.emit_to("main", "relay-tool-error", error);
                            }
                        });
                    }
                    return;
                }
                if action.starts_with("tool-")
                    || action.starts_with("cert-")
                    || matches!(
                        action,
                        "toggle-capture"
                            | "clear-capture"
                            | "find-traffic"
                            | "appearance"
                            | "install-certificate"
                            | "export-certificate"
                            | "https-hosts"
                            | "mobile-ios"
                            | "mobile-android"
                            | "new-request"
                            | "open-rules"
                    )
                {
                    let _ = app.emit_to("main", "relay-action", action);
                }
            });
            #[cfg(debug_assertions)]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            proxy_info,
            mcp_info,
            set_mcp,
            set_capture,
            set_system_proxy,
            clear_captures,
            capture_body_page,
            search_response_bodies,
            discard_captures,
            send_request,
            export_certificate,
            export_capture,
            network_snapshot,
            certificate_interfaces,
            start_certificate_share,
            stop_certificate_share,
            tool_config,
            save_tool_config,
            save_proxy_settings,
            external_proxy_status,
            save_external_proxy,
            resolve_breakpoint,
            protobuf_types,
            pick_tool_file,
            test_local_mapping,
            install_root_certificate,
            open_root_in_keychain,
            change_root_certificate,
            sync_root_certificate_name,
        ])
        .build(tauri::generate_context!())
        .expect("failed to launch Hopxy")
        .run(|app, event| match event {
            tauri::RunEvent::Ready if cfg!(target_os = "macos") => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let state = app.state::<Desktop>();
                    let _ = app.emit_to("main", "relay-proxy-info", info(&state).await);
                });
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::CloseRequested { api, .. },
                ..
            } if cfg!(target_os = "macos") && label == "main" => {
                if !app.state::<Desktop>().exit_ready.load(Ordering::Acquire) {
                    api.prevent_close();
                    finish_macos_exit(app, 0);
                }
            }
            tauri::RunEvent::ExitRequested { api, code, .. } if cfg!(target_os = "macos") => {
                if !app.state::<Desktop>().exit_ready.load(Ordering::Acquire) {
                    api.prevent_exit();
                    finish_macos_exit(app, code.unwrap_or(0));
                }
            }
            _ => {}
        });
}
