//! T1 integration tests: Binary request body, HTTP transport options
//! (redirects / TLS verification / System, Direct, Custom HTTP & SOCKS5 proxy),
//! RFC 6265 Cookie Jar, optional `cookies.json` persistence, `SentRequestSummary`
//! and unified redaction.
//!
//! All network tests talk exclusively to in-process loopback servers bound to
//! `127.0.0.1:0`.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

use kitepost_core::cookies::{
    domain_matches, parse_http_date_ms, parse_set_cookie_at, parse_set_cookie_headers,
    path_matches, CookieJar, StoredCookie,
};
use kitepost_core::curl::export_curl;
use kitepost_core::http::{prepare_request, send_request, validate_proxy_config, SendOptions};
use kitepost_core::import_postman::{export_collection_json, import_collection_json};
use kitepost_core::redact::{redact_request_snapshot, Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::report::{render, ReportFormat};
use kitepost_core::runner::{
    execute_single_request, execute_single_request_with_cookies, plan_run, record_run_history,
    run_batch, RequestStatus, RunConfig,
};
use kitepost_core::template::{missing_variables_from_error, VariableLocation, VariableScope};
use kitepost_core::{
    ApiKeyLocation, Auth, Collection, Environment, ErrorKind, HttpMethod, HttpOptions, Item, Param,
    ProxyConfig, ProxyMode, Request, RequestBody, Settings, Variable, Workspace,
};

// ---------------------------------------------------------------------------
// Loopback HTTP/HTTPS server with binary echo, redirect, and cookie endpoints
// ---------------------------------------------------------------------------

struct LoopbackServer {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    handle: JoinHandle<()>,
}

impl LoopbackServer {
    async fn http() -> Self {
        Self::start(None).await
    }

    async fn https(acceptor: TlsAcceptor) -> Self {
        Self::start(Some(Arc::new(acceptor))).await
    }

    async fn start(tls: Option<Arc<TlsAcceptor>>) -> Self {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = hits_clone.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    match tls {
                        Some(acceptor) => {
                            if let Ok(tls_stream) = acceptor.accept(stream).await {
                                let _ = serve_one(tls_stream, hits).await;
                            }
                        }
                        None => {
                            let _ = serve_one(stream, hits).await;
                        }
                    }
                });
            }
        });
        Self { addr, hits, handle }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn https_url(&self, path: &str) -> String {
        format!("https://{}{}", self.addr, path)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn read_http_request<S>(
    stream: &mut S,
) -> std::io::Result<Option<(String, String, Vec<(String, String)>, Vec<u8>)>>
where
    S: AsyncRead + Unpin,
{
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buffer, b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..n]);
        if buffer.len() > 256 * 1024 {
            return Ok(None);
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end - 4]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let content_length = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);
    Ok(Some((method, target, headers, body)))
}

async fn write_http_response<S>(
    stream: &mut S,
    status_line: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut out = format!("{status_line}\r\n");
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(out.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    let _ = stream.shutdown().await;
    Ok(())
}

async fn serve_one<S>(mut stream: S, hits: Arc<AtomicUsize>) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let Some((method, target, headers, body)) = read_http_request(&mut stream).await? else {
        return Ok(());
    };
    hits.fetch_add(1, Ordering::SeqCst);

    let (path, _query) = target.split_once('?').unwrap_or((&target, ""));

    if path == "/binary-echo" {
        let ct = headers
            .iter()
            .find(|(k, _)| k == "content-type")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[
                (
                    "Content-Type".to_string(),
                    "application/octet-stream".to_string(),
                ),
                ("X-Received-Content-Type".to_string(), ct),
            ],
            &body,
        )
        .await;
    }

    if let Some(remaining_str) = path.strip_prefix("/redirect/") {
        let remaining: u32 = remaining_str.parse().unwrap_or(0);
        let location = if remaining > 1 {
            format!("/redirect/{}", remaining - 1)
        } else {
            "/final".to_string()
        };
        return write_http_response(
            &mut stream,
            "HTTP/1.1 302 Found",
            &[
                ("Location".to_string(), location),
                ("Content-Type".to_string(), "text/plain".to_string()),
            ],
            b"redirecting",
        )
        .await;
    }

    if path == "/final" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[("Content-Type".to_string(), "text/plain".to_string())],
            b"arrived",
        )
        .await;
    }

    if path == "/login" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=COOKIE_SECRET_987654; Path=/; HttpOnly; SameSite=Lax".to_string(),
                ),
                (
                    "Set-Cookie".to_string(),
                    "prefs=compact; Path=/; Max-Age=3600".to_string(),
                ),
            ],
            br#"{"logged_in":true}"#,
        )
        .await;
    }

    if path == "/login-redirect" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 302 Found",
            &[
                ("Location".to_string(), "/dashboard".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=REDIRECT_SESSION_8888; Path=/; HttpOnly".to_string(),
                ),
            ],
            b"redirecting to dashboard",
        )
        .await;
    }

    if path == "/admin/redirect-to-public" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 302 Found",
            &[("Location".to_string(), "/public".to_string())],
            b"redirecting to public",
        )
        .await;
    }

    if path == "/redirect-307" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 307 Temporary Redirect",
            &[("Location".to_string(), "/echo-307".to_string())],
            b"redirecting 307",
        )
        .await;
    }

    if path == "/redirect-to" {
        let (_, query) = target.split_once('?').unwrap_or((&target, ""));
        let location = query.strip_prefix("url=").unwrap_or("/final").to_string();
        return write_http_response(
            &mut stream,
            "HTTP/1.1 302 Found",
            &[("Location".to_string(), location)],
            b"redirecting cross origin",
        )
        .await;
    }

    if path == "/short-cookies" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=1; Path=/; HttpOnly".to_string(),
                ),
                (
                    "Set-Cookie".to_string(),
                    "sid2=abc; Path=/; HttpOnly".to_string(),
                ),
                ("Set-Cookie".to_string(), "uid=u12345; Path=/".to_string()),
            ],
            br#"{"ok":true}"#,
        )
        .await;
    }

    if path == "/hash-cookie" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=1#session_token; Path=/; HttpOnly".to_string(),
                ),
            ],
            br#"{"ok":true}"#,
        )
        .await;
    }

    if path == "/logout" {
        return write_http_response(
            &mut stream,
            "HTTP/1.1 200 OK",
            &[
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=deleted; Path=/; Max-Age=0".to_string(),
                ),
            ],
            br#"{"logged_out":true}"#,
        )
        .await;
    }

    let cookie_header = headers
        .iter()
        .find(|(k, _)| k == "cookie")
        .map(|(_, v)| v.clone());
    let payload = json!({
        "method": method,
        "path": path,
        "target": target,
        "headers": headers,
        "cookie": cookie_header,
        "body": String::from_utf8_lossy(&body),
    })
    .to_string();
    write_http_response(
        &mut stream,
        "HTTP/1.1 200 OK",
        &[("Content-Type".to_string(), "application/json".to_string())],
        payload.as_bytes(),
    )
    .await
}

fn self_signed_acceptor() -> TlsAcceptor {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()])
        .expect("generate self-signed cert");
    let cert_der = CertificateDer::from(cert.cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("tls versions")
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .expect("tls server config");
    TlsAcceptor::from(Arc::new(config))
}

// ---------------------------------------------------------------------------
// 1. Binary Request Body (R5)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn binary_body_sends_exact_bytes_and_infers_or_uses_content_type() {
    let server = LoopbackServer::http().await;
    let temp = TempDir::new().unwrap();
    let raw_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x01, 0x02, 0xff, 0xfe, 0x80,
    ];

    // 1. Infer Content-Type from .png extension.
    let png_path = temp.path().join("sample.png");
    fs::write(&png_path, &raw_bytes).unwrap();
    let mut req = Request::new("Binary PNG", HttpMethod::Post, server.url("/binary-echo"));
    req.body = RequestBody::Binary {
        path: png_path.to_string_lossy().into_owned(),
        content_type: None,
    };
    let collection = Collection::new("C");
    let resp = send_request(
        &req,
        &collection,
        &[],
        &VariableScope::new(),
        &SendOptions::default(),
    )
    .await
    .expect("binary png send");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body, raw_bytes);
    assert_eq!(resp.header("x-received-content-type"), Some("image/png"));

    // 2. Fallback to application/octet-stream for unknown extension.
    let dat_path = temp.path().join("blob.unknownext");
    fs::write(&dat_path, &raw_bytes).unwrap();
    req.body = RequestBody::Binary {
        path: dat_path.to_string_lossy().into_owned(),
        content_type: None,
    };
    let resp = send_request(
        &req,
        &collection,
        &[],
        &VariableScope::new(),
        &SendOptions::default(),
    )
    .await
    .expect("binary fallback send");
    assert_eq!(resp.body, raw_bytes);
    assert_eq!(
        resp.header("x-received-content-type"),
        Some("application/octet-stream")
    );

    // 3. Explicit body.content_type wins over extension inference.
    req.body = RequestBody::Binary {
        path: png_path.to_string_lossy().into_owned(),
        content_type: Some("application/x-custom-bin".to_string()),
    };
    let resp = send_request(
        &req,
        &collection,
        &[],
        &VariableScope::new(),
        &SendOptions::default(),
    )
    .await
    .expect("binary custom ct send");
    assert_eq!(resp.body, raw_bytes);
    assert_eq!(
        resp.header("x-received-content-type"),
        Some("application/x-custom-bin")
    );

    // 4. Explicit Content-Type request header overrides body.content_type.
    req.headers = vec![Param::new("Content-Type", "application/vnd.override")];
    let resp = send_request(
        &req,
        &collection,
        &[],
        &VariableScope::new(),
        &SendOptions::default(),
    )
    .await
    .expect("binary header override");
    assert_eq!(
        resp.header("x-received-content-type"),
        Some("application/vnd.override")
    );
}

