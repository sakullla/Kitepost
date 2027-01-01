//! T2 integration tests: HTTP/HTTPS request construction, template resolution,
//! auth inheritance/override, timeout/cancellation and error classification.
//!
//! All tests talk exclusively to an in-process loopback server bound to
//! 127.0.0.1:0 (plain HTTP and self-signed/CA-signed TLS). No external network
//! access is performed.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

use kitepost_core::auth::resolve_auth;
use kitepost_core::http::{prepare_request, send_request, CancelToken, HttpResponse, SendOptions};
use kitepost_core::template::{
    missing_variables_from_error, resolve_str, TemplateFailure, VariableLocation, VariableScope,
};
use kitepost_core::{
    ApiKeyLocation, Auth, Collection, Environment, ErrorKind, Folder, FormPart, HttpMethod,
    KitepostError, Param, Request, RequestBody, Variable,
};

// ---------------------------------------------------------------------------
// Loopback test server
// ---------------------------------------------------------------------------

struct TestServer {
    addr: SocketAddr,
    received: Arc<Notify>,
    request_count: Arc<AtomicUsize>,
    handle: JoinHandle<()>,
}

impl TestServer {
    async fn http() -> Self {
        Self::start(None).await
    }

    async fn https(acceptor: TlsAcceptor) -> Self {
        Self::start(Some(Arc::new(acceptor))).await
    }

    async fn start(tls: Option<Arc<TlsAcceptor>>) -> Self {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("绑定本地回环端口失败");
        let addr = listener.local_addr().expect("获取本地地址失败");
        let received = Arc::new(Notify::new());
        let request_count = Arc::new(AtomicUsize::new(0));
        let received_clone = received.clone();
        let count_clone = request_count.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    break;
                };
                let received = received_clone.clone();
                let count = count_clone.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    match tls {
                        Some(acceptor) => {
                            if let Ok(tls_stream) = acceptor.accept(stream).await {
                                let _ = handle_http(tls_stream, received, count).await;
                            }
                        }
                        None => {
                            let _ = handle_http(stream, received, count).await;
                        }
                    }
                });
            }
        });
        Self {
            addr,
            received,
            request_count,
            handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    fn https_url(&self, path: &str) -> String {
        format!("https://{}{}", self.addr, path)
    }

    async fn wait_received(&self) {
        tokio::time::timeout(Duration::from_secs(3), self.received.notified())
            .await
            .expect("测试服务未在 3 秒内收到请求");
    }

    fn count(&self) -> usize {
        self.request_count.load(Ordering::SeqCst)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

async fn handle_http<S>(
    mut stream: S,
    received: Arc<Notify>,
    count: Arc<AtomicUsize>,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > 64 * 1024 {
            return Ok(());
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end - 4]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or("").to_string();
    let target = request_parts.next().unwrap_or("/").to_string();

    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    let content_length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);

    count.fetch_add(1, Ordering::SeqCst);
    received.notify_one();

    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target.clone(), String::new()),
    };

    let (status_line, response_headers, response_body) = if path == "/slow" {
        let delay = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("ms="))
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(1500);
        tokio::time::sleep(Duration::from_millis(delay)).await;
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![("Content-Type".to_string(), "text/plain".to_string())],
            "slow-done".to_string(),
        )
    } else if let Some(code_text) = path.strip_prefix("/status/") {
        let code = code_text.parse::<u16>().unwrap_or(200);
        let reason = match code {
            401 => "Unauthorized",
            500 => "Internal Server Error",
            _ => "OK",
        };
        (
            format!("HTTP/1.1 {code} {reason}"),
            vec![
                (
                    "Content-Type".to_string(),
                    "text/plain; charset=utf-8".to_string(),
                ),
                ("X-Dup".to_string(), "first".to_string()),
                ("X-Dup".to_string(), "second".to_string()),
            ],
            format!("status-{code}"),
        )
    } else {
        let echo = json!({
            "method": method,
            "target": target,
            "path": path,
            "query": query,
            "headers": headers,
            "body": String::from_utf8_lossy(&body),
        });
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![("Content-Type".to_string(), "application/json".to_string())],
            echo.to_string(),
        )
    };

    let body_bytes = if method == "HEAD" {
        Vec::new()
    } else {
        response_body.into_bytes()
    };
    let mut response = String::new();
    response.push_str(&status_line);
    response.push_str("\r\n");
    for (name, value) in &response_headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    response.push_str("Connection: close\r\n\r\n");

    stream.write_all(response.as_bytes()).await?;
    if !body_bytes.is_empty() {
        stream.write_all(&body_bytes).await?;
    }
    let _ = stream.shutdown().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// TLS fixtures
// ---------------------------------------------------------------------------

/// Return the ring crypto provider and install it as the process default.
///
/// Both `rustls` dev-dependency default features and reqwest's ring feature can
/// be enabled in tests, which makes rustls' automatic provider detection
/// ambiguous; installing ring explicitly keeps server and client aligned.
fn crypto_provider() -> Arc<tokio_rustls::rustls::crypto::CryptoProvider> {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    let provider = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider();
    INSTALL.call_once(|| {
        let _ = provider.clone().install_default();
    });
    Arc::new(provider)
}

/// Generate a test CA, a server certificate signed by it (valid for localhost
/// and 127.0.0.1) and a TLS acceptor. Returns the CA DER for client trust.
fn tls_acceptor_with_ca() -> (Vec<u8>, TlsAcceptor) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};

    let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA 参数");
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Kitepost Test CA");
    let ca_key = KeyPair::generate().expect("生成 CA 密钥");
    let ca = CertifiedIssuer::self_signed(ca_params, ca_key).expect("生成 CA 证书");
    let ca_der: Vec<u8> = ca.der().to_vec();

    let mut server_params =
        CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("服务器证书参数");
    server_params
        .distinguished_name
        .push(DnType::CommonName, "localhost");
    let server_key = KeyPair::generate().expect("生成服务器密钥");
    let server_cert = server_params
        .signed_by(&server_key, &ca)
        .expect("签发服务器证书");
    let server_cert_der: Vec<u8> = server_cert.der().to_vec();
    let server_key_der = server_key.serialize_der();

    let config = ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .expect("TLS 协议版本")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(server_cert_der)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key_der)),
        )
        .expect("构建 TLS 服务器配置");
    (ca_der, TlsAcceptor::from(Arc::new(config)))
}

