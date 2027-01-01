//! HTTP/HTTPS request construction, sending, cancellation and error
//! classification.
//!
//! The pipeline is split in two stages so callers (single-request send, batch
//! runner, Tauri service) can inspect or log a fully resolved request before
//! it goes on the wire:
//!
//! 1. [`prepare_request`] resolves `{{variable}}` templates across URL, query,
//!    headers, body and auth fields, resolves auth inheritance, applies the
//!    effective auth, encodes query/body and validates the result.
//! 2. [`send_prepared`] performs the network request with optional timeout and
//!    cooperative cancellation, capturing status, ordered response headers,
//!    body bytes and duration.
//!
//! Errors use the shared [`ErrorKind`] classification: [`ErrorKind::Http`]
//! (with `details.category = "connection" | "send"`), [`ErrorKind::Timeout`],
//! [`ErrorKind::Tls`] and [`ErrorKind::Cancelled`].

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderName, HeaderValue};
use reqwest::multipart::{Form, Part};
use serde_json::json;
use tokio::sync::watch;
use url::Url;

use crate::auth::{apply_auth, resolve_auth};
use crate::cookies::CookieJar;
use crate::error::{ErrorKind, KitepostError, Result};
use crate::model::{
    Auth, Collection, EffectiveHttpOptions, Folder, FormPart, HttpHopRecord, HttpMethod, Param,
    ProxyConfig, ProxyMode, Request, RequestBody, DEFAULT_MAX_REDIRECTS,
};
use crate::redact::{Redactor, REDACTED_PLACEHOLDER};
use crate::template::{resolve_request, VariableScope};

pub use crate::template::{extract_path_param_names, substitute_path_params};

/// Cooperative cancellation token shared between the caller and an in-flight
/// request. Clones refer to the same flag; [`CancelToken::cancel`] may be
/// called from any task/thread and wakes the waiting send immediately.
#[derive(Debug, Clone)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    /// Request cancellation. Idempotent and safe to call from any context.
    pub fn cancel(&self) {
        let _ = self.tx.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves once [`CancelToken::cancel`] has been called (immediately if it
    /// was already cancelled).
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        if *rx.borrow_and_update() {
            return;
        }
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

/// A multipart part after template resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedFormPart {
    Field {
        key: String,
        value: String,
    },
    File {
        key: String,
        path: String,
        content_type: Option<String>,
    },
}

/// Request body ready to be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreparedBody {
    None,
    Raw {
        text: String,
    },
    UrlEncoded {
        encoded: String,
    },
    Multipart {
        parts: Vec<PreparedFormPart>,
    },
    Binary {
        path: String,
        content_type: Option<String>,
    },
}

/// Fully resolved request: templates expanded, auth inherited/applied, URL
/// query encoded and headers ordered (including duplicates).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    pub timeout_ms: Option<u64>,
}

/// Per-send options.
#[derive(Debug, Clone)]
pub struct SendOptions {
    /// Default timeout in milliseconds, used when the request itself has no
    /// `timeout_ms`. `Some(0)` is treated as "no timeout".
    pub timeout_ms: Option<u64>,
    /// Optional cancellation token; cancelling returns [`ErrorKind::Cancelled`]
    /// immediately.
    pub cancel: Option<CancelToken>,
    /// Extra trusted root certificates in DER form (tests / private CAs).
    pub extra_root_certs_der: Vec<Vec<u8>>,
    /// Whether to automatically follow HTTP 3xx redirects (default: `true`).
    pub follow_redirects: bool,
    /// Maximum number of redirects followed when `follow_redirects` is `true`
    /// (default: `10`).
    pub max_redirects: u32,
    /// Whether to verify TLS server certificates strictly (default: `true`).
    pub verify_tls: bool,
    /// Proxy routing configuration (default: `ProxyMode::System`).
    pub proxy: ProxyConfig,
}

impl Default for SendOptions {
    fn default() -> Self {
        Self {
            timeout_ms: None,
            cancel: None,
            extra_root_certs_der: Vec::new(),
            follow_redirects: true,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            verify_tls: true,
            proxy: ProxyConfig::default(),
        }
    }
}

impl SendOptions {
    /// Construct send options initialized from resolved HTTP transport options.
    pub fn from_effective(effective: &EffectiveHttpOptions) -> Self {
        Self {
            follow_redirects: effective.follow_redirects,
            max_redirects: effective.max_redirects,
            verify_tls: effective.verify_tls,
            proxy: effective.proxy.clone(),
            ..Self::default()
        }
    }
}

