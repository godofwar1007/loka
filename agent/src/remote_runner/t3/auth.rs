use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::dpop::{now_unix_secs, DpopKeyPair};
use super::T3Error;

pub const GRANT_TYPE_TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
pub const TOKEN_TYPE_BOOTSTRAP: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
pub const TOKEN_TYPE_ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";
pub const ORCHESTRATION_PROTOCOL_VERSION: u32 = 2;
pub const ORCHESTRATION_PROTOCOL_QUERY_PARAM: &str = "orchestrationProtocol";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentPlatform {
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentDescriptor {
    pub environment_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub platform: Option<EnvironmentPlatform>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub orchestration_protocol_version: Option<u32>,
    #[serde(default)]
    pub capabilities: Value,
}

impl EnvironmentDescriptor {
    pub fn supports_access_token_renewal(&self) -> bool {
        self.capabilities
            .get("accessTokenRenewal")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ClientMetadata {
    pub label: Option<String>,
    pub device_type: Option<String>,
    pub os: Option<String>,
    pub scope: Option<String>,
}

#[derive(Clone, Deserialize)]
struct WireAccessToken {
    access_token: String,
    issued_token_type: String,
    token_type: String,
    expires_in: f64,
    scope: String,
}

#[derive(Clone)]
pub struct AccessToken {
    pub access_token: String,
    pub issued_token_type: String,
    pub token_type: String,
    pub expires_in_secs: i64,
    pub scope: String,
    pub issued_at_secs: i64,
}

impl AccessToken {
    pub fn expires_at_secs(&self) -> i64 {
        self.issued_at_secs.saturating_add(self.expires_in_secs)
    }

    pub fn needs_renewal(&self, now_secs: i64, leeway_secs: i64) -> bool {
        now_secs.saturating_add(leeway_secs) >= self.expires_at_secs()
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessToken")
            .field("access_token", &"[redacted]")
            .field("token_type", &self.token_type)
            .field("expires_in_secs", &self.expires_in_secs)
            .field("scope", &self.scope)
            .field("issued_at_secs", &self.issued_at_secs)
            .finish()
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsTicket {
    pub ticket: String,
    pub expires_at: String,
}

impl fmt::Debug for WsTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsTicket")
            .field("ticket", &"[redacted]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct StoredT3Secret {
    pub base_url: String,
    pub environment_id: String,
    pub dpop_pkcs8_b64: String,
    pub access_token: String,
    pub token_type: String,
    pub scope: String,
    pub issued_at_secs: i64,
    pub expires_in_secs: i64,
}

impl fmt::Debug for StoredT3Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredT3Secret")
            .field("base_url", &self.base_url)
            .field("environment_id", &self.environment_id)
            .field("dpop_pkcs8_b64", &"[redacted]")
            .field("access_token", &"[redacted]")
            .field("token_type", &self.token_type)
            .field("expires_in_secs", &self.expires_in_secs)
            .finish()
    }
}

impl StoredT3Secret {
    pub fn from_parts(
        base_url: impl Into<String>,
        environment_id: impl Into<String>,
        keypair: &DpopKeyPair,
        token: &AccessToken,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            environment_id: environment_id.into(),
            dpop_pkcs8_b64: STANDARD.encode(keypair.pkcs8_bytes()),
            access_token: token.access_token.clone(),
            token_type: token.token_type.clone(),
            scope: token.scope.clone(),
            issued_at_secs: token.issued_at_secs,
            expires_in_secs: token.expires_in_secs,
        }
    }

    pub fn keypair(&self) -> Result<DpopKeyPair, T3Error> {
        let bytes = STANDARD
            .decode(&self.dpop_pkcs8_b64)
            .map_err(|e| T3Error::Crypto(format!("invalid stored dpop key encoding: {e}")))?;
        DpopKeyPair::from_pkcs8(&bytes)
    }

    pub fn access_token(&self) -> AccessToken {
        AccessToken {
            access_token: self.access_token.clone(),
            issued_token_type: TOKEN_TYPE_ACCESS.to_string(),
            token_type: self.token_type.clone(),
            expires_in_secs: self.expires_in_secs,
            scope: self.scope.clone(),
            issued_at_secs: self.issued_at_secs,
        }
    }
}

pub trait SecretStore: Send + Sync {
    fn load(&self, device_id: &str) -> Result<Option<StoredT3Secret>, T3Error>;
    fn save(&self, device_id: &str, secret: &StoredT3Secret) -> Result<(), T3Error>;
    fn delete(&self, device_id: &str) -> Result<(), T3Error>;
}

#[derive(Debug, Clone)]
pub struct FileSecretStore {
    dir: PathBuf,
}

impl FileSecretStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn secret_path(&self, device_id: &str) -> Result<PathBuf, T3Error> {
        validate_device_id(device_id)?;
        Ok(self.dir.join(format!("{device_id}.json")))
    }

    fn ensure_dir(&self) -> Result<(), T3Error> {
        fs::create_dir_all(&self.dir)
            .map_err(|e| T3Error::Storage(format!("create secret dir: {e}")))?;
        set_dir_mode_0700(&self.dir)?;
        Ok(())
    }
}

impl SecretStore for FileSecretStore {
    fn load(&self, device_id: &str) -> Result<Option<StoredT3Secret>, T3Error> {
        let path = self.secret_path(device_id)?;
        match fs::read(&path) {
            Ok(bytes) => {
                let parsed = serde_json::from_slice(&bytes)
                    .map_err(|e| T3Error::Storage(format!("parse secret file: {e}")))?;
                Ok(Some(parsed))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(T3Error::Storage(format!("read secret file: {err}"))),
        }
    }

    fn save(&self, device_id: &str, secret: &StoredT3Secret) -> Result<(), T3Error> {
        self.ensure_dir()?;
        let path = self.secret_path(device_id)?;
        let tmp = self.dir.join(format!(".{device_id}.tmp.{}", std::process::id()));
        let bytes = serde_json::to_vec(secret)
            .map_err(|e| T3Error::Serialization(format!("encode secret: {e}")))?;
        write_private_file(&tmp, &bytes)?;
        fs::rename(&tmp, &path).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            T3Error::Storage(format!("commit secret file: {e}"))
        })?;
        Ok(())
    }

    fn delete(&self, device_id: &str) -> Result<(), T3Error> {
        let path = self.secret_path(device_id)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(T3Error::Storage(format!("delete secret file: {err}"))),
        }
    }
}
pub const KEYCHAIN_SERVICE: &str = "dev.ygpt.loka.t3code";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeychainError {
    Unavailable(String),
    Other(String),
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "keychain unavailable: {msg}"),
            Self::Other(msg) => write!(f, "keychain error: {msg}"),
        }
    }
}