/// Self-signed leaf certificate not trusted by the client.
fn untrusted_self_signed_acceptor() -> TlsAcceptor {
    let generated =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("生成自签证书");
    let cert_der: Vec<u8> = generated.cert.der().to_vec();
    let key_der = generated.signing_key.serialize_der();
    let config = ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .expect("TLS 协议版本")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert_der)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der)),
        )
        .expect("构建 TLS 服务器配置");
    TlsAcceptor::from(Arc::new(config))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn echo_json(response: &HttpResponse) -> Value {
    let text = response.text();
    serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("回显响应不是有效 JSON: {err}; 实际响应: {text}"))
}

fn echo_headers(echo: &Value) -> Vec<(String, String)> {
    echo["headers"]
        .as_array()
        .unwrap_or_else(|| panic!("回显缺少 headers: {echo}"))
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().unwrap_or("").to_string(),
                pair[1].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn echo_header_values(echo: &Value, name: &str) -> Vec<String> {
    echo_headers(echo)
        .into_iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
        .collect()
}

fn query_pairs(raw: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(raw.as_bytes())
        .into_owned()
        .collect()
}

async fn send_default(request: &Request) -> Result<HttpResponse, KitepostError> {
    let collection = Collection::new("测试集合");
    let scope = VariableScope::new();
    send_request(request, &collection, &[], &scope, &SendOptions::default()).await
}

fn scoped_environment(pairs: &[(&str, &str)]) -> Environment {
    let mut environment = Environment::new("测试环境");
    environment.variables = pairs
        .iter()
        .map(|(key, value)| Variable::new(*key, *value))
        .collect();
    environment
}

fn basic_header(username: &str, password: &str) -> String {
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    format!("Basic {encoded}")
}

// ---------------------------------------------------------------------------
// R2: methods, query/header order & duplicates, bodies, multipart, HTTPS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn supports_all_methods_against_echo_service() {
    let server = TestServer::http().await;
    for method in HttpMethod::ALL {
        let request = Request::new(format!("{method} 回显"), method, server.url("/echo"));
        let response = send_default(&request)
            .await
            .unwrap_or_else(|err| panic!("方法 {method} 请求失败: {err:?}"));
        assert_eq!(
            response.status,
            200,
            "方法 {method} 实际状态码: {}，正文: {}",
            response.status,
            response.text()
        );
        if method == HttpMethod::Head {
            assert!(
                response.body.is_empty(),
                "HEAD 实际应无正文，收到: {:?}",
                response.text()
            );
        } else {
            let echo = echo_json(&response);
            assert_eq!(
                echo["method"],
                method.as_str(),
                "方法 {method} 实际回显: {echo}"
            );
        }
    }
}

#[tokio::test]
async fn query_params_keep_order_duplicates_and_skip_disabled() {
    let server = TestServer::http().await;
    let mut request = Request::new("查询参数", HttpMethod::Get, server.url("/echo?fixed=0"));
    request.query = vec![
        Param::new("a", "1"),
        Param::new("b", "2").disabled(),
        Param::new("a", "3"),
        Param::new("c", "hello world"),
        Param::new("a", "1"),
        Param::new("", "empty-key"),
    ];

    let response = send_default(&request).await.expect("查询参数请求失败");
    let echo = echo_json(&response);
    let actual = query_pairs(echo["query"].as_str().unwrap_or(""));
    let expected: Vec<(String, String)> = vec![
        ("fixed".to_string(), "0".to_string()),
        ("a".to_string(), "1".to_string()),
        ("a".to_string(), "3".to_string()),
        ("c".to_string(), "hello world".to_string()),
        ("a".to_string(), "1".to_string()),
    ];
    assert_eq!(
        actual, expected,
        "查询参数顺序/重复/禁用项不符，实际回显: {echo}"
    );
    assert!(
        !actual.iter().any(|(key, value)| key == "b" || value == "2"),
        "禁用查询参数 b=2 不应发送，实际回显: {echo}"
    );
}

#[tokio::test]
async fn headers_keep_order_duplicates_and_skip_disabled() {
    let server = TestServer::http().await;
    let mut request = Request::new("请求头", HttpMethod::Get, server.url("/echo"));
    request.headers = vec![
        Param::new("X-First", "one"),
        Param::new("X-Second", "two"),
        Param::new("X-Multi", "a"),
        Param::new("X-Multi", "b"),
        Param::new("X-Disabled", "should-not-send").disabled(),
        Param::new("X-Last", "three"),
    ];

    let response = send_default(&request).await.expect("请求头请求失败");
    let echo = echo_json(&response);
    let received: Vec<(String, String)> = echo_headers(&echo)
        .into_iter()
        .filter(|(name, _)| name.to_ascii_lowercase().starts_with("x-"))
        .collect();
    let expected: Vec<(String, String)> = vec![
        ("x-first".to_string(), "one".to_string()),
        ("x-second".to_string(), "two".to_string()),
        ("x-multi".to_string(), "a".to_string()),
        ("x-multi".to_string(), "b".to_string()),
        ("x-last".to_string(), "three".to_string()),
    ];
    assert_eq!(
        received, expected,
        "请求头顺序/重复/禁用项不符，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "x-disabled").is_empty(),
        "禁用请求头 X-Disabled 不应发送，实际回显: {echo}"
    );
}