#[tokio::test]
async fn binary_body_template_validation_redaction_postman_and_curl() {
    let temp = TempDir::new().unwrap();
    let payload_path = temp.path().join("secret-dir-file.bin");
    fs::write(&payload_path, b"\x00\x01\x02").unwrap();

    // Template resolution for path and content_type.
    let mut req = Request::new("Bin Tpl", HttpMethod::Post, "http://127.0.0.1:8080/upload");
    req.body = RequestBody::Binary {
        path: "{{dir}}/secret-dir-file.bin".to_string(),
        content_type: Some("{{mime}}".to_string()),
    };
    let collection = Collection::new("C");
    let mut scope = VariableScope::new();
    let missing_err = prepare_request(&req, &collection, &[], &scope).unwrap_err();
    assert_eq!(missing_err.kind, ErrorKind::MissingVariable);
    let missing = missing_variables_from_error(&missing_err);
    assert!(missing.iter().any(|m| m.name == "dir"
        && m.location == VariableLocation::Body
        && m.field == "body.path"));
    assert!(missing.iter().any(|m| m.name == "mime"
        && m.location == VariableLocation::Body
        && m.field == "body.content_type"));

    scope.set_environment("dir", temp.path().to_string_lossy().as_ref());
    scope.set_environment("mime", "application/pdf");
    let prepared = prepare_request(&req, &collection, &[], &scope).expect("resolve binary");
    assert!(prepared
        .headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/pdf"));

    // Empty path rejected at prepare time; missing file rejected at send time.
    let mut empty_req = Request::new("Empty", HttpMethod::Post, "http://127.0.0.1:8080/upload");
    empty_req.body = RequestBody::Binary {
        path: "   ".to_string(),
        content_type: None,
    };
    assert_eq!(
        prepare_request(&empty_req, &collection, &[], &VariableScope::new())
            .unwrap_err()
            .kind,
        ErrorKind::Input
    );

    let mut missing_file_req =
        Request::new("Missing", HttpMethod::Post, "http://127.0.0.1:8080/upload");
    missing_file_req.body = RequestBody::Binary {
        path: temp
            .path()
            .join("does-not-exist.bin")
            .to_string_lossy()
            .into(),
        content_type: None,
    };
    let io_err = send_request(
        &missing_file_req,
        &collection,
        &[],
        &VariableScope::new(),
        &SendOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(io_err.path.is_some());

    // Postman export/import roundtrip.
    let mut export_col = Collection::new("Binary Postman");
    let mut bin_req = Request::new("Upload", HttpMethod::Post, "http://127.0.0.1/bin");
    bin_req.body = RequestBody::Binary {
        path: "/tmp/archive.zip".to_string(),
        content_type: Some("application/zip".to_string()),
    };
    export_col.items.push(Item::Request(bin_req.clone()));
    let postman_json = export_collection_json(&export_col).expect("export postman");
    let imported = import_collection_json(&postman_json).expect("import postman");
    assert!(
        imported.warnings.is_empty(),
        "binary postman roundtrip warnings: {:?}",
        imported.warnings
    );
    let Item::Request(reimported) = &imported.collection.items[0] else {
        panic!("expected request");
    };
    assert_eq!(reimported.body, bin_req.body);

    // Standard Postman v2.1 `mode: "file"` import without Kitepost custom fields.
    let raw_postman = json!({
        "info": {
            "name": "Postman File",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{
            "name": "Send Bin",
            "request": {
                "method": "PUT",
                "url": "https://example.com/bin",
                "body": {
                    "mode": "file",
                    "file": { "src": "/data/payload.bin" }
                }
            }
        }]
    });
    let imported_std = import_collection_json(&raw_postman.to_string()).expect("import std file");
    assert!(
        imported_std.warnings.is_empty(),
        "{:?}",
        imported_std.warnings
    );
    let Item::Request(std_req) = &imported_std.collection.items[0] else {
        panic!("expected request");
    };
    assert_eq!(
        std_req.body,
        RequestBody::Binary {
            path: "/data/payload.bin".to_string(),
            content_type: None,
        }
    );

    // cURL export includes --data-binary and Content-Type.
    let curl = export_curl(&bin_req);
    assert!(curl.contains("--data-binary"), "{curl}");
    assert!(curl.contains("@/tmp/archive.zip"), "{curl}");
    assert!(curl.contains("Content-Type: application/zip"), "{curl}");

    // Redaction scrubs registered secrets in path/content_type.
    let mut secret_bin = bin_req.clone();
    secret_bin.body = RequestBody::Binary {
        path: "/Users/SECRET_USER_XYZ/data.bin".to_string(),
        content_type: Some("application/x-SECRET_USER_XYZ".to_string()),
    };
    let mut redactor = Redactor::new();
    redactor.register_secret("SECRET_USER_XYZ");
    let sanitized = redact_request_snapshot(&secret_bin, &redactor);
    assert_eq!(
        sanitized.body,
        RequestBody::Binary {
            path: format!("/Users/{REDACTED_PLACEHOLDER}/data.bin"),
            content_type: Some(format!("application/x-{REDACTED_PLACEHOLDER}")),
        }
    );
}

// ---------------------------------------------------------------------------
// 2. Settings / HttpOptions Unknown-Field Whitelist & Legacy Compat (R10/R11)
// ---------------------------------------------------------------------------

#[test]
fn settings_and_http_options_whitelist_and_legacy_workspace_compat() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();

    // Legacy workspace JSON (pre-T1 schema) loads with zero warnings.
    fs::create_dir_all(root.join("collections")).unwrap();
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::create_dir_all(root.join("history")).unwrap();
    fs::write(
        root.join("settings.json"),
        r#"{"active_environment_id":null,"default_timeout_ms":4500}"#,
    )
    .unwrap();
    let legacy_col_id = uuid::Uuid::new_v4();
    let legacy_req_id = uuid::Uuid::new_v4();
    let legacy_col = json!({
        "id": legacy_col_id,
        "name": "Legacy",
        "variables": [],
        "auth": { "type": "inherit" },
        "scripts": { "events": [] },
        "items": [{
            "type": "request",
            "id": legacy_req_id,
            "name": "Old Request",
            "method": "GET",
            "url": "http://127.0.0.1/old",
            "query": [],
            "headers": [],
            "body": { "type": "none" },
            "auth": { "type": "inherit" },
            "scripts": { "events": [] }
        }]
    });
    fs::write(
        root.join("collections")
            .join(format!("{legacy_col_id}.json")),
        legacy_col.to_string(),
    )
    .unwrap();

    let mut ws = Workspace::open(root).expect("open legacy workspace");
    assert!(
        ws.warnings().is_empty(),
        "legacy warnings: {:?}",
        ws.warnings()
    );
    let eff = ws.settings().effective_http_options();
    assert!(eff.follow_redirects);
    assert_eq!(eff.max_redirects, 10);
    assert!(eff.verify_tls);
    assert_eq!(eff.proxy.mode, ProxyMode::System);
    assert!(eff.auto_send_cookies);
    assert!(eff.auto_store_cookies);

    // Save full new Settings and Request (Binary + HttpOptions + Proxy) and reopen with zero warnings.
    ws.save_settings(Settings {
        active_environment_id: None,
        default_timeout_ms: Some(5000),
        follow_redirects: Some(false),
        max_redirects: Some(5),
        verify_tls: Some(false),
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some("socks5://127.0.0.1:1080".to_string()),
            username: Some("proxyuser".to_string()),
            password: Some("PROXY_SETTINGS_SECRET_99".to_string()),
            no_proxy: Some("localhost,127.0.0.1".to_string()),
        }),
        auto_send_cookies: Some(true),
        auto_store_cookies: Some(false),
        persist_cookies: Some(true),
    })
    .expect("save extended settings");

    let mut col = Collection::new("Extended");
    let mut req = Request::new("Binary+Opts", HttpMethod::Post, "https://127.0.0.1/x");
    req.body = RequestBody::Binary {
        path: "/tmp/file.bin".to_string(),
        content_type: Some("application/octet-stream".to_string()),
    };
    req.http_options = Some(HttpOptions {
        follow_redirects: Some(true),
        max_redirects: Some(3),
        verify_tls: Some(true),
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Direct,
            ..Default::default()
        }),
        auto_send_cookies: Some(false),
        auto_store_cookies: Some(true),
    });
    col.items.push(Item::Request(req));
    ws.save_collection(col).expect("save extended collection");

    let reopened = Workspace::open(root).expect("reopen extended workspace");
    assert!(
        reopened.warnings().is_empty(),
        "extended schema warnings: {:?}",
        reopened.warnings()
    );
    assert!(reopened
        .redactor()
        .contains_secret("PROXY_SETTINGS_SECRET_99"));

    // Unknown field inside nested proxy / http_options is still reported.
    let mut raw_settings: Value =
        serde_json::from_str(&fs::read_to_string(root.join("settings.json")).unwrap()).unwrap();
    raw_settings["proxy"]["unexpected_proxy_key"] = json!(true);
    fs::write(root.join("settings.json"), raw_settings.to_string()).unwrap();
    let warned = Workspace::open(root).expect("open with unknown field");
    assert!(
        warned
            .warnings()
            .iter()
            .any(|w| w.path == "proxy.unexpected_proxy_key"),
        "expected warning for proxy.unexpected_proxy_key, got {:?}",
        warned.warnings()
    );
}