/// Outcome of [`send_prepared_with_cookies`], carrying the final response along
/// with the actual method, headers and per-hop records sent on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentHttpOutcome {
    pub response: HttpResponse,
    pub final_method: HttpMethod,
    pub final_headers: Vec<(String, String)>,
    pub hops: Vec<HttpHopRecord>,
}

/// Captured response for UI, scripts, reports and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub status_text: String,
    /// Response headers in wire iteration order, including duplicate values.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub duration_ms: u64,
    pub url: String,
}

impl HttpResponse {
    /// Lossy UTF-8 view of the response body.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// First header value with the given case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// All values for a header name, in received order.
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }

    /// Parse the body as JSON, returning the shared structured error on failure.
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.body).map_err(|err| {
            KitepostError::new(ErrorKind::Input, format!("响应正文不是有效 JSON: {err}"))
        })
    }
}

fn validate_header(name: &str, value: &str) -> Result<()> {
    HeaderName::from_bytes(name.as_bytes())
        .map_err(|err| KitepostError::input(format!("请求头名称无效 {name:?}: {err}")))?;
    HeaderValue::from_str(value)
        .map_err(|err| KitepostError::input(format!("请求头值无效 {name:?}: {err}")))?;
    Ok(())
}

fn encode_pairs(params: &[Param]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for param in params {
        if param.enabled && !param.key.is_empty() {
            serializer.append_pair(&param.key, &param.value);
        }
    }
    serializer.finish()
}

fn build_url(resolved_url: &str, query: &[Param]) -> Result<String> {
    let trimmed = resolved_url.trim();
    if trimmed.is_empty() {
        return Err(KitepostError::input("请求 URL 不能为空"));
    }
    let mut url = Url::parse(trimmed)
        .map_err(|err| KitepostError::input(format!("URL 无效 {trimmed:?}: {err}")))?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(KitepostError::input(format!(
                "不支持的 URL 协议 {other:?}，仅支持 http 与 https"
            )));
        }
    }
    if url.host_str().is_none() {
        return Err(KitepostError::input(format!("URL 缺少主机: {trimmed}")));
    }

    let encoded_query = encode_pairs(query);
    if !encoded_query.is_empty() {
        let combined = match url.query() {
            Some(existing) if !existing.is_empty() => format!("{existing}&{encoded_query}"),
            _ => encoded_query,
        };
        url.set_query(Some(&combined));
    }
    Ok(url.to_string())
}

/// Infer a reasonable default Content-Type for a binary file path based on its
/// extension, falling back to `application/octet-stream`.
pub fn infer_binary_content_type(path: &str) -> &'static str {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("gz") | Some("gzip") => "application/gzip",
        Some("tar") => "application/x-tar",
        Some("json") => "application/json",
        Some("xml") => "application/xml",
        Some("html") | Some("htm") => "text/html",
        Some("css") => "text/css",
        Some("js") | Some("mjs") => "application/javascript",
        Some("txt") | Some("log") => "text/plain",
        Some("csv") => "text/csv",
        Some("wasm") => "application/wasm",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn sanitize_proxy_url(raw: &str) -> String {
    if let Ok(mut parsed) = Url::parse(raw.trim()) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some(REDACTED_PLACEHOLDER));
            return parsed.to_string();
        }
    }
    raw.to_string()
}

/// Validate a [`ProxyConfig`]. Only `ProxyMode::Custom` requires a valid URL
/// with scheme `http`, `https`, `socks5` or `socks5h` and a host.
pub fn validate_proxy_config(proxy: &ProxyConfig) -> Result<()> {
    if proxy.mode != ProxyMode::Custom {
        return Ok(());
    }
    let raw_url = proxy
        .url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| KitepostError::input("自定义代理缺少代理地址 URL"))?;
    let safe_url = sanitize_proxy_url(raw_url);
    let parsed = Url::parse(raw_url)
        .map_err(|err| KitepostError::input(format!("代理 URL 无效 {safe_url:?}: {err}")))?;
    match parsed.scheme() {
        "http" | "https" | "socks5" | "socks5h" => {}
        other => {
            return Err(KitepostError::input(format!(
                "不支持的代理协议 {other:?}，仅支持 http、https、socks5 与 socks5h"
            )));
        }
    }
    if parsed.host_str().is_none() {
        return Err(KitepostError::input(format!(
            "代理 URL 缺少主机: {safe_url}"
        )));
    }
    Ok(())
}

