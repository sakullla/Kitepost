//! Integration tests for T1:
//! - URL path parameters (`:param`) extraction, encoding, validation, snippets
//!   and Postman `url.variable` round-trip
//! - 9 built-in dynamic variables (`$uuid`, `$guid`, `$timestamp`,
//!   `$timestampMs`, `$isoTimestamp`, `$randomInt`, `$randomString`,
//!   `$randomEmail`, `$randomBoolean`) and single-pass redaction consistency
//! - Full request timeline (`RequestTimeline`) across multi-hop redirects,
//!   cookies, scripts, timeouts, TLS failures and mid-flight cancellation

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::OriginalUri;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::{Json, Router};
use rcgen::generate_simple_self_signed;
use rustls::pki_types::PrivateKeyDer;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

use kitepost_core::curl::{export_curl, export_curl_with_context, CurlExportOptions};
use kitepost_core::error::ErrorKind;
use kitepost_core::http::{prepare_request, CancelToken};
use kitepost_core::import_postman::{export_collection_json, import_collection_json};
use kitepost_core::model::{
    ApiKeyLocation, Auth, Collection, Environment, HttpMethod, HttpOptions, Item, Param, Request,
    RequestBody, Variable,
};
use kitepost_core::redact::{Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::report::{classify_exit, render, ExitCode, ReportFormat};
use kitepost_core::runner::{
    execute_single_request, plan_run, record_run_history, run_batch, RequestStatus, RunConfig,
};
use kitepost_core::snippets::{generate_snippet, SnippetOptions, SnippetTarget};
use kitepost_core::store::Workspace;
use kitepost_core::template::{
    extract_path_param_names, missing_variables_from_error, resolve_str, substitute_path_params,
    VariableLocation, VariableScope, BUILTIN_DYNAMIC_VARIABLES,
};

struct LoopbackServer {
    base_url: String,
    handle: JoinHandle<()>,
}

impl LoopbackServer {
    async fn start() -> Self {
        let app = Router::new()
            .route("/users/{user_id}/items/{item_id}", any(echo_handler))
            .route("/secret/{seg}", any(echo_handler))
            .route("/echo", any(echo_handler))
            .route("/hop1", get(hop1_handler))
            .route("/hop2", get(hop2_handler))
            .route("/hop3", get(hop3_handler))
            .route("/hop1-to-slow", get(hop1_to_slow_handler))
            .route("/slow", get(slow_handler))
            .fallback(any(echo_handler));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base_url: format!("http://{addr}"),
            handle,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn echo_handler(
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let mut header_map = BTreeMap::new();
    for (name, value) in &headers {
        header_map.insert(
            name.as_str().to_ascii_lowercase(),
            value.to_str().unwrap_or("").to_string(),
        );
    }
    Json(json!({
        "raw_uri": uri.to_string(),
        "raw_path": uri.path(),
        "raw_query": uri.query().unwrap_or(""),
        "headers": header_map,
        "body": String::from_utf8_lossy(&body),
    }))
}

async fn hop1_handler(headers: HeaderMap) -> impl IntoResponse {
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert("location", HeaderValue::from_static("/hop2"));
    resp_headers.insert(
        "set-cookie",
        HeaderValue::from_static("sid=COOKIE_SECRET_111; Path=/; HttpOnly"),
    );
    let has_auth = headers.contains_key("authorization");
    resp_headers.insert(
        "x-hop1-had-auth",
        HeaderValue::from_static(if has_auth { "yes" } else { "no" }),
    );
    (StatusCode::FOUND, resp_headers, "")
}

async fn hop2_handler(headers: HeaderMap) -> impl IntoResponse {
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert("location", HeaderValue::from_static("/hop3"));
    resp_headers.insert(
        "set-cookie",
        HeaderValue::from_static("step2=COOKIE_SECRET_222; Path=/"),
    );
    let cookie = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    resp_headers.insert(
        "x-hop2-cookie-present",
        HeaderValue::from_static(if cookie.contains("COOKIE_SECRET_111") {
            "yes"
        } else {
            "no"
        }),
    );
    (StatusCode::FOUND, resp_headers, "")
}

async fn hop3_handler(headers: HeaderMap) -> impl IntoResponse {
    let cookie = headers
        .get("cookie")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    Json(json!({
        "ok": true,
        "has_sid": cookie.contains("COOKIE_SECRET_111"),
        "has_step2": cookie.contains("COOKIE_SECRET_222"),
    }))
}

async fn hop1_to_slow_handler() -> impl IntoResponse {
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert("location", HeaderValue::from_static("/slow"));
    (StatusCode::FOUND, resp_headers, "")
}

async fn slow_handler() -> impl IntoResponse {
    tokio::time::sleep(Duration::from_secs(5)).await;
    Json(json!({ "slow": true }))
}

struct SelfSignedTlsServer {
    addr: SocketAddr,
    handle: JoinHandle<()>,
}

impl SelfSignedTlsServer {
    async fn start() -> Self {
        let certified = generate_simple_self_signed(vec!["localhost".to_string()]).expect("cert");
        let cert_der = certified.cert.der().clone();
        let key_der = PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let tls_config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .expect("tls config");
        let acceptor = TlsAcceptor::from(Arc::new(tls_config));
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind tls");
        let addr = listener.local_addr().expect("tls local_addr");
        let handle = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let _ = acceptor.accept(stream).await;
                });
            }
        });
        Self { addr, handle }
    }

    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{}", self.addr.port(), path)
    }
}

impl Drop for SelfSignedTlsServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

