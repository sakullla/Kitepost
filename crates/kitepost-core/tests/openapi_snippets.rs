//! Integration tests for T2: OpenAPI 3.0 / 3.1 & Swagger 2.0 local import (R12)
//! and 6-language code snippet generation with secret redaction (R13, R14).

use std::fs;
use std::net::SocketAddr;

use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine as _;
use kitepost_core::curl::{export_curl_with_context, parse_curl, CurlExportOptions};
use kitepost_core::error::ErrorKind;
use kitepost_core::import_openapi::{
    import_openapi_file_into_workspace, import_openapi_into_workspace, import_openapi_text,
    OpenApiGrouping, OpenApiImportOptions,
};
use kitepost_core::model::{
    ApiKeyLocation, Auth, Collection, Environment, Folder, FormPart, HttpMethod, Item, Param,
    Request, RequestBody, Variable,
};
use kitepost_core::redact::{Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::runner::{plan_run, run_batch, RunConfig};
use kitepost_core::snippets::{
    generate_snippet, generate_snippet_for_collection, SnippetOptions, SnippetTarget,
};
use kitepost_core::store::Workspace;
use serde_json::{json, Value};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn find_folder<'a>(items: &'a [Item], name: &str) -> Option<&'a Folder> {
    items.iter().find_map(|item| match item {
        Item::Folder(folder) if folder.name == name => Some(folder),
        _ => None,
    })
}

fn find_request<'a>(items: &'a [Item], name: &str) -> Option<&'a Request> {
    items.iter().find_map(|item| match item {
        Item::Request(request) if request.name == name => Some(request),
        _ => None,
    })
}

