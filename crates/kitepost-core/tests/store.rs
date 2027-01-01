use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use kitepost_core::error::ErrorKind;
use kitepost_core::model::{
    deserialize_with_warnings, ApiKeyLocation, Auth, Collection, Environment, FormPart,
    HistoryEntry, HttpMethod, Item, Param, Request, RequestBody, ScriptEvent, ScriptStage,
    Settings, Variable,
};
use kitepost_core::redact::{redact_request_snapshot, Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::store::{atomic_write_json, Workspace};
use tempfile::TempDir;
use uuid::Uuid;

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

fn json_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries {
            let path = entry.expect("entry").path();
            if path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn sample_collection() -> Collection {
    let mut collection = Collection::new("演示集合");
    collection.description = Some("collection description".into());
    collection.variables = vec![
        Variable::new("baseUrl", "http://127.0.0.1:3000"),
        Variable::new("apiToken", "collection-secret-001").secret(),
        Variable::new("disabledVar", "off").disabled(),
    ];
    collection.auth = Auth::Bearer {
        token: "{{apiToken}}".into(),
    };
    collection
        .scripts
        .push_post_response("pm.test('collection', () => {});");

    let mut first = Request::new("首个请求", HttpMethod::Post, "{{baseUrl}}/echo");
    first.query = vec![
        Param::new("tag", "a"),
        Param::new("disabled", "nope").disabled(),
        Param::new("tag", "b"),
    ];
    first.headers = vec![
        Param::new("X-Order", "1"),
        Param::new("X-Order", "2"),
        Param::new("X-Secret", "{{apiToken}}").secret(),
    ];
    first.body = RequestBody::Raw {
        content_type: "application/json".into(),
        text: "{\"hello\":\"world\"}".into(),
    };
    first.auth = Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key: "X-Api-Key".into(),
        value: "{{apiToken}}".into(),
    };
    first.scripts.events = vec![
        ScriptEvent::post_response("post script"),
        ScriptEvent::pre_request("pre script"),
    ];
    first.timeout_ms = Some(1500);

    let mut nested = Request::new("内层请求", HttpMethod::Put, "{{baseUrl}}/items/1");
    nested.body = RequestBody::UrlEncoded {
        params: vec![Param::new("name", "值"), Param::new("off", "x").disabled()],
    };
    let mut inner_folder = kitepost_core::model::Folder::new("文件夹");
    inner_folder.variables = vec![Variable::new("folderVar", "fv")];
    inner_folder.auth = Auth::Basic {
        username: "user".into(),
        password: "{{apiToken}}".into(),
    };
    inner_folder.scripts.push_pre_request("folder pre");
    inner_folder.items.push(Item::Request(nested));

    let mut multipart = Request::new("上传", HttpMethod::Post, "{{baseUrl}}/upload");
    multipart.body = RequestBody::Multipart {
        parts: vec![
            FormPart::field("field", "value"),
            FormPart::file("file", "C:/tmp/example.txt"),
        ],
    };

    collection.items = vec![
        Item::Request(first),
        Item::Folder(inner_folder),
        Item::Request(multipart),
    ];
    collection
}

fn sample_environment() -> Environment {
    let mut environment = Environment::new("测试环境");
    environment.variables = vec![
        Variable::new("baseUrl", "http://127.0.0.1:3000"),
        Variable::new("envPassword", "env-secret-002").secret(),
        Variable::new("region", "local").disabled(),
    ];
    environment
}

#[test]
fn workspace_layout_atomic_save_and_reload_preserves_order_and_state() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("ws");
    let mut workspace = Workspace::open(&root).unwrap();

    assert!(root.join("collections").is_dir());
    assert!(root.join("environments").is_dir());
    assert!(root.join("history").is_dir());
    assert!(root.join("settings.json").is_file());

    let collection = sample_collection();
    let environment = sample_environment();
    let collection_id = collection.id;
    let environment_id = environment.id;
    workspace.save_collection(collection.clone()).unwrap();
    workspace.save_environment(environment.clone()).unwrap();
    workspace
        .save_settings(Settings {
            active_environment_id: Some(environment_id),
            default_timeout_ms: Some(3000),
            ..Settings::default()
        })
        .unwrap();

    let collection_path = root
        .join("collections")
        .join(format!("{collection_id}.json"));
    let environment_path = root
        .join("environments")
        .join(format!("{environment_id}.json"));
    assert!(collection_path.is_file());
    assert!(environment_path.is_file());
    assert!(root.join("settings.json").is_file());
    // Atomic-write temp files must not be left behind.
    for dir in [&root, &root.join("collections"), &root.join("environments")] {
        for file in json_files_in(dir) {
            let name = file.file_name().unwrap().to_string_lossy();
            assert!(!name.starts_with(".tmp-"), "leftover temp file: {name}");
        }
    }

    // Updating the same id must atomically replace the existing file.
    let mut renamed = collection.clone();
    renamed.name = "演示集合（已重命名）".into();
    workspace.save_collection(renamed.clone()).unwrap();
    assert_eq!(json_files_in(&root.join("collections")).len(), 1);

    let reopened = Workspace::open(&root).unwrap();
    assert_eq!(reopened.collections().len(), 1);
    assert_eq!(reopened.collections()[0], renamed);
    assert_eq!(reopened.environment(environment_id).unwrap(), &environment);
    assert_eq!(
        reopened.settings().active_environment_id,
        Some(environment_id)
    );
    assert_eq!(reopened.settings().default_timeout_ms, Some(3000));
    assert!(reopened.warnings().is_empty());

    let loaded = reopened.collection(collection_id).unwrap();
    // Order and enabled flags survive round-trip.
    assert_eq!(
        loaded
            .items
            .iter()
            .map(|item| item.name())
            .collect::<Vec<_>>(),
        vec!["首个请求", "文件夹", "上传"]
    );
    let first = loaded.items[0].as_request().unwrap();
    assert_eq!(
        first.query,
        vec![
            Param::new("tag", "a"),
            Param::new("disabled", "nope").disabled(),
            Param::new("tag", "b"),
        ]
    );
    assert_eq!(first.query[1].enabled, false);
    assert_eq!(first.headers[2].secret, true);
    assert_eq!(first.scripts.events[0].stage, ScriptStage::PostResponse);
    assert_eq!(first.scripts.events[1].stage, ScriptStage::PreRequest);
    let pre_scripts: Vec<_> = first.scripts.scripts_for(ScriptStage::PreRequest).collect();
    assert_eq!(pre_scripts, vec!["pre script"]);
    assert_eq!(loaded.variables[2].enabled, false);
    assert_eq!(loaded.variables[1].secret, true);

    let flat = loaded.flatten_requests();
    assert_eq!(
        flat.iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        vec![
            "演示集合（已重命名） / 首个请求",
            "演示集合（已重命名） / 文件夹 / 内层请求",
            "演示集合（已重命名） / 上传",
        ]
    );
    assert_eq!(flat[1].folders.len(), 1);
    assert_eq!(flat[1].folders[0].name, "文件夹");
    assert_eq!(flat[0].folders.len(), 0);

    // JSON material on disk preserves array order and disabled state.
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&collection_path).unwrap()).unwrap();
    assert_eq!(raw["items"][0]["query"][1]["enabled"], false);
    assert_eq!(raw["items"][0]["query"][1]["key"], "disabled");
    assert_eq!(raw["variables"][1]["secret"], true);
}

