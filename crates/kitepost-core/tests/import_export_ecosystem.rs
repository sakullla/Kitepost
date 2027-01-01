//! Integration tests for T2 ecosystem capabilities:
//! - Offline import format detection (`import_detect`)
//! - Insomnia v4 JSON & YAML import with atomic conflict pre-check (`import_insomnia`)
//! - HAR 1.2 import with static asset / browser noise header filtering & auto-secret marking (`import_har`)
//! - Redacted Markdown API documentation export (`export_markdown`)

use std::fs;
use std::net::SocketAddr;

use axum::extract::{Path as AxumPath, Query};
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use kitepost_core::error::ErrorKind;
use kitepost_core::export_markdown::{
    export_collection_markdown, export_folder_markdown, MarkdownExportOptions,
};
use kitepost_core::import_detect::{
    detect_import_format, inspect_import_file, inspect_import_text, DetectedImportFormat,
};
use kitepost_core::import_har::{
    import_har_file_into_workspace, import_har_into_workspace, import_har_text, HarImportOptions,
};
use kitepost_core::import_insomnia::{
    import_insomnia_file_into_workspace, import_insomnia_into_workspace, import_insomnia_text,
};
use kitepost_core::model::{
    ApiKeyLocation, Auth, Collection, Environment, Folder, FormPart, HttpMethod, Item, Param,
    Request, RequestBody, Variable,
};
use kitepost_core::redact::{Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::runner::{plan_run, run_batch, RunConfig};
use kitepost_core::store::Workspace;
use serde_json::{json, Value};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Format Detection Tests
// ---------------------------------------------------------------------------

#[test]
fn detect_all_supported_formats_and_unknown() {
    let postman_col = r#"{
        "info": {
            "name": "Orders API",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [
            { "name": "List", "request": { "method": "GET", "url": "https://example.com/orders" } }
        ]
    }"#;
    let info = inspect_import_text("orders.json", postman_col);
    assert_eq!(info.format, DetectedImportFormat::PostmanCollection);
    assert_eq!(info.name.as_deref(), Some("Orders API"));
    assert_eq!(info.item_count, Some(1));

    let postman_env = r#"{
        "name": "Staging",
        "_postman_variable_scope": "environment",
        "values": [{ "key": "baseUrl", "value": "https://staging.example.com" }]
    }"#;
    let info = inspect_import_text("staging.json", postman_env);
    assert_eq!(info.format, DetectedImportFormat::PostmanEnvironment);
    assert_eq!(info.name.as_deref(), Some("Staging"));
    assert_eq!(info.item_count, Some(1));

    let openapi_yaml = r#"
openapi: 3.0.3
info:
  title: Petstore
  version: "1.0"
paths:
  /pets:
    get:
      summary: List pets
    post:
      summary: Create pet
"#;
    let info = inspect_import_text("petstore.yaml", openapi_yaml);
    assert_eq!(info.format, DetectedImportFormat::OpenApi);
    assert_eq!(info.name.as_deref(), Some("Petstore"));
    assert_eq!(info.item_count, Some(2));

    let swagger_json =
        r#"{"swagger":"2.0","info":{"title":"Legacy"},"paths":{"/ping":{"get":{}}}}"#;
    assert_eq!(
        detect_import_format("swagger.json", swagger_json),
        DetectedImportFormat::OpenApi
    );

    let insomnia_yaml = r#"
_type: export
__export_format: 4
resources:
  - _id: wrk_1
    _type: workspace
    name: Insomnia Demo
  - _id: req_1
    parentId: wrk_1
    _type: request
    name: Ping
    method: GET
    url: https://example.com/ping
"#;
    let info = inspect_import_text("insomnia.yaml", insomnia_yaml);
    assert_eq!(info.format, DetectedImportFormat::Insomnia);
    assert_eq!(info.name.as_deref(), Some("Insomnia Demo"));
    assert_eq!(info.item_count, Some(1));

    let har_json = r#"{
        "log": {
            "version": "1.2",
            "pages": [{ "id": "p1", "title": "https://app.example.com/dashboard" }],
            "entries": [{ "request": { "method": "GET", "url": "https://api.example.com/v1/me" } }]
        }
    }"#;
    let info = inspect_import_text("capture.har", har_json);
    assert_eq!(info.format, DetectedImportFormat::Har);
    assert_eq!(info.item_count, Some(1));

    assert_eq!(
        detect_import_format("empty.txt", "   "),
        DetectedImportFormat::Unknown
    );
    assert_eq!(
        detect_import_format("random.json", r#"{"hello":"world"}"#),
        DetectedImportFormat::Unknown
    );

    // inspect_import_file reads from disk without side effects
    let dir = TempDir::new().unwrap();
    let file_path = dir.path().join("spec.yaml");
    fs::write(&file_path, openapi_yaml).unwrap();
    let file_info = inspect_import_file(&file_path).unwrap();
    assert_eq!(file_info.format, DetectedImportFormat::OpenApi);
    assert_eq!(file_info.name.as_deref(), Some("Petstore"));
}

