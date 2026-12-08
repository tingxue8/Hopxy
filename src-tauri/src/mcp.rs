use std::{
    collections::BTreeMap,
    convert::Infallible,
    sync::{atomic::Ordering, Arc, Weak},
    time::Duration,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hudsucker::{
    hyper::{
        body::Incoming, http::header, server::conn::http1, service::service_fn, HeaderMap, Method,
        Request, Response, StatusCode,
    },
    hyper_util::rt::TokioIo,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    net::TcpListener,
    sync::oneshot,
    task::{JoinHandle, JoinSet},
};

use crate::{
    captured_body::Section,
    local_mapping::{LocalMapping, MatchStyle, Source},
    network::{self, Shared},
    tooling::{self, Rule, ToolKind},
};

mod mock;
mod service;

pub(crate) use mock::{MockProxyResponse, MockService};
pub use service::{Service, Status};

const PATH: &str = "/mcp";
const BODY_LIMIT: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 32;
const MODERN_VERSION: &str = "2026-07-28";
const TEXT_ONLY_VERSION: &str = "2025-03-26";
const SUPPORTED_VERSIONS: [&str; 4] = [
    MODERN_VERSION,
    "2025-11-25",
    "2025-06-18",
    TEXT_ONLY_VERSION,
];
const VERSION_HEADER: &str = "mcp-protocol-version";
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER_INFO_META: &str = "io.modelcontextprotocol/serverInfo";
const LIST_CAPTURES: &str = "list_captures";
const GET_CAPTURE: &str = "get_capture";
const READ_CAPTURE_BODY: &str = "read_capture_body";
const PREPARE_REQUEST: &str = "prepare_request";
const PREPARE_REQUEST_MAPPING: &str = "prepare_request_mapping";
const PREPARE_RESPONSE_BREAKPOINT: &str = "prepare_response_breakpoint";
const LIST_RESPONSE_BREAKPOINTS: &str = "list_response_breakpoints";
const CONTINUE_RESPONSE_BREAKPOINT: &str = "continue_response_breakpoint";
const DEFAULT_LIMIT: usize = 25;
const MAX_LIMIT: usize = 100;
const DEFAULT_BODY_PAGE: usize = 32 * 1024;
const MAX_BODY_PAGE: usize = 64 * 1024;
const MAX_RULE_URL: usize = 2048;
const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

type HttpResponse = Response<Full<Bytes>>;

#[derive(Clone, Serialize)]
pub struct ConnectionInfo {
    pub port: u16,
    endpoint: String,
    token: String,
}

pub struct Server {
    connection: ConnectionInfo,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

struct MockProxyRegistration {
    network: Arc<Shared>,
    service: Weak<MockService>,
}

impl Drop for MockProxyRegistration {
    fn drop(&mut self) {
        self.network.detach_mock_proxy(&self.service);
    }
}

impl Server {
    pub async fn start(
        network: Arc<Shared>,
        port: u16,
        open_draft: impl Fn(DesktopDraft) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind(network::loopback(port))
            .await
            .map_err(|error| format!("无法启动 MCP 服务，端口 {port}：{error}"))?;
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        let token = random_token()?;
        let host = address.to_string();
        let connection = ConnectionInfo {
            port: address.port(),
            endpoint: format!("http://{host}{PATH}"),
            token: token.clone(),
        };
        let (mock_listener, mocks) = MockService::bind().await?;
        let mocks = Arc::new(mocks);
        let registration = MockProxyRegistration {
            network: network.clone(),
            service: Arc::downgrade(&mocks),
        };
        network.attach_mock_proxy(registration.service.clone());
        let context = Arc::new(Context {
            network,
            access: Access { host, token },
            mocks,
            open_draft: Box::new(open_draft),
        });
        let mocks = context.mocks.clone();
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _registration = registration;
            tokio::select! {
                _ = &mut stopped => {},
                _ = serve(listener, move |request| {
                    let context = context.clone();
                    async move { handle(request, &context).await }
                }) => {},
                _ = serve(mock_listener, move |request| {
                    let mocks = mocks.clone();
                    async move { mocks.handle(request).await }
                }) => {},
            }
        });
        Ok(Self {
            connection,
            stop: Some(stop),
            task,
        })
    }

    pub fn info(&self) -> Option<ConnectionInfo> {
        (!self.task.is_finished()).then(|| self.connection.clone())
    }

    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let _ = (&mut self.task).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve<F, Fut>(listener: TcpListener, handler: F)
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = HttpResponse> + Send + 'static,
{
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = connections.join_next(), if !connections.is_empty() => {},
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let Ok((socket, _)) = accepted else { break };
                let handler = handler.clone();
                connections.spawn(async move {
                    let service = service_fn(|request| {
                        let reply = handler(request);
                        async { Ok::<_, Infallible>(reply.await) }
                    });
                    let mut server = http1::Builder::new();
                    server.keep_alive(false);
                    let _ = tokio::time::timeout(mock::REQUEST_TIMEOUT + Duration::from_secs(5),
                        server.serve_connection(TokioIo::new(socket), service)).await;
                });
            }
        }
    }
}

fn random_token() -> Result<String, String> {
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|error| format!("无法生成访问令牌：{error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(random))
}

struct Context {
    network: Arc<Shared>,
    access: Access,
    mocks: Arc<mock::MockService>,
    open_draft: Box<dyn Fn(DesktopDraft) -> Result<(), String> + Send + Sync>,
}

struct Access {
    host: String,
    token: String,
}

impl Access {
    fn allows(&self, uri: &hudsucker::hyper::Uri, headers: &HeaderMap) -> bool {
        !headers.contains_key(header::ORIGIN)
            && headers.get_all(header::HOST).iter().count() == 1
            && headers
                .get(header::HOST)
                .and_then(|host| host.to_str().ok())
                == Some(&self.host)
            && uri.authority().is_none()
    }

    fn authenticate(&self, headers: &HeaderMap) -> bool {
        let Some((scheme, value)) = headers
            .get(header::AUTHORIZATION)
            .and_then(|header| header.to_str().ok())
            .and_then(|header| header.split_once(' '))
        else {
            return false;
        };
        scheme.eq_ignore_ascii_case("Bearer") && value == self.token
    }
}

fn unauthorized() -> HttpResponse {
    let mut reply = response(StatusCode::UNAUTHORIZED, None);
    reply.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        "Bearer realm=\"Hopxy\"".parse().expect("bearer challenge"),
    );
    reply
}

