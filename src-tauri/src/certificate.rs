use hudsucker::{
    certificate_authority::CertificateAuthority,
    hyper::http::uri::Authority as HostAuthority,
    rcgen::{
        BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
        IsCa, Issuer, KeyPair, KeyUsagePurpose,
    },
    rustls::{
        crypto::aws_lc_rs,
        pki_types::PrivatePkcs8KeyDer,
        server::{ClientHello, ResolvesServerCert},
        sign::CertifiedKey,
        ServerConfig,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const AUTHORITY_FILE: &str = "authority.json";
const LEGACY_AUTHORITY_BACKUP: &str = "authority-relay-backup.json";
const LEGACY_ROOT_NAME: &str = "Relay Local Debug Root";
pub const ROOT_NAME: &str = "Hopxy Local Debug Root";
pub const CERTIFICATE_NAME: &str = "Hopxy-Local-Root.cer";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootNameChange {
    Sync,
    Restore,
}

#[derive(Serialize, Deserialize)]
pub struct Authority {
    certificate_pem: String,
    key_pem: String,
}

impl Authority {
    pub fn load(directory: &Path) -> Result<Self, String> {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        let path = directory.join(AUTHORITY_FILE);
        match fs::read(&path) {
            Ok(data) => return Self::deserialize(&data),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.to_string()),
        }

        let authority = Self::generate()?;
        let mut file =
            tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
        let data = serde_json::to_vec(&authority).map_err(|error| error.to_string())?;
        file.write_all(&data).map_err(|error| error.to_string())?;
        file.as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        match file.persist_noclobber(&path) {
            Ok(_) => Ok(authority),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                Self::deserialize(&fs::read(path).map_err(|error| error.to_string())?)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn issuer(&self) -> Result<Issuer<'static, KeyPair>, String> {
        let key = KeyPair::from_pem(&self.key_pem).map_err(|error| error.to_string())?;
        Issuer::from_ca_cert_pem(&self.certificate_pem, key).map_err(|error| error.to_string())
    }

    pub fn public_der(&self) -> Result<Vec<u8>, String> {
        pem::parse(&self.certificate_pem)
            .map(|certificate| certificate.into_contents())
            .map_err(|error| error.to_string())
    }

    pub fn public_pem(&self) -> &str {
        &self.certificate_pem
    }

    fn common_name(&self) -> Result<Option<String>, String> {
        let der = self.public_der()?;
        let (_, certificate) =
            x509_parser::parse_x509_certificate(&der).map_err(|error| error.to_string())?;
        let name = certificate
            .subject()
            .iter_common_name()
            .find_map(|name| name.as_str().ok().map(str::to_owned));
        Ok(name)
    }

    pub fn for_name_change(
        &self,
        directory: &Path,
        change: RootNameChange,
    ) -> Result<Option<Self>, String> {
        let current_name = self.common_name()?;
        let backup_path = directory.join(LEGACY_AUTHORITY_BACKUP);
        match change {
            RootNameChange::Sync if current_name.as_deref() == Some(ROOT_NAME) => Ok(None),
            RootNameChange::Sync if current_name.as_deref() == Some(LEGACY_ROOT_NAME) => {
                match fs::read(&backup_path) {
                    Ok(data) => {
                        let backup = Self::deserialize(&data)?;
                        if backup.public_der()? != self.public_der()? {
                            return Err("已有另一张旧版根证书的备份。".into());
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        self.saved_temp_file(directory)?
                            .persist_noclobber(&backup_path)
                            .map_err(|error| error.to_string())?;
                    }
                    Err(error) => return Err(error.to_string()),
                }
                Self::generate().map(Some)
            }
            RootNameChange::Sync => {
                Err("当前是自定义根证书。可通过「重置 Hopxy 根证书」切换。".into())
            }
            RootNameChange::Restore if current_name.as_deref() == Some(LEGACY_ROOT_NAME) => {
                Ok(None)
            }
            RootNameChange::Restore if current_name.as_deref() == Some(ROOT_NAME) => {
                let data = fs::read(&backup_path).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        "没有可恢复的旧版根证书。".into()
                    } else {
                        error.to_string()
                    }
                })?;
                let backup = Self::deserialize(&data)?;
                if backup.common_name()?.as_deref() != Some(LEGACY_ROOT_NAME) {
                    return Err("备份文件中的根证书与旧版名称不符。".into());
                }
                LocalAuthority::new(&backup)?.for_host("localhost")?;
                Ok(Some(backup))
            }
            RootNameChange::Restore => Err("当前是自定义根证书。".into()),
        }
    }

    pub fn replace(directory: &Path, imported: Option<(String, String)>) -> Result<Self, String> {
        let authority = match imported {
            Some((certificate_pem, key_pem)) => Self {
                certificate_pem,
                key_pem,
            },
            None => Self::generate()?,
        };
        let config = LocalAuthority::new(&authority)?;
        let der = authority.public_der()?;
        let (_, parsed) = x509_parser::parse_x509_certificate(&der)
            .map_err(|error| format!("证书格式无效：{error}"))?;
        if !parsed.is_ca() || parsed.subject() != parsed.issuer() || !parsed.validity().is_valid() {
            return Err("请选择有效期内的自签名 CA 根证书。".into());
        }
        parsed
            .verify_signature(None)
            .map_err(|error| format!("根证书自签名无法验证：{error}"))?;
        if parsed
            .key_usage()
            .map_err(|error| error.to_string())?
            .is_some_and(|usage| !usage.value.key_cert_sign())
        {
            return Err("根证书须允许签发证书。".into());
        }
        config.for_host("localhost")?;
        let own_key = KeyPair::from_pem(&authority.key_pem).map_err(|error| error.to_string())?;
        let signing_key = aws_lc_rs::sign::any_supported_type(
            &PrivatePkcs8KeyDer::from(own_key.serialize_der()).into(),
        )
        .map_err(|error| error.to_string())?;
        CertifiedKey::new(vec![der.into()], signing_key)
            .keys_match()
            .map_err(|error| format!("证书与私钥不匹配：{error}"))?;
        authority.save(directory)?;
        Ok(authority)
    }

    fn saved_temp_file(&self, directory: &Path) -> Result<tempfile::NamedTempFile, String> {
        let mut file =
            tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
        serde_json::to_writer(&mut file, self).map_err(|error| error.to_string())?;
        file.as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        Ok(file)
    }

    pub fn save(&self, directory: &Path) -> Result<(), String> {
        self.saved_temp_file(directory)?
            .persist(directory.join(AUTHORITY_FILE))
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn deserialize(data: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(data).map_err(|error| format!("无法读取本机证书：{error}"))
    }

    fn generate() -> Result<Self, String> {
        Self::generate_named(ROOT_NAME)
    }

    fn generate_named(common_name: &str) -> Result<Self, String> {
        let key = KeyPair::generate().map_err(|error| error.to_string())?;
        let mut params = CertificateParams::default();
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, common_name);
        params.distinguished_name = name;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let certificate = params
            .self_signed(&key)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            certificate_pem: certificate.pem(),
            key_pem: key.serialize_pem(),
        })
    }
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|error| format!("无法启动证书安装程序：{error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    Err(certificate_command_error(detail))
}

