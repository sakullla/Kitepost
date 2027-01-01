// Mirrors the JSON shapes exposed by kitepost-core and the Tauri backend
// (src-tauri/src/commands.rs + service.rs). Field names stay snake_case to
// match what serde produces/expects on the Rust side.

export type Uuid = string;

export type HttpMethod =
  | "GET"
  | "POST"
  | "PUT"
  | "PATCH"
  | "DELETE"
  | "HEAD"
  | "OPTIONS";

export const HTTP_METHODS: HttpMethod[] = [
  "GET",
  "POST",
  "PUT",
  "PATCH",
  "DELETE",
  "HEAD",
  "OPTIONS",
];

export interface Param {
  key: string;
  value: string;
  enabled: boolean;
  secret: boolean;
}

export interface Variable {
  key: string;
  value: string;
  enabled: boolean;
  secret: boolean;
}

export type ApiKeyLocation = "header" | "query";

export type Auth =
  | { type: "inherit" }
  | { type: "none" }
  | { type: "basic"; username: string; password: string }
  | { type: "bearer"; token: string }
  | {
      type: "api_key";
      location: ApiKeyLocation;
      key: string;
      value: string;
    };

export type FormPart =
  | {
      type: "field";
      key: string;
      value: string;
      enabled: boolean;
    }
  | {
      type: "file";
      key: string;
      path: string;
      enabled: boolean;
      content_type?: string | null;
    };

export type RequestBody =
  | { type: "none" }
  | { type: "raw"; content_type: string; text: string }
  | { type: "url_encoded"; params: Param[] }
  | { type: "multipart"; parts: FormPart[] }
  | { type: "binary"; path: string; content_type?: string | null };

export type ProxyMode = "system" | "direct" | "custom";

export interface ProxyConfig {
  mode: ProxyMode;
  url?: string | null;
  username?: string | null;
  password?: string | null;
  no_proxy?: string | null;
}

export interface HttpOptions {
  follow_redirects?: boolean | null;
  max_redirects?: number | null;
  verify_tls?: boolean | null;
  proxy?: ProxyConfig | null;
  auto_send_cookies?: boolean | null;
  auto_store_cookies?: boolean | null;
}

export type ScriptStage = "pre_request" | "post_response";

export interface ScriptEvent {
  stage: ScriptStage;
  code: string;
}

export interface Scripts {
  events: ScriptEvent[];
}

export interface Request {
  id: Uuid;
  name: string;
  description?: string | null;
  method: HttpMethod;
  url: string;
  path_params?: Param[];
  query: Param[];
  headers: Param[];
  body: RequestBody;
  auth: Auth;
  scripts: Scripts;
  timeout_ms?: number | null;
  http_options?: HttpOptions | null;
}

export interface Folder {
  id: Uuid;
  name: string;
  description?: string | null;
  variables: Variable[];
  auth: Auth;
  scripts: Scripts;
  items: Item[];
}

export interface Collection {
  id: Uuid;
  name: string;
  description?: string | null;
  variables: Variable[];
  auth: Auth;
  scripts: Scripts;
  items: Item[];
}

export type Item =
  | ({ type: "folder" } & Folder)
  | ({ type: "request" } & Request);

export interface Environment {
  id: Uuid;
  name: string;
  variables: Variable[];
}

export interface HistoryEntry {
  id: Uuid;
  sent_at_ms: number;
  collection_id?: Uuid | null;
  environment_id?: Uuid | null;
  request_path: string;
  request: Request;
  status_code?: number | null;
  duration_ms?: number | null;
}

export interface Settings {
  active_environment_id?: Uuid | null;
  default_timeout_ms?: number | null;
  follow_redirects?: boolean | null;
  max_redirects?: number | null;
  verify_tls?: boolean | null;
  proxy?: ProxyConfig | null;
  auto_send_cookies?: boolean | null;
  auto_store_cookies?: boolean | null;
  persist_cookies?: boolean | null;
}

export interface UnknownFieldWarning {
  source: string;
  path: string;
}

export interface WorkspaceSnapshot {
  data_dir: string;
  collections: Collection[];
  environments: Environment[];
  settings: Settings;
  history: HistoryEntry[];
  warnings: UnknownFieldWarning[];
}

export interface DataDirInfo {
  data_dir: string;
  workspace_dir: string;
  default_data_dir?: string;
  is_default?: boolean;
}

export interface LogEntry {
  timestamp_ms: number;
  level: string;
  message: string;
}

export type ThemeMode = "system" | "light" | "dark";

export type ThemePreset =
  | "porcelain"
  | "obsidian"
  | "nord"
  | "tokyo_night"
  | "catppuccin";

export type UiDensity = "comfortable" | "compact";

export type SplitDirection = "horizontal" | "vertical";