#[tokio::test]
async fn json_and_plain_text_raw_bodies_are_sent_exactly() {
    let server = TestServer::http().await;

    // JSON body with UTF-8 content.
    let mut json_request = Request::new("JSON", HttpMethod::Post, server.url("/echo"));
    let json_text = r#"{"name":"鸢邮","ok":true,"nested":{"a":[1,2]}}"#;
    json_request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: json_text.to_string(),
    };
    let response = send_default(&json_request).await.expect("JSON 请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo["body"].as_str().unwrap_or(""),
        json_text,
        "JSON 正文不一致，实际回显: {echo}"
    );
    assert_eq!(
        echo_header_values(&echo, "content-type"),
        vec!["application/json".to_string()],
        "JSON Content-Type 不一致，实际回显: {echo}"
    );

    // Plain text body.
    let mut text_request = Request::new("纯文本", HttpMethod::Post, server.url("/echo"));
    let text_body = "纯文本 hello\n第二行";
    text_request.body = RequestBody::Raw {
        content_type: "text/plain; charset=utf-8".to_string(),
        text: text_body.to_string(),
    };
    let response = send_default(&text_request).await.expect("纯文本请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo["body"].as_str().unwrap_or(""),
        text_body,
        "纯文本正文不一致，实际回显: {echo}"
    );
    assert_eq!(
        echo_header_values(&echo, "content-type"),
        vec!["text/plain; charset=utf-8".to_string()],
        "纯文本 Content-Type 不一致，实际回显: {echo}"
    );

    // Explicit Content-Type header wins over Raw content_type.
    let mut override_request = Request::new("显式头", HttpMethod::Post, server.url("/echo"));
    override_request.headers = vec![Param::new("Content-Type", "application/vnd.custom+json")];
    override_request.body = RequestBody::Raw {
        content_type: "text/plain".to_string(),
        text: "{}".to_string(),
    };
    let response = send_default(&override_request)
        .await
        .expect("显式 Content-Type 请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "content-type"),
        vec!["application/vnd.custom+json".to_string()],
        "显式 Content-Type 不应重复或追加默认值，实际回显: {echo}"
    );
}

#[tokio::test]
async fn urlencoded_form_body_preserves_order_and_skips_disabled() {
    let server = TestServer::http().await;
    let mut request = Request::new("表单", HttpMethod::Post, server.url("/echo"));
    request.body = RequestBody::UrlEncoded {
        params: vec![
            Param::new("a", "1"),
            Param::new("b", "2").disabled(),
            Param::new("c", "x y&z"),
            Param::new("a", "1"),
        ],
    };

    let response = send_default(&request).await.expect("表单请求失败");
    let echo = echo_json(&response);
    let content_types = echo_header_values(&echo, "content-type");
    assert_eq!(
        content_types.len(),
        1,
        "表单 Content-Type 数量不符，实际回显: {echo}"
    );
    assert!(
        content_types[0].starts_with("application/x-www-form-urlencoded"),
        "表单 Content-Type 不符，实际回显: {echo}"
    );
    let actual = query_pairs(echo["body"].as_str().unwrap_or(""));
    let expected: Vec<(String, String)> = vec![
        ("a".to_string(), "1".to_string()),
        ("c".to_string(), "x y&z".to_string()),
        ("a".to_string(), "1".to_string()),
    ];
    assert_eq!(
        actual, expected,
        "urlencoded 表单顺序/重复/禁用项不符，实际回显: {echo}"
    );
}

#[tokio::test]
async fn multipart_form_with_file_matches_content() {
    let server = TestServer::http().await;
    let dir = tempfile::tempdir().expect("创建临时目录");
    let file_path = dir.path().join("upload.txt");
    let file_content = "文件内容 hello\nline2";
    std::fs::write(&file_path, file_content).expect("写入临时文件");

    let mut request = Request::new("multipart", HttpMethod::Post, server.url("/echo"));
    request.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("description", "hello 世界"),
            FormPart::Field {
                key: "disabled_field".to_string(),
                value: "nope".to_string(),
                enabled: false,
            },
            FormPart::File {
                key: "upload".to_string(),
                path: file_path.to_string_lossy().into_owned(),
                enabled: true,
                content_type: Some("text/plain".to_string()),
            },
        ],
    };

    let response = send_default(&request).await.expect("multipart 请求失败");
    let echo = echo_json(&response);
    assert_eq!(echo["method"], "POST", "实际回显: {echo}");
    let content_types = echo_header_values(&echo, "content-type");
    assert_eq!(
        content_types.len(),
        1,
        "multipart Content-Type 数量不符，实际回显: {echo}"
    );
    let content_type = &content_types[0];
    assert!(
        content_type.starts_with("multipart/form-data; boundary="),
        "multipart Content-Type 不符，实际回显: {echo}"
    );
    let boundary = content_type
        .split("boundary=")
        .nth(1)
        .unwrap_or("")
        .trim()
        .trim_matches('"');
    assert!(
        !boundary.is_empty(),
        "缺少 multipart boundary，实际回显: {echo}"
    );

    let body = echo["body"].as_str().unwrap_or("");
    assert!(
        body.contains(&format!("--{boundary}")),
        "缺少 boundary 分隔符，实际正文: {body}"
    );
    assert!(
        body.contains("name=\"description\""),
        "缺少文本字段 description，实际正文: {body}"
    );
    assert!(
        body.contains("hello 世界"),
        "文本字段值不一致，实际正文: {body}"
    );
    assert!(
        body.contains("name=\"upload\""),
        "缺少文件字段 upload，实际正文: {body}"
    );
    assert!(
        body.contains("filename=\"upload.txt\""),
        "缺少文件名 upload.txt，实际正文: {body}"
    );
    assert!(
        body.to_ascii_lowercase()
            .contains("content-type: text/plain"),
        "缺少文件 Content-Type，实际正文: {body}"
    );
    assert!(
        body.contains(file_content),
        "文件内容不一致，实际正文: {body}"
    );
    assert!(
        !body.contains("disabled_field") && !body.contains("nope"),
        "禁用 multipart 字段不应发送，实际正文: {body}"
    );
}