// ---------------------------------------------------------------------------
// Insomnia v4 Import Tests
// ---------------------------------------------------------------------------

fn sample_insomnia_json() -> String {
    json!({
        "_type": "export",
        "__export_format": 4,
        "resources": [
            {
                "_id": "wrk_main",
                "_type": "workspace",
                "parentId": null,
                "name": "Acme Shop API",
                "description": "Shop workspace description"
            },
            {
                "_id": "env_base",
                "_type": "environment",
                "parentId": "wrk_main",
                "name": "Base Environment",
                "data": {
                    "base_url": "https://api.acme.test",
                    "auth": { "token": "base-token" }
                }
            },
            {
                "_id": "env_prod",
                "_type": "environment",
                "parentId": "env_base",
                "name": "Production",
                "data": {
                    "base_url": "https://prod.acme.test"
                }
            },
            {
                "_id": "fld_users",
                "_type": "request_group",
                "parentId": "wrk_main",
                "name": "Users",
                "description": "User endpoints",
                "metaSortKey": -200,
                "environment": { "role": "member" },
                "authentication": { "type": "bearer", "token": "{{ _.auth.token }}" }
            },
            {
                "_id": "req_second",
                "_type": "request",
                "parentId": "fld_users",
                "name": "Create User",
                "method": "POST",
                "url": "{{ _.base_url }}/users",
                "metaSortKey": 20,
                "headers": [
                    { "name": "Content-Type", "value": "application/json" },
                    { "name": "X-Tag", "value": "{% uuid 'v4' %}" }
                ],
                "body": {
                    "mimeType": "application/json",
                    "text": "{\"role\":\"{{ _.role }}\"}"
                },
                "authentication": { "type": "oauth2" },
                "preRequestScript": "console.log('hi')"
            },
            {
                "_id": "req_first",
                "_type": "request",
                "parentId": "fld_users",
                "name": "Get User",
                "description": "Fetch user details",
                "method": "GET",
                "url": "{{ _.base_url }}/users/:userId",
                "metaSortKey": 10,
                "pathParameters": [
                    { "name": "userId", "value": "42" }
                ],
                "parameters": [
                    { "name": "expand", "value": "profile", "disabled": false },
                    { "name": "debug", "value": "1", "disabled": true }
                ],
                "authentication": {
                    "type": "apikey",
                    "key": "X-API-Key",
                    "value": "demo-key",
                    "addTo": "header"
                }
            },
            {
                "_id": "grpc_1",
                "_type": "grpc_request",
                "parentId": "wrk_main",
                "name": "Unsupported gRPC"
            }
        ]
    })
    .to_string()
}

