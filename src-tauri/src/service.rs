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

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use kitepost_core::auth::{register_auth_secrets, resolve_auth};
use kitepost_core::cookies::{parse_set_cookie_headers, CookieJar, ParsedSetCookie, StoredCookie};
use kitepost_core::curl::{import_curl as core_import_curl, CurlWarning};
use kitepost_core::error::{ErrorKind, KitepostError, Result};
use kitepost_core::export_markdown::{
    export_collection_markdown, export_folder_markdown, MarkdownExportOptions,
};
use kitepost_core::http::{CancelToken, HttpResponse};
use kitepost_core::import_detect::{
    inspect_import_file as core_inspect_import_file,
    inspect_import_text as core_inspect_import_text, DetectedImportInfo,
};
use kitepost_core::import_har::{
    import_har_file_into_workspace, import_har_into_workspace, HarImportOptions,
};
use kitepost_core::import_insomnia::{
    import_insomnia_file_into_workspace, import_insomnia_into_workspace,
};
use kitepost_core::import_openapi::{
    import_openapi_into_workspace, OpenApiGrouping, OpenApiImportOptions,
};
use kitepost_core::import_postman::{
    export_collection_json_with_options, export_environment_json_with_options,
    import_environment_json, import_postman_json, ExportOptions, ImportWarning, PostmanImport,
};
use kitepost_core::model::{
    Collection, Environment, Folder, HistoryEntry, HttpHopRecord, HttpMethod, Item, Param, Request,
    RequestBody, RequestTimeline, ScriptTimelineStage, SentRequestSummary, Settings,
    UnknownFieldWarning,
};
use kitepost_core::redact::{Redactor, REDACTED_PLACEHOLDER};
use kitepost_core::report::{classify_exit, render as render_report, ReportFormat};
use kitepost_core::runner::{
    plan_run, record_run_history, redact_assertion, run_batch, RequestResult, RequestStatus,
    RunConfig, RunEvent, RunHandle, RunProgress, RunReport, RunSummary,
};
use kitepost_core::script::{AssertionResult, ScriptFailure};
use kitepost_core::snippets::{
    generate_snippet as core_generate_snippet, SnippetOptions, SnippetTarget,
};
use kitepost_core::store::Workspace;
use kitepost_core::webdav::{
    load_baseline_state, resolve_webdav_conflicts as core_resolve_webdav_conflicts,
    save_baseline_state, sync_webdav as core_sync_webdav,
    test_webdav_connection as core_test_webdav_connection, workspace_state_key, ConflictResolution,
    SyncBaselineState, SyncConflict, SyncMode, SyncOutcome, SyncStatus, WebDavConfig,
    WebDavCredentials, WebDavTestResult, WebDavTransportOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

/// Maximum number of redacted service log entries kept in memory.
const MAX_LOG_ENTRIES: usize = 500;

/// Bound retained batch reports without touching persisted request history.
const MAX_COMPLETED_RUNS: usize = 32;

/// Default tab identifier when a caller does not pass `tab_id`.
pub const DEFAULT_TAB_ID: &str = "default";

/// Default response body text preview threshold (2 MiB).
pub const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// Maximum inline base64 image preview size (5 MiB).
const MAX_IMAGE_PREVIEW_BYTES: usize = 5 * 1024 * 1024;

/// Maximum number of cached raw response bodies held in memory.
const MAX_CACHED_RESPONSES: usize = 32;

/// Maximum size of a single cached raw response body (64 MiB).
const MAX_CACHED_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Maximum total size across all cached raw response bodies (128 MiB).
const MAX_TOTAL_CACHE_BYTES: usize = 128 * 1024 * 1024;

/// Maximum preview bytes included in a batch run's redacted response summary.
const MAX_RUN_SUMMARY_PREVIEW_BYTES: usize = 4 * 1024;

/// Maximum number of recent workspaces remembered in app preferences.
const MAX_RECENT_WORKSPACES: usize = 10;

/// Application-level preferences filename inside `app_config_dir`.
const PREFERENCES_FILE: &str = "preferences.json";

/// Non-secret per-workspace WebDAV sync configuration inside `app_config_dir`.
const SYNC_CONFIG_FILE: &str = "sync-config.json";

/// Isolated per-workspace credential file inside `app_config_dir` (Unix 0600).
const CREDENTIALS_FILE: &str = "credentials.json";

/// Per-workspace three-way sync baseline directory inside `app_config_dir`.
const SYNC_STATE_DIR: &str = "sync-state";

/// Maximum persisted tabs per workspace session.
const MAX_PERSISTED_TABS_PER_WORKSPACE: usize = 64;

/// Tauri event names emitted by the service.
pub const EVENT_SINGLE_REQUEST_STARTED: &str = "single_request_started";
pub const EVENT_SINGLE_REQUEST_RESULT: &str = "single_request_result";
pub const EVENT_RUN_STARTED: &str = "run_started";
pub const EVENT_REQUEST_STARTED: &str = "request_started";
pub const EVENT_ASSERTION_RESULT: &str = "assertion_result";
pub const EVENT_REQUEST_FINISHED: &str = "request_finished";
pub const EVENT_RUN_PROGRESS: &str = "run_progress";
pub const EVENT_RUN_FINISHED: &str = "run_finished";
pub const EVENT_FILE_DRAG_ENTER: &str = "file_drag_enter";
pub const EVENT_FILE_DRAG_LEAVE: &str = "file_drag_leave";
pub const EVENT_FILE_DROP: &str = "file_drop";
pub const EVENT_WEBDAV_STATUS_CHANGED: &str = "webdav_status_changed";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn default_true() -> bool {
    true
}

fn default_tab_id() -> String {
    DEFAULT_TAB_ID.to_string()
}

fn normalize_tab_id(tab_id: Option<&str>) -> String {
    match tab_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => id.to_string(),
        None => DEFAULT_TAB_ID.to_string(),
    }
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
    #[serde(default)]
    pub default_data_dir: String,
    #[serde(default)]
    pub is_default: bool,
}

fn default_sync_mode() -> SyncMode {
    SyncMode::Bidirectional
}

fn default_empty_string() -> String {
    String::new()
}

/// Application-level UI preferences stored outside project workspaces in
/// `<app_config_dir>/preferences.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    pub theme: String,
    #[serde(default = "default_empty_string")]
    pub theme_preset: String,
    #[serde(default = "default_empty_string")]
    pub density: String,
    pub split_direction: String,
    pub sidebar_width: u32,
    pub split_ratio: f64,
    pub sidebar_collapsed: bool,
    pub response_wrap: bool,
    pub editor_font_size: u32,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            theme: "system".to_string(),
            theme_preset: "porcelain".to_string(),
            density: "comfortable".to_string(),
            split_direction: "horizontal".to_string(),
            sidebar_width: 280,
            split_ratio: 0.5,
            sidebar_collapsed: false,
            response_wrap: true,
            editor_font_size: 13,
        }
    }
}

impl UiPreferences {
    fn normalized(mut self) -> Self {
        self.theme = match self.theme.trim().to_ascii_lowercase().as_str() {
            "light" => "light".to_string(),
            "dark" => "dark".to_string(),
            _ => "system".to_string(),
        };
        let default_preset = if self.theme == "dark" {
            "obsidian"
        } else {
            "porcelain"
        };
        self.theme_preset = match self
            .theme_preset
            .trim()
            .to_ascii_lowercase()
            .replace('-', "_")
            .as_str()
        {
            "porcelain" => "porcelain".to_string(),
            "obsidian" => "obsidian".to_string(),
            "nord" => "nord".to_string(),
            "tokyo_night" => "tokyo_night".to_string(),
            "catppuccin" => "catppuccin".to_string(),
            _ => default_preset.to_string(),
        };
        self.density = match self.density.trim().to_ascii_lowercase().as_str() {
            "compact" => "compact".to_string(),
            _ => "comfortable".to_string(),
        };
        self.split_direction = match self.split_direction.trim().to_ascii_lowercase().as_str() {
            "vertical" => "vertical".to_string(),
            _ => "horizontal".to_string(),
        };
        self.sidebar_width = self.sidebar_width.clamp(180, 600);
        if !self.split_ratio.is_finite() {
            self.split_ratio = 0.5;
        } else {
            self.split_ratio = self.split_ratio.clamp(0.2, 0.8);
        }
        self.editor_font_size = self.editor_font_size.clamp(10, 24);
        self
    }
}

/// Kind of persisted workbench tab stored per workspace in `preferences.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersistedTabKind {
    Request,
    Collection,
    Folder,
    Environment,
}

/// Reference to one persisted tab inside a workspace session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTabRef {
    pub kind: PersistedTabKind,
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
}

/// Open tabs and active tab remembered for one workspace.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSession {
    #[serde(default)]
    pub open_tabs: Vec<PersistedTabRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_key: Option<String>,
}

impl WorkspaceSession {
    fn normalized(self) -> Self {
        let mut seen = HashSet::new();
        let mut open_tabs = Vec::new();
        for mut tab in self.open_tabs {
            tab.entity_id = tab.entity_id.trim().to_string();
            if tab.entity_id.is_empty() {
                continue;
            }
            tab.collection_id = tab
                .collection_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty());
            if !seen.insert((tab.kind, tab.entity_id.clone())) {
                continue;
            }
            open_tabs.push(tab);
            if open_tabs.len() >= MAX_PERSISTED_TABS_PER_WORKSPACE {
                break;
            }
        }
        let active_tab_key = self
            .active_tab_key
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty());
        Self {
            open_tabs,
            active_tab_key,
        }
    }
}

/// Application-level preferences persisted in `<app_config_dir>/preferences.json`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPreferences {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_workspace_dir: Option<String>,
    #[serde(default)]
    pub recent_workspaces: Vec<String>,
    #[serde(default)]
    pub ui: UiPreferences,
    #[serde(default)]
    pub workspace_sessions: BTreeMap<String, WorkspaceSession>,
}

impl AppPreferences {
    fn normalized(mut self) -> Self {
        self.active_workspace_dir = self
            .active_workspace_dir
            .map(|dir| dir.trim().to_string())
            .filter(|dir| !dir.is_empty());
        let mut deduped = Vec::new();
        for dir in self.recent_workspaces {
            let trimmed = dir.trim().to_string();
            if trimmed.is_empty() || deduped.contains(&trimmed) {
                continue;
            }
            deduped.push(trimmed);
            if deduped.len() >= MAX_RECENT_WORKSPACES {
                break;
            }
        }
        self.recent_workspaces = deduped;
        self.ui = self.ui.normalized();
        let mut sessions = BTreeMap::new();
        for (workspace_key, session) in self.workspace_sessions {
            let trimmed = workspace_key.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            sessions.insert(trimmed, session.normalized());
        }
        self.workspace_sessions = sessions;
        self
    }

    fn record_recent(&mut self, path: &str) {
        let trimmed = path.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.recent_workspaces
            .retain(|existing| existing != &trimmed);
        self.recent_workspaces.insert(0, trimmed);
        self.recent_workspaces.truncate(MAX_RECENT_WORKSPACES);
    }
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

/// Lightweight, redacted response summary included on batch run entries for
/// desktop inspection without keeping full response bodies in memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseSummaryDto {
    pub status: u16,
    pub status_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    pub body_len: usize,
    pub body_preview: String,
    pub body_truncated: bool,
    pub url: String,
    pub duration_ms: u64,
}

impl ResponseSummaryDto {
    pub fn from_response(response: &HttpResponse, redactor: &Redactor) -> Self {
        let content_type = extract_content_type(&response.headers);
        let (preview_raw, body_truncated) =
            utf8_truncated_preview(&response.body, MAX_RUN_SUMMARY_PREVIEW_BYTES);
        Self {
            status: response.status,
            status_text: response.status_text.clone(),
            content_type,
            body_len: response.body.len(),
            body_preview: redactor.redact(&preview_raw),
            body_truncated,
            url: redactor.redact(&response.url),
            duration_ms: response.duration_ms,
        }
    }
}

/// Captured HTTP response as exposed to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponsePayload {
    pub response_id: Uuid,
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub headers_len: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    pub body_text: String,
    pub body_len: usize,
    pub body_is_utf8: bool,
    #[serde(default)]
    pub body_truncated: bool,
    /// Parsed JSON body when the response is valid JSON and within the preview
    /// threshold (for the UI's formatted/raw toggle). `None` for non-JSON or
    /// truncated responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_json: Option<Value>,
    /// Parsed `Set-Cookie` headers for the response Cookie tab.
    #[serde(default)]
    pub cookies: Vec<ParsedSetCookie>,
    /// Safe inline base64 data URL for images up to 5 MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_data_url: Option<String>,
    pub url: String,
    pub duration_ms: u64,
}

fn compute_headers_len(headers: &[(String, String)]) -> usize {
    headers
        .iter()
        .map(|(name, value)| name.len() + 2 + value.len() + 2)
        .sum()
}

impl ResponsePayload {
    pub fn from_response(response: &HttpResponse) -> Self {
        Self::from_response_with_id(response, Uuid::new_v4())
    }

    pub fn from_response_with_id(response: &HttpResponse, response_id: Uuid) -> Self {
        let content_type = extract_content_type(&response.headers);
        let headers_len = compute_headers_len(&response.headers);
        let body_is_utf8 = std::str::from_utf8(&response.body).is_ok();
        let (body_text, body_truncated) = utf8_truncated_preview(&response.body, MAX_PREVIEW_BYTES);
        let body_json = if !body_truncated {
            serde_json::from_slice::<Value>(&response.body).ok()
        } else {
            None
        };
        let cookies = parse_set_cookie_headers(&response.headers);
        let image_data_url = build_image_data_url(content_type.as_deref(), &response.body);
        Self {
            response_id,
            status: response.status,
            status_text: response.status_text.clone(),
            headers: response.headers.clone(),
            headers_len,
            content_type,
            body_text,
            body_len: response.body.len(),
            body_is_utf8,
            body_truncated,
            body_json,
            cookies,
            image_data_url,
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
    /// Redacted summary of the actual request sent over the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_request: Option<SentRequestSummary>,
    /// Full redacted in-memory execution timeline (scripts + every HTTP hop).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<RequestTimeline>,
    /// Raw response for the desktop response panel. Never persisted or put in
    /// reports; only present for single-request sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<ResponsePayload>,
    /// Redacted lightweight response summary for batch run entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_summary: Option<ResponseSummaryDto>,
}

fn redact_script_timeline_stage(
    stage: &ScriptTimelineStage,
    redactor: &Redactor,
) -> ScriptTimelineStage {
    ScriptTimelineStage {
        executed_scripts: stage.executed_scripts,
        duration_ms: stage.duration_ms,
        error_count: stage.error_count,
        changed_variable_keys: stage
            .changed_variable_keys
            .iter()
            .map(|key| redactor.redact(key))
            .collect(),
        assertions_passed: stage.assertions_passed,
        assertions_failed: stage.assertions_failed,
    }
}

fn redact_http_hop_record(hop: &HttpHopRecord, redactor: &Redactor) -> HttpHopRecord {
    HttpHopRecord {
        index: hop.index,
        method: hop.method,
        url: redactor.redact(&hop.url),
        tls_verification_skipped: hop.tls_verification_skipped,
        proxy_mode: hop.proxy_mode,
        request_headers: hop
            .request_headers
            .iter()
            .map(|(k, v)| (k.clone(), redactor.redact(v)))
            .collect(),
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
            .map(|loc| redactor.redact(loc)),
        response_headers: hop
            .response_headers
            .iter()
            .map(|(k, v)| (k.clone(), redactor.redact(v)))
            .collect(),
        set_cookie_names: hop
            .set_cookie_names
            .iter()
            .map(|name| redactor.redact(name))
            .collect(),
        duration_ms: hop.duration_ms,
        error: hop.error.as_ref().map(|err| redactor.redact(err)),
    }
}

fn redact_request_timeline(timeline: &RequestTimeline, redactor: &Redactor) -> RequestTimeline {
    RequestTimeline {
        pre_script: timeline
            .pre_script
            .as_ref()
            .map(|stage| redact_script_timeline_stage(stage, redactor)),
        hops: timeline
            .hops
            .iter()
            .map(|hop| redact_http_hop_record(hop, redactor))
            .collect(),
        post_script: timeline
            .post_script
            .as_ref()
            .map(|stage| redact_script_timeline_stage(stage, redactor)),
        total_duration_ms: timeline.total_duration_ms,
        error_stage: timeline
            .error_stage
            .as_ref()
            .map(|stage| redactor.redact(stage)),
    }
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

fn redact_sent_request_summary(
    summary: &SentRequestSummary,
    redactor: &Redactor,
) -> SentRequestSummary {
    SentRequestSummary {
        method: summary.method,
        url: redactor.redact(&summary.url),
        headers: summary
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), redactor.redact(v)))
            .collect(),
        tls_verification_skipped: summary.tls_verification_skipped,
        follow_redirects: summary.follow_redirects,
    }
}

