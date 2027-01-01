//! Restricted QuickJS scripting runtime and `pm.*` compatibility layer.
//!
//! This module implements the R8 scripting baseline and the R11 script
//! sandbox requirements:
//!
//! * Every script runs in its own worker thread and a fresh QuickJS
//!   runtime/context. Only standard ECMAScript built-ins and the controlled
//!   `pm` object are visible; there is no `require`, process, filesystem,
//!   environment variable, network or host bridge API.
//! * The supported `pm.*` baseline is:
//!   * `pm.variables`, `pm.environment`, `pm.collectionVariables` with
//!     `get(key)`, `set(key, value)` and `unset(key)`.
//!   * `pm.response.code`, `pm.response.json()`, `pm.response.text()` and
//!     `pm.response.headers.get(name)`.
//!   * `pm.test(name, fn)`, `pm.expect(actual).to.eql(expected)` and
//!     `pm.response.to.have.status(status)`.
//! * Unknown `pm.*` members/chain methods raise a structured unsupported error
//!   carrying the full call name (for example `pm.unsupportedExample`).
//! * Execution is bounded by a wall-clock timeout (QuickJS interrupt handler)
//!   and a memory limit. A timed-out script is interrupted and later scripts
//!   can still run normally in the same process.
//!
//! Typical runner usage:
//!
//! ```ignore
//! let mut ctx = ScriptContext::with_response(ScriptResponse::new(200, headers, body));
//! let pre = run_pre_request_scripts(&pre_scripts, &mut ctx, request_path, &config);
//! if !pre.request_should_send {
//!     // do not send the request; report pre.failure
//! }
//! // ... send HTTP request, fill ctx.response ...
//! let post = run_post_response_scripts(&post_scripts, &mut ctx, request_path, &config);
//! // post.passed is false when a script failed or any assertion failed;
//! // the response and assertions collected before a failure remain available.
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::{Coerced, Context, Ctx, Error as QjsError, Function, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ErrorKind, KitepostError};
use crate::model::{Collection, FlatRequest, Folder, Request, ScriptStage, Variable};

/// Default per-script wall-clock timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
/// Default per-script QuickJS memory limit in bytes (64 MiB).
pub const DEFAULT_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

const UNSUPPORTED_MARKER: &str = "KP_UNSUPPORTED:";
const MEMORY_LIMIT_MARKER: &str = "KP_MEMORY_LIMIT:";

/// Resource limits applied to each script execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptConfig {
    /// Wall-clock limit for a single script. `0` is treated as an immediate
    /// timeout (useful for tests); normal callers should use a positive value.
    pub timeout_ms: u64,
    /// Memory limit in bytes. Applies to the QuickJS heap and to the
    /// host-side state created/copied by the script bridge (variable map
    /// entries and assertion records). `0` disables the limit (not
    /// recommended).
    pub memory_limit_bytes: usize,
}

impl Default for ScriptConfig {
    fn default() -> Self {
        Self {
            timeout_ms: DEFAULT_TIMEOUT_MS,
            memory_limit_bytes: DEFAULT_MEMORY_LIMIT_BYTES,
        }
    }
}

impl ScriptConfig {
    pub fn new(timeout_ms: u64, memory_limit_bytes: usize) -> Self {
        Self {
            timeout_ms,
            memory_limit_bytes,
        }
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_memory_limit_bytes(mut self, memory_limit_bytes: usize) -> Self {
        self.memory_limit_bytes = memory_limit_bytes;
        self
    }
}

/// Response data exposed to post-response scripts through `pm.response`.
///
/// The raw response body is never persisted by the script layer; it is only
/// passed to the script context for the duration of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptResponse {
    /// HTTP status code, exposed as `pm.response.code`.
    pub code: u16,
    /// Response headers in received order (duplicates preserved).
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Response body decoded as text, exposed via `text()`/`json()`.
    #[serde(default)]
    pub text: String,
}

impl ScriptResponse {
    pub fn new(
        code: u16,
        headers: impl Into<Vec<(String, String)>>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            code,
            headers: headers.into(),
            text: text.into(),
        }
    }

    /// Case-insensitive header lookup; duplicate values are joined with `, `.
    pub fn header(&self, name: &str) -> Option<String> {
        let key = name.to_ascii_lowercase();
        let values: Vec<&str> = self
            .headers
            .iter()
            .filter(|(header, _)| header.to_ascii_lowercase() == key)
            .map(|(_, value)| value.as_str())
            .collect();
        if values.is_empty() {
            None
        } else {
            Some(values.join(", "))
        }
    }
}

/// Variable scopes available to scripts.
///
/// Lookup priority for `pm.variables.get` (and template resolution by the
/// runner) is local (`pm.variables`) -> environment -> collection variables.
/// Values set through script APIs remain in this context only; the runner
/// decides whether/when to persist environment changes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptVariables {
    /// Run-local variables (`pm.variables`), isolated to the current execution
    /// context and never carried into the next run automatically.
    #[serde(default)]
    pub local: BTreeMap<String, String>,
    /// Environment variables (`pm.environment`).
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// Collection (and folder-inherited) variables
    /// (`pm.collectionVariables`).
    #[serde(default)]
    pub collection_variables: BTreeMap<String, String>,
}

impl ScriptVariables {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load enabled environment variables from the persisted model.
    pub fn load_environment(&mut self, variables: &[Variable]) {
        for variable in variables.iter().filter(|variable| variable.enabled) {
            self.environment
                .insert(variable.key.clone(), variable.value.clone());
        }
    }

    /// Load enabled collection variables from the persisted model.
    pub fn load_collection_variables(&mut self, variables: &[Variable]) {
        for variable in variables.iter().filter(|variable| variable.enabled) {
            self.collection_variables
                .insert(variable.key.clone(), variable.value.clone());
        }
    }