// ---------------------------------------------------------------------------
// 1. Model backward compatibility & unknown-field whitelist for `path_params`
// ---------------------------------------------------------------------------

#[test]
fn old_and_new_workspace_json_with_path_params_load_with_zero_warnings() {
    let dir = TempDir::new().unwrap();
    let collections_dir = dir.path().join("collections");
    fs::create_dir_all(&collections_dir).unwrap();

    // Legacy collection JSON (no `path_params` field at all).
    let legacy_col_id = Uuid::new_v4();
    let legacy_req_id = Uuid::new_v4();
    let legacy_json = json!({
        "id": legacy_col_id,
        "name": "Legacy",
        "items": [{
            "type": "request",
            "id": legacy_req_id,
            "name": "OldReq",
            "method": "GET",
            "url": "https://example.com/users/1",
            "query": [],
            "headers": [],
            "body": { "type": "none" },
            "auth": { "type": "inherit" },
            "scripts": { "events": [] }
        }]
    });
    fs::write(
        collections_dir.join(format!("{legacy_col_id}.json")),
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();

    // New collection JSON (with `path_params`).
    let new_col_id = Uuid::new_v4();
    let new_req_id = Uuid::new_v4();
    let new_json = json!({
        "id": new_col_id,
        "name": "Modern",
        "items": [{
            "type": "request",
            "id": new_req_id,
            "name": "NewReq",
            "method": "GET",
            "url": "https://example.com/users/:userId",
            "path_params": [
                { "key": "userId", "value": "alice/1", "enabled": true, "secret": false }
            ],
            "query": [],
            "headers": [],
            "body": { "type": "none" },
            "auth": { "type": "inherit" },
            "scripts": { "events": [] }
        }]
    });
    fs::write(
        collections_dir.join(format!("{new_col_id}.json")),
        serde_json::to_string_pretty(&new_json).unwrap(),
    )
    .unwrap();

    let ws = Workspace::open(dir.path()).expect("open workspace");
    assert!(
        ws.warnings().is_empty(),
        "unexpected warnings: {:?}",
        ws.warnings()
    );

    let legacy_req = ws
        .collection(legacy_col_id)
        .unwrap()
        .find_request(legacy_req_id)
        .unwrap();
    assert!(legacy_req.path_params.is_empty());

    let modern_req = ws
        .collection(new_col_id)
        .unwrap()
        .find_request(new_req_id)
        .unwrap();
    assert_eq!(
        modern_req.path_params,
        vec![Param::new("userId", "alice/1")]
    );

    // Verify unknown field nested inside `path_params[0]` IS still detected.
    let bad_field_id = Uuid::new_v4();
    let bad_json = json!({
        "id": bad_field_id,
        "name": "WarnCheck",
        "items": [{
            "type": "request",
            "id": Uuid::new_v4(),
            "name": "WithExtra",
            "method": "GET",
            "url": "https://example.com/users/:id",
            "path_params": [
                { "key": "id", "value": "1", "enabled": true, "secret": false, "bogus": 123 }
            ]
        }]
    });
    fs::write(
        collections_dir.join(format!("{bad_field_id}.json")),
        serde_json::to_string_pretty(&bad_json).unwrap(),
    )
    .unwrap();
    let ws2 = Workspace::open(dir.path()).expect("reopen");
    assert!(
        ws2.warnings()
            .iter()
            .any(|w| w.path.contains("path_params[0].bogus")),
        "expected warning for unknown nested field: {:?}",
        ws2.warnings()
    );
}

// ---------------------------------------------------------------------------
// 2. `extract_path_param_names` accuracy
// ---------------------------------------------------------------------------

#[test]
fn extract_path_param_names_handles_ports_queries_fragments_templates_and_custom_actions() {
    assert_eq!(
        extract_path_param_names("http://127.0.0.1:8787/users/:userId/items/:itemId?limit=5"),
        vec!["userId", "itemId"]
    );
    assert_eq!(
        extract_path_param_names("https://user:pass@api.example.com:8080/orgs/:org_1/repos/:repo_2?q=:ignore#frag:ignore"),
        vec!["org_1", "repo_2"]
    );
    assert_eq!(
        extract_path_param_names("http://[::1]:8080/v1/:_id/sub/:_id/"),
        vec!["_id"]
    );
    assert_eq!(
        extract_path_param_names("{{baseUrl}}/users/:userId/{{:notPathParam}}/posts/:postId"),
        vec!["userId", "postId"]
    );
    assert_eq!(
        extract_path_param_names("https://api.example.com/v1/books:batchGet"),
        Vec::<String>::new()
    );
    assert_eq!(
        extract_path_param_names("https://api.example.com/v1/:8080"),
        Vec::<String>::new()
    );
    assert_eq!(
        extract_path_param_names("https://api.example.com:8080?x=:foo#y=:bar"),
        Vec::<String>::new()
    );
    assert_eq!(
        extract_path_param_names("{{baseUrl}}"),
        Vec::<String>::new()
    );
}

// ---------------------------------------------------------------------------
// 3. Path parameters wire encoding, validation, snippets & Postman mapping
// ---------------------------------------------------------------------------

#[tokio::test]
async fn path_params_encode_wire_segments_and_validate_missing_or_empty() {
    let server = LoopbackServer::start().await;
    let mut collection = Collection::new("PathParams");
    let mut req = Request::new(
        "Get Item",
        HttpMethod::Get,
        server.url("/users/:userId/items/:itemId?limit=5"),
    );
    req.path_params = vec![
        Param::new("userId", "alice/1"),
        Param::new("itemId", "{{itemVal}}"),
    ];
    collection.items.push(Item::Request(req.clone()));

    let mut env = Environment::new("Dev");
    env.variables.push(Variable::new("itemVal", "item 2?#%"));

    let result =
        execute_single_request(&collection, Some(&env), &req, &RunConfig::default(), None).await;
    assert_eq!(result.status, RequestStatus::Passed, "{result:?}");
    let body: Value = result.response.as_ref().unwrap().json().unwrap();
    assert_eq!(
        body["raw_path"].as_str(),
        Some("/users/alice%2F1/items/item%202%3F%23%25")
    );
    assert_eq!(body["raw_query"].as_str(), Some("limit=5"));

    // Missing path param -> ErrorKind::Input & CLI exit code 5.
    let mut missing_req = req.clone();
    missing_req.path_params = vec![Param::new("userId", "alice")];
    let mut missing_col = Collection::new("MissingPath");
    missing_col.items.push(Item::Request(missing_req.clone()));
    let plan = plan_run(&missing_col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(
        report.requests[0].error.as_ref().unwrap().kind,
        ErrorKind::Input
    );
    assert_eq!(classify_exit(&report), ExitCode::MissingVariable);

    // Empty path param -> ErrorKind::Input & CLI exit code 5.
    let mut empty_req = req.clone();
    empty_req.path_params = vec![Param::new("userId", "alice"), Param::new("itemId", "")];
    let err = prepare_request(&empty_req, &collection, &[], &VariableScope::new()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);

    // Disabled path param -> ErrorKind::Input.
    let mut disabled_req = req.clone();
    disabled_req.path_params = vec![
        Param::new("userId", "alice"),
        Param::new("itemId", "123").disabled(),
    ];
    let err = prepare_request(&disabled_req, &collection, &[], &VariableScope::new()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);

    // Missing template variable inside path_params -> MissingVariable with PathParam location.
    let err = prepare_request(&req, &collection, &[], &VariableScope::new()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::MissingVariable);
    let missing = missing_variables_from_error(&err);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].name, "itemVal");
    assert_eq!(missing[0].location, VariableLocation::PathParam);
    assert_eq!(missing[0].field, "path_params[1].value");
}

