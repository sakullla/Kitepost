//! Desktop backend service layer.
//!
//! `AppService` is the single place where the Tauri backend touches
//! `kitepost-core`. Every command in `commands.rs` is a thin adapter over the
//! methods here, so all validation, variable resolution, scripting, HTTP
//! sending, assertions, imports/exports and reports are delegated to the core
//! crate (R8/R10). The service deliberately knows nothing about Tauri and can be
//! unit-tested with a plain `EventSink` implementation.
//!
//! Key behaviours implemented in this layer (task T6):
//!
//! * Every send carries a frontend-generated `request_seq` and `request_id`.
//!   Only a send whose `request_seq` is still the latest started sequence may
//!   become the current result; superseded/cancelled late results are returned
//!   as `accepted: false` with no result and never overwrite `current_result`
//!   or the `single_request_result` event stream.
//! * Errors are surfaced with the shared [`ErrorKind`] classification and are
//!   redacted with the workspace + request redactor before leaving the service.
//! * Batch runs execute through `kitepost_core::runner::run_batch`, forward all
//!   progress events, expose progress/result queries and support stopping the
//!   in-flight request (remaining requests are marked `not_executed` by core).
//! * Import/export/cURL results come straight from `kitepost-core`, preserving
//!   warnings, the cURL `blocked` flag, conflict and corrupt-file errors.
//! * Logs, events, errors and history never contain registered secret values.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use kitepost_core::auth::{register_auth_secrets, resolve_auth};
use kitepost_core::curl::{
    export_curl_with_options as core_export_curl_with_options, import_curl as core_import_curl,
    CurlExportOptions, CurlWarning,
};
use kitepost_core::error::{ErrorKind, KitepostError, Result};
use kitepost_core::http::{CancelToken, HttpResponse};
use kitepost_core::import_postman::{
    export_collection_json_with_options, export_environment_json_with_options,
    import_environment_json, import_postman_json, ExportOptions, ImportWarning, PostmanImport,
};
use kitepost_core::model::{
    Collection, Environment, Folder, HistoryEntry, HttpMethod, Item, Param, Request, RequestBody,
    Settings, UnknownFieldWarning,
};
use kitepost_core::redact::{Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::report::classify_exit;
use kitepost_core::runner::{
    plan_run, record_run_history, redact_assertion, run_batch, RequestResult, RequestStatus,
    RunConfig, RunEvent, RunHandle, RunProgress, RunReport, RunSummary,
};
use kitepost_core::script::{AssertionResult, ScriptFailure};
use kitepost_core::store::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

/// Maximum number of redacted service log entries kept in memory.
const MAX_LOG_ENTRIES: usize = 500;

/// Bound retained batch reports without touching persisted request history.
const MAX_COMPLETED_RUNS: usize = 32;

/// Tauri event names emitted by the service.
pub const EVENT_SINGLE_REQUEST_STARTED: &str = "single_request_started";
pub const EVENT_SINGLE_REQUEST_RESULT: &str = "single_request_result";
pub const EVENT_RUN_STARTED: &str = "run_started";
pub const EVENT_REQUEST_STARTED: &str = "request_started";
pub const EVENT_ASSERTION_RESULT: &str = "assertion_result";
pub const EVENT_REQUEST_FINISHED: &str = "request_finished";
pub const EVENT_RUN_PROGRESS: &str = "run_progress";
pub const EVENT_RUN_FINISHED: &str = "run_finished";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn default_true() -> bool {
    true
}

// ---------------------------------------------------------------------------
// Event sink abstraction
// ---------------------------------------------------------------------------

/// Receives backend events. Production uses a Tauri `AppHandle` emitter; tests
/// use an in-memory recorder. Payloads are already redacted and JSON-ready.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: &str, payload: Value);
}

/// Event sink that discards every event (used by tests that only inspect
/// return values).
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn emit(&self, _event: &str, _payload: Value) {}
}

// ---------------------------------------------------------------------------
// Serializable DTOs shared with the frontend
// ---------------------------------------------------------------------------

/// Where the desktop workspace lives on disk (also accepted by
/// `kitepost run --workspace <dir>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataDirInfo {
    pub data_dir: String,
    pub workspace_dir: String,
}

/// Full workspace snapshot for initial UI load.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub data_dir: String,
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    pub warnings: Vec<UnknownFieldWarning>,
}

/// Redacted backend log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_ms: u64,
    pub level: String,
    pub message: String,
}

/// Captured HTTP response as exposed to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponsePayload {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body_text: String,
    pub body_len: usize,
    pub body_is_utf8: bool,
    /// Parsed JSON body when the response is valid JSON (for the UI's
    /// formatted/raw toggle). `None` for non-JSON responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_json: Option<Value>,
    pub url: String,
    pub duration_ms: u64,
}

impl ResponsePayload {
    pub fn from_response(response: &HttpResponse) -> Self {
        let body_text = response.text();
        let body_is_utf8 = std::str::from_utf8(&response.body).is_ok();
        let body_json = serde_json::from_slice::<Value>(&response.body).ok();
        Self {
            status: response.status,
            status_text: response.status_text.clone(),
            headers: response.headers.clone(),
            body_text,
            body_len: response.body.len(),
            body_is_utf8,
            body_json,
            url: response.url.clone(),
            duration_ms: response.duration_ms,
        }
    }
}

/// One request result (single send or one entry of a batch run).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestResultDto {
    pub request_id: Uuid,
    pub name: String,
    pub path: String,
    pub method: HttpMethod,
    pub status: RequestStatus,
    pub request_sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub duration_ms: u64,
    #[serde(default)]
    pub assertions: Vec<AssertionResult>,
    #[serde(default)]
    pub script_errors: Vec<ScriptFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<KitepostError>,
    /// Raw response for the desktop response panel. Never persisted or put in
    /// reports; only present for single-request sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<ResponsePayload>,
}

fn redact_script_failure(failure: &ScriptFailure, redactor: &Redactor) -> ScriptFailure {
    ScriptFailure {
        kind: failure.kind,
        message: redactor.redact(&failure.message),
        path: redactor.redact(&failure.path),
        stage: failure.stage,
        call: failure.call.as_ref().map(|call| redactor.redact(call)),
        script_index: failure.script_index,
        script_label: failure
            .script_label
            .as_ref()
            .map(|label| redactor.redact(label)),
    }
}

impl RequestResultDto {
    pub fn from_result(
        result: &RequestResult,
        redactor: &Redactor,
        include_response: bool,
    ) -> Self {
        Self {
            request_id: result.request_id,
            name: redactor.redact(&result.name),
            path: redactor.redact(&result.path),
            method: result.method,
            status: result.status,
            request_sent: result.request_sent,
            http_status: result.http_status,
            duration_ms: result.duration_ms,
            assertions: result
                .assertions
                .iter()
                .map(|assertion| redact_assertion(assertion, redactor))
                .collect(),
            script_errors: result
                .script_errors
                .iter()
                .map(|failure| redact_script_failure(failure, redactor))
                .collect(),
            error: result
                .error
                .as_ref()
                .map(|error| error.clone().redacted(redactor)),
            response: if include_response {
                result
                    .response
                    .as_ref()
                    .map(ResponsePayload::from_response)
            } else {
                None
            },
        }
    }
}

/// Result of a single-request send command.
///
/// `accepted == true` means this sequence is still the current request and
/// `result` is populated (including cancellation / connection failures as
/// typed `result.error`). `accepted == false` means the request was superseded
/// by a newer `request_seq` before finishing; the late result is intentionally
/// discarded (`result == None`, `dropped_reason == Some("superseded")`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendResponse {
    pub request_seq: u64,
    pub request_id: Uuid,
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RequestResultDto>,
}

/// Payload of `single_request_result` events (same shape as [`SendResponse`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SingleRequestResultEvent {
    pub request_seq: u64,
    pub request_id: Uuid,
    pub accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RequestResultDto>,
}

/// Redacted final result of a batch run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResultDto {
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
    pub stopped: bool,
    pub summary: RunSummary,
    pub requests: Vec<RequestResultDto>,
    pub exit_code: i32,
    pub exit_reason: String,
    pub finished: bool,
}

/// Response of `start_run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRunResponse {
    pub run_id: Uuid,
    pub total: usize,
}

/// Currently active run (for UI restore / progress polling).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveRunInfo {
    pub run_id: Uuid,
    pub progress: RunProgress,
}

/// Kind of imported Postman document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    Collection,
    Environment,
}

/// Result of importing a Postman collection or environment file. Warnings are
/// passed through unchanged from `kitepost-core`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportResultDto {
    pub kind: ImportKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Environment>,
    pub warnings: Vec<ImportWarning>,
    pub saved: bool,
}

/// Result of exporting a collection or environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPayload {
    pub file_name: String,
    pub content: String,
    pub include_secrets: bool,
}

/// Result of importing a cURL command. `warnings` and `blocked` mirror
/// `kitepost_core::curl::CurlImport` exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurlImportDto {
    pub request: Request,
    pub warnings: Vec<CurlWarning>,
    pub blocked: bool,
}

/// Result of duplicating an item, returning the updated collection and the new
/// copy (with fresh IDs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemMutation {
    pub collection: Collection,
    pub item: Item,
}

