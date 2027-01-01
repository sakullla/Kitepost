use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kitepost_core::curl::{
    export_curl, export_curl_with_options, import_curl, parse_curl, CurlExportOptions,
};
use kitepost_core::error::ErrorKind;
use kitepost_core::import_postman::{
    export_collection_json, export_collection_json_with_options, export_environment_json,
    export_environment_json_with_options, import_collection_into_workspace, import_collection_json,
    import_environment_into_workspace, import_environment_json, import_postman_json, ExportOptions,
    PostmanImport, POSTMAN_COLLECTION_SCHEMA,
};
use kitepost_core::model::{
    ApiKeyLocation, Auth, Collection, Environment, FormPart, HttpMethod, Item, Param, Request,
    RequestBody, ScriptStage, Variable,
};
use kitepost_core::store::Workspace;
use serde_json::{json, Value};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn snapshot_dir(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, current: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        if !current.exists() {
            return;
        }
        for entry in fs::read_dir(current).expect("read dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            let rel = path.strip_prefix(root).expect("relative").to_path_buf();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.insert(rel, fs::read(&path).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn assert_request_eq(a: &Request, b: &Request, context: &str) {
    assert_eq!(a.name, b.name, "{context}: name");
    assert_eq!(a.description, b.description, "{context}: description");
    assert_eq!(a.method, b.method, "{context}: method");
    assert_eq!(a.url, b.url, "{context}: url");
    assert_eq!(a.query, b.query, "{context}: query");
    assert_eq!(a.headers, b.headers, "{context}: headers");
    assert_eq!(a.body, b.body, "{context}: body");
    assert_eq!(a.auth, b.auth, "{context}: auth");
    assert_eq!(a.scripts, b.scripts, "{context}: scripts");
    assert_eq!(a.timeout_ms, b.timeout_ms, "{context}: timeout");
}

fn assert_items_eq(a: &[Item], b: &[Item], context: &str) {
    assert_eq!(a.len(), b.len(), "{context}: item count");
    for (index, (left, right)) in a.iter().zip(b.iter()).enumerate() {
        let child_context = format!("{context}.items[{index}]");
        match (left, right) {
            (Item::Request(l), Item::Request(r)) => assert_request_eq(l, r, &child_context),
            (Item::Folder(l), Item::Folder(r)) => {
                assert_eq!(l.name, r.name, "{child_context}: folder name");
                assert_eq!(l.description, r.description, "{child_context}: folder desc");
                assert_eq!(l.variables, r.variables, "{child_context}: folder vars");
                assert_eq!(l.auth, r.auth, "{child_context}: folder auth");
                assert_eq!(l.scripts, r.scripts, "{child_context}: folder scripts");
                assert_items_eq(&l.items, &r.items, &child_context);
            }
            _ => panic!("{child_context}: item kind changed"),
        }
    }
}

fn assert_collection_eq(a: &Collection, b: &Collection) {
    assert_eq!(a.name, b.name);
    assert_eq!(a.description, b.description);
    assert_eq!(a.variables, b.variables);
    assert_eq!(a.auth, b.auth);
    assert_eq!(a.scripts, b.scripts);
    assert_items_eq(&a.items, &b.items, "$");
}

fn sample_collection_json() -> String {
    let file_path = "C:\\tmp\\upload.txt";
    json!({
        "info": {
            "_postman_id": "ignored-id",
            "name": "Demo API",
            "description": {"content": "演示集合", "type": "text/plain"},
            "schema": POSTMAN_COLLECTION_SCHEMA
        },
        "variable": [
            {"key": "baseUrl", "value": "http://127.0.0.1:8080", "type": "string"},
            {"key": "token", "value": "SUPER_SECRET_TOKEN_VALUE_9f3", "type": "secret"},
            {"key": "disabledVar", "value": "off", "disabled": true}
        ],
        "auth": {
            "type": "bearer",
            "bearer": [{"key": "token", "value": "{{token}}", "type": "string"}]
        },
        "event": [
            {"listen": "prerequest", "script": {"type": "text/javascript", "exec": ["// collection pre", "pm.variables.set('c', 1)"]}}
        ],
        "item": [
            {
                "name": "Auth",
                "description": "鉴权相关",
                "variable": [{"key": "folderVar", "value": "fv"}],
                "auth": {
                    "type": "basic",
                    "basic": [
                        {"key": "username", "value": "admin", "type": "string"},
                        {"key": "password", "value": "{{folderPass}}", "type": "string"}
                    ]
                },
                "event": [
                    {"listen": "test", "script": {"exec": ["// folder post"]}}
                ],
                "item": [
                    {
                        "name": "Login",
                        "event": [
                            {"listen": "prerequest", "script": {"exec": ["pm.variables.set('client', 'web')"]}},
                            {"listen": "test", "script": {"exec": ["pm.test('ok', () => {})"]}}
                        ],
                        "request": {
                            "method": "POST",
                            "auth": {"type": "noauth"},
                            "url": {
                                "raw": "{{baseUrl}}/login?debug=true&ignored=raw",
                                "query": [
                                    {"key": "debug", "value": "true"},
                                    {"key": "x", "value": "1", "disabled": true},
                                    {"key": "q", "value": "a b"}
                                ]
                            },
                            "header": [
                                {"key": "Content-Type", "value": "application/json", "type": "text"},
                                {"key": "X-Disabled", "value": "no", "disabled": true}
                            ],
                            "body": {
                                "mode": "raw",
                                "raw": "{\"client\":\"{{client}}\"}",
                                "options": {"raw": {"language": "json"}}
                            }
                        }
                    },
                    {
                        "name": "Nested",
                        "item": [
                            {
                                "name": "Me",
                                "request": {
                                    "method": "GET",
                                    "url": "{{baseUrl}}/me?verbose=1"
                                },
                                "event": [
                                    {"listen": "test", "script": {"exec": "pm.response.to.have.status(200)"}}
                                ]
                            }
                        ]
                    }
                ]
            },
            {
                "name": "Forms",
                "item": [
                    {
                        "name": "Upload",
                        "request": {
                            "method": "POST",
                            "url": {
                                "protocol": "https",
                                "host": ["example", "com"],
                                "port": "8443",
                                "path": ["upload", "file"],
                                "query": [{"key": "v", "value": "2"}]
                            },
                            "header": [
                                {"key": "X-Secret", "value": "{{secretHeader}}", "secret": true}
                            ],
                            "body": {
                                "mode": "formdata",
                                "formdata": [
                                    {"key": "note", "value": "hello", "type": "text"},
                                    {"key": "disabledField", "value": "off", "type": "text", "disabled": true},
                                    {"key": "file", "type": "file", "src": file_path, "contentType": "text/plain"}
                                ]
                            },
                            "auth": {
                                "type": "apikey",
                                "apikey": [
                                    {"key": "key", "value": "api_key", "type": "string"},
                                    {"key": "value", "value": "{{apiKey}}", "type": "string"},
                                    {"key": "in", "value": "query", "type": "string"}
                                ]
                            }
                        }
                    },
                    {
                        "name": "Form",
                        "request": {
                            "method": "POST",
                            "url": "https://example.com/form",
                            "header": [],
                            "body": {
                                "mode": "urlencoded",
                                "urlencoded": [
                                    {"key": "a", "value": "1", "type": "text"},
                                    {"key": "b", "value": "x y", "type": "text", "disabled": true}
                                ]
                            }
                        }
                    }
                ]
            },
            {
                "name": "Get",
                "request": {
                    "method": "GET",
                    "url": "https://example.com/items?page=2"
                }
            }
        ]
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// Postman import
// ---------------------------------------------------------------------------

#[test]
fn import_collection_preserves_structure_and_does_not_execute_scripts() {
    let text = sample_collection_json();
    let imported = import_collection_json(&text).expect("import");
    assert!(
        imported.warnings.is_empty(),
        "warnings: {:?}",
        imported.warnings
    );

    let collection = &imported.collection;
    assert_eq!(collection.name, "Demo API");
    assert_eq!(collection.description.as_deref(), Some("演示集合"));
    assert_eq!(collection.variables.len(), 3);
    assert_eq!(collection.variables[0].key, "baseUrl");
    assert!(!collection.variables[0].secret);
    assert!(collection.variables[0].enabled);
    assert_eq!(collection.variables[1].key, "token");
    assert!(collection.variables[1].secret);
    assert_eq!(
        collection.variables[1].value,
        "SUPER_SECRET_TOKEN_VALUE_9f3"
    );
    assert_eq!(collection.variables[2].key, "disabledVar");
    assert!(!collection.variables[2].enabled);
    assert_eq!(
        collection.auth,
        Auth::Bearer {
            token: "{{token}}".to_string()
        }
    );
    assert_eq!(collection.scripts.events.len(), 1);
    assert_eq!(collection.scripts.events[0].stage, ScriptStage::PreRequest);
    assert_eq!(
        collection.scripts.events[0].code,
        "// collection pre\npm.variables.set('c', 1)"
    );

    assert_eq!(collection.items.len(), 3);
    let Item::Folder(auth_folder) = &collection.items[0] else {
        panic!("expected Auth folder");
    };
    assert_eq!(auth_folder.name, "Auth");
    assert_eq!(auth_folder.variables.len(), 1);
    assert_eq!(auth_folder.variables[0].key, "folderVar");
    assert_eq!(
        auth_folder.auth,
        Auth::Basic {
            username: "admin".to_string(),
            password: "{{folderPass}}".to_string()
        }
    );
    assert_eq!(auth_folder.scripts.events.len(), 1);
    assert_eq!(
        auth_folder.scripts.events[0].stage,
        ScriptStage::PostResponse
    );
    assert_eq!(auth_folder.scripts.events[0].code, "// folder post");

    let Item::Request(login) = &auth_folder.items[0] else {
        panic!("expected Login request");
    };
    assert_eq!(login.name, "Login");
    assert_eq!(login.method, HttpMethod::Post);
    assert_eq!(login.url, "{{baseUrl}}/login");
    assert_eq!(
        login.query,
        vec![
            Param::new("debug", "true"),
            Param::new("x", "1").disabled(),
            Param::new("q", "a b"),
        ]
    );
    assert_eq!(
        login.headers,
        vec![
            Param::new("Content-Type", "application/json"),
            Param::new("X-Disabled", "no").disabled(),
        ]
    );
    assert_eq!(
        login.body,
        RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: "{\"client\":\"{{client}}\"}".to_string()
        }
    );
    assert_eq!(login.auth, Auth::None);
    assert_eq!(login.scripts.events.len(), 2);
    assert_eq!(login.scripts.events[0].stage, ScriptStage::PreRequest);
    assert_eq!(login.scripts.events[1].stage, ScriptStage::PostResponse);

    let Item::Folder(nested) = &auth_folder.items[1] else {
        panic!("expected Nested folder");
    };
    assert_eq!(nested.name, "Nested");
    let Item::Request(me) = &nested.items[0] else {
        panic!("expected Me request");
    };
    assert_eq!(me.method, HttpMethod::Get);
    assert_eq!(me.url, "{{baseUrl}}/me");
    assert_eq!(me.query, vec![Param::new("verbose", "1")]);
    assert_eq!(me.auth, Auth::Inherit);
    assert_eq!(me.scripts.events.len(), 1);
    assert_eq!(me.scripts.events[0].code, "pm.response.to.have.status(200)");

    let Item::Folder(forms) = &collection.items[1] else {
        panic!("expected Forms folder");
    };
    let Item::Request(upload) = &forms.items[0] else {
        panic!("expected Upload request");
    };
    assert_eq!(upload.method, HttpMethod::Post);
    assert_eq!(upload.url, "https://example.com:8443/upload/file");
    assert_eq!(upload.query, vec![Param::new("v", "2")]);
    assert_eq!(
        upload.headers,
        vec![Param {
            key: "X-Secret".to_string(),
            value: "{{secretHeader}}".to_string(),
            enabled: true,
            secret: true,
        }]
    );
    assert_eq!(
        upload.body,
        RequestBody::Multipart {
            parts: vec![
                FormPart::Field {
                    key: "note".to_string(),
                    value: "hello".to_string(),
                    enabled: true,
                },
                FormPart::Field {
                    key: "disabledField".to_string(),
                    value: "off".to_string(),
                    enabled: false,
                },
                FormPart::File {
                    key: "file".to_string(),
                    path: "C:\\tmp\\upload.txt".to_string(),
                    enabled: true,
                    content_type: Some("text/plain".to_string()),
                },
            ]
        }
    );
    assert_eq!(
        upload.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Query,
            key: "api_key".to_string(),
            value: "{{apiKey}}".to_string(),
        }
    );

    let Item::Request(form) = &forms.items[1] else {
        panic!("expected Form request");
    };
    assert_eq!(
        form.body,
        RequestBody::UrlEncoded {
            params: vec![Param::new("a", "1"), Param::new("b", "x y").disabled(),]
        }
    );

    let Item::Request(get) = &collection.items[2] else {
        panic!("expected Get request");
    };
    assert_eq!(get.method, HttpMethod::Get);
    assert_eq!(get.url, "https://example.com/items");
    assert_eq!(get.query, vec![Param::new("page", "2")]);
    assert_eq!(get.auth, Auth::Inherit);
}

#[test]
fn import_collection_reports_unconvertible_fields_with_paths_and_reasons() {
    let value = json!({
        "info": {"name": "Warn", "schema": POSTMAN_COLLECTION_SCHEMA},
        "extraTop": true,
        "item": [
            {
                "name": "Unsupported",
                "response": [{"name": "ok"}],
                "protocolProfileBehavior": {"disableBodyPruning": true},
                "request": {
                    "method": "TRACE",
                    "url": {
                        "raw": "https://example.com/x",
                        "variable": [{"key": "id", "value": "1"}],
                        "hash": "frag"
                    },
                    "header": [],
                    "cookie": [{"name": "c"}],
                    "proxy": {"host": "p"},
                    "body": {"mode": "graphql", "graphql": {"query": "{x}"}},
                    "auth": {"type": "oauth2", "oauth2": []}
                }
            },
            {
                "name": "ExtScript",
                "event": [
                    {"listen": "test", "script": {"type": "text/javascript", "src": "https://example.com/x.js"}},
                    {"listen": "weird", "script": {"exec": "x"}},
                    {"listen": "prerequest", "script": {"exec": ["pm.test('x', () => {})"]}}
                ],
                "request": {"method": "GET", "url": "https://example.com/e"}
            },
            {
                "name": "Multipart",
                "request": {
                    "method": "POST",
                    "url": "https://example.com/m",
                    "header": [],
                    "body": {
                        "mode": "formdata",
                        "formdata": [
                            {"key": "files", "type": "file", "src": ["a.txt", "b.txt"]},
                            {"key": "g", "type": "graphql"}
                        ]
                    }
                }
            }
        ]
    });
    let imported = import_collection_json(&value.to_string()).expect("import with warnings");
    let has_warning = |path: &str, needle: &str| {
        imported
            .warnings
            .iter()
            .any(|w| w.path == path && w.reason.contains(needle))
    };
    assert!(
        has_warning("extraTop", "extraTop"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].response", "响应示例"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning(
            "item[0].protocolProfileBehavior.disableBodyPruning",
            "disableBodyPruning"
        ),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].request.method", "TRACE"),
        "{:?}",
        imported.warnings
    );
    assert!(
        !imported
            .warnings
            .iter()
            .any(|w| w.path == "item[0].request.url.variable"),
        "url.variable should now map to path_params without warning: {:?}",
        imported.warnings
    );
    let first_req = imported.collection.items[0]
        .as_request()
        .expect("first item is request");
    assert_eq!(first_req.path_params, vec![Param::new("id", "1")]);
    assert!(
        has_warning("item[0].request.url.hash", "hash"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].request.cookie", "cookie"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].request.proxy", "proxy"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].request.body.mode", "graphql"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[0].request.auth.type", "oauth2"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[1].event[0].script.src", "src"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[1].event[1].listen", "weird"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[2].request.body.formdata[0].src", "多文件"),
        "{:?}",
        imported.warnings
    );
    assert!(
        has_warning("item[2].request.body.formdata[1].type", "graphql"),
        "{:?}",
        imported.warnings
    );
    assert!(
        !imported
            .warnings
            .iter()
            .any(|w| w.path == "item[1].event[2].script.exec"),
        "supported script event should not warn: {:?}",
        imported.warnings
    );

    // Unsupported fields fall back safely instead of silently changing meaning.
    let Item::Request(unsupported) = &imported.collection.items[0] else {
        panic!("expected request");
    };
    assert_eq!(unsupported.method, HttpMethod::Get);
    assert_eq!(unsupported.body, RequestBody::None);
    assert_eq!(unsupported.auth, Auth::Inherit);

    let Item::Request(ext_script) = &imported.collection.items[1] else {
        panic!("expected request");
    };
    assert_eq!(ext_script.scripts.events.len(), 1);
    assert_eq!(ext_script.scripts.events[0].code, "pm.test('x', () => {})");

    let Item::Request(multipart) = &imported.collection.items[2] else {
        panic!("expected request");
    };
    assert_eq!(
        multipart.body,
        RequestBody::Multipart {
            parts: vec![FormPart::File {
                key: "files".to_string(),
                path: "a.txt".to_string(),
                enabled: true,
                content_type: None,
            }]
        }
    );
}