#[test]
fn duplicate_requests_get_numbered_display_paths() {
    let mut collection = Collection::new("Duplicates");
    let mut first = Request::new("same", HttpMethod::Get, "http://localhost/1");
    first.id = Uuid::new_v4();
    let mut second = Request::new("same", HttpMethod::Get, "http://localhost/2");
    second.id = Uuid::new_v4();
    collection.items.push(Item::Request(first));
    collection.items.push(Item::Request(second));
    let paths: Vec<_> = collection
        .flatten_requests()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(paths, vec!["Duplicates / same #1", "Duplicates / same #2"]);
}

#[test]
fn history_redacts_secrets_has_no_response_body_and_clear_is_isolated() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();
    let collection = sample_collection();
    let environment = sample_environment();
    let collection_id = collection.id;
    let environment_id = environment.id;
    workspace.save_collection(collection).unwrap();
    workspace.save_environment(environment).unwrap();

    let collection_secret = "collection-secret-001";
    let env_secret = "env-secret-002";

    let mut request = Request::new("敏感请求", HttpMethod::Post, "{{baseUrl}}/secret");
    request.query = vec![
        Param::new("key", collection_secret).secret(),
        Param::new("ref", "{{envPassword}}").secret(),
    ];
    request.headers = vec![
        Param::new("Authorization", format!("Bearer {collection_secret}")),
        Param::new("X-Env", format!("literal-{env_secret}-value")),
    ];
    request.body = RequestBody::Raw {
        content_type: "application/json".into(),
        text: format!("{{\"token\":\"{collection_secret}\",\"ref\":\"{{{{envPassword}}}}\"}}"),
    };
    request.auth = Auth::Bearer {
        token: collection_secret.into(),
    };
    request
        .scripts
        .push_pre_request(format!("const leaked = '{collection_secret}';"));
    assert_eq!(
        request.auth,
        Auth::Bearer {
            token: collection_secret.into()
        }
    );

    let sent_at_ms = 1_735_000_123_456u64;
    let entry = HistoryEntry {
        id: Uuid::new_v4(),
        sent_at_ms,
        collection_id: Some(collection_id),
        environment_id: Some(environment_id),
        request_path: format!("演示集合 / 敏感请求 {collection_secret}"),
        request,
        status_code: Some(200),
        duration_ms: Some(12),
    };
    let entry_id = entry.id;
    let saved = workspace.record_history(entry).unwrap();

    let history_files = json_files_in(&root.join("history"));
    assert_eq!(history_files.len(), 1);
    let expected_name = format!("{sent_at_ms}-{entry_id}.json");
    assert_eq!(
        history_files[0].file_name().unwrap().to_string_lossy(),
        expected_name
    );
    let raw_history = fs::read_to_string(&history_files[0]).unwrap();
    assert!(!raw_history.contains(collection_secret));
    assert!(!raw_history.contains(env_secret));
    assert!(!raw_history.contains("response_body"));
    assert!(!raw_history.contains("\"response\""));
    assert!(!raw_history.contains("200 OK"));
    assert!(raw_history.contains(REDACTED_PLACEHOLDER));
    assert!(raw_history.contains("{{envPassword}}"));
    assert_eq!(
        saved.request.auth,
        Auth::Bearer {
            token: REDACTED_PLACEHOLDER.into()
        }
    );
    assert_eq!(
        saved.request.headers[0].value,
        format!("Bearer {REDACTED_PLACEHOLDER}")
    );
    // Secret references stay readable in history snapshots.
    assert_eq!(saved.request.query[1].value, "{{envPassword}}");
    assert!(saved.request_path.contains(REDACTED_PLACEHOLDER));

    // Redactor callable directly and longest match wins.
    let mut redactor = Redactor::new();
    redactor.register_value("abc").register_value("abcdef");
    assert_eq!(
        redactor.redact("xabcdefabc"),
        format!("x{REDACTED_PLACEHOLDER}{REDACTED_PLACEHOLDER}")
    );
    assert!(redactor.contains_secret("abc"));
    assert_eq!(redactor.redact("安全文本"), "安全文本");
    assert!(redactor
        .redact_json(&serde_json::json!({"a": "abcdef"}))
        .to_string()
        .contains(REDACTED_PLACEHOLDER));

    // Reopening loads the sanitized history entry and chronological order.
    let mut reopened = Workspace::open(root).unwrap();
    assert_eq!(reopened.history().len(), 1);
    assert_eq!(reopened.history()[0], saved);
    assert_eq!(reopened.collection(collection_id).unwrap().name, "演示集合");
    assert_eq!(
        reopened.environment(environment_id).unwrap().name,
        "测试环境"
    );

    let second = HistoryEntry::new(
        sent_at_ms + 10,
        "演示集合 / 第二个",
        Request::new("第二个", HttpMethod::Get, "http://localhost"),
    );
    reopened.record_history(second).unwrap();
    assert_eq!(reopened.history().len(), 2);
    assert!(reopened.history()[0].sent_at_ms < reopened.history()[1].sent_at_ms);
    assert_eq!(
        reopened.history_newest_first()[0].sent_at_ms,
        sent_at_ms + 10
    );

    let removed = reopened.clear_history().unwrap();
    assert_eq!(removed, 2);
    assert!(reopened.history().is_empty());
    assert!(json_files_in(&root.join("history")).is_empty());
    assert!(root
        .join("collections")
        .join(format!("{collection_id}.json"))
        .is_file());
    assert!(root
        .join("environments")
        .join(format!("{environment_id}.json"))
        .is_file());
    assert_eq!(reopened.clear_history().unwrap(), 0);

    let after_clear = Workspace::open(root).unwrap();
    assert!(after_clear.history().is_empty());
    assert_eq!(after_clear.collections()[0].name, "演示集合");
    assert_eq!(after_clear.environments()[0].name, "测试环境");
}