fn certificate_command_error(detail: &str) -> String {
    let english = detail.to_ascii_lowercase();
    if detail.contains("(-128)")
        || english.contains("authorization was canceled")
        || english.contains("authorization was cancelled")
    {
        return "已取消系统授权。".into();
    }
    if english.contains("no user interaction was possible")
        || english.contains("user interaction is not allowed")
        || detail.contains("-25308")
    {
        return "macOS 无法显示授权提示。请在「钥匙串访问」中选中当前调试根证书，再修改它的 SSL 信任设置。".into();
    }
    if english.contains("seccertificateaddtokeychain") && english.contains("write permissions") {
        return "macOS 拒绝写入「系统」钥匙串。请用管理员账号授权，或点击「在钥匙串中打开证书」完成安装。".into();
    }
    format!(
        "证书安装未完成：{}",
        if detail.is_empty() {
            "系统拒绝了操作"
        } else {
            detail
        }
    )
}

pub fn install(
    authority: &Authority,
    target: &str,
    location: Option<&Path>,
    password: Option<&str>,
) -> Result<(), String> {
    let filename =
        if target == "java" || (target == "firefox" && !cfg!(windows)) || cfg!(target_os = "linux")
        {
            "relay-root.crt"
        } else {
            CERTIFICATE_NAME
        };
    let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temporary.path().join(filename);
    let bytes = if filename.ends_with(".crt") {
        authority.public_pem().as_bytes().to_vec()
    } else {
        authority.public_der()?
    };
    fs::write(&path, bytes).map_err(|error| error.to_string())?;
    match target {
        "system" => install_system(&path),
        "firefox" if cfg!(windows) => install_system(&path),
        "simulator" if cfg!(target_os = "macos") => run(Command::new("/usr/bin/xcrun")
            .args(["simctl", "keychain", "booted", "add-root-cert"])
            .arg(path)),
        "java" => {
            let store = location.ok_or("请选择应用使用的 Java 信任库。")?;
            let keytool = std::env::var_os("JAVA_HOME")
                .map(|home| {
                    std::path::PathBuf::from(home)
                        .join("bin")
                        .join(if cfg!(windows) {
                            "keytool.exe"
                        } else {
                            "keytool"
                        })
                })
                .filter(|path| path.is_file())
                .unwrap_or_else(|| "keytool".into());
            let der = authority.public_der()?;
            let alias = format!("relay-local-debug-root-{}", certificate_id(&der));
            run(Command::new(keytool)
                .args([
                    "-importcert",
                    "-noprompt",
                    "-storepass:env",
                    "RELAY_JAVA_STORE_PASSWORD",
                    "-alias",
                ])
                .arg(alias)
                .arg("-keystore")
                .arg(store)
                .arg("-file")
                .arg(path)
                .env("RELAY_JAVA_STORE_PASSWORD", password.unwrap_or("changeit")))
        }
        "firefox" => {
            let profile = location.ok_or("请选择 Firefox 配置文件夹。")?;
            if !profile.join("cert9.db").is_file() {
                return Err("所选文件夹没有 Firefox 证书库 cert9.db。".into());
            }
            let executable = [
                "/opt/homebrew/opt/nss/bin/certutil",
                "/usr/local/opt/nss/bin/certutil",
                "/usr/bin/certutil",
            ]
            .iter()
            .find(|path| Path::new(path).is_file())
            .copied()
            .ok_or("本机缺少 NSS certutil，无法直接写入 Firefox 配置文件。")?;
            let mut database = std::ffi::OsString::from("sql:");
            database.push(profile);
            let nickname = format!(
                "{} {}",
                authority.common_name()?.as_deref().unwrap_or(ROOT_NAME),
                certificate_id(&authority.public_der()?)
            );
            run(Command::new(executable)
                .args(["-A", "-n"])
                .arg(nickname)
                .args(["-t", "C,,", "-d"])
                .arg(database)
                .arg("-i")
                .arg(path))
        }
        _ => Err("此平台不支持所选证书安装方式。".into()),
    }
}

