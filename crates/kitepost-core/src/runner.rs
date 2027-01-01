//! Single-request pipeline, batch runner, cancellation and progress events.
//!
//! Both the desktop backend and the CLI drive requests through this module so
//! that variable resolution, auth inheritance, scripting and assertion
//! semantics are identical everywhere (R8/R10):
//!
//! 1. pre-request scripts (collection → outer folders → inner folders → request)
//! 2. template resolution against run-local → environment → folders → collection
//! 3. effective auth inheritance and HTTP send
//! 4. post-response scripts and assertions
//!
//! A batch run is executed serially in saved order. Local variables and
//! environment mutations made by scripts live for the current run only; they
//! are never written back to the workspace environment files. The runner
//! builds a [`Redactor`] from secret-flagged variables, runtime-injected
//! secrets (`--secret`) and effective auth literals so reports and history can
//! be scrubbed before leaving the process.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use serde::{Deserialize, Serialize};
use serde_json::json;
use url::{form_urlencoded, Url};
use uuid::Uuid;

use crate::auth::resolve_auth;
use crate::cookies::CookieJar;
use crate::error::{ErrorKind, KitepostError, Result};
use crate::http::{
    prepare_resolved_request, send_prepared_with_timeline, CancelToken, HttpResponse, SendOptions,
};
use crate::model::{
    ApiKeyLocation, Auth, Collection, EffectiveHttpOptions, Environment, Folder, HistoryEntry,
    HttpHopRecord, HttpMethod, Item, Request, RequestBody, RequestTimeline, ScriptStage,
    ScriptTimelineStage, SentRequestSummary, Settings, Variable,
};
use crate::redact::{
    is_variable_reference, redact_cookie_header_value, redact_set_cookie_header_value, Redactor,
    REDACTED_PLACEHOLDER,
};
use crate::script::{
    collect_scripts_for_layers, run_post_response_scripts, run_pre_request_scripts,
    AssertionResult, ScriptConfig, ScriptContext, ScriptFailure, ScriptResponse, ScriptVariables,
};
use crate::store::Workspace;
use crate::template::{is_builtin_dynamic_variable, resolve_request_with_secrets, VariableScope};

/// Milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn cancelled_error() -> KitepostError {
    KitepostError::new(ErrorKind::Cancelled, "请求已取消")
        .with_details(json!({ "category": "cancelled" }))
}

/// Configuration shared by single-request execution and batch runs.
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Script timeout and memory limits (defaults from `script`).
    pub script_config: ScriptConfig,
    /// Default request timeout in milliseconds when the request itself has no
    /// `timeout_ms`. `Some(0)` disables the timeout.
    pub timeout_ms: Option<u64>,
    /// Extra trusted root certificates in DER form (tests / private CAs).
    pub extra_root_certs_der: Vec<Vec<u8>>,
    /// Sensitive values injected at runtime (for example CLI `--secret`).
    /// They are layered into the environment scope, override persisted values
    /// with the same name and are registered with the redactor. They are never
    /// written back to the workspace.
    pub runtime_secrets: BTreeMap<String, String>,
    /// Workspace/CLI default HTTP transport and Cookie options.
    /// Per-request `request.http_options` overrides these defaults.
    pub http_options: EffectiveHttpOptions,
    /// Optional initial Cookie Jar snapshot for the run.
    pub cookie_jar: Option<CookieJar>,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            script_config: ScriptConfig::default(),
            timeout_ms: None,
            extra_root_certs_der: Vec::new(),
            runtime_secrets: BTreeMap::new(),
            http_options: EffectiveHttpOptions::default(),
            cookie_jar: None,
        }
    }
}

impl RunConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_script_config(mut self, script_config: ScriptConfig) -> Self {
        self.script_config = script_config;
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    pub fn with_extra_root_certs_der(mut self, certs: Vec<Vec<u8>>) -> Self {
        self.extra_root_certs_der = certs;
        self
    }

    pub fn with_runtime_secret(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        self.runtime_secrets.insert(name.into(), value.into());
        self
    }

    pub fn with_runtime_secrets(mut self, secrets: BTreeMap<String, String>) -> Self {
        self.runtime_secrets = secrets;
        self
    }

    pub fn with_http_options(mut self, http_options: EffectiveHttpOptions) -> Self {
        self.http_options = http_options;
        self
    }

    pub fn with_settings(mut self, settings: &Settings) -> Self {
        if self.timeout_ms.is_none() {
            self.timeout_ms = settings.default_timeout_ms;
        }
        self.http_options = settings.effective_http_options();
        self
    }

    pub fn with_cookie_jar(mut self, cookie_jar: CookieJar) -> Self {
        self.cookie_jar = Some(cookie_jar);
        self
    }
}

/// A request selected for execution, with its display path and folder
/// ancestry (outermost → innermost) so auth inheritance, variables and layout
/// match a regular collection send.
#[derive(Debug, Clone)]
pub struct PlannedRequest {
    pub request_id: Uuid,
    pub name: String,
    pub path: String,
    pub request: Request,
    pub folders: Vec<Folder>,
}

/// Self-contained batch run description returned by [`plan_run`].
#[derive(Debug, Clone)]
pub struct RunPlan {
    pub run_id: Uuid,
    pub collection: Collection,
    pub environment: Option<Environment>,
    pub folder: Option<String>,
    pub requests: Vec<PlannedRequest>,
    pub config: RunConfig,
}

impl RunPlan {
    pub fn request_count(&self) -> usize {
        self.requests.len()
    }
}

/// Final status of one request inside a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// Request was sent, no script failed and every assertion passed.
    Passed,
    /// Request failed before sending, failed on the wire, had a script failure
    /// or at least one failed assertion.
    Failed,
    /// The in-flight request was cancelled (for example when the run stopped).
    Cancelled,
    /// The run stopped before this request was started; it was never sent.
    NotExecuted,
}

impl RequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::NotExecuted => "not_executed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "通过",
            Self::Failed => "失败",
            Self::Cancelled => "已取消",
            Self::NotExecuted => "未执行",
        }
    }
}

impl fmt::Display for RequestStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Per-request result used by reports and the desktop run summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestResult {
    pub request_id: Uuid,
    pub name: String,
    /// Display path `Collection / Folder / Request`.
    pub path: String,
    pub method: HttpMethod,
    pub status: RequestStatus,
    /// `true` when the HTTP send stage was reached (the request went to the
    /// transport, even if it failed or was cancelled in flight).
    #[serde(default)]
    pub request_sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub assertions: Vec<AssertionResult>,
    /// Script failures (pre-request or post-response) in execution order.
    #[serde(default)]
    pub script_errors: Vec<ScriptFailure>,
    /// Preflight/wire error: missing variables, auth/template errors, transport
    /// failures, timeout, TLS, cancellation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<KitepostError>,
    /// Raw HTTP response for the desktop UI. Never serialized into reports so
    /// response bodies (which may contain credentials) never leak into CI
    /// output.
    #[serde(skip)]
    pub response: Option<HttpResponse>,
    /// Redacted summary of the actual request sent over the wire. Kept in
    /// memory for the desktop UI inspector; never serialized into CI reports
    /// or `history/`.
    #[serde(skip)]
    pub sent_request: Option<SentRequestSummary>,
    /// Full redacted in-memory execution timeline (scripts + every HTTP hop,
    /// including partial hops captured before a failure or cancellation).
    /// Never serialized into CI reports or `history/`.
    #[serde(skip)]
    pub timeline: Option<RequestTimeline>,
}

