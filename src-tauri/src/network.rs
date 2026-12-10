use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    convert::Infallible,
    fs::File,
    future::Future,
    io::Write,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use http_body::{Body as HttpBody, Frame, SizeHint};
use http_body_util::BodyExt;
use hudsucker::{
    certificate_authority::CertificateAuthority,
    hyper::{
        http::{header, uri::Authority as HostAuthority, HeaderMap, HeaderValue},
        server::conn::http1,
        service::service_fn,
        Method, Request, Response, StatusCode, Uri, Version,
    },
    hyper_util::{
        client::legacy::Client,
        rt::{TokioExecutor, TokioIo},
        server::conn::auto::Builder as ServerBuilder,
    },
    rustls::{crypto::aws_lc_rs, ClientConfig, RootCertStore},
    tokio_tungstenite::Connector,
    Body, HttpContext, HttpHandler, Proxy, RequestOrResponse,
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{self, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::JoinSet,
};

use crate::application::{self, Application, Lookup};
use crate::body_preview::{self, LIMIT as BODY_LIMIT};
use crate::captured_body::{self, BodyPage, CapturedBodies, Section};
use crate::certificate::{Authority, LocalAuthority};
use crate::external_proxy::{ConnectMode, ProxyStream, Route, ServerIp};
use crate::local_mapping;
use crate::mcp::{MockProxyResponse, MockService};
use crate::mobile_certificate::CertificateDownload;
use crate::tooling::{self, Breakpoint, Decision, RuntimeTools, ToolConfig, ToolKind};

pub const PORT: u16 = 8888;
pub const CAPTURE_HISTORY_LIMIT: usize = 500;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    id: u64,
    url: String,
    host: String,
    client: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    server_ip: Option<IpAddr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application: Option<Application>,
    path: String,
    method: String,
    protocol: &'static str,
    scheme: &'static str,
    version: &'static str,
    status: u16,
    status_reason: String,
    at: u64,
    total: u64,
    header_ms: u64,
    bytes: usize,
    request_bytes: usize,
    interrupted: bool,
    headers: Vec<(String, String)>,
    request_body: String,
    request_body_note: String,
    request_body_stored: bool,
    body: String,
    body_note: String,
    response_headers: Vec<(String, String)>,
    rewritten: bool,
    request_protobuf: Option<String>,
    response_protobuf: Option<String>,
    response_raw: Option<String>,
    response_body_stored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_preview_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_preview_complete: Option<bool>,
    tunnel: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureSummary {
    id: u64,
    host: String,
    method: String,
    protocol: &'static str,
    status: Option<u16>,
    started_at_ms: u64,
    duration_ms: u64,
    headers_ms: u64,
    request_bytes: usize,
    response_bytes: usize,
    interrupted: bool,
    tunnel: bool,
}

struct CaptureRecord {
    summary: CaptureSummary,
    capture: Arc<Capture>,
}

#[derive(Clone, Serialize)]
pub struct ResponseBreakpoint {
    id: u64,
    url: String,
    method: String,
    status: u16,
}

struct BreakpointWaiter {
    sender: oneshot::Sender<Decision>,
    response: Option<ResponseBreakpoint>,
}

#[derive(Deserialize)]
pub struct ApiRequest {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    rewritten: bool,
}

pub struct Shared {
    pub capturing: AtomicBool,
    pub generation: AtomicU64,
    pub disable_cache: AtomicBool,
    uploaded: AtomicU64,
    downloaded: AtomicU64,
    peers: Mutex<HashMap<u16, ClientPeer>>,
    bodies: CapturedBodies,
    capture_history: Mutex<VecDeque<CaptureRecord>>,
    next_id: AtomicU64,
    hosts: RwLock<HashSet<String>>,
    tools: RwLock<Arc<RuntimeTools>>,
    mock_proxy: RwLock<Weak<MockService>>,
    certificate_download: RwLock<Option<CertificateDownload>>,
    waiters: Mutex<HashMap<u64, BreakpointWaiter>>,
    publish_breakpoint: Box<dyn Fn(Option<Breakpoint>, u64) + Send + Sync>,
    publish: Box<dyn Fn(Arc<Capture>, u64) + Send + Sync>,
}

#[derive(Serialize)]
pub struct NetworkSnapshot {
    uploaded: u64,
    downloaded: u64,
}

impl Shared {
    pub fn new(publish: impl Fn(Arc<Capture>, u64) + Send + Sync + 'static) -> Self {
        Self {
            capturing: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            disable_cache: AtomicBool::new(false),
            uploaded: AtomicU64::new(0),
            downloaded: AtomicU64::new(0),
            peers: Mutex::new(HashMap::new()),
            bodies: CapturedBodies::default(),
            capture_history: Mutex::new(VecDeque::new()),
            next_id: AtomicU64::new(1),
            hosts: RwLock::new(HashSet::new()),
            tools: RwLock::new(Arc::new(
                RuntimeTools::new(ToolConfig::default()).expect("default tool configuration"),
            )),
            mock_proxy: RwLock::new(Weak::new()),
            certificate_download: RwLock::new(None),
            waiters: Mutex::new(HashMap::new()),
            publish_breakpoint: Box::new(|_, _| {}),
            publish: Box::new(publish),
        }
    }

    pub fn snapshot(&self) -> NetworkSnapshot {
        NetworkSnapshot {
            uploaded: self.uploaded.load(Ordering::Relaxed),
            downloaded: self.downloaded.load(Ordering::Relaxed),
        }
    }

    pub fn clear_captures(&self) -> u64 {
        let mut history = self.capture_history.lock().expect("capture history lock");
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        history.clear();
        drop(history);
        self.bodies.retain_generation(generation);
        generation
    }

    pub fn body_page(&self, id: u64, section: Section, offset: u64) -> Result<BodyPage, String> {
        self.bodies.page(id, section, offset)
    }

    pub fn matching_response_bodies(&self, ids: &[u64], keyword: &str) -> Result<Vec<u64>, String> {
        self.bodies.matching_responses(ids, keyword)
    }

    pub fn capture_detail(&self, id: u64) -> Option<Arc<Capture>> {
        self.capture_history
            .lock()
            .expect("capture history lock")
            .iter()
            .find(|entry| entry.summary.id == id)
            .map(|entry| Arc::clone(&entry.capture))
    }

    pub fn capture_content_page(
        &self,
        id: u64,
        section: Section,
        offset: u64,
        limit: usize,
    ) -> Result<BodyPage, String> {
        let capture = self
            .capture_detail(id)
            .ok_or("此条抓包已从近期记录中移除。")?;
        let (stored, text, encoded, note) = match section {
            Section::Request => (
                capture.request_body_stored,
                capture.request_body.as_str(),
                None,
                &capture.request_body_note,
            ),
            Section::Response => (
                capture.response_body_stored,
                capture.response_raw.as_deref().unwrap_or(&capture.body),
                capture.response_preview_base64.as_deref(),
                &capture.body_note,
            ),
        };
        if stored {
            self.bodies.page_with_limit(id, section, offset, limit)
        } else if let Some(encoded) = encoded {
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|error| error.to_string())?;
            Ok(BodyPage::from_bytes(
                &bytes,
                offset,
                limit,
                note.clone(),
                true,
            ))
        } else {
            Ok(BodyPage::from_bytes(
                text.as_bytes(),
                offset,
                limit,
                note.clone(),
                false,
            ))
        }
    }

    pub fn discard_captures(&self, ids: &[u64]) {
        let removed: HashSet<_> = ids.iter().copied().collect();
        self.capture_history
            .lock()
            .expect("capture history lock")
            .retain(|entry| !removed.contains(&entry.summary.id));
        self.bodies.discard_many(ids);
    }

    pub fn recent_captures(
        &self,
        host: Option<&str>,
        status: Option<u16>,
        limit: usize,
    ) -> Vec<CaptureSummary> {
        let host = host.map(normalize_host);
        self.capture_history
            .lock()
            .expect("capture history lock")
            .iter()
            .rev()
            .map(|entry| &entry.summary)
            .filter(|entry| {
                host.as_ref().is_none_or(|host| entry.host == *host)
                    && status.is_none_or(|status| entry.status == Some(status))
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn set_certificate_download(&self, download: Option<CertificateDownload>) {
        *self
            .certificate_download
            .write()
            .expect("certificate download lock") = download;
    }

    pub fn with_breakpoints(
        mut self,
        publish: impl Fn(Option<Breakpoint>, u64) + Send + Sync + 'static,
    ) -> Self {
        self.publish_breakpoint = Box::new(publish);
        self
    }

    pub fn tools(&self) -> Arc<RuntimeTools> {
        Arc::clone(&self.tools.read().expect("tool settings lock"))
    }

    pub fn set_tools(&self, tools: RuntimeTools) {
        *self.tools.write().expect("tool settings lock") = Arc::new(tools);
    }

    pub(crate) fn attach_mock_proxy(&self, service: Weak<MockService>) {
        *self.mock_proxy.write().expect("mock proxy lock") = service;
    }

    pub(crate) fn detach_mock_proxy(&self, service: &Weak<MockService>) {
        let mut active = self.mock_proxy.write().expect("mock proxy lock");
        if Weak::ptr_eq(&active, service) {
            *active = Weak::new();
        }
    }

    fn mock_proxy_response(&self, request: &Request<Body>) -> Option<MockProxyResponse> {
        let service = self.mock_proxy.read().expect("mock proxy lock").upgrade()?;
        service.proxy_response(request)
    }

    pub fn resume(&self, id: u64, decision: Decision) -> Result<(), String> {
        decision.validate()?;
        let waiter = self
            .waiters
            .lock()
            .expect("breakpoint lock")
            .remove(&id)
            .ok_or("断点已继续或已超时。")?;
        waiter
            .sender
            .send(decision)
            .map_err(|_| "断点对应的连接已关闭。".into())
    }

    pub fn response_breakpoints(&self) -> Vec<ResponseBreakpoint> {
        let mut responses: Vec<_> = self
            .waiters
            .lock()
            .expect("breakpoint lock")
            .values()
            .filter_map(|waiter| waiter.response.clone())
            .collect();
        responses.sort_unstable_by_key(|response| response.id);
        responses
    }

    pub fn continue_response_breakpoint(&self, id: u64) -> bool {
        let waiter = {
            let mut waiters = self.waiters.lock().expect("breakpoint lock");
            if waiters
                .get(&id)
                .is_none_or(|waiter| waiter.response.is_none())
            {
                return false;
            }
            waiters.remove(&id)
        };
        waiter.is_some_and(|waiter| waiter.sender.send(Decision::default()).is_ok())
    }

    async fn pause(&self, mut hit: Breakpoint) -> Decision {
        let (send, receive) = oneshot::channel();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let response = (hit.stage == "response").then(|| ResponseBreakpoint {
            id,
            url: hit.url.clone(),
            method: hit.method.clone(),
            status: hit.status,
        });
        {
            let mut waiters = self.waiters.lock().expect("breakpoint lock");
            if waiters.len() >= 16 {
                return Decision::default();
            }
            waiters.insert(
                id,
                BreakpointWaiter {
                    sender: send,
                    response,
                },
            );
        }
        let _pending = BreakpointWait { shared: self, id };
        hit.id = id;
        (self.publish_breakpoint)(Some(hit), id);
        tokio::time::timeout(Duration::from_secs(60), receive)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    fn client_peer(&self, upstream_peer: SocketAddr) -> ClientPeer {
        self.peers
            .lock()
            .expect("peer lock")
            .get(&upstream_peer.port())
            .cloned()
            .unwrap_or_else(|| ClientPeer {
                ip: upstream_peer.ip(),
                application: None,
            })
    }

    pub fn validate_hosts(values: &[String]) -> Result<HashSet<String>, String> {
        let mut hosts = HashSet::new();
        for value in values {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let (excluded, value) = value
                .strip_prefix('!')
                .map_or((false, value), |host| (true, host));
            let host = normalize_host(value);
            let is_ip = host.parse::<IpAddr>().is_ok();
            let domain = host.strip_prefix("*.").unwrap_or(&host);
            let is_domain = domain.len() <= 253
                && domain.split('.').all(|part| {
                    !part.is_empty()
                        && part.len() <= 63
                        && !part.starts_with('-')
                        && !part.ends_with('-')
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                });
            if (!is_ip && !is_domain) || (excluded && host.starts_with("*.")) {
                return Err(format!(
                    "请输入不含协议或端口的主机名、通配域名或 IP 地址：{value}"
                ));
            }
            hosts.insert(if excluded { format!("!{host}") } else { host });
        }
        Ok(hosts)
    }

    pub fn set_hosts(&self, values: Vec<String>) -> Result<(), String> {
        self.replace_hosts(Self::validate_hosts(&values)?);
        Ok(())
    }

    pub fn replace_hosts(&self, hosts: HashSet<String>) {
        *self.hosts.write().expect("HTTPS host list lock") = hosts;
    }

    fn allows_tls(&self, uri: &Uri) -> bool {
        uri.host().is_some_and(|host| self.allows_hostname(host))
    }

    fn allows_hostname(&self, host: &str) -> bool {
        let host = normalize_host(host);
        let rules = self.hosts.read().expect("HTTPS host list lock");
        !rules.contains(&format!("!{host}"))
            && (rules.contains(&host)
                || rules
                    .iter()
                    .filter_map(|rule| rule.strip_prefix('*'))
                    .any(|suffix| host.len() > suffix.len() && host.ends_with(suffix)))
    }

    fn should_inspect(&self, uri: &Uri, tools: &RuntimeTools) -> bool {
        self.allows_tls(uri)
            && (self.capturing.load(Ordering::Acquire)
                || self.disable_cache.load(Ordering::Acquire)
                || [
                    ToolKind::Local,
                    ToolKind::Remote,
                    ToolKind::Block,
                    ToolKind::Allow,
                    ToolKind::Network,
                ]
                .into_iter()
                .any(|kind| tools.rules(kind).next().is_some()))
    }

    fn publish(&self, capture: Capture, generation: u64) {
        let mut history = self.capture_history.lock().expect("capture history lock");
        if !self.capturing.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != generation
        {
            return;
        }
        if history.len() == CAPTURE_HISTORY_LIMIT {
            history.pop_front();
        }
        let capture = Arc::new(capture);
        history.push_back(CaptureRecord {
            summary: capture.summary(),
            capture: Arc::clone(&capture),
        });
        drop(history);
        (self.publish)(capture, generation);
    }
}

struct BreakpointWait<'a> {
    shared: &'a Shared,
    id: u64,
}

impl Drop for BreakpointWait<'_> {
    fn drop(&mut self) {
        self.shared
            .waiters
            .lock()
            .expect("breakpoint lock")
            .remove(&self.id);
        (self.shared.publish_breakpoint)(None, self.id);
    }
}

fn normalize_host(host: &str) -> String {
    host.trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

pub async fn launch(
    shared: Arc<Shared>,
    authority: Authority,
    address: SocketAddr,
) -> Result<Server, String> {
    let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    launch_with_roots(shared, authority, address, roots).await
}

#[derive(Clone)]
struct OutgoingConnector {
    shared: Arc<Shared>,
    tls: Arc<ClientConfig>,
    external: Option<(Arc<RuntimeTools>, Route)>,
}

type ProxyConnector = hyper_rustls::HttpsConnector<OutgoingConnector>;
type OutgoingClient = Client<ProxyConnector, Body>;

impl tower_service::Service<Uri> for OutgoingConnector {
    type Response = TokioIo<ProxyStream>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let connector = self.clone();
        Box::pin(async move {
            let host = uri.host().ok_or_else(|| io::Error::other("missing host"))?;
            let port = uri
                .port_u16()
                .unwrap_or(if uri.scheme_str() == Some("https") {
                    443
                } else {
                    80
                });
            let (tools, route) = match &connector.external {
                Some((tools, route)) => (tools.clone(), Some(route)),
                None => (connector.shared.tools(), None),
            };
            let mode = if route
                .is_some_and(|route| route.http_forwards(&uri, tools.dns(host).is_some()))
            {
                ConnectMode::HttpForward
            } else {
                ConnectMode::Tunnel
            };
            let stream = connect_endpoint(&tools, host, port, route, mode, &connector.tls).await?;
            Ok(TokioIo::new(stream))
        })
    }
}

async fn connect_endpoint(
    tools: &RuntimeTools,
    host: &str,
    port: u16,
    route: Option<&Route>,
    mode: ConnectMode,
    tls: &Arc<ClientConfig>,
) -> io::Result<ProxyStream> {
    let host = host.trim_matches(['[', ']']);
    let resolved = tools.dns(host);
    tokio::time::timeout(Duration::from_secs(12), async {
        if let Some(route) = route {
            let target = resolved.map(|ip| ip.to_string());
            return route
                .connect(target.as_deref().unwrap_or(host), port, mode, tls)
                .await;
        }
        let stream = match resolved {
            Some(ip) => TcpStream::connect(SocketAddr::new(ip, port)).await?,
            None => TcpStream::connect((host, port)).await?,
        };
        stream.set_nodelay(true)?;
        Ok(ProxyStream::direct(stream))
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "上游连接超时。"))?
}

fn tls_config(roots: RootCertStore) -> Result<ClientConfig, String> {
    Ok(
        ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

fn connector(
    shared: &Arc<Shared>,
    tls: &Arc<ClientConfig>,
    external: Option<(Arc<RuntimeTools>, Route)>,
    http1_only: bool,
) -> ProxyConnector {
    let inner = OutgoingConnector {
        shared: shared.clone(),
        tls: tls.clone(),
        external,
    };
    let builder = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config((**tls).clone())
        .https_or_http()
        .enable_http1();
    if http1_only {
        builder.wrap_connector(inner)
    } else {
        builder.enable_http2().wrap_connector(inner)
    }
}

async fn launch_with_roots(
    shared: Arc<Shared>,
    authority: Authority,
    address: SocketAddr,
    roots: RootCertStore,
) -> Result<Server, String> {
    let listener = TcpListener::bind(address)
        .await
        .map_err(|error| format!("无法在 {address} 监听：{error}"))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    // Meter the client-facing stream before the HTTP proxy decodes it, including raw tunnels.
    let internal = TcpListener::bind(loopback(0))
        .await
        .map_err(|error| error.to_string())?;
    let internal_address = internal.local_addr().map_err(|error| error.to_string())?;
    let (stop, stopped) = oneshot::channel();
    let (stop_internal, stopped_internal) = oneshot::channel();
    let ca = LocalAuthority::new(&authority)?;
    let tls = Arc::new(tls_config(roots)?);
    let proxy = Proxy::builder()
        .with_listener(internal)
        .with_ca(ca.clone())
        .with_http_connector(connector(&shared, &tls, None, false))
        .with_client(
            Client::builder(TokioExecutor::new())
                .pool_idle_timeout(Duration::from_secs(2))
                .to_owned(),
        )
        .with_websocket_connector(Connector::Rustls(tls.clone()))
        .with_http_handler(CaptureHandler {
            authority: Some(ca),
            ..CaptureHandler::new(shared.clone(), tls)
        })
        .with_graceful_shutdown(async {
            let _ = stopped_internal.await;
        })
        .build()
        .map_err(|error| error.to_string())?;
    let task = tokio::spawn(async move {
        let mut internal = std::pin::pin!(proxy.start());
        let finished = {
            let incoming = forward_connections(listener, internal_address, &shared);
            tokio::pin!(incoming);
            tokio::select! {
                _ = stopped => false,
                result = &mut internal => {
                    if let Err(error) = result {
                        eprintln!("Hopxy proxy stopped: {error}");
                    }
                    true
                }
                result = &mut incoming => {
                    if let Err(error) = result {
                        eprintln!("Hopxy proxy listener stopped: {error}");
                    }
                    false
                }
            }
        };
        if !finished {
            let _ = stop_internal.send(());
            let _ = tokio::time::timeout(Duration::from_secs(2), internal).await;
        }
    });
    Ok(Server {
        stop: Some(stop),
        address,
        task,
    })
}

async fn forward_connections(
    listener: TcpListener,
    internal: SocketAddr,
    shared: &Arc<Shared>,
) -> io::Result<()> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = connections.join_next(), if !connections.is_empty() => {}
            accepted = listener.accept(), if connections.len() < 256 => {
                let (socket, peer) = accepted?;
                let shared = Arc::clone(shared);
                connections.spawn(async move {
                    let upstream = TcpStream::connect(internal).await?;
                    socket.set_nodelay(true)?;
                    upstream.set_nodelay(true)?;
                    let port = upstream.local_addr()?.port();
                    let application = if shared.capturing.load(Ordering::Acquire) {
                        application::identify(socket.local_addr()?, peer)
                    } else {
                        None
                    };
                    let mut client = MeteredStream { socket, written: &shared.downloaded };
                    let mut proxy = MeteredStream { socket: upstream, written: &shared.uploaded };
                    let _peer = MeteredPeer::register(&shared, port, ClientPeer { ip: peer.ip(), application });
                    io::copy_bidirectional(&mut client, &mut proxy).await
                });
            }
        }
    }
}

#[derive(Clone)]
struct ClientPeer {
    ip: IpAddr,
    application: Option<Lookup>,
}

struct TunnelActivity {
    shared: Arc<Shared>,
    capture: Capture,
    peer: ClientPeer,
    visible_generation: Option<u64>,
}

impl TunnelActivity {
    fn on_client_bytes(&mut self) {
        let generation = self.shared.generation.load(Ordering::Acquire);
        if self.visible_generation == Some(generation)
            || !self.shared.capturing.load(Ordering::Acquire)
        {
            return;
        }
        self.visible_generation = Some(generation);
        let mut capture = self.capture.clone();
        capture.id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        capture.at = captured_at();
        capture.total = 0;
        capture.header_ms = 0;
        capture.body_note = "已有的 HTTPS 隧道在清空记录后再次传输数据。正文仍保持加密。".into();
        publish_client_capture(&self.shared, capture, generation, self.peer.clone());
    }
}

struct TunnelClient<T> {
    inner: T,
    activity: TunnelActivity,
}

impl<T: AsyncRead + Unpin> AsyncRead for TunnelClient<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buffer);
        if matches!(result, Poll::Ready(Ok(()))) && buffer.filled().len() > before {
            self.activity.on_client_bytes();
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for TunnelClient<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn publish_client_capture(
    shared: &Arc<Shared>,
    mut capture: Capture,
    generation: u64,
    peer: ClientPeer,
) {
    capture.client = peer.ip.to_string();
    let Some(mut application) = peer.application else {
        shared.publish(capture, generation);
        return;
    };
    if let Some(app) = application.borrow().as_deref() {
        capture.application = Some(app.clone());
        shared.publish(capture, generation);
        return;
    }
    // Only the capture event waits for identification. The client response is already free to proceed.
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_millis(80), application.changed()).await;
        capture.application = application.borrow().as_deref().cloned();
        shared.publish(capture, generation);
    });
}