#[test]
fn import_environment_maps_secret_enabled_and_metadata() {
    let value = json!({
        "id": "env-id-ignored",
        "name": "Dev Env",
        "values": [
            {"key": "baseUrl", "value": "http://127.0.0.1:8080", "type": "default", "enabled": true},
            {"key": "token", "value": "env-secret-value-123", "type": "secret", "enabled": true},
            {"key": "disabled", "value": "off", "type": "default", "enabled": false},
            {"key": "num", "value": 42, "type": "default", "enabled": true}
        ],
        "_postman_variable_scope": "environment",
        "_postman_exported_using": "Postman/11"
    });
    let imported = import_environment_json(&value.to_string()).expect("import env");
    assert_eq!(imported.environment.name, "Dev Env");
    assert_eq!(imported.environment.variables.len(), 4);
    assert_eq!(
        imported.environment.variables[0],
        Variable::new("baseUrl", "http://127.0.0.1:8080")
    );
    assert_eq!(
        imported.environment.variables[1],
        Variable::new("token", "env-secret-value-123").secret()
    );
    assert_eq!(
        imported.environment.variables[2],
        Variable::new("disabled", "off").disabled()
    );
    assert_eq!(
        imported.environment.variables[3],
        Variable::new("num", "42")
    );
    assert!(imported
        .warnings
        .iter()
        .any(|w| w.path == "values[3].value" && w.reason.contains("不是字符串")));
    assert_eq!(imported.warnings.len(), 1, "{:?}", imported.warnings);

    match import_postman_json(&value.to_string()).expect("detect env") {
        PostmanImport::Environment(env) => assert_eq!(env.environment.name, "Dev Env"),
        other => panic!("expected environment, got {other:?}"),
    }
    match import_postman_json(&sample_collection_json()).expect("detect collection") {
        PostmanImport::Collection(collection) => assert_eq!(collection.collection.name, "Demo API"),
        other => panic!("expected collection, got {other:?}"),
    }
}