async fn handle(request: Request<Incoming>, context: &Context) -> HttpResponse {
    let (parts, body) = request.into_parts();
    let headers = &parts.headers;
    if !context.access.allows(&parts.uri, headers) {
        return response(StatusCode::FORBIDDEN, None);
    }
    if parts.uri.path() != PATH || parts.uri.query().is_some() {
        return response(StatusCode::NOT_FOUND, None);
    }
    if !context.access.authenticate(headers) {
        return unauthorized();
    }
    if parts.method != Method::POST {
        let mut reply = response(StatusCode::METHOD_NOT_ALLOWED, None);
        reply
            .headers_mut()
            .insert(header::ALLOW, "POST".parse().expect("allow header"));
        return reply;
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    if !content_type.is_some_and(|value| {
        value
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    }) {
        return response(StatusCode::UNSUPPORTED_MEDIA_TYPE, None);
    }
    let body = match Limited::new(body, BODY_LIMIT).collect().await {
        Ok(body) => body.to_bytes(),
        Err(error) if error.is::<LengthLimitError>() => {
            return response(StatusCode::PAYLOAD_TOO_LARGE, None)
        }
        Err(_) => return response(StatusCode::BAD_REQUEST, None),
    };
    match serde_json::from_slice(&body) {
        Ok(message) => rpc(message, headers, context).await,
        Err(_) => rpc_error(StatusCode::BAD_REQUEST, &Value::Null, -32700, "Parse error"),
    }
}

async fn rpc(message: Value, headers: &HeaderMap, context: &Context) -> HttpResponse {
    let id = message.get("id");
    let valid_id = id.is_none_or(|value| value.is_string() || value.is_i64() || value.is_u64());
    let Some(method) = message
        .get("method")
        .and_then(Value::as_str)
        .filter(|_| message["jsonrpc"] == "2.0" && valid_id)
    else {
        return rpc_error(
            StatusCode::BAD_REQUEST,
            &Value::Null,
            -32600,
            "Invalid request",
        );
    };
    let params = message.get("params");
    let version = headers
        .get(VERSION_HEADER)
        .and_then(|value| value.to_str().ok());
    let modern_meta = params.and_then(|params| params.get("_meta"));
    let modern = modern_meta.is_some_and(|meta| meta.get(VERSION_META).is_some())
        || version.is_some_and(|version| version >= MODERN_VERSION);

    let Some(id) = id else {
        return response(StatusCode::ACCEPTED, None);
    };
    if params.is_some_and(|params| !params.is_object()) {
        return rpc_error(StatusCode::BAD_REQUEST, id, -32602, "Invalid params");
    }
    let params = params.unwrap_or(&Value::Null);
    let legacy_versions = &SUPPORTED_VERSIONS[1..];
    if modern {
        if let Some(reply) = check_modern_headers(headers, version, method, params, id) {
            return reply;
        }
    } else if headers.contains_key(VERSION_HEADER)
        && !version.is_some_and(|version| legacy_versions.contains(&version))
    {
        return rpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32600,
            "Unsupported MCP-Protocol-Version header",
        );
    }

    let server_info =
        json!({"name": "hopxy", "title": "Hopxy", "version": env!("CARGO_PKG_VERSION")});
    let capabilities = json!({"tools": {}});
    let mut result = match method {
        "server/discover" if modern => json!({
            "supportedVersions": SUPPORTED_VERSIONS,
            "capabilities": capabilities,
        }),
        "initialize" if !modern => {
            let Some(requested) = params["protocolVersion"].as_str() else {
                return rpc_error(
                    StatusCode::BAD_REQUEST,
                    id,
                    -32602,
                    "Expected protocolVersion",
                );
            };
            let negotiated = legacy_versions
                .iter()
                .copied()
                .find(|version| *version == requested)
                .unwrap_or(legacy_versions[0]);
            json!({"protocolVersion": negotiated, "capabilities": capabilities, "serverInfo": server_info})
        }
        "ping" if !modern => json!({}),
        "tools/list" => {
            let mut tools = vec![capture_tool(), request_draft_tool()];
            tools.extend(capture_detail_tools());
            tools.extend(rule_tools());
            tools.extend(response_breakpoint_tools());
            tools.extend(mock::tools());
            json!({"tools": tools})
        }
        "tools/call" => {
            match call_tool(params, context, version == Some(TEXT_ONLY_VERSION)).await {
                Ok(result) => result,
                Err(reason) => return rpc_error(StatusCode::BAD_REQUEST, id, -32602, reason),
            }
        }
        _ => {
            return rpc_error(
                if modern {
                    StatusCode::NOT_FOUND
                } else {
                    StatusCode::OK
                },
                id,
                -32601,
                "Method not found",
            )
        }
    };
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({(SERVER_INFO_META): server_info});
    }
    response(
        StatusCode::OK,
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
    )
}

fn check_modern_headers(
    headers: &HeaderMap,
    version: Option<&str>,
    method: &str,
    params: &Value,
    id: &Value,
) -> Option<HttpResponse> {
    let meta = &params["_meta"];
    let Some(requested) = meta[VERSION_META].as_str() else {
        return Some(rpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32602,
            "Missing protocol version metadata",
        ));
    };
    let name_field = match method {
        "tools/call" | "prompts/get" => Some("name"),
        "resources/read" => Some("uri"),
        _ => None,
    };
    if version != Some(requested)
        || headers
            .get("mcp-method")
            .and_then(|value| value.to_str().ok())
            != Some(method)
        || name_field.is_some_and(|field| !matches_name(headers, params[field].as_str()))
    {
        return Some(rpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32020,
            "MCP headers do not match the request",
        ));
    }
    if requested != MODERN_VERSION {
        return Some(response(
            StatusCode::BAD_REQUEST,
            Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code": -32022, "message": "Unsupported protocol version",
                    "data": {"supported": SUPPORTED_VERSIONS, "requested": requested}}
            })),
        ));
    }
    if !meta["io.modelcontextprotocol/clientCapabilities"].is_object() {
        return Some(rpc_error(
            StatusCode::BAD_REQUEST,
            id,
            -32602,
            "Missing client capabilities metadata",
        ));
    }
    None
}

