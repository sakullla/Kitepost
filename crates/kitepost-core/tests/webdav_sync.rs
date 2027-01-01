//! Integration tests for T2 WebDAV workspace sync (`webdav.rs`):
//! - Local loopback mock WebDAV server (PROPFIND / MKCOL / GET / PUT / DELETE + Basic Auth)
//! - Connection testing & auth failure redaction
//! - E2EE (Argon2id + AES-256-GCM) ciphertext opacity, cross-workspace restore, wrong passphrase rejection, mode mismatch
//! - Non-E2EE default redaction (secrets redacted on server, preserved locally)
//! - Strict scope exclusion (history/, cookies.json, settings.json never synced)
//! - Three-way conflict detection & KeepLocal / UseRemote / KeepBoth resolutions
//! - Tombstone deletion & modify/delete conflict detection
//! - PullOnly & PushOnly modes
//! - Corrupt remote payload rejection without modifying local workspace
//! - TLS verification / custom CA reuse over loopback HTTPS

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::extract::{Request as AxumRequest, State};
use axum::http::header::AUTHORIZATION;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Router;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use kitepost_core::cookies::{CookieJar, StoredCookie};
use kitepost_core::error::ErrorKind;
use kitepost_core::model::{
    Auth, Collection, Environment, HistoryEntry, HttpMethod, Item, Param, Request, Settings,
    Variable,
};
use kitepost_core::redact::REDACTED_PLACEHOLDER;
use kitepost_core::store::Workspace;
use kitepost_core::webdav::{
    decrypt_e2ee_envelope, encrypt_e2ee_envelope, load_baseline_state, resolve_webdav_conflicts,
    save_baseline_state, sync_webdav, test_webdav_connection, workspace_state_key,
    ConflictResolution, ConflictResolutionChoice, SyncBaselineState, SyncConflictKind, SyncMode,
    SyncStatus, WebDavConfig, WebDavCredentials, WebDavTransportOptions,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// In-process mock WebDAV server
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MockDavStore {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
    expected_auth: Option<String>,
}

impl MockDavStore {
    fn new(user: &str, pass: &str) -> Self {
        let mut dirs = BTreeSet::new();
        dirs.insert("/".to_string());
        dirs.insert("/dav/".to_string());
        let expected_auth = Some(format!(
            "Basic {}",
            BASE64_STANDARD.encode(format!("{user}:{pass}").as_bytes())
        ));
        Self {
            dirs,
            files: BTreeMap::new(),
            expected_auth,
        }
    }

    fn dump_all_bytes_lossy(&self) -> String {
        let mut out = String::new();
        for (path, bytes) in &self.files {
            out.push_str(path);
            out.push('\n');
            out.push_str(&String::from_utf8_lossy(bytes));
            out.push('\n');
        }
        out
    }
}

fn norm_dir(path: &str) -> String {
    if path.ends_with('/') {
        path.to_string()
    } else {
        format!("{path}/")
    }
}

fn parent_dir(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => format!("{}/", &trimmed[..idx]),
    }
}

async fn handle_dav(State(store): State<Arc<Mutex<MockDavStore>>>, req: AxumRequest) -> Response {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let auth_hdr = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    {
        let guard = store.lock().unwrap();
        if let Some(expected) = &guard.expected_auth {
            if auth_hdr.as_deref() != Some(expected.as_str()) {
                return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
            }
        }
    }

    match method.as_str() {
        "PROPFIND" => {
            let guard = store.lock().unwrap();
            let dir_key = norm_dir(&path);
            if guard.dirs.contains(&dir_key) || guard.files.contains_key(&path) {
                (
                    StatusCode::MULTI_STATUS,
                    r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:"></d:multistatus>"#,
                )
                    .into_response()
            } else {
                (StatusCode::NOT_FOUND, "Not Found").into_response()
            }
        }
        "MKCOL" => {
            let mut guard = store.lock().unwrap();
            let dir_key = norm_dir(&path);
            if guard.dirs.contains(&dir_key) {
                return (StatusCode::METHOD_NOT_ALLOWED, "Already exists").into_response();
            }
            let parent = parent_dir(&dir_key);
            if !guard.dirs.contains(&parent) {
                return (StatusCode::CONFLICT, "Missing parent").into_response();
            }
            guard.dirs.insert(dir_key);
            (StatusCode::CREATED, "Created").into_response()
        }
        "GET" => {
            let guard = store.lock().unwrap();
            if let Some(bytes) = guard.files.get(&path) {
                (StatusCode::OK, bytes.clone()).into_response()
            } else {
                (StatusCode::NOT_FOUND, "Not Found").into_response()
            }
        }
        "PUT" => {
            let body = to_bytes(req.into_body(), 10 * 1024 * 1024)
                .await
                .unwrap_or_default();
            let mut guard = store.lock().unwrap();
            let parent = parent_dir(&path);
            if !guard.dirs.contains(&parent) {
                return (StatusCode::CONFLICT, "Missing parent").into_response();
            }
            let existed = guard.files.insert(path, body.to_vec()).is_some();
            let status = if existed {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::CREATED
            };
            (status, Body::empty()).into_response()
        }
        "DELETE" => {
            let mut guard = store.lock().unwrap();
            if guard.files.remove(&path).is_some() || guard.dirs.remove(&norm_dir(&path)) {
                (StatusCode::NO_CONTENT, Body::empty()).into_response()
            } else {
                (StatusCode::NOT_FOUND, "Not Found").into_response()
            }
        }
        _ => (StatusCode::METHOD_NOT_ALLOWED, "Unsupported").into_response(),
    }
}

async fn start_mock_webdav(
    user: &str,
    pass: &str,
) -> (
    SocketAddr,
    Arc<Mutex<MockDavStore>>,
    tokio::task::JoinHandle<()>,
) {
    let store = Arc::new(Mutex::new(MockDavStore::new(user, pass)));
    let app = Router::new().fallback(handle_dav).with_state(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, store, handle)
}