#[cfg(target_os = "macos")]
const SYSTEM_KEYCHAIN: &str = "/Library/Keychains/System.keychain";

#[cfg(target_os = "macos")]
fn system_has_certificate(der: &[u8]) -> Result<bool, String> {
    let output = Command::new("/usr/bin/security")
        .args(["find-certificate", "-a", "-p", SYSTEM_KEYCHAIN])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        if error.contains("could not be found") || error.contains("-25300") {
            return Ok(false);
        }
        return Err("无法读取系统钥匙串以检查旧证书。".into());
    }
    Ok(pem::parse_many(&output.stdout)
        .map_err(|error| error.to_string())?
        .iter()
        .any(|certificate| certificate.contents() == der))
}

#[cfg(target_os = "macos")]
pub fn open_system_certificate(authority: &Authority, directory: &Path) -> Result<bool, String> {
    let der = authority.public_der()?;
    let present = system_has_certificate(&der).unwrap_or(false);
    let mut command = Command::new("/usr/bin/open");
    command.args(["-b", "com.apple.keychainaccess"]);
    if !present {
        let path = directory.join(CERTIFICATE_NAME);
        let mut temporary =
            tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
        temporary
            .write_all(&der)
            .map_err(|error| error.to_string())?;
        temporary
            .persist(&path)
            .map_err(|error| error.to_string())?;
        command.arg(path);
    }
    run(&mut command)?;
    Ok(present)
}

