//! T5 integration tests: batch runner, single-request pipeline parity, stop /
//! not_executed marking, cURL round-trip through the runner, runtime secret
//! injection/redaction, report rendering and exit-code classification.
//!
//! All network access is to an in-process loopback axum server bound to
//! 127.0.0.1:0. No external network is used.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use uuid::Uuid;

use kitepost_core::curl::{export_curl, import_curl};
use kitepost_core::error::ErrorKind;
use kitepost_core::model::{
    Auth, Collection, Environment, Folder, HttpMethod, Item, Param, Request, RequestBody,
    ScriptStage, Variable,
};
use kitepost_core::report::{
    classify_exit, render, render_json, render_text, write_report_file, ExitCode, ReportFormat,
};
use kitepost_core::runner::{
    execute_single_request, plan_run, record_run_history, run_batch, run_batch_blocking,
    RequestStatus, RunConfig, RunHandle, RunProgress,
};
use kitepost_core::script::{ScriptFailureKind, ScriptResponse};
use kitepost_core::store::Workspace;

// ---------------------------------------------------------------------------
// Loopback echo/login test server
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Default)]
struct ServerState {
    requests: Mutex<Vec<RecordedRequest>>,
}

impl ServerState {
    fn record(&self, method: &Method, uri: &Uri, headers: &HeaderMap, body: &Bytes) {
        let target = uri.to_string();
        let (path, _query) = match target.split_once('?') {
            Some((path, query)) => (path.to_string(), query.to_string()),
            None => (target, String::new()),
        };
        let header_pairs = headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(RecordedRequest {
                method: method.as_str().to_string(),
                path,
                headers: header_pairs,
                body: String::from_utf8_lossy(body).into_owned(),
            });
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

async fn login_handler(
    State(state): State<Arc<ServerState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let client = headers
        .get("x-client")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if client != "web" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "missing or invalid X-Client" })),
        )
            .into_response();
    }
    Json(json!({ "token": "demo-token" })).into_response()
}

async fn me_handler(
    State(state): State<Arc<ServerState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if authorization != "Bearer demo-token" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    Json(json!({ "id": 7, "name": "demo" })).into_response()
}

async fn slow_handler(
    State(state): State<Arc<ServerState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let query = uri.query().unwrap_or("");
    let delay_ms = url::form_urlencoded::parse(query.as_bytes())
        .find_map(|(key, value)| {
            if key == "ms" {
                value.parse::<u64>().ok()
            } else {
                None
            }
        })
        .unwrap_or(1500);
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    (StatusCode::OK, "slow-done").into_response()
}

async fn echo_handler(
    State(state): State<Arc<ServerState>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.record(&method, &uri, &headers, &body);
    let target = uri.to_string();
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target.clone(), String::new()),
    };
    if path == "/secure" {
        let key = headers
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        if key == "runtime-secret-value-XYZ-42" {
            return Json(json!({ "ok": true })).into_response();
        }
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid api key" })),
        )
            .into_response();
    }
    let header_pairs: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    Json(json!({
        "method": method.as_str(),
        "target": target,
        "path": path,
        "query": query,
        "headers": header_pairs,
        "body": String::from_utf8_lossy(&body),
    }))
    .into_response()
}

struct TestServer {
    addr: SocketAddr,
    state: Arc<ServerState>,
    handle: JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback listener");
        let addr = listener.local_addr().expect("local addr");
        let state = Arc::new(ServerState::default());
        let app = Router::new()
            .route("/login", axum::routing::post(login_handler))
            .route("/me", get(me_handler))
            .route("/slow", get(slow_handler))
            .fallback(echo_handler)
            .with_state(state.clone());
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            addr,
            state,
            handle,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.state.recorded()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

// ---------------------------------------------------------------------------
// Sample collection / environment helpers
// ---------------------------------------------------------------------------

fn demo_environment(base_url: &str) -> Environment {
    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", base_url));
    // Initial token is empty and secret; the login response script fills it
    // for the current run only.
    environment
        .variables
        .push(Variable::new("token", "").secret());
    environment
}

fn demo_collection(expected_id: i64) -> Collection {
    let mut collection = Collection::new("Demo API");

    let mut login = Request::new("Login", HttpMethod::Post, "{{baseUrl}}/login");
    login.headers.push(Param::new("X-Client", "{{client}}"));
    login
        .headers
        .push(Param::new("Content-Type", "application/json"));
    login.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"user":"demo"}"#.to_string(),
    };
    login.auth = Auth::None;
    login
        .scripts
        .push_pre_request("pm.variables.set('client', 'web');");
    login
        .scripts
        .push_post_response("pm.environment.set('token', pm.response.json().token);");

    let mut me = Request::new("Me", HttpMethod::Get, "{{baseUrl}}/me");
    me.auth = Auth::Bearer {
        token: "{{token}}".to_string(),
    };
    me.scripts.push_post_response(format!(
        "pm.test('status 200', function () {{ pm.response.to.have.status(200); }});\npm.test('id matches expected', function () {{ pm.expect(pm.response.json().id).to.eql({expected_id}); }});"
    ));

    collection.items.push(Item::Request(login));
    collection.items.push(Item::Request(me));
    collection
}

fn query_param(query: &str, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn scan_dir_for(dir: &Path, needle: &str) -> Vec<String> {
    fn walk(dir: &Path, needle: &str, hits: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needle, hits);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                if text.contains(needle) {
                    hits.push(path.display().to_string());
                }
            }
        }
    }
    let mut hits = Vec::new();
    walk(dir, needle, &mut hits);
    hits
}