// ---------------------------------------------------------------------------
// 3. Redirects & SentRequestSummary (R7, R10)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn redirects_follow_disable_max_limit_and_sent_request_summary() {
    let server = LoopbackServer::http().await;
    let collection = Collection::new("Redirect Col");

    // 1. Default: follows 3 redirects to /final -> 200 OK, final URL captured in sent_request.
    let req = Request::new("Follow", HttpMethod::Get, server.url("/redirect/3"));
    let result = execute_single_request(&collection, None, &req, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Passed);
    assert_eq!(result.http_status, Some(200));
    assert_eq!(result.response.as_ref().unwrap().text(), "arrived");
    let sent = result.sent_request.as_ref().expect("sent_request present");
    assert_eq!(sent.method, HttpMethod::Get);
    assert!(sent.url.ends_with("/final"), "final url: {}", sent.url);
    assert!(sent.follow_redirects);
    assert!(!sent.tls_verification_skipped);

    // 2. Per-request override follow_redirects = false returns 302 with Location header.
    let mut no_follow = Request::new("NoFollow", HttpMethod::Get, server.url("/redirect/3"));
    no_follow.http_options = Some(HttpOptions {
        follow_redirects: Some(false),
        ..Default::default()
    });
    let result =
        execute_single_request(&collection, None, &no_follow, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Passed);
    assert_eq!(result.http_status, Some(302));
    assert_eq!(
        result.response.as_ref().unwrap().header("location"),
        Some("/redirect/2")
    );
    let sent = result.sent_request.as_ref().expect("sent_request");
    assert!(!sent.follow_redirects);
    assert!(sent.url.ends_with("/redirect/3"));

    // 3. max_redirects exceeded fails with ErrorKind::Http.
    let mut limited = Request::new("Limited", HttpMethod::Get, server.url("/redirect/3"));
    limited.http_options = Some(HttpOptions {
        follow_redirects: Some(true),
        max_redirects: Some(1),
        ..Default::default()
    });
    let result =
        execute_single_request(&collection, None, &limited, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Failed);
    assert_eq!(result.error.as_ref().unwrap().kind, ErrorKind::Http);
}

// ---------------------------------------------------------------------------
// 4. TLS Certificate Verification & Precedence (R10)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tls_verification_strict_by_default_and_per_request_override() {
    let server = LoopbackServer::https(self_signed_acceptor()).await;
    let collection = Collection::new("TLS Col");

    // 1. Default strict verification rejects self-signed cert with ErrorKind::Tls.
    let req = Request::new("Strict", HttpMethod::Get, server.https_url("/final"));
    let result = execute_single_request(&collection, None, &req, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Failed);
    assert_eq!(result.error.as_ref().unwrap().kind, ErrorKind::Tls);
    assert!(
        !result
            .sent_request
            .as_ref()
            .unwrap()
            .tls_verification_skipped
    );

    // 2. Per-request verify_tls = false succeeds and marks tls_verification_skipped = true.
    let mut insecure_req = req.clone();
    insecure_req.http_options = Some(HttpOptions {
        verify_tls: Some(false),
        ..Default::default()
    });
    let result = execute_single_request(
        &collection,
        None,
        &insecure_req,
        &RunConfig::default(),
        None,
    )
    .await;
    assert_eq!(result.status, RequestStatus::Passed, "{:?}", result.error);
    assert_eq!(result.http_status, Some(200));
    assert_eq!(result.response.as_ref().unwrap().text(), "arrived");
    assert!(
        result
            .sent_request
            .as_ref()
            .unwrap()
            .tls_verification_skipped
    );

    // 3. Precedence: workspace verify_tls = false overridden by request verify_tls = true fails.
    let settings = Settings {
        verify_tls: Some(false),
        ..Settings::default()
    };
    let config = RunConfig::default().with_settings(&settings);
    let mut strict_override = req.clone();
    strict_override.http_options = Some(HttpOptions {
        verify_tls: Some(true),
        ..Default::default()
    });
    let result = execute_single_request(&collection, None, &strict_override, &config, None).await;
    assert_eq!(result.status, RequestStatus::Failed);
    assert_eq!(result.error.as_ref().unwrap().kind, ErrorKind::Tls);
}

// ---------------------------------------------------------------------------
// 5. Proxy: HTTP Custom Proxy with Auth, no_proxy, SOCKS5 & Redaction (R10/R14)
// ---------------------------------------------------------------------------

struct MockHttpProxy {
    addr: SocketAddr,
    seen_auth: Arc<Mutex<Vec<Option<String>>>>,
    seen_targets: Arc<Mutex<Vec<String>>>,
    handle: JoinHandle<()>,
}

