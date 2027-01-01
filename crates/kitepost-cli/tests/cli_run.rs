//! T5 CLI integration tests: spawn the real `kitepost` binary against a
//! loopback-only standard-library test server, assert exit codes 0/1/2/3/4/5,
//! report formats, runtime secret injection/redaction, history sanitization
//! and core-vs-CLI consistency.
//!
//! No external network access is performed; only std + kitepost-core +
//! serde_json are used (the CLI crate has no extra dev-dependencies).

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kitepost_core::model::{
    Auth, Collection, Environment, HttpMethod, Item, Param, ProxyConfig, ProxyMode, Request,
    RequestBody, Settings, Variable,
};
use kitepost_core::report::classify_exit;
use kitepost_core::runner::{plan_run, run_batch_blocking, RunConfig};
use kitepost_core::store::Workspace;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Standard-library loopback test server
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

struct StdServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<JoinHandle<()>>,
}

impl StdServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown_task = shutdown.clone();
        let requests_task = requests.clone();
        let handle = thread::spawn(move || {
            while !shutdown_task.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => handle_connection(stream, &requests_task),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            shutdown,
            requests,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn reset(&self) {
        self.requests.lock().unwrap().clear();
    }
}

impl Drop for StdServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn handle_connection(mut stream: TcpStream, requests: &Arc<Mutex<Vec<RecordedRequest>>>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(_) => return,
        }
        if buffer.len() > 256 * 1024 {
            return;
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
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    body.truncate(content_length);
    let body_text = String::from_utf8_lossy(&body).into_owned();
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target.clone(), String::new()),
    };

    requests.lock().unwrap().push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        headers: headers.clone(),
        body: body_text.clone(),
    });

    let header_value = |name: &str| -> String {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    };

    let (status_line, response_headers, response_body) = if path == "/login" && method == "POST" {
        if header_value("x-client") == "web" {
            (
                "HTTP/1.1 200 OK".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"token": "demo-token"}).to_string(),
            )
        } else {
            (
                "HTTP/1.1 401 Unauthorized".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"error": "missing or invalid X-Client"}).to_string(),
            )
        }
    } else if path == "/me" && method == "GET" {
        if header_value("authorization") == "Bearer demo-token" {
            (
                "HTTP/1.1 200 OK".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"id": 7, "name": "demo"}).to_string(),
            )
        } else {
            (
                "HTTP/1.1 401 Unauthorized".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"error": "unauthorized"}).to_string(),
            )
        }
    } else if path == "/brace-token" && method == "GET" {
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![("Content-Type".to_string(), "application/json".to_string())],
            json!({"token": "sec{{ret}}val-UNIQUE-991"}).to_string(),
        )
    } else if path == "/redirect" && method == "GET" {
        (
            "HTTP/1.1 302 Found".to_string(),
            vec![
                ("Location".to_string(), "/final".to_string()),
                ("Content-Type".to_string(), "text/plain".to_string()),
            ],
            "redirecting".to_string(),
        )
    } else if path == "/final" && method == "GET" {
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![("Content-Type".to_string(), "application/json".to_string())],
            json!({"reached": "final"}).to_string(),
        )
    } else if path == "/cookie-login" && method == "POST" {
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                (
                    "Set-Cookie".to_string(),
                    "sid=CLI_COOKIE_SECRET_42; Path=/; HttpOnly".to_string(),
                ),
            ],
            json!({"logged_in": true}).to_string(),
        )
    } else if path == "/cookie-me" && method == "GET" {
        if header_value("cookie").contains("sid=CLI_COOKIE_SECRET_42") {
            (
                "HTTP/1.1 200 OK".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"ok": true}).to_string(),
            )
        } else {
            (
                "HTTP/1.1 401 Unauthorized".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"error": "missing session cookie"}).to_string(),
            )
        }
    } else if path == "/secure" && method == "GET" {
        if header_value("x-api-key") == "runtime-injected-secret-XYZ" {
            (
                "HTTP/1.1 200 OK".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"ok": true}).to_string(),
            )
        } else {
            (
                "HTTP/1.1 403 Forbidden".to_string(),
                vec![("Content-Type".to_string(), "application/json".to_string())],
                json!({"error": "forbidden"}).to_string(),
            )
        }
    } else {
        let echo = json!({
            "method": method,
            "target": target,
            "path": path,
            "query": query,
            "headers": headers,
            "body": body_text,
        });
        (
            "HTTP/1.1 200 OK".to_string(),
            vec![("Content-Type".to_string(), "application/json".to_string())],
            echo.to_string(),
        )
    };

    let response = format!(
        "{status_line}\r\n{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response_headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\r\n"),
        response_body.len(),
        response_body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

// ---------------------------------------------------------------------------
// Workspace and process helpers
// ---------------------------------------------------------------------------

