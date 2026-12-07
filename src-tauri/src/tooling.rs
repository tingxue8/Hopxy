use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use crate::external_proxy::{ExternalProxy, Protocol, Route};
use crate::local_mapping::{self, LocalMapping, Matcher as LocalMatcher};
use crate::pac::Pac;
use base64::{engine::general_purpose::STANDARD, Engine};
use hudsucker::hyper::{header, http::HeaderMap, Method, Response, StatusCode, Uri};
use hudsucker::Body;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolKind {
    Breakpoint,
    Local,
    Remote,
    Block,
    Allow,
    Network,
    Dns,
    Protobuf,
    Reverse,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rule {
    pub kind: ToolKind,
    pub enabled: bool,
    pub pattern: String,
    pub target: String,
    pub content_type: String,
    pub stage: String,
    pub latency: u32,
    pub upload: u32,
    pub download: u32,
    pub failure: u8,
    pub port: u16,
    pub schema: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_mapping: Option<LocalMapping>,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            kind: ToolKind::Block,
            enabled: false,
            pattern: String::new(),
            target: String::new(),
            content_type: "application/json".into(),
            stage: "request".into(),
            latency: 0,
            upload: 0,
            download: 0,
            failure: 0,
            port: 0,
            schema: String::new(),
            local_mapping: None,
        }
    }
}

impl Rule {
    pub fn matches(&self, uri: &Uri) -> bool {
        let rule = self.pattern.trim();
        if rule.is_empty() {
            return false;
        }
        if rule.starts_with('/') {
            return match_text(
                rule,
                uri.path_and_query()
                    .map(|value| value.as_str())
                    .unwrap_or("/"),
            );
        }
        if rule.starts_with("http://") || rule.starts_with("https://") {
            return match_text(rule, &uri.to_string());
        }
        uri.host().is_some_and(|host| {
            match_text(
                &rule.to_ascii_lowercase(),
                &host.trim_end_matches('.').to_ascii_lowercase(),
            )
        })
    }
}

fn match_text(pattern: &str, value: &str) -> bool {
    let mut groups = pattern.split('*');
    let first = groups.next().unwrap_or_default();
    let mut remaining = match value.strip_prefix(first) {
        Some(value) => value,
        None => return false,
    };
    let mut groups = groups.peekable();
    if groups.peek().is_none() {
        return remaining.is_empty();
    }
    while let Some(group) = groups.next() {
        if groups.peek().is_none() {
            return remaining.ends_with(group);
        }
        match remaining.find(group) {
            Some(index) => remaining = &remaining[index + group.len()..],
            None => return false,
        }
    }
    true
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolConfig {
    pub rules: Vec<Rule>,
    pub disabled: HashSet<ToolKind>,
    pub port: u16,
    pub bind_address: Ipv4Addr,
    #[serde(skip_serializing)]
    pub upstream: String,
    pub external_proxy: ExternalProxy,
    pub columns: HashSet<String>,
    pub header_columns: Vec<HeaderColumn>,
    pub previewers: HashSet<String>,
    pub toolbar: HashSet<String>,
    pub https_hosts: Vec<String>,
    pub local_folders: Vec<String>,
    pub cache_disabled: bool,
}

impl Default for ToolConfig {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            disabled: HashSet::new(),
            port: crate::network::PORT,
            bind_address: Ipv4Addr::UNSPECIFIED,
            upstream: String::new(),
            external_proxy: ExternalProxy::default(),
            columns: [
                "id",
                "url",
                "client",
                "method",
                "outcome",
                "status",
                "at",
                "total",
                "requestSize",
                "size",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            header_columns: Vec::new(),
            previewers: HashSet::new(),
            toolbar: HashSet::new(),
            https_hosts: Vec::new(),
            local_folders: Vec::new(),
            cache_disabled: false,
        }
    }
}