async fn start_petstore_server() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/v1/pets",
            get(|headers: HeaderMap, Query(q): Query<std::collections::HashMap<String, String>>| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer pet-token-123" {
                    return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized"})));
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "limit": q.get("limit").cloned().unwrap_or_default(),
                        "trace": headers.get("x-trace-id").and_then(|v| v.to_str().ok()).unwrap_or("")
                    })),
                )
            })
            .post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer pet-token-123" {
                    return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized"})));
                }
                (StatusCode::CREATED, Json(json!({"created": body})))
            }),
        )
        .route(
            "/v1/health",
            get(|| async { (StatusCode::OK, Json(json!({"status": "ok"}))) }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

// ---------------------------------------------------------------------------
// OpenAPI 3.0 YAML import (Tags grouping + executable round-trip)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn openapi3_yaml_tags_grouping_maps_everything_and_runs_against_loopback() {
    let (addr, server_handle) = start_petstore_server().await;

    let yaml = format!(
        r#"openapi: 3.0.3
info:
  title: Petstore API
  description: Local OpenAPI 3.0 sample
servers:
  - url: http://{{host}}/{{version}}/
    variables:
      host:
        default: "{addr}"
      version:
        default: v1
tags:
  - name: Pets
    description: Manage pets
security:
  - bearerAuth: []
components:
  securitySchemes:
    bearerAuth:
      type: http
      scheme: bearer
    apiKeyHeader:
      type: apiKey
      in: header
      name: X-Api-Key
    basicAuth:
      type: http
      scheme: basic
  parameters:
    TraceHeader:
      name: X-Trace-Id
      in: header
      required: true
      schema:
        type: string
        default: trace-001
  schemas:
    NewPet:
      type: object
      properties:
        name:
          type: string
          example: Mochi
        age:
          type: integer
          minimum: 2
        tags:
          type: array
          items:
            type: string
            enum: [cat, dog]
paths:
  /pets:
    parameters:
      - $ref: '#/components/parameters/TraceHeader'
    get:
      summary: List pets
      tags: [Pets]
      parameters:
        - name: limit
          in: query
          schema:
            type: integer
            example: 10
        - name: filter
          in: query
          required: false
          schema:
            type: string
      responses:
        200:
          description: OK
    post:
      summary: Create pet
      tags: [Pets]
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/NewPet'
      responses:
        201:
          description: Created
  /pets/{{petId}}/photo:
    post:
      summary: Upload pet photo
      tags: [Pets]
      security:
        - apiKeyHeader: []
      parameters:
        - name: petId
          in: path
          required: true
          example: "42"
          schema:
            type: string
      requestBody:
        content:
          multipart/form-data:
            schema:
              type: object
              properties:
                caption:
                  type: string
                  example: cute
                file:
                  type: string
                  format: binary
      responses:
        200:
          description: Uploaded
  /pets/{{petId}}/raw:
    put:
      summary: Upload raw bytes
      tags: [Pets]
      security:
        - basicAuth: []
      requestBody:
        content:
          application/octet-stream:
            schema:
              type: string
              format: binary
      responses:
        200:
          description: OK
  /health:
    get:
      summary: Health check
      security: []
      responses:
        200:
          description: OK
"#
    );

    let imported = import_openapi_text(
        &yaml,
        OpenApiImportOptions {
            grouping: OpenApiGrouping::Tags,
        },
    )
    .expect("import openapi 3.0 yaml");
    assert!(
        imported.warnings.is_empty(),
        "unexpected warnings: {:?}",
        imported.warnings
    );

    let collection = &imported.collection;
    assert_eq!(collection.name, "Petstore API");
    assert_eq!(
        collection.description.as_deref(),
        Some("Local OpenAPI 3.0 sample")
    );
    assert_eq!(
        collection.auth,
        Auth::Bearer {
            token: "{{bearerAuth}}".to_string()
        }
    );

    // baseUrl and path example variable populated.
    let base_url_var = collection
        .variables
        .iter()
        .find(|v| v.key == "baseUrl")
        .expect("baseUrl variable");
    assert_eq!(base_url_var.value, format!("http://{addr}/v1"));
    assert!(collection
        .variables
        .iter()
        .any(|v| v.key == "petId" && v.value == "42"));

    // Untagged endpoint lives at root with Auth::None (security: []).
    let health = find_request(&collection.items, "Health check").expect("health request");
    assert_eq!(health.method, HttpMethod::Get);
    assert_eq!(health.url, "{{baseUrl}}/health");
    assert_eq!(health.auth, Auth::None);

    // Tagged endpoints live under folder "Pets".
    let pets_folder = find_folder(&collection.items, "Pets").expect("Pets folder");
    assert_eq!(pets_folder.description.as_deref(), Some("Manage pets"));

    let list_pets = find_request(&pets_folder.items, "List pets").expect("list pets");
    assert_eq!(list_pets.url, "{{baseUrl}}/pets");
    assert_eq!(list_pets.auth, Auth::Inherit);
    assert_eq!(
        list_pets.headers,
        vec![Param::new("X-Trace-Id", "trace-001")]
    );
    assert_eq!(
        list_pets.query,
        vec![
            Param::new("limit", "10"),
            Param::new("filter", "").disabled(),
        ]
    );

    let create_pet = find_request(&pets_folder.items, "Create pet").expect("create pet");
    assert_eq!(create_pet.method, HttpMethod::Post);
    match &create_pet.body {
        RequestBody::Raw { content_type, text } => {
            assert_eq!(content_type, "application/json");
            let parsed: Value = serde_json::from_str(text).expect("valid synthesized json");
            assert_eq!(parsed["name"], "Mochi");
            assert_eq!(parsed["age"], 2);
            assert_eq!(parsed["tags"], json!(["cat"]));
        }
        other => panic!("expected Raw JSON body, got {other:?}"),
    }

    let upload_photo = find_request(&pets_folder.items, "Upload pet photo").expect("upload photo");
    assert_eq!(upload_photo.url, "{{baseUrl}}/pets/{{petId}}/photo");
    assert_eq!(
        upload_photo.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Header,
            key: "X-Api-Key".to_string(),
            value: "{{apiKeyHeader}}".to_string(),
        }
    );
    match &upload_photo.body {
        RequestBody::Multipart { parts } => {
            assert!(parts
                .iter()
                .any(|p| matches!(p, FormPart::Field { key, value, .. } if key == "caption" && value == "cute")));
            assert!(parts
                .iter()
                .any(|p| matches!(p, FormPart::File { key, .. } if key == "file")));
        }
        other => panic!("expected Multipart body, got {other:?}"),
    }

    let upload_raw = find_request(&pets_folder.items, "Upload raw bytes").expect("upload raw");
    assert_eq!(
        upload_raw.auth,
        Auth::Basic {
            username: "{{basicAuth_username}}".to_string(),
            password: "{{basicAuth_password}}".to_string(),
        }
    );
    assert_eq!(
        upload_raw.body,
        RequestBody::Binary {
            path: String::new(),
            content_type: Some("application/octet-stream".to_string()),
        }
    );

    // Run List pets, Create pet, and Health check directly through core runner!
    let mut runnable = Collection::new("Runnable Petstore");
    runnable.variables = collection.variables.clone();
    runnable.auth = collection.auth.clone();
    runnable.items = vec![
        Item::Request(list_pets.clone()),
        Item::Request(create_pet.clone()),
        Item::Request(health.clone()),
    ];
    let mut env = Environment::new("Local");
    env.variables
        .push(Variable::new("bearerAuth", "pet-token-123").secret());

    let plan = plan_run(&runnable, None, Some(&env), RunConfig::default()).expect("plan run");
    let report = run_batch(&plan, None).await;
    assert_eq!(report.summary.passed, 3, "report: {:?}", report.requests);
    assert_eq!(report.summary.failed, 0);

    server_handle.abort();
}

// ---------------------------------------------------------------------------
// OpenAPI 3.1 JSON import (Path grouping + OAS 3.1 schema features)
// ---------------------------------------------------------------------------