struct TestWorkspace {
    dir: PathBuf,
    workspace: Workspace,
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn new_workspace() -> TestWorkspace {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("kitepost-cli-it-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let workspace = Workspace::open(&dir).unwrap();
    TestWorkspace { dir, workspace }
}

fn demo_environment(base_url: &str) -> Environment {
    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", base_url));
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

fn set_me_expected_id(collection: &mut Collection, expected_id: i64) {
    if let Item::Request(me) = &mut collection.items[1] {
        me.scripts.set_post_response(format!(
            "pm.test('status 200', function () {{ pm.response.to.have.status(200); }});\npm.test('id matches expected', function () {{ pm.expect(pm.response.json().id).to.eql({expected_id}); }});"
        ));
    }
}

fn run_cli(args: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kitepost"))
        .args(args)
        .output()
        .expect("spawn kitepost binary")
}

fn run_args(workspace: &Path, collection: &str, environment: &str, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        "--workspace".to_string(),
        workspace.display().to_string(),
        "--collection".to_string(),
        collection.to_string(),
        "--environment".to_string(),
        environment.to_string(),
    ];
    args.extend(extra.iter().map(|value| value.to_string()));
    args
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn exit_code(output: &Output) -> i32 {
    output
        .status
        .code()
        .expect("process should exit with a code")
}

fn parse_json_stdout(output: &Output) -> Value {
    serde_json::from_str(&stdout_text(output)).unwrap_or_else(|error| {
        panic!(
            "stdout is not valid JSON: {error}\nstdout:\n{}\nstderr:\n{}",
            stdout_text(output),
            stderr_text(output)
        )
    })
}

fn scan_dir_for(dir: &Path, needle: &str) -> Vec<String> {
    fn walk(dir: &Path, needle: &str, hits: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needle, hits);
            } else if let Ok(text) = fs::read_to_string(&path) {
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

fn history_files(dir: &Path) -> Vec<PathBuf> {
    let history = dir.join("history");
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(&history) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn cli_run_acceptance_text_json_and_report_file() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_collection(demo_collection(7))
        .unwrap();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    // Text report (default).
    let output = run_cli(&run_args(&workspace.dir, "Demo API", "Dev", &[]));
    let stdout = stdout_text(&output);
    assert_eq!(
        exit_code(&output),
        0,
        "stdout:\n{stdout}\nstderr:\n{}",
        stderr_text(&output)
    );
    assert!(
        stdout.contains("请求: 共 2（通过 2，失败 0，取消 0，未执行 0；已发送 2）"),
        "{stdout}"
    );
    assert!(stdout.contains("断言: 共 2（通过 2，失败 0）"), "{stdout}");
    assert!(stdout.contains("退出码: 0（全部通过）"), "{stdout}");
    assert!(stdout.contains("Demo API / Login"), "{stdout}");
    assert!(stdout.contains("Demo API / Me"), "{stdout}");
    assert!(stdout.contains("id matches expected"), "{stdout}");
    assert!(stdout.contains("[通过]"), "{stdout}");
    assert_eq!(server.recorded().len(), 2);
    assert_eq!(server.recorded()[0].method, "POST");
    assert_eq!(server.recorded()[0].path, "/login");
    assert_eq!(server.recorded()[0].header("x-client"), Some("web"));
    assert_eq!(server.recorded()[0].body, r#"{"user":"demo"}"#);
    assert_eq!(server.recorded()[1].method, "GET");
    assert_eq!(server.recorded()[1].path, "/me");
    assert_eq!(
        server.recorded()[1].header("authorization"),
        Some("Bearer demo-token")
    );

    // JSON report and --report-file (stdout stays pure JSON).
    let report_file = workspace.dir.join("reports/acceptance.json");
    let extra = [
        "--report",
        "json",
        "--report-file",
        report_file.to_str().unwrap(),
    ];
    let output = run_cli(&run_args(&workspace.dir, "Demo API", "Dev", &extra));
    let stdout = stdout_text(&output);
    assert_eq!(
        exit_code(&output),
        0,
        "stdout:\n{stdout}\nstderr:\n{}",
        stderr_text(&output)
    );
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["exit_reason"], "全部通过");
    assert_eq!(value["summary"]["total"], 2);
    assert_eq!(value["summary"]["passed"], 2);
    assert_eq!(value["summary"]["assertions_total"], 2);
    assert_eq!(value["summary"]["assertions_passed"], 2);
    assert_eq!(value["collection_name"], "Demo API");
    assert_eq!(value["environment_name"], "Dev");
    assert_eq!(value["requests"][0]["path"], "Demo API / Login");
    assert_eq!(value["requests"][0]["status"], "passed");
    assert_eq!(value["requests"][0]["http_status"], 200);
    assert_eq!(value["requests"][1]["path"], "Demo API / Me");
    assert_eq!(value["requests"][1]["status"], "passed");
    let assertions = value["requests"][1]["assertions"]
        .as_array()
        .expect("assertions array");
    assert_eq!(assertions.len(), 2);
    assert_eq!(assertions[0]["name"], "status 200");
    assert_eq!(assertions[0]["passed"], true);
    assert_eq!(assertions[1]["name"], "id matches expected");
    assert_eq!(assertions[1]["passed"], true);
    assert!(value["requests"][1].get("response").is_none());
    let report_file_text = fs::read_to_string(&report_file).expect("report file written");
    assert_eq!(report_file_text, stdout, "report file should match stdout");

    // Two runs recorded four sanitized history entries; response tokens never
    // reach the history files and environment files keep the empty token.
    let history = history_files(&workspace.dir);
    assert_eq!(history.len(), 4, "history files: {history:?}");
    assert!(scan_dir_for(&workspace.dir.join("history"), "demo-token").is_empty());
    let reopened = Workspace::open(&workspace.dir).unwrap();
    let env = reopened.environment_by_name("Dev").unwrap();
    assert_eq!(env.variables[1].value, "");

    // Collection/environment can also be resolved by UUID.
    let collection_id = reopened
        .collection_by_name("Demo API")
        .unwrap()
        .id
        .to_string();
    let env_id = reopened.environment_by_name("Dev").unwrap().id.to_string();
    let output = run_cli(&run_args(
        &workspace.dir,
        &collection_id,
        &env_id,
        &["--report", "text"],
    ));
    assert_eq!(exit_code(&output), 0, "{}", stderr_text(&output));
}

#[test]
fn cli_wrong_id_exits_1_and_only_id_assertion_fails() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_collection(demo_collection(8))
        .unwrap();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 1, "stderr:\n{}", stderr_text(&output));
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 1);
    assert_eq!(value["exit_reason"], "断言失败");
    assert_eq!(value["summary"]["passed"], 1);
    assert_eq!(value["summary"]["failed"], 1);
    assert_eq!(value["summary"]["assertions_total"], 2);
    assert_eq!(value["summary"]["assertions_passed"], 1);
    assert_eq!(value["summary"]["assertions_failed"], 1);
    assert_eq!(value["requests"][0]["status"], "passed");
    assert_eq!(value["requests"][1]["status"], "failed");
    assert_eq!(value["requests"][1]["http_status"], 200);
    let assertions = value["requests"][1]["assertions"].as_array().unwrap();
    assert_eq!(assertions[0]["name"], "status 200");
    assert_eq!(assertions[0]["passed"], true);
    assert_eq!(assertions[1]["name"], "id matches expected");
    assert_eq!(assertions[1]["passed"], false);
    assert_eq!(assertions[1]["expected"], 8);
    assert_eq!(assertions[1]["actual"], 7);
    assert!(assertions[1]["diff"]
        .as_str()
        .unwrap_or("")
        .contains("expected"));
    assert_eq!(server.recorded().len(), 2);

    // Text report locates the failing assertion and its values.
    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "text"],
    ));
    let stdout = stdout_text(&output);
    assert_eq!(exit_code(&output), 1);
    assert!(stdout.contains("[失败] id matches expected"), "{stdout}");
    assert!(stdout.contains("期望: 8"), "{stdout}");
    assert!(stdout.contains("实际: 7"), "{stdout}");
    assert!(stdout.contains("[通过] status 200"), "{stdout}");
    assert!(stdout.contains("退出码: 1（断言失败）"), "{stdout}");
}