impl ToolConfig {
    pub fn listen_address(&self) -> SocketAddr {
        SocketAddr::from((self.bind_address, self.port))
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct HeaderColumn {
    pub header: String,
    pub label: String,
    pub response: bool,
    #[serde(default = "enabled_header_column")]
    pub enabled: bool,
}

fn enabled_header_column() -> bool {
    true
}

pub struct RuntimeTools {
    pub config: ToolConfig,
    protobuf: Vec<(Rule, MessageDescriptor)>,
    local: Vec<(usize, Option<LocalMatcher>)>,
    proxy_passwords: BTreeMap<Protocol, Arc<str>>,
    pac: Arc<Pac>,
}

impl RuntimeTools {
    pub fn new(mut config: ToolConfig) -> Result<Self, String> {
        if config.rules.len() > 200 {
            return Err("最多可保存 200 条工具规则。".into());
        }
        if config.header_columns.len() > 12
            || config.header_columns.iter().any(|column| {
                column.label.trim().is_empty()
                    || column.label.len() > 80
                    || header::HeaderName::from_bytes(column.header.as_bytes()).is_err()
            })
        {
            return Err("自定义列需要有效的列名和 HTTP 标头，最多 12 列。".into());
        }
        if config.port == 0 {
            return Err("代理端口须在 1–65535 之间。".into());
        }
        if !(config.bind_address.is_unspecified()
            || config.bind_address.is_loopback()
            || config.bind_address.is_private())
        {
            return Err("监听地址须为 0.0.0.0、127.0.0.1 或本机的局域网 IPv4 地址。".into());
        }
        if config.upstream.trim().len() > 255 {
            return Err("上游代理地址过长。".into());
        }
        if config.external_proxy.host.is_empty() && !config.upstream.trim().is_empty() {
            config.external_proxy = ExternalProxy::from_legacy(&config.upstream)?;
        }
        config.upstream.clear();
        config.external_proxy.validate()?;
        if config.external_proxy.targets_local_port(config.port) {
            return Err("上游代理端口不能指向 Hopxy 自己。".into());
        }
        let mut ports = HashSet::new();
        let mut protobuf = Vec::new();
        let mut local = Vec::new();
        if config.local_folders.len() > 200
            || config
                .local_folders
                .iter()
                .any(|name| name.trim().is_empty() || name.len() > 256)
        {
            return Err("本地映射文件夹的名称或数量无效。".into());
        }
        for (index, rule) in config
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.enabled)
        {
            if rule.kind != ToolKind::Reverse && rule.pattern.trim().is_empty() {
                return Err("启用工具规则前，请填写匹配条件。".into());
            }
            match rule.kind {
                ToolKind::Remote => {
                    http_uri(&rule.target)?;
                }
                ToolKind::Reverse => {
                    http_uri(&rule.target)?;
                    if rule.port == 0 || rule.port == config.port || !ports.insert(rule.port) {
                        return Err("反向代理需要独立且不重复的本地端口。".into());
                    }
                    if config.external_proxy.targets_local_port(rule.port) {
                        return Err("上游代理端口不能指向 Hopxy 的反向代理。".into());
                    }
                }
                ToolKind::Local => {
                    local_mapping::validate_source(rule)?;
                    local.push((index, LocalMatcher::compile(rule)?));
                }
                ToolKind::Dns => {
                    let name: Uri = format!("http://{}", rule.pattern.trim())
                        .parse()
                        .map_err(|_| "DNS 映射需要准确的主机名。")?;
                    if name.host() != Some(rule.pattern.trim()) || rule.pattern.contains('*') {
                        return Err("DNS 映射使用准确的主机名，可为该主机指定本地调试地址。".into());
                    }
                    let ip: IpAddr = rule
                        .target
                        .trim()
                        .parse()
                        .map_err(|_| "请填写有效的 IP 地址。")?;
                    let allowed = match ip {
                        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
                        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
                    };
                    if !allowed {
                        return Err("DNS 映射目标须为回环或私有网络地址。".into());
                    }
                }
                ToolKind::Network
                    if rule.latency > 10_000
                        || rule.failure > 100
                        || rule.upload > 1_000_000
                        || rule.download > 1_000_000 =>
                {
                    return Err("弱网的延迟、速率或失败比例超出范围。".into());
                }
                ToolKind::Protobuf => {
                    if !matches!(
                        rule.stage.as_str(),
                        "request" | "response" | "request-delimited" | "response-delimited"
                    ) {
                        return Err("请选择 Protobuf 消息方向。".into());
                    }
                    let descriptor = schema(&rule.schema)?
                        .get_message_by_name(rule.target.trim())
                        .ok_or("在描述文件中找不到所选消息类型。")?;
                    protobuf.push((rule.clone(), descriptor));
                }
                ToolKind::Breakpoint
                    if !matches!(rule.stage.as_str(), "request" | "response" | "both") =>
                {
                    return Err("请选择断点方向。".into());
                }
                _ => {}
            }
        }
        Ok(Self {
            config,
            protobuf,
            local,
            proxy_passwords: BTreeMap::new(),
            pac: Arc::new(Pac::default()),
        })
    }

    #[cfg(test)]
    pub fn set_proxy_password(
        &mut self,
        previous: &Self,
        password: Option<String>,
    ) -> Result<(), String> {
        let passwords = password
            .map(|password| (self.config.external_proxy.protocol, password))
            .into_iter()
            .collect();
        self.set_proxy_passwords(previous, passwords)
    }

    pub fn set_proxy_passwords(
        &mut self,
        previous: &Self,
        mut passwords: BTreeMap<Protocol, String>,
    ) -> Result<(), String> {
        if self.config.external_proxy.pac_url == previous.config.external_proxy.pac_url {
            self.pac = previous.pac.clone();
        }
        let previous_endpoints = previous.config.external_proxy.endpoints();
        for (kind, endpoint) in self.config.external_proxy.endpoints() {
            if endpoint.username.is_empty() {
                continue;
            }
            if let Some(password) = passwords.remove(&kind) {
                if password.len() > 1024
                    || password.contains('\0')
                    || (endpoint.protocol == Protocol::Socks5
                        && (password.is_empty() || password.len() > 255))
                {
                    return Err("外部代理密码长度或格式无效。".into());
                }
                self.proxy_passwords.insert(kind, password.into());
            } else {
                let old_kind = if previous.config.external_proxy.profiles.is_none() {
                    previous.config.external_proxy.protocol
                } else {
                    kind
                };
                if previous_endpoints
                    .get(&old_kind)
                    .is_some_and(|prior| endpoint.same_account(prior))
                {
                    if let Some(password) = previous.proxy_passwords.get(&old_kind) {
                        self.proxy_passwords.insert(kind, password.clone());
                    }
                }
            }
        }
        Ok(())
    }

    pub fn external_passwords_required(&self) -> Vec<Protocol> {
        self.config
            .external_proxy
            .endpoints()
            .into_iter()
            .filter_map(|(kind, endpoint)| {
                (endpoint.enabled
                    && !endpoint.username.is_empty()
                    && !self.proxy_passwords.contains_key(&kind))
                .then_some(kind)
            })
            .collect()
    }

    pub async fn external_route(&self, uri: &Uri) -> Result<Option<Route>, std::io::Error> {
        let settings = &self.config.external_proxy;
        let Some(host) = uri.host() else {
            return Ok(None);
        };
        let https = !matches!(uri.scheme_str(), Some("http" | "ws"));
        let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
        if !settings.applies(host, port) {
            return Ok(None);
        }
        let endpoint = if settings.pac_enabled {
            let target = if https {
                format!(
                    "https://{}/",
                    uri.authority().expect("host implies authority")
                )
            } else {
                uri.to_string()
            };
            self.pac
                .resolve(&settings.pac_url, target)
                .await
                .map_err(std::io::Error::other)?
                .map(|endpoint| (endpoint, None))
        } else {
            settings
                .manual_endpoint(https)
                .map(|(kind, endpoint)| (endpoint, self.proxy_passwords.get(&kind).cloned()))
        };
        Ok(endpoint.map(|(endpoint, password)| {
            let local_ports = std::iter::once(self.config.port)
                .chain(self.rules(ToolKind::Reverse).map(|rule| rule.port))
                .collect();
            Route::new(endpoint, password, local_ports)
        }))
    }

    pub fn rules(&self, kind: ToolKind) -> impl Iterator<Item = &Rule> {
        self.config.rules.iter().filter(move |rule| {
            !self.config.disabled.contains(&kind) && rule.enabled && rule.kind == kind
        })
    }

    pub fn local_match(&self, method: &Method, uri: &Uri) -> Option<(&Rule, String)> {
        if self.config.disabled.contains(&ToolKind::Local) {
            return None;
        }
        self.local.iter().find_map(|(index, matcher)| {
            let rule = &self.config.rules[*index];
            let location = match matcher {
                Some(matcher) => matcher.matched(method, uri),
                None => rule.matches(uri).then(String::new),
            }?;
            Some((rule, location))
        })
    }

    pub fn dns(&self, host: &str) -> Option<IpAddr> {
        self.rules(ToolKind::Dns)
            .find(|rule| {
                rule.pattern
                    .trim()
                    .eq_ignore_ascii_case(host.trim_end_matches('.'))
            })
            .and_then(|rule| rule.target.trim().parse().ok())
    }

    pub fn blocked(&self, uri: &Uri) -> bool {
        let mut allow = self.rules(ToolKind::Allow).peekable();
        self.rules(ToolKind::Block).any(|rule| rule.matches(uri))
            || (allow.peek().is_some() && !allow.any(|rule| rule.matches(uri)))
    }

    pub fn blocked_tunnel(&self, uri: &Uri, inspect: bool) -> bool {
        let host_rule = |rule: &Rule| {
            !rule.pattern.trim().starts_with('/') && !rule.pattern.trim().contains("://")
        };
        let mut allow = self.rules(ToolKind::Allow).peekable();
        self.rules(ToolKind::Block)
            .any(|rule| host_rule(rule) && rule.matches(uri))
            || (allow.peek().is_some()
                && !allow.any(|rule| {
                    if host_rule(rule) {
                        rule.matches(uri)
                    } else {
                        inspect
                    }
                }))
    }

    pub fn decode(&self, url: &str, stage: &str, bytes: &[u8]) -> Option<String> {
        if self.config.disabled.contains(&ToolKind::Protobuf) {
            return None;
        }
        let uri = url.parse().ok()?;
        let (rule, descriptor) = self
            .protobuf
            .iter()
            .find(|(rule, _)| rule.matches(&uri) && rule.stage.starts_with(stage))?;
        Some(
            decode_message(
                descriptor.clone(),
                bytes,
                rule.stage.ends_with("-delimited"),
            )
            .unwrap_or_else(|error| format!("无法解码 Protobuf：{error}")),
        )
    }
}

fn take_message_length(buffer: &mut &[u8]) -> Result<usize, String> {
    let mut value = 0usize;
    for shift in [0, 7, 14, 21, 28] {
        let (&byte, tail) = buffer.split_first().ok_or("缺少消息长度。")?;
        *buffer = tail;
        value |= ((byte & 0x7f) as usize)
            .checked_shl(shift)
            .ok_or("消息长度过大。")?;
        if byte < 0x80 {
            return Ok(value);
        }
    }
    Err("消息长度过大。".into())
}

fn decode_message(
    descriptor: MessageDescriptor,
    mut bytes: &[u8],
    delimited: bool,
) -> Result<String, String> {
    if !delimited {
        let value = DynamicMessage::decode(descriptor, bytes).map_err(|error| error.to_string())?;
        return serde_json::to_string_pretty(&value).map_err(|error| error.to_string());
    }
    let mut values = Vec::new();
    while !bytes.is_empty() {
        let length = take_message_length(&mut bytes)?;
        let (data, tail) = bytes.split_at_checked(length).ok_or("消息不完整。")?;
        values.push(
            DynamicMessage::decode(descriptor.clone(), data).map_err(|error| error.to_string())?,
        );
        bytes = tail;
        if values.len() > 1024 {
            return Err("最多预览 1024 条 Protobuf 消息。".into());
        }
    }
    serde_json::to_string_pretty(&values).map_err(|error| error.to_string())
}

pub fn schema(encoded: &str) -> Result<DescriptorPool, String> {
    if encoded.len() > 4 * 1024 * 1024 {
        return Err("Protobuf 描述文件超过 3 MB。".into());
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| "Protobuf 描述文件编码无效。")?;
    DescriptorPool::decode(bytes.as_slice())
        .map_err(|error| format!("无法读取 Protobuf 描述文件：{error}"))
}

pub fn http_uri(input: &str) -> Result<Uri, String> {
    let url = reqwest::Url::parse(input.trim()).map_err(|_| "请输入完整 HTTP 或 HTTPS 地址。")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("地址须使用 HTTP 或 HTTPS，且不含凭据和片段。".into());
    }
    url.as_str().parse().map_err(|_| "地址无效。".into())
}