/// Prepare a request whose templates (URL, path params, query, headers, body
/// and effective auth) have already been resolved in a single pass.
pub fn prepare_resolved_request(resolved: Request) -> Result<PreparedRequest> {
    let mut headers: Vec<Param> = resolved.headers;
    let mut query: Vec<Param> = resolved.query;
    apply_auth(&resolved.auth, &mut headers, &mut query)?;

    let substituted_url = substitute_path_params(&resolved.url, &resolved.path_params)?;
    let url = build_url(&substituted_url, &query)?;

    let mut header_pairs: Vec<(String, String)> = headers
        .iter()
        .filter(|param| param.enabled && !param.key.is_empty())
        .map(|param| (param.key.clone(), param.value.clone()))
        .collect();

    let has_content_type = header_pairs
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));

    let body = match &resolved.body {
        RequestBody::None => PreparedBody::None,
        RequestBody::Raw { content_type, text } => {
            let content_type = content_type.trim();
            if !content_type.is_empty() && !has_content_type {
                header_pairs.push(("Content-Type".to_string(), content_type.to_string()));
            }
            PreparedBody::Raw { text: text.clone() }
        }
        RequestBody::UrlEncoded { params } => {
            if !has_content_type {
                header_pairs.push((
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                ));
            }
            PreparedBody::UrlEncoded {
                encoded: encode_pairs(params),
            }
        }
        RequestBody::Multipart { parts } => {
            // The multipart boundary is generated by reqwest at send time, so a
            // user supplied Content-Type cannot be combined with it. Drop the
            // explicit header to avoid duplicate/incorrect boundary headers.
            if has_content_type {
                header_pairs.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
            }
            let mut prepared_parts = Vec::new();
            for part in parts {
                if !part.is_enabled() || part.key().is_empty() {
                    continue;
                }
                match part {
                    FormPart::Field { key, value, .. } => {
                        prepared_parts.push(PreparedFormPart::Field {
                            key: key.clone(),
                            value: value.clone(),
                        });
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        if path.trim().is_empty() {
                            return Err(KitepostError::input(format!(
                                "multipart 文件字段 {key:?} 缺少文件路径"
                            )));
                        }
                        prepared_parts.push(PreparedFormPart::File {
                            key: key.clone(),
                            path: path.clone(),
                            content_type: content_type.clone(),
                        });
                    }
                }
            }
            PreparedBody::Multipart {
                parts: prepared_parts,
            }
        }
        RequestBody::Binary { path, content_type } => {
            if path.trim().is_empty() {
                return Err(KitepostError::input("binary 请求体缺少文件路径"));
            }
            if !has_content_type {
                let resolved_ct = content_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|ct| !ct.is_empty())
                    .unwrap_or_else(|| infer_binary_content_type(path));
                header_pairs.push(("Content-Type".to_string(), resolved_ct.to_string()));
            }
            PreparedBody::Binary {
                path: path.clone(),
                content_type: content_type.clone(),
            }
        }
    };

    for (name, value) in &header_pairs {
        validate_header(name, value)?;
    }

    Ok(PreparedRequest {
        method: resolved.method,
        url,
        headers: header_pairs,
        body,
        timeout_ms: resolved.timeout_ms,
    })
}

/// Prepare a request using an already-resolved effective auth configuration.
pub fn prepare_request_with_auth(
    request: &Request,
    effective_auth: &Auth,
    scope: &VariableScope,
) -> Result<PreparedRequest> {
    let resolved = resolve_request(request, effective_auth, scope)?;
    prepare_resolved_request(resolved)
}

/// Prepare a request using the collection/folder context for auth inheritance
/// and variable resolution.
pub fn prepare_request(
    request: &Request,
    collection: &Collection,
    folders: &[&Folder],
    scope: &VariableScope,
) -> Result<PreparedRequest> {
    let effective_auth = resolve_auth(collection, folders, request);
    prepare_request_with_auth(request, &effective_auth, scope)
}

fn cancelled_error() -> KitepostError {
    KitepostError::new(ErrorKind::Cancelled, "请求已取消")
        .with_details(json!({ "category": "cancelled" }))
}

fn timeout_error(timeout_ms: u64) -> KitepostError {
    KitepostError::new(ErrorKind::Timeout, format!("请求超时（{timeout_ms} ms）"))
        .with_details(json!({ "category": "timeout", "timeout_ms": timeout_ms }))
}