fn make_config(addr: SocketAddr, e2ee: bool) -> WebDavConfig {
    WebDavConfig {
        enabled: true,
        remote_url: format!("http://{addr}/dav"),
        remote_path: "kitepost/team-a".to_string(),
        username: "alice".to_string(),
        e2ee_enabled: e2ee,
        allow_plaintext_secrets: false,
        auto_sync_on_start: false,
        auto_sync_on_save: false,
    }
}

fn make_creds(pass: &str, e2ee_pass: Option<&str>) -> WebDavCredentials {
    WebDavCredentials {
        password: pass.to_string(),
        e2ee_passphrase: e2ee_pass.map(str::to_string),
    }
}

fn populate_sample_workspace(ws: &mut Workspace) -> (Uuid, Uuid) {
    let mut col = Collection::new("Secret Billing API");
    col.variables
        .push(Variable::new("apiSecret", "billing-secret-value-999").secret());
    col.auth = Auth::Bearer {
        token: "billing-bearer-token-888".to_string(),
    };
    let mut req = Request::new(
        "Charge",
        HttpMethod::Post,
        "https://billing.internal/v1/pay",
    );
    req.headers
        .push(Param::new("X-Private-Key", "header-secret-777").secret());
    col.items.push(Item::Request(req.clone()));
    let col_id = col.id;
    ws.save_collection(col).unwrap();

    let mut env = Environment::new("Prod Billing");
    env.variables
        .push(Variable::new("dbPassword", "env-secret-password-666").secret());
    env.variables.push(Variable::new("region", "us-east-1"));
    let env_id = env.id;
    ws.save_environment(env).unwrap();

    // Local-only data that MUST NEVER be synced to WebDAV
    let mut history_entry =
        HistoryEntry::new(1_700_000_000_000, "Secret Billing API / Charge", req);
    history_entry.collection_id = Some(col_id);
    history_entry.status_code = Some(200);
    history_entry.duration_ms = Some(12);
    ws.record_history(history_entry).unwrap();

    let mut jar = CookieJar::new();
    jar.upsert(StoredCookie {
        name: "local_session".to_string(),
        value: "local-cookie-never-upload".to_string(),
        domain: "billing.internal".to_string(),
        host_only: true,
        path: "/".to_string(),
        secure: true,
        http_only: true,
        same_site: None,
        expires_at_ms: None,
    });
    ws.set_cookies(jar);
    ws.save_cookies().unwrap();

    let mut settings = Settings::default();
    settings.default_timeout_ms = Some(12_345);
    ws.save_settings(settings).unwrap();

    (col_id, env_id)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn e2ee_envelope_roundtrip_and_aad_binding() {
    let payload = b"hello kitepost e2ee";
    let env = encrypt_e2ee_envelope(payload, "correct-horse-battery", b"aad-a").unwrap();
    assert_eq!(env.v, 1);
    assert_eq!(env.alg, "argon2id-aes256gcm");

    let decrypted = decrypt_e2ee_envelope(&env, "correct-horse-battery", b"aad-a").unwrap();
    assert_eq!(decrypted, payload);

    // Wrong passphrase rejected
    let err = decrypt_e2ee_envelope(&env, "wrong-passphrase", b"aad-a").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);

    // Swapped AAD rejected (prevents file-swap attacks on server)
    let err = decrypt_e2ee_envelope(&env, "correct-horse-battery", b"aad-b").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
}

#[tokio::test]
async fn webdav_test_connection_and_auth_redaction() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-super-pass-123").await;
    let config = make_config(addr, true);
    let transport = WebDavTransportOptions::default();

    let ok = test_webdav_connection(&config, &make_creds("dav-super-pass-123", None), &transport)
        .await
        .unwrap();
    assert!(ok.ok);
    assert!(!ok.has_manifest);
    // Probe file was cleaned up after write test
    assert!(store.lock().unwrap().files.is_empty());

    // Wrong password returns ErrorKind::Auth and NEVER leaks the password
    let bad_pass = "wrong-dav-pass-xyz";
    let err = test_webdav_connection(&config, &make_creds(bad_pass, None), &transport)
        .await
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    assert!(!err.message.contains(bad_pass));

    handle.abort();
}