pub trait KeychainBackend: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError>;
    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError>;
    fn delete(&self, service: &str, account: &str) -> Result<(), KeychainError>;
}

#[derive(Debug, Clone, Default)]
pub struct UnavailableKeychain;

impl KeychainBackend for UnavailableKeychain {
    fn get(&self, _service: &str, _account: &str) -> Result<Option<String>, KeychainError> {
        Err(KeychainError::Unavailable("keychain disabled or unsupported on this platform".into()))
    }

    fn set(&self, _service: &str, _account: &str, _secret: &str) -> Result<(), KeychainError> {
        Err(KeychainError::Unavailable("keychain disabled or unsupported on this platform".into()))
    }

    fn delete(&self, _service: &str, _account: &str) -> Result<(), KeychainError> {
        Err(KeychainError::Unavailable("keychain disabled or unsupported on this platform".into()))
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Default)]
pub struct MacOsSecurityKeychain;

#[cfg(target_os = "macos")]
impl MacOsSecurityKeychain {
    fn classify_failure(code: Option<i32>, stderr: &str) -> KeychainError {
        let lower = stderr.to_ascii_lowercase();
        let unavailable = matches!(code, Some(36 | 45 | 50 | 51))
            || lower.contains("-25308")
            || lower.contains("-25294")
            || lower.contains("-25295")
            || lower.contains("-25291")
            || lower.contains("-25293")
            || lower.contains("-128")
            || lower.contains("interaction is not allowed")
            || lower.contains("keychain is locked")
            || lower.contains("no such keychain")
            || lower.contains("not available")
            || lower.contains("operation not permitted");
        let summary = format!("security exited with {:?}", code);
        if unavailable {
            KeychainError::Unavailable(summary)
        } else {
            KeychainError::Other(summary)
        }
    }

    fn is_not_found(code: Option<i32>, stderr: &str) -> bool {
        code == Some(44)
            || stderr.contains("-25300")
            || stderr.to_ascii_lowercase().contains("could not be found in the keychain")
    }
}