impl MockHttpProxy {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind proxy");
        let addr = listener.local_addr().expect("proxy addr");
        let seen_auth = Arc::new(Mutex::new(Vec::new()));
        let seen_targets = Arc::new(Mutex::new(Vec::new()));
        let auth_clone = seen_auth.clone();
        let targets_clone = seen_targets.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let seen_auth = auth_clone.clone();
                let seen_targets = targets_clone.clone();
                tokio::spawn(async move {
                    if let Ok(Some((_method, target, headers, _body))) =
                        read_http_request(&mut stream).await
                    {
                        let proxy_auth = headers
                            .iter()
                            .find(|(k, _)| k == "proxy-authorization")
                            .map(|(_, v)| v.clone());
                        seen_auth.lock().unwrap().push(proxy_auth);
                        seen_targets.lock().unwrap().push(target.clone());
                        let body = json!({ "proxied": true, "target": target }).to_string();
                        let _ = write_http_response(
                            &mut stream,
                            "HTTP/1.1 200 OK",
                            &[("Content-Type".to_string(), "application/json".to_string())],
                            body.as_bytes(),
                        )
                        .await;
                    }
                });
            }
        });
        Self {
            addr,
            seen_auth,
            seen_targets,
            handle,
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for MockHttpProxy {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

#[tokio::test]
async fn custom_http_proxy_with_auth_no_proxy_and_password_redaction() {
    let proxy = MockHttpProxy::start().await;
    let direct_target = LoopbackServer::http().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let proxy_secret = "PROXY_PASS_SUPER_SECRET_777";
    let settings = Settings {
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some(proxy.url()),
            username: Some("alice".to_string()),
            password: Some(proxy_secret.to_string()),
            no_proxy: None,
        }),
        ..Settings::default()
    };
    workspace.save_settings(settings.clone()).unwrap();

    // 1. Send through authenticated HTTP proxy.
    let mut col = Collection::new("Proxy Col");
    let req = Request::new("Via Proxy", HttpMethod::Get, "http://example.invalid/hello");
    col.items.push(Item::Request(req.clone()));
    workspace.save_collection(col.clone()).unwrap();

    let config = RunConfig::default().with_settings(&settings);
    let plan = plan_run(&col, None, None, config).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1, "{:?}", report.requests[0].error);
    let resp_json: Value = report.requests[0]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(resp_json["proxied"], true);

    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("alice:{proxy_secret}"))
    );
    assert_eq!(
        proxy.seen_auth.lock().unwrap().as_slice(),
        &[Some(expected_auth)]
    );

    // Verify proxy password never leaks in history, text report, JSON report, or sent_request.
    record_run_history(&mut workspace, &report).unwrap();
    let text_report = render(&report, ReportFormat::Text).unwrap();
    let json_report = render(&report, ReportFormat::Json).unwrap();
    assert!(!text_report.contains(proxy_secret));
    assert!(!json_report.contains(proxy_secret));
    for entry in fs::read_dir(temp.path().join("history")).unwrap() {
        let raw = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!raw.contains(proxy_secret), "leaked in history: {raw}");
    }

    // 2. no_proxy bypasses the proxy and hits direct_target directly.
    let before_proxy_hits = proxy.seen_targets.lock().unwrap().len();
    let mut bypass_req = Request::new("Bypass", HttpMethod::Get, direct_target.url("/final"));
    bypass_req.http_options = Some(HttpOptions {
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some(proxy.url()),
            username: Some("alice".to_string()),
            password: Some(proxy_secret.to_string()),
            no_proxy: Some("127.0.0.1".to_string()),
        }),
        ..Default::default()
    });
    let result = execute_single_request(&col, None, &bypass_req, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Passed, "{:?}", result.error);
    assert_eq!(result.response.as_ref().unwrap().text(), "arrived");
    assert_eq!(
        proxy.seen_targets.lock().unwrap().len(),
        before_proxy_hits,
        "no_proxy should bypass proxy"
    );
    assert_eq!(direct_target.hits(), 1);

    // 3. Proxy failure error must NEVER leak inline password.
    let closed = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let inline_secret = "INLINE_PROXY_PASSWORD_888";
    let mut fail_req = Request::new("Broken Proxy", HttpMethod::Get, "http://example.invalid/");
    fail_req.http_options = Some(HttpOptions {
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some(format!("http://bob:{inline_secret}@{closed_addr}")),
            ..Default::default()
        }),
        ..Default::default()
    });
    let failed = execute_single_request(&col, None, &fail_req, &RunConfig::default(), None).await;
    assert_eq!(failed.status, RequestStatus::Failed);
    let err_json = serde_json::to_string(&failed.error).unwrap();
    assert!(
        !err_json.contains(inline_secret),
        "inline proxy password leaked in error: {err_json}"
    );
}

#[tokio::test]
async fn custom_socks5_proxy_end_to_end_and_proxy_validation() {
    // Validation checks for bad proxy configs (and no inline password leak).
    let missing_url = ProxyConfig {
        mode: ProxyMode::Custom,
        url: None,
        ..Default::default()
    };
    assert_eq!(
        validate_proxy_config(&missing_url).unwrap_err().kind,
        ErrorKind::Input
    );

    let bad_scheme = ProxyConfig {
        mode: ProxyMode::Custom,
        url: Some("ftp://user:FTP_SECRET_111@127.0.0.1:21".to_string()),
        ..Default::default()
    };
    let err = validate_proxy_config(&bad_scheme).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    assert!(!err.message.contains("FTP_SECRET_111"));

    // Spin up a minimal RFC 1928 SOCKS5 no-auth loopback proxy that tunnels to our HTTP server.
    let target_server = LoopbackServer::http().await;
    let socks_listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind socks5");
    let socks_addr = socks_listener.local_addr().unwrap();
    let socks_hits = Arc::new(AtomicUsize::new(0));
    let socks_hits_clone = socks_hits.clone();
    let socks_handle = tokio::spawn(async move {
        if let Ok((mut client, _)) = socks_listener.accept().await {
            socks_hits_clone.fetch_add(1, Ordering::SeqCst);
            // Greeting: VER=5, NMETHODS, METHODS...
            let mut hdr = [0u8; 2];
            if client.read_exact(&mut hdr).await.is_err() || hdr[0] != 5 {
                return;
            }
            let mut methods = vec![0u8; hdr[1] as usize];
            if client.read_exact(&mut methods).await.is_err() {
                return;
            }
            // Reply: VER=5, METHOD=0 (no auth)
            if client.write_all(&[5, 0]).await.is_err() {
                return;
            }
            // Request: VER=5, CMD=1 (CONNECT), RSV=0, ATYP
            let mut req_hdr = [0u8; 4];
            if client.read_exact(&mut req_hdr).await.is_err() || req_hdr[1] != 1 {
                return;
            }
            let dest: SocketAddr = match req_hdr[3] {
                1 => {
                    let mut ip = [0u8; 4];
                    let mut port = [0u8; 2];
                    if client.read_exact(&mut ip).await.is_err()
                        || client.read_exact(&mut port).await.is_err()
                    {
                        return;
                    }
                    SocketAddr::from((ip, u16::from_be_bytes(port)))
                }
                _ => return,
            };
            let Ok(mut upstream) = tokio::net::TcpStream::connect(dest).await else {
                return;
            };
            // Reply: succeeded, BND 127.0.0.1:0
            let _ = client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await;
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        }
    });

    let mut req = Request::new("SOCKS5", HttpMethod::Get, target_server.url("/final"));
    req.http_options = Some(HttpOptions {
        proxy: Some(ProxyConfig {
            mode: ProxyMode::Custom,
            url: Some(format!("socks5://{socks_addr}")),
            ..Default::default()
        }),
        ..Default::default()
    });
    let col = Collection::new("SOCKS5 Col");
    let result = execute_single_request(&col, None, &req, &RunConfig::default(), None).await;
    socks_handle.abort();

    assert_eq!(result.status, RequestStatus::Passed, "{:?}", result.error);
    assert_eq!(result.response.as_ref().unwrap().text(), "arrived");
    assert_eq!(socks_hits.load(Ordering::SeqCst), 1);
    assert_eq!(target_server.hits(), 1);
}

// ---------------------------------------------------------------------------
// 6. RFC 6265 Cookie Jar Parsing, Matching, Auto Send/Store & Persistence (R11)
// ---------------------------------------------------------------------------