#[test]
fn import_insomnia_v4_json_maps_tree_order_templates_envs_and_warnings() {
    let imported = import_insomnia_text(&sample_insomnia_json()).unwrap();
    assert_eq!(imported.collections.len(), 1);
    let col = &imported.collections[0];
    assert_eq!(col.name, "Acme Shop API");
    assert_eq!(
        col.description.as_deref(),
        Some("Shop workspace description")
    );

    // Folder + metaSortKey ordering (req_first before req_second)
    assert_eq!(col.items.len(), 1);
    let Item::Folder(folder) = &col.items[0] else {
        panic!("expected Users folder");
    };
    assert_eq!(folder.name, "Users");
    assert_eq!(
        folder.auth,
        Auth::Bearer {
            token: "{{auth.token}}".to_string()
        }
    );
    assert_eq!(folder.variables.len(), 1);
    assert_eq!(folder.variables[0].key, "role");
    assert_eq!(folder.variables[0].value, "member");

    assert_eq!(folder.items.len(), 2);
    let Item::Request(first) = &folder.items[0] else {
        panic!("expected Get User first");
    };
    assert_eq!(first.name, "Get User");
    assert_eq!(first.url, "{{base_url}}/users/:userId");
    assert_eq!(first.path_params.len(), 1);
    assert_eq!(first.path_params[0].key, "userId");
    assert_eq!(first.path_params[0].value, "42");
    assert_eq!(first.query.len(), 2);
    assert!(first.query[0].enabled);
    assert!(!first.query[1].enabled);
    assert_eq!(
        first.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Header,
            key: "X-API-Key".to_string(),
            value: "demo-key".to_string(),
        }
    );

    let Item::Request(second) = &folder.items[1] else {
        panic!("expected Create User second");
    };
    assert_eq!(second.name, "Create User");
    assert_eq!(second.method, HttpMethod::Post);
    assert_eq!(
        second.body,
        RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: "{\"role\":\"{{role}}\"}".to_string(),
        }
    );

    // Environments: Base Environment + Production (inheriting auth.token and overriding base_url)
    assert_eq!(imported.environments.len(), 2);
    let prod = imported
        .environments
        .iter()
        .find(|e| e.name == "Production")
        .expect("Production env");
    assert_eq!(
        prod.variables
            .iter()
            .find(|v| v.key == "base_url")
            .map(|v| v.value.as_str()),
        Some("https://prod.acme.test")
    );
    assert_eq!(
        prod.variables
            .iter()
            .find(|v| v.key == "auth.token")
            .map(|v| v.value.as_str()),
        Some("base-token")
    );

    // Structured warnings for Nunjucks tag, oauth2, script, and grpc_request
    let reasons: Vec<&str> = imported
        .warnings
        .iter()
        .map(|w| w.reason.as_str())
        .collect();
    assert!(reasons.iter().any(|r| r.contains("Nunjucks")));
    assert!(reasons.iter().any(|r| r.contains("oauth2")));
    assert!(reasons.iter().any(|r| r.contains("preRequestScript")));
    assert!(reasons.iter().any(|r| r.contains("grpc_request")));
}

#[test]
fn import_insomnia_v4_yaml_and_depth_limit() {
    let yaml = r#"
_type: export
__export_format: 4
resources:
  - _id: wrk_yaml
    _type: workspace
    name: YAML Workspace
  - _id: req_form
    _type: request
    parentId: wrk_yaml
    name: Submit Form
    method: POST
    url: https://example.com/form
    body:
      mimeType: application/x-www-form-urlencoded
      params:
        - name: a
          value: "1"
"#;
    let imported = import_insomnia_text(yaml).unwrap();
    assert_eq!(imported.collections.len(), 1);
    assert_eq!(imported.collections[0].name, "YAML Workspace");
    let Item::Request(req) = &imported.collections[0].items[0] else {
        panic!("expected request");
    };
    assert_eq!(
        req.body,
        RequestBody::UrlEncoded {
            params: vec![Param::new("a", "1")]
        }
    );

    // Deeply nested YAML (> 64 levels) must be rejected cleanly
    let deep = format!("{}{}", "[".repeat(80), "]".repeat(80));
    let err = import_insomnia_text(&deep).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptData);
}