// ---------------------------------------------------------------------------
// Command argument structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GetByIdArgs {
    pub id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateCollectionArgs {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveCollectionArgs {
    pub collection: Collection,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RenameCollectionArgs {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateFolderArgs {
    pub collection_id: Uuid,
    #[serde(default)]
    pub parent_folder_id: Option<Uuid>,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveFolderArgs {
    pub collection_id: Uuid,
    pub folder: Folder,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeleteFolderArgs {
    pub collection_id: Uuid,
    pub folder_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateRequestArgs {
    pub collection_id: Uuid,
    #[serde(default)]
    pub parent_folder_id: Option<Uuid>,
    pub name: String,
    #[serde(default)]
    pub method: Option<HttpMethod>,
    #[serde(default)]
    pub url: Option<String>,
    /// Persist a complete imported or unsaved request in a single workspace write.
    #[serde(default)]
    pub draft: Option<Request>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveRequestArgs {
    pub collection_id: Uuid,
    pub request: Request,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeleteRequestArgs {
    pub collection_id: Uuid,
    pub request_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DuplicateItemArgs {
    pub collection_id: Uuid,
    pub item_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MoveItemArgs {
    pub collection_id: Uuid,
    pub item_id: Uuid,
    #[serde(default)]
    pub target_folder_id: Option<Uuid>,
    /// Target position within the destination container; `None` appends.
    #[serde(default)]
    pub target_index: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateEnvironmentArgs {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveEnvironmentArgs {
    pub environment: Environment,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetActiveEnvironmentArgs {
    #[serde(default)]
    pub environment_id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveSettingsArgs {
    pub settings: Settings,
}

/// Arguments for sending one request.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SendRequestArgs {
    /// Monotonically increasing frontend sequence number.
    pub request_seq: u64,
    /// Identifier correlating the request with results and events. Also used as
    /// the request's model id for path/script resolution.
    pub request_id: Uuid,
    /// The (possibly unsaved) request definition to send.
    pub request: Request,
    /// Collection providing variables, auth inheritance and scripts. When
    /// omitted a minimal temporary collection context is used.
    #[serde(default)]
    pub collection_id: Option<Uuid>,
    #[serde(default)]
    pub environment_id: Option<Uuid>,
    /// Per-send timeout override in milliseconds. Falls back to the workspace
    /// default timeout.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CancelRequestArgs {
    pub request_seq: u64,
    pub request_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StartRunArgs {
    pub collection_id: Uuid,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub environment_id: Option<Uuid>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RunIdArgs {
    pub run_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TextArgs {
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PathArgs {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportCollectionArgs {
    pub collection_id: Uuid,
    #[serde(default)]
    pub include_secrets: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportEnvironmentArgs {
    pub environment_id: Uuid,
    #[serde(default)]
    pub include_secrets: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WriteTextFileArgs {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ImportCurlArgs {
    pub command: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportCurlArgs {
    pub request: Request,
    #[serde(default = "default_true")]
    pub redact_secrets: bool,
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

struct ActiveSend {
    request_seq: u64,
    request_id: Uuid,
    cancel: CancelToken,
}

struct RunRecord {
    handle: RunHandle,
    finished: bool,
    result: Option<RunResultDto>,
    final_progress: Option<RunProgress>,
    error_message: Option<String>,
}

struct ServiceState {
    workspace: Workspace,
    latest_send_seq: Option<u64>,
    active_send: Option<ActiveSend>,
    current_result: Option<SendResponse>,
    runs: HashMap<Uuid, RunRecord>,
    completed_runs: VecDeque<Uuid>,
    active_run: Option<Uuid>,
    logs: VecDeque<LogEntry>,
}

impl ServiceState {
    fn finish_run(&mut self, run_id: Uuid) {
        if self.active_run == Some(run_id) {
            self.active_run = None;
        }
        self.completed_runs.push_back(run_id);
        if self.completed_runs.len() > MAX_COMPLETED_RUNS {
            if let Some(oldest) = self.completed_runs.pop_front() {
                self.runs.remove(&oldest);
            }
        }
    }

    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        if self.logs.len() >= MAX_LOG_ENTRIES {
            self.logs.pop_front();
        }
        self.logs.push_back(LogEntry {
            timestamp_ms: now_ms(),
            level: level.to_string(),
            message: message.into(),
        });
    }
}

struct ServiceInner {
    root: PathBuf,
    state: Mutex<ServiceState>,
    sink: Arc<dyn EventSink>,
}

/// Backend service shared by every Tauri command. Cheap to clone (inner `Arc`).
#[derive(Clone)]
pub struct AppService {
    inner: Arc<ServiceInner>,
}

impl AppService {
    /// Open (or initialise) a workspace at `root` and attach an event sink.
    pub fn open(root: impl AsRef<Path>, sink: Arc<dyn EventSink>) -> Result<Self> {
        let workspace = Workspace::open(root.as_ref())?;
        let root = workspace.root().to_path_buf();
        Ok(Self {
            inner: Arc::new(ServiceInner {
                root,
                state: Mutex::new(ServiceState {
                    workspace,
                    latest_send_seq: None,
                    active_send: None,
                    current_result: None,
                    runs: HashMap::new(),
                    completed_runs: VecDeque::new(),
                    active_run: None,
                    logs: VecDeque::new(),
                }),
                sink,
            }),
        })
    }

    /// Open a workspace without an event sink (convenience for tests/tools).
    pub fn open_silent(root: impl AsRef<Path>) -> Result<Self> {
        Self::open(root, Arc::new(NoopEventSink))
    }

    fn lock(&self) -> MutexGuard<'_, ServiceState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit(&self, event: &str, payload: Value) {
        self.inner.sink.emit(event, payload);
    }

    /// Workspace root directory.
    pub fn root(&self) -> PathBuf {
        self.inner.root.clone()
    }

    pub fn data_dir_info(&self) -> DataDirInfo {
        let path = self.inner.root.display().to_string();
        DataDirInfo {
            data_dir: path.clone(),
            workspace_dir: path,
        }
    }

    pub fn workspace_snapshot(&self) -> WorkspaceSnapshot {
        let state = self.lock();
        WorkspaceSnapshot {
            data_dir: self.inner.root.display().to_string(),
            collections: state.workspace.collections().to_vec(),
            environments: state.workspace.environments().to_vec(),
            settings: state.workspace.settings().clone(),
            history: state
                .workspace
                .history_newest_first()
                .into_iter()
                .cloned()
                .collect(),
            warnings: state.workspace.warnings().to_vec(),
        }
    }

    pub fn logs(&self) -> Vec<LogEntry> {
        self.lock().logs.iter().cloned().collect()
    }

    // -----------------------------------------------------------------
    // Collections / folders / requests
    // -----------------------------------------------------------------

    pub fn list_collections(&self) -> Vec<Collection> {
        self.lock().workspace.collections().to_vec()
    }

    pub fn get_collection(&self, id: Uuid) -> Result<Collection> {
        self.lock()
            .workspace
            .collection(id)
            .cloned()
            .ok_or_else(|| KitepostError::not_found(format!("集合不存在: {id}")))
    }

    pub fn create_collection(&self, args: CreateCollectionArgs) -> Result<Collection> {
        let mut collection = Collection::new(args.name);
        collection.description = args.description.filter(|text| !text.is_empty());
        let mut state = self.lock();
        state.workspace.save_collection(collection.clone())?;
        state.push_log("info", format!("创建集合 {}", collection.id));
        Ok(collection)
    }

    pub fn save_collection(&self, collection: Collection) -> Result<Collection> {
        let mut state = self.lock();
        state.workspace.save_collection(collection.clone())?;
        state.push_log("info", format!("保存集合 {}", collection.id));
        Ok(collection)
    }

    pub fn rename_collection(&self, id: Uuid, name: String) -> Result<Collection> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(id)
            .cloned()
            .ok_or_else(|| KitepostError::not_found(format!("集合不存在: {id}")))?;
        collection.name = name;
        state.workspace.save_collection(collection.clone())?;
        state.push_log("info", format!("重命名集合 {}", id));
        Ok(collection)
    }

    pub fn delete_collection(&self, id: Uuid) -> Result<()> {
        let mut state = self.lock();
        state.workspace.delete_collection(id)?;
        state.push_log("info", format!("删除集合 {}", id));
        Ok(())
    }

    pub fn create_folder(&self, args: CreateFolderArgs) -> Result<Folder> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let folder = Folder::new(args.name);
        insert_into_container(
            &mut collection.items,
            args.parent_folder_id,
            Item::Folder(folder.clone()),
        )?;
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("创建文件夹 {}", folder.id));
        Ok(folder)
    }

    pub fn save_folder(&self, args: SaveFolderArgs) -> Result<Folder> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        if !replace_folder(&mut collection.items, &args.folder) {
            return Err(KitepostError::not_found(format!(
                "文件夹不存在: {}",
                args.folder.id
            )));
        }
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("保存文件夹 {}", args.folder.id));
        Ok(args.folder)
    }

    pub fn delete_folder(&self, args: DeleteFolderArgs) -> Result<()> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        if remove_item(&mut collection.items, args.folder_id).is_none() {
            return Err(KitepostError::not_found(format!(
                "文件夹不存在: {}",
                args.folder_id
            )));
        }
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("删除文件夹 {}", args.folder_id));
        Ok(())
    }

    pub fn create_request(&self, args: CreateRequestArgs) -> Result<Request> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let request = match args.draft {
            Some(draft) => Request {
                id: Uuid::new_v4(),
                name: args.name,
                ..draft
            },
            None => Request::new(
                args.name,
                args.method.unwrap_or(HttpMethod::Get),
                args.url.unwrap_or_default(),
            ),
        };
        insert_into_container(
            &mut collection.items,
            args.parent_folder_id,
            Item::Request(request.clone()),
        )?;
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("创建请求 {}", request.id));
        Ok(request)
    }

    pub fn save_request(&self, args: SaveRequestArgs) -> Result<Request> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        if !replace_request(&mut collection.items, &args.request) {
            return Err(KitepostError::not_found(format!(
                "请求不存在: {}",
                args.request.id
            )));
        }
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("保存请求 {}", args.request.id));
        Ok(args.request)
    }

    pub fn delete_request(&self, args: DeleteRequestArgs) -> Result<()> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        match remove_item(&mut collection.items, args.request_id) {
            Some(Item::Request(_)) => {}
            _ => {
                return Err(KitepostError::not_found(format!(
                    "请求不存在: {}",
                    args.request_id
                )));
            }
        }
        state.workspace.save_collection(collection)?;
        state.push_log("info", format!("删除请求 {}", args.request_id));
        Ok(())
    }

    pub fn duplicate_item(&self, args: DuplicateItemArgs) -> Result<ItemMutation> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let original = find_item(&collection.items, args.item_id)
            .cloned()
            .ok_or_else(|| KitepostError::not_found(format!("条目不存在: {}", args.item_id)))?;
        let mut copy = clone_item_with_new_ids(&original);
        match &mut copy {
            Item::Folder(folder) => folder.name = format!("{} 副本", folder.name),
            Item::Request(request) => request.name = format!("{} 副本", request.name),
        }
        if !insert_after(&mut collection.items, args.item_id, copy.clone()) {
            return Err(KitepostError::not_found(format!(
                "条目不存在: {}",
                args.item_id
            )));
        }
        state.workspace.save_collection(collection.clone())?;
        state.push_log("info", format!("复制条目 {}", args.item_id));
        Ok(ItemMutation {
            collection,
            item: copy,
        })
    }

    pub fn move_item(&self, args: MoveItemArgs) -> Result<Collection> {
        let mut state = self.lock();
        let mut collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let original = find_item(&collection.items, args.item_id)
            .cloned()
            .ok_or_else(|| KitepostError::not_found(format!("条目不存在: {}", args.item_id)))?;
        if let Item::Folder(folder) = &original {
            if let Some(target_id) = args.target_folder_id {
                if target_id == folder.id || folder_contains(folder, target_id) {
                    return Err(KitepostError::input("不能将文件夹移动到自身或其子文件夹"));
                }
            }
        }
        let Some(item) = remove_item(&mut collection.items, args.item_id) else {
            return Err(KitepostError::not_found(format!(
                "条目不存在: {}",
                args.item_id
            )));
        };
        match args.target_folder_id {
            None => insert_at(&mut collection.items, item, args.target_index),
            Some(folder_id) => {
                let Some(folder) = find_folder_mut(&mut collection.items, folder_id) else {
                    return Err(KitepostError::not_found(format!(
                        "目标文件夹不存在: {folder_id}"
                    )));
                };
                insert_at(&mut folder.items, item, args.target_index);
            }
        }
        state.workspace.save_collection(collection.clone())?;
        state.push_log("info", format!("移动条目 {}", args.item_id));
        Ok(collection)
    }

    // -----------------------------------------------------------------
    // Environments / settings / history
    // -----------------------------------------------------------------

    pub fn list_environments(&self) -> Vec<Environment> {
        self.lock().workspace.environments().to_vec()
    }

    pub fn get_environment(&self, id: Uuid) -> Result<Environment> {
        self.lock()
            .workspace
            .environment(id)
            .cloned()
            .ok_or_else(|| KitepostError::not_found(format!("环境不存在: {id}")))
    }

    pub fn create_environment(&self, args: CreateEnvironmentArgs) -> Result<Environment> {
        let environment = Environment::new(args.name);
        let mut state = self.lock();
        state.workspace.save_environment(environment.clone())?;
        state.push_log("info", format!("创建环境 {}", environment.id));
        Ok(environment)
    }

    pub fn save_environment(&self, environment: Environment) -> Result<Environment> {
        let mut state = self.lock();
        state
            .workspace
            .save_environment(environment.clone())?;
        state.push_log("info", format!("保存环境 {}", environment.id));
        Ok(environment)
    }

    pub fn delete_environment(&self, id: Uuid) -> Result<()> {
        let mut state = self.lock();
        state.workspace.delete_environment(id)?;
        state.push_log("info", format!("删除环境 {}", id));
        Ok(())
    }

    pub fn settings(&self) -> Settings {
        self.lock().workspace.settings().clone()
    }

    pub fn save_settings(&self, settings: Settings) -> Result<Settings> {
        let mut state = self.lock();
        state.workspace.save_settings(settings.clone())?;
        state.push_log("info", "保存设置");
        Ok(settings)
    }

    pub fn set_active_environment(
        &self,
        environment_id: Option<Uuid>,
    ) -> Result<Settings> {
        let mut state = self.lock();
        if let Some(id) = environment_id {
            if state.workspace.environment(id).is_none() {
                return Err(KitepostError::not_found(format!("环境不存在: {id}")));
            }
        }
        let mut settings = state.workspace.settings().clone();
        settings.active_environment_id = environment_id;
        state.workspace.save_settings(settings.clone())?;
        state.push_log("info", "切换活动环境");
        Ok(settings)
    }

    pub fn list_history(&self) -> Vec<HistoryEntry> {
        self.lock()
            .workspace
            .history_newest_first()
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn clear_history(&self) -> Result<usize> {
        let mut state = self.lock();
        let removed = state.workspace.clear_history()?;
        state.push_log("info", format!("清空历史，共删除 {removed} 条"));
        Ok(removed)
    }

    // -----------------------------------------------------------------
    // Single request send / cancel
    // -----------------------------------------------------------------

    /// Execute one request through the shared core pipeline.
    ///
    /// `request_seq` must increase strictly; a new send supersedes (cancels)
    /// any in-flight send. Only the latest sequence can become the current
    /// result, so a late result from an older sequence is discarded instead of
    /// overwriting the newer response (R2).
    pub async fn send_request(&self, args: SendRequestArgs) -> Result<SendResponse> {
        let request_seq = args.request_seq;
        let request_id = args.request_id;
        let mut request = args.request.clone();
        request.id = request_id;

        let (
            plan,
            run_handle,
            pre_redactor,
            path,
            cancel,
            started_payload,
            original_path,
        ) = {
            let mut state = self.lock();
            if let Some(previous) = state.latest_send_seq {
                if request_seq <= previous {
                    return Err(KitepostError::input(format!(
                        "请求序号必须严格递增: {request_seq} <= {previous}"
                    )));
                }
            }

            let collection = match args.collection_id {
                Some(id) => state
                    .workspace
                    .collection(id)
                    .cloned()
                    .ok_or_else(|| KitepostError::not_found(format!("集合不存在: {id}")))?,
                None => Collection::new("临时请求"),
            };
            let environment = match args.environment_id {
                Some(id) => Some(
                    state
                        .workspace
                        .environment(id)
                        .cloned()
                        .ok_or_else(|| KitepostError::not_found(format!("环境不存在: {id}")))?,
                ),
                None => None,
            };
            let mut config = RunConfig::default();
            config.timeout_ms = args
                .timeout_ms
                .or(state.workspace.settings().default_timeout_ms);
            let pre_redactor =
                build_request_redactor(&state.workspace, &collection, environment.as_ref(), &request);
            let path = request_display_path(&collection, &request);
            let safe_path = pre_redactor.redact(&path);
            let original_path = collection
                .flatten_requests()
                .into_iter()
                .find(|flat| flat.request.id == request.id)
                .map(|flat| flat.path);

            // Run the request through the same batch pipeline used by CLI
            // runs (RunPlan + run_batch) so we can use the run's final
            // `report.redactor`, which includes secret values assigned at
            // runtime by pre/post scripts. `run_one` never exposes the
            // in-pipeline ExecutionState redactor otherwise.
            let synthetic = single_request_collection(&collection, &request);
            let plan = match plan_run(&synthetic, None, environment.as_ref(), config) {
                Ok(plan) => plan,
                Err(error) => return Err(error),
            };
            let run_handle = RunHandle::new();
            let cancel = run_handle.cancel_token();

            if let Some(active) = state.active_send.take() {
                active.cancel.cancel();
            }
            state.latest_send_seq = Some(request_seq);
            state.active_send = Some(ActiveSend {
                request_seq,
                request_id,
                cancel: cancel.clone(),
            });
            state.push_log("info", format!("开始发送请求 [{request_seq}] {safe_path}"));

            let started_payload = json!({
                "request_seq": request_seq,
                "request_id": request_id,
                "path": safe_path,
            });
            (
                plan,
                run_handle,
                pre_redactor,
                path,
                cancel,
                started_payload,
                original_path,
            )
        };
        self.emit(EVENT_SINGLE_REQUEST_STARTED, started_payload);

        let mut report = run_batch(&plan, Some(run_handle)).await;

        // Cancellation that lands before the request starts yields
        // `not_executed` in the batch loop; for a single send that is an
        // explicit cancel of the active request.
        if cancel.is_cancelled() {
            if let Some(first) = report.requests.first_mut() {
                if first.status == RequestStatus::NotExecuted {
                    first.status = RequestStatus::Cancelled;
                    first.error = Some(
                        KitepostError::new(ErrorKind::Cancelled, "请求已取消")
                            .with_details(json!({ "category": "cancelled" })),
                    );
                }
            }
        }
        if let Some(original_path) = &original_path {
            normalize_single_report_path(&mut report, original_path);
        }

        let result = report
            .requests
            .first()
            .cloned()
            .expect("plan_run guarantees one request");
        // Merge the pre-send redactor (workspace-wide secret variables,
        // auth literals, secret-flagged params) with the run redactor that
        // also contains secret values set by pre/post scripts.
        let mut redactor = pre_redactor;
        redactor.merge(&report.redactor);
        let dto = RequestResultDto::from_result(&result, &redactor, true);
        // Event payloads omit the raw response body (which may legitimately
        // echo credentials for the user to inspect) and only carry the
        // redacted result summary. The command return value carries the full
        // response for the response panel.
        let event_dto = RequestResultDto::from_result(&result, &redactor, false);

        // Persist a redacted history snapshot for requests that reached the
        // wire, then decide whether this sequence is still current.
        let response = {
            let mut state = self.lock();
            let accepted = state.latest_send_seq == Some(request_seq);
            let still_active = state
                .active_send
                .as_ref()
                .is_some_and(|active| {
                    active.request_seq == request_seq && active.request_id == request_id
                });

            // Record history for every request that reached the wire, even if
            // its result was superseded later (mirrors the batch runner). The
            // run redactor includes runtime-assigned secret values so they can
            // never leak into history files.
            for entry in &report.history_entries {
                if let Err(error) = state
                    .workspace
                    .record_history_with_redactor(entry.clone(), &redactor)
                {
                    let safe = error.redacted(&redactor);
                    state.push_log("warn", format!("写入历史失败: {}", safe.message));
                }
            }

            if accepted {
                if still_active {
                    state.active_send = None;
                }
                let response = SendResponse {
                    request_seq,
                    request_id,
                    accepted: true,
                    dropped_reason: None,
                    result: Some(dto.clone()),
                };
                state.current_result = Some(response.clone());
                let summary = if let Some(error) = &dto.error {
                    format!("失败 [{}] {}", error.kind.as_str(), error.message)
                } else {
                    format!("状态 {}", dto.status.as_str())
                };
                state.push_log(
                    "info",
                    format!(
                        "完成请求 [{request_seq}] {}: {summary}",
                        redactor.redact(&path)
                    ),
                );
                response
            } else {
                // A newer sequence superseded this one. Keep its active slot
                // untouched and drop the late result.
                state.push_log(
                    "info",
                    format!(
                        "丢弃过期请求结果 [{request_seq}] {}",
                        redactor.redact(&path)
                    ),
                );
                SendResponse {
                    request_seq,
                    request_id,
                    accepted: false,
                    dropped_reason: Some("superseded".to_string()),
                    result: None,
                }
            }
        };

        let event = SingleRequestResultEvent {
            request_seq: response.request_seq,
            request_id: response.request_id,
            accepted: response.accepted,
            dropped_reason: response.dropped_reason.clone(),
            result: if response.accepted {
                Some(event_dto)
            } else {
                None
            },
        };
        if let Ok(payload) = serde_json::to_value(&event) {
            self.emit(EVENT_SINGLE_REQUEST_RESULT, payload);
        }
        Ok(response)
    }

    /// Cancel the in-flight send identified by `request_seq` + `request_id`.
    /// Returns `true` when a matching active send was cancelled.
    pub fn cancel_request(&self, request_seq: u64, request_id: Uuid) -> bool {
        let mut state = self.lock();
        let matched = state
            .active_send
            .as_ref()
            .is_some_and(|active| {
                active.request_seq == request_seq && active.request_id == request_id
            });
        if !matched {
            return false;
        }
        if let Some(active) = &state.active_send {
            active.cancel.cancel();
        }
        state.push_log("info", format!("取消请求 [{request_seq}]"));
        true
    }

    /// The last accepted single-request result (stale/superseded results are
    /// never stored here).
    pub fn current_result(&self) -> Option<SendResponse> {
        self.lock().current_result.clone()
    }

    // -----------------------------------------------------------------
    // Batch runs
    // -----------------------------------------------------------------

    /// Plan and start a batch run in a background thread. Progress and results
    /// are delivered through events and can also be queried by `run_id`.
    pub fn start_run(&self, args: StartRunArgs) -> Result<StartRunResponse> {
        let mut state = self.lock();
        if let Some(active_id) = state.active_run {
            if state
                .runs
                .get(&active_id)
                .is_some_and(|record| !record.finished)
            {
                return Err(KitepostError::conflict("已有批量运行正在进行，请先停止或等待完成"));
            }
        }
        let collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let environment = match args.environment_id {
            Some(id) => Some(
                state
                    .workspace
                    .environment(id)
                    .cloned()
                    .ok_or_else(|| KitepostError::not_found(format!("环境不存在: {id}")))?,
            ),
            None => None,
        };
        let mut config = RunConfig::default();
        config.timeout_ms = args
            .timeout_ms
            .or(state.workspace.settings().default_timeout_ms);
        let plan = plan_run(&collection, args.folder.as_deref(), environment.as_ref(), config)?;
        let run_id = plan.run_id;
        let total = plan.request_count();

        let pending_finished: Arc<Mutex<Option<RunEvent>>> = Arc::new(Mutex::new(None));
        let pending_for_sink = pending_finished.clone();
        let emit_sink = self.inner.sink.clone();
        let handle = RunHandle::with_sink(move |event| {
            if matches!(event, RunEvent::RunFinished { .. }) {
                // Defer `run_finished` until the report/result is stored so a
                // listener calling `get_run_result` inside the handler always
                // sees the completed result.
                if let Ok(mut slot) = pending_for_sink.lock() {
                    *slot = Some(event);
                }
                return;
            }
            let name = run_event_name(&event);
            if let Ok(payload) = serde_json::to_value(&event) {
                emit_sink.emit(name, payload);
            }
        });

        state.runs.insert(
            run_id,
            RunRecord {
                handle: handle.clone(),
                finished: false,
                result: None,
                final_progress: None,
                error_message: None,
            },
        );
        state.active_run = Some(run_id);
        state.push_log("info", format!("开始批量运行 {run_id}，共 {total} 个请求"));
        drop(state);

        let worker = self.clone();
        let spawn_result = std::thread::Builder::new()
            .name(format!("kitepost-run-{run_id}"))
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                match runtime {
                    Ok(runtime) => {
                        let report = runtime.block_on(kitepost_core::runner::run_batch(
                            &plan,
                            Some(handle),
                        ));
                        worker.complete_run(&report, pending_finished);
                    }
                    Err(error) => {
                        worker.fail_run(run_id, format!("创建异步运行时失败: {error}"));
                    }
                }
            });
        if let Err(error) = spawn_result {
            let mut state = self.lock();
            state.runs.remove(&run_id);
            if state.active_run == Some(run_id) {
                state.active_run = None;
            }
            return Err(KitepostError::internal(format!("启动运行线程失败: {error}")));
        }
        Ok(StartRunResponse { run_id, total })
    }

    /// Stop an active run: the in-flight request is cancelled and remaining
    /// requests are marked `not_executed` without sending.
    pub fn stop_run(&self, run_id: Uuid) -> Result<bool> {
        let mut state = self.lock();
        let Some(record) = state.runs.get(&run_id) else {
            return Err(KitepostError::not_found(format!("运行不存在: {run_id}")));
        };
        if record.finished {
            return Ok(false);
        }
        record.handle.stop();
        state.push_log("info", format!("停止批量运行 {run_id}"));
        Ok(true)
    }

    pub fn run_progress(&self, run_id: Uuid) -> Result<RunProgress> {
        let state = self.lock();
        let record = state
            .runs
            .get(&run_id)
            .ok_or_else(|| KitepostError::not_found(format!("运行不存在: {run_id}")))?;
        if let Some(progress) = &record.final_progress {
            return Ok(progress.clone());
        }
        // The worker can finish just before complete_run stores its report.
        // Clients must be able to read the result as soon as finished is true.
        let mut progress = record.handle.progress();
        progress.finished = false;
        Ok(progress)
    }

    pub fn run_result(&self, run_id: Uuid) -> Result<RunResultDto> {
        let state = self.lock();
        let record = state
            .runs
            .get(&run_id)
            .ok_or_else(|| KitepostError::not_found(format!("运行不存在: {run_id}")))?;
        if let Some(message) = &record.error_message {
            return Err(KitepostError::internal(message.clone()));
        }
        match &record.result {
            Some(result) => Ok(result.clone()),
            None => Err(KitepostError::conflict("批量运行尚未结束")),
        }
    }

    pub fn active_run(&self) -> Option<ActiveRunInfo> {
        let state = self.lock();
        let run_id = state.active_run?;
        let record = state.runs.get(&run_id)?;
        if record.finished {
            return None;
        }
        let progress = record
            .final_progress
            .clone()
            .unwrap_or_else(|| record.handle.progress());
        Some(ActiveRunInfo { run_id, progress })
    }

    fn complete_run(&self, report: &RunReport, pending_finished: Arc<Mutex<Option<RunEvent>>>) {
        let result = build_run_result(report);
        let pending_progress = match pending_finished.lock() {
            Ok(mut slot) => match slot.take() {
                Some(RunEvent::RunFinished { progress, .. }) => Some(progress),
                _ => None,
            },
            Err(_) => None,
        };
        let final_progress =
            pending_progress.unwrap_or_else(|| progress_from_report(report));
        {
            let mut state = self.lock();
            let history_result = record_run_history(&mut state.workspace, report);
            if let Some(record) = state.runs.get_mut(&report.run_id) {
                record.finished = true;
                record.result = Some(result);
                record.final_progress = Some(final_progress.clone());
            }
            state.finish_run(report.run_id);
            if let Err(error) = history_result {
                let safe = error.redacted(&report.redactor);
                state.push_log("warn", format!("批量运行写入历史失败: {}", safe.message));
            }
            let summary = &report.summary;
            state.push_log(
                "info",
                format!(
                    "批量运行 {} 完成: 通过 {}，失败 {}，取消 {}，未执行 {}，断言 {}/{}",
                    report.run_id,
                    summary.passed,
                    summary.failed,
                    summary.cancelled,
                    summary.not_executed,
                    summary.assertions_passed,
                    summary.assertions_total
                ),
            );
        }
        let payload = serde_json::to_value(RunEvent::RunFinished {
            run_id: report.run_id,
            progress: final_progress,
        })
        .unwrap_or(Value::Null);
        self.emit(EVENT_RUN_FINISHED, payload);
    }

    fn fail_run(&self, run_id: Uuid, message: String) {
        let progress = RunProgress {
            run_id: Some(run_id),
            finished: true,
            ..RunProgress::default()
        };
        {
            let mut state = self.lock();
            if let Some(record) = state.runs.get_mut(&run_id) {
                record.finished = true;
                record.error_message = Some(message.clone());
                record.final_progress = Some(progress.clone());
            }
            state.finish_run(run_id);
            state.push_log("error", message);
        }
        let payload = serde_json::to_value(RunEvent::RunFinished {
            run_id,
            progress,
        })
        .unwrap_or(Value::Null);
        self.emit(EVENT_RUN_FINISHED, payload);
    }

    // -----------------------------------------------------------------
    // Import / export / cURL
    // -----------------------------------------------------------------

    /// Import a Postman Collection v2.1 or environment JSON document (auto
    /// detected) and save it into the workspace. Parsing/validation completes
    /// before anything is written; name conflicts and corrupt input are
    /// returned unchanged.
    pub fn import_postman_text(&self, text: &str) -> Result<ImportResultDto> {
        let mut state = self.lock();
        let imported = import_postman_json(text)?;
        let result = match imported {
            PostmanImport::Collection(imported) => {
                state
                    .workspace
                    .save_collection(imported.collection.clone())?;
                state.push_log(
                    "info",
                    format!(
                        "导入集合 {}（{} 条警告）",
                        imported.collection.id,
                        imported.warnings.len()
                    ),
                );
                ImportResultDto {
                    kind: ImportKind::Collection,
                    collection: Some(imported.collection),
                    environment: None,
                    warnings: imported.warnings,
                    saved: true,
                }
            }
            PostmanImport::Environment(imported) => {
                state
                    .workspace
                    .save_environment(imported.environment.clone())?;
                state.push_log(
                    "info",
                    format!(
                        "导入环境 {}（{} 条警告）",
                        imported.environment.id,
                        imported.warnings.len()
                    ),
                );
                ImportResultDto {
                    kind: ImportKind::Environment,
                    collection: None,
                    environment: Some(imported.environment),
                    warnings: imported.warnings,
                    saved: true,
                }
            }
        };
        Ok(result)
    }

    /// Read a Postman JSON file from disk and import it (same semantics as
    /// [`Self::import_postman_text`]).
    pub fn import_postman_file(&self, path: impl AsRef<Path>) -> Result<ImportResultDto> {
        let path = path.as_ref();
        let text = read_text_file(path)?;
        self.import_postman_text(&text)
    }

    /// Import an explicit Postman environment JSON document.
    pub fn import_environment_text(&self, text: &str) -> Result<ImportResultDto> {
        let mut state = self.lock();
        let imported = import_environment_json(text)?;
        state
            .workspace
            .save_environment(imported.environment.clone())?;
        state.push_log(
            "info",
            format!(
                "导入环境 {}（{} 条警告）",
                imported.environment.id,
                imported.warnings.len()
            ),
        );
        Ok(ImportResultDto {
            kind: ImportKind::Environment,
            collection: None,
            environment: Some(imported.environment),
            warnings: imported.warnings,
            saved: true,
        })
    }

    pub fn import_environment_file(&self, path: impl AsRef<Path>) -> Result<ImportResultDto> {
        let path = path.as_ref();
        let text = read_text_file(path)?;
        self.import_environment_text(&text)
    }

    /// Export a collection as Postman Collection v2.1 JSON. Secret plaintext is
    /// excluded unless `include_secrets` is explicitly set.
    pub fn export_collection(&self, args: ExportCollectionArgs) -> Result<ExportPayload> {
        let state = self.lock();
        let collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let content = export_collection_json_with_options(
            &collection,
            ExportOptions {
                include_secrets: args.include_secrets,
            },
        )?;
        let file_name = format!("{}.postman_collection.json", safe_file_stem(&collection.name));
        Ok(ExportPayload {
            file_name,
            content,
            include_secrets: args.include_secrets,
        })
    }

    /// Export an environment as Postman environment JSON.
    pub fn export_environment(&self, args: ExportEnvironmentArgs) -> Result<ExportPayload> {
        let state = self.lock();
        let environment = state
            .workspace
            .environment(args.environment_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("环境不存在: {}", args.environment_id))
            })?;
        let content = export_environment_json_with_options(
            &environment,
            ExportOptions {
                include_secrets: args.include_secrets,
            },
        )?;
        let file_name = format!(
            "{}.postman_environment.json",
            safe_file_stem(&environment.name)
        );
        Ok(ExportPayload {
            file_name,
            content,
            include_secrets: args.include_secrets,
        })
    }

    /// Atomically write text to a user-selected path (used by export dialogs).
    pub fn write_text_file(&self, path: impl AsRef<Path>, content: &str) -> Result<String> {
        let path = path.as_ref();
        atomic_write_text(path, content)?;
        let mut state = self.lock();
        state.push_log("info", format!("写入文件 {}", path.display()));
        Ok(path.display().to_string())
    }

    /// Parse a pasted cURL command through the core parser. `warnings` and the
    /// `blocked` flag are forwarded unchanged.
    pub fn import_curl(&self, command: &str) -> Result<CurlImportDto> {
        let parsed = core_import_curl(command)?;
        Ok(CurlImportDto {
            request: parsed.request,
            warnings: parsed.warnings,
            blocked: parsed.blocked,
        })
    }

    /// Generate a copyable cURL command from a request model. Secrets are
    /// redacted by default while `{{variable}}` references are preserved.
    pub fn export_curl(&self, args: ExportCurlArgs) -> String {
        core_export_curl_with_options(
            &args.request,
            CurlExportOptions {
                redact_secrets: args.redact_secrets,
            },
        )
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn run_event_name(event: &RunEvent) -> &'static str {
    match event {
        RunEvent::RunStarted { .. } => EVENT_RUN_STARTED,
        RunEvent::RequestStarted { .. } => EVENT_REQUEST_STARTED,
        RunEvent::AssertionResult { .. } => EVENT_ASSERTION_RESULT,
        RunEvent::RequestFinished { .. } => EVENT_REQUEST_FINISHED,
        RunEvent::RunProgress { .. } => EVENT_RUN_PROGRESS,
        RunEvent::RunFinished { .. } => EVENT_RUN_FINISHED,
    }
}

fn progress_from_report(report: &RunReport) -> RunProgress {
    let summary = &report.summary;
    RunProgress {
        run_id: Some(report.run_id),
        total: summary.total,
        processed: summary.total,
        passed: summary.passed,
        failed: summary.failed,
        cancelled: summary.cancelled,
        not_executed: summary.not_executed,
        assertions_total: summary.assertions_total,
        assertions_passed: summary.assertions_passed,
        assertions_failed: summary.assertions_failed,
        script_failures: summary.script_failures,
        current_index: None,
        current_path: None,
        finished: true,
    }
}

fn build_run_result(report: &RunReport) -> RunResultDto {
    let redactor = &report.redactor;
    let exit = classify_exit(report);
    RunResultDto {
        run_id: report.run_id,
        collection_id: report.collection_id,
        collection_name: redactor.redact(&report.collection_name),
        environment_id: report.environment_id,
        environment_name: report
            .environment_name
            .as_ref()
            .map(|name| redactor.redact(name)),
        folder: report.folder.as_ref().map(|folder| redactor.redact(folder)),
        started_at_ms: report.started_at_ms,
        duration_ms: report.duration_ms,
        stopped: report.stopped,
        summary: report.summary.clone(),
        requests: report
            .requests
            .iter()
            .map(|result| RequestResultDto::from_result(result, redactor, false))
            .collect(),
        exit_code: exit.as_i32(),
        exit_reason: exit.reason().to_string(),
        finished: true,
    }
}

fn register_params_secret_values(params: &[Param], redactor: &mut Redactor) {
    for param in params.iter().filter(|param| param.secret) {
        redactor.register_value(&param.value);
    }
}

fn register_collection_auth_secrets(collection: &Collection, redactor: &mut Redactor) {
    fn walk(items: &[Item], redactor: &mut Redactor) {
        for item in items {
            if let Item::Folder(folder) = item {
                register_auth_secrets(&folder.auth, redactor);
                walk(&folder.items, redactor);
            }
        }
    }
    register_auth_secrets(&collection.auth, redactor);
    walk(&collection.items, redactor);
}

fn build_request_redactor(
    workspace: &Workspace,
    collection: &Collection,
    environment: Option<&Environment>,
    request: &Request,
) -> Redactor {
    let mut redactor = workspace.redactor();
    redactor.register_collection(collection);
    if let Some(environment) = environment {
        redactor.register_environment(environment);
    }
    register_collection_auth_secrets(collection, &mut redactor);
    register_auth_secrets(&request.auth, &mut redactor);
    let folders: Vec<&Folder> = collection
        .flatten_requests()
        .into_iter()
        .find(|flat| flat.request.id == request.id)
        .map(|flat| flat.folders)
        .unwrap_or_default();
    let effective_auth = resolve_auth(collection, &folders, request);
    register_auth_secrets(&effective_auth, &mut redactor);
    register_params_secret_values(&request.query, &mut redactor);
    register_params_secret_values(&request.headers, &mut redactor);
    if let RequestBody::UrlEncoded { params } = &request.body {
        register_params_secret_values(params, &mut redactor);
    }
    if let Some(proxy) = request
        .http_options
        .as_ref()
        .and_then(|opts| opts.proxy.as_ref())
    {
        redactor.register_proxy(proxy);
    }
    redactor.register_url_encoded_variants_for_existing();
    redactor
}

fn request_display_path(collection: &Collection, request: &Request) -> String {
    if let Some(flat) = collection
        .flatten_requests()
        .into_iter()
        .find(|flat| flat.request.id == request.id)
    {
        return flat.path;
    }
    format!("{} / {}", collection.name, request.name)
}

/// Build a one-request collection that preserves the collection-level
/// variables/auth/scripts and the folder ancestry of `request`, so
/// `plan_run` + `run_batch` execute the same pipeline as a real collection run
/// (including script-assigned secret values captured in `RunReport.redactor`).
fn single_request_collection(collection: &Collection, request: &Request) -> Collection {
    let folders: Vec<Folder> = collection
        .flatten_requests()
        .into_iter()
        .find(|flat| flat.request.id == request.id)
        .map(|flat| flat.folders.into_iter().cloned().collect())
        .unwrap_or_default();
    let mut node = Item::Request(request.clone());
    for mut folder in folders.into_iter().rev() {
        folder.items = vec![node];
        node = Item::Folder(folder);
    }
    let mut synthetic = collection.clone();
    synthetic.items = vec![node];
    synthetic
}

/// Preserve the original display path (for example duplicate sibling `#n`
/// suffixes) when the single-request synthetic collection is used.
fn normalize_single_report_path(report: &mut RunReport, original_path: &str) {
    for result in &mut report.requests {
        if result.path != original_path {
            let previous = result.path.clone();
            result.path = original_path.to_string();
            for failure in &mut result.script_errors {
                if failure.path == previous {
                    failure.path = original_path.to_string();
                }
            }
            if let Some(error) = &mut result.error {
                if error.path.as_deref() == Some(previous.as_str()) {
                    error.path = Some(original_path.to_string());
                }
            }
        }
    }
    for entry in &mut report.history_entries {
        entry.request_path = original_path.to_string();
    }
}

fn read_text_file(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|error| {
        let mut wrapped = KitepostError::from(error);
        wrapped.message = format!("读取文件 {} 失败: {}", path.display(), wrapped.message);
        if wrapped.path.is_none() {
            wrapped.path = Some(path.display().to_string());
        }
        wrapped
    })
}

fn safe_file_stem(name: &str) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let stem = stem.trim_matches(|ch: char| ch == '.' || ch == ' ').to_string();
    if stem.is_empty() {
        "kitepost".to_string()
    } else {
        stem
    }
}

/// Atomically write UTF-8 text through a same-directory temp file + rename.
fn atomic_write_text(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(
        ".kitepost-{}-{}.part",
        std::process::id(),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

// ---------------------------------------------------------------------------
// Tree helpers
// ---------------------------------------------------------------------------

fn insert_into_container(
    items: &mut Vec<Item>,
    parent_folder_id: Option<Uuid>,
    item: Item,
) -> Result<()> {
    match parent_folder_id {
        None => {
            items.push(item);
            Ok(())
        }
        Some(folder_id) => {
            let Some(folder) = find_folder_mut(items, folder_id) else {
                return Err(KitepostError::not_found(format!(
                    "父文件夹不存在: {folder_id}"
                )));
            };
            folder.items.push(item);
            Ok(())
        }
    }
}

fn find_folder_mut<'a>(items: &'a mut [Item], id: Uuid) -> Option<&'a mut Folder> {
    for item in items.iter_mut() {
        if let Item::Folder(folder) = item {
            if folder.id == id {
                return Some(folder);
            }
            if let Some(found) = find_folder_mut(&mut folder.items, id) {
                return Some(found);
            }
        }
    }
    None
}

fn find_item<'a>(items: &'a [Item], id: Uuid) -> Option<&'a Item> {
    for item in items {
        if item.id() == id {
            return Some(item);
        }
        if let Item::Folder(folder) = item {
            if let Some(found) = find_item(&folder.items, id) {
                return Some(found);
            }
        }
    }
    None
}

fn remove_item(items: &mut Vec<Item>, id: Uuid) -> Option<Item> {
    if let Some(index) = items.iter().position(|item| item.id() == id) {
        return Some(items.remove(index));
    }
    for item in items.iter_mut() {
        if let Item::Folder(folder) = item {
            if let Some(found) = remove_item(&mut folder.items, id) {
                return Some(found);
            }
        }
    }
    None
}

fn replace_folder(items: &mut [Item], replacement: &Folder) -> bool {
    for item in items.iter_mut() {
        if let Item::Folder(folder) = item {
            if folder.id == replacement.id {
                *folder = replacement.clone();
                return true;
            }
            if replace_folder(&mut folder.items, replacement) {
                return true;
            }
        }
    }
    false
}

fn replace_request(items: &mut [Item], replacement: &Request) -> bool {
    for item in items.iter_mut() {
        match item {
            Item::Request(request) if request.id == replacement.id => {
                *request = replacement.clone();
                return true;
            }
            Item::Folder(folder) => {
                if replace_request(&mut folder.items, replacement) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn folder_contains(folder: &Folder, id: Uuid) -> bool {
    for item in &folder.items {
        if item.id() == id {
            return true;
        }
        if let Item::Folder(child) = item {
            if folder_contains(child, id) {
                return true;
            }
        }
    }
    false
}

fn insert_at(items: &mut Vec<Item>, item: Item, index: Option<usize>) {
    match index {
        Some(index) => {
            let index = index.min(items.len());
            items.insert(index, item);
        }
        None => items.push(item),
    }
}

fn insert_after(items: &mut Vec<Item>, after_id: Uuid, new_item: Item) -> bool {
    if let Some(index) = items.iter().position(|item| item.id() == after_id) {
        items.insert(index + 1, new_item);
        return true;
    }
    for item in items.iter_mut() {
        if let Item::Folder(folder) = item {
            if insert_after(&mut folder.items, after_id, new_item.clone()) {
                return true;
            }
        }
    }
    false
}

fn clone_request_with_new_id(request: &Request) -> Request {
    let mut copy = request.clone();
    copy.id = Uuid::new_v4();
    copy
}

fn clone_item_with_new_ids(item: &Item) -> Item {
    match item {
        Item::Request(request) => Item::Request(clone_request_with_new_id(request)),
        Item::Folder(folder) => {
            let mut copy = folder.clone();
            copy.id = Uuid::new_v4();
            copy.items = folder
                .items
                .iter()
                .map(clone_item_with_new_ids)
                .collect();
            Item::Folder(copy)
        }
    }
}

// Re-export a couple of error helpers so callers can inspect typed errors
// without importing kitepost-core directly.
pub use kitepost_core::error::ErrorKind as ServiceErrorKind;

/// Marker kept for callers that want to compare statuses directly.
pub fn is_redacted_value(value: &str) -> bool {
    value == REDACTED_PLACEHOLDER
}

/// Returns true for errors that represent a cancelled operation.
pub fn is_cancelled_error(error: &KitepostError) -> bool {
    error.kind == ErrorKind::Cancelled
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::extract::State as AxumState;
    use axum::http::{HeaderMap, Method, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use axum::routing::any;
    use axum::{Json, Router};
    use tempfile::TempDir;
    use tokio::task::JoinHandle as TokioJoinHandle;

    // ------------------------------------------------------------------
    // Recording sink + loopback test server
    // ------------------------------------------------------------------

    #[derive(Clone, Default)]
    struct RecordingSink {
        events: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl RecordingSink {
        fn events(&self) -> Vec<(String, Value)> {
            self.events.lock().unwrap().clone()
        }

        fn names(&self) -> Vec<String> {
            self.events()
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        }

        fn serialized(&self) -> String {
            serde_json::to_string(&self.events()).unwrap_or_default()
        }

        fn wait_for<F>(&self, predicate: F) -> bool
        where
            F: Fn(&[(String, Value)]) -> bool,
        {
            for _ in 0..400 {
                if predicate(&self.events()) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        }
    }

    impl EventSink for RecordingSink {
        fn emit(&self, event: &str, payload: Value) {
            self.events
                .lock()
                .unwrap()
                .push((event.to_string(), payload));
        }
    }

    #[derive(Clone, Default)]
    struct ServerState {
        hits: Arc<Mutex<Vec<(String, String, Vec<(String, String)>, String)>>>,
    }

    impl ServerState {
        fn count(&self, path: &str) -> usize {
            self.hits
                .lock()
                .unwrap()
                .iter()
                .filter(|(method_path, _, _, _)| method_path == path)
                .count()
        }

        fn hits(&self) -> Vec<(String, String, Vec<(String, String)>, String)> {
            self.hits.lock().unwrap().clone()
        }

        fn wait_hits(&self, minimum: usize) -> bool {
            for _ in 0..400 {
                if self.hits.lock().unwrap().len() >= minimum {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        }
    }

    fn record(state: &ServerState, method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) {
        let header_pairs = headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        state.hits.lock().unwrap().push((
            format!("{} {}", method, uri.path()),
            uri.query().unwrap_or("").to_string(),
            header_pairs,
            String::from_utf8_lossy(body).into_owned(),
        ));
    }

    async fn echo_handler(
        AxumState(state): AxumState<Arc<ServerState>>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: axum::body::Bytes,
    ) -> Response {
        record(&state, &method, &uri, &headers, &body);
        let path = uri.path().to_string();
        if path.starts_with("/slow") {
            tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        } else if path.starts_with("/delay/") {
            let ms = path
                .trim_start_matches("/delay/")
                .parse::<u64>()
                .unwrap_or(500);
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
        let client = headers
            .get("x-client")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        let authorization = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("");
        Json(json!({
            "ok": true,
            "path": path,
            "query": uri.query().unwrap_or(""),
            "body": String::from_utf8_lossy(&body),
            "x_client": client,
            "authorization": authorization,
        }))
        .into_response()
    }

    async fn status_handler(AxumState(state): AxumState<Arc<ServerState>>, uri: Uri) -> Response {
        state.hits.lock().unwrap().push((
            format!("GET {}", uri.path()),
            String::new(),
            Vec::new(),
            String::new(),
        ));
        (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
    }

    struct TestServer {
        addr: std::net::SocketAddr,
        state: Arc<ServerState>,
        handle: TokioJoinHandle<()>,
    }

    impl TestServer {
        async fn start() -> Self {
            let state = Arc::new(ServerState::default());
            let app = Router::new()
                .route("/ok", any(echo_handler))
                .route("/fail", any(status_handler))
                .route("/slow", any(echo_handler))
                .route("/delay/{ms}", any(echo_handler))
                .with_state(state.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind loopback");
            let addr = listener.local_addr().expect("local addr");
            let handle = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            Self {
                addr,
                state,
                handle,
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{}", self.addr, path)
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    fn new_service() -> (TempDir, RecordingSink, AppService) {
        let dir = tempfile::tempdir().expect("tempdir");
        let sink = RecordingSink::default();
        let service = AppService::open(dir.path(), Arc::new(sink.clone())).expect("open service");
        (dir, sink, service)
    }

    fn simple_request(name: &str, method: HttpMethod, url: &str) -> Request {
        Request::new(name, method, url)
    }

    fn secret_collection_with_request(
        url: &str,
        secret: &str,
        request_id: Uuid,
    ) -> (Collection, Environment) {
        let mut collection = Collection::new("Demo");
        let mut environment = Environment::new("Dev");
        environment.variables.push(
            kitepost_core::model::Variable::new("baseUrl", "http://invalid.local")
                .secret(),
        );
        environment.variables.push(
            kitepost_core::model::Variable::new("token", secret).secret(),
        );
        environment.variables.push(kitepost_core::model::Variable::new(
            "baseUrl",
            "http://127.0.0.1",
        ));
        let mut request = Request::new("Me", HttpMethod::Get, url);
        request.id = request_id;
        request.headers.push(
            kitepost_core::model::Param::new("Authorization", "Bearer {{token}}").secret(),
        );
        collection.items.push(Item::Request(request));
        (collection, environment)
    }

    // ------------------------------------------------------------------
    // CRUD persistence
    // ------------------------------------------------------------------

    #[test]
    fn saving_a_draft_creates_a_complete_independent_request() {
        let (dir, _, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Drafts".into(),
                description: None,
            })
            .unwrap();
        let mut draft = Request::new("Draft", HttpMethod::Post, "{{baseUrl}}/orders");
        draft.timeout_ms = Some(1200);
        draft.headers.push(Param::new("X-Test", "1"));
        let saved = service
            .create_request(CreateRequestArgs {
                collection_id: collection.id,
                parent_folder_id: None,
                name: "Copy".into(),
                method: None,
                url: None,
                draft: Some(draft.clone()),
            })
            .unwrap();
        assert_ne!(saved.id, draft.id);
        draft.id = saved.id;
        draft.name = "Copy".into();
        let reopened = AppService::open_silent(dir.path()).unwrap();
        assert_eq!(
            reopened.get_collection(collection.id).unwrap().items,
            vec![Item::Request(draft)]
        );
    }

    #[test]
    fn crud_persists_across_reopen_and_matches_cli_workspace() {
        let (dir, sink, service) = new_service();

        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Persisted".into(),
                description: Some("desc".into()),
            })
            .expect("create collection");
        let folder = service
            .create_folder(CreateFolderArgs {
                collection_id: collection.id,
                parent_folder_id: None,
                name: "Folder A".into(),
            })
            .expect("create folder");
        let request = service
            .create_request(CreateRequestArgs {
                collection_id: collection.id,
                parent_folder_id: Some(folder.id),
                name: "Req".into(),
                method: Some(HttpMethod::Post),
                url: Some("http://127.0.0.1/echo".into()),
                draft: None,
            })
            .expect("create request");
        assert_eq!(request.method, HttpMethod::Post);

        let mut edited = request.clone();
        edited.headers.push(kitepost_core::model::Param::new("X-Test", "1"));
        service
            .save_request(SaveRequestArgs {
                collection_id: collection.id,
                request: edited.clone(),
            })
            .expect("save request");

        let environment = service
            .create_environment(CreateEnvironmentArgs {
                name: "Env A".into(),
            })
            .expect("create env");
        let mut env_edit = environment.clone();
        env_edit
            .variables
            .push(kitepost_core::model::Variable::new("base", "http://127.0.0.1"));
        service.save_environment(env_edit.clone()).expect("save env");
        let settings = service
            .set_active_environment(Some(environment.id))
            .expect("set active env");
        assert_eq!(settings.active_environment_id, Some(environment.id));
        service
            .save_settings(Settings {
                active_environment_id: Some(environment.id),
                default_timeout_ms: Some(1234),
                ..Settings::default()
            })
            .expect("save settings");

        // Duplicate and move.
        let mutation = service
            .duplicate_item(DuplicateItemArgs {
                collection_id: collection.id,
                item_id: request.id,
            })
            .expect("duplicate request");
        assert_eq!(mutation.collection.items.len(), 1);
        let copy_id = mutation.item.id();
        assert_ne!(copy_id, request.id);
        assert!(mutation.item.name().ends_with("副本"));
        let moved = service
            .move_item(MoveItemArgs {
                collection_id: collection.id,
                item_id: copy_id,
                target_folder_id: None,
                target_index: Some(0),
            })
            .expect("move copy to root");
        assert_eq!(moved.items.len(), 2);
        assert_eq!(moved.items[0].id(), copy_id);

        // Name conflict is rejected without touching existing files.
        let conflict = service
            .create_collection(CreateCollectionArgs {
                name: "Persisted".into(),
                description: None,
            })
            .expect_err("duplicate collection name must fail");
        assert_eq!(conflict.kind, ErrorKind::Conflict);
        assert_eq!(service.list_collections().len(), 1);

        // Data dir is queryable and equals the workspace path.
        let info = service.data_dir_info();
        assert_eq!(info.data_dir, info.workspace_dir);
        assert_eq!(PathBuf::from(&info.data_dir), dir.path());

        // Reopen through a fresh service and through the core Workspace
        // (the same entry point the CLI uses for --workspace).
        let reopened = AppService::open(dir.path(), Arc::new(NoopEventSink)).expect("reopen");
        let collections = reopened.list_collections();
        assert_eq!(collections.len(), 1);
        assert_eq!(collections[0].name, "Persisted");
        let stored_request = collections[0].find_request(request.id).expect("request");
        assert_eq!(stored_request.headers.len(), 1);
        assert_eq!(stored_request.headers[0].key, "X-Test");
        let environments = reopened.list_environments();
        assert_eq!(environments.len(), 1);
        assert_eq!(environments[0].variables.len(), 1);
        assert_eq!(reopened.settings().default_timeout_ms, Some(1234));
        assert_eq!(reopened.settings().active_environment_id, Some(environment.id));

        let cli_workspace = Workspace::open(&info.workspace_dir).expect("core workspace open");
        assert_eq!(
            cli_workspace.resolve_collection("Persisted").expect("by name").id,
            collection.id
        );
        assert_eq!(
            cli_workspace.resolve_environment("Env A").expect("by name").id,
            environment.id
        );

        // Delete operations persist too.
        let copy_request_id = moved.items[0].id();
        service
            .delete_request(DeleteRequestArgs {
                collection_id: collection.id,
                request_id: copy_request_id,
            })
            .expect("delete copy");
        service
            .delete_folder(DeleteFolderArgs {
                collection_id: collection.id,
                folder_id: folder.id,
            })
            .expect("delete folder");
        service
            .delete_environment(environment.id)
            .expect("delete env");
        assert!(service
            .get_collection(collection.id)
            .expect("collection")
            .find_folder(folder.id)
            .is_none());
        service
            .delete_collection(collection.id)
            .expect("delete collection");
        assert!(service.list_collections().is_empty());
        assert!(service.list_environments().is_empty());
        // Logs never need to contain secrets; basic sanity on recorded info.
        assert!(sink.names().is_empty());
        assert!(!service.logs().is_empty());
    }

    #[test]
    fn folder_cycle_move_is_rejected() {
        let (_dir, _sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Tree".into(),
                description: None,
            })
            .unwrap();
        let outer = service
            .create_folder(CreateFolderArgs {
                collection_id: collection.id,
                parent_folder_id: None,
                name: "Outer".into(),
            })
            .unwrap();
        let inner = service
            .create_folder(CreateFolderArgs {
                collection_id: collection.id,
                parent_folder_id: Some(outer.id),
                name: "Inner".into(),
            })
            .unwrap();
        let error = service
            .move_item(MoveItemArgs {
                collection_id: collection.id,
                item_id: outer.id,
                target_folder_id: Some(inner.id),
                target_index: None,
            })
            .expect_err("move into descendant must fail");
        assert_eq!(error.kind, ErrorKind::Input);
        let unchanged = service.get_collection(collection.id).unwrap();
        assert!(unchanged.find_folder(outer.id).is_some());
        assert!(unchanged.find_folder(inner.id).is_some());
    }

    // ------------------------------------------------------------------
    // Single send / cancel / stale result / redaction
    // ------------------------------------------------------------------

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_uses_core_pipeline_scripts_and_assertions() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Scripted".into(),
                description: None,
            })
            .unwrap();

        let mut request = simple_request("Scripted", HttpMethod::Get, &server.url("/ok"));
        request.scripts.push_pre_request("pm.variables.set('client', 'desktop');");
        request
            .headers
            .push(kitepost_core::model::Param::new("X-Client", "{{client}}"));
        request.scripts.push_post_response(
            "pm.test('status 200', () => pm.response.to.have.status(200));\n\
             pm.test('ok true', () => pm.expect(pm.response.json().ok).to.eql(true));\n\
             pm.test('client header', () => pm.expect(pm.response.json().x_client).to.eql('desktop'));",
        );

        let response = service
            .send_request(SendRequestArgs {
                request_seq: 1,
                request_id: request.id,
                request: request.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: None,
            })
            .await
            .expect("send ok");
        assert!(response.accepted);
        let result = response.result.expect("accepted result present");
        assert_eq!(result.status, RequestStatus::Passed);
        assert_eq!(result.http_status, Some(200));
        assert_eq!(result.assertions.len(), 3);
        assert!(result.assertions.iter().all(|assertion| assertion.passed));
        let payload = result.response.expect("response present");
        assert_eq!(payload.status, 200);
        let body_json = payload.body_json.expect("json body");
        assert_eq!(body_json["x_client"], "desktop");
        assert_eq!(server.state.count("GET /ok"), 1);

        // Events carry the sequence/id correlation and the result.
        let events = sink.events();
        assert!(events
            .iter()
            .any(|(name, payload)| name == EVENT_SINGLE_REQUEST_STARTED
                && payload["request_seq"] == 1));
        let result_event = events
            .iter()
            .find(|(name, _)| name == EVENT_SINGLE_REQUEST_RESULT)
            .expect("result event");
        assert_eq!(result_event.1["request_seq"], 1);
        assert_eq!(result_event.1["accepted"], true);
        assert_eq!(
            result_event.1["request_id"],
            Value::String(request.id.to_string())
        );
        // History recorded through the workspace store.
        assert_eq!(service.list_history().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pre_script_failure_blocks_send_and_reports_stage_call() {
        let server = TestServer::start().await;
        let (_dir, _sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Blocked".into(),
                description: None,
            })
            .unwrap();
        let mut request = simple_request("Blocked", HttpMethod::Get, &server.url("/ok"));
        request
            .scripts
            .push_pre_request("pm.unsupportedExample();");

        let response = service
            .send_request(SendRequestArgs {
                request_seq: 1,
                request_id: request.id,
                request: request.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: None,
            })
            .await
            .expect("service call ok; failure is in result");
        let result = response.result.expect("accepted result");
        assert!(!result.request_sent);
        assert_eq!(result.status, RequestStatus::Failed);
        assert_eq!(result.script_errors.len(), 1);
        assert_eq!(
            result.script_errors[0].kind,
            kitepost_core::script::ScriptFailureKind::Unsupported
        );
        assert_eq!(
            result.script_errors[0].call.as_deref(),
            Some("pm.unsupportedExample")
        );
        assert_eq!(result.script_errors[0].stage.as_str(), "pre-request");
        assert!(result
            .script_errors[0]
            .path
            .starts_with("Blocked / Blocked"));
        assert_eq!(server.state.count("GET /ok"), 0);
        assert!(service.list_history().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn send_errors_are_typed_and_missing_variable_is_kept() {
        let (_dir, _sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Errors".into(),
                description: None,
            })
            .unwrap();

        // Missing variable -> ErrorKind::MissingVariable with locations.
        let request = simple_request("Missing", HttpMethod::Get, "http://127.0.0.1/{{nope}}");
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 1,
                request_id: request.id,
                request: request.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: None,
            })
            .await
            .unwrap();
        let result = response.result.unwrap();
        let error = result.error.expect("missing variable error");
        assert_eq!(error.kind, ErrorKind::MissingVariable);
        assert!(error.message.contains("nope"));

        // Timeout -> ErrorKind::Timeout (slow loopback endpoint).
        let server = TestServer::start().await;
        let slow = simple_request("Slow", HttpMethod::Get, &server.url("/slow"));
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 2,
                request_id: slow.id,
                request: slow.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: Some(80),
            })
            .await
            .unwrap();
        let result = response.result.unwrap();
        assert_eq!(result.error.as_ref().unwrap().kind, ErrorKind::Timeout);

        // Connection failure -> ErrorKind::Http with details.category=connection.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let refused = simple_request(
            "Refused",
            HttpMethod::Get,
            &format!("http://127.0.0.1:{port}/nothing"),
        );
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 3,
                request_id: refused.id,
                request: refused.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: Some(15_000),
            })
            .await
            .unwrap();
        let result = response.result.unwrap();
        let error = result.error.expect("connection error");
        assert_eq!(error.kind, ErrorKind::Http);
        assert_eq!(
            error.details.as_ref().and_then(|d| d["category"].as_str()),
            Some("connection")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn cancel_interrupts_in_flight_send() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Cancel".into(),
                description: None,
            })
            .unwrap();
        let request = simple_request("Slow", HttpMethod::Get, &server.url("/slow"));
        let request_id = request.id;

        let service_task = service.clone();
        let send = tokio::spawn(async move {
            service_task
                .send_request(SendRequestArgs {
                    request_seq: 1,
                    request_id,
                    request,
                    collection_id: Some(collection.id),
                    environment_id: None,
                    timeout_ms: Some(10_000),
                })
                .await
        });
        assert!(server.state.wait_hits(1));
        assert!(service.cancel_request(1, request_id));
        assert!(!service.cancel_request(1, Uuid::new_v4()));
        let started = std::time::Instant::now();
        let response = send.await.expect("join").expect("send result");
        assert!(started.elapsed() < std::time::Duration::from_millis(1500));
        assert!(response.accepted);
        let result = response.result.expect("cancelled result");
        assert_eq!(result.status, RequestStatus::Cancelled);
        assert_eq!(result.error.as_ref().unwrap().kind, ErrorKind::Cancelled);
        let current = service.current_result().expect("current result");
        assert_eq!(current.request_seq, 1);
        assert!(sink.wait_for(|events| events
            .iter()
            .any(|(name, _)| name == EVENT_SINGLE_REQUEST_RESULT)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn superseded_late_result_is_discarded_and_never_becomes_current() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Race".into(),
                description: None,
            })
            .unwrap();

        let slow = simple_request("Slow", HttpMethod::Get, &server.url("/slow"));
        let fast = simple_request("Fast", HttpMethod::Get, &server.url("/ok"));
        let slow_id = slow.id;
        let fast_id = fast.id;

        let service_task = service.clone();
        let slow_send = tokio::spawn(async move {
            service_task
                .send_request(SendRequestArgs {
                    request_seq: 1,
                    request_id: slow_id,
                    request: slow,
                    collection_id: Some(collection.id),
                    environment_id: None,
                    timeout_ms: Some(10_000),
                })
                .await
        });
        assert!(server.state.wait_hits(1));

        // A newer send supersedes seq 1 and completes with the real result.
        let second = service
            .send_request(SendRequestArgs {
                request_seq: 2,
                request_id: fast_id,
                request: fast.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        assert!(second.accepted);
        let second_result = second.result.clone().expect("seq2 result");
        assert_eq!(second_result.status, RequestStatus::Passed);
        assert_eq!(second_result.http_status, Some(200));

        // The old slow request finishes late (cancelled) and is discarded.
        let late = slow_send.await.expect("join").expect("slow result");
        assert!(!late.accepted);
        assert_eq!(late.dropped_reason.as_deref(), Some("superseded"));
        assert!(late.result.is_none());

        // The current result and latest result event stay on seq 2.
        let current = service.current_result().expect("current result");
        assert_eq!(current.request_seq, 2);
        assert_eq!(current.request_id, fast_id);
        assert_eq!(
            current
                .result
                .as_ref()
                .unwrap()
                .response
                .as_ref()
                .unwrap()
                .status,
            200
        );
        assert!(sink.wait_for(|events| events
            .iter()
            .filter(|(name, _)| name == EVENT_SINGLE_REQUEST_RESULT)
            .count()
            == 2));
        let result_events: Vec<Value> = sink
            .events()
            .into_iter()
            .filter(|(name, _)| name == EVENT_SINGLE_REQUEST_RESULT)
            .map(|(_, payload)| payload)
            .collect();
        let accepted_events: Vec<&Value> = result_events
            .iter()
            .filter(|payload| payload["accepted"] == Value::Bool(true))
            .collect();
        assert_eq!(accepted_events.len(), 1);
        assert_eq!(accepted_events[0]["request_seq"], 2);
        let stale_event = result_events
            .iter()
            .find(|payload| payload["accepted"] == Value::Bool(false))
            .expect("stale event");
        assert_eq!(stale_event["request_seq"], 1);
        assert!(stale_event.get("result").is_none());

        // Non-increasing sequence numbers are rejected.
        let error = service
            .send_request(SendRequestArgs {
                request_seq: 2,
                request_id: slow_id,
                request: fast,
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: None,
            })
            .await
            .expect_err("duplicate seq rejected");
        assert_eq!(error.kind, ErrorKind::Input);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn secrets_are_redacted_in_errors_preview_logs_and_history() {
        let server = TestServer::start().await;
        let (dir, sink, service) = new_service();
        const SECRET: &str = "UNIQUE-T6-SECRET-7731";
        let request_id = Uuid::new_v4();
        let (collection, environment) =
            secret_collection_with_request(&server.url("/ok"), SECRET, request_id);
        service.save_collection(collection.clone()).unwrap();
        service.save_environment(environment.clone()).unwrap();

        let request = collection.find_request(request_id).unwrap().clone();
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 1,
                request_id,
                request: request.clone(),
                collection_id: Some(collection.id),
                environment_id: Some(environment.id),
                timeout_ms: None,
            })
            .await
            .unwrap();
        let result = response.result.expect("result");
        assert_eq!(result.status, RequestStatus::Passed);
        assert_eq!(server.state.hits()[0].2.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("authorization") && v == &format!("Bearer {SECRET}")
        }), true);
        // Response body naturally reflects the request header (raw response is
        // user-visible), but logs/events/errors must never contain the secret.
        let event_json = sink.serialized();
        assert!(!event_json.contains(SECRET));
        let logs_json = serde_json::to_string(&service.logs()).unwrap();
        assert!(!logs_json.contains(SECRET));
        // History on disk must not contain the secret plaintext.
        let history_dir = dir.path().join("history");
        let mut found_history = false;
        for entry in std::fs::read_dir(&history_dir).unwrap() {
            let entry = entry.unwrap();
            let text = std::fs::read_to_string(entry.path()).unwrap();
            assert!(!text.contains(SECRET), "history leaked secret: {text}");
            // The secret header value is a literal secret parameter, so the
            // snapshot stores the redaction placeholder rather than the value.
            assert!(text.contains("REDACTED"), "history snapshot not redacted: {text}");
            found_history = true;
        }
        assert!(found_history);

        // Error messages that embed the URL are redacted too.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut error_request = simple_request("Bad", HttpMethod::Get, "http://127.0.0.1/{{bad}}");
        error_request.url = format!("http://127.0.0.1:{closed_port}/?token={SECRET}");
        error_request.query.push(
            kitepost_core::model::Param::new("token", SECRET).secret(),
        );
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 2,
                request_id: error_request.id,
                request: error_request.clone(),
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: Some(1000),
            })
            .await
            .unwrap();
        let result_json = serde_json::to_string(&response).unwrap();
        assert!(!result_json.contains(SECRET), "result leaked secret: {result_json}");
        assert!(!sink.serialized().contains(SECRET));
        assert!(!serde_json::to_string(&service.logs())
            .unwrap()
            .contains(SECRET));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn script_assigned_secret_values_are_redacted_in_errors_assertions_events_logs_and_history() {
        let server = TestServer::start().await;
        let (dir, sink, service) = new_service();
        const OLD: &str = "OLD-TOKEN-0001";
        const ERR_SECRET: &str = "NEW-SECRET-ERR-7741";
        const AST_SECRET: &str = "NEW-SECRET-AST-8842";

        let mut environment = Environment::new("Dev");
        environment
            .variables
            .push(kitepost_core::model::Variable::new("token", OLD).secret());
        service.save_environment(environment.clone()).unwrap();

        // Scenario 1: a pre-request script assigns a new value to a
        // secret-flagged variable; template resolution puts that value into
        // the URL and the resulting validation error contains it.
        let mut invalid = simple_request("InvalidUrl", HttpMethod::Get, "http://bad host/{{token}}");
        invalid
            .scripts
            .push_pre_request(format!("pm.environment.set('token', '{ERR_SECRET}');"));

        // Scenario 2: a pre-request script assigns a new secret value and a
        // post-response assertion reports it as the actual value.
        let mut assertion = simple_request("Assertion", HttpMethod::Get, &server.url("/ok"));
        assertion
            .scripts
            .push_pre_request(format!("pm.environment.set('token', '{AST_SECRET}');"));
        assertion.scripts.push_post_response(
            "pm.test('token mismatch', () => pm.expect(pm.environment.get('token')).to.eql('nope'));",
        );

        let mut collection = Collection::new("LeakCheck");
        collection
            .items
            .push(Item::Request(invalid.clone()));
        collection
            .items
            .push(Item::Request(assertion.clone()));
        service.save_collection(collection.clone()).unwrap();

        // --- Scenario 1 assertions ---
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 1,
                request_id: invalid.id,
                request: invalid.clone(),
                collection_id: Some(collection.id),
                environment_id: Some(environment.id),
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        assert!(response.accepted);
        let result = response.result.clone().expect("result");
        let error = result.error.expect("invalid URL/error expected");
        assert_eq!(error.kind, ErrorKind::Input);
        assert!(
            error.message.contains(REDACTED_PLACEHOLDER),
            "error message should be redacted: {}",
            error.message
        );
        assert!(!error.message.contains(ERR_SECRET));
        let response_json = serde_json::to_string(&response).unwrap();
        assert!(
            !response_json.contains(ERR_SECRET),
            "SendResponse leaked script-assigned secret: {response_json}"
        );
        assert!(
            !sink.serialized().contains(ERR_SECRET),
            "event payload leaked script-assigned secret: {}",
            sink.serialized()
        );
        assert!(!serde_json::to_string(&service.logs())
            .unwrap()
            .contains(ERR_SECRET));
        let current_json =
            serde_json::to_string(&service.current_result().unwrap()).unwrap();
        assert!(!current_json.contains(ERR_SECRET));

        // --- Scenario 2 assertions ---
        let response = service
            .send_request(SendRequestArgs {
                request_seq: 2,
                request_id: assertion.id,
                request: assertion.clone(),
                collection_id: Some(collection.id),
                environment_id: Some(environment.id),
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        assert!(response.accepted);
        let result = response.result.clone().expect("result");
        assert_eq!(result.assertions.len(), 1);
        assert!(!result.assertions[0].passed);
        let actual = result.assertions[0]
            .actual
            .as_ref()
            .expect("failed eql reports actual")
            .to_string();
        assert!(
            actual.contains(REDACTED_PLACEHOLDER),
            "assertion actual should be redacted: {actual}"
        );
        assert!(!actual.contains(AST_SECRET));
        let response_json = serde_json::to_string(&response).unwrap();
        assert!(
            !response_json.contains(AST_SECRET),
            "SendResponse leaked script-assigned secret: {response_json}"
        );
        assert!(
            !sink.serialized().contains(AST_SECRET),
            "event payload leaked script-assigned secret: {}",
            sink.serialized()
        );
        assert!(!serde_json::to_string(&service.logs())
            .unwrap()
            .contains(AST_SECRET));
        let current_json =
            serde_json::to_string(&service.current_result().unwrap()).unwrap();
        assert!(!current_json.contains(AST_SECRET));

        // Neither old nor runtime-assigned secret values appear in any
        // history file on disk.
        let history_dir = dir.path().join("history");
        let mut count = 0usize;
        for entry in std::fs::read_dir(&history_dir).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            for secret in [OLD, ERR_SECRET, AST_SECRET] {
                assert!(
                    !text.contains(secret),
                    "history file leaked secret {secret}: {text}"
                );
            }
            count += 1;
        }
        // Scenario 1 fails URL validation before the send stage, so only the
        // assertion request reaches the wire and is recorded in history.
        assert_eq!(count, 1, "only the sent request should be recorded");
    }

    // ------------------------------------------------------------------
    // Batch runs / events / stop
    // ------------------------------------------------------------------

    #[test]
    fn completed_runs_evict_oldest_reports_without_losing_recent_progress() {
        let (_dir, _, service) = new_service();
        let mut ids = Vec::new();
        for _ in 0..=MAX_COMPLETED_RUNS {
            let id = Uuid::new_v4();
            ids.push(id);
            service.lock().runs.insert(id, RunRecord {
                handle: RunHandle::new(),
                finished: false,
                result: None,
                final_progress: None,
                error_message: None,
            });
            service.fail_run(id, "test".into());
        }
        assert_eq!(service.lock().runs.len(), MAX_COMPLETED_RUNS);
        assert_eq!(service.run_progress(ids[0]).unwrap_err().kind, ErrorKind::NotFound);
        for id in &ids[1..] {
            assert!(service.run_progress(*id).unwrap().finished);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn batch_run_emits_events_and_result_is_ready_on_finish_event() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Batch".into(),
                description: None,
            })
            .unwrap();
        let mut first = simple_request("First", HttpMethod::Get, &server.url("/ok"));
        first
            .scripts
            .push_post_response("pm.test('status ok', () => pm.response.to.have.status(200));");
        let mut second = simple_request("Second", HttpMethod::Get, &server.url("/fail"));
        second
            .scripts
            .push_post_response("pm.test('must 200', () => pm.response.to.have.status(200));");
        service
            .save_collection(Collection {
                items: vec![Item::Request(first.clone()), Item::Request(second.clone())],
                ..collection.clone()
            })
            .unwrap();

        let started = service
            .start_run(StartRunArgs {
                collection_id: collection.id,
                folder: None,
                environment_id: None,
                timeout_ms: Some(5000),
            })
            .unwrap();
        assert_eq!(started.total, 2);
        assert!(sink.wait_for(|events| events
            .iter()
            .any(|(name, _)| name == EVENT_RUN_FINISHED)));
        // The result must already be stored when run_finished is emitted.
        let result = service.run_result(started.run_id).expect("result ready");
        assert_eq!(result.requests.len(), 2);
        assert_eq!(result.requests[0].status, RequestStatus::Passed);
        assert_eq!(result.requests[1].status, RequestStatus::Failed);
        assert_eq!(result.requests[1].http_status, Some(500));
        assert_eq!(result.summary.total, 2);
        assert_eq!(result.summary.passed, 1);
        assert_eq!(result.summary.failed, 1);
        assert_eq!(result.summary.assertions_total, 2);
        assert_eq!(result.summary.assertions_passed, 1);
        assert_eq!(result.summary.assertions_failed, 1);
        assert_eq!(result.exit_code, 1);
        let names = sink.names();
        let index = |wanted: &str| names.iter().position(|name| name == wanted);
        assert!(index(EVENT_RUN_STARTED).is_some());
        assert!(index(EVENT_REQUEST_STARTED).is_some());
        assert!(index(EVENT_REQUEST_FINISHED).is_some());
        assert!(index(EVENT_RUN_PROGRESS).is_some());
        assert!(index(EVENT_ASSERTION_RESULT).is_some());
        assert!(index(EVENT_RUN_FINISHED).is_some());
        assert_eq!(
            names.last().map(String::as_str),
            Some(EVENT_RUN_FINISHED)
        );
        // Progress is queryable after completion.
        let progress = service.run_progress(started.run_id).unwrap();
        assert!(progress.finished);
        assert_eq!(progress.processed, 2);
        assert!(service.active_run().is_none());
        // History includes both sent requests.
        assert_eq!(service.list_history().len(), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stop_run_cancels_current_and_marks_rest_not_executed() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "StopRun".into(),
                description: None,
            })
            .unwrap();
        let first = simple_request("First", HttpMethod::Get, &server.url("/ok"));
        let second = simple_request("Second", HttpMethod::Get, &server.url("/slow"));
        let third = simple_request("Third", HttpMethod::Get, &server.url("/ok"));
        service
            .save_collection(Collection {
                items: vec![
                    Item::Request(first.clone()),
                    Item::Request(second.clone()),
                    Item::Request(third.clone()),
                ],
                ..collection.clone()
            })
            .unwrap();

        let started = service
            .start_run(StartRunArgs {
                collection_id: collection.id,
                folder: None,
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .unwrap();

        // A concurrent start is rejected.
        let conflict = service
            .start_run(StartRunArgs {
                collection_id: collection.id,
                folder: None,
                environment_id: None,
                timeout_ms: None,
            })
            .expect_err("concurrent run rejected");
        assert_eq!(conflict.kind, ErrorKind::Conflict);

        // Wait until the slow second request has reached the server.
        assert!(sink.wait_for(|events| events.iter().any(|(name, payload)| {
            name == EVENT_REQUEST_STARTED
                && payload["path"]
                    .as_str()
                    .is_some_and(|path| path.contains("Second"))
        })));
        assert!(server.state.wait_hits(2));
        assert!(service.stop_run(started.run_id).unwrap());
        assert!(sink.wait_for(|events| events
            .iter()
            .any(|(name, _)| name == EVENT_RUN_FINISHED)));
        let result = service.run_result(started.run_id).expect("run result");
        assert!(result.stopped);
        assert_eq!(result.requests[0].status, RequestStatus::Passed);
        assert_eq!(result.requests[1].status, RequestStatus::Cancelled);
        assert_eq!(result.requests[2].status, RequestStatus::NotExecuted);
        assert_eq!(result.summary.not_executed, 1);
        assert_eq!(result.summary.cancelled, 1);
        // The third request was never sent.
        assert_eq!(server.state.count("GET /ok"), 1);
        // Stopping an already finished run is a no-op.
        assert!(!service.stop_run(started.run_id).unwrap());
        assert!(!sink.serialized().contains("UNIQUE-T6-SECRET"));
    }

    // ------------------------------------------------------------------
    // Import / export / cURL
    // ------------------------------------------------------------------

    #[test]
    fn import_preserves_warnings_conflicts_and_corrupt_errors() {
        let (dir, _sink, service) = new_service();
        let collection_json = json!({
            "info": {
                "name": "Imported",
                "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
            },
            "item": [
                {
                    "name": "Request 1",
                    "request": {
                        "method": "GET",
                        "url": "http://127.0.0.1/ok",
                        "x-unknown": "field"
                    }
                }
            ]
        });
        let result = service
            .import_postman_text(&collection_json.to_string())
            .expect("import collection");
        assert_eq!(result.kind, ImportKind::Collection);
        assert!(result.saved);
        assert!(!result.warnings.is_empty());
        assert!(result
            .warnings
            .iter()
            .any(|warning| warning.path.contains("x-unknown")));
        let collection_id = result.collection.as_ref().unwrap().id;

        // Same-name import is rejected without changing existing data.
        let conflict = service
            .import_postman_text(&collection_json.to_string())
            .expect_err("same name conflict");
        assert_eq!(conflict.kind, ErrorKind::Conflict);
        assert_eq!(service.list_collections().len(), 1);

        // Corrupt input returns a corrupt-data error and leaves data intact.
        let corrupt = service
            .import_postman_text("{ not json")
            .expect_err("corrupt json");
        assert_eq!(corrupt.kind, ErrorKind::CorruptData);
        assert_eq!(service.list_collections().len(), 1);

        // Environment import maps type=secret and persists.
        let environment_json = json!({
            "name": "Imported Env",
            "values": [
                { "key": "baseUrl", "value": "http://127.0.0.1", "enabled": true },
                { "key": "token", "value": "ENV-SECRET-T6", "enabled": true, "type": "secret" }
            ]
        });
        let env_result = service
            .import_postman_text(&environment_json.to_string())
            .expect("import env");
        assert_eq!(env_result.kind, ImportKind::Environment);
        let environment = env_result.environment.expect("environment");
        assert!(environment.variables[1].secret);
        assert_eq!(service.list_environments().len(), 1);
        assert_eq!(service.list_environments()[0].id, environment.id);

        // Explicit environment import path + file import path.
        let file = dir.path().join("env.json");
        std::fs::write(
            &file,
            json!({
                "name": "Imported Env 2",
                "values": [{ "key": "k", "value": "v" }]
            })
            .to_string(),
        )
        .unwrap();
        let file_result = service
            .import_environment_file(&file)
            .expect("import env file");
        assert_eq!(file_result.kind, ImportKind::Environment);
        assert_eq!(service.list_environments().len(), 2);

        // Export redacts secret plaintext by default and preserves references.
        let exported = service
            .export_collection(ExportCollectionArgs {
                collection_id,
                include_secrets: false,
            })
            .unwrap();
        assert!(!exported.include_secrets);
        assert!(exported.file_name.ends_with(".postman_collection.json"));
        assert!(exported.content.contains("Imported"));
        let env_export = service
            .export_environment(ExportEnvironmentArgs {
                environment_id: environment.id,
                include_secrets: false,
            })
            .unwrap();
        assert!(!env_export.content.contains("ENV-SECRET-T6"));
        assert!(env_export.content.contains("\"key\": \"token\""));
        assert!(env_export.content.contains("secret"));
        let env_export_raw = service
            .export_environment(ExportEnvironmentArgs {
                environment_id: environment.id,
                include_secrets: true,
            })
            .unwrap();
        assert!(env_export_raw.content.contains("ENV-SECRET-T6"));

        // Writing the export to disk works and is readable.
        let export_path = dir.path().join("out/exported.json");
        let written = service
            .write_text_file(&export_path, &exported.content)
            .expect("write");
        assert_eq!(PathBuf::from(written), export_path);
        assert_eq!(
            std::fs::read_to_string(&export_path).unwrap(),
            exported.content
        );

        // Importing a missing file reports NotFound with path context.
        let missing = service
            .import_postman_file(dir.path().join("does-not-exist.json"))
            .expect_err("missing file");
        assert_eq!(missing.kind, ErrorKind::NotFound);
    }

    #[test]
    fn curl_import_keeps_warnings_and_blocked_flag_and_export_redacts() {
        let (_dir, _sink, service) = new_service();

        let ok = service
            .import_curl("curl -X POST 'http://127.0.0.1/echo?x=1&y=2' -H 'X-Test: a b' -d '{\"a\":1}'")
            .expect("parse curl");
        assert_eq!(ok.request.method, HttpMethod::Post);
        assert!(ok.warnings.is_empty());
        assert!(!ok.blocked);
        assert!(ok.request.headers.iter().any(|h| h.key == "X-Test"));

        let blocked = service
            .import_curl("curl -k -L --retry 3 https://example.com/a")
            .expect("parse blocked curl");
        assert!(blocked.blocked);
        assert!(!blocked.warnings.is_empty());
        let options: Vec<&str> = blocked
            .warnings
            .iter()
            .map(|warning| warning.option.as_str())
            .collect();
        assert!(options.iter().any(|option| option.contains("-L")));
        assert!(options.iter().any(|option| option.contains("-k")));
        assert!(blocked.request.url.contains("example.com"));

        let mut request = simple_request("Curl", HttpMethod::Get, "http://127.0.0.1/echo");
        request.url = "http://127.0.0.1/echo/{{path}}".into();
        request.headers.push(
            kitepost_core::model::Param::new("Authorization", "Bearer {{token}}").secret(),
        );
        request.headers.push(
            kitepost_core::model::Param::new("X-Api-Key", "LITERAL-CURL-SECRET").secret(),
        );
        let exported = service.export_curl(ExportCurlArgs {
            request: request.clone(),
            redact_secrets: true,
        });
        assert!(exported.contains("{{path}}"));
        assert!(exported.contains("{{token}}"));
        assert!(!exported.contains("LITERAL-CURL-SECRET"));
        let raw = service.export_curl(ExportCurlArgs {
            request,
            redact_secrets: false,
        });
        assert!(raw.contains("LITERAL-CURL-SECRET"));
    }

    #[test]
    fn build_request_redactor_handles_hash_secrets_without_corrupting_paths() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let mut collection = Collection::new("ProfileApi");
        let mut request = simple_request(
            "Profile 1",
            HttpMethod::Get,
            "http://127.0.0.1/v1/Profile/1",
        );
        request.auth = kitepost_core::model::Auth::Basic {
            username: "admin".to_string(),
            password: "P#ssw0rd!2027".to_string(),
        };
        collection.items.push(Item::Request(request.clone()));

        let mut env = Environment::new("Dev");
        env.variables
            .push(kitepost_core::model::Variable::new("hashSecret", "p#ssword123").secret());
        env.variables
            .push(kitepost_core::model::Variable::new("digitHash", "1#abcdef0123").secret());

        let redactor = build_request_redactor(&workspace, &collection, Some(&env), &request);
        assert_eq!(
            redactor.redact("ProfileApi / Profile 1"),
            "ProfileApi / Profile 1"
        );
        assert_eq!(
            redactor.redact("http://127.0.0.1/v1/Profile/1"),
            "http://127.0.0.1/v1/Profile/1"
        );
        assert_eq!(redactor.redact("P#ssw0rd!2027"), REDACTED_PLACEHOLDER);
        assert_eq!(redactor.redact("P%23ssw0rd!2027"), REDACTED_PLACEHOLDER);
        assert_eq!(redactor.redact("p#ssword123"), REDACTED_PLACEHOLDER);
        assert_eq!(redactor.redact("1%23abcdef0123"), REDACTED_PLACEHOLDER);
    }
}