fn matches_name(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let Some(value) = headers
        .get("mcp-name")
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    if let Some(encoded) = value
        .strip_prefix("=?base64?")
        .and_then(|value| value.strip_suffix("?="))
    {
        return base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()
            .is_some_and(|value| expected.is_some_and(|expected| value == expected.as_bytes()));
    }
    Some(value) == expected
}

fn capture_tool() -> Value {
    json!({
        "name": LIST_CAPTURES,
        "description": "Read recent traffic metadata already captured by Hopxy, newest completed first. Returns domains, HTTP status, timing and byte counts.",
        "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
        "inputSchema": {
            "type": "object", "additionalProperties": false,
            "properties": {
                "host": {"type": "string", "minLength": 1, "maxLength": 253, "description": "Exact hostname or IP address, without a port."},
                "status": {"type": "integer", "minimum": 100, "maximum": 999, "description": "HTTP response status code."},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT}
            }
        }
    })
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CaptureQuery {
    host: Option<String>,
    status: Option<u16>,
    limit: Option<usize>,
}

fn capture_detail_tools() -> [Value; 2] {
    let id = json!({"type": "integer", "minimum": 1, "description": "Capture ID returned by list_captures."});
    let annotations = json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false});
    [
        json!({
            "name": GET_CAPTURE,
            "description": "Read one captured request and response, including the full URL, headers, timings and available body previews. Use read_capture_body to read a body in pages.",
            "annotations": annotations,
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {"id": id}}
        }),
        json!({
            "name": READ_CAPTURE_BODY,
            "description": "Read the recorded request or response body at a byte offset. Follow next until it reaches total. Binary pages are base64-encoded.",
            "annotations": annotations,
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id", "section"], "properties": {
                "id": id,
                "section": {"type": "string", "enum": ["request", "response"]},
                "offset": {"type": "integer", "minimum": 0, "default": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_BODY_PAGE, "default": DEFAULT_BODY_PAGE, "description": "Maximum bytes per page."}
            }}
        }),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureLookup {
    id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureBodyQuery {
    id: u64,
    section: Section,
    #[serde(default)]
    offset: u64,
    limit: Option<usize>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RequestDraft {
    method: String,
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: String,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", content = "draft", rename_all = "snake_case")]
pub enum DesktopDraft {
    Request(RequestDraft),
    Rule(Rule),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MappingDraft {
    method: String,
    url: String,
    mock_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BreakpointDraft {
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResponseBreakpointId {
    id: u64,
}

fn response_breakpoint_tools() -> [Value; 2] {
    [
        json!({
            "name": LIST_RESPONSE_BREAKPOINTS,
            "description": "List responses paused by existing Hopxy proxy breakpoints.",
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {}}
        }),
        json!({
            "name": CONTINUE_RESPONSE_BREAKPOINT,
            "description": "Release one already paused Hopxy proxy response unchanged, as if the user clicked Continue in the desktop dialog.",
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["id"], "properties": {
                "id": {"type": "integer", "minimum": 1, "description": "ID from list_response_breakpoints."}
            }}
        }),
    ]
}

fn request_draft_tool() -> Value {
    json!({
        "name": PREPARE_REQUEST,
        "description": "Prepare an HTTP request in the Hopxy desktop editor for the user to review and send.",
        "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false},
        "inputSchema": {"type": "object", "additionalProperties": false, "required": ["method", "url"], "properties": {
            "method": {"type": "string", "enum": METHODS},
            "url": {"type": "string", "description": "Absolute HTTP or HTTPS URL."},
            "headers": {"type": "object", "additionalProperties": {"type": "string"}},
            "body": {"type": "string", "description": "Raw request body."}
        }}
    })
}

fn rule_tools() -> [Value; 2] {
    let url = json!({"type": "string", "maxLength": MAX_RULE_URL, "description": "Exact original HTTP or HTTPS URL, including any query string."});
    let annotations = json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false});
    [
        json!({
            "name": PREPARE_REQUEST_MAPPING,
            "description": "Open a local mapping draft for the original request in Hopxy. The user reviews and saves it in the desktop editor.",
            "annotations": annotations,
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["method", "url"], "properties": {
                "method": {"type": "string", "enum": METHODS},
                "url": url,
                "mockPath": {"type": "string", "description": "Optional existing local mock path for the same method. Its response is copied into the draft."}
            }}
        }),
        json!({
            "name": PREPARE_RESPONSE_BREAKPOINT,
            "description": "Open a response breakpoint draft for the original URL. The user reviews and saves it in Hopxy, then handles pauses in the desktop editor.",
            "annotations": annotations,
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["url"], "properties": {"url": url}}
        }),
    ]
}

