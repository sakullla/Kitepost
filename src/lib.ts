import type {
  Auth,
  Collection,
  Folder,
  HttpMethod,
  Item,
  KitepostError,
  MissingVariable,
  Request,
  RequestBody,
  RequestStatus,
  ScriptFailure,
  ScriptStage,
  Scripts,
} from "./types";

export function newId(): string {
  const c = globalThis.crypto as Crypto | undefined;
  if (c && typeof c.randomUUID === "function") {
    return c.randomUUID();
  }
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (ch) => {
    const r = (Math.random() * 16) | 0;
    const v = ch === "x" ? r : (r & 0x3) | 0x8;
    return v.toString(16);
  });
}

export function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export function emptyScripts(): Scripts {
  return { events: [] };
}

export function emptyRequestBody(): RequestBody {
  return { type: "none" };
}

export function createEmptyRequest(name = "新请求", url = ""): Request {
  return {
    id: newId(),
    name,
    method: "GET",
    url,
    path_params: [],
    query: [],
    headers: [],
    body: { type: "none" },
    auth: { type: "inherit" },
    scripts: { events: [] },
  };
}

export function normalizeError(error: unknown): KitepostError {
  if (typeof error === "string") {
    return { kind: "internal", message: error };
  }
  if (error && typeof error === "object") {
    const record = error as Record<string, unknown>;
    if (typeof record.kind === "string" && typeof record.message === "string") {
      return record as unknown as KitepostError;
    }
    if (typeof record.message === "string") {
      return { kind: "internal", message: record.message };
    }
  }
  return { kind: "internal", message: String(error) };
}

export function parseMissingVariables(error: KitepostError | null | undefined): MissingVariable[] {
  if (!error || error.kind !== "missing_variable") {
    return [];
  }
  const details = error.details as { missing?: unknown } | undefined;
  if (!details || !Array.isArray(details.missing)) {
    return [];
  }
  return details.missing.filter(
    (entry): entry is MissingVariable =>
      !!entry &&
      typeof entry === "object" &&
      typeof (entry as MissingVariable).name === "string",
  );
}

export function locationLabel(location: string): string {
  switch (location) {
    case "url":
      return "URL";
    case "path_param":
      return "路径参数";
    case "query":
      return "查询参数";
    case "header":
      return "请求头";
    case "body":
      return "请求体";
    case "auth":
      return "鉴权";
    default:
      return location;
  }
}

export function stageLabel(stage: string): string {
  switch (stage) {
    case "pre_request":
    case "pre-request":
    case "pre_script":
      return "前置脚本";
    case "prepare":
      return "请求准备";
    case "http":
      return "HTTP 请求";
    case "post_response":
    case "post-response":
    case "post_script":
      return "响应脚本";
    default:
      return stage;
  }
}

export function scriptFailureKindLabel(kind: ScriptFailure["kind"]): string {
  switch (kind) {
    case "unsupported":
      return "不支持的脚本调用";
    case "timeout":
      return "脚本超时";
    case "memory_limit":
      return "脚本内存超限";
    case "syntax":
      return "脚本语法错误";
    case "exception":
      return "脚本异常";
    default:
      return "脚本内部错误";
  }
}

export function requestStatusLabel(status: RequestStatus): string {
  switch (status) {
    case "passed":
      return "通过";
    case "failed":
      return "失败";
    case "cancelled":
      return "已取消";
    case "not_executed":
      return "未执行";
    default:
      return status;
  }
}

export function errorKindLabel(error: KitepostError): string {
  switch (error.kind) {
    case "http": {
      const category = (error.details as { category?: string } | undefined)?.category;
      return category === "send" ? "请求发送失败" : "连接失败";
    }
    case "timeout":
      return "请求超时";
    case "tls":
      return "TLS 证书校验失败";
    case "cancelled":
      return "已取消";
    case "missing_variable":
      return "缺少必需变量";
    case "conflict":
      return "同名冲突";
    case "corrupt_data":
      return "文件损坏或格式非法";
    case "not_found":
      return "资源不存在";
    case "script":
      return "脚本失败";
    case "auth":
      return "鉴权配置错误";
    case "template":
      return "模板解析失败";
    case "unsupported":
      return "不支持的选项";
    case "input":
      return "输入无效";
    case "io":
      return "文件读写失败";
    default:
      return "内部错误";
  }
}