#[test]
fn cli_unsupported_login_pre_script_exits_2_without_sending_login() {
    let server = StdServer::start();
    let mut collection = demo_collection(7);
    if let Item::Request(login) = &mut collection.items[0] {
        login.scripts.set_pre_request("pm.unsupportedExample();");
    }
    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 2, "stderr:\n{}", stderr_text(&output));
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 2);
    assert_eq!(value["exit_reason"], "脚本异常或不兼容");
    assert_eq!(value["summary"]["requests_sent"], 0);
    let first = &value["requests"][0];
    assert_eq!(first["path"], "Demo API / Login");
    assert_eq!(first["status"], "failed");
    assert_eq!(first["request_sent"], false);
    let errors = first["script_errors"].as_array().expect("script errors");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["kind"], "unsupported");
    assert_eq!(errors[0]["stage"], "pre-request");
    assert_eq!(errors[0]["call"], "pm.unsupportedExample");
    assert!(errors[0]["message"]
        .as_str()
        .unwrap_or("")
        .contains("pm.unsupportedExample"));

    // Server must not have received the login request (or anything else).
    assert!(server.recorded().is_empty(), "{:?}", server.recorded());

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "text"],
    ));
    let stdout = stdout_text(&output);
    assert_eq!(exit_code(&output), 2);
    assert!(stdout.contains("Demo API / Login"), "{stdout}");
    assert!(stdout.contains("pre-request"), "{stdout}");
    assert!(stdout.contains("pm.unsupportedExample"), "{stdout}");
    assert!(stdout.contains("退出码: 2"), "{stdout}");
    assert!(server.recorded().is_empty());
}

#[test]
fn cli_missing_variable_exits_5_and_blocks_send() {
    let server = StdServer::start();
    let mut collection = Collection::new("Missing CLI");
    let mut request = Request::new("Needs", HttpMethod::Get, "{{baseUrl}}/echo");
    request
        .headers
        .push(Param::new("X-Need", "{{missingToken}}"));
    collection.items.push(Item::Request(request));
    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Missing CLI",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 5, "stderr:\n{}", stderr_text(&output));
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 5);
    assert_eq!(value["exit_reason"], "缺少必需变量或前置校验未通过");
    let first = &value["requests"][0];
    assert_eq!(first["status"], "failed");
    assert_eq!(first["request_sent"], false);
    assert_eq!(first["error"]["kind"], "missing_variable");
    let message = first["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("missingToken"), "{message}");
    assert!(message.contains("请求头"), "{message}");
    assert!(message.contains("headers[0].value"), "{message}");
    assert!(server.recorded().is_empty());

    let output = run_cli(&run_args(
        &workspace.dir,
        "Missing CLI",
        "Dev",
        &["--report", "text"],
    ));
    let stdout = stdout_text(&output);
    assert_eq!(exit_code(&output), 5);
    assert!(stdout.contains("missingToken"), "{stdout}");
    assert!(stdout.contains("退出码: 5"), "{stdout}");
    assert!(server.recorded().is_empty());
}

#[test]
fn cli_invalid_inputs_exit_4_and_help_version_work() {
    // --help / --version
    let output = run_cli(&["--help".to_string()]);
    assert_eq!(exit_code(&output), 0);
    let help = stdout_text(&output);
    assert!(help.contains("kitepost run --workspace <dir>"), "{help}");
    assert!(help.contains("--secret <NAME=VALUE>"), "{help}");
    assert!(help.contains("退出码:"), "{help}");
    let output = run_cli(&["--version".to_string()]);
    assert_eq!(exit_code(&output), 0);
    assert_eq!(
        stdout_text(&output).trim(),
        concat!("kitepost ", env!("CARGO_PKG_VERSION"))
    );

    // No subcommand / unknown subcommand / unknown option.
    let output = run_cli(&[]);
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("缺少子命令"));
    let output = run_cli(&["frobnicate".to_string()]);
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("未知子命令"));

    // Workspace path is a file, not a directory.
    let temp_root = std::env::temp_dir().join(format!(
        "kitepost-cli-badws-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&temp_root).unwrap();
    let file_path = temp_root.join("not-a-dir.txt");
    fs::write(&file_path, "x").unwrap();
    let args = vec![
        "run".to_string(),
        "--workspace".to_string(),
        file_path.display().to_string(),
        "--collection".to_string(),
        "X".to_string(),
        "--environment".to_string(),
        "Y".to_string(),
    ];
    let output = run_cli(&args);
    assert_eq!(exit_code(&output), 4, "stderr:\n{}", stderr_text(&output));
    assert!(stderr_text(&output).contains("错误"));
    let _ = fs::remove_dir_all(&temp_root);

    // Valid workspace with unknown collection / environment / folder / report
    // format / secret format / missing required option.
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_collection(demo_collection(7))
        .unwrap();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    let output = run_cli(&run_args(&workspace.dir, "No Such Collection", "Dev", &[]));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("集合不存在"));

    let output = run_cli(&run_args(&workspace.dir, "Demo API", "No Such Env", &[]));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("环境不存在"));

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--folder", "No/Such"],
    ));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("文件夹不存在"));

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "xml"],
    ));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("不支持的报告格式"));

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--secret", "NO_EQUALS_SIGN"],
    ));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("NAME=VALUE"));

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--secret", "=empty-name"],
    ));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("secret 名称不能为空"));

    let output = run_cli(&run_args(&workspace.dir, "Demo API", "Dev", &["--unknown"]));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("未知选项"));

    // Missing --environment.
    let args = vec![
        "run".to_string(),
        "--workspace".to_string(),
        workspace.dir.display().to_string(),
        "--collection".to_string(),
        "Demo API".to_string(),
    ];
    let output = run_cli(&args);
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("--environment"));

    // No request reached the server for any invalid invocation.
    assert!(server.recorded().is_empty());
}

#[test]
fn cli_connection_failure_exits_3() {
    // Bind and drop a loopback listener to obtain a port that refuses
    // connections.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let refused_addr = listener.local_addr().unwrap();
    drop(listener);

    let mut collection = Collection::new("Refused");
    collection.items.push(Item::Request(Request::new(
        "Connect",
        HttpMethod::Get,
        format!("http://{refused_addr}/echo"),
    )));
    let environment = Environment::new("Dev");
    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Refused",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(
        exit_code(&output),
        3,
        "stdout:\n{}\nstderr:\n{}",
        stdout_text(&output),
        stderr_text(&output)
    );
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 3);
    assert_eq!(value["exit_reason"], "请求发送失败或运行被取消");
    let first = &value["requests"][0];
    assert_eq!(first["status"], "failed");
    assert_eq!(first["request_sent"], true);
    let error = &first["error"];
    assert_eq!(error["kind"], "http");
    assert_eq!(error["details"]["category"], "connection");
    // History still records the sanitized attempt but no response body.
    assert_eq!(history_files(&workspace.dir).len(), 1);
}