impl RequestResult {
    fn new(planned: &PlannedRequest) -> Self {
        Self {
            request_id: planned.request_id,
            name: planned.name.clone(),
            path: planned.path.clone(),
            method: planned.request.method,
            status: RequestStatus::Failed,
            request_sent: false,
            http_status: None,
            duration_ms: 0,
            assertions: Vec::new(),
            script_errors: Vec::new(),
            error: None,
            response: None,
            sent_request: None,
            timeline: None,
        }
    }

    fn not_executed(planned: &PlannedRequest) -> Self {
        Self {
            status: RequestStatus::NotExecuted,
            ..Self::new(planned)
        }
    }

    /// True when at least one assertion failed.
    pub fn has_failed_assertions(&self) -> bool {
        self.assertions.iter().any(|assertion| !assertion.passed)
    }
}

/// Aggregate counts across all requests of a run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RunSummary {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub not_executed: usize,
    /// Requests that reached the HTTP send stage.
    pub requests_sent: usize,
    pub assertions_total: usize,
    pub assertions_passed: usize,
    pub assertions_failed: usize,
    pub script_failures: usize,
}

impl RunSummary {
    pub fn from_results(results: &[RequestResult]) -> Self {
        let mut summary = Self {
            total: results.len(),
            ..Self::default()
        };
        for result in results {
            match result.status {
                RequestStatus::Passed => summary.passed += 1,
                RequestStatus::Failed => summary.failed += 1,
                RequestStatus::Cancelled => summary.cancelled += 1,
                RequestStatus::NotExecuted => summary.not_executed += 1,
            }
            if result.request_sent {
                summary.requests_sent += 1;
            }
            summary.assertions_total += result.assertions.len();
            summary.assertions_passed += result
                .assertions
                .iter()
                .filter(|assertion| assertion.passed)
                .count();
            summary.assertions_failed += result
                .assertions
                .iter()
                .filter(|assertion| !assertion.passed)
                .count();
            summary.script_failures += result.script_errors.len();
        }
        summary
    }
}

/// Full result of a batch run. Serializable directly into the JSON report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunReport {
    pub run_id: Uuid,
    pub collection_id: Uuid,
    pub collection_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub started_at_ms: u64,
    pub duration_ms: u64,
    /// `true` when a stop request cancelled the in-flight request or left at
    /// least one request not executed.
    #[serde(default)]
    pub stopped: bool,
    pub summary: RunSummary,
    pub requests: Vec<RequestResult>,
    /// Redactor holding every secret value known to this run. Not serialized.
    #[serde(skip)]
    pub redactor: Redactor,
    /// Unredacted history snapshots for sent requests. Callers persist them
    /// with [`record_run_history`], which applies workspace + runtime
    /// redaction. Not serialized into the report.
    #[serde(skip)]
    pub history_entries: Vec<HistoryEntry>,
    /// Final Cookie Jar state at the end of the run. Not serialized.
    #[serde(skip)]
    pub cookie_jar: CookieJar,
}

impl RunReport {
    pub fn summary(&self) -> &RunSummary {
        &self.summary
    }

    pub fn redactor(&self) -> &Redactor {
        &self.redactor
    }

    /// Find a request result by its display path.
    pub fn request(&self, path: &str) -> Option<&RequestResult> {
        self.requests.iter().find(|request| request.path == path)
    }
}

/// Progress snapshot queryable while a run is active.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RunProgress {
    pub run_id: Option<Uuid>,
    pub total: usize,
    /// Number of requests that have a final result (including `not_executed`).
    pub processed: usize,
    pub passed: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub not_executed: usize,
    pub assertions_total: usize,
    pub assertions_passed: usize,
    pub assertions_failed: usize,
    pub script_failures: usize,
    pub current_index: Option<usize>,
    pub current_path: Option<String>,
    pub finished: bool,
}

/// Events emitted during a run (consumed by the Tauri backend and tests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    RunStarted {
        run_id: Uuid,
        total: usize,
    },
    RequestStarted {
        run_id: Uuid,
        index: usize,
        request_id: Uuid,
        path: String,
    },
    AssertionResult {
        run_id: Uuid,
        request_id: Uuid,
        path: String,
        assertion: AssertionResult,
    },
    RequestFinished {
        run_id: Uuid,
        request_id: Uuid,
        path: String,
        status: RequestStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        http_status: Option<u16>,
        duration_ms: u64,
    },
    RunProgress {
        run_id: Uuid,
        progress: RunProgress,
    },
    RunFinished {
        run_id: Uuid,
        progress: RunProgress,
    },
}

/// Event callback type.
pub type RunEventSink = Arc<dyn Fn(RunEvent) + Send + Sync>;

/// Handle used by callers to stop a run and query its progress.
#[derive(Clone)]
pub struct RunHandle {
    cancel: CancelToken,
    progress: Arc<Mutex<RunProgress>>,
    sink: Option<RunEventSink>,
}

impl Default for RunHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RunHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunHandle")
            .field("stopped", &self.is_stopped())
            .field("progress", &self.progress())
            .finish()
    }
}

impl RunHandle {
    pub fn new() -> Self {
        Self {
            cancel: CancelToken::new(),
            progress: Arc::new(Mutex::new(RunProgress::default())),
            sink: None,
        }
    }

    /// Create a handle with a callback receiving every run event.
    pub fn with_sink<F>(sink: F) -> Self
    where
        F: Fn(RunEvent) + Send + Sync + 'static,
    {
        Self {
            cancel: CancelToken::new(),
            progress: Arc::new(Mutex::new(RunProgress::default())),
            sink: Some(Arc::new(sink)),
        }
    }

    /// Request the run to stop. The in-flight request is cancelled immediately
    /// and all remaining requests are marked `not_executed` without sending.
    pub fn stop(&self) {
        self.cancel.cancel();
    }

    pub fn is_stopped(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Cancellation token shared with the HTTP layer.
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// Snapshot of current progress. Safe to call from any thread.
    pub fn progress(&self) -> RunProgress {
        self.lock_progress().clone()
    }

    fn lock_progress(&self) -> MutexGuard<'_, RunProgress> {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit(&self, event: RunEvent) {
        if let Some(sink) = &self.sink {
            sink(event);
        }
    }

    fn begin(&self, run_id: Uuid, total: usize) {
        {
            let mut progress = self.lock_progress();
            *progress = RunProgress {
                run_id: Some(run_id),
                total,
                ..RunProgress::default()
            };
        }
        self.emit(RunEvent::RunStarted { run_id, total });
    }

    fn set_current(&self, run_id: Uuid, index: usize, path: &str) {
        {
            let mut progress = self.lock_progress();
            progress.current_index = Some(index);
            progress.current_path = Some(path.to_string());
        }
        self.emit(RunEvent::RunProgress {
            run_id,
            progress: self.progress(),
        });
    }

    fn record(&self, run_id: Uuid, result: &RequestResult) {
        {
            let mut progress = self.lock_progress();
            progress.processed += 1;
            match result.status {
                RequestStatus::Passed => progress.passed += 1,
                RequestStatus::Failed => progress.failed += 1,
                RequestStatus::Cancelled => progress.cancelled += 1,
                RequestStatus::NotExecuted => progress.not_executed += 1,
            }
            progress.assertions_total += result.assertions.len();
            progress.assertions_passed += result
                .assertions
                .iter()
                .filter(|assertion| assertion.passed)
                .count();
            progress.assertions_failed += result
                .assertions
                .iter()
                .filter(|assertion| !assertion.passed)
                .count();
            progress.script_failures += result.script_errors.len();
        }
        self.emit(RunEvent::RunProgress {
            run_id,
            progress: self.progress(),
        });
    }