#[test]
fn all_six_snippets_and_curl_encode_and_redact_path_params() {
    let mut req = Request::new(
        "Snippet Path",
        HttpMethod::Get,
        "https://api.example.com/users/:userId/tokens/:secretTok/ref/:tplId",
    );
    req.path_params = vec![
        Param::new("userId", "alice/1"),
        Param::new("secretTok", "TOP_SECRET/PATH_99").secret(),
        Param::new("tplId", "{{targetId}}"),
    ];
    req.query = vec![Param::new("limit", "10")];

    let redactor = Redactor::new();
    for target in SnippetTarget::ALL {
        let redacted = generate_snippet(
            &req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: true,
            },
        );
        assert!(
            redacted.contains("alice%2F1"),
            "{target:?} missing encoded userId:\n{redacted}"
        );
        assert!(
            redacted.contains(REDACTED_PLACEHOLDER),
            "{target:?} missing redacted placeholder:\n{redacted}"
        );
        assert!(
            !redacted.contains("TOP_SECRET"),
            "{target:?} leaked secret path param:\n{redacted}"
        );
        assert!(
            redacted.contains("{{targetId}}"),
            "{target:?} corrupted template path param:\n{redacted}"
        );

        let plain = generate_snippet(
            &req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: false,
            },
        );
        assert!(
            plain.contains("TOP_SECRET%2FPATH_99"),
            "{target:?} missing encoded plaintext secret:\n{plain}"
        );
    }

    let curl = export_curl_with_context(&req, &Auth::None, &redactor, CurlExportOptions::default());
    assert!(curl.contains("alice%2F1"), "{curl}");
    assert!(!curl.contains("TOP_SECRET"), "{curl}");
}

#[test]
fn postman_url_variable_maps_to_path_params_and_roundtrips() {
    let postman = json!({
        "info": {
            "name": "PathCol",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{
            "name": "Get User",
            "request": {
                "method": "GET",
                "url": {
                    "raw": "https://api.example.com/users/:userId/docs/:docId?page=1",
                    "query": [{"key": "page", "value": "1"}],
                    "variable": [
                        {"key": "userId", "value": "alice/1"},
                        {"key": "docId", "value": "sec-doc", "type": "secret"}
                    ]
                }
            }
        }]
    });
    let imported = import_collection_json(&postman.to_string()).expect("import");
    assert!(
        imported.warnings.is_empty(),
        "expected zero warnings: {:?}",
        imported.warnings
    );
    let req = imported.collection.items[0].as_request().unwrap();
    assert_eq!(req.url, "https://api.example.com/users/:userId/docs/:docId");
    assert_eq!(
        req.path_params,
        vec![
            Param::new("userId", "alice/1"),
            Param::new("docId", "sec-doc").secret(),
        ]
    );

    // Export (redacted by default) and re-import round-trip.
    let exported = export_collection_json(&imported.collection).expect("export");
    assert!(!exported.contains("sec-doc"), "exported leaked secret");
    let reimported = import_collection_json(&exported).expect("reimport");
    let req2 = reimported.collection.items[0].as_request().unwrap();
    assert_eq!(req2.path_params.len(), 2);
    assert_eq!(req2.path_params[0], Param::new("userId", "alice/1"));
    assert_eq!(req2.path_params[1].key, "docId");
    assert!(req2.path_params[1].secret);
    assert_eq!(req2.path_params[1].value, REDACTED_PLACEHOLDER);
}

// ---------------------------------------------------------------------------
// 4. Built-in dynamic variables & single-pass redaction consistency
// ---------------------------------------------------------------------------