fn error_sources(err: &(dyn std::error::Error + 'static)) -> Vec<String> {
    let mut sources = Vec::new();
    let mut current = err.source();
    while let Some(cause) = current {
        sources.push(cause.to_string());
        current = cause.source();
    }
    sources
}

fn looks_like_tls(causes: &str) -> bool {
    let lower = causes.to_ascii_lowercase();
    const TOKENS: &[&str] = &[
        "certificate",
        "unknownissuer",
        "unknown issuer",
        "invalid peer certificate",
        "bad signature",
        "notvalidforname",
        "not valid for name",
        "certnotvalid",
        "expired",
        "rustls",
        "webpki",
        "tls handshake",
        "tls alert",
        "invalidcertificate",
        "self-signed",
        "self signed",
        "ssl",
    ];
    TOKENS.iter().any(|token| lower.contains(token))
}

fn map_transport_error(err: reqwest::Error) -> KitepostError {
    if err.is_timeout() {
        return KitepostError::new(ErrorKind::Timeout, format!("请求超时: {err}"))
            .with_details(json!({ "category": "timeout" }));
    }
    let sources = error_sources(&err);
    let cause_text = sources.join(": ");
    if !cause_text.is_empty() && looks_like_tls(&cause_text) {
        return KitepostError::new(ErrorKind::Tls, format!("TLS 证书校验失败: {cause_text}"))
            .with_details(json!({ "category": "tls", "cause": cause_text }));
    }
    if err.is_connect() {
        let detail = if cause_text.is_empty() {
            err.to_string()
        } else {
            format!("{err} ({cause_text})")
        };
        return KitepostError::new(ErrorKind::Http, format!("连接失败: {detail}"))
            .with_details(json!({ "category": "connection" }));
    }
    let detail = if cause_text.is_empty() {
        err.to_string()
    } else {
        format!("{err} ({cause_text})")
    };
    KitepostError::new(ErrorKind::Http, format!("请求发送失败: {detail}"))
        .with_details(json!({ "category": "send" }))
}

fn build_client(options: &SendOptions) -> Result<reqwest::Client> {
    // Redirects are handled hop-by-hop in `send_prepared_with_cookies` so that
    // `CookieJar` stores 3xx `Set-Cookie` headers and re-evaluates RFC 6265
    // domain/path/Secure matching on every redirect hop.
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .redirect(reqwest::redirect::Policy::none());
    if !options.verify_tls {
        builder = builder.danger_accept_invalid_certs(true);
    }
    match options.proxy.mode {
        ProxyMode::System => {
            // Use reqwest's default system/environment proxy detection.
        }
        ProxyMode::Direct => {
            builder = builder.no_proxy();
        }
        ProxyMode::Custom => {
            validate_proxy_config(&options.proxy)?;
            let raw_url = options.proxy.url.as_deref().unwrap_or("").trim();
            let safe_url = sanitize_proxy_url(raw_url);
            let mut proxy = reqwest::Proxy::all(raw_url)
                .map_err(|err| KitepostError::input(format!("配置代理失败 {safe_url}: {err}")))?;
            let has_explicit_auth = options
                .proxy
                .username
                .as_deref()
                .is_some_and(|u| !u.is_empty())
                || options
                    .proxy
                    .password
                    .as_deref()
                    .is_some_and(|p| !p.is_empty());
            if has_explicit_auth {
                let username = options.proxy.username.as_deref().unwrap_or("");
                let password = options.proxy.password.as_deref().unwrap_or("");
                proxy = proxy.basic_auth(username, password);
            }
            if let Some(no_proxy_raw) = options
                .proxy
                .no_proxy
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                proxy = proxy.no_proxy(reqwest::NoProxy::from_string(no_proxy_raw));
            }
            builder = builder.no_proxy().proxy(proxy);
        }
    }
    for der in &options.extra_root_certs_der {
        let certificate = reqwest::Certificate::from_der(der)
            .map_err(|err| KitepostError::input(format!("无效的根证书: {err}")))?;
        builder = builder.add_root_certificate(certificate);
    }
    builder
        .build()
        .map_err(|err| KitepostError::new(ErrorKind::Http, format!("创建 HTTP 客户端失败: {err}")))
}

#[derive(Clone)]
enum BuiltPart {
    Field {
        key: String,
        value: String,
    },
    File {
        key: String,
        filename: String,
        content_type: Option<String>,
        bytes: Vec<u8>,
    },
}