#[test]
fn cookie_parsing_rfc6265_matching_crud_and_persistence() {
    // HTTP date parsing (RFC 1123, RFC 850, asctime).
    assert_eq!(
        parse_http_date_ms("Wed, 21 Oct 2015 07:28:00 GMT"),
        Some(1_445_412_480_000)
    );
    assert!(parse_http_date_ms("Sunday, 06-Nov-94 08:49:37 GMT").is_some());
    assert!(parse_http_date_ms("Sun Nov  6 08:49:37 1994").is_some());

    let now = 1_700_000_000_000u64;
    let parsed = parse_set_cookie_at(
        "sid=abc123; Domain=.Example.COM; Path=/api; Max-Age=60; Expires=Wed, 21 Oct 2015 07:28:00 GMT; HttpOnly; Secure; SameSite=strict",
        now,
    )
    .expect("parse set-cookie");
    assert_eq!(parsed.name, "sid");
    assert_eq!(parsed.value, "abc123");
    assert_eq!(parsed.domain.as_deref(), Some("example.com"));
    assert_eq!(parsed.path.as_deref(), Some("/api"));
    // Max-Age takes precedence over Expires.
    assert_eq!(parsed.expires_at_ms, Some(now + 60_000));
    assert!(parsed.http_only);
    assert!(parsed.secure);
    assert_eq!(parsed.same_site.as_deref(), Some("Strict"));

    // Domain and path boundary rules.
    assert!(domain_matches("api.example.com", "example.com"));
    assert!(!domain_matches("notexample.com", "example.com"));
    assert!(!domain_matches("127.0.0.1", "0.0.1"));
    assert!(domain_matches("127.0.0.1", "127.0.0.1"));

    assert!(path_matches("/api/v1", "/api"));
    assert!(!path_matches("/apiv1", "/api"));
    assert!(path_matches("/api", "/api"));

    let mut jar = CookieJar::new();
    // Cross-domain cookie rejected.
    jar.store_from_headers_at(
        "https://app.example.com/v1/login",
        &[
            (
                "Set-Cookie".into(),
                "evil=1; Domain=other.com; Path=/".into(),
            ),
            (
                "Set-Cookie".into(),
                "shared=dom; Domain=example.com; Path=/".into(),
            ),
            ("Set-Cookie".into(), "hostonly=only; Path=/v1".into()),
            ("Set-Cookie".into(), "sec=https_only; Path=/; Secure".into()),
        ],
        now,
    );
    assert_eq!(jar.len(), 3);

    // HTTPS matching orders longer path first.
    let hdr = jar
        .cookie_header_for_url_at("https://app.example.com/v1/profile", None, now)
        .unwrap();
    assert!(
        hdr.starts_with("hostonly=only; "),
        "longest path first: {hdr}"
    );
    assert!(hdr.contains("shared=dom"));
    assert!(hdr.contains("sec=https_only"));

    // HTTP does NOT send Secure cookie; subdomain does NOT receive host-only cookie.
    let http_hdr = jar
        .cookie_header_for_url_at("http://sub.example.com/v1/profile", None, now)
        .unwrap();
    assert_eq!(http_hdr, "shared=dom");

    // Manual Cookie header takes precedence on name collision while merging others.
    let merged = jar
        .cookie_header_for_url_at(
            "https://app.example.com/v1/profile",
            Some("shared=manual_override; extra=1"),
            now,
        )
        .unwrap();
    assert!(merged.contains("shared=manual_override"));
    assert!(!merged.contains("shared=dom"));
    assert!(merged.contains("extra=1"));
    assert!(merged.contains("hostonly=only"));

    // CRUD: upsert, delete, clear_domain, clear.
    assert!(jar.delete("app.example.com", "/v1", "hostonly"));
    assert_eq!(jar.len(), 2);
    assert_eq!(jar.clear_domain("app.example.com"), 1);
    assert_eq!(jar.len(), 1);
    assert_eq!(jar.clear(), 1);
    assert!(jar.is_empty());

    // Optional cookies.json atomic persistence.
    let temp = TempDir::new().unwrap();
    let mut ws = Workspace::open(temp.path()).unwrap();
    ws.cookies_mut().upsert(StoredCookie {
        name: "sid".to_string(),
        value: "PERSISTED_COOKIE_SECRET".to_string(),
        domain: "127.0.0.1".to_string(),
        host_only: true,
        path: "/".to_string(),
        expires_at_ms: None,
        http_only: true,
        secure: false,
        same_site: Some("Lax".to_string()),
    });
    // Default persist_cookies = None -> cookies.json MUST NOT be created.
    ws.persist_cookies_if_enabled().unwrap();
    assert!(!ws.cookies_path().exists());

    // Enable persist_cookies -> cookies.json atomically written & reloaded on open.
    ws.save_settings(Settings {
        persist_cookies: Some(true),
        ..Settings::default()
    })
    .unwrap();
    ws.persist_cookies_if_enabled().unwrap();
    assert!(ws.cookies_path().is_file());
    for entry in fs::read_dir(temp.path()).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(!name.starts_with(".tmp-"), "temp file leaked: {name}");
    }

    let reopened = Workspace::open(temp.path()).unwrap();
    assert_eq!(reopened.cookies().len(), 1);
    assert_eq!(reopened.cookies().list()[0].name, "sid");
    assert!(reopened
        .redactor()
        .contains_secret("PERSISTED_COOKIE_SECRET"));
}

#[tokio::test]
async fn cookie_jar_batch_session_single_request_controls_and_redaction() {
    let server = LoopbackServer::http().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let mut col = Collection::new("Cookie Flow");
    let login = Request::new("Login", HttpMethod::Post, server.url("/login"));
    let me = Request::new("Me", HttpMethod::Get, server.url("/me"));
    let mut me_no_cookie = Request::new("Me No Cookie", HttpMethod::Get, server.url("/me"));
    me_no_cookie.http_options = Some(HttpOptions {
        auto_send_cookies: Some(false),
        ..Default::default()
    });
    let logout = Request::new("Logout", HttpMethod::Post, server.url("/logout"));
    let after_logout = Request::new("After Logout", HttpMethod::Get, server.url("/me"));

    col.items = vec![
        Item::Request(login.clone()),
        Item::Request(me.clone()),
        Item::Request(me_no_cookie),
        Item::Request(logout),
        Item::Request(after_logout),
    ];
    workspace.save_collection(col.clone()).unwrap();

    let plan = plan_run(&col, None, None, RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 5);

    // Response Set-Cookie headers parse cleanly for R7 response tab.
    let parsed_cookies =
        parse_set_cookie_headers(&report.requests[0].response.as_ref().unwrap().headers);
    assert_eq!(parsed_cookies.len(), 2);
    assert_eq!(parsed_cookies[0].name, "sid");
    assert!(parsed_cookies[0].http_only);

    // Request 2 automatically carried `sid=COOKIE_SECRET_987654` and `prefs=compact`.
    let me_body: Value = report.requests[1]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    let sent_cookie_str = me_body["cookie"].as_str().unwrap_or("");
    assert!(
        sent_cookie_str.contains("sid=COOKIE_SECRET_987654"),
        "{me_body}"
    );
    assert!(sent_cookie_str.contains("prefs=compact"), "{me_body}");

    // SentRequestSummary for Request 2 redacted the sensitive cookie value!
    let me_sent = report.requests[1].sent_request.as_ref().unwrap();
    let summary_cookie = me_sent
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    assert!(
        !summary_cookie.contains("COOKIE_SECRET_987654"),
        "cookie leaked in sent_request: {summary_cookie}"
    );
    assert!(
        summary_cookie.contains(REDACTED_PLACEHOLDER),
        "{summary_cookie}"
    );

    // Request 3 had auto_send_cookies = false -> no Cookie header sent.
    let no_cookie_body: Value = report.requests[2]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert!(no_cookie_body["cookie"].is_null(), "{no_cookie_body}");

    // Request 4 cleared `sid` via Max-Age=0 -> Request 5 only sends `prefs=compact`.
    let after_logout_body: Value = report.requests[4]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(after_logout_body["cookie"].as_str(), Some("prefs=compact"));

    // Sensitive cookie value never appears in history or reports.
    record_run_history(&mut workspace, &report).unwrap();
    let json_report = render(&report, ReportFormat::Json).unwrap();
    let text_report = render(&report, ReportFormat::Text).unwrap();
    assert!(!json_report.contains("COOKIE_SECRET_987654"));
    assert!(!text_report.contains("COOKIE_SECRET_987654"));
    for entry in fs::read_dir(temp.path().join("history")).unwrap() {
        let raw = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(
            !raw.contains("COOKIE_SECRET_987654"),
            "cookie leaked in history: {raw}"
        );
    }

    // Single-request with caller-managed CookieJar and auto_store_cookies = false.
    let mut jar = CookieJar::new();
    let mut login_no_store = login.clone();
    login_no_store.http_options = Some(HttpOptions {
        auto_store_cookies: Some(false),
        ..Default::default()
    });
    execute_single_request_with_cookies(
        &col,
        None,
        &login_no_store,
        &RunConfig::default(),
        Some(&mut jar),
        None,
    )
    .await;
    assert!(
        jar.is_empty(),
        "auto_store_cookies=false must not store cookies"
    );

    execute_single_request_with_cookies(
        &col,
        None,
        &login,
        &RunConfig::default(),
        Some(&mut jar),
        None,
    )
    .await;
    assert_eq!(jar.len(), 2);
}

// ---------------------------------------------------------------------------
// 7. SentRequestSummary Redaction & CI JSON Report Compatibility (R7, R14)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sent_request_summary_redacts_auth_and_is_excluded_from_ci_json_report() {
    let server = LoopbackServer::http().await;
    let mut env = Environment::new("Dev");
    env.variables
        .push(Variable::new("apiSecret", "ENV_SECRET_4242").secret());

    let mut col = Collection::new("SentSummary");
    let mut req = Request::new("AuthReq", HttpMethod::Post, server.url("/me"));
    req.auth = Auth::Basic {
        username: "admin".to_string(),
        password: "BASIC_LITERAL_PASS_555".to_string(),
    };
    req.headers = vec![
        Param::new("X-Visible", "plain-ok"),
        Param::new("X-Env-Secret", "{{apiSecret}}"),
        Param::new("X-Param-Secret", "PARAM_SECRET_666").secret(),
    ];
    col.items.push(Item::Request(req));

    let plan = plan_run(&col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1);

    let sent = report.requests[0]
        .sent_request
        .as_ref()
        .expect("sent_request must be populated");
    let serialized_sent = serde_json::to_string(sent).unwrap();
    let basic_b64 =
        base64::engine::general_purpose::STANDARD.encode("admin:BASIC_LITERAL_PASS_555");
    for secret in [
        "ENV_SECRET_4242",
        "BASIC_LITERAL_PASS_555",
        basic_b64.as_str(),
        "PARAM_SECRET_666",
    ] {
        assert!(
            !serialized_sent.contains(secret),
            "secret {secret} leaked in sent_request: {serialized_sent}"
        );
    }
    assert!(serialized_sent.contains("plain-ok"));
    assert!(serialized_sent.contains("Basic ***REDACTED***"));

    // CI JSON report schema must NOT include `sent_request` or `cookie_jar`.
    let json_report = render(&report, ReportFormat::Json).unwrap();
    let parsed: Value = serde_json::from_str(&json_report).unwrap();
    assert!(parsed["requests"][0].get("sent_request").is_none());
    assert!(parsed.get("cookie_jar").is_none());
}