#[tokio::test]
async fn webdav_e2ee_full_roundtrip_excludes_local_only_files_and_rejects_wrong_passphrase() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-pass-123").await;
    let config = make_config(addr, true);
    let creds = make_creds("dav-pass-123", Some("my-e2ee-master-passphrase"));
    let transport = WebDavTransportOptions::default();

    // Workspace A pushes everything with E2EE
    let dir_a = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let (col_id, env_id) = populate_sample_workspace(&mut ws_a);

    let baseline_a_path = dir_a.path().join(format!(
        "baseline-{}.json",
        workspace_state_key(dir_a.path())
    ));
    let baseline_a = load_baseline_state(&baseline_a_path).unwrap();

    let outcome_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &baseline_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(outcome_a.status, SyncStatus::Synced);
    assert_eq!(outcome_a.uploaded_collections, 1);
    assert_eq!(outcome_a.uploaded_environments, 1);
    save_baseline_state(&baseline_a_path, outcome_a.next_baseline.as_ref().unwrap()).unwrap();

    // Inspect raw server storage: ONLY manifest + .kpe files; ZERO plaintext or local-only files!
    {
        let guard = store.lock().unwrap();
        let keys: Vec<&String> = guard.files.keys().collect();
        assert_eq!(
            keys.len(),
            3,
            "expected manifest + 1 col + 1 env, got {keys:?}"
        );
        assert!(keys
            .iter()
            .any(|k| k.ends_with("/.kitepost-sync-manifest.json")));
        assert!(keys
            .iter()
            .any(|k| k.ends_with(&format!("/collections/{col_id}.kpe"))));
        assert!(keys
            .iter()
            .any(|k| k.ends_with(&format!("/environments/{env_id}.kpe"))));

        // Excluded files never uploaded
        assert!(!keys.iter().any(|k| k.contains("history")));
        assert!(!keys.iter().any(|k| k.contains("cookies")));
        assert!(!keys.iter().any(|k| k.contains("settings")));

        // Zero plaintext leakage anywhere on the server
        let dump = guard.dump_all_bytes_lossy();
        for forbidden in [
            "Secret Billing API",
            "Prod Billing",
            "billing.internal",
            "billing-secret-value-999",
            "billing-bearer-token-888",
            "header-secret-777",
            "env-secret-password-666",
            "local-cookie-never-upload",
            "dav-pass-123",
            "my-e2ee-master-passphrase",
        ] {
            assert!(
                !dump.contains(forbidden),
                "WebDAV E2EE server storage leaked plaintext: {forbidden}"
            );
        }
    }

    // Workspace B (empty) restores everything faithfully using the same E2EE passphrase
    let dir_b = TempDir::new().unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();
    let outcome_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(outcome_b.status, SyncStatus::Synced);
    assert_eq!(outcome_b.downloaded_collections, 1);
    assert_eq!(outcome_b.downloaded_environments, 1);

    let restored_col = ws_b.collection(col_id).expect("collection restored");
    assert_eq!(restored_col.name, "Secret Billing API");
    assert_eq!(restored_col.variables[0].value, "billing-secret-value-999");
    assert_eq!(
        restored_col.auth,
        Auth::Bearer {
            token: "billing-bearer-token-888".to_string()
        }
    );
    let restored_env = ws_b.environment(env_id).expect("env restored");
    assert_eq!(restored_env.name, "Prod Billing");
    assert_eq!(restored_env.variables[0].value, "env-secret-password-666");
    // History & cookies were NOT synced
    assert!(ws_b.history().is_empty());
    assert!(ws_b.cookies().is_empty());

    // Workspace C uses WRONG passphrase -> fails with Auth and keeps existing local data intact!
    let dir_c = TempDir::new().unwrap();
    let mut ws_c = Workspace::open(dir_c.path()).unwrap();
    let local_col = Collection::new("Untouched Local");
    let local_col_id = local_col.id;
    ws_c.save_collection(local_col).unwrap();

    let wrong_pass = "totally-wrong-e2ee-passphrase";
    let err = sync_webdav(
        &mut ws_c,
        &config,
        &make_creds("dav-pass-123", Some(wrong_pass)),
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    assert!(!err.message.contains(wrong_pass));
    assert!(!err.message.contains("dav-pass-123"));
    assert!(ws_c.collection(local_col_id).is_some());
    assert_eq!(ws_c.collections().len(), 1);

    // Mode mismatch (local E2EE disabled vs remote E2EE enabled) -> Conflict without altering local
    let plain_cfg = make_config(addr, false);
    let err = sync_webdav(
        &mut ws_c,
        &plain_cfg,
        &make_creds("dav-pass-123", None),
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(ws_c.collections().len(), 1);

    handle.abort();
}

#[tokio::test]
async fn webdav_non_e2ee_redacts_secrets_by_default_and_stays_idempotent() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir = TempDir::new().unwrap();
    let mut ws = Workspace::open(dir.path()).unwrap();
    let (col_id, env_id) = populate_sample_workspace(&mut ws);

    let out1 = sync_webdav(
        &mut ws,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out1.status, SyncStatus::Synced);
    assert_eq!(out1.uploaded_collections, 1);
    assert_eq!(out1.uploaded_environments, 1);

    // Server JSON must NOT contain any plaintext secrets, and MUST contain REDACTED_PLACEHOLDER
    let dump = store.lock().unwrap().dump_all_bytes_lossy();
    assert!(!dump.contains("billing-secret-value-999"));
    assert!(!dump.contains("billing-bearer-token-888"));
    assert!(!dump.contains("header-secret-777"));
    assert!(!dump.contains("env-secret-password-666"));
    assert!(dump.contains(REDACTED_PLACEHOLDER));

    // Local workspace still retains its original secret values untouched!
    assert_eq!(
        ws.collection(col_id).unwrap().variables[0].value,
        "billing-secret-value-999"
    );
    assert_eq!(
        ws.environment(env_id).unwrap().variables[0].value,
        "env-secret-password-666"
    );

    // Second sync with no edits must be a clean no-op
    let out2 = sync_webdav(
        &mut ws,
        &config,
        &creds,
        out1.next_baseline.as_ref().unwrap(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out2.status, SyncStatus::Synced);
    assert_eq!(out2.uploaded_collections, 0);
    assert_eq!(out2.downloaded_collections, 0);

    handle.abort();
}

#[tokio::test]
async fn webdav_three_way_conflicts_and_all_resolutions_keep_local_use_remote_keep_both() {
    let (addr, _store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    // Seed initial collection on A and sync to B
    let mut col = Collection::new("Shared API");
    col.items.push(Item::Request(Request::new(
        "Ping",
        HttpMethod::Get,
        "https://example.com/v0",
    )));
    let col_id = col.id;
    let col_key = format!("collection:{col_id}");
    ws_a.save_collection(col).unwrap();

    let mut base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    let mut base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // --- 1. Concurrent modification -> Conflict -> KeepLocal ---
    let mut col_a = ws_a.collection(col_id).unwrap().clone();
    col_a.description = Some("from-A-v1".to_string());
    ws_a.save_collection(col_a).unwrap();
    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    let mut col_b = ws_b.collection(col_id).unwrap().clone();
    col_b.description = Some("from-B-v1".to_string());
    ws_b.save_collection(col_b).unwrap();

    let conflict_out = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(conflict_out.status, SyncStatus::Conflict);
    assert_eq!(conflict_out.conflicts.len(), 1);
    assert_eq!(conflict_out.conflicts[0].key, col_key);
    assert_eq!(
        conflict_out.conflicts[0].conflict_kind,
        SyncConflictKind::ModifyModify
    );
    // Neither side overwritten
    assert_eq!(
        ws_b.collection(col_id).unwrap().description.as_deref(),
        Some("from-B-v1")
    );

    // Resolve on B with KeepLocal
    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[ConflictResolution {
            key: col_key.clone(),
            choice: ConflictResolutionChoice::KeepLocal,
        }],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);
    base_b = resolved.next_baseline.unwrap();

    // A pulls B's KeepLocal win
    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    assert_eq!(
        ws_a.collection(col_id).unwrap().description.as_deref(),
        Some("from-B-v1")
    );

    // --- 2. Concurrent modification -> UseRemote ---
    let mut col_a = ws_a.collection(col_id).unwrap().clone();
    col_a.description = Some("from-A-v2".to_string());
    ws_a.save_collection(col_a).unwrap();
    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    let mut col_b = ws_b.collection(col_id).unwrap().clone();
    col_b.description = Some("from-B-v2".to_string());
    ws_b.save_collection(col_b).unwrap();

    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[ConflictResolution {
            key: col_key.clone(),
            choice: ConflictResolutionChoice::UseRemote,
        }],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);
    base_b = resolved.next_baseline.unwrap();
    assert_eq!(
        ws_b.collection(col_id).unwrap().description.as_deref(),
        Some("from-A-v2")
    );

    // --- 3. Concurrent modification -> KeepBoth ---
    let mut col_a = ws_a.collection(col_id).unwrap().clone();
    col_a.description = Some("from-A-v3".to_string());
    ws_a.save_collection(col_a).unwrap();
    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    let mut col_b = ws_b.collection(col_id).unwrap().clone();
    col_b.description = Some("from-B-v3".to_string());
    ws_b.save_collection(col_b).unwrap();

    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[ConflictResolution {
            key: col_key.clone(),
            choice: ConflictResolutionChoice::KeepBoth,
        }],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);
    let _base_b = resolved.next_baseline.unwrap();

    // B now has both original ("from-B-v3") and remote copy ("Shared API (远端副本)" with "from-A-v3")
    assert_eq!(ws_b.collections().len(), 2);
    assert_eq!(
        ws_b.collection(col_id).unwrap().description.as_deref(),
        Some("from-B-v3")
    );
    let copy_on_b = ws_b
        .collection_by_name("Shared API (远端副本)")
        .expect("remote copy created on B");
    assert_eq!(copy_on_b.description.as_deref(), Some("from-A-v3"));
    assert_ne!(copy_on_b.id, col_id);

    // A syncs and converges to the exact same 2 collections
    let out_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out_a.status, SyncStatus::Synced);
    assert_eq!(ws_a.collections().len(), 2);
    assert_eq!(
        ws_a.collection(col_id).unwrap().description.as_deref(),
        Some("from-B-v3")
    );
    assert_eq!(
        ws_a.collection_by_name("Shared API (远端副本)")
            .unwrap()
            .description
            .as_deref(),
        Some("from-A-v3")
    );

    handle.abort();
}