export interface UiPreferences {
  theme: ThemeMode;
  theme_preset?: ThemePreset;
  density?: UiDensity;
  split_direction: SplitDirection;
  sidebar_width: number;
  split_ratio: number;
  sidebar_collapsed: boolean;
  response_wrap: boolean;
  editor_font_size: number;
}

export type PersistedTabKind = "request" | "collection" | "folder" | "environment";

export interface PersistedTabRef {
  kind: PersistedTabKind;
  entity_id: string;
  collection_id?: string | null;
  pinned: boolean;
}

export interface WorkspaceSession {
  open_tabs: PersistedTabRef[];
  active_tab_key?: string | null;
}

export interface AppPreferences {
  active_workspace_dir?: string | null;
  recent_workspaces: string[];
  ui: UiPreferences;
  workspace_sessions?: Record<string, WorkspaceSession>;
}

export interface ParsedSetCookie {
  name: string;
  value: string;
  domain?: string | null;
  path?: string | null;
  expires?: string | null;
  expires_at_ms?: number | null;
  max_age?: number | null;
  http_only: boolean;
  secure: boolean;
  same_site?: string | null;
}

export interface StoredCookie {
  name: string;
  value: string;
  domain: string;
  host_only: boolean;
  path: string;
  expires_at_ms?: number | null;
  http_only: boolean;
  secure: boolean;
  same_site?: string | null;
}

export interface SentRequestSummary {
  method: HttpMethod;
  url: string;
  headers: [string, string][];
  tls_verification_skipped: boolean;
  follow_redirects: boolean;
}

export interface ResponseSummaryDto {
  status: number;
  status_text: string;
  content_type?: string | null;
  body_len: number;
  body_preview: string;
  body_truncated: boolean;
  url: string;
  duration_ms: number;
}

export type ErrorKind =
  | "input"
  | "not_found"
  | "conflict"
  | "corrupt_data"
  | "io"
  | "missing_variable"
  | "template"
  | "auth"
  | "script"
  | "http"
  | "timeout"
  | "tls"
  | "cancelled"
  | "unsupported"
  | "internal";

export interface KitepostError {
  kind: ErrorKind;
  message: string;
  path?: string | null;
  stage?: string | null;
  call?: string | null;
  details?: unknown;
}

export interface MissingVariable {
  name: string;
  location: "url" | "path_param" | "query" | "header" | "body" | "auth" | string;
  field: string;
}

export interface ResponsePayload {
  response_id: Uuid;
  status: number;
  status_text: string;
  headers: [string, string][];
  headers_len?: number;
  content_type?: string | null;
  body_text: string;
  body_len: number;
  body_is_utf8: boolean;
  body_truncated: boolean;
  body_json?: unknown;
  cookies: ParsedSetCookie[];
  image_data_url?: string | null;
  url: string;
  duration_ms: number;
}

export interface ScriptTimelineStage {
  executed_scripts: number;
  duration_ms: number;
  error_count: number;
  changed_variable_keys: string[];
  assertions_passed: number;
  assertions_failed: number;
}

export interface HttpHopRecord {
  index: number;
  method: HttpMethod;
  url: string;
  tls_verification_skipped: boolean;
  proxy_mode: ProxyMode;
  request_headers: [string, string][];
  attached_cookie_names: string[];
  status?: number | null;
  status_text?: string | null;
  redirect_location?: string | null;
  response_headers: [string, string][];
  set_cookie_names: string[];
  duration_ms: number;
  error?: string | null;
}

export interface RequestTimeline {
  pre_script?: ScriptTimelineStage | null;
  hops: HttpHopRecord[];
  post_script?: ScriptTimelineStage | null;
  total_duration_ms: number;
  error_stage?: string | null;
}

export interface AssertionResult {
  name: string;
  passed: boolean;
  message?: string | null;
  expected?: unknown;
  actual?: unknown;
  diff?: string | null;
}

export type ScriptFailureKind =
  | "exception"
  | "syntax"
  | "unsupported"
  | "timeout"
  | "memory_limit"
  | "internal";

export interface ScriptFailure {
  kind: ScriptFailureKind;
  message: string;
  path: string;
  stage: ScriptStage | string;
  call?: string | null;
  script_index: number;
  script_label?: string | null;
}

export type RequestStatus = "passed" | "failed" | "cancelled" | "not_executed";

export interface RequestResultDto {
  request_id: Uuid;
  name: string;
  path: string;
  method: HttpMethod;
  status: RequestStatus;
  request_sent: boolean;
  http_status?: number | null;
  duration_ms: number;
  assertions: AssertionResult[];
  script_errors: ScriptFailure[];
  error?: KitepostError | null;
  sent_request?: SentRequestSummary | null;
  timeline?: RequestTimeline | null;
  response?: ResponsePayload | null;
  response_summary?: ResponseSummaryDto | null;
}