    fn finish(&self, run_id: Uuid) {
        {
            let mut progress = self.lock_progress();
            progress.finished = true;
            progress.current_index = None;
            progress.current_path = None;
        }
        self.emit(RunEvent::RunFinished {
            run_id,
            progress: self.progress(),
        });
    }
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

fn planned_from_flat(flat: crate::model::FlatRequest<'_>) -> PlannedRequest {
    PlannedRequest {
        request_id: flat.request.id,
        name: flat.request.name.clone(),
        path: flat.path,
        request: flat.request.clone(),
        folders: flat
            .folders
            .iter()
            .map(|folder| (*folder).clone())
            .collect(),
    }
}

/// Resolve `--folder` path components. Supports `Parent/Child`, optional
/// leading collection name, and folder UUIDs; whitespace around `/` is
/// trimmed.
fn find_folder_chain<'a>(collection: &'a Collection, path: &str) -> Result<Vec<&'a Folder>> {
    let mut components: Vec<&str> = path
        .split('/')
        .map(str::trim)
        .filter(|component| !component.is_empty())
        .collect();
    if components.is_empty() {
        return Err(KitepostError::input("文件夹路径不能为空"));
    }
    if components.len() > 1 && components[0] == collection.name {
        components.remove(0);
    }
    let mut items: &[Item] = &collection.items;
    let mut chain = Vec::new();
    for component in components {
        let mut found: Option<&Folder> = None;
        for item in items {
            if let Item::Folder(folder) = item {
                if folder.name == component || folder.id.to_string() == component {
                    found = Some(folder);
                    break;
                }
            }
        }
        let Some(folder) = found else {
            return Err(KitepostError::not_found(format!("文件夹不存在: {path}")));
        };
        chain.push(folder);
        items = &folder.items;
    }
    if chain.is_empty() {
        return Err(KitepostError::input("文件夹路径不能为空"));
    }
    Ok(chain)
}

fn select_requests(
    collection: &Collection,
    folder_path: Option<&str>,
) -> Result<Vec<PlannedRequest>> {
    let folder_path = folder_path.map(str::trim).filter(|path| !path.is_empty());
    let Some(path) = folder_path else {
        return Ok(collection
            .flatten_requests()
            .into_iter()
            .map(planned_from_flat)
            .collect());
    };

    let chain = find_folder_chain(collection, path)?;
    // Wrap the matched folder in clones of its ancestors so the shared
    // `flatten_requests` path/folder layout (including duplicate-name `#n`
    // suffixes) matches a full-collection run.
    let target = chain.last().expect("chain is non-empty");
    let mut node = (*target).clone();
    for ancestor in chain[..chain.len() - 1].iter().rev() {
        let mut wrapper = (*ancestor).clone();
        wrapper.items = vec![Item::Folder(node)];
        node = wrapper;
    }
    let mut synthetic = Collection::new(collection.name.clone());
    synthetic.id = collection.id;
    synthetic.items = vec![Item::Folder(node)];
    Ok(synthetic
        .flatten_requests()
        .into_iter()
        .map(planned_from_flat)
        .collect())
}

/// Select requests from a collection (optionally restricted to a folder path)
/// and prepare an executable batch plan.
pub fn plan_run(
    collection: &Collection,
    folder_path: Option<&str>,
    environment: Option<&Environment>,
    config: RunConfig,
) -> Result<RunPlan> {
    let requests = select_requests(collection, folder_path)?;
    if requests.is_empty() {
        return Err(KitepostError::input("所选范围不包含任何请求"));
    }
    Ok(RunPlan {
        run_id: Uuid::new_v4(),
        collection: collection.clone(),
        environment: environment.cloned(),
        folder: folder_path
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_string),
        requests,
        config,
    })
}

// ---------------------------------------------------------------------------
// Execution state and single-request pipeline
// ---------------------------------------------------------------------------

fn collect_secret_names_from_items(items: &[Item], out: &mut BTreeSet<String>) {
    for item in items {
        match item {
            Item::Folder(folder) => {
                for variable in &folder.variables {
                    if variable.secret && !variable.key.is_empty() {
                        out.insert(variable.key.clone());
                    }
                }
                collect_secret_names_from_items(&folder.items, out);
            }
            Item::Request(_) => {}
        }
    }
}

struct ExecutionState {
    /// Run-local variables (`pm.variables`), shared across requests of one run
    /// and discarded when the run ends.
    local: BTreeMap<String, String>,
    /// In-memory environment overlay (saved environment + runtime secrets +
    /// script `pm.environment.set` mutations). Never written back to disk by
    /// the runner.
    environment: BTreeMap<String, String>,
    /// Collection-level variables, including in-run `pm.collectionVariables`
    /// mutations.
    collection: BTreeMap<String, String>,
    redactor: Redactor,
    /// Variable names whose values must be registered with the redactor as
    /// soon as scripts assign them (secret-flagged model variables and runtime
    /// secret names).
    secret_names: BTreeSet<String>,
    /// Session Cookie Jar shared across sequential requests in one run.
    cookie_jar: CookieJar,
}

impl ExecutionState {
    fn new(collection: &Collection, environment: Option<&Environment>, config: &RunConfig) -> Self {
        let mut redactor = Redactor::new();
        redactor.register_collection(collection);
        redactor.register_proxy(&config.http_options.proxy);
        let mut secret_names = BTreeSet::new();
        let mut collection_map = BTreeMap::new();
        for variable in &collection.variables {
            if variable.secret && !variable.key.is_empty() {
                secret_names.insert(variable.key.clone());
            }
            if variable.enabled && !variable.key.is_empty() {
                collection_map.insert(variable.key.clone(), variable.value.clone());
            }
        }
        collect_secret_names_from_items(&collection.items, &mut secret_names);

        let mut environment_map = BTreeMap::new();
        if let Some(environment) = environment {
            redactor.register_environment(environment);
            for variable in &environment.variables {
                if variable.secret && !variable.key.is_empty() {
                    secret_names.insert(variable.key.clone());
                }
                if variable.enabled && !variable.key.is_empty() {
                    environment_map.insert(variable.key.clone(), variable.value.clone());
                }
            }
        }

        // Runtime-injected secrets behave as sensitive environment values with
        // priority over the persisted environment layer.
        for (key, value) in &config.runtime_secrets {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            environment_map.insert(key.to_string(), value.clone());
            secret_names.insert(key.to_string());
            redactor.register_value(value);
        }

        let cookie_jar = config.cookie_jar.clone().unwrap_or_default();
        cookie_jar.register_secrets(&mut redactor);

        Self {
            local: BTreeMap::new(),
            environment: environment_map,
            collection: collection_map,
            redactor,
            secret_names,
            cookie_jar,
        }
    }

    fn register_secret_values(&mut self, ctx: &ScriptContext) {
        for map in [
            &ctx.variables.local,
            &ctx.variables.environment,
            &ctx.variables.collection_variables,
        ] {
            for (key, value) in map {
                if self.secret_names.contains(key) && should_register_secret_value(value) {
                    self.redactor.register_value(value);
                }
            }
        }
    }
}

fn merge_state_from_ctx(
    state: &mut ExecutionState,
    ctx: &ScriptContext,
    initial_collection_layer: &BTreeMap<String, String>,
) {
    state.local = ctx.variables.local.clone();
    state.environment = ctx.variables.environment.clone();
    // Apply only explicit script mutations to the collection layer so folder
    // variables (which are only overlaid for the current request) do not leak
    // into later requests outside the folder.
    for (key, value) in &ctx.variables.collection_variables {
        if initial_collection_layer.get(key) != Some(value) {
            state.collection.insert(key.clone(), value.clone());
        }
    }
    for key in initial_collection_layer.keys() {
        if !ctx.variables.collection_variables.contains_key(key) {
            state.collection.remove(key);
        }
    }
    state.register_secret_values(ctx);
}