    /// Local -> environment -> collection lookup, matching the runtime's
    /// `pm.variables.get` precedence.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.local
            .get(key)
            .or_else(|| self.environment.get(key))
            .or_else(|| self.collection_variables.get(key))
            .map(String::as_str)
    }

    fn host_get(&self, scope: i32, key: &str) -> Option<String> {
        match scope {
            0 => self.local.get(key).cloned(),
            1 => self.environment.get(key).cloned(),
            2 => self.collection_variables.get(key).cloned(),
            _ => self.get(key).map(str::to_string),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Execution context shared by the pre-request and post-response script phases
/// of a single request.
///
/// The context also carries the "do not send" marker required by the plan:
/// when a pre-request script fails, [`ScriptContext::request_should_send`] is
/// set to `false` so the caller skips the HTTP request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptContext {
    #[serde(default)]
    pub variables: ScriptVariables,
    /// Present after the HTTP response has been received. Post-response
    /// scripts can read it; pre-request scripts normally have `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<ScriptResponse>,
    /// Set to `false` when a pre-request script fails so the caller must not
    /// send the request. Defaults to `true`.
    #[serde(default = "default_true")]
    pub request_should_send: bool,
}

impl Default for ScriptContext {
    fn default() -> Self {
        Self {
            variables: ScriptVariables::default(),
            response: None,
            request_should_send: true,
        }
    }
}

impl ScriptContext {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a context from enabled environment and collection variables.
    pub fn with_model_variables(environment: &[Variable], collection: &[Variable]) -> Self {
        let mut variables = ScriptVariables::new();
        variables.load_environment(environment);
        variables.load_collection_variables(collection);
        Self {
            variables,
            response: None,
            request_should_send: true,
        }
    }

    pub fn with_variables(
        local: BTreeMap<String, String>,
        environment: BTreeMap<String, String>,
        collection_variables: BTreeMap<String, String>,
    ) -> Self {
        Self {
            variables: ScriptVariables {
                local,
                environment,
                collection_variables,
            },
            ..Self::default()
        }
    }

    pub fn with_response(mut self, response: ScriptResponse) -> Self {
        self.response = Some(response);
        self
    }

    pub fn set_response(&mut self, response: ScriptResponse) {
        self.response = Some(response);
    }

    /// Prepare the context for the next request while keeping variable scopes
    /// (including run-local variables) intact. Clears the previous response and
    /// re-enables sending after an earlier pre-request failure.
    pub fn begin_request(&mut self) {
        self.response = None;
        self.request_should_send = true;
    }

    /// Look up a variable using the documented local -> environment ->
    /// collection precedence.
    pub fn get_variable(&self, key: &str) -> Option<&str> {
        self.variables.get(key)
    }
}

/// Result of one named assertion (`pm.test`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssertionResult {
    /// Name passed to `pm.test(name, fn)`.
    pub name: String,
    /// Whether the assertion passed.
    pub passed: bool,
    /// Failure reason (for example the `to.eql` diff message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Expected value for deep-equal/status assertion failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Value>,
    /// Actual value for deep-equal/status assertion failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<Value>,
    /// Human-readable first difference, including the JSON path when nested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

impl AssertionResult {
    pub fn passed(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            passed: true,
            message: None,
            expected: None,
            actual: None,
            diff: None,
        }
    }

    pub fn failed(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            passed: false,
            message: Some(message.into()),
            expected: None,
            actual: None,
            diff: None,
        }
    }
}

/// Category of a script failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptFailureKind {
    /// Regular JavaScript exception (including thrown errors/values).
    Exception,
    /// Syntax/compile error in the script.
    Syntax,
    /// Attempt to use an unsupported `pm.*` member or method.
    Unsupported,
    /// Script exceeded its wall-clock timeout (including infinite loops).
    Timeout,
    /// Script exceeded the QuickJS memory limit.
    MemoryLimit,
    /// Internal host failure while setting up or running the engine.
    Internal,
}

impl ScriptFailureKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exception => "exception",
            Self::Syntax => "syntax",
            Self::Unsupported => "unsupported",
            Self::Timeout => "timeout",
            Self::MemoryLimit => "memory_limit",
            Self::Internal => "internal",
        }
    }
}

/// Structured script failure shared by the desktop UI and CLI reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptFailure {
    pub kind: ScriptFailureKind,
    pub message: String,
    /// Display path of the request, e.g. `Collection / Folder / Request`.
    pub path: String,
    /// `pre-request` or `post-response`.
    pub stage: ScriptStage,
    /// Full unsupported call name, e.g. `pm.unsupportedExample`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// Zero-based index into the script sequence passed by the caller.
    #[serde(default)]
    pub script_index: usize,
    /// Optional label for the failing script (for example the level name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_label: Option<String>,
}

impl ScriptFailure {
    /// Convert to the shared error type with path/stage/call fields populated.
    pub fn to_kitepost_error(&self) -> KitepostError {
        let details = serde_json::json!({
            "script_failure_kind": self.kind.as_str(),
            "script_index": self.script_index,
            "script_label": self.script_label,
        });
        let mut error = KitepostError::new(ErrorKind::Script, self.message.clone())
            .with_path(self.path.clone())
            .with_stage(self.stage.as_str())
            .with_details(details);
        if let Some(call) = &self.call {
            error = error.with_call(call.clone());
        }
        error
    }
}

impl From<ScriptFailure> for KitepostError {
    fn from(value: ScriptFailure) -> Self {
        value.to_kitepost_error()
    }
}

/// Aggregate outcome of executing a script sequence for one stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptRunResult {
    /// `true` only when no script failed and every collected assertion passed.
    pub passed: bool,
    /// Mirrors [`ScriptContext::request_should_send`]. Only pre-request
    /// failures flip this to `false`.
    pub request_should_send: bool,
    /// Assertion results in execution order (`pm.test` calls).
    #[serde(default)]
    pub assertions: Vec<AssertionResult>,
    /// First script failure; execution of later scripts in the sequence stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<ScriptFailure>,
    /// Number of non-empty scripts actually executed.
    #[serde(default)]
    pub executed_scripts: usize,
    /// Total wall-clock duration of executed scripts in milliseconds.
    #[serde(default)]
    pub duration_ms: u64,
}

impl ScriptRunResult {
    fn from_context(context: &ScriptContext) -> Self {
        Self {
            passed: true,
            request_should_send: context.request_should_send,
            assertions: Vec::new(),
            failure: None,
            executed_scripts: 0,
            duration_ms: 0,
        }
    }

    pub fn failed_assertions(&self) -> usize {
        self.assertions.iter().filter(|item| !item.passed).count()
    }

    pub fn passed_assertions(&self) -> usize {
        self.assertions.iter().filter(|item| item.passed).count()
    }
}