#[derive(Clone)]
enum BuiltBody {
    None,
    Bytes(Vec<u8>),
    Multipart(Vec<BuiltPart>),
}

async fn build_body(body: &PreparedBody) -> Result<BuiltBody> {
    match body {
        PreparedBody::None => Ok(BuiltBody::None),
        PreparedBody::Raw { text } => Ok(BuiltBody::Bytes(text.clone().into_bytes())),
        PreparedBody::UrlEncoded { encoded } => Ok(BuiltBody::Bytes(encoded.clone().into_bytes())),
        PreparedBody::Multipart { parts } => {
            let mut built = Vec::new();
            for part in parts {
                match part {
                    PreparedFormPart::Field { key, value } => built.push(BuiltPart::Field {
                        key: key.clone(),
                        value: value.clone(),
                    }),
                    PreparedFormPart::File {
                        key,
                        path,
                        content_type,
                    } => {
                        let path_buf = std::path::Path::new(path);
                        let bytes = tokio::fs::read(path_buf).await.map_err(|err| {
                            let base = KitepostError::from(err);
                            let mut wrapped = KitepostError::new(
                                base.kind,
                                format!(
                                    "读取 multipart 文件失败 {}: {}",
                                    path_buf.display(),
                                    base.message
                                ),
                            );
                            wrapped.path = Some(path_buf.display().to_string());
                            wrapped
                        })?;
                        let filename = path_buf
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("file")
                            .to_string();
                        built.push(BuiltPart::File {
                            key: key.clone(),
                            filename,
                            content_type: content_type.clone(),
                            bytes,
                        });
                    }
                }
            }
            Ok(BuiltBody::Multipart(built))
        }
        PreparedBody::Binary { path, .. } => {
            let path_buf = std::path::Path::new(path);
            let bytes = tokio::fs::read(path_buf).await.map_err(|err| {
                let base = KitepostError::from(err);
                let mut wrapped = KitepostError::new(
                    base.kind,
                    format!(
                        "读取 binary 文件失败 {}: {}",
                        path_buf.display(),
                        base.message
                    ),
                );
                wrapped.path = Some(path_buf.display().to_string());
                wrapped
            })?;
            Ok(BuiltBody::Bytes(bytes))
        }
    }
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

fn is_body_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("content-type")
        || name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("transfer-encoding")
        || name.eq_ignore_ascii_case("content-encoding")
}

fn is_cross_origin_sensitive_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case("cookie")
}

fn attach_hop_cookies(
    headers: &[(String, String)],
    url: &str,
    cookie_jar: Option<&CookieJar>,
    auto_send_cookies: bool,
) -> Vec<(String, String)> {
    let mut hop_headers = headers.to_vec();
    if !auto_send_cookies {
        return hop_headers;
    }
    let Some(jar) = cookie_jar else {
        return hop_headers;
    };
    let manual_cookies: Vec<String> = hop_headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    let manual_joined = if manual_cookies.is_empty() {
        None
    } else {
        Some(manual_cookies.join("; "))
    };
    if let Some(cookie_header) = jar.cookie_header_for_url(url, manual_joined.as_deref()) {
        hop_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("cookie"));
        hop_headers.push(("Cookie".to_string(), cookie_header));
    }
    hop_headers
}

fn extract_cookie_names_from_request_headers(headers: &[(String, String)]) -> Vec<String> {
    let mut names = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        for segment in value.split(';') {
            let segment = segment.trim();
            if let Some((cookie_name, _)) = segment.split_once('=') {
                let cookie_name = cookie_name.trim();
                if !cookie_name.is_empty() && !names.iter().any(|existing| existing == cookie_name)
                {
                    names.push(cookie_name.to_string());
                }
            }
        }
    }
    names
}

fn extract_set_cookie_names(headers: &[(String, String)]) -> Vec<String> {
    let mut names = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let first = value.split(';').next().unwrap_or("").trim();
        if let Some((cookie_name, _)) = first.split_once('=') {
            let cookie_name = cookie_name.trim();
            if !cookie_name.is_empty() && !names.iter().any(|existing| existing == cookie_name) {
                names.push(cookie_name.to_string());
            }
        }
    }
    names
}

