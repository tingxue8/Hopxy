use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hudsucker::{
    hyper::{body::Incoming, http::header, Method, Request, Response, StatusCode},
    Body,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::oneshot};

use super::{
    parse_arguments, random_token, response, unauthorized, Access, Arguments, HttpResponse, METHODS,
};
use crate::{network, tooling};

const PREFIX: &str = "/mock";
const MAX_ROUTES: usize = 64;
const MAX_PATH: usize = 512;
const MAX_BODY: usize = 32 * 1024;
const MAX_PAUSED: usize = 8;
const PAUSE_TIMEOUT: Duration = Duration::from_secs(30);
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const CONTENT_TYPES: [&str; 2] = ["text/plain", "application/json"];
const UPSERT: &str = "upsert_mock";
const LIST: &str = "list_mocks";
const DELETE: &str = "delete_mock";
const SEND: &str = "send_mock_request";
const CONFIGURE: &str = "configure_mock";
const LIST_BREAKPOINTS: &str = "list_mock_breakpoints";
const CONTINUE: &str = "continue_mock_response";
const UPSERT_PROXY_RULE: &str = "upsert_mock_proxy_rule";
const LIST_PROXY_RULES: &str = "list_mock_proxy_rules";
const SET_PROXY_RULE_ENABLED: &str = "set_mock_proxy_rule_enabled";
const DELETE_PROXY_RULE: &str = "delete_mock_proxy_rule";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MockRequest {
    method: String,
    path: String,
    #[serde(default)]
    body: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    method: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MockOptions {
    method: String,
    path: String,
    enabled: Option<bool>,
    response_breakpoint: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProxyRuleDraft {
    method: String,
    path: String,
    mock_path: Option<String>,
    enabled: Option<bool>,
    #[serde(default)]
    response_breakpoint: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyRuleToggle {
    method: String,
    path: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Definition {
    method: String,
    path: String,
    #[serde(default = "ok_status")]
    status: u16,
    content_type: Option<String>,
    #[serde(default)]
    body: String,
}

fn ok_status() -> u16 {
    200
}

#[derive(Clone)]
struct Stub {
    status: StatusCode,
    content_type: &'static str,
    body: Bytes,
    enabled: bool,
    response_breakpoint: bool,
}

impl Stub {
    fn reply<B>(self, body: impl FnOnce(Bytes) -> B) -> Response<B> {
        Response::builder()
            .status(self.status)
            .header(header::CONTENT_TYPE, self.content_type)
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .body(body(self.body))
            .expect("validated mock response")
    }
}

type RouteKey = (String, String);

struct ProxyRule {
    mock_path: String,
    enabled: bool,
    response_breakpoint: bool,
}

impl ProxyRule {
    fn info(&self, key: &RouteKey) -> Value {
        json!({"method": key.0, "path": key.1, "mockPath": self.mock_path,
            "enabled": self.enabled, "responseBreakpoint": self.response_breakpoint})
    }
}

struct PausedResponse {
    route: RouteKey,
    status: StatusCode,
    resume: oneshot::Sender<()>,
}

#[derive(Default)]
struct MockState {
    routes: BTreeMap<RouteKey, Stub>,
    proxy_rules: BTreeMap<RouteKey, ProxyRule>,
    paused: BTreeMap<u64, PausedResponse>,
    next_id: u64,
}

impl MockState {
    fn continue_route(&mut self, route: &RouteKey) {
        self.paused.retain(|_, reply| &reply.route != route);
    }
}

struct Pause<'a> {
    state: &'a Mutex<MockState>,
    id: u64,
    signal: oneshot::Receiver<()>,
}

impl Drop for Pause<'_> {
    fn drop(&mut self) {
        self.state
            .lock()
            .expect("mock state lock")
            .paused
            .remove(&self.id);
    }
}

pub(crate) struct MockProxyResponse {
    pub response: Response<Body>,
    pub response_breakpoint: bool,
    pub mapped: bool,
}

pub(crate) struct MockService {
    access: Access,
    base_url: String,
    client: reqwest::Client,
    state: Mutex<MockState>,
}

impl MockService {
    pub(super) fn response_message(
        &self,
        method: &str,
        path: &str,
    ) -> Result<String, &'static str> {
        method_and_path(method, path)?;
        let key = (method.to_owned(), path.to_owned());
        let state = self.state.lock().expect("mock state lock");
        let stub = state
            .routes
            .get(&key)
            .ok_or("No mock matches that method and path")?;
        Ok(format!(
            "HTTP/1.1 {} {}\nContent-Type: {}\n\n{}",
            stub.status.as_u16(),
            stub.status.canonical_reason().unwrap_or_default(),
            stub.content_type,
            String::from_utf8_lossy(&stub.body),
        ))
    }

    pub(super) async fn bind() -> Result<(TcpListener, Self), String> {
        let listener = TcpListener::bind(network::loopback(0))
            .await
            .map_err(|error| format!("无法启动本地 Mock 服务：{error}"))?;
        let host = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .to_string();
        let token = random_token()?;
        let service = Self {
            base_url: format!("http://{host}{PREFIX}"),
            access: Access { host, token },
            client: network::api_client().map_err(|error| error.to_string())?,
            state: Mutex::new(MockState::default()),
        };
        Ok((listener, service))
    }

    pub(super) async fn call(
        &self,
        name: &str,
        arguments: &Arguments,
    ) -> Result<Value, &'static str> {
        match name {
            UPSERT => self.upsert(parse_arguments(arguments)?),
            LIST if arguments.is_empty() => Ok(self.list()),
            LIST => Err("list_mocks does not take arguments"),
            DELETE => self.delete(parse_arguments(arguments)?),
            SEND => self.send(parse_arguments(arguments)?).await,
            CONFIGURE => self.configure(parse_arguments(arguments)?),
            LIST_BREAKPOINTS if arguments.is_empty() => Ok(self.list_breakpoints()),
            LIST_BREAKPOINTS => Err("list_mock_breakpoints does not take arguments"),
            CONTINUE => Ok(self.continue_response(parse_arguments(arguments)?)),
            UPSERT_PROXY_RULE => self.upsert_proxy_rule(parse_arguments(arguments)?),
            LIST_PROXY_RULES if arguments.is_empty() => Ok(self.list_proxy_rules()),
            LIST_PROXY_RULES => Err("list_mock_proxy_rules does not take arguments"),
            SET_PROXY_RULE_ENABLED => self.set_proxy_rule_enabled(parse_arguments(arguments)?),
            DELETE_PROXY_RULE => self.delete_proxy_rule(parse_arguments(arguments)?),
            _ => Err("Unknown tool"),
        }
    }

    fn upsert(&self, definition: Definition) -> Result<Value, &'static str> {
        method_and_path(&definition.method, &definition.path)?;
        let status = StatusCode::from_u16(definition.status).map_err(|_| "Invalid HTTP status")?;
        if !(200..=599).contains(&definition.status) {
            return Err("Mock status must be between 200 and 599");
        }
        if definition.body.len() > MAX_BODY {
            return Err("Mock response body exceeds 32 KiB");
        }
        if !definition.body.is_empty() && matches!(definition.status, 204 | 205 | 304) {
            return Err("This HTTP status cannot have a response body");
        }
        let content_type = match definition.content_type.as_deref() {
            None | Some("text/plain") => "text/plain; charset=utf-8",
            Some("application/json") => "application/json",
            Some(_) => return Err("Unsupported mock content type"),
        };
        if content_type == "application/json"
            && !definition.body.is_empty()
            && serde_json::from_str::<Value>(&definition.body).is_err()
        {
            return Err("The mock response body is not valid JSON");
        }
        let mock = json!({"method": definition.method, "path": definition.path, "status": definition.status,
            "url": format!("{}{}", self.base_url, definition.path), "authorization": self.authorization()});
        let key = (definition.method, definition.path);
        let mut state = self.state.lock().expect("mock state lock");
        let previous = state.routes.get(&key);
        if state.routes.len() == MAX_ROUTES && previous.is_none() {
            return Err("The mock server already has 64 routes");
        }
        let stub = Stub {
            status,
            content_type,
            body: Bytes::from(definition.body),
            enabled: previous.is_none_or(|stub| stub.enabled),
            response_breakpoint: previous.is_some_and(|stub| stub.response_breakpoint),
        };
        state.routes.insert(key, stub);
        Ok(mock)
    }

    fn list(&self) -> Value {
        let state = self.state.lock().expect("mock state lock");
        let mocks: Vec<_> = state.routes.iter().map(|((method, path), stub)| json!({
            "method": method, "path": path, "status": stub.status.as_u16(), "contentType": stub.content_type,
            "enabled": stub.enabled, "responseBreakpoint": stub.response_breakpoint,
        })).collect();
        json!({"baseUrl": self.base_url, "authorization": self.authorization(), "mocks": mocks})
    }

    fn delete(&self, route: Route) -> Result<Value, &'static str> {
        method_and_path(&route.method, &route.path)?;
        let key = (route.method, route.path);
        let mut state = self.state.lock().expect("mock state lock");
        let removed = state.routes.remove(&key);
        state.continue_route(&key);
        state.proxy_rules.retain(|(method, path), rule| {
            method != &key.0 || (path != &key.1 && rule.mock_path != key.1)
        });
        Ok(json!({"removed": removed.is_some()}))
    }

    fn upsert_proxy_rule(&self, draft: ProxyRuleDraft) -> Result<Value, &'static str> {
        method_and_path(&draft.method, &draft.path)?;
        let mock_path = draft.mock_path.unwrap_or_else(|| draft.path.clone());
        method_and_path(&draft.method, &mock_path)?;
        let key = (draft.method, draft.path);
        let target = (key.0.clone(), mock_path.clone());
        let mut state = self.state.lock().expect("mock state lock");
        if !state.routes.contains_key(&key) || !state.routes.contains_key(&target) {
            return Err("Create the original and mapped routes on the local Mock listener first");
        }
        let rule = ProxyRule {
            mock_path,
            enabled: draft.enabled.unwrap_or(true),
            response_breakpoint: draft.response_breakpoint,
        };
        let result = rule.info(&key);
        state.proxy_rules.insert(key, rule);
        Ok(result)
    }

    fn list_proxy_rules(&self) -> Value {
        let state = self.state.lock().expect("mock state lock");
        let rules: Vec<_> = state
            .proxy_rules
            .iter()
            .map(|(key, rule)| rule.info(key))
            .collect();
        json!({"baseUrl": self.base_url, "rules": rules})
    }

    fn set_proxy_rule_enabled(&self, toggle: ProxyRuleToggle) -> Result<Value, &'static str> {
        method_and_path(&toggle.method, &toggle.path)?;
        let key = (toggle.method, toggle.path);
        let mut state = self.state.lock().expect("mock state lock");
        let rule = state
            .proxy_rules
            .get_mut(&key)
            .ok_or("No local Mock proxy rule matches that method and path")?;
        rule.enabled = toggle.enabled;
        Ok(rule.info(&key))
    }

    fn delete_proxy_rule(&self, route: Route) -> Result<Value, &'static str> {
        method_and_path(&route.method, &route.path)?;
        let removed = self
            .state
            .lock()
            .expect("mock state lock")
            .proxy_rules
            .remove(&(route.method, route.path));
        Ok(json!({"removed": removed.is_some()}))
    }

    pub(crate) fn proxy_response(&self, request: &Request<Body>) -> Option<MockProxyResponse> {
        let uri = request.uri();
        if uri.scheme_str() != Some("http")
            || uri.authority().map(|authority| authority.as_str())
                != Some(self.access.host.as_str())
            || request.headers().contains_key(header::ORIGIN)
            || !self.access.authenticate(request.headers())
        {
            return None;
        }
        let path = uri
            .path()
            .strip_prefix(PREFIX)
            .filter(|path| path.starts_with('/'))?;
        let key = (request.method().as_str().to_owned(), path.to_owned());
        let state = self.state.lock().expect("mock state lock");
        let rule = state.proxy_rules.get(&key).filter(|rule| rule.enabled)?;
        let mapped = rule.mock_path != key.1;
        let target = (key.0, rule.mock_path.clone());
        let stub = state
            .routes
            .get(&target)
            .filter(|stub| stub.enabled)
            .cloned();
        Some(MockProxyResponse {
            response: stub.map_or_else(
                || tooling::reply(StatusCode::NOT_FOUND, "本地 Mock 未启用。"),
                |stub| stub.reply(Body::from),
            ),
            response_breakpoint: rule.response_breakpoint,
            mapped,
        })
    }

    fn configure(&self, options: MockOptions) -> Result<Value, &'static str> {
        method_and_path(&options.method, &options.path)?;
        if options.enabled.is_none() && options.response_breakpoint.is_none() {
            return Err("Set enabled or responseBreakpoint to configure the mock");
        }
        let key = (options.method, options.path);
        let mut state = self.state.lock().expect("mock state lock");
        let stub = state
            .routes
            .get_mut(&key)
            .ok_or("No mock matches that method and path")?;
        stub.enabled = options.enabled.unwrap_or(stub.enabled);
        stub.response_breakpoint = options
            .response_breakpoint
            .unwrap_or(stub.response_breakpoint);
        let result = json!({"method": key.0, "path": key.1, "enabled": stub.enabled, "responseBreakpoint": stub.response_breakpoint});
        if !stub.enabled || !stub.response_breakpoint {
            state.continue_route(&key);
        }
        Ok(result)
    }

    fn list_breakpoints(&self) -> Value {
        let state = self.state.lock().expect("mock state lock");
        let breakpoints: Vec<_> = state.paused.iter().map(|(id, reply)| json!({
            "id": id, "method": reply.route.0, "path": reply.route.1, "status": reply.status.as_u16(),
        })).collect();
        json!({"breakpoints": breakpoints})
    }

    fn continue_response(&self, resume: Resume) -> Value {
        let paused = self
            .state
            .lock()
            .expect("mock state lock")
            .paused
            .remove(&resume.id);
        let continued = paused.is_some_and(|reply| reply.resume.send(()).is_ok());
        json!({"continued": continued})
    }

    fn authorization(&self) -> String {
        format!("Bearer {}", self.access.token)
    }

    async fn send(&self, request: MockRequest) -> Result<Value, &'static str> {
        let method = method_and_path(&request.method, &request.path)?;
        if request.body.len() > MAX_BODY {
            return Err("Mock request body exceeds 32 KiB");
        }
        let url = format!("{}{}", self.base_url, request.path);
        let start = Instant::now();
        let mut outgoing = self
            .client
            .request(method, &url)
            .bearer_auth(&self.access.token)
            .timeout(REQUEST_TIMEOUT);
        if !request.body.is_empty() {
            outgoing = outgoing.body(request.body);
        }
        let reply = outgoing
            .send()
            .await
            .map_err(|_| "The local mock request failed")?;
        let status = reply.status().as_u16();
        let content_type = reply
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = reply
            .text()
            .await
            .map_err(|_| "Could not read the mock response")?;
        Ok(
            json!({"url": url, "status": status, "contentType": content_type, "body": body, "durationMs": start.elapsed().as_millis() as u64}),
        )
    }

    pub(super) async fn handle(&self, request: Request<Incoming>) -> HttpResponse {
        let (parts, body) = request.into_parts();
        if !self.access.allows(&parts.uri, &parts.headers) {
            return response(StatusCode::FORBIDDEN, None);
        }
        let Some(path) = parts
            .uri
            .path()
            .strip_prefix(PREFIX)
            .filter(|path| path.starts_with('/'))
        else {
            return response(StatusCode::NOT_FOUND, None);
        };
        if !self.access.authenticate(&parts.headers) {
            return unauthorized();
        }
        if let Err(error) = Limited::new(body, MAX_BODY).collect().await {
            let status = if error.is::<LengthLimitError>() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return response(status, None);
        }
        let key = (parts.method.as_str().to_owned(), path.to_owned());
        let (stub, mut pause) = match self.begin_response(key) {
            Ok(response) => response,
            Err(status) => return response(status, None),
        };
        if let Some(pause) = &mut pause {
            let _ = tokio::time::timeout(PAUSE_TIMEOUT, &mut pause.signal).await;
        }
        stub.reply(Full::new)
    }

    fn begin_response(&self, key: RouteKey) -> Result<(Stub, Option<Pause<'_>>), StatusCode> {
        let mut state = self.state.lock().expect("mock state lock");
        let stub = state
            .routes
            .get(&key)
            .filter(|stub| stub.enabled)
            .cloned()
            .ok_or(StatusCode::NOT_FOUND)?;
        if !stub.response_breakpoint {
            return Ok((stub, None));
        }
        if state.paused.len() >= MAX_PAUSED {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        state.next_id += 1;
        let id = state.next_id;
        let (resume, signal) = oneshot::channel();
        state.paused.insert(
            id,
            PausedResponse {
                route: key,
                status: stub.status,
                resume,
            },
        );
        Ok((
            stub,
            Some(Pause {
                state: &self.state,
                id,
                signal,
            }),
        ))
    }
}