/// Collect script source strings for one request in R8 order:
/// collection -> outer folder ... inner folder -> request.
///
/// `flat` comes from [`Collection::flatten_requests`], whose `folders` list is
/// already ordered from the outermost to the innermost folder. Empty scripts
/// are skipped. Pass the returned vector to [`run_pre_request_scripts`] or
/// [`run_post_response_scripts`].
pub fn collect_scripts_in_order(
    collection: &Collection,
    flat: &FlatRequest<'_>,
    stage: ScriptStage,
) -> Vec<String> {
    collect_scripts_for_layers(collection, &flat.folders, flat.request, stage)
}

/// Collect scripts for explicit layers in R8 order:
/// collection -> `folders` (outermost first) -> request.
pub fn collect_scripts_for_layers(
    collection: &Collection,
    folders: &[&Folder],
    request: &Request,
    stage: ScriptStage,
) -> Vec<String> {
    let mut scripts = Vec::new();
    let push = |scripts: &mut Vec<String>, code: &str| {
        if !code.trim().is_empty() {
            scripts.push(code.to_string());
        }
    };
    for code in collection.scripts.scripts_for(stage) {
        push(&mut scripts, code);
    }
    for folder in folders {
        for code in folder.scripts.scripts_for(stage) {
            push(&mut scripts, code);
        }
    }
    for code in request.scripts.scripts_for(stage) {
        push(&mut scripts, code);
    }
    scripts
}

/// Execute pre-request scripts in the order supplied by the caller.
///
/// On the first script failure the context's `request_should_send` flag is set
/// to `false` and remaining scripts are skipped.
pub fn run_pre_request_scripts<S: AsRef<str>>(
    scripts: &[S],
    context: &mut ScriptContext,
    request_path: &str,
    config: &ScriptConfig,
) -> ScriptRunResult {
    run_scripts(
        ScriptStage::PreRequest,
        scripts,
        context,
        request_path,
        config,
    )
}

/// Execute post-response scripts in the order supplied by the caller.
///
/// A failure keeps the response and any assertions already collected on the
/// context/result, but `passed` is `false`.
pub fn run_post_response_scripts<S: AsRef<str>>(
    scripts: &[S],
    context: &mut ScriptContext,
    request_path: &str,
    config: &ScriptConfig,
) -> ScriptRunResult {
    run_scripts(
        ScriptStage::PostResponse,
        scripts,
        context,
        request_path,
        config,
    )
}

/// Execute a single script with the supplied configuration/resource limits.
pub fn run_script(
    stage: ScriptStage,
    code: &str,
    context: &mut ScriptContext,
    request_path: &str,
    config: &ScriptConfig,
) -> ScriptRunResult {
    run_scripts(
        stage,
        std::slice::from_ref(&code),
        context,
        request_path,
        config,
    )
}

/// Execute an ordered script sequence for one request stage.
///
/// Each non-empty script runs on its own worker thread in a fresh QuickJS
/// context, while variable mutations and assertions are carried across the
/// sequence through the shared [`ScriptContext`]. Execution stops at the first
/// script failure; the failure carries the request path, stage and script
/// index.
pub fn run_scripts<S: AsRef<str>>(
    stage: ScriptStage,
    scripts: &[S],
    context: &mut ScriptContext,
    request_path: &str,
    config: &ScriptConfig,
) -> ScriptRunResult {
    let started = Instant::now();
    let mut result = ScriptRunResult::from_context(context);

    for (index, script) in scripts.iter().enumerate() {
        let code = script.as_ref();
        if code.trim().is_empty() {
            continue;
        }

        result.executed_scripts += 1;
        let worker_output = execute_on_worker(
            code.to_string(),
            stage,
            context.variables.clone(),
            context.response.clone(),
            config.clone(),
        );

        // Normal script failures preserve side effects/assertions collected
        // before the failure. Timeout/memory-limit failures discard variable
        // mutations (the worker state may be partial) while keeping assertions
        // that were already recorded within the host budget.
        let failure_kind = worker_output.failure.as_ref().map(|raw| raw.kind);
        let rollback_variables = matches!(
            failure_kind,
            Some(ScriptFailureKind::Timeout | ScriptFailureKind::MemoryLimit)
        );
        if !rollback_variables {
            context.variables = worker_output.variables;
        }
        result.assertions.extend(worker_output.assertions);

        if let Some(raw) = worker_output.failure {
            let failure = ScriptFailure {
                kind: raw.kind,
                message: raw.message,
                path: request_path.to_string(),
                stage,
                call: raw.call,
                script_index: index,
                script_label: None,
            };
            result.failure = Some(failure);
            break;
        }
    }

    if stage == ScriptStage::PreRequest && result.failure.is_some() {
        context.request_should_send = false;
    }
    result.request_should_send = context.request_should_send;
    result.passed = result.failure.is_none() && result.assertions.iter().all(|a| a.passed);
    result.duration_ms = started.elapsed().as_millis() as u64;
    result
}

const HOST_ENTRY_OVERHEAD: usize = 64;
const HOST_ASSERTION_OVERHEAD: usize = 128;

#[derive(Debug, Clone)]
struct HostState {
    variables: ScriptVariables,
    response: Option<ScriptResponse>,
    assertions_json: Vec<String>,
    /// Host-side memory budget linked to `ScriptConfig::memory_limit_bytes`.
    /// `None` means unlimited (only when the configured limit is 0).
    host_budget: Option<usize>,
    /// Accounting of long-lived host allocations created/copied for this
    /// script: variable map entries and assertion records.
    host_used: usize,
    /// Sticky flag set as soon as a bridge mutation/assertion would exceed the
    /// host budget. It forces a `MemoryLimit` failure even if the script
    /// catches the bridge exception.
    memory_exceeded: bool,
}

impl HostState {
    fn new(
        variables: ScriptVariables,
        response: Option<ScriptResponse>,
        host_budget: Option<usize>,
    ) -> Self {
        let host_used = Self::variables_usage(&variables);
        let memory_exceeded = host_budget.is_some_and(|limit| host_used > limit);
        Self {
            variables,
            response,
            assertions_json: Vec::new(),
            host_budget,
            host_used,
            memory_exceeded,
        }
    }

    fn entry_size(key: &str, value: &str) -> usize {
        HOST_ENTRY_OVERHEAD
            .saturating_add(key.len())
            .saturating_add(value.len())
    }

    fn map_usage(map: &BTreeMap<String, String>) -> usize {
        map.iter()
            .map(|(key, value)| Self::entry_size(key, value))
            .fold(0usize, usize::saturating_add)
    }