#[tokio::test]
async fn https_request_succeeds_with_trusted_test_ca() {
    let (ca_der, acceptor) = tls_acceptor_with_ca();
    let server = TestServer::https(acceptor).await;
    let mut request = Request::new("HTTPS", HttpMethod::Post, server.https_url("/echo"));
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"tls":true}"#.to_string(),
    };
    let collection = Collection::new("测试集合");
    let options = SendOptions {
        extra_root_certs_der: vec![ca_der],
        ..Default::default()
    };
    let response = send_request(&request, &collection, &[], &VariableScope::new(), &options)
        .await
        .unwrap_or_else(|err| panic!("HTTPS 请求失败: {err:?}"));
    assert_eq!(response.status, 200, "HTTPS 实际响应: {}", response.text());
    let echo = echo_json(&response);
    assert_eq!(echo["method"], "POST", "HTTPS 实际回显: {echo}");
    assert_eq!(
        echo["body"].as_str().unwrap_or(""),
        r#"{"tls":true}"#,
        "HTTPS 正文不一致，实际回显: {echo}"
    );
    assert!(server.count() >= 1, "HTTPS 测试服务应实际收到请求");
}

#[tokio::test]
async fn self_signed_https_is_rejected_as_tls_error() {
    let acceptor = untrusted_self_signed_acceptor();
    let server = TestServer::https(acceptor).await;
    let request = Request::new("自签 TLS", HttpMethod::Get, server.https_url("/echo"));
    let error = send_default(&request)
        .await
        .expect_err("未受信任的自签证书应导致 TLS 校验失败");
    assert_eq!(
        error.kind,
        ErrorKind::Tls,
        "实际错误应分类为 TLS，收到: {error:?}"
    );
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|details| details.get("category"))
            .and_then(Value::as_str),
        Some("tls"),
        "TLS 错误应为 category=tls，实际错误: {error:?}"
    );
    let message = error.message.to_ascii_lowercase();
    assert!(
        message.contains("tls") || message.contains("证书") || message.contains("certificate"),
        "TLS 错误信息应说明证书校验失败，实际: {}",
        error.message
    );
}

// ---------------------------------------------------------------------------
// R5: templates, missing variables, auth inheritance/override
// ---------------------------------------------------------------------------

#[tokio::test]
async fn template_resolution_covers_url_query_headers_body_and_auth_recursively() {
    let server = TestServer::http().await;
    let port = server.addr.port().to_string();
    let environment = scoped_environment(&[
        ("baseUrl", "http://{{host}}:{{port}}"),
        ("host", "127.0.0.1"),
        ("port", port.as_str()),
        ("qBase", "q"),
        ("qPart", "part"),
        ("queryValue", "{{qBase}}-{{qPart}}"),
        ("queryKey", "k"),
        ("headerName", "Dyn"),
        ("headerValue", "hdr-{{qBase}}"),
        ("bodyValue", "body-{{qPart}}"),
        ("tokenValue", "tok-{{qPart}}"),
    ]);

    let mut collection = Collection::new("模板集合");
    collection.variables = vec![
        Variable::new("collectionScoped", "ignored-by-env"),
        Variable::new("fromCollection", "coll"),
    ];

    let mut request = Request::new("模板", HttpMethod::Post, "{{baseUrl}}/echo");
    request.query = vec![Param::new("{{queryKey}}", "{{queryValue}}")];
    request.headers = vec![
        Param::new("X-{{headerName}}", "{{headerValue}}"),
        Param::new("X-Disabled", "{{disabledVar}}").disabled(),
    ];
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"value":"{{bodyValue}}"}"#.to_string(),
    };
    request.auth = Auth::Bearer {
        token: "{{tokenValue}}".to_string(),
    };

    let scope = VariableScope::new()
        .with_environment(&environment)
        .with_collection_context(&collection, &[]);
    let response = send_request(&request, &collection, &[], &scope, &SendOptions::default())
        .await
        .unwrap_or_else(|err| panic!("模板请求失败: {err:?}"));
    let echo = echo_json(&response);
    assert_eq!(echo["path"], "/echo", "URL 模板解析失败，实际回显: {echo}");
    let expected_query: Vec<(String, String)> = vec![("k".to_string(), "q-part".to_string())];
    assert_eq!(
        query_pairs(echo["query"].as_str().unwrap_or("")),
        expected_query,
        "查询模板解析失败，实际回显: {echo}"
    );
    assert_eq!(
        echo_header_values(&echo, "x-dyn"),
        vec!["hdr-q".to_string()],
        "请求头模板解析失败，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "x-disabled").is_empty(),
        "禁用请求头不应发送，实际回显: {echo}"
    );
    assert_eq!(
        echo["body"].as_str().unwrap_or(""),
        r#"{"value":"body-part"}"#,
        "正文模板解析失败，实际回显: {echo}"
    );
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec!["Bearer tok-part".to_string()],
        "鉴权模板解析失败，实际回显: {echo}"
    );

    // Disabled header referenced an undefined variable and must not block.
    let prepared = prepare_request(&request, &collection, &[], &scope)
        .expect("禁用字段中的缺失变量不应阻止准备请求");
    assert_eq!(prepared.method, HttpMethod::Post);
    assert!(prepared
        .headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case("authorization")
            && value == "Bearer tok-part"));
}

