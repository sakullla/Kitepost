import { newId } from "../lib";
import type {
  AppPreferences,
  Collection,
  Environment,
  Folder,
  HistoryEntry,
  HttpHopRecord,
  LogEntry,
  Param,
  Request,
  RequestResultDto,
  RequestTimeline,
  ResponsePayload,
  SentRequestSummary,
  StoredCookie,
  SyncConflict,
  Variable,
  WebDavConfigDto,
  WebDavStatusDto,
} from "../types";

export function makeRequest(overrides: Partial<Request> = {}): Request {
  return {
    id: newId(),
    name: "示例请求",
    method: "GET",
    url: "{{baseUrl}}/me",
    path_params: [],
    query: [],
    headers: [],
    body: { type: "none" },
    auth: { type: "inherit" },
    scripts: { events: [] },
    ...overrides,
  };
}

export function makeCollection(
  name: string,
  items: Collection["items"],
  overrides: Partial<Collection> = {},
): Collection {
  return {
    id: newId(),
    name,
    variables: [],
    auth: { type: "inherit" },
    scripts: { events: [] },
    items,
    ...overrides,
  };
}

export function makeFolder(name: string, items: Folder["items"], overrides: Partial<Folder> = {}): Folder & { type: "folder" } {
  return {
    type: "folder",
    id: newId(),
    name,
    variables: [],
    auth: { type: "inherit" },
    scripts: { events: [] },
    items,
    ...overrides,
  };
}

export function makeRequestItem(request: Request): Request & { type: "request" } {
  return { type: "request", ...request };
}

export function makeEnvironment(name: string, variables: Variable[]): Environment {
  return { id: newId(), name, variables };
}

export function makeHistoryEntry(
  overrides: Partial<HistoryEntry> = {},
): HistoryEntry {
  return {
    id: newId(),
    sent_at_ms: Date.now(),
    request_path: "Demo / 登录",
    request: makeRequest({ id: newId(), name: "登录", url: "{{baseUrl}}/login" }),
    status_code: 200,
    duration_ms: 12,
    ...overrides,
  };
}

export function makeResponse(overrides: Partial<ResponsePayload> = {}): ResponsePayload {
  const headers: [string, string][] = overrides.headers ?? [["content-type", "application/json"]];
  const headersLen =
    overrides.headers_len ??
    headers.reduce((total, [name, value]) => total + name.length + 2 + value.length + 2, 0);
  return {
    response_id: newId(),
    status: 200,
    status_text: "OK",
    headers,
    headers_len: headersLen,
    content_type: "application/json",
    body_text: '{"ok":true}',
    body_len: 11,
    body_is_utf8: true,
    body_truncated: false,
    body_json: { ok: true },
    cookies: [],
    image_data_url: null,
    url: "http://localhost/echo",
    duration_ms: 8,
    ...overrides,
  };
}

export function makeSentRequest(
  overrides: Partial<SentRequestSummary> = {},
): SentRequestSummary {
  return {
    method: "GET",
    url: "http://localhost/echo",
    headers: [],
    tls_verification_skipped: false,
    follow_redirects: true,
    ...overrides,
  };
}

export function makeResult(
  overrides: Partial<RequestResultDto> = {},
): RequestResultDto {
  return {
    request_id: newId(),
    name: "示例请求",
    path: "Demo / 示例请求",
    method: "GET",
    status: "passed",
    request_sent: true,
    http_status: 200,
    duration_ms: 8,
    assertions: [],
    script_errors: [],
    sent_request: makeSentRequest(),
    response: makeResponse(),
    ...overrides,
  };
}

export function makeParam(key: string, value: string, overrides: Partial<Param> = {}): Param {
  return { key, value, enabled: true, secret: false, ...overrides };
}

export function makeCookie(overrides: Partial<StoredCookie> = {}): StoredCookie {
  return {
    name: "sid",
    value: "session-token",
    domain: "127.0.0.1",
    host_only: true,
    path: "/",
    expires_at_ms: null,
    http_only: true,
    secure: false,
    same_site: "Lax",
    ...overrides,
  };
}

export function makeAppPrefs(overrides: Partial<AppPreferences> = {}): AppPreferences {
  return {
    active_workspace_dir: null,
    recent_workspaces: [],
    workspace_sessions: {},
    ...overrides,
    ui: {
      theme: "system",
      theme_preset: "porcelain",
      density: "comfortable",
      split_direction: "horizontal",
      sidebar_width: 280,
      split_ratio: 0.5,
      sidebar_collapsed: false,
      response_wrap: true,
      editor_font_size: 13,
      ...(overrides.ui ?? {}),
    },
  };
}

export function makeHop(overrides: Partial<HttpHopRecord> = {}): HttpHopRecord {
  return {
    index: 1,
    method: "GET",
    url: "http://localhost/echo",
    tls_verification_skipped: false,
    proxy_mode: "system",
    request_headers: [],
    attached_cookie_names: [],
    status: 200,
    status_text: "OK",
    redirect_location: null,
    response_headers: [["content-type", "application/json"]],
    set_cookie_names: [],
    duration_ms: 8,
    error: null,
    ...overrides,
  };
}

export function makeTimeline(overrides: Partial<RequestTimeline> = {}): RequestTimeline {
  return {
    pre_script: null,
    hops: [makeHop()],
    post_script: null,
    total_duration_ms: 8,
    error_stage: null,
    ...overrides,
  };
}

export function makeWebDavConfigDto(
  overrides: Partial<WebDavConfigDto> = {},
): WebDavConfigDto {
  return {
    enabled: false,
    remote_url: "",
    remote_path: "",
    username: "",
    e2ee_enabled: false,
    allow_plaintext_secrets: false,
    auto_sync_on_start: false,
    auto_sync_on_save: false,
    has_password: false,
    has_e2ee_passphrase: false,
    credentials_session_only: false,
    ...overrides,
  };
}

export function makeWebDavStatusDto(
  overrides: Partial<WebDavStatusDto> = {},
): WebDavStatusDto {
  return {
    state: "unconfigured",
    enabled: false,
    configured: false,
    e2ee_enabled: false,
    last_synced_at_ms: null,
    last_error: null,
    pending_conflicts: [],
    ...overrides,
  };
}

export function makeSyncConflict(overrides: Partial<SyncConflict> = {}): SyncConflict {
  return {
    key: `collection:${newId()}`,
    entity_kind: "collection",
    id: newId(),
    name: "冲突集合",
    conflict_kind: "modify_modify",
    local_updated_at_ms: Date.now() - 1000,
    remote_updated_at_ms: Date.now(),
    local_summary: "3 个请求",
    remote_summary: "4 个请求",
    ...overrides,
  };
}

export function makeLogEntry(overrides: Partial<LogEntry> = {}): LogEntry {
  return {
    timestamp_ms: Date.now(),
    level: "info",
    message: "操作成功",
    ...overrides,
  };
}
