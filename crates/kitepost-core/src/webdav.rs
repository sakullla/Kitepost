//! Self-hosted WebDAV workspace sync with optional Argon2id + AES-256-GCM E2EE
//! and three-way conflict detection/resolution (R9).
//!
//! Privacy and safety guarantees:
//! - Only `collections/` and `environments/` are synchronised; `history/`,
//!   `cookies.json`, `settings.json`, UI preferences and credentials are never
//!   read or uploaded.
//! - Uses `reqwest` directly (`PROPFIND`, `MKCOL`, `GET`, `PUT`, `DELETE`) and
//!   reuses workspace `ProxyConfig` and `verify_tls` settings.
//! - When `e2ee_enabled == true`, both payload files (`.kpe`) and the sync
//!   manifest (`.kitepost-sync-manifest.json`) are encrypted locally with
//!   Argon2id + AES-256-GCM before leaving the machine. Wrong passphrases fail
//!   authentication without modifying any local files.
//! - When `e2ee_enabled == false` and `allow_plaintext_secrets == false`
//!   (default), entities are redacted via [`sanitize_collection_for_export`] /
//!   [`sanitize_environment_for_export`] prior to upload.
//! - Concurrent modifications on both sides (including modify/delete conflicts)
//!   abort automatic overwrite and return structured [`SyncConflict`] entries
//!   for explicit `keep_local` / `use_remote` / `keep_both` resolution.
//! - Every remote payload is downloaded, decrypted and validated via
//!   [`validate_collection`] / [`validate_environment`] before any local
//!   workspace file is modified.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{rand_core::RngCore, Aead, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use crate::error::{ErrorKind, KitepostError, Result};
use crate::http::validate_proxy_config;
use crate::model::{Collection, Environment, ProxyConfig, ProxyMode, Settings};
use crate::redact::{sanitize_collection_for_export, sanitize_environment_for_export, Redactor};
use crate::store::{atomic_write_json, validate_collection, validate_environment, Workspace};

pub const MANIFEST_FILE_NAME: &str = ".kitepost-sync-manifest.json";
pub const MANIFEST_VERSION: u32 = 1;
pub const E2EE_ENVELOPE_VERSION: u32 = 1;
pub const E2EE_ENVELOPE_ALG: &str = "argon2id-aes256gcm";

const ARGON2_M_COST_KIB: u32 = 19_456;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;
const DEFAULT_WEBDAV_TIMEOUT_MS: u64 = 30_000;
const MANIFEST_AAD: &[u8] = b"kitepost:sync:manifest:v1";

// ---------------------------------------------------------------------------
// Public configuration, state & outcome types
// ---------------------------------------------------------------------------

/// Persistent non-secret WebDAV configuration stored outside the workspace
/// directory (e.g. `<app_config_dir>/sync-config.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WebDavConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub remote_url: String,
    #[serde(default)]
    pub remote_path: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub e2ee_enabled: bool,
    /// When `e2ee_enabled == false`, secrets are redacted before upload unless
    /// the user explicitly opts into plaintext upload.
    #[serde(default)]
    pub allow_plaintext_secrets: bool,
    #[serde(default)]
    pub auto_sync_on_start: bool,
    #[serde(default)]
    pub auto_sync_on_save: bool,
}

/// Sensitive WebDAV credentials kept in memory or in an isolated credential
/// store outside the workspace directory. Never serialized into workspace JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebDavCredentials {
    pub password: String,
    pub e2ee_passphrase: Option<String>,
}

/// HTTP transport options reused from workspace [`Settings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebDavTransportOptions {
    pub verify_tls: bool,
    pub proxy: ProxyConfig,
    pub timeout_ms: u64,
    pub extra_root_certs_der: Vec<Vec<u8>>,
}

impl Default for WebDavTransportOptions {
    fn default() -> Self {
        Self {
            verify_tls: true,
            proxy: ProxyConfig::default(),
            timeout_ms: DEFAULT_WEBDAV_TIMEOUT_MS,
            extra_root_certs_der: Vec::new(),
        }
    }
}

impl WebDavTransportOptions {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            verify_tls: settings.verify_tls.unwrap_or(true),
            proxy: settings.proxy.clone().unwrap_or_default(),
            timeout_ms: settings
                .default_timeout_ms
                .unwrap_or(DEFAULT_WEBDAV_TIMEOUT_MS),
            extra_root_certs_der: Vec::new(),
        }
    }
}

/// E2EE authenticated encryption envelope persisted on the WebDAV server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E2eeEnvelope {
    pub v: u32,
    pub alg: String,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

/// Synchronised workspace entity kind (only collections and environments).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncEntityKind {
    Collection,
    Environment,
}

impl SyncEntityKind {
    pub fn key_prefix(self) -> &'static str {
        match self {
            Self::Collection => "collection",
            Self::Environment => "environment",
        }
    }

    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Collection => "collections",
            Self::Environment => "environments",
        }
    }
}

/// Entry stored inside the remote `.kitepost-sync-manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncManifestEntry {
    pub kind: SyncEntityKind,
    pub id: Uuid,
    pub name: String,
    pub hash: String,
    pub revision: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub summary: String,
}

/// Manifest describing the latest remote snapshot of collections and environments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncManifest {
    pub version: u32,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub entries: BTreeMap<String, SyncManifestEntry>,
}

impl SyncManifest {
    pub fn new(encrypted: bool, now_ms: u64) -> Self {
        Self {
            version: MANIFEST_VERSION,
            encrypted,
            updated_at_ms: now_ms,
            entries: BTreeMap::new(),
        }
    }
}

/// Per-entity baseline entry persisted locally in `<app_config_dir>/sync-state/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBaselineEntry {
    pub kind: SyncEntityKind,
    pub id: Uuid,
    pub name: String,
    pub hash: String,
    pub revision: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
}

/// Local three-way sync baseline for one workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBaselineState {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at_ms: Option<u64>,
    #[serde(default)]
    pub entries: BTreeMap<String, SyncBaselineEntry>,
}

impl Default for SyncBaselineState {
    fn default() -> Self {
        Self {
            version: MANIFEST_VERSION,
            last_synced_at_ms: None,
            entries: BTreeMap::new(),
        }
    }
}

/// Sync direction mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    Bidirectional,
    PullOnly,
    PushOnly,
}

/// Kind of concurrent conflict detected during three-way comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictKind {
    ModifyModify,
    ModifyDelete,
    DeleteModify,
}

/// User resolution choice for one conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolutionChoice {
    KeepLocal,
    UseRemote,
    KeepBoth,
}

/// Conflict reported to the UI/caller when automatic overwrite is blocked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConflict {
    pub key: String,
    pub entity_kind: SyncEntityKind,
    pub id: Uuid,
    pub name: String,
    pub conflict_kind: SyncConflictKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_updated_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_updated_at_ms: Option<u64>,
    pub local_summary: String,
    pub remote_summary: String,
}

/// Caller-provided decision for a single [`SyncConflict`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictResolution {
    pub key: String,
    pub choice: ConflictResolutionChoice,
}

/// Result status of a sync invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Synced,
    Conflict,
}

/// Summary returned by [`sync_webdav`] and [`resolve_webdav_conflicts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncOutcome {
    pub status: SyncStatus,
    pub mode: SyncMode,
    pub synced_at_ms: u64,
    pub uploaded_collections: usize,
    pub uploaded_environments: usize,
    pub downloaded_collections: usize,
    pub downloaded_environments: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    #[serde(default)]
    pub conflicts: Vec<SyncConflict>,
    /// Updated baseline state to persist once `status == SyncStatus::Synced`.
    #[serde(skip)]
    pub next_baseline: Option<SyncBaselineState>,
}

/// Summary returned by [`test_webdav_connection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavTestResult {
    pub ok: bool,
    pub remote_url: String,
    pub has_manifest: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_encrypted: Option<bool>,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Baseline persistence helpers
// ---------------------------------------------------------------------------