#[test]
fn cli_folder_filter_runs_only_selected_subtree() {
    let server = StdServer::start();
    let mut collection = Collection::new("Folder CLI");
    collection.items.push(Item::Request(Request::new(
        "RootReq",
        HttpMethod::Get,
        "{{baseUrl}}/echo?which=root",
    )));
    let mut folder = kitepost_core::model::Folder::new("Group");
    folder.items.push(Item::Request(Request::new(
        "GroupReq",
        HttpMethod::Post,
        "{{baseUrl}}/echo?which=group",
    )));
    collection.items.push(Item::Folder(folder));
    collection.items.push(Item::Request(Request::new(
        "OtherReq",
        HttpMethod::Get,
        "{{baseUrl}}/echo?which=other",
    )));
    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Folder CLI",
        "Dev",
        &["--folder", "Group", "--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["summary"]["total"], 1);
    assert_eq!(value["summary"]["passed"], 1);
    assert_eq!(
        value["requests"][0]["path"],
        "Folder CLI / Group / GroupReq"
    );
    assert_eq!(value["requests"][0]["status"], "passed");
    assert_eq!(value["requests"][0]["method"], "POST");
    assert_eq!(value["folder"], "Group");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/echo");
}

#[test]
fn cli_script_written_secret_with_braces_is_redacted_in_report() {
    // Regression: a secret value that merely contains braces (for example
    // `sec{{ret}}val-UNIQUE-991`, written into a secret-flagged variable by a
    // response script) must still be registered with the redactor. It is a
    // literal secret, not a pure `{{variable}}` reference.
    let server = StdServer::start();
    let secret_value = "sec{{ret}}val-UNIQUE-991";
    let mut collection = Collection::new("Brace Secret");
    let mut request = Request::new("Brace", HttpMethod::Get, "{{baseUrl}}/brace-token");
    request.scripts.push_post_response(
        "pm.environment.set('token', pm.response.json().token);\npm.test('brace secret mismatch', function () { pm.expect(pm.environment.get('token')).to.eql('expected-other'); });",
    );
    collection.items.push(Item::Request(request));

    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    environment
        .variables
        .push(Variable::new("token", "").secret());

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Brace Secret",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 1, "stderr:\n{}", stderr_text(&output));
    let stdout = stdout_text(&output);
    let stderr = stderr_text(&output);
    assert!(
        !stdout.contains(secret_value),
        "report leaked brace secret:\n{stdout}"
    );
    assert!(
        !stderr.contains(secret_value),
        "stderr leaked brace secret:\n{stderr}"
    );
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 1);
    let assertions = value["requests"][0]["assertions"].as_array().unwrap();
    assert_eq!(assertions.len(), 1);
    assert_eq!(assertions[0]["passed"], false);
    assert_eq!(assertions[0]["actual"], kitepost_core::REDACTED_PLACEHOLDER);
    for field in ["message", "diff"] {
        if let Some(text) = assertions[0][field].as_str() {
            assert!(!text.contains(secret_value), "{field} leaked: {text}");
        }
    }
    assert!(
        stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );
    assert!(scan_dir_for(&workspace.dir.join("history"), secret_value).is_empty());

    // Text report is redacted as well.
    let output = run_cli(&run_args(
        &workspace.dir,
        "Brace Secret",
        "Dev",
        &["--report", "text"],
    ));
    let stdout = stdout_text(&output);
    assert_eq!(exit_code(&output), 1);
    assert!(
        !stdout.contains(secret_value),
        "text report leaked:\n{stdout}"
    );
    assert!(
        stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );
}