#[test]
fn duplicate_names_and_validation_failures_do_not_change_files() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();
    let collection = sample_collection();
    let environment = sample_environment();
    let collection_id = collection.id;
    workspace.save_collection(collection.clone()).unwrap();
    workspace.save_environment(environment.clone()).unwrap();
    let before = snapshot_dir(root);

    // Same collection name, different id -> conflict, no file change.
    let conflicting = Collection::new(collection.name.clone());
    let conflict_id = conflicting.id;
    let err = workspace.save_collection(conflicting).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("同名集合"));
    assert!(!root
        .join("collections")
        .join(format!("{conflict_id}.json"))
        .exists());
    assert_eq!(snapshot_dir(root), before);
    assert_eq!(workspace.collections().len(), 1);

    // Same environment name, different id -> conflict, no file change.
    let env_conflict = Environment::new(environment.name.clone());
    let env_conflict_id = env_conflict.id;
    let err = workspace.save_environment(env_conflict).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert!(err.message.contains("同名环境"));
    assert!(!root
        .join("environments")
        .join(format!("{env_conflict_id}.json"))
        .exists());
    assert_eq!(snapshot_dir(root), before);

    // Empty name on an existing id -> validation failure, original remains.
    let mut invalid = collection.clone();
    invalid.name = "   ".into();
    let err = workspace.save_collection(invalid).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    assert_eq!(snapshot_dir(root), before);
    assert_eq!(
        workspace.collection(collection_id).unwrap().name,
        collection.name
    );

    // Duplicate node IDs -> validation failure, no new file.
    let mut duplicate_ids = Collection::new("重复 ID 集合");
    let duplicate_collection_id = duplicate_ids.id;
    let shared_id = Uuid::new_v4();
    let mut req_a = Request::new("a", HttpMethod::Get, "http://localhost/a");
    req_a.id = shared_id;
    let mut req_b = Request::new("b", HttpMethod::Get, "http://localhost/b");
    req_b.id = shared_id;
    duplicate_ids.items = vec![Item::Request(req_a), Item::Request(req_b)];
    let err = workspace.save_collection(duplicate_ids).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    assert!(err.message.contains("重复节点 ID"));
    assert!(!root
        .join("collections")
        .join(format!("{duplicate_collection_id}.json"))
        .exists());
    assert_eq!(snapshot_dir(root), before);

    // Empty environment name and variable key validation.
    let mut invalid_env = environment.clone();
    invalid_env.name = String::new();
    let err = workspace.save_environment(invalid_env).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    let mut invalid_var_env = Environment::new("变量为空环境");
    invalid_var_env.variables.push(Variable::new("", "value"));
    let invalid_var_id = invalid_var_env.id;
    let err = workspace.save_environment(invalid_var_env).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    assert!(!root
        .join("environments")
        .join(format!("{invalid_var_id}.json"))
        .exists());
    assert_eq!(snapshot_dir(root), before);

    // Invalid settings do not replace settings.json.
    let err = workspace
        .save_settings(Settings {
            active_environment_id: None,
            default_timeout_ms: Some(0),
            ..Settings::default()
        })
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Input);
    assert_eq!(snapshot_dir(root), before);

    let reopened = Workspace::open(root).unwrap();
    assert_eq!(reopened.collections().len(), 1);
    assert_eq!(reopened.environments().len(), 1);
    assert_eq!(
        reopened.collection(collection_id).unwrap().name,
        collection.name
    );
}