#[test]
fn all_nine_builtin_dynamic_variables_resolve_and_unknown_dollar_fails() {
    assert_eq!(BUILTIN_DYNAMIC_VARIABLES.len(), 9);
    let scope = VariableScope::new();

    let uuid_v = resolve_str("{{$uuid}}", &scope).expect("$uuid");
    let guid_v = resolve_str("{{$guid}}", &scope).expect("$guid");
    assert!(Uuid::parse_str(&uuid_v).is_ok(), "invalid uuid: {uuid_v}");
    assert!(Uuid::parse_str(&guid_v).is_ok(), "invalid guid: {guid_v}");
    assert_ne!(uuid_v, guid_v);

    let ts: u64 = resolve_str("{{$timestamp}}", &scope)
        .expect("$timestamp")
        .parse()
        .expect("numeric timestamp");
    let ts_ms: u128 = resolve_str("{{$timestampMs}}", &scope)
        .expect("$timestampMs")
        .parse()
        .expect("numeric timestampMs");
    assert!(ts > 1_700_000_000);
    assert!(ts_ms >= (ts as u128) * 1000);

    let iso = resolve_str("{{$isoTimestamp}}", &scope).expect("$isoTimestamp");
    assert!(
        iso.ends_with('Z') && iso.contains('T') && iso.len() == 24,
        "{iso}"
    );

    for _ in 0..20 {
        let n: u32 = resolve_str("{{$randomInt}}", &scope)
            .expect("$randomInt")
            .parse()
            .expect("u32");
        assert!(n <= 1000, "out of range: {n}");
    }

    let rstr = resolve_str("{{$randomString}}", &scope).expect("$randomString");
    assert_eq!(rstr.len(), 16);
    assert!(rstr.chars().all(|c| c.is_ascii_alphanumeric()), "{rstr}");

    let email = resolve_str("{{$randomEmail}}", &scope).expect("$randomEmail");
    assert!(
        email.starts_with("user_") && email.ends_with("@example.com") && email.len() == 25,
        "{email}"
    );

    let rbool = resolve_str("{{$randomBoolean}}", &scope).expect("$randomBoolean");
    assert!(rbool == "true" || rbool == "false", "{rbool}");

    // User scope shadows built-in dynamic variable.
    let shadowed = VariableScope::from_pairs([("$uuid", "custom-uuid-override")]);
    assert_eq!(
        resolve_str("{{$uuid}}", &shadowed).unwrap(),
        "custom-uuid-override"
    );

    // Unknown `$` variable fails with Missing.
    let err = resolve_str("{{$doesNotExist}}", &scope).unwrap_err();
    assert_eq!(
        err,
        kitepost_core::template::TemplateFailure::Missing(vec!["$doesNotExist".to_string()])
    );
}