#[cfg(target_os = "macos")]
impl KeychainBackend for MacOsSecurityKeychain {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        let output = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-w", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| KeychainError::Unavailable(format!("spawn security: {e}")))?;
        if output.status.success() {
            let raw = String::from_utf8(output.stdout)
                .map_err(|_| KeychainError::Other("keychain item is not valid utf-8".into()))?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            return decode_keychain_secret(trimmed).map(Some);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if Self::is_not_found(output.status.code(), &stderr) {
            return Ok(None);
        }
        Err(Self::classify_failure(output.status.code(), &stderr))
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError> {
        let hex = encode_hex(secret.as_bytes());
        let mut child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| KeychainError::Unavailable(format!("spawn security: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            let line = format!("add-generic-password -U -s {service} -a {account} -X {hex}\n");
            stdin
                .write_all(line.as_bytes())
                .map_err(|e| KeychainError::Unavailable(format!("write security stdin: {e}")))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| KeychainError::Unavailable(format!("wait security: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(Self::classify_failure(output.status.code(), &stderr))
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), KeychainError> {
        let output = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| KeychainError::Unavailable(format!("spawn security: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if Self::is_not_found(output.status.code(), &stderr) {
            return Ok(());
        }
        Err(Self::classify_failure(output.status.code(), &stderr))
    }
}

#[cfg(target_os = "macos")]
pub struct PlatformKeychain {
    force_file: bool,
}

#[cfg(target_os = "macos")]
impl Default for PlatformKeychain {
    fn default() -> Self {
        let force_file = loka_shared::loka_env::var("T3_SECRET_STORE")
            .map(|v| v.trim().eq_ignore_ascii_case("file"))
            .unwrap_or(false);
        Self { force_file }
    }
}

#[cfg(target_os = "macos")]
impl KeychainBackend for PlatformKeychain {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
        if self.force_file {
            return UnavailableKeychain.get(service, account);
        }
        MacOsSecurityKeychain.get(service, account)
    }

    fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError> {
        if self.force_file {
            return UnavailableKeychain.set(service, account, secret);
        }
        MacOsSecurityKeychain.set(service, account, secret)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), KeychainError> {
        if self.force_file {
            return UnavailableKeychain.delete(service, account);
        }
        MacOsSecurityKeychain.delete(service, account)
    }
}

#[cfg(not(target_os = "macos"))]
pub type PlatformKeychain = UnavailableKeychain;

pub struct KeychainSecretStore<B: KeychainBackend = PlatformKeychain> {
    backend: B,
    fallback: FileSecretStore,
    service: String,
}

impl KeychainSecretStore<PlatformKeychain> {
    pub fn new(fallback_dir: impl Into<PathBuf>) -> Self {
        Self::with_backend(PlatformKeychain::default(), FileSecretStore::new(fallback_dir), KEYCHAIN_SERVICE)
    }
}

impl<B: KeychainBackend> KeychainSecretStore<B> {
    pub fn with_backend(backend: B, fallback: FileSecretStore, service: impl Into<String>) -> Self {
        Self {
            backend,
            fallback,
            service: service.into(),
        }
    }

    fn account_for(device_id: &str) -> Result<String, T3Error> {
        validate_device_id(device_id)?;
        Ok(format!("device:{device_id}"))
    }
}

impl<B: KeychainBackend> SecretStore for KeychainSecretStore<B> {
    fn load(&self, device_id: &str) -> Result<Option<StoredT3Secret>, T3Error> {
        let account = Self::account_for(device_id)?;
        match self.backend.get(&self.service, &account) {
            Ok(Some(raw)) => {
                let parsed: StoredT3Secret = serde_json::from_str(&raw)
                    .map_err(|_| T3Error::Storage("parse keychain secret failed".into()))?;
                let _ = self.fallback.delete(device_id);
                Ok(Some(parsed))
            }
            Ok(None) => {
                let Some(legacy) = self.fallback.load(device_id)? else {
                    return Ok(None);
                };
                let encoded = serde_json::to_string(&legacy)
                    .map_err(|e| T3Error::Serialization(format!("encode secret: {e}")))?;
                if self.backend.set(&self.service, &account, &encoded).is_ok() {
                    let _ = self.fallback.delete(device_id);
                }
                Ok(Some(legacy))
            }
            Err(KeychainError::Unavailable(_)) => self.fallback.load(device_id),
            Err(KeychainError::Other(msg)) => {
                if let Some(legacy) = self.fallback.load(device_id)? {
                    return Ok(Some(legacy));
                }
                Err(T3Error::Storage(msg))
            }
        }
    }

    fn save(&self, device_id: &str, secret: &StoredT3Secret) -> Result<(), T3Error> {
        let account = Self::account_for(device_id)?;
        let encoded = serde_json::to_string(secret)
            .map_err(|e| T3Error::Serialization(format!("encode secret: {e}")))?;
        match self.backend.set(&self.service, &account, &encoded) {
            Ok(()) => {
                let _ = self.fallback.delete(device_id);
                Ok(())
            }
            Err(KeychainError::Unavailable(_)) => self.fallback.save(device_id, secret),
            Err(KeychainError::Other(msg)) => Err(T3Error::Storage(msg)),
        }
    }

    fn delete(&self, device_id: &str) -> Result<(), T3Error> {
        let account = Self::account_for(device_id)?;
        let keychain_result = match self.backend.delete(&self.service, &account) {
            Ok(()) | Err(KeychainError::Unavailable(_)) => Ok(()),
            Err(KeychainError::Other(msg)) => Err(T3Error::Storage(msg)),
        };
        let file_result = self.fallback.delete(device_id);
        keychain_result.and(file_result)
    }
}

#[cfg(any(test, target_os = "macos"))]
fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(any(test, target_os = "macos"))]
fn decode_keychain_secret(raw: &str) -> Result<String, KeychainError> {
    if raw.starts_with('{') {
        return Ok(raw.to_string());
    }
    if raw.len().is_multiple_of(2) && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut bytes = Vec::with_capacity(raw.len() / 2);
        let raw_bytes = raw.as_bytes();
        let (chunks, _) = raw_bytes.as_chunks::<2>();
        for chunk in chunks {
            let hi = hex_nibble(chunk[0])?;
            let lo = hex_nibble(chunk[1])?;
            bytes.push((hi << 4) | lo);
        }
        return String::from_utf8(bytes)
            .map_err(|_| KeychainError::Other("decoded keychain item is not valid utf-8".into()));
    }
    Ok(raw.to_string())
}

#[cfg(any(test, target_os = "macos"))]
fn hex_nibble(b: u8) -> Result<u8, KeychainError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(KeychainError::Other("invalid hex in keychain item".into())),
    }
}

fn validate_device_id(device_id: &str) -> Result<(), T3Error> {
    if device_id.is_empty()
        || device_id.len() > 128
        || !device_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(T3Error::Storage("invalid device id for secret store".into()));
    }
    Ok(())
}

#[cfg(unix)]
fn set_dir_mode_0700(dir: &Path) -> Result<(), T3Error> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
        .map_err(|e| T3Error::Storage(format!("chmod secret dir: {e}")))
}

#[cfg(not(unix))]
fn set_dir_mode_0700(_dir: &Path) -> Result<(), T3Error> {
    Ok(())
}

#[cfg(unix)]
fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), T3Error> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| T3Error::Storage(format!("open secret file: {e}")))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|e| T3Error::Storage(format!("chmod secret file: {e}")))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| T3Error::Storage(format!("write secret file: {e}")))
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), T3Error> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)
        .map_err(|e| T3Error::Storage(format!("open secret file: {e}")))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| T3Error::Storage(format!("write secret file: {e}")))
}