fn merge_ctx_into_state_after_post(
    state: &mut ExecutionState,
    ctx: &ScriptContext,
    initial_collection_layer: &BTreeMap<String, String>,
) {
    merge_state_from_ctx(state, ctx, initial_collection_layer);
}

/// Build the template-resolution scope from the script context variables.
/// Precedence: local (`pm.variables`) → environment → folder-inherited
/// collection variables (merged into `collection_variables` with inner
/// folders overriding outer ones, which override the collection).
fn scope_from_variables(variables: &ScriptVariables) -> VariableScope {
    let mut synthetic = Collection::new("scope");
    synthetic.variables = variables
        .collection_variables
        .iter()
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, value)| Variable::new(key.clone(), value.clone()))
        .collect();
    let mut scope = VariableScope::new().with_collection(&synthetic);
    for (key, value) in &variables.local {
        if !key.is_empty() {
            scope.set_local(key.clone(), value.clone());
        }
    }
    for (key, value) in &variables.environment {
        if !key.is_empty() {
            scope.set_environment(key.clone(), value.clone());
        }
    }
    scope
}

/// True for non-empty values that are secret literals rather than pure
/// `{{variable}}` template references. Braces inside a literal secret (for
/// example `sec{{ret}}val-UNIQUE-991`) do not make it a reference and must
/// still be registered for redaction (R11).
fn should_register_secret_value(value: &str) -> bool {
    !value.is_empty() && !is_variable_reference(value)
}

fn register_secret_with_mode(value: &str, redactor: &mut Redactor, url_encoded: bool) {
    if url_encoded {
        redactor.register_url_encoded_value(value);
    } else {
        redactor.register_value(value);
    }
}

/// Register raw non-template literal secrets before template resolution so
/// even resolution failures (missing variable / cycle) never leak raw literals.
fn register_raw_literal_secret(value: &str, redactor: &mut Redactor, url_encoded: bool) {
    if !should_register_secret_value(value) {
        return;
    }
    if value.contains("{{") && value.contains("}}") {
        // Mixed templates are registered once from the single-pass resolved
        // request so dynamic variables (e.g. `{{$uuid}}`) are never evaluated
        // twice.
        return;
    }
    register_secret_with_mode(value, redactor, url_encoded);
}

fn register_raw_request_literal_secrets(
    request: &Request,
    effective_auth: &Auth,
    redactor: &mut Redactor,
) {
    match effective_auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { password, .. } => register_raw_literal_secret(password, redactor, false),
        Auth::Bearer { token } => register_raw_literal_secret(token, redactor, false),
        Auth::ApiKey {
            location, value, ..
        } => {
            let url_encoded = *location == ApiKeyLocation::Query;
            register_raw_literal_secret(value, redactor, url_encoded);
        }
    }
    for param in request.path_params.iter().filter(|p| p.enabled && p.secret) {
        register_raw_literal_secret(&param.value, redactor, true);
    }
    for param in request.query.iter().filter(|p| p.enabled && p.secret) {
        register_raw_literal_secret(&param.value, redactor, true);
    }
    for param in request.headers.iter().filter(|p| p.enabled && p.secret) {
        register_raw_literal_secret(&param.value, redactor, false);
    }
    if let RequestBody::UrlEncoded { params } = &request.body {
        for param in params.iter().filter(|p| p.enabled && p.secret) {
            register_raw_literal_secret(&param.value, redactor, true);
        }
    }
}

/// True when the resolved value of an auth field should be registered as a
/// secret: literal values, mixed templates (e.g. `prefix-{{$uuid}}`), or pure
/// built-in dynamic variable references (`{{$uuid}}`). Pure references to
/// non-secret user variables (`{{publicToken}}`) are skipped so short
/// non-secret variables do not corrupt unrelated URLs; secret-flagged user
/// variables are captured separately via `resolved_secret_vars`.
fn should_register_resolved_auth_value(raw_template: &str) -> bool {
    if raw_template.is_empty() {
        return false;
    }
    if is_variable_reference(raw_template) {
        let trimmed = raw_template.trim();
        let inner = trimmed[2..trimmed.len() - 2].trim();
        return is_builtin_dynamic_variable(inner);
    }
    true
}

/// Register every secret value produced by the single-pass `resolve_request_with_secrets`
/// call so dynamic variables registered in `Redactor` match the exact values
/// sent on the wire.
fn register_resolved_request_secrets(
    raw_effective_auth: &Auth,
    resolved: &Request,
    resolved_secret_vars: &[String],
    redactor: &mut Redactor,
) {
    for secret in resolved_secret_vars {
        if should_register_secret_value(secret) {
            redactor.register_value(secret);
        }
    }

    match (raw_effective_auth, &resolved.auth) {
        (
            Auth::Basic {
                password: raw_pw, ..
            },
            Auth::Basic { password, .. },
        ) => {
            if should_register_resolved_auth_value(raw_pw) && should_register_secret_value(password)
            {
                register_secret_with_mode(password, redactor, false);
            }
        }
        (Auth::Bearer { token: raw_tok }, Auth::Bearer { token }) => {
            if should_register_resolved_auth_value(raw_tok) && should_register_secret_value(token) {
                register_secret_with_mode(token, redactor, false);
            }
        }
        (
            Auth::ApiKey {
                location,
                value: raw_val,
                ..
            },
            Auth::ApiKey { value, .. },
        ) => {
            if should_register_resolved_auth_value(raw_val) && should_register_secret_value(value) {
                register_secret_with_mode(value, redactor, *location == ApiKeyLocation::Query);
            }
        }
        _ => {}
    }

    for param in resolved
        .path_params
        .iter()
        .filter(|param| param.enabled && param.secret)
    {
        if should_register_secret_value(&param.value) {
            register_secret_with_mode(&param.value, redactor, true);
        }
    }
    for param in resolved
        .query
        .iter()
        .filter(|param| param.enabled && param.secret)
    {
        if should_register_secret_value(&param.value) {
            register_secret_with_mode(&param.value, redactor, true);
        }
    }
    for param in resolved
        .headers
        .iter()
        .filter(|param| param.enabled && param.secret)
    {
        if should_register_secret_value(&param.value) {
            register_secret_with_mode(&param.value, redactor, false);
        }
    }
    if let RequestBody::UrlEncoded { params } = &resolved.body {
        for param in params.iter().filter(|param| param.enabled && param.secret) {
            if should_register_secret_value(&param.value) {
                register_secret_with_mode(&param.value, redactor, true);
            }
        }
    }
    redactor.register_url_encoded_variants_for_existing();
}

fn collect_resolved_secret_query_keys(resolved: &Request) -> HashSet<String> {
    let mut keys = HashSet::new();
    for param in resolved
        .query
        .iter()
        .filter(|param| param.enabled && param.secret)
    {
        if !param.key.is_empty() {
            keys.insert(param.key.clone());
        }
    }
    if let Auth::ApiKey {
        location: ApiKeyLocation::Query,
        key,
        ..
    } = &resolved.auth
    {
        if !key.is_empty() {
            keys.insert(key.clone());
        }
    }
    keys
}

fn collect_resolved_secret_header_names(resolved: &Request) -> HashSet<String> {
    let mut names = HashSet::new();
    for param in resolved
        .headers
        .iter()
        .filter(|param| param.enabled && param.secret)
    {
        let key = param.key.trim();
        if !key.is_empty() {
            names.insert(key.to_ascii_lowercase());
        }
    }
    if let Auth::ApiKey {
        location: ApiKeyLocation::Header,
        key,
        ..
    } = &resolved.auth
    {
        let key = key.trim();
        if !key.is_empty() {
            names.insert(key.to_ascii_lowercase());
        }
    }
    names
}