/// Compute a stable SHA-256 filename key for a workspace directory path.
pub fn workspace_state_key(workspace_root: &Path) -> String {
    let normalized = workspace_root.to_string_lossy();
    sha256_hex(normalized.as_bytes())
}

/// Load a previously saved [`SyncBaselineState`], returning a clean default
/// when the file does not exist yet.
pub fn load_baseline_state(path: &Path) -> Result<SyncBaselineState> {
    if !path.exists() {
        return Ok(SyncBaselineState::default());
    }
    let text = fs::read_to_string(path)?;
    let state: SyncBaselineState = serde_json::from_str(&text)?;
    Ok(state)
}

/// Atomically persist a [`SyncBaselineState`] JSON file.
pub fn save_baseline_state(path: &Path, state: &SyncBaselineState) -> Result<()> {
    atomic_write_json(path, state)
}

// ---------------------------------------------------------------------------
// E2EE cryptographic helpers (Argon2id + AES-256-GCM)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct DerivedKeyCache {
    by_salt: HashMap<Vec<u8>, [u8; 32]>,
    write_salt: Option<Vec<u8>>,
}

impl DerivedKeyCache {
    fn key_for_salt(&mut self, passphrase: &str, salt: &[u8]) -> Result<[u8; 32]> {
        if let Some(cached) = self.by_salt.get(salt) {
            return Ok(*cached);
        }
        let derived = derive_argon2id_key(passphrase, salt)?;
        self.by_salt.insert(salt.to_vec(), derived);
        Ok(derived)
    }

    fn get_or_create_write_salt(&mut self) -> Vec<u8> {
        if let Some(salt) = &self.write_salt {
            return salt.clone();
        }
        let mut salt = vec![0u8; 16];
        OsRng.fill_bytes(&mut salt);
        self.write_salt = Some(salt.clone());
        salt
    }

    fn set_preferred_write_salt(&mut self, salt: Vec<u8>) {
        if salt.len() >= 16 {
            self.write_salt = Some(salt);
        }
    }
}

fn derive_argon2id_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32]> {
    if passphrase.is_empty() {
        return Err(KitepostError::input("E2EE 同步口令不能为空"));
    }
    if salt.len() < 8 {
        return Err(KitepostError::corrupt_data("E2EE 密文 salt 长度无效"));
    }
    let params = Params::new(ARGON2_M_COST_KIB, ARGON2_T_COST, ARGON2_P_COST, Some(32))
        .map_err(|err| KitepostError::internal(format!("初始化 Argon2id 参数失败: {err}")))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|err| KitepostError::internal(format!("Argon2id 密钥派生失败: {err}")))?;
    Ok(key)
}

/// Encrypt arbitrary plaintext bytes into an [`E2eeEnvelope`] using Argon2id +
/// AES-256-GCM with fresh random salt and 96-bit nonce.
pub fn encrypt_e2ee_envelope(
    plaintext: &[u8],
    passphrase: &str,
    aad: &[u8],
) -> Result<E2eeEnvelope> {
    let mut cache = DerivedKeyCache::default();
    encrypt_e2ee_with_cache(plaintext, passphrase, aad, &mut cache)
}

/// Decrypt an [`E2eeEnvelope`] using Argon2id + AES-256-GCM. Returns
/// [`ErrorKind::Auth`] on passphrase mismatch or tampered ciphertext/AAD.
pub fn decrypt_e2ee_envelope(
    envelope: &E2eeEnvelope,
    passphrase: &str,
    aad: &[u8],
) -> Result<Vec<u8>> {
    let mut cache = DerivedKeyCache::default();
    decrypt_e2ee_with_cache(envelope, passphrase, aad, &mut cache)
}

fn encrypt_e2ee_with_cache(
    plaintext: &[u8],
    passphrase: &str,
    aad: &[u8],
    cache: &mut DerivedKeyCache,
) -> Result<E2eeEnvelope> {
    let salt = cache.get_or_create_write_salt();
    let key = cache.key_for_salt(passphrase, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|err| KitepostError::internal(format!("初始化 AES-256-GCM 失败: {err}")))?;

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| KitepostError::internal("AES-256-GCM 加密失败"))?;

    Ok(E2eeEnvelope {
        v: E2EE_ENVELOPE_VERSION,
        alg: E2EE_ENVELOPE_ALG.to_string(),
        salt_b64: BASE64_STANDARD.encode(&salt),
        nonce_b64: BASE64_STANDARD.encode(nonce_bytes),
        ciphertext_b64: BASE64_STANDARD.encode(ciphertext),
    })
}

fn decrypt_e2ee_with_cache(
    envelope: &E2eeEnvelope,
    passphrase: &str,
    aad: &[u8],
    cache: &mut DerivedKeyCache,
) -> Result<Vec<u8>> {
    if envelope.v != E2EE_ENVELOPE_VERSION || envelope.alg != E2EE_ENVELOPE_ALG {
        return Err(KitepostError::unsupported(format!(
            "不支持的 E2EE 封包版本或算法: v={} alg={}",
            envelope.v, envelope.alg
        )));
    }
    let salt = BASE64_STANDARD
        .decode(&envelope.salt_b64)
        .map_err(|_| KitepostError::corrupt_data("E2EE 封包 salt_b64 解码失败"))?;
    let nonce_bytes = BASE64_STANDARD
        .decode(&envelope.nonce_b64)
        .map_err(|_| KitepostError::corrupt_data("E2EE 封包 nonce_b64 解码失败"))?;
    if nonce_bytes.len() != 12 {
        return Err(KitepostError::corrupt_data("E2EE 封包 nonce 长度无效"));
    }
    let ciphertext = BASE64_STANDARD
        .decode(&envelope.ciphertext_b64)
        .map_err(|_| KitepostError::corrupt_data("E2EE 封包 ciphertext_b64 解码失败"))?;

    let key = cache.key_for_salt(passphrase, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|err| KitepostError::internal(format!("初始化 AES-256-GCM 失败: {err}")))?;
    let nonce = Nonce::from_slice(&nonce_bytes);

    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: &ciphertext,
                aad,
            },
        )
        .map_err(|_| {
            KitepostError::new(
                ErrorKind::Auth,
                "E2EE 同步口令错误或远端密文已损坏，已中止同步（本地数据未修改）",
            )
        })?;

    cache.set_preferred_write_salt(salt);
    Ok(plaintext)
}