#[test]
fn corrupt_file_open_fails_without_modifying_workspace() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();
    workspace.save_collection(sample_collection()).unwrap();
    workspace.save_environment(sample_environment()).unwrap();

    // Add a malformed collection file.
    let corrupt_id = Uuid::new_v4();
    let corrupt_path = root.join("collections").join(format!("{corrupt_id}.json"));
    fs::write(&corrupt_path, "{ this is not valid json").unwrap();
    let before = snapshot_dir(root);

    let err = Workspace::open(root).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptData);
    assert_eq!(snapshot_dir(root), before);

    // Identifier mismatch is also corrupt and leaves files untouched.
    fs::remove_file(&corrupt_path).unwrap();
    let mut mismatched = sample_collection();
    mismatched.id = Uuid::new_v4();
    let mismatch_path = root.join("collections").join(format!("{corrupt_id}.json"));
    fs::write(
        &mismatch_path,
        serde_json::to_string_pretty(&mismatched).unwrap(),
    )
    .unwrap();
    let before = snapshot_dir(root);
    let err = Workspace::open(root).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptData);
    assert_eq!(snapshot_dir(root), before);

    // Malformed settings.json is rejected before any write.
    fs::remove_file(&mismatch_path).unwrap();
    fs::write(root.join("settings.json"), "not-json").unwrap();
    let before = snapshot_dir(root);
    let err = Workspace::open(root).unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptData);
    assert_eq!(snapshot_dir(root), before);
}