#[tokio::test]
async fn dynamic_variables_in_secret_fields_are_evaluated_once_and_redacted_consistently() {
    let server = LoopbackServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let mut env = Environment::new("Dev");
    env.variables
        .push(Variable::new("dynEnvToken", "env-{{$uuid}}").secret());
    workspace.save_environment(env.clone()).unwrap();

    let mut col = Collection::new("DynSecrets");
    let mut req = Request::new("SecretDyn", HttpMethod::Post, server.url("/secret/:seg"));
    req.path_params = vec![Param::new("seg", "p/{{$randomString}}").secret()];
    req.query = vec![Param::new("sig", "q-{{$randomString}}").secret()];
    req.headers = vec![
        Param::new("X-Dyn-Secret", "hdr-{{$uuid}}").secret(),
        Param::new("X-Env-Secret", "{{dynEnvToken}}"),
        Param::new("X-Public-Id", "{{$uuid}}"),
    ];
    req.auth = Auth::Bearer {
        token: "{{$uuid}}".to_string(),
    };
    req.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"ts":"{{$timestamp}}","id":"{{$uuid}}"}"#.to_string(),
    };
    col.items.push(Item::Request(req));
    workspace.save_collection(col.clone()).unwrap();

    let plan = plan_run(&col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1, "{:?}", report.requests[0].error);
    record_run_history(&mut workspace, &report).unwrap();

    let res = &report.requests[0];
    let echoed: Value = res.response.as_ref().unwrap().json().unwrap();
    let wire_path = echoed["raw_path"].as_str().unwrap();
    let wire_query = echoed["raw_query"].as_str().unwrap();
    let wire_hdr_secret = echoed["headers"]["x-dyn-secret"].as_str().unwrap();
    let wire_env_secret = echoed["headers"]["x-env-secret"].as_str().unwrap();
    let wire_bearer = echoed["headers"]["authorization"]
        .as_str()
        .unwrap()
        .strip_prefix("Bearer ")
        .unwrap();
    let wire_public_uuid = echoed["headers"]["x-public-id"].as_str().unwrap();

    // Confirm server received real dynamically generated values.
    assert!(Uuid::parse_str(wire_bearer).is_ok(), "{wire_bearer}");
    assert!(
        Uuid::parse_str(wire_public_uuid).is_ok(),
        "{wire_public_uuid}"
    );
    assert!(wire_hdr_secret.starts_with("hdr-"), "{wire_hdr_secret}");
    assert!(wire_env_secret.starts_with("env-"), "{wire_env_secret}");
    let wire_seg_encoded = wire_path.strip_prefix("/secret/").unwrap();
    assert!(wire_seg_encoded.starts_with("p%2F"), "{wire_seg_encoded}");
    let wire_sig = wire_query.strip_prefix("sig=").unwrap();
    assert!(wire_sig.starts_with("q-"), "{wire_sig}");

    // Now verify NONE of the 5 dynamic secret values appear in sent_request,
    // timeline, JSON/text report, or history files!
    let sent_json = serde_json::to_string(&res.sent_request).unwrap();
    let timeline_json = serde_json::to_string(&res.timeline).unwrap();
    let ci_json = render(&report, ReportFormat::Json).unwrap();
    let ci_text = render(&report, ReportFormat::Text).unwrap();

    for secret in [
        wire_hdr_secret,
        wire_env_secret,
        wire_bearer,
        wire_seg_encoded,
        wire_sig,
    ] {
        assert!(
            !sent_json.contains(secret),
            "secret {secret} leaked in sent_request: {sent_json}"
        );
        assert!(
            !timeline_json.contains(secret),
            "secret {secret} leaked in timeline: {timeline_json}"
        );
        assert!(
            !ci_json.contains(secret),
            "secret {secret} leaked in CI JSON: {ci_json}"
        );
        assert!(
            !ci_text.contains(secret),
            "secret {secret} leaked in CI text: {ci_text}"
        );
    }
    // Public (non-secret) dynamic UUID remains visible in sent_request & timeline!
    assert!(sent_json.contains(wire_public_uuid), "{sent_json}");
    assert!(timeline_json.contains(wire_public_uuid), "{timeline_json}");

    // History files must not contain secrets or timeline.
    for entry in fs::read_dir(temp.path().join("history")).unwrap() {
        let content = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!content.contains("timeline"));
        for secret in [wire_hdr_secret, wire_env_secret, wire_bearer, wire_sig] {
            assert!(!content.contains(secret), "leaked in history: {content}");
        }
    }

    // Second run produces fresh distinct UUIDs.
    let report2 = run_batch(&plan, None).await;
    let echoed2: Value = report2.requests[0]
        .response
        .as_ref()
        .unwrap()
        .json()
        .unwrap();
    assert_ne!(
        echoed2["headers"]["x-public-id"].as_str(),
        Some(wire_public_uuid)
    );

    // Failed transport (closed port) with dynamic secret path param must still
    // redact the exact dynamically generated value in sent_request, timeline and error.
    let unused_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unused_addr = unused_listener.local_addr().unwrap();
    drop(unused_listener);
    let mut fail_req = Request::new(
        "ClosedPortDynSecret",
        HttpMethod::Get,
        format!("http://{unused_addr}/secret/:seg"),
    );
    fail_req.path_params = vec![Param::new("seg", "dynfail-{{$uuid}}").secret()];
    fail_req.auth = Auth::Bearer {
        token: "bear-{{$uuid}}".to_string(),
    };
    let fail_res =
        execute_single_request(&col, Some(&env), &fail_req, &RunConfig::default(), None).await;
    assert_eq!(fail_res.status, RequestStatus::Failed);
    let fail_sent = fail_res.sent_request.as_ref().expect("fail sent_request");
    assert!(
        fail_sent
            .url
            .ends_with(&format!("/secret/{REDACTED_PLACEHOLDER}")),
        "dynamic secret path param not redacted on failed send: {}",
        fail_sent.url
    );
    assert!(!fail_sent.url.contains("dynfail-"), "{}", fail_sent.url);
    let fail_tl = fail_res.timeline.as_ref().expect("fail timeline");
    let fail_tl_json = serde_json::to_string(fail_tl).unwrap();
    assert!(!fail_tl_json.contains("dynfail-"), "{fail_tl_json}");
    assert!(!fail_tl_json.contains("bear-"), "{fail_tl_json}");
    let fail_err_msg = &fail_res.error.as_ref().unwrap().message;
    assert!(!fail_err_msg.contains("dynfail-"), "{fail_err_msg}");
}

// ---------------------------------------------------------------------------
// 5. Full RequestTimeline: multi-hop redirects, cookies, scripts & failures
// ---------------------------------------------------------------------------