#[test]
fn import_insomnia_into_workspace_is_atomic_on_conflict() {
    let dir = TempDir::new().unwrap();
    let mut ws = Workspace::open(dir.path()).unwrap();

    // Pre-create an environment with name "Production" so the Insomnia batch collides on it,
    // while the collection "Acme Shop API" does NOT exist yet.
    ws.save_environment(Environment::new("Production")).unwrap();
    assert_eq!(ws.collections().len(), 0);
    assert_eq!(ws.environments().len(), 1);

    let err = import_insomnia_into_workspace(&mut ws, &sample_insomnia_json()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);

    // Anti-half-write guarantee: neither the collection nor "Base Environment" was written!
    assert_eq!(ws.collections().len(), 0);
    assert_eq!(ws.environments().len(), 1);
    let reopened = Workspace::open(dir.path()).unwrap();
    assert_eq!(reopened.collections().len(), 0);
    assert_eq!(reopened.environments().len(), 1);
}

#[tokio::test]
async fn imported_insomnia_collection_runs_against_loopback_server() {
    async fn get_user(
        AxumPath(user_id): AxumPath<String>,
        Query(q): Query<std::collections::HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Json<Value> {
        Json(json!({
            "userId": user_id,
            "expand": q.get("expand").cloned(),
            "apiKey": headers.get("x-api-key").and_then(|v| v.to_str().ok()),
        }))
    }

    let app = Router::new().route("/users/{user_id}", get(get_user));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let insomnia_doc = json!({
        "_type": "export",
        "__export_format": 4,
        "resources": [
            { "_id": "w1", "_type": "workspace", "name": "Live Loopback" },
            {
                "_id": "e1",
                "_type": "environment",
                "parentId": "w1",
                "name": "Local",
                "data": { "base_url": format!("http://{addr}") }
            },
            {
                "_id": "r1",
                "_type": "request",
                "parentId": "w1",
                "name": "Fetch User",
                "method": "GET",
                "url": "{{ _.base_url }}/users/:userId",
                "pathParameters": [{ "name": "userId", "value": "u-99" }],
                "parameters": [{ "name": "expand", "value": "roles" }],
                "authentication": {
                    "type": "apikey",
                    "key": "X-API-Key",
                    "value": "k-secret",
                    "addTo": "header"
                }
            }
        ]
    })
    .to_string();

    let dir = TempDir::new().unwrap();
    let file = dir.path().join("insomnia.json");
    fs::write(&file, insomnia_doc).unwrap();

    let ws_dir = TempDir::new().unwrap();
    let mut ws = Workspace::open(ws_dir.path()).unwrap();
    let imported = import_insomnia_file_into_workspace(&mut ws, &file).unwrap();
    assert_eq!(imported.collections.len(), 1);
    assert_eq!(imported.environments.len(), 1);

    let plan = plan_run(
        &imported.collections[0],
        None,
        Some(&imported.environments[0]),
        RunConfig::default(),
    )
    .unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 1, "report: {:?}", report.requests);
    assert_eq!(report.summary.failed, 0);
    let resp = report.requests[0].response.as_ref().expect("response");
    assert_eq!(resp.status, 200);
    let body: Value = resp.json().unwrap();
    assert_eq!(body["userId"], "u-99");
    assert_eq!(body["expand"], "roles");
    assert_eq!(body["apiKey"], "k-secret");

    handle.abort();
}

// ---------------------------------------------------------------------------
// HAR 1.2 Import Tests
// ---------------------------------------------------------------------------