struct MeteredPeer<'a> {
    shared: &'a Shared,
    port: u16,
}

impl<'a> MeteredPeer<'a> {
    fn register(shared: &'a Shared, port: u16, peer: ClientPeer) -> Self {
        shared.peers.lock().expect("peer lock").insert(port, peer);
        Self { shared, port }
    }
}

impl Drop for MeteredPeer<'_> {
    fn drop(&mut self) {
        self.shared
            .peers
            .lock()
            .expect("peer lock")
            .remove(&self.port);
    }
}

struct MeteredStream<'a> {
    socket: TcpStream,
    written: &'a AtomicU64,
}

impl AsyncRead for MeteredStream<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, buffer)
    }
}

impl AsyncWrite for MeteredStream<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(context, buffer);
        if let Poll::Ready(Ok(written)) = result {
            self.written.fetch_add(written as u64, Ordering::Relaxed);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}

pub struct Server {
    stop: Option<oneshot::Sender<()>>,
    pub address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    pub fn finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn shutdown(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = (&mut self.task).await;
    }
}

pub struct ReverseServer(tokio::task::JoinHandle<()>);

impl Drop for ReverseServer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ReverseServer {
    pub async fn open(shared: Arc<Shared>, port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind(loopback(port))
            .await
            .map_err(|error| format!("无法监听反向代理端口 {port}：{error}"))?;
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = Arc::new(tls_config(roots)?);
        let outgoing =
            Client::builder(TokioExecutor::new()).build(connector(&shared, &tls, None, false));
        Ok(Self(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    _ = connections.join_next(), if !connections.is_empty() => {},
                    accepted = listener.accept(), if connections.len() < 128 => {
                        let Ok((socket, peer)) = accepted else { return };
                        let shared = shared.clone();
                        let outgoing = outgoing.clone();
                        let tls = tls.clone();
                        connections.spawn(async move {
                            let service = service_fn(|request| {
                                let shared = shared.clone();
                                let outgoing = outgoing.clone();
                                let tls = tls.clone();
                                async move {
                                    Ok::<_, Infallible>(reverse_request(shared, tls, &outgoing, peer, port, request.map(Body::from)).await)
                                }
                            });
                            let _ = http1::Builder::new().serve_connection(TokioIo::new(socket), service).await;
                        });
                    }
                }
            }
        })))
    }
}

async fn reverse_request(
    shared: Arc<Shared>,
    tls: Arc<ClientConfig>,
    outgoing: &OutgoingClient,
    client_addr: SocketAddr,
    port: u16,
    mut request: Request<Body>,
) -> Response<Body> {
    if request.method() == Method::CONNECT || is_upgrade(request.headers()) {
        return tooling::reply(StatusCode::METHOD_NOT_ALLOWED, "反向代理接受 HTTP 请求。");
    }
    let tools = shared.tools();
    let Some(base) = tools
        .rules(ToolKind::Reverse)
        .find(|rule| rule.port == port)
        .and_then(|rule| tooling::http_uri(&rule.target).ok())
    else {
        return tooling::reply(StatusCode::SERVICE_UNAVAILABLE, "反向代理尚未启用。");
    };
    let path = request.uri().path();
    let prefix = base.path().trim_end_matches('/');
    let query = match (base.query(), request.uri().query()) {
        (Some(a), Some(b)) => format!("?{a}&{b}"),
        (Some(query), None) | (None, Some(query)) => format!("?{query}"),
        (None, None) => String::new(),
    };
    let Ok(uri) = Uri::builder()
        .scheme(base.scheme().unwrap().clone())
        .authority(base.authority().unwrap().clone())
        .path_and_query(format!("{prefix}{path}{query}"))
        .build()
    else {
        return tooling::reply(StatusCode::BAD_REQUEST, "反向代理请求地址无效。");
    };
    set_request_url(&mut request, uri);
    strip_hop_headers(request.headers_mut());
    let mut handler = CaptureHandler::new(shared, tls);
    match handler.request(client_addr, request).await {
        RequestOrResponse::Response(response) => response,
        RequestOrResponse::Request(request) => match outgoing.request(request).await {
            Ok(response) => {
                let mut response = response.map(Body::from);
                strip_hop_headers(response.headers_mut());
                handler.respond(response).await
            }
            Err(_) => handler.respond(bad_gateway()).await,
        },
    }
}