    fn variables_usage(variables: &ScriptVariables) -> usize {
        Self::map_usage(&variables.local)
            .saturating_add(Self::map_usage(&variables.environment))
            .saturating_add(Self::map_usage(&variables.collection_variables))
    }

    fn map_mut(&mut self, scope: i32) -> Option<&mut BTreeMap<String, String>> {
        match scope {
            0 => Some(&mut self.variables.local),
            1 => Some(&mut self.variables.environment),
            2 => Some(&mut self.variables.collection_variables),
            _ => None,
        }
    }

    fn map_ref(&self, scope: i32) -> Option<&BTreeMap<String, String>> {
        match scope {
            0 => Some(&self.variables.local),
            1 => Some(&self.variables.environment),
            2 => Some(&self.variables.collection_variables),
            _ => None,
        }
    }

    /// Insert/update a variable while enforcing the host-side memory budget.
    /// Returns `false` if the scope is invalid or the budget would be exceeded;
    /// in the latter case the map is left unchanged and `memory_exceeded` is
    /// latched so the run reports `MemoryLimit` even if JS catches the error.
    fn host_set(&mut self, scope: i32, key: String, value: String) -> bool {
        if self.memory_exceeded {
            return false;
        }
        let Some(map) = self.map_ref(scope) else {
            return false;
        };
        let old_size = map
            .get(&key)
            .map(|old| Self::entry_size(&key, old))
            .unwrap_or(0);
        let new_size = Self::entry_size(&key, &value);
        let Some(new_used) = self
            .host_used
            .checked_sub(old_size)
            .and_then(|used| used.checked_add(new_size))
        else {
            self.memory_exceeded = true;
            return false;
        };
        if let Some(limit) = self.host_budget {
            if new_used > limit {
                self.memory_exceeded = true;
                return false;
            }
        }
        let Some(map) = self.map_mut(scope) else {
            return false;
        };
        map.insert(key, value);
        self.host_used = new_used;
        true
    }

    fn host_unset(&mut self, scope: i32, key: &str) -> bool {
        let Some(map) = self.map_mut(scope) else {
            return false;
        };
        if let Some(old) = map.remove(key) {
            let old_size = Self::entry_size(key, &old);
            self.host_used = self.host_used.saturating_sub(old_size);
        }
        true
    }

    fn host_record_assertion(&mut self, json: String) -> bool {
        if self.memory_exceeded {
            return false;
        }
        // Count the JSON payload plus the parsed AssertionResult/overhead.
        let size = HOST_ASSERTION_OVERHEAD
            .saturating_add(json.len())
            .saturating_add(json.len());
        let Some(new_used) = self.host_used.checked_add(size) else {
            self.memory_exceeded = true;
            return false;
        };
        if let Some(limit) = self.host_budget {
            if new_used > limit {
                self.memory_exceeded = true;
                return false;
            }
        }
        self.host_used = new_used;
        self.assertions_json.push(json);
        true
    }
}

#[derive(Debug, Clone)]
struct RawFailure {
    kind: ScriptFailureKind,
    message: String,
    call: Option<String>,
}

#[derive(Debug, Clone)]
struct WorkerOutput {
    variables: ScriptVariables,
    assertions: Vec<AssertionResult>,
    failure: Option<RawFailure>,
}

fn execute_on_worker(
    code: String,
    _stage: ScriptStage,
    variables: ScriptVariables,
    response: Option<ScriptResponse>,
    config: ScriptConfig,
) -> WorkerOutput {
    let fallback_variables = variables.clone();
    let spawned = std::thread::Builder::new()
        .name("kitepost-script".to_string())
        .spawn(move || run_in_quickjs(&code, variables, response, &config));

    match spawned {
        Ok(handle) => match handle.join() {
            Ok(output) => output,
            Err(_) => WorkerOutput {
                variables: fallback_variables,
                assertions: Vec::new(),
                failure: Some(RawFailure {
                    kind: ScriptFailureKind::Internal,
                    message: "脚本工作线程异常终止".to_string(),
                    call: None,
                }),
            },
        },
        Err(error) => WorkerOutput {
            variables: fallback_variables,
            assertions: Vec::new(),
            failure: Some(RawFailure {
                kind: ScriptFailureKind::Internal,
                message: format!("无法创建脚本工作线程: {error}"),
                call: None,
            }),
        },
    }
}

fn response_meta_json(response: &Option<ScriptResponse>) -> Option<String> {
    response.as_ref().map(|response| {
        serde_json::json!({
            "code": response.code,
            "headers": response.headers,
            "text": response.text,
        })
        .to_string()
    })
}

fn run_in_quickjs(
    code: &str,
    variables: ScriptVariables,
    response: Option<ScriptResponse>,
    config: &ScriptConfig,
) -> WorkerOutput {
    let host_budget = if config.memory_limit_bytes > 0 {
        Some(config.memory_limit_bytes)
    } else {
        None
    };
    let host = Rc::new(RefCell::new(HostState::new(
        variables,
        response,
        host_budget,
    )));

    let mut outcome = run_in_context(code, host.clone(), config);

    let state = host.borrow().clone();
    if state.memory_exceeded {
        // Even if the script caught the bridge exception and exited normally,
        // the host budget violation is still reported as a memory-limit
        // failure.
        outcome = Some(RawFailure {
            kind: ScriptFailureKind::MemoryLimit,
            message: "脚本超过内存上限（宿主状态预算）".to_string(),
            call: None,
        });
    }
    let assertions = parse_assertions(&state.assertions_json);
    WorkerOutput {
        variables: state.variables,
        assertions,
        failure: outcome,
    }
}

