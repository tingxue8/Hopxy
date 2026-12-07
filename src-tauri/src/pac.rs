use crate::external_proxy::ExternalProxy;

#[cfg(target_os = "macos")]
use {
    crate::external_proxy::Protocol,
    core_foundation::{
        array::CFArray,
        base::{CFType, TCFType},
        dictionary::CFDictionary,
        number::CFNumber,
        string::CFString,
        url::CFURL,
    },
    std::{
        ffi::c_void,
        ptr,
        sync::{Arc, OnceLock},
        time::{Duration, Instant},
    },
    tokio::sync::{Mutex, Semaphore},
};

#[derive(Default)]
pub struct Pac {
    #[cfg(target_os = "macos")]
    script: Mutex<Option<(Instant, Arc<str>)>>,
}

#[cfg(target_os = "macos")]
impl Pac {
    pub async fn resolve(
        &self,
        location: &str,
        target: String,
    ) -> Result<Option<ExternalProxy>, String> {
        static EVALUATORS: OnceLock<Arc<Semaphore>> = OnceLock::new();
        let limit = EVALUATORS
            .get_or_init(|| Arc::new(Semaphore::new(4)))
            .clone();
        tokio::time::timeout(Duration::from_secs(9), async move {
            let script = self.read_script(location).await?;
            let permit = limit
                .acquire_owned()
                .await
                .map_err(|_| "PAC 解析不可用。")?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                evaluate(&script, &target)
            })
            .await
            .map_err(|_| "PAC 解析未完成。")?
        })
        .await
        .map_err(|_| "PAC 解析超时。")?
    }

    async fn read_script(&self, location: &str) -> Result<Arc<str>, String> {
        const MAX_SCRIPT: usize = 256 * 1024;
        let mut cache = self.script.lock().await;
        if let Some((_, script)) = cache
            .as_ref()
            .filter(|(at, _)| at.elapsed() < Duration::from_secs(300))
        {
            return Ok(script.clone());
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|_| "无法创建 PAC 下载连接。")?;
        let mut response = client
            .get(location)
            .send()
            .await
            .map_err(|_| "无法下载 PAC 配置。")?;
        if !response.status().is_success() {
            return Err(format!(
                "PAC 下载返回 HTTP {}。",
                response.status().as_u16()
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "PAC 下载中断。")? {
            if bytes.len() + chunk.len() > MAX_SCRIPT {
                return Err("PAC 文件超过 256 KB。".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let script: Arc<str> = String::from_utf8(bytes)
            .map_err(|_| "PAC 文件须使用 UTF‑8。")?
            .into();
        *cache = Some((Instant::now(), script.clone()));
        Ok(script)
    }
}

#[cfg(not(target_os = "macos"))]
impl Pac {
    pub async fn resolve(&self, _: &str, _: String) -> Result<Option<ExternalProxy>, String> {
        Err("自动代理配置当前由 macOS 客户端提供。".into())
    }
}

#[cfg(target_os = "macos")]
type Raw = *const c_void;

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFURLCreateWithString(allocator: Raw, string: Raw, base: Raw) -> Raw;
}

#[cfg(target_os = "macos")]
#[link(name = "CFNetwork", kind = "framework")]
extern "C" {
    fn CFNetworkCopyProxiesForAutoConfigurationScript(
        script: Raw,
        target: Raw,
        error: *mut Raw,
    ) -> Raw;
    static kCFProxyTypeKey: Raw;
    static kCFProxyHostNameKey: Raw;
    static kCFProxyPortNumberKey: Raw;
    static kCFProxyTypeNone: Raw;
    static kCFProxyTypeHTTP: Raw;
    static kCFProxyTypeHTTPS: Raw;
    static kCFProxyTypeSOCKS: Raw;
}

#[cfg(target_os = "macos")]
fn evaluate(script: &str, target: &str) -> Result<Option<ExternalProxy>, String> {
    let target = CFString::new(target);
    let target = unsafe { CFURLCreateWithString(ptr::null(), target.as_CFTypeRef(), ptr::null()) };
    if target.is_null() {
        return Err("PAC 目标地址无效。".into());
    }
    let target = unsafe { CFURL::wrap_under_create_rule(target.cast()) };
    let script = CFString::new(script);
    let list = unsafe {
        CFNetworkCopyProxiesForAutoConfigurationScript(
            script.as_CFTypeRef(),
            target.as_CFTypeRef(),
            ptr::null_mut(),
        )
    };
    if list.is_null() {
        return Err("无法解析 PAC 文件，请检查 FindProxyForURL。".into());
    }
    let list =
        unsafe { CFArray::<CFDictionary<CFString, CFType>>::wrap_under_create_rule(list.cast()) };
    let key = |value: Raw| unsafe { CFString::wrap_under_get_rule(value.cast()) };
    for entry in list.iter() {
        let setting = unsafe { entry.find(&key(kCFProxyTypeKey)) };
        let Some(kind) = setting.and_then(|value| value.downcast::<CFString>()) else {
            continue;
        };
        let protocol = unsafe {
            if kind == key(kCFProxyTypeNone) {
                return Ok(None);
            }
            if kind == key(kCFProxyTypeHTTP) || kind == key(kCFProxyTypeHTTPS) {
                // CFNetwork uses HTTPS here for HTTP CONNECT to an HTTPS destination.
                Protocol::Http
            } else if kind == key(kCFProxyTypeSOCKS) {
                Protocol::Socks5
            } else {
                continue;
            }
        };
        let host = unsafe { entry.find(&key(kCFProxyHostNameKey)) }
            .and_then(|value| value.downcast::<CFString>())
            .map(|value| value.to_string());
        let port = unsafe { entry.find(&key(kCFProxyPortNumberKey)) }
            .and_then(|value| value.downcast::<CFNumber>())
            .and_then(|value| value.to_i32())
            .and_then(|value| u16::try_from(value).ok());
        if let (Some(host), Some(port)) = (host, port) {
            let mut result = ExternalProxy {
                enabled: true,
                protocol,
                host,
                port,
                ..ExternalProxy::default()
            };
            result.validate()?;
            return Ok(Some(result));
        }
    }
    Err("PAC 没有返回可用的代理或 DIRECT 结果。".into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn native_pac_routes_direct_and_http() {
        let script = r#"function FindProxyForURL(url, host) {
            if (host === "direct.example.test") return "DIRECT";
            return "PROXY proxy.example.test:8080";
        }"#;
        assert!(evaluate(script, "https://direct.example.test/")
            .unwrap()
            .is_none());
        let proxy = evaluate(script, "https://proxy-route.example.test/")
            .unwrap()
            .unwrap();
        assert_eq!(proxy.host, "proxy.example.test");
        assert_eq!(proxy.port, 8080);
    }
}