#[tokio::test]
async fn timeline_captures_multihop_redirects_cookies_scripts_and_excludes_ci_json() {
    let server = LoopbackServer::start().await;
    let temp = TempDir::new().unwrap();
    let mut workspace = Workspace::open(temp.path()).unwrap();

    let mut env = Environment::new("Dev");
    env.variables
        .push(Variable::new("apiSecret", "INITIAL_SECRET").secret());
    workspace.save_environment(env.clone()).unwrap();

    let mut col = Collection::new("TimelineCol");
    let mut req = Request::new("MultiHop", HttpMethod::Get, server.url("/hop1"));
    req.auth = Auth::Bearer {
        token: "BEARER_TIMELINE_SECRET_888".to_string(),
    };
    req.headers
        .push(Param::new("X-Custom-Secret", "CUSTOM_HEADER_SECRET_777").secret());
    req.scripts.push_pre_request(
        r#"
        pm.variables.set("traceKey", "trace-value-1");
        pm.environment.set("apiSecret", "UPDATED_SECRET_999");
        "#,
    );
    req.scripts.push_post_response(
        r#"
        pm.variables.set("postDone", "yes");
        pm.test("status 200", () => pm.response.to.have.status(200));
        pm.test("both cookies received", () => {
            const body = pm.response.json();
            pm.expect(body.has_sid).to.eql(true);
            pm.expect(body.has_step2).to.eql(true);
        });
        "#,
    );
    col.items.push(Item::Request(req));
    workspace.save_collection(col.clone()).unwrap();

    let plan = plan_run(&col, None, Some(&env), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1, "{:?}", report.requests[0]);

    let res = &report.requests[0];
    let timeline = res.timeline.as_ref().expect("timeline populated");
    assert!(timeline.error_stage.is_none());

    // Pre-script stage records key names ONLY, never values.
    let pre = timeline.pre_script.as_ref().expect("pre_script stage");
    assert_eq!(pre.executed_scripts, 1);
    assert_eq!(pre.error_count, 0);
    assert!(pre.changed_variable_keys.contains(&"traceKey".to_string()));
    assert!(pre.changed_variable_keys.contains(&"apiSecret".to_string()));

    // 3 HTTP hops: /hop1 (302) -> /hop2 (302) -> /hop3 (200).
    assert_eq!(timeline.hops.len(), 3, "{:?}", timeline.hops);
    assert_eq!(timeline.hops[0].index, 1);
    assert_eq!(timeline.hops[0].status, Some(302));
    assert_eq!(timeline.hops[0].redirect_location.as_deref(), Some("/hop2"));
    assert_eq!(timeline.hops[0].set_cookie_names, vec!["sid"]);
    assert!(timeline.hops[0].attached_cookie_names.is_empty());

    assert_eq!(timeline.hops[1].index, 2);
    assert_eq!(timeline.hops[1].status, Some(302));
    assert_eq!(timeline.hops[1].redirect_location.as_deref(), Some("/hop3"));
    assert_eq!(timeline.hops[1].attached_cookie_names, vec!["sid"]);
    assert_eq!(timeline.hops[1].set_cookie_names, vec!["step2"]);

    assert_eq!(timeline.hops[2].index, 3);
    assert_eq!(timeline.hops[2].status, Some(200));
    assert!(timeline.hops[2].redirect_location.is_none());
    assert!(timeline.hops[2]
        .attached_cookie_names
        .contains(&"sid".to_string()));
    assert!(timeline.hops[2]
        .attached_cookie_names
        .contains(&"step2".to_string()));

    // Post-script stage records assertion counts & changed keys.
    let post = timeline.post_script.as_ref().expect("post_script stage");
    assert_eq!(post.executed_scripts, 1);
    assert_eq!(post.error_count, 0);
    assert_eq!(post.assertions_passed, 2);
    assert_eq!(post.assertions_failed, 0);
    assert!(post.changed_variable_keys.contains(&"postDone".to_string()));

    // Zero secret leakage across entire serialized timeline.
    let timeline_json = serde_json::to_string(timeline).unwrap();
    for secret in [
        "BEARER_TIMELINE_SECRET_888",
        "CUSTOM_HEADER_SECRET_777",
        "COOKIE_SECRET_111",
        "COOKIE_SECRET_222",
        "UPDATED_SECRET_999",
        "trace-value-1",
    ] {
        assert!(
            !timeline_json.contains(secret),
            "secret/value {secret} leaked in timeline: {timeline_json}"
        );
    }
    // Set-Cookie response header in timeline preserves cookie name & attributes while redacting value.
    let hop1_set_cookie = timeline.hops[0]
        .response_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, v)| v.as_str())
        .expect("hop1 set-cookie header");
    assert!(
        hop1_set_cookie.contains(&format!("sid={REDACTED_PLACEHOLDER}")),
        "{hop1_set_cookie}"
    );
    assert!(hop1_set_cookie.contains("HttpOnly"), "{hop1_set_cookie}");

    // CI JSON report must NOT include `timeline` or `sent_request`.
    let ci_json = render(&report, ReportFormat::Json).unwrap();
    let parsed: Value = serde_json::from_str(&ci_json).unwrap();
    assert!(parsed["requests"][0].get("timeline").is_none());
    assert!(parsed["requests"][0].get("sent_request").is_none());
}