#[test]
fn openapi31_json_path_grouping_and_schema_features() {
    let doc = json!({
        "openapi": "3.1.0",
        "info": { "title": "Orders 3.1" },
        "servers": [{ "url": "https://api.example.com" }],
        "webhooks": {
            "orderPaid": {
                "post": { "summary": "Order paid webhook" }
            }
        },
        "components": {
            "schemas": {
                "OrderInput": {
                    "allOf": [
                        {
                            "type": "object",
                            "properties": {
                                "currency": { "const": "USD" },
                                "note": { "type": ["string", "null"], "examples": ["rush delivery"] }
                            }
                        },
                        {
                            "type": "object",
                            "properties": {
                                "email": { "type": "string", "format": "email" }
                            }
                        }
                    ]
                }
            }
        },
        "paths": {
            "/": {
                "get": { "operationId": "rootPing" }
            },
            "/api/v1/users/{userId}/orders": {
                "post": {
                    "summary": "Create order",
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/OrderInput" }
                            }
                        }
                    }
                }
            },
            "/api/v1/form": {
                "post": {
                    "summary": "Submit form",
                    "requestBody": {
                        "content": {
                            "application/x-www-form-urlencoded": {
                                "example": { "a": "1", "b": "two" }
                            }
                        }
                    }
                }
            }
        }
    });

    let imported = import_openapi_text(
        &doc.to_string(),
        OpenApiImportOptions {
            grouping: OpenApiGrouping::Path,
        },
    )
    .expect("import openapi 3.1 json");

    // Webhooks produce a structured warning.
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.path == "webhooks" && w.reason.contains("webhooks")),
        "warnings: {:?}",
        imported.warnings
    );

    // Root path stays at collection root.
    assert!(find_request(&imported.collection.items, "rootPing").is_some());

    // Nested static folders api -> v1 -> users -> orders (skipping {userId}).
    let api = find_folder(&imported.collection.items, "api").expect("api folder");
    let v1 = find_folder(&api.items, "v1").expect("v1 folder");
    let users = find_folder(&v1.items, "users").expect("users folder");
    let orders = find_folder(&users.items, "orders").expect("orders folder");
    let create_order = find_request(&orders.items, "Create order").expect("Create order");
    assert_eq!(
        create_order.url,
        "{{baseUrl}}/api/v1/users/{{userId}}/orders"
    );

    match &create_order.body {
        RequestBody::Raw { content_type, text } => {
            assert_eq!(content_type, "application/json");
            let val: Value = serde_json::from_str(text).expect("valid json");
            assert_eq!(val["currency"], "USD");
            assert_eq!(val["note"], "rush delivery");
            assert_eq!(val["email"], "user@example.com");
        }
        other => panic!("expected Raw JSON, got {other:?}"),
    }

    let form_folder = find_folder(&v1.items, "form").expect("form folder");
    let submit_form = find_request(&form_folder.items, "Submit form").expect("Submit form");
    assert_eq!(
        submit_form.body,
        RequestBody::UrlEncoded {
            params: vec![Param::new("a", "1"), Param::new("b", "two")],
        }
    );
}

// ---------------------------------------------------------------------------
// Swagger 2.0 import (JSON & YAML) + unsupported feature warnings
// ---------------------------------------------------------------------------

#[test]
fn swagger2_yaml_maps_host_basepath_forms_body_and_reports_warnings() {
    let swagger_yaml = r#"swagger: "2.0"
info:
  title: Legacy Swagger API
host: legacy.example.com:8443
basePath: /api/v2/
schemes:
  - http
  - https
  - ws
securityDefinitions:
  basicCreds:
    type: basic
  queryKey:
    type: apiKey
    in: query
    name: api_key
  oauthFlow:
    type: oauth2
    flow: implicit
    authorizationUrl: https://auth.example.com/authorize
security:
  - queryKey: []
paths:
  /items:
    post:
      summary: Create item
      tags: [Inventory]
      consumes:
        - application/json
      parameters:
        - in: body
          name: payload
          schema:
            type: object
            properties:
              sku:
                type: string
                example: SKU-01
              qty:
                type: integer
                default: 5
      responses:
        200:
          description: ok
  /upload:
    post:
      summary: Upload doc
      tags: [Inventory]
      consumes:
        - multipart/form-data
      parameters:
        - name: title
          in: formData
          type: string
          default: report
        - name: doc
          in: formData
          type: file
      responses:
        200:
          description: ok
  /oauth-only:
    get:
      summary: OAuth endpoint
      tags: [Inventory]
      security:
        - oauthFlow: []
      responses:
        200:
          description: ok
"#;

    let imported = import_openapi_text(swagger_yaml, OpenApiImportOptions::default())
        .expect("import swagger 2.0");

    let base_url = imported
        .collection
        .variables
        .iter()
        .find(|v| v.key == "baseUrl")
        .expect("baseUrl");
    assert_eq!(base_url.value, "https://legacy.example.com:8443/api/v2");

    assert_eq!(
        imported.collection.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Query,
            key: "api_key".to_string(),
            value: "{{queryKey}}".to_string(),
        }
    );

    // Warnings for non-HTTP scheme `ws` and OAuth2 scheme/reference.
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.path == "schemes[2]" && w.reason.contains("ws")),
        "{:?}",
        imported.warnings
    );
    assert!(
        imported
            .warnings
            .iter()
            .any(|w| w.path == "securityDefinitions.oauthFlow" && w.reason.contains("OAuth2")),
        "{:?}",
        imported.warnings
    );

    let inv = find_folder(&imported.collection.items, "Inventory").expect("Inventory folder");
    let create_item = find_request(&inv.items, "Create item").expect("Create item");
    match &create_item.body {
        RequestBody::Raw { content_type, text } => {
            assert_eq!(content_type, "application/json");
            let parsed: Value = serde_json::from_str(text).expect("json");
            assert_eq!(parsed, json!({"sku": "SKU-01", "qty": 5}));
        }
        other => panic!("expected Raw JSON, got {other:?}"),
    }

    let upload_doc = find_request(&inv.items, "Upload doc").expect("Upload doc");
    assert_eq!(
        upload_doc.body,
        RequestBody::Multipart {
            parts: vec![
                FormPart::field("title", "report"),
                FormPart::file("doc", ""),
            ]
        }
    );

    // Operation explicitly requiring unsupported oauthFlow must NOT silently
    // inherit collection's queryKey auth.
    let oauth_ep = find_request(&inv.items, "OAuth endpoint").expect("OAuth endpoint");
    assert_eq!(oauth_ep.auth, Auth::None);
}