impl RequestResultDto {
    pub fn from_result(
        result: &RequestResult,
        redactor: &Redactor,
        include_response: bool,
    ) -> Self {
        Self::from_result_with_options(result, redactor, include_response, false)
    }

    pub fn from_result_with_options(
        result: &RequestResult,
        redactor: &Redactor,
        include_response: bool,
        include_response_summary: bool,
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
            sent_request: result
                .sent_request
                .as_ref()
                .map(|summary| redact_sent_request_summary(summary, redactor)),
            timeline: result
                .timeline
                .as_ref()
                .map(|timeline| redact_request_timeline(timeline, redactor)),
            response: if include_response {
                result.response.as_ref().map(ResponsePayload::from_response)
            } else {
                None
            },
            response_summary: if include_response_summary {
                result
                    .response
                    .as_ref()
                    .map(|response| ResponseSummaryDto::from_response(response, redactor))
            } else {
                None
            },
        }
    }
}

/// Result of a single-request send command.
///
/// `accepted == true` means this sequence is still the current request for its
/// `tab_id` and `result` is populated (including cancellation / connection
/// failures as typed `result.error`). `accepted == false` means the request was
/// superseded by a newer `request_seq` in the same tab or cancelled by a
/// workspace switch; the late result is intentionally discarded (`result == None`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendResponse {
    #[serde(default = "default_tab_id")]
    pub tab_id: String,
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
    #[serde(default = "default_tab_id")]
    pub tab_id: String,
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

/// Preview metadata returned by `detect_import_text` / `inspect_import_file`.
/// Uses [`kitepost_core::import_detect::DetectedImportFormat::as_str`] so
/// `OpenApi` serializes consistently as `"openapi"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedImportInfoDto {
    pub format: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl From<DetectedImportInfo> for DetectedImportInfoDto {
    fn from(info: DetectedImportInfo) -> Self {
        Self {
            format: info.format.as_str().to_string(),
            label: info.label,
            name: info.name,
            item_count: info.item_count,
            detail: info.detail,
        }
    }
}

/// Result of importing an Insomnia v4 document (JSON or YAML).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InsomniaImportResultDto {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub warnings: Vec<ImportWarning>,
    pub saved: bool,
}

/// Result of importing a HAR 1.2 document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HarImportResultDto {
    pub collection: Collection,
    pub warnings: Vec<ImportWarning>,
    pub total_entries: usize,
    pub imported_entries: usize,
    pub skipped_static_assets: usize,
    pub skipped_duplicates: usize,
    pub saved: bool,
}

/// Non-secret view of a workspace's WebDAV configuration returned to the
/// frontend. Plaintext passwords and E2EE passphrases are never returned.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WebDavConfigDto {
    pub enabled: bool,
    pub remote_url: String,
    pub remote_path: String,
    pub username: String,
    pub e2ee_enabled: bool,
    pub allow_plaintext_secrets: bool,
    pub auto_sync_on_start: bool,
    pub auto_sync_on_save: bool,
    pub has_password: bool,
    pub has_e2ee_passphrase: bool,
    pub credentials_session_only: bool,
}

/// High-level WebDAV sync status displayed in the desktop status bar and sync
/// panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebDavSyncState {
    Unconfigured,
    Idle,
    Syncing,
    Synced,
    Conflict,
    Error,
}