#[tokio::test]
async fn timeline_preserves_partial_hops_on_timeout_cancel_tls_and_preflight_errors() {
    let server = LoopbackServer::start().await;
    let col = Collection::new("FailureTimeline");

    // 1. Mid-redirect timeout: hop 1 (302) succeeds, hop 2 (/slow) times out.
    let timeout_req = Request::new(
        "TimeoutMidRedirect",
        HttpMethod::Get,
        server.url("/hop1-to-slow"),
    );
    let res = execute_single_request(
        &col,
        None,
        &timeout_req,
        &RunConfig::default().with_timeout_ms(180),
        None,
    )
    .await;
    assert_eq!(res.error.as_ref().unwrap().kind, ErrorKind::Timeout);
    let tl = res.timeline.as_ref().expect("timeout timeline");
    assert_eq!(tl.error_stage.as_deref(), Some("http"));
    assert_eq!(tl.hops.len(), 2, "{:?}", tl.hops);
    assert_eq!(tl.hops[0].status, Some(302));
    assert!(tl.hops[0].error.is_none());
    assert!(tl.hops[1].status.is_none());
    assert!(tl.hops[1].error.is_some());

    // 2. Mid-redirect cancellation: hop 1 (302) succeeds, hop 2 (/slow) cancelled.
    let cancel = CancelToken::new();
    let cancel_trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        cancel_trigger.cancel();
    });
    let res = execute_single_request(
        &col,
        None,
        &timeout_req,
        &RunConfig::default(),
        Some(cancel),
    )
    .await;
    assert_eq!(res.status, RequestStatus::Cancelled);
    assert_eq!(res.error.as_ref().unwrap().kind, ErrorKind::Cancelled);
    let tl = res.timeline.as_ref().expect("cancel timeline");
    assert_eq!(tl.error_stage.as_deref(), Some("http"));
    assert_eq!(tl.hops.len(), 2, "{:?}", tl.hops);
    assert_eq!(tl.hops[0].status, Some(302));
    assert!(tl.hops[1].error.is_some());

    // 3. TLS certificate verification failure captures failed hop 1.
    let tls_server = SelfSignedTlsServer::start().await;
    let mut tls_req = Request::new("TlsFail", HttpMethod::Get, tls_server.url("/"));
    tls_req.http_options = Some(HttpOptions {
        verify_tls: Some(true),
        ..Default::default()
    });
    let res = execute_single_request(&col, None, &tls_req, &RunConfig::default(), None).await;
    assert_eq!(res.error.as_ref().unwrap().kind, ErrorKind::Tls);
    let tl = res.timeline.as_ref().expect("tls timeline");
    assert_eq!(tl.error_stage.as_deref(), Some("http"));
    assert_eq!(tl.hops.len(), 1, "{:?}", tl.hops);
    assert!(tl.hops[0].status.is_none());
    assert!(tl.hops[0].error.is_some());

    // 4. Prepare failure (unknown `$` variable) records `error_stage = "prepare"` and 0 hops.
    let bad_var_req = Request::new("BadVar", HttpMethod::Get, server.url("/echo?x={{$nope}}"));
    let res = execute_single_request(&col, None, &bad_var_req, &RunConfig::default(), None).await;
    assert_eq!(res.error.as_ref().unwrap().kind, ErrorKind::MissingVariable);
    let tl = res.timeline.as_ref().expect("prepare timeline");
    assert_eq!(tl.error_stage.as_deref(), Some("prepare"));
    assert!(tl.hops.is_empty());

    // 5. Pre-request script failure records `error_stage = "pre_script"` and 0 hops.
    let mut bad_pre_req = Request::new("BadPre", HttpMethod::Get, server.url("/echo"));
    bad_pre_req
        .scripts
        .push_pre_request("throw new Error('boom');");
    let res = execute_single_request(&col, None, &bad_pre_req, &RunConfig::default(), None).await;
    assert_eq!(res.script_errors.len(), 1);
    let tl = res.timeline.as_ref().expect("pre_script timeline");
    assert_eq!(tl.error_stage.as_deref(), Some("pre_script"));
    assert_eq!(tl.pre_script.as_ref().unwrap().error_count, 1);
    assert!(tl.hops.is_empty());
}