/// Send a prepared request with hop-by-hop redirect handling, optional
/// [`CookieJar`] integration, and full per-hop timeline capture even when an
/// error, timeout or cancellation interrupts an in-flight hop.
pub async fn send_prepared_with_timeline(
    prepared: &PreparedRequest,
    options: &SendOptions,
    mut cookie_jar: Option<&mut CookieJar>,
    auto_send_cookies: bool,
    auto_store_cookies: bool,
) -> (Result<SentHttpOutcome>, Vec<HttpHopRecord>) {
    let cancel = options.cancel.clone();
    if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
        return (Err(cancelled_error()), Vec::new());
    }

    let initial_body = match build_body(&prepared.body).await {
        Ok(body) => body,
        Err(err) => return (Err(err), Vec::new()),
    };
    if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
        return (Err(cancelled_error()), Vec::new());
    }

    let mut proxy_redactor = Redactor::new();
    proxy_redactor.register_proxy(&options.proxy);
    proxy_redactor.register_url_encoded_variants_for_existing();

    let client = match build_client(options) {
        Ok(client) => client,
        Err(error) => return (Err(error.redacted(&proxy_redactor)), Vec::new()),
    };
    let timeout_ms = prepared
        .timeout_ms
        .or(options.timeout_ms)
        .filter(|ms| *ms > 0);
    let started = Instant::now();
    let hops_shared: Arc<Mutex<Vec<HttpHopRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let last_hop_started: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));

    let send_future = async {
        let mut current_method = prepared.method;
        let mut current_url = Url::parse(&prepared.url)
            .map_err(|err| KitepostError::input(format!("URL 无效 {:?}: {err}", prepared.url)))?;
        let mut base_headers = prepared.headers.clone();
        let mut current_body = initial_body;
        let mut redirects_followed: u32 = 0;

        loop {
            if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
                return Err(cancelled_error());
            }

            let hop_headers = attach_hop_cookies(
                &base_headers,
                current_url.as_str(),
                cookie_jar.as_deref(),
                auto_send_cookies,
            );
            let attached_cookie_names = extract_cookie_names_from_request_headers(&hop_headers);

            let hop_started = Instant::now();
            if let Ok(mut ts) = last_hop_started.lock() {
                *ts = Some(hop_started);
            }
            if let Ok(mut list) = hops_shared.lock() {
                let index = list.len() + 1;
                list.push(HttpHopRecord {
                    index,
                    method: current_method,
                    url: current_url.to_string(),
                    tls_verification_skipped: !options.verify_tls,
                    proxy_mode: options.proxy.mode,
                    request_headers: hop_headers.clone(),
                    attached_cookie_names,
                    status: None,
                    status_text: None,
                    redirect_location: None,
                    response_headers: Vec::new(),
                    set_cookie_names: Vec::new(),
                    duration_ms: 0,
                    error: None,
                });
            }

            let record_hop_error = |err: &KitepostError| {
                if let Ok(mut list) = hops_shared.lock() {
                    if let Some(last) = list.last_mut() {
                        last.duration_ms = hop_started.elapsed().as_millis() as u64;
                        last.error = Some(err.message.clone());
                    }
                }
            };

            let method = match reqwest::Method::from_bytes(current_method.as_str().as_bytes()) {
                Ok(method) => method,
                Err(err) => {
                    let kp_err = KitepostError::input(format!("无效的 HTTP 方法: {err}"));
                    record_hop_error(&kp_err);
                    return Err(kp_err);
                }
            };
            let mut builder = client.request(method, current_url.as_str());
            for (name, value) in &hop_headers {
                let header_name = match HeaderName::from_bytes(name.as_bytes()) {
                    Ok(header_name) => header_name,
                    Err(err) => {
                        let kp_err =
                            KitepostError::input(format!("请求头名称无效 {name:?}: {err}"));
                        record_hop_error(&kp_err);
                        return Err(kp_err);
                    }
                };
                let header_value = match HeaderValue::from_str(value) {
                    Ok(header_value) => header_value,
                    Err(err) => {
                        let kp_err = KitepostError::input(format!("请求头值无效 {name:?}: {err}"));
                        record_hop_error(&kp_err);
                        return Err(kp_err);
                    }
                };
                builder = builder.header(header_name, header_value);
            }
            builder = match &current_body {
                BuiltBody::None => builder,
                BuiltBody::Bytes(bytes) => builder.body(bytes.clone()),
                BuiltBody::Multipart(parts) => {
                    let mut form = Form::new();
                    for part in parts {
                        match part {
                            BuiltPart::Field { key, value } => {
                                form = form.text(key.clone(), value.clone());
                            }
                            BuiltPart::File {
                                key,
                                filename,
                                content_type,
                                bytes,
                            } => {
                                let mut part =
                                    Part::bytes(bytes.clone()).file_name(filename.clone());
                                if let Some(content_type) = content_type {
                                    part = match part.mime_str(content_type) {
                                        Ok(part) => part,
                                        Err(err) => {
                                            let kp_err = KitepostError::input(format!(
                                                "multipart Content-Type 无效 {content_type:?}: {err}"
                                            ));
                                            record_hop_error(&kp_err);
                                            return Err(kp_err);
                                        }
                                    };
                                }
                                form = form.part(key.clone(), part);
                            }
                        }
                    }
                    builder.multipart(form)
                }
            };

            let response = match builder.send().await {
                Ok(response) => response,
                Err(err) => {
                    let kp_err = map_transport_error(err);
                    record_hop_error(&kp_err);
                    return Err(kp_err);
                }
            };
            let status = response.status();
            let status_code = status.as_u16();
            let status_text = status.canonical_reason().unwrap_or("").to_string();
            let final_url = response.url().to_string();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_string(),
                        String::from_utf8_lossy(value.as_bytes()).into_owned(),
                    )
                })
                .collect::<Vec<_>>();
            let set_cookie_names = extract_set_cookie_names(&headers);
            let redirect_location = if is_redirect_status(status_code) {
                headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("location"))
                    .map(|(_, value)| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            } else {
                None
            };

            if let Ok(mut list) = hops_shared.lock() {
                if let Some(last) = list.last_mut() {
                    last.status = Some(status_code);
                    last.status_text = Some(status_text.clone());
                    last.redirect_location = redirect_location.clone();
                    last.response_headers = headers.clone();
                    last.set_cookie_names = set_cookie_names;
                    last.duration_ms = hop_started.elapsed().as_millis() as u64;
                }
            }

            if auto_store_cookies {
                if let Some(jar) = cookie_jar.as_deref_mut() {
                    jar.store_from_headers(&final_url, &headers);
                }
            }

            if options.follow_redirects && is_redirect_status(status_code) {
                if let Some(location) = redirect_location.as_deref() {
                    if redirects_followed >= options.max_redirects {
                        let kp_err = KitepostError::new(
                            ErrorKind::Http,
                            format!("重定向次数超过上限（{}）", options.max_redirects),
                        )
                        .with_details(json!({
                            "category": "redirect",
                            "max_redirects": options.max_redirects,
                        }));
                        record_hop_error(&kp_err);
                        return Err(kp_err);
                    }

                    let next_url = match current_url.join(location) {
                        Ok(next_url) => next_url,
                        Err(err) => {
                            let kp_err = KitepostError::new(
                                ErrorKind::Http,
                                format!("无效的重定向 Location {location:?}: {err}"),
                            )
                            .with_details(json!({ "category": "redirect" }));
                            record_hop_error(&kp_err);
                            return Err(kp_err);
                        }
                    };
                    match next_url.scheme() {
                        "http" | "https" if next_url.host_str().is_some() => {}
                        other => {
                            let kp_err = KitepostError::new(
                                ErrorKind::Http,
                                format!("不支持的重定向协议 {other:?}，仅支持 http 与 https"),
                            )
                            .with_details(json!({ "category": "redirect" }));
                            record_hop_error(&kp_err);
                            return Err(kp_err);
                        }
                    }

                    if !same_origin(&current_url, &next_url) {
                        base_headers.retain(|(name, _)| !is_cross_origin_sensitive_header(name));
                    }

                    match status_code {
                        303 => {
                            if !matches!(current_method, HttpMethod::Get | HttpMethod::Head) {
                                current_method = HttpMethod::Get;
                                current_body = BuiltBody::None;
                                base_headers.retain(|(name, _)| !is_body_header(name));
                            }
                        }
                        301 | 302 => {
                            if current_method == HttpMethod::Post {
                                current_method = HttpMethod::Get;
                                current_body = BuiltBody::None;
                                base_headers.retain(|(name, _)| !is_body_header(name));
                            }
                        }
                        307 | 308 => {
                            // Preserve exact method and body.
                        }
                        _ => {}
                    }

                    current_url = next_url;
                    redirects_followed += 1;
                    continue;
                }
            }

            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(err) => {
                    let kp_err = map_transport_error(err);
                    record_hop_error(&kp_err);
                    return Err(kp_err);
                }
            };
            if let Ok(mut list) = hops_shared.lock() {
                if let Some(last) = list.last_mut() {
                    last.duration_ms = hop_started.elapsed().as_millis() as u64;
                }
            }
            return Ok::<SentHttpOutcome, KitepostError>(SentHttpOutcome {
                response: HttpResponse {
                    status: status_code,
                    status_text,
                    headers,
                    body: bytes.to_vec(),
                    duration_ms: started.elapsed().as_millis() as u64,
                    url: final_url,
                },
                final_method: current_method,
                final_headers: hop_headers,
                hops: Vec::new(),
            });
        }
    };

    let cancellable = async {
        match &cancel {
            Some(token) => {
                tokio::select! {
                    biased;
                    _ = token.cancelled() => Err(cancelled_error()),
                    result = send_future => result,
                }
            }
            None => send_future.await,
        }
    };

    let outcome = match timeout_ms {
        Some(ms) => match tokio::time::timeout(Duration::from_millis(ms), cancellable).await {
            Ok(result) => result,
            Err(_) => Err(timeout_error(ms)),
        },
        None => cancellable.await,
    };

    let mut recorded_hops = hops_shared
        .lock()
        .map(|list| list.clone())
        .unwrap_or_default();

    match outcome {
        Ok(mut sent) => {
            sent.response.duration_ms = started.elapsed().as_millis() as u64;
            sent.hops = recorded_hops.clone();
            (Ok(sent), recorded_hops)
        }
        Err(error) => {
            let final_error = if error.kind != ErrorKind::Timeout
                && cancel.as_ref().is_some_and(CancelToken::is_cancelled)
            {
                cancelled_error()
            } else {
                error.redacted(&proxy_redactor)
            };
            if let Some(last) = recorded_hops.last_mut() {
                if last.error.is_none() {
                    if let Ok(ts) = last_hop_started.lock() {
                        if let Some(hop_started) = *ts {
                            last.duration_ms = hop_started.elapsed().as_millis() as u64;
                        }
                    }
                    last.error = Some(final_error.message.clone());
                }
            }
            for hop in &mut recorded_hops {
                hop.url = proxy_redactor.redact(&hop.url);
                if let Some(loc) = &mut hop.redirect_location {
                    *loc = proxy_redactor.redact(loc);
                }
                if let Some(err) = &mut hop.error {
                    *err = proxy_redactor.redact(err);
                }
            }
            (Err(final_error), recorded_hops)
        }
    }
}