fn run_in_context(
    code: &str,
    host: Rc<RefCell<HostState>>,
    config: &ScriptConfig,
) -> Option<RawFailure> {
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            return Some(RawFailure {
                kind: ScriptFailureKind::Internal,
                message: format!("无法创建 QuickJS 运行时: {error}"),
                call: None,
            })
        }
    };
    if config.memory_limit_bytes > 0 {
        runtime.set_memory_limit(config.memory_limit_bytes);
    }

    let context = match Context::full(&runtime) {
        Ok(context) => context,
        Err(error) => {
            return Some(RawFailure {
                kind: ScriptFailureKind::Internal,
                message: format!("无法创建 QuickJS 上下文: {error}"),
                call: None,
            })
        }
    };

    let timed_out = Rc::new(RefCell::new(false));
    let start = Instant::now();
    let limit = Duration::from_millis(config.timeout_ms);
    let flag = timed_out.clone();
    // The interrupt handler must be installed outside `Context::with`, which
    // holds the runtime lock for the duration of the closure.
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if start.elapsed() >= limit {
            *flag.borrow_mut() = true;
            true
        } else {
            false
        }
    })));

    let setup_result: Result<(), RawFailure> = context.with(|ctx| {
        register_host_functions(&ctx, host.clone()).map_err(|error| RawFailure {
            kind: ScriptFailureKind::Internal,
            message: format!("无法初始化脚本宿主桥接: {error}"),
            call: None,
        })?;

        match ctx.eval::<(), _>(BOOTSTRAP_JS) {
            Ok(()) => {}
            Err(error) => {
                let was_timed_out = *timed_out.borrow();
                let mut raw = classify_quickjs_error(&ctx, &error, was_timed_out);
                if raw.kind == ScriptFailureKind::Internal {
                    raw.message = format!("脚本运行环境初始化失败: {}", raw.message);
                }
                return Err(raw);
            }
        }

        match ctx.eval::<(), _>(code) {
            Ok(()) => Ok(()),
            Err(error) => {
                let was_timed_out = *timed_out.borrow();
                Err(classify_quickjs_error(&ctx, &error, was_timed_out))
            }
        }
    });

    let mut failure = setup_result.err();
    if let Some(ref mut raw) = failure {
        if raw.kind == ScriptFailureKind::Exception
            && raw.message == "null"
            && config.memory_limit_bytes > 0
        {
            // When QuickJS hits `set_memory_limit` with no headroom left to
            // allocate an Error object (observed on macOS arm64), it throws
            // the unallocated `JS_NULL` sentinel (`"null"`). Distinguish that
            // from an explicit `throw null;` by checking current heap usage.
            let used = usize::try_from(runtime.memory_usage().malloc_size).unwrap_or(0);
            if used.saturating_mul(4) >= config.memory_limit_bytes {
                raw.kind = ScriptFailureKind::MemoryLimit;
                raw.message = "脚本超过内存上限".to_string();
            }
        }
    }

    failure
}

fn register_host_functions(ctx: &Ctx<'_>, host: Rc<RefCell<HostState>>) -> rquickjs::Result<()> {
    let globals = ctx.globals();

    let get_host = host.clone();
    globals.set(
        "__kp_var_get",
        Function::new(
            ctx.clone(),
            move |scope: i32, key: String| -> Option<String> {
                get_host.borrow().variables.host_get(scope, &key)
            },
        )?,
    )?;

    let set_host = host.clone();
    globals.set(
        "__kp_var_set",
        Function::new(
            ctx.clone(),
            move |scope: i32, key: String, value: String| -> bool {
                set_host.borrow_mut().host_set(scope, key, value)
            },
        )?,
    )?;

    let unset_host = host.clone();
    globals.set(
        "__kp_var_unset",
        Function::new(ctx.clone(), move |scope: i32, key: String| -> bool {
            unset_host.borrow_mut().host_unset(scope, &key)
        })?,
    )?;

    let response_host = host.clone();
    globals.set(
        "__kp_response_meta",
        Function::new(ctx.clone(), move || -> Option<String> {
            response_meta_json(&response_host.borrow().response)
        })?,
    )?;

    let assertion_host = host;
    globals.set(
        "__kp_record_assertion",
        Function::new(ctx.clone(), move |json: String| -> bool {
            assertion_host.borrow_mut().host_record_assertion(json)
        })?,
    )?;

    Ok(())
}

fn parse_assertions(json_items: &[String]) -> Vec<AssertionResult> {
    json_items
        .iter()
        .map(|raw| match serde_json::from_str::<AssertionResult>(raw) {
            Ok(assertion) => assertion,
            Err(error) => {
                AssertionResult::failed("<无效断言记录>", format!("无法解析断言结果: {error}"))
            }
        })
        .collect()
}

fn classify_quickjs_error(ctx: &Ctx<'_>, error: &QjsError, timed_out: bool) -> RawFailure {
    if timed_out {
        return RawFailure {
            kind: ScriptFailureKind::Timeout,
            message: "脚本执行超时（已终止）".to_string(),
            call: None,
        };
    }

    if matches!(error, QjsError::Allocation) {
        return RawFailure {
            kind: ScriptFailureKind::MemoryLimit,
            message: "脚本超过内存上限".to_string(),
            call: None,
        };
    }

    let raw_message = if error.is_exception() {
        extract_exception_message(ctx)
    } else {
        error.to_string()
    };

    classify_message(raw_message)
}

fn extract_exception_message(ctx: &Ctx<'_>) -> String {
    let value = ctx.catch();
    if let Some(object) = value.as_object() {
        let name = object
            .get::<_, Option<String>>("name")
            .ok()
            .flatten()
            .filter(|name| !name.is_empty());
        let message = object
            .get::<_, Option<Coerced<String>>>("message")
            .ok()
            .flatten()
            .map(|coerced| coerced.0);
        match (name, message) {
            (Some(name), Some(message)) => {
                if message.starts_with(&format!("{name}:")) {
                    message
                } else {
                    format!("{name}: {message}")
                }
            }
            (Some(name), None) => name,
            (None, Some(message)) => message,
            (None, None) => value_to_string(ctx, &value),
        }
    } else {
        value_to_string(ctx, &value)
    }
}

fn value_to_string(ctx: &Ctx<'_>, value: &rquickjs::Value<'_>) -> String {
    value
        .get::<Coerced<String>>()
        .map(|coerced| coerced.0)
        .unwrap_or_else(|_| {
            let _ = ctx;
            format!("<{}>", value.type_name())
        })
}