fn redact_sent_header_value(
    name: &str,
    value: &str,
    secret_header_names: &HashSet<String>,
    redactor: &Redactor,
) -> String {
    if name.eq_ignore_ascii_case("proxy-authorization") {
        return REDACTED_PLACEHOLDER.to_string();
    }
    if name.eq_ignore_ascii_case("cookie") {
        return redact_cookie_header_value(value, redactor);
    }
    if name.eq_ignore_ascii_case("authorization") {
        let trimmed = value.trim_start();
        if trimmed
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("basic "))
            && !trimmed[6..].trim().is_empty()
        {
            return format!("Basic {REDACTED_PLACEHOLDER}");
        }
        if trimmed
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
            && !trimmed[7..].trim().is_empty()
        {
            return format!("Bearer {REDACTED_PLACEHOLDER}");
        }
    }
    if secret_header_names.contains(&name.trim().to_ascii_lowercase()) {
        return if value.trim().is_empty() {
            String::new()
        } else {
            REDACTED_PLACEHOLDER.to_string()
        };
    }
    redactor.redact(value)
}

/// Percent-encode set used when re-encoding a decoded query component after
/// redaction so delimiter characters (`&`, `#`, `=`, spaces) stay safe while
/// keeping `***REDACTED***` readable.
const QUERY_COMPONENT_REENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'&')
    .add(b'\'')
    .add(b'<')
    .add(b'=')
    .add(b'>');

const PATH_SEGMENT_REENCODE_SET: &AsciiSet = &QUERY_COMPONENT_REENCODE_SET.add(b'/');

fn decode_form_component(raw: &str) -> String {
    let plus_as_space = raw.replace('+', " ");
    percent_decode_str(&plus_as_space)
        .decode_utf8_lossy()
        .into_owned()
}

fn key_matches_secret_keys(raw_key: &str, secret_keys: &HashSet<String>) -> bool {
    if secret_keys.is_empty() {
        return false;
    }
    if secret_keys.contains(raw_key) {
        return true;
    }
    if let Ok(pct_decoded) = percent_decode_str(raw_key).decode_utf8() {
        if secret_keys.contains(pct_decoded.as_ref()) {
            return true;
        }
    }
    secret_keys.contains(&decode_form_component(raw_key))
}

fn redact_query_component(raw: &str, redactor: &Redactor) -> Option<String> {
    let redacted_raw = redactor.redact(raw);
    if redacted_raw != raw {
        return Some(redacted_raw);
    }
    if let Ok(pct_decoded) = percent_decode_str(raw).decode_utf8() {
        let redacted_pct = redactor.redact(&pct_decoded);
        if redacted_pct != pct_decoded {
            return Some(
                utf8_percent_encode(&redacted_pct, QUERY_COMPONENT_REENCODE_SET).to_string(),
            );
        }
    }
    let form_decoded = decode_form_component(raw);
    let redacted_form = redactor.redact(&form_decoded);
    if redacted_form != form_decoded {
        let encoded: String = form_urlencoded::byte_serialize(redacted_form.as_bytes()).collect();
        return Some(encoded);
    }
    None
}

fn redact_url_for_summary(
    raw_url: &str,
    secret_query_keys: &HashSet<String>,
    redactor: &Redactor,
) -> String {
    // 1. Scrub any literal userinfo password without decoding or re-encoding
    //    the query string.
    let pre_redacted = match Url::parse(raw_url) {
        Ok(mut parsed) if parsed.password().is_some() => {
            let _ = parsed.set_password(Some(REDACTED_PLACEHOLDER));
            parsed.to_string()
        }
        _ => raw_url.to_string(),
    };

    // 2. Redact the raw URL first so inline query/path/fragment secrets
    //    (including Base64 `+`, `/`, `=` and spaces) are matched before any
    //    `application/x-www-form-urlencoded` decoding turns `+` into space.
    let redacted_raw = redactor.redact(&pre_redacted);

    // 3. Structural fallback for `secret_query_keys`, userinfo passwords, and
    //    mixed percent-encoded/form-encoded components.
    if let Ok(mut parsed) = Url::parse(&redacted_raw) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some(REDACTED_PLACEHOLDER));
        }

        if let Some(raw_query) = parsed.query().map(str::to_string) {
            let mut effective_secret_keys = secret_query_keys.clone();
            for key in secret_query_keys {
                let redacted_key = redactor.redact(key);
                if redacted_key != *key {
                    effective_secret_keys.insert(redacted_key);
                }
            }

            let mut changed = false;
            let mut rebuilt_segments = Vec::new();
            for segment in raw_query.split('&') {
                if let Some((raw_k, raw_v)) = segment.split_once('=') {
                    let is_secret_key = key_matches_secret_keys(raw_k, &effective_secret_keys);
                    let new_k = match redact_query_component(raw_k, redactor) {
                        Some(updated) => {
                            changed = true;
                            updated
                        }
                        None => raw_k.to_string(),
                    };
                    let new_v = if is_secret_key {
                        if raw_v != REDACTED_PLACEHOLDER {
                            changed = true;
                        }
                        REDACTED_PLACEHOLDER.to_string()
                    } else if let Some(updated) = redact_query_component(raw_v, redactor) {
                        changed = true;
                        updated
                    } else {
                        raw_v.to_string()
                    };
                    rebuilt_segments.push(format!("{new_k}={new_v}"));
                } else if let Some(updated) = redact_query_component(segment, redactor) {
                    changed = true;
                    rebuilt_segments.push(updated);
                } else {
                    rebuilt_segments.push(segment.to_string());
                }
            }
            if changed {
                parsed.set_query(Some(&rebuilt_segments.join("&")));
            }
        }

        let raw_path = parsed.path().to_string();
        let mut path_changed = false;
        let mut rebuilt_path = Vec::new();
        for seg in raw_path.split('/') {
            if let Ok(decoded) = percent_decode_str(seg).decode_utf8() {
                let redacted = redactor.redact(&decoded);
                if redacted != decoded {
                    path_changed = true;
                    rebuilt_path.push(
                        utf8_percent_encode(&redacted, PATH_SEGMENT_REENCODE_SET).to_string(),
                    );
                    continue;
                }
            }
            rebuilt_path.push(seg.to_string());
        }
        if path_changed {
            parsed.set_path(&rebuilt_path.join("/"));
        }

        if let Some(frag) = parsed.fragment().map(str::to_string) {
            if let Ok(decoded) = percent_decode_str(&frag).decode_utf8() {
                let redacted = redactor.redact(&decoded);
                if redacted != decoded {
                    parsed.set_fragment(Some(&redacted));
                }
            }
        }

        return redactor.redact(parsed.as_str());
    }

    redacted_raw
}

fn build_sent_request_summary(
    method: HttpMethod,
    final_url: &str,
    outgoing_headers: &[(String, String)],
    secret_query_keys: &HashSet<String>,
    secret_header_names: &HashSet<String>,
    effective_http: &EffectiveHttpOptions,
    redactor: &Redactor,
) -> SentRequestSummary {
    let headers = outgoing_headers
        .iter()
        .map(|(name, value)| {
            (
                redactor.redact(name),
                redact_sent_header_value(name, value, secret_header_names, redactor),
            )
        })
        .collect();
    SentRequestSummary {
        method,
        url: redact_url_for_summary(final_url, secret_query_keys, redactor),
        headers,
        tls_verification_skipped: !effective_http.verify_tls,
        follow_redirects: effective_http.follow_redirects,
    }
}

