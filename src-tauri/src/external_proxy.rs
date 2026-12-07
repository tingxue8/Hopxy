use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use hudsucker::{
    hyper::{http::HeaderValue, Uri},
    hyper_util::client::legacy::connect::{Connected, Connection},
    rustls::{pki_types::ServerName, ClientConfig},
};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::{lookup_host, TcpStream},
};
use tokio_rustls::TlsConnector;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Http,
    Https,
    Socks5,
}

impl Protocol {
    pub fn scheme(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5h",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Endpoint {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub transport: Option<Protocol>,
}

impl Default for Endpoint {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 8080,
            username: String::new(),
            transport: None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExternalProxy {
    pub enabled: bool,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub bypass_localhost: bool,
    pub bypass: Vec<String>,
    pub include: Vec<String>,
    pub profiles: Option<BTreeMap<Protocol, Endpoint>>,
    pub pac_enabled: bool,
    pub pac_url: String,
}

impl Default for ExternalProxy {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: Protocol::Http,
            host: String::new(),
            port: 8080,
            username: String::new(),
            bypass_localhost: true,
            bypass: Vec::new(),
            include: Vec::new(),
            profiles: None,
            pac_enabled: false,
            pac_url: String::new(),
        }
    }
}

impl ExternalProxy {
    pub fn from_legacy(value: &str) -> Result<Self, String> {
        let url: Uri = value.trim().parse().map_err(|_| "上游代理地址无效。")?;
        if url.scheme_str() != Some("http")
            || url
                .path_and_query()
                .is_some_and(|path| path.as_str() != "/")
            || url
                .authority()
                .is_some_and(|authority| authority.as_str().contains('@'))
        {
            return Err("请使用外部代理设置填写代理服务器。".into());
        }
        let host = url.host().ok_or("上游代理地址缺少主机。")?.to_owned();
        let port = url.port_u16().ok_or("上游代理地址缺少端口。")?;
        Ok(Self {
            enabled: true,
            host,
            port,
            bypass_localhost: false,
            ..Self::default()
        })
    }