#[test]
fn unknown_fields_warn_while_preserving_known_data() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();
    workspace.save_collection(sample_collection()).unwrap();

    let collection_path = json_files_in(&root.join("collections"))[0].clone();
    let mut raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&collection_path).unwrap()).unwrap();
    raw["unknown_root_field"] = serde_json::json!({"keep": true});
    raw["items"][0]["unknown_request_field"] = serde_json::json!("future");
    fs::write(
        &collection_path,
        serde_json::to_string_pretty(&raw).unwrap(),
    )
    .unwrap();

    let opened = Workspace::open(root).unwrap();
    assert_eq!(opened.collections().len(), 1);
    assert_eq!(opened.collections()[0].items[0].name(), "首个请求");
    let warnings = opened.warnings();
    assert!(
        warnings
            .iter()
            .any(|w| w.path.contains("unknown_root_field")),
        "warnings: {warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.path.contains("unknown_request_field")),
        "warnings: {warnings:?}"
    );
    assert!(warnings.iter().all(|w| w.source.contains("collections")));

    // Helper API also reports unknown fields when deserializing standalone.
    let (value, direct_warnings) = deserialize_with_warnings::<Request>(
        r#"{"id":"00000000-0000-0000-0000-000000000001","name":"r","method":"GET","url":"http://x","future":1}"#,
        "inline",
    )
    .unwrap();
    assert_eq!(value.name, "r");
    assert_eq!(direct_warnings.len(), 1);
    assert_eq!(direct_warnings[0].source, "inline");
    assert!(direct_warnings[0].path.contains("future"));
}