#[cfg(target_os = "macos")]
pub fn remove_system(authority: &Authority) -> Result<(), String> {
    let der = authority.public_der()?;
    if !system_has_certificate(&der)? {
        return Ok(());
    }
    let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temporary.path().join(CERTIFICATE_NAME);
    fs::write(&path, der).map_err(|error| error.to_string())?;
    let fingerprint = Command::new("/usr/bin/openssl")
        .args([
            "x509",
            "-inform",
            "DER",
            "-fingerprint",
            "-sha256",
            "-noout",
            "-in",
        ])
        .arg(&path)
        .output()
        .map_err(|error| error.to_string())?;
    let fingerprint = String::from_utf8_lossy(&fingerprint.stdout)
        .split_once('=')
        .map(|(_, digest)| digest.trim().replace(':', ""))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("无法计算旧证书指纹。")?;
    let removal = Command::new("/usr/bin/security")
        .args(["remove-trusted-cert", "-d"])
        .arg(path)
        .output()
        .map_err(|error| error.to_string())?;
    if !removal.status.success() {
        let detail = String::from_utf8_lossy(&removal.stderr);
        if !detail.contains("could not be found")
            && !detail.contains("-25300")
            && !detail.contains("No Trust Settings were found")
        {
            return Err(certificate_command_error(detail.trim()));
        }
    }
    run(Command::new("/usr/bin/security").args([
        "delete-certificate",
        "-Z",
        &fingerprint,
        SYSTEM_KEYCHAIN,
    ]))
}

#[cfg(target_os = "windows")]
pub fn remove_system(authority: &Authority) -> Result<(), String> {
    let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = temporary.path().join(CERTIFICATE_NAME);
    fs::write(&path, authority.public_der()?).map_err(|error| error.to_string())?;
    run(Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "$cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($env:RELAY_ROOT_CERTIFICATE); $path = 'Cert:\\CurrentUser\\Root\\' + $cert.Thumbprint; if (Test-Path $path) { Remove-Item -LiteralPath $path -ErrorAction Stop }"])
        .env("RELAY_ROOT_CERTIFICATE", path))
}

#[cfg(target_os = "linux")]
pub fn remove_system(authority: &Authority) -> Result<(), String> {
    const ANCHOR: &str = "/usr/local/share/ca-certificates/relay-local-debug-root.crt";
    if let Ok(existing) = fs::read_to_string(ANCHOR) {
        if existing == authority.public_pem()
            && Path::new("/usr/sbin/update-ca-certificates").is_file()
        {
            return run(Command::new("pkexec").args(["/bin/sh", "-c",
                "/usr/bin/rm -- /usr/local/share/ca-certificates/relay-local-debug-root.crt && /usr/sbin/update-ca-certificates --fresh"]));
        }
    }
    Ok(())
}