#[derive(Clone)]
pub struct T3AuthClient {
    http: Client,
    expected_protocol_version: Option<u32>,
}

impl T3AuthClient {
    pub fn new() -> Result<Self, T3Error> {
        let http = Client::builder()
            .timeout(DEFAULT_TIMEOUT)
            .build()
            .map_err(|e| T3Error::NetworkUnreachable(format!("build http client: {e}")))?;
        Ok(Self {
            http,
            expected_protocol_version: Some(ORCHESTRATION_PROTOCOL_VERSION),
        })
    }

    pub fn with_http(http: Client) -> Self {
        Self {
            http,
            expected_protocol_version: Some(ORCHESTRATION_PROTOCOL_VERSION),
        }
    }

    pub fn with_expected_protocol(mut self, version: Option<u32>) -> Self {
        self.expected_protocol_version = version;
        self
    }

    pub async fn discover_environment(
        &self,
        base_url: &str,
    ) -> Result<EnvironmentDescriptor, T3Error> {
        let url = endpoint_url(base_url, "/.well-known/t3/environment")?;
        let response = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| T3Error::NetworkUnreachable(format!("discover {url}: {e}")))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| T3Error::NetworkUnreachable(format!("read discovery body: {e}")))?;
        if !status.is_success() {
            return Err(map_http_error(status, &body, false));
        }
        let descriptor: EnvironmentDescriptor = serde_json::from_str(&body)
            .map_err(|e| T3Error::Serialization(format!("decode environment descriptor: {e}")))?;
        if descriptor.environment_id.trim().is_empty() {
            return Err(T3Error::ProtocolMismatch {
                expected: "non-empty environmentId".into(),
                actual: "empty environmentId".into(),
            });
        }
        if let Some(expected) = self.expected_protocol_version {
            if let Some(actual) = descriptor.orchestration_protocol_version {
                if actual != expected {
                    return Err(T3Error::ProtocolMismatch {
                        expected: expected.to_string(),
                        actual: actual.to_string(),
                    });
                }
            }
        }
        Ok(descriptor)
    }

    pub async fn bootstrap(
        &self,
        base_url: &str,
        pairing_code: &str,
        keypair: &DpopKeyPair,
        metadata: Option<&ClientMetadata>,
    ) -> Result<AccessToken, T3Error> {
        let code = pairing_code.trim();
        if code.is_empty() {
            return Err(T3Error::AuthExpired("pairing code cannot be empty".into()));
        }
        let url = endpoint_url(base_url, "/oauth/token")?;
        let proof = keypair.sign_proof("POST", &url, None)?;
        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", GRANT_TYPE_TOKEN_EXCHANGE.to_string()),
            ("subject_token", code.to_string()),
            ("subject_token_type", TOKEN_TYPE_BOOTSTRAP.to_string()),
            ("requested_token_type", TOKEN_TYPE_ACCESS.to_string()),
        ];
        if let Some(meta) = metadata {
            if let Some(scope) = meta.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                form.push(("scope", scope.to_string()));
            }
            if let Some(label) = meta.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                form.push(("client_label", label.to_string()));
            }
            if let Some(device_type) = meta
                .device_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                form.push(("client_device_type", device_type.to_string()));
            }
            if let Some(os) = meta.os.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                form.push(("client_os", os.to_string()));
            }
        }
        self.exchange_token(&url, &proof, &form, false).await
    }

    pub async fn renew(
        &self,
        base_url: &str,
        access_token: &str,
        keypair: &DpopKeyPair,
    ) -> Result<AccessToken, T3Error> {
        let token = access_token.trim();
        if token.is_empty() {
            return Err(T3Error::AuthExpired("access token cannot be empty".into()));
        }
        let url = endpoint_url(base_url, "/oauth/token")?;
        let proof = keypair.sign_proof("POST", &url, None)?;
        let form: Vec<(&str, String)> = vec![
            ("grant_type", GRANT_TYPE_TOKEN_EXCHANGE.to_string()),
            ("subject_token", token.to_string()),
            ("subject_token_type", TOKEN_TYPE_ACCESS.to_string()),
            ("requested_token_type", TOKEN_TYPE_ACCESS.to_string()),
        ];
        self.exchange_token(&url, &proof, &form, true).await
    }

    async fn exchange_token(
        &self,
        url: &str,
        dpop_proof: &str,
        form: &[(&str, String)],
        is_renewal: bool,
    ) -> Result<AccessToken, T3Error> {
        let response = self
            .http
            .post(url)
            .header("DPoP", dpop_proof)
            .form(form)
            .send()
            .await
            .map_err(|e| T3Error::NetworkUnreachable(format!("token exchange {url}: {e}")))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| T3Error::NetworkUnreachable(format!("read token body: {e}")))?;
        if !status.is_success() {
            return Err(map_http_error(status, &body, is_renewal));
        }
        let wire: WireAccessToken = serde_json::from_str(&body)
            .map_err(|e| T3Error::Serialization(format!("decode access token: {e}")))?;
        if wire.access_token.trim().is_empty() {
            return Err(T3Error::Serialization("empty access_token in response".into()));
        }
        Ok(AccessToken {
            access_token: wire.access_token,
            issued_token_type: wire.issued_token_type,
            token_type: wire.token_type,
            expires_in_secs: wire.expires_in.max(0.0) as i64,
            scope: wire.scope,
            issued_at_secs: now_unix_secs(),
        })
    }

    pub async fn mint_ws_ticket(
        &self,
        base_url: &str,
        access_token: &str,
        keypair: &DpopKeyPair,
    ) -> Result<WsTicket, T3Error> {
        let scoped_url = endpoint_url(base_url, "/api/auth/websocket-ticket/rpc")?;
        match self
            .request_ws_ticket(&scoped_url, access_token, keypair)
            .await
        {
            Ok(ticket) => Ok(ticket),
            Err(WsTicketAttempt::NotFound) => {
                let bare_url = endpoint_url(base_url, "/api/auth/websocket-ticket")?;
                self.request_ws_ticket(&bare_url, access_token, keypair)
                    .await
                    .map_err(|err| match err {
                        WsTicketAttempt::NotFound => T3Error::ProtocolMismatch {
                            expected: "websocket-ticket endpoint".into(),
                            actual: "404 Not Found".into(),
                        },
                        WsTicketAttempt::Error(e) => e,
                    })
            }
            Err(WsTicketAttempt::Error(e)) => Err(e),
        }
    }

    async fn request_ws_ticket(
        &self,
        url: &str,
        access_token: &str,
        keypair: &DpopKeyPair,
    ) -> Result<WsTicket, WsTicketAttempt> {
        let proof = keypair
            .sign_proof("POST", url, Some(access_token))
            .map_err(WsTicketAttempt::Error)?;
        let response = self
            .http
            .post(url)
            .header("Authorization", format!("DPoP {access_token}"))
            .header("DPoP", proof)
            .send()
            .await
            .map_err(|e| {
                WsTicketAttempt::Error(T3Error::NetworkUnreachable(format!(
                    "mint ws ticket {url}: {e}"
                )))
            })?;
        let status = response.status();
        let body = response.text().await.map_err(|e| {
            WsTicketAttempt::Error(T3Error::NetworkUnreachable(format!(
                "read ws ticket body: {e}"
            )))
        })?;
        if status == StatusCode::NOT_FOUND {
            return Err(WsTicketAttempt::NotFound);
        }
        if !status.is_success() {
            return Err(WsTicketAttempt::Error(map_http_error(status, &body, false)));
        }
        let ticket: WsTicket = serde_json::from_str(&body).map_err(|e| {
            WsTicketAttempt::Error(T3Error::Serialization(format!("decode ws ticket: {e}")))
        })?;
        if ticket.ticket.trim().is_empty() {
            return Err(WsTicketAttempt::Error(T3Error::Serialization(
                "empty ws ticket in response".into(),
            )));
        }
        Ok(ticket)
    }
}