/// Send a prepared request with hop-by-hop redirect handling and optional
/// [`CookieJar`] integration.
///
/// On each hop, outgoing cookies are re-matched against the hop URL per
/// RFC 6265 (preventing path-restricted or host-restricted cookies from
/// leaking across redirects), and `Set-Cookie` headers from both 3xx redirect
/// responses and the final response are stored when `auto_store_cookies` is
/// enabled.
pub async fn send_prepared_with_cookies(
    prepared: &PreparedRequest,
    options: &SendOptions,
    cookie_jar: Option<&mut CookieJar>,
    auto_send_cookies: bool,
    auto_store_cookies: bool,
) -> Result<SentHttpOutcome> {
    send_prepared_with_timeline(
        prepared,
        options,
        cookie_jar,
        auto_send_cookies,
        auto_store_cookies,
    )
    .await
    .0
}

/// Send a prepared request with timeout and cancellation support.
///
/// Cancellation returns [`ErrorKind::Cancelled`] immediately and drops the
/// in-flight connection; timeouts return [`ErrorKind::Timeout`]. Connection
/// failures, TLS validation failures and other transport errors are mapped to
/// [`ErrorKind::Http`] (`details.category = "connection"` / `"send"`),
/// [`ErrorKind::Tls`] and [`ErrorKind::Http`] respectively.
pub async fn send_prepared(
    prepared: &PreparedRequest,
    options: &SendOptions,
) -> Result<HttpResponse> {
    send_prepared_with_cookies(prepared, options, None, false, false)
        .await
        .map(|outcome| outcome.response)
}

/// Convenience helper: prepare and send a request using collection/folder
/// context and a variable scope.
pub async fn send_request(
    request: &Request,
    collection: &Collection,
    folders: &[&Folder],
    scope: &VariableScope,
    options: &SendOptions,
) -> Result<HttpResponse> {
    let prepared = prepare_request(request, collection, folders, scope)?;
    send_prepared(&prepared, options).await
}