#[test]
fn template_resolve_str_handles_recursion_cycle_depth_missing_and_precedence() {
    let scope = VariableScope::new().with_environment_variables(&[
        Variable::new("host", "example.test"),
        Variable::new("base", "http://{{host}}"),
        Variable::new("name", "world"),
        Variable::new("greeting", "hello {{name}}"),
    ]);
    assert_eq!(
        resolve_str("{{base}}/{{greeting}}", &scope).expect("递归解析"),
        "http://example.test/hello world"
    );
    assert_eq!(
        resolve_str("{{ greeting }}", &scope).expect("空白变量名解析"),
        "hello world"
    );

    let missing = resolve_str("{{name}}-{{unknown}}", &scope).expect_err("缺失变量应报错");
    assert_eq!(
        missing,
        TemplateFailure::Missing(vec!["unknown".to_string()]),
        "缺失变量列表不符"
    );

    let cyclic = VariableScope::new().with_environment_variables(&[
        Variable::new("a", "{{b}}"),
        Variable::new("b", "{{c}}"),
        Variable::new("c", "{{a}}"),
    ]);
    match resolve_str("{{a}}", &cyclic) {
        Err(TemplateFailure::Cycle(chain)) => {
            assert_eq!(chain, vec!["a", "b", "c", "a"], "循环链不符");
        }
        other => panic!("应检测到循环引用 a->b->c->a，实际: {other:?}"),
    }

    let self_ref = VariableScope::new().with_environment_variables(&[Variable::new("x", "{{x}}")]);
    match resolve_str("{{x}}", &self_ref) {
        Err(TemplateFailure::Cycle(chain)) => assert_eq!(chain, vec!["x", "x"]),
        other => panic!("应检测到自引用循环，实际: {other:?}"),
    }

    let mut deep_vars = Vec::new();
    for index in 0..40 {
        deep_vars.push(Variable::new(
            format!("v{index}"),
            format!("{{{{v{}}}}}", index + 1),
        ));
    }
    deep_vars.push(Variable::new("v40", "end"));
    let deep = VariableScope::new().with_environment_variables(&deep_vars);
    match resolve_str("{{v0}}", &deep) {
        Err(TemplateFailure::DepthExceeded { limit, .. }) => {
            assert_eq!(limit, kitepost_core::template::MAX_TEMPLATE_DEPTH)
        }
        other => panic!("应检测到递归深度上限，实际: {other:?}"),
    }

    // Precedence: local → environment → inner folder → outer folder → collection.
    let mut collection = Collection::new("集合");
    collection.variables = vec![Variable::new("shared", "collection")];
    let mut outer = Folder::new("外层");
    outer.variables = vec![Variable::new("shared", "outer")];
    let mut inner = Folder::new("内层");
    inner.variables = vec![Variable::new("shared", "inner")];
    let mut environment = Environment::new("环境");
    environment.variables = vec![Variable::new("shared", "environment")];

    let inner_scope = VariableScope::new().with_collection_context(&collection, &[&outer, &inner]);
    assert_eq!(inner_scope.get("shared"), Some("inner"));
    let outer_scope = VariableScope::new().with_collection_context(&collection, &[&outer]);
    assert_eq!(outer_scope.get("shared"), Some("outer"));
    let collection_scope = VariableScope::new().with_collection(&collection);
    assert_eq!(collection_scope.get("shared"), Some("collection"));

    let mut precedence = VariableScope::new()
        .with_environment(&environment)
        .with_collection_context(&collection, &[&outer, &inner]);
    assert_eq!(precedence.get("shared"), Some("environment"));
    precedence.set_local("shared", "local");
    assert_eq!(precedence.get("shared"), Some("local"));
    precedence.unset_local("shared");
    assert_eq!(precedence.get("shared"), Some("environment"));
    precedence.unset_environment("shared");
    assert_eq!(precedence.get("shared"), Some("inner"));
}

#[tokio::test]
async fn missing_variables_report_names_and_locations_and_block_sending() {
    let server = TestServer::http().await;
    let request = Request {
        id: uuid::Uuid::new_v4(),
        name: "缺失变量".to_string(),
        description: None,
        method: HttpMethod::Post,
        url: format!("{}/{{{{urlVar}}}}", server.url("/echo")),
        path_params: Vec::new(),
        query: vec![
            Param::new("q", "{{queryVar}}"),
            Param::new("d", "{{disabledQueryVar}}").disabled(),
        ],
        headers: vec![
            Param::new("X-Var", "{{headerVar}}"),
            Param::new("X-Disabled", "{{disabledHeaderVar}}").disabled(),
        ],
        body: RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: r#"{"v":"{{bodyVar}}"}"#.to_string(),
        },
        auth: Auth::Bearer {
            token: "{{authVar}}".to_string(),
        },
        scripts: Default::default(),
        timeout_ms: None,
        http_options: None,
    };

    let collection = Collection::new("测试集合");
    let scope = VariableScope::new();
    let error = send_request(&request, &collection, &[], &scope, &SendOptions::default())
        .await
        .expect_err("缺少必需变量时必须阻止发送");
    assert_eq!(
        error.kind,
        ErrorKind::MissingVariable,
        "实际错误分类不符: {error:?}"
    );
    let missing = missing_variables_from_error(&error);
    let has = |name: &str, location: VariableLocation, field: &str| {
        missing
            .iter()
            .any(|item| item.name == name && item.location == location && item.field == field)
    };
    assert!(
        has("urlVar", VariableLocation::Url, "url"),
        "缺少 URL 位置记录，实际: {missing:?}"
    );
    assert!(
        has("queryVar", VariableLocation::Query, "query[0].value"),
        "缺少查询参数位置记录，实际: {missing:?}"
    );
    assert!(
        has("headerVar", VariableLocation::Header, "headers[0].value"),
        "缺少请求头位置记录，实际: {missing:?}"
    );
    assert!(
        has("bodyVar", VariableLocation::Body, "body.text"),
        "缺少请求体位置记录，实际: {missing:?}"
    );
    assert!(
        has("authVar", VariableLocation::Auth, "auth.bearer.token"),
        "缺少鉴权位置记录，实际: {missing:?}"
    );
    assert!(
        !missing.iter().any(|item| item.name.starts_with("disabled")),
        "禁用字段中的变量不应列为必需变量: {missing:?}"
    );
    for needle in [
        "urlVar",
        "queryVar",
        "headerVar",
        "bodyVar",
        "authVar",
        "URL",
        "查询参数",
        "请求头",
        "请求体",
        "鉴权",
    ] {
        assert!(
            error.message.contains(needle),
            "错误信息应包含 {needle:?}，实际: {}",
            error.message
        );
    }
    assert_eq!(server.count(), 0, "缺少必需变量时不得发出任何网络请求");

    // urlencoded body missing variable is also located under body.
    let mut urlencoded = Request::new("表单缺失", HttpMethod::Post, server.url("/echo"));
    urlencoded.body = RequestBody::UrlEncoded {
        params: vec![Param::new("field", "{{formVar}}")],
    };
    let error = send_default(&urlencoded)
        .await
        .expect_err("表单缺失变量应阻止发送");
    let missing = missing_variables_from_error(&error);
    assert!(
        missing.iter().any(|item| item.name == "formVar"
            && item.location == VariableLocation::Body
            && item.field == "body.url_encoded[0].value"),
        "urlencoded 缺失变量位置不符: {missing:?}"
    );
    assert_eq!(server.count(), 0, "准备失败不得发出请求");
}