/// Runtime WebDAV sync status snapshot for the active workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebDavStatusDto {
    pub state: WebDavSyncState,
    pub enabled: bool,
    pub configured: bool,
    pub e2ee_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub pending_conflicts: Vec<SyncConflict>,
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
    /// Tab identifier for concurrent multi-tab execution. Defaults to
    /// `"default"` when omitted.
    #[serde(default)]
    pub tab_id: Option<String>,
    /// Monotonically increasing frontend sequence number within `tab_id`.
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
    #[serde(default)]
    pub tab_id: Option<String>,
    pub request_seq: u64,
    pub request_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ResponseIdArgs {
    pub response_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveResponseBodyArgs {
    pub response_id: Uuid,
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveAppPrefsArgs {
    pub prefs: AppPreferences,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SwitchWorkspaceArgs {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportRunReportArgs {
    pub run_id: Uuid,
    pub format: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UpsertCookieArgs {
    pub cookie: StoredCookie,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeleteCookieArgs {
    pub domain: String,
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClearCookiesArgs {
    #[serde(default)]
    pub domain: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ImportOpenApiTextArgs {
    pub text: String,
    #[serde(default)]
    pub grouping: OpenApiGrouping,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ImportOpenApiFileArgs {
    pub path: String,
    #[serde(default)]
    pub grouping: OpenApiGrouping,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GenerateSnippetArgs {
    pub request: Request,
    pub target: SnippetTarget,
    #[serde(default)]
    pub collection_id: Option<Uuid>,
    #[serde(default)]
    pub environment_id: Option<Uuid>,
    #[serde(default = "default_true")]
    pub redact_secrets: bool,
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
    #[serde(default)]
    pub collection_id: Option<Uuid>,
    #[serde(default)]
    pub environment_id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DetectImportTextArgs {
    #[serde(default)]
    pub file_name: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ImportHarTextArgs {
    pub text: String,
    #[serde(default)]
    pub options: HarImportOptions,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ImportHarFileArgs {
    pub path: String,
    #[serde(default)]
    pub options: HarImportOptions,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportMarkdownArgs {
    pub collection_id: Uuid,
    #[serde(default)]
    pub folder_id: Option<Uuid>,
    #[serde(default)]
    pub options: MarkdownExportOptions,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SaveWebDavConfigArgs {
    pub config: WebDavConfig,
    /// `None` preserves any existing password; `Some("")` clears it;
    /// `Some(value)` updates it.
    #[serde(default)]
    pub password: Option<String>,
    /// `None` preserves any existing E2EE passphrase; `Some("")` clears it;
    /// `Some(value)` updates it.
    #[serde(default)]
    pub e2ee_passphrase: Option<String>,
    /// When `true`, credentials stay in memory for the current session only
    /// and are never written to `<app_config_dir>/credentials.json`.
    #[serde(default)]
    pub session_only: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct TestWebDavConnectionArgs {
    pub config: Option<WebDavConfig>,
    pub password: Option<String>,
    pub e2ee_passphrase: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SyncWebDavArgs {
    #[serde(default = "default_sync_mode")]
    pub mode: SyncMode,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ResolveWebDavConflictsArgs {
    pub resolutions: Vec<ConflictResolution>,
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

struct ActiveSend {
    request_seq: u64,
    request_id: Uuid,
    cancel: CancelToken,
}

struct CachedResponse {
    raw_bytes: Vec<u8>,
    #[allow(dead_code)]
    content_type: Option<String>,
}

/// Bounded in-memory LRU cache for raw HTTP response bytes. Never written to
/// `history/`; entries are evicted by count and total byte budget, or freed
/// explicitly via `release_response`.
#[derive(Default)]
struct ResponseCache {
    entries: HashMap<Uuid, CachedResponse>,
    order: VecDeque<Uuid>,
    total_bytes: usize,
}

impl ResponseCache {
    fn insert(&mut self, id: Uuid, raw_bytes: Vec<u8>, content_type: Option<String>) -> bool {
        let len = raw_bytes.len();
        if len > MAX_CACHED_RESPONSE_BYTES {
            return false;
        }
        self.remove(id);
        while self.entries.len() >= MAX_CACHED_RESPONSES
            || self.total_bytes.saturating_add(len) > MAX_TOTAL_CACHE_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.raw_bytes.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.entries.insert(
            id,
            CachedResponse {
                raw_bytes,
                content_type,
            },
        );
        self.order.push_back(id);
        true
    }

    fn get(&mut self, id: Uuid) -> Option<&CachedResponse> {
        if !self.entries.contains_key(&id) {
            return None;
        }
        self.order.retain(|existing| *existing != id);
        self.order.push_back(id);
        self.entries.get(&id)
    }

    fn remove(&mut self, id: Uuid) -> bool {
        if let Some(removed) = self.entries.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.raw_bytes.len());
            self.order.retain(|existing| *existing != id);
            true
        } else {
            false
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }
}

struct RunRecord {
    handle: RunHandle,
    finished: bool,
    result: Option<RunResultDto>,
    report: Option<RunReport>,
    final_progress: Option<RunProgress>,
    error_message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct SyncConfigStore {
    workspaces: BTreeMap<String, WebDavConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct StoredWebDavCredential {
    password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    e2ee_passphrase: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct CredentialStore {
    webdav: BTreeMap<String, StoredWebDavCredential>,
}

struct ServiceState {
    root: PathBuf,
    workspace: Workspace,
    workspace_generation: u64,
    preferences: AppPreferences,
    sync_configs: BTreeMap<String, WebDavConfig>,
    persisted_credentials: BTreeMap<String, WebDavCredentials>,
    session_credentials: BTreeMap<String, WebDavCredentials>,
    sync_baselines: HashMap<String, SyncBaselineState>,
    sync_in_progress: bool,
    sync_last_error: HashMap<String, String>,
    sync_pending_conflicts: HashMap<String, Vec<SyncConflict>>,
    latest_send_seqs: HashMap<String, u64>,
    active_sends: HashMap<String, ActiveSend>,
    current_results: HashMap<String, SendResponse>,
    last_accepted_tab: Option<String>,
    response_cache: ResponseCache,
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
    default_root: PathBuf,
    config_dir: Option<PathBuf>,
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
                default_root: root.clone(),
                config_dir: None,
                state: Mutex::new(ServiceState {
                    root,
                    workspace,
                    workspace_generation: 0,
                    preferences: AppPreferences::default(),
                    sync_configs: BTreeMap::new(),
                    persisted_credentials: BTreeMap::new(),
                    session_credentials: BTreeMap::new(),
                    sync_baselines: HashMap::new(),
                    sync_in_progress: false,
                    sync_last_error: HashMap::new(),
                    sync_pending_conflicts: HashMap::new(),
                    latest_send_seqs: HashMap::new(),
                    active_sends: HashMap::new(),
                    current_results: HashMap::new(),
                    last_accepted_tab: None,
                    response_cache: ResponseCache::default(),
                    runs: HashMap::new(),
                    completed_runs: VecDeque::new(),
                    active_run: None,
                    logs: VecDeque::new(),
                }),
                sink,
            }),
        })
    }

    /// Open the desktop service with a separate `config_dir` for application
    /// preferences (`preferences.json`), WebDAV sync config (`sync-config.json`),
    /// isolated credentials (`credentials.json`) and sync baselines (`sync-state/`).
    /// If `active_workspace_dir` is saved in preferences and valid, that workspace
    /// is opened; otherwise it falls back to `default_root` so startup never breaks
    /// on a moved/deleted folder.
    pub fn open_with_config(
        default_root: impl AsRef<Path>,
        config_dir: impl AsRef<Path>,
        sink: Arc<dyn EventSink>,
    ) -> Result<Self> {
        let default_root_path = default_root.as_ref().to_path_buf();
        let config_dir_path = config_dir.as_ref().to_path_buf();
        let mut startup_logs: Vec<(&str, String)> = Vec::new();
        let mut prefs = match load_preferences(&config_dir_path) {
            Ok(loaded) => loaded,
            Err(error) => {
                startup_logs.push((
                    "warn",
                    format!("读取应用偏好失败，已回退默认配置: {}", error.message),
                ));
                AppPreferences::default()
            }
        };

        let sync_configs = match load_sync_configs(&config_dir_path) {
            Ok(loaded) => loaded,
            Err(error) => {
                startup_logs.push((
                    "warn",
                    format!(
                        "读取 WebDAV 同步配置失败，已回退默认配置: {}",
                        error.message
                    ),
                ));
                BTreeMap::new()
            }
        };

        let persisted_credentials = match load_credentials(&config_dir_path) {
            Ok(loaded) => loaded,
            Err(error) => {
                startup_logs.push((
                    "warn",
                    format!("读取本机凭据存储失败，已回退为空凭据: {}", error.message),
                ));
                BTreeMap::new()
            }
        };

        let workspace = if let Some(saved_dir) = prefs.active_workspace_dir.clone() {
            let candidate = PathBuf::from(&saved_dir);
            if candidate != default_root_path {
                if !candidate.is_dir() {
                    startup_logs.push((
                        "warn",
                        format!(
                            "上次工作区目录不存在，已回退默认工作区: {}",
                            candidate.display()
                        ),
                    ));
                    prefs.active_workspace_dir = None;
                    let _ = save_preferences(&config_dir_path, &prefs);
                    Workspace::open(&default_root_path)?
                } else {
                    match Workspace::open(&candidate) {
                        Ok(ws) => ws,
                        Err(error) => {
                            startup_logs.push((
                                "warn",
                                format!("上次工作区不可用，已回退默认工作区: {}", error.message),
                            ));
                            prefs.active_workspace_dir = None;
                            let _ = save_preferences(&config_dir_path, &prefs);
                            Workspace::open(&default_root_path)?
                        }
                    }
                }
            } else {
                Workspace::open(&default_root_path)?
            }
        } else {
            Workspace::open(&default_root_path)?
        };

        let active_root = workspace.root().to_path_buf();
        let active_key = workspace_config_key(&active_root);
        let mut sync_baselines = HashMap::new();
        let baseline_path = sync_baseline_path(&config_dir_path, &active_root);
        match load_baseline_state(&baseline_path) {
            Ok(baseline) => {
                sync_baselines.insert(active_key, baseline);
            }
            Err(error) => {
                startup_logs.push((
                    "warn",
                    format!(
                        "读取 WebDAV 同步基线失败，已重置为空基线: {}",
                        error.message
                    ),
                ));
            }
        }

        let mut logs = VecDeque::new();
        for (level, message) in startup_logs {
            logs.push_back(LogEntry {
                timestamp_ms: now_ms(),
                level: level.to_string(),
                message,
            });
        }
        Ok(Self {
            inner: Arc::new(ServiceInner {
                default_root: default_root_path,
                config_dir: Some(config_dir_path),
                state: Mutex::new(ServiceState {
                    root: active_root,
                    workspace,
                    workspace_generation: 0,
                    preferences: prefs,
                    sync_configs,
                    persisted_credentials,
                    session_credentials: BTreeMap::new(),
                    sync_baselines,
                    sync_in_progress: false,
                    sync_last_error: HashMap::new(),
                    sync_pending_conflicts: HashMap::new(),
                    latest_send_seqs: HashMap::new(),
                    active_sends: HashMap::new(),
                    current_results: HashMap::new(),
                    last_accepted_tab: None,
                    response_cache: ResponseCache::default(),
                    runs: HashMap::new(),
                    completed_runs: VecDeque::new(),
                    active_run: None,
                    logs,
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

    /// Current active workspace root directory.
    pub fn root(&self) -> PathBuf {
        self.lock().root.clone()
    }

    /// Default OS application-data workspace directory.
    pub fn default_root(&self) -> PathBuf {
        self.inner.default_root.clone()
    }

    pub fn data_dir_info(&self) -> DataDirInfo {
        let state = self.lock();
        let path = state.root.display().to_string();
        let default_path = self.inner.default_root.display().to_string();
        let is_default = state.root == self.inner.default_root;
        DataDirInfo {
            data_dir: path.clone(),
            workspace_dir: path,
            default_data_dir: default_path,
            is_default,
        }
    }

    pub fn workspace_snapshot(&self) -> WorkspaceSnapshot {
        let state = self.lock();
        snapshot_from_state(&state)
    }

    pub fn logs(&self) -> Vec<LogEntry> {
        self.lock().logs.iter().cloned().collect()
    }

    // -----------------------------------------------------------------
    // App preferences & multi-workspace switching
    // -----------------------------------------------------------------

    pub fn app_prefs(&self) -> AppPreferences {
        self.lock().preferences.clone()
    }

    pub fn save_app_prefs(&self, prefs: AppPreferences) -> Result<AppPreferences> {
        let mut state = self.lock();
        let mut merged = prefs.normalized();
        // Preserve authoritative workspace tracking unless the caller explicitly
        // provides a non-empty list.
        merged.active_workspace_dir = state.preferences.active_workspace_dir.clone();
        if merged.recent_workspaces.is_empty() && !state.preferences.recent_workspaces.is_empty() {
            merged.recent_workspaces = state.preferences.recent_workspaces.clone();
        }
        if let Some(config_dir) = &self.inner.config_dir {
            save_preferences(config_dir, &merged)?;
        }
        state.preferences = merged.clone();
        state.push_log("info", "保存应用偏好");
        Ok(merged)
    }

    pub fn list_recent_workspaces(&self) -> Vec<String> {
        self.lock().preferences.recent_workspaces.clone()
    }

    /// Atomically validate and switch to another local workspace directory.
    ///
    /// `Workspace::open` validates the entire target directory before any state
    /// changes; corrupt JSON or invalid structure leaves the current workspace
    /// and target files completely untouched.
    pub fn switch_workspace(&self, path: impl AsRef<Path>) -> Result<WorkspaceSnapshot> {
        let target = path.as_ref();
        if target.as_os_str().is_empty() || target.to_string_lossy().trim().is_empty() {
            return Err(KitepostError::input("工作区目录路径不能为空"));
        }
        let new_workspace = Workspace::open(target)?;
        let new_root = new_workspace.root().to_path_buf();
        let new_root_str = new_root.display().to_string();

        let mut state = self.lock();
        let mut next_prefs = state.preferences.clone();
        next_prefs.active_workspace_dir = if new_root == self.inner.default_root {
            None
        } else {
            Some(new_root_str.clone())
        };
        next_prefs.record_recent(&new_root_str);
        if let Some(config_dir) = &self.inner.config_dir {
            save_preferences(config_dir, &next_prefs)?;
        }

        // Cancel all in-flight sends and active batch run, then drop cached
        // response bytes from the old workspace.
        for (_, active) in state.active_sends.drain() {
            active.cancel.cancel();
        }
        state.latest_send_seqs.clear();
        state.current_results.clear();
        state.last_accepted_tab = None;
        if let Some(run_id) = state.active_run.take() {
            if let Some(record) = state.runs.get(&run_id) {
                if !record.finished {
                    record.handle.stop();
                }
            }
        }
        state.response_cache.clear();
        state.workspace = new_workspace;
        state.root = new_root.clone();
        state.workspace_generation = state.workspace_generation.saturating_add(1);
        state.preferences = next_prefs;
        let new_ws_key = workspace_config_key(&new_root);
        if !state.sync_baselines.contains_key(&new_ws_key) {
            if let Some(config_dir) = &self.inner.config_dir {
                let baseline_path = sync_baseline_path(config_dir, &new_root);
                if let Ok(baseline) = load_baseline_state(&baseline_path) {
                    state.sync_baselines.insert(new_ws_key, baseline);
                }
            }
        }
        state.push_log("info", format!("切换工作区: {new_root_str}"));
        let snapshot = snapshot_from_state(&state);
        let status = build_webdav_status(&state);
        drop(state);
        self.emit_webdav_status(&status);
        Ok(snapshot)
    }

    /// Switch back to the default OS application-data workspace directory.
    pub fn reset_default_workspace(&self) -> Result<WorkspaceSnapshot> {
        self.switch_workspace(&self.inner.default_root)
    }

    /// Open the active workspace directory in the operating system's file
    /// manager. Returns the opened directory path.
    pub fn open_data_dir(&self) -> Result<String> {
        let root = self.root();
        if !root.is_dir() {
            return Err(KitepostError::not_found(format!(
                "工作区目录不存在: {}",
                root.display()
            )));
        }
        open_directory_in_os(&root)?;
        let path_str = root.display().to_string();
        self.lock()
            .push_log("info", format!("打开工作区目录: {path_str}"));
        Ok(path_str)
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
        state.workspace.save_environment(environment.clone())?;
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
        let was_persisting = state.workspace.settings().persist_cookies == Some(true);
        state.workspace.save_settings(settings.clone())?;
        let now_persisting = settings.persist_cookies == Some(true);
        if now_persisting {
            state.workspace.persist_cookies_if_enabled()?;
        } else if was_persisting || settings.persist_cookies == Some(false) {
            state.workspace.remove_cookies_file()?;
        }
        state.push_log("info", "保存设置");
        Ok(settings)
    }

    pub fn set_active_environment(&self, environment_id: Option<Uuid>) -> Result<Settings> {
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
    // Cookies CRUD
    // -----------------------------------------------------------------

    pub fn list_cookies(&self) -> Vec<StoredCookie> {
        let state = self.lock();
        let mut cookies = state.workspace.cookies().list_active(now_ms());
        cookies.sort_by(|a, b| {
            a.domain
                .cmp(&b.domain)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.name.cmp(&b.name))
        });
        cookies
    }

    pub fn upsert_cookie(&self, cookie: StoredCookie) -> Result<Vec<StoredCookie>> {
        if cookie.name.trim().is_empty() {
            return Err(KitepostError::input("Cookie 名称不能为空"));
        }
        if cookie.domain.trim().is_empty() {
            return Err(KitepostError::input("Cookie 域名不能为空"));
        }
        let mut state = self.lock();
        let domain_log = cookie.domain.trim().to_string();
        state.workspace.cookies_mut().upsert(cookie);
        state.workspace.persist_cookies_if_enabled()?;
        state.push_log("info", format!("更新域名 {domain_log} 的 Cookie"));
        let mut cookies = state.workspace.cookies().list_active(now_ms());
        cookies.sort_by(|a, b| {
            a.domain
                .cmp(&b.domain)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(cookies)
    }

    pub fn delete_cookie(&self, args: DeleteCookieArgs) -> Result<bool> {
        let mut state = self.lock();
        let removed = state
            .workspace
            .cookies_mut()
            .delete(&args.domain, &args.path, &args.name);
        if removed {
            state.workspace.persist_cookies_if_enabled()?;
            state.push_log("info", format!("删除域名 {} 的 Cookie", args.domain));
        }
        Ok(removed)
    }

    pub fn clear_cookies(&self, domain: Option<&str>) -> Result<usize> {
        let mut state = self.lock();
        let domain = domain.map(str::trim).filter(|d| !d.is_empty());
        let removed = match domain {
            Some(domain) => state.workspace.cookies_mut().clear_domain(domain),
            None => state.workspace.cookies_mut().clear(),
        };
        state.workspace.persist_cookies_if_enabled()?;
        if let Some(domain) = domain {
            state.push_log(
                "info",
                format!("清空域名 {domain} 的 Cookie，共 {removed} 条"),
            );
        } else {
            state.push_log("info", format!("清空全部 Cookie，共 {removed} 条"));
        }
        Ok(removed)
    }

    // -----------------------------------------------------------------
    // Single request send / cancel / response cache
    // -----------------------------------------------------------------

    /// Execute one request through the shared core pipeline.
    ///
    /// Sends are scoped by `tab_id` (default `"default"`): within a tab,
    /// `request_seq` must increase strictly and a new send supersedes (cancels)
    /// that tab's previous in-flight send, while other tabs run concurrently
    /// without interference (R2). Raw response bytes are retained in a bounded
    /// in-memory cache for full-text fetch / binary file save and are never
    /// written to `history/` (R7).
    pub async fn send_request(&self, args: SendRequestArgs) -> Result<SendResponse> {
        let tab_id = normalize_tab_id(args.tab_id.as_deref());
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
            start_generation,
            initial_cookies,
        ) = {
            let mut state = self.lock();
            if let Some(&previous) = state.latest_send_seqs.get(&tab_id) {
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
            let initial_cookies = state.workspace.cookies().list().to_vec();
            let mut config = RunConfig::default()
                .with_settings(state.workspace.settings())
                .with_cookie_jar(CookieJar::from_cookies(initial_cookies.clone()));
            if let Some(timeout_ms) = args.timeout_ms {
                config.timeout_ms = Some(timeout_ms);
            }
            let mut pre_redactor = build_request_redactor(
                &state.workspace,
                &collection,
                environment.as_ref(),
                &request,
            );
            register_webdav_secrets(&state, &mut pre_redactor);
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
            // runtime by pre/post scripts.
            let synthetic = single_request_collection(&collection, &request);
            let plan = match plan_run(&synthetic, None, environment.as_ref(), config) {
                Ok(plan) => plan,
                Err(error) => return Err(error),
            };
            let run_handle = RunHandle::new();
            let cancel = run_handle.cancel_token();
            let start_generation = state.workspace_generation;

            if let Some(active) = state.active_sends.remove(&tab_id) {
                active.cancel.cancel();
            }
            state.latest_send_seqs.insert(tab_id.clone(), request_seq);
            state.active_sends.insert(
                tab_id.clone(),
                ActiveSend {
                    request_seq,
                    request_id,
                    cancel: cancel.clone(),
                },
            );
            state.push_log(
                "info",
                format!("开始发送请求 [{tab_id}#{request_seq}] {safe_path}"),
            );

            let started_payload = json!({
                "tab_id": tab_id,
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
                start_generation,
                initial_cookies,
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
        // auth literals, secret-flagged params, proxy password, cookies) with
        // the run redactor that also contains runtime secret values.
        let mut redactor = pre_redactor;
        redactor.merge(&report.redactor);
        let dto = RequestResultDto::from_result(&result, &redactor, true);
        // Event payloads omit the raw response body and only carry the
        // redacted result summary. The command return value carries the
        // preview payload + response_id for the response panel.
        let event_dto = RequestResultDto::from_result(&result, &redactor, false);

        let raw_response_to_cache = result.response.as_ref().and_then(|resp| {
            dto.response.as_ref().map(|payload| {
                (
                    payload.response_id,
                    resp.body.clone(),
                    payload.content_type.clone(),
                )
            })
        });

        // Persist history/cookies if still on the same workspace, cache raw
        // response bytes if accepted, and decide whether this sequence is still
        // current for `tab_id`.
        let response = {
            let mut state = self.lock();
            if state.workspace_generation != start_generation {
                SendResponse {
                    tab_id: tab_id.clone(),
                    request_seq,
                    request_id,
                    accepted: false,
                    dropped_reason: Some("workspace_switched".to_string()),
                    result: None,
                }
            } else {
                let accepted = state.latest_send_seqs.get(&tab_id) == Some(&request_seq);
                let still_active = state.active_sends.get(&tab_id).is_some_and(|active| {
                    active.request_seq == request_seq && active.request_id == request_id
                });

                // Merge any Set-Cookie changes into the workspace cookie jar.
                merge_cookie_jar_diff(
                    state.workspace.cookies_mut(),
                    &initial_cookies,
                    &report.cookie_jar,
                );
                if let Err(error) = state.workspace.persist_cookies_if_enabled() {
                    let safe = error.redacted(&redactor);
                    state.push_log("warn", format!("保存 Cookie 失败: {}", safe.message));
                }

                // Record history for every request that reached the wire (never
                // contains response bodies).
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
                        state.active_sends.remove(&tab_id);
                    }
                    if let Some((response_id, raw_bytes, content_type)) = raw_response_to_cache {
                        state
                            .response_cache
                            .insert(response_id, raw_bytes, content_type);
                    }
                    let response = SendResponse {
                        tab_id: tab_id.clone(),
                        request_seq,
                        request_id,
                        accepted: true,
                        dropped_reason: None,
                        result: Some(dto.clone()),
                    };
                    state
                        .current_results
                        .insert(tab_id.clone(), response.clone());
                    state.last_accepted_tab = Some(tab_id.clone());
                    let summary = if let Some(error) = &dto.error {
                        format!("失败 [{}] {}", error.kind.as_str(), error.message)
                    } else {
                        format!("状态 {}", dto.status.as_str())
                    };
                    state.push_log(
                        "info",
                        format!(
                            "完成请求 [{tab_id}#{request_seq}] {}: {summary}",
                            redactor.redact(&path)
                        ),
                    );
                    response
                } else {
                    // A newer sequence in this tab superseded this one. Keep
                    // the newer active slot untouched and drop the late result.
                    state.push_log(
                        "info",
                        format!(
                            "丢弃过期请求结果 [{tab_id}#{request_seq}] {}",
                            redactor.redact(&path)
                        ),
                    );
                    SendResponse {
                        tab_id: tab_id.clone(),
                        request_seq,
                        request_id,
                        accepted: false,
                        dropped_reason: Some("superseded".to_string()),
                        result: None,
                    }
                }
            }
        };

        let event = SingleRequestResultEvent {
            tab_id: response.tab_id.clone(),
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

    /// Cancel an in-flight send identified by optional `tab_id` plus
    /// `request_seq` and `request_id`.
    pub fn cancel_request_in_tab(
        &self,
        tab_id: Option<&str>,
        request_seq: u64,
        request_id: Uuid,
    ) -> bool {
        let mut state = self.lock();
        let target_tab = match tab_id.map(str::trim).filter(|id| !id.is_empty()) {
            Some(tid) => state
                .active_sends
                .get(tid)
                .is_some_and(|active| {
                    active.request_seq == request_seq && active.request_id == request_id
                })
                .then(|| tid.to_string()),
            None => {
                if state
                    .active_sends
                    .get(DEFAULT_TAB_ID)
                    .is_some_and(|active| {
                        active.request_seq == request_seq && active.request_id == request_id
                    })
                {
                    Some(DEFAULT_TAB_ID.to_string())
                } else {
                    state.active_sends.iter().find_map(|(tid, active)| {
                        (active.request_seq == request_seq && active.request_id == request_id)
                            .then(|| tid.clone())
                    })
                }
            }
        };
        let Some(tid) = target_tab else {
            return false;
        };
        if let Some(active) = state.active_sends.get(&tid) {
            active.cancel.cancel();
        }
        state.push_log("info", format!("取消请求 [{tid}#{request_seq}]"));
        true
    }

    /// Cancel the in-flight send identified by `request_seq` + `request_id`.
    /// Returns `true` when a matching active send was cancelled.
    pub fn cancel_request(&self, request_seq: u64, request_id: Uuid) -> bool {
        self.cancel_request_in_tab(None, request_seq, request_id)
    }

    /// The last accepted single-request result across tabs (or for the default
    /// tab). Stale/superseded results are never stored here.
    pub fn current_result(&self) -> Option<SendResponse> {
        let state = self.lock();
        if let Some(tab_id) = &state.last_accepted_tab {
            if let Some(result) = state.current_results.get(tab_id) {
                return Some(result.clone());
            }
        }
        state.current_results.get(DEFAULT_TAB_ID).cloned()
    }

    /// The last accepted single-request result for a specific `tab_id`.
    pub fn current_result_for_tab(&self, tab_id: &str) -> Option<SendResponse> {
        self.lock().current_results.get(tab_id).cloned()
    }

    /// Retrieve the full UTF-8 (lossy) text for a cached response whose preview
    /// exceeded [`MAX_PREVIEW_BYTES`].
    pub fn get_response_full_text(&self, response_id: Uuid) -> Result<String> {
        let mut state = self.lock();
        let entry = state.response_cache.get(response_id).ok_or_else(|| {
            KitepostError::not_found(format!("响应缓存不存在或已释放: {response_id}"))
        })?;
        Ok(String::from_utf8_lossy(&entry.raw_bytes).into_owned())
    }

    /// Atomically write the exact cached raw response bytes to a user-selected
    /// file path.
    pub fn save_response_body(&self, response_id: Uuid, path: impl AsRef<Path>) -> Result<String> {
        let bytes = {
            let mut state = self.lock();
            let entry = state.response_cache.get(response_id).ok_or_else(|| {
                KitepostError::not_found(format!("响应缓存不存在或已释放: {response_id}"))
            })?;
            entry.raw_bytes.clone()
        };
        let path = path.as_ref();
        atomic_write_bytes(path, &bytes)?;
        let mut state = self.lock();
        state.push_log(
            "info",
            format!("保存响应正文 ({} 字节) 至 {}", bytes.len(), path.display()),
        );
        Ok(path.display().to_string())
    }

    /// Release a cached response's raw bytes from memory (e.g. when a tab is
    /// closed or replaced).
    pub fn release_response(&self, response_id: Uuid) -> bool {
        self.lock().response_cache.remove(response_id)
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
                return Err(KitepostError::conflict(
                    "已有批量运行正在进行，请先停止或等待完成",
                ));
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
        let start_generation = state.workspace_generation;
        let initial_cookies = state.workspace.cookies().list().to_vec();
        let mut config = RunConfig::default()
            .with_settings(state.workspace.settings())
            .with_cookie_jar(CookieJar::from_cookies(initial_cookies.clone()));
        if let Some(timeout_ms) = args.timeout_ms {
            config.timeout_ms = Some(timeout_ms);
        }
        let plan = plan_run(
            &collection,
            args.folder.as_deref(),
            environment.as_ref(),
            config,
        )?;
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
                report: None,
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
                        let report =
                            runtime.block_on(kitepost_core::runner::run_batch(&plan, Some(handle)));
                        worker.complete_run(
                            report,
                            pending_finished,
                            start_generation,
                            &initial_cookies,
                        );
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
            return Err(KitepostError::internal(format!(
                "启动运行线程失败: {error}"
            )));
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

    /// Render a redacted batch run report (`"text"` or `"json"`) using
    /// `kitepost_core::report::render`.
    pub fn export_run_report(&self, args: ExportRunReportArgs) -> Result<ExportPayload> {
        let format = ReportFormat::parse(&args.format)?;
        let state = self.lock();
        let record = state
            .runs
            .get(&args.run_id)
            .ok_or_else(|| KitepostError::not_found(format!("运行不存在: {}", args.run_id)))?;
        if let Some(message) = &record.error_message {
            return Err(KitepostError::internal(message.clone()));
        }
        let report = record
            .report
            .as_ref()
            .ok_or_else(|| KitepostError::conflict("批量运行尚未结束"))?;
        let content = render_report(report, format)?;
        let ext = match format {
            ReportFormat::Json => "json",
            ReportFormat::Text => "txt",
        };
        let file_name = format!(
            "{}-report.{ext}",
            safe_file_stem(&report.redactor.redact(&report.collection_name))
        );
        Ok(ExportPayload {
            file_name,
            content,
            include_secrets: false,
        })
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

    fn complete_run(
        &self,
        report: RunReport,
        pending_finished: Arc<Mutex<Option<RunEvent>>>,
        start_generation: u64,
        initial_cookies: &[StoredCookie],
    ) {
        let run_id = report.run_id;
        let result = build_run_result(&report);
        let pending_progress = match pending_finished.lock() {
            Ok(mut slot) => match slot.take() {
                Some(RunEvent::RunFinished { progress, .. }) => Some(progress),
                _ => None,
            },
            Err(_) => None,
        };
        let final_progress = pending_progress.unwrap_or_else(|| progress_from_report(&report));
        {
            let mut state = self.lock();
            if state.workspace_generation == start_generation {
                merge_cookie_jar_diff(
                    state.workspace.cookies_mut(),
                    initial_cookies,
                    &report.cookie_jar,
                );
                if let Err(error) = state.workspace.persist_cookies_if_enabled() {
                    let safe = error.redacted(&report.redactor);
                    state.push_log(
                        "warn",
                        format!("批量运行保存 Cookie 失败: {}", safe.message),
                    );
                }
                if let Err(error) = record_run_history(&mut state.workspace, &report) {
                    let safe = error.redacted(&report.redactor);
                    state.push_log("warn", format!("批量运行写入历史失败: {}", safe.message));
                }
            }
            let summary = report.summary.clone();
            if let Some(record) = state.runs.get_mut(&run_id) {
                record.finished = true;
                record.result = Some(result);
                record.report = Some(report);
                record.final_progress = Some(final_progress.clone());
            }
            state.finish_run(run_id);
            state.push_log(
                "info",
                format!(
                    "批量运行 {run_id} 完成: 通过 {}，失败 {}，取消 {}，未执行 {}，断言 {}/{}",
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
            run_id,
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
        let payload =
            serde_json::to_value(RunEvent::RunFinished { run_id, progress }).unwrap_or(Value::Null);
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
        let file_name = format!(
            "{}.postman_collection.json",
            safe_file_stem(&collection.name)
        );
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

    /// Import a local OpenAPI 3.x / Swagger 2.0 document (JSON or YAML) into
    /// the workspace. Invalid specs and duplicate collection names fail before
    /// modifying any workspace files.
    pub fn import_openapi_text(&self, args: ImportOpenApiTextArgs) -> Result<ImportResultDto> {
        let mut state = self.lock();
        let imported = import_openapi_into_workspace(
            &mut state.workspace,
            &args.text,
            OpenApiImportOptions {
                grouping: args.grouping,
            },
        )?;
        state.push_log(
            "info",
            format!(
                "导入 OpenAPI 集合 {}（{} 条警告）",
                imported.collection.id,
                imported.warnings.len()
            ),
        );
        Ok(ImportResultDto {
            kind: ImportKind::Collection,
            collection: Some(imported.collection),
            environment: None,
            warnings: imported.warnings,
            saved: true,
        })
    }

    /// Read a local OpenAPI 3.x / Swagger 2.0 file (JSON or YAML) and import it
    /// into the workspace.
    pub fn import_openapi_file(&self, args: ImportOpenApiFileArgs) -> Result<ImportResultDto> {
        let text = read_text_file(Path::new(&args.path))?;
        self.import_openapi_text(ImportOpenApiTextArgs {
            text,
            grouping: args.grouping,
        })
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

    /// Generate a code snippet in one of the 6 supported languages from a
    /// request, resolving inherited auth when `collection_id` is given and
    /// redacting secrets by default.
    pub fn generate_snippet(&self, args: GenerateSnippetArgs) -> String {
        let state = self.lock();
        let collection = args
            .collection_id
            .and_then(|id| state.workspace.collection(id))
            .cloned()
            .unwrap_or_else(|| Collection::new(""));
        let environment = args
            .environment_id
            .and_then(|id| state.workspace.environment(id))
            .cloned();
        let folders: Vec<&Folder> = collection
            .flatten_requests()
            .into_iter()
            .find(|flat| flat.request.id == args.request.id)
            .map(|flat| flat.folders)
            .unwrap_or_default();
        let effective_auth = resolve_auth(&collection, &folders, &args.request);
        // Use workspace/collection/environment/cookie secrets as the redactor;
        // `core_generate_snippet` applies `redact_request_snapshot` to the
        // request's own secret-flagged params and auth literals while
        // preserving `{{variable}}` template references like `Bearer {{token}}`.
        let mut redactor = state.workspace.redactor();
        register_webdav_secrets(&state, &mut redactor);
        redactor.register_collection(&collection);
        if let Some(env) = environment.as_ref() {
            redactor.register_environment(env);
        }
        if let Some(proxy) = args
            .request
            .http_options
            .as_ref()
            .and_then(|opts| opts.proxy.as_ref())
        {
            redactor.register_proxy(proxy);
        }
        redactor.register_url_encoded_variants_for_existing();
        core_generate_snippet(
            &args.request,
            &effective_auth,
            &redactor,
            args.target,
            SnippetOptions {
                redact_secrets: args.redact_secrets,
            },
        )
    }

    /// Generate a copyable cURL command from a request model. Secrets are
    /// redacted by default while `{{variable}}` references are preserved.
    pub fn export_curl(&self, args: ExportCurlArgs) -> String {
        self.generate_snippet(GenerateSnippetArgs {
            request: args.request,
            target: SnippetTarget::Curl,
            collection_id: args.collection_id,
            environment_id: args.environment_id,
            redact_secrets: args.redact_secrets,
        })
    }

    /// Offline format detection for pasted import content.
    pub fn detect_import_text(&self, file_name: &str, text: &str) -> DetectedImportInfoDto {
        core_inspect_import_text(file_name, text).into()
    }

    /// Read-only offline format detection for a local file (used by native
    /// window drag-drop before confirmation).
    pub fn inspect_import_file(&self, path: impl AsRef<Path>) -> Result<DetectedImportInfoDto> {
        core_inspect_import_file(path).map(Into::into)
    }

    /// Parse and atomically persist an Insomnia v4 JSON/YAML document into the
    /// workspace. Fails before writing any files on validation or name conflict.
    pub fn import_insomnia_text(&self, text: &str) -> Result<InsomniaImportResultDto> {
        let mut state = self.lock();
        let imported = import_insomnia_into_workspace(&mut state.workspace, text)?;
        state.push_log(
            "info",
            format!(
                "导入 Insomnia 文档：{} 个集合，{} 个环境（{} 条警告）",
                imported.collections.len(),
                imported.environments.len(),
                imported.warnings.len()
            ),
        );
        Ok(InsomniaImportResultDto {
            collections: imported.collections,
            environments: imported.environments,
            warnings: imported.warnings,
            saved: true,
        })
    }

    /// Read a local Insomnia v4 JSON/YAML file and persist it atomically.
    pub fn import_insomnia_file(&self, path: impl AsRef<Path>) -> Result<InsomniaImportResultDto> {
        let mut state = self.lock();
        let imported = import_insomnia_file_into_workspace(&mut state.workspace, path)?;
        state.push_log(
            "info",
            format!(
                "导入 Insomnia 文件：{} 个集合，{} 个环境（{} 条警告）",
                imported.collections.len(),
                imported.environments.len(),
                imported.warnings.len()
            ),
        );
        Ok(InsomniaImportResultDto {
            collections: imported.collections,
            environments: imported.environments,
            warnings: imported.warnings,
            saved: true,
        })
    }

    /// Parse and persist a HAR 1.2 JSON document into the workspace.
    pub fn import_har_text(&self, args: ImportHarTextArgs) -> Result<HarImportResultDto> {
        let mut state = self.lock();
        let imported = import_har_into_workspace(&mut state.workspace, &args.text, args.options)?;
        state.push_log(
            "info",
            format!(
                "导入 HAR 集合 {}：{} / {} 条目（{} 条警告）",
                imported.collection.id,
                imported.imported_entries,
                imported.total_entries,
                imported.warnings.len()
            ),
        );
        Ok(HarImportResultDto {
            collection: imported.collection,
            warnings: imported.warnings,
            total_entries: imported.total_entries,
            imported_entries: imported.imported_entries,
            skipped_static_assets: imported.skipped_static_assets,
            skipped_duplicates: imported.skipped_duplicates,
            saved: true,
        })
    }

    /// Read a local HAR 1.2 `.har` file and persist it into the workspace.
    pub fn import_har_file(&self, args: ImportHarFileArgs) -> Result<HarImportResultDto> {
        let mut state = self.lock();
        let imported =
            import_har_file_into_workspace(&mut state.workspace, &args.path, args.options)?;
        state.push_log(
            "info",
            format!(
                "导入 HAR 文件集合 {}：{} / {} 条目（{} 条警告）",
                imported.collection.id,
                imported.imported_entries,
                imported.total_entries,
                imported.warnings.len()
            ),
        );
        Ok(HarImportResultDto {
            collection: imported.collection,
            warnings: imported.warnings,
            total_entries: imported.total_entries,
            imported_entries: imported.imported_entries,
            skipped_static_assets: imported.skipped_static_assets,
            skipped_duplicates: imported.skipped_duplicates,
            saved: true,
        })
    }

    /// Export a collection or folder as structured Markdown API documentation.
    /// Secrets are redacted by default while `{{variable}}` references remain.
    pub fn export_markdown(&self, args: ExportMarkdownArgs) -> Result<ExportPayload> {
        let state = self.lock();
        let collection = state
            .workspace
            .collection(args.collection_id)
            .cloned()
            .ok_or_else(|| {
                KitepostError::not_found(format!("集合不存在: {}", args.collection_id))
            })?;
        let mut redactor = service_redactor(&state);
        redactor.register_collection(&collection);
        redactor.register_url_encoded_variants_for_existing();

        let (file_stem, content) = match args.folder_id {
            Some(folder_id) => {
                let folder = collection.find_folder(folder_id).ok_or_else(|| {
                    KitepostError::not_found(format!(
                        "集合 {} 中不存在文件夹: {folder_id}",
                        collection.name
                    ))
                })?;
                let md =
                    export_folder_markdown(&collection, folder_id, Some(&redactor), args.options)?;
                (format!("{}-{}", collection.name, folder.name), md)
            }
            None => {
                let md = export_collection_markdown(&collection, Some(&redactor), args.options);
                (collection.name.clone(), md)
            }
        };

        Ok(ExportPayload {
            file_name: format!("{}.md", safe_file_stem(&file_stem)),
            content,
            include_secrets: args.options.include_secrets,
        })
    }

    // -----------------------------------------------------------------
    // WebDAV sync config, isolated credentials & sync operations
    // -----------------------------------------------------------------

    fn emit_webdav_status(&self, status: &WebDavStatusDto) {
        if let Ok(payload) = serde_json::to_value(status) {
            self.emit(EVENT_WEBDAV_STATUS_CHANGED, payload);
        }
    }

    /// Return the non-secret WebDAV configuration view for the active workspace.
    pub fn get_webdav_config(&self) -> WebDavConfigDto {
        let state = self.lock();
        build_webdav_config_dto(&state)
    }

    /// Save the active workspace's WebDAV configuration into `<app_config_dir>/sync-config.json`
    /// and update isolated credentials (`<app_config_dir>/credentials.json` with Unix 0600,
    /// or session-only in memory when `args.session_only == true`).
    pub fn save_webdav_config(&self, args: SaveWebDavConfigArgs) -> Result<WebDavConfigDto> {
        let mut state = self.lock();
        let ws_key = workspace_config_key(&state.root);

        let mut config = args.config;
        config.remote_url = config.remote_url.trim().to_string();
        config.remote_path = config.remote_path.trim().to_string();
        config.username = config.username.trim().to_string();

        // Merge incoming credentials with any currently held credentials for this workspace.
        let mut creds = active_webdav_credentials(&state, &ws_key);
        if let Some(password) = args.password {
            creds.password = password;
        }
        if let Some(passphrase) = args.e2ee_passphrase {
            creds.e2ee_passphrase = if passphrase.is_empty() {
                None
            } else {
                Some(passphrase)
            };
        }

        let has_any_cred = !creds.password.is_empty() || creds.e2ee_passphrase.is_some();

        let mut next_configs = state.sync_configs.clone();
        next_configs.insert(ws_key.clone(), config);

        let mut next_persisted = state.persisted_credentials.clone();
        let mut next_session = state.session_credentials.clone();

        if args.session_only {
            next_persisted.remove(&ws_key);
            if has_any_cred {
                next_session.insert(ws_key.clone(), creds);
            } else {
                next_session.remove(&ws_key);
            }
        } else {
            next_session.remove(&ws_key);
            if has_any_cred {
                next_persisted.insert(ws_key.clone(), creds);
            } else {
                next_persisted.remove(&ws_key);
            }
        }

        if let Some(config_dir) = &self.inner.config_dir {
            save_sync_configs(config_dir, &next_configs)?;
            save_credentials(config_dir, &next_persisted)?;
        }

        state.sync_configs = next_configs;
        state.persisted_credentials = next_persisted;
        state.session_credentials = next_session;
        state.sync_last_error.remove(&ws_key);
        state.sync_pending_conflicts.remove(&ws_key);
        state.push_log("info", "保存 WebDAV 同步配置");

        let dto = build_webdav_config_dto(&state);
        let status = build_webdav_status(&state);
        drop(state);
        self.emit_webdav_status(&status);
        Ok(dto)
    }

    /// Remove stored WebDAV password and E2EE passphrase for the active
    /// workspace from both memory and `<app_config_dir>/credentials.json`.
    pub fn clear_webdav_credentials(&self) -> Result<WebDavConfigDto> {
        let mut state = self.lock();
        let ws_key = workspace_config_key(&state.root);

        let mut next_persisted = state.persisted_credentials.clone();
        next_persisted.remove(&ws_key);
        if let Some(config_dir) = &self.inner.config_dir {
            save_credentials(config_dir, &next_persisted)?;
        }
        state.persisted_credentials = next_persisted;
        state.session_credentials.remove(&ws_key);
        state.push_log("info", "清除当前工作区 WebDAV 凭据");

        let dto = build_webdav_config_dto(&state);
        let status = build_webdav_status(&state);
        drop(state);
        self.emit_webdav_status(&status);
        Ok(dto)
    }

    /// Return the current WebDAV sync status for the active workspace.
    pub fn get_webdav_status(&self) -> WebDavStatusDto {
        let state = self.lock();
        build_webdav_status(&state)
    }

    /// Verify WebDAV connectivity and read/write permissions using optional
    /// unsaved form overrides or the currently saved workspace config.
    pub async fn test_webdav_connection(
        &self,
        args: TestWebDavConnectionArgs,
    ) -> Result<WebDavTestResult> {
        let (config, credentials, transport, redactor) = {
            let state = self.lock();
            let ws_key = workspace_config_key(&state.root);
            let mut config = args
                .config
                .unwrap_or_else(|| state.sync_configs.get(&ws_key).cloned().unwrap_or_default());
            config.remote_url = config.remote_url.trim().to_string();
            config.remote_path = config.remote_path.trim().to_string();
            config.username = config.username.trim().to_string();

            let mut credentials = active_webdav_credentials(&state, &ws_key);
            if let Some(password) = args.password {
                credentials.password = password;
            }
            if let Some(passphrase) = args.e2ee_passphrase {
                credentials.e2ee_passphrase = if passphrase.is_empty() {
                    None
                } else {
                    Some(passphrase)
                };
            }

            let transport = WebDavTransportOptions::from_settings(state.workspace.settings());
            let mut redactor = service_redactor(&state);
            register_adhoc_webdav_secrets(&config, &credentials, &mut redactor);
            (config, credentials, transport, redactor)
        };

        let result = core_test_webdav_connection(&config, &credentials, &transport)
            .await
            .map_err(|err| err.redacted(&redactor));

        match &result {
            Ok(info) => {
                let mut state = self.lock();
                state.push_log(
                    "info",
                    redactor.redact(&format!("测试 WebDAV 连接成功: {}", info.remote_url)),
                );
            }
            Err(error) => {
                let mut state = self.lock();
                state.push_log(
                    "warn",
                    redactor.redact(&format!("测试 WebDAV 连接失败: {}", error.message)),
                );
            }
        }
        result
    }

    /// Execute a WebDAV sync (`bidirectional`, `pull_only`, or `push_only`)
    /// for the active workspace's `collections/` and `environments/`.
    pub async fn sync_webdav(&self, args: SyncWebDavArgs) -> Result<SyncOutcome> {
        self.run_webdav_sync_inner(args.mode, None).await
    }

    /// Resolve previously reported WebDAV sync conflicts with explicit user
    /// choices (`keep_local` / `use_remote` / `keep_both`) and finish syncing.
    pub async fn resolve_webdav_conflicts(
        &self,
        args: ResolveWebDavConflictsArgs,
    ) -> Result<SyncOutcome> {
        self.run_webdav_sync_inner(SyncMode::Bidirectional, Some(args.resolutions))
            .await
    }

    async fn run_webdav_sync_inner(
        &self,
        mode: SyncMode,
        resolutions: Option<Vec<ConflictResolution>>,
    ) -> Result<SyncOutcome> {
        let (root, ws_key, start_generation, config, credentials, baseline, transport, redactor) = {
            let mut state = self.lock();
            if state.sync_in_progress {
                return Err(KitepostError::conflict("WebDAV 同步正在进行中，请稍候"));
            }
            let ws_key = workspace_config_key(&state.root);
            let config = state.sync_configs.get(&ws_key).cloned().unwrap_or_default();
            if !config.enabled {
                return Err(KitepostError::input(
                    "当前工作区未启用 WebDAV 同步，请先在同步设置中开启",
                ));
            }
            if config.remote_url.trim().is_empty() {
                return Err(KitepostError::input("WebDAV 服务器地址不能为空"));
            }
            let credentials = active_webdav_credentials(&state, &ws_key);
            let baseline = state
                .sync_baselines
                .get(&ws_key)
                .cloned()
                .or_else(|| {
                    self.inner.config_dir.as_ref().and_then(|dir| {
                        load_baseline_state(&sync_baseline_path(dir, &state.root)).ok()
                    })
                })
                .unwrap_or_default();
            let transport = WebDavTransportOptions::from_settings(state.workspace.settings());
            let mut redactor = service_redactor(&state);
            register_adhoc_webdav_secrets(&config, &credentials, &mut redactor);

            state.sync_in_progress = true;
            state.sync_last_error.remove(&ws_key);
            let status = build_webdav_status(&state);
            let root = state.root.clone();
            let start_generation = state.workspace_generation;
            drop(state);
            self.emit_webdav_status(&status);
            (
                root,
                ws_key,
                start_generation,
                config,
                credentials,
                baseline,
                transport,
                redactor,
            )
        };

        let mut guard = SyncInProgressGuard {
            inner: self.inner.clone(),
            armed: true,
        };

        let mut working_ws = match Workspace::open(&root) {
            Ok(ws) => ws,
            Err(error) => {
                let safe = error.redacted(&redactor);
                self.finish_webdav_sync_error(
                    &ws_key,
                    start_generation,
                    &safe,
                    &redactor,
                    &mut guard,
                );
                return Err(safe);
            }
        };

        let outcome_result = match resolutions {
            Some(ref choices) => {
                core_resolve_webdav_conflicts(
                    &mut working_ws,
                    &config,
                    &credentials,
                    &baseline,
                    &transport,
                    choices,
                )
                .await
            }
            None => {
                core_sync_webdav(
                    &mut working_ws,
                    &config,
                    &credentials,
                    &baseline,
                    &transport,
                    mode,
                )
                .await
            }
        }
        .map_err(|err| err.redacted(&redactor));

        match outcome_result {
            Ok(outcome) => {
                let status_to_emit = {
                    let mut state = self.lock();
                    state.sync_in_progress = false;
                    guard.armed = false;

                    if state.workspace_generation == start_generation {
                        match outcome.status {
                            SyncStatus::Synced => {
                                if let Some(next_baseline) = &outcome.next_baseline {
                                    if let Some(config_dir) = &self.inner.config_dir {
                                        let baseline_path = sync_baseline_path(config_dir, &root);
                                        if let Err(err) =
                                            save_baseline_state(&baseline_path, next_baseline)
                                        {
                                            let safe = err.redacted(&redactor);
                                            state.push_log(
                                                "warn",
                                                format!(
                                                    "保存 WebDAV 同步基线失败: {}",
                                                    safe.message
                                                ),
                                            );
                                        }
                                    }
                                    state
                                        .sync_baselines
                                        .insert(ws_key.clone(), next_baseline.clone());
                                }
                                // Reload collections/environments from disk while preserving
                                // in-memory session cookies.
                                if let Ok(mut reloaded) = Workspace::open(&root) {
                                    let existing_cookies =
                                        state.workspace.cookies().list().to_vec();
                                    *reloaded.cookies_mut() =
                                        CookieJar::from_cookies(existing_cookies);
                                    state.workspace = reloaded;
                                }
                                state.sync_last_error.remove(&ws_key);
                                state.sync_pending_conflicts.remove(&ws_key);
                                state.push_log(
                                    "info",
                                    format!(
                                        "WebDAV 同步完成：上传 {} 集合/{} 环境，拉取 {} 集合/{} 环境",
                                        outcome.uploaded_collections,
                                        outcome.uploaded_environments,
                                        outcome.downloaded_collections,
                                        outcome.downloaded_environments
                                    ),
                                );
                            }
                            SyncStatus::Conflict => {
                                state.sync_last_error.remove(&ws_key);
                                state
                                    .sync_pending_conflicts
                                    .insert(ws_key.clone(), outcome.conflicts.clone());
                                state.push_log(
                                    "warn",
                                    format!(
                                        "WebDAV 同步检测到 {} 项冲突，等待手动裁决",
                                        outcome.conflicts.len()
                                    ),
                                );
                            }
                        }
                    }
                    build_webdav_status(&state)
                };
                self.emit_webdav_status(&status_to_emit);
                Ok(outcome)
            }
            Err(safe_error) => {
                self.finish_webdav_sync_error(
                    &ws_key,
                    start_generation,
                    &safe_error,
                    &redactor,
                    &mut guard,
                );
                Err(safe_error)
            }
        }
    }

    fn finish_webdav_sync_error(
        &self,
        ws_key: &str,
        start_generation: u64,
        safe_error: &KitepostError,
        redactor: &Redactor,
        guard: &mut SyncInProgressGuard,
    ) {
        let status = {
            let mut state = self.lock();
            state.sync_in_progress = false;
            guard.armed = false;
            let safe_msg = redactor.redact(&safe_error.message);
            if state.workspace_generation == start_generation {
                state
                    .sync_last_error
                    .insert(ws_key.to_string(), safe_msg.clone());
            }
            state.push_log("warn", format!("WebDAV 同步失败: {safe_msg}"));
            build_webdav_status(&state)
        };
        self.emit_webdav_status(&status);
    }
}

struct SyncInProgressGuard {
    inner: Arc<ServiceInner>,
    armed: bool,
}

impl Drop for SyncInProgressGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.sync_in_progress = false;
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn snapshot_from_state(state: &ServiceState) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        data_dir: state.root.display().to_string(),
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

fn load_preferences(config_dir: &Path) -> Result<AppPreferences> {
    let path = config_dir.join(PREFERENCES_FILE);
    if !path.exists() {
        return Ok(AppPreferences::default());
    }
    let text = fs::read_to_string(&path).map_err(|err| {
        let mut e = KitepostError::from(err);
        e.path = Some(path.display().to_string());
        e
    })?;
    let parsed: AppPreferences = serde_json::from_str(&text).map_err(|err| {
        let mut e = KitepostError::corrupt_data(format!("解析应用偏好失败: {err}"));
        e.path = Some(path.display().to_string());
        e
    })?;
    Ok(parsed.normalized())
}

fn save_preferences(config_dir: &Path, prefs: &AppPreferences) -> Result<()> {
    let path = config_dir.join(PREFERENCES_FILE);
    let content = serde_json::to_string_pretty(prefs)?;
    atomic_write_text(&path, &content)
}

fn workspace_config_key(root: &Path) -> String {
    root.display().to_string()
}

fn sync_baseline_path(config_dir: &Path, workspace_root: &Path) -> PathBuf {
    config_dir
        .join(SYNC_STATE_DIR)
        .join(format!("{}.json", workspace_state_key(workspace_root)))
}

fn load_sync_configs(config_dir: &Path) -> Result<BTreeMap<String, WebDavConfig>> {
    let path = config_dir.join(SYNC_CONFIG_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text = fs::read_to_string(&path).map_err(|err| {
        let mut e = KitepostError::from(err);
        e.path = Some(path.display().to_string());
        e
    })?;
    let parsed: SyncConfigStore = serde_json::from_str(&text).map_err(|err| {
        let mut e = KitepostError::corrupt_data(format!("解析 WebDAV 同步配置失败: {err}"));
        e.path = Some(path.display().to_string());
        e
    })?;
    Ok(parsed.workspaces)
}

fn save_sync_configs(config_dir: &Path, configs: &BTreeMap<String, WebDavConfig>) -> Result<()> {
    let path = config_dir.join(SYNC_CONFIG_FILE);
    let store = SyncConfigStore {
        workspaces: configs.clone(),
    };
    let content = serde_json::to_string_pretty(&store)?;
    atomic_write_text(&path, &content)
}

fn load_credentials(config_dir: &Path) -> Result<BTreeMap<String, WebDavCredentials>> {
    let path = config_dir.join(CREDENTIALS_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text = fs::read_to_string(&path).map_err(|err| {
        let mut e = KitepostError::from(err);
        e.path = Some(path.display().to_string());
        e
    })?;
    let parsed: CredentialStore = serde_json::from_str(&text).map_err(|err| {
        let mut e = KitepostError::corrupt_data(format!("解析本机凭据文件失败: {err}"));
        e.path = Some(path.display().to_string());
        e
    })?;
    let mut out = BTreeMap::new();
    for (ws_key, entry) in parsed.webdav {
        out.insert(
            ws_key,
            WebDavCredentials {
                password: entry.password,
                e2ee_passphrase: entry.e2ee_passphrase.filter(|s| !s.is_empty()),
            },
        );
    }
    Ok(out)
}

fn save_credentials(
    config_dir: &Path,
    credentials: &BTreeMap<String, WebDavCredentials>,
) -> Result<()> {
    let path = config_dir.join(CREDENTIALS_FILE);
    if credentials.is_empty() {
        if path.exists() {
            fs::remove_file(&path)?;
        }
        return Ok(());
    }
    let mut webdav = BTreeMap::new();
    for (ws_key, cred) in credentials {
        webdav.insert(
            ws_key.clone(),
            StoredWebDavCredential {
                password: cred.password.clone(),
                e2ee_passphrase: cred.e2ee_passphrase.clone().filter(|s| !s.is_empty()),
            },
        );
    }
    let store = CredentialStore { webdav };
    let content = serde_json::to_string_pretty(&store)?;
    atomic_write_secret_bytes(&path, content.as_bytes())
}

fn active_webdav_credentials(state: &ServiceState, ws_key: &str) -> WebDavCredentials {
    if let Some(session) = state.session_credentials.get(ws_key) {
        return session.clone();
    }
    state
        .persisted_credentials
        .get(ws_key)
        .cloned()
        .unwrap_or_default()
}

fn build_webdav_config_dto(state: &ServiceState) -> WebDavConfigDto {
    let ws_key = workspace_config_key(&state.root);
    let config = state.sync_configs.get(&ws_key).cloned().unwrap_or_default();
    let session_only = state.session_credentials.contains_key(&ws_key);
    let creds = active_webdav_credentials(state, &ws_key);
    WebDavConfigDto {
        enabled: config.enabled,
        remote_url: config.remote_url,
        remote_path: config.remote_path,
        username: config.username,
        e2ee_enabled: config.e2ee_enabled,
        allow_plaintext_secrets: config.allow_plaintext_secrets,
        auto_sync_on_start: config.auto_sync_on_start,
        auto_sync_on_save: config.auto_sync_on_save,
        has_password: !creds.password.is_empty(),
        has_e2ee_passphrase: creds
            .e2ee_passphrase
            .as_deref()
            .is_some_and(|s| !s.is_empty()),
        credentials_session_only: session_only,
    }
}

fn build_webdav_status(state: &ServiceState) -> WebDavStatusDto {
    let ws_key = workspace_config_key(&state.root);
    let config = state.sync_configs.get(&ws_key).cloned().unwrap_or_default();
    let configured = !config.remote_url.trim().is_empty();
    let last_synced_at_ms = state
        .sync_baselines
        .get(&ws_key)
        .and_then(|baseline| baseline.last_synced_at_ms);
    let last_error = state.sync_last_error.get(&ws_key).cloned();
    let pending_conflicts = state
        .sync_pending_conflicts
        .get(&ws_key)
        .cloned()
        .unwrap_or_default();

    let sync_state = if !config.enabled || !configured {
        WebDavSyncState::Unconfigured
    } else if state.sync_in_progress {
        WebDavSyncState::Syncing
    } else if !pending_conflicts.is_empty() {
        WebDavSyncState::Conflict
    } else if last_error.is_some() {
        WebDavSyncState::Error
    } else if last_synced_at_ms.is_some() {
        WebDavSyncState::Synced
    } else {
        WebDavSyncState::Idle
    };

    WebDavStatusDto {
        state: sync_state,
        enabled: config.enabled,
        configured,
        e2ee_enabled: config.e2ee_enabled,
        last_synced_at_ms,
        last_error,
        pending_conflicts,
    }
}

fn extract_url_userinfo_password(raw_url: &str) -> Option<&str> {
    let after_scheme = raw_url.split_once("://")?.1;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let userinfo = authority.rsplit_once('@')?.0;
    let (_, password) = userinfo.split_once(':')?;
    if password.is_empty() {
        None
    } else {
        Some(password)
    }
}

fn register_adhoc_webdav_secrets(
    config: &WebDavConfig,
    credentials: &WebDavCredentials,
    redactor: &mut Redactor,
) {
    redactor.register_url_encoded_value(&credentials.password);
    if let Some(passphrase) = &credentials.e2ee_passphrase {
        redactor.register_url_encoded_value(passphrase);
    }
    if let Some(pwd) = extract_url_userinfo_password(config.remote_url.trim()) {
        redactor.register_url_encoded_value(pwd);
    }
}

fn register_webdav_secrets(state: &ServiceState, redactor: &mut Redactor) {
    for creds in state
        .persisted_credentials
        .values()
        .chain(state.session_credentials.values())
    {
        redactor.register_url_encoded_value(&creds.password);
        if let Some(passphrase) = &creds.e2ee_passphrase {
            redactor.register_url_encoded_value(passphrase);
        }
    }
    for config in state.sync_configs.values() {
        if let Some(pwd) = extract_url_userinfo_password(config.remote_url.trim()) {
            redactor.register_url_encoded_value(pwd);
        }
    }
}

fn service_redactor(state: &ServiceState) -> Redactor {
    let mut redactor = state.workspace.redactor();
    register_webdav_secrets(state, &mut redactor);
    redactor
}

fn open_directory_in_os(dir: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(dir);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("explorer");
        c.arg(dir);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(dir);
        c
    };
    cmd.spawn()
        .map_err(|err| KitepostError::io(format!("打开系统文件管理器失败: {err}")))?;
    Ok(())
}

fn extract_content_type(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn safe_image_mime(content_type: Option<&str>) -> Option<&'static str> {
    let media_type = content_type?.split(';').next()?.trim().to_ascii_lowercase();
    match media_type.as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        "image/svg+xml" => Some("image/svg+xml"),
        _ => None,
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn build_image_data_url(content_type: Option<&str>, bytes: &[u8]) -> Option<String> {
    let mime = safe_image_mime(content_type)?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_PREVIEW_BYTES {
        return None;
    }
    Some(format!("data:{mime};base64,{}", encode_base64(bytes)))
}

fn utf8_truncated_preview(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).into_owned(), false);
    }
    // Back off up to 3 bytes to avoid splitting a multi-byte UTF-8 sequence.
    let mut end = max_bytes;
    while end > 0 && end > max_bytes.saturating_sub(4) && (bytes[end] & 0b1100_0000) == 0b1000_0000
    {
        end -= 1;
    }
    (String::from_utf8_lossy(&bytes[..end]).into_owned(), true)
}

fn merge_cookie_jar_diff(target: &mut CookieJar, before: &[StoredCookie], after: &CookieJar) {
    for old in before {
        let still_present = after.list().iter().any(|cookie| {
            cookie.name == old.name && cookie.domain == old.domain && cookie.path == old.path
        });
        if !still_present {
            target.delete(&old.domain, &old.path, &old.name);
        }
    }
    for updated in after.list() {
        let unchanged = before.iter().any(|old| old == updated);
        if !unchanged {
            target.upsert(updated.clone());
        }
    }
}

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
            .map(|result| RequestResultDto::from_result_with_options(result, redactor, false, true))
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
    register_params_secret_values(&request.path_params, &mut redactor);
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
    let stem = stem
        .trim_matches(|ch: char| ch == '.' || ch == ' ')
        .to_string();
    if stem.is_empty() {
        "kitepost".to_string()
    } else {
        stem
    }
}

/// Atomically write raw bytes through a same-directory temp file + rename.
fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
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
        file.write_all(bytes)?;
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

/// Atomically write sensitive credential bytes with owner-only permissions
/// (`0600` on Unix) set at file creation time before any secret bytes touch disk.
fn atomic_write_secret_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(
        ".kitepost-cred-{}-{}.part",
        std::process::id(),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp_path, path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Atomically write UTF-8 text through a same-directory temp file + rename.
fn atomic_write_text(path: &Path, content: &str) -> Result<()> {
    atomic_write_bytes(path, content.as_bytes())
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
            copy.items = folder.items.iter().map(clone_item_with_new_ids).collect();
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
            self.events().into_iter().map(|(name, _)| name).collect()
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

    async fn large_handler() -> Response {
        // 2.5 MiB body exceeding MAX_PREVIEW_BYTES (2 MiB).
        let payload = "A".repeat(2 * 1024 * 1024 + 512 * 1024);
        (
            StatusCode::OK,
            [(
                axum::http::header::CONTENT_TYPE,
                "text/plain; charset=utf-8",
            )],
            payload,
        )
            .into_response()
    }

    async fn image_handler() -> Response {
        // Minimal valid PNG header + non-UTF8 binary payload.
        let bytes: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0xFF, 0x00, 0xAB,
        ];
        (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "image/png")],
            bytes,
        )
            .into_response()
    }

    async fn login_cookie_handler() -> Response {
        (
            StatusCode::OK,
            [(
                axum::http::header::SET_COOKIE,
                "session_id=SUPER-SECRET-COOKIE-9988; Path=/; HttpOnly; SameSite=Lax",
            )],
            Json(json!({ "logged_in": true })),
        )
            .into_response()
    }

    async fn check_cookie_handler(headers: HeaderMap) -> Response {
        let cookie = headers
            .get(axum::http::header::COOKIE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        Json(json!({ "cookie": cookie })).into_response()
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
                .route("/users/{id}", any(echo_handler))
                .route("/fail", any(status_handler))
                .route("/slow", any(echo_handler))
                .route("/delay/{ms}", any(echo_handler))
                .route("/large", any(large_handler))
                .route("/image", any(image_handler))
                .route("/login-cookie", any(login_cookie_handler))
                .route("/check-cookie", any(check_cookie_handler))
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
        environment
            .variables
            .push(kitepost_core::model::Variable::new("baseUrl", "http://invalid.local").secret());
        environment
            .variables
            .push(kitepost_core::model::Variable::new("token", secret).secret());
        environment
            .variables
            .push(kitepost_core::model::Variable::new(
                "baseUrl",
                "http://127.0.0.1",
            ));
        let mut request = Request::new("Me", HttpMethod::Get, url);
        request.id = request_id;
        request
            .headers
            .push(kitepost_core::model::Param::new("Authorization", "Bearer {{token}}").secret());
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
        edited
            .headers
            .push(kitepost_core::model::Param::new("X-Test", "1"));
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
        env_edit.variables.push(kitepost_core::model::Variable::new(
            "base",
            "http://127.0.0.1",
        ));
        service
            .save_environment(env_edit.clone())
            .expect("save env");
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
        assert_eq!(
            reopened.settings().active_environment_id,
            Some(environment.id)
        );

        let cli_workspace = Workspace::open(&info.workspace_dir).expect("core workspace open");
        assert_eq!(
            cli_workspace
                .resolve_collection("Persisted")
                .expect("by name")
                .id,
            collection.id
        );
        assert_eq!(
            cli_workspace
                .resolve_environment("Env A")
                .expect("by name")
                .id,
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
        request
            .scripts
            .push_pre_request("pm.variables.set('client', 'desktop');");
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
                tab_id: None,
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
        request.scripts.push_pre_request("pm.unsupportedExample();");

        let response = service
            .send_request(SendRequestArgs {
                tab_id: None,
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
        assert!(result.script_errors[0]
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
                tab_id: None,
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
                tab_id: None,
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
                tab_id: None,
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
                    tab_id: None,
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
                    tab_id: None,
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
                tab_id: None,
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
                tab_id: None,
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
                tab_id: None,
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
        assert_eq!(
            server.state.hits()[0].2.iter().any(|(k, v)| {
                k.eq_ignore_ascii_case("authorization") && v == &format!("Bearer {SECRET}")
            }),
            true
        );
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
            assert!(
                text.contains("REDACTED"),
                "history snapshot not redacted: {text}"
            );
            found_history = true;
        }
        assert!(found_history);

        // Error messages that embed the URL are redacted too.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut error_request = simple_request("Bad", HttpMethod::Get, "http://127.0.0.1/{{bad}}");
        error_request.url = format!("http://127.0.0.1:{closed_port}/?token={SECRET}");
        error_request
            .query
            .push(kitepost_core::model::Param::new("token", SECRET).secret());
        let response = service
            .send_request(SendRequestArgs {
                tab_id: None,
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
        assert!(
            !result_json.contains(SECRET),
            "result leaked secret: {result_json}"
        );
        assert!(!sink.serialized().contains(SECRET));
        assert!(!serde_json::to_string(&service.logs())
            .unwrap()
            .contains(SECRET));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn script_assigned_secret_values_are_redacted_in_errors_assertions_events_logs_and_history(
    ) {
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
        let mut invalid =
            simple_request("InvalidUrl", HttpMethod::Get, "http://bad host/{{token}}");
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
        collection.items.push(Item::Request(invalid.clone()));
        collection.items.push(Item::Request(assertion.clone()));
        service.save_collection(collection.clone()).unwrap();

        // --- Scenario 1 assertions ---
        let response = service
            .send_request(SendRequestArgs {
                tab_id: None,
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
        let current_json = serde_json::to_string(&service.current_result().unwrap()).unwrap();
        assert!(!current_json.contains(ERR_SECRET));

        // --- Scenario 2 assertions ---
        let response = service
            .send_request(SendRequestArgs {
                tab_id: None,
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
        let current_json = serde_json::to_string(&service.current_result().unwrap()).unwrap();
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
            service.lock().runs.insert(
                id,
                RunRecord {
                    handle: RunHandle::new(),
                    finished: false,
                    result: None,
                    report: None,
                    final_progress: None,
                    error_message: None,
                },
            );
            service.fail_run(id, "test".into());
        }
        assert_eq!(service.lock().runs.len(), MAX_COMPLETED_RUNS);
        assert_eq!(
            service.run_progress(ids[0]).unwrap_err().kind,
            ErrorKind::NotFound
        );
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
        assert!(sink.wait_for(|events| events.iter().any(|(name, _)| name == EVENT_RUN_FINISHED)));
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
        assert_eq!(names.last().map(String::as_str), Some(EVENT_RUN_FINISHED));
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
        assert!(sink.wait_for(|events| events.iter().any(|(name, _)| name == EVENT_RUN_FINISHED)));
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
            .import_curl(
                "curl -X POST 'http://127.0.0.1/echo?x=1&y=2' -H 'X-Test: a b' -d '{\"a\":1}'",
            )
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
        request
            .headers
            .push(kitepost_core::model::Param::new("Authorization", "Bearer {{token}}").secret());
        request
            .headers
            .push(kitepost_core::model::Param::new("X-Api-Key", "LITERAL-CURL-SECRET").secret());
        let exported = service.export_curl(ExportCurlArgs {
            request: request.clone(),
            redact_secrets: true,
            collection_id: None,
            environment_id: None,
        });
        assert!(exported.contains("{{path}}"));
        assert!(exported.contains("{{token}}"));
        assert!(!exported.contains("LITERAL-CURL-SECRET"));
        let raw = service.export_curl(ExportCurlArgs {
            request,
            redact_secrets: false,
            collection_id: None,
            environment_id: None,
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

    // ------------------------------------------------------------------
    // T3: Multi-tab concurrency, response byte cache, app prefs,
    // multi-workspace switching, report export, cookies, OpenAPI, snippets
    // ------------------------------------------------------------------

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn multi_tab_concurrent_sends_do_not_cancel_or_overwrite_each_other() {
        let server = TestServer::start().await;
        let (_dir, _sink, service) = new_service();
        let collection = service
            .create_collection(CreateCollectionArgs {
                name: "Tabs".into(),
                description: None,
            })
            .unwrap();

        let slow_a = simple_request("SlowA", HttpMethod::Get, &server.url("/delay/350"));
        let fast_b = simple_request("FastB", HttpMethod::Get, &server.url("/ok"));
        let slow_a_id = slow_a.id;
        let fast_b_id = fast_b.id;

        let svc_a = service.clone();
        let handle_a = tokio::spawn(async move {
            svc_a
                .send_request(SendRequestArgs {
                    tab_id: Some("tab-a".into()),
                    request_seq: 1,
                    request_id: slow_a_id,
                    request: slow_a,
                    collection_id: Some(collection.id),
                    environment_id: None,
                    timeout_ms: Some(10_000),
                })
                .await
        });
        assert!(server.state.wait_hits(1));

        // Sending in tab-b while tab-a is in-flight must NOT cancel tab-a.
        let resp_b = service
            .send_request(SendRequestArgs {
                tab_id: Some("tab-b".into()),
                request_seq: 1,
                request_id: fast_b_id,
                request: fast_b,
                collection_id: Some(collection.id),
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .expect("tab-b send");
        assert!(resp_b.accepted);
        assert_eq!(resp_b.tab_id, "tab-b");
        assert_eq!(
            resp_b.result.as_ref().unwrap().status,
            RequestStatus::Passed
        );

        let resp_a = handle_a.await.expect("join a").expect("tab-a send");
        assert!(resp_a.accepted);
        assert_eq!(resp_a.tab_id, "tab-a");
        assert_eq!(
            resp_a.result.as_ref().unwrap().status,
            RequestStatus::Passed
        );

        // Each tab keeps its own independent result.
        assert_eq!(
            service.current_result_for_tab("tab-a").unwrap().request_id,
            slow_a_id
        );
        assert_eq!(
            service.current_result_for_tab("tab-b").unwrap().request_id,
            fast_b_id
        );

        // Cancelling tab-c does not cancel tab-d.
        let slow_c = simple_request("SlowC", HttpMethod::Get, &server.url("/slow"));
        let slow_d = simple_request("SlowD", HttpMethod::Get, &server.url("/delay/300"));
        let slow_c_id = slow_c.id;
        let slow_d_id = slow_d.id;
        let svc_c = service.clone();
        let svc_d = service.clone();
        let h_c = tokio::spawn(async move {
            svc_c
                .send_request(SendRequestArgs {
                    tab_id: Some("tab-c".into()),
                    request_seq: 1,
                    request_id: slow_c_id,
                    request: slow_c,
                    collection_id: Some(collection.id),
                    environment_id: None,
                    timeout_ms: Some(10_000),
                })
                .await
        });
        let h_d = tokio::spawn(async move {
            svc_d
                .send_request(SendRequestArgs {
                    tab_id: Some("tab-d".into()),
                    request_seq: 1,
                    request_id: slow_d_id,
                    request: slow_d,
                    collection_id: Some(collection.id),
                    environment_id: None,
                    timeout_ms: Some(10_000),
                })
                .await
        });
        assert!(server.state.wait_hits(4));
        assert!(service.cancel_request_in_tab(Some("tab-c"), 1, slow_c_id));
        let res_c = h_c.await.unwrap().unwrap();
        let res_d = h_d.await.unwrap().unwrap();
        assert_eq!(res_c.result.unwrap().status, RequestStatus::Cancelled);
        assert_eq!(res_d.result.unwrap().status, RequestStatus::Passed);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn large_response_truncates_preview_and_binary_image_saves_exact_bytes_without_history_leak(
    ) {
        let server = TestServer::start().await;
        let (dir, _sink, service) = new_service();

        // 1. > 2 MiB response truncates preview and serves full text from cache.
        let large_req = simple_request("Large", HttpMethod::Get, &server.url("/large"));
        let large_resp = service
            .send_request(SendRequestArgs {
                tab_id: Some("tab-large".into()),
                request_seq: 1,
                request_id: large_req.id,
                request: large_req,
                collection_id: None,
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        let payload = large_resp.result.unwrap().response.unwrap();
        assert!(payload.body_truncated);
        assert_eq!(payload.body_len, 2 * 1024 * 1024 + 512 * 1024);
        assert!(payload.body_text.len() <= MAX_PREVIEW_BYTES);
        assert!(payload.body_json.is_none());

        let full = service.get_response_full_text(payload.response_id).unwrap();
        assert_eq!(full.len(), payload.body_len);
        assert!(service.release_response(payload.response_id));
        assert_eq!(
            service
                .get_response_full_text(payload.response_id)
                .unwrap_err()
                .kind,
            ErrorKind::NotFound
        );

        // 2. Binary PNG produces safe image_data_url and saves byte-identical file.
        let img_req = simple_request("Image", HttpMethod::Get, &server.url("/image"));
        let img_resp = service
            .send_request(SendRequestArgs {
                tab_id: Some("tab-img".into()),
                request_seq: 1,
                request_id: img_req.id,
                request: img_req,
                collection_id: None,
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        let img_payload = img_resp.result.unwrap().response.unwrap();
        assert!(!img_payload.body_is_utf8);
        assert!(!img_payload.body_truncated);
        assert_eq!(img_payload.content_type.as_deref(), Some("image/png"));
        let data_url = img_payload
            .image_data_url
            .as_deref()
            .expect("image preview");
        assert!(data_url.starts_with("data:image/png;base64,"));

        let out_file = dir.path().join("saved.png");
        service
            .save_response_body(img_payload.response_id, &out_file)
            .unwrap();
        let saved_bytes = std::fs::read(&out_file).unwrap();
        assert_eq!(
            saved_bytes,
            vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0xFF, 0x00, 0xAB]
        );

        // 3. History files must never contain response bodies.
        for entry in std::fs::read_dir(dir.path().join("history")).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains(&"A".repeat(1024)));
            assert!(!text.contains("data:image/png"));
        }
    }

    #[test]
    fn app_preferences_and_atomic_workspace_switching_work_and_reject_corrupt_targets() {
        let default_dir = tempfile::tempdir().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        let custom_dir = tempfile::tempdir().unwrap();
        let corrupt_dir = tempfile::tempdir().unwrap();

        let sink = Arc::new(NoopEventSink);
        let service =
            AppService::open_with_config(default_dir.path(), config_dir.path(), sink.clone())
                .unwrap();

        // Default workspace + preferences persistence in config_dir (not workspace).
        assert!(service.data_dir_info().is_default);
        let mut prefs = service.app_prefs();
        prefs.ui.theme = "dark".into();
        prefs.ui.split_direction = "vertical".into();
        prefs.ui.sidebar_width = 340;
        prefs.ui.split_ratio = 0.62;
        let saved_prefs = service.save_app_prefs(prefs).unwrap();
        assert_eq!(saved_prefs.ui.theme, "dark");
        assert_eq!(saved_prefs.ui.split_direction, "vertical");
        assert!(config_dir.path().join(PREFERENCES_FILE).exists());
        assert!(!default_dir.path().join(PREFERENCES_FILE).exists());

        // Create data in default workspace.
        service
            .create_collection(CreateCollectionArgs {
                name: "DefaultCol".into(),
                description: None,
            })
            .unwrap();

        // Switch to a valid custom workspace.
        let snap = service.switch_workspace(custom_dir.path()).unwrap();
        assert!(snap.collections.is_empty());
        assert!(!service.data_dir_info().is_default);
        assert!(service
            .list_recent_workspaces()
            .contains(&custom_dir.path().display().to_string()));
        assert!(!custom_dir.path().join(PREFERENCES_FILE).exists());

        service
            .create_collection(CreateCollectionArgs {
                name: "CustomCol".into(),
                description: None,
            })
            .unwrap();

        // Switching to a corrupt workspace fails without altering current workspace or corrupt file.
        let bad_collections = corrupt_dir.path().join("collections");
        std::fs::create_dir_all(&bad_collections).unwrap();
        let bad_file = bad_collections.join(format!("{}.json", Uuid::new_v4()));
        std::fs::write(&bad_file, "{ broken json").unwrap();
        let err = service
            .switch_workspace(corrupt_dir.path())
            .expect_err("corrupt workspace rejected");
        assert_eq!(err.kind, ErrorKind::CorruptData);
        assert_eq!(service.list_collections().len(), 1);
        assert_eq!(service.list_collections()[0].name, "CustomCol");
        assert_eq!(std::fs::read_to_string(&bad_file).unwrap(), "{ broken json");

        // Reopening with config_dir restores active custom workspace and dark theme.
        let reopened =
            AppService::open_with_config(default_dir.path(), config_dir.path(), sink).unwrap();
        assert_eq!(reopened.app_prefs().ui.theme, "dark");
        assert_eq!(reopened.list_collections().len(), 1);
        assert_eq!(reopened.list_collections()[0].name, "CustomCol");

        // Resetting returns to default workspace with original data intact.
        let default_snap = reopened.reset_default_workspace().unwrap();
        assert!(reopened.data_dir_info().is_default);
        assert_eq!(default_snap.collections.len(), 1);
        assert_eq!(default_snap.collections[0].name, "DefaultCol");
    }

    #[test]
    fn open_with_config_falls_back_without_recreating_removed_workspace_and_rejects_blank_switch() {
        let default_dir = tempfile::tempdir().unwrap();
        let config_dir = tempfile::tempdir().unwrap();
        let parent_dir = tempfile::tempdir().unwrap();
        let removed_ws = parent_dir.path().join("removed-workspace");
        let sink = Arc::new(NoopEventSink);

        let service =
            AppService::open_with_config(default_dir.path(), config_dir.path(), sink.clone())
                .unwrap();
        service
            .create_collection(CreateCollectionArgs {
                name: "DefaultSaved".into(),
                description: None,
            })
            .unwrap();

        // Empty or whitespace-only paths must be rejected without touching the active workspace.
        let empty_err = service
            .switch_workspace("")
            .expect_err("empty workspace path rejected");
        assert_eq!(empty_err.kind, ErrorKind::Input);
        let blank_err = service
            .switch_workspace("   \t ")
            .expect_err("whitespace workspace path rejected");
        assert_eq!(blank_err.kind, ErrorKind::Input);
        assert!(service.data_dir_info().is_default);
        assert_eq!(service.list_collections().len(), 1);
        assert_eq!(service.list_collections()[0].name, "DefaultSaved");

        // Switch to a custom workspace inside an existing parent, then remove that directory.
        service.switch_workspace(&removed_ws).unwrap();
        assert!(removed_ws.is_dir());
        assert_eq!(
            service.app_prefs().active_workspace_dir.as_deref(),
            Some(removed_ws.to_string_lossy().as_ref())
        );
        drop(service);
        std::fs::remove_dir_all(&removed_ws).unwrap();
        assert!(!removed_ws.exists());

        // Reopening must fall back to default_root, log a warn, clear active_workspace_dir,
        // and MUST NOT silently recreate the removed custom workspace directory.
        let reopened =
            AppService::open_with_config(default_dir.path(), config_dir.path(), sink).unwrap();
        assert!(
            !removed_ws.exists(),
            "removed workspace directory must not be recreated on startup"
        );
        assert!(reopened.data_dir_info().is_default);
        assert_eq!(reopened.app_prefs().active_workspace_dir, None);
        assert_eq!(reopened.list_collections().len(), 1);
        assert_eq!(reopened.list_collections()[0].name, "DefaultSaved");
        assert!(
            reopened.logs().iter().any(
                |entry| entry.level == "warn" && entry.message.contains("上次工作区目录不存在")
            ),
            "expected startup warning log, got: {:?}",
            reopened.logs()
        );
        // Persisted preferences.json should also have active_workspace_dir cleared.
        let persisted = load_preferences(config_dir.path()).unwrap();
        assert_eq!(persisted.active_workspace_dir, None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cookies_auto_roundtrip_crud_persistence_and_redaction() {
        let server = TestServer::start().await;
        let (dir, sink, service) = new_service();

        // 1. Login endpoint sets HttpOnly cookie; ResponsePayload exposes parsed Set-Cookie.
        let login_req = simple_request("Login", HttpMethod::Get, &server.url("/login-cookie"));
        let login_resp = service
            .send_request(SendRequestArgs {
                tab_id: None,
                request_seq: 1,
                request_id: login_req.id,
                request: login_req,
                collection_id: None,
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        let login_payload = login_resp.result.unwrap().response.unwrap();
        assert_eq!(login_payload.cookies.len(), 1);
        assert_eq!(login_payload.cookies[0].name, "session_id");
        assert!(login_payload.cookies[0].http_only);
        assert_eq!(service.list_cookies().len(), 1);

        // 2. Follow-up request automatically sends the stored cookie; sent_request redacts it.
        let check_req = simple_request("Check", HttpMethod::Get, &server.url("/check-cookie"));
        let check_resp = service
            .send_request(SendRequestArgs {
                tab_id: None,
                request_seq: 2,
                request_id: check_req.id,
                request: check_req,
                collection_id: None,
                environment_id: None,
                timeout_ms: Some(10_000),
            })
            .await
            .unwrap();
        let check_result = check_resp.result.unwrap();
        assert_eq!(
            check_result
                .response
                .as_ref()
                .unwrap()
                .body_json
                .as_ref()
                .unwrap()["cookie"],
            "session_id=SUPER-SECRET-COOKIE-9988"
        );
        let sent_json = serde_json::to_string(&check_result.sent_request).unwrap();
        assert!(!sent_json.contains("SUPER-SECRET-COOKIE-9988"));
        assert!(!sink.serialized().contains("SUPER-SECRET-COOKIE-9988"));
        assert!(!serde_json::to_string(&service.logs())
            .unwrap()
            .contains("SUPER-SECRET-COOKIE-9988"));

        // 3. Persistence toggle writes and removes cookies.json.
        let mut settings = service.settings();
        settings.persist_cookies = Some(true);
        service.save_settings(settings.clone()).unwrap();
        assert!(dir.path().join("cookies.json").exists());
        settings.persist_cookies = Some(false);
        service.save_settings(settings).unwrap();
        assert!(!dir.path().join("cookies.json").exists());

        // 4. CRUD: upsert, delete, clear by domain and clear all.
        service
            .upsert_cookie(StoredCookie {
                name: "theme".into(),
                value: "dark".into(),
                domain: "example.test".into(),
                host_only: true,
                path: "/".into(),
                expires_at_ms: None,
                http_only: false,
                secure: false,
                same_site: Some("Lax".into()),
            })
            .unwrap();
        assert_eq!(service.list_cookies().len(), 2);
        assert!(service
            .delete_cookie(DeleteCookieArgs {
                domain: "example.test".into(),
                path: "/".into(),
                name: "theme".into(),
            })
            .unwrap());
        assert_eq!(service.list_cookies().len(), 1);
        assert_eq!(service.clear_cookies(None).unwrap(), 1);
        assert!(service.list_cookies().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn export_run_report_openapi_import_and_multilang_snippets_work() {
        let server = TestServer::start().await;
        let (_dir, sink, service) = new_service();

        // 1. OpenAPI YAML import (with OAuth2 warning + tags grouping).
        let openapi_yaml = r#"
openapi: 3.0.3
info:
  title: PetStore
  version: 1.0.0
servers:
  - url: http://127.0.0.1:8787
components:
  securitySchemes:
    bearerAuth:
      type: http
      scheme: bearer
    oauth:
      type: oauth2
      flows:
        implicit:
          authorizationUrl: https://example.com/auth
          scopes: {}
paths:
  /pets:
    get:
      tags: [Pets]
      summary: List pets
      responses:
        '200':
          description: ok
"#;
        let imported = service
            .import_openapi_text(ImportOpenApiTextArgs {
                text: openapi_yaml.into(),
                grouping: OpenApiGrouping::Tags,
            })
            .unwrap();
        assert_eq!(imported.kind, ImportKind::Collection);
        let openapi_col = imported.collection.unwrap();
        assert_eq!(openapi_col.name, "PetStore");
        assert!(!imported.warnings.is_empty());

        // 2. 6-language snippet generation with inherited collection auth + secret redaction.
        let mut col = Collection::new("SnippetApi");
        col.auth = kitepost_core::model::Auth::Bearer {
            token: "SNIPPET-SECRET-TOKEN-4455".into(),
        };
        let mut req = simple_request("Create", HttpMethod::Post, "{{baseUrl}}/items");
        req.body = RequestBody::Raw {
            content_type: "application/json".into(),
            text: "{\"ok\":true}".into(),
        };
        col.items.push(Item::Request(req.clone()));
        service.save_collection(col.clone()).unwrap();

        for target in SnippetTarget::ALL {
            let redacted = service.generate_snippet(GenerateSnippetArgs {
                request: req.clone(),
                target,
                collection_id: Some(col.id),
                environment_id: None,
                redact_secrets: true,
            });
            assert!(!redacted.is_empty());
            assert!(
                !redacted.contains("SNIPPET-SECRET-TOKEN-4455"),
                "target {target} leaked secret: {redacted}"
            );
            assert!(
                redacted.contains("{{baseUrl}}"),
                "target {target} lost template var: {redacted}"
            );

            let plain = service.generate_snippet(GenerateSnippetArgs {
                request: req.clone(),
                target,
                collection_id: Some(col.id),
                environment_id: None,
                redact_secrets: false,
            });
            assert!(
                plain.contains("SNIPPET-SECRET-TOKEN-4455"),
                "target {target} missing plaintext when opted in: {plain}"
            );
        }

        // 3. Batch run report export (text & json, redacted) + response_summary.
        let mut batch_col = Collection::new("ReportCol");
        let mut batch_req = simple_request("Ping", HttpMethod::Get, &server.url("/ok"));
        batch_req.auth = kitepost_core::model::Auth::Bearer {
            token: "BATCH-REPORT-SECRET-9900".into(),
        };
        batch_col.items.push(Item::Request(batch_req));
        service.save_collection(batch_col.clone()).unwrap();

        let started = service
            .start_run(StartRunArgs {
                collection_id: batch_col.id,
                folder: None,
                environment_id: None,
                timeout_ms: Some(5000),
            })
            .unwrap();
        assert!(sink.wait_for(|events| events.iter().any(|(name, _)| name == EVENT_RUN_FINISHED)));

        let run_result = service.run_result(started.run_id).unwrap();
        let summary = run_result.requests[0]
            .response_summary
            .as_ref()
            .expect("response summary");
        assert_eq!(summary.status, 200);
        assert!(!summary.body_preview.contains("BATCH-REPORT-SECRET-9900"));

        let json_report = service
            .export_run_report(ExportRunReportArgs {
                run_id: started.run_id,
                format: "json".into(),
            })
            .unwrap();
        assert!(json_report.file_name.ends_with(".json"));
        assert!(!json_report.content.contains("BATCH-REPORT-SECRET-9900"));
        let parsed: Value = serde_json::from_str(&json_report.content).unwrap();
        assert_eq!(parsed["exit_code"], 0);

        let text_report = service
            .export_run_report(ExportRunReportArgs {
                run_id: started.run_id,
                format: "text".into(),
            })
            .unwrap();
        assert!(text_report.file_name.ends_with(".txt"));
        assert!(!text_report.content.contains("BATCH-REPORT-SECRET-9900"));
    }

    #[test]
    fn base64_encoder_matches_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn response_cache_enforces_lru_bounds_and_image_preview_cap() {
        let mut cache = ResponseCache::default();
        let mut ids = Vec::new();
        for i in 0..=MAX_CACHED_RESPONSES {
            let id = Uuid::new_v4();
            ids.push(id);
            assert!(cache.insert(
                id,
                vec![i as u8; 16],
                Some("application/octet-stream".into())
            ));
            if i == 0 {
                // Touch ids[0] won't protect it once 32 newer inserts arrive.
            }
        }
        assert_eq!(cache.entries.len(), MAX_CACHED_RESPONSES);
        assert!(cache.get(ids[0]).is_none(), "oldest entry evicted");
        assert!(
            cache.get(ids[1]).is_some(),
            "second entry retained and bumped"
        );
        let extra = Uuid::new_v4();
        assert!(cache.insert(extra, vec![1; 16], None));
        assert!(cache.get(ids[1]).is_some(), "recently accessed entry kept");
        assert!(cache.get(ids[2]).is_none(), "least recently used evicted");

        // Oversized image (> 5 MiB) does not produce an inline data URL.
        let oversized = vec![0x89u8; MAX_IMAGE_PREVIEW_BYTES + 1];
        assert!(build_image_data_url(Some("image/png"), &oversized).is_none());
        // Non-image MIME types never produce an image data URL.
        assert!(build_image_data_url(Some("text/html"), b"<svg/>").is_none());
    }

    #[test]
    fn app_preferences_theme_preset_density_and_workspace_sessions_persist_and_migrate() {
        let ws = TempDir::new().unwrap();
        let cfg = TempDir::new().unwrap();

        // 1. Legacy preferences.json with theme=dark and no theme_preset/density/workspace_sessions.
        fs::write(
            cfg.path().join(PREFERENCES_FILE),
            r#"{"ui":{"theme":"dark","split_direction":"horizontal","sidebar_width":300,"split_ratio":0.5,"sidebar_collapsed":false,"response_wrap":true,"editor_font_size":14}}"#,
        )
        .unwrap();
        let service =
            AppService::open_with_config(ws.path(), cfg.path(), Arc::new(NoopEventSink)).unwrap();
        let loaded = service.app_prefs();
        assert_eq!(loaded.ui.theme, "dark");
        assert_eq!(loaded.ui.theme_preset, "obsidian");
        assert_eq!(loaded.ui.density, "comfortable");
        assert!(loaded.workspace_sessions.is_empty());

        // 2. Legacy light theme maps to porcelain.
        fs::write(
            cfg.path().join(PREFERENCES_FILE),
            r#"{"ui":{"theme":"light"}}"#,
        )
        .unwrap();
        let service_light =
            AppService::open_with_config(ws.path(), cfg.path(), Arc::new(NoopEventSink)).unwrap();
        assert_eq!(service_light.app_prefs().ui.theme_preset, "porcelain");

        // 3. Save theme_preset, density and workspace_sessions (with duplicates/empty normalized).
        let mut prefs = service.app_prefs();
        prefs.ui.theme_preset = "tokyo-night".to_string();
        prefs.ui.density = "compact".to_string();
        let ws_key = ws.path().display().to_string();
        prefs.workspace_sessions.insert(
            ws_key.clone(),
            WorkspaceSession {
                open_tabs: vec![
                    PersistedTabRef {
                        kind: PersistedTabKind::Request,
                        entity_id: "req-1".to_string(),
                        collection_id: Some("col-1".to_string()),
                        pinned: true,
                    },
                    PersistedTabRef {
                        kind: PersistedTabKind::Request,
                        entity_id: "req-1".to_string(),
                        collection_id: Some("col-1".to_string()),
                        pinned: false,
                    },
                    PersistedTabRef {
                        kind: PersistedTabKind::Environment,
                        entity_id: "env-1".to_string(),
                        collection_id: None,
                        pinned: false,
                    },
                    PersistedTabRef {
                        kind: PersistedTabKind::Folder,
                        entity_id: "   ".to_string(),
                        collection_id: None,
                        pinned: false,
                    },
                ],
                active_tab_key: Some("request:req-1".to_string()),
            },
        );

        let saved = service.save_app_prefs(prefs).unwrap();
        assert_eq!(saved.ui.theme_preset, "tokyo_night");
        assert_eq!(saved.ui.density, "compact");
        let session = saved.workspace_sessions.get(&ws_key).expect("session");
        assert_eq!(session.open_tabs.len(), 2);
        assert!(session.open_tabs[0].pinned);
        assert_eq!(session.open_tabs[1].kind, PersistedTabKind::Environment);
        assert_eq!(session.active_tab_key.as_deref(), Some("request:req-1"));

        // 4. Restart restores everything cleanly from preferences.json.
        let restarted =
            AppService::open_with_config(ws.path(), cfg.path(), Arc::new(NoopEventSink)).unwrap();
        let after = restarted.app_prefs();
        assert_eq!(after.ui.theme_preset, "tokyo_night");
        assert_eq!(after.ui.density, "compact");
        assert_eq!(
            after.workspace_sessions.get(&ws_key),
            saved.workspace_sessions.get(&ws_key)
        );
    }

    #[tokio::test]
    async fn send_request_exposes_redacted_timeline_and_headers_len() {
        let server = TestServer::start().await;
        let ws = TempDir::new().unwrap();
        let cfg = TempDir::new().unwrap();
        let service =
            AppService::open_with_config(ws.path(), cfg.path(), Arc::new(NoopEventSink)).unwrap();

        // Register WebDAV credentials to confirm they are also redacted in request timelines/logs.
        let dav_password = "DAV-SUPER-SECRET-PW-9911";
        let e2ee_passphrase = "E2EE-SUPER-SECRET-PP-7722";
        service
            .save_webdav_config(SaveWebDavConfigArgs {
                config: WebDavConfig {
                    enabled: false,
                    remote_url: "http://127.0.0.1:9999/dav".into(),
                    remote_path: "kp".into(),
                    username: "alice".into(),
                    e2ee_enabled: true,
                    allow_plaintext_secrets: false,
                    auto_sync_on_start: false,
                    auto_sync_on_save: false,
                },
                password: Some(dav_password.into()),
                e2ee_passphrase: Some(e2ee_passphrase.into()),
                session_only: false,
            })
            .unwrap();

        let mut req = simple_request("Echo", HttpMethod::Get, &server.url("/users/:userId"));
        req.path_params.push(Param::new("userId", "alice/1"));
        req.headers
            .push(Param::new("X-Secret-Header", "REQ-SECRET-VAL-5544").secret());
        req.headers.push(Param::new("X-Leak-Check", dav_password));

        let resp = service
            .send_request(SendRequestArgs {
                tab_id: Some("tab-timeline".into()),
                request_seq: 1,
                request_id: req.id,
                request: req,
                collection_id: None,
                environment_id: None,
                timeout_ms: Some(5000),
            })
            .await
            .unwrap();
        assert!(resp.accepted);
        let dto = resp.result.expect("result dto");
        let payload = dto.response.as_ref().expect("response payload");
        assert!(payload.headers_len > 0);
        let expected_headers_len: usize = payload
            .headers
            .iter()
            .map(|(k, v)| k.len() + 2 + v.len() + 2)
            .sum();
        assert_eq!(payload.headers_len, expected_headers_len);

        let timeline = dto.timeline.as_ref().expect("timeline");
        assert_eq!(timeline.hops.len(), 1);
        assert_eq!(timeline.hops[0].status, Some(200));
        assert!(timeline.hops[0].url.contains("/users/alice%2F1"));
        let timeline_json = serde_json::to_string(timeline).unwrap();
        assert!(!timeline_json.contains("REQ-SECRET-VAL-5544"));
        assert!(!timeline_json.contains(dav_password));
        assert!(!timeline_json.contains(e2ee_passphrase));
    }

    #[test]
    fn import_detect_insomnia_har_and_markdown_export_work() {
        let ws = TempDir::new().unwrap();
        let temp_files = TempDir::new().unwrap();
        let service = AppService::open_silent(ws.path()).unwrap();

        // 1. Format detection (including OpenAPI serialized as "openapi").
        let openapi_yaml = "openapi: 3.0.3\ninfo:\n  title: Pet API\n  version: 1.0.0\npaths:\n  /pets:\n    get:\n      summary: List pets\n";
        let detected = service.detect_import_text("pets.yaml", openapi_yaml);
        assert_eq!(detected.format, "openapi");
        assert_eq!(detected.name.as_deref(), Some("Pet API"));
        assert_eq!(detected.item_count, Some(1));

        let openapi_path = temp_files.path().join("pets.yaml");
        fs::write(&openapi_path, openapi_yaml).unwrap();
        let inspected = service.inspect_import_file(&openapi_path).unwrap();
        assert_eq!(inspected.format, "openapi");
        assert!(
            service.list_collections().is_empty(),
            "inspect is read-only"
        );

        // 2. Insomnia v4 import (text + file conflict protection).
        let insomnia_json = r#"{
            "_type": "export",
            "__export_format": 4,
            "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Insomnia Demo", "description": "demo"},
                {"_id": "env_base", "_type": "environment", "parentId": "wrk_1", "name": "Base", "data": {"baseUrl": "http://127.0.0.1:8787"}},
                {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Get Users", "method": "GET", "url": "{{ baseUrl }}/users"}
            ]
        }"#;
        assert_eq!(
            service
                .detect_import_text("insomnia.json", insomnia_json)
                .format,
            "insomnia"
        );
        let ins = service.import_insomnia_text(insomnia_json).unwrap();
        assert!(ins.saved);
        assert_eq!(ins.collections.len(), 1);
        assert_eq!(ins.environments.len(), 1);

        // Duplicate import fails without modifying workspace.
        let ins_path = temp_files.path().join("insomnia.json");
        fs::write(&ins_path, insomnia_json).unwrap();
        let dup_err = service.import_insomnia_file(&ins_path).unwrap_err();
        assert_eq!(dup_err.kind, ErrorKind::Conflict);

        // 3. HAR 1.2 import (filters static assets & marks Authorization as secret).
        let har_json = r#"{
            "log": {
                "version": "1.2",
                "entries": [
                    {
                        "request": {
                            "method": "GET",
                            "url": "https://api.example.com/v1/orders",
                            "headers": [
                                {"name": "Authorization", "value": "Bearer HAR-SECRET-8888"},
                                {"name": "sec-fetch-mode", "value": "cors"}
                            ]
                        }
                    },
                    {
                        "request": {
                            "method": "GET",
                            "url": "https://cdn.example.com/logo.png",
                            "headers": []
                        }
                    }
                ]
            }
        }"#;
        assert_eq!(
            service.detect_import_text("net.har", har_json).format,
            "har"
        );
        let har = service
            .import_har_text(ImportHarTextArgs {
                text: har_json.to_string(),
                options: HarImportOptions {
                    collection_name: Some("HAR Demo".into()),
                    filter_static_assets: true,
                    strip_browser_headers: true,
                    deduplicate: false,
                },
            })
            .unwrap();
        assert!(har.saved);
        assert_eq!(har.total_entries, 2);
        assert_eq!(har.imported_entries, 1);
        assert_eq!(har.skipped_static_assets, 1);
        let imported_req = har.collection.items[0].as_request().expect("request");
        assert!(imported_req
            .headers
            .iter()
            .any(|h| h.key.eq_ignore_ascii_case("authorization") && h.secret));

        // 4. Markdown export redacts secrets by default.
        let md = service
            .export_markdown(ExportMarkdownArgs {
                collection_id: har.collection.id,
                folder_id: None,
                options: MarkdownExportOptions::default(),
            })
            .unwrap();
        assert!(md.file_name.ends_with(".md"));
        assert!(!md.include_secrets);
        assert!(md.content.contains("# HAR Demo"));
        assert!(!md.content.contains("HAR-SECRET-8888"));
    }

    #[tokio::test]
    async fn webdav_isolated_credentials_0600_session_only_e2ee_sync_and_conflicts() {
        use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};

        #[derive(Clone, Default)]
        struct MockDavState {
            dirs: Arc<Mutex<HashSet<String>>>,
            files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
            expected_auth: String,
        }

        let dav_state = MockDavState {
            dirs: Arc::new(Mutex::new(HashSet::from(["/dav".to_string()]))),
            files: Arc::new(Mutex::new(HashMap::new())),
            expected_auth: format!("Basic {}", encode_base64(b"davuser:DAV-SECRET-PASS-2027")),
        };

        async fn dav_handler(
            AxumState(state): AxumState<MockDavState>,
            method: Method,
            uri: Uri,
            headers: HeaderMap,
            body: axum::body::Bytes,
        ) -> Response {
            let auth = headers
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth != state.expected_auth {
                return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            }
            let raw_path = uri.path().trim_end_matches('/').to_string();
            let norm_path = if raw_path.is_empty() {
                "/".to_string()
            } else {
                raw_path
            };
            match method.as_str() {
                "PROPFIND" => {
                    let exists = state.dirs.lock().unwrap().contains(&norm_path)
                        || state.files.lock().unwrap().contains_key(&norm_path);
                    if exists {
                        (StatusCode::MULTI_STATUS, "<multistatus/>").into_response()
                    } else {
                        (StatusCode::NOT_FOUND, "not found").into_response()
                    }
                }
                "MKCOL" => {
                    state.dirs.lock().unwrap().insert(norm_path);
                    (StatusCode::CREATED, "").into_response()
                }
                "GET" => match state.files.lock().unwrap().get(&norm_path).cloned() {
                    Some(bytes) => (
                        StatusCode::OK,
                        [(CONTENT_TYPE, "application/octet-stream")],
                        bytes,
                    )
                        .into_response(),
                    None => (StatusCode::NOT_FOUND, "not found").into_response(),
                },
                "PUT" => {
                    state.files.lock().unwrap().insert(norm_path, body.to_vec());
                    (StatusCode::CREATED, "").into_response()
                }
                "DELETE" => {
                    state.files.lock().unwrap().remove(&norm_path);
                    (StatusCode::NO_CONTENT, "").into_response()
                }
                _ => (StatusCode::METHOD_NOT_ALLOWED, "").into_response(),
            }
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new()
            .fallback(any(dav_handler))
            .with_state(dav_state.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let ws_a = TempDir::new().unwrap();
        let cfg_a = TempDir::new().unwrap();
        let sink_a = Arc::new(RecordingSink::default());
        let service_a =
            AppService::open_with_config(ws_a.path(), cfg_a.path(), sink_a.clone()).unwrap();

        // Default status is unconfigured and sync refuses to run while disabled.
        assert_eq!(
            service_a.get_webdav_status().state,
            WebDavSyncState::Unconfigured
        );
        let disabled_err = service_a
            .sync_webdav(SyncWebDavArgs {
                mode: SyncMode::Bidirectional,
            })
            .await
            .unwrap_err();
        assert_eq!(disabled_err.kind, ErrorKind::Input);

        // Create a collection & environment with a secret in Workspace A.
        let mut col = Collection::new("SyncSecretCollection");
        col.variables
            .push(kitepost_core::model::Variable::new("apiKey", "TOP-SECRET-KEY-9876").secret());
        col.items.push(Item::Request(simple_request(
            "List",
            HttpMethod::Get,
            "http://localhost/list",
        )));
        service_a.save_collection(col.clone()).unwrap();
        let mut env = Environment::new("Prod");
        env.variables
            .push(kitepost_core::model::Variable::new("token", "ENV-SECRET-4321").secret());
        service_a.save_environment(env.clone()).unwrap();

        let dav_url = format!("http://{addr}/dav");
        let base_config = WebDavConfig {
            enabled: true,
            remote_url: dav_url.clone(),
            remote_path: "kitepost-sync".into(),
            username: "davuser".into(),
            e2ee_enabled: true,
            allow_plaintext_secrets: false,
            auto_sync_on_start: false,
            auto_sync_on_save: false,
        };

        // 1. Test connection with wrong password -> redacted error, no plaintext password in error/logs.
        let bad_pw = "WRONG-DAV-PASSWORD-1122";
        let bad_err = service_a
            .test_webdav_connection(TestWebDavConnectionArgs {
                config: Some(base_config.clone()),
                password: Some(bad_pw.into()),
                e2ee_passphrase: None,
            })
            .await
            .unwrap_err();
        assert_eq!(bad_err.kind, ErrorKind::Auth);
        assert!(!bad_err.message.contains(bad_pw));
        let logs_text = serde_json::to_string(&service_a.logs()).unwrap();
        assert!(!logs_text.contains(bad_pw));

        // 2. Save persistent config + credentials -> isolated in config_dir with Unix 0600.
        let saved_cfg = service_a
            .save_webdav_config(SaveWebDavConfigArgs {
                config: base_config.clone(),
                password: Some("DAV-SECRET-PASS-2027".into()),
                e2ee_passphrase: Some("E2EE-PASSPHRASE-2027".into()),
                session_only: false,
            })
            .unwrap();
        assert!(saved_cfg.has_password);
        assert!(saved_cfg.has_e2ee_passphrase);
        assert!(!saved_cfg.credentials_session_only);
        let cfg_dto_json = serde_json::to_string(&saved_cfg).unwrap();
        assert!(!cfg_dto_json.contains("DAV-SECRET-PASS-2027"));
        assert!(!cfg_dto_json.contains("E2EE-PASSPHRASE-2027"));

        // Ensure workspace directory contains NO sync-config/credentials/sync-state files.
        assert!(!ws_a.path().join(SYNC_CONFIG_FILE).exists());
        assert!(!ws_a.path().join(CREDENTIALS_FILE).exists());
        assert!(!ws_a.path().join(SYNC_STATE_DIR).exists());

        // Ensure sync-config.json contains NO credentials.
        let sync_cfg_text = fs::read_to_string(cfg_a.path().join(SYNC_CONFIG_FILE)).unwrap();
        assert!(!sync_cfg_text.contains("DAV-SECRET-PASS-2027"));
        assert!(!sync_cfg_text.contains("E2EE-PASSPHRASE-2027"));

        // Ensure credentials.json has 0600 permissions on Unix.
        let cred_path = cfg_a.path().join(CREDENTIALS_FILE);
        assert!(cred_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&cred_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "credentials.json must be owner-only 0600");
        }

        // 3. Session-only mode removes credentials.json from disk and does not survive restart.
        let sess_cfg = service_a
            .save_webdav_config(SaveWebDavConfigArgs {
                config: base_config.clone(),
                password: None,
                e2ee_passphrase: None,
                session_only: true,
            })
            .unwrap();
        assert!(sess_cfg.has_password);
        assert!(sess_cfg.credentials_session_only);
        assert!(
            !cred_path.exists(),
            "session_only must purge disk credentials"
        );

        let restarted_a =
            AppService::open_with_config(ws_a.path(), cfg_a.path(), Arc::new(NoopEventSink))
                .unwrap();
        assert!(!restarted_a.get_webdav_config().has_password);
        assert!(!restarted_a.get_webdav_config().has_e2ee_passphrase);

        // Restore persistent credentials on service_a and verify test_webdav_connection + push sync.
        service_a
            .save_webdav_config(SaveWebDavConfigArgs {
                config: base_config.clone(),
                password: Some("DAV-SECRET-PASS-2027".into()),
                e2ee_passphrase: Some("E2EE-PASSPHRASE-2027".into()),
                session_only: false,
            })
            .unwrap();
        let test_res = service_a
            .test_webdav_connection(TestWebDavConnectionArgs::default())
            .await
            .unwrap();
        assert!(test_res.ok);

        let sync_a = service_a
            .sync_webdav(SyncWebDavArgs {
                mode: SyncMode::Bidirectional,
            })
            .await
            .unwrap();
        assert_eq!(sync_a.status, SyncStatus::Synced);
        assert_eq!(sync_a.uploaded_collections, 1);
        assert_eq!(sync_a.uploaded_environments, 1);
        assert_eq!(service_a.get_webdav_status().state, WebDavSyncState::Synced);
        assert!(sync_baseline_path(cfg_a.path(), ws_a.path()).exists());

        // Remote WebDAV storage must only contain E2EE ciphertext (no plaintext names/secrets).
        {
            let files = dav_state.files.lock().unwrap();
            assert!(!files.is_empty());
            for (path, bytes) in files.iter() {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains("SyncSecretCollection"),
                    "leaked name in {path}"
                );
                assert!(
                    !text.contains("TOP-SECRET-KEY-9876"),
                    "leaked key in {path}"
                );
                assert!(!text.contains("ENV-SECRET-4321"), "leaked env in {path}");
            }
        }

        // 4. Workspace B pulls encrypted data while preserving in-memory session cookies.
        let ws_b = TempDir::new().unwrap();
        let cfg_b = TempDir::new().unwrap();
        let service_b =
            AppService::open_with_config(ws_b.path(), cfg_b.path(), Arc::new(NoopEventSink))
                .unwrap();
        service_b
            .upsert_cookie(StoredCookie {
                name: "local_sid".into(),
                value: "keep-me".into(),
                domain: "127.0.0.1".into(),
                host_only: true,
                path: "/".into(),
                expires_at_ms: None,
                http_only: true,
                secure: false,
                same_site: Some("Lax".into()),
            })
            .unwrap();
        service_b
            .save_webdav_config(SaveWebDavConfigArgs {
                config: base_config.clone(),
                password: Some("DAV-SECRET-PASS-2027".into()),
                e2ee_passphrase: Some("E2EE-PASSPHRASE-2027".into()),
                session_only: false,
            })
            .unwrap();
        let pull_b = service_b
            .sync_webdav(SyncWebDavArgs {
                mode: SyncMode::PullOnly,
            })
            .await
            .unwrap();
        assert_eq!(pull_b.status, SyncStatus::Synced);
        assert_eq!(pull_b.downloaded_collections, 1);
        assert_eq!(pull_b.downloaded_environments, 1);
        assert_eq!(service_b.list_collections().len(), 1);
        assert_eq!(service_b.list_collections()[0].name, "SyncSecretCollection");
        assert_eq!(
            service_b.list_cookies().len(),
            1,
            "session cookies preserved"
        );

        // 5. Concurrent edits on A and B -> conflict detected on B -> resolve with keep_both.
        let mut col_a = service_a.get_collection(col.id).unwrap();
        col_a.description = Some("edited on A".into());
        service_a.save_collection(col_a).unwrap();
        let sync_a2 = service_a
            .sync_webdav(SyncWebDavArgs {
                mode: SyncMode::Bidirectional,
            })
            .await
            .unwrap();
        assert_eq!(sync_a2.status, SyncStatus::Synced);

        let mut col_b = service_b.get_collection(col.id).unwrap();
        col_b.description = Some("edited on B".into());
        service_b.save_collection(col_b).unwrap();

        let conflict_outcome = service_b
            .sync_webdav(SyncWebDavArgs {
                mode: SyncMode::Bidirectional,
            })
            .await
            .unwrap();
        assert_eq!(conflict_outcome.status, SyncStatus::Conflict);
        assert_eq!(conflict_outcome.conflicts.len(), 1);
        assert_eq!(
            service_b.get_webdav_status().state,
            WebDavSyncState::Conflict
        );
        assert_eq!(
            service_b
                .get_collection(col.id)
                .unwrap()
                .description
                .as_deref(),
            Some("edited on B"),
            "conflict must not clobber local edit"
        );

        let resolved = service_b
            .resolve_webdav_conflicts(ResolveWebDavConflictsArgs {
                resolutions: vec![ConflictResolution {
                    key: conflict_outcome.conflicts[0].key.clone(),
                    choice: kitepost_core::webdav::ConflictResolutionChoice::KeepBoth,
                }],
            })
            .await
            .unwrap();
        assert_eq!(resolved.status, SyncStatus::Synced);
        assert_eq!(service_b.get_webdav_status().state, WebDavSyncState::Synced);
        assert_eq!(service_b.list_collections().len(), 2);

        // 6. clear_webdav_credentials purges both memory and disk.
        let cleared = service_a.clear_webdav_credentials().unwrap();
        assert!(!cleared.has_password);
        assert!(!cleared.has_e2ee_passphrase);
        assert!(!cred_path.exists());

        server_task.abort();
    }
}