pub fn reply(status: StatusCode, message: impl Into<String>) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from(message.into()))
        .expect("static response headers")
}

pub type Waiters = HashMap<u64, oneshot::Sender<Decision>>;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakpoint {
    pub id: u64,
    pub stage: &'static str,
    pub url: String,
    pub method: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct Decision {
    pub cancel: bool,
    pub url: Option<String>,
    pub method: Option<String>,
    pub status: Option<u16>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<String>,
}

impl Decision {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(url) = &self.url {
            http_uri(url)?;
        }
        if let Some(method) = &self.method {
            if Method::from_bytes(method.as_bytes())
                .ok()
                .is_none_or(|m| m == Method::CONNECT)
            {
                return Err("HTTP 方法无效。".into());
            }
        }
        if self.status.is_some_and(|code| !(200..=599).contains(&code)) {
            return Err("响应状态码须在 200–599 之间。".into());
        }
        if let Some(rows) = &self.headers {
            editable_headers(rows)?;
        }
        if self
            .body
            .as_ref()
            .is_some_and(|body| body.len() > 64 * 1024)
        {
            return Err("断点正文可编辑至 64 KB。".into());
        }
        Ok(())
    }
}

pub fn editable_headers(rows: &[(String, String)]) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for (key, value) in rows {
        let key = header::HeaderName::from_bytes(key.as_bytes())
            .map_err(|_| format!("请求头名称无效：{key}"))?;
        if managed_header(key.as_str()) {
            continue;
        }
        let value =
            header::HeaderValue::from_str(value).map_err(|_| format!("请求头值无效：{key}"))?;
        headers.append(key, value);
    }
    Ok(headers)
}