export interface FolderOption {
  path: string;
  folder: Folder;
}

export function collectFolderOptions(collection: Collection): FolderOption[] {
  const out: FolderOption[] = [];
  const walk = (items: Item[], prefix: string[]) => {
    for (const item of items) {
      if (item.type === "folder") {
        const path = [...prefix, item.name];
        out.push({ path: path.join("/"), folder: item });
        walk(item.items, path);
      }
    }
  };
  walk(collection.items, []);
  return out;
}

export function findRequestContext(
  collection: Collection,
  requestId: string,
): { request: Request; folders: Folder[]; path: string } | null {
  const walk = (
    items: Item[],
    folders: Folder[],
    labels: string[],
  ): { request: Request; folders: Folder[]; path: string } | null => {
    for (const item of items) {
      if (item.type === "request" && item.id === requestId) {
        return {
          request: item,
          folders,
          path: [collection.name, ...labels, item.name].join(" / "),
        };
      }
      if (item.type === "folder") {
        const found = walk(
          item.items,
          [...folders, item],
          [...labels, item.name],
        );
        if (found) {
          return found;
        }
      }
    }
    return null;
  };
  return walk(collection.items, [], []);
}

/** Mirror of kitepost_core::auth::resolve_auth for UI display only. */
export function effectiveAuth(
  collection: Collection,
  folders: Folder[],
  request: Request,
): Auth {
  if (request.auth.type !== "inherit") {
    return request.auth;
  }
  for (let i = folders.length - 1; i >= 0; i -= 1) {
    if (folders[i].auth.type !== "inherit") {
      return folders[i].auth;
    }
  }
  if (collection.auth.type !== "inherit") {
    return collection.auth;
  }
  return { type: "none" };
}

export function authSummary(auth: Auth): string {
  switch (auth.type) {
    case "inherit":
      return "继承上级";
    case "none":
      return "无鉴权";
    case "basic":
      return `Basic（用户名：${auth.username || "未填写"}）`;
    case "bearer":
      return "Bearer Token";
    case "api_key":
      return `API Key（${auth.location === "query" ? "Query" : "Header"}：${auth.key || "未填写"}）`;
  }
}

export function addScriptEvent(scripts: Scripts, stage: ScriptStage): Scripts {
  return { events: [...scripts.events, { stage, code: "" }] };
}

export function updateScriptEventCode(
  scripts: Scripts,
  index: number,
  code: string,
): Scripts {
  return {
    events: scripts.events.map((event, i) => (i === index ? { ...event, code } : event)),
  };
}

export function removeScriptEvent(scripts: Scripts, index: number): Scripts {
  return { events: scripts.events.filter((_, i) => i !== index) };
}

export function formatTimestamp(ms: number): string {
  try {
    return new Date(ms).toLocaleString("zh-CN", { hour12: false });
  } catch {
    return String(ms);
  }
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return "0 B";
  }
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function statusCodeClass(status?: number | null): string {
  if (typeof status !== "number") return "";
  if (status >= 200 && status < 300) return "status-2xx";
  if (status >= 300 && status < 400) return "status-3xx";
  if (status >= 400 && status < 500) return "status-4xx";
  if (status >= 500) return "status-5xx";
  return "";
}

export function isHtmlContentType(contentType?: string | null): boolean {
  const mime = (contentType ?? "").split(";")[0].trim().toLowerCase();
  return mime === "text/html" || mime === "application/xhtml+xml";
}

export function isImageContentType(contentType?: string | null): boolean {
  const mime = (contentType ?? "").split(";")[0].trim().toLowerCase();
  return (
    mime === "image/png" ||
    mime === "image/jpeg" ||
    mime === "image/jpg" ||
    mime === "image/gif" ||
    mime === "image/webp" ||
    mime === "image/svg+xml"
  );
}