#[tokio::test]
async fn webdav_tombstone_delete_and_modify_delete_conflict() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    let c1 = Collection::new("To Delete Cleanly");
    let c2 = Collection::new("Delete vs Modify");
    let (c1_id, c2_id) = (c1.id, c2.id);
    ws_a.save_collection(c1).unwrap();
    ws_a.save_collection(c2).unwrap();

    let base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let mut base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // A deletes c1 and c2 and syncs
    ws_a.delete_collection(c1_id).unwrap();
    ws_a.delete_collection(c2_id).unwrap();
    let del_out = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(del_out.deleted_remote, 2);
    // Remote files for c1 and c2 removed
    {
        let guard = store.lock().unwrap();
        assert!(!guard
            .files
            .keys()
            .any(|k| k.contains(&c1_id.to_string()) || k.contains(&c2_id.to_string())));
    }

    // Meanwhile B modifies c2 (leaving c1 untouched)
    let mut c2_b = ws_b.collection(c2_id).unwrap().clone();
    c2_b.description = Some("edited-on-B".to_string());
    ws_b.save_collection(c2_b).unwrap();

    // B syncs -> c2 triggers ModifyDelete conflict (nothing silently deleted!)
    let conflict_out = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(conflict_out.status, SyncStatus::Conflict);
    assert_eq!(conflict_out.conflicts.len(), 1);
    assert_eq!(
        conflict_out.conflicts[0].conflict_kind,
        SyncConflictKind::ModifyDelete
    );
    assert!(ws_b.collection(c1_id).is_some());
    assert!(ws_b.collection(c2_id).is_some());

    // Resolve c2 with KeepLocal -> c1 gets deleted locally (clean tombstone), c2 survives and re-uploads!
    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[ConflictResolution {
            key: format!("collection:{c2_id}"),
            choice: ConflictResolutionChoice::KeepLocal,
        }],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);
    assert_eq!(resolved.deleted_local, 1);
    base_b = resolved.next_baseline.unwrap();
    let _ = base_b;
    assert!(ws_b.collection(c1_id).is_none());
    assert_eq!(
        ws_b.collection(c2_id).unwrap().description.as_deref(),
        Some("edited-on-B")
    );

    handle.abort();
}

#[tokio::test]
async fn webdav_push_only_pull_only_and_corrupt_remote_protection() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    // A pushes C_A
    let col_a = Collection::new("Only On A");
    let col_a_id = col_a.id;
    ws_a.save_collection(col_a).unwrap();
    sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::PushOnly,
    )
    .await
    .unwrap();

    // B has its own C_B and runs PushOnly -> MUST NOT delete C_A from remote AND next bidirectional MUST pull C_A!
    let col_b = Collection::new("Only On B");
    let col_b_id = col_b.id;
    ws_b.save_collection(col_b).unwrap();
    let push_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::PushOnly,
    )
    .await
    .unwrap();
    assert_eq!(push_b.uploaded_collections, 1);
    assert!(ws_b.collection(col_a_id).is_none());

    // B now runs PullOnly -> pulls C_A while keeping C_B intact
    let pull_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        push_b.next_baseline.as_ref().unwrap(),
        &transport,
        SyncMode::PullOnly,
    )
    .await
    .unwrap();
    assert_eq!(pull_b.downloaded_collections, 1);
    assert!(ws_b.collection(col_a_id).is_some());
    assert!(ws_b.collection(col_b_id).is_some());

    // Tamper remote collection file with corrupt JSON -> Pull on fresh workspace C fails cleanly without touching local!
    {
        let mut guard = store.lock().unwrap();
        let target_key = guard
            .files
            .keys()
            .find(|k| k.ends_with(&format!("/collections/{col_a_id}.json")))
            .unwrap()
            .clone();
        guard.files.insert(target_key, b"{not valid json".to_vec());
    }

    let dir_c = TempDir::new().unwrap();
    let mut ws_c = Workspace::open(dir_c.path()).unwrap();
    let local_keep = Collection::new("Keep Safe");
    let local_keep_id = local_keep.id;
    ws_c.save_collection(local_keep).unwrap();

    let err = sync_webdav(
        &mut ws_c,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::PullOnly,
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::CorruptData);
    // Neither C_B nor anything else was half-written; local_keep stays intact
    assert_eq!(ws_c.collections().len(), 1);
    assert!(ws_c.collection(local_keep_id).is_some());

    handle.abort();
}