fn certificate_id(der: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    der.hash(&mut hash);
    format!("{:016x}", hash.finish())
}

#[cfg(target_os = "macos")]
const MACOS_IMPORT_CERTIFICATE: &str = r#"
on run argv
    set certificatePath to quoted form of (item 1 of argv)
    do shell script ("/usr/bin/security add-certificates -k /Library/Keychains/System.keychain " & certificatePath) with administrator privileges
end run
"#;

#[cfg(target_os = "macos")]
fn install_system(path: &Path) -> Result<(), String> {
    let der = fs::read(path).map_err(|error| error.to_string())?;
    // Keychain writes need administrator privileges. Trust settings use the desktop session's own authorization prompt.
    if !system_has_certificate(&der)? {
        run(Command::new("/usr/bin/osascript")
            .args(["-e", MACOS_IMPORT_CERTIFICATE, "--"])
            .arg(path))?;
        if !system_has_certificate(&der)? {
            return Err("未能在「系统」钥匙串中找到刚导入的 Hopxy 根证书。".into());
        }
    }
    run(Command::new("/usr/bin/security")
        .args(["add-trusted-cert", "-d", "-r", "trustRoot", "-p", "ssl"])
        .arg(path))
}

#[cfg(target_os = "windows")]
fn install_system(path: &Path) -> Result<(), String> {
    run(Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "Import-Certificate -FilePath $env:RELAY_ROOT_CERTIFICATE -CertStoreLocation Cert:\\CurrentUser\\Root -ErrorAction Stop"])
        .env("RELAY_ROOT_CERTIFICATE", path))
}

#[cfg(target_os = "linux")]
fn install_system(path: &Path) -> Result<(), String> {
    if Path::new("/usr/sbin/update-ca-certificates").is_file()
        && Path::new("/usr/local/share/ca-certificates").is_dir()
    {
        run(Command::new("pkexec").args(["/bin/sh", "-c",
            "set -eu; /usr/bin/install -m 0644 -- \"$1\" /usr/local/share/ca-certificates/relay-local-debug-root.crt; /usr/sbin/update-ca-certificates",
            "relay-install"]).arg(path))
    } else {
        run(Command::new("pkexec")
            .args(["/usr/bin/trust", "anchor", "--store"])
            .arg(path))
    }
}
#[derive(Clone)]
pub struct LocalAuthority {
    issuer: Arc<Issuer<'static, KeyPair>>,
    issued: Arc<Mutex<HashMap<String, (Instant, Arc<ServerConfig>)>>>,
}

