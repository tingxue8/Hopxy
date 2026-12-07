use std::{net::SocketAddr, sync::Arc};

use serde::Serialize;
use tokio::sync::watch;

#[derive(Clone, Debug, Serialize)]
pub struct Application {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
}

pub type Lookup = watch::Receiver<Option<Arc<Application>>>;

pub fn identify(proxy: SocketAddr, source: SocketAddr) -> Option<Lookup> {
    #[cfg(target_os = "macos")]
    return macos::identify(proxy, source);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (proxy, source);
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{Application, Lookup};
    use base64::{engine::general_purpose::STANDARD, Engine};
    use std::{
        collections::{hash_map::DefaultHasher, HashMap},
        ffi::{c_char, CStr},
        hash::{Hash, Hasher},
        net::{SocketAddr, SocketAddrV4},
        path::Path,
        sync::{Arc, LazyLock, Mutex},
    };
    use tokio::sync::{watch, Semaphore};

    unsafe extern "C" {
        fn relay_socket_owner(
            source_ip: u32,
            source_port: u16,
            proxy_ip: u32,
            proxy_port: u16,
        ) -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut c_char, size: u32) -> i32;
        fn relay_application_metadata(
            pid: i32,
            executable: *const c_char,
            name: *mut c_char,
            name_capacity: usize,
            bundle_id: *mut c_char,
            bundle_capacity: usize,
            icon: *mut u8,
            icon_capacity: usize,
        ) -> usize;
    }

    static WORKERS: Semaphore = Semaphore::const_new(4);
    static APPLICATIONS: LazyLock<Mutex<HashMap<String, Arc<Application>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    pub fn identify(proxy: SocketAddr, source: SocketAddr) -> Option<Lookup> {
        let (SocketAddr::V4(proxy), SocketAddr::V4(source)) = (proxy, source) else {
            return None;
        };
        let worker = WORKERS.try_acquire().ok()?;
        let (send, receive) = watch::channel(None);
        tokio::task::spawn_blocking(move || {
            let _worker = worker;
            let local_source = source.ip().is_loopback()
                || source.ip() == proxy.ip()
                || if_addrs::get_if_addrs().is_ok_and(|interfaces| {
                    interfaces
                        .iter()
                        .any(|interface| interface.ip() == *source.ip())
                });
            if local_source {
                let app = metadata(socket_owner(proxy, source));
                let _ = send.send(app);
            }
        });
        Some(receive)
    }

    fn socket_owner(proxy: SocketAddrV4, source: SocketAddrV4) -> i32 {
        // Match the outbound socket on both endpoints, excluding the proxy's accepted socket.
        unsafe {
            relay_socket_owner(
                u32::from(*source.ip()),
                source.port(),
                u32::from(*proxy.ip()),
                proxy.port(),
            )
        }
    }

    fn read_c_string(buffer: &[u8]) -> &str {
        CStr::from_bytes_until_nul(buffer)
            .ok()
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    fn metadata(pid: i32) -> Option<Arc<Application>> {
        if pid <= 0 {
            return None;
        }
        let mut executable = [0u8; 4096];
        if unsafe { proc_pidpath(pid, executable.as_mut_ptr().cast(), executable.len() as u32) }
            <= 0
        {
            return None;
        }
        let path = read_c_string(&executable);
        let basename = Path::new(path).file_name()?.to_str()?;
        if let Some(app) = APPLICATIONS.lock().ok()?.get(path) {
            return Some(Arc::clone(app));
        }
        let mut name = [0u8; 512];
        let mut bundle = [0u8; 512];
        let mut png = [0u8; 8192];
        let length = unsafe {
            relay_application_metadata(
                pid,
                executable.as_ptr().cast(),
                name.as_mut_ptr().cast(),
                name.len(),
                bundle.as_mut_ptr().cast(),
                bundle.len(),
                png.as_mut_ptr(),
                png.len(),
            )
        };
        let bundle = read_c_string(&bundle);
        let id = if bundle.is_empty() {
            let mut hash = DefaultHasher::new();
            path.hash(&mut hash);
            format!("executable-{:016x}", hash.finish())
        } else {
            bundle.to_owned()
        };
        let name = match read_c_string(&name) {
            "" => basename,
            label => label,
        };
        let icon = (length > 0)
            .then(|| format!("data:image/png;base64,{}", STANDARD.encode(&png[..length])));
        let app = Arc::new(Application {
            id,
            name: name.to_owned(),
            icon,
        });
        let mut cache = APPLICATIONS.lock().ok()?;
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(path.to_owned(), Arc::clone(&app));
        Some(app)
    }

    #[cfg(test)]
    #[test]
    fn identifies_local_socket_and_application() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let SocketAddr::V4(proxy) = accepted.local_addr().unwrap() else {
            unreachable!()
        };
        let SocketAddr::V4(source) = stream.local_addr().unwrap() else {
            unreachable!()
        };
        let owner = socket_owner(proxy, source);
        assert_eq!(owner, std::process::id() as i32);
        let app = metadata(owner).expect("local owner metadata");
        assert!(!app.id.is_empty());
        assert!(!app.name.is_empty());
        assert!(app
            .icon
            .as_deref()
            .is_some_and(|icon| icon.starts_with("data:image/png;base64,iVBOR")));
    }
}