#[test]
fn openapi_unsupported_constructs_and_external_refs_never_hit_network_and_warn() {
    let doc = json!({
        "openapi": "3.0.3",
        "info": { "title": "Warnings Showcase" },
        "servers": [{ "url": "https://api.example.com" }],
        "components": {
            "securitySchemes": {
                "oauth": { "type": "oauth2", "flows": {} },
                "oidc": { "type": "openIdConnect", "openIdConnectUrl": "https://127.0.0.1:1/.well-known" },
                "cookieKey": { "type": "apiKey", "in": "cookie", "name": "sid" }
            },
            "schemas": {
                "Cyclic": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "self": { "$ref": "#/components/schemas/Cyclic" }
                    }
                }
            }
        },
        "paths": {
            "/complex": {
                "trace": { "summary": "Trace not supported" },
                "post": {
                    "summary": "Complex op",
                    "callbacks": {
                        "onDone": { "{$request.body#/cb}": {} }
                    },
                    "parameters": [
                        { "name": "session", "in": "cookie", "schema": { "type": "string" } },
                        { "$ref": "https://nonexistent.invalid/params.yaml#/RemoteParam" }
                    ],
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "examples": {
                                    "ext": { "externalValue": "https://nonexistent.invalid/ex.json" }
                                },
                                "schema": { "$ref": "#/components/schemas/Cyclic" }
                            }
                        }
                    }
                }
            }
        }
    });

    let imported = import_openapi_text(&doc.to_string(), OpenApiImportOptions::default())
        .expect("import with warnings");

    let has_warning = |path_substr: &str| {
        imported
            .warnings
            .iter()
            .any(|w| w.path.contains(path_substr) && !w.reason.is_empty())
    };
    assert!(
        has_warning("securitySchemes.oauth"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("securitySchemes.oidc"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("securitySchemes.cookieKey"),
        "{:?}",
        imported.warnings
    );
    assert!(has_warning("trace"), "{:?}", imported.warnings);
    assert!(has_warning("callbacks"), "{:?}", imported.warnings);
    assert!(has_warning("parameters[0]"), "{:?}", imported.warnings);
    assert!(has_warning("parameters[1].$ref"), "{:?}", imported.warnings);
    assert!(has_warning("externalValue"), "{:?}", imported.warnings);

    // Cyclic schema still produces valid JSON without stack overflow.
    let op = find_request(&imported.collection.items, "Complex op").expect("Complex op");
    match &op.body {
        RequestBody::Raw { text, .. } => {
            let parsed: Value = serde_json::from_str(text).expect("valid cyclic json");
            assert_eq!(parsed["name"], "string");
        }
        other => panic!("expected Raw JSON, got {other:?}"),
    }
}

#[test]
fn openapi_corrupt_or_duplicate_name_does_not_modify_workspace() {
    let dir = TempDir::new().expect("tempdir");
    let mut workspace = Workspace::open(dir.path()).expect("open workspace");

    let existing = Collection::new("Existing API");
    let existing_id = existing.id;
    workspace
        .save_collection(existing)
        .expect("save existing collection");

    let existing_file = dir
        .path()
        .join("collections")
        .join(format!("{existing_id}.json"));
    let original_bytes = fs::read(&existing_file).expect("read original file");

    // 1. Corrupt YAML / JSON / unsupported versions rejected cleanly.
    for bad in [
        "",
        "{ broken json",
        "openapi: [invalid",
        r#"{"openapi": "4.0.0", "info": {"title": "Future"}, "paths": {}}"#,
        r#"{"swagger": "1.2", "info": {"title": "Old"}, "paths": {}}"#,
        r#"{"openapi": "3.0.0", "paths": {}}"#,
        r#"{"openapi": "3.0.0", "info": {"title": "No Paths"}}"#,
    ] {
        let err =
            import_openapi_into_workspace(&mut workspace, bad, OpenApiImportOptions::default())
                .expect_err(&format!("expected error for {bad:?}"));
        assert!(
            matches!(err.kind, ErrorKind::CorruptData | ErrorKind::Unsupported),
            "unexpected error kind for {bad:?}: {err:?}"
        );
    }

    // 2. Duplicate collection name rejected with Conflict, existing file untouched.
    let conflict_yaml = r#"openapi: 3.0.3
info:
  title: Existing API
servers:
  - url: https://api.example.com
paths:
  /ping:
    get:
      summary: Ping
"#;
    let err = import_openapi_into_workspace(
        &mut workspace,
        conflict_yaml,
        OpenApiImportOptions::default(),
    )
    .expect_err("expected conflict");
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(workspace.collections().len(), 1);
    assert_eq!(
        fs::read(&existing_file).expect("read after conflict"),
        original_bytes
    );

    // 3. Valid file import persists atomically and reopens with zero unknown-field warnings.
    let spec_path = dir.path().join("petstore.yaml");
    fs::write(
        &spec_path,
        r#"openapi: 3.0.3
info:
  title: Imported From File
servers:
  - url: https://files.example.com
paths:
  /items:
    get:
      summary: List items
"#,
    )
    .expect("write spec file");

    let imported = import_openapi_file_into_workspace(
        &mut workspace,
        &spec_path,
        OpenApiImportOptions::default(),
    )
    .expect("import file");
    assert_eq!(imported.collection.name, "Imported From File");
    assert_eq!(workspace.collections().len(), 2);

    let reopened = Workspace::open(dir.path()).expect("reopen workspace");
    assert!(
        reopened.warnings().is_empty(),
        "unexpected workspace warnings: {:?}",
        reopened.warnings()
    );
    assert!(reopened.collection_by_name("Imported From File").is_some());
}

// ---------------------------------------------------------------------------
// 6-language code snippet generation & secret redaction (R13, R14)
// ---------------------------------------------------------------------------

#[test]
fn all_six_snippets_reflect_inherited_auth_enabled_items_and_redact_by_default() {
    let mut collection = Collection::new("Shop API");
    collection.auth = Auth::Bearer {
        token: "COLL_LITERAL_BEARER_SECRET_999".to_string(),
    };
    collection
        .variables
        .push(Variable::new("apiSecret", "REGISTERED_WORKSPACE_SECRET_777").secret());

    let mut folder = Folder::new("Orders");
    folder.auth = Auth::Inherit;

    let mut request = Request::new("Create Order", HttpMethod::Post, "{{baseUrl}}/orders");
    request.auth = Auth::Inherit;
    request.query = vec![
        Param::new("region", "{{region}}"),
        Param::new("api_sig", "SECRET_QUERY_VAL_111").secret(),
        Param::new("ignored_q", "should_not_appear").disabled(),
    ];
    request.headers = vec![
        Param::new("X-Client", "desktop"),
        Param::new("X-Secret-Key", "SECRET_HEADER_VAL_222").secret(),
        Param::new(
            "X-Workspace-Leak",
            "prefix-REGISTERED_WORKSPACE_SECRET_777-suffix",
        ),
        Param::new("Cookie", "sid=COOKIE_SECRET_333; theme={{theme}}"),
        Param::new("X-Disabled-Header", "nope").disabled(),
    ];
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"item":"book","id":9007199254740993,"env":"{{envName}}"}"#.to_string(),
    };

    let mut redactor = Redactor::new();
    redactor.register_collection(&collection);

    let forbidden_secrets = [
        "COLL_LITERAL_BEARER_SECRET_999",
        "REGISTERED_WORKSPACE_SECRET_777",
        "SECRET_QUERY_VAL_111",
        "SECRET_HEADER_VAL_222",
        "COOKIE_SECRET_333",
    ];

    for target in SnippetTarget::ALL {
        // Default: redact_secrets = true
        let redacted = generate_snippet_for_collection(
            &collection,
            &[&folder],
            &request,
            &redactor,
            target,
            SnippetOptions::default(),
        );

        for secret in forbidden_secrets {
            assert!(
                !redacted.contains(secret),
                "target {target} leaked secret {secret} in redacted mode:\n{redacted}"
            );
        }
        // Disabled items must not appear.
        assert!(
            !redacted.contains("ignored_q") && !redacted.contains("X-Disabled-Header"),
            "target {target} included disabled param/header:\n{redacted}"
        );
        // Variable references & non-secret values must be preserved.
        for expected in [
            "{{baseUrl}}",
            "{{region}}",
            "{{theme}}",
            "{{envName}}",
            "9007199254740993",
            "X-Client",
            "desktop",
            "Authorization",
            REDACTED_PLACEHOLDER,
        ] {
            assert!(
                redacted.contains(expected),
                "target {target} missing expected token {expected:?}:\n{redacted}"
            );
        }

        // Explicit opt-in: redact_secrets = false
        let plaintext = generate_snippet_for_collection(
            &collection,
            &[&folder],
            &request,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: false,
            },
        );
        for secret in forbidden_secrets {
            assert!(
                plaintext.contains(secret),
                "target {target} missing plaintext {secret} when redact_secrets=false:\n{plaintext}"
            );
        }
    }
}