fn classify_message(raw_message: String) -> RawFailure {
    let lower = raw_message.to_ascii_lowercase();
    if raw_message.contains(MEMORY_LIMIT_MARKER) {
        return RawFailure {
            kind: ScriptFailureKind::MemoryLimit,
            message: "脚本超过内存上限（宿主状态预算）".to_string(),
            call: None,
        };
    }
    if lower.contains("out of memory")
        || lower.contains("allocation failed")
        || lower.contains("memory limit")
    {
        return RawFailure {
            kind: ScriptFailureKind::MemoryLimit,
            message: "脚本超过内存上限".to_string(),
            call: None,
        };
    }

    if let Some(pos) = raw_message.find(UNSUPPORTED_MARKER) {
        let call = raw_message[pos + UNSUPPORTED_MARKER.len()..]
            .trim()
            .to_string();
        let call = if call.is_empty() {
            "pm.<unknown>".to_string()
        } else {
            call
        };
        return RawFailure {
            kind: ScriptFailureKind::Unsupported,
            message: format!("不支持的脚本调用: {call}"),
            call: Some(call),
        };
    }

    let is_syntax = raw_message.starts_with("SyntaxError")
        || raw_message.contains("SyntaxError:")
        || lower.contains("unexpected token")
        || lower.contains("unexpected end of input");
    let kind = if is_syntax {
        ScriptFailureKind::Syntax
    } else {
        ScriptFailureKind::Exception
    };
    RawFailure {
        kind,
        message: raw_message,
        call: None,
    }
}