fn sample_har_json() -> String {
    json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Chrome DevTools", "version": "120" },
            "pages": [{ "id": "page_1", "title": "https://app.example.com/home" }],
            "entries": [
                {
                    "request": {
                        "method": "GET",
                        "url": "https://app.example.com/static/app.css",
                        "headers": []
                    },
                    "response": { "status": 200, "content": { "mimeType": "text/css" } }
                },
                {
                    "request": {
                        "method": "GET",
                        "url": "https://app.example.com/logo.png",
                        "headers": []
                    },
                    "response": { "status": 200, "content": { "mimeType": "image/png" } }
                },
                {
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/v1/orders?status=open&limit=20",
                        "headers": [
                            { "name": ":method", "value": "POST" },
                            { "name": ":path", "value": "/v1/orders" },
                            { "name": "sec-ch-ua", "value": "\"Chromium\";v=\"120\"" },
                            { "name": "sec-fetch-mode", "value": "cors" },
                            { "name": "Host", "value": "api.example.com" },
                            { "name": "Authorization", "value": "Bearer super-secret-jwt" },
                            { "name": "X-API-Key", "value": "key-xyz-999" },
                            { "name": "Cookie", "value": "session_id=abc123" },
                            { "name": "Content-Type", "value": "application/json" }
                        ],
                        "queryString": [
                            { "name": "status", "value": "open" },
                            { "name": "limit", "value": "20" }
                        ],
                        "postData": {
                            "mimeType": "application/json",
                            "text": "{\"item\":\"kite\"}"
                        }
                    },
                    "response": { "status": 201, "content": { "mimeType": "application/json" } }
                },
                {
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/v1/orders?status=open&limit=20",
                        "headers": [],
                        "queryString": [
                            { "name": "status", "value": "open" },
                            { "name": "limit", "value": "20" }
                        ]
                    },
                    "response": { "status": 201, "content": { "mimeType": "application/json" } }
                }
            ]
        }
    })
    .to_string()
}

#[test]
fn import_har_filters_static_assets_noise_headers_and_marks_secrets() {
    let imported = import_har_text(&sample_har_json(), HarImportOptions::default()).unwrap();
    assert_eq!(imported.total_entries, 4);
    assert_eq!(imported.skipped_static_assets, 2);
    assert_eq!(imported.imported_entries, 2);
    assert_eq!(imported.collection.name, "HAR - app.example.com");

    let Item::Request(req) = &imported.collection.items[0] else {
        panic!("expected request");
    };
    assert_eq!(req.method, HttpMethod::Post);
    // Query string stripped from base URL and stored in query params without duplication
    assert_eq!(req.url, "https://api.example.com/v1/orders");
    assert_eq!(req.query.len(), 2);
    assert_eq!(req.query[0].key, "status");
    assert_eq!(req.query[0].value, "open");

    // Pseudo-headers and browser noise headers stripped
    assert!(!req.headers.iter().any(|h| h.key.starts_with(':')));
    assert!(!req
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("sec-ch-ua")));
    assert!(!req
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("sec-fetch-mode")));
    assert!(!req
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("host")));

    // Sensitive auth headers automatically flagged secret: true
    for sensitive in ["Authorization", "X-API-Key", "Cookie"] {
        let header = req
            .headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case(sensitive))
            .unwrap_or_else(|| panic!("missing header {sensitive}"));
        assert!(header.secret, "expected {sensitive} to be marked secret");
    }
    let ct = req
        .headers
        .iter()
        .find(|h| h.key.eq_ignore_ascii_case("Content-Type"))
        .unwrap();
    assert!(!ct.secret);

    // Body parsed
    assert_eq!(
        req.body,
        RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: "{\"item\":\"kite\"}".to_string(),
        }
    );

    // Deduplicate & disable static filter
    let all_with_dedup = import_har_text(
        &sample_har_json(),
        HarImportOptions {
            collection_name: Some("All Captured".to_string()),
            filter_static_assets: false,
            strip_browser_headers: false,
            deduplicate: true,
        },
    )
    .unwrap();
    assert_eq!(all_with_dedup.collection.name, "All Captured");
    assert_eq!(all_with_dedup.skipped_static_assets, 0);
    assert_eq!(all_with_dedup.skipped_duplicates, 1);
    assert_eq!(all_with_dedup.imported_entries, 3);
    // HTTP/2 pseudo-headers are still stripped even when strip_browser_headers=false
    let Item::Request(raw_req) = &all_with_dedup.collection.items[2] else {
        panic!("expected request");
    };
    assert!(!raw_req.headers.iter().any(|h| h.key.starts_with(':')));
    assert!(raw_req
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("sec-fetch-mode")));
    assert!(!all_with_dedup.warnings.is_empty());
}