fn looks_like_e2ee_envelope(bytes: &[u8]) -> Option<E2eeEnvelope> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let obj = value.as_object()?;
    if obj.contains_key("alg")
        && obj.contains_key("ciphertext_b64")
        && obj.contains_key("nonce_b64")
    {
        serde_json::from_value::<E2eeEnvelope>(value).ok()
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// WebDAV HTTP client
// ---------------------------------------------------------------------------

struct WebDavClient {
    http: reqwest::Client,
    root_url: Url,
    remote_segments: Vec<String>,
    auth_header: Option<String>,
    redactor: Redactor,
}

impl WebDavClient {
    fn new(
        config: &WebDavConfig,
        credentials: &WebDavCredentials,
        transport: &WebDavTransportOptions,
    ) -> Result<Self> {
        let redactor = build_webdav_redactor(config, credentials, transport);
        let result = Self::build_inner(config, credentials, transport, redactor.clone());
        result.map_err(|err| err.redacted(&redactor))
    }

    fn build_inner(
        config: &WebDavConfig,
        credentials: &WebDavCredentials,
        transport: &WebDavTransportOptions,
        redactor: Redactor,
    ) -> Result<Self> {
        let raw_url = config.remote_url.trim();
        if raw_url.is_empty() {
            return Err(KitepostError::input("WebDAV 服务器地址不能为空"));
        }
        let mut root_url = Url::parse(raw_url)
            .map_err(|err| KitepostError::input(format!("无效的 WebDAV 地址: {err}")))?;
        if !matches!(root_url.scheme(), "http" | "https") {
            return Err(KitepostError::input(
                "WebDAV 地址仅支持 http:// 或 https:// 协议",
            ));
        }
        root_url.set_query(None);
        root_url.set_fragment(None);
        if !root_url.path().ends_with('/') {
            let mut path = root_url.path().to_string();
            path.push('/');
            root_url.set_path(&path);
        }

        let remote_segments: Vec<String> = config
            .remote_path
            .split('/')
            .map(str::trim)
            .filter(|seg| !seg.is_empty())
            .map(|seg| {
                if seg == "." || seg == ".." {
                    return Err(KitepostError::input(format!(
                        "WebDAV 远端路径不能包含相对段: {seg}"
                    )));
                }
                Ok(seg.to_string())
            })
            .collect::<Result<Vec<_>>>()?;

        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(Duration::from_millis(transport.timeout_ms.max(1000)));
        if !transport.verify_tls {
            builder = builder.danger_accept_invalid_certs(true);
        }
        match transport.proxy.mode {
            ProxyMode::System => {}
            ProxyMode::Direct => {
                builder = builder.no_proxy();
            }
            ProxyMode::Custom => {
                validate_proxy_config(&transport.proxy)?;
                let proxy_url = transport.proxy.url.as_deref().unwrap_or("").trim();
                let mut proxy = reqwest::Proxy::all(proxy_url)
                    .map_err(|err| KitepostError::input(format!("配置 WebDAV 代理失败: {err}")))?;
                let has_auth = transport
                    .proxy
                    .username
                    .as_deref()
                    .is_some_and(|u| !u.is_empty())
                    || transport
                        .proxy
                        .password
                        .as_deref()
                        .is_some_and(|p| !p.is_empty());
                if has_auth {
                    proxy = proxy.basic_auth(
                        transport.proxy.username.as_deref().unwrap_or(""),
                        transport.proxy.password.as_deref().unwrap_or(""),
                    );
                }
                if let Some(no_proxy) = transport
                    .proxy
                    .no_proxy
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                {
                    proxy = proxy.no_proxy(reqwest::NoProxy::from_string(no_proxy));
                }
                builder = builder.no_proxy().proxy(proxy);
            }
        }
        for der in &transport.extra_root_certs_der {
            let cert = reqwest::Certificate::from_der(der)
                .map_err(|err| KitepostError::input(format!("无效的根证书: {err}")))?;
            builder = builder.add_root_certificate(cert);
        }

        let http = builder.build().map_err(|err| {
            KitepostError::new(ErrorKind::Http, format!("创建 WebDAV 客户端失败: {err}"))
        })?;

        let auth_header = if !config.username.is_empty() || !credentials.password.is_empty() {
            let raw = format!("{}:{}", config.username, credentials.password);
            Some(format!("Basic {}", BASE64_STANDARD.encode(raw.as_bytes())))
        } else {
            None
        };

        Ok(Self {
            http,
            root_url,
            remote_segments,
            auth_header,
            redactor,
        })
    }

    fn dir_url(&self, extra_segments: &[&str]) -> Result<Url> {
        let mut url = self.root_url.clone();
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| KitepostError::input("WebDAV URL 不支持路径拼接"))?;
            segs.pop_if_empty();
            for seg in &self.remote_segments {
                segs.push(seg);
            }
            for seg in extra_segments {
                segs.push(seg);
            }
            segs.push("");
        }
        Ok(url)
    }

    fn file_url(&self, extra_segments: &[&str], file_name: &str) -> Result<Url> {
        let mut url = self.root_url.clone();
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| KitepostError::input("WebDAV URL 不支持路径拼接"))?;
            segs.pop_if_empty();
            for seg in &self.remote_segments {
                segs.push(seg);
            }
            for seg in extra_segments {
                segs.push(seg);
            }
            segs.push(file_name);
        }
        Ok(url)
    }

    fn request(&self, method: Method, url: Url) -> reqwest::RequestBuilder {
        let mut req = self.http.request(method, url);
        if let Some(auth) = &self.auth_header {
            req = req.header(AUTHORIZATION, auth);
        }
        req
    }

    async fn propfind_dir(&self, url: Url) -> Result<reqwest::StatusCode> {
        let method = Method::from_bytes(b"PROPFIND").expect("valid method");
        let resp = self
            .request(method, url)
            .header("Depth", "0")
            .header(CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#)
            .send()
            .await
            .map_err(|err| self.map_reqwest_err("PROPFIND", err))?;
        Ok(resp.status())
    }

    async fn mkcol(&self, url: Url) -> Result<()> {
        let method = Method::from_bytes(b"MKCOL").expect("valid method");
        let resp = self
            .request(method, url.clone())
            .send()
            .await
            .map_err(|err| self.map_reqwest_err("MKCOL", err))?;
        let status = resp.status();
        if status.is_success() || status.as_u16() == 405 {
            return Ok(());
        }
        Err(self.map_http_status("MKCOL", &url, status))
    }

    async fn ensure_base_dirs(&self) -> Result<()> {
        // Ensure root_url exists first (important if remote_url points to a new subpath).
        let root_status = self.propfind_dir(self.root_url.clone()).await?;
        if root_status.as_u16() == 404 {
            self.mkcol(self.root_url.clone()).await?;
        } else if !root_status.is_success() && root_status.as_u16() != 207 {
            return Err(self.map_http_status("PROPFIND", &self.root_url, root_status));
        }

        // Iteratively create each segment of remote_path so nested prefixes work.
        let mut prefix = self.root_url.clone();
        for seg in &self.remote_segments {
            {
                let mut segs = prefix
                    .path_segments_mut()
                    .map_err(|_| KitepostError::input("WebDAV URL 路径无效"))?;
                segs.pop_if_empty();
                segs.push(seg);
                segs.push("");
            }
            let status = self.propfind_dir(prefix.clone()).await?;
            if status.as_u16() == 404 {
                self.mkcol(prefix.clone()).await?;
            } else if !status.is_success() && status.as_u16() != 207 {
                return Err(self.map_http_status("PROPFIND", &prefix, status));
            }
        }

        for sub in ["collections", "environments"] {
            let dir = self.dir_url(&[sub])?;
            let status = self.propfind_dir(dir.clone()).await?;
            if status.as_u16() == 404 {
                self.mkcol(dir).await?;
            } else if !status.is_success() && status.as_u16() != 207 {
                return Err(self.map_http_status("PROPFIND", &dir, status));
            }
        }
        Ok(())
    }

    async fn get_bytes(&self, url: Url) -> Result<Option<Vec<u8>>> {
        let resp = self
            .request(Method::GET, url.clone())
            .send()
            .await
            .map_err(|err| self.map_reqwest_err("GET", err))?;
        let status = resp.status();
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(self.map_http_status("GET", &url, status));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|err| self.map_reqwest_err("GET", err))?;
        Ok(Some(bytes.to_vec()))
    }

    async fn put_bytes(&self, url: Url, bytes: Vec<u8>, content_type: &str) -> Result<()> {
        let resp = self
            .request(Method::PUT, url.clone())
            .header(CONTENT_TYPE, content_type)
            .body(bytes)
            .send()
            .await
            .map_err(|err| self.map_reqwest_err("PUT", err))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(self.map_http_status("PUT", &url, status));
        }
        Ok(())
    }

    async fn delete(&self, url: Url) -> Result<()> {
        let resp = self
            .request(Method::DELETE, url.clone())
            .send()
            .await
            .map_err(|err| self.map_reqwest_err("DELETE", err))?;
        let status = resp.status();
        if status.is_success() || status.as_u16() == 404 {
            return Ok(());
        }
        Err(self.map_http_status("DELETE", &url, status))
    }

    fn map_reqwest_err(&self, op: &str, err: reqwest::Error) -> KitepostError {
        let kind = if err.is_timeout() {
            ErrorKind::Timeout
        } else {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("certificate") || text.contains("tls") || text.contains("ssl") {
                ErrorKind::Tls
            } else {
                ErrorKind::Http
            }
        };
        KitepostError::new(kind, format!("WebDAV {op} 请求失败: {err}")).redacted(&self.redactor)
    }

    fn map_http_status(&self, op: &str, url: &Url, status: reqwest::StatusCode) -> KitepostError {
        let code = status.as_u16();
        let (kind, msg) = if code == 401 || code == 403 {
            (
                ErrorKind::Auth,
                format!("WebDAV 鉴权或权限不足 ({code})，请检查用户名、密码及目录写入权限"),
            )
        } else if code == 404 {
            (
                ErrorKind::NotFound,
                format!("WebDAV 远端路径不存在 ({code}): {url}"),
            )
        } else {
            (
                ErrorKind::Http,
                format!("WebDAV {op} 返回错误状态 {code}: {url}"),
            )
        };
        KitepostError::new(kind, msg).redacted(&self.redactor)
    }
}