fn strip_hop_headers(headers: &mut HeaderMap) {
    let connection: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| header::HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for header in connection {
        headers.remove(header);
    }
    for header in [
        "connection",
        "proxy-connection",
        "proxy-authorization",
        "proxy-authenticate",
        "keep-alive",
        "transfer-encoding",
        "te",
        "trailer",
        "upgrade",
    ] {
        headers.remove(header);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

pub fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

#[derive(Default)]
struct Preview {
    prefix: Vec<u8>,
    length: usize,
    complete: bool,
    file: Option<File>,
    storage_error: Option<String>,
}

impl Preview {
    fn record(&mut self, bytes: &[u8]) {
        self.length = self.length.saturating_add(bytes.len());
        if self.length > BODY_LIMIT && self.storage_error.is_none() {
            if let Err(error) = self.write_to_disk(bytes) {
                self.file = None;
                self.storage_error = Some(error.to_string());
            }
        }
        let keep = bytes.len().min(BODY_LIMIT - self.prefix.len());
        self.prefix.extend_from_slice(&bytes[..keep]);
    }

    fn write_to_disk(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.file.is_none() {
            self.file = Some(captured_body::store_prefix(&self.prefix)?);
        }
        self.file
            .as_mut()
            .expect("body spool exists")
            .write_all(bytes)
    }

    fn store(
        &mut self,
        shared: &Shared,
        generation: u64,
        id: u64,
        section: Section,
        headers: &[(String, String)],
    ) -> Result<bool, String> {
        if let Some(error) = &self.storage_error {
            return Err(format!("无法保存完整正文：{error}"));
        }
        let file = match self.file.take() {
            Some(file) => file,
            None => captured_body::store_prefix(&self.prefix)
                .map_err(|error| format!("无法保存完整正文：{error}"))?,
        };
        Ok(shared.bodies.insert(
            id,
            section,
            generation,
            &shared.generation,
            file,
            headers,
            self.complete,
        ))
    }

    fn request_text(&self, headers: &[(String, String)]) -> (String, String) {
        if !self.prefix.is_empty() {
            if let Some((_, encoding)) = headers
                .iter()
                .find(|(key, value)| key == "content-encoding" && value != "identity")
            {
                return (String::new(), format!("已编码的正文（{encoding}）"));
            }
        }
        preview_text(&self.prefix, self.length > self.prefix.len(), self.complete)
    }
}

fn preview_text(bytes: &[u8], truncated: bool, complete: bool) -> (String, String) {
    let Ok(text) = std::str::from_utf8(&bytes[..valid_prefix(bytes)]) else {
        return (String::new(), "二进制正文".into());
    };
    if text.contains('\0') {
        return (String::new(), "二进制正文".into());
    }
    let note = if truncated {
        "正文预览已截断（上限 64 KB）"
    } else if !complete {
        "正文传输不完整"
    } else {
        ""
    };
    (text.into(), note.into())
}

fn valid_prefix(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => bytes.len(),
    }
}

type Completion = Box<dyn FnOnce(&mut Preview) + Send + Sync>;

struct Tap {
    inner: Body,
    preview: Arc<Mutex<Preview>>,
    finish: Option<Completion>,
}

impl Tap {
    fn complete(&mut self, success: bool) {
        let mut preview = self.preview.lock().expect("body preview lock");
        preview.complete = success;
        if let Some(finish) = self.finish.take() {
            finish(&mut preview);
        }
    }
}

impl HttpBody for Tap {
    type Data = Bytes;
    type Error = hudsucker::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let result = Pin::new(&mut self.inner).poll_frame(cx);
        match &result {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(bytes) = frame.data_ref() {
                    self.preview
                        .lock()
                        .expect("body preview lock")
                        .record(bytes);
                }
            }
            Poll::Ready(Some(Err(_))) => self.complete(false),
            Poll::Ready(None) => self.complete(true),
            _ => {}
        }
        result
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.complete(self.inner.is_end_stream());
    }
}

fn normalize_outgoing_request(request: &mut Request<Body>) {
    let headers = request.headers_mut();
    headers.remove(header::HOST);
    let mut cookies = headers.get_all(header::COOKIE).iter();
    if let Some(first) = cookies.next() {
        let mut joined = first.as_bytes().to_vec();
        for cookie in cookies {
            joined.extend_from_slice(b"; ");
            joined.extend_from_slice(cookie.as_bytes());
        }
        if let Ok(value) = HeaderValue::from_bytes(&joined) {
            headers.insert(header::COOKIE, value);
        }
    }
    *request.version_mut() = Version::HTTP_11;
}

fn external_error(error: &dyn std::error::Error) -> Response<Body> {
    tooling::reply(
        StatusCode::BAD_GATEWAY,
        &format!("外部代理连接失败：{error}"),
    )
}

struct TlsPreface {
    reader: BufReader<TokioIo<hudsucker::hyper::upgrade::Upgraded>>,
    bytes: Vec<u8>,
}

impl AsyncRead for TlsPreface {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        match Pin::new(&mut self.reader).poll_read(cx, buffer) {
            Poll::Ready(Ok(())) => {
                self.bytes.extend_from_slice(&buffer.filled()[before..]);
                if self.bytes.len() > 128 * 1024 {
                    return Poll::Ready(Err(io::Error::other("TLS ClientHello 超过大小限制。")));
                }
                Poll::Ready(Ok(()))
            }
            result => result,
        }
    }
}

impl AsyncWrite for TlsPreface {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.reader).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.reader).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.reader).poll_shutdown(cx)
    }
}

#[derive(Clone)]
struct CaptureHandler {
    shared: Arc<Shared>,
    tls: Arc<ClientConfig>,
    authority: Option<LocalAuthority>,
    pending: Option<Pending>,
    prevent_store: bool,
    rule_url: Option<Uri>,
    rule_method: Option<Method>,
    mock_response_breakpoint: bool,
    tools: Option<Arc<RuntimeTools>>,
    download: u32,
}

#[derive(Clone)]
struct Pending {
    capture: Capture,
    peer: ClientPeer,
    start: Instant,
    generation: u64,
    body: Arc<Mutex<Preview>>,
}

impl HttpHandler for CaptureHandler {
    async fn should_intercept_connect(
        &mut self,
        _ctx: &HttpContext,
        request: &Request<Body>,
    ) -> bool {
        self.shared
            .should_inspect(request.uri(), &self.shared.tools())
    }

    async fn should_intercept_tls(
        &mut self,
        _ctx: &HttpContext,
        hello: hudsucker::rustls::server::ClientHello<'_>,
    ) -> bool {
        hello
            .server_name()
            .is_none_or(|name| self.shared.allows_hostname(name))
    }

    async fn handle_request(
        &mut self,
        ctx: &HttpContext,
        request: Request<Body>,
    ) -> RequestOrResponse {
        self.request(ctx.client_addr, request).await
    }

    async fn handle_response(
        &mut self,
        _ctx: &HttpContext,
        response: Response<Body>,
    ) -> Response<Body> {
        self.respond(response).await
    }

    async fn handle_error(
        &mut self,
        _ctx: &HttpContext,
        _error: hudsucker::hyper_util::client::legacy::Error,
    ) -> Response<Body> {
        self.respond(bad_gateway()).await
    }
}

impl CaptureHandler {
    async fn serve_external_tunnel(
        self,
        client_addr: SocketAddr,
        authority: HostAuthority,
        tools: Arc<RuntimeTools>,
        route: Route,
        stream: TokioIo<hudsucker::hyper::upgrade::Upgraded>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut reader = BufReader::new(stream);
        let protocol = tokio::time::timeout(Duration::from_secs(12), reader.fill_buf())
            .await??
            .first()
            .copied();
        let mut preface = Vec::new();
        if protocol == Some(22) {
            let incoming = TlsPreface {
                reader,
                bytes: Vec::new(),
            };
            let acceptor = tokio_rustls::LazyConfigAcceptor::new(
                hudsucker::rustls::server::Acceptor::default(),
                incoming,
            );
            let hello = tokio::time::timeout(Duration::from_secs(12), acceptor).await??;
            let name = hello.client_hello().server_name().map(str::to_owned);
            if let Some(ca) = self.authority.as_ref().filter(|_| {
                name.as_deref()
                    .is_none_or(|name| self.shared.allows_hostname(name))
            }) {
                let name = name.and_then(|name| name.parse::<HostAuthority>().ok());
                let config = ca
                    .gen_server_config(name.as_ref().unwrap_or(&authority))
                    .await;
                let handshake =
                    tokio_rustls::StartHandshake::from_parts(hello.accepted, hello.io.reader);
                let tls =
                    tokio::time::timeout(Duration::from_secs(12), handshake.into_stream(config))
                        .await??;
                return self.serve_external_tls(client_addr, authority, tls).await;
            }
            reader = hello.io.reader;
            preface = hello.io.bytes;
        }
        let uri = Uri::builder()
            .scheme("https")
            .authority(authority.clone())
            .path_and_query("/")
            .build()?;
        if !tools.blocked_tunnel(&uri, false) && protocol.is_some() {
            let mut server = connect_endpoint(
                &tools,
                authority.host(),
                authority.port_u16().unwrap_or(443),
                Some(&route),
                ConnectMode::Tunnel,
                &self.tls,
            )
            .await?;
            server.write_all(&preface).await?;
            io::copy_bidirectional(&mut reader, &mut server).await?;
        }
        Ok(())
    }

    async fn serve_external_tls(
        self,
        client_addr: SocketAddr,
        authority: HostAuthority,
        tls: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let direct: OutgoingClient = Client::builder(TokioExecutor::new()).build(connector(
            &self.shared,
            &self.tls,
            None,
            false,
        ));
        let service = service_fn(|request: Request<_>| {
            let mut handler = self.clone();
            let authority = authority.clone();
            let direct = direct.clone();
            async move {
                let (parts, body) = request.into_parts();
                let uri = Uri::builder()
                    .scheme("https")
                    .authority(authority)
                    .path_and_query(parts.uri.path_and_query().map_or("/", |path| path.as_str()))
                    .build();
                let mut request = Request::from_parts(parts, Body::from(body));
                let response = match uri {
                    Ok(uri) if request.method() != Method::CONNECT => {
                        *request.uri_mut() = uri;
                        let tools = handler.shared.tools();
                        match handler.request_http(client_addr, request, tools).await {
                            RequestOrResponse::Response(response) => response,
                            RequestOrResponse::Request(mut request) => {
                                normalize_outgoing_request(&mut request);
                                let response = direct
                                    .request(request)
                                    .await
                                    .map(|response| response.map(Body::from))
                                    .unwrap_or_else(|_| bad_gateway());
                                handler.respond(response).await
                            }
                        }
                    }
                    _ => tooling::reply(StatusCode::BAD_REQUEST, "HTTPS 隧道内的请求无效。"),
                };
                Ok::<_, Infallible>(response)
            }
        });
        ServerBuilder::new(TokioExecutor::new())
            .serve_connection_with_upgrades(TokioIo::new(tls), service)
            .await
    }