pub fn managed_header(key: &str) -> bool {
    matches!(
        key,
        "transfer-encoding"
            | "content-length"
            | "connection"
            | "proxy-connection"
            | "host"
            | "upgrade"
            | "trailer"
            | "te"
    )
}

pub fn duration_for(bytes: usize, kib_per_second: u32) -> Duration {
    Duration::from_secs_f64(bytes as f64 / (kib_per_second as f64 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_header_columns_are_enabled_and_hidden_columns_round_trip() {
        let config: ToolConfig = serde_json::from_value(serde_json::json!({
            "headerColumns": [
                {"header": "x-request-id", "label": "Request ID", "response": false},
                {"header": "server", "label": "Server", "response": true, "enabled": false}
            ]
        }))
        .unwrap();
        let saved = serde_json::to_value(RuntimeTools::new(config).unwrap().config).unwrap();
        assert_eq!(saved["headerColumns"][0]["enabled"], true);
        assert_eq!(saved["headerColumns"][1]["enabled"], false);
    }

    #[test]
    fn protobuf_descriptors_decode_single_and_delimited_bodies() {
        // fixture.Item has one string field named "name".
        let encoded = "CjQKC3JlbGF5LnByb3RvEgdmaXh0dXJlIhQKBEl0ZW0SDAoEbmFtZRgBIAEoCWIGcHJvdG8z";
        let descriptor = schema(encoded)
            .unwrap()
            .get_message_by_name("fixture.Item")
            .unwrap();
        let message = b"\x0a\x05Relay";
        let decoded: serde_json::Value =
            serde_json::from_str(&decode_message(descriptor.clone(), message, false).unwrap())
                .unwrap();
        assert_eq!(decoded["name"], "Relay");
        let stream = [b"\x07".as_slice(), message, b"\x07".as_slice(), message].concat();
        let decoded: serde_json::Value =
            serde_json::from_str(&decode_message(descriptor, &stream, true).unwrap()).unwrap();
        assert_eq!(decoded.as_array().unwrap().len(), 2);
    }
}