fn all_tests_workspace(dir: &Path) -> Workspace {
    Workspace::open(dir).expect("open workspace")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn acceptance_login_then_me_passes_with_run_scoped_variables() {
    let server = TestServer::start().await;
    let collection = demo_collection(7);
    let environment = demo_environment(&server.base_url());

    let plan =
        plan_run(&collection, None, Some(&environment), RunConfig::default()).expect("plan run");
    assert_eq!(plan.request_count(), 2);
    let report = run_batch(&plan, None).await;

    assert_eq!(report.summary.total, 2);
    assert_eq!(report.summary.passed, 2);
    assert_eq!(report.summary.failed, 0);
    assert_eq!(report.summary.not_executed, 0);
    assert_eq!(report.summary.requests_sent, 2);
    assert_eq!(report.summary.assertions_total, 2);
    assert_eq!(report.summary.assertions_passed, 2);
    assert_eq!(report.summary.assertions_failed, 0);
    assert_eq!(report.summary.script_failures, 0);
    assert!(!report.stopped);

    let requests = &report.requests;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "Demo API / Login");
    assert_eq!(requests[0].status, RequestStatus::Passed);
    assert_eq!(requests[0].http_status, Some(200));
    assert!(requests[0].request_sent);
    assert_eq!(requests[1].path, "Demo API / Me");
    assert_eq!(requests[1].status, RequestStatus::Passed);
    assert_eq!(requests[1].http_status, Some(200));
    assert_eq!(requests[1].assertions.len(), 2);
    assert!(requests[1]
        .assertions
        .iter()
        .all(|assertion| assertion.passed));
    assert_eq!(requests[1].assertions[0].name, "status 200");
    assert_eq!(requests[1].assertions[1].name, "id matches expected");
    assert!(requests[1].response.is_some());
    assert_eq!(classify_exit(&report), ExitCode::Success);

    // The loopback server received the local `client` header from the
    // pre-request script and the Bearer token written by the login response
    // script on the following request.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert_eq!(recorded[0].method, "POST");
    assert_eq!(recorded[0].path, "/login");
    assert_eq!(recorded[0].header("x-client"), Some("web"));
    assert_eq!(recorded[0].body, r#"{"user":"demo"}"#);
    assert_eq!(recorded[1].method, "GET");
    assert_eq!(recorded[1].path, "/me");
    assert_eq!(
        recorded[1].header("authorization"),
        Some("Bearer demo-token")
    );

    // Reports: text and JSON include the stats and can locate each request and
    // assertion. Response bodies are not serialized into the report.
    let text = render_text(&report);
    assert!(
        text.contains("请求: 共 2（通过 2，失败 0，取消 0，未执行 0；已发送 2）"),
        "{text}"
    );
    assert!(text.contains("断言: 共 2（通过 2，失败 0）"), "{text}");
    assert!(text.contains("退出码: 0（全部通过）"), "{text}");
    assert!(text.contains("Demo API / Login"), "{text}");
    assert!(text.contains("Demo API / Me"), "{text}");
    assert!(text.contains("id matches expected"), "{text}");

    let json_text = render_json(&report).expect("json report");
    let json_value: Value = serde_json::from_str(&json_text).expect("valid json report");
    assert_eq!(json_value["exit_code"], 0);
    assert_eq!(json_value["exit_reason"], "全部通过");
    assert_eq!(json_value["summary"]["total"], 2);
    assert_eq!(json_value["summary"]["passed"], 2);
    assert_eq!(json_value["summary"]["assertions_total"], 2);
    assert_eq!(json_value["requests"][0]["path"], "Demo API / Login");
    assert_eq!(json_value["requests"][1]["status"], "passed");
    assert_eq!(json_value["requests"][1]["http_status"], 200);
    assert_eq!(
        json_value["requests"][1]["assertions"][1]["name"],
        "id matches expected"
    );
    assert!(json_value["requests"][1].get("response").is_none());
    assert!(!json_text.contains("demo-token"), "{json_text}");

    // Report files can be written atomically.
    let temp = TempDir::new().unwrap();
    let report_path = temp.path().join("reports/run.json");
    write_report_file(&report_path, &json_text).expect("write report file");
    assert_eq!(std::fs::read_to_string(&report_path).unwrap(), json_text);

    // Run-local variables / environment mutations do not leak out of the run:
    // a fresh single request using `{{client}}` fails with a missing variable.
    let mut after = Request::new("After", HttpMethod::Get, "{{baseUrl}}/echo");
    after.headers.push(Param::new("X-Client", "{{client}}"));
    let single = execute_single_request(
        &collection,
        Some(&environment),
        &after,
        &RunConfig::default(),
        None,
    )
    .await;
    assert_eq!(single.status, RequestStatus::Failed);
    let error = single.error.as_ref().expect("missing client error");
    assert_eq!(error.kind, ErrorKind::MissingVariable);
    assert!(!single.request_sent);
    assert_eq!(server.recorded().len(), 2);

    // Saving and recording history preserves sanitized entries only; the
    // workspace environment file keeps the original (empty) token value.
    let workspace_dir = TempDir::new().unwrap();
    let mut workspace = all_tests_workspace(workspace_dir.path());
    workspace
        .save_collection(collection.clone())
        .expect("save collection");
    workspace
        .save_environment(environment.clone())
        .expect("save environment");
    let recorded_count = record_run_history(&mut workspace, &report).expect("record history");
    assert_eq!(recorded_count, 2);
    let reopened = all_tests_workspace(workspace_dir.path());
    assert_eq!(reopened.history().len(), 2);
    let persisted_env = reopened.environment_by_name("Dev").expect("persisted env");
    assert_eq!(persisted_env.variables[1].value, "");
    // Response tokens / sensitive values never reach history files.
    assert!(scan_dir_for(workspace_dir.path(), "demo-token").is_empty());
}

#[tokio::test]
async fn wrong_expected_id_fails_only_the_id_assertion() {
    let server = TestServer::start().await;
    let collection = demo_collection(8);
    let environment = demo_environment(&server.base_url());
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;

    assert_eq!(report.summary.total, 2);
    assert_eq!(report.summary.passed, 1);
    assert_eq!(report.summary.failed, 1);
    assert_eq!(report.summary.assertions_total, 2);
    assert_eq!(report.summary.assertions_passed, 1);
    assert_eq!(report.summary.assertions_failed, 1);
    assert_eq!(report.requests[0].status, RequestStatus::Passed);
    assert_eq!(report.requests[1].status, RequestStatus::Failed);
    assert_eq!(report.requests[1].http_status, Some(200));

    let assertions = &report.requests[1].assertions;
    assert_eq!(assertions.len(), 2);
    assert!(assertions[0].passed, "{:?}", assertions[0]);
    assert!(!assertions[1].passed);
    assert_eq!(assertions[1].name, "id matches expected");
    assert_eq!(assertions[1].expected, Some(json!(8)));
    assert_eq!(assertions[1].actual, Some(json!(7)));
    let diff = assertions[1].diff.as_deref().unwrap_or("");
    assert!(diff.contains('8') && diff.contains('7'), "diff: {diff}");

    assert_eq!(classify_exit(&report), ExitCode::AssertionFailed);

    let json_text = render_json(&report).unwrap();
    let json_value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(json_value["exit_code"], 1);
    assert_eq!(json_value["requests"][1]["assertions"][0]["passed"], true);
    assert_eq!(json_value["requests"][1]["assertions"][1]["passed"], false);
    assert_eq!(
        json_value["requests"][1]["assertions"][1]["actual"],
        json!(7)
    );
    assert_eq!(
        json_value["requests"][1]["assertions"][1]["expected"],
        json!(8)
    );

    let text = render_text(&report);
    assert!(text.contains("[失败] id matches expected"), "{text}");
    assert!(text.contains("期望: 8"), "{text}");
    assert!(text.contains("实际: 7"), "{text}");
    assert!(text.contains("退出码: 1（断言失败）"), "{text}");
}

#[tokio::test]
async fn unsupported_pre_request_script_blocks_login_and_maps_to_exit_2() {
    let server = TestServer::start().await;
    let mut collection = demo_collection(7);
    if let Item::Request(login) = &mut collection.items[0] {
        login.scripts.set_pre_request("pm.unsupportedExample();");
    }
    let environment = demo_environment(&server.base_url());
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;

    assert_eq!(report.summary.total, 2);
    assert_eq!(report.summary.failed, 2);
    assert_eq!(report.summary.passed, 0);
    assert_eq!(report.summary.requests_sent, 0);
    // Only the login pre-request script fails as a script error; the following
    // /me request is blocked by an auth/preflight error (empty token) instead.
    assert_eq!(report.summary.script_failures, 1);
    let first = &report.requests[0];
    assert_eq!(first.status, RequestStatus::Failed);
    assert!(!first.request_sent);
    assert_eq!(first.http_status, None);
    assert_eq!(first.script_errors.len(), 1);
    let failure = &first.script_errors[0];
    assert_eq!(failure.kind, ScriptFailureKind::Unsupported);
    assert_eq!(failure.stage, ScriptStage::PreRequest);
    assert_eq!(failure.call.as_deref(), Some("pm.unsupportedExample"));
    assert_eq!(failure.path, "Demo API / Login");

    // The loopback server never received the login or /me request.
    assert!(server.recorded().is_empty(), "{:?}", server.recorded());
    assert_eq!(classify_exit(&report), ExitCode::ScriptFailure);

    let json_text = render_json(&report).unwrap();
    let json_value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(json_value["exit_code"], 2);
    assert_eq!(json_value["requests"][0]["request_sent"], false);
    assert_eq!(
        json_value["requests"][0]["script_errors"][0]["kind"],
        "unsupported"
    );
    assert_eq!(
        json_value["requests"][0]["script_errors"][0]["stage"],
        "pre-request"
    );
    assert_eq!(
        json_value["requests"][0]["script_errors"][0]["call"],
        "pm.unsupportedExample"
    );
    let text = render_text(&report);
    assert!(text.contains("Demo API / Login"), "{text}");
    assert!(text.contains("pre-request"), "{text}");
    assert!(text.contains("pm.unsupportedExample"), "{text}");
}

#[tokio::test]
async fn missing_variables_report_locations_and_map_to_exit_5() {
    let server = TestServer::start().await;
    let mut collection = Collection::new("Missing Vars");
    let mut request = Request::new("Needs vars", HttpMethod::Get, "{{baseUrl}}/echo");
    request
        .headers
        .push(Param::new("Authorization", "Bearer {{absentToken}}"));
    collection.items.push(Item::Request(request));
    let environment = demo_environment(&server.base_url());
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;

    let result = &report.requests[0];
    assert_eq!(result.status, RequestStatus::Failed);
    assert!(!result.request_sent);
    assert_eq!(result.http_status, None);
    let error = result.error.as_ref().expect("missing variable error");
    assert_eq!(error.kind, ErrorKind::MissingVariable);
    assert!(error.message.contains("absentToken"), "{}", error.message);
    assert!(error.message.contains("请求头"), "{}", error.message);
    assert!(
        error.message.contains("headers[0].value"),
        "{}",
        error.message
    );
    let missing = error
        .details
        .as_ref()
        .and_then(|details| details.get("missing"))
        .and_then(Value::as_array)
        .expect("structured missing list");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["name"], "absentToken");
    assert_eq!(missing[0]["location"], "header");
    assert_eq!(missing[0]["field"], "headers[0].value");

    assert!(server.recorded().is_empty());
    assert_eq!(classify_exit(&report), ExitCode::MissingVariable);

    let text = render_text(&report);
    assert!(text.contains("missing_variable"), "{text}");
    assert!(text.contains("absentToken"), "{text}");
    assert!(text.contains("请求头"), "{text}");
    assert!(text.contains("退出码: 5"), "{text}");
}