#[test]
fn import_errors_for_corrupt_or_invalid_documents() {
    let cases: Vec<(&str, ErrorKind)> = vec![
        ("{not json", ErrorKind::CorruptData),
        ("[]", ErrorKind::CorruptData),
        (r#"{"info":{"name":"X"}}"#, ErrorKind::CorruptData),
        (
            r#"{"info":{"name":"X","schema":"https://schema.getpostman.com/json/collection/v2.0.0/collection.json"},"item":[]}"#,
            ErrorKind::Unsupported,
        ),
        (
            r#"{"info":{"name":"X"},"item":"nope"}"#,
            ErrorKind::CorruptData,
        ),
        (
            r#"{"info":{"name":"X"},"item":[{"name":"A"}]}"#,
            ErrorKind::CorruptData,
        ),
    ];
    for (text, expected) in cases {
        let error = import_collection_json(text).expect_err(text);
        assert_eq!(error.kind, expected, "text: {text} -> {error:?}");
    }

    let env_cases: Vec<(&str, ErrorKind)> = vec![
        ("{bad", ErrorKind::CorruptData),
        (r#"{"values":[]}"#, ErrorKind::CorruptData),
        (r#"{"name":"E"}"#, ErrorKind::CorruptData),
        (r#"{"name":"E","values":null}"#, ErrorKind::CorruptData),
        (r#"{"name":"E","values":{}}"#, ErrorKind::CorruptData),
        (
            r#"{"name":"G","values":[],"_postman_variable_scope":"globals"}"#,
            ErrorKind::Unsupported,
        ),
    ];
    for (text, expected) in env_cases {
        let error = import_environment_json(text).expect_err(text);
        assert_eq!(error.kind, expected, "text: {text} -> {error:?}");
    }
    let error = import_postman_json(r#"{"name":"E","info":{"name":"C"},"values":[]}"#)
        .expect_err("ambiguous document");
    assert_eq!(error.kind, ErrorKind::CorruptData);
}

#[test]
fn import_into_workspace_protects_existing_data_and_rejects_name_conflicts() {
    let dir = TempDir::new().expect("tempdir");
    let mut workspace = Workspace::open(dir.path()).expect("open workspace");
    workspace
        .save_collection(Collection::new("Existing"))
        .expect("save existing collection");
    workspace
        .save_environment(Environment::new("Existing Env"))
        .expect("save existing env");
    let before = snapshot_dir(dir.path());

    let error = import_collection_into_workspace(&mut workspace, "{bad").expect_err("corrupt");
    assert_eq!(error.kind, ErrorKind::CorruptData);
    assert_eq!(snapshot_dir(dir.path()), before);
    assert_eq!(workspace.collections().len(), 1);

    let invalid_structure = r#"{"info":{"name":"New","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[{"name":"A"}]}"#;
    let error = import_collection_into_workspace(&mut workspace, invalid_structure)
        .expect_err("invalid structure");
    assert_eq!(error.kind, ErrorKind::CorruptData);
    assert_eq!(snapshot_dir(dir.path()), before);

    // Same-name collection must be rejected without overwriting.
    let conflict_collection = json!({
        "info": {"name": "Existing", "schema": POSTMAN_COLLECTION_SCHEMA},
        "item": []
    })
    .to_string();
    let error = import_collection_into_workspace(&mut workspace, &conflict_collection)
        .expect_err("collection conflict");
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(snapshot_dir(dir.path()), before);
    assert_eq!(workspace.collections().len(), 1);
    assert_eq!(workspace.collections()[0].name, "Existing");

    let conflict_env = json!({"name": "Existing Env", "values": []}).to_string();
    let error = import_environment_into_workspace(&mut workspace, &conflict_env)
        .expect_err("environment conflict");
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(snapshot_dir(dir.path()), before);
    assert_eq!(workspace.environments().len(), 1);

    // Successful imports persist to disk and survive reload.
    let collection = json!({
        "info": {"name": "Fresh", "schema": POSTMAN_COLLECTION_SCHEMA},
        "item": [{"name": "Ping", "request": {"method": "GET", "url": "http://127.0.0.1:1/ping"}}]
    })
    .to_string();
    let imported = import_collection_into_workspace(&mut workspace, &collection).expect("import");
    assert_eq!(imported.collection.name, "Fresh");
    let env = json!({"name": "Fresh Env", "values": [{"key": "a", "value": "1", "type": "default", "enabled": true}]})
        .to_string();
    import_environment_into_workspace(&mut workspace, &env).expect("import env");

    let reopened = Workspace::open(dir.path()).expect("reopen");
    assert_eq!(reopened.collections().len(), 2);
    assert_eq!(reopened.environments().len(), 2);
    assert!(reopened.collection_by_name("Fresh").is_some());
    assert!(reopened.environment_by_name("Fresh Env").is_some());
}

// ---------------------------------------------------------------------------
// Postman export
// ---------------------------------------------------------------------------

#[test]
fn collection_export_roundtrip_and_default_secret_removal() {
    let imported = import_collection_json(&sample_collection_json()).expect("import");
    let original = imported.collection;

    // Explicit raw export round-trips the whole model (apart from generated ids).
    let raw_json = export_collection_json_with_options(
        &original,
        ExportOptions {
            include_secrets: true,
        },
    )
    .expect("export raw");
    assert!(raw_json.contains("SUPER_SECRET_TOKEN_VALUE_9f3"));
    let reimported = import_collection_json(&raw_json).expect("reimport raw");
    assert!(reimported.warnings.is_empty(), "{:?}", reimported.warnings);
    assert_collection_eq(&original, &reimported.collection);

    // Default export keeps structure/references but removes secret plaintext.
    let default_json = export_collection_json(&original).expect("export default");
    assert!(!default_json.contains("SUPER_SECRET_TOKEN_VALUE_9f3"));
    assert!(default_json.contains("{{token}}"));
    assert!(default_json.contains("{{apiKey}}"));
    assert!(default_json.contains("{{secretHeader}}"));
    let value: Value = serde_json::from_str(&default_json).expect("valid export json");
    assert_eq!(value["info"]["schema"], POSTMAN_COLLECTION_SCHEMA);
    let variables = value["variable"].as_array().expect("variables array");
    let token = variables
        .iter()
        .find(|v| v["key"] == "token")
        .expect("token variable kept");
    assert_eq!(token["type"], "secret");
    assert_eq!(token["value"], "");
    let base_url = variables
        .iter()
        .find(|v| v["key"] == "baseUrl")
        .expect("baseUrl variable kept");
    assert_eq!(base_url["value"], "http://127.0.0.1:8080");

    let reimported_default = import_collection_json(&default_json).expect("reimport default");
    assert!(
        reimported_default.warnings.is_empty(),
        "{:?}",
        reimported_default.warnings
    );
    let mut expected = original.clone();
    expected.variables[1].value = String::new();
    assert_collection_eq(&expected, &reimported_default.collection);
}

#[test]
fn collection_export_redacts_literal_credentials_and_secret_params() {
    let mut collection = Collection::new("Secrets");
    let mut request = Request::new("SecretReq", HttpMethod::Post, "https://example.com/secret");
    request.query = vec![Param {
        key: "q".to_string(),
        value: "LITERAL_QUERY_SECRET_mno".to_string(),
        enabled: true,
        secret: true,
    }];
    request.headers = vec![
        Param::new("X-Plain", "visible"),
        Param {
            key: "X-Secret".to_string(),
            value: "LITERAL_HEADER_SECRET_jkl".to_string(),
            enabled: true,
            secret: true,
        },
    ];
    request.auth = Auth::Basic {
        username: "user".to_string(),
        password: "LITERAL_BASIC_PASSWORD_def".to_string(),
    };
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: "{\"ok\":true}".to_string(),
    };
    collection.items.push(Item::Request(request));
    collection.auth = Auth::Bearer {
        token: "LITERAL_BEARER_SECRET_abc".to_string(),
    };
    collection
        .variables
        .push(Variable::new("token", "LITERAL_VARIABLE_SECRET_xyz").secret());
    collection
        .variables
        .push(Variable::new("ref", "{{token}}").secret());

    let default_json = export_collection_json(&collection).expect("export default");
    for secret in [
        "LITERAL_QUERY_SECRET_mno",
        "LITERAL_HEADER_SECRET_jkl",
        "LITERAL_BASIC_PASSWORD_def",
        "LITERAL_BEARER_SECRET_abc",
        "LITERAL_VARIABLE_SECRET_xyz",
    ] {
        assert!(
            !default_json.contains(secret),
            "leaked {secret}: {default_json}"
        );
    }
    assert!(default_json.contains("visible"));
    assert!(default_json.contains("{{token}}"));
    let reimported = import_collection_json(&default_json).expect("reimport default");
    assert!(reimported.warnings.is_empty(), "{:?}", reimported.warnings);
    // Secret markers and references survive the default export.
    let token_var = reimported
        .collection
        .variables
        .iter()
        .find(|v| v.key == "token")
        .expect("token");
    assert!(token_var.secret);
    assert_eq!(token_var.value, "");
    let ref_var = reimported
        .collection
        .variables
        .iter()
        .find(|v| v.key == "ref")
        .expect("ref");
    assert!(ref_var.secret);
    assert_eq!(ref_var.value, "{{token}}");
    let Item::Request(req) = &reimported.collection.items[0] else {
        panic!("request");
    };
    assert!(req.query[0].secret);
    assert!(req.headers[1].secret);
    assert_eq!(req.headers[0].value, "visible");

    let raw_json = export_collection_json_with_options(
        &collection,
        ExportOptions {
            include_secrets: true,
        },
    )
    .expect("export raw");
    for secret in [
        "LITERAL_QUERY_SECRET_mno",
        "LITERAL_HEADER_SECRET_jkl",
        "LITERAL_BASIC_PASSWORD_def",
        "LITERAL_BEARER_SECRET_abc",
        "LITERAL_VARIABLE_SECRET_xyz",
    ] {
        assert!(raw_json.contains(secret), "raw export lost {secret}");
    }
}

#[test]
fn environment_export_roundtrip_and_secret_protection() {
    let env = Environment {
        id: uuid::Uuid::new_v4(),
        name: "Prod".to_string(),
        variables: vec![
            Variable::new("baseUrl", "https://api.example.com"),
            Variable::new("token", "ENV_SECRET_VALUE_123").secret(),
            Variable::new("disabled", "off").disabled(),
        ],
    };
    let default_json = export_environment_json(&env).expect("export default");
    assert!(!default_json.contains("ENV_SECRET_VALUE_123"));
    assert!(default_json.contains("https://api.example.com"));
    let value: Value = serde_json::from_str(&default_json).expect("json");
    assert_eq!(value["_postman_variable_scope"], "environment");
    let token = value["values"]
        .as_array()
        .expect("values")
        .iter()
        .find(|v| v["key"] == "token")
        .expect("token");
    assert_eq!(token["type"], "secret");
    assert_eq!(token["value"], "");
    assert_eq!(token["enabled"], true);
    let reimported = import_environment_json(&default_json).expect("reimport");
    assert!(reimported.warnings.is_empty(), "{:?}", reimported.warnings);
    assert_eq!(reimported.environment.name, "Prod");
    assert_eq!(reimported.environment.variables[0], env.variables[0]);
    assert_eq!(reimported.environment.variables[1].key, "token");
    assert!(reimported.environment.variables[1].secret);
    assert_eq!(reimported.environment.variables[1].value, "");
    assert_eq!(reimported.environment.variables[2], env.variables[2]);

    let raw_json = export_environment_json_with_options(
        &env,
        ExportOptions {
            include_secrets: true,
        },
    )
    .expect("export raw");
    assert!(raw_json.contains("ENV_SECRET_VALUE_123"));
    let raw_imported = import_environment_json(&raw_json).expect("reimport raw");
    assert_eq!(raw_imported.environment.name, env.name);
    assert_eq!(raw_imported.environment.variables, env.variables);
}

// ---------------------------------------------------------------------------
// cURL import
// ---------------------------------------------------------------------------

#[test]
fn curl_parse_handles_quotes_escapes_continuations_headers_and_json() {
    let command = r#"curl -sS -X POST 'http://127.0.0.1:8080/echo?a=1&b=two%20words' \
  -H 'X-Custom: hello world' \
  -H "X-Quote: say \"hi\"" \
  -H 'Content-Type: application/json' \
  -d '{"name": "a b", "quote": "it'\''s"}'"#;
    let parsed = parse_curl(command).expect("parse");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert!(!parsed.blocked);
    let request = parsed.request;
    assert_eq!(request.method, HttpMethod::Post);
    assert_eq!(request.url, "http://127.0.0.1:8080/echo");
    assert_eq!(
        request.query,
        vec![Param::new("a", "1"), Param::new("b", "two words")]
    );
    assert_eq!(
        request.headers,
        vec![
            Param::new("X-Custom", "hello world"),
            Param::new("X-Quote", "say \"hi\""),
            Param::new("Content-Type", "application/json"),
        ]
    );
    assert_eq!(
        request.body,
        RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: "{\"name\": \"a b\", \"quote\": \"it's\"}".to_string(),
        }
    );
    assert_eq!(request.auth, Auth::Inherit);

    // Attached short option values and --url/--request long forms.
    let attached = import_curl("curl --request PUT --url https://example.com/x -XPUT -H'X-A: 1'")
        .expect("parse");
    assert!(attached.warnings.is_empty(), "{:?}", attached.warnings);
    assert_eq!(attached.request.method, HttpMethod::Put);
    assert_eq!(attached.request.url, "https://example.com/x");
    assert_eq!(attached.request.headers, vec![Param::new("X-A", "1")]);

    // PowerShell/Windows cmd line continuations are accepted as well.
    let ps = parse_curl("curl -X POST `\n  -H 'X-A: 1' `\n  https://example.com/ps")
        .expect("parse powershell continuation");
    assert!(ps.warnings.is_empty(), "{:?}", ps.warnings);
    assert_eq!(ps.request.method, HttpMethod::Post);
    assert_eq!(ps.request.headers, vec![Param::new("X-A", "1")]);
    assert_eq!(ps.request.url, "https://example.com/ps");
    let cmd = parse_curl("curl -X POST ^\r\n  -H 'X-B: 2' ^\r\n  https://example.com/cmd")
        .expect("parse cmd continuation");
    assert!(cmd.warnings.is_empty(), "{:?}", cmd.warnings);
    assert_eq!(cmd.request.headers, vec![Param::new("X-B", "2")]);
    assert_eq!(cmd.request.url, "https://example.com/cmd");
}

#[test]
fn curl_get_and_urlencoded_bodies() {
    let get = parse_curl(
        "curl -G --url 'http://127.0.0.1:8080/search?debug=true' -d 'q=hello+world' --data-urlencode 'lang=zh CN'",
    )
    .expect("parse get");
    assert!(get.warnings.is_empty(), "{:?}", get.warnings);
    assert_eq!(get.request.method, HttpMethod::Get);
    assert_eq!(get.request.url, "http://127.0.0.1:8080/search");
    assert_eq!(
        get.request.query,
        vec![
            Param::new("debug", "true"),
            Param::new("q", "hello world"),
            Param::new("lang", "zh CN"),
        ]
    );
    assert_eq!(get.request.body, RequestBody::None);

    let form = parse_curl(
        "curl -X POST 'http://127.0.0.1:8080/form' -d 'a=1&b=two+words&c=%E4%B8%AD%E6%96%87'",
    )
    .expect("parse form");
    assert!(form.warnings.is_empty(), "{:?}", form.warnings);
    assert_eq!(
        form.request.body,
        RequestBody::UrlEncoded {
            params: vec![
                Param::new("a", "1"),
                Param::new("b", "two words"),
                Param::new("c", "中文"),
            ]
        }
    );

    // Non form-shaped data stays raw but keeps curl's default content type.
    let raw = parse_curl("curl -d '{\"a\":1}' 'http://127.0.0.1:8080/raw'").expect("parse raw");
    assert!(raw.warnings.is_empty(), "{:?}", raw.warnings);
    assert_eq!(raw.request.method, HttpMethod::Post);
    assert_eq!(
        raw.request.body,
        RequestBody::Raw {
            content_type: "application/x-www-form-urlencoded".to_string(),
            text: "{\"a\":1}".to_string(),
        }
    );
}

#[test]
fn curl_multipart_and_auth_import() {
    let command = "curl -F 'title=hello world' -F 'file=@C:\\tmp\\a.txt;type=text/plain' --form-string 'literal=@not-file' -u 'alice:p@ss:word' 'http://127.0.0.1:8080/upload'";
    let parsed = parse_curl(command).expect("parse multipart");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(parsed.request.method, HttpMethod::Post);
    assert_eq!(parsed.request.url, "http://127.0.0.1:8080/upload");
    assert_eq!(
        parsed.request.auth,
        Auth::Basic {
            username: "alice".to_string(),
            password: "p@ss:word".to_string(),
        }
    );
    assert_eq!(
        parsed.request.body,
        RequestBody::Multipart {
            parts: vec![
                FormPart::field("title", "hello world"),
                FormPart::File {
                    key: "file".to_string(),
                    path: "C:\\tmp\\a.txt".to_string(),
                    enabled: true,
                    content_type: Some("text/plain".to_string()),
                },
                FormPart::field("literal", "@not-file"),
            ]
        }
    );

    let get_url = parse_curl("curl -u user:pass -I https://example.com/head").expect("head");
    assert_eq!(get_url.request.method, HttpMethod::Head);
    assert_eq!(
        get_url.request.auth,
        Auth::Basic {
            username: "user".to_string(),
            password: "pass".to_string(),
        }
    );
}

#[test]
fn curl_parser_reports_and_blocks_unconvertible_options() {
    let blocked =
        parse_curl("curl -k -L --retry 3 -o out.txt https://example.com/a").expect("parse blocked");
    assert!(blocked.blocked);
    assert!(!blocked.warnings.is_empty());
    let options: Vec<&str> = blocked.warnings.iter().map(|w| w.option.as_str()).collect();
    assert!(options.iter().any(|o| o.contains("-k")), "{options:?}");
    assert!(options.iter().any(|o| o.contains("-L")), "{options:?}");
    assert!(options.iter().any(|o| *o == "--retry"), "{options:?}");
    assert!(options.iter().any(|o| *o == "-o"), "{options:?}");
    assert_eq!(blocked.request.url, "https://example.com/a");
    assert!(blocked.warnings.iter().all(|w| !w.reason.is_empty()));

    let data_file =
        parse_curl("curl --data-binary @C:\\secret.bin https://example.com/a").expect("data file");
    assert!(data_file.blocked);
    assert!(data_file
        .warnings
        .iter()
        .any(|w| w.option == "--data-binary" && w.reason.contains("文件")));
    assert_eq!(data_file.request.method, HttpMethod::Post);
    assert_eq!(data_file.request.url, "https://example.com/a");

    let form_content =
        parse_curl("curl -F 'f=<local.txt' https://example.com/a").expect("form content");
    assert!(form_content.blocked);
    assert!(form_content
        .warnings
        .iter()
        .any(|w| w.option == "-F/--form" && w.reason.contains("<")));

    let form_modifier = parse_curl(
        "curl -F 'file=@a.txt;filename=renamed.txt;headers=X-A: 1' https://example.com/a",
    )
    .expect("form modifier");
    assert!(form_modifier.blocked);
    assert!(form_modifier
        .warnings
        .iter()
        .any(|w| w.reason.contains("filename=")));
    assert!(form_modifier
        .warnings
        .iter()
        .any(|w| w.reason.contains("headers=")));

    let trace = parse_curl("curl -X TRACE https://example.com/a").expect("trace");
    assert!(trace.blocked);
    assert!(trace
        .warnings
        .iter()
        .any(|w| w.option == "-X/--request" && w.reason.contains("TRACE")));
    assert_eq!(trace.request.method, HttpMethod::Get);

    let multi = parse_curl("curl https://a.example/x https://b.example/y").expect("multi url");
    assert!(multi.blocked);
    assert!(multi.warnings.iter().any(|w| w.option == "url"));
    assert_eq!(multi.request.url, "https://a.example/x");

    let pipe = parse_curl("curl https://example.com/a | jq .").expect("pipe");
    assert!(pipe.blocked);
    assert!(pipe.warnings.iter().any(|w| w.option == "|"));

    let double_amp = parse_curl("curl https://example.com/a && echo done").expect("&&");
    assert!(double_amp.blocked);
    assert!(double_amp.warnings.iter().any(|w| w.option == "&&"));

    let expansion = parse_curl("curl \"https://example.com/$USER\"").expect("expansion");
    assert!(expansion.blocked);
    assert!(expansion.warnings.iter().any(|w| w.option == "$"));
}

#[test]
fn curl_parser_never_runs_shell_commands_and_validates_input() {
    let marker =
        std::env::temp_dir().join(format!("kitepost-curl-marker-{}.txt", uuid::Uuid::new_v4()));
    let command = format!(
        "curl https://example.com/$(echo injected > \"{}\")",
        marker.display()
    );
    let parsed = parse_curl(&command).expect("parse substitution");
    assert!(parsed.blocked);
    assert!(parsed.warnings.iter().any(|w| w.option == "$"));
    assert!(!marker.exists(), "shell command must never be executed");

    assert!(parse_curl("").is_err());
    assert!(parse_curl("wget https://example.com").is_err());
    assert!(parse_curl("curl -X POST -d 'a=1'").is_err());
    assert!(parse_curl("curl -H").is_err());
}

// ---------------------------------------------------------------------------
// cURL export
// ---------------------------------------------------------------------------

#[test]
fn curl_export_roundtrip_matches_method_url_query_headers_and_body() {
    // GET with query and custom header.
    let mut get = Request::new("Get", HttpMethod::Get, "http://127.0.0.1:8080/echo");
    get.query = vec![
        Param::new("a", "1"),
        Param::new("b", "two words"),
        Param::new("c", "中文/路径"),
    ];
    get.headers = vec![Param::new("X-Test", "a b")];
    let exported = export_curl(&get);
    let parsed = parse_curl(&exported).expect("parse exported get");
    assert!(
        parsed.warnings.is_empty(),
        "{} -> {:?}",
        exported,
        parsed.warnings
    );
    assert_eq!(parsed.request.method, HttpMethod::Get);
    assert_eq!(parsed.request.url, get.url);
    assert_eq!(parsed.request.query, get.query);
    assert_eq!(parsed.request.headers, get.headers);
    assert_eq!(parsed.request.body, RequestBody::None);

    // POST JSON with quotes, apostrophes, newlines, dollars and backslashes.
    let json_text = "{\"msg\": \"it's $HOME \\\\ \\\"quoted\\\"\\nline2\"}";
    let mut post = Request::new("Post", HttpMethod::Post, "http://127.0.0.1:8080/echo");
    post.headers = vec![Param::new("Content-Type", "application/json")];
    post.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: json_text.to_string(),
    };
    let exported = export_curl(&post);
    assert!(exported.contains("--data-raw"), "{exported}");
    let parsed = parse_curl(&exported).expect("parse exported post");
    assert!(
        parsed.warnings.is_empty(),
        "{} -> {:?}",
        exported,
        parsed.warnings
    );
    assert_eq!(parsed.request.method, HttpMethod::Post);
    assert_eq!(parsed.request.url, post.url);
    assert_eq!(parsed.request.headers, post.headers);
    assert_eq!(
        parsed.request.body,
        RequestBody::Raw {
            content_type: "application/json".to_string(),
            text: json_text.to_string(),
        }
    );

    // Urlencoded body with characters that need encoding/decoding.
    let mut form = Request::new("Form", HttpMethod::Post, "http://127.0.0.1:8080/form");
    form.body = RequestBody::UrlEncoded {
        params: vec![
            Param::new("a", "1"),
            Param::new("space", "two words"),
            Param::new("eq", "x=y&z"),
            Param::new("zh", "中文"),
        ],
    };
    let exported = export_curl(&form);
    let parsed = parse_curl(&exported).expect("parse exported form");
    assert!(
        parsed.warnings.is_empty(),
        "{} -> {:?}",
        exported,
        parsed.warnings
    );
    assert_eq!(parsed.request.method, HttpMethod::Post);
    assert_eq!(parsed.request.url, form.url);
    assert_eq!(parsed.request.body, form.body);

    // Multipart form with a field and a file.
    let mut multipart = Request::new("Upload", HttpMethod::Post, "http://127.0.0.1:8080/upload");
    multipart.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("title", "hello world"),
            FormPart::field("literal", "@not-a-file"),
            FormPart::File {
                key: "file".to_string(),
                path: "C:\\tmp\\a.txt".to_string(),
                enabled: true,
                content_type: Some("text/plain".to_string()),
            },
        ],
    };
    let exported = export_curl(&multipart);
    assert!(exported.contains("--form-string"), "{exported}");
    let parsed = parse_curl(&exported).expect("parse exported multipart");
    assert!(
        parsed.warnings.is_empty(),
        "{} -> {:?}",
        exported,
        parsed.warnings
    );
    assert_eq!(parsed.request.method, HttpMethod::Post);
    assert_eq!(parsed.request.url, multipart.url);
    assert_eq!(parsed.request.body, multipart.body);

    // Remaining methods round-trip through -X.
    for method in [
        HttpMethod::Put,
        HttpMethod::Patch,
        HttpMethod::Delete,
        HttpMethod::Head,
        HttpMethod::Options,
    ] {
        let request = Request::new("M", method, "https://example.com/m");
        let exported = export_curl(&request);
        let parsed = parse_curl(&exported).expect("parse method");
        assert!(
            parsed.warnings.is_empty(),
            "{exported} -> {:?}",
            parsed.warnings
        );
        assert_eq!(parsed.request.method, method);
        assert_eq!(parsed.request.url, request.url);
    }
}

#[test]
fn curl_export_redacts_secrets_and_keeps_variable_references() {
    let mut request = Request::new("Secret", HttpMethod::Post, "http://127.0.0.1:8080/echo");
    request.query = vec![Param {
        key: "q".to_string(),
        value: "LITERAL_QUERY_SECRET_mno".to_string(),
        enabled: true,
        secret: true,
    }];
    request.headers = vec![
        Param::new("X-Plain", "ok"),
        Param {
            key: "X-Secret".to_string(),
            value: "LITERAL_HEADER_SECRET_jkl".to_string(),
            enabled: true,
            secret: true,
        },
    ];
    request.auth = Auth::Basic {
        username: "user".to_string(),
        password: "LITERAL_BASIC_PASSWORD_def".to_string(),
    };
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: "{\"ok\":true}".to_string(),
    };
    let exported = export_curl(&request);
    for secret in [
        "LITERAL_QUERY_SECRET_mno",
        "LITERAL_HEADER_SECRET_jkl",
        "LITERAL_BASIC_PASSWORD_def",
    ] {
        assert!(!exported.contains(secret), "leaked {secret}: {exported}");
    }
    assert!(exported.contains("***REDACTED***"), "{exported}");
    assert!(exported.contains("X-Plain: ok"), "{exported}");
    let reparsed = parse_curl(&exported).expect("parse redacted");
    assert!(reparsed.warnings.is_empty(), "{:?}", reparsed.warnings);
    assert_eq!(reparsed.request.method, HttpMethod::Post);
    assert_eq!(reparsed.request.query[0].value, "***REDACTED***");
    assert_eq!(reparsed.request.headers[1].value, "***REDACTED***");
    assert_eq!(
        reparsed.request.auth,
        Auth::Basic {
            username: "user".to_string(),
            password: "***REDACTED***".to_string(),
        }
    );

    // Variable references survive unmodified.
    let mut refs = Request::new("Refs", HttpMethod::Get, "{{baseUrl}}/me");
    refs.headers = vec![Param::new("Authorization", "Bearer {{token}}")];
    let ref_export = export_curl(&refs);
    assert!(ref_export.contains("{{baseUrl}}"), "{ref_export}");
    assert!(ref_export.contains("{{token}}"), "{ref_export}");
    let ref_parsed = parse_curl(&ref_export).expect("parse refs");
    assert!(ref_parsed.warnings.is_empty(), "{:?}", ref_parsed.warnings);
    assert_eq!(ref_parsed.request.url, "{{baseUrl}}/me");
    assert_eq!(
        ref_parsed.request.headers,
        vec![Param::new("Authorization", "Bearer {{token}}")]
    );

    // Literal API key in query/header is redacted by default, kept only on opt-in.
    let mut api = Request::new("Api", HttpMethod::Get, "https://example.com/api");
    api.auth = Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key: "api_key".to_string(),
        value: "LITERAL_APIKEY_VALUE_ghi".to_string(),
    };
    let default_export = export_curl(&api);
    assert!(!default_export.contains("LITERAL_APIKEY_VALUE_ghi"));
    assert!(default_export.contains("***REDACTED***"));
    let raw_export = export_curl_with_options(
        &api,
        CurlExportOptions {
            redact_secrets: false,
        },
    );
    assert!(raw_export.contains("LITERAL_APIKEY_VALUE_ghi"));
    let raw_parsed = parse_curl(&raw_export).expect("parse raw api key");
    assert_eq!(
        raw_parsed.request.query,
        vec![Param::new("api_key", "LITERAL_APIKEY_VALUE_ghi")]
    );
}