    async fn forward_tunnel(
        &self,
        client_addr: SocketAddr,
        mut request: Request<Body>,
        tools: &RuntimeTools,
        blocked: bool,
    ) -> Response<Body> {
        let started = Instant::now();
        let generation = self.shared.generation.load(Ordering::Acquire);
        let authority = request
            .uri()
            .authority()
            .expect("CONNECT authority was checked")
            .clone();
        let mut server = None;
        let mut response = if blocked {
            tooling::reply(StatusCode::FORBIDDEN, "请求被 Hopxy 的访问规则阻止。")
        } else {
            let route = tools.external_route(request.uri()).await;
            match route {
                Err(error) => external_error(&error),
                Ok(route) => match connect_endpoint(
                    tools,
                    authority.host(),
                    authority.port_u16().unwrap_or(443),
                    route.as_ref(),
                    ConnectMode::Tunnel,
                    &self.tls,
                )
                .await
                {
                    Ok(connection) => {
                        server = Some(connection);
                        Response::new(Body::empty())
                    }
                    Err(error) if route.is_some() => external_error(&error),
                    Err(_) => tooling::reply(StatusCode::BAD_GATEWAY, "无法建立目标连接。"),
                },
            }
        };
        let mut activity = None;
        if server.is_some() || self.shared.capturing.load(Ordering::Acquire) {
            let uri = Uri::builder()
                .scheme("https")
                .authority(authority.clone())
                .path_and_query("/")
                .build()
                .expect("CONNECT authority is a valid URL");
            let mut headers = request.headers().clone();
            headers.remove(header::PROXY_AUTHORIZATION);
            let mut capture = make_capture(
                &self.shared,
                &Method::CONNECT,
                &uri,
                &headers,
                request.version(),
            );
            capture.path = authority.to_string();
            capture.server_ip = server.as_ref().and_then(ProxyStream::server_ip);
            capture.set_status(response.status(), response.headers());
            capture.total = elapsed_ms(started);
            capture.header_ms = capture.total;
            capture.tunnel = true;
            capture.request_body_note =
                "HTTPS 隧道。启用此主机的 HTTPS 解密后可查看后续请求正文。".into();
            capture.body_note = if response.status().is_success() {
                "HTTPS 正文保持加密。此处的状态码表示代理连通性。".into()
            } else {
                "代理未能建立 HTTPS 隧道。".into()
            };
            let peer = self.shared.client_peer(client_addr);
            let visible = self.shared.capturing.load(Ordering::Acquire);
            if visible {
                publish_client_capture(&self.shared, capture.clone(), generation, peer.clone());
            }
            activity = Some(TunnelActivity {
                shared: Arc::clone(&self.shared),
                capture,
                peer,
                visible_generation: visible.then_some(generation),
            });
        }
        if let (Some(mut server), Some(activity)) = (server, activity) {
            let upgrade = hudsucker::hyper::upgrade::on(&mut request);
            tokio::spawn(async move {
                if let Ok(socket) = upgrade.await {
                    let mut client = TunnelClient {
                        inner: TokioIo::new(socket),
                        activity,
                    };
                    let _ = io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
            response.headers_mut().remove(header::CONTENT_LENGTH);
        }
        response
    }

    async fn request(
        &mut self,
        client_addr: SocketAddr,
        mut request: Request<Body>,
    ) -> RequestOrResponse {
        if request.uri().authority().is_none() {
            return request.into();
        }
        // A phone may reach the temporary certificate URL through Hopxy's Wi-Fi proxy.
        // Answer it here so the private download URL never reaches an upstream proxy.
        if let Some(response) = self
            .shared
            .certificate_download
            .read()
            .expect("certificate download lock")
            .as_ref()
            .and_then(|download| download.intercept(&request))
        {
            return response.into();
        }
        let tools = self.shared.tools();
        if request.method() == Method::CONNECT {
            let inspect = self.shared.should_inspect(request.uri(), &tools);
            let blocked = tools.blocked_tunnel(request.uri(), inspect);
            if blocked || !inspect {
                return self
                    .forward_tunnel(client_addr, request, &tools, blocked)
                    .await
                    .into();
            }
            // Hudsucker's uninspected TLS fallback opens a direct socket. Take ownership
            // of tunnels routed through an external proxy so fallback follows the same route.
            let route = match tools.external_route(request.uri()).await {
                Ok(route) => route,
                Err(error) => return external_error(&error).into(),
            };
            if let Some(route) = route {
                let authority = request
                    .uri()
                    .authority()
                    .expect("checked authority")
                    .clone();
                if let Err(error) = route.password() {
                    return external_error(&error).into();
                }
                let upgrade = hudsucker::hyper::upgrade::on(&mut request);
                let handler = self.clone();
                tokio::spawn(async move {
                    if let Ok(stream) = upgrade.await {
                        let _ = handler
                            .serve_external_tunnel(
                                client_addr,
                                authority,
                                tools,
                                route,
                                TokioIo::new(stream),
                            )
                            .await;
                    }
                });
                return Response::new(Body::empty()).into();
            }
            return request.into();
        }

        self.request_http(client_addr, request, tools).await
    }

    async fn request_http(
        &mut self,
        client_addr: SocketAddr,
        mut request: Request<Body>,
        tools: Arc<RuntimeTools>,
    ) -> RequestOrResponse {
        let generation = self.shared.generation.load(Ordering::Acquire);
        request.headers_mut().remove(header::PROXY_AUTHORIZATION);
        let original_url = request.uri().clone();
        self.rule_url = Some(original_url.clone());
        self.rule_method = Some(request.method().clone());
        self.mock_response_breakpoint = false;
        self.tools = Some(tools.clone());
        self.prevent_store = self.shared.disable_cache.load(Ordering::Acquire);
        let captures = self.shared.capturing.load(Ordering::Acquire);
        let mut local_response = None;
        let mut rewritten = false;
        let mut upload = 0;

        if tools.blocked(&original_url) {
            local_response = Some(tooling::reply(
                StatusCode::FORBIDDEN,
                "请求被 Hopxy 的访问规则阻止。",
            ));
        }
        if local_response.is_none()
            && captures
            && !is_upgrade(request.headers())
            && breakpoint_matches(&tools, &original_url, "request")
        {
            let encoded = request.headers().contains_key(header::CONTENT_ENCODING);
            let body = breakpoint_body(request.body_mut(), encoded).await;
            let hit = Breakpoint {
                id: 0,
                stage: "request",
                url: original_url.to_string(),
                method: request.method().to_string(),
                status: 0,
                headers: header_rows(request.headers()),
                body,
            };
            let decision = self.shared.pause(hit).await;
            if decision.cancel {
                local_response = Some(tooling::reply(
                    StatusCode::BAD_GATEWAY,
                    "请求已在 Hopxy 断点处取消。",
                ));
            } else {
                if let Some(url) = decision.url.and_then(|url| tooling::http_uri(&url).ok()) {
                    change_request_origin(&mut request, url);
                    rewritten = true;
                }
                if let Some(method) = decision
                    .method
                    .and_then(|method| Method::from_bytes(method.as_bytes()).ok())
                {
                    *request.method_mut() = method;
                }
                apply_edits(&mut request, decision.headers, decision.body);
                if tools.blocked(request.uri()) {
                    local_response = Some(tooling::reply(
                        StatusCode::FORBIDDEN,
                        "编辑后的地址被 Hopxy 的访问规则阻止。",
                    ));
                }
            }
        }
        if local_response.is_none() {
            if let Some(rule) = tools
                .rules(ToolKind::Network)
                .find(|rule| rule.matches(&original_url))
            {
                upload = rule.upload;
                self.download = rule.download;
                tokio::time::sleep(Duration::from_millis(u64::from(rule.latency))).await;
                let mut random = [0; 2];
                if rule.failure > 0
                    && getrandom::fill(&mut random).is_ok()
                    && u32::from(u16::from_ne_bytes(random)) * 100 < u32::from(rule.failure) * 65536
                {
                    local_response = Some(tooling::reply(
                        StatusCode::GATEWAY_TIMEOUT,
                        "Hopxy 弱网规则模拟了请求失败。",
                    ));
                }
            }
        }
        if local_response.is_none() {
            if let Some((rule, location)) = tools.local_match(request.method(), &original_url) {
                local_response = local_mapping::respond(rule.clone(), location).await;
                rewritten = local_response.is_some();
            }
        }
        if local_response.is_none()
            && request.uri() == &original_url
            && self.rule_method.as_ref() == Some(request.method())
        {
            if let Some(mock) = self.shared.mock_proxy_response(&request) {
                self.mock_response_breakpoint = mock.response_breakpoint;
                rewritten |= mock.mapped;
                local_response = Some(mock.response);
            }
        }
        if local_response.is_none() {
            if let Some(uri) = tools
                .rules(ToolKind::Remote)
                .find(|rule| rule.matches(&original_url))
                .and_then(|rule| tooling::http_uri(&rule.target).ok())
            {
                if tools.blocked(&uri) {
                    local_response = Some(tooling::reply(
                        StatusCode::FORBIDDEN,
                        "远程映射目标被 Hopxy 的访问规则阻止。",
                    ));
                } else {
                    change_request_origin(&mut request, uri);
                    rewritten = true;
                }
            }
        }
        if self.prevent_store {
            let method = request.method().clone();
            disable_request_cache(&method, request.headers_mut());
        }
        if request.method() == Method::HEAD {
            if let Some(response) = local_response.as_mut() {
                *response.body_mut() = Body::empty();
            }
        }
        if !captures {
            if let Some(response) = local_response {
                return self.respond(response).await.into();
            }
            let body = std::mem::replace(request.body_mut(), Body::empty());
            *request.body_mut() = paced(body, upload);
            return self.dispatch(request).await;
        }
        let (parts, body) = request.into_parts();
        let preview = Arc::new(Mutex::new(Preview::default()));
        let mut capture = make_capture(
            &self.shared,
            &parts.method,
            &original_url,
            &parts.headers,
            parts.version,
        );
        capture.rewritten = rewritten;
        self.pending = Some(Pending {
            capture,
            peer: self.shared.client_peer(client_addr),
            start: Instant::now(),
            generation,
            body: Arc::clone(&preview),
        });
        if let Some(response) = local_response {
            preview.lock().expect("body preview lock").complete = true;
            return self.respond(response).await.into();
        }
        let wrapped = Tap {
            inner: paced(body, upload),
            preview,
            finish: None,
        };
        self.dispatch(Request::from_parts(parts, Body::from(wrapped.boxed())))
            .await
    }

    async fn dispatch(&mut self, mut request: Request<Body>) -> RequestOrResponse {
        let tools = self.tools.as_ref().expect("request tool snapshot");
        let Some(host) = request.uri().host() else {
            return request.into();
        };
        let route = match tools.external_route(request.uri()).await {
            Ok(Some(route)) => route,
            Ok(None) => return request.into(),
            Err(error) => return self.respond(external_error(&error)).await.into(),
        };
        if let Err(error) = route.password() {
            return self.respond(external_error(&error)).await.into();
        }
        if route.http_forwards(request.uri(), tools.dns(host).is_some()) {
            match route.authorization() {
                Ok(Some(value)) => {
                    request
                        .headers_mut()
                        .insert(header::PROXY_AUTHORIZATION, value);
                }
                Ok(None) => {}
                Err(error) => return self.respond(external_error(&error)).await.into(),
            }
        }
        let upgrade =
            is_upgrade(request.headers()).then(|| hudsucker::hyper::upgrade::on(&mut request));
        normalize_outgoing_request(&mut request);
        let connector = connector(
            &self.shared,
            &self.tls,
            Some((tools.clone(), route)),
            upgrade.is_some(),
        );
        let client: OutgoingClient = Client::builder(TokioExecutor::new())
            .pool_max_idle_per_host(0)
            .build(connector);
        let response = match client.request(request).await {
            Ok(response) if response.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED => {
                tooling::reply(StatusCode::BAD_GATEWAY, "外部代理要求认证或拒绝了凭据。")
            }
            Ok(mut response) => {
                if let Some(downstream) =
                    upgrade.filter(|_| response.status() == StatusCode::SWITCHING_PROTOCOLS)
                {
                    let upstream = hudsucker::hyper::upgrade::on(&mut response);
                    tokio::spawn(async move {
                        if let (Ok(downstream), Ok(upstream)) = tokio::join!(downstream, upstream) {
                            let _ = io::copy_bidirectional(
                                &mut TokioIo::new(downstream),
                                &mut TokioIo::new(upstream),
                            )
                            .await;
                        }
                    });
                }
                response.map(Body::from)
            }
            Err(error) => {
                let mut cause: &dyn std::error::Error = &error;
                while let Some(source) = cause.source() {
                    if let Some(connection) = source.downcast_ref::<io::Error>() {
                        cause = connection;
                        break;
                    }
                    cause = source;
                }
                external_error(cause)
            }
        };
        self.respond(response).await.into()
    }

    fn new(shared: Arc<Shared>, tls: Arc<ClientConfig>) -> Self {
        Self {
            shared,
            tls,
            authority: None,
            pending: None,
            prevent_store: false,
            rule_url: None,
            rule_method: None,
            mock_response_breakpoint: false,
            tools: None,
            download: 0,
        }
    }

    async fn respond(&mut self, mut response: Response<Body>) -> Response<Body> {
        if self.shared.capturing.load(Ordering::Acquire)
            && response.status() != StatusCode::SWITCHING_PROTOCOLS
        {
            if let Some((url, _)) =
                self.rule_url
                    .as_ref()
                    .zip(self.tools.as_ref())
                    .filter(|(url, tools)| {
                        self.mock_response_breakpoint || breakpoint_matches(tools, url, "response")
                    })
            {
                let encoded = response.headers().contains_key(header::CONTENT_ENCODING);
                let body = breakpoint_body(response.body_mut(), encoded).await;
                let hit = Breakpoint {
                    id: 0,
                    stage: "response",
                    url: url.to_string(),
                    method: self
                        .rule_method
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    status: response.status().as_u16(),
                    headers: header_rows(response.headers()),
                    body,
                };
                let decision = self.shared.pause(hit).await;
                if decision.cancel {
                    response =
                        tooling::reply(StatusCode::BAD_GATEWAY, "响应已在 Hopxy 断点处取消。");
                } else {
                    if let Some(code) = decision
                        .status
                        .and_then(|code| StatusCode::from_u16(code).ok())
                    {
                        *response.status_mut() = code;
                    }
                    update_headers(response.headers_mut(), decision.headers);
                    if let Some(body) = decision.body {
                        strip_body_headers(response.headers_mut());
                        *response.body_mut() = Body::from(body);
                    }
                    if matches!(response.status().as_u16(), 204 | 205 | 304) {
                        *response.body_mut() = Body::empty();
                        response.headers_mut().remove(header::CONTENT_LENGTH);
                        response.headers_mut().remove(header::TRANSFER_ENCODING);
                    }
                }
            }
        }
        let body = std::mem::replace(response.body_mut(), Body::empty());
        *response.body_mut() = paced(body, self.download);
        self.record_response(response)
    }

    fn record_response(&mut self, mut response: Response<Body>) -> Response<Body> {
        if self.prevent_store {
            disable_response_cache(response.headers_mut());
        }
        let Some(Pending {
            mut capture,
            peer,
            start,
            generation,
            body,
        }) = self.pending.take()
        else {
            return response;
        };
        capture.header_ms = elapsed_ms(start);
        capture.set_status(response.status(), response.headers());
        capture.server_ip = response
            .extensions()
            .get::<ServerIp>()
            .map(|server| server.0);
        let shared = Arc::clone(&self.shared);
        let tools = self.tools.clone().unwrap_or_else(|| shared.tools());
        let finish = move |preview: &mut Preview| {
            capture.total = elapsed_ms(start);
            capture.interrupted = !preview.complete;
            if let Some(decoded) = capture.set_response_body(preview) {
                capture.response_protobuf = tools.decode(&capture.url, "response", &decoded);
            }
            capture.store_response(&shared, generation, preview);
            let mut request = body.lock().expect("request preview lock");
            capture.request_bytes = request.length;
            (capture.request_body, capture.request_body_note) =
                request.request_text(&capture.headers);
            if request.complete && request.length == request.prefix.len() {
                capture.request_protobuf = tools.decode(&capture.url, "request", &request.prefix);
            }
            capture.store_request(&shared, generation, &mut request);
            publish_client_capture(&shared, capture, generation, peer);
        };
        let (parts, body) = response.into_parts();
        let wrapped = Tap {
            inner: body,
            preview: Arc::new(Mutex::new(Preview::default())),
            finish: Some(Box::new(finish)),
        };
        Response::from_parts(parts, Body::from(wrapped.boxed()))
    }
}

fn bad_gateway() -> Response<Body> {
    tooling::reply(StatusCode::BAD_GATEWAY, "无法连接到上游服务器。")
}

fn breakpoint_matches(tools: &RuntimeTools, uri: &Uri, stage: &str) -> bool {
    tools
        .rules(ToolKind::Breakpoint)
        .any(|rule| rule.matches(uri) && (rule.stage == stage || rule.stage == "both"))
}

fn is_upgrade(headers: &HeaderMap) -> bool {
    headers.contains_key(header::UPGRADE)
}

async fn breakpoint_body(body: &mut Body, encoded: bool) -> Option<String> {
    if encoded
        || body
            .size_hint()
            .upper()
            .is_none_or(|size| size > BODY_LIMIT as u64)
    {
        return None;
    }
    let original = std::mem::replace(body, Body::empty());
    let collected = http_body_util::Limited::new(original, BODY_LIMIT)
        .collect()
        .await
        .ok()?;
    let bytes = collected.to_bytes();
    let text = std::str::from_utf8(&bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
        .map(str::to_owned);
    *body = Body::from(bytes);
    text
}

fn set_request_url(request: &mut Request<Body>, url: Uri) {
    if let Some(host) = url
        .authority()
        .and_then(|authority| HeaderValue::from_str(authority.as_str()).ok())
    {
        request.headers_mut().insert(header::HOST, host);
    }
    *request.uri_mut() = url;
}

fn change_request_origin(request: &mut Request<Body>, url: Uri) {
    if request.uri().authority() != url.authority() || request.uri().scheme() != url.scheme() {
        for header in [
            header::AUTHORIZATION,
            header::PROXY_AUTHORIZATION,
            header::COOKIE,
        ] {
            request.headers_mut().remove(header);
        }
    }
    set_request_url(request, url);
}

fn update_headers(headers: &mut HeaderMap, edited: Option<Vec<(String, String)>>) {
    if let Some(rows) = edited.and_then(|rows| tooling::editable_headers(&rows).ok()) {
        headers.retain(|key, _| tooling::managed_header(key.as_str()));
        headers.extend(rows);
    }
}

fn strip_body_headers(headers: &mut HeaderMap) {
    for header in [
        header::CONTENT_LENGTH,
        header::TRANSFER_ENCODING,
        header::CONTENT_ENCODING,
        header::TRAILER,
    ] {
        headers.remove(header);
    }
}

fn apply_edits(
    request: &mut Request<Body>,
    headers: Option<Vec<(String, String)>>,
    body: Option<String>,
) {
    update_headers(request.headers_mut(), headers);
    if let Some(body) = body {
        strip_body_headers(request.headers_mut());
        *request.body_mut() = Body::from(body);
    }
}

struct PacedBody {
    inner: Body,
    rate: u32,
    frame: Option<(Frame<Bytes>, Pin<Box<tokio::time::Sleep>>)>,
}

fn paced(inner: Body, rate: u32) -> Body {
    if rate == 0 {
        inner
    } else {
        Body::from(
            PacedBody {
                inner,
                rate,
                frame: None,
            }
            .boxed(),
        )
    }
}

impl HttpBody for PacedBody {
    type Data = Bytes;
    type Error = hudsucker::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.frame.is_none() {
            match Pin::new(&mut self.inner).poll_frame(cx) {
                Poll::Ready(Some(Ok(frame)))
                    if frame.data_ref().is_some_and(|bytes| !bytes.is_empty()) =>
                {
                    let delay = tooling::duration_for(frame.data_ref().unwrap().len(), self.rate);
                    self.frame = Some((frame, Box::pin(tokio::time::sleep(delay))));
                }
                result => return result,
            }
        }
        let (_, timer) = self.frame.as_mut().expect("held body frame");
        if timer.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        Poll::Ready(self.frame.take().map(|(frame, _)| Ok(frame)))
    }

    fn is_end_stream(&self) -> bool {
        self.frame.is_none() && self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let buffered = self
            .frame
            .as_ref()
            .and_then(|(frame, _)| frame.data_ref())
            .map(|bytes| bytes.len() as u64)
            .unwrap_or(0);
        let hint = self.inner.size_hint();
        let mut adjusted = SizeHint::new();
        adjusted.set_lower(hint.lower().saturating_add(buffered));
        if let Some(upper) = hint.upper() {
            adjusted.set_upper(upper.saturating_add(buffered));
        }
        adjusted
    }
}

fn disable_request_cache(method: &Method, headers: &mut HeaderMap) {
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    if matches!(*method, Method::GET | Method::HEAD) {
        headers.remove(header::IF_NONE_MATCH);
        headers.remove(header::IF_MODIFIED_SINCE);
    }
}

fn disable_response_cache(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

impl Capture {
    fn summary(&self) -> CaptureSummary {
        let host = self.host.parse::<HostAuthority>().ok();
        CaptureSummary {
            id: self.id,
            host: host
                .as_ref()
                .map_or_else(String::new, |authority| normalize_host(authority.host())),
            method: self.method.clone(),
            protocol: self.protocol,
            status: (self.status != 0).then_some(self.status),
            started_at_ms: self.at,
            duration_ms: self.total,
            headers_ms: self.header_ms,
            request_bytes: self.request_bytes,
            response_bytes: self.bytes,
            interrupted: self.interrupted,
            tunnel: self.tunnel,
        }
    }

    fn set_status(&mut self, status: StatusCode, headers: &HeaderMap) {
        self.status = status.as_u16();
        self.status_reason = status.canonical_reason().unwrap_or_default().to_string();
        self.response_headers = header_rows(headers);
        if status == StatusCode::SWITCHING_PROTOCOLS
            && headers
                .get("upgrade")
                .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"websocket"))
        {
            self.protocol = "WebSocket";
            self.scheme = if self.scheme == "https" { "wss" } else { "ws" };
        }
    }

    fn set_response_body<'a>(&mut self, preview: &'a Preview) -> Option<Cow<'a, [u8]>> {
        self.bytes = preview.length;
        let decoded = match body_preview::decode(
            &preview.prefix,
            &self.response_headers,
            preview.length > preview.prefix.len(),
            preview.complete,
        ) {
            Ok(decoded) => decoded,
            Err(note) => {
                if !preview.prefix.is_empty() {
                    self.response_preview_base64 = Some(STANDARD.encode(&preview.prefix));
                    self.response_preview_complete = Some(false);
                }
                self.body_note = note;
                return None;
            }
        };
        let (raw, note) = preview_text(&decoded.bytes, decoded.truncated, preview.complete);
        self.response_body_stored = decoded.truncated;
        if decoded.bytes.as_ref() != raw.as_bytes() {
            self.response_preview_base64 = Some(STANDARD.encode(&decoded.bytes));
            self.response_preview_complete = Some(preview.complete && !decoded.truncated);
        }
        let formatted = note
            .is_empty()
            .then(|| {
                serde_json::from_str::<serde_json::Value>(&raw)
                    .ok()
                    .and_then(|value| serde_json::to_string_pretty(&value).ok())
            })
            .flatten();
        if let Some(formatted) = formatted.filter(|formatted| *formatted != raw) {
            self.body = formatted;
            self.response_raw = Some(raw);
        } else {
            self.body = raw;
        }
        self.body_note = if note == "二进制正文" && decoded.truncated {
            "二进制正文预览已截断（上限 64 KB）".into()
        } else {
            note
        };
        (preview.complete && !decoded.truncated).then_some(decoded.bytes)
    }