fn method_and_path(method: &str, path: &str) -> Result<Method, &'static str> {
    if !METHODS.contains(&method) {
        return Err("Unsupported HTTP method");
    }
    if path.len() > MAX_PATH
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._~-".contains(&byte))
    {
        return Err("Expected a mock path such as /api/items");
    }
    Method::from_bytes(method.as_bytes()).map_err(|_| "Invalid HTTP method")
}

pub(super) fn tools() -> [Value; 11] {
    let route = json!({
        "method": {"type": "string", "enum": METHODS},
        "path": {"type": "string", "maxLength": MAX_PATH, "description": "Path relative to the mock base URL, such as /api/items."}
    });
    let mut definition = route.clone();
    definition["status"] =
        json!({"type": "integer", "minimum": 200, "maximum": 599, "default": 200});
    definition["contentType"] =
        json!({"type": "string", "enum": CONTENT_TYPES, "default": CONTENT_TYPES[0]});
    definition["body"] = json!({"type": "string", "maxLength": MAX_BODY, "description": "Raw response body. Encode JSON as a string when using application/json."});
    let mut request = route.clone();
    request["body"] = json!({"type": "string", "maxLength": MAX_BODY, "description": "Optional raw request body."});
    let required = &["method", "path"];
    let mut options = route.clone();
    options["enabled"] = json!({"type": "boolean"});
    options["responseBreakpoint"] = json!({"type": "boolean"});
    let mut proxy_rule = options.clone();
    proxy_rule["mockPath"] = json!({"type": "string", "maxLength": MAX_PATH, "description": "Existing target fixture path on this Mock listener, with the same method."});
    let mut toggle = route.clone();
    toggle["enabled"] = json!({"type": "boolean"});
    [
        tool(
            UPSERT,
            "Create or replace a local mock response for an exact HTTP method and path.",
            definition,
            required,
            false,
            true,
        ),
        tool(
            LIST,
            "List local mock routes and connection details for this session.",
            json!({}),
            &[],
            true,
            false,
        ),
        tool(
            DELETE,
            "Remove the local mock for an exact HTTP method and path.",
            route.clone(),
            required,
            false,
            true,
        ),
        tool(
            SEND,
            "Send a real HTTP request to the Hopxy mock listener and return the response. Use a parallel MCP call to continue responses with a breakpoint.",
            request,
            required,
            true,
            false,
        ),
        tool(CONFIGURE, "Enable or disable an existing local mock or its response breakpoint.", options, required, false, false),
        tool(LIST_BREAKPOINTS, "List paused responses on the Hopxy mock listener.", json!({}), &[], true, false),
        tool(CONTINUE, "Continue one paused response on the Hopxy mock listener using its original mock response.",
            json!({"id": {"type": "integer", "minimum": 1}}), &["id"], false, false),
        tool(UPSERT_PROXY_RULE, "Create or replace a session proxy rule between routes on Hopxy's own Mock listener. The proxy can serve another local mock response and pause it on the response breakpoint.",
            proxy_rule, required, false, true),
        tool(LIST_PROXY_RULES, "List session proxy rules scoped to Hopxy's Mock listener.", json!({}), &[], true, false),
        tool(SET_PROXY_RULE_ENABLED, "Enable or disable a session proxy rule for an exact method and local Mock path.",
            toggle, &["method", "path", "enabled"], false, false),
        tool(DELETE_PROXY_RULE, "Delete a session proxy rule for an exact method and local Mock path.",
            route, required, false, true),
    ]
}

fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    read_only: bool,
    destructive: bool,
) -> Value {
    json!({"name": name, "description": description,
        "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive, "idempotentHint": true, "openWorldHint": false},
        "inputSchema": {"type": "object", "additionalProperties": false, "required": required, "properties": properties}})
}