/// Bootstrap JS: captures and removes the temporary host bridge globals,
/// removes non-ECMAScript host globals if the engine ever exposes them, and
/// builds the controlled `pm` object with Proxy-based unsupported API
/// detection. It is evaluated once per fresh QuickJS context before user code.
const BOOTSTRAP_JS: &str = r##"
(function () {
  "use strict";
  const hostVarGet = globalThis.__kp_var_get;
  const hostVarSet = globalThis.__kp_var_set;
  const hostVarUnset = globalThis.__kp_var_unset;
  const hostResponseMeta = globalThis.__kp_response_meta;
  const hostRecordAssertion = globalThis.__kp_record_assertion;

  function removeGlobal(name) {
    try { delete globalThis[name]; } catch (_) {}
    try {
      if (globalThis[name] !== undefined) {
        globalThis[name] = undefined;
      }
    } catch (_) {}
  }

  const bridgeNames = [
    "__kp_var_get", "__kp_var_set", "__kp_var_unset",
    "__kp_response_meta", "__kp_record_assertion"
  ];
  for (const name of bridgeNames) {
    removeGlobal(name);
  }
  const forbiddenGlobals = [
    "require", "process", "module", "exports", "global", "Buffer",
    "std", "os", "scriptArgs", "print", "console",
    "fetch", "XMLHttpRequest", "WebSocket", "setTimeout", "setInterval",
    "clearTimeout", "clearInterval", "queueMicrotask",
    "Deno", "Bun", "window", "document", "navigator"
  ];
  for (const name of forbiddenGlobals) {
    removeGlobal(name);
  }

  function unsupportedError(call) {
    const error = new Error("KP_UNSUPPORTED:" + call);
    error.name = "UnsupportedPmApiError";
    return error;
  }

  function memoryLimitError(detail) {
    const suffix = detail === undefined ? "host memory limit exceeded" : String(detail);
    const error = new Error("KP_MEMORY_LIMIT:" + suffix);
    error.name = "ScriptMemoryLimitError";
    return error;
  }

  function ownEnumerableKeys(value) {
    if (typeof Reflect !== "undefined" && typeof Reflect.ownKeys === "function") {
      try {
        const keys = Reflect.ownKeys(value);
        const out = [];
        for (const key of keys) {
          const descriptor = Object.getOwnPropertyDescriptor(value, key);
          if (descriptor && descriptor.enumerable) {
            out.push(key);
          }
        }
        return out;
      } catch (_) {}
    }
    const keys = Object.keys(value);
    if (typeof Object.getOwnPropertySymbols === "function") {
      for (const symbol of Object.getOwnPropertySymbols(value)) {
        const descriptor = Object.getOwnPropertyDescriptor(value, symbol);
        if (descriptor && descriptor.enumerable) {
          keys.push(symbol);
        }
      }
    }
    return keys;
  }

  function includesKey(keys, key) {
    for (const existing of keys) {
      if (existing === key) {
        return true;
      }
    }
    return false;
  }

  function keyLabel(path, key) {
    return typeof key === "symbol"
      ? path + "[" + String(key) + "]"
      : path + "." + String(key);
  }

  function isRegExpValue(value) {
    return typeof RegExp !== "undefined" && value instanceof RegExp;
  }

  function isMapValue(value) {
    return typeof Map !== "undefined" && value instanceof Map;
  }

  function isSetValue(value) {
    return typeof Set !== "undefined" && value instanceof Set;
  }

  function regexpText(value) {
    try { return String(value); } catch (_) { return "<regexp>"; }
  }

  function sanitizeValue(value, seen) {
    if (value === undefined) {
      return "<undefined>";
    }
    const type = typeof value;
    if (value === null || type === "string" || type === "boolean") {
      return value;
    }
    if (type === "number") {
      if (Number.isNaN(value)) {
        return "<NaN>";
      }
      if (!Number.isFinite(value)) {
        return value > 0 ? "<Infinity>" : "<-Infinity>";
      }
      return value;
    }
    if (type === "bigint") {
      return String(value) + "n";
    }
    if (type === "symbol") {
      return String(value);
    }
    if (type === "function") {
      return "<function>";
    }
    if (value instanceof Date) {
      if (typeof value.toISOString === "function") {
        try { return value.toISOString(); } catch (_) {}
      }
      return String(value);
    }
    if (isRegExpValue(value)) {
      return regexpText(value);
    }
    if (seen.indexOf(value) >= 0) {
      return "<circular>";
    }
    seen.push(value);
    try {
      if (isMapValue(value)) {
        const entries = [];
        for (const pair of value.entries()) {
          entries.push([
            sanitizeValue(pair[0], seen),
            sanitizeValue(pair[1], seen)
          ]);
        }
        return { "$type": "Map", "entries": entries };
      }
      if (isSetValue(value)) {
        const values = [];
        for (const item of value.values()) {
          values.push(sanitizeValue(item, seen));
        }
        return { "$type": "Set", "values": values };
      }
      if (Array.isArray(value)) {
        const out = [];
        for (let index = 0; index < value.length; index += 1) {
          out.push(sanitizeValue(value[index], seen));
        }
        return out;
      }
      const out = {};
      for (const key of ownEnumerableKeys(value)) {
        const name = typeof key === "symbol" ? String(key) : key;
        out[name] = sanitizeValue(value[key], seen);
      }
      return out;
    } finally {
      seen.pop();
    }
  }

  function safeJsonValue(value) {
    try {
      const sanitized = sanitizeValue(value, []);
      const serialized = JSON.stringify(sanitized);
      if (serialized === undefined) {
        return null;
      }
      return JSON.parse(serialized);
    } catch (_) {
      try { return String(value); } catch (_) { return null; }
    }
  }

  function display(value) {
    if (value === undefined) {
      return "undefined";
    }
    try {
      const serialized = JSON.stringify(sanitizeValue(value, []));
      if (serialized === undefined) {
        return String(value);
      }
      return serialized;
    } catch (_) {
      try { return String(value); } catch (_) { return "<unprintable>"; }
    }
  }

  function formatDiff(diff) {
    const expectedText = diff.missingExpected ? "<missing>" : display(diff.expected);
    const actualText = diff.missingActual ? "<missing>" : display(diff.actual);
    return diff.path + ": expected " + expectedText + ", actual " + actualText;
  }

  function findDiff(actual, expected, path) {
    if (Object.is(actual, expected)) {
      return null;
    }
    if (actual instanceof Date || expected instanceof Date) {
      if (
        actual instanceof Date &&
        expected instanceof Date &&
        actual.getTime() === expected.getTime()
      ) {
        return null;
      }
      return { path: path, actual: actual, expected: expected };
    }
    if (isRegExpValue(actual) || isRegExpValue(expected)) {
      if (
        isRegExpValue(actual) &&
        isRegExpValue(expected) &&
        regexpText(actual) === regexpText(expected)
      ) {
        return null;
      }
      return { path: path, actual: actual, expected: expected };
    }
    if (isSetValue(actual) || isSetValue(expected)) {
      if (!isSetValue(actual) || !isSetValue(expected)) {
        return { path: path, actual: actual, expected: expected };
      }
      const actualValues = Array.from(actual.values());
      const expectedValues = Array.from(expected.values());
      const used = [];
      for (let index = 0; index < expectedValues.length; index += 1) {
        used.push(false);
      }
      for (const item of actualValues) {
        let matched = false;
        for (let index = 0; index < expectedValues.length; index += 1) {
          if (used[index]) {
            continue;
          }
          if (findDiff(item, expectedValues[index], path + "[Set]") === null) {
            used[index] = true;
            matched = true;
            break;
          }
        }
        if (!matched) {
          let candidateIndex = -1;
          for (let index = 0; index < used.length; index += 1) {
            if (!used[index]) {
              candidateIndex = index;
              break;
            }
          }
          if (candidateIndex >= 0) {
            return {
              path: path + "[Set]",
              actual: item,
              expected: expectedValues[candidateIndex]
            };
          }
          return {
            path: path + "[Set]",
            actual: item,
            expected: undefined,
            missingExpected: true
          };
        }
      }
      for (let index = 0; index < expectedValues.length; index += 1) {
        if (!used[index]) {
          return {
            path: path + "[Set]",
            actual: undefined,
            expected: expectedValues[index],
            missingActual: true
          };
        }
      }
      return null;
    }
    if (isMapValue(actual) || isMapValue(expected)) {
      if (!isMapValue(actual) || !isMapValue(expected)) {
        return { path: path, actual: actual, expected: expected };
      }
      const actualEntries = Array.from(actual.entries());
      const expectedEntries = Array.from(expected.entries());
      if (actualEntries.length !== expectedEntries.length) {
        return { path: path, actual: actual, expected: expected };
      }
      const used = [];
      for (let index = 0; index < expectedEntries.length; index += 1) {
        used.push(false);
      }
      for (const pair of actualEntries) {
        let keyIndex = -1;
        for (let index = 0; index < expectedEntries.length; index += 1) {
          if (used[index]) {
            continue;
          }
          if (findDiff(pair[0], expectedEntries[index][0], path + "[Map key]") === null) {
            keyIndex = index;
            break;
          }
        }
        if (keyIndex < 0) {
          return { path: path + "[Map key]", actual: pair[0], expected: expected };
        }
        used[keyIndex] = true;
        const valueDiff = findDiff(
          pair[1],
          expectedEntries[keyIndex][1],
          path + "[Map " + display(pair[0]) + "]"
        );
        if (valueDiff !== null) {
          return valueDiff;
        }
      }
      return null;
    }
    if (typeof actual !== typeof expected) {
      return { path: path, actual: actual, expected: expected };
    }
    if (actual === null || expected === null || typeof actual !== "object") {
      return { path: path, actual: actual, expected: expected };
    }
    const actualIsArray = Array.isArray(actual);
    const expectedIsArray = Array.isArray(expected);
    if (actualIsArray !== expectedIsArray) {
      return { path: path, actual: actual, expected: expected };
    }
    if (actualIsArray) {
      const length = Math.max(actual.length, expected.length);
      for (let index = 0; index < length; index += 1) {
        if (index >= actual.length) {
          return {
            path: path + "[" + index + "]",
            actual: undefined,
            expected: expected[index],
            missingActual: true
          };
        }
        if (index >= expected.length) {
          return {
            path: path + "[" + index + "]",
            actual: actual[index],
            expected: undefined,
            missingExpected: true
          };
        }
        const child = findDiff(actual[index], expected[index], path + "[" + index + "]");
        if (child !== null) {
          return child;
        }
      }
      const actualKeysForArray = ownEnumerableKeys(actual);
      const expectedKeysForArray = ownEnumerableKeys(expected);
      for (const key of actualKeysForArray) {
        if (!includesKey(expectedKeysForArray, key)) {
          return {
            path: keyLabel(path, key),
            actual: actual[key],
            expected: undefined,
            missingExpected: true
          };
        }
      }
      for (const key of expectedKeysForArray) {
        if (!includesKey(actualKeysForArray, key)) {
          return {
            path: keyLabel(path, key),
            actual: undefined,
            expected: expected[key],
            missingActual: true
          };
        }
      }
      return null;
    }
    const actualKeys = ownEnumerableKeys(actual);
    const expectedKeys = ownEnumerableKeys(expected);
    const keys = actualKeys.slice();
    for (const key of expectedKeys) {
      if (!includesKey(keys, key)) {
        keys.push(key);
      }
    }
    keys.sort((left, right) => {
      const a = String(left);
      const b = String(right);
      return a < b ? -1 : (a > b ? 1 : 0);
    });
    for (const key of keys) {
      const hasActual = includesKey(actualKeys, key);
      const hasExpected = includesKey(expectedKeys, key);
      const childPath = keyLabel(path, key);
      if (!hasActual) {
        return {
          path: childPath,
          actual: undefined,
          expected: expected[key],
          missingActual: true
        };
      }
      if (!hasExpected) {
        return {
          path: childPath,
          actual: actual[key],
          expected: undefined,
          missingExpected: true
        };
      }
      const child = findDiff(actual[key], expected[key], childPath);
      if (child !== null) {
        return child;
      }
    }
    return null;
  }

  function assertionError(message, expected, actual, diffText) {
    const error = new Error(message);
    error.name = "AssertionError";
    error.kpAssertion = true;
    error.expected = expected;
    error.actual = actual;
    error.diff = diffText;
    return error;
  }

  function sendAssertion(record) {
    const out = { name: String(record.name), passed: !!record.passed };
    if (record.message !== undefined && record.message !== null) {
      out.message = String(record.message);
    }
    if (Object.prototype.hasOwnProperty.call(record, "expected")) {
      out.expected = safeJsonValue(record.expected);
    }
    if (Object.prototype.hasOwnProperty.call(record, "actual")) {
      out.actual = safeJsonValue(record.actual);
    }
    if (record.diff !== undefined && record.diff !== null) {
      out.diff = String(record.diff);
    }
    if (!hostRecordAssertion(JSON.stringify(out))) {
      throw memoryLimitError("pm.test assertions");
    }
  }

  function strictProxy(target, baseCall) {
    return new Proxy(target, {
      get(obj, prop) {
        if (typeof prop === "symbol") {
          return obj[prop];
        }
        if (Object.prototype.hasOwnProperty.call(obj, prop)) {
          return obj[prop];
        }
        throw unsupportedError(baseCall + "." + String(prop));
      }
    });
  }

  function makeScope(getScope, writeScope, label) {
    const target = {
      get(key) {
        const name = key === undefined || key === null ? "" : String(key);
        const value = hostVarGet(getScope, name);
        return value === null ? undefined : value;
      },
      set(key, value) {
        const name = key === undefined || key === null ? "" : String(key);
        const text = value === undefined || value === null ? "" : String(value);
        if (!hostVarSet(writeScope, name, text)) {
          throw memoryLimitError(label + ".set");
        }
      },
      unset(key) {
        const name = key === undefined || key === null ? "" : String(key);
        hostVarUnset(writeScope, name);
      }
    };
    return strictProxy(target, label);
  }

  const pmVariables = makeScope(3, 0, "pm.variables");
  const pmEnvironment = makeScope(1, 1, "pm.environment");
  const pmCollectionVariables = makeScope(2, 2, "pm.collectionVariables");

  const responseMetaRaw = hostResponseMeta();
  const responseMeta = responseMetaRaw === null || responseMetaRaw === undefined
    ? null
    : JSON.parse(String(responseMetaRaw));

  function requireResponse() {
    if (responseMeta === null) {
      throw new Error("响应尚不可用");
    }
    return responseMeta;
  }

  const pmResponseHeaders = strictProxy({
    get(name) {
      const meta = requireResponse();
      const key = String(name === undefined || name === null ? "" : name).toLowerCase();
      const values = [];
      for (const pair of meta.headers || []) {
        if (String(pair[0]).toLowerCase() === key) {
          values.push(String(pair[1]));
        }
      }
      return values.length === 0 ? undefined : values.join(", ");
    }
  }, "pm.response.headers");

  const statusAssertion = function (expectedInput) {
    const meta = requireResponse();
    let expected = expectedInput;
    if (
      typeof expected === "string" &&
      expected.trim() !== "" &&
      !isNaN(Number(expected))
    ) {
      expected = Number(expected);
    }
    if (meta.code === expected) {
      return;
    }
    const diffText = "$.status: expected " + display(expected) + ", actual " + display(meta.code);
    throw assertionError(
      "期望响应状态码为 " + display(expected) + "，实际为 " + display(meta.code),
      expected,
      meta.code,
      diffText
    );
  };
  const responseToHave = strictProxy({ status: statusAssertion }, "pm.response.to.have");
  const responseTo = strictProxy({ have: responseToHave }, "pm.response.to");

  let parsedJson;
  let hasParsedJson = false;
  const pmResponseTarget = {
    get code() {
      return requireResponse().code;
    },
    json() {
      const meta = requireResponse();
      if (!hasParsedJson) {
        parsedJson = JSON.parse(meta.text);
        hasParsedJson = true;
      }
      return parsedJson;
    },
    text() {
      return requireResponse().text;
    },
    headers: pmResponseHeaders,
    to: responseTo
  };
  const pmResponse = strictProxy(pmResponseTarget, "pm.response");

  function makeExpect(actual) {
    const toTarget = {
      eql(expected) {
        const diff = findDiff(actual, expected, "$");
        if (diff === null) {
          return;
        }
        const diffText = formatDiff(diff);
        throw assertionError(
          "期望 " + display(actual) + " 深度等于 " + display(expected) + "（" + diffText + "）",
          expected,
          actual,
          diffText
        );
      }
    };
    const toObject = strictProxy(toTarget, "pm.expect.to");
    return strictProxy({ to: toObject }, "pm.expect");
  }

  function pmTest(name, callback) {
    const title = name === undefined || name === null ? "" : String(name);
    if (typeof callback !== "function") {
      sendAssertion({ name: title, passed: false, message: "pm.test 需要回调函数" });
      return;
    }
    try {
      callback();
      sendAssertion({ name: title, passed: true });
    } catch (error) {
      const message = error && error.message !== undefined
        ? String(error.message)
        : String(error);
      if (message.indexOf("KP_UNSUPPORTED:") === 0 ||
          message.indexOf("KP_MEMORY_LIMIT:") === 0) {
        throw error;
      }
      const record = { name: title, passed: false, message: message };
      if (message.indexOf("interrupted") >= 0) {
        throw error;
      }
      if (error && error.kpAssertion) {
        record.expected = error.expected;
        record.actual = error.actual;
        if (error.diff !== undefined && error.diff !== null) {
          record.diff = String(error.diff);
        }
      }
      sendAssertion(record);
    }
  }

  const pmTarget = {
    variables: pmVariables,
    environment: pmEnvironment,
    collectionVariables: pmCollectionVariables,
    response: pmResponse,
    test: pmTest,
    expect: makeExpect
  };
  const pm = strictProxy(pmTarget, "pm");

  try {
    Object.defineProperty(globalThis, "pm", {
      value: pm,
      writable: true,
      enumerable: false,
      configurable: true
    });
  } catch (_) {
    globalThis.pm = pm;
  }
})();
"##;