    fn store_response(&mut self, shared: &Shared, generation: u64, preview: &mut Preview) {
        if !self.response_body_stored && preview.length == preview.prefix.len() {
            return;
        }
        let result = preview.store(
            shared,
            generation,
            self.id,
            Section::Response,
            &self.response_headers,
        );
        self.response_body_stored = false;
        match result {
            Ok(true) => {
                self.response_body_stored = true;
                self.body.clear();
                self.response_raw = None;
                self.response_preview_base64 = None;
                self.response_preview_complete = None;
                self.body_note.clear();
            }
            Ok(false) => {}
            Err(error) => self.body_note = error,
        }
    }

    fn store_request(&mut self, shared: &Shared, generation: u64, preview: &mut Preview) {
        let non_text = self.request_body_note.starts_with("二进制")
            || self.request_body_note.starts_with("已编码");
        if preview.length == preview.prefix.len() && !non_text {
            return;
        }
        match preview.store(shared, generation, self.id, Section::Request, &self.headers) {
            Ok(true) => {
                self.request_body_stored = true;
                self.request_body.clear();
                if !preview.complete {
                    self.request_body_note = "正文传输不完整".into();
                } else if !non_text {
                    self.request_body_note.clear();
                }
            }
            Ok(false) => {}
            Err(error) => self.request_body_note = error,
        }
    }
}

fn captured_at() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn make_capture(
    shared: &Shared,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    version: Version,
) -> Capture {
    let scheme = if uri.scheme_str() == Some("https") {
        "https"
    } else {
        "http"
    };
    Capture {
        id: shared.next_id.fetch_add(1, Ordering::Relaxed),
        url: uri.to_string(),
        client: "本机".into(),
        server_ip: None,
        application: None,
        host: uri
            .authority()
            .map(|authority| authority.as_str().to_string())
            .unwrap_or_default(),
        path: uri
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/")
            .to_string(),
        method: method.to_string(),
        protocol: if scheme == "https" { "HTTPS" } else { "HTTP" },
        scheme,
        version: match version {
            Version::HTTP_10 => "HTTP/1.0",
            Version::HTTP_2 => "HTTP/2",
            Version::HTTP_3 => "HTTP/3",
            _ => "HTTP/1.1",
        },
        status: 0,
        status_reason: String::new(),
        at: captured_at(),
        total: 0,
        header_ms: 0,
        bytes: 0,
        request_bytes: 0,
        interrupted: false,
        headers: header_rows(headers),
        request_body: String::new(),
        request_body_note: String::new(),
        request_body_stored: false,
        body: String::new(),
        body_note: String::new(),
        response_headers: Vec::new(),
        rewritten: false,
        request_protobuf: None,
        response_protobuf: None,
        response_raw: None,
        response_body_stored: false,
        response_preview_base64: None,
        response_preview_complete: None,
        tunnel: false,
    }
}

fn header_rows(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

pub fn api_client() -> Result<reqwest::Client, reqwest::Error> {
    api_client_builder().build()
}

fn api_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
}