fn redact_location_for_summary(
    location: &str,
    secret_query_keys: &HashSet<String>,
    redactor: &Redactor,
) -> String {
    if Url::parse(location).is_ok() {
        return redact_url_for_summary(location, secret_query_keys, redactor);
    }
    // Handle relative redirect locations (e.g. `/next?api_key=SECRET`) using a
    // temporary synthetic base so query/path secret scrubbing still applies.
    if let Ok(base) = Url::parse("http://kitepost-relative.invalid/") {
        if let Ok(joined) = base.join(location) {
            let scrubbed = redact_url_for_summary(joined.as_str(), secret_query_keys, redactor);
            if let Some(rel) = scrubbed.strip_prefix("http://kitepost-relative.invalid") {
                return if location.starts_with('/') {
                    rel.to_string()
                } else {
                    rel.trim_start_matches('/').to_string()
                };
            }
        }
    }
    redactor.redact(location)
}

fn diff_variable_keys(
    before: &ScriptVariables,
    after: &ScriptVariables,
    redactor: &Redactor,
) -> Vec<String> {
    let mut changed = BTreeSet::new();
    for (prev, next) in [
        (&before.local, &after.local),
        (&before.environment, &after.environment),
        (&before.collection_variables, &after.collection_variables),
    ] {
        for (key, value) in next {
            if prev.get(key) != Some(value) {
                changed.insert(redactor.redact(key));
            }
        }
        for key in prev.keys() {
            if !next.contains_key(key) {
                changed.insert(redactor.redact(key));
            }
        }
    }
    changed.into_iter().collect()
}

fn redact_hop_record(
    hop: &HttpHopRecord,
    secret_query_keys: &HashSet<String>,
    secret_header_names: &HashSet<String>,
    redactor: &Redactor,
) -> HttpHopRecord {
    let request_headers = hop
        .request_headers
        .iter()
        .map(|(name, value)| {
            (
                redactor.redact(name),
                redact_sent_header_value(name, value, secret_header_names, redactor),
            )
        })
        .collect();
    let response_headers = hop
        .response_headers
        .iter()
        .map(|(name, value)| {
            let safe_name = redactor.redact(name);
            let safe_value = if name.eq_ignore_ascii_case("set-cookie") {
                redact_set_cookie_header_value(value, redactor)
            } else if name.eq_ignore_ascii_case("location") {
                redact_location_for_summary(value, secret_query_keys, redactor)
            } else {
                redactor.redact(value)
            };
            (safe_name, safe_value)
        })
        .collect();
    HttpHopRecord {
        index: hop.index,
        method: hop.method,
        url: redact_url_for_summary(&hop.url, secret_query_keys, redactor),
        tls_verification_skipped: hop.tls_verification_skipped,
        proxy_mode: hop.proxy_mode,
        request_headers,
        attached_cookie_names: hop
            .attached_cookie_names
            .iter()
            .map(|name| redactor.redact(name))
            .collect(),
        status: hop.status,
        status_text: hop.status_text.clone(),
        redirect_location: hop
            .redirect_location
            .as_ref()
            .map(|loc| redact_location_for_summary(loc, secret_query_keys, redactor)),
        response_headers,
        set_cookie_names: hop
            .set_cookie_names
            .iter()
            .map(|name| redactor.redact(name))
            .collect(),
        duration_ms: hop.duration_ms,
        error: hop.error.as_ref().map(|err| redactor.redact(err)),
    }
}

/// Redact every string in an assertion result (used for events and reports).
pub fn redact_assertion(assertion: &AssertionResult, redactor: &Redactor) -> AssertionResult {
    AssertionResult {
        name: redactor.redact(&assertion.name),
        passed: assertion.passed,
        message: assertion.message.as_ref().map(|text| redactor.redact(text)),
        expected: assertion
            .expected
            .as_ref()
            .map(|value| redactor.redact_json(value)),
        actual: assertion
            .actual
            .as_ref()
            .map(|value| redactor.redact_json(value)),
        diff: assertion.diff.as_ref().map(|text| redactor.redact(text)),
    }
}

fn find_request_context(collection: &Collection, request_id: Uuid) -> (String, Vec<Folder>) {
    for flat in collection.flatten_requests() {
        if flat.request.id == request_id {
            return (
                flat.path,
                flat.folders
                    .iter()
                    .map(|folder| (*folder).clone())
                    .collect(),
            );
        }
    }
    (String::new(), Vec::new())
}

