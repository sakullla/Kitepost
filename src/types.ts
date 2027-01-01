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

export type SplitDirection = "horizontal" | "vertical";

export interface UiPreferences {
  theme: ThemeMode;
  split_direction: SplitDirection;
  sidebar_width: number;
  split_ratio: number;
  sidebar_collapsed: boolean;
  response_wrap: boolean;
  editor_font_size: number;
}

export interface AppPreferences {
  active_workspace_dir?: string | null;
  recent_workspaces: string[];
  ui: UiPreferences;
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
  location: "url" | "query" | "header" | "body" | "auth" | string;
  field: string;
}

export interface ResponsePayload {
  response_id: Uuid;
  status: number;
  status_text: string;
  headers: [string, string][];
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

export interface BackendEventMap {
  single_request_started: SingleRequestStartedEvent;
  single_request_result: SendResponse;
  run_started: RunStartedEvent;
  request_started: RequestStartedEvent;
  assertion_result: AssertionResultEvent;
  request_finished: RequestFinishedEvent;
  run_progress: RunProgressEvent;
  run_finished: RunFinishedEvent;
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