#[test]
fn import_har_into_workspace_rejects_duplicate_collection_name() {
    let dir = TempDir::new().unwrap();
    let har_path = dir.path().join("traffic.har");
    fs::write(&har_path, sample_har_json()).unwrap();

    let ws_dir = TempDir::new().unwrap();
    let mut ws = Workspace::open(ws_dir.path()).unwrap();

    let first =
        import_har_file_into_workspace(&mut ws, &har_path, HarImportOptions::default()).unwrap();
    assert_eq!(first.collection.name, "traffic");
    assert_eq!(ws.collections().len(), 1);

    let err = import_har_into_workspace(
        &mut ws,
        &sample_har_json(),
        HarImportOptions {
            collection_name: Some("traffic".to_string()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(ws.collections().len(), 1);
}

// ---------------------------------------------------------------------------
// Markdown API Documentation Export Tests
// ---------------------------------------------------------------------------

#[test]
fn export_markdown_structures_docs_and_strictly_redacts_secrets_while_preserving_templates() {
    let mut collection = Collection::new("Payments API");
    collection.description = Some("Core payment endpoints for {{tenant}}.".to_string());
    collection
        .variables
        .push(Variable::new("baseUrl", "https://pay.example.com"));
    collection
        .variables
        .push(Variable::new("apiSecret", "sk_live_SUPER_SECRET_999").secret());
    collection.auth = Auth::Bearer {
        token: "raw-collection-bearer-secret".to_string(),
    };

    let mut folder = Folder::new("Charges");
    folder.description = Some("Manage card charges.".to_string());

    let mut req = Request::new(
        "Create Charge",
        HttpMethod::Post,
        "{{baseUrl}}/charges/:chargeId",
    );
    req.description = Some("Creates a charge using `{{apiSecret}}`.".to_string());
    req.path_params.push(Param::new("chargeId", "ch_101"));
    req.query.push(Param::new("dry_run", "false"));
    req.headers.push(Param::new("X-Tenant", "{{tenant}}"));
    req.headers
        .push(Param::new("X-Custom-Secret", "header-literal-secret").secret());
    req.headers.push(Param::new(
        "Cookie",
        "sid=cookie-literal-secret; theme=dark",
    ));
    req.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: "{\"amount\":100,\"token\":\"{{token}}\",\"leaked\":\"sk_live_SUPER_SECRET_999\"}"
            .to_string(),
    };

    let mut upload = Request::new("Upload Receipt", HttpMethod::Post, "{{baseUrl}}/receipts");
    upload.auth = Auth::None;
    upload.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("note", "invoice"),
            FormPart::file("file", "/tmp/receipt.pdf"),
        ],
    };

    folder.items.push(Item::Request(req));
    folder.items.push(Item::Request(upload));
    let folder_id = folder.id;
    collection.items.push(Item::Folder(folder));

    let mut extra_redactor = Redactor::new();
    extra_redactor.register_secret("env-only-secret-xyz");

    let md = export_collection_markdown(
        &collection,
        Some(&extra_redactor),
        MarkdownExportOptions::default(),
    );

    // Structural sections present
    assert!(md.contains("# Payments API"));
    assert!(md.contains("## 目录"));
    assert!(md.contains("## 集合变量"));
    assert!(md.contains("## Charges"));
    assert!(md.contains("### POST Create Charge"));
    assert!(md.contains("#### 路径参数"));
    assert!(md.contains("#### 查询参数"));
    assert!(md.contains("#### 请求头"));
    assert!(md.contains("#### 请求体 (`application/json`)"));
    assert!(md.contains("#### cURL 示例"));
    assert!(md.contains("```bash\ncurl"));

    // Template variables preserved
    assert!(md.contains("{{baseUrl}}"));
    assert!(md.contains("{{tenant}}"));
    assert!(md.contains("{{token}}"));
    assert!(md.contains("{{apiSecret}}"));

    // Zero secret leakage anywhere in Markdown or cURL
    assert!(!md.contains("sk_live_SUPER_SECRET_999"));
    assert!(!md.contains("raw-collection-bearer-secret"));
    assert!(!md.contains("header-literal-secret"));
    assert!(!md.contains("cookie-literal-secret"));
    assert!(md.contains(REDACTED_PLACEHOLDER));

    // Folder-only export keeps inherited auth redaction & folder breadcrumb
    let folder_md = export_folder_markdown(
        &collection,
        folder_id,
        Some(&extra_redactor),
        MarkdownExportOptions {
            include_curl: false,
            include_toc: true,
            include_disabled: false,
            include_secrets: false,
        },
    )
    .unwrap();
    assert!(folder_md.contains("# Payments API / Charges"));
    assert!(!folder_md.contains("#### cURL 示例"));
    assert!(!folder_md.contains("raw-collection-bearer-secret"));
    assert!(!folder_md.contains("sk_live_SUPER_SECRET_999"));
    assert!(folder_md.contains(REDACTED_PLACEHOLDER));

    // Opt-in include_secrets exports literals when explicitly requested
    let unredacted = export_collection_markdown(
        &collection,
        None,
        MarkdownExportOptions {
            include_secrets: true,
            ..Default::default()
        },
    );
    assert!(unredacted.contains("sk_live_SUPER_SECRET_999"));
    assert!(unredacted.contains("raw-collection-bearer-secret"));
}