    pub fn validate(&mut self) -> Result<(), String> {
        if let Some(mut profiles) = self.profiles.take() {
            for (&kind, endpoint) in profiles.iter_mut() {
                let mut inherited = Self::endpoint(kind, endpoint);
                inherited.validate()?;
                endpoint.host = inherited.host;
                if endpoint.transport.is_some()
                    && !matches!(
                        (kind, endpoint.transport),
                        (
                            Protocol::Http | Protocol::Https,
                            Some(Protocol::Http | Protocol::Https)
                        )
                    )
                {
                    return Err("网页代理的连接方式无效。".into());
                }
            }
            self.profiles = Some(profiles);
        }
        self.pac_url = self.pac_url.trim().to_owned();
        if self.pac_enabled {
            let url = reqwest::Url::parse(&self.pac_url).map_err(|_| "请输入有效的 PAC 地址。")?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err("PAC 地址须为 HTTP 或 HTTPS URL，且不含凭据或片段。".into());
            }
        }
        self.host = self
            .host
            .trim()
            .trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase();
        self.bypass = self
            .bypass
            .iter()
            .map(|entry| entry.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|entry| !entry.is_empty())
            .collect();
        self.include = self
            .include
            .iter()
            .map(|entry| entry.trim().to_ascii_lowercase())
            .filter(|entry| !entry.is_empty())
            .collect();
        if self.profiles.is_none() && self.host.is_empty() && self.enabled && !self.pac_enabled {
            return Err("请先填写外部代理服务器。".into());
        }
        if self.enabled && !self.configured() {
            return Err("请至少启用并配置一种外部代理。".into());
        }
        if !self.host.is_empty()
            && self.host.parse::<IpAddr>().is_err()
            && (self.host.len() > 253
                || !self.host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                }))
        {
            return Err("外部代理服务器须为域名或 IP 地址，不含协议和路径。".into());
        }
        if self.port == 0 {
            return Err("外部代理端口须在 1–65535 之间。".into());
        }
        if self.username.len() > 255 || self.username.contains([':', '\r', '\n', '\0']) {
            return Err("外部代理用户名无效。".into());
        }
        if self.bypass.len() > 200
            || self.include.len() > 200
            || self.bypass.iter().chain(&self.include).any(|entry| {
                entry.len() > 255
                    || !entry
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b".-_:*?[]".contains(&byte))
            })
        {
            return Err("包含和绕过规则须使用主机名或 IP，可加端口并使用 * 和 ?。".into());
        }
        Ok(())
    }

    pub fn applies(&self, host: &str, port: u16) -> bool {
        if !self.enabled {
            return false;
        }
        let name = host
            .trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let localhost = name == "localhost"
            || name.ends_with(".localhost")
            || name
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
        !(self.bypass_localhost && localhost)
            && (self.include.is_empty()
                || self
                    .include
                    .iter()
                    .any(|pattern| matches_target(pattern, &name, port)))
            && !self
                .bypass
                .iter()
                .any(|pattern| matches_target(pattern, &name, port))
    }

    pub fn configured(&self) -> bool {
        self.pac_enabled
            || self
                .profiles
                .as_ref()
                .map_or(!self.host.is_empty(), |profiles| {
                    profiles.values().any(|entry| entry.enabled)
                })
    }

    pub fn endpoint(kind: Protocol, endpoint: &Endpoint) -> Self {
        Self {
            enabled: endpoint.enabled,
            protocol: endpoint.transport.unwrap_or(kind),
            host: endpoint.host.clone(),
            port: endpoint.port,
            username: endpoint.username.clone(),
            ..Self::default()
        }
    }

    pub fn endpoints(&self) -> BTreeMap<Protocol, Self> {
        if let Some(profiles) = &self.profiles {
            profiles
                .iter()
                .map(|(&kind, value)| (kind, Self::endpoint(kind, value)))
                .collect()
        } else if !self.host.is_empty() {
            [(
                self.protocol,
                Self {
                    enabled: true,
                    ..self.clone()
                },
            )]
            .into()
        } else {
            BTreeMap::new()
        }
    }

    pub fn manual_endpoint(&self, https: bool) -> Option<(Protocol, Self)> {
        if self.profiles.is_none() {
            return (!self.host.is_empty()).then(|| (self.protocol, self.clone()));
        }
        let profiles = self.profiles.as_ref()?;
        let target = if https {
            Protocol::Https
        } else {
            Protocol::Http
        };
        [target, Protocol::Socks5].into_iter().find_map(|kind| {
            profiles
                .get(&kind)
                .filter(|entry| entry.enabled)
                .map(|entry| (kind, Self::endpoint(kind, entry)))
        })
    }

    pub fn same_account(&self, other: &Self) -> bool {
        self.protocol == other.protocol
            && self.host == other.host
            && self.port == other.port
            && self.username == other.username
    }

    pub fn targets_local_port(&self, port: u16) -> bool {
        if let Some(profiles) = &self.profiles {
            return profiles.iter().any(|(&kind, entry)| {
                entry.enabled && Self::endpoint(kind, entry).targets_local_port(port)
            });
        }
        self.port == port
            && (self.host == "localhost" || self.host.parse::<IpAddr>().is_ok_and(is_local_address))
    }
}