#[test]
fn curl_export_skips_disabled_params_and_uses_posix_quoting() {
    let mut request = Request::new("Escape", HttpMethod::Post, "http://127.0.0.1:8080/a'b");
    request.query = vec![Param::new("keep", "1"), Param::new("skip", "2").disabled()];
    request.headers = vec![
        Param::new("X-Quote", "O'Reilly"),
        Param::new("X-Disabled", "nope").disabled(),
    ];
    request.body = RequestBody::Raw {
        content_type: "text/plain".to_string(),
        text: "line1\nline2 'single' \"double\"\n".to_string(),
    };
    let exported = export_curl(&request);
    assert!(
        exported.contains("'\\''"),
        "expected POSIX single quote escape: {exported}"
    );
    assert!(!exported.contains("skip"), "{exported}");
    assert!(!exported.contains("X-Disabled"), "{exported}");
    let parsed = parse_curl(&exported).expect("parse escaped");
    assert!(
        parsed.warnings.is_empty(),
        "{} -> {:?}",
        exported,
        parsed.warnings
    );
    assert_eq!(parsed.request.url, "http://127.0.0.1:8080/a'b");
    assert_eq!(parsed.request.query, vec![Param::new("keep", "1")]);
    // The raw body's content type is represented as an explicit header; the
    // transmitted request is equivalent to the original body.content_type.
    assert_eq!(
        parsed.request.headers,
        vec![
            Param::new("X-Quote", "O'Reilly"),
            Param::new("Content-Type", "text/plain"),
        ]
    );
    assert_eq!(
        parsed.request.body,
        RequestBody::Raw {
            content_type: "text/plain".to_string(),
            text: "line1\nline2 'single' \"double\"\n".to_string(),
        }
    );
}