#[test]
fn all_six_snippets_handle_basic_auth_apikey_and_all_body_variants() {
    let redactor = Redactor::new();

    // 1. Basic auth + UrlEncoded body
    let mut urlencoded = Request::new("Form", HttpMethod::Post, "https://api.example.com/form");
    urlencoded.auth = Auth::Basic {
        username: "alice".to_string(),
        password: "BASIC_PASS_XYZ".to_string(),
    };
    urlencoded.body = RequestBody::UrlEncoded {
        params: vec![
            Param::new("a", "1"),
            Param::new("skip", "no").disabled(),
            Param::new("secret_field", "FORM_SECRET_888").secret(),
        ],
    };
    let encoded_basic = base64::engine::general_purpose::STANDARD.encode("alice:BASIC_PASS_XYZ");

    for target in SnippetTarget::ALL {
        let safe = generate_snippet(
            &urlencoded,
            &urlencoded.auth,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(!safe.contains("BASIC_PASS_XYZ"), "{target}:\n{safe}");
        assert!(!safe.contains(&encoded_basic), "{target}:\n{safe}");
        assert!(!safe.contains("FORM_SECRET_888"), "{target}:\n{safe}");
        assert!(!safe.contains("skip"), "{target}:\n{safe}");

        let raw = generate_snippet(
            &urlencoded,
            &urlencoded.auth,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: false,
            },
        );
        assert!(raw.contains("FORM_SECRET_888"), "{target}:\n{raw}");
        if target == SnippetTarget::HttpRaw {
            assert!(raw.contains(&encoded_basic), "{target}:\n{raw}");
        } else {
            assert!(raw.contains("BASIC_PASS_XYZ"), "{target}:\n{raw}");
        }
    }

    // 2. API Key in Query + Multipart body (field + file + disabled part)
    let mut multipart = Request::new("Upload", HttpMethod::Post, "https://api.example.com/upload");
    let effective_auth = Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key: "api_key".to_string(),
        value: "{{myApiKey}}".to_string(),
    };
    multipart.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("title", "hello \"world\"\nline2"),
            FormPart::Field {
                key: "disabled_part".to_string(),
                value: "ignored".to_string(),
                enabled: false,
            },
            FormPart::File {
                key: "avatar".to_string(),
                path: "/tmp/avatar.png".to_string(),
                enabled: true,
                content_type: Some("image/png".to_string()),
            },
        ],
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &multipart,
            &effective_auth,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(code.contains("api_key={{myApiKey}}"), "{target}:\n{code}");
        assert!(code.contains("title"), "{target}:\n{code}");
        assert!(code.contains("avatar"), "{target}:\n{code}");
        assert!(code.contains("/tmp/avatar.png"), "{target}:\n{code}");
        assert!(!code.contains("disabled_part"), "{target}:\n{code}");
    }

    // 3. Binary body + explicit Auth::None stopping inheritance
    let mut binary = Request::new("Bin", HttpMethod::Put, "https://api.example.com/blob");
    binary.auth = Auth::None;
    binary.body = RequestBody::Binary {
        path: "/tmp/data.bin".to_string(),
        content_type: Some("application/octet-stream".to_string()),
    };
    let mut parent_col = Collection::new("Col");
    parent_col.auth = Auth::Bearer {
        token: "SHOULD_NOT_INHERIT".to_string(),
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet_for_collection(
            &parent_col,
            &[],
            &binary,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: false,
            },
        );
        assert!(!code.contains("SHOULD_NOT_INHERIT"), "{target}:\n{code}");
        assert!(code.contains("/tmp/data.bin"), "{target}:\n{code}");
        assert!(
            code.contains("application/octet-stream"),
            "{target}:\n{code}"
        );
    }

    // 4. cURL context export stays parseable by kitepost-core::curl::parse_curl
    let mut get_req = Request::new("Get", HttpMethod::Get, "https://api.example.com/v1/items");
    get_req.headers = vec![Param::new("Accept", "application/json")];
    let inherited_auth = Auth::Bearer {
        token: "{{accessToken}}".to_string(),
    };
    let exported = export_curl_with_context(
        &get_req,
        &inherited_auth,
        &redactor,
        CurlExportOptions::default(),
    );
    let reparsed = parse_curl(&exported).expect("reparse curl snippet");
    assert!(reparsed.warnings.is_empty(), "{:?}", reparsed.warnings);
    assert!(reparsed
        .request
        .headers
        .iter()
        .any(|h| h.key == "Authorization" && h.value == "Bearer {{accessToken}}"));
}