async fn run_one(
    collection: &Collection,
    planned: &PlannedRequest,
    config: &RunConfig,
    state: &mut ExecutionState,
    cancel: Option<CancelToken>,
) -> RequestResult {
    let started = Instant::now();
    let mut result = RequestResult::new(planned);
    let folder_refs: Vec<&Folder> = planned.folders.iter().collect();
    let request = &planned.request;

    let effective_http = config
        .http_options
        .with_override(request.http_options.as_ref());
    state.redactor.register_proxy(&effective_http.proxy);

    // Per-request collection overlay: collection variables mutated in-run plus
    // folder variables (outermost → innermost, inner overrides outer).
    let mut initial_collection_layer = state.collection.clone();
    for folder in &planned.folders {
        for variable in &folder.variables {
            if variable.enabled && !variable.key.is_empty() {
                initial_collection_layer.insert(variable.key.clone(), variable.value.clone());
            }
        }
    }
    let mut ctx = ScriptContext {
        variables: ScriptVariables {
            local: state.local.clone(),
            environment: state.environment.clone(),
            collection_variables: initial_collection_layer.clone(),
        },
        response: None,
        request_should_send: true,
    };

    let mut timeline = RequestTimeline::default();

    'flow: {
        // 1. Pre-request scripts (collection -> folders -> request).
        let pre_scripts =
            collect_scripts_for_layers(collection, &folder_refs, request, ScriptStage::PreRequest);
        let pre_vars_before = ctx.variables.clone();
        let pre =
            run_pre_request_scripts(&pre_scripts, &mut ctx, &planned.path, &config.script_config);
        result.assertions.extend(pre.assertions.clone());
        merge_state_from_ctx(state, &ctx, &initial_collection_layer);
        if pre.executed_scripts > 0 {
            timeline.pre_script = Some(ScriptTimelineStage {
                executed_scripts: pre.executed_scripts,
                duration_ms: pre.duration_ms,
                error_count: usize::from(pre.failure.is_some()),
                changed_variable_keys: diff_variable_keys(
                    &pre_vars_before,
                    &ctx.variables,
                    &state.redactor,
                ),
                assertions_passed: pre.passed_assertions(),
                assertions_failed: pre.failed_assertions(),
            });
        }
        if let Some(failure) = pre.failure.clone() {
            result.script_errors.push(failure);
            timeline.error_stage = Some("pre_script".to_string());
            break 'flow;
        }
        if !ctx.request_should_send {
            result.error = Some(
                KitepostError::new(ErrorKind::Script, "前置脚本阻止发送请求")
                    .with_path(planned.path.clone())
                    .with_stage("pre-request"),
            );
            timeline.error_stage = Some("pre_script".to_string());
            break 'flow;
        }

        // 2. Single-pass template resolution + auth inheritance + request
        //    preparation. Register raw non-template literals first so any
        //    resolution error is also scrubbed, then register the exact
        //    single-pass resolved secret values (eliminating dynamic variable
        //    double-evaluation mismatches).
        let effective_auth = resolve_auth(collection, &folder_refs, request);
        let scope = scope_from_variables(&ctx.variables);
        register_raw_request_literal_secrets(request, &effective_auth, &mut state.redactor);
        state.redactor.register_url_encoded_variants_for_existing();

        let (resolved, resolved_secret_vars) = match resolve_request_with_secrets(
            request,
            &effective_auth,
            &scope,
            &state.secret_names,
        ) {
            Ok(pair) => pair,
            Err(error) => {
                result.error = Some(error.redacted(&state.redactor));
                timeline.error_stage = Some("prepare".to_string());
                break 'flow;
            }
        };

        register_resolved_request_secrets(
            &effective_auth,
            &resolved,
            &resolved_secret_vars,
            &mut state.redactor,
        );
        let secret_query_keys = collect_resolved_secret_query_keys(&resolved);
        let secret_header_names = collect_resolved_secret_header_names(&resolved);

        let prepared = match prepare_resolved_request(resolved) {
            Ok(prepared) => prepared,
            Err(error) => {
                result.error = Some(error.redacted(&state.redactor));
                timeline.error_stage = Some("prepare".to_string());
                break 'flow;
            }
        };

        // Register encoded Basic auth payload so it cannot leak in sent_request,
        // timeline or logs.
        if matches!(effective_auth, Auth::Basic { .. }) {
            for (name, value) in &prepared.headers {
                if name.eq_ignore_ascii_case("authorization") {
                    let trimmed = value.trim_start();
                    if trimmed
                        .get(..6)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("basic "))
                    {
                        let encoded = trimmed[6..].trim();
                        if !encoded.is_empty() {
                            state.redactor.register_value(encoded);
                        }
                    }
                }
            }
        }

        // 3. HTTP send with timeout, cooperative cancellation, hop-by-hop
        //    redirects, RFC 6265 Cookie Jar linkage and per-hop timeline.
        if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            result.status = RequestStatus::Cancelled;
            result.error = Some(cancelled_error());
            timeline.error_stage = Some("http".to_string());
            break 'flow;
        }
        let mut options = SendOptions::from_effective(&effective_http);
        options.timeout_ms = config.timeout_ms;
        options.cancel = cancel.clone();
        options.extra_root_certs_der = config.extra_root_certs_der.clone();

        result.request_sent = true;
        let (send_result, raw_hops) = send_prepared_with_timeline(
            &prepared,
            &options,
            Some(&mut state.cookie_jar),
            effective_http.auto_send_cookies,
            effective_http.auto_store_cookies,
        )
        .await;

        state.cookie_jar.register_secrets(&mut state.redactor);
        state.redactor.register_url_encoded_variants_for_existing();
        timeline.hops = raw_hops
            .iter()
            .map(|hop| {
                redact_hop_record(
                    hop,
                    &secret_query_keys,
                    &secret_header_names,
                    &state.redactor,
                )
            })
            .collect();

        let outcome = match send_result {
            Ok(outcome) => outcome,
            Err(error) => {
                if let Some(last_hop) = raw_hops.last() {
                    result.sent_request = Some(build_sent_request_summary(
                        last_hop.method,
                        &last_hop.url,
                        &last_hop.request_headers,
                        &secret_query_keys,
                        &secret_header_names,
                        &effective_http,
                        &state.redactor,
                    ));
                } else {
                    result.sent_request = Some(build_sent_request_summary(
                        prepared.method,
                        &prepared.url,
                        &prepared.headers,
                        &secret_query_keys,
                        &secret_header_names,
                        &effective_http,
                        &state.redactor,
                    ));
                }
                result.status = if error.kind == ErrorKind::Cancelled {
                    RequestStatus::Cancelled
                } else {
                    RequestStatus::Failed
                };
                result.error = Some(error.redacted(&state.redactor));
                timeline.error_stage = Some("http".to_string());
                break 'flow;
            }
        };

        let response = outcome.response;

        result.sent_request = Some(build_sent_request_summary(
            outcome.final_method,
            &response.url,
            &outcome.final_headers,
            &secret_query_keys,
            &secret_header_names,
            &effective_http,
            &state.redactor,
        ));
        result.http_status = Some(response.status);
        ctx.set_response(ScriptResponse::new(
            response.status,
            response.headers.clone(),
            response.text(),
        ));
        result.response = Some(response);

        // 4. Post-response scripts and assertions (response is retained even if
        //    a script fails, but the request does not count as passed).
        let post_scripts = collect_scripts_for_layers(
            collection,
            &folder_refs,
            request,
            ScriptStage::PostResponse,
        );
        let post_vars_before = ctx.variables.clone();
        let post = run_post_response_scripts(
            &post_scripts,
            &mut ctx,
            &planned.path,
            &config.script_config,
        );
        result.assertions.extend(post.assertions.clone());
        merge_ctx_into_state_after_post(state, &ctx, &initial_collection_layer);
        if post.executed_scripts > 0 {
            timeline.post_script = Some(ScriptTimelineStage {
                executed_scripts: post.executed_scripts,
                duration_ms: post.duration_ms,
                error_count: usize::from(post.failure.is_some()),
                changed_variable_keys: diff_variable_keys(
                    &post_vars_before,
                    &ctx.variables,
                    &state.redactor,
                ),
                assertions_passed: post.passed_assertions(),
                assertions_failed: post.failed_assertions(),
            });
        }
        if let Some(failure) = post.failure.clone() {
            result.script_errors.push(failure);
            result.status = RequestStatus::Failed;
            timeline.error_stage = Some("post_script".to_string());
            break 'flow;
        }
        result.status = if post.passed && !result.has_failed_assertions() {
            RequestStatus::Passed
        } else {
            RequestStatus::Failed
        };
    }

    result.duration_ms = started.elapsed().as_millis() as u64;
    timeline.total_duration_ms = result.duration_ms;
    result.timeline = Some(timeline);
    result
}

/// Execute one request through the same pipeline used by batch runs,
/// optionally seeding and updating a caller-managed [`CookieJar`].
pub async fn execute_single_request_with_cookies(
    collection: &Collection,
    environment: Option<&Environment>,
    request: &Request,
    config: &RunConfig,
    cookie_jar: Option<&mut CookieJar>,
    cancel: Option<CancelToken>,
) -> RequestResult {
    let (path, folders) = find_request_context(collection, request.id);
    let path = if path.is_empty() {
        format!("{} / {}", collection.name, request.name)
    } else {
        path
    };
    let planned = PlannedRequest {
        request_id: request.id,
        name: request.name.clone(),
        path,
        request: request.clone(),
        folders,
    };
    let mut state = ExecutionState::new(collection, environment, config);
    if let Some(jar) = cookie_jar.as_deref() {
        state.cookie_jar = jar.clone();
        state.cookie_jar.register_secrets(&mut state.redactor);
    }
    let result = run_one(collection, &planned, config, &mut state, cancel).await;
    if let Some(jar) = cookie_jar {
        *jar = state.cookie_jar;
    }
    result
}

/// Execute one request through the same pipeline used by batch runs:
/// pre-request scripts → variable resolution → auth inheritance → HTTP →
/// post-response scripts/assertions. The run-local variable scope is fresh for
/// this single request.
pub async fn execute_single_request(
    collection: &Collection,
    environment: Option<&Environment>,
    request: &Request,
    config: &RunConfig,
    cancel: Option<CancelToken>,
) -> RequestResult {
    execute_single_request_with_cookies(collection, environment, request, config, None, cancel)
        .await
}

/// Blocking wrapper around [`execute_single_request`] that creates its own
/// runtime on a helper thread so it is safe to call from async contexts too.
pub fn execute_single_request_blocking(
    collection: &Collection,
    environment: Option<&Environment>,
    request: &Request,
    config: &RunConfig,
    cancel: Option<CancelToken>,
) -> Result<RequestResult> {
    std::thread::scope(|scope| {
        let handle = scope.spawn(move || -> Result<RequestResult> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| KitepostError::internal(format!("创建异步运行时失败: {error}")))?;
            Ok(runtime.block_on(execute_single_request(
                collection,
                environment,
                request,
                config,
                cancel,
            )))
        });
        match handle.join() {
            Ok(result) => result,
            Err(_) => Err(KitepostError::internal("请求执行线程异常终止")),
        }
    })
}

