use std::{
    convert::Infallible,
    fmt::Write,
    net::Ipv4Addr,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use http_body_util::Full;
use hudsucker::{
    hyper::{server::conn::http1, service::service_fn, Method, Request, Response, StatusCode, Uri},
    hyper_util::rt::TokioIo,
    Body,
};
use serde::{Deserialize, Serialize};
use tokio::{
    net::TcpListener,
    task::{JoinHandle, JoinSet},
    time::{sleep, timeout},
};

use crate::certificate::CERTIFICATE_NAME;

const SHARE_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    fn filename(self) -> &'static str {
        match self {
            Self::Ios => "Hopxy-Local-Root.mobileconfig",
            Self::Android => CERTIFICATE_NAME,
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::Ios => "application/x-apple-aspen-config",
            Self::Android => "application/x-x509-ca-cert",
        }
    }

    fn encode(self, der: Vec<u8>) -> Bytes {
        match self {
            Self::Ios => Bytes::from(format!(
                include_str!("relay-root.mobileconfig.xml"),
                certificate = STANDARD.encode(der),
                filename = CERTIFICATE_NAME,
            )),
            Self::Android => Bytes::from(der),
        }
    }
}

#[derive(Serialize)]
pub struct Interface {
    name: String,
    address: Ipv4Addr,
}

pub fn interface_address() -> Option<Ipv4Addr> {
    interfaces()
        .ok()?
        .first()
        .map(|interface| interface.address)
}

pub fn interfaces() -> Result<Vec<Interface>, String> {
    let mut interfaces: Vec<_> = if_addrs::get_if_addrs()
        .map_err(|error| format!("无法读取局域网地址：{error}"))?
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(address) if address.is_private() => Some(Interface {
                name: interface.name,
                address,
            }),
            _ => None,
        })
        .collect();
    interfaces.sort_by(|a, b| a.name.cmp(&b.name).then(a.address.cmp(&b.address)));
    interfaces.dedup_by(|a, b| a.name == b.name && a.address == b.address);
    Ok(interfaces)
}

#[derive(Clone, Serialize)]
pub struct ShareInfo {
    pub url: String,
    #[serde(rename = "expiresIn")]
    expires_in: u64,
}

pub struct CertificateShare {
    pub info: ShareInfo,
    pub download: CertificateDownload,
    task: JoinHandle<()>,
}

#[derive(Clone)]
pub struct CertificateDownload {
    uri: Uri,
    expires_at: Instant,
    platform: Platform,
    certificate: Bytes,
}

impl CertificateDownload {
    pub fn intercept(&self, request: &Request<Body>) -> Option<Response<Body>> {
        (request.uri() == &self.uri).then(|| {
            if Instant::now() >= self.expires_at {
                return Response::builder()
                    .status(StatusCode::GONE)
                    .header("cache-control", "no-store")
                    .body(Body::empty())
                    .unwrap();
            }
            download(request, self.uri.path(), self.platform, &self.certificate).map(Body::from)
        })
    }
}

impl CertificateShare {
    pub async fn start(
        address: Ipv4Addr,
        platform: Platform,
        certificate: Vec<u8>,
    ) -> Result<Self, String> {
        if !interfaces()?.iter().any(|entry| entry.address == address) {
            return Err("这个局域网地址已不可用，请重新打开窗口选择网络。".into());
        }
        Self::start_on(address, platform, certificate, SHARE_TTL).await
    }