fn build_test_ca_tls_acceptor() -> (Vec<u8>, TlsAcceptor) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};

    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Kitepost WebDAV Test CA");
    let ca_key = KeyPair::generate().unwrap();
    let ca = CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();
    let ca_der = ca.der().to_vec();

    let mut server_params =
        CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
    server_params
        .distinguished_name
        .push(DnType::CommonName, "127.0.0.1");
    let server_key = KeyPair::generate().unwrap();
    let server_cert = server_params.signed_by(&server_key, &ca).unwrap();

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(server_cert.der().to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(server_key.serialize_der())),
        )
        .unwrap();
    (ca_der, TlsAcceptor::from(Arc::new(server_config)))
}

async fn handle_raw_dav_h1<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    mut stream: S,
    store: Arc<Mutex<MockDavStore>>,
) {
    loop {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            match stream.read(&mut tmp).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                }
            }
        };
        let header_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_string();
        let path = parts.next().unwrap_or("/").to_string();

        let mut content_length = 0usize;
        let mut auth_hdr: Option<String> = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse().unwrap_or(0);
                } else if k.eq_ignore_ascii_case("authorization") {
                    auth_hdr = Some(v.trim().to_string());
                }
            }
        }
        while buf.len() < header_end + content_length {
            match stream.read(&mut tmp).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
            }
        }
        let body = buf[header_end..header_end + content_length].to_vec();

        let (status, resp_body): (u16, Vec<u8>) = {
            let mut guard = store.lock().unwrap();
            let auth_ok = guard
                .expected_auth
                .as_deref()
                .is_none_or(|exp| auth_hdr.as_deref() == Some(exp));
            if !auth_ok {
                (401, b"Unauthorized".to_vec())
            } else {
                match method.as_str() {
                    "PROPFIND" => {
                        if guard.dirs.contains(&norm_dir(&path)) || guard.files.contains_key(&path)
                        {
                            (207, b"<multistatus/>".to_vec())
                        } else {
                            (404, b"Not Found".to_vec())
                        }
                    }
                    "MKCOL" => {
                        let d = norm_dir(&path);
                        if guard.dirs.contains(&d) {
                            (405, Vec::new())
                        } else {
                            guard.dirs.insert(d);
                            (201, Vec::new())
                        }
                    }
                    "GET" => match guard.files.get(&path) {
                        Some(data) => (200, data.clone()),
                        None => (404, Vec::new()),
                    },
                    "PUT" => {
                        guard.files.insert(path, body);
                        (201, Vec::new())
                    }
                    "DELETE" => {
                        if guard.files.remove(&path).is_some() {
                            (204, Vec::new())
                        } else {
                            (404, Vec::new())
                        }
                    }
                    _ => (405, Vec::new()),
                }
            }
        };

        let resp_head = format!(
            "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            resp_body.len()
        );
        if stream.write_all(resp_head.as_bytes()).await.is_err() {
            return;
        }
        if !resp_body.is_empty() && stream.write_all(&resp_body).await.is_err() {
            return;
        }
        let _ = stream.flush().await;
        return;
    }
}

#[tokio::test]
async fn webdav_respects_tls_verification_settings() {
    let (ca_der, acceptor) = build_test_ca_tls_acceptor();
    let store = Arc::new(Mutex::new(MockDavStore::new("alice", "tls-pass")));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let acceptor = acceptor.clone();
            let store = store.clone();
            tokio::spawn(async move {
                if let Ok(tls_stream) = acceptor.accept(stream).await {
                    handle_raw_dav_h1(tls_stream, store).await;
                }
            });
        }
    });

    let config = WebDavConfig {
        enabled: true,
        remote_url: format!("https://{addr}/dav"),
        remote_path: "tls-test".to_string(),
        username: "alice".to_string(),
        e2ee_enabled: false,
        allow_plaintext_secrets: false,
        auto_sync_on_start: false,
        auto_sync_on_save: false,
    };
    let creds = make_creds("tls-pass", None);

    // 1. Default verify_tls: true rejects untrusted self-signed CA
    let strict = WebDavTransportOptions::default();
    let err = test_webdav_connection(&config, &creds, &strict)
        .await
        .unwrap_err();
    assert!(
        matches!(err.kind, ErrorKind::Tls | ErrorKind::Http),
        "expected TLS/HTTP error, got {:?}",
        err
    );

    // 2. Providing the test CA as trusted root succeeds
    let with_root = WebDavTransportOptions {
        verify_tls: true,
        extra_root_certs_der: vec![ca_der],
        ..Default::default()
    };
    let res = test_webdav_connection(&config, &creds, &with_root)
        .await
        .unwrap();
    assert!(res.ok);

    // 3. Explicit verify_tls: false (reused from workspace Settings) succeeds
    let mut settings = Settings::default();
    settings.verify_tls = Some(false);
    let insecure = WebDavTransportOptions::from_settings(&settings);
    let res = test_webdav_connection(&config, &creds, &insecure)
        .await
        .unwrap();
    assert!(res.ok);

    handle.abort();
}