#[tokio::test]
async fn template_cycle_in_request_returns_template_error_without_sending() {
    let server = TestServer::http().await;
    let environment = scoped_environment(&[("a", "{{b}}"), ("b", "{{a}}")]);
    let scope = VariableScope::new().with_environment(&environment);
    let collection = Collection::new("集合");
    let request = Request::new(
        "循环",
        HttpMethod::Get,
        format!("{}/{{{{a}}}}", server.url("/echo")),
    );

    let error =
        prepare_request(&request, &collection, &[], &scope).expect_err("变量循环引用必须返回错误");
    assert_eq!(error.kind, ErrorKind::Template, "实际错误: {error:?}");
    assert!(
        error.message.contains("循环")
            && error.message.contains("a")
            && error.message.contains("b"),
        "循环错误信息应包含变量链，实际: {}",
        error.message
    );
    let chain = error
        .details
        .as_ref()
        .and_then(|details| details.get("cycle"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        chain,
        vec![json!("a"), json!("b"), json!("a")],
        "循环链不符: {error:?}"
    );
    assert_eq!(server.count(), 0, "循环引用不得发出请求");
}

async fn send_with_auth(
    server: &TestServer,
    collection: &Collection,
    folders: &[&Folder],
    scope: &VariableScope,
    request_auth: Auth,
) -> HttpResponse {
    let mut request = Request::new("鉴权", HttpMethod::Get, server.url("/echo"));
    request.auth = request_auth;
    send_request(
        &request,
        collection,
        folders,
        scope,
        &SendOptions::default(),
    )
    .await
    .unwrap_or_else(|err| panic!("鉴权请求失败: {err:?}"))
}

#[tokio::test]
async fn auth_inherits_request_inner_outer_collection_and_none_blocks_inheritance() {
    let server = TestServer::http().await;

    let mut collection = Collection::new("鉴权集合");
    collection.auth = Auth::Bearer {
        token: "collection-token".to_string(),
    };
    let mut outer = Folder::new("外层");
    outer.auth = Auth::Basic {
        username: "outer".to_string(),
        password: "pw-outer".to_string(),
    };
    let mut inner = Folder::new("内层");
    inner.auth = Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key: "X-Inner-Key".to_string(),
        value: "inner-value".to_string(),
    };
    let inner_inherit = Folder::new("内层继承");
    let scope = VariableScope::new();

    // Request → inner folder (ApiKey Header wins over outer/collection).
    let response = send_with_auth(
        &server,
        &collection,
        &[&outer, &inner],
        &scope,
        Auth::Inherit,
    )
    .await;
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "x-inner-key"),
        vec!["inner-value".to_string()],
        "内层文件夹鉴权应生效，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "authorization").is_empty(),
        "内层命中后不应再带外层/集合凭据，实际回显: {echo}"
    );

    // Inner folder with Inherit skips to outer folder (Basic).
    let response = send_with_auth(
        &server,
        &collection,
        &[&outer, &inner_inherit],
        &scope,
        Auth::Inherit,
    )
    .await;
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec![basic_header("outer", "pw-outer")],
        "内层 Inherit 应回退到外层 Basic，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "x-inner-key").is_empty(),
        "严格继承时不应带兄弟文件夹的 ApiKey，实际回显: {echo}"
    );

    // No folders → collection Bearer.
    let response = send_with_auth(&server, &collection, &[], &scope, Auth::Inherit).await;
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec!["Bearer collection-token".to_string()],
        "无文件夹时应继承集合 Bearer，实际回显: {echo}"
    );

    // Explicit None stops inheritance entirely.
    let response =
        send_with_auth(&server, &collection, &[&outer, &inner], &scope, Auth::None).await;
    let echo = echo_json(&response);
    assert!(
        echo_header_values(&echo, "authorization").is_empty(),
        "显式无鉴权不得发送继承的 Authorization，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "x-inner-key").is_empty(),
        "显式无鉴权不得发送继承的 ApiKey，实际回显: {echo}"
    );

    // Request-level override wins over folders and collection.
    let response = send_with_auth(
        &server,
        &collection,
        &[&outer, &inner],
        &scope,
        Auth::Bearer {
            token: "request-token".to_string(),
        },
    )
    .await;
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec!["Bearer request-token".to_string()],
        "请求级 Bearer 应覆盖继承，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "x-inner-key").is_empty(),
        "请求级覆盖后不得再附加文件夹 ApiKey，实际回显: {echo}"
    );

    // resolve_auth returns the expected effective value directly.
    let request = Request::new("直接解析", HttpMethod::Get, server.url("/echo"));
    assert!(matches!(
        resolve_auth(&collection, &[&outer, &inner], &request),
        Auth::ApiKey { .. }
    ));
}