#[test]
fn resolve_by_id_or_name_and_delete_updates_disk() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();
    let collection = Collection::new("Resolve Collection");
    let environment = Environment::new("Resolve Env");
    let collection_id = collection.id;
    let environment_id = environment.id;
    workspace.save_collection(collection).unwrap();
    workspace.save_environment(environment).unwrap();

    assert_eq!(
        workspace
            .resolve_collection(&collection_id.to_string())
            .unwrap()
            .id,
        collection_id
    );
    assert_eq!(
        workspace
            .resolve_collection("Resolve Collection")
            .unwrap()
            .id,
        collection_id
    );
    assert_eq!(
        workspace
            .resolve_environment(&environment_id.to_string())
            .unwrap()
            .id,
        environment_id
    );
    assert_eq!(
        workspace.resolve_environment("Resolve Env").unwrap().id,
        environment_id
    );
    assert_eq!(
        workspace
            .resolve_collection(&Uuid::new_v4().to_string())
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        workspace.resolve_environment("missing").unwrap_err().kind,
        ErrorKind::NotFound
    );

    workspace.delete_collection(collection_id).unwrap();
    workspace.delete_environment(environment_id).unwrap();
    assert!(!root
        .join("collections")
        .join(format!("{collection_id}.json"))
        .exists());
    assert!(!root
        .join("environments")
        .join(format!("{environment_id}.json"))
        .exists());
    assert_eq!(
        workspace.delete_collection(collection_id).unwrap_err().kind,
        ErrorKind::NotFound
    );
    let reopened = Workspace::open(root).unwrap();
    assert!(reopened.collections().is_empty());
    assert!(reopened.environments().is_empty());
}

#[test]
fn atomic_write_cleans_up_temp_file_on_failure() {
    let temp = TempDir::new().unwrap();
    let target = temp.path().join("target-is-a-directory");
    fs::create_dir(&target).unwrap();
    let err = atomic_write_json(&target, &serde_json::json!({"a": 1})).unwrap_err();
    assert!(matches!(
        err.kind,
        ErrorKind::Io | ErrorKind::Input | ErrorKind::Conflict
    ));
    for entry in fs::read_dir(temp.path()).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(!name.starts_with(".tmp-"), "temp file leaked: {name}");
    }
    assert!(target.is_dir());
}

#[test]
fn history_record_with_runtime_redactor_redacts_cli_secret() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let mut workspace = Workspace::open(root).unwrap();

    let mut request = Request::new("运行时密钥", HttpMethod::Get, "http://localhost/me");
    request.headers = vec![Param::new("Authorization", "Bearer runtime-secret-999")];
    let mut runtime = Redactor::new();
    runtime.register_secret("runtime-secret-999");
    let entry = HistoryEntry::new(42, "Collection / 运行时密钥", request);
    let saved = workspace
        .record_history_with_redactor(entry, &runtime)
        .unwrap();
    assert_eq!(
        saved.request.headers[0].value,
        format!("Bearer {REDACTED_PLACEHOLDER}")
    );
    let files = json_files_in(&root.join("history"));
    assert_eq!(files.len(), 1);
    let raw = fs::read_to_string(&files[0]).unwrap();
    assert!(!raw.contains("runtime-secret-999"));
    assert!(raw.contains(REDACTED_PLACEHOLDER));
}

#[test]
fn redact_request_snapshot_preserves_variable_references_and_redacts_literals() {
    let mut request = Request::new("r", HttpMethod::Post, "http://localhost/{{id}}");
    request.headers = vec![
        Param::new("Authorization", "{{token}}").secret(),
        Param::new("X-Secret", "literal-secret").secret(),
    ];
    request.auth = Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key: "api_key".into(),
        value: "{{token}}".into(),
    };
    request.body = RequestBody::Raw {
        content_type: "application/json".into(),
        text: "{\"token\":\"literal-secret\"}".into(),
    };
    let mut redactor = Redactor::new();
    redactor.register_value("literal-secret");
    let sanitized = redact_request_snapshot(&request, &redactor);
    assert_eq!(sanitized.headers[0].value, "{{token}}");
    assert_eq!(sanitized.headers[1].value, REDACTED_PLACEHOLDER);
    assert_eq!(
        sanitized.auth,
        Auth::ApiKey {
            location: ApiKeyLocation::Query,
            key: "api_key".into(),
            value: "{{token}}".into(),
        }
    );
    let serialized = serde_json::to_string(&sanitized).unwrap();
    assert!(!serialized.contains("literal-secret"));
    assert!(serialized.contains("{{token}}"));
}