enum WsTicketAttempt {
    NotFound,
    Error(T3Error),
}

pub fn endpoint_url(base_url: &str, path: &str) -> Result<String, T3Error> {
    let mut url =
        Url::parse(base_url.trim()).map_err(|e| T3Error::InvalidUrl(format!("{base_url}: {e}")))?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(T3Error::InvalidUrl(format!(
                "base_url must be http or https, got {other}"
            )));
        }
    }
    let clean_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let base_path = url.path().trim_end_matches('/');
    url.set_path(&format!("{base_path}{clean_path}"));
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

pub fn build_ws_connect_url(
    base_url: &str,
    ticket: &str,
    keypair: &DpopKeyPair,
) -> Result<String, T3Error> {
    let http_ws_url = endpoint_url(base_url, "/ws")?;
    let upgrade_proof = keypair.sign_proof("GET", &http_ws_url, Some(ticket))?;
    let mut ws_url = Url::parse(&http_ws_url)
        .map_err(|e| T3Error::InvalidUrl(format!("{http_ws_url}: {e}")))?;
    let ws_scheme = match ws_url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => {
            return Err(T3Error::InvalidUrl(format!(
                "unsupported base_url scheme for ws: {other}"
            )));
        }
    };
    ws_url
        .set_scheme(ws_scheme)
        .map_err(|_| T3Error::InvalidUrl(http_ws_url.clone()))?;
    {
        let mut query = ws_url.query_pairs_mut();
        query.append_pair("wsTicket", ticket);
        query.append_pair("dpop", &upgrade_proof);
        query.append_pair(
            ORCHESTRATION_PROTOCOL_QUERY_PARAM,
            &ORCHESTRATION_PROTOCOL_VERSION.to_string(),
        );
    }
    Ok(ws_url.to_string())
}

fn map_http_error(status: StatusCode, body: &str, is_renewal: bool) -> T3Error {
    let summary = summarize_error_body(body);
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            let lowered = summary.to_ascii_lowercase();
            if is_renewal
                || lowered.contains("revoked")
                || lowered.contains("session_revoked")
                || lowered.contains("invalid_grant")
            {
                T3Error::AuthRevoked(format!("HTTP {}: {summary}", status.as_u16()))
            } else {
                T3Error::AuthExpired(format!("HTTP {}: {summary}", status.as_u16()))
            }
        }
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => {
            T3Error::Timeout(format!("HTTP {}: {summary}", status.as_u16()))
        }
        _ => T3Error::NetworkUnreachable(format!("HTTP {}: {summary}", status.as_u16())),
    }
}

