import { newId } from "../lib";
import type {
  Collection,
  Environment,
  Folder,
  HistoryEntry,
  Param,
  Request,
  RequestResultDto,
  ResponsePayload,
  Variable,
} from "../types";

export function makeRequest(overrides: Partial<Request> = {}): Request {
  return {
    id: newId(),
    name: "示例请求",
    method: "GET",
    url: "{{baseUrl}}/me",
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
  return {
    status: 200,
    status_text: "OK",
    headers: [["content-type", "application/json"]],
    body_text: '{"ok":true}',
    body_len: 11,
    body_is_utf8: true,
    body_json: { ok: true },
    url: "http://localhost/echo",
    duration_ms: 8,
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
    response: makeResponse(),
    ...overrides,
  };
}

export function makeParam(key: string, value: string, overrides: Partial<Param> = {}): Param {
  return { key, value, enabled: true, secret: false, ...overrides };
}