#[tokio::test]
async fn webdav_delete_modify_env_keep_both_and_tampered_e2ee_ciphertext() {
    let (addr, store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, true);
    let creds = make_creds("dav-pass", Some("pass-for-edge-tests"));
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    let mut env1 = Environment::new("Staging");
    env1.variables.push(Variable::new("host", "v0"));
    let env1_id = env1.id;
    let mut env2 = Environment::new("Dev");
    env2.variables.push(Variable::new("host", "dev0"));
    let env2_id = env2.id;
    ws_a.save_environment(env1).unwrap();
    ws_a.save_environment(env2).unwrap();

    let mut base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let mut base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // A modifies both env1 and env2 and pushes
    let mut e1_a = ws_a.environment(env1_id).unwrap().clone();
    e1_a.variables[0].value = "v1-from-A".to_string();
    ws_a.save_environment(e1_a).unwrap();
    let mut e2_a = ws_a.environment(env2_id).unwrap().clone();
    e2_a.variables[0].value = "dev1-from-A".to_string();
    ws_a.save_environment(e2_a).unwrap();
    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let _ = base_a;

    // B modifies env1 (ModifyModify) and deletes env2 (DeleteModify)
    let mut e1_b = ws_b.environment(env1_id).unwrap().clone();
    e1_b.variables[0].value = "v1-from-B".to_string();
    ws_b.save_environment(e1_b).unwrap();
    ws_b.delete_environment(env2_id).unwrap();

    let conflict_out = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(conflict_out.status, SyncStatus::Conflict);
    assert_eq!(conflict_out.conflicts.len(), 2);
    assert!(conflict_out
        .conflicts
        .iter()
        .any(|c| c.id == env2_id && c.conflict_kind == SyncConflictKind::DeleteModify));

    // Resolve env1 with KeepBoth and env2 with UseRemote (restores A's edit)
    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[
            ConflictResolution {
                key: format!("environment:{env1_id}"),
                choice: ConflictResolutionChoice::KeepBoth,
            },
            ConflictResolution {
                key: format!("environment:{env2_id}"),
                choice: ConflictResolutionChoice::UseRemote,
            },
        ],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);
    base_b = resolved.next_baseline.unwrap();
    let _ = base_b;

    assert_eq!(
        ws_b.environment(env1_id).unwrap().variables[0].value,
        "v1-from-B"
    );
    assert_eq!(
        ws_b.environment_by_name("Staging (远端副本)")
            .unwrap()
            .variables[0]
            .value,
        "v1-from-A"
    );
    assert_eq!(
        ws_b.environment(env2_id).unwrap().variables[0].value,
        "dev1-from-A"
    );

    // Tamper with one encrypted .kpe file on the server -> fresh workspace pull rejects with Auth & leaves local intact
    {
        let mut guard = store.lock().unwrap();
        let target = guard
            .files
            .keys()
            .find(|k| k.ends_with(&format!("/environments/{env2_id}.kpe")))
            .unwrap()
            .clone();
        let raw = guard.files.get(&target).unwrap().clone();
        let mut env_json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let orig_ct = env_json["ciphertext_b64"].as_str().unwrap().to_string();
        let mut ct_bytes = BASE64_STANDARD.decode(&orig_ct).unwrap();
        ct_bytes[0] ^= 0xff;
        env_json["ciphertext_b64"] = serde_json::Value::String(BASE64_STANDARD.encode(ct_bytes));
        guard
            .files
            .insert(target, serde_json::to_vec(&env_json).unwrap());
    }

    let dir_c = TempDir::new().unwrap();
    let mut ws_c = Workspace::open(dir_c.path()).unwrap();
    let keep = Environment::new("Local Intact");
    ws_c.save_environment(keep).unwrap();
    let err = sync_webdav(
        &mut ws_c,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::PullOnly,
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);
    assert_eq!(ws_c.environments().len(), 1);
    assert!(ws_c.environment_by_name("Local Intact").is_some());

    handle.abort();
}

#[tokio::test]
async fn webdav_rename_reuse_old_name_and_name_swap_commit_without_intermediate_conflict() {
    let (addr, _store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    // 1. Seed C1 (high UUID) = "Orders" and E1 (high UUID) = "Prod", plus swap pairs Alpha/Beta & EnvA/EnvB
    let c1_id = Uuid::parse_str("ffffffff-ffff-4fff-8fff-ffffffffffff").unwrap();
    let c2_id = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let e1_id = Uuid::parse_str("ffffffff-ffff-4fff-8fff-fffffffffffe").unwrap();
    let e2_id = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();

    let mut c1 = Collection::new("Orders");
    c1.id = c1_id;
    c1.description = Some("original-orders".to_string());
    ws_a.save_collection(c1).unwrap();

    let mut e1 = Environment::new("Prod");
    e1.id = e1_id;
    e1.variables.push(Variable::new("tier", "legacy"));
    ws_a.save_environment(e1).unwrap();

    let alpha = Collection::new("Alpha");
    let alpha_id = alpha.id;
    let beta = Collection::new("Beta");
    let beta_id = beta.id;
    ws_a.save_collection(alpha).unwrap();
    ws_a.save_collection(beta).unwrap();

    let env_a = Environment::new("EnvA");
    let env_a_id = env_a.id;
    let env_b = Environment::new("EnvB");
    let env_b_id = env_b.id;
    ws_a.save_environment(env_a).unwrap();
    ws_a.save_environment(env_b).unwrap();

    let mut base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let mut base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // 2. On A:
    //    - Rename C1 (ffff...) "Orders" -> "Orders Archive" and create C2 (0000...) "Orders"
    //    - Rename E1 (ffff...) "Prod" -> "Prod Archive" and create E2 (0000...) "Prod"
    //    - Swap Alpha <-> Beta and EnvA <-> EnvB
    let mut c1_renamed = ws_a.collection(c1_id).unwrap().clone();
    c1_renamed.name = "Orders Archive".to_string();
    ws_a.save_collection(c1_renamed).unwrap();
    let mut c2_new = Collection::new("Orders");
    c2_new.id = c2_id;
    c2_new.description = Some("new-orders".to_string());
    ws_a.save_collection(c2_new).unwrap();

    let mut e1_renamed = ws_a.environment(e1_id).unwrap().clone();
    e1_renamed.name = "Prod Archive".to_string();
    ws_a.save_environment(e1_renamed).unwrap();
    let mut e2_new = Environment::new("Prod");
    e2_new.id = e2_id;
    e2_new.variables.push(Variable::new("tier", "v2"));
    ws_a.save_environment(e2_new).unwrap();

    let mut alpha_tmp = ws_a.collection(alpha_id).unwrap().clone();
    alpha_tmp.name = "Alpha Tmp".to_string();
    ws_a.save_collection(alpha_tmp).unwrap();
    let mut beta_swap = ws_a.collection(beta_id).unwrap().clone();
    beta_swap.name = "Alpha".to_string();
    ws_a.save_collection(beta_swap).unwrap();
    let mut alpha_swap = ws_a.collection(alpha_id).unwrap().clone();
    alpha_swap.name = "Beta".to_string();
    ws_a.save_collection(alpha_swap).unwrap();

    let mut env_a_tmp = ws_a.environment(env_a_id).unwrap().clone();
    env_a_tmp.name = "EnvA Tmp".to_string();
    ws_a.save_environment(env_a_tmp).unwrap();
    let mut env_b_swap = ws_a.environment(env_b_id).unwrap().clone();
    env_b_swap.name = "EnvA".to_string();
    ws_a.save_environment(env_b_swap).unwrap();
    let mut env_a_swap = ws_a.environment(env_a_id).unwrap().clone();
    env_a_swap.name = "EnvB".to_string();
    ws_a.save_environment(env_a_swap).unwrap();

    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let _ = base_a;

    // 3. B syncs -> MUST commit cleanly without intermediate name conflicts
    let out_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out_b.status, SyncStatus::Synced);
    base_b = out_b.next_baseline.unwrap();

    assert_eq!(ws_b.collection(c1_id).unwrap().name, "Orders Archive");
    assert_eq!(
        ws_b.collection(c1_id).unwrap().description.as_deref(),
        Some("original-orders")
    );
    assert_eq!(ws_b.collection(c2_id).unwrap().name, "Orders");
    assert_eq!(
        ws_b.collection(c2_id).unwrap().description.as_deref(),
        Some("new-orders")
    );
    assert_eq!(ws_b.collection(alpha_id).unwrap().name, "Beta");
    assert_eq!(ws_b.collection(beta_id).unwrap().name, "Alpha");

    assert_eq!(ws_b.environment(e1_id).unwrap().name, "Prod Archive");
    assert_eq!(ws_b.environment(e2_id).unwrap().name, "Prod");
    assert_eq!(ws_b.environment(env_a_id).unwrap().name, "EnvB");
    assert_eq!(ws_b.environment(env_b_id).unwrap().name, "EnvA");

    // Subsequent sync on B is a clean no-op
    let noop_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(noop_b.status, SyncStatus::Synced);
    assert_eq!(noop_b.uploaded_collections, 0);
    assert_eq!(noop_b.downloaded_collections, 0);
    assert_eq!(noop_b.uploaded_environments, 0);
    assert_eq!(noop_b.downloaded_environments, 0);

    handle.abort();
}