// ---------------------------------------------------------------------------
// 6. Rework regression tests: UTF-8/Chinese URLs & structural header redaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn non_ascii_utf8_urls_with_and_without_path_params_never_panic() {
    // Direct extraction on Chinese / multi-byte URLs (path, host, query, fragment, templates).
    assert_eq!(
        extract_path_param_names("https://example.com/用户/:userId/文章/:postId?标签=测试#段落"),
        vec!["userId", "postId"]
    );
    assert_eq!(
        extract_path_param_names("https://example.com/用户"),
        Vec::<String>::new()
    );
    assert_eq!(
        extract_path_param_names("https://例子.测试:8080/路径/:id"),
        vec!["id"]
    );
    assert_eq!(
        extract_path_param_names("{{基址}}/用户/:userId/{{模板}}?键=值"),
        vec!["userId"]
    );

    // Direct substitution on Chinese URLs with and without `:param`.
    assert_eq!(
        substitute_path_params(
            "https://example.com/用户/:userId",
            &[Param::new("userId", "张三/1")]
        )
        .unwrap(),
        "https://example.com/用户/%E5%BC%A0%E4%B8%89%2F1"
    );
    assert_eq!(
        substitute_path_params("https://example.com/用户", &[]).unwrap(),
        "https://example.com/用户"
    );

    // cURL export & all 6 snippet targets on Chinese URLs (with & without `:param`).
    let mut with_param = Request::new(
        "中文路径参数",
        HttpMethod::Get,
        "https://example.com/用户/:userId",
    );
    with_param.path_params = vec![Param::new("userId", "张三/1")];
    let without_param = Request::new("中文无参数", HttpMethod::Get, "https://example.com/用户");
    let redactor = Redactor::new();

    assert!(export_curl(&with_param).contains("%E5%BC%A0%E4%B8%89%2F1"));
    assert!(export_curl(&without_param).contains("用户"));
    for target in SnippetTarget::ALL {
        let code_with = generate_snippet(
            &with_param,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(
            code_with.contains("%E5%BC%A0%E4%B8%89%2F1"),
            "{target:?} missing encoded UTF-8 param:\n{code_with}"
        );
        let code_without = generate_snippet(
            &without_param,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(!code_without.is_empty(), "{target:?} empty output");
    }

    // End-to-end wire request with Chinese path segments + `:param` on loopback server.
    let server = LoopbackServer::start().await;
    let col = Collection::new("Utf8Col");
    let mut wire_req = Request::new("中文发送", HttpMethod::Get, server.url("/用户/:userId"));
    wire_req.path_params = vec![Param::new("userId", "张三/1")];
    let res = execute_single_request(&col, None, &wire_req, &RunConfig::default(), None).await;
    assert_eq!(res.status, RequestStatus::Passed, "{res:?}");
    let body: Value = res.response.as_ref().unwrap().json().unwrap();
    assert_eq!(
        body["raw_path"].as_str(),
        Some("/%E7%94%A8%E6%88%B7/%E5%BC%A0%E4%B8%89%2F1")
    );

    let plain_utf8_req = Request::new("中文无参发送", HttpMethod::Get, server.url("/用户/列表"));
    let res2 =
        execute_single_request(&col, None, &plain_utf8_req, &RunConfig::default(), None).await;
    assert_eq!(res2.status, RequestStatus::Passed, "{res2:?}");
}

#[tokio::test]
async fn bearer_apikey_header_and_secret_headers_from_scripts_or_nonsecret_env_are_structurally_redacted(
) {
    let server = LoopbackServer::start().await;
    let mut env = Environment::new("Dev");
    // Deliberately NOT flagged `secret` to reproduce the exact leak scenario.
    env.variables
        .push(Variable::new("nonSecretApiKey", "NONSECRET_ENV_APIKEY_456"));
    env.variables
        .push(Variable::new("nonSecretBearer", "NONSECRET_ENV_BEARER_123"));
    env.variables
        .push(Variable::new("nonSecretHeaderVal", "NONSECRET_HDR_VAL_321"));

    // 1. Auth::Bearer populated by pre-request script `pm.variables.set` + multi-hop redirect.
    let col = Collection::new("AuthRedaction");
    let mut bearer_req = Request::new("ScriptBearer", HttpMethod::Get, server.url("/hop1"));
    bearer_req.auth = Auth::Bearer {
        token: "{{scriptBearer}}".to_string(),
    };
    bearer_req
        .scripts
        .push_pre_request(r#"pm.variables.set("scriptBearer", "SCRIPT_BEARER_TOKEN_XYZ");"#);
    let bearer_res =
        execute_single_request(&col, Some(&env), &bearer_req, &RunConfig::default(), None).await;
    assert_eq!(bearer_res.status, RequestStatus::Passed, "{bearer_res:?}");
    let bearer_sent = bearer_res.sent_request.as_ref().expect("sent_request");
    let bearer_tl = bearer_res.timeline.as_ref().expect("timeline");
    assert_eq!(bearer_tl.hops.len(), 3);
    for hop in &bearer_tl.hops {
        let auth_hdr = hop
            .request_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str());
        assert_eq!(
            auth_hdr,
            Some(format!("Bearer {REDACTED_PLACEHOLDER}").as_str()),
            "hop {} leaked bearer token: {:?}",
            hop.index,
            hop.request_headers
        );
    }
    let bearer_sent_json = serde_json::to_string(bearer_sent).unwrap();
    let bearer_tl_json = serde_json::to_string(bearer_tl).unwrap();
    assert!(!bearer_sent_json.contains("SCRIPT_BEARER_TOKEN_XYZ"));
    assert!(!bearer_tl_json.contains("SCRIPT_BEARER_TOKEN_XYZ"));

    // 2. Auth::ApiKey(Header) populated by non-secret env var + secret:true header populated by script.
    let mut apikey_req = Request::new("HeaderApiKey", HttpMethod::Get, server.url("/echo"));
    apikey_req.auth = Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key: "X-API-Key".to_string(),
        value: "{{nonSecretApiKey}}".to_string(),
    };
    apikey_req.headers = vec![
        Param::new("X-Private-Secret", "{{scriptSecretHdr}}").secret(),
        Param::new("X-Env-Secret-Hdr", "{{nonSecretHeaderVal}}").secret(),
        Param::new("Authorization", "Bearer {{nonSecretBearer}}"),
    ];
    apikey_req
        .scripts
        .push_pre_request(r#"pm.variables.set("scriptSecretHdr", "SCRIPT_PRIVATE_HDR_999");"#);

    let apikey_res =
        execute_single_request(&col, Some(&env), &apikey_req, &RunConfig::default(), None).await;
    assert_eq!(apikey_res.status, RequestStatus::Passed, "{apikey_res:?}");

    // Server actually received the real plaintext values on the wire.
    let echoed: Value = apikey_res.response.as_ref().unwrap().json().unwrap();
    assert_eq!(
        echoed["headers"]["x-api-key"].as_str(),
        Some("NONSECRET_ENV_APIKEY_456")
    );
    assert_eq!(
        echoed["headers"]["x-private-secret"].as_str(),
        Some("SCRIPT_PRIVATE_HDR_999")
    );
    assert_eq!(
        echoed["headers"]["x-env-secret-hdr"].as_str(),
        Some("NONSECRET_HDR_VAL_321")
    );
    assert_eq!(
        echoed["headers"]["authorization"].as_str(),
        Some("Bearer NONSECRET_ENV_BEARER_123")
    );

    // Neither sent_request nor timeline.hops[*].request_headers may leak any of those values.
    let sent = apikey_res.sent_request.as_ref().expect("sent_request");
    let tl = apikey_res.timeline.as_ref().expect("timeline");
    assert_eq!(tl.hops.len(), 1);
    for headers in [&sent.headers, &tl.hops[0].request_headers] {
        let find_hdr = |target: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(target))
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(find_hdr("x-api-key"), Some(REDACTED_PLACEHOLDER));
        assert_eq!(find_hdr("x-private-secret"), Some(REDACTED_PLACEHOLDER));
        assert_eq!(find_hdr("x-env-secret-hdr"), Some(REDACTED_PLACEHOLDER));
        assert_eq!(
            find_hdr("authorization"),
            Some(format!("Bearer {REDACTED_PLACEHOLDER}").as_str())
        );
    }
    let sent_json = serde_json::to_string(sent).unwrap();
    let tl_json = serde_json::to_string(tl).unwrap();
    for forbidden in [
        "NONSECRET_ENV_APIKEY_456",
        "SCRIPT_PRIVATE_HDR_999",
        "NONSECRET_HDR_VAL_321",
        "NONSECRET_ENV_BEARER_123",
    ] {
        assert!(
            !sent_json.contains(forbidden),
            "leaked {forbidden} in {sent_json}"
        );
        assert!(
            !tl_json.contains(forbidden),
            "leaked {forbidden} in {tl_json}"
        );
    }
}