#[tokio::test]
async fn api_key_query_and_auth_templates_are_resolved_before_application() {
    let server = TestServer::http().await;
    let environment = scoped_environment(&[
        ("apiToken", "{{prefix}}-{{suffix}}"),
        ("prefix", "secret"),
        ("suffix", "42"),
        ("user", "alice"),
        ("pass", "p@ss"),
        ("bearerToken", "tok-{{suffix}}"),
        ("keyName", "Token"),
    ]);
    let scope = VariableScope::new().with_environment(&environment);

    // ApiKey in Query inherited from collection; query order: existing → user → api key.
    let mut collection = Collection::new("集合");
    collection.auth = Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key: "api_key".to_string(),
        value: "{{apiToken}}".to_string(),
    };
    let mut request = Request::new(
        "查询 ApiKey",
        HttpMethod::Get,
        server.url("/echo?existing=1"),
    );
    request.query = vec![Param::new("user", "a")];
    let response = send_request(&request, &collection, &[], &scope, &SendOptions::default())
        .await
        .expect("查询 ApiKey 请求失败");
    let echo = echo_json(&response);
    let expected: Vec<(String, String)> = vec![
        ("existing".to_string(), "1".to_string()),
        ("user".to_string(), "a".to_string()),
        ("api_key".to_string(), "secret-42".to_string()),
    ];
    assert_eq!(
        query_pairs(echo["query"].as_str().unwrap_or("")),
        expected,
        "ApiKey 查询参数/模板解析不符，实际回显: {echo}"
    );
    assert!(
        echo_header_values(&echo, "authorization").is_empty(),
        "ApiKey 查询模式不应产生 Authorization 头，实际回显: {echo}"
    );

    // Explicit None: no inherited ApiKey query param.
    request.auth = Auth::None;
    let response = send_request(&request, &collection, &[], &scope, &SendOptions::default())
        .await
        .expect("显式无鉴权请求失败");
    let echo = echo_json(&response);
    let expected_without_key: Vec<(String, String)> = vec![
        ("existing".to_string(), "1".to_string()),
        ("user".to_string(), "a".to_string()),
    ];
    assert_eq!(
        query_pairs(echo["query"].as_str().unwrap_or("")),
        expected_without_key,
        "显式无鉴权不应附加继承的 ApiKey 查询参数，实际回显: {echo}"
    );

    // Bearer with template.
    let mut bearer_request = Request::new("Bearer 模板", HttpMethod::Get, server.url("/echo"));
    bearer_request.auth = Auth::Bearer {
        token: "{{bearerToken}}".to_string(),
    };
    let response = send_request(
        &bearer_request,
        &Collection::new("空集合"),
        &[],
        &scope,
        &SendOptions::default(),
    )
    .await
    .expect("Bearer 模板请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec!["Bearer tok-42".to_string()],
        "Bearer 模板解析不符，实际回显: {echo}"
    );

    // Basic with templates.
    let mut basic_request = Request::new("Basic 模板", HttpMethod::Get, server.url("/echo"));
    basic_request.auth = Auth::Basic {
        username: "{{user}}".to_string(),
        password: "{{pass}}".to_string(),
    };
    let response = send_request(
        &basic_request,
        &Collection::new("空集合"),
        &[],
        &scope,
        &SendOptions::default(),
    )
    .await
    .expect("Basic 模板请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "authorization"),
        vec![basic_header("alice", "p@ss")],
        "Basic 模板解析/编码不符，实际回显: {echo}"
    );

    // ApiKey in Header with templated header name and value.
    let mut header_request = Request::new("Header ApiKey", HttpMethod::Get, server.url("/echo"));
    header_request.auth = Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key: "X-{{keyName}}".to_string(),
        value: "{{apiToken}}".to_string(),
    };
    let response = send_request(
        &header_request,
        &Collection::new("空集合"),
        &[],
        &scope,
        &SendOptions::default(),
    )
    .await
    .expect("Header ApiKey 请求失败");
    let echo = echo_json(&response);
    assert_eq!(
        echo_header_values(&echo, "x-token"),
        vec!["secret-42".to_string()],
        "Header ApiKey 模板解析不符，实际回显: {echo}"
    );

    // Validation: empty bearer token / empty API key name.
    let mut empty_bearer = Request::new("空 Bearer", HttpMethod::Get, server.url("/echo"));
    empty_bearer.auth = Auth::Bearer {
        token: "   ".to_string(),
    };
    let error = send_default(&empty_bearer)
        .await
        .expect_err("空 Bearer 应报错");
    assert_eq!(error.kind, ErrorKind::Auth, "空 Bearer 错误: {error:?}");

    let mut empty_key = Request::new("空 ApiKey", HttpMethod::Get, server.url("/echo"));
    empty_key.auth = Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key: "  ".to_string(),
        value: "v".to_string(),
    };
    let error = send_default(&empty_key)
        .await
        .expect_err("空 ApiKey 名称应报错");
    assert_eq!(error.kind, ErrorKind::Auth, "空 ApiKey 错误: {error:?}");
}

// ---------------------------------------------------------------------------
// R2/R3: timeout, cancellation, error classification, response capture
// ---------------------------------------------------------------------------

