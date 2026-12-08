use std::{
    collections::BTreeMap,
    convert::Infallible,
    sync::{atomic::Ordering, Arc},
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

use crate::network::{self, Shared};

mod mock;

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
const PREPARE_REQUEST: &str = "prepare_request";
const DEFAULT_LIMIT: usize = 25;
const MAX_LIMIT: usize = 100;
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

impl Server {
    pub async fn start(
        network: Arc<Shared>,
        port: u16,
        open_draft: impl Fn(RequestDraft) -> Result<(), String> + Send + Sync + 'static,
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
        let (mock_listener, mocks) = mock::MockService::bind().await?;
        let context = Arc::new(Context {
            network,
            access: Access { host, token },
            mocks: Arc::new(mocks),
            open_draft: Box::new(open_draft),
        });
        let mocks = context.mocks.clone();
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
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
                    let _ = tokio::time::timeout(Duration::from_secs(10),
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
    open_draft: Box<dyn Fn(RequestDraft) -> Result<(), String> + Send + Sync>,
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
        Some(PREPARE_REQUEST) => open_request(arguments, &context.open_draft)?,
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

fn open_request(
    arguments: &Arguments,
    open_draft: &dyn Fn(RequestDraft) -> Result<(), String>,
) -> Result<Value, &'static str> {
    let mut draft: RequestDraft = parse_arguments(arguments)?;
    if !METHODS.contains(&draft.method.as_str()) {
        return Err("Unsupported HTTP method");
    }
    draft.url = crate::tooling::http_uri(&draft.url)
        .map_err(|_| "Expected an HTTP or HTTPS URL without credentials or a fragment")?
        .to_string();
    if draft.headers.iter().any(|(name, value)| {
        header::HeaderName::from_bytes(name.as_bytes()).is_err()
            || header::HeaderValue::from_str(value).is_err()
    }) {
        return Err("Invalid HTTP request header");
    }
    open_draft(draft).map_err(|_| "Could not open the request editor")?;
    Ok(json!({"state": "draft_opened"}))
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
        let opened = received.try_recv().unwrap();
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
    async fn streamable_http_discovers_tools_and_reads_real_proxy_summaries() {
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
        let origin_task = tokio::spawn(async move {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nprivate-body").await.unwrap();
        });
        let browser = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let reply = browser
            .get(url)
            .header(header::AUTHORIZATION, "Bearer private-header")
            .send()
            .await
            .unwrap();
        assert_eq!(reply.text().await.unwrap(), "private-body");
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
        assert_eq!(summary["responseBytes"], 12);
        assert!(!listed.to_string().contains("private-"));

        network.discard_captures(&[summary["id"].as_u64().unwrap()]);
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