// ---------------------------------------------------------------------------
// Batch run
// ---------------------------------------------------------------------------

/// Execute a planned batch serially in saved order.
///
/// `handle` lets callers query progress, receive events and stop the run.
/// Every request produces a [`RequestResult`]; requests skipped after a stop
/// are marked [`RequestStatus::NotExecuted`].
pub async fn run_batch(plan: &RunPlan, handle: Option<RunHandle>) -> RunReport {
    let handle = handle.unwrap_or_default();
    let run_id = plan.run_id;
    let total = plan.requests.len();
    let started = Instant::now();
    let started_at_ms = now_ms();
    handle.begin(run_id, total);

    let collection = &plan.collection;
    let environment = plan.environment.as_ref();
    let mut state = ExecutionState::new(collection, environment, &plan.config);
    let mut results: Vec<RequestResult> = Vec::with_capacity(total);
    let mut history_entries: Vec<HistoryEntry> = Vec::new();

    for (index, planned) in plan.requests.iter().enumerate() {
        if handle.is_stopped() {
            let result = RequestResult::not_executed(planned);
            handle.record(run_id, &result);
            results.push(result);
            continue;
        }

        handle.emit(RunEvent::RequestStarted {
            run_id,
            index,
            request_id: planned.request_id,
            path: planned.path.clone(),
        });
        handle.set_current(run_id, index, &planned.path);

        let result = run_one(
            collection,
            planned,
            &plan.config,
            &mut state,
            Some(handle.cancel_token()),
        )
        .await;

        // Emit assertion events with secret values redacted.
        for assertion in &result.assertions {
            handle.emit(RunEvent::AssertionResult {
                run_id,
                request_id: result.request_id,
                path: result.path.clone(),
                assertion: redact_assertion(assertion, &state.redactor),
            });
        }
        handle.emit(RunEvent::RequestFinished {
            run_id,
            request_id: result.request_id,
            path: result.path.clone(),
            status: result.status,
            http_status: result.http_status,
            duration_ms: result.duration_ms,
        });

        if result.request_sent {
            let mut entry =
                HistoryEntry::new(now_ms(), planned.path.clone(), planned.request.clone());
            entry.collection_id = Some(plan.collection.id);
            entry.environment_id = plan.environment.as_ref().map(|env| env.id);
            entry.status_code = result.http_status;
            entry.duration_ms = Some(result.duration_ms);
            history_entries.push(entry);
        }

        handle.record(run_id, &result);
        results.push(result);
    }

    let stopped = results.iter().any(|result| {
        result.status == RequestStatus::Cancelled || result.status == RequestStatus::NotExecuted
    });
    let summary = RunSummary::from_results(&results);
    let duration_ms = started.elapsed().as_millis() as u64;
    handle.finish(run_id);

    RunReport {
        run_id,
        collection_id: plan.collection.id,
        collection_name: plan.collection.name.clone(),
        environment_id: plan.environment.as_ref().map(|env| env.id),
        environment_name: plan.environment.as_ref().map(|env| env.name.clone()),
        folder: plan.folder.clone(),
        started_at_ms,
        duration_ms,
        stopped,
        summary,
        requests: results,
        redactor: state.redactor,
        history_entries,
        cookie_jar: state.cookie_jar,
    }
}

fn run_batch_blocking_inner(plan: &RunPlan, interruptible: bool) -> Result<RunReport> {
    std::thread::scope(|scope| {
        let handle = scope.spawn(move || -> Result<RunReport> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| KitepostError::internal(format!("创建异步运行时失败: {error}")))?;
            Ok(runtime.block_on(async {
                if interruptible {
                    let control = RunHandle::new();
                    let stop_handle = control.clone();
                    let watcher = tokio::spawn(async move {
                        if tokio::signal::ctrl_c().await.is_ok() {
                            stop_handle.stop();
                        }
                    });
                    let report = run_batch(plan, Some(control)).await;
                    watcher.abort();
                    report
                } else {
                    run_batch(plan, None).await
                }
            }))
        });
        match handle.join() {
            Ok(result) => result,
            Err(_) => Err(KitepostError::internal("批量运行线程异常终止")),
        }
    })
}

/// Blocking batch runner (safe from synchronous CLI code and async tests).
pub fn run_batch_blocking(plan: &RunPlan) -> Result<RunReport> {
    run_batch_blocking_inner(plan, false)
}

/// Blocking batch runner that additionally listens for Ctrl+C and stops the
/// run (cancelling the in-flight request and marking the rest `not_executed`).
pub fn run_batch_blocking_interruptible(plan: &RunPlan) -> Result<RunReport> {
    run_batch_blocking_inner(plan, true)
}

/// Failure categories present in a report, used by the report module to
/// compute the stable CLI exit code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FailureKinds {
    pub script: bool,
    pub request_failed: bool,
    pub missing_variable: bool,
    pub assertion: bool,
}

/// Inspect every request result of a report and collect the failure categories.
pub fn classify_failure_kinds(report: &RunReport) -> FailureKinds {
    let mut kinds = FailureKinds::default();
    for request in &report.requests {
        if !request.script_errors.is_empty() {
            kinds.script = true;
        }
        if request.status == RequestStatus::Cancelled {
            kinds.request_failed = true;
        }
        if let Some(error) = &request.error {
            match error.kind {
                ErrorKind::Script => kinds.script = true,
                ErrorKind::Http | ErrorKind::Timeout | ErrorKind::Tls | ErrorKind::Cancelled => {
                    kinds.request_failed = true
                }
                ErrorKind::MissingVariable
                | ErrorKind::Template
                | ErrorKind::Auth
                | ErrorKind::Input => kinds.missing_variable = true,
                ErrorKind::NotFound
                | ErrorKind::Conflict
                | ErrorKind::CorruptData
                | ErrorKind::Io
                | ErrorKind::Unsupported
                | ErrorKind::Internal => kinds.request_failed = true,
            }
        }
        if request.has_failed_assertions() {
            kinds.assertion = true;
        }
    }
    if report.stopped
        && report
            .requests
            .iter()
            .any(|request| request.status == RequestStatus::NotExecuted)
    {
        kinds.request_failed = true;
    }
    kinds
}

/// Persist the history snapshots collected by a run. Each snapshot is sanitized
/// with both the workspace's secret variables and the run's runtime redactor,
/// so runtime-injected secrets (`--secret`) never appear on disk.
pub fn record_run_history(workspace: &mut Workspace, report: &RunReport) -> Result<usize> {
    let mut recorded = 0usize;
    for entry in &report.history_entries {
        workspace.record_history_with_redactor(entry.clone(), &report.redactor)?;
        recorded += 1;
    }
    Ok(recorded)
}

/// Record a single request result into the workspace history. Convenience for
/// the desktop single-send path (which does not build a full [`RunReport`]).
pub fn record_single_history(
    workspace: &mut Workspace,
    collection: &Collection,
    environment: Option<&Environment>,
    request: &Request,
    result: &RequestResult,
    extra_redactor: &Redactor,
) -> Result<Option<HistoryEntry>> {
    if !result.request_sent {
        return Ok(None);
    }
    let mut redactor = Redactor::new();
    redactor.register_collection(collection);
    if let Some(environment) = environment {
        redactor.register_environment(environment);
    }
    redactor.merge(extra_redactor);
    let mut entry = HistoryEntry::new(now_ms(), result.path.clone(), request.clone());
    entry.collection_id = Some(collection.id);
    entry.environment_id = environment.map(|env| env.id);
    entry.status_code = result.http_status;
    entry.duration_ms = Some(result.duration_ms);
    Ok(Some(
        workspace.record_history_with_redactor(entry, &redactor)?,
    ))
}