async fn call_tool(
    params: &Value,
    context: &Context,
    legacy_text_only: bool,
) -> Result<Value, &'static str> {
    let empty = serde_json::Map::new();
    let arguments = params
        .get("arguments")
        .map(|value| value.as_object().ok_or("Expected an arguments object"))
        .transpose()?
        .unwrap_or(&empty);
    let data = match params["name"].as_str() {
        Some(LIST_CAPTURES) => capture_data(arguments, &context.network)?,
        Some(GET_CAPTURE) => capture_detail(arguments, &context.network)?,
        Some(READ_CAPTURE_BODY) => read_capture_body(arguments, context.network.clone()).await?,
        Some(PREPARE_REQUEST) => {
            show_draft(context, DesktopDraft::Request(request_draft(arguments)?))?
        }
        Some(PREPARE_REQUEST_MAPPING) => show_draft(
            context,
            DesktopDraft::Rule(mapping_draft(arguments, &context.mocks)?),
        )?,
        Some(PREPARE_RESPONSE_BREAKPOINT) => {
            show_draft(context, DesktopDraft::Rule(breakpoint_draft(arguments)?))?
        }
        Some(LIST_RESPONSE_BREAKPOINTS) if arguments.is_empty() => {
            json!({"breakpoints": context.network.response_breakpoints()})
        }
        Some(LIST_RESPONSE_BREAKPOINTS) => {
            return Err("list_response_breakpoints does not take arguments")
        }
        Some(CONTINUE_RESPONSE_BREAKPOINT) => {
            let query: ResponseBreakpointId = parse_arguments(arguments)?;
            json!({"continued": context.network.continue_response_breakpoint(query.id)})
        }
        Some(name) => context.mocks.call(name, arguments).await?,
        None => return Err("Unknown tool"),
    };
    let mut result =
        json!({"content": [{"type": "text", "text": data.to_string()}], "isError": false});
    if !legacy_text_only {
        result["structuredContent"] = data;
    }
    Ok(result)
}

type Arguments = serde_json::Map<String, Value>;

fn parse_arguments<T: serde::de::DeserializeOwned>(
    arguments: &Arguments,
) -> Result<T, &'static str> {
    T::deserialize(Value::Object(arguments.clone())).map_err(|_| "Invalid tool arguments")
}

fn request_draft(arguments: &Arguments) -> Result<RequestDraft, &'static str> {
    let mut draft: RequestDraft = parse_arguments(arguments)?;
    if !METHODS.contains(&draft.method.as_str()) {
        return Err("Unsupported HTTP method");
    }
    draft.url = tooling::http_uri(&draft.url)
        .map_err(|_| "Expected an HTTP or HTTPS URL without credentials or a fragment")?
        .to_string();
    if draft.headers.iter().any(|(name, value)| {
        header::HeaderName::from_bytes(name.as_bytes()).is_err()
            || header::HeaderValue::from_str(value).is_err()
    }) {
        return Err("Invalid HTTP request header");
    }
    Ok(draft)
}

fn rule_url(url: &str) -> Result<hudsucker::hyper::Uri, &'static str> {
    let uri = tooling::http_uri(url).map_err(|_| "Expected an exact HTTP or HTTPS URL")?;
    let pattern = uri.to_string();
    if pattern.len() > MAX_RULE_URL || pattern.contains('*') {
        return Err("Expected an exact URL without wildcards, up to 2048 bytes");
    }
    Ok(uri)
}

fn mapping_draft(arguments: &Arguments, mocks: &mock::MockService) -> Result<Rule, &'static str> {
    let draft: MappingDraft = parse_arguments(arguments)?;
    if !METHODS.contains(&draft.method.as_str()) {
        return Err("Unsupported HTTP method");
    }
    let uri = rule_url(&draft.url)?;
    let message = match draft.mock_path {
        Some(path) => mocks.response_message(&draft.method, &path)?,
        None => "HTTP/1.1 200 OK\nContent-Type: text/plain; charset=utf-8\n\n".into(),
    };
    Ok(Rule {
        kind: ToolKind::Local,
        enabled: true,
        pattern: uri.to_string(),
        local_mapping: Some(LocalMapping {
            name: uri.path().to_owned(),
            method: draft.method,
            match_style: MatchStyle::Exact,
            source: Source::Response,
            message,
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn breakpoint_draft(arguments: &Arguments) -> Result<Rule, &'static str> {
    let draft: BreakpointDraft = parse_arguments(arguments)?;
    Ok(Rule {
        kind: ToolKind::Breakpoint,
        enabled: true,
        pattern: rule_url(&draft.url)?.to_string(),
        stage: "response".into(),
        ..Default::default()
    })
}

fn show_draft(context: &Context, draft: DesktopDraft) -> Result<Value, &'static str> {
    let state = match &draft {
        DesktopDraft::Request(_) => "draft_opened",
        DesktopDraft::Rule(_) => "draft_queued",
    };
    (context.open_draft)(draft).map_err(|_| "Could not open the desktop editor")?;
    Ok(json!({"state": state}))
}

fn capture_data(arguments: &Arguments, network: &Shared) -> Result<Value, &'static str> {
    if arguments.values().any(Value::is_null) {
        return Err("Invalid capture query");
    }
    let query: CaptureQuery = parse_arguments(arguments)?;
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit)
        || query
            .status
            .is_some_and(|status| !(100..=999).contains(&status))
        || query
            .host
            .as_ref()
            .is_some_and(|host| host.trim().is_empty() || host.len() > 253)
    {
        return Err("Capture query is out of range");
    }
    Ok(json!({
        "capturing": network.capturing.load(Ordering::Acquire),
        "historyLimit": network::CAPTURE_HISTORY_LIMIT,
        "captures": network.recent_captures(query.host.as_deref(), query.status, limit),
    }))
}

fn capture_detail(arguments: &Arguments, network: &Shared) -> Result<Value, &'static str> {
    let query: CaptureLookup = parse_arguments(arguments)?;
    let capture = network
        .capture_detail(query.id)
        .ok_or("Capture is no longer in the recent history")?;
    serde_json::to_value(capture.as_ref()).map_err(|_| "Could not serialize capture details")
}

async fn read_capture_body(
    arguments: &Arguments,
    network: Arc<Shared>,
) -> Result<Value, &'static str> {
    let query: CaptureBodyQuery = parse_arguments(arguments)?;
    let limit = query.limit.unwrap_or(DEFAULT_BODY_PAGE);
    if !(1..=MAX_BODY_PAGE).contains(&limit) {
        return Err("Body page limit is out of range");
    }
    let page = tokio::task::spawn_blocking(move || {
        network.capture_content_page(query.id, query.section, query.offset, limit)
    })
    .await
    .map_err(|_| "Could not read the capture body")?
    .map_err(|_| "The capture body could not be read or has been removed")?;
    serde_json::to_value(page).map_err(|_| "Could not serialize the capture body")
}