// ---------------------------------------------------------------------------
// 8. Rework Regressions: Redirect+CookieJar, Short/Structural Cookie Redaction,
//    and URL-Encoded Secret Query/ApiKey Redaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn redirect_cookie_jar_linkage_path_isolation_and_cross_origin_stripping() {
    let server = LoopbackServer::http().await;
    let other_server = LoopbackServer::http().await;
    let col = Collection::new("Redirect Cookie Flow");

    // 1. 302 login redirect sets `sid=REDIRECT_SESSION_8888`; redirected hop
    //    `/dashboard` immediately carries it and CookieJar retains it.
    let mut jar = CookieJar::new();
    let login_redirect = Request::new(
        "Login Redirect",
        HttpMethod::Post,
        server.url("/login-redirect"),
    );
    let result = execute_single_request_with_cookies(
        &col,
        None,
        &login_redirect,
        &RunConfig::default(),
        Some(&mut jar),
        None,
    )
    .await;
    assert_eq!(result.status, RequestStatus::Passed, "{:?}", result.error);
    assert_eq!(result.http_status, Some(200));
    let body: Value = result.response.as_ref().unwrap().json().unwrap();
    assert_eq!(body["method"], "GET");
    assert_eq!(body["path"], "/dashboard");
    assert_eq!(body["cookie"].as_str(), Some("sid=REDIRECT_SESSION_8888"));
    assert_eq!(jar.len(), 1);
    assert_eq!(jar.list()[0].name, "sid");
    assert_eq!(jar.list()[0].value, "REDIRECT_SESSION_8888");

    let sent = result.sent_request.as_ref().expect("sent_request");
    assert_eq!(sent.method, HttpMethod::Get);
    assert!(sent.url.ends_with("/dashboard"), "sent url: {}", sent.url);
    let sent_cookie = sent
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    assert_eq!(sent_cookie, format!("sid={REDACTED_PLACEHOLDER}"));

    // 2. Same-host cross-path redirect MUST NOT leak a `Path=/admin` cookie to `/public`.
    let mut path_jar = CookieJar::new();
    path_jar.upsert(StoredCookie {
        name: "admin_tok".to_string(),
        value: "ADMIN_ONLY_SECRET_111".to_string(),
        domain: "127.0.0.1".to_string(),
        host_only: true,
        path: "/admin".to_string(),
        expires_at_ms: None,
        http_only: true,
        secure: false,
        same_site: None,
    });
    path_jar.upsert(StoredCookie {
        name: "root_tok".to_string(),
        value: "ROOT_SHARED_SECRET_222".to_string(),
        domain: "127.0.0.1".to_string(),
        host_only: true,
        path: "/".to_string(),
        expires_at_ms: None,
        http_only: true,
        secure: false,
        same_site: None,
    });
    let admin_req = Request::new(
        "Admin Redirect",
        HttpMethod::Get,
        server.url("/admin/redirect-to-public"),
    );
    let result = execute_single_request_with_cookies(
        &col,
        None,
        &admin_req,
        &RunConfig::default(),
        Some(&mut path_jar),
        None,
    )
    .await;
    assert_eq!(result.status, RequestStatus::Passed, "{:?}", result.error);
    let body: Value = result.response.as_ref().unwrap().json().unwrap();
    assert_eq!(body["path"], "/public");
    let received_cookie = body["cookie"].as_str().unwrap_or("");
    assert!(
        received_cookie.contains("root_tok=ROOT_SHARED_SECRET_222"),
        "root cookie missing: {received_cookie}"
    );
    assert!(
        !received_cookie.contains("admin_tok"),
        "Path=/admin cookie leaked to /public: {received_cookie}"
    );

    // 3. 307 preserves POST method and body.
    let mut req_307 = Request::new("307 POST", HttpMethod::Post, server.url("/redirect-307"));
    req_307.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"keep":true}"#.to_string(),
    };
    let res_307 = execute_single_request(&col, None, &req_307, &RunConfig::default(), None).await;
    assert_eq!(res_307.status, RequestStatus::Passed);
    let body_307: Value = res_307.response.as_ref().unwrap().json().unwrap();
    assert_eq!(body_307["method"], "POST");
    assert_eq!(body_307["path"], "/echo-307");
    assert_eq!(body_307["body"], r#"{"keep":true}"#);

    // 4. Cross-origin redirect strips Authorization header.
    let mut cross_req = Request::new(
        "Cross Origin",
        HttpMethod::Get,
        server.url(&format!("/redirect-to?url={}", other_server.url("/landed"))),
    );
    cross_req.auth = Auth::Bearer {
        token: "CROSS_ORIGIN_SECRET_TOKEN_123".to_string(),
    };
    let res_cross =
        execute_single_request(&col, None, &cross_req, &RunConfig::default(), None).await;
    assert_eq!(res_cross.status, RequestStatus::Passed);
    let cross_body: Value = res_cross.response.as_ref().unwrap().json().unwrap();
    assert_eq!(cross_body["path"], "/landed");
    let has_auth = cross_body["headers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|pair| pair[0].as_str() == Some("authorization"));
    assert!(
        !has_auth,
        "Authorization leaked across origins: {cross_body}"
    );

    // 5. auto_store_cookies = false does not store or forward 302 Set-Cookie.
    let mut no_store_jar = CookieJar::new();
    let mut no_store_req = login_redirect.clone();
    no_store_req.http_options = Some(HttpOptions {
        auto_store_cookies: Some(false),
        ..Default::default()
    });
    let res_no_store = execute_single_request_with_cookies(
        &col,
        None,
        &no_store_req,
        &RunConfig::default(),
        Some(&mut no_store_jar),
        None,
    )
    .await;
    assert_eq!(res_no_store.status, RequestStatus::Passed);
    let body_ns: Value = res_no_store.response.as_ref().unwrap().json().unwrap();
    assert!(body_ns["cookie"].is_null(), "{body_ns}");
    assert!(no_store_jar.is_empty());
}

#[tokio::test]
async fn short_and_non_sensitive_cookies_redacted_structurally_without_corrupting_urls_or_history()
{
    let server = LoopbackServer::http().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let mut col = Collection::new("ShortCookie");
    let get_cookies = Request::new("Set Short", HttpMethod::Get, server.url("/short-cookies"));
    let profile_url = server.url("/v1/abc/profile");
    let profile = Request::new("Profile", HttpMethod::Get, profile_url.clone());
    col.items = vec![Item::Request(get_cookies), Item::Request(profile)];
    workspace.save_collection(col.clone()).unwrap();

    let plan = plan_run(&col, None, None, RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 2);

    // Server actually received all three cookies (`sid=1`, `sid2=abc`, `uid=u12345`).
    let profile_body: Value = report.requests[1]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    let received_cookie = profile_body["cookie"].as_str().unwrap_or("");
    assert!(received_cookie.contains("sid=1"), "{received_cookie}");
    assert!(received_cookie.contains("sid2=abc"), "{received_cookie}");
    assert!(received_cookie.contains("uid=u12345"), "{received_cookie}");

    // SentRequestSummary URL is completely uncorrupted (no `1` or `abc` mangled),
    // while Cookie header structurally redacts ALL cookie values including `uid=u12345`.
    let sent = report.requests[1].sent_request.as_ref().unwrap();
    assert_eq!(
        sent.url, profile_url,
        "short cookie corrupted sent_request.url"
    );
    let sent_cookie = sent
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    assert!(
        sent_cookie.contains(&format!("sid={REDACTED_PLACEHOLDER}")),
        "{sent_cookie}"
    );
    assert!(
        sent_cookie.contains(&format!("sid2={REDACTED_PLACEHOLDER}")),
        "{sent_cookie}"
    );
    assert!(
        sent_cookie.contains(&format!("uid={REDACTED_PLACEHOLDER}")),
        "{sent_cookie}"
    );
    assert!(!sent_cookie.contains("u12345"), "uid leaked: {sent_cookie}");
    assert!(!sent_cookie.contains("=abc"), "sid2 leaked: {sent_cookie}");
    assert!(!sent_cookie.contains("=1"), "sid leaked: {sent_cookie}");

    // History files and reports keep the real URL `/v1/abc/profile` uncorrupted.
    record_run_history(&mut workspace, &report).unwrap();
    let mut saw_profile_history = false;
    for entry in fs::read_dir(temp.path().join("history")).unwrap() {
        let raw = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!raw.contains("u12345"), "cookie leaked into history: {raw}");
        if raw.contains("/v1/abc/profile") {
            saw_profile_history = true;
            assert!(
                raw.contains(&profile_url),
                "history URL corrupted by short cookie: {raw}"
            );
        }
    }
    assert!(saw_profile_history, "expected profile history entry");

    let text_report = render(&report, ReportFormat::Text).unwrap();
    let json_report = render(&report, ReportFormat::Json).unwrap();
    assert!(text_report.contains("HTTP 200"), "{text_report}");
    assert!(!text_report.contains(REDACTED_PLACEHOLDER), "{text_report}");
    assert!(!json_report.contains(REDACTED_PLACEHOLDER), "{json_report}");
}

