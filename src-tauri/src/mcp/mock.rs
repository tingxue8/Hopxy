use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hudsucker::hyper::{body::Incoming, http::header, Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use super::{
    parse_arguments, random_token, response, unauthorized, Access, Arguments, HttpResponse, METHODS,
};
use crate::network;

const PREFIX: &str = "/mock";
const MAX_ROUTES: usize = 64;
const MAX_PATH: usize = 512;
const MAX_BODY: usize = 32 * 1024;
const CONTENT_TYPES: [&str; 2] = ["text/plain", "application/json"];
const UPSERT: &str = "upsert_mock";
const LIST: &str = "list_mocks";
const DELETE: &str = "delete_mock";
const SEND: &str = "send_mock_request";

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

struct Stub {
    status: StatusCode,
    content_type: &'static str,
    body: Bytes,
}

pub(super) struct MockService {
    access: Access,
    base_url: String,
    client: reqwest::Client,
    routes: Mutex<BTreeMap<(String, String), Stub>>,
}

impl MockService {
    pub(super) fn response_message(
        &self,
        method: &str,
        path: &str,
    ) -> Result<String, &'static str> {
        method_and_path(method, path)?;
        let key = (method.to_owned(), path.to_owned());
        let routes = self.routes.lock().expect("mock routes lock");
        let stub = routes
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
            routes: Mutex::new(BTreeMap::new()),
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
        let mut routes = self.routes.lock().expect("mock routes lock");
        if routes.len() == MAX_ROUTES && !routes.contains_key(&key) {
            return Err("The mock server already has 64 routes");
        }
        routes.insert(
            key,
            Stub {
                status,
                content_type,
                body: Bytes::from(definition.body),
            },
        );
        Ok(mock)
    }

    fn list(&self) -> Value {
        let routes = self.routes.lock().expect("mock routes lock");
        let mocks: Vec<_> = routes.iter().map(|((method, path), stub)| json!({
            "method": method, "path": path, "status": stub.status.as_u16(), "contentType": stub.content_type,
        })).collect();
        json!({"baseUrl": self.base_url, "authorization": self.authorization(), "mocks": mocks})
    }

    fn delete(&self, route: Route) -> Result<Value, &'static str> {
        method_and_path(&route.method, &route.path)?;
        let removed = self
            .routes
            .lock()
            .expect("mock routes lock")
            .remove(&(route.method, route.path));
        Ok(json!({"removed": removed.is_some()}))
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
            .timeout(Duration::from_secs(5));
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
        let routes = self.routes.lock().expect("mock routes lock");
        let key = (parts.method.as_str().to_owned(), path.to_owned());
        let Some(stub) = routes.get(&key) else {
            return response(StatusCode::NOT_FOUND, None);
        };
        Response::builder()
            .status(stub.status)
            .header(header::CONTENT_TYPE, stub.content_type)
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .body(Full::new(stub.body.clone()))
            .expect("validated mock response")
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

pub(super) fn tools() -> [Value; 4] {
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
            route,
            required,
            false,
            true,
        ),
        tool(
            SEND,
            "Send a real HTTP request to the Hopxy mock listener and return the response.",
            request,
            required,
            true,
            false,
        ),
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