#[test]
fn insomnia_cycle_guard_multipart_binary_and_har_cookies_forms_and_markdown_escaping() {
    // 1. Insomnia cyclic parentId + multipart + binary
    let cyclic = json!({
        "_type": "export",
        "__export_format": 4,
        "resources": [
            { "_id": "wrk_1", "_type": "workspace", "name": "Edge Cases" },
            { "_id": "fld_a", "_type": "request_group", "parentId": "fld_b", "name": "Folder A" },
            { "_id": "fld_b", "_type": "request_group", "parentId": "fld_a", "name": "Folder B" },
            {
                "_id": "req_multi",
                "_type": "request",
                "parentId": "wrk_1",
                "name": "Upload",
                "method": "POST",
                "url": "https://example.com/upload",
                "body": {
                    "mimeType": "multipart/form-data",
                    "params": [
                        { "name": "meta", "value": "v1" },
                        { "name": "doc", "type": "file", "fileName": "/tmp/a.txt" }
                    ]
                }
            },
            {
                "_id": "req_bin",
                "_type": "request",
                "parentId": "wrk_1",
                "name": "Raw Binary",
                "method": "PUT",
                "url": "https://example.com/bin",
                "body": {
                    "mimeType": "application/octet-stream",
                    "fileName": "/tmp/blob.bin"
                }
            }
        ]
    })
    .to_string();
    let imported = import_insomnia_text(&cyclic).unwrap();
    assert_eq!(imported.collections.len(), 1);
    assert!(imported
        .warnings
        .iter()
        .any(|w| w.reason.contains("循环") || w.reason.contains("parentId")));

    let col = &imported.collections[0];
    let upload = col
        .flatten_requests()
        .into_iter()
        .find(|r| r.request.name == "Upload")
        .unwrap()
        .request;
    assert!(matches!(upload.body, RequestBody::Multipart { ref parts } if parts.len() == 2));
    let bin = col
        .flatten_requests()
        .into_iter()
        .find(|r| r.request.name == "Raw Binary")
        .unwrap()
        .request;
    assert!(matches!(bin.body, RequestBody::Binary { ref path, .. } if path == "/tmp/blob.bin"));

    // 2. HAR with structured cookies (no Cookie header) + urlencoded + multipart
    let har_forms = json!({
        "log": {
            "version": "1.2",
            "entries": [
                {
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/login",
                        "headers": [],
                        "cookies": [{ "name": "csrf", "value": "tok123" }],
                        "postData": {
                            "mimeType": "application/x-www-form-urlencoded",
                            "params": [{ "name": "user", "value": "alice" }]
                        }
                    }
                },
                {
                    "request": {
                        "method": "POST",
                        "url": "https://api.example.com/files",
                        "headers": [],
                        "postData": {
                            "mimeType": "multipart/form-data",
                            "params": [
                                { "name": "title", "value": "demo" },
                                { "name": "avatar", "fileName": "pic.png", "contentType": "image/png" }
                            ]
                        }
                    }
                }
            ]
        }
    })
    .to_string();
    let har = import_har_text(&har_forms, HarImportOptions::default()).unwrap();
    assert_eq!(har.imported_entries, 2);
    let Item::Request(login) = &har.collection.items[0] else {
        panic!("expected login");
    };
    let cookie = login
        .headers
        .iter()
        .find(|h| h.key.eq_ignore_ascii_case("cookie"))
        .expect("synthesized cookie header");
    assert!(cookie.secret);
    assert_eq!(cookie.value, "csrf=tok123");
    assert!(matches!(login.body, RequestBody::UrlEncoded { ref params } if params.len() == 1));
    let Item::Request(files) = &har.collection.items[1] else {
        panic!("expected files");
    };
    assert!(matches!(files.body, RequestBody::Multipart { ref parts } if parts.len() == 2));

    // 3. Markdown escaping for pipes in tables and triple backticks inside raw body
    let mut md_col = Collection::new("Escaping API");
    let mut req = Request::new("Pipe & Fence", HttpMethod::Post, "https://example.com/md");
    req.query.push(Param::new("filter", "a|b"));
    req.body = RequestBody::Raw {
        content_type: "text/plain".to_string(),
        text: "before\n```\ncode\n```\nafter".to_string(),
    };
    md_col.items.push(Item::Request(req));
    let md = export_collection_markdown(&md_col, None, MarkdownExportOptions::default());
    assert!(md.contains("a\\|b"));
    assert!(md.contains("````text"));
}