#[tokio::test]
async fn url_encoded_secret_query_params_and_query_apikey_are_redacted_in_summary_and_errors() {
    let server = LoopbackServer::http().await;
    let special_api_key = "ab+cd/ef=gh@ij kl";
    let special_query_param = "xy+zw/12=34@56 78";
    let special_env_var = "env+val/99=00@aa bb";

    let mut env = Environment::new("SpecialSecrets");
    env.variables
        .push(Variable::new("envSpecial", special_env_var).secret());

    let mut col = Collection::new("QuerySecretCol");
    let mut req = Request::new("Special Query", HttpMethod::Get, server.url("/check"));
    req.auth = Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key: "api_key".to_string(),
        value: special_api_key.to_string(),
    };
    req.query = vec![
        Param::new("plain", "hello+world"),
        Param::new("sig", special_query_param).secret(),
        Param::new("env_tok", "{{envSpecial}}"),
    ];
    col.items.push(Item::Request(req.clone()));

    // 1. Successful send: server receives the real encoded values, while
    //    sent_request.url redacts all three secrets without leaking encoded forms.
    let plan = plan_run(&col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1, "{:?}", report.requests[0].error);
    let body: Value = report.requests[0]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    let target = body["target"].as_str().unwrap_or("");
    assert!(
        target.contains("api_key=ab%2Bcd%2Fef%3Dgh%40ij+kl"),
        "{target}"
    );
    assert!(target.contains("sig=xy%2Bzw%2F12%3D34%4056+78"), "{target}");
    assert!(
        target.contains("env_tok=env%2Bval%2F99%3D00%40aa+bb"),
        "{target}"
    );

    let sent = report.requests[0].sent_request.as_ref().unwrap();
    for forbidden in [
        special_api_key,
        "ab%2Bcd",
        "ab+cd",
        special_query_param,
        "xy%2Bzw",
        "xy+zw",
        special_env_var,
        "env%2Bval",
        "env+val",
    ] {
        assert!(
            !sent.url.contains(forbidden),
            "forbidden fragment {forbidden:?} leaked in sent_request.url: {}",
            sent.url
        );
    }
    assert!(
        sent.url
            .contains(&format!("api_key={REDACTED_PLACEHOLDER}")),
        "{}",
        sent.url
    );
    assert!(
        sent.url.contains(&format!("sig={REDACTED_PLACEHOLDER}")),
        "{}",
        sent.url
    );
    assert!(
        sent.url
            .contains(&format!("env_tok={REDACTED_PLACEHOLDER}")),
        "{}",
        sent.url
    );
    assert!(sent.url.contains("plain=hello%2Bworld"), "{}", sent.url);

    // 2. Failed transport send (closed port): error message, sent_request.url
    //    and rendered reports must NEVER leak raw or URL-encoded secrets.
    let closed = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);

    let mut fail_col = Collection::new("FailQuerySecretCol");
    let mut fail_req = req.clone();
    fail_req.url = format!("http://{closed_addr}/unreachable");
    fail_col.items.push(Item::Request(fail_req));

    let fail_plan = plan_run(&fail_col, None, Some(&env), RunConfig::default()).unwrap();
    let fail_report = run_batch(&fail_plan, None).await;
    assert_eq!(fail_report.summary.failed, 1);

    let err_json = serde_json::to_string(&fail_report.requests[0].error).unwrap();
    let sent_fail_url = &fail_report.requests[0].sent_request.as_ref().unwrap().url;
    let text_report = render(&fail_report, ReportFormat::Text).unwrap();
    let json_report = render(&fail_report, ReportFormat::Json).unwrap();

    for surface in [&err_json, sent_fail_url, &text_report, &json_report] {
        for forbidden in [
            special_api_key,
            "ab%2Bcd",
            "ab+cd",
            special_query_param,
            "xy%2Bzw",
            "xy+zw",
            special_env_var,
            "env%2Bval",
            "env+val",
        ] {
            assert!(
                !surface.contains(forbidden),
                "forbidden fragment {forbidden:?} leaked in surface: {surface}"
            );
        }
    }
}

#[tokio::test]
async fn hash_and_control_char_secrets_never_truncate_and_batch_url_encoding_is_idempotent() {
    // 1. Direct Redactor checks: `#` and ASCII control characters MUST NOT
    //    truncate or strip into short prefixes, and repeated
    //    `register_url_encoded_variants_for_existing()` MUST be idempotent.
    let mut redactor = Redactor::new();
    redactor.register_value("P#ssw0rd!2027");
    redactor.register_value("p#ssword123");
    redactor.register_value("1#abcdef0123");
    redactor.register_value("a\tb\nc\rd12345");
    redactor.register_value("abc+def/ghi=");
    redactor.register_url_encoded_variants_for_existing();

    let snapshot_after_first = redactor.secrets().to_vec();
    for forbidden_short in ["P", "p", "1", "abcd12345"] {
        assert!(
            !snapshot_after_first.iter().any(|s| s == forbidden_short),
            "unexpected truncated/stripped secret {forbidden_short:?} in {snapshot_after_first:?}"
        );
    }
    assert_eq!(
        redactor.redact("http://127.0.0.1:8787/v1/Profile/path"),
        "http://127.0.0.1:8787/v1/Profile/path"
    );
    assert_eq!(redactor.redact("P#ssw0rd!2027"), REDACTED_PLACEHOLDER);
    assert_eq!(redactor.redact("P%23ssw0rd!2027"), REDACTED_PLACEHOLDER);
    assert_eq!(redactor.redact("1%23abcdef0123"), REDACTED_PLACEHOLDER);
    assert_eq!(redactor.redact("abc%2Bdef%2Fghi%3D"), REDACTED_PLACEHOLDER);

    for _ in 0..5 {
        redactor.register_url_encoded_variants_for_existing();
    }
    assert_eq!(
        redactor.secrets(),
        snapshot_after_first.as_slice(),
        "repeated register_url_encoded_variants_for_existing must be idempotent"
    );
    assert!(
        !redactor.secrets().iter().any(|s| s.contains("%25")),
        "multi-level re-encoding (%25) detected: {:?}",
        redactor.secrets()
    );

    // Merging an already-expanded redactor into another redactor must also stay
    // idempotent without producing `%25` variants.
    let mut merged = Redactor::new();
    merged.merge(&redactor);
    merged.register_url_encoded_variants_for_existing();
    assert_eq!(merged.secrets(), snapshot_after_first.as_slice());

    // 2. Full batch run with `#`-containing env secret, auth password, proxy
    //    password, and >=8-byte HttpOnly cookie (`1#session_token`), plus a
    //    `+`/`/`/`=` secret across multiple sequential requests.
    let server = LoopbackServer::http().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let mut env = Environment::new("HashSecrets");
    env.variables
        .push(Variable::new("hashPass", "p#ssword123").secret());
    env.variables
        .push(Variable::new("upperHash", "P#ssw0rd!2027").secret());
    env.variables
        .push(Variable::new("b64Key", "abc+def/ghi=").secret());

    let mut col = Collection::new("HashBatch");
    let cookie_req = Request::new("GetHashCookie", HttpMethod::Get, server.url("/hash-cookie"));
    let profile_url = server.url("/v1/Profile/1");
    let mut r1 = Request::new("Profile 1", HttpMethod::Get, profile_url.clone());
    r1.auth = Auth::Basic {
        username: "alice".to_string(),
        password: "P#ssw0rd!2027".to_string(),
    };
    let r2 = Request::new("Profile 2", HttpMethod::Get, profile_url.clone());
    let r3 = Request::new("Profile 3", HttpMethod::Get, profile_url.clone());
    col.items = vec![
        Item::Request(cookie_req),
        Item::Request(r1),
        Item::Request(r2),
        Item::Request(r3),
    ];
    workspace.save_collection(col.clone()).unwrap();

    let mut run_config = RunConfig::default();
    run_config.http_options.proxy = ProxyConfig {
        mode: ProxyMode::Direct,
        url: Some("http://user:1%23proxy_pass@127.0.0.1:8888".to_string()),
        username: None,
        password: Some("1#proxy_pass".to_string()),
        no_proxy: None,
    };

    let plan = plan_run(&col, None, Some(&env), run_config).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 4, "{:?}", report.requests);

    // Every profile request's sent_request.url must stay intact (not mangled by
    // `"p"`, `"P"`, or `"1"`), and the cookie header must redact `1#session_token`.
    for req_res in &report.requests[1..] {
        let sent = req_res.sent_request.as_ref().unwrap();
        assert_eq!(
            sent.url, profile_url,
            "hash secret corrupted sent_request.url: {}",
            sent.url
        );
        let sent_cookie = sent
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("");
        assert_eq!(sent_cookie, format!("sid={REDACTED_PLACEHOLDER}"));
    }

    // Batch redactor must not have truncated prefixes or `%25` double-encoding.
    for forbidden in ["p", "P", "1"] {
        assert!(
            !report.redactor.secrets().iter().any(|s| s == forbidden),
            "batch redactor registered truncated prefix {forbidden:?}: {:?}",
            report.redactor.secrets()
        );
    }
    assert!(
        !report.redactor.secrets().iter().any(|s| s.contains("%25")),
        "batch redactor bloated with %25 variants: {:?}",
        report.redactor.secrets()
    );

    // History files and reports keep real URLs intact and leak zero secrets.
    record_run_history(&mut workspace, &report).unwrap();
    let mut profile_history_count = 0usize;
    for entry in fs::read_dir(temp.path().join("history")).unwrap() {
        let raw = fs::read_to_string(entry.unwrap().path()).unwrap();
        for secret in [
            "p#ssword123",
            "P#ssw0rd!2027",
            "1#session_token",
            "1#proxy_pass",
            "abc+def/ghi=",
        ] {
            assert!(!raw.contains(secret), "secret {secret} leaked in history");
        }
        if raw.contains("/v1/Profile/1") {
            profile_history_count += 1;
            assert!(
                raw.contains(&profile_url),
                "history URL corrupted by hash secret: {raw}"
            );
        }
    }
    assert_eq!(profile_history_count, 3);

    let text_report = render(&report, ReportFormat::Text).unwrap();
    let json_report = render(&report, ReportFormat::Json).unwrap();
    assert!(text_report.contains("HTTP 200"), "{text_report}");
    assert!(!text_report.contains(REDACTED_PLACEHOLDER), "{text_report}");
    assert!(!json_report.contains(REDACTED_PLACEHOLDER), "{json_report}");
}