export function suggestResponseFileName(url: string, contentType?: string | null): string {
  const mime = (contentType ?? "").split(";")[0].trim().toLowerCase();
  const extByMime: Record<string, string> = {
    "application/json": ".json",
    "text/json": ".json",
    "text/html": ".html",
    "application/xhtml+xml": ".html",
    "application/xml": ".xml",
    "text/xml": ".xml",
    "text/plain": ".txt",
    "text/csv": ".csv",
    "application/javascript": ".js",
    "text/javascript": ".js",
    "image/png": ".png",
    "image/jpeg": ".jpg",
    "image/gif": ".gif",
    "image/webp": ".webp",
    "image/svg+xml": ".svg",
    "application/pdf": ".pdf",
    "application/zip": ".zip",
    "application/octet-stream": ".bin",
  };

  let base = "";
  try {
    const parsed = new URL(url);
    const segment = parsed.pathname.split("/").filter(Boolean).pop() ?? "";
    base = segment.replace(/[^\w.-]+/g, "_");
  } catch {
    base = "";
  }

  const ext = extByMime[mime] ?? (mime.endsWith("+json") ? ".json" : mime.endsWith("+xml") ? ".xml" : ".bin");
  if (!base) {
    return `response${ext}`;
  }
  if (/\.[a-z0-9]{1,8}$/i.test(base)) {
    return base;
  }
  return `${base}${ext}`;
}

export function workspaceDisplayName(path: string): string {
  const cleaned = path.replace(/[\\/]+$/, "");
  if (!cleaned) return "本地工作区";
  const parts = cleaned.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || cleaned;
}

// Format whitespace only. Parsing and then serializing would round large IDs,
// discard duplicate keys and change the spelling of escaped characters.
export function formatJsonText(text: string): string {
  JSON.parse(text);
  let depth = 0;
  const newline = () => "\n" + "  ".repeat(Math.min(depth, 64));
  const tokens = /"(?:[^"\\]|\\.)*"|\{\s*\}|\[\s*\]|\s+|[{}\[\],:]/g;
  return text.replace(tokens, (token) => {
    switch (token) {
      case "{":
      case "[":
        depth++;
        return token + newline();
      case "}":
      case "]":
        depth--;
        return newline() + token;
      case ",": return "," + newline();
      case ":": return ": ";
      default: return token.startsWith('"') ? token : token.trim().replace(/\s/g, "");
    }
  });
}

export function formatJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

export function methodOptions(): HttpMethod[] {
  return ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
}

export function maskValue(_value: string): string {
  return "••••••••";
}

export function isItemFolder(item: Item): item is Folder & { type: "folder" } {
  return item.type === "folder";
}

/** Strip the tagged-enum `type` discriminator before sending to the backend. */
export function itemToRequest(item: Request & { type?: string }): Request {
  return {
    id: item.id,
    name: item.name,
    description: item.description,
    method: item.method,
    url: item.url,
    path_params: item.path_params ?? [],
    query: item.query ?? [],
    headers: item.headers ?? [],
    body: item.body ?? { type: "none" },
    auth: item.auth ?? { type: "inherit" },
    scripts: item.scripts ?? { events: [] },
    timeout_ms: item.timeout_ms,
    http_options: item.http_options ?? null,
  };
}

export function itemToFolder(item: Folder & { type?: string }): Folder {
  return {
    id: item.id,
    name: item.name,
    description: item.description,
    variables: item.variables ?? [],
    auth: item.auth ?? { type: "inherit" },
    scripts: item.scripts ?? { events: [] },
    items: item.items ?? [],
  };
}

export function findFolderInCollection(
  collection: Collection,
  folderId: string,
): Folder | null {
  const walk = (items: Item[]): Folder | null => {
    for (const item of items) {
      if (item.type === "folder") {
        if (item.id === folderId) {
          return itemToFolder(item);
        }
        const found = walk(item.items);
        if (found) {
          return found;
        }
      }
    }
    return null;
  };
  return walk(collection.items);
}

export function findRequestInCollection(
  collection: Collection,
  requestId: string,
): Request | null {
  const context = findRequestContext(collection, requestId);
  return context ? itemToRequest(context.request as Request & { type?: string }) : null;
}