    async fn start_on(
        address: Ipv4Addr,
        platform: Platform,
        certificate: Vec<u8>,
        ttl: Duration,
    ) -> Result<Self, String> {
        let mut random = [0u8; 24];
        getrandom::fill(&mut random).map_err(|error| format!("无法生成临时下载地址：{error}"))?;
        let mut path = String::from("/certificate/");
        for byte in random {
            write!(path, "{byte:02x}").expect("writing to String cannot fail");
        }
        path.push('/');
        path.push_str(platform.filename());
        let listener = TcpListener::bind((address, 0))
            .await
            .map_err(|error| format!("无法在 {address} 共享证书：{error}"))?;
        let bound = listener.local_addr().map_err(|error| error.to_string())?;
        let info = ShareInfo {
            url: format!("http://{bound}{path}"),
            expires_in: ttl.as_secs(),
        };
        let certificate = platform.encode(certificate);
        let proxy_download = CertificateDownload {
            uri: info.url.parse().expect("certificate download URL"),
            expires_at: Instant::now() + ttl,
            platform,
            certificate: certificate.clone(),
        };
        let path: std::sync::Arc<str> = path.into();
        let task = tokio::spawn(async move {
            let expiry = sleep(ttl);
            tokio::pin!(expiry);
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    () = &mut expiry => return,
                    _ = connections.join_next(), if !connections.is_empty() => {},
                    incoming = listener.accept(), if connections.len() < 16 => {
                        let Ok((socket, _)) = incoming else { return };
                        let path = path.clone();
                        let certificate = certificate.clone();
                        connections.spawn(async move {
                            let service = service_fn(|request| {
                                std::future::ready(Ok::<_, Infallible>(download(&request, &path, platform, &certificate)))
                            });
                            let _ = timeout(Duration::from_secs(5), http1::Builder::new()
                                .keep_alive(false)
                                .serve_connection(TokioIo::new(socket), service)).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            info,
            download: proxy_download,
            task,
        })
    }
}

impl Drop for CertificateShare {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn download<T>(
    request: &Request<T>,
    path: &str,
    platform: Platform,
    certificate: &Bytes,
) -> Response<Full<Bytes>> {
    let response = Response::builder()
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff");
    if request.uri().path_and_query().map(|part| part.as_str()) != Some(path) {
        return response
            .status(StatusCode::NOT_FOUND)
            .body(Full::default())
            .unwrap();
    }
    if !matches!(*request.method(), Method::GET | Method::HEAD) {
        return response
            .status(StatusCode::METHOD_NOT_ALLOWED)
            .header("allow", "GET, HEAD")
            .body(Full::default())
            .unwrap();
    }
    let body = if request.method() == Method::HEAD {
        Bytes::new()
    } else {
        certificate.clone()
    };
    let disposition = if matches!(platform, Platform::Ios) {
        "inline"
    } else {
        "attachment"
    };
    response
        .header("content-type", platform.content_type())
        .header(
            "content-disposition",
            format!("{disposition}; filename=\"{}\"", platform.filename()),
        )
        .header("content-length", certificate.len())
        .body(Full::new(body))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::certificate::Authority;

    #[tokio::test]
    async fn phone_using_relay_proxy_downloads_locally_even_with_external_proxy_enabled() {
        use crate::{
            external_proxy::ExternalProxy,
            network::{launch, loopback, Shared},
            tooling::{RuntimeTools, ToolConfig},
        };
        use std::sync::{atomic::Ordering, Arc};
        let directory = tempfile::tempdir().unwrap();
        let authority = Authority::load(directory.path()).unwrap();
        let der = authority.public_der().unwrap();
        let share = CertificateShare::start_on(
            Ipv4Addr::LOCALHOST,
            Platform::Android,
            der.clone(),
            SHARE_TTL,
        )
        .await
        .unwrap();
        let shared = Arc::new(Shared::new(|_, _| {
            panic!("certificate download was captured")
        }));
        shared.capturing.store(true, Ordering::Release);
        shared.set_certificate_download(Some(share.download.clone()));
        shared.set_tools(
            RuntimeTools::new(ToolConfig {
                external_proxy: ExternalProxy {
                    enabled: true,
                    host: "127.0.0.1".into(),
                    port: 9,
                    bypass_localhost: false,
                    ..ExternalProxy::default()
                },
                ..ToolConfig::default()
            })
            .unwrap(),
        );
        let proxy = launch(shared, authority, loopback(0)).await.unwrap();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap())
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let response = client.get(&share.info.url).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.bytes().await.unwrap().as_ref(), der);
    }

    #[tokio::test]
    async fn shares_only_the_public_root_and_closes_after_expiry() {
        let directory = tempfile::tempdir().unwrap();
        let der = Authority::load(directory.path())
            .unwrap()
            .public_der()
            .unwrap();
        let share = CertificateShare::start_on(
            Ipv4Addr::LOCALHOST,
            Platform::Android,
            der.clone(),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        let url = &share.info.url;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = client.get(url).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(
            response.headers()["content-type"],
            "application/x-x509-ca-cert"
        );
        assert_eq!(response.bytes().await.unwrap(), der);
        assert_eq!(
            client.head(url).send().await.unwrap().headers()["content-length"],
            der.len().to_string()
        );
        assert_eq!(
            client.get(format!("{url}x")).send().await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            client.post(url).send().await.unwrap().status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        let ios =
            CertificateShare::start_on(Ipv4Addr::LOCALHOST, Platform::Ios, der.clone(), SHARE_TTL)
                .await
                .unwrap();
        let profile = client.get(&ios.info.url).send().await.unwrap();
        assert_eq!(
            profile.headers()["content-type"],
            "application/x-apple-aspen-config"
        );
        let xml = profile.text().await.unwrap();
        assert!(xml.contains("com.apple.security.root"));
        assert!(xml.contains(&format!("<data>{}</data>", STANDARD.encode(&der))));
        let ios_url = ios.info.url.clone();
        drop(ios);
        tokio::task::yield_now().await;
        assert!(client.get(ios_url).send().await.is_err());
        sleep(Duration::from_millis(2100)).await;
        assert!(client.get(url).send().await.is_err());
    }
}