export interface SendRequestArgs {
  tab_id?: string | null;
  request_seq: number;
  request_id: Uuid;
  request: Request;
  collection_id?: Uuid | null;
  environment_id?: Uuid | null;
  timeout_ms?: number | null;
}

export interface SendResponse {
  tab_id?: string;
  request_seq: number;
  request_id: Uuid;
  accepted: boolean;
  dropped_reason?: string | null;
  result?: RequestResultDto | null;
}

export interface RunSummary {
  total: number;
  passed: number;
  failed: number;
  cancelled: number;
  not_executed: number;
  requests_sent: number;
  assertions_total: number;
  assertions_passed: number;
  assertions_failed: number;
  script_failures: number;
}

export interface RunProgress {
  run_id?: Uuid | null;
  total: number;
  processed: number;
  passed: number;
  failed: number;
  cancelled: number;
  not_executed: number;
  assertions_total: number;
  assertions_passed: number;
  assertions_failed: number;
  script_failures: number;
  current_index?: number | null;
  current_path?: string | null;
  finished: boolean;
}

export interface RunResultDto {
  run_id: Uuid;
  collection_id: Uuid;
  collection_name: string;
  environment_id?: Uuid | null;
  environment_name?: string | null;
  folder?: string | null;
  started_at_ms: number;
  duration_ms: number;
  stopped: boolean;
  summary: RunSummary;
  requests: RequestResultDto[];
  exit_code: number;
  exit_reason: string;
  finished: boolean;
}

export interface StartRunArgs {
  collection_id: Uuid;
  folder?: string | null;
  environment_id?: Uuid | null;
  timeout_ms?: number | null;
}

export interface StartRunResponse {
  run_id: Uuid;
  total: number;
}

export interface ActiveRunInfo {
  run_id: Uuid;
  progress: RunProgress;
}

export type ReportFormat = "text" | "json";

export type OpenApiGrouping = "tags" | "path";

export type SnippetTarget =
  | "curl"
  | "js_fetch"
  | "python_requests"
  | "go_net_http"
  | "rust_reqwest"
  | "http_raw";

export const SNIPPET_TARGETS: ReadonlyArray<{ id: SnippetTarget; label: string }> = [
  { id: "curl", label: "cURL" },
  { id: "js_fetch", label: "JavaScript (fetch)" },
  { id: "python_requests", label: "Python (requests)" },
  { id: "go_net_http", label: "Go (net/http)" },
  { id: "rust_reqwest", label: "Rust (reqwest)" },
  { id: "http_raw", label: "HTTP (原始报文)" },
];

export interface GenerateSnippetArgs {
  request: Request;
  target: SnippetTarget;
  collection_id?: Uuid | null;
  environment_id?: Uuid | null;
  redact_secrets?: boolean;
}

export interface ImportWarning {
  path: string;
  reason: string;
}

export interface ImportResultDto {
  kind: "collection" | "environment";
  collection?: Collection | null;
  environment?: Environment | null;
  warnings: ImportWarning[];
  saved: boolean;
}

export type DetectedImportFormat =
  | "postman_collection"
  | "postman_environment"
  | "openapi"
  | "insomnia"
  | "har"
  | "unknown";

export interface DetectedImportInfo {
  format: DetectedImportFormat;
  label: string;
  name?: string | null;
  item_count?: number | null;
  detail?: string | null;
}

export interface InsomniaImportResultDto {
  collections: Collection[];
  environments: Environment[];
  warnings: ImportWarning[];
  saved: boolean;
}

export interface HarImportOptions {
  collection_name?: string | null;
  filter_static_assets?: boolean;
  strip_browser_headers?: boolean;
  deduplicate?: boolean;
}

export interface HarImportResultDto {
  collection: Collection;
  warnings: ImportWarning[];
  total_entries: number;
  imported_entries: number;
  skipped_static_assets: number;
  skipped_duplicates: number;
  saved: boolean;
}

export interface MarkdownExportOptions {
  include_curl?: boolean;
  include_toc?: boolean;
  include_disabled?: boolean;
  include_secrets?: boolean;
}

export interface WebDavConfig {
  enabled: boolean;
  remote_url: string;
  remote_path: string;
  username: string;
  e2ee_enabled: boolean;
  allow_plaintext_secrets: boolean;
  auto_sync_on_start: boolean;
  auto_sync_on_save: boolean;
}

export interface WebDavConfigDto extends WebDavConfig {
  has_password: boolean;
  has_e2ee_passphrase: boolean;
  credentials_session_only: boolean;
}

export interface SaveWebDavConfigArgs {
  config: WebDavConfig;
  password?: string | null;
  e2ee_passphrase?: string | null;
  session_only?: boolean;
}