#[tokio::test]
async fn stop_cancels_inflight_request_and_marks_remaining_not_executed() {
    let server = TestServer::start().await;
    let mut collection = Collection::new("Stop Demo");
    let slow = Request::new(
        "Slow",
        HttpMethod::Get,
        format!("{}/slow?ms=2000", server.base_url()),
    );
    let second = Request::new(
        "Second",
        HttpMethod::Get,
        format!("{}/echo?n=2", server.base_url()),
    );
    let third = Request::new(
        "Third",
        HttpMethod::Get,
        format!("{}/echo?n=3", server.base_url()),
    );
    collection.items.push(Item::Request(slow));
    collection.items.push(Item::Request(second));
    collection.items.push(Item::Request(third));
    let environment = Environment::new("Dev");
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();

    let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let event_handle = {
        let events = events.clone();
        RunHandle::with_sink(move |event| {
            let name = match event {
                kitepost_core::runner::RunEvent::RunStarted { .. } => "run_started",
                kitepost_core::runner::RunEvent::RequestStarted { .. } => "request_started",
                kitepost_core::runner::RunEvent::AssertionResult { .. } => "assertion_result",
                kitepost_core::runner::RunEvent::RequestFinished { .. } => "request_finished",
                kitepost_core::runner::RunEvent::RunProgress { .. } => "run_progress",
                kitepost_core::runner::RunEvent::RunFinished { .. } => "run_finished",
            };
            events.lock().unwrap().push(name.to_string());
        })
    };
    let run_control = event_handle.clone();
    let plan_for_task = plan.clone();
    let task = tokio::spawn(async move { run_batch(&plan_for_task, Some(run_control)).await });

    // Wait until the first request is in flight and reached the loopback server.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut seen_current = false;
    while std::time::Instant::now() < deadline {
        let progress: RunProgress = event_handle.progress();
        if progress.current_index == Some(0) && progress.current_path.is_some() {
            seen_current = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(seen_current, "run did not start the first request in time");
    while std::time::Instant::now() < deadline && server.recorded().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        server.recorded().len(),
        1,
        "slow request should be in flight"
    );
    assert_eq!(event_handle.progress().processed, 0);

    event_handle.stop();
    let report = task.await.expect("run task panicked");

    assert!(report.stopped);
    assert_eq!(report.requests.len(), 3);
    assert_eq!(report.requests[0].status, RequestStatus::Cancelled);
    assert_eq!(report.requests[0].path, "Stop Demo / Slow");
    assert_eq!(
        report.requests[0].error.as_ref().map(|error| error.kind),
        Some(ErrorKind::Cancelled)
    );
    assert_eq!(report.requests[1].status, RequestStatus::NotExecuted);
    assert_eq!(report.requests[2].status, RequestStatus::NotExecuted);
    assert!(!report.requests[1].request_sent);
    assert!(!report.requests[2].request_sent);
    assert_eq!(report.summary.total, 3);
    assert_eq!(report.summary.cancelled, 1);
    assert_eq!(report.summary.not_executed, 2);
    assert_eq!(report.summary.passed, 0);
    assert_eq!(report.summary.failed, 0);
    assert_eq!(classify_exit(&report), ExitCode::RequestFailed);

    // Only the in-flight slow request reached the server.
    assert_eq!(server.recorded().len(), 1);
    assert_eq!(server.recorded()[0].path, "/slow");

    let progress = event_handle.progress();
    assert!(progress.finished);
    assert_eq!(progress.total, 3);
    assert_eq!(progress.processed, 3);
    assert_eq!(progress.cancelled, 1);
    assert_eq!(progress.not_executed, 2);
    assert!(progress.current_index.is_none());

    let names = events.lock().unwrap().clone();
    assert!(names.contains(&"run_started".to_string()), "{names:?}");
    assert!(names.contains(&"request_started".to_string()), "{names:?}");
    assert!(names.contains(&"request_finished".to_string()), "{names:?}");
    assert!(names.contains(&"run_finished".to_string()), "{names:?}");

    let json_value: Value = serde_json::from_str(&render_json(&report).unwrap()).unwrap();
    assert_eq!(json_value["stopped"], true);
    assert_eq!(json_value["exit_code"], 3);
    assert_eq!(json_value["requests"][0]["status"], "cancelled");
    assert_eq!(json_value["requests"][1]["status"], "not_executed");
    assert_eq!(json_value["requests"][2]["status"], "not_executed");

    let text = render_text(&report);
    assert!(text.contains("[已取消] Stop Demo / Slow"), "{text}");
    assert!(text.contains("[未执行] Stop Demo / Second"), "{text}");
    assert!(text.contains("[未执行] Stop Demo / Third"), "{text}");
}

#[tokio::test]
async fn curl_import_runs_against_echo_and_export_reimport_reruns_equivalently() {
    let server = TestServer::start().await;
    let template = r#"curl -sS -X POST 'http://127.0.0.1:8080/echo?a=1&b=two%20words' \
  -H 'X-Custom: hello world' \
  -H "X-Quote: say \"hi\"" \
  -H 'Content-Type: application/json' \
  -d '{"name": "a b", "quote": "it'\''s"}'"#;
    let command = template.replace("127.0.0.1:8080", &server.addr.to_string());
    let imported = import_curl(&command).expect("import curl");
    assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
    assert!(!imported.is_blocked());
    let request = imported.request;

    let mut collection = Collection::new("Curl Demo");
    collection.items.push(Item::Request(request.clone()));
    let environment = Environment::new("None");
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;
    assert_eq!(
        report.requests[0].status,
        RequestStatus::Passed,
        "{:?}",
        report.requests[0]
    );
    assert_eq!(report.summary.assertions_total, 0);
    let response = report.requests[0].response.as_ref().expect("echo response");
    let echo: Value = response.json().expect("echo json");

    assert_eq!(echo["method"], "POST");
    assert_eq!(echo["path"], "/echo");
    assert_eq!(
        query_param(echo["query"].as_str().unwrap(), "a").as_deref(),
        Some("1")
    );
    assert_eq!(
        query_param(echo["query"].as_str().unwrap(), "b").as_deref(),
        Some("two words")
    );
    assert_eq!(echo["body"], r#"{"name": "a b", "quote": "it's"}"#);
    let echo_headers = echo["headers"].as_array().expect("headers array");
    let header_value = |name: &str| -> Option<String> {
        echo_headers.iter().find_map(|pair| {
            let pair = pair.as_array()?;
            if pair.first()?.as_str()? == name {
                pair.get(1)?.as_str().map(str::to_string)
            } else {
                None
            }
        })
    };
    assert_eq!(header_value("x-custom").as_deref(), Some("hello world"));
    assert_eq!(header_value("x-quote").as_deref(), Some("say \"hi\""));
    assert_eq!(
        header_value("content-type").as_deref(),
        Some("application/json")
    );

    // Export -> import -> run again through the same runner and compare the
    // actual echo received by the server.
    let exported = export_curl(&request);
    let reimported = import_curl(&exported).expect("reimport exported curl");
    assert!(reimported.warnings.is_empty(), "{:?}", reimported.warnings);
    assert!(!reimported.is_blocked());
    let mut export_collection = Collection::new("Curl Export Demo");
    export_collection
        .items
        .push(Item::Request(reimported.request));
    let export_plan = plan_run(
        &export_collection,
        None,
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap();
    let export_report = run_batch(&export_plan, None).await;
    assert_eq!(
        export_report.requests[0].status,
        RequestStatus::Passed,
        "{:?}",
        export_report.requests[0]
    );
    let second_echo: Value = export_report.requests[0]
        .response
        .as_ref()
        .expect("echo response")
        .json()
        .expect("echo json");

    assert_eq!(second_echo["method"], echo["method"]);
    assert_eq!(second_echo["path"], echo["path"]);
    assert_eq!(second_echo["body"], echo["body"]);
    for name in ["x-custom", "x-quote", "content-type"] {
        let first = {
            let headers = echo["headers"].as_array().unwrap();
            headers.iter().find_map(|pair| {
                let pair = pair.as_array()?;
                if pair.first()?.as_str()? == name {
                    pair.get(1)?.as_str().map(str::to_string)
                } else {
                    None
                }
            })
        };
        let second = {
            let headers = second_echo["headers"].as_array().unwrap();
            headers.iter().find_map(|pair| {
                let pair = pair.as_array()?;
                if pair.first()?.as_str()? == name {
                    pair.get(1)?.as_str().map(str::to_string)
                } else {
                    None
                }
            })
        };
        assert_eq!(first, second, "header {name}");
    }
    let first_query = echo["query"].as_str().unwrap();
    let second_query = second_echo["query"].as_str().unwrap();
    for name in ["a", "b"] {
        assert_eq!(
            query_param(first_query, name),
            query_param(second_query, name),
            "query {name}"
        );
    }
    assert_eq!(server.recorded().len(), 2);
}

#[tokio::test]
async fn runtime_secret_is_injected_and_redacted_from_reports_and_history() {
    let server = TestServer::start().await;
    let secret_value = "runtime-secret-value-XYZ-42";
    let old_secret = "old-placeholder-secret-000";

    let mut collection = Collection::new("Secret Demo");
    let mut request = Request::new("Secure", HttpMethod::Get, "{{baseUrl}}/secure");
    request.headers.push(Param::new("X-Api-Key", "{{apiKey}}"));
    request.scripts.push_post_response(
        "pm.test('uses injected secret', function () { pm.response.to.have.status(200); });\npm.test('secret mismatch', function () { pm.expect(pm.environment.get('apiKey')).to.eql('expected-other'); });",
    );
    collection.items.push(Item::Request(request));

    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    environment
        .variables
        .push(Variable::new("apiKey", old_secret).secret());

    let workspace_dir = TempDir::new().unwrap();
    let mut workspace = all_tests_workspace(workspace_dir.path());
    workspace.save_collection(collection.clone()).unwrap();
    workspace.save_environment(environment.clone()).unwrap();

    let config = RunConfig::default().with_runtime_secret("apiKey", secret_value);
    let plan = plan_run(&collection, None, Some(&environment), config).unwrap();
    let report = run_batch(&plan, None).await;

    // Runtime secret overrode the saved secret value and reached the server.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/secure");
    assert_eq!(recorded[0].header("x-api-key"), Some(secret_value));
    assert_ne!(recorded[0].header("x-api-key"), Some(old_secret));

    // First assertion passes; the intentionally mismatching assertion fails
    // and naturally carries the actual secret value in its result.
    assert_eq!(report.requests[0].http_status, Some(200));
    assert_eq!(report.requests[0].assertions.len(), 2);
    assert!(report.requests[0].assertions[0].passed);
    assert!(!report.requests[0].assertions[1].passed);
    assert_eq!(
        report.requests[0].assertions[1].actual,
        Some(json!(secret_value))
    );
    assert_eq!(classify_exit(&report), ExitCode::AssertionFailed);

    // Raw report's redactor knows the secret; rendered outputs never contain
    // plaintext and show the shared placeholder instead.
    assert!(report.redactor.contains_secret(secret_value));
    assert!(report.redactor.contains_secret(old_secret));

    let json_text = render_json(&report).unwrap();
    assert!(!json_text.contains(secret_value), "{json_text}");
    assert!(!json_text.contains(old_secret), "{json_text}");
    assert!(
        json_text.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{json_text}"
    );
    let json_value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(
        json_value["requests"][0]["assertions"][1]["actual"],
        kitepost_core::REDACTED_PLACEHOLDER
    );

    let text = render_text(&report);
    assert!(!text.contains(secret_value), "{text}");
    assert!(!text.contains(old_secret), "{text}");
    assert!(text.contains(kitepost_core::REDACTED_PLACEHOLDER), "{text}");

    let rendered = render(&report, ReportFormat::Json).unwrap();
    assert_eq!(rendered, json_text);

    // History written to the workspace contains no runtime secret plaintext.
    let count = record_run_history(&mut workspace, &report).unwrap();
    assert_eq!(count, 1);
    assert!(scan_dir_for(&workspace_dir.path().join("history"), secret_value).is_empty());
    assert!(scan_dir_for(&workspace_dir.path().join("history"), old_secret).is_empty());
    let reopened = Workspace::open(workspace_dir.path()).unwrap();
    assert_eq!(reopened.history().len(), 1);
    // Environment file still holds the original saved value (runner never
    // persists runtime-injected secrets or script environment mutations).
    assert_eq!(
        reopened.environment_by_name("Dev").unwrap().variables[1].value,
        old_secret
    );
}

#[tokio::test]
async fn folder_filter_selects_saved_order_and_single_pipeline_helpers() {
    let mut collection = Collection::new("Folder Demo");
    let root = Request::new("Root", HttpMethod::Get, "http://example.invalid/root");
    collection.items.push(Item::Request(root));

    let mut folder_a = Folder::new("Auth");
    let a1 = Request::new("A1", HttpMethod::Get, "http://example.invalid/a1");
    folder_a.items.push(Item::Request(a1));
    let mut nested = Folder::new("Nested");
    let b1 = Request::new("B1", HttpMethod::Post, "http://example.invalid/b1");
    nested.items.push(Item::Request(b1));
    folder_a.items.push(Item::Folder(nested));
    collection.items.push(Item::Folder(folder_a));

    let mut folder_c = Folder::new("Other");
    let c1 = Request::new("C1", HttpMethod::Get, "http://example.invalid/c1");
    folder_c.items.push(Item::Request(c1));
    collection.items.push(Item::Folder(folder_c));

    let environment = Environment::new("Dev");

    let all = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let all_names: Vec<&str> = all
        .requests
        .iter()
        .map(|planned| planned.name.as_str())
        .collect();
    assert_eq!(all_names, vec!["Root", "A1", "B1", "C1"]);

    let auth = plan_run(
        &collection,
        Some("Auth"),
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap();
    let auth_names: Vec<&str> = auth
        .requests
        .iter()
        .map(|planned| planned.name.as_str())
        .collect();
    assert_eq!(auth_names, vec!["A1", "B1"]);
    assert_eq!(auth.requests[0].path, "Folder Demo / Auth / A1");
    assert_eq!(auth.requests[1].path, "Folder Demo / Auth / Nested / B1");
    assert_eq!(auth.requests[1].folders.len(), 2);
    assert_eq!(auth.requests[1].folders[0].name, "Auth");
    assert_eq!(auth.requests[1].folders[1].name, "Nested");

    let nested_plan = plan_run(
        &collection,
        Some("Auth/Nested"),
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap();
    assert_eq!(nested_plan.requests.len(), 1);
    assert_eq!(nested_plan.requests[0].name, "B1");
    assert_eq!(
        nested_plan.requests[0].path,
        "Folder Demo / Auth / Nested / B1"
    );

    // Full display-path form (including collection name) is also accepted.
    let with_collection_prefix = plan_run(
        &collection,
        Some("Folder Demo / Auth / Nested"),
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap();
    assert_eq!(with_collection_prefix.requests.len(), 1);
    assert_eq!(with_collection_prefix.requests[0].name, "B1");

    let missing = plan_run(
        &collection,
        Some("Auth/DoesNotExist"),
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound);

    // An empty folder is rejected as invalid input rather than silently
    // reporting success for zero requests.
    let mut empty_collection = Collection::new("Empty");
    empty_collection
        .items
        .push(Item::Folder(Folder::new("Nothing")));
    let empty_err = plan_run(
        &empty_collection,
        Some("Nothing"),
        Some(&environment),
        RunConfig::default(),
    )
    .unwrap_err();
    assert_eq!(empty_err.kind, ErrorKind::Input);
}

#[tokio::test]
async fn environment_switch_uses_only_selected_environment_and_keeps_templates() {
    let dev_server = TestServer::start().await;
    let test_server = TestServer::start().await;

    let mut collection = Collection::new("Env Demo");
    let mut request = Request::new("Whoami", HttpMethod::Get, "{{baseUrl}}/echo");
    request.headers.push(Param::new("X-Token", "{{apiKey}}"));
    collection.items.push(Item::Request(request));

    let mut dev = Environment::new("Dev");
    dev.variables
        .push(Variable::new("baseUrl", dev_server.base_url()));
    dev.variables
        .push(Variable::new("apiKey", "dev-secret-A").secret());
    let mut test = Environment::new("Test");
    test.variables
        .push(Variable::new("baseUrl", test_server.base_url()));
    test.variables
        .push(Variable::new("apiKey", "test-secret-B").secret());

    let saved_template = collection.items[0].clone();

    let dev_plan = plan_run(&collection, None, Some(&dev), RunConfig::default()).unwrap();
    let dev_report = run_batch(&dev_plan, None).await;
    assert_eq!(dev_report.requests[0].status, RequestStatus::Passed);
    assert_eq!(dev_server.recorded().len(), 1);
    assert!(test_server.recorded().is_empty());
    assert_eq!(
        dev_server.recorded()[0].header("x-token"),
        Some("dev-secret-A")
    );
    let dev_json = render_json(&dev_report).unwrap();
    assert!(!dev_json.contains("dev-secret-A"), "{dev_json}");
    assert!(!dev_json.contains("test-secret-B"), "{dev_json}");

    let test_plan = plan_run(&collection, None, Some(&test), RunConfig::default()).unwrap();
    let test_report = run_batch(&test_plan, None).await;
    assert_eq!(test_report.requests[0].status, RequestStatus::Passed);
    assert_eq!(dev_server.recorded().len(), 1);
    assert_eq!(test_server.recorded().len(), 1);
    assert_eq!(
        test_server.recorded()[0].header("x-token"),
        Some("test-secret-B")
    );
    let test_json = render_json(&test_report).unwrap();
    assert!(!test_json.contains("test-secret-B"), "{test_json}");
    assert!(!test_json.contains("dev-secret-A"), "{test_json}");

    // Switching environments never rewrites the saved request template or the
    // environment definitions.
    assert_eq!(collection.items[0], saved_template);
    assert_eq!(dev.variables[0].value, dev_server.base_url());
    assert_eq!(test.variables[0].value, test_server.base_url());
}

#[tokio::test]
async fn post_response_script_failure_keeps_response_and_assertions_but_fails_request() {
    let server = TestServer::start().await;
    let mut collection = Collection::new("Post Failure");
    let mut request = Request::new("Me", HttpMethod::Get, "{{baseUrl}}/me");
    request.auth = Auth::Bearer {
        token: "demo-token".to_string(),
    };
    request.scripts.push_post_response(
        "pm.test('kept assertion', function () { pm.response.to.have.status(200); });",
    );
    request
        .scripts
        .push_post_response("throw new Error('post-boom');");
    collection.items.push(Item::Request(request));
    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
    let report = run_batch(&plan, None).await;

    let result = &report.requests[0];
    assert_eq!(result.status, RequestStatus::Failed);
    assert_eq!(result.http_status, Some(200));
    assert!(result.request_sent);
    let response = result
        .response
        .as_ref()
        .expect("response kept on post failure");
    assert!(response.text().contains("\"id\":7"), "{}", response.text());
    assert_eq!(result.assertions.len(), 1);
    assert!(result.assertions[0].passed);
    assert_eq!(result.assertions[0].name, "kept assertion");
    assert_eq!(result.script_errors.len(), 1);
    let failure = &result.script_errors[0];
    assert_eq!(failure.stage, ScriptStage::PostResponse);
    assert!(failure.message.contains("post-boom"), "{}", failure.message);
    assert_eq!(failure.script_index, 1);
    assert_eq!(report.summary.failed, 1);
    assert_eq!(report.summary.passed, 0);
    assert_eq!(report.summary.script_failures, 1);
    assert_eq!(report.summary.assertions_passed, 1);
    assert_eq!(classify_exit(&report), ExitCode::ScriptFailure);

    let json_text = render_json(&report).unwrap();
    let json_value: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(json_value["exit_code"], 2);
    assert_eq!(json_value["requests"][0]["status"], "failed");
    assert_eq!(json_value["requests"][0]["http_status"], 200);
    assert_eq!(json_value["requests"][0]["assertions"][0]["passed"], true);
    assert_eq!(
        json_value["requests"][0]["script_errors"][0]["stage"],
        "post-response"
    );
    assert!(json_value["requests"][0].get("response").is_none());
}

#[test]
fn report_format_and_exit_code_helpers_are_stable() {
    assert_eq!(ReportFormat::parse("text").unwrap(), ReportFormat::Text);
    assert_eq!(ReportFormat::parse(" JSON ").unwrap(), ReportFormat::Json);
    assert_eq!(
        ReportFormat::parse("xml").unwrap_err().kind,
        ErrorKind::Input
    );

    assert_eq!(ExitCode::from_i32(0), Some(ExitCode::Success));
    assert_eq!(ExitCode::from_i32(5), Some(ExitCode::MissingVariable));
    assert_eq!(ExitCode::from_i32(9), None);
    assert_eq!(ExitCode::Success.as_i32(), 0);
    assert_eq!(ExitCode::MissingVariable.code(), 5);

    // Exit-code priority within a run: script failure beats send failure;
    // send failure beats missing variable; missing variable beats assertion.
    use kitepost_core::runner::{RequestResult, RunReport, RunSummary};
    let base = |status: RequestStatus| RequestResult {
        request_id: Uuid::new_v4(),
        name: "r".into(),
        path: "C / r".into(),
        method: HttpMethod::Get,
        status,
        request_sent: false,
        http_status: None,
        duration_ms: 0,
        assertions: vec![kitepost_core::script::AssertionResult::failed("a", "m")],
        script_errors: Vec::new(),
        error: None,
        response: None,
        sent_request: None,
        timeline: None,
    };
    let make = |requests: Vec<RequestResult>| RunReport {
        run_id: Uuid::new_v4(),
        collection_id: Uuid::new_v4(),
        collection_name: "C".into(),
        environment_id: None,
        environment_name: None,
        folder: None,
        started_at_ms: 0,
        duration_ms: 0,
        stopped: false,
        summary: RunSummary::from_results(&requests),
        requests,
        redactor: kitepost_core::Redactor::new(),
        history_entries: Vec::new(),
        cookie_jar: Default::default(),
    };

    let assertion_only = make(vec![base(RequestStatus::Failed)]);
    assert_eq!(classify_exit(&assertion_only), ExitCode::AssertionFailed);

    let mut missing = base(RequestStatus::Failed);
    missing.error = Some(kitepost_core::KitepostError::new(
        ErrorKind::MissingVariable,
        "缺少必需变量",
    ));
    let mut assertion_fail = base(RequestStatus::Failed);
    assertion_fail.assertions = vec![kitepost_core::script::AssertionResult::failed("a", "m")];
    let missing_and_assert = make(vec![missing.clone(), assertion_fail.clone()]);
    assert_eq!(
        classify_exit(&missing_and_assert),
        ExitCode::MissingVariable
    );

    let mut send_fail = base(RequestStatus::Failed);
    send_fail.error = Some(kitepost_core::KitepostError::new(
        ErrorKind::Http,
        "连接失败",
    ));
    let send_and_missing = make(vec![missing.clone(), send_fail.clone()]);
    assert_eq!(classify_exit(&send_and_missing), ExitCode::RequestFailed);

    let mut script_fail = base(RequestStatus::Failed);
    script_fail
        .script_errors
        .push(kitepost_core::script::ScriptFailure {
            kind: ScriptFailureKind::Exception,
            message: "boom".into(),
            path: "C / r".into(),
            stage: ScriptStage::PostResponse,
            call: None,
            script_index: 0,
            script_label: None,
        });
    let script_and_send = make(vec![send_fail, script_fail]);
    assert_eq!(classify_exit(&script_and_send), ExitCode::ScriptFailure);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_runner_matches_async_runner_on_simple_collection() {
    // Verify the blocking wrapper works from a synchronous context (used by
    // the CLI) and returns the same success classification.
    let server = TestServer::start().await;
    let url = server.base_url();
    let mut collection = Collection::new("Blocking Demo");
    let mut request = Request::new("Echo", HttpMethod::Get, "{{baseUrl}}/echo?x=1");
    request.scripts.push_post_response(
        "pm.test('status 200', function () { pm.response.to.have.status(200); });",
    );
    collection.items.push(Item::Request(request));
    let mut environment = Environment::new("Dev");
    environment.variables.push(Variable::new("baseUrl", url));
    let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();

    let report = tokio::task::spawn_blocking(move || run_batch_blocking(&plan))
        .await
        .expect("blocking task panicked")
        .expect("blocking run");
    assert_eq!(report.requests[0].status, RequestStatus::Passed);
    assert_eq!(report.summary.assertions_passed, 1);
    assert_eq!(classify_exit(&report), ExitCode::Success);
    // `ScriptResponse` sanity check used by runner wiring.
    let response = ScriptResponse::new(200, vec![("X-A".into(), "1".into())], "{}");
    assert_eq!(response.header("x-a").as_deref(), Some("1"));
    // Keep TestServer alive until the end of the test.
    drop(server);
}