fn summarize_error_body(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(reason) = value
            .get("reason")
            .or_else(|| value.get("message"))
            .or_else(|| value.get("error_description"))
            .or_else(|| value.get("error"))
            .and_then(Value::as_str)
        {
            return reason.chars().take(200).collect();
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "empty response".into()
    } else {
        trimmed.chars().take(200).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::t3::dpop::{verify_dpop_proof, DPOP_MAX_CLOCK_SKEW_SECS};

    #[derive(Clone)]
    struct MockRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: String,
    }

    async fn spawn_mock_http<F>(handler: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(MockRequest) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let mut total = 0usize;
                    let header_end = loop {
                        let n = stream.read(&mut buf[total..]).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        total += n;
                        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let mut lines = head.split("\r\n");
                    let req_line = lines.next().unwrap_or("");
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut headers = HashMap::new();
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                        }
                    }
                    let content_len: usize = headers
                        .get("content-length")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    while total < header_end + content_len {
                        let n = stream.read(&mut buf[total..]).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        total += n;
                    }
                    let body = String::from_utf8_lossy(
                        &buf[header_end..header_end.saturating_add(content_len).min(total)],
                    )
                    .to_string();
                    let (status, resp_body) = handler(MockRequest {
                        method,
                        path,
                        headers,
                        body,
                    });
                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        404 => "Not Found",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn parse_form(body: &str) -> HashMap<String, String> {
        url::form_urlencoded::parse(body.as_bytes())
            .into_owned()
            .collect()
    }

    #[tokio::test]
    async fn discover_bootstrap_renew_and_mint_ws_ticket_against_mock_server() {
        let kp = DpopKeyPair::generate().unwrap();
        let expected_jkt = kp.thumbprint().to_string();
        let fallback_mode = Arc::new(Mutex::new(false));
        let fallback_flag = fallback_mode.clone();

        let (base, server) = spawn_mock_http(move |req| {
            let base_url = format!("http://{}", req.headers.get("host").cloned().unwrap_or_default());
            match (req.method.as_str(), req.path.as_str()) {
                ("GET", "/.well-known/t3/environment") => (
                    200,
                    serde_json::json!({
                        "environmentId": "env-box-01",
                        "label": "Dev Box",
                        "platform": { "os": "linux", "arch": "x64", "machine": "server" },
                        "serverVersion": "1.2.3",
                        "orchestrationProtocolVersion": 2,
                        "capabilities": { "accessTokenRenewal": true }
                    })
                    .to_string(),
                ),
                ("POST", "/oauth/token") => {
                    let proof = req.headers.get("dpop").expect("DPoP header");
                    let full_url = format!("{base_url}/oauth/token");
                    let verified = verify_dpop_proof(
                        proof,
                        "POST",
                        &full_url,
                        None,
                        Some(&expected_jkt),
                        now_unix_secs(),
                        DPOP_MAX_CLOCK_SKEW_SECS,
                    );
                    if verified.is_err() {
                        return (401, r#"{"reason":"invalid_dpop"}"#.into());
                    }
                    let form = parse_form(&req.body);
                    if form.get("grant_type").map(String::as_str) != Some(GRANT_TYPE_TOKEN_EXCHANGE) {
                        return (400, r#"{"reason":"invalid_grant_type"}"#.into());
                    }
                    match form.get("subject_token_type").map(String::as_str) {
                        Some(TOKEN_TYPE_BOOTSTRAP) => {
                            if form.get("subject_token").map(String::as_str) == Some("PAIR-GOOD") {
                                (
                                    200,
                                    serde_json::json!({
                                        "access_token": "tok-v1",
                                        "issued_token_type": TOKEN_TYPE_ACCESS,
                                        "token_type": "DPoP",
                                        "expires_in": 3600,
                                        "scope": "orchestration:read orchestration:operate"
                                    })
                                    .to_string(),
                                )
                            } else {
                                (401, r#"{"reason":"invalid_pairing_code"}"#.into())
                            }
                        }
                        Some(TOKEN_TYPE_ACCESS) => {
                            if form.get("subject_token").map(String::as_str) == Some("tok-v1") {
                                (
                                    200,
                                    serde_json::json!({
                                        "access_token": "tok-v2",
                                        "issued_token_type": TOKEN_TYPE_ACCESS,
                                        "token_type": "DPoP",
                                        "expires_in": 3600,
                                        "scope": "orchestration:read orchestration:operate"
                                    })
                                    .to_string(),
                                )
                            } else {
                                (401, r#"{"reason":"session_revoked"}"#.into())
                            }
                        }
                        _ => (400, r#"{"reason":"unknown_token_type"}"#.into()),
                    }
                }
                ("POST", "/api/auth/websocket-ticket/rpc") => {
                    if *fallback_flag.lock().unwrap() {
                        return (404, r#"{"reason":"not_found"}"#.into());
                    }
                    let auth = req.headers.get("authorization").cloned().unwrap_or_default();
                    let Some(token) = auth.strip_prefix("DPoP ") else {
                        return (401, r#"{"reason":"missing_dpop_auth"}"#.into());
                    };
                    let proof = req.headers.get("dpop").expect("DPoP header");
                    let full_url = format!("{base_url}/api/auth/websocket-ticket/rpc");
                    if verify_dpop_proof(
                        proof,
                        "POST",
                        &full_url,
                        Some(token),
                        Some(&expected_jkt),
                        now_unix_secs(),
                        DPOP_MAX_CLOCK_SKEW_SECS,
                    )
                    .is_err()
                    {
                        return (401, r#"{"reason":"bad_dpop_proof"}"#.into());
                    }
                    (
                        200,
                        r#"{"ticket":"ws-ticket-rpc-1","expiresAt":"2030-01-01T00:00:00Z"}"#.into(),
                    )
                }
                ("POST", "/api/auth/websocket-ticket") => {
                    let auth = req.headers.get("authorization").cloned().unwrap_or_default();
                    let Some(token) = auth.strip_prefix("DPoP ") else {
                        return (401, r#"{"reason":"missing_dpop_auth"}"#.into());
                    };
                    let proof = req.headers.get("dpop").expect("DPoP header");
                    let full_url = format!("{base_url}/api/auth/websocket-ticket");
                    if verify_dpop_proof(
                        proof,
                        "POST",
                        &full_url,
                        Some(token),
                        Some(&expected_jkt),
                        now_unix_secs(),
                        DPOP_MAX_CLOCK_SKEW_SECS,
                    )
                    .is_err()
                    {
                        return (401, r#"{"reason":"bad_fallback_dpop"}"#.into());
                    }
                    (
                        200,
                        r#"{"ticket":"ws-ticket-bare-2","expiresAt":"2030-01-01T00:00:00Z"}"#.into(),
                    )
                }
                _ => (404, r#"{"reason":"unhandled"}"#.into()),
            }
        })
        .await;

        let client = T3AuthClient::new().unwrap();
        let desc = client.discover_environment(&base).await.unwrap();
        assert_eq!(desc.environment_id, "env-box-01");
        assert!(desc.supports_access_token_renewal());

        let meta = ClientMetadata {
            label: Some("Loka Bridge".into()),
            device_type: Some("desktop".into()),
            os: Some("darwin".into()),
            scope: None,
        };
        let tok1 = client.bootstrap(&base, "PAIR-GOOD", &kp, Some(&meta)).await.unwrap();
        assert_eq!(tok1.access_token, "tok-v1");
        assert_eq!(tok1.token_type, "DPoP");
        assert!(!format!("{tok1:?}").contains("tok-v1"));

        let bad_pair = client.bootstrap(&base, "PAIR-BAD", &kp, None).await;
        assert!(matches!(bad_pair, Err(T3Error::AuthExpired(_))));

        let tok2 = client.renew(&base, &tok1.access_token, &kp).await.unwrap();
        assert_eq!(tok2.access_token, "tok-v2");

        let revoked = client.renew(&base, "tok-stale", &kp).await;
        assert!(matches!(revoked, Err(T3Error::AuthRevoked(_))));

        let ticket = client.mint_ws_ticket(&base, &tok2.access_token, &kp).await.unwrap();
        assert_eq!(ticket.ticket, "ws-ticket-rpc-1");
        assert!(!format!("{ticket:?}").contains("ws-ticket-rpc-1"));

        *fallback_mode.lock().unwrap() = true;
        let fallback_ticket = client.mint_ws_ticket(&base, &tok2.access_token, &kp).await.unwrap();
        assert_eq!(fallback_ticket.ticket, "ws-ticket-bare-2");

        let ws_url = build_ws_connect_url(&base, &ticket.ticket, &kp).unwrap();
        let parsed = Url::parse(&ws_url).unwrap();
        assert_eq!(parsed.scheme(), "ws");
        assert_eq!(parsed.path(), "/ws");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("wsTicket").map(String::as_str), Some("ws-ticket-rpc-1"));
        assert_eq!(params.get("orchestrationProtocol").map(String::as_str), Some("2"));
        let upgrade_proof = params.get("dpop").expect("upgrade dpop param");
        verify_dpop_proof(
            upgrade_proof,
            "GET",
            &format!("{base}/ws"),
            Some("ws-ticket-rpc-1"),
            Some(kp.thumbprint()),
            now_unix_secs(),
            DPOP_MAX_CLOCK_SKEW_SECS,
        )
        .unwrap();

        server.abort();
    }

    #[tokio::test]
    async fn discover_environment_rejects_protocol_mismatch() {
        let (base, server) = spawn_mock_http(|_req| {
            (
                200,
                r#"{"environmentId":"env-old","orchestrationProtocolVersion":1,"capabilities":{}}"#
                    .into(),
            )
        })
        .await;
        let client = T3AuthClient::new().unwrap();
        let err = client.discover_environment(&base).await.unwrap_err();
        assert!(matches!(
            err,
            T3Error::ProtocolMismatch { ref expected, ref actual }
                if expected == "2" && actual == "1"
        ));
        server.abort();
    }

    #[test]
    fn file_secret_store_persists_with_0600_and_redacts_debug() {
        let dir = std::env::temp_dir().join(format!("loka-t3-secret-test-{}", uuid::Uuid::new_v4()));
        let store = FileSecretStore::new(&dir);
        let kp = DpopKeyPair::generate().unwrap();
        let token = AccessToken {
            access_token: "super-secret-access-token".into(),
            issued_token_type: TOKEN_TYPE_ACCESS.into(),
            token_type: "DPoP".into(),
            expires_in_secs: 3600,
            scope: "orchestration:read".into(),
            issued_at_secs: 1_750_000_000,
        };
        let secret = StoredT3Secret::from_parts("https://box.tailnet.ts.net", "env-1", &kp, &token);
        let dbg = format!("{secret:?}");
        assert!(!dbg.contains("super-secret-access-token"));
        assert!(!dbg.contains(&secret.dpop_pkcs8_b64));

        assert!(store.load("device-1").unwrap().is_none());
        store.save("device-1", &secret).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(store.secret_path("device-1").unwrap()).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        }

        let loaded = store.load("device-1").unwrap().unwrap();
        assert_eq!(loaded.access_token, "super-secret-access-token");
        assert_eq!(loaded.keypair().unwrap().thumbprint(), kp.thumbprint());

        assert!(store.load("../escape").is_err());

        store.delete("device-1").unwrap();
        assert!(store.load("device-1").unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }
    #[derive(Default)]
    struct MockKeychain {
        items: std::sync::Mutex<std::collections::HashMap<(String, String), String>>,
        unavailable: std::sync::atomic::AtomicBool,
    }

    impl MockKeychain {
        fn set_unavailable(&self, unavailable: bool) {
            self.unavailable.store(unavailable, std::sync::atomic::Ordering::SeqCst);
        }

        fn count(&self) -> usize {
            self.items.lock().unwrap().len()
        }
    }

    impl KeychainBackend for std::sync::Arc<MockKeychain> {
        fn get(&self, service: &str, account: &str) -> Result<Option<String>, KeychainError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(KeychainError::Unavailable("locked".into()));
            }
            Ok(self.items.lock().unwrap().get(&(service.into(), account.into())).cloned())
        }

        fn set(&self, service: &str, account: &str, secret: &str) -> Result<(), KeychainError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(KeychainError::Unavailable("locked".into()));
            }
            self.items.lock().unwrap().insert((service.into(), account.into()), secret.into());
            Ok(())
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), KeychainError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(KeychainError::Unavailable("locked".into()));
            }
            self.items.lock().unwrap().remove(&(service.into(), account.into()));
            Ok(())
        }
    }

    fn sample_secret(token_value: &str) -> StoredT3Secret {
        let kp = DpopKeyPair::generate().unwrap();
        let token = AccessToken {
            access_token: token_value.into(),
            issued_token_type: TOKEN_TYPE_ACCESS.into(),
            token_type: "DPoP".into(),
            expires_in_secs: 3600,
            scope: "orchestration:read orchestration:write".into(),
            issued_at_secs: 1_750_000_000,
        };
        StoredT3Secret::from_parts("https://box.tailnet.ts.net", "env-1", &kp, &token)
    }

    #[test]
    fn keychain_secret_store_crud_and_transparent_0600_migration() {
        let dir = std::env::temp_dir().join(format!("loka-t3-kc-migrate-{}", uuid::Uuid::new_v4()));
        let fallback = FileSecretStore::new(&dir);
        let legacy_secret = sample_secret("legacy-file-token");
        fallback.save("dev-legacy", &legacy_secret).unwrap();
        assert!(fallback.secret_path("dev-legacy").unwrap().exists());

        let backend = std::sync::Arc::new(MockKeychain::default());
        let store = KeychainSecretStore::with_backend(backend.clone(), FileSecretStore::new(&dir), KEYCHAIN_SERVICE);

        let migrated = store.load("dev-legacy").unwrap().unwrap();
        assert_eq!(migrated.access_token, "legacy-file-token");
        assert_eq!(backend.count(), 1);
        assert!(!fallback.secret_path("dev-legacy").unwrap().exists());

        let reloaded = store.load("dev-legacy").unwrap().unwrap();
        assert_eq!(reloaded.access_token, "legacy-file-token");

        let fresh_secret = sample_secret("fresh-kc-token");
        store.save("dev-fresh", &fresh_secret).unwrap();
        assert_eq!(backend.count(), 2);
        assert!(!fallback.secret_path("dev-fresh").unwrap().exists());
        assert_eq!(store.load("dev-fresh").unwrap().unwrap().access_token, "fresh-kc-token");

        assert!(store.load("../escape").is_err());
        assert!(store.save("../escape", &fresh_secret).is_err());
        assert!(store.delete("../escape").is_err());

        store.delete("dev-legacy").unwrap();
        store.delete("dev-fresh").unwrap();
        assert_eq!(backend.count(), 0);
        assert!(store.load("dev-legacy").unwrap().is_none());
        assert!(store.load("dev-fresh").unwrap().is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keychain_secret_store_falls_back_to_0600_when_unavailable() {
        let dir = std::env::temp_dir().join(format!("loka-t3-kc-fallback-{}", uuid::Uuid::new_v4()));
        let backend = std::sync::Arc::new(MockKeychain::default());
        backend.set_unavailable(true);
        let store = KeychainSecretStore::with_backend(backend.clone(), FileSecretStore::new(&dir), KEYCHAIN_SERVICE);

        let secret = sample_secret("fallback-secret-token");
        store.save("dev-headless", &secret).unwrap();
        assert_eq!(backend.count(), 0);
        let fallback = FileSecretStore::new(&dir);
        assert!(fallback.secret_path("dev-headless").unwrap().exists());

        let loaded = store.load("dev-headless").unwrap().unwrap();
        assert_eq!(loaded.access_token, "fallback-secret-token");

        backend.set_unavailable(false);
        let migrated = store.load("dev-headless").unwrap().unwrap();
        assert_eq!(migrated.access_token, "fallback-secret-token");
        assert_eq!(backend.count(), 1);
        assert!(!fallback.secret_path("dev-headless").unwrap().exists());

        store.delete("dev-headless").unwrap();
        assert_eq!(backend.count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_roundtrip_decodes_both_raw_and_hex_json() {
        let raw = r#"{"base_url":"https://box.tailnet.ts.net","access_token":"tok"}"#;
        assert_eq!(decode_keychain_secret(raw).unwrap(), raw);
        let hex = encode_hex(raw.as_bytes());
        assert_eq!(decode_keychain_secret(&hex).unwrap(), raw);
    }
}