#[tokio::test]
async fn webdav_keep_both_avoids_same_batch_pull_remote_copy_name_collision() {
    let (addr, _store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    let shared_col = Collection::new("Shared");
    let shared_col_id = shared_col.id;
    let shared_env = Environment::new("Stage");
    let shared_env_id = shared_env.id;
    ws_a.save_collection(shared_col).unwrap();
    ws_a.save_environment(shared_env).unwrap();

    let mut base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // A modifies Shared & Stage AND creates entities already occupying the default KeepBoth copy names
    let mut col_a = ws_a.collection(shared_col_id).unwrap().clone();
    col_a.description = Some("from-A".to_string());
    ws_a.save_collection(col_a).unwrap();

    let mut existing_copy_col = Collection::new("Shared (远端副本)");
    existing_copy_col.description = Some("pulled-sibling-col".to_string());
    let existing_copy_col_id = existing_copy_col.id;
    ws_a.save_collection(existing_copy_col).unwrap();

    let mut env_a = ws_a.environment(shared_env_id).unwrap().clone();
    env_a.variables.push(Variable::new("src", "from-A"));
    ws_a.save_environment(env_a).unwrap();

    let mut existing_copy_env = Environment::new("Stage (远端副本)");
    existing_copy_env
        .variables
        .push(Variable::new("src", "pulled-sibling-env"));
    let existing_copy_env_id = existing_copy_env.id;
    ws_a.save_environment(existing_copy_env).unwrap();

    base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();

    // B modifies Shared & Stage concurrently
    let mut col_b = ws_b.collection(shared_col_id).unwrap().clone();
    col_b.description = Some("from-B".to_string());
    ws_b.save_collection(col_b).unwrap();

    let mut env_b = ws_b.environment(shared_env_id).unwrap().clone();
    env_b.variables.push(Variable::new("src", "from-B"));
    ws_b.save_environment(env_b).unwrap();

    // Resolve both conflicts with KeepBoth in the same batch that pulls "Shared (远端副本)" & "Stage (远端副本)"
    let resolved = resolve_webdav_conflicts(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        &[
            ConflictResolution {
                key: format!("collection:{shared_col_id}"),
                choice: ConflictResolutionChoice::KeepBoth,
            },
            ConflictResolution {
                key: format!("environment:{shared_env_id}"),
                choice: ConflictResolutionChoice::KeepBoth,
            },
        ],
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, SyncStatus::Synced);

    // B has all 3 collections & 3 environments without collision
    assert_eq!(ws_b.collections().len(), 3);
    assert_eq!(
        ws_b.collection(shared_col_id)
            .unwrap()
            .description
            .as_deref(),
        Some("from-B")
    );
    assert_eq!(
        ws_b.collection(existing_copy_col_id)
            .unwrap()
            .description
            .as_deref(),
        Some("pulled-sibling-col")
    );
    assert_eq!(
        ws_b.collection_by_name("Shared (远端副本 2)")
            .expect("KeepBoth copy must skip pulled sibling name")
            .description
            .as_deref(),
        Some("from-A")
    );

    assert_eq!(ws_b.environments().len(), 3);
    assert_eq!(
        ws_b.environment(shared_env_id).unwrap().variables[0].value,
        "from-B"
    );
    assert_eq!(
        ws_b.environment(existing_copy_env_id).unwrap().variables[0].value,
        "pulled-sibling-env"
    );
    assert_eq!(
        ws_b.environment_by_name("Stage (远端副本 2)")
            .expect("KeepBoth env copy must skip pulled sibling name")
            .variables[0]
            .value,
        "from-A"
    );

    // A syncs and converges cleanly to the same 3 collections & 3 environments
    let out_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out_a.status, SyncStatus::Synced);
    assert_eq!(ws_a.collections().len(), 3);
    assert_eq!(ws_a.environments().len(), 3);
    assert!(ws_a.collection_by_name("Shared (远端副本 2)").is_some());
    assert!(ws_a.environment_by_name("Stage (远端副本 2)").is_some());

    handle.abort();
}