export interface TestWebDavConnectionArgs {
  config?: WebDavConfig | null;
  password?: string | null;
  e2ee_passphrase?: string | null;
}

export interface WebDavTestResult {
  ok: boolean;
  remote_url: string;
  has_manifest: boolean;
  remote_encrypted?: boolean | null;
  message: string;
}

export type SyncEntityKind = "collection" | "environment";

export type SyncMode = "bidirectional" | "pull_only" | "push_only";

export type SyncConflictKind = "modify_modify" | "modify_delete" | "delete_modify";

export type ConflictResolutionChoice = "keep_local" | "use_remote" | "keep_both";

export interface SyncConflict {
  key: string;
  entity_kind: SyncEntityKind;
  id: Uuid;
  name: string;
  conflict_kind: SyncConflictKind;
  local_updated_at_ms?: number | null;
  remote_updated_at_ms?: number | null;
  local_summary: string;
  remote_summary: string;
}

export interface ConflictResolution {
  key: string;
  choice: ConflictResolutionChoice;
}

export type SyncStatus = "synced" | "conflict";

export interface SyncOutcome {
  status: SyncStatus;
  mode: SyncMode;
  synced_at_ms: number;
  uploaded_collections: number;
  uploaded_environments: number;
  downloaded_collections: number;
  downloaded_environments: number;
  deleted_local: number;
  deleted_remote: number;
  conflicts: SyncConflict[];
}

export type WebDavSyncState =
  | "unconfigured"
  | "idle"
  | "syncing"
  | "synced"
  | "conflict"
  | "error";

export interface WebDavStatusDto {
  state: WebDavSyncState;
  enabled: boolean;
  configured: boolean;
  e2ee_enabled: boolean;
  last_synced_at_ms?: number | null;
  last_error?: string | null;
  pending_conflicts: SyncConflict[];
}

export interface ExportPayload {
  file_name: string;
  content: string;
  include_secrets: boolean;
}

export interface CurlWarning {
  option: string;
  reason: string;
}

export interface CurlImportDto {
  request: Request;
  warnings: CurlWarning[];
  blocked: boolean;
}

export interface ItemMutation {
  collection: Collection;
  item: Item;
}

export interface CreateRequestArgs {
  collection_id: Uuid;
  parent_folder_id?: Uuid | null;
  name: string;
  method?: HttpMethod | null;
  url?: string | null;
  draft?: Request;
}

export interface MoveItemArgs {
  collection_id: Uuid;
  item_id: Uuid;
  target_folder_id?: Uuid | null;
  target_index?: number | null;
}

// --- Event payloads -------------------------------------------------------

export interface SingleRequestStartedEvent {
  tab_id?: string;
  request_seq: number;
  request_id: Uuid;
  path: string;
}

export interface RunStartedEvent {
  type: "run_started";
  run_id: Uuid;
  total: number;
}

export interface RequestStartedEvent {
  type: "request_started";
  run_id: Uuid;
  index: number;
  request_id: Uuid;
  path: string;
}

export interface AssertionResultEvent {
  type: "assertion_result";
  run_id: Uuid;
  request_id: Uuid;
  path: string;
  assertion: AssertionResult;
}

export interface RequestFinishedEvent {
  type: "request_finished";
  run_id: Uuid;
  request_id: Uuid;
  path: string;
  status: RequestStatus;
  http_status?: number | null;
  duration_ms: number;
}

export interface RunProgressEvent {
  type: "run_progress";
  run_id: Uuid;
  progress: RunProgress;
}

export interface RunFinishedEvent {
  type: "run_finished";
  run_id: Uuid;
  progress: RunProgress;
}

export type RunEventPayload =
  | RunStartedEvent
  | RequestStartedEvent
  | AssertionResultEvent
  | RequestFinishedEvent
  | RunProgressEvent
  | RunFinishedEvent;

export interface FileDragEnterEvent {
  paths: string[];
}

export type FileDragLeaveEvent = Record<string, never>;

export interface FileDropEvent {
  paths: string[];
}

export interface BackendEventMap {
  single_request_started: SingleRequestStartedEvent;
  single_request_result: SendResponse;
  run_started: RunStartedEvent;
  request_started: RequestStartedEvent;
  assertion_result: AssertionResultEvent;
  request_finished: RequestFinishedEvent;
  run_progress: RunProgressEvent;
  run_finished: RunFinishedEvent;
  file_drag_enter: FileDragEnterEvent;
  file_drag_leave: FileDragLeaveEvent;
  file_drop: FileDropEvent;
  webdav_status_changed: WebDavStatusDto;
}

export interface FileFilter {
  name: string;
  extensions: string[];
}

export interface FileDialogArgs {
  title?: string | null;
  filters?: FileFilter[] | null;
  start_dir?: string | null;
  default_file_name?: string | null;
}