#[test]
fn cli_secret_variable_with_template_reference_keeps_history_references() {
    // Regression: a secret-flagged variable whose value is itself a pure
    // `{{token}}` reference (supported by the model/export) must not register
    // the literal reference as a secret, otherwise other requests' URL/header/
    // body references get replaced by the redaction placeholder in history.
    let server = StdServer::start();
    let mut collection = Collection::new("Ref Secret");
    let mut request = Request::new(
        "RefReq",
        HttpMethod::Get,
        "{{baseUrl}}/echo?access_token={{token}}",
    );
    request
        .headers
        .push(Param::new("Authorization", "Bearer {{token}}"));
    request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"token":"{{token}}"}"#.to_string(),
    };
    collection.items.push(Item::Request(request));

    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    environment.variables.push(Variable::new("token", "abc"));
    environment
        .variables
        .push(Variable::new("ref", "{{token}}").secret());

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Ref Secret",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let stdout = stdout_text(&output);
    assert!(
        !stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["summary"]["passed"], 1);

    // The actual request still resolved `{{token}}` to its value.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].header("authorization"), Some("Bearer abc"));
    assert_eq!(recorded[0].body, r#"{"token":"abc"}"#);

    // History keeps the URL/header/body references intact.
    let history = history_files(&workspace.dir);
    assert_eq!(history.len(), 1);
    let text = fs::read_to_string(&history[0]).unwrap();
    assert!(text.contains("{{token}}"), "history lost reference: {text}");
    assert!(
        !text.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "history was wrongly redacted: {text}"
    );
    let entry: Value = serde_json::from_str(&text).unwrap();
    let request = &entry["request"];
    assert!(
        request["url"]
            .as_str()
            .unwrap()
            .contains("access_token={{token}}"),
        "url: {}",
        request["url"]
    );
    let headers = request["headers"].as_array().unwrap();
    assert_eq!(headers[0]["value"], "Bearer {{token}}");
    assert_eq!(request["body"]["text"], r#"{"token":"{{token}}"}"#);

    // The secret-flagged reference variable itself stays in the environment.
    let reopened = Workspace::open(&workspace.dir).unwrap();
    let env = reopened.environment_by_name("Dev").unwrap();
    let ref_var = env
        .variables
        .iter()
        .find(|variable| variable.key == "ref")
        .expect("ref variable");
    assert!(ref_var.secret);
    assert_eq!(ref_var.value, "{{token}}");
}

#[test]
fn cli_runtime_secret_is_injected_and_redacted_everywhere() {
    let server = StdServer::start();
    let old_secret = "old-placeholder-secret-000";
    let injected_secret = "runtime-injected-secret-XYZ";

    let mut collection = Collection::new("Secure API");
    let mut request = Request::new("Secure", HttpMethod::Get, "{{baseUrl}}/secure");
    request.headers.push(Param::new("X-Api-Key", "{{apiKey}}"));
    request.scripts.push_post_response(
        "pm.test('status 200', function () { pm.response.to.have.status(200); });\npm.test('secret mismatch', function () { pm.expect(pm.environment.get('apiKey')).to.eql('expected-other'); });",
    );
    collection.items.push(Item::Request(request));

    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    environment
        .variables
        .push(Variable::new("apiKey", old_secret).secret());

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    // Secret file supplies a default; --secret later overrides it. Both
    // values must be redacted from every output channel.
    let secret_file = workspace.dir.join("secrets.env");
    fs::write(&secret_file, "# comment\napiKey=file-secret-value-999\n").unwrap();
    let report_file = workspace.dir.join("secure-report.json");
    let output = run_cli(&run_args(
        &workspace.dir,
        "Secure API",
        "Dev",
        &[
            "--secret-file",
            secret_file.to_str().unwrap(),
            "--secret",
            &format!("apiKey={injected_secret}"),
            "--report",
            "json",
            "--report-file",
            report_file.to_str().unwrap(),
        ],
    ));
    assert_eq!(
        exit_code(&output),
        1,
        "stdout:\n{}\nstderr:\n{}",
        stdout_text(&output),
        stderr_text(&output)
    );

    // The runtime-injected secret (not the file default or placeholder) was
    // actually sent to the server and accepted.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/secure");
    assert_eq!(recorded[0].header("x-api-key"), Some(injected_secret));

    // Report JSON: first assertion passes (HTTP 200), second fails and its
    // actual secret value is replaced with the shared placeholder.
    let stdout = stdout_text(&output);
    let stderr = stderr_text(&output);
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 1);
    let assertions = value["requests"][0]["assertions"].as_array().unwrap();
    assert_eq!(assertions.len(), 2);
    assert_eq!(assertions[0]["passed"], true);
    assert_eq!(assertions[1]["passed"], false);
    assert_eq!(assertions[1]["actual"], kitepost_core::REDACTED_PLACEHOLDER);
    for forbidden in [injected_secret, old_secret, "file-secret-value-999"] {
        assert!(
            !stdout.contains(forbidden),
            "stdout leaked {forbidden}:\n{stdout}"
        );
        assert!(
            !stderr.contains(forbidden),
            "stderr leaked {forbidden}:\n{stderr}"
        );
        let report_text = fs::read_to_string(&report_file).unwrap();
        assert!(
            !report_text.contains(forbidden),
            "report file leaked {forbidden}"
        );
        assert!(
            scan_dir_for(&workspace.dir.join("history"), forbidden).is_empty(),
            "history leaked {forbidden}"
        );
    }
    assert!(
        stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );

    // History was written for the sent request (one sanitized file) and the
    // persisted environment still has its original placeholder value.
    assert_eq!(history_files(&workspace.dir).len(), 1);
    let reopened = Workspace::open(&workspace.dir).unwrap();
    let persisted_env = reopened.environment_by_name("Dev").unwrap();
    assert_eq!(persisted_env.variables[1].value, old_secret);

    // Text output is also redacted.
    server.reset();
    let output = run_cli(&run_args(
        &workspace.dir,
        "Secure API",
        "Dev",
        &[
            "--secret",
            &format!("apiKey={injected_secret}"),
            "--report",
            "text",
        ],
    ));
    let stdout = stdout_text(&output);
    assert_eq!(exit_code(&output), 1);
    assert!(!stdout.contains(injected_secret), "{stdout}");
    assert!(!stdout.contains(old_secret), "{stdout}");
    assert!(
        stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );
    assert_eq!(
        server.recorded()[0].header("x-api-key"),
        Some(injected_secret)
    );

    // JSON secret files are accepted as well.
    let json_secret_file = workspace.dir.join("secrets.json");
    fs::write(
        &json_secret_file,
        json!({ "apiKey": injected_secret }).to_string(),
    )
    .unwrap();
    server.reset();
    let output = run_cli(&run_args(
        &workspace.dir,
        "Secure API",
        "Dev",
        &[
            "--secret-file",
            json_secret_file.to_str().unwrap(),
            "--report",
            "json",
        ],
    ));
    assert_eq!(exit_code(&output), 1);
    assert!(!stdout_text(&output).contains(injected_secret));
    assert_eq!(
        server.recorded()[0].header("x-api-key"),
        Some(injected_secret)
    );

    // Malformed secret file fails input validation with exit code 4.
    let bad_secret_file = workspace.dir.join("bad-secrets.env");
    fs::write(&bad_secret_file, "this-line-has-no-equals\n").unwrap();
    let output = run_cli(&run_args(
        &workspace.dir,
        "Secure API",
        "Dev",
        &["--secret-file", bad_secret_file.to_str().unwrap()],
    ));
    assert_eq!(exit_code(&output), 4);
    assert!(stderr_text(&output).contains("NAME=VALUE"));
}