#[tokio::test]
async fn inline_url_query_secrets_with_plus_slash_equals_space_are_redacted_in_sent_request() {
    let server = LoopbackServer::http().await;
    let b64_tok = "abc+def/ghi=";
    let space_plus_tok = "ab+cd ef";

    let mut env = Environment::new("InlineQuerySecrets");
    env.variables
        .push(Variable::new("b64Tok", b64_tok).secret());
    env.variables
        .push(Variable::new("spacePlusTok", space_plus_tok).secret());

    let mut col = Collection::new("InlineQueryCol");
    // Inline query strings directly in `request.url` (empty `request.query`, so
    // `secret_query_keys` is empty).
    let req_b64 = Request::new(
        "Inline Base64",
        HttpMethod::Get,
        server.url("/check?tok={{b64Tok}}&plain=keep+me"),
    );
    let req_space_plus = Request::new(
        "Inline Space+Plus",
        HttpMethod::Get,
        server.url("/check?tok={{spacePlusTok}}&plain=a/b:c"),
    );
    // Redirect target with mixed percent-encoding (`+` and `=` encoded, `/` left raw).
    let req_mixed_redirect = Request::new(
        "Mixed Encoded Redirect",
        HttpMethod::Get,
        server.url(&format!(
            "/redirect-to?url={}",
            server.url("/check?tok=abc%2Bdef/ghi%3D&ok=1")
        )),
    );
    col.items = vec![
        Item::Request(req_b64),
        Item::Request(req_space_plus),
        Item::Request(req_mixed_redirect),
    ];

    let plan = plan_run(&col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 3, "{:?}", report.requests);

    // 1. Inline Base64 token: server received literal `abc+def/ghi=`, while
    //    sent_request.url completely redacts it and keeps `plain=keep+me`.
    let body_b64: Value = report.requests[0]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        body_b64["target"]
            .as_str()
            .unwrap_or("")
            .contains("tok=abc+def/ghi="),
        "{body_b64}"
    );
    let sent_b64 = report.requests[0].sent_request.as_ref().unwrap();
    for forbidden in [
        b64_tok,
        "abc+def",
        "abc%2Bdef",
        "def%2Fghi",
        "def/ghi",
        "ghi=",
        "ghi%3D",
    ] {
        assert!(
            !sent_b64.url.contains(forbidden),
            "forbidden fragment {forbidden:?} leaked in sent_request.url: {}",
            sent_b64.url
        );
    }
    assert!(
        sent_b64
            .url
            .contains(&format!("tok={REDACTED_PLACEHOLDER}")),
        "{}",
        sent_b64.url
    );
    assert!(sent_b64.url.contains("plain=keep+me"), "{}", sent_b64.url);

    // 2. Inline `ab+cd ef`: server received `ab+cd%20ef`, while
    //    sent_request.url completely redacts it and keeps `plain=a/b:c`.
    let body_sp: Value = report.requests[1]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        body_sp["target"]
            .as_str()
            .unwrap_or("")
            .contains("tok=ab+cd%20ef"),
        "{body_sp}"
    );
    let sent_sp = report.requests[1].sent_request.as_ref().unwrap();
    for forbidden in [space_plus_tok, "ab+cd", "ab%2Bcd", "cd%20ef", "cd+ef"] {
        assert!(
            !sent_sp.url.contains(forbidden),
            "forbidden fragment {forbidden:?} leaked in sent_request.url: {}",
            sent_sp.url
        );
    }
    assert!(
        sent_sp.url.contains(&format!("tok={REDACTED_PLACEHOLDER}")),
        "{}",
        sent_sp.url
    );
    assert!(sent_sp.url.contains("plain=a/b:c"), "{}", sent_sp.url);

    // 3. Mixed percent-encoded redirect target: redacted via pure percent-decode fallback.
    let sent_mixed = report.requests[2].sent_request.as_ref().unwrap();
    for forbidden in [
        b64_tok,
        "abc+def",
        "abc%2Bdef",
        "def%2Fghi",
        "def/ghi",
        "ghi=",
        "ghi%3D",
    ] {
        assert!(
            !sent_mixed.url.contains(forbidden),
            "forbidden fragment {forbidden:?} leaked in mixed redirect sent_request.url: {}",
            sent_mixed.url
        );
    }
    assert!(
        sent_mixed
            .url
            .contains(&format!("tok={REDACTED_PLACEHOLDER}")),
        "{}",
        sent_mixed.url
    );
    assert!(sent_mixed.url.contains("ok=1"), "{}", sent_mixed.url);

    // 4. Failed transport send with inline secrets: neither sent_request.url,
    //    error details, nor rendered reports leak any form.
    let closed = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);

    let mut fail_col = Collection::new("FailInlineQuery");
    fail_col.items.push(Item::Request(Request::new(
        "Fail Inline",
        HttpMethod::Get,
        format!("http://{closed_addr}/unreachable?tok={{{{b64Tok}}}}&sp={{{{spacePlusTok}}}}"),
    )));
    let fail_plan = plan_run(&fail_col, None, Some(&env), RunConfig::default()).unwrap();
    let fail_report = run_batch(&fail_plan, None).await;
    assert_eq!(fail_report.summary.failed, 1);

    let err_json = serde_json::to_string(&fail_report.requests[0].error).unwrap();
    let sent_fail_url = &fail_report.requests[0].sent_request.as_ref().unwrap().url;
    let text_report = render(&fail_report, ReportFormat::Text).unwrap();
    let json_report = render(&fail_report, ReportFormat::Json).unwrap();

    for surface in [&err_json, sent_fail_url, &text_report, &json_report] {
        for forbidden in [
            b64_tok,
            "abc+def",
            "abc%2Bdef",
            "def%2Fghi",
            "ghi%3D",
            space_plus_tok,
            "ab+cd",
            "ab%2Bcd",
            "cd%20ef",
            "cd+ef",
        ] {
            assert!(
                !surface.contains(forbidden),
                "forbidden fragment {forbidden:?} leaked in surface: {surface}"
            );
        }
    }
}