fn rpc_error(status: StatusCode, id: &Value, code: i32, message: &str) -> HttpResponse {
    response(
        status,
        Some(json!({
            "jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}
        })),
    )
}

fn response(status: StatusCode, body: Option<Value>) -> HttpResponse {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "no-store");
    let bytes = if let Some(body) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Bytes::from(body.to_string())
    } else {
        Bytes::new()
    };
    builder.body(Full::new(bytes)).expect("MCP response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::certificate::Authority;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        sync::mpsc,
    };

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
    }

    fn post(client: &reqwest::Client, connection: &ConnectionInfo) -> reqwest::RequestBuilder {
        client
            .post(&connection.endpoint)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
    }

    async fn json_response(response: reqwest::Response) -> Value {
        serde_json::from_str(&response.text().await.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn serves_local_mock_requests_and_opens_real_request_drafts() {
        let (drafts, mut received) = mpsc::unbounded_channel();
        let network = Arc::new(Shared::new(|_, _| {}));
        let server = Server::start(network, 0, move |draft| {
            drafts.send(draft).map_err(|error| error.to_string())
        })
        .await
        .unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let call = |name: &str, arguments: Value| {
            post(&client, &connection).bearer_auth(&connection.token).header(VERSION_HEADER, "2025-11-25")
                .body(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string())
        };
        let rule = json!({"method": "POST", "path": "/api/items"});
        let mut definition = rule.clone();
        definition["status"] = json!(201);
        definition["contentType"] = json!("application/json");
        definition["body"] = json!(r#"{"created":true}"#);
        let created = json_response(
            call("upsert_mock", definition.clone())
                .send()
                .await
                .unwrap(),
        )
        .await;
        let mock = &created["result"]["structuredContent"];
        let url = mock["url"].as_str().unwrap();
        let authorization = mock["authorization"].as_str().unwrap();
        assert_eq!(
            client.post(url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .post(url)
                .bearer_auth(&connection.token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let direct = client
            .post(format!("{url}?version=1"))
            .header(header::AUTHORIZATION, authorization)
            .body("test payload")
            .send()
            .await
            .unwrap();
        assert_eq!(direct.status(), StatusCode::CREATED);
        assert_eq!(direct.text().await.unwrap(), r#"{"created":true}"#);

        let mut request = rule.clone();
        request["body"] = json!("test payload");
        let result = json_response(
            call("send_mock_request", request.clone())
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(result["result"]["structuredContent"]["status"], 201);
        assert_eq!(
            result["result"]["structuredContent"]["body"],
            r#"{"created":true}"#
        );
        let remote = call(
            "send_mock_request",
            json!({"method": "GET", "path": "https://example.test/api"}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(remote.status(), StatusCode::BAD_REQUEST);

        definition["status"] = json!(503);
        assert_eq!(
            call("upsert_mock", definition)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let listed = json_response(call("list_mocks", json!({})).send().await.unwrap()).await;
        assert_eq!(
            listed["result"]["structuredContent"]["mocks"][0]["status"],
            503
        );
        let removed = json_response(call("delete_mock", rule).send().await.unwrap()).await;
        assert_eq!(removed["result"]["structuredContent"]["removed"], true);
        let missing = json_response(call("send_mock_request", request).send().await.unwrap()).await;
        assert_eq!(missing["result"]["structuredContent"]["status"], 404);

        let draft = call(
            "prepare_request",
            json!({"method": "POST", "url": "https://example.test/api?q=test",
            "headers": {"Content-Type": "application/json"}, "body": r#"{"item":1}"#}),
        )
        .send()
        .await
        .unwrap();
        let draft = json_response(draft).await;
        assert_eq!(
            draft["result"]["structuredContent"]["state"],
            "draft_opened"
        );
        let DesktopDraft::Request(opened) = received.try_recv().unwrap() else {
            panic!("expected a request draft");
        };
        assert_eq!(opened.url, "https://example.test/api?q=test");
        assert_eq!(opened.headers["Content-Type"], "application/json");
        assert_eq!(opened.body, r#"{"item":1}"#);
        server.stop().await;
        assert!(client
            .post(url)
            .header(header::AUTHORIZATION, authorization)
            .send()
            .await
            .is_err());
    }

    #[tokio::test]
    async fn lists_and_prepares_mapping_and_response_breakpoint_drafts() {
        let (drafts, mut received) = mpsc::unbounded_channel();
        let network = Arc::new(Shared::new(|_, _| {}));
        let server = Server::start(network.clone(), 0, move |draft| {
            drafts.send(draft).map_err(|error| error.to_string())
        })
        .await
        .unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let post_rpc = |method: &str, params: Value| {
            post(&client, &connection)
                .bearer_auth(&connection.token)
                .body(
                    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
                        .to_string(),
                )
        };
        let call = |name: &str, arguments: Value| {
            post_rpc("tools/call", json!({"name": name, "arguments": arguments}))
        };
        let listed = json_response(post_rpc("tools/list", json!({})).send().await.unwrap()).await;
        let listed = listed["result"]["tools"].as_array().unwrap();
        for name in [PREPARE_REQUEST_MAPPING, PREPARE_RESPONSE_BREAKPOINT] {
            assert!(listed.iter().any(|tool| tool["name"] == name));
        }

        let mock_path = "/items";
        let mock = json!({"method": "POST", "path": mock_path, "status": 201,
            "contentType": "application/json", "body": r#"{"created":true}"#});
        assert_eq!(
            call("upsert_mock", mock).send().await.unwrap().status(),
            StatusCode::OK
        );
        let original = "https://example.test/api/items?edition=1";
        let draft = call(
            PREPARE_REQUEST_MAPPING,
            json!({"url": original, "method": "POST", "mockPath": mock_path}),
        );
        assert_eq!(
            json_response(draft.send().await.unwrap()).await["result"]["structuredContent"]
                ["state"],
            "draft_queued"
        );
        let DesktopDraft::Rule(mapping) = received.try_recv().unwrap() else {
            panic!("expected a mapping draft")
        };
        assert_eq!(mapping.kind, ToolKind::Local);
        assert_eq!(mapping.pattern, original);
        let config = mapping.local_mapping.unwrap();
        assert_eq!(config.method, "POST");
        assert_eq!(config.match_style, MatchStyle::Exact);
        assert_eq!(config.source, Source::Response);
        assert_eq!(
            config.message,
            "HTTP/1.1 201 Created\nContent-Type: application/json\n\n{\"created\":true}"
        );

        let breakpoint = call(PREPARE_RESPONSE_BREAKPOINT, json!({"url": original}))
            .send()
            .await
            .unwrap();
        assert_eq!(breakpoint.status(), StatusCode::OK);
        let DesktopDraft::Rule(breakpoint) = received.try_recv().unwrap() else {
            panic!("expected a breakpoint draft")
        };
        assert_eq!(breakpoint.kind, ToolKind::Breakpoint);
        assert_eq!(breakpoint.stage, "response");
        assert_eq!(breakpoint.pattern, original);
        let invalid = call(
            PREPARE_RESPONSE_BREAKPOINT,
            json!({"url": "https://example.test/*"}),
        );
        assert_eq!(
            invalid.send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(received.try_recv().is_err());
        assert!(network.tools().config.rules.is_empty());
    }

    #[tokio::test]
    async fn local_endpoint_requires_a_token_and_rejects_foreign_origins() {
        let network = Arc::new(Shared::new(|_, _| {}));
        let server = Server::start(network.clone(), 0, |_| Ok(())).await.unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}).to_string();
        let request = || post(&client, &connection).body(ping.clone());
        assert_eq!(
            request().send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request()
                .bearer_auth("bad-token")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        for (name, value) in [
            (header::ORIGIN, "https://example.test"),
            (header::HOST, "example.test"),
        ] {
            let reply = request()
                .bearer_auth(&connection.token)
                .header(name, value)
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status(), StatusCode::FORBIDDEN);
        }
        let reply = client
            .get(&connection.endpoint)
            .bearer_auth(&connection.token)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::METHOD_NOT_ALLOWED);
        let reply = post(&client, &connection)
            .bearer_auth(&connection.token)
            .body(" ".repeat(BODY_LIMIT + 1))
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(Server::start(network.clone(), connection.port, |_| Ok(()))
            .await
            .is_err());

        server.stop().await;
        assert!(request().send().await.is_err());
        let restarted = Server::start(network, connection.port, |_| Ok(()))
            .await
            .unwrap();
        assert_ne!(restarted.info().unwrap().token, connection.token);
        let reply = request()
            .bearer_auth(&connection.token)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn manages_mock_breakpoints_and_cleanup_through_mcp() {
        let network = Arc::new(Shared::new(|_, _| {}));
        let server = Server::start(network, 0, |_| Ok(())).await.unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let call = |name: &str, arguments: Value| {
            post(&client, &connection).bearer_auth(&connection.token)
                .body(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string())
        };
        let mock = json!({"method": "GET", "path": "/content"});
        let mut definition = mock.clone();
        definition["status"] = json!(201);
        definition["body"] = json!("original mock body");
        let result = call("upsert_mock", definition.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::OK);
        for action in ["continue", "disable", "delete"] {
            let mut config = mock.clone();
            config["enabled"] = json!(true);
            config["responseBreakpoint"] = json!(true);
            assert_eq!(
                call("configure_mock", config)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
            let pending_request = call("send_mock_request", mock.clone());
            let pending_request =
                tokio::spawn(
                    async move { json_response(pending_request.send().await.unwrap()).await },
                );
            let breakpoint = tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let listed = json_response(
                        call("list_mock_breakpoints", json!({}))
                            .send()
                            .await
                            .unwrap(),
                    )
                    .await;
                    if let Some(hit) = listed["result"]["structuredContent"]["breakpoints"]
                        .as_array()
                        .unwrap()
                        .first()
                    {
                        break hit.clone();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(breakpoint["path"], "/content");
            assert_eq!(breakpoint["status"], 201);
            assert!(!pending_request.is_finished());
            let response = match action {
                "continue" => call("continue_mock_response", json!({"id": breakpoint["id"]})),
                "disable" => {
                    let mut config = mock.clone();
                    config["enabled"] = json!(false);
                    call("configure_mock", config)
                }
                _ => call("delete_mock", mock.clone()),
            }
            .send()
            .await
            .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let result = pending_request.await.unwrap();
            let result = &result["result"]["structuredContent"];
            assert_eq!(result["status"], 201);
            assert_eq!(result["body"], "original mock body");
            let listed = json_response(
                call("list_mock_breakpoints", json!({}))
                    .send()
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(
                listed["result"]["structuredContent"]["breakpoints"],
                json!([])
            );
            if action != "continue" {
                let missing = json_response(
                    call("send_mock_request", mock.clone())
                        .send()
                        .await
                        .unwrap(),
                )
                .await;
                assert_eq!(missing["result"]["structuredContent"]["status"], 404);
            }
        }
    }

    #[tokio::test]
    async fn manages_proxy_rules_for_its_mock_listener_through_mcp() {
        let (signal, mut paused) = mpsc::unbounded_channel();
        let network = Arc::new(Shared::new(|_, _| {}).with_breakpoints(move |hit, _| {
            if let Some(hit) = hit {
                let _ = signal.send(hit);
            }
        }));
        network.capturing.store(true, Ordering::Release);
        let root = tempfile::tempdir().unwrap();
        let proxy = network::launch(
            network.clone(),
            Authority::load(root.path()).unwrap(),
            network::loopback(0),
        )
        .await
        .unwrap();
        let through_proxy = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let server = Server::start(network.clone(), 0, |_| Ok(())).await.unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let call = |name: &str, arguments: Value| {
            post(&client, &connection).bearer_auth(&connection.token)
                .body(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string())
        };
        let source = json_response(
            call(
                "upsert_mock",
                json!({"method": "GET", "path": "/source", "body": "original"}),
            )
            .send()
            .await
            .unwrap(),
        )
        .await;
        let source = &source["result"]["structuredContent"];
        let url = source["url"].as_str().unwrap();
        let auth = source["authorization"].as_str().unwrap();
        assert_eq!(
            call(
                "upsert_mock",
                json!({"method": "GET", "path": "/target", "status": 202, "body": "replacement"})
            )
            .send()
            .await
            .unwrap()
            .status(),
            StatusCode::OK
        );
        let invalid = call(
            "upsert_mock_proxy_rule",
            json!({"method": "GET", "path": "/source", "mockPath": "http://example.test/"}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let rule = json!({"method": "GET", "path": "/source", "mockPath": "/target", "responseBreakpoint": true, "enabled": false});
        assert_eq!(
            call("upsert_mock_proxy_rule", rule)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let request = || through_proxy.get(url).header(header::AUTHORIZATION, auth);
        let original = request().send().await.unwrap();
        assert_eq!(original.text().await.unwrap(), "original");

        let toggle = |enabled| {
            call(
                "set_mock_proxy_rule_enabled",
                json!({"method": "GET", "path": "/source", "enabled": enabled}),
            )
        };
        let enabled = json_response(toggle(true).send().await.unwrap()).await;
        assert_eq!(enabled["result"]["structuredContent"]["enabled"], true);
        let direct = client
            .get(url)
            .header(header::AUTHORIZATION, auth)
            .send()
            .await
            .unwrap();
        assert_eq!(direct.text().await.unwrap(), "original");
        assert_eq!(
            through_proxy.get(url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let pending = request();
        let pending = tokio::spawn(async move { pending.send().await.unwrap() });
        let hit = tokio::time::timeout(Duration::from_secs(2), paused.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(hit.stage, "response");
        assert_eq!(hit.url, url);
        assert_eq!(hit.status, 202);
        let resumed = json_response(
            call(CONTINUE_RESPONSE_BREAKPOINT, json!({"id": hit.id}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(resumed["result"]["structuredContent"]["continued"], true);
        let mapped = pending.await.unwrap();
        assert_eq!(mapped.status(), StatusCode::ACCEPTED);
        assert_eq!(mapped.text().await.unwrap(), "replacement");

        assert_eq!(toggle(false).send().await.unwrap().status(), StatusCode::OK);
        assert_eq!(
            request().send().await.unwrap().text().await.unwrap(),
            "original"
        );
        assert_eq!(toggle(true).send().await.unwrap().status(), StatusCode::OK);
        let deleted = json_response(
            call(
                "delete_mock_proxy_rule",
                json!({"method": "GET", "path": "/source"}),
            )
            .send()
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(deleted["result"]["structuredContent"]["removed"], true);
        let listed = json_response(
            call("list_mock_proxy_rules", json!({}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(listed["result"]["structuredContent"]["rules"], json!([]));
        assert_eq!(
            request().send().await.unwrap().text().await.unwrap(),
            "original"
        );
        assert!(network.tools().config.rules.is_empty());
        server.stop().await;
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn continues_an_existing_proxy_response_without_editing_it() {
        use crate::tooling::{Breakpoint, Decision, RuntimeTools, ToolConfig};

        let (signal, mut paused) = mpsc::unbounded_channel::<Breakpoint>();
        let network = Arc::new(Shared::new(|_, _| {}).with_breakpoints(move |hit, _| {
            if let Some(hit) = hit {
                let _ = signal.send(hit);
            }
        }));
        network.capturing.store(true, Ordering::Release);
        let origin = TcpListener::bind(network::loopback(0)).await.unwrap();
        let url = format!("http://{}/fixture", origin.local_addr().unwrap());
        let origin_task = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 7\r\nX-Fixture: original\r\nConnection: close\r\n\r\nfixture").await.unwrap();
        });
        network.set_tools(
            RuntimeTools::new(ToolConfig {
                rules: vec![Rule {
                    kind: ToolKind::Breakpoint,
                    enabled: true,
                    pattern: url.clone(),
                    stage: "both".into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .unwrap(),
        );
        let root = tempfile::tempdir().unwrap();
        let proxy = network::launch(
            network.clone(),
            Authority::load(root.path()).unwrap(),
            network::loopback(0),
        )
        .await
        .unwrap();
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let request = tokio::spawn(async move { browser.get(url).send().await.unwrap() });
        let server = Server::start(network.clone(), 0, |_| Ok(())).await.unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let call = |name: &str, arguments: Value| {
            post(&client, &connection).bearer_auth(&connection.token)
                .body(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string())
        };
        let before = tokio::time::timeout(Duration::from_secs(2), paused.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(before.stage, "request");
        let continued = json_response(
            call(CONTINUE_RESPONSE_BREAKPOINT, json!({"id": before.id}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(continued["result"]["structuredContent"]["continued"], false);
        network.resume(before.id, Decision::default()).unwrap();
        let after = tokio::time::timeout(Duration::from_secs(2), paused.recv())
            .await
            .unwrap()
            .unwrap();
        let listed = json_response(
            call(LIST_RESPONSE_BREAKPOINTS, json!({}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            listed["result"]["structuredContent"]["breakpoints"][0]["id"],
            after.id
        );
        assert_eq!(
            listed["result"]["structuredContent"]["breakpoints"][0]["status"],
            202
        );
        let invalid = call(
            CONTINUE_RESPONSE_BREAKPOINT,
            json!({"id": after.id, "status": 200}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let continued = json_response(
            call(CONTINUE_RESPONSE_BREAKPOINT, json!({"id": after.id}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(continued["result"]["structuredContent"]["continued"], true);
        let original = request.await.unwrap();
        assert_eq!(original.status(), StatusCode::ACCEPTED);
        assert_eq!(original.headers()["x-fixture"], "original");
        assert_eq!(original.text().await.unwrap(), "fixture");
        origin_task.await.unwrap();
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn streamable_http_reads_real_proxy_summaries_and_full_capture_data() {
        const REQUEST_BODY: &str = "private-input";
        let (signal, mut published) = mpsc::channel(1);
        let network = Arc::new(Shared::new(move |_, _| {
            let _ = signal.try_send(());
        }));
        network.capturing.store(true, Ordering::Release);
        let data = tempfile::tempdir().unwrap();
        let proxy = network::launch(
            network.clone(),
            Authority::load(data.path()).unwrap(),
            network::loopback(0),
        )
        .await
        .unwrap();
        let origin = TcpListener::bind(network::loopback(0)).await.unwrap();
        let url = format!(
            "http://{}/private-path?token=private-query",
            origin.local_addr().unwrap()
        );
        let response_body = "private-output".repeat(6000);
        let origin_body = response_body.clone();
        let origin_task = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let mut received = [0; REQUEST_BODY.len()];
            socket.read_exact(&mut received).await.unwrap();
            assert_eq!(received, REQUEST_BODY.as_bytes());
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Fixture: private-response-header\r\nConnection: close\r\n\r\n", origin_body.len());
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(origin_body.as_bytes()).await.unwrap();
        });
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let reply = browser
            .post(&url)
            .header(header::AUTHORIZATION, "Bearer private-header")
            .body(REQUEST_BODY)
            .send()
            .await
            .unwrap();
        assert_eq!(reply.text().await.unwrap(), response_body);
        origin_task.await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), published.recv())
            .await
            .unwrap()
            .unwrap();

        let server = Server::start(network.clone(), 0, |_| Ok(())).await.unwrap();
        let connection = server.info().unwrap();
        let client = client();
        let request = || post(&client, &connection).bearer_auth(&connection.token);
        let initialized = request().body(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
        }).to_string()).send().await.unwrap();
        assert_eq!(
            json_response(initialized).await["result"]["protocolVersion"],
            "2025-11-25"
        );
        let notification = request()
            .header(VERSION_HEADER, "2025-11-25")
            .body(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(notification.status(), StatusCode::ACCEPTED);
        assert!(notification.bytes().await.unwrap().is_empty());

        let modern = |method: &str, mut params: Value| {
            params["_meta"] = json!({(VERSION_META): MODERN_VERSION, "io.modelcontextprotocol/clientCapabilities": {}});
            request()
                .header(VERSION_HEADER, MODERN_VERSION)
                .header("Mcp-Method", method)
                .body(
                    json!({"jsonrpc": "2.0", "id": "modern", "method": method, "params": params})
                        .to_string(),
                )
        };
        let discovered =
            json_response(modern("server/discover", json!({})).send().await.unwrap()).await;
        assert_eq!(discovered["result"]["supportedVersions"][0], MODERN_VERSION);
        let listed = json_response(modern("tools/list", json!({})).send().await.unwrap()).await;
        assert_eq!(
            listed["result"]["tools"][0]["annotations"]["readOnlyHint"],
            true
        );
        let call = || {
            modern(
                "tools/call",
                json!({"name": LIST_CAPTURES, "arguments": {"host": "127.0.0.1", "status": 200, "limit": 1}}),
            )
        };
        let reply = call()
            .header("Mcp-Name", "different_tool")
            .send()
            .await
            .unwrap();
        assert_eq!(json_response(reply).await["error"]["code"], -32020);
        let listed = json_response(
            call()
                .header("Mcp-Name", LIST_CAPTURES)
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(listed["result"]["resultType"], "complete");
        let summary = &listed["result"]["structuredContent"]["captures"][0];
        assert_eq!(summary["host"], "127.0.0.1");
        assert_eq!(summary["status"], 200);
        assert_eq!(summary["responseBytes"], response_body.len());
        assert!(!listed.to_string().contains("private-"));

        let id = summary["id"].as_u64().unwrap();
        let capture_call = |name: &str, arguments: Value| {
            modern("tools/call", json!({"name": name, "arguments": arguments}))
                .header("Mcp-Name", name)
        };
        let details = json_response(
            capture_call(GET_CAPTURE, json!({"id": id}))
                .send()
                .await
                .unwrap(),
        )
        .await;
        let details = &details["result"]["structuredContent"];
        assert_eq!(details["url"], url);
        assert_eq!(details["method"], "POST");
        assert!(details["headers"]
            .as_array()
            .unwrap()
            .contains(&json!(["authorization", "Bearer private-header"])));
        assert!(details["responseHeaders"]
            .as_array()
            .unwrap()
            .contains(&json!(["x-fixture", "private-response-header"])));
        assert_eq!(details["requestBody"], REQUEST_BODY);
        assert_eq!(details["responseBodyStored"], true);
        assert!(details["headerMs"].is_number());

        let page = |section: &str, offset: usize, limit: usize| {
            capture_call(
                READ_CAPTURE_BODY,
                json!({"id": id, "section": section, "offset": offset, "limit": limit}),
            )
        };
        let request_body = json_response(page("request", 0, 32).send().await.unwrap()).await;
        let request_body = &request_body["result"]["structuredContent"];
        assert_eq!(request_body["data"], REQUEST_BODY);
        assert_eq!(request_body["next"], REQUEST_BODY.len());
        let first = json_response(page("response", 0, 11).send().await.unwrap()).await;
        let first = &first["result"]["structuredContent"];
        assert_eq!(first["data"], &response_body[..11]);
        assert_eq!(first["next"], 11);
        assert_eq!(first["total"], response_body.len());
        let last_offset = response_body.len() - 7;
        let last = json_response(page("response", last_offset, 11).send().await.unwrap()).await;
        let last = &last["result"]["structuredContent"];
        assert_eq!(last["data"], &response_body[last_offset..]);
        assert_eq!(last["next"], response_body.len());
        network.discard_captures(&[id]);
        assert_eq!(
            capture_call(GET_CAPTURE, json!({"id": id}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            page("response", 0, 11).send().await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        let listed = json_response(
            call()
                .header("Mcp-Name", LIST_CAPTURES)
                .send()
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(listed["result"]["structuredContent"]["captures"], json!([]));
        proxy.shutdown().await;
    }
}