#[tokio::test]
async fn timeout_returns_timeout_error() {
    let server = TestServer::http().await;

    // Request-specific timeout_ms.
    let mut request = Request::new("超时", HttpMethod::Get, server.url("/slow?ms=2000"));
    request.timeout_ms = Some(150);
    let started = Instant::now();
    let error = send_default(&request).await.expect_err("慢请求应超时");
    let elapsed = started.elapsed();
    assert_eq!(error.kind, ErrorKind::Timeout, "实际错误: {error:?}");
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|details| details.get("category"))
            .and_then(Value::as_str),
        Some("timeout"),
        "超时错误 category 不符: {error:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(100),
        "超时不应早于设定时限，实际耗时: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_millis(1500),
        "超时后应立即返回而不是等待慢响应完成，实际耗时: {elapsed:?}"
    );

    // Default timeout from SendOptions when request has none.
    let request = Request::new("默认超时", HttpMethod::Get, server.url("/slow?ms=2000"));
    let collection = Collection::new("集合");
    let options = SendOptions {
        timeout_ms: Some(120),
        ..Default::default()
    };
    let started = Instant::now();
    let error = send_request(&request, &collection, &[], &VariableScope::new(), &options)
        .await
        .expect_err("默认超时应生效");
    assert_eq!(error.kind, ErrorKind::Timeout, "实际错误: {error:?}");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "默认超时返回过慢: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn cancellation_returns_immediately_and_subsequent_requests_still_work() {
    let server = TestServer::http().await;
    let collection = Collection::new("集合");
    let scope = VariableScope::new();
    let request = Request::new("慢请求", HttpMethod::Get, server.url("/slow?ms=3000"));
    let token = CancelToken::new();
    let options = SendOptions {
        timeout_ms: Some(10_000),
        cancel: Some(token.clone()),
        ..Default::default()
    };

    let send_future = send_request(&request, &collection, &[], &scope, &options);
    tokio::pin!(send_future);
    tokio::select! {
        _ = server.wait_received() => {}
        result = &mut send_future => panic!("慢请求不应提前完成: {:?}", result.map(|resp| resp.status)),
        _ = tokio::time::sleep(Duration::from_secs(2)) => panic!("服务未在 2 秒内收到请求"),
    }

    let cancel_started = Instant::now();
    token.cancel();
    let result = tokio::time::timeout(Duration::from_millis(500), &mut send_future)
        .await
        .expect("取消后应立即返回，而不是等待慢响应");
    let elapsed = cancel_started.elapsed();
    let error = result.expect_err("已取消请求应返回取消错误");
    assert_eq!(error.kind, ErrorKind::Cancelled, "实际错误: {error:?}");
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|details| details.get("category"))
            .and_then(Value::as_str),
        Some("cancelled"),
        "取消错误 category 不符: {error:?}"
    );
    assert!(
        elapsed < Duration::from_millis(300),
        "取消后应立即返回结果，实际耗时: {elapsed:?}"
    );

    // Immediately re-send a new request after cancelling.
    let retry = Request::new("重发", HttpMethod::Get, server.url("/echo"));
    let response = send_default(&retry)
        .await
        .expect("取消后应可立即重发新请求");
    assert_eq!(response.status, 200, "重发响应: {}", response.text());
    let echo = echo_json(&response);
    assert_eq!(echo["method"], "GET", "重发实际回显: {echo}");

    // Pre-cancelled token returns immediately and sends nothing.
    let pre_cancelled = CancelToken::new();
    pre_cancelled.cancel();
    let before = server.count();
    let pre_request = Request::new("预取消", HttpMethod::Get, server.url("/echo"));
    let pre_options = SendOptions {
        cancel: Some(pre_cancelled),
        ..Default::default()
    };
    let error = send_request(&pre_request, &collection, &[], &scope, &pre_options)
        .await
        .expect_err("预取消令牌应直接返回取消");
    assert_eq!(error.kind, ErrorKind::Cancelled, "实际错误: {error:?}");
    assert_eq!(server.count(), before, "预取消请求不得发出网络请求");
}

#[tokio::test]
async fn connection_failure_is_classified_as_connection_error() {
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("绑定临时端口");
    let addr = listener.local_addr().expect("获取临时端口地址");
    drop(listener);

    let request = Request::new("连接失败", HttpMethod::Get, format!("http://{addr}/echo"));
    let error = send_default(&request)
        .await
        .expect_err("关闭的端口应返回连接失败");
    assert_eq!(
        error.kind,
        ErrorKind::Http,
        "连接失败应归类 Http，实际: {error:?}"
    );
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|details| details.get("category"))
            .and_then(Value::as_str),
        Some("connection"),
        "连接失败 category 应为 connection，实际: {error:?}"
    );
    assert!(
        error.message.contains("连接失败"),
        "连接失败信息不明确: {}",
        error.message
    );
}

#[tokio::test]
async fn invalid_url_is_rejected_as_input_error() {
    let request = Request::new("无效 URL", HttpMethod::Get, "not a valid url");
    let error = send_default(&request)
        .await
        .expect_err("无效 URL 应返回输入错误");
    assert_eq!(error.kind, ErrorKind::Input, "实际错误: {error:?}");

    let request = Request::new("不支持的协议", HttpMethod::Get, "ftp://127.0.0.1/file");
    let error = send_default(&request)
        .await
        .expect_err("非 http/https 协议应返回输入错误");
    assert_eq!(error.kind, ErrorKind::Input, "实际错误: {error:?}");
}

#[tokio::test]
async fn response_captures_status_headers_duplicates_body_and_duration() {
    let server = TestServer::http().await;

    let request = Request::new("401", HttpMethod::Get, server.url("/status/401"));
    let response = send_default(&request).await.expect("401 请求应返回响应");
    assert_eq!(response.status, 401, "实际响应正文: {}", response.text());
    assert_eq!(response.status_text, "Unauthorized");
    assert_eq!(response.text(), "status-401");
    assert_eq!(
        response.header_values("x-dup"),
        vec!["first", "second"],
        "重复响应头顺序不符，实际头: {:?}",
        response.headers
    );
    assert!(
        response.header("content-type").is_some(),
        "响应头应包含 content-type，实际: {:?}",
        response.headers
    );
    assert!(
        response.duration_ms < 5000,
        "响应耗时应为合理毫秒值，实际: {}",
        response.duration_ms
    );

    let request = Request::new("500", HttpMethod::Get, server.url("/status/500"));
    let response = send_default(&request).await.expect("500 请求应返回响应");
    assert_eq!(response.status, 500, "实际响应正文: {}", response.text());
    assert_eq!(response.status_text, "Internal Server Error");
    assert_eq!(response.text(), "status-500");
}