#[test]
fn export_markdown_omits_empty_variable_headings_when_all_variables_disabled() {
    let mut collection = Collection::new("Disabled Vars API");
    let mut col_var = Variable::new("disabledColVar", "value1");
    col_var.enabled = false;
    collection.variables.push(col_var);

    // Name the folder "集合变量" as well to verify anchor registration skips the omitted heading.
    let mut folder = Folder::new("集合变量");
    let mut folder_var = Variable::new("disabledFolderVar", "value2");
    folder_var.enabled = false;
    folder.variables.push(folder_var);
    folder.items.push(Item::Request(Request::new(
        "Ping",
        HttpMethod::Get,
        "https://example.com/ping",
    )));
    let folder_id = folder.id;
    collection.items.push(Item::Folder(folder));

    let col_md = export_collection_markdown(&collection, None, MarkdownExportOptions::default());
    // Should contain TOC link `#集合变量` (not `#集合变量-1`) and only one `## 集合变量` heading (the folder itself, not an empty variables section).
    assert!(col_md.contains("- [集合变量](#集合变量)\n"));
    assert!(!col_md.contains("#集合变量-1"));
    assert_eq!(col_md.matches("## 集合变量").count(), 1);
    assert!(!col_md.contains("disabledColVar"));
    assert!(!col_md.contains("disabledFolderVar"));

    let folder_md = export_folder_markdown(
        &collection,
        folder_id,
        None,
        MarkdownExportOptions::default(),
    )
    .unwrap();
    assert!(!folder_md.contains("## 文件夹变量"));
    assert!(!folder_md.contains("disabledFolderVar"));

    // When include_disabled = true, both headings and tables are rendered.
    let opts_with_disabled = MarkdownExportOptions {
        include_disabled: true,
        ..Default::default()
    };
    let col_md_all = export_collection_markdown(&collection, None, opts_with_disabled);
    assert_eq!(col_md_all.matches("## 集合变量").count(), 2);
    assert!(col_md_all.contains("- [集合变量](#集合变量-1)\n"));
    assert!(col_md_all.contains("disabledColVar"));
    assert!(col_md_all.contains("disabledFolderVar"));

    let folder_md_all =
        export_folder_markdown(&collection, folder_id, None, opts_with_disabled).unwrap();
    assert!(folder_md_all.contains("## 文件夹变量"));
    assert!(folder_md_all.contains("disabledFolderVar"));
}