#[test]
fn snippet_target_parsing_and_metadata_cover_all_six_languages() {
    assert_eq!(SnippetTarget::ALL.len(), 6);
    for target in SnippetTarget::ALL {
        assert!(!target.label().is_empty());
        let parsed: SnippetTarget = target.as_str().parse().expect("parse canonical target");
        assert_eq!(parsed, target);
    }
    assert_eq!(
        "js".parse::<SnippetTarget>().unwrap(),
        SnippetTarget::JsFetch
    );
    assert_eq!(
        "python".parse::<SnippetTarget>().unwrap(),
        SnippetTarget::PythonRequests
    );
    assert_eq!(
        "go".parse::<SnippetTarget>().unwrap(),
        SnippetTarget::GoNetHttp
    );
    assert_eq!(
        "rust".parse::<SnippetTarget>().unwrap(),
        SnippetTarget::RustReqwest
    );
    assert_eq!(
        "http".parse::<SnippetTarget>().unwrap(),
        SnippetTarget::HttpRaw
    );
    assert!("ruby".parse::<SnippetTarget>().is_err());
}

#[test]
fn snippets_preserve_path_templates_on_concrete_hosts_and_strip_userinfo_in_http_raw() {
    let redactor = Redactor::new();

    // 1. Concrete host with path template + query template across all 6 targets.
    let mut req = Request::new(
        "Get User",
        HttpMethod::Get,
        "https://api.example.com/users/{{userId}}",
    );
    req.query = vec![Param::new("role", "{{role}}")];

    for target in SnippetTarget::ALL {
        let snippet = generate_snippet(
            &req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(
            snippet.contains("/users/{{userId}}?role={{role}}"),
            "target {target} failed to preserve path/query template:\n{snippet}"
        );
        assert!(
            !snippet.contains("%7B%7B") && !snippet.contains("%7D%7D"),
            "target {target} percent-encoded template braces:\n{snippet}"
        );
    }

    let raw = generate_snippet(
        &req,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions::default(),
    );
    assert!(
        raw.starts_with("GET /users/{{userId}}?role={{role}} HTTP/1.1\r\n"),
        "unexpected HTTP raw request line:\n{raw}"
    );
    assert!(
        raw.contains("\r\nHost: api.example.com"),
        "missing Host header:\n{raw}"
    );

    // 2. Concrete host with port, path template, and fragment stripped in HttpRaw.
    let req_port = Request::new(
        "Echo",
        HttpMethod::Get,
        "http://127.0.0.1:8787/echo/{{path}}#section",
    );
    let raw_port = generate_snippet(
        &req_port,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions::default(),
    );
    assert!(
        raw_port.starts_with("GET /echo/{{path}} HTTP/1.1\r\n"),
        "{raw_port}"
    );
    assert!(raw_port.contains("\r\nHost: 127.0.0.1:8787"), "{raw_port}");
    assert!(!raw_port.contains("#section"), "{raw_port}");

    // 3. Query delimiter appearing before slash on concrete host with template.
    let req_query_first = Request::new(
        "Query First",
        HttpMethod::Get,
        "https://api.example.com?next=/a/{{id}}",
    );
    let raw_query_first = generate_snippet(
        &req_query_first,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions::default(),
    );
    assert!(
        raw_query_first.starts_with("GET /?next=/a/{{id}} HTTP/1.1\r\n"),
        "{raw_query_first}"
    );
    assert!(
        raw_query_first.contains("\r\nHost: api.example.com"),
        "{raw_query_first}"
    );

    // 4. Template host with userinfo must never leak credentials into Host header.
    let req_userinfo_tpl = Request::new(
        "Userinfo Tpl",
        HttpMethod::Get,
        "https://alice:topsecret@{{host}}:8443/v1/{{resource}}",
    );
    let raw_userinfo_tpl = generate_snippet(
        &req_userinfo_tpl,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions {
            redact_secrets: false,
        },
    );
    assert!(
        raw_userinfo_tpl.starts_with("GET /v1/{{resource}} HTTP/1.1\r\n"),
        "{raw_userinfo_tpl}"
    );
    assert!(
        raw_userinfo_tpl.contains("\r\nHost: {{host}}:8443"),
        "{raw_userinfo_tpl}"
    );
    assert!(!raw_userinfo_tpl.contains("alice"), "{raw_userinfo_tpl}");
    assert!(
        !raw_userinfo_tpl.contains("topsecret"),
        "{raw_userinfo_tpl}"
    );

    // 5. Concrete host with userinfo + path template also strips userinfo from Host.
    let req_userinfo_concrete = Request::new(
        "Userinfo Concrete",
        HttpMethod::Get,
        "https://alice:topsecret@api.example.com/users/{{userId}}",
    );
    let raw_userinfo_concrete = generate_snippet(
        &req_userinfo_concrete,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions {
            redact_secrets: false,
        },
    );
    assert!(
        raw_userinfo_concrete.starts_with("GET /users/{{userId}} HTTP/1.1\r\n"),
        "{raw_userinfo_concrete}"
    );
    assert!(
        raw_userinfo_concrete.contains("\r\nHost: api.example.com"),
        "{raw_userinfo_concrete}"
    );
    assert!(
        !raw_userinfo_concrete.contains("topsecret"),
        "{raw_userinfo_concrete}"
    );

    // 6. Template baseUrl with embedded `https://` in query must not mis-split scheme.
    let req_nested_scheme = Request::new(
        "Nested Scheme",
        HttpMethod::Get,
        "{{baseUrl}}/callback?next=https://other.example.com/done",
    );
    let raw_nested = generate_snippet(
        &req_nested_scheme,
        &Auth::None,
        &redactor,
        SnippetTarget::HttpRaw,
        SnippetOptions::default(),
    );
    assert!(
        raw_nested.starts_with("GET /callback?next=https://other.example.com/done HTTP/1.1\r\n"),
        "{raw_nested}"
    );
    assert!(raw_nested.contains("\r\nHost: {{baseUrl}}"), "{raw_nested}");
}

#[test]
fn snippets_normalize_basic_auth_and_multipart_headers_like_core_http() {
    let redactor = Redactor::new();

    // 1. Auth::Basic must replace/remove any stale Authorization headers across all 6 targets.
    let mut basic_req = Request::new(
        "Basic Override",
        HttpMethod::Get,
        "https://api.example.com/me",
    );
    basic_req.headers = vec![
        Param::new("Authorization", "Bearer STALE_HEADER_TOKEN"),
        Param::new("authorization", "Custom STALE_SECOND_TOKEN"),
        Param::new("X-Trace", "trace-1"),
    ];
    let basic_auth = Auth::Basic {
        username: "alice".to_string(),
        password: "BASIC_REAL_PASSWORD".to_string(),
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &basic_req,
            &basic_auth,
            &redactor,
            target,
            SnippetOptions {
                redact_secrets: false,
            },
        );
        assert!(
            !code.contains("STALE_HEADER_TOKEN") && !code.contains("STALE_SECOND_TOKEN"),
            "target {target} leaked stale Authorization header:\n{code}"
        );
        assert!(code.contains("X-Trace"), "target {target}:\n{code}");

        match target {
            SnippetTarget::Curl => {
                assert!(code.contains("-u alice:BASIC_REAL_PASSWORD"), "{code}");
                assert!(!code.contains("Authorization"), "{code}");
            }
            SnippetTarget::JsFetch => {
                assert_eq!(code.matches("\"Authorization\"").count(), 1, "{code}");
                assert!(
                    code.contains("btoa(\"alice:BASIC_REAL_PASSWORD\")"),
                    "{code}"
                );
            }
            SnippetTarget::PythonRequests => {
                assert!(
                    code.contains("auth = (\"alice\", \"BASIC_REAL_PASSWORD\")"),
                    "{code}"
                );
                assert!(!code.contains("Authorization"), "{code}");
            }
            SnippetTarget::GoNetHttp => {
                assert!(
                    code.contains("req.SetBasicAuth(\"alice\", \"BASIC_REAL_PASSWORD\")"),
                    "{code}"
                );
                assert!(!code.contains("Authorization"), "{code}");
            }
            SnippetTarget::RustReqwest => {
                assert!(
                    code.contains(".basic_auth(\"alice\", Some(\"BASIC_REAL_PASSWORD\"))"),
                    "{code}"
                );
                assert!(!code.contains("Authorization"), "{code}");
            }
            SnippetTarget::HttpRaw => {
                assert_eq!(code.matches("Authorization:").count(), 1, "{code}");
            }
        }
    }

    // 2. RequestBody::Multipart must drop manual Content-Type headers across all 6 targets.
    let mut mp_req = Request::new(
        "Multipart",
        HttpMethod::Post,
        "https://api.example.com/upload",
    );
    mp_req.headers = vec![
        Param::new("Content-Type", "multipart/form-data"),
        Param::new("content-type", "application/json"),
        Param::new("X-Upload", "yes"),
    ];
    mp_req.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("name", "report"),
            FormPart::File {
                key: "file".to_string(),
                path: "/tmp/report.pdf".to_string(),
                enabled: true,
                content_type: Some("application/pdf".to_string()),
            },
        ],
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &mp_req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(code.contains("X-Upload"), "target {target}:\n{code}");
        assert!(
            !code.contains("application/json"),
            "target {target} retained stale manual Content-Type:\n{code}"
        );

        match target {
            SnippetTarget::Curl
            | SnippetTarget::JsFetch
            | SnippetTarget::PythonRequests
            | SnippetTarget::RustReqwest => {
                assert!(
                    !code.to_ascii_lowercase().contains("content-type"),
                    "target {target} should not emit manual Content-Type for multipart:\n{code}"
                );
            }
            SnippetTarget::GoNetHttp => {
                assert!(
                    code.contains("req.Header.Set(\"Content-Type\", writer.FormDataContentType())"),
                    "Go snippet missing writer.FormDataContentType():\n{code}"
                );
                assert_eq!(
                    code.to_ascii_lowercase().matches("content-type").count(),
                    1,
                    "{code}"
                );
            }
            SnippetTarget::HttpRaw => {
                assert!(
                    code.contains(
                        "Content-Type: multipart/form-data; boundary=----KitepostBoundary"
                    ),
                    "HTTP raw snippet missing multipart boundary header:\n{code}"
                );
                assert!(
                    !code.contains("Content-Type: multipart/form-data\r\n"),
                    "HTTP raw snippet kept boundary-less manual Content-Type:\n{code}"
                );
            }
        }
    }
}

