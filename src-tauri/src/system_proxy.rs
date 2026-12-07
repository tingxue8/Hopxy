use std::{
    net::{Ipv4Addr, SocketAddr},
    path::Path,
};

pub fn local_address(bound: SocketAddr) -> SocketAddr {
    if bound.ip().is_unspecified() {
        SocketAddr::from((Ipv4Addr::LOCALHOST, bound.port()))
    } else {
        bound
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::{CFDictionary, CFDictionaryCreateMutableCopy, CFMutableDictionary},
        number::CFNumber,
        string::CFString,
    };
    use serde::{Deserialize, Serialize};
    use std::{
        collections::BTreeMap,
        ffi::{c_char, c_void},
        fs,
        io::ErrorKind,
        ptr,
        sync::Mutex,
    };

    const JOURNAL: &str = "system-proxy.json";
    const HTTP: &[&str] = &["HTTPEnable", "HTTPProxy", "HTTPPort"];
    const HTTPS: &[&str] = &["HTTPSEnable", "HTTPSProxy", "HTTPSPort"];
    const OTHER: &[&str] = &[
        "SOCKSEnable",
        "ProxyAutoConfigEnable",
        "ProxyAutoDiscoveryEnable",
    ];
    const INTERACTION_ALLOWED: u32 = 1 << 0;
    const EXTEND_RIGHTS: u32 = 1 << 1;
    type Raw = *const c_void;
    type Dictionary = CFDictionary<CFString, CFType>;
    type MutableDictionary = CFMutableDictionary<CFString, CFType>;
    type Settings = BTreeMap<String, Setting>;

    #[repr(C)]
    struct AuthorizationItem {
        name: *const c_char,
        length: usize,
        value: Raw,
        flags: u32,
    }

    #[repr(C)]
    struct AuthorizationRights {
        count: u32,
        items: *const AuthorizationItem,
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn AuthorizationCreate(
            rights: *const AuthorizationRights,
            environment: Raw,
            flags: u32,
            authorization: *mut Raw,
        ) -> i32;
        fn AuthorizationCopyRights(
            authorization: Raw,
            rights: *const AuthorizationRights,
            environment: Raw,
            flags: u32,
            authorized: *mut Raw,
        ) -> i32;
        fn AuthorizationFree(authorization: Raw, flags: u32) -> i32;
    }

    #[link(name = "SystemConfiguration", kind = "framework")]
    extern "C" {
        fn SCDynamicStoreCopyValue(store: Raw, key: Raw) -> Raw;
        fn SCDynamicStoreCopyProxies(store: Raw) -> Raw;
        fn SCPreferencesCreate(allocator: Raw, name: Raw, preference: Raw) -> Raw;
        fn SCPreferencesCreateWithAuthorization(
            allocator: Raw,
            name: Raw,
            preference: Raw,
            authorization: Raw,
        ) -> Raw;
        fn SCPreferencesLock(preferences: Raw, wait: u8) -> u8;
        fn SCPreferencesUnlock(preferences: Raw) -> u8;
        fn SCPreferencesPathGetValue(preferences: Raw, path: Raw) -> Raw;
        fn SCPreferencesPathSetValue(preferences: Raw, path: Raw, value: Raw) -> u8;
        fn SCPreferencesCommitChanges(preferences: Raw) -> u8;
        fn SCPreferencesApplyChanges(preferences: Raw) -> u8;
        fn SCError() -> i32;
    }

    struct Authorization(Raw);
    // Only used while holding Manager's mutex; Authorization Services handles are independent of a thread.
    unsafe impl Send for Authorization {}

    impl Authorization {
        fn new() -> Result<Self, String> {
            let mut handle = ptr::null();
            let status = unsafe { AuthorizationCreate(ptr::null(), ptr::null(), 0, &mut handle) };
            if status == 0 && !handle.is_null() {
                Ok(Self(handle))
            } else {
                Err(authorization_error(status))
            }
        }

        fn grant(&self) -> Result<(), String> {
            let item = AuthorizationItem {
                name: c"system.preferences.network".as_ptr(),
                length: 0,
                value: ptr::null(),
                flags: 0,
            };
            let rights = AuthorizationRights {
                count: 1,
                items: &item,
            };
            let copy_rights = |flags| unsafe {
                AuthorizationCopyRights(self.0, &rights, ptr::null(), flags, ptr::null_mut())
            };
            let mut status = copy_rights(EXTEND_RIGHTS);
            if status == -60007 {
                status = copy_rights(EXTEND_RIGHTS | INTERACTION_ALLOWED);
            }
            if status == 0 {
                Ok(())
            } else {
                Err(authorization_error(status))
            }
        }
    }

    impl Drop for Authorization {
        fn drop(&mut self) {
            unsafe {
                AuthorizationFree(self.0, 0);
            }
        }
    }

    fn authorization_error(status: i32) -> String {
        match status {
            -60006 => "已取消系统代理授权。".into(),
            -60005 | -60007 | -60008 => {
                "macOS 未授权 Hopxy 修改系统代理。请在当前桌面会话授予网络设置权限后重试。".into()
            }
            _ => format!("无法取得 macOS 网络设置权限（{status}）。"),
        }
    }

    struct Preferences {
        handle: CFType,
        locked: bool,
    }

    impl Preferences {
        fn read() -> Result<Self, String> {
            let name = CFString::new("Hopxy 系统代理");
            let raw = unsafe { SCPreferencesCreate(ptr::null(), name.as_CFTypeRef(), ptr::null()) };
            Self::from_raw(raw)
        }

        fn write(auth: &Authorization) -> Result<Self, String> {
            auth.grant()?;
            let name = CFString::new("Hopxy 系统代理");
            let raw = unsafe {
                SCPreferencesCreateWithAuthorization(
                    ptr::null(),
                    name.as_CFTypeRef(),
                    ptr::null(),
                    auth.0,
                )
            };
            let mut preferences = Self::from_raw(raw)?;
            if unsafe { SCPreferencesLock(preferences.handle.as_CFTypeRef(), 0) } == 0 {
                return Err(sc_error("无法锁定网络偏好设置"));
            }
            preferences.locked = true;
            Ok(preferences)
        }

        fn from_raw(raw: Raw) -> Result<Self, String> {
            if raw.is_null() {
                return Err(sc_error("无法打开网络偏好设置"));
            }
            Ok(Self {
                handle: unsafe { CFType::wrap_under_create_rule(raw) },
                locked: false,
            })
        }

        fn service(&self, id: &str) -> Result<Option<(CFString, MutableDictionary)>, String> {
            let service_path = CFString::new(&format!("/NetworkServices/{id}"));
            let handle = self.handle.as_CFTypeRef();
            if unsafe { SCPreferencesPathGetValue(handle, service_path.as_CFTypeRef()) }.is_null() {
                return Ok(None);
            }
            let path = CFString::new(&format!("/NetworkServices/{id}/Proxies"));
            let raw = unsafe { SCPreferencesPathGetValue(handle, path.as_CFTypeRef()) };
            let dictionary = if raw.is_null() {
                MutableDictionary::new()
            } else {
                let copy = unsafe { CFDictionaryCreateMutableCopy(ptr::null(), 0, raw.cast()) };
                if copy.is_null() {
                    return Err("无法复制当前代理配置。".into());
                }
                unsafe { MutableDictionary::wrap_under_create_rule(copy) }
            };
            Ok(Some((path, dictionary)))
        }

        fn settings(&self, id: &str) -> Result<Option<Settings>, String> {
            Ok(self
                .service(id)?
                .map(|(_, dictionary)| read_settings(&dictionary.to_immutable())))
        }

        fn apply(&self, path: &CFString, value: &MutableDictionary) -> Result<(), String> {
            let handle = self.handle.as_CFTypeRef();
            if unsafe {
                SCPreferencesPathSetValue(handle, path.as_CFTypeRef(), value.as_CFTypeRef())
            } == 0
            {
                return Err(sc_error("无法保存系统代理配置"));
            }
            if unsafe { SCPreferencesCommitChanges(handle) } == 0 {
                return Err(sc_error("无法提交系统代理配置"));
            }
            if unsafe { SCPreferencesApplyChanges(handle) } == 0 {
                return Err(sc_error("无法应用系统代理配置"));
            }
            Ok(())
        }
    }

    impl Drop for Preferences {
        fn drop(&mut self) {
            if self.locked {
                unsafe { SCPreferencesUnlock(self.handle.as_CFTypeRef()) };
            }
        }
    }

    fn sc_error(context: &str) -> String {
        format!("{context}（{}）。", unsafe { SCError() })
    }

    fn active_service() -> Result<String, String> {
        for path in ["State:/Network/Global/IPv4", "State:/Network/Global/IPv6"] {
            let key = CFString::new(path);
            let raw = unsafe { SCDynamicStoreCopyValue(ptr::null(), key.as_CFTypeRef()) };
            if raw.is_null() {
                continue;
            }
            let value = unsafe { CFType::wrap_under_create_rule(raw) };
            if let Some(raw_dictionary) = value.downcast::<CFDictionary>() {
                let dictionary = unsafe {
                    Dictionary::wrap_under_get_rule(raw_dictionary.as_concrete_TypeRef())
                };
                if let Some(id) = dictionary
                    .find(&CFString::new("PrimaryService"))
                    .and_then(|value| value.downcast::<CFString>())
                {
                    return Ok(id.to_string());
                }
            }
        }
        Err("未找到当前联网的 macOS 网络服务。".into())
    }

    #[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
    #[serde(untagged)]
    enum Setting {
        Number(i32),
        Boolean(bool),
        Text(String),
    }

    impl Setting {
        fn read(value: &CFType) -> Option<Self> {
            if let Some(text) = value.downcast::<CFString>() {
                return Some(Self::Text(text.to_string()));
            }
            if let Some(number) = value.downcast::<CFNumber>() {
                return number.to_i32().map(Self::Number);
            }
            value
                .downcast::<CFBoolean>()
                .map(|flag| Self::Boolean(flag.into()))
        }

        fn to_cf(&self) -> CFType {
            match self {
                Self::Number(number) => CFNumber::from(*number).as_CFType(),
                Self::Boolean(enabled) => CFBoolean::from(*enabled).as_CFType(),
                Self::Text(text) => CFString::new(text).as_CFType(),
            }
        }
    }

    fn read_settings(value: &Dictionary) -> Settings {
        HTTP.iter()
            .chain(HTTPS)
            .chain(OTHER)
            .filter_map(|key| {
                let entry = value
                    .find(&CFString::new(key))
                    .and_then(|value| Setting::read(&value))?;
                Some(((*key).to_owned(), entry))
            })
            .collect()
    }

    fn desired(address: SocketAddr) -> Settings {
        let ip = Setting::Text(address.ip().to_string());
        let port = Setting::Number(i32::from(address.port()));
        [
            ("HTTPEnable", Setting::Number(1)),
            ("HTTPProxy", ip.clone()),
            ("HTTPPort", port.clone()),
            ("HTTPSEnable", Setting::Number(1)),
            ("HTTPSProxy", ip),
            ("HTTPSPort", port),
            ("SOCKSEnable", Setting::Number(0)),
            ("ProxyAutoConfigEnable", Setting::Number(0)),
            ("ProxyAutoDiscoveryEnable", Setting::Number(0)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
    }

    fn matches_group(current: &Settings, expected: &Settings, keys: &[&str]) -> bool {
        keys.iter().all(|k| {
            let current = current.get(*k);
            let expected = expected.get(*k);
            current == expected
                || matches!(
                    (current, expected),
                    (Some(Setting::Boolean(flag)), Some(Setting::Number(number)))
                        | (Some(Setting::Number(number)), Some(Setting::Boolean(flag)))
                        if *number == i32::from(*flag)
                )
        })
    }

    fn has_proxy(current: &Settings, expected: &Settings) -> bool {
        matches_group(current, expected, HTTP) && matches_group(current, expected, HTTPS)
    }

    fn write_group(dictionary: &mut MutableDictionary, settings: &Settings, keys: &[&str]) {
        for key in keys {
            let target = CFString::new(key);
            match settings.get(*key) {
                Some(value) => dictionary.set(target, value.to_cf()),
                None => dictionary.remove(target),
            }
        }
    }

    #[derive(Deserialize, Serialize)]
    struct Lease {
        service: String,
        before: Settings,
        applied: Settings,
        previous: Option<Settings>,
    }

    impl Lease {
        fn snapshot(data: &Path) -> Result<Option<Self>, String> {
            match fs::read(data.join(JOURNAL)) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|_| "无法读取系统代理恢复记录。".into()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        }

        fn persist(&self, data: &Path) -> Result<(), String> {
            let file = tempfile::NamedTempFile::new_in(data).map_err(|error| error.to_string())?;
            serde_json::to_writer(file.as_file(), self).map_err(|error| error.to_string())?;
            file.as_file()
                .sync_all()
                .map_err(|error| error.to_string())?;
            file.persist(data.join(JOURNAL))
                .map_err(|error| error.to_string())?;
            Ok(())
        }

        fn owns(&self, current: &Settings, keys: &[&str]) -> bool {
            matches_group(current, &self.applied, keys)
                || self
                    .previous
                    .as_ref()
                    .is_some_and(|previous| matches_group(current, previous, keys))
        }

        fn restoration(&self, current: &Settings) -> Option<Settings> {
            let http = self.owns(current, HTTP);
            let https = self.owns(current, HTTPS);
            let mut restored = current.clone();
            let mut restore_group = |keys: &[&str]| {
                for key in keys {
                    match self.before.get(*key) {
                        Some(value) => restored.insert((*key).to_owned(), value.clone()),
                        None => restored.remove(*key),
                    };
                }
            };
            if http {
                restore_group(HTTP);
            }
            if https {
                restore_group(HTTPS);
            }
            if http && https {
                for key in OTHER {
                    if self.owns(current, &[*key]) {
                        restore_group(&[*key]);
                    }
                }
            }
            let unchanged = [HTTP, HTTPS, OTHER]
                .into_iter()
                .all(|group| matches_group(current, &restored, group));
            (!unchanged).then_some(restored)
        }

        fn needs_restore(&self, session: &Preferences) -> Result<bool, String> {
            Ok(session
                .settings(&self.service)?
                .is_some_and(|current| self.restoration(&current).is_some()))
        }

        fn restore_owned(&self, dictionary: &mut MutableDictionary) -> bool {
            let Some(restored) = self.restoration(&read_settings(&dictionary.to_immutable()))
            else {
                return false;
            };
            for keys in [HTTP, HTTPS, OTHER] {
                write_group(dictionary, &restored, keys);
            }
            true
        }

        fn restore(&self, session: &Preferences) -> Result<(), String> {
            if let Some((path, mut dictionary)) = session.service(&self.service)? {
                if self.restore_owned(&mut dictionary) {
                    session.apply(&path, &dictionary)?;
                }
            }
            Ok(())
        }
    }

    #[derive(Default)]
    pub struct Manager {
        auth: Mutex<Option<Authorization>>,
    }

    impl Manager {
        pub fn enable(&self, data: &Path, bound: SocketAddr) -> Result<(), String> {
            let service = active_service()?;
            let next = desired(local_address(bound));
            let mut auth = self
                .auth
                .lock()
                .expect("SystemConfiguration authorization lock");
            let current = Preferences::read()?
                .settings(&service)?
                .ok_or("找不到当前的 macOS 网络服务。")?;
            if has_proxy(&current, &next) {
                return Ok(());
            }
            let preferences = Self::writable(&mut auth)?;
            let (path, mut dictionary) = preferences
                .service(&service)?
                .ok_or("找不到当前的 macOS 网络服务。")?;
            let current = read_settings(&dictionary.to_immutable());
            if has_proxy(&current, &next) {
                return Ok(());
            }
            let mut previous = Lease::snapshot(data)?;
            if previous
                .as_ref()
                .is_some_and(|lease| lease.service != service)
            {
                previous.take().unwrap().restore(&preferences)?;
                fs::remove_file(data.join(JOURNAL)).map_err(|error| error.to_string())?;
            }
            let baseline = previous.and_then(|lease| lease.restoration(&current));
            let mut lease = Lease {
                service,
                before: baseline.clone().unwrap_or_else(|| current.clone()),
                applied: next,
                previous: baseline.map(|_| current),
            };
            lease.persist(data)?;
            for keys in [HTTP, HTTPS, OTHER] {
                write_group(&mut dictionary, &lease.applied, keys);
            }
            preferences.apply(&path, &dictionary)?;
            lease.previous = None;
            // Before the apply, the journal already had everything necessary for recovery.
            let _ = lease.persist(data);
            Ok(())
        }

        pub fn restore(&self, data: &Path) -> Result<(), String> {
            let mut auth = self
                .auth
                .lock()
                .expect("SystemConfiguration authorization lock");
            let Some(lease) = Lease::snapshot(data)? else {
                return Ok(());
            };
            if lease.needs_restore(&Preferences::read()?)? {
                lease.restore(&Self::writable(&mut auth)?)?;
            }
            fs::remove_file(data.join(JOURNAL)).map_err(|error| error.to_string())
        }

        fn writable(auth: &mut Option<Authorization>) -> Result<Preferences, String> {
            if auth.is_none() {
                *auth = Some(Authorization::new()?);
            }
            Preferences::write(auth.as_ref().expect("initialized authorization"))
        }

        pub fn can_restore(&self, data: &Path) -> Result<bool, String> {
            match Lease::snapshot(data)? {
                Some(lease) => lease.needs_restore(&Preferences::read()?),
                None => Ok(false),
            }
        }

        pub fn owns_address(&self, data: &Path, bound: SocketAddr) -> Result<bool, String> {
            let Some(lease) = Lease::snapshot(data)? else {
                return Ok(false);
            };
            if active_service().ok().as_deref() != Some(lease.service.as_str()) {
                return Ok(false);
            }
            let current = Preferences::read()?.settings(&lease.service)?;
            Ok(current.is_some_and(|current| {
                has_proxy(&current, &desired(local_address(bound)))
                    && lease.owns(&current, HTTP)
                    && lease.owns(&current, HTTPS)
                    && lease.restoration(&current).is_some()
            }))
        }

        pub fn status(&self, bound: SocketAddr) -> Option<bool> {
            let raw = unsafe { SCDynamicStoreCopyProxies(ptr::null()) };
            if raw.is_null() {
                return Some(false);
            }
            let dictionary = unsafe { Dictionary::wrap_under_create_rule(raw.cast()) };
            let current = read_settings(&dictionary);
            Some(has_proxy(&current, &desired(local_address(bound))))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn detects_the_existing_relay_proxy_without_requiring_the_same_flag_type() {
            let address = "0.0.0.0:8888".parse().unwrap();
            let expected = desired(local_address(address));
            let mut current = expected.clone();
            current.insert("HTTPEnable".into(), Setting::Boolean(true));
            current.remove("SOCKSEnable");
            assert!(has_proxy(&current, &expected));
            current.insert("HTTPSPort".into(), Setting::Number(9090));
            assert!(!has_proxy(&current, &expected));
        }

        #[test]
        fn restore_needs_no_write_when_settings_are_already_restored() {
            let address = "127.0.0.1:8888".parse().unwrap();
            let applied = desired(address);
            let lease = Lease {
                service: "test".into(),
                before: applied.clone(),
                applied: applied.clone(),
                previous: None,
            };
            assert!(lease.restoration(&applied).is_none());

            let lease = Lease {
                before: Settings::new(),
                ..lease
            };
            let mut current = applied;
            current.insert("HTTPPort".into(), Setting::Number(9090));
            let restored = lease.restoration(&current).unwrap();
            assert_eq!(restored.get("HTTPPort"), Some(&Setting::Number(9090)));
            assert!(!restored.contains_key("HTTPSEnable"));
            assert!(lease.restoration(&restored).is_none());
        }

        #[test]
        fn drops_a_stale_journal_without_requesting_write_authorization() {
            let directory = tempfile::tempdir().unwrap();
            let manager = Manager::default();
            Lease {
                service: "Relay-test-service-that-does-not-exist".into(),
                before: Settings::new(),
                applied: desired("127.0.0.1:8888".parse().unwrap()),
                previous: None,
            }
            .persist(directory.path())
            .unwrap();
            assert!(!manager.can_restore(directory.path()).unwrap());
            manager.restore(directory.path()).unwrap();
            assert!(Lease::snapshot(directory.path()).unwrap().is_none());
            assert!(manager.auth.lock().unwrap().is_none());
        }

        #[test]
        fn restores_previous_proxy_without_overwriting_a_new_proxy() {
            let original = desired("127.0.0.1:9090".parse().unwrap());
            let applied = desired("127.0.0.1:8888".parse().unwrap());
            let lease = Lease {
                service: "test".into(),
                before: original.clone(),
                applied: applied.clone(),
                previous: None,
            };
            let mut dictionary = MutableDictionary::new();
            for keys in [HTTP, HTTPS, OTHER] {
                write_group(&mut dictionary, &applied, keys);
            }
            dictionary.set(CFString::new("Unrelated"), CFNumber::from(7).as_CFType());
            assert!(lease.restore_owned(&mut dictionary));
            assert_eq!(read_settings(&dictionary.to_immutable()), original);
            assert!(dictionary
                .to_immutable()
                .find(&CFString::new("Unrelated"))
                .is_some());
            for keys in [HTTP, HTTPS] {
                write_group(
                    &mut dictionary,
                    &desired("127.0.0.1:8080".parse().unwrap()),
                    keys,
                );
            }
            assert!(!lease.restore_owned(&mut dictionary));
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::Manager;

#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct Manager;

#[cfg(not(target_os = "macos"))]
impl Manager {
    pub fn enable(&self, _: &Path, _: SocketAddr) -> Result<(), String> {
        Ok(())
    }
    pub fn restore(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }
    pub fn can_restore(&self, _: &Path) -> Result<bool, String> {
        Ok(false)
    }
    pub fn owns_address(&self, _: &Path, _: SocketAddr) -> Result<bool, String> {
        Ok(false)
    }
    pub fn status(&self, _: SocketAddr) -> Option<bool> {
        None
    }
}