fn matches_target(pattern: &str, host: &str, port: u16) -> bool {
    host_glob(pattern.trim_matches(['[', ']']).trim_end_matches('.'), host)
        || host_glob(pattern, &authority(host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_each_protocol_and_applies_host_port_and_bypass_rules() {
        let endpoint = |host: &str, port| Endpoint {
            enabled: true,
            host: host.into(),
            port,
            ..Endpoint::default()
        };
        let mut settings = ExternalProxy {
            enabled: true,
            profiles: Some(
                [
                    (Protocol::Http, endpoint("http.example.test", 8080)),
                    (Protocol::Https, endpoint("https.example.test", 8443)),
                    (Protocol::Socks5, endpoint("socks.example.test", 1080)),
                ]
                .into(),
            ),
            include: vec![
                "*.example.test".into(),
                "api.other.test:3000".into(),
                "localhost:3000".into(),
            ],
            bypass: vec!["private.example.test".into()],
            ..ExternalProxy::default()
        };
        settings.validate().unwrap();
        assert!(settings.applies("api.other.test", 3000));
        assert!(!settings.applies("api.other.test", 80));
        assert!(!settings.applies("localhost", 3000));
        assert!(!settings.applies("Private.Example.Test.", 443));
        assert_eq!(settings.manual_endpoint(false).unwrap().0, Protocol::Http);
        assert_eq!(settings.manual_endpoint(true).unwrap().0, Protocol::Https);
        settings
            .profiles
            .as_mut()
            .unwrap()
            .get_mut(&Protocol::Https)
            .unwrap()
            .enabled = false;
        assert_eq!(settings.manual_endpoint(true).unwrap().0, Protocol::Socks5);
    }
}

fn host_glob(pattern: &str, host: &str) -> bool {
    let bytes = host.as_bytes();
    let pattern = pattern.as_bytes();
    let (mut p, mut n) = (0, 0);
    let mut retry = None;
    while n < bytes.len() {
        match pattern.get(p) {
            Some(b'*') => {
                p += 1;
                retry = Some((p, n));
            }
            Some(byte) if *byte == b'?' || *byte == bytes[n] => {
                p += 1;
                n += 1;
            }
            _ => match retry {
                Some((after_star, matched)) => {
                    p = after_star;
                    n = matched + 1;
                    retry = Some((after_star, n));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

fn is_local_address(ip: IpAddr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || if_addrs::get_if_addrs()
            .is_ok_and(|interfaces| interfaces.iter().any(|interface| interface.ip() == ip))
}

#[derive(Clone)]
pub struct Route {
    pub settings: ExternalProxy,
    password: Option<Arc<str>>,
    local_ports: Vec<u16>,
}

impl Route {
    pub fn new(settings: ExternalProxy, password: Option<Arc<str>>, local_ports: Vec<u16>) -> Self {
        Self {
            settings,
            password,
            local_ports,
        }
    }

    pub fn password(&self) -> io::Result<Option<&str>> {
        if self.settings.username.is_empty() {
            return Ok(None);
        }
        self.password.as_deref().map(Some).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "请在外部代理设置中输入本次运行的密码。",
            )
        })
    }

    pub fn authorization(&self) -> io::Result<Option<HeaderValue>> {
        if self.settings.protocol == Protocol::Socks5 {
            return Ok(None);
        }
        self.password()?
            .map(|password| {
                let value = format!(
                    "Basic {}",
                    STANDARD.encode(format!("{}:{password}", self.settings.username))
                );
                let mut header = HeaderValue::from_str(&value).map_err(io::Error::other)?;
                header.set_sensitive(true);
                Ok(header)
            })
            .transpose()
    }

    pub fn http_forwards(&self, uri: &Uri, overridden: bool) -> bool {
        !overridden
            && uri.scheme_str() == Some("http")
            && self.settings.protocol != Protocol::Socks5
    }

    pub fn reqwest_proxy(&self) -> Result<reqwest::Proxy, String> {
        let password = self.password().map_err(|error| error.to_string())?;
        let mut proxy_url = reqwest::Url::parse(&format!(
            "{}://{}",
            self.settings.protocol.scheme(),
            authority(&self.settings.host, self.settings.port)
        ))
        .map_err(|_| "外部代理地址无效。")?;
        if let Some(password) = password.filter(|_| self.settings.protocol == Protocol::Socks5) {
            proxy_url
                .set_username(&self.settings.username)
                .map_err(|_| "SOCKS5 用户名无效。")?;
            proxy_url
                .set_password(Some(password))
                .map_err(|_| "SOCKS5 密码无效。")?;
        }
        let mut proxy = reqwest::Proxy::all(proxy_url).map_err(|_| "无法创建外部代理连接。")?;
        if let Some(auth) = self.authorization().map_err(|error| error.to_string())? {
            proxy = proxy.custom_http_auth(auth);
        }
        Ok(proxy)
    }

    pub async fn proxy_addresses(&self) -> io::Result<Vec<SocketAddr>> {
        let mut resolves_to_relay = false;
        let mut addresses = Vec::new();
        for candidate in lookup_host((self.settings.host.as_str(), self.settings.port)).await? {
            if self.local_ports.contains(&candidate.port()) && is_local_address(candidate.ip()) {
                resolves_to_relay = true;
            } else {
                addresses.push(candidate);
            }
        }
        if addresses.is_empty() && resolves_to_relay {
            return Err(io::Error::other(
                "外部代理指向 Hopxy 自己，会造成转发循环。",
            ));
        }
        Ok(addresses)
    }

    pub async fn connect(
        &self,
        target: &str,
        port: u16,
        mode: ConnectMode,
        tls: &Arc<ClientConfig>,
    ) -> io::Result<ProxyStream> {
        self.password()?;
        let mut socket = None;
        let mut last = io::Error::new(io::ErrorKind::AddrNotAvailable, "无法解析外部代理服务器。");
        for candidate in self.proxy_addresses().await? {
            match TcpStream::connect(candidate).await {
                Ok(stream) => {
                    socket = Some(stream);
                    break;
                }
                Err(error) => last = error,
            }
        }
        let socket = socket.ok_or(last)?;
        socket.set_nodelay(true)?;
        let mut stream = match self.settings.protocol {
            Protocol::Https => {
                let name = ServerName::try_from(self.settings.host.clone()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "HTTPS 代理服务器名称无效。")
                })?;
                let socket = TlsConnector::from(tls.clone())
                    .connect(name, socket)
                    .await?;
                ProxyStream::new(socket, mode == ConnectMode::HttpForward)
            }
            _ => ProxyStream::new(socket, mode == ConnectMode::HttpForward),
        };
        match self.settings.protocol {
            Protocol::Socks5 => {
                socks_connect(
                    &mut stream,
                    target,
                    port,
                    self.password()?
                        .map(|password| (self.settings.username.as_str(), password)),
                )
                .await?
            }
            _ if mode == ConnectMode::Tunnel => {
                http_connect(&mut stream, target, port, self.authorization()?).await?
            }
            _ => {}
        }
        Ok(stream)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ConnectMode {
    HttpForward,
    Tunnel,
}

fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn http_connect(
    stream: &mut ProxyStream,
    host: &str,
    port: u16,
    auth: Option<HeaderValue>,
) -> io::Result<()> {
    let target = authority(host, port);
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(auth) = auth {
        let value = auth.to_str().map_err(io::Error::other)?;
        request.push_str(&format!("Proxy-Authorization: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        if response.len() >= 16 * 1024 {
            return Err(io::Error::other("外部代理响应头过大。"));
        }
        response.push(stream.read_u8().await?);
    }
    let status = std::str::from_utf8(&response)
        .ok()
        .and_then(|text| text.lines().next())
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse::<u16>().ok());
    match status {
        Some(200..=299) => Ok(()),
        Some(407) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "外部代理要求认证或拒绝了凭据。",
        )),
        Some(status) => Err(io::Error::other(format!(
            "外部代理拒绝 CONNECT（{status}）。"
        ))),
        None => Err(io::Error::other("外部代理返回了无效的 CONNECT 响应。")),
    }
}

async fn socks_connect(
    stream: &mut ProxyStream,
    host: &str,
    port: u16,
    credentials: Option<(&str, &str)>,
) -> io::Result<()> {
    let method = if credentials.is_some() { 2 } else { 0 };
    stream.write_all(&[5, 1, method]).await?;
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting != [5, method] {
        return Err(io::Error::other("SOCKS5 代理不接受当前的认证方式。"));
    }
    if let Some((username, password)) = credentials {
        let password_len = u8::try_from(password.len())
            .ok()
            .filter(|len| *len > 0)
            .ok_or_else(|| io::Error::other("SOCKS5 密码长度须为 1–255 字节。"))?;
        let mut packet = vec![1, username.len() as u8];
        packet.extend_from_slice(username.as_bytes());
        packet.push(password_len);
        packet.extend_from_slice(password.as_bytes());
        stream.write_all(&packet).await?;
        stream.read_exact(&mut greeting).await?;
        if greeting != [1, 0] {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "SOCKS5 代理拒绝了凭据。",
            ));
        }
    }

    let mut request = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend_from_slice(&ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            let len = u8::try_from(host.len())
                .ok()
                .filter(|len| *len > 0)
                .ok_or_else(|| io::Error::other("SOCKS5 目标域名过长。"))?;
            request.extend_from_slice(&[3, len]);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await?;
    let mut reply = [0; 4];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 5 || reply[1] != 0 || reply[2] != 0 {
        return Err(io::Error::other(format!(
            "SOCKS5 代理无法连接目标（{}）。",
            reply[1]
        )));
    }
    let size = match reply[3] {
        1 => 4,
        3 => usize::from(stream.read_u8().await?),
        4 => 16,
        _ => return Err(io::Error::other("SOCKS5 代理返回了无效的地址类型。")),
    };
    let mut address = vec![0; size + 2];
    stream.read_exact(&mut address).await?;
    Ok(())
}

trait ProxyIo: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> ProxyIo for T {}

pub struct ProxyStream {
    stream: Box<dyn ProxyIo>,
    forward: bool,
    server_ip: Option<ServerIp>,
}

#[derive(Clone, Copy)]
pub struct ServerIp(pub IpAddr);

impl ProxyStream {
    pub fn new(
        stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
        forward: bool,
    ) -> Self {
        Self {
            stream: Box::new(stream),
            forward,
            server_ip: None,
        }
    }

    pub fn direct(stream: TcpStream) -> Self {
        let server_ip = stream.peer_addr().ok().map(|peer| ServerIp(peer.ip()));
        Self {
            server_ip,
            ..Self::new(stream, false)
        }
    }

    pub fn server_ip(&self) -> Option<IpAddr> {
        self.server_ip.map(|server| server.0)
    }
}

impl Connection for ProxyStream {
    fn connected(&self) -> Connected {
        let connected = Connected::new().proxy(self.forward);
        match self.server_ip {
            Some(server) => connected.extra(server),
            None => connected,
        }
    }
}
impl AsyncRead for ProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream).poll_read(context, buffer)
    }
}
impl AsyncWrite for ProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.stream).poll_write(context, buffer)
    }
    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream).poll_flush(context)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream).poll_shutdown(context)
    }
}