fn build_webdav_redactor(
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    transport: &WebDavTransportOptions,
) -> Redactor {
    let mut redactor = Redactor::new();
    redactor.register_url_encoded_value(&credentials.password);
    if let Some(passphrase) = &credentials.e2ee_passphrase {
        redactor.register_url_encoded_value(passphrase);
    }
    redactor.register_proxy(&transport.proxy);
    if let Ok(parsed) = Url::parse(config.remote_url.trim()) {
        if let Some(pwd) = parsed.password() {
            redactor.register_url_encoded_value(pwd);
        }
    }
    redactor
}

// ---------------------------------------------------------------------------
// Public WebDAV entry points
// ---------------------------------------------------------------------------

/// Verify WebDAV connectivity, credentials, directory access (PROPFIND/MKCOL),
/// and write/delete permissions without modifying any local workspace files.
pub async fn test_webdav_connection(
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    transport: &WebDavTransportOptions,
) -> Result<WebDavTestResult> {
    let redactor = build_webdav_redactor(config, credentials, transport);
    let result = test_webdav_connection_inner(config, credentials, transport).await;
    result.map_err(|err| err.redacted(&redactor))
}

async fn test_webdav_connection_inner(
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    transport: &WebDavTransportOptions,
) -> Result<WebDavTestResult> {
    let client = WebDavClient::new(config, credentials, transport)?;
    client.ensure_base_dirs().await?;

    // Verify read/write/delete permissions with a temporary probe file.
    let probe_name = format!(".kitepost-probe-{}.tmp", Uuid::new_v4());
    let probe_url = client.file_url(&[], &probe_name)?;
    client
        .put_bytes(probe_url.clone(), b"ok".to_vec(), "text/plain")
        .await?;
    client.delete(probe_url).await?;

    // Inspect whether a remote manifest already exists and whether it is E2EE.
    let manifest_url = client.file_url(&[], MANIFEST_FILE_NAME)?;
    let (has_manifest, remote_encrypted) = match client.get_bytes(manifest_url).await? {
        None => (false, None),
        Some(bytes) => {
            if looks_like_e2ee_envelope(&bytes).is_some() {
                (true, Some(true))
            } else {
                (true, Some(false))
            }
        }
    };

    let target_dir = client.dir_url(&[])?;
    let safe_url = client.redactor.redact(target_dir.as_str());
    Ok(WebDavTestResult {
        ok: true,
        remote_url: safe_url,
        has_manifest,
        remote_encrypted,
        message: if has_manifest {
            if remote_encrypted == Some(true) {
                "连接成功，远端目录读写正常（已存在 E2EE 加密同步数据）".to_string()
            } else {
                "连接成功，远端目录读写正常（已存在同步数据）".to_string()
            }
        } else {
            "连接成功，远端目录读写正常（尚未初始化同步清单）".to_string()
        },
    })
}

/// Execute a WebDAV sync (`Bidirectional`, `PullOnly` or `PushOnly`) for
/// `workspace`'s `collections/` and `environments/`.
///
/// In `Bidirectional` mode, if any entity has concurrent conflicting changes,
/// no local or remote files are overwritten and `SyncOutcome { status:
/// SyncStatus::Conflict, conflicts, .. }` is returned.
pub async fn sync_webdav(
    workspace: &mut Workspace,
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    baseline: &SyncBaselineState,
    transport: &WebDavTransportOptions,
    mode: SyncMode,
) -> Result<SyncOutcome> {
    let redactor = build_webdav_redactor(config, credentials, transport);
    let result = execute_webdav_sync(
        workspace,
        config,
        credentials,
        baseline,
        transport,
        mode,
        &[],
    )
    .await;
    result.map_err(|err| err.redacted(&redactor))
}

/// Resolve previously detected WebDAV sync conflicts using explicit per-entity
/// choices (`keep_local`, `use_remote`, `keep_both`) and complete the sync.
pub async fn resolve_webdav_conflicts(
    workspace: &mut Workspace,
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    baseline: &SyncBaselineState,
    transport: &WebDavTransportOptions,
    resolutions: &[ConflictResolution],
) -> Result<SyncOutcome> {
    let redactor = build_webdav_redactor(config, credentials, transport);
    let result = execute_webdav_sync(
        workspace,
        config,
        credentials,
        baseline,
        transport,
        SyncMode::Bidirectional,
        resolutions,
    )
    .await;
    result.map_err(|err| err.redacted(&redactor))
}

// ---------------------------------------------------------------------------
// Core three-way sync engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum LocalEntity {
    Collection {
        prepared: Collection,
        hash: String,
        summary: String,
        updated_at_ms: Option<u64>,
    },
    Environment {
        prepared: Environment,
        hash: String,
        summary: String,
        updated_at_ms: Option<u64>,
    },
}

impl LocalEntity {
    fn kind(&self) -> SyncEntityKind {
        match self {
            Self::Collection { .. } => SyncEntityKind::Collection,
            Self::Environment { .. } => SyncEntityKind::Environment,
        }
    }

    fn id(&self) -> Uuid {
        match self {
            Self::Collection { prepared, .. } => prepared.id,
            Self::Environment { prepared, .. } => prepared.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Collection { prepared, .. } => &prepared.name,
            Self::Environment { prepared, .. } => &prepared.name,
        }
    }

    fn hash(&self) -> &str {
        match self {
            Self::Collection { hash, .. } => hash,
            Self::Environment { hash, .. } => hash,
        }
    }

    fn summary(&self) -> &str {
        match self {
            Self::Collection { summary, .. } => summary,
            Self::Environment { summary, .. } => summary,
        }
    }

    fn updated_at_ms(&self) -> Option<u64> {
        match self {
            Self::Collection { updated_at_ms, .. } => *updated_at_ms,
            Self::Environment { updated_at_ms, .. } => *updated_at_ms,
        }
    }

    fn to_json_bytes(&self) -> Result<Vec<u8>> {
        match self {
            Self::Collection { prepared, .. } => Ok(serde_json::to_vec_pretty(prepared)?),
            Self::Environment { prepared, .. } => Ok(serde_json::to_vec_pretty(prepared)?),
        }
    }
}