#[test]
fn snippets_handle_empty_urlencoded_rust_type_and_infer_binary_content_type() {
    let redactor = Redactor::new();

    // 1. Empty enabled UrlEncoded params produce compilable Rust with explicit slice type.
    let mut empty_form = Request::new(
        "Empty Form",
        HttpMethod::Post,
        "https://api.example.com/form",
    );
    empty_form.body = RequestBody::UrlEncoded {
        params: vec![Param::new("disabled_only", "1").disabled()],
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &empty_form,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(!code.contains("disabled_only"), "{target}:\n{code}");
    }

    let rust_empty = generate_snippet(
        &empty_form,
        &Auth::None,
        &redactor,
        SnippetTarget::RustReqwest,
        SnippetOptions::default(),
    );
    assert!(
        rust_empty.contains("let form: &[(&str, &str)] = &[];"),
        "Rust snippet must annotate empty form slice type:\n{rust_empty}"
    );
    assert!(rust_empty.contains(".form(form)"), "{rust_empty}");

    // Verify the exact Rust form pattern compiles cleanly against reqwest.
    let empty_slice: &[(&str, &str)] = &[];
    let _req_empty = reqwest::Client::new()
        .request(reqwest::Method::POST, "https://api.example.com/form")
        .form(empty_slice);
    let non_empty_slice: &[(&str, &str)] = &[("a", "1")];
    let _req_non_empty = reqwest::Client::new()
        .request(reqwest::Method::POST, "https://api.example.com/form")
        .form(non_empty_slice);

    // 2. Binary body without explicit content_type or Content-Type header infers MIME from path.
    let mut png_req = Request::new("Upload PNG", HttpMethod::Put, "https://api.example.com/img");
    png_req.body = RequestBody::Binary {
        path: "/tmp/avatar.png".to_string(),
        content_type: None,
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &png_req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(
            code.contains("image/png"),
            "target {target} did not infer image/png from .png path:\n{code}"
        );
    }

    // Unknown extension falls back to application/octet-stream across all 6 targets (including cURL).
    let mut bin_req = Request::new("Upload Bin", HttpMethod::Put, "https://api.example.com/raw");
    bin_req.body = RequestBody::Binary {
        path: "/tmp/blob.unknown".to_string(),
        content_type: Some("   ".to_string()),
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &bin_req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(
            code.contains("application/octet-stream"),
            "target {target} did not fall back to application/octet-stream:\n{code}"
        );
    }

    // Explicit Content-Type header takes precedence over inferred MIME.
    let mut custom_ct_req = Request::new(
        "Upload Custom",
        HttpMethod::Put,
        "https://api.example.com/img",
    );
    custom_ct_req.headers = vec![Param::new("Content-Type", "application/vnd.custom")];
    custom_ct_req.body = RequestBody::Binary {
        path: "/tmp/avatar.png".to_string(),
        content_type: None,
    };

    for target in SnippetTarget::ALL {
        let code = generate_snippet(
            &custom_ct_req,
            &Auth::None,
            &redactor,
            target,
            SnippetOptions::default(),
        );
        assert!(
            code.contains("application/vnd.custom"),
            "target {target} dropped explicit Content-Type:\n{code}"
        );
        assert!(
            !code.contains("image/png"),
            "target {target} overrode explicit Content-Type with inferred type:\n{code}"
        );
    }
}