impl LocalAuthority {
    pub fn new(authority: &Authority) -> Result<Self, String> {
        Ok(Self {
            issuer: Arc::new(authority.issuer()?),
            issued: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn for_host(&self, host: &str) -> Result<ServerConfig, String> {
        // rcgen selects an IP or DNS subject alternative name from the host value.
        let key = KeyPair::generate().map_err(|error| error.to_string())?;
        let mut params =
            CertificateParams::new(vec![host.to_owned()]).map_err(|error| error.to_string())?;
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::minutes(1);
        params.not_after = now + time::Duration::days(7);
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let leaf = params
            .signed_by(&key, &self.issuer)
            .map_err(|error| error.to_string())?;
        let key = PrivatePkcs8KeyDer::from(key.serialize_der());
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(|error| error.to_string())?
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], key.into())
                .map_err(|error| error.to_string())?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }
}

impl CertificateAuthority for LocalAuthority {
    async fn gen_server_config(&self, authority: &HostAuthority) -> Arc<ServerConfig> {
        let host = authority.host().trim_matches(['[', ']']);
        let mut issued = self.issued.lock().expect("TLS certificate cache lock");
        if let Some((issued_at, config)) = issued.get(host) {
            if issued_at.elapsed() < Duration::from_secs(12 * 60 * 60) {
                return Arc::clone(config);
            }
        }
        let config = match self.for_host(host) {
            Ok(config) => Arc::new(config),
            Err(error) => {
                eprintln!("Hopxy could not issue a leaf certificate for {host}: {error}");
                return Arc::new(
                    ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                        .with_safe_default_protocol_versions()
                        .expect("default TLS protocol configuration")
                        .with_no_client_auth()
                        .with_cert_resolver(Arc::new(UnavailableCertificate)),
                );
            }
        };
        if issued.len() >= 128 {
            if let Some(oldest) = issued
                .iter()
                .min_by_key(|(_, (issued_at, _))| *issued_at)
                .map(|(host, _)| host.clone())
            {
                issued.remove(&oldest);
            }
        }
        issued.insert(host.to_owned(), (Instant::now(), Arc::clone(&config)));
        config
    }
}

#[derive(Debug)]
struct UnavailableCertificate;

impl ResolvesServerCert for UnavailableCertificate {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_noninteractive_authorization_from_cancellation() {
        let denied = certificate_command_error(
            "SecTrustSettingsSetTrustSettings: The authorization was denied since no user interaction was possible. (1)",
        );
        assert!(denied.contains("无法显示授权提示"));
        assert!(denied.contains("钥匙串访问"));
        assert_eq!(
            certificate_command_error("The authorization was canceled by the user. (1)"),
            "已取消系统授权。"
        );
        let denied =
            certificate_command_error("SecCertificateAddToKeychain: Write permissions error.");
        assert!(denied.contains("拒绝写入「系统」钥匙串"));
        assert!(denied.contains("管理员账号授权"));
    }

    #[test]
    fn accepts_only_a_matching_local_ca_and_rotates_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let original = Authority::load(directory.path()).unwrap();
        let alternative = Authority::generate().unwrap();
        let incompatible_key = Some((
            original.certificate_pem.clone(),
            alternative.key_pem.clone(),
        ));
        assert!(Authority::replace(directory.path(), incompatible_key).is_err());
        assert_eq!(
            Authority::load(directory.path())
                .unwrap()
                .public_der()
                .unwrap(),
            original.public_der().unwrap()
        );
        let next = Authority::replace(directory.path(), None).unwrap();
        assert_ne!(next.public_der().unwrap(), original.public_der().unwrap());
        assert_eq!(
            Authority::load(directory.path())
                .unwrap()
                .public_der()
                .unwrap(),
            next.public_der().unwrap()
        );
    }

    #[test]
    fn synchronizes_legacy_name_and_restores_the_original_certificate() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let legacy = Authority::generate_named(LEGACY_ROOT_NAME).unwrap();
        legacy.save(root).unwrap();
        let hopxy = legacy
            .for_name_change(root, RootNameChange::Sync)
            .unwrap()
            .unwrap();
        assert_eq!(
            Authority::load(root).unwrap().public_der().unwrap(),
            legacy.public_der().unwrap()
        );
        assert_eq!(hopxy.common_name().unwrap().as_deref(), Some(ROOT_NAME));
        assert_ne!(legacy.public_der().unwrap(), hopxy.public_der().unwrap());
        hopxy.save(root).unwrap();
        assert!(hopxy
            .for_name_change(root, RootNameChange::Sync)
            .unwrap()
            .is_none());
        let restored = hopxy
            .for_name_change(root, RootNameChange::Restore)
            .unwrap()
            .unwrap();
        assert_eq!(legacy.public_der().unwrap(), restored.public_der().unwrap());
        assert_eq!(legacy.key_pem, restored.key_pem);
        restored.save(root).unwrap();
        assert!(legacy
            .for_name_change(root, RootNameChange::Sync)
            .unwrap()
            .is_some());
        let custom = Authority::generate_named("Custom development CA").unwrap();
        assert!(custom.for_name_change(root, RootNameChange::Sync).is_err());
        assert!(custom
            .for_name_change(root, RootNameChange::Restore)
            .is_err());
    }
}