#[tokio::test]
async fn webdav_conflict_reports_actual_local_mtime_for_modify_and_none_for_delete() {
    use std::time::{Duration, UNIX_EPOCH};

    let (addr, _store, handle) = start_mock_webdav("alice", "dav-pass").await;
    let config = make_config(addr, false);
    let creds = make_creds("dav-pass", None);
    let transport = WebDavTransportOptions::default();

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let mut ws_a = Workspace::open(dir_a.path()).unwrap();
    let mut ws_b = Workspace::open(dir_b.path()).unwrap();

    let c_mm = Collection::new("Conflict MM");
    let c_md = Collection::new("Conflict MD");
    let c_dm = Collection::new("Conflict DM");
    let (mm_id, md_id, dm_id) = (c_mm.id, c_md.id, c_dm.id);
    ws_a.save_collection(c_mm).unwrap();
    ws_a.save_collection(c_md).unwrap();
    ws_a.save_collection(c_dm).unwrap();

    let base_a = sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let base_b = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap()
    .next_baseline
    .unwrap();
    let baseline_mm_ts = base_b
        .entries
        .get(&format!("collection:{mm_id}"))
        .unwrap()
        .updated_at_ms;
    let baseline_md_ts = base_b
        .entries
        .get(&format!("collection:{md_id}"))
        .unwrap()
        .updated_at_ms;

    // Wait so remote push timestamp is strictly after initial baseline
    tokio::time::sleep(Duration::from_millis(30)).await;

    // A modifies c_mm, deletes c_md, modifies c_dm and pushes
    let mut c_mm_a = ws_a.collection(mm_id).unwrap().clone();
    c_mm_a.description = Some("A-edit".to_string());
    ws_a.save_collection(c_mm_a).unwrap();
    ws_a.delete_collection(md_id).unwrap();
    let mut c_dm_a = ws_a.collection(dm_id).unwrap().clone();
    c_dm_a.description = Some("A-edit-dm".to_string());
    ws_a.save_collection(c_dm_a).unwrap();
    sync_webdav(
        &mut ws_a,
        &config,
        &creds,
        &base_a,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();

    // Wait so B's local file mtimes are strictly newer than A's push timestamp
    tokio::time::sleep(Duration::from_millis(30)).await;

    let mut c_mm_b = ws_b.collection(mm_id).unwrap().clone();
    c_mm_b.description = Some("B-edit".to_string());
    ws_b.save_collection(c_mm_b).unwrap();
    let mut c_md_b = ws_b.collection(md_id).unwrap().clone();
    c_md_b.description = Some("B-edit-md".to_string());
    ws_b.save_collection(c_md_b).unwrap();
    ws_b.delete_collection(dm_id).unwrap();

    let read_mtime_ms = |root: &std::path::Path, id: Uuid| -> u64 {
        std::fs::metadata(root.join("collections").join(format!("{id}.json")))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let mm_mtime = read_mtime_ms(ws_b.root(), mm_id);
    let md_mtime = read_mtime_ms(ws_b.root(), md_id);

    let out = sync_webdav(
        &mut ws_b,
        &config,
        &creds,
        &base_b,
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out.status, SyncStatus::Conflict);
    assert_eq!(out.conflicts.len(), 3);

    let mm_conflict = out.conflicts.iter().find(|c| c.id == mm_id).unwrap();
    assert_eq!(mm_conflict.conflict_kind, SyncConflictKind::ModifyModify);
    assert_eq!(mm_conflict.local_updated_at_ms, Some(mm_mtime));
    assert!(mm_conflict.local_updated_at_ms.unwrap() > baseline_mm_ts);
    assert!(
        mm_conflict.local_updated_at_ms.unwrap() > mm_conflict.remote_updated_at_ms.unwrap(),
        "local edit after remote push must report newer local_updated_at_ms"
    );

    let md_conflict = out.conflicts.iter().find(|c| c.id == md_id).unwrap();
    assert_eq!(md_conflict.conflict_kind, SyncConflictKind::ModifyDelete);
    assert_eq!(md_conflict.local_updated_at_ms, Some(md_mtime));
    assert!(md_conflict.local_updated_at_ms.unwrap() > baseline_md_ts);

    let dm_conflict = out.conflicts.iter().find(|c| c.id == dm_id).unwrap();
    assert_eq!(dm_conflict.conflict_kind, SyncConflictKind::DeleteModify);
    assert_eq!(dm_conflict.local_updated_at_ms, None);
    assert!(dm_conflict.remote_updated_at_ms.is_some());

    // Without baseline (initial conflict on same UUID), local_updated_at_ms still reports actual file mtime
    let dir_d = TempDir::new().unwrap();
    let mut ws_d = Workspace::open(dir_d.path()).unwrap();
    let mut c_mm_d = Collection::new("Conflict MM");
    c_mm_d.id = mm_id;
    c_mm_d.description = Some("D-no-baseline-edit".to_string());
    ws_d.save_collection(c_mm_d).unwrap();
    let d_mtime = read_mtime_ms(ws_d.root(), mm_id);

    let out_d = sync_webdav(
        &mut ws_d,
        &config,
        &creds,
        &SyncBaselineState::default(),
        &transport,
        SyncMode::Bidirectional,
    )
    .await
    .unwrap();
    assert_eq!(out_d.status, SyncStatus::Conflict);
    let d_conflict = out_d.conflicts.iter().find(|c| c.id == mm_id).unwrap();
    assert_eq!(d_conflict.conflict_kind, SyncConflictKind::ModifyModify);
    assert_eq!(d_conflict.local_updated_at_ms, Some(d_mtime));

    handle.abort();
}