#[derive(Debug, Clone)]
enum DownloadedEntity {
    Collection(Collection),
    Environment(Environment),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncAction {
    Noop,
    PushLocal,
    PullRemote,
    DeleteLocal,
    DeleteRemote,
    KeepBoth,
}

async fn execute_webdav_sync(
    workspace: &mut Workspace,
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    baseline: &SyncBaselineState,
    transport: &WebDavTransportOptions,
    mode: SyncMode,
    resolutions: &[ConflictResolution],
) -> Result<SyncOutcome> {
    if config.e2ee_enabled {
        let pass = credentials.e2ee_passphrase.as_deref().unwrap_or("");
        if pass.is_empty() {
            return Err(KitepostError::input(
                "已开启端到端加密（E2EE），请先输入同步口令",
            ));
        }
    }

    let client = WebDavClient::new(config, credentials, transport)?;
    client.ensure_base_dirs().await?;

    let mut key_cache = DerivedKeyCache::default();
    let passphrase = credentials.e2ee_passphrase.as_deref().unwrap_or("");
    let now_ms = current_time_ms();

    // 1. Fetch and decode remote manifest (if present).
    let manifest_url = client.file_url(&[], MANIFEST_FILE_NAME)?;
    let (remote_manifest, remote_had_manifest) =
        match client.get_bytes(manifest_url.clone()).await? {
            None => (SyncManifest::new(config.e2ee_enabled, now_ms), false),
            Some(raw) => (
                decode_remote_manifest(&raw, config.e2ee_enabled, passphrase, &mut key_cache)?,
                true,
            ),
        };

    // 2. Snapshot current local workspace collections & environments ONLY.
    let local_entities = snapshot_local_entities(workspace, config)?;

    // 3. Collect union of all entity keys across local, remote, and baseline.
    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    all_keys.extend(local_entities.keys().cloned());
    all_keys.extend(remote_manifest.entries.keys().cloned());
    all_keys.extend(baseline.entries.keys().cloned());

    let resolution_map: HashMap<&str, ConflictResolutionChoice> = resolutions
        .iter()
        .map(|r| (r.key.as_str(), r.choice))
        .collect();

    // 4. Plan actions & detect conflicts without mutating local or remote.
    let mut plan: BTreeMap<String, SyncAction> = BTreeMap::new();
    let mut conflicts: Vec<SyncConflict> = Vec::new();

    for key in &all_keys {
        let local = local_entities.get(key);
        let remote = remote_manifest.entries.get(key);
        let base = baseline.entries.get(key);

        let base_active = base.filter(|b| !b.deleted);
        let remote_active = remote.filter(|r| !r.deleted);
        let remote_tombstoned = remote.is_some_and(|r| r.deleted);

        let action = match mode {
            SyncMode::PullOnly => match (local, remote_active) {
                (Some(l), Some(r)) if l.hash() == r.hash => SyncAction::Noop,
                (_, Some(_)) => SyncAction::PullRemote,
                (Some(_), None) if base_active.is_some() || remote_tombstoned => {
                    SyncAction::DeleteLocal
                }
                _ => SyncAction::Noop,
            },
            SyncMode::PushOnly => match (local, remote_active) {
                (Some(l), Some(r)) if l.hash() == r.hash => SyncAction::Noop,
                (Some(_), _) => SyncAction::PushLocal,
                (None, Some(_)) if base_active.is_some() => SyncAction::DeleteRemote,
                _ => SyncAction::Noop,
            },
            SyncMode::Bidirectional => match plan_bidirectional_entity(key, local, base, remote) {
                Ok(act) => act,
                Err(conflict) => {
                    if let Some(&choice) = resolution_map.get(key.as_str()) {
                        match (choice, conflict.conflict_kind) {
                            (
                                ConflictResolutionChoice::KeepLocal,
                                SyncConflictKind::DeleteModify,
                            ) => SyncAction::DeleteRemote,
                            (ConflictResolutionChoice::KeepLocal, _) => SyncAction::PushLocal,
                            (
                                ConflictResolutionChoice::UseRemote,
                                SyncConflictKind::ModifyDelete,
                            ) => SyncAction::DeleteLocal,
                            (ConflictResolutionChoice::UseRemote, _) => SyncAction::PullRemote,
                            (
                                ConflictResolutionChoice::KeepBoth,
                                SyncConflictKind::ModifyModify,
                            ) => SyncAction::KeepBoth,
                            (
                                ConflictResolutionChoice::KeepBoth,
                                SyncConflictKind::ModifyDelete,
                            ) => SyncAction::PushLocal,
                            (
                                ConflictResolutionChoice::KeepBoth,
                                SyncConflictKind::DeleteModify,
                            ) => SyncAction::PullRemote,
                        }
                    } else {
                        conflicts.push(conflict);
                        SyncAction::Noop
                    }
                }
            },
        };
        plan.insert(key.clone(), action);
    }

    if !conflicts.is_empty() {
        return Ok(SyncOutcome {
            status: SyncStatus::Conflict,
            mode,
            synced_at_ms: now_ms,
            uploaded_collections: 0,
            uploaded_environments: 0,
            downloaded_collections: 0,
            downloaded_environments: 0,
            deleted_local: 0,
            deleted_remote: 0,
            conflicts,
            next_baseline: None,
        });
    }

    // 5. Download & validate ALL remote payloads needed for PullRemote / KeepBoth
    //    BEFORE touching a single local file.
    let mut pulled_entities: BTreeMap<String, DownloadedEntity> = BTreeMap::new();
    for (key, action) in &plan {
        if !matches!(action, SyncAction::PullRemote | SyncAction::KeepBoth) {
            continue;
        }
        let remote_entry = remote_manifest
            .entries
            .get(key)
            .ok_or_else(|| KitepostError::corrupt_data(format!("远端清单缺少条目: {key}")))?;
        let downloaded = download_and_validate_entity(
            &client,
            remote_entry,
            config.e2ee_enabled,
            passphrase,
            &mut key_cache,
        )
        .await?;
        pulled_entities.insert(key.clone(), downloaded);
    }

    // 6. Prepare local writes/deletes and verify zero name conflicts before mutating workspace.
    let mut local_deletes: Vec<(SyncEntityKind, Uuid)> = Vec::new();
    let mut local_collection_saves: Vec<Collection> = Vec::new();
    let mut local_environment_saves: Vec<Environment> = Vec::new();
    let mut keep_both_copies: Vec<LocalEntity> = Vec::new();

    for (key, action) in &plan {
        if *action == SyncAction::DeleteLocal {
            if let Some(local) = local_entities.get(key) {
                local_deletes.push((local.kind(), local.id()));
            }
        }
    }

    let deleted_col_ids: HashSet<Uuid> = local_deletes
        .iter()
        .filter(|(k, _)| *k == SyncEntityKind::Collection)
        .map(|(_, id)| *id)
        .collect();
    let deleted_env_ids: HashSet<Uuid> = local_deletes
        .iter()
        .filter(|(k, _)| *k == SyncEntityKind::Environment)
        .map(|(_, id)| *id)
        .collect();

    let mut final_col_names: HashMap<Uuid, String> = workspace
        .collections()
        .iter()
        .filter(|c| !deleted_col_ids.contains(&c.id))
        .map(|c| (c.id, c.name.clone()))
        .collect();
    let mut final_env_names: HashMap<Uuid, String> = workspace
        .environments()
        .iter()
        .filter(|e| !deleted_env_ids.contains(&e.id))
        .map(|e| (e.id, e.name.clone()))
        .collect();

    // Pass 1: Process PullRemote first so renamed/new remote entities register
    // their final names before KeepBoth selects unique copy names.
    for (key, action) in &plan {
        if *action != SyncAction::PullRemote {
            continue;
        }
        if let Some(entity) = pulled_entities.get(key) {
            match entity {
                DownloadedEntity::Collection(col) => {
                    final_col_names.insert(col.id, col.name.clone());
                    local_collection_saves.push(col.clone());
                }
                DownloadedEntity::Environment(env) => {
                    final_env_names.insert(env.id, env.name.clone());
                    local_environment_saves.push(env.clone());
                }
            }
        }
    }

    let mut existing_col_names: HashSet<String> = final_col_names.values().cloned().collect();
    let mut existing_env_names: HashSet<String> = final_env_names.values().cloned().collect();

    // Pass 2: Process KeepBoth using the post-PullRemote occupied name sets.
    for (key, action) in &plan {
        if *action != SyncAction::KeepBoth {
            continue;
        }
        if let Some(entity) = pulled_entities.get(key) {
            match entity {
                DownloadedEntity::Collection(remote_col) => {
                    let mut copy = remote_col.clone();
                    copy.id = Uuid::new_v4();
                    copy.name = make_unique_copy_name(&copy.name, &existing_col_names);
                    existing_col_names.insert(copy.name.clone());
                    validate_collection(&copy)?;
                    let prepared = prepare_local_collection(&copy, config, Some(now_ms));
                    local_collection_saves.push(copy);
                    keep_both_copies.push(prepared);
                }
                DownloadedEntity::Environment(remote_env) => {
                    let mut copy = remote_env.clone();
                    copy.id = Uuid::new_v4();
                    copy.name = make_unique_copy_name(&copy.name, &existing_env_names);
                    existing_env_names.insert(copy.name.clone());
                    validate_environment(&copy)?;
                    let prepared = prepare_local_environment(&copy, config, Some(now_ms));
                    local_environment_saves.push(copy);
                    keep_both_copies.push(prepared);
                }
            }
        }
    }

    // Check final post-sync name uniqueness for all collections and environments
    // BEFORE modifying workspace on disk.
    verify_final_local_uniqueness(
        workspace,
        &deleted_col_ids,
        &deleted_env_ids,
        &local_collection_saves,
        &local_environment_saves,
    )?;

    // 7. Compute remote uploads, manifest updates, and remote deletions.
    let mut next_manifest = remote_manifest.clone();
    next_manifest.version = MANIFEST_VERSION;
    next_manifest.encrypted = config.e2ee_enabled;
    next_manifest.updated_at_ms = now_ms;

    let mut uploads: Vec<(SyncEntityKind, Uuid, Vec<u8>)> = Vec::new();
    let mut remote_deletes: Vec<(SyncEntityKind, Uuid)> = Vec::new();
    let mut uploaded_collections = 0usize;
    let mut uploaded_environments = 0usize;
    let mut downloaded_collections = 0usize;
    let mut downloaded_environments = 0usize;

    for (key, action) in &plan {
        match action {
            SyncAction::PushLocal | SyncAction::KeepBoth => {
                if let Some(local) = local_entities.get(key) {
                    let prev_rev = remote_manifest
                        .entries
                        .get(key)
                        .map(|e| e.revision)
                        .unwrap_or(0);
                    let raw_bytes = local.to_json_bytes()?;
                    let payload = encode_payload_bytes(
                        &raw_bytes,
                        config.e2ee_enabled,
                        passphrase,
                        &entity_aad(local.kind(), local.id()),
                        &mut key_cache,
                    )?;
                    uploads.push((local.kind(), local.id(), payload));
                    match local.kind() {
                        SyncEntityKind::Collection => uploaded_collections += 1,
                        SyncEntityKind::Environment => uploaded_environments += 1,
                    }
                    next_manifest.entries.insert(
                        key.clone(),
                        SyncManifestEntry {
                            kind: local.kind(),
                            id: local.id(),
                            name: local.name().to_string(),
                            hash: local.hash().to_string(),
                            revision: prev_rev + 1,
                            updated_at_ms: now_ms,
                            deleted: false,
                            summary: local.summary().to_string(),
                        },
                    );
                }
            }
            SyncAction::DeleteRemote => {
                let prev = remote_manifest.entries.get(key);
                let base_entry = baseline.entries.get(key);
                if let Some((kind, id, name, prev_rev)) = prev
                    .map(|r| (r.kind, r.id, r.name.clone(), r.revision))
                    .or_else(|| base_entry.map(|b| (b.kind, b.id, b.name.clone(), b.revision)))
                {
                    remote_deletes.push((kind, id));
                    next_manifest.entries.insert(
                        key.clone(),
                        SyncManifestEntry {
                            kind,
                            id,
                            name,
                            hash: String::new(),
                            revision: prev_rev + 1,
                            updated_at_ms: now_ms,
                            deleted: true,
                            summary: "已删除".to_string(),
                        },
                    );
                }
            }
            SyncAction::PullRemote => {
                if let Some(remote_entry) = remote_manifest.entries.get(key) {
                    match remote_entry.kind {
                        SyncEntityKind::Collection => downloaded_collections += 1,
                        SyncEntityKind::Environment => downloaded_environments += 1,
                    }
                }
            }
            SyncAction::DeleteLocal | SyncAction::Noop => {}
        }
    }

    // Also upload newly created KeepBoth remote copies so both sides stay converged.
    for copy in &keep_both_copies {
        let key = entity_key(copy.kind(), copy.id());
        let raw_bytes = copy.to_json_bytes()?;
        let payload = encode_payload_bytes(
            &raw_bytes,
            config.e2ee_enabled,
            passphrase,
            &entity_aad(copy.kind(), copy.id()),
            &mut key_cache,
        )?;
        uploads.push((copy.kind(), copy.id(), payload));
        match copy.kind() {
            SyncEntityKind::Collection => {
                uploaded_collections += 1;
                downloaded_collections += 1;
            }
            SyncEntityKind::Environment => {
                uploaded_environments += 1;
                downloaded_environments += 1;
            }
        }
        next_manifest.entries.insert(
            key,
            SyncManifestEntry {
                kind: copy.kind(),
                id: copy.id(),
                name: copy.name().to_string(),
                hash: copy.hash().to_string(),
                revision: 1,
                updated_at_ms: now_ms,
                deleted: false,
                summary: copy.summary().to_string(),
            },
        );
    }

    // 8. Commit remote uploads FIRST (payload files first, manifest last so
    //    partial network failures never corrupt remote manifest).
    let remote_changed = !uploads.is_empty() || !remote_deletes.is_empty();
    let payload_ext = if config.e2ee_enabled { "kpe" } else { "json" };
    let payload_ct = if config.e2ee_enabled {
        "application/octet-stream"
    } else {
        "application/json"
    };

    if mode != SyncMode::PullOnly && (remote_changed || !remote_had_manifest) {
        for (kind, id, bytes) in uploads {
            let url = client.file_url(&[kind.dir_name()], &format!("{id}.{payload_ext}"))?;
            client.put_bytes(url, bytes, payload_ct).await?;
        }
        let manifest_bytes = encode_manifest_bytes(
            &next_manifest,
            config.e2ee_enabled,
            passphrase,
            &mut key_cache,
        )?;
        client
            .put_bytes(manifest_url, manifest_bytes, "application/json")
            .await?;

        for (kind, id) in &remote_deletes {
            let url = client.file_url(&[kind.dir_name()], &format!("{id}.{payload_ext}"))?;
            let _ = client.delete(url).await;
        }
    }

    // 9. Commit validated local workspace changes (deletes before saves, then
    //    two-phase staging for renames/swaps so intermediate name collisions
    //    never abort a valid batch).
    let deleted_local = local_deletes.len();
    for (kind, id) in local_deletes {
        match kind {
            SyncEntityKind::Collection => {
                if workspace.collection(id).is_some() {
                    workspace.delete_collection(id)?;
                }
            }
            SyncEntityKind::Environment => {
                if workspace.environment(id).is_some() {
                    workspace.delete_environment(id)?;
                }
            }
        }
    }
    commit_local_collection_saves(workspace, local_collection_saves)?;
    commit_local_environment_saves(workspace, local_environment_saves)?;

    // 10. Build updated baseline state from synced state.
    let mut next_baseline = SyncBaselineState {
        version: MANIFEST_VERSION,
        last_synced_at_ms: Some(now_ms),
        entries: BTreeMap::new(),
    };
    let effective_manifest = if mode == SyncMode::PullOnly {
        &remote_manifest
    } else {
        &next_manifest
    };
    for (key, entry) in &effective_manifest.entries {
        if mode == SyncMode::PushOnly {
            // In PushOnly mode, never add remote-only entities that were not
            // present locally or in the previous baseline, otherwise a
            // subsequent bidirectional sync would misinterpret them as local
            // deletions.
            let was_local_or_tracked =
                local_entities.contains_key(key) || baseline.entries.contains_key(key);
            if !was_local_or_tracked {
                continue;
            }
        }
        next_baseline.entries.insert(
            key.clone(),
            SyncBaselineEntry {
                kind: entry.kind,
                id: entry.id,
                name: entry.name.clone(),
                hash: entry.hash.clone(),
                revision: entry.revision,
                updated_at_ms: entry.updated_at_ms,
                deleted: entry.deleted,
            },
        );
    }

    Ok(SyncOutcome {
        status: SyncStatus::Synced,
        mode,
        synced_at_ms: now_ms,
        uploaded_collections,
        uploaded_environments,
        downloaded_collections,
        downloaded_environments,
        deleted_local,
        deleted_remote: remote_deletes.len(),
        conflicts: Vec::new(),
        next_baseline: Some(next_baseline),
    })
}

fn plan_bidirectional_entity(
    key: &str,
    local: Option<&LocalEntity>,
    base: Option<&SyncBaselineEntry>,
    remote: Option<&SyncManifestEntry>,
) -> std::result::Result<SyncAction, SyncConflict> {
    let base_active = base.filter(|b| !b.deleted);
    let remote_active = remote.filter(|r| !r.deleted);
    let remote_tombstoned = remote.is_some_and(|r| r.deleted);

    match base_active {
        None => match (local, remote_active) {
            (Some(l), None) => {
                if remote_tombstoned && base.is_none() {
                    let r = remote.expect("tombstone exists");
                    return Err(SyncConflict {
                        key: key.to_string(),
                        entity_kind: l.kind(),
                        id: l.id(),
                        name: l.name().to_string(),
                        conflict_kind: SyncConflictKind::ModifyDelete,
                        local_updated_at_ms: l.updated_at_ms(),
                        remote_updated_at_ms: Some(r.updated_at_ms),
                        local_summary: l.summary().to_string(),
                        remote_summary: "远端已删除".to_string(),
                    });
                }
                Ok(SyncAction::PushLocal)
            }
            (None, Some(_)) => Ok(SyncAction::PullRemote),
            (Some(l), Some(r)) => {
                if l.hash() == r.hash {
                    Ok(SyncAction::Noop)
                } else {
                    Err(SyncConflict {
                        key: key.to_string(),
                        entity_kind: l.kind(),
                        id: l.id(),
                        name: l.name().to_string(),
                        conflict_kind: SyncConflictKind::ModifyModify,
                        local_updated_at_ms: l.updated_at_ms(),
                        remote_updated_at_ms: Some(r.updated_at_ms),
                        local_summary: l.summary().to_string(),
                        remote_summary: r.summary.clone(),
                    })
                }
            }
            (None, None) => Ok(SyncAction::Noop),
        },
        Some(b) => match (local, remote_active) {
            (Some(l), Some(r)) => {
                if l.hash() == r.hash {
                    Ok(SyncAction::Noop)
                } else if l.hash() == b.hash {
                    Ok(SyncAction::PullRemote)
                } else if r.hash == b.hash {
                    Ok(SyncAction::PushLocal)
                } else {
                    Err(SyncConflict {
                        key: key.to_string(),
                        entity_kind: l.kind(),
                        id: l.id(),
                        name: l.name().to_string(),
                        conflict_kind: SyncConflictKind::ModifyModify,
                        local_updated_at_ms: l.updated_at_ms(),
                        remote_updated_at_ms: Some(r.updated_at_ms),
                        local_summary: l.summary().to_string(),
                        remote_summary: r.summary.clone(),
                    })
                }
            }
            (None, Some(r)) => {
                if r.hash == b.hash {
                    Ok(SyncAction::DeleteRemote)
                } else {
                    Err(SyncConflict {
                        key: key.to_string(),
                        entity_kind: r.kind,
                        id: r.id,
                        name: r.name.clone(),
                        conflict_kind: SyncConflictKind::DeleteModify,
                        local_updated_at_ms: None,
                        remote_updated_at_ms: Some(r.updated_at_ms),
                        local_summary: "本地已删除".to_string(),
                        remote_summary: r.summary.clone(),
                    })
                }
            }
            (Some(l), None) => {
                if l.hash() == b.hash {
                    Ok(SyncAction::DeleteLocal)
                } else {
                    Err(SyncConflict {
                        key: key.to_string(),
                        entity_kind: l.kind(),
                        id: l.id(),
                        name: l.name().to_string(),
                        conflict_kind: SyncConflictKind::ModifyDelete,
                        local_updated_at_ms: l.updated_at_ms(),
                        remote_updated_at_ms: remote.map(|r| r.updated_at_ms),
                        local_summary: l.summary().to_string(),
                        remote_summary: "远端已删除".to_string(),
                    })
                }
            }
            (None, None) => Ok(SyncAction::Noop),
        },
    }
}

fn local_entity_mtime_ms(workspace: &Workspace, kind: SyncEntityKind, id: Uuid) -> Option<u64> {
    let path = workspace
        .root()
        .join(kind.dir_name())
        .join(format!("{id}.json"));
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
}

fn snapshot_local_entities(
    workspace: &Workspace,
    config: &WebDavConfig,
) -> Result<BTreeMap<String, LocalEntity>> {
    let mut map = BTreeMap::new();
    for collection in workspace.collections() {
        let updated_at_ms =
            local_entity_mtime_ms(workspace, SyncEntityKind::Collection, collection.id);
        let entity = prepare_local_collection(collection, config, updated_at_ms);
        map.insert(
            entity_key(SyncEntityKind::Collection, collection.id),
            entity,
        );
    }
    for environment in workspace.environments() {
        let updated_at_ms =
            local_entity_mtime_ms(workspace, SyncEntityKind::Environment, environment.id);
        let entity = prepare_local_environment(environment, config, updated_at_ms);
        map.insert(
            entity_key(SyncEntityKind::Environment, environment.id),
            entity,
        );
    }
    Ok(map)
}

fn prepare_local_collection(
    collection: &Collection,
    config: &WebDavConfig,
    updated_at_ms: Option<u64>,
) -> LocalEntity {
    let prepared = if !config.e2ee_enabled && !config.allow_plaintext_secrets {
        sanitize_collection_for_export(collection, None)
    } else {
        collection.clone()
    };
    let canonical = serde_json::to_vec(&prepared).unwrap_or_default();
    let hash = sha256_hex(&canonical);
    let req_count = prepared.flatten_requests().len();
    let summary = format!("{}（{req_count} 个请求）", prepared.name);
    LocalEntity::Collection {
        prepared,
        hash,
        summary,
        updated_at_ms,
    }
}

fn prepare_local_environment(
    environment: &Environment,
    config: &WebDavConfig,
    updated_at_ms: Option<u64>,
) -> LocalEntity {
    let prepared = if !config.e2ee_enabled && !config.allow_plaintext_secrets {
        sanitize_environment_for_export(environment, None)
    } else {
        environment.clone()
    };
    let canonical = serde_json::to_vec(&prepared).unwrap_or_default();
    let hash = sha256_hex(&canonical);
    let var_count = prepared.variables.len();
    let summary = format!("{}（{var_count} 个变量）", prepared.name);
    LocalEntity::Environment {
        prepared,
        hash,
        summary,
        updated_at_ms,
    }
}

fn decode_remote_manifest(
    raw: &[u8],
    e2ee_enabled: bool,
    passphrase: &str,
    key_cache: &mut DerivedKeyCache,
) -> Result<SyncManifest> {
    if let Some(envelope) = looks_like_e2ee_envelope(raw) {
        if !e2ee_enabled {
            return Err(KitepostError::conflict(
                "远端同步清单已开启端到端加密（E2EE），请在本地开启 E2EE 并提供口令后再同步",
            ));
        }
        let plain = decrypt_e2ee_with_cache(&envelope, passphrase, MANIFEST_AAD, key_cache)?;
        let manifest: SyncManifest = serde_json::from_slice(&plain).map_err(|err| {
            KitepostError::corrupt_data(format!("远端加密同步清单内容无效: {err}"))
        })?;
        return Ok(manifest);
    }

    if e2ee_enabled {
        return Err(KitepostError::conflict(
            "远端同步清单为非加密格式，与当前 E2EE 模式冲突；请关闭 E2EE 或使用独立的远端同步目录",
        ));
    }

    let manifest: SyncManifest = serde_json::from_slice(raw)
        .map_err(|err| KitepostError::corrupt_data(format!("解析远端同步清单失败: {err}")))?;
    Ok(manifest)
}

fn encode_manifest_bytes(
    manifest: &SyncManifest,
    e2ee_enabled: bool,
    passphrase: &str,
    key_cache: &mut DerivedKeyCache,
) -> Result<Vec<u8>> {
    let raw = serde_json::to_vec_pretty(manifest)?;
    encode_payload_bytes(&raw, e2ee_enabled, passphrase, MANIFEST_AAD, key_cache)
}

fn encode_payload_bytes(
    plaintext: &[u8],
    e2ee_enabled: bool,
    passphrase: &str,
    aad: &[u8],
    key_cache: &mut DerivedKeyCache,
) -> Result<Vec<u8>> {
    if e2ee_enabled {
        let envelope = encrypt_e2ee_with_cache(plaintext, passphrase, aad, key_cache)?;
        Ok(serde_json::to_vec_pretty(&envelope)?)
    } else {
        Ok(plaintext.to_vec())
    }
}

async fn download_and_validate_entity(
    client: &WebDavClient,
    entry: &SyncManifestEntry,
    e2ee_enabled: bool,
    passphrase: &str,
    key_cache: &mut DerivedKeyCache,
) -> Result<DownloadedEntity> {
    let ext = if e2ee_enabled { "kpe" } else { "json" };
    let url = client.file_url(&[entry.kind.dir_name()], &format!("{}.{ext}", entry.id))?;
    let raw = client.get_bytes(url).await?.ok_or_else(|| {
        KitepostError::corrupt_data(format!(
            "远端缺少清单声明的数据文件: {}/{}.{ext}",
            entry.kind.dir_name(),
            entry.id
        ))
    })?;

    let plain = if e2ee_enabled {
        let envelope = looks_like_e2ee_envelope(&raw).ok_or_else(|| {
            KitepostError::corrupt_data(format!(
                "远端文件 {}/{}.{ext} 不是有效的 E2EE 封包",
                entry.kind.dir_name(),
                entry.id
            ))
        })?;
        decrypt_e2ee_with_cache(
            &envelope,
            passphrase,
            &entity_aad(entry.kind, entry.id),
            key_cache,
        )?
    } else {
        raw
    };

    match entry.kind {
        SyncEntityKind::Collection => {
            let collection: Collection = serde_json::from_slice(&plain).map_err(|err| {
                KitepostError::corrupt_data(format!("远端集合 {} JSON 解析失败: {err}", entry.id))
            })?;
            validate_collection(&collection)?;
            if collection.id != entry.id {
                return Err(KitepostError::corrupt_data(format!(
                    "远端集合 UUID 不一致: 清单 {}, 内容 {}",
                    entry.id, collection.id
                )));
            }
            Ok(DownloadedEntity::Collection(collection))
        }
        SyncEntityKind::Environment => {
            let environment: Environment = serde_json::from_slice(&plain).map_err(|err| {
                KitepostError::corrupt_data(format!("远端环境 {} JSON 解析失败: {err}", entry.id))
            })?;
            validate_environment(&environment)?;
            if environment.id != entry.id {
                return Err(KitepostError::corrupt_data(format!(
                    "远端环境 UUID 不一致: 清单 {}, 内容 {}",
                    entry.id, environment.id
                )));
            }
            Ok(DownloadedEntity::Environment(environment))
        }
    }
}

fn commit_local_collection_saves(workspace: &mut Workspace, saves: Vec<Collection>) -> Result<()> {
    if saves.is_empty() {
        return Ok(());
    }

    let target_by_id: HashMap<Uuid, &str> = saves
        .iter()
        .map(|col| (col.id, col.name.as_str()))
        .collect();
    let target_names: HashSet<&str> = saves.iter().map(|col| col.name.as_str()).collect();
    let mut occupied: HashSet<String> = workspace
        .collections()
        .iter()
        .map(|col| col.name.clone())
        .chain(saves.iter().map(|col| col.name.clone()))
        .collect();

    // Phase 1: Move existing entities whose current local name blocks another
    // entity's target name in this batch to temporary unique names first.
    let mut staged = Vec::new();
    for existing in workspace.collections() {
        if let Some(&target_name) = target_by_id.get(&existing.id) {
            if existing.name != target_name && target_names.contains(existing.name.as_str()) {
                let mut tmp = existing.clone();
                tmp.name = make_unique_temp_name(existing.id, &mut occupied);
                staged.push(tmp);
            }
        }
    }
    for tmp in staged {
        workspace.save_collection(tmp)?;
    }

    // Phase 2: Save every entity with its final validated target name.
    for col in saves {
        workspace.save_collection(col)?;
    }
    Ok(())
}

fn commit_local_environment_saves(
    workspace: &mut Workspace,
    saves: Vec<Environment>,
) -> Result<()> {
    if saves.is_empty() {
        return Ok(());
    }

    let target_by_id: HashMap<Uuid, &str> = saves
        .iter()
        .map(|env| (env.id, env.name.as_str()))
        .collect();
    let target_names: HashSet<&str> = saves.iter().map(|env| env.name.as_str()).collect();
    let mut occupied: HashSet<String> = workspace
        .environments()
        .iter()
        .map(|env| env.name.clone())
        .chain(saves.iter().map(|env| env.name.clone()))
        .collect();

    // Phase 1: Move existing entities whose current local name blocks another
    // entity's target name in this batch to temporary unique names first.
    let mut staged = Vec::new();
    for existing in workspace.environments() {
        if let Some(&target_name) = target_by_id.get(&existing.id) {
            if existing.name != target_name && target_names.contains(existing.name.as_str()) {
                let mut tmp = existing.clone();
                tmp.name = make_unique_temp_name(existing.id, &mut occupied);
                staged.push(tmp);
            }
        }
    }
    for tmp in staged {
        workspace.save_environment(tmp)?;
    }

    // Phase 2: Save every entity with its final validated target name.
    for env in saves {
        workspace.save_environment(env)?;
    }
    Ok(())
}

fn make_unique_temp_name(id: Uuid, occupied: &mut HashSet<String>) -> String {
    loop {
        let candidate = format!("__kitepost_sync_tmp_{id}_{}", Uuid::new_v4());
        if occupied.insert(candidate.clone()) {
            return candidate;
        }
    }
}

fn verify_final_local_uniqueness(
    workspace: &Workspace,
    deleted_col_ids: &HashSet<Uuid>,
    deleted_env_ids: &HashSet<Uuid>,
    saving_cols: &[Collection],
    saving_envs: &[Environment],
) -> Result<()> {
    let mut final_cols: HashMap<Uuid, String> = workspace
        .collections()
        .iter()
        .filter(|c| !deleted_col_ids.contains(&c.id))
        .map(|c| (c.id, c.name.clone()))
        .collect();
    for col in saving_cols {
        final_cols.insert(col.id, col.name.clone());
    }
    let mut seen_col_names = HashSet::new();
    for name in final_cols.values() {
        if !seen_col_names.insert(name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "同步拉取的集合与本地不同 ID 集合重名: {name}，已中止写入"
            )));
        }
    }

    let mut final_envs: HashMap<Uuid, String> = workspace
        .environments()
        .iter()
        .filter(|e| !deleted_env_ids.contains(&e.id))
        .map(|e| (e.id, e.name.clone()))
        .collect();
    for env in saving_envs {
        final_envs.insert(env.id, env.name.clone());
    }
    let mut seen_env_names = HashSet::new();
    for name in final_envs.values() {
        if !seen_env_names.insert(name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "同步拉取的环境与本地不同 ID 环境重名: {name}，已中止写入"
            )));
        }
    }

    Ok(())
}

fn make_unique_copy_name(base: &str, existing: &HashSet<String>) -> String {
    let first = format!("{base} (远端副本)");
    if !existing.contains(&first) {
        return first;
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base} (远端副本 {idx})");
        if !existing.contains(&candidate) {
            return candidate;
        }
        idx += 1;
    }
}

fn entity_key(kind: SyncEntityKind, id: Uuid) -> String {
    format!("{}:{id}", kind.key_prefix())
}

fn entity_aad(kind: SyncEntityKind, id: Uuid) -> Vec<u8> {
    format!("kitepost:sync:{}:{id}:v1", kind.key_prefix()).into_bytes()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