pub async fn send(
    shared: &Shared,
    client: &reqwest::Client,
    request: ApiRequest,
) -> Result<Capture, String> {
    let url = reqwest::Url::parse(&request.url).map_err(|error| error.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("请输入 HTTP 或 HTTPS 地址。凭据请填写在「认证」标签。".into());
    }
    let method =
        Method::from_bytes(request.method.as_bytes()).map_err(|error| error.to_string())?;
    if method == Method::CONNECT {
        return Err("CONNECT 方法由本地代理使用。".into());
    }
    let target = url
        .as_str()
        .parse::<Uri>()
        .map_err(|error| error.to_string())?;
    let external_client = if let Some(route) = shared
        .tools()
        .external_route(&target)
        .await
        .map_err(|error| format!("外部代理连接失败：{error}"))?
    {
        let proxy = route.reqwest_proxy()?;
        let addresses = tokio::time::timeout(Duration::from_secs(10), route.proxy_addresses())
            .await
            .map_err(|_| "外部代理地址解析超时。")?
            .map_err(|error| format!("外部代理连接失败：{error}"))?;
        Some(
            api_client_builder()
                .resolve_to_addrs(&route.settings.host, &addresses)
                .proxy(proxy)
                .build()
                .map_err(|error| format!("无法创建外部代理连接：{error}"))?,
        )
    } else {
        None
    };
    let client = external_client.as_ref().unwrap_or(client);
    let mut builder = client.request(method, url);
    for (key, value) in request.headers {
        if !matches!(
            key.to_ascii_lowercase().as_str(),
            "host"
                | "content-length"
                | "transfer-encoding"
                | "connection"
                | "upgrade"
                | "proxy-connection"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "keep-alive"
        ) {
            builder = builder.header(key, value);
        }
    }
    if !request.body.is_empty() {
        builder = builder.body(request.body.clone());
    }
    let mut outgoing = builder.build().map_err(|error| error.to_string())?;
    let prevent_store = shared.disable_cache.load(Ordering::Acquire);
    if prevent_store {
        let method = outgoing.method().clone();
        disable_request_cache(&method, outgoing.headers_mut());
    }
    let uri = outgoing
        .url()
        .as_str()
        .parse::<Uri>()
        .map_err(|error| error.to_string())?;
    let generation = shared.generation.load(Ordering::Acquire);
    let capture_enabled = shared.capturing.load(Ordering::Acquire);
    let mut capture = make_capture(
        shared,
        outgoing.method(),
        &uri,
        outgoing.headers(),
        outgoing.version(),
    );
    capture.rewritten = request.rewritten;
    capture.request_bytes = request.body.len();
    let mut request_preview = Preview::default();
    request_preview.record(request.body.as_bytes());
    request_preview.complete = true;
    (capture.request_body, capture.request_body_note) =
        request_preview.request_text(&capture.headers);
    capture.store_request(shared, generation, &mut request_preview);
    let start = Instant::now();
    let mut response = client
        .execute(outgoing)
        .await
        .map_err(|error| format!("请求失败：{error}"))?;
    if external_client.is_none() {
        capture.server_ip = response.remote_addr().map(|server| server.ip());
    }
    if prevent_store {
        disable_response_cache(response.headers_mut());
    }
    capture.header_ms = elapsed_ms(start);
    capture.version = match response.version() {
        Version::HTTP_2 => "HTTP/2",
        Version::HTTP_10 => "HTTP/1.0",
        _ => "HTTP/1.1",
    };
    capture.set_status(response.status(), response.headers());
    let mut preview = Preview::default();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("无法读取响应：{error}"))?
    {
        preview.record(&chunk);
    }
    preview.complete = true;
    capture.total = elapsed_ms(start);
    let _ = capture.set_response_body(&preview);
    capture.store_response(shared, generation, &mut preview);
    if capture_enabled {
        shared.publish(capture.clone(), generation);
    }
    Ok(capture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::external_proxy::{ExternalProxy, Protocol};
    use tokio::{
        io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
        sync::mpsc,
        time::timeout,
    };

    #[test]
    fn capture_history_is_bounded_and_tracks_deletes_and_clears() {
        let shared = Shared::new(|_, _| {});
        shared.capturing.store(true, Ordering::Release);
        let uri = "http://example.test/path?key=value".parse().unwrap();
        let capture = || {
            make_capture(
                &shared,
                &Method::GET,
                &uri,
                &HeaderMap::new(),
                Version::HTTP_11,
            )
        };
        for _ in 0..=CAPTURE_HISTORY_LIMIT {
            shared.publish(capture(), 0);
        }
        let recent = shared.recent_captures(Some("Example.Test."), None, CAPTURE_HISTORY_LIMIT);
        assert_eq!(recent.len(), CAPTURE_HISTORY_LIMIT);
        assert_eq!(recent[0].id, CAPTURE_HISTORY_LIMIT as u64 + 1);
        assert_eq!(recent.last().unwrap().id, 2);
        assert!(shared.recent_captures(None, Some(200), 1).is_empty());
        shared.discard_captures(&[recent[0].id]);
        assert_eq!(shared.recent_captures(None, None, 1)[0].id, recent[1].id);

        let current = shared.clear_captures();
        shared.publish(capture(), 0);
        assert!(shared.recent_captures(None, None, 1).is_empty());
        shared.publish(capture(), current);
        assert_eq!(shared.recent_captures(None, None, 1).len(), 1);
    }

    async fn echo(mut connection: impl AsyncRead + AsyncWrite + Unpin) {
        let mut data = Vec::new();
        let mut buffer = [0; 1024];
        let mut body_start = None;
        let mut length = 0;
        let limit = 16 * 1024;
        while data.len() < limit {
            let read = connection.read(&mut buffer).await.unwrap();
            if read == 0 {
                return;
            }
            data.extend_from_slice(&buffer[..read]);
            if body_start.is_none() {
                if let Some(index) = data.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&data[..index]).to_ascii_lowercase();
                    length = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
                        .unwrap_or(0);
                    body_start = Some(index + 4);
                }
            }
            if body_start.is_some_and(|index| data.len() >= index + length) {
                break;
            }
        }
        let head = String::from_utf8_lossy(&data[..body_start.unwrap()]);
        let request_body = String::from_utf8_lossy(&data[body_start.unwrap()..]);
        let body = serde_json::json!({
            "request": head.lines().next().unwrap(),
            "body": request_body,
        })
        .to_string();
        let reply = format!("HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
        connection.write_all(reply.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn gzip_response_is_readable_in_capture_and_unchanged_on_the_wire() {
        use std::io::Write;

        let json = r#"{"ready":true}"#;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(json.as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        let expected = compressed.clone();
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let origin_address = origin.local_addr().unwrap();
        let origin_task = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let _ = read_headers(&mut socket).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                compressed.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&compressed).await.unwrap();
        });
        let (events, mut captures) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(move |capture, _| {
            let _ = events.send(capture);
        }));
        shared.capturing.store(true, Ordering::Release);
        let directory = tempfile::tempdir().unwrap();
        let proxy = launch(
            shared,
            Authority::load(directory.path()).unwrap(),
            loopback(0),
        )
        .await
        .unwrap();
        let client = reqwest::Client::builder()
            .gzip(false)
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let response = client
            .get(format!("http://{origin_address}/gzip"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(response.bytes().await.unwrap().as_ref(), expected);
        let captured = timeout(Duration::from_secs(4), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(captured.body, "{\n  \"ready\": true\n}");
        assert_eq!(captured.response_raw.as_deref(), Some(json));
        assert!(captured.response_preview_base64.is_none());
        assert_eq!(captured.bytes, expected.len());
        assert!(captured.body_note.is_empty());
        origin_task.await.unwrap();
    }

    #[test]
    fn capture_hex_preview_keeps_original_binary_bytes_within_capture_limit() {
        let shared = Shared::new(|_, _| {});
        let uri = "http://example.test/image".parse().unwrap();
        let mut capture = make_capture(
            &shared,
            &Method::GET,
            &uri,
            &HeaderMap::new(),
            Version::HTTP_11,
        );
        let mut preview = Preview::default();
        let bytes = [0x89, b'P', b'N', b'G', 0, 0xff];
        preview.record(&bytes);
        preview.complete = true;
        assert_eq!(
            capture.set_response_body(&preview).unwrap(),
            bytes.as_slice()
        );
        assert_eq!(capture.response_preview_base64.as_deref(), Some("iVBORwD/"));
        assert_eq!(capture.response_preview_complete, Some(true));

        preview.record(&vec![0xff; BODY_LIMIT]);
        assert!(capture.set_response_body(&preview).is_none());
        let base64 = capture.response_preview_base64.as_ref().unwrap();
        let captured = STANDARD.decode(base64).unwrap();
        assert_eq!(captured.len(), BODY_LIMIT);
        assert!(captured.starts_with(&bytes));
        assert_eq!(capture.response_preview_complete, Some(false));
    }

    #[tokio::test]
    async fn repeated_requests_keep_complete_large_request_and_gzip_response_bodies() {
        let upload = "请求内容".repeat(50_000) + "::upload-end::";
        let download = "正文内容".repeat(60_000) + "::download-end::";
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(download.as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        assert!(compressed.len() < BODY_LIMIT);
        let expected_upload_size = upload.len();
        let listener = TcpListener::bind(loopback(0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let origin = tokio::spawn(async move {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_headers(&mut stream).await;
                let mut upload = vec![0; expected_upload_size];
                stream.read_exact(&mut upload).await.unwrap();
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    compressed.len()
                );
                stream.write_all(headers.as_bytes()).await.unwrap();
                stream.write_all(&compressed).await.unwrap();
            }
        });
        let (events, mut captures) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(move |capture, generation| {
            let _ = events.send((capture, generation));
        }));
        shared.capturing.store(true, Ordering::Release);
        let directory = tempfile::tempdir().unwrap();
        let proxy = launch(
            Arc::clone(&shared),
            Authority::load(directory.path()).unwrap(),
            loopback(0),
        )
        .await
        .unwrap();
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .gzip(true)
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap();
        let url = format!("http://{address}/repeat");
        let mut ids = HashSet::new();
        for _ in 0..3 {
            let response = browser
                .post(&url)
                .body(upload.clone())
                .send()
                .await
                .unwrap();
            assert_eq!(response.text().await.unwrap(), download);
            let (capture, generation) = timeout(Duration::from_secs(3), captures.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(generation, 0);
            assert!(ids.insert(capture.id));
            assert_eq!(capture.url, url);
            assert!(capture.request_body_stored && capture.response_body_stored);
            for (section, expected) in [(Section::Request, &upload), (Section::Response, &download)]
            {
                let mut offset = 0;
                let mut text = String::new();
                loop {
                    let page = serde_json::to_value(
                        shared.body_page(capture.id, section, offset).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(page["binary"], false);
                    text.push_str(page["data"].as_str().unwrap());
                    offset = page["next"].as_u64().unwrap();
                    assert_eq!(page["total"].as_u64().unwrap(), expected.len() as u64);
                    if offset == expected.len() as u64 {
                        break;
                    }
                }
                assert_eq!(&text, expected);
            }
        }
        let mut ids = ids.into_iter();
        let deleted = [ids.next().unwrap(), ids.next().unwrap()];
        let kept = ids.next().unwrap();
        shared.discard_captures(&deleted);
        for id in deleted {
            assert!(shared.body_page(id, Section::Request, 0).is_err());
            assert!(shared.body_page(id, Section::Response, 0).is_err());
        }
        assert!(shared.body_page(kept, Section::Response, 0).is_ok());
        let generation = shared.clear_captures();
        assert!(shared.body_page(kept, Section::Response, 0).is_err());
        let response = browser.post(&url).body(upload).send().await.unwrap();
        assert_eq!(response.text().await.unwrap(), download);
        let (capture, observed_generation) = timeout(Duration::from_secs(3), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(observed_generation, generation);
        assert_eq!(capture.url, url);
        assert!(shared.body_page(capture.id, Section::Response, 0).is_ok());
        origin.await.unwrap();
    }

    #[tokio::test]
    async fn local_mapping_uses_method_and_rule_order_and_keeps_directory_fallback() {
        use crate::local_mapping::{LocalMapping, MatchStyle, Source};
        use crate::tooling::Rule;

        let fixture = TcpListener::bind(loopback(0)).await.unwrap();
        let upstream = format!("http://{}", fixture.local_addr().unwrap());
        let upstream_task = tokio::spawn(async move {
            for _ in 0..2 {
                let (socket, _) = fixture.accept().await.unwrap();
                echo(socket).await;
            }
        });
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("index.txt"), "from directory").unwrap();
        let response_rule = |status, body| Rule {
            kind: ToolKind::Local,
            enabled: true,
            pattern: format!("{upstream}/api"),
            local_mapping: Some(LocalMapping {
                method: "POST".into(),
                match_style: MatchStyle::Exact,
                source: Source::Response,
                message: format!("HTTP/1.1 {status} Test\nContent-Type: text/plain\n\n{body}"),
                ..LocalMapping::default()
            }),
            ..Rule::default()
        };
        let tools = ToolConfig {
            rules: vec![
                response_rule(418, "first"),
                response_rule(202, "second"),
                Rule {
                    kind: ToolKind::Local,
                    enabled: true,
                    pattern: format!("{upstream}/assets/*"),
                    target: directory.path().to_string_lossy().into_owned(),
                    content_type: String::new(),
                    local_mapping: Some(LocalMapping {
                        source: Source::Directory,
                        ..LocalMapping::default()
                    }),
                    ..Rule::default()
                },
            ],
            ..ToolConfig::default()
        };
        let shared = Arc::new(Shared::new(|_, _| {}));
        shared.set_tools(RuntimeTools::new(tools).unwrap());
        let root = tempfile::tempdir().unwrap();
        let proxy = launch(shared, Authority::load(root.path()).unwrap(), loopback(0))
            .await
            .unwrap();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let mapped = client.post(format!("{upstream}/api")).send().await.unwrap();
        assert_eq!(mapped.status().as_u16(), 418);
        assert_eq!(mapped.text().await.unwrap(), "first");
        assert_eq!(
            client
                .get(format!("{upstream}/assets/index.txt"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "from directory"
        );
        assert_eq!(
            client
                .get(format!("{upstream}/assets/missing"))
                .send()
                .await
                .unwrap()
                .status(),
            201
        );
        assert_eq!(
            client
                .get(format!("{upstream}/api"))
                .send()
                .await
                .unwrap()
                .status(),
            201
        );
        upstream_task.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_routes_real_requests_and_breakpoints() {
        use crate::tooling::Rule;
        let directory = tempfile::tempdir().unwrap();
        let authority = Authority::load(directory.path()).unwrap();
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let origin_port = origin.local_addr().unwrap().port();
        let fixture = tokio::spawn(async move {
            while let Ok((socket, _)) = origin.accept().await {
                tokio::spawn(echo(socket));
            }
        });
        let local = directory.path().join("local.json");
        std::fs::write(&local, "{\"relay\":true}").unwrap();

        let (events, mut breakpoints) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(|_, _| {}).with_breakpoints(move |hit, _| {
            if let Some(hit) = hit {
                let _ = events.send(hit);
            }
        }));
        shared.capturing.store(true, Ordering::Release);
        let reverse_port = TcpListener::bind(loopback(0))
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let tools = ToolConfig {
            rules: vec![
                Rule {
                    kind: ToolKind::Local,
                    enabled: true,
                    pattern: "/local".into(),
                    target: local.to_string_lossy().into_owned(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Remote,
                    enabled: true,
                    pattern: "/mapped".into(),
                    target: format!("http://127.0.0.1:{origin_port}/target"),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Block,
                    enabled: true,
                    pattern: "blocked.example.test".into(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Allow,
                    enabled: true,
                    pattern: "*.example.test".into(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Allow,
                    enabled: true,
                    pattern: "127.0.0.1".into(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Dns,
                    enabled: true,
                    pattern: "fixture.example.test".into(),
                    target: "127.0.0.1".into(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Breakpoint,
                    enabled: true,
                    pattern: "/edit".into(),
                    stage: "both".into(),
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Network,
                    enabled: true,
                    pattern: "/slow".into(),
                    latency: 80,
                    download: 10,
                    ..Rule::default()
                },
                Rule {
                    kind: ToolKind::Reverse,
                    enabled: true,
                    port: reverse_port,
                    target: format!("http://127.0.0.1:{origin_port}/base"),
                    ..Rule::default()
                },
            ],
            ..ToolConfig::default()
        };
        shared.set_tools(RuntimeTools::new(tools).unwrap());
        let proxy = launch(shared.clone(), authority, loopback(0))
            .await
            .unwrap();
        let _reverse = ReverseServer::open(shared.clone(), reverse_port)
            .await
            .unwrap();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let host = format!("http://fixture.example.test:{origin_port}");
        let local = client
            .get(format!("{host}/local"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(local, "{\"relay\":true}");
        let mapped = client
            .get(format!("{host}/mapped"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(mapped.contains("/target"));
        let denied = client
            .get("http://blocked.example.test/")
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), 403);
        let denied = client.get("http://outside.invalid/").send().await.unwrap();
        assert_eq!(denied.status(), 403);
        let start = Instant::now();
        let slow = client
            .get(format!("{host}/slow"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(slow.contains("/slow"));
        assert!(start.elapsed() >= Duration::from_millis(80));
        let direct = reqwest::Client::builder().no_proxy().build().unwrap();
        let reverse = direct
            .get(format!("http://127.0.0.1:{reverse_port}/item?x=1"))
            .send()
            .await
            .unwrap();
        assert!(reverse.text().await.unwrap().contains("/base/item?x=1"));
        let edited = tokio::spawn(async move {
            client
                .post(format!("{host}/edit"))
                .body("initial")
                .send()
                .await
        });
        let paused_request = timeout(Duration::from_secs(2), breakpoints.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paused_request.body.as_deref(), Some("initial"));
        shared
            .resume(
                paused_request.id,
                Decision {
                    body: Some("edited".into()),
                    ..Decision::default()
                },
            )
            .unwrap();
        let paused_response = timeout(Duration::from_secs(2), breakpoints.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(paused_response.stage, "response");
        assert!(paused_response.body.unwrap().contains("edited"));
        shared
            .resume(
                paused_response.id,
                Decision {
                    body: Some("changed".into()),
                    status: Some(202),
                    ..Decision::default()
                },
            )
            .unwrap();
        let response = edited.await.unwrap().unwrap();
        assert_eq!(response.status(), 202);
        assert_eq!(response.text().await.unwrap(), "changed");
        fixture.abort();
    }

    #[tokio::test]
    async fn forwards_via_configured_upstream_proxy() {
        let directory = tempfile::tempdir().unwrap();
        let authority = Authority::load(directory.path()).unwrap();
        let upstream = launch(Arc::new(Shared::new(|_, _| {})), authority, loopback(0))
            .await
            .unwrap();
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let target = format!("http://{}/chained", origin.local_addr().unwrap());
        let origin_task = tokio::spawn(async move {
            echo(origin.accept().await.unwrap().0).await;
        });
        let shared = Arc::new(Shared::new(|_, _| {}));
        shared.set_tools(
            RuntimeTools::new(ToolConfig {
                upstream: format!("http://{}", upstream.address),
                ..ToolConfig::default()
            })
            .unwrap(),
        );
        let authority = Authority::load(directory.path()).unwrap();
        let proxy = launch(shared, authority, loopback(0)).await.unwrap();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        assert!(client
            .get(target)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .contains("/chained"));
        origin_task.await.unwrap();
    }

    async fn read_headers(socket: &mut (impl AsyncRead + Unpin)) -> String {
        timeout(Duration::from_secs(4), async {
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                assert!(bytes.len() < 8192);
                bytes.push(socket.read_u8().await.unwrap());
            }
            String::from_utf8(bytes).unwrap()
        })
        .await
        .unwrap()
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn downloads_pac_and_routes_composer_requests_to_the_selected_proxy() {
        let server = TcpListener::bind(loopback(0)).await.unwrap();
        let upstream = TcpListener::bind(loopback(0)).await.unwrap();
        let script_url = format!("http://{}/config.pac", server.local_addr().unwrap());
        let address = upstream.local_addr().unwrap();
        let fixtures = tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            assert!(read_headers(&mut socket)
                .await
                .starts_with("GET /config.pac "));
            let script =
                format!("function FindProxyForURL(url, host) {{ return 'PROXY {address}'; }}");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{script}",
                script.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            let (mut socket, _) = upstream.accept().await.unwrap();
            assert!(read_headers(&mut socket)
                .await
                .starts_with("GET http://pac-target.example.test/health "));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                .await
                .unwrap();
        });
        let shared = Shared::new(|_, _| {});
        shared.set_tools(
            RuntimeTools::new(ToolConfig {
                external_proxy: ExternalProxy {
                    enabled: true,
                    pac_enabled: true,
                    pac_url: script_url,
                    ..ExternalProxy::default()
                },
                ..ToolConfig::default()
            })
            .unwrap(),
        );
        let result = send(
            &shared,
            &api_client().unwrap(),
            ApiRequest {
                url: "http://pac-target.example.test/health".into(),
                method: "GET".into(),
                headers: Vec::new(),
                body: String::new(),
                rewritten: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(result.body, "ok");
        fixtures.await.unwrap();
    }

    #[tokio::test]
    async fn external_http_auth_forwarding_and_bypass_apply_to_traffic_and_composer() {
        let directory = tempfile::tempdir().unwrap();
        let upstream = TcpListener::bind(loopback(0)).await.unwrap();
        let target = "http://public.example.test/through-upstream";
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let bypass_target = format!("http://{}/direct", origin.local_addr().unwrap());
        let fake_proxy = ExternalProxy {
            enabled: true,
            host: "localhost".into(),
            port: upstream.local_addr().unwrap().port(),
            username: "demo".into(),
            bypass_localhost: false,
            bypass: vec!["127.0.0.?".into()],
            ..ExternalProxy::default()
        };
        let config = ToolConfig {
            external_proxy: fake_proxy,
            ..ToolConfig::default()
        };
        let mut tools = RuntimeTools::new(config.clone()).unwrap();
        assert_eq!(tools.external_passwords_required(), [Protocol::Http]);
        let previous = RuntimeTools::new(ToolConfig::default()).unwrap();
        tools
            .set_proxy_password(&previous, Some("token".into()))
            .unwrap();
        assert!(!serde_json::to_string(&tools.config)
            .unwrap()
            .contains("token"));
        let shared = Arc::new(Shared::new(|capture, _| {
            assert!(!capture
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization")));
        }));
        shared.capturing.store(true, Ordering::Release);
        shared.set_tools(tools);
        let relay = launch(
            shared.clone(),
            Authority::load(directory.path()).unwrap(),
            loopback(0),
        )
        .await
        .unwrap();
        let fixture = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = upstream.accept().await.unwrap();
                let request = read_headers(&mut socket).await;
                assert!(
                    request.starts_with(&format!("GET {target} HTTP/1.1\r\n")),
                    "{request}"
                );
                assert!(request
                    .lines()
                    .any(|line| line == "proxy-authorization: Basic ZGVtbzp0b2tlbg=="));
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nrouted",
                    )
                    .await
                    .unwrap();
            }
            for _ in 0..2 {
                let (mut socket, _) = origin.accept().await.unwrap();
                let request = read_headers(&mut socket).await;
                assert!(request.starts_with("GET /direct HTTP/1.1\r\n"), "{request}");
                assert!(!request.to_lowercase().contains("proxy-authorization:"));
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\ndirect",
                    )
                    .await
                    .unwrap();
            }
            let (mut socket, _) = upstream.accept().await.unwrap();
            assert!(read_headers(&mut socket)
                .await
                .starts_with(&format!("GET {target} HTTP/1.1\r\n")));
            socket.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\nContent-Length: 0\r\n\r\n")
                .await.unwrap();
        });
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", relay.address)).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let client = api_client().unwrap();
        for (url, body) in [(target, "routed"), (bypass_target.as_str(), "direct")] {
            assert_eq!(
                browser
                    .get(url)
                    .header(header::PROXY_AUTHORIZATION, "Basic irrelevant")
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap(),
                body
            );
            let capture = send(
                &shared,
                &client,
                ApiRequest {
                    method: "GET".into(),
                    url: url.into(),
                    body: String::new(),
                    headers: vec![("Proxy-Authorization".into(), "Basic irrelevant".into())],
                    rewritten: false,
                },
            )
            .await
            .unwrap();
            assert_eq!(capture.body, body);
        }
        let rejected = browser.get(target).send().await.unwrap();
        assert_eq!(rejected.status(), StatusCode::BAD_GATEWAY);
        assert!(rejected.text().await.unwrap().contains("拒绝了凭据"));
        fixture.await.unwrap();

        shared.set_tools(RuntimeTools::new(config).unwrap());
        let missing = browser.get(target).send().await.unwrap();
        assert_eq!(missing.status(), StatusCode::BAD_GATEWAY);
        assert!(missing.text().await.unwrap().contains("输入本次运行的密码"));
    }

    #[tokio::test]
    async fn external_socks5_auth_and_domain_connect_tunnel() {
        let directory = tempfile::tempdir().unwrap();
        let upstream = TcpListener::bind(loopback(0)).await.unwrap();
        let mut tools = RuntimeTools::new(ToolConfig {
            external_proxy: ExternalProxy {
                enabled: true,
                protocol: Protocol::Socks5,
                host: "127.0.0.1".into(),
                port: upstream.local_addr().unwrap().port(),
                username: "demo".into(),
                ..ExternalProxy::default()
            },
            ..ToolConfig::default()
        })
        .unwrap();
        let previous = RuntimeTools::new(ToolConfig::default()).unwrap();
        tools
            .set_proxy_password(&previous, Some("token".into()))
            .unwrap();
        let shared = Arc::new(Shared::new(|_, _| {}));
        shared.set_tools(tools);
        let relay = launch(
            shared,
            Authority::load(directory.path()).unwrap(),
            loopback(0),
        )
        .await
        .unwrap();
        let upstream = tokio::spawn(async move {
            let (mut socket, _) = upstream.accept().await.unwrap();
            let mut greeting = [0; 3];
            socket.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting, [5, 1, 2]);
            socket.write_all(&[5, 2]).await.unwrap();
            let mut authentication = [0; 12];
            socket.read_exact(&mut authentication).await.unwrap();
            assert_eq!(&authentication, b"\x01\x04demo\x05token");
            socket.write_all(&[1, 0]).await.unwrap();
            let mut request = [0; 5];
            socket.read_exact(&mut request).await.unwrap();
            assert_eq!(request, [5, 1, 0, 3, 19]);
            let mut destination = [0; 19];
            socket.read_exact(&mut destination).await.unwrap();
            assert_eq!(&destination, b"public.example.test");
            assert_eq!(socket.read_u16().await.unwrap(), 443);
            socket
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
            let message = socket.read_u8().await.unwrap();
            socket.write_u8(message).await.unwrap();
        });
        let mut browser = TcpStream::connect(relay.address).await.unwrap();
        browser.write_all(b"CONNECT public.example.test:443 HTTP/1.1\r\nHost: public.example.test:443\r\n\r\n").await.unwrap();
        assert!(read_headers(&mut browser).await.starts_with("HTTP/1.1 200"));
        browser.write_u8(42).await.unwrap();
        assert_eq!(
            timeout(Duration::from_secs(4), browser.read_u8())
                .await
                .unwrap()
                .unwrap(),
            42
        );
        upstream.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_cache_toggle_and_byte_counts_work_while_capture_is_paused() {
        let directory = tempfile::tempdir().unwrap();
        let authority = Authority::load(directory.path()).unwrap();
        let shared = Arc::new(Shared::new(|_, _| panic!("capture is paused")));
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let target = format!("http://{}/cache", origin.local_addr().unwrap());
        let origin_task = tokio::spawn(async move {
            for cache_disabled in [false, true] {
                let (mut socket, _) = origin.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                }
                let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
                assert_eq!(request.contains("if-none-match: draft"), !cache_disabled);
                assert_eq!(request.contains("if-modified-since:"), !cache_disabled);
                assert_eq!(
                    request.contains("cache-control: no-cache, no-store"),
                    cache_disabled
                );
                assert_eq!(request.contains("pragma: no-cache"), cache_disabled);
                socket.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: max-age=600\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody").await.unwrap();
            }
        });
        let proxy = launch(Arc::clone(&shared), authority, loopback(0))
            .await
            .unwrap();
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        for (disabled, response_cache) in [(false, "max-age=600"), (true, "no-store")] {
            shared.disable_cache.store(disabled, Ordering::Release);
            let before = shared.snapshot();
            let response = browser
                .get(&target)
                .header(header::IF_NONE_MATCH, "draft")
                .header(header::IF_MODIFIED_SINCE, "Wed, 21 Oct 2015 07:28:00 GMT")
                .send()
                .await
                .unwrap();
            assert_eq!(response.headers()[header::CACHE_CONTROL], response_cache);
            assert_eq!(response.text().await.unwrap(), "body");
            let after = shared.snapshot();
            assert!(after.uploaded > before.uploaded + target.len() as u64);
            assert!(after.downloaded > before.downloaded + 4);
        }
        origin_task.await.unwrap();
    }

    #[tokio::test]
    async fn capture_http_then_edit_and_replay() {
        let directory = tempfile::tempdir().unwrap();
        let authority = Authority::load(directory.path()).unwrap();
        assert_eq!(
            Authority::load(directory.path())
                .unwrap()
                .public_der()
                .unwrap(),
            authority.public_der().unwrap()
        );
        let (events, mut messages) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(move |event, _| {
            let _ = events.send(event);
        }));
        shared.capturing.store(true, Ordering::Release);

        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let target = format!("http://{}/capture?attempt=1", origin.local_addr().unwrap());
        let origin_task = tokio::spawn(async move {
            for _ in 0..3 {
                let (connection, _) = origin.accept().await.unwrap();
                tokio::spawn(echo(connection));
            }
        });
        let proxy = launch(Arc::clone(&shared), authority, loopback(0))
            .await
            .unwrap();
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let response = browser
            .post(&target)
            .body("first request")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201);
        assert!(response.text().await.unwrap().contains("first request"));
        let capture = timeout(Duration::from_secs(3), messages.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(capture.path, "/capture?attempt=1");
        assert_eq!(capture.client, "127.0.0.1");
        assert_eq!(capture.server_ip, Some(Ipv4Addr::LOCALHOST.into()));
        assert_eq!(capture.request_bytes, "first request".len());
        assert!(!capture.interrupted);
        assert_eq!(capture.request_body, "first request");
        assert_eq!(capture.request_body_note, "");
        assert!(capture.body.contains("first request"));
        assert_eq!(capture.status, 201);

        let edited = ApiRequest {
            method: capture.method.clone(),
            url: target.replace("attempt=1", "attempt=2"),
            headers: capture.headers.clone(),
            body: "edited request".into(),
            rewritten: false,
        };
        let replay = send(&shared, &api_client().unwrap(), edited).await.unwrap();
        assert_eq!(replay.status, 201);
        assert_eq!(replay.server_ip, Some(Ipv4Addr::LOCALHOST.into()));
        assert_eq!(replay.request_bytes, "edited request".len());
        assert!(replay.body.contains("edited request"));
        assert!(replay.body.contains("attempt=2"));
        let re_captured = timeout(Duration::from_secs(3), messages.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.id, re_captured.id);

        shared.capturing.store(false, Ordering::Release);
        let paused = browser.get(&target).send().await.unwrap();
        assert_eq!(paused.status(), 201);
        assert!(paused.text().await.unwrap().contains("attempt=1"));
        assert!(timeout(Duration::from_millis(120), messages.recv())
            .await
            .is_err());
        origin_task.await.unwrap();
    }

    #[test]
    fn only_listed_https_hosts_are_selected() {
        let shared = Shared::new(|_, _| {});
        shared
            .set_hosts(vec!["localhost".into(), "api.example.test".into()])
            .unwrap();
        assert!(shared.allows_tls(&"localhost:8443".parse().unwrap()));
        assert!(shared.allows_tls(&"api.example.test:443".parse().unwrap()));
        assert!(!shared.allows_tls(&"else.example.test:443".parse().unwrap()));
        shared.set_hosts(vec!["*.example.test".into()]).unwrap();
        assert!(shared.allows_tls(&"else.example.test:443".parse().unwrap()));
        assert!(!shared.allows_tls(&"example.test:443".parse().unwrap()));
        assert!(shared.set_hosts(vec!["site.*.test".into()]).is_err());
        assert!(shared
            .set_hosts(vec!["https://api.example.test".into()])
            .is_err());
        assert!(shared.allows_tls(&"api.example.test:443".parse().unwrap()));
    }

    #[test]
    fn explicit_ssl_exclusion_overrides_a_wildcard_without_changing_other_hosts() {
        let shared = Shared::new(|_, _| {});
        shared
            .set_hosts(vec!["*.example.test".into(), "!API.example.test".into()])
            .unwrap();
        assert!(!shared.allows_hostname("api.example.test"));
        assert!(shared.allows_hostname("other.example.test"));
        assert!(Shared::validate_hosts(&["!*.example.test".into()]).is_err());
    }

    #[tokio::test]
    async fn capture_https_with_local_certificate() {
        capture_https_through_proxy(false).await;
    }

    #[tokio::test]
    async fn capture_https_through_secure_external_proxy() {
        capture_https_through_proxy(true).await;
    }

    fn test_server_config(root: &Authority, name: &str) -> Arc<hudsucker::rustls::ServerConfig> {
        use hudsucker::{
            rcgen::{CertificateParams, KeyPair},
            rustls::{pki_types::PrivatePkcs8KeyDer, ServerConfig},
        };
        let key = KeyPair::generate().unwrap();
        let leaf = CertificateParams::new(vec![name.into()])
            .unwrap()
            .signed_by(&key, &root.issuer().unwrap())
            .unwrap();
        Arc::new(
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![leaf.der().clone()],
                    PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
                )
                .unwrap(),
        )
    }

    async fn capture_https_through_proxy(use_external: bool) {
        use hudsucker::rustls::pki_types::CertificateDer;
        use tokio_rustls::TlsAcceptor;

        let root_dir = tempfile::tempdir().unwrap();
        let root = Authority::load(root_dir.path()).unwrap();
        let proxy_dir = tempfile::tempdir().unwrap();
        let relay = Authority::load(proxy_dir.path()).unwrap();
        let relay_der = relay.public_der().unwrap();
        let config = test_server_config(&root, "127.0.0.1");
        let listener = TcpListener::bind(loopback(0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let target = format!("https://{address}/secure");
        let origin = tokio::spawn(async move {
            let (connection, _) = listener.accept().await.unwrap();
            let stream = TlsAcceptor::from(config).accept(connection).await.unwrap();
            echo(stream).await;
        });
        let (events, mut messages) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(move |event, _| {
            let _ = events.send(event);
        }));
        shared.set_hosts(vec!["127.0.0.1".into()]).unwrap();
        shared.capturing.store(true, Ordering::Release);
        let upstream = if use_external {
            let listener = TcpListener::bind(loopback(0)).await.unwrap();
            let external = ExternalProxy {
                enabled: true,
                protocol: Protocol::Https,
                host: "localhost".into(),
                port: listener.local_addr().unwrap().port(),
                bypass_localhost: false,
                ..ExternalProxy::default()
            };
            shared.set_tools(
                RuntimeTools::new(ToolConfig {
                    external_proxy: external,
                    ..ToolConfig::default()
                })
                .unwrap(),
            );
            let tls = test_server_config(&root, "localhost");
            Some(tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = TlsAcceptor::from(tls).accept(socket).await.unwrap();
                let request = read_headers(&mut socket).await;
                assert!(
                    request.starts_with(&format!("CONNECT {address} HTTP/1.1\r\n")),
                    "{request}"
                );
                let mut origin = TcpStream::connect(address).await.unwrap();
                socket
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let _ = io::copy_bidirectional(&mut socket, &mut origin).await;
            }))
        } else {
            None
        };
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(root.public_der().unwrap()))
            .unwrap();
        let proxy = launch_with_roots(shared, relay, loopback(0), roots)
            .await
            .unwrap();
        let browser = reqwest::Client::builder()
            .add_root_certificate(reqwest::Certificate::from_der(&relay_der).unwrap())
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let response = browser.get(target).send().await.unwrap();
        assert_eq!(response.status(), 201);
        assert!(response.text().await.unwrap().contains("/secure"));
        let captured = timeout(Duration::from_secs(3), messages.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(captured.protocol, "HTTPS");
        assert_eq!(captured.path, "/secure");
        assert!(captured.body.contains("/secure"));
        origin.await.unwrap();
        if let Some(upstream) = upstream {
            timeout(Duration::from_secs(3), upstream)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn reused_https_tunnel_is_captured_after_clear_without_reconnecting() {
        let directory = tempfile::tempdir().unwrap();
        let origin = TcpListener::bind(loopback(0)).await.unwrap();
        let target = origin.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut message = [0; 4];
            for _ in 0..3 {
                socket.read_exact(&mut message).await.unwrap();
                socket.write_all(&message).await.unwrap();
            }
        });
        let (events, mut captures) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(move |record, generation| {
            let _ = events.send((record, generation));
        }));
        shared.capturing.store(true, Ordering::Release);
        let proxy = launch(
            Arc::clone(&shared),
            Authority::load(directory.path()).unwrap(),
            loopback(0),
        )
        .await
        .unwrap();
        let mut browser = TcpStream::connect(proxy.address).await.unwrap();
        browser
            .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut reply = Vec::new();
        timeout(Duration::from_secs(3), async {
            while !reply.ends_with(b"\r\n\r\n") {
                reply.push(browser.read_u8().await.unwrap());
            }
        })
        .await
        .unwrap();
        assert!(String::from_utf8(reply)
            .unwrap()
            .starts_with("HTTP/1.1 200"));
        let (record, initial_generation) = timeout(Duration::from_secs(3), captures.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(record.tunnel);
        assert_eq!(record.server_ip, Some(target.ip()));
        assert_eq!(record.method, "CONNECT");
        assert_eq!(record.host, target.to_string());
        let generation = shared.clear_captures();
        assert!(generation > initial_generation);
        assert!(captures.try_recv().is_err(), "clearing alone should not add a row");
        for (index, message) in [b"next", b"same", b"more"].iter().enumerate() {
            browser.write_all(*message).await.unwrap();
            let mut echoed = [0; 4];
            timeout(Duration::from_secs(3), browser.read_exact(&mut echoed))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&echoed, *message);
            if index == 0 {
                let (reused, observed_generation) = timeout(Duration::from_secs(3), captures.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(observed_generation, generation);
                assert!(reused.tunnel && reused.id > record.id);
                assert_eq!(reused.host, record.host);
            }
        }
        assert!(timeout(Duration::from_millis(150), captures.recv()).await.is_err());
        upstream.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_stops_listening_and_can_rebind_its_port() {
        let directory = tempfile::tempdir().unwrap();
        let shared = Arc::new(Shared::new(|_, _| {}));
        let proxy = launch(
            shared.clone(),
            Authority::load(directory.path()).unwrap(),
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        )
        .await
        .unwrap();
        let local = loopback(proxy.address.port());
        assert!(proxy.address.ip().is_unspecified());
        let client = TcpStream::connect(local).await.unwrap();
        let occupied = launch(
            shared.clone(),
            Authority::load(directory.path()).unwrap(),
            proxy.address,
        )
        .await;
        assert!(
            occupied.is_err(),
            "occupied ports must not silently fall back"
        );
        proxy.shutdown().await;
        assert!(TcpStream::connect(local).await.is_err());
        drop(client);
        let restarted = launch(shared, Authority::load(directory.path()).unwrap(), local)
            .await
            .unwrap();
        assert_eq!(restarted.address, local);
        assert!(TcpStream::connect(local).await.is_ok());
    }
}