#[test]
fn cli_auth_template_reference_is_not_redacted_in_history_or_report() {
    // Regression: an unresolved auth field like Bearer {{token}} must never be
    // registered as a secret literal, otherwise `{{token}}` references in
    // other requests' headers/body/query/URLs get replaced by the redaction
    // placeholder when history is written.
    let server = StdServer::start();
    let mut collection = Collection::new("T5Check");
    let mut auth_request = Request::new("AuthReq", HttpMethod::Get, "{{baseUrl}}/echo");
    auth_request.auth = Auth::Bearer {
        token: "{{token}}".to_string(),
    };
    let mut header_request = Request::new("HeaderReq", HttpMethod::Get, "{{baseUrl}}/echo");
    header_request
        .headers
        .push(Param::new("Authorization", "Bearer {{token}}"));
    header_request
        .query
        .push(Param::new("access_token", "{{token}}"));
    header_request.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"token":"{{token}}"}"#.to_string(),
    };
    collection.items.push(Item::Request(auth_request));
    collection.items.push(Item::Request(header_request));

    let mut environment = Environment::new("Dev");
    environment
        .variables
        .push(Variable::new("baseUrl", server.base_url()));
    // token is not marked secret and resolves to a literal value.
    environment.variables.push(Variable::new("token", "abc"));

    let mut workspace = new_workspace();
    workspace.workspace.save_collection(collection).unwrap();
    workspace.workspace.save_environment(environment).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "T5Check",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let stdout = stdout_text(&output);
    assert!(
        !stdout.contains(kitepost_core::REDACTED_PLACEHOLDER),
        "{stdout}"
    );
    let value = parse_json_stdout(&output);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["summary"]["passed"], 2);

    // Both requests sent the resolved credential to the echo server.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0].header("authorization"), Some("Bearer abc"));
    assert_eq!(recorded[1].header("authorization"), Some("Bearer abc"));
    assert_eq!(recorded[1].body, r#"{"token":"abc"}"#);

    // History snapshots must keep the variable reference intact for both the
    // auth field and a plain non-secret header.
    let history = history_files(&workspace.dir);
    assert_eq!(history.len(), 2, "{history:?}");
    let mut found_auth = false;
    let mut found_header = false;
    for path in &history {
        let text = fs::read_to_string(path).unwrap();
        assert!(
            text.contains("{{token}}"),
            "history lost template reference in {}: {text}",
            path.display()
        );
        assert!(
            !text.contains(kitepost_core::REDACTED_PLACEHOLDER),
            "history was wrongly redacted in {}: {text}",
            path.display()
        );
        let entry: Value = serde_json::from_str(&text).unwrap();
        match entry["request"]["name"].as_str().unwrap() {
            "AuthReq" => {
                assert_eq!(entry["request"]["auth"]["type"], "bearer");
                assert_eq!(entry["request"]["auth"]["token"], "{{token}}");
                found_auth = true;
            }
            "HeaderReq" => {
                let headers = entry["request"]["headers"].as_array().unwrap();
                let authorization = headers
                    .iter()
                    .find(|header| header["key"] == "Authorization")
                    .expect("Authorization header in history");
                assert_eq!(authorization["value"], "Bearer {{token}}");
                let query = entry["request"]["query"].as_array().unwrap();
                assert_eq!(query[0]["value"], "{{token}}");
                assert_eq!(entry["request"]["body"]["text"], r#"{"token":"{{token}}"}"#);
                found_header = true;
            }
            other => panic!("unexpected history request name: {other}"),
        }
    }
    assert!(found_auth && found_header);
}

#[test]
fn core_and_cli_agree_on_same_input_and_wrong_id_only_fails_id_assertion() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_collection(demo_collection(7))
        .unwrap();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    let run_core = |dir: &Path| {
        let ws = Workspace::open(dir).unwrap();
        let collection = ws.collection_by_name("Demo API").unwrap().clone();
        let environment = ws.environment_by_name("Dev").unwrap().clone();
        let plan = plan_run(&collection, None, Some(&environment), RunConfig::default()).unwrap();
        run_batch_blocking(&plan).expect("core run")
    };

    // --- Passing case ---
    let core_report = run_core(&workspace.dir);
    assert_eq!(classify_exit(&core_report).as_i32(), 0);
    assert_eq!(core_report.summary.total, 2);
    assert_eq!(core_report.summary.passed, 2);
    assert_eq!(core_report.summary.assertions_passed, 2);
    let core_assertions: Vec<(String, bool)> = core_report.requests[1]
        .assertions
        .iter()
        .map(|assertion| (assertion.name.clone(), assertion.passed))
        .collect();
    let core_statuses: Vec<(String, String, Option<u16>)> = core_report
        .requests
        .iter()
        .map(|request| {
            (
                request.path.clone(),
                request.status.as_str().to_string(),
                request.http_status,
            )
        })
        .collect();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let cli_value = parse_json_stdout(&output);
    let cli_assertions: Vec<(String, bool)> = cli_value["requests"][1]["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|assertion| {
            (
                assertion["name"].as_str().unwrap().to_string(),
                assertion["passed"].as_bool().unwrap(),
            )
        })
        .collect();
    let cli_statuses: Vec<(String, String, Option<u16>)> = cli_value["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|request| {
            (
                request["path"].as_str().unwrap().to_string(),
                request["status"].as_str().unwrap().to_string(),
                request["http_status"].as_u64().map(|code| code as u16),
            )
        })
        .collect();
    assert_eq!(core_assertions, cli_assertions);
    assert_eq!(core_statuses, cli_statuses);
    assert_eq!(cli_value["summary"]["assertions_total"], 2);
    assert_eq!(cli_value["summary"]["assertions_passed"], 2);

    // --- Wrong expected ID: only the ID assertion fails in both core and CLI ---
    let mut updated = workspace
        .workspace
        .collection_by_name("Demo API")
        .unwrap()
        .clone();
    set_me_expected_id(&mut updated, 8);
    workspace.workspace.save_collection(updated).unwrap();
    let core_report = run_core(&workspace.dir);
    assert_eq!(classify_exit(&core_report).as_i32(), 1);
    assert_eq!(core_report.requests[0].status.as_str(), "passed");
    assert_eq!(core_report.requests[1].status.as_str(), "failed");
    let core_flags: Vec<(String, bool)> = core_report.requests[1]
        .assertions
        .iter()
        .map(|assertion| (assertion.name.clone(), assertion.passed))
        .collect();
    assert_eq!(
        core_flags,
        vec![
            ("status 200".to_string(), true),
            ("id matches expected".to_string(), false)
        ]
    );
    let core_id_failure = &core_report.requests[1].assertions[1];
    assert_eq!(core_id_failure.expected, Some(json!(8)));
    assert_eq!(core_id_failure.actual, Some(json!(7)));

    let output = run_cli(&run_args(
        &workspace.dir,
        "Demo API",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 1, "stderr:\n{}", stderr_text(&output));
    let cli_value = parse_json_stdout(&output);
    assert_eq!(cli_value["exit_code"], 1);
    let cli_flags: Vec<(String, bool)> = cli_value["requests"][1]["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|assertion| {
            (
                assertion["name"].as_str().unwrap().to_string(),
                assertion["passed"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(cli_flags, core_flags);
    assert_eq!(cli_value["requests"][0]["status"], "passed");
    assert_eq!(cli_value["requests"][1]["status"], "failed");
    assert_eq!(
        cli_value["requests"][1]["assertions"][1]["expected"],
        json!(8)
    );
    assert_eq!(
        cli_value["requests"][1]["assertions"][1]["actual"],
        json!(7)
    );
    assert_eq!(cli_value["summary"]["assertions_passed"], 1);
    assert_eq!(cli_value["summary"]["assertions_failed"], 1);

    // Each of the four runs sent the login and /me pair.
    assert_eq!(server.recorded().len(), 8);
    let login_count = server
        .recorded()
        .iter()
        .filter(|request| request.path == "/login")
        .count();
    assert_eq!(login_count, 4);
}

// ---------------------------------------------------------------------------
// Minimal loopback HTTP forward proxy for CLI --proxy / workspace proxy tests
// ---------------------------------------------------------------------------

struct StdProxyServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<JoinHandle<()>>,
}

impl StdProxyServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy loopback");
        listener
            .set_nonblocking(true)
            .expect("nonblocking proxy listener");
        let addr = listener.local_addr().expect("proxy local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown_task = shutdown.clone();
        let requests_task = requests.clone();
        let handle = thread::spawn(move || {
            while !shutdown_task.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => handle_proxy_connection(stream, &requests_task),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            shutdown,
            requests,
            handle: Some(handle),
        }
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for StdProxyServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_proxy_connection(mut stream: TcpStream, requests: &Arc<Mutex<Vec<RecordedRequest>>>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(position) = find_subslice(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(_) => return,
        }
        if buffer.len() > 256 * 1024 {
            return;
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
    requests.lock().unwrap().push(RecordedRequest {
        method,
        path: target,
        headers,
        body: String::new(),
    });
    let body = json!({"proxied": true}).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

// ---------------------------------------------------------------------------
// T2: CLI transport settings, Cookie settings & --insecure/--no-follow-redirects/--proxy
// ---------------------------------------------------------------------------

#[test]
fn cli_reads_workspace_redirect_settings_and_no_follow_redirects_override() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    // Collection expecting 200 after following redirect.
    let mut follow_col = Collection::new("Redirect Follow");
    let mut req_follow = Request::new("Redirect", HttpMethod::Get, "{{baseUrl}}/redirect");
    req_follow.scripts.push_post_response(
        "pm.test('followed to 200', () => pm.expect(pm.response.code).to.eql(200));",
    );
    follow_col.items.push(Item::Request(req_follow));
    workspace.workspace.save_collection(follow_col).unwrap();

    // Collection expecting raw 302 when redirects are disabled.
    let mut no_follow_col = Collection::new("Redirect Stop");
    let mut req_stop = Request::new("Redirect", HttpMethod::Get, "{{baseUrl}}/redirect");
    req_stop.scripts.push_post_response(
        "pm.test('stopped at 302', () => pm.expect(pm.response.code).to.eql(302));",
    );
    no_follow_col.items.push(Item::Request(req_stop));
    workspace.workspace.save_collection(no_follow_col).unwrap();

    // 1. Default workspace follows redirects -> 200 -> exit 0.
    let output = run_cli(&run_args(
        &workspace.dir,
        "Redirect Follow",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["exit_code"], 0);
    assert_eq!(json["requests"][0]["http_status"], 200);

    // 2. CLI --no-follow-redirects overrides default -> 302 -> exit 0.
    let output = run_cli(&run_args(
        &workspace.dir,
        "Redirect Stop",
        "Dev",
        &["--no-follow-redirects", "--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["exit_code"], 0);
    assert_eq!(json["requests"][0]["http_status"], 302);

    // 3. Workspace settings.follow_redirects = false applies without CLI flag.
    let mut settings = workspace.workspace.settings().clone();
    settings.follow_redirects = Some(false);
    workspace.workspace.save_settings(settings).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Redirect Stop",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["requests"][0]["http_status"], 302);
}

#[test]
fn cli_reads_workspace_cookie_settings_persists_when_opted_in_and_redacts() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    workspace
        .workspace
        .save_environment(demo_environment(&server.base_url()))
        .unwrap();

    let mut session_col = Collection::new("Cookie Flow");
    let login = Request::new("Cookie Login", HttpMethod::Post, "{{baseUrl}}/cookie-login");
    let mut check = Request::new("Cookie Me", HttpMethod::Get, "{{baseUrl}}/cookie-me");
    check.scripts.push_post_response(
        "pm.test('cookie auth 200', () => pm.expect(pm.response.code).to.eql(200));",
    );
    session_col.items.push(Item::Request(login));
    session_col.items.push(Item::Request(check.clone()));
    workspace.workspace.save_collection(session_col).unwrap();

    let mut check_only = Collection::new("Cookie Check Only");
    check_only.items.push(Item::Request(check));
    workspace.workspace.save_collection(check_only).unwrap();

    // 1. Default workspace propagates session cookies within the batch run,
    //    does NOT persist cookies.json, and never leaks cookie values.
    let output = run_cli(&run_args(
        &workspace.dir,
        "Cookie Flow",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    assert!(!workspace.dir.join("cookies.json").exists());
    let stdout = stdout_text(&output);
    assert!(
        !stdout.contains("CLI_COOKIE_SECRET_42"),
        "cookie leaked in JSON report:\n{stdout}"
    );
    for entry in fs::read_dir(workspace.dir.join("history")).unwrap() {
        let content = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(
            !content.contains("CLI_COOKIE_SECRET_42"),
            "cookie leaked in history:\n{content}"
        );
    }

    // 2. Disabling auto_send_cookies in workspace settings stops cookie forwarding -> 401 -> exit 1.
    let mut settings = Settings::default();
    settings.auto_send_cookies = Some(false);
    workspace.workspace.save_settings(settings).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Cookie Flow",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 1, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["requests"][1]["http_status"], 401);

    // 3. Enabling persist_cookies writes cookies.json and seeds subsequent CLI runs.
    let mut persist_settings = Settings::default();
    persist_settings.auto_send_cookies = Some(true);
    persist_settings.auto_store_cookies = Some(true);
    persist_settings.persist_cookies = Some(true);
    workspace.workspace.save_settings(persist_settings).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Cookie Flow",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    assert!(workspace.dir.join("cookies.json").exists());

    let followup = run_cli(&run_args(
        &workspace.dir,
        "Cookie Check Only",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(
        exit_code(&followup),
        0,
        "stderr:\n{}",
        stderr_text(&followup)
    );
    let json = parse_json_stdout(&followup);
    assert_eq!(json["requests"][0]["http_status"], 200);
}

#[test]
fn cli_proxy_override_workspace_proxy_and_password_redaction() {
    let proxy = StdProxyServer::start();
    let mut workspace = new_workspace();

    // Use a non-loopback hostname so reqwest routes HTTP through the proxy
    // (loopback 127.0.0.1 is still routed by Proxy::all, and using an explicit
    // dummy hostname guarantees zero accidental direct delivery).
    let mut env = Environment::new("Dev");
    env.variables
        .push(Variable::new("baseUrl", "http://example.invalid"));
    workspace.workspace.save_environment(env).unwrap();

    let mut col = Collection::new("Proxy Test");
    let mut req = Request::new("Via Proxy", HttpMethod::Get, "{{baseUrl}}/via-proxy");
    req.scripts.push_post_response(
        "pm.test('proxied ok', () => pm.expect(pm.response.json().proxied).to.eql(true));",
    );
    col.items.push(Item::Request(req));
    workspace.workspace.save_collection(col).unwrap();

    // 1. CLI --proxy with inline credentials routes through proxy & redacts password everywhere.
    let proxy_url = format!("http://proxyuser:CLI_PROXY_SECRET_777@{}", proxy.addr);
    let output = run_cli(&run_args(
        &workspace.dir,
        "Proxy Test",
        "Dev",
        &["--proxy", &proxy_url, "--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let recorded = proxy.recorded();
    assert_eq!(recorded.len(), 1);
    assert!(
        recorded[0].header("proxy-authorization").is_some(),
        "expected Proxy-Authorization header: {:?}",
        recorded[0].headers
    );
    let stdout = stdout_text(&output);
    let stderr = stderr_text(&output);
    assert!(
        !stdout.contains("CLI_PROXY_SECRET_777"),
        "stdout:\n{stdout}"
    );
    assert!(
        !stderr.contains("CLI_PROXY_SECRET_777"),
        "stderr:\n{stderr}"
    );
    for entry in fs::read_dir(workspace.dir.join("history")).unwrap() {
        let content = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(
            !content.contains("CLI_PROXY_SECRET_777"),
            "proxy password leaked in history:\n{content}"
        );
    }

    // 2. Workspace settings.proxy applies when --proxy flag is omitted.
    let mut settings = Settings::default();
    settings.proxy = Some(ProxyConfig {
        mode: ProxyMode::Custom,
        url: Some(format!("http://{}", proxy.addr)),
        username: Some("wsuser".to_string()),
        password: Some("WS_PROXY_SECRET_555".to_string()),
        no_proxy: None,
    });
    workspace.workspace.save_settings(settings).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "Proxy Test",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    assert_eq!(proxy.recorded().len(), 2);
    assert!(!stdout_text(&output).contains("WS_PROXY_SECRET_555"));

    // 3. Invalid --proxy URL exits with code 4 (InputInvalid) and redacts embedded password.
    let bad = run_cli(&run_args(
        &workspace.dir,
        "Proxy Test",
        "Dev",
        &["--proxy", "ftp://user:BAD_PROXY_SECRET_888@127.0.0.1:9999"],
    ));
    assert_eq!(exit_code(&bad), 4, "stderr:\n{}", stderr_text(&bad));
    assert!(
        !stderr_text(&bad).contains("BAD_PROXY_SECRET_888"),
        "stderr leaked bad proxy password:\n{}",
        stderr_text(&bad)
    );
}

#[test]
fn cli_help_documents_transport_overrides() {
    let output = run_cli(&["--help".to_string()]);
    assert_eq!(exit_code(&output), 0);
    let text = stdout_text(&output);
    assert!(text.contains("--insecure"), "{text}");
    assert!(text.contains("--no-follow-redirects"), "{text}");
    assert!(text.contains("--proxy"), "{text}");
}

// ---------------------------------------------------------------------------
// T1: CLI path parameters, built-in dynamic variables & redaction / exit codes
// ---------------------------------------------------------------------------

#[test]
fn cli_supports_path_params_dynamic_variables_and_exit_code_5_on_missing() {
    let server = StdServer::start();
    let mut workspace = new_workspace();
    let mut env = demo_environment(&server.base_url());
    env.variables
        .push(Variable::new("dynSecret", "env-sec-{{$uuid}}").secret());
    workspace.workspace.save_environment(env).unwrap();

    // 1. Valid path params + built-in dynamic variables -> exit 0, encoded path & redacted report.
    let mut ok_col = Collection::new("PathAndDynamic");
    let mut req = Request::new(
        "Fetch User Item",
        HttpMethod::Post,
        "{{baseUrl}}/users/:userId/items/:itemId",
    );
    req.path_params = vec![
        Param::new("userId", "alice/1"),
        Param::new("itemId", "item 2"),
    ];
    req.headers = vec![
        Param::new("X-Request-Id", "{{$uuid}}"),
        Param::new("X-Dynamic-Secret", "hdr-sec-{{$uuid}}").secret(),
        Param::new("X-Env-Dynamic", "{{dynSecret}}"),
    ];
    req.body = RequestBody::Raw {
        content_type: "application/json".to_string(),
        text: r#"{"ts":"{{$timestamp}}","iso":"{{$isoTimestamp}}","n":"{{$randomInt}}"}"#
            .to_string(),
    };
    req.scripts.push_post_response(
        r#"
        pm.test("status 200", () => pm.response.to.have.status(200));
        pm.test("encoded path received", () => {
            const body = pm.response.json();
            pm.expect(body.path).to.eql("/users/alice%2F1/items/item%202");
        });
        "#,
    );
    ok_col.items.push(Item::Request(req));
    workspace.workspace.save_collection(ok_col).unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "PathAndDynamic",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 0, "stderr:\n{}", stderr_text(&output));
    let report_json = parse_json_stdout(&output);
    assert_eq!(report_json["exit_code"], 0);
    assert!(
        report_json["requests"][0].get("timeline").is_none(),
        "CI JSON report must not include timeline"
    );

    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/users/alice%2F1/items/item%202");
    let hdr_uuid = recorded[0]
        .header("x-request-id")
        .expect("x-request-id header");
    assert_eq!(hdr_uuid.len(), 36, "{hdr_uuid}");
    assert!(
        hdr_uuid.bytes().enumerate().all(|(idx, b)| match idx {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            _ => b.is_ascii_hexdigit(),
        }),
        "expected UUID v4 format: {hdr_uuid}"
    );
    let hdr_secret = recorded[0]
        .header("x-dynamic-secret")
        .expect("x-dynamic-secret header");
    let env_secret = recorded[0]
        .header("x-env-dynamic")
        .expect("x-env-dynamic header");
    assert!(hdr_secret.starts_with("hdr-sec-"));
    assert!(env_secret.starts_with("env-sec-"));

    let stdout = stdout_text(&output);
    assert!(!stdout.contains(hdr_secret), "stdout leaked hdr secret");
    assert!(!stdout.contains(env_secret), "stdout leaked env secret");
    for entry in fs::read_dir(workspace.dir.join("history")).unwrap() {
        let content = fs::read_to_string(entry.unwrap().path()).unwrap();
        assert!(!content.contains(hdr_secret), "history leaked hdr secret");
        assert!(!content.contains(env_secret), "history leaked env secret");
        assert!(!content.contains("timeline"));
    }

    // 2. Missing path param -> exit code 5 (MissingVariable / preflight input).
    let mut missing_path_col = Collection::new("MissingPathParam");
    let req_missing_path = Request::new("Missing", HttpMethod::Get, "{{baseUrl}}/users/:userId");
    missing_path_col.items.push(Item::Request(req_missing_path));
    workspace
        .workspace
        .save_collection(missing_path_col)
        .unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "MissingPathParam",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 5, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["exit_code"], 5);
    assert_eq!(json["requests"][0]["error"]["kind"], "input");

    // 3. Unknown built-in dynamic `$` variable -> exit code 5.
    let mut unknown_dyn_col = Collection::new("UnknownDynamicVar");
    let req_unknown = Request::new(
        "UnknownDyn",
        HttpMethod::Get,
        "{{baseUrl}}/echo?id={{$notARealDynamicVar}}",
    );
    unknown_dyn_col.items.push(Item::Request(req_unknown));
    workspace
        .workspace
        .save_collection(unknown_dyn_col)
        .unwrap();

    let output = run_cli(&run_args(
        &workspace.dir,
        "UnknownDynamicVar",
        "Dev",
        &["--report", "json"],
    ));
    assert_eq!(exit_code(&output), 5, "stderr:\n{}", stderr_text(&output));
    let json = parse_json_stdout(&output);
    assert_eq!(json["exit_code"], 5);
    assert_eq!(json["requests"][0]["error"]["kind"], "missing_variable");
}
