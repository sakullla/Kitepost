import type { Backend } from "../backend";
import { clone, createEmptyRequest, newId } from "../lib";
import type {
  ActiveRunInfo,
  AppPreferences,
  BackendEventMap,
  Collection,
  ConflictResolution,
  CreateRequestArgs,
  CurlImportDto,
  DataDirInfo,
  DetectedImportInfo,
  Environment,
  ExportPayload,
  FileDialogArgs,
  Folder,
  GenerateSnippetArgs,
  HarImportOptions,
  HarImportResultDto,
  HistoryEntry,
  ImportResultDto,
  InsomniaImportResultDto,
  Item,
  ItemMutation,
  KitepostError,
  LogEntry,
  MarkdownExportOptions,
  MoveItemArgs,
  OpenApiGrouping,
  ReportFormat,
  Request,
  RequestResultDto,
  RunProgress,
  RunResultDto,
  SaveWebDavConfigArgs,
  SendRequestArgs,
  SendResponse,
  Settings,
  StartRunArgs,
  StartRunResponse,
  StoredCookie,
  SyncConflict,
  SyncMode,
  SyncOutcome,
  TestWebDavConnectionArgs,
  WebDavConfigDto,
  WebDavStatusDto,
  WebDavTestResult,
  WorkspaceSnapshot,
} from "../types";

export interface BackendCall {
  method: string;
  args: unknown[];
}

function findItem(items: Item[], id: string): Item | null {
  for (const item of items) {
    if (item.id === id) {
      return item;
    }
    if (item.type === "folder") {
      const found = findItem(item.items, id);
      if (found) {
        return found;
      }
    }
  }
  return null;
}

function replaceItem(items: Item[], replacement: Item): boolean {
  for (let index = 0; index < items.length; index += 1) {
    const item = items[index];
    if (item.id === replacement.id) {
      items[index] = replacement;
      return true;
    }
    if (item.type === "folder" && replaceItem(item.items, replacement)) {
      return true;
    }
  }
  return false;
}

function removeItem(items: Item[], id: string): Item | null {
  const index = items.findIndex((item) => item.id === id);
  if (index >= 0) {
    return items.splice(index, 1)[0];
  }
  for (const item of items) {
    if (item.type === "folder") {
      const removed = removeItem(item.items, id);
      if (removed) {
        return removed;
      }
    }
  }
  return null;
}

function findFolderFs(items: Item[], id: string): Folder | null {
  for (const item of items) {
    if (item.type === "folder") {
      if (item.id === id) {
        return item;
      }
      const found = findFolderFs(item.items, id);
      if (found) {
        return found;
      }
    }
  }
  return null;
}

function cloneItemWithNewIds(item: Item): Item {
  if (item.type === "request") {
    return { ...clone(item), id: newId() };
  }
  return {
    ...clone(item),
    id: newId(),
    items: item.items.map(cloneItemWithNewIds),
  };
}

export class MemoryBackend implements Backend {
  dataDir = "/data/kitepost";
  defaultDataDir = "/data/kitepost";
  collections: Collection[];
  environments: Environment[];
  settings: Settings;
  history: HistoryEntry[];
  cookies: StoredCookie[] = [];
  logs: LogEntry[] = [];
  appPrefs: AppPreferences = {
    active_workspace_dir: null,
    recent_workspaces: [],
    workspace_sessions: {},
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
    },
  };
  workspaceWarnings: WorkspaceSnapshot["warnings"] = [];
  calls: BackendCall[] = [];
  listeners = new Map<string, Set<(payload: unknown) => void>>();
  openFilePath: string | null = null;
  saveFilePath: string | null = "C:/tmp/export.json";
  folderPath: string | null = null;
  exportedFiles: Array<{ path: string; content: string }> = [];
  savedResponseFiles: Array<{ responseId: string; path: string; content: string }> = [];
  responseBodies: Map<string, string> = new Map();
  workspaces: Map<
    string,
    {
      collections: Collection[];
      environments: Environment[];
      settings: Settings;
      history: HistoryEntry[];
      cookies: StoredCookie[];
      warnings: WorkspaceSnapshot["warnings"];
    }
  > = new Map();
  exportCollectionResult: ExportPayload | null = null;
  exportEnvironmentResult: ExportPayload | null = null;
  exportMarkdownResult: ExportPayload | null = null;
  importCurlResult: CurlImportDto | null = null;
  importOpenApiResult: ImportResultDto | null = null;
  importInsomniaResult: InsomniaImportResultDto | null = null;
  importHarResult: HarImportResultDto | null = null;
  inspectFileResults: Map<string, DetectedImportInfo> = new Map();
  webdavConfig: WebDavConfigDto = {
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
  };
  webdavLastSyncedAtMs: number | null = null;
  webdavLastError: string | null = null;
  webdavPendingConflicts: SyncConflict[] = [];
  webdavTestResult: WebDavTestResult | null = null;
  webdavSyncOutcome: SyncOutcome | null = null;
  webdavResolveOutcome: SyncOutcome | null = null;
  curlOutput = "curl http://example.test";
  runs: Map<string, RunResultDto> = new Map();
  activeRunInfo: ActiveRunInfo | null = null;
  runCounter = 0;

  constructor(initial?: {
    collections?: Collection[];
    environments?: Environment[];
    settings?: Settings;
    history?: HistoryEntry[];
    cookies?: StoredCookie[];
    logs?: LogEntry[];
    appPrefs?: Partial<AppPreferences>;
  }) {
    this.collections = clone(initial?.collections ?? []);
    this.environments = clone(initial?.environments ?? []);
    this.settings = clone(initial?.settings ?? {});
    this.history = clone(initial?.history ?? []);
    this.cookies = clone(initial?.cookies ?? []);
    this.logs = clone(initial?.logs ?? []);
    if (initial?.appPrefs) {
      this.appPrefs = clone({
        ...this.appPrefs,
        ...initial.appPrefs,
        ui: {
          ...this.appPrefs.ui,
          ...(initial.appPrefs.ui ?? {}),
        },
      });
    }
  }

  record(method: string, ...args: unknown[]) {
    this.calls.push({ method, args });
  }

  callsFor(method: string): BackendCall[] {
    return this.calls.filter((call) => call.method === method);
  }

  emit<K extends keyof BackendEventMap>(event: K, payload: BackendEventMap[K]) {
    for (const handler of this.listeners.get(event) ?? []) {
      handler(payload);
    }
  }

  async getDataDir(): Promise<DataDirInfo> {
    this.record("getDataDir");
    return {
      data_dir: this.dataDir,
      workspace_dir: this.dataDir,
      default_data_dir: this.defaultDataDir,
      is_default: this.dataDir === this.defaultDataDir,
    };
  }

  async getWorkspace(): Promise<WorkspaceSnapshot> {
    this.record("getWorkspace");
    return clone({
      data_dir: this.dataDir,
      collections: this.collections,
      environments: this.environments,
      settings: this.settings,
      history: this.history,
      warnings: this.workspaceWarnings,
    });
  }

  async getLogs(): Promise<LogEntry[]> {
    this.record("getLogs");
    return clone(this.logs);
  }

  async getSettings(): Promise<Settings> {
    this.record("getSettings");
    return clone(this.settings);
  }

  async saveSettings(settings: Settings): Promise<Settings> {
    this.record("saveSettings", settings);
    this.settings = clone(settings);
    return clone(this.settings);
  }

  async getAppPrefs(): Promise<AppPreferences> {
    this.record("getAppPrefs");
    return clone(this.appPrefs);
  }

  async saveAppPrefs(prefs: AppPreferences): Promise<AppPreferences> {
    this.record("saveAppPrefs", prefs);
    this.appPrefs = clone({
      ...prefs,
      active_workspace_dir: this.appPrefs.active_workspace_dir,
      recent_workspaces:
        prefs.recent_workspaces.length > 0
          ? prefs.recent_workspaces
          : this.appPrefs.recent_workspaces,
    });
    return clone(this.appPrefs);
  }

  async listRecentWorkspaces(): Promise<string[]> {
    this.record("listRecentWorkspaces");
    return clone(this.appPrefs.recent_workspaces);
  }

  async switchWorkspace(path: string): Promise<WorkspaceSnapshot> {
    this.record("switchWorkspace", path);
    if (!path.trim()) {
      throw { kind: "input", message: "工作区目录路径不能为空" } satisfies KitepostError;
    }
    this.workspaces.set(this.dataDir, {
      collections: clone(this.collections),
      environments: clone(this.environments),
      settings: clone(this.settings),
      history: clone(this.history),
      cookies: clone(this.cookies),
      warnings: clone(this.workspaceWarnings),
    });
    const target = this.workspaces.get(path) ?? {
      collections: [],
      environments: [],
      settings: {},
      history: [],
      cookies: [],
      warnings: [],
    };
    this.dataDir = path;
    this.collections = clone(target.collections);
    this.environments = clone(target.environments);
    this.settings = clone(target.settings);
    this.history = clone(target.history);
    this.cookies = clone(target.cookies);
    this.workspaceWarnings = clone(target.warnings);
    this.responseBodies.clear();
    this.appPrefs.active_workspace_dir = path === this.defaultDataDir ? null : path;
    this.appPrefs.recent_workspaces = [
      path,
      ...this.appPrefs.recent_workspaces.filter((entry) => entry !== path),
    ].slice(0, 10);
    return this.getWorkspace();
  }

  async resetDefaultWorkspace(): Promise<WorkspaceSnapshot> {
    this.record("resetDefaultWorkspace");
    return this.switchWorkspace(this.defaultDataDir);
  }

  async openDataDir(): Promise<string> {
    this.record("openDataDir");
    return this.dataDir;
  }

  async getCollection(id: string): Promise<Collection> {
    this.record("getCollection", id);
    const collection = this.collections.find((item) => item.id === id);
    if (!collection) {
      throw { kind: "not_found", message: `集合不存在: ${id}` } satisfies KitepostError;
    }
    return clone(collection);
  }

  async createCollection(name: string, description?: string | null): Promise<Collection> {
    this.record("createCollection", name, description);
    const collection: Collection = {
      id: newId(),
      name,
      description: description ?? null,
      variables: [],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    this.collections.push(collection);
    return clone(collection);
  }

  async saveCollection(collection: Collection): Promise<Collection> {
    this.record("saveCollection", collection);
    const index = this.collections.findIndex((item) => item.id === collection.id);
    if (index >= 0) {
      this.collections[index] = clone(collection);
    } else {
      this.collections.push(clone(collection));
    }
    return clone(collection);
  }

  async renameCollection(id: string, name: string): Promise<Collection> {
    this.record("renameCollection", id, name);
    const collection = this.collections.find((item) => item.id === id);
    if (!collection) {
      throw { kind: "not_found", message: `集合不存在: ${id}` } satisfies KitepostError;
    }
    collection.name = name;
    return clone(collection);
  }

  async deleteCollection(id: string): Promise<void> {
    this.record("deleteCollection", id);
    this.collections = this.collections.filter((item) => item.id !== id);
  }

  async createFolder(
    collectionId: string,
    parentFolderId: string | null,
    name: string,
  ): Promise<Folder> {
    this.record("createFolder", collectionId, parentFolderId, name);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    const folder: Folder = {
      id: newId(),
      name,
      description: null,
      variables: [],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    if (parentFolderId) {
      const parent = findFolderFs(collection.items, parentFolderId);
      if (!parent) {
        throw { kind: "not_found", message: "父文件夹不存在" };
      }
      parent.items.push({ type: "folder", ...folder });
    } else {
      collection.items.push({ type: "folder", ...folder });
    }
    return clone(folder);
  }

  async saveFolder(collectionId: string, folder: Folder): Promise<Folder> {
    this.record("saveFolder", collectionId, folder);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    replaceItem(collection.items, { type: "folder", ...clone(folder) });
    return clone(folder);
  }

  async deleteFolder(collectionId: string, folderId: string): Promise<void> {
    this.record("deleteFolder", collectionId, folderId);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    removeItem(collection.items, folderId);
  }

  async createRequest(args: CreateRequestArgs): Promise<Request> {
    this.record("createRequest", args);
    const collection = this.collections.find((item) => item.id === args.collection_id);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    const request: Request = {
      ...(args.draft ? clone(args.draft) : {
        ...createEmptyRequest(args.name, args.url ?? ""),
        method: args.method ?? "GET",
      }),
      id: newId(),
      name: args.name,
    };
    if (args.parent_folder_id) {
      const parent = findFolderFs(collection.items, args.parent_folder_id);
      if (!parent) {
        throw { kind: "not_found", message: "父文件夹不存在" };
      }
      parent.items.push({ type: "request", ...request });
    } else {
      collection.items.push({ type: "request", ...request });
    }
    return clone(request);
  }

  async saveRequest(collectionId: string, request: Request): Promise<Request> {
    this.record("saveRequest", collectionId, request);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    if (!replaceItem(collection.items, { type: "request", ...clone(request) })) {
      throw { kind: "not_found", message: `请求不存在: ${request.id}` };
    }
    return clone(request);
  }

  async deleteRequest(collectionId: string, requestId: string): Promise<void> {
    this.record("deleteRequest", collectionId, requestId);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    removeItem(collection.items, requestId);
  }

  async duplicateItem(collectionId: string, itemId: string): Promise<ItemMutation> {
    this.record("duplicateItem", collectionId, itemId);
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    const original = findItem(collection.items, itemId);
    if (!original) {
      throw { kind: "not_found", message: "条目不存在" };
    }
    const copy = cloneItemWithNewIds(original);
    copy.name = `${copy.name} 副本`;
    const insert = (items: Item[]): boolean => {
      const index = items.findIndex((item) => item.id === itemId);
      if (index >= 0) {
        items.splice(index + 1, 0, copy);
        return true;
      }
      return items.some((item) => item.type === "folder" && insert(item.items));
    };
    insert(collection.items);
    return { collection: clone(collection), item: clone(copy) };
  }

  async moveItem(args: MoveItemArgs): Promise<Collection> {
    this.record("moveItem", args);
    const collection = this.collections.find((item) => item.id === args.collection_id);
    if (!collection) {
      throw { kind: "not_found", message: "集合不存在" };
    }
    const removed = removeItem(collection.items, args.item_id);
    if (!removed) {
      throw { kind: "not_found", message: "条目不存在" };
    }
    if (args.target_folder_id) {
      const target = findFolderFs(collection.items, args.target_folder_id);
      if (!target) {
        throw { kind: "not_found", message: "目标文件夹不存在" };
      }
      const index = args.target_index ?? target.items.length;
      target.items.splice(index, 0, removed);
    } else {
      const index = args.target_index ?? collection.items.length;
      collection.items.splice(index, 0, removed);
    }
    return clone(collection);
  }

  async createEnvironment(name: string): Promise<Environment> {
    this.record("createEnvironment", name);
    const environment: Environment = { id: newId(), name, variables: [] };
    this.environments.push(environment);
    return clone(environment);
  }

  async saveEnvironment(environment: Environment): Promise<Environment> {
    this.record("saveEnvironment", environment);
    const index = this.environments.findIndex((item) => item.id === environment.id);
    if (index >= 0) {
      this.environments[index] = clone(environment);
    } else {
      this.environments.push(clone(environment));
    }
    return clone(environment);
  }

  async deleteEnvironment(id: string): Promise<void> {
    this.record("deleteEnvironment", id);
    this.environments = this.environments.filter((item) => item.id !== id);
    // Mirrors the real Rust store/service: deleting an environment does not
    // clear settings.active_environment_id.
  }

  async setActiveEnvironment(environmentId: string | null): Promise<Settings> {
    this.record("setActiveEnvironment", environmentId);
    this.settings = { ...this.settings, active_environment_id: environmentId };
    return clone(this.settings);
  }

  async clearHistory(): Promise<number> {
    this.record("clearHistory");
    const count = this.history.length;
    this.history = [];
    return count;
  }

  async listCookies(): Promise<StoredCookie[]> {
    this.record("listCookies");
    return clone(this.cookies);
  }

  async upsertCookie(cookie: StoredCookie): Promise<StoredCookie[]> {
    this.record("upsertCookie", cookie);
    if (!cookie.name.trim()) {
      throw { kind: "input", message: "Cookie 名称不能为空" } satisfies KitepostError;
    }
    if (!cookie.domain.trim()) {
      throw { kind: "input", message: "Cookie 域名不能为空" } satisfies KitepostError;
    }
    const normalized: StoredCookie = {
      ...clone(cookie),
      name: cookie.name.trim(),
      domain: cookie.domain.trim().replace(/^\.+|\.+$/g, "").toLowerCase(),
      path: cookie.path.startsWith("/") ? cookie.path : "/",
    };
    const index = this.cookies.findIndex(
      (item) =>
        item.name === normalized.name &&
        item.domain === normalized.domain &&
        item.path === normalized.path,
    );
    if (index >= 0) {
      this.cookies[index] = normalized;
    } else {
      this.cookies.push(normalized);
    }
    return clone(this.cookies);
  }

  async deleteCookie(domain: string, path: string, name: string): Promise<boolean> {
    this.record("deleteCookie", domain, path, name);
    const normDomain = domain.trim().replace(/^\.+|\.+$/g, "").toLowerCase();
    const normPath = path.startsWith("/") ? path : "/";
    const before = this.cookies.length;
    this.cookies = this.cookies.filter(
      (item) => !(item.domain === normDomain && item.path === normPath && item.name === name),
    );
    return this.cookies.length < before;
  }

  async clearCookies(domain?: string | null): Promise<number> {
    this.record("clearCookies", domain);
    const before = this.cookies.length;
    const trimmed = domain?.trim().replace(/^\.+|\.+$/g, "").toLowerCase();
    if (trimmed) {
      this.cookies = this.cookies.filter((item) => item.domain !== trimmed);
    } else {
      this.cookies = [];
    }
    return before - this.cookies.length;
  }

  async sendRequest(args: SendRequestArgs): Promise<SendResponse> {
    this.record("sendRequest", args);
    const responseId = newId();
    const bodyText = '{"ok":true}';
    this.responseBodies.set(responseId, bodyText);
    const responseHeaders: [string, string][] = [["content-type", "application/json"]];
    const headersLen = responseHeaders.reduce(
      (total, [name, value]) => total + name.length + 2 + value.length + 2,
      0,
    );
    const sentHeaders: [string, string][] = args.request.headers
      .filter((header) => header.enabled && header.key.trim())
      .map((header) => [header.key, header.secret ? "***REDACTED***" : header.value]);
    const result: RequestResultDto = {
      request_id: args.request_id,
      name: args.request.name,
      path: args.request.name || "临时请求",
      method: args.request.method,
      status: "passed",
      request_sent: true,
      http_status: 200,
      duration_ms: 5,
      assertions: [],
      script_errors: [],
      sent_request: {
        method: args.request.method,
        url: args.request.url,
        headers: sentHeaders,
        tls_verification_skipped: args.request.http_options?.verify_tls === false,
        follow_redirects: args.request.http_options?.follow_redirects ?? true,
      },
      timeline: {
        pre_script: null,
        hops: [
          {
            index: 1,
            method: args.request.method,
            url: args.request.url,
            tls_verification_skipped: args.request.http_options?.verify_tls === false,
            proxy_mode: args.request.http_options?.proxy?.mode ?? "system",
            request_headers: sentHeaders,
            attached_cookie_names: [],
            status: 200,
            status_text: "OK",
            redirect_location: null,
            response_headers: responseHeaders,
            set_cookie_names: [],
            duration_ms: 5,
            error: null,
          },
        ],
        post_script: null,
        total_duration_ms: 5,
        error_stage: null,
      },
      response: {
        response_id: responseId,
        status: 200,
        status_text: "OK",
        headers: responseHeaders,
        headers_len: headersLen,
        content_type: "application/json",
        body_text: bodyText,
        body_len: bodyText.length,
        body_is_utf8: true,
        body_truncated: false,
        body_json: { ok: true },
        cookies: [],
        image_data_url: null,
        url: args.request.url,
        duration_ms: 5,
      },
    };
    return {
      tab_id: args.tab_id ?? "default",
      request_seq: args.request_seq,
      request_id: args.request_id,
      accepted: true,
      result,
    };
  }

  async cancelRequest(
    requestSeq: number,
    requestId: string,
    tabId?: string | null,
  ): Promise<boolean> {
    if (tabId !== undefined) {
      this.record("cancelRequest", requestSeq, requestId, tabId);
    } else {
      this.record("cancelRequest", requestSeq, requestId);
    }
    return true;
  }

  async getResponseFullText(responseId: string): Promise<string> {
    this.record("getResponseFullText", responseId);
    const body = this.responseBodies.get(responseId);
    if (body === undefined) {
      throw {
        kind: "not_found",
        message: `响应缓存不存在或已释放: ${responseId}`,
      } satisfies KitepostError;
    }
    return body;
  }

  async saveResponseBody(responseId: string, path: string): Promise<string> {
    this.record("saveResponseBody", responseId, path);
    const body = this.responseBodies.get(responseId);
    if (body === undefined) {
      throw {
        kind: "not_found",
        message: `响应缓存不存在或已释放: ${responseId}`,
      } satisfies KitepostError;
    }
    this.savedResponseFiles.push({ responseId, path, content: body });
    return path;
  }

  async releaseResponse(responseId: string): Promise<boolean> {
    this.record("releaseResponse", responseId);
    return this.responseBodies.delete(responseId);
  }

  async startRun(args: StartRunArgs): Promise<StartRunResponse> {
    this.record("startRun", args);
    this.runCounter += 1;
    return { run_id: `run-${this.runCounter}`, total: 1 };
  }

  async stopRun(runId: string): Promise<boolean> {
    this.record("stopRun", runId);
    return true;
  }

  async getRunProgress(runId: string): Promise<RunProgress> {
    this.record("getRunProgress", runId);
    const result = this.runs.get(runId);
    return {
      run_id: runId,
      total: result?.summary.total ?? 0,
      processed: result?.summary.total ?? 0,
      passed: result?.summary.passed ?? 0,
      failed: result?.summary.failed ?? 0,
      cancelled: result?.summary.cancelled ?? 0,
      not_executed: result?.summary.not_executed ?? 0,
      assertions_total: result?.summary.assertions_total ?? 0,
      assertions_passed: result?.summary.assertions_passed ?? 0,
      assertions_failed: result?.summary.assertions_failed ?? 0,
      script_failures: result?.summary.script_failures ?? 0,
      finished: true,
    };
  }

  async getRunResult(runId: string): Promise<RunResultDto> {
    this.record("getRunResult", runId);
    const result = this.runs.get(runId);
    if (!result) {
      throw { kind: "not_found", message: `运行不存在: ${runId}` };
    }
    return clone(result);
  }

  async getActiveRun(): Promise<ActiveRunInfo | null> {
    this.record("getActiveRun");
    return clone(this.activeRunInfo);
  }

  async exportRunReport(runId: string, format: ReportFormat): Promise<ExportPayload> {
    this.record("exportRunReport", runId, format);
    const result = this.runs.get(runId);
    if (!result) {
      throw { kind: "not_found", message: `运行不存在: ${runId}` } satisfies KitepostError;
    }
    const stem = result.collection_name.replace(/[^\w\u4e00-\u9fa5-]+/g, "_") || "kitepost";
    if (format === "json") {
      return {
        file_name: `${stem}-report.json`,
        content: JSON.stringify(result, null, 2),
        include_secrets: false,
      };
    }
    const lines = [
      `集合: ${result.collection_name}`,
      `结果: 通过 ${result.summary.passed} / 失败 ${result.summary.failed} / 共 ${result.summary.total}`,
      ...result.requests.map((req) => `[${req.status}] ${req.method} ${req.path}`),
    ];
    return {
      file_name: `${stem}-report.txt`,
      content: lines.join("\n"),
      include_secrets: false,
    };
  }

  async importPostmanText(text: string): Promise<ImportResultDto> {
    this.record("importPostmanText", text);
    const collection: Collection = {
      id: newId(),
      name: "导入的集合",
      variables: [],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    this.collections.push(collection);
    return { kind: "collection", collection, warnings: [], saved: true };
  }

  async importPostmanFile(path: string): Promise<ImportResultDto> {
    this.record("importPostmanFile", path);
    return this.importPostmanText("file");
  }

  async importEnvironmentText(text: string): Promise<ImportResultDto> {
    this.record("importEnvironmentText", text);
    const environment: Environment = { id: newId(), name: "导入的环境", variables: [] };
    this.environments.push(environment);
    return { kind: "environment", environment, warnings: [], saved: true };
  }

  async importEnvironmentFile(path: string): Promise<ImportResultDto> {
    this.record("importEnvironmentFile", path);
    return this.importEnvironmentText("file");
  }

  async importOpenApiText(
    text: string,
    grouping: OpenApiGrouping = "tags",
  ): Promise<ImportResultDto> {
    this.record("importOpenApiText", text, grouping);
    if (this.importOpenApiResult) {
      const res = clone(this.importOpenApiResult);
      if (res.collection) {
        this.collections.push(clone(res.collection));
      }
      return res;
    }
    const collection: Collection = {
      id: newId(),
      name: "导入的 OpenAPI 集合",
      variables: [{ key: "baseUrl", value: "http://127.0.0.1:8787", enabled: true, secret: false }],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    this.collections.push(collection);
    return { kind: "collection", collection, warnings: [], saved: true };
  }

  async importOpenApiFile(
    path: string,
    grouping: OpenApiGrouping = "tags",
  ): Promise<ImportResultDto> {
    this.record("importOpenApiFile", path, grouping);
    return this.importOpenApiText(path, grouping);
  }

  async detectImportText(fileName: string, text: string): Promise<DetectedImportInfo> {
    this.record("detectImportText", fileName, text);
    const trimmed = text.trim();
    if (!trimmed) {
      return { format: "unknown", label: "未知格式", detail: "导入内容为空" };
    }
    try {
      const parsed = JSON.parse(trimmed) as Record<string, unknown>;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        if (parsed._type === "export" && Array.isArray(parsed.resources)) {
          return {
            format: "insomnia",
            label: "Insomnia v4",
            name: fileName.replace(/\.[^.]+$/, "") || "Insomnia",
            item_count: parsed.resources.length,
          };
        }
        if (
          parsed.log &&
          typeof parsed.log === "object" &&
          Array.isArray((parsed.log as Record<string, unknown>).entries)
        ) {
          const entries = (parsed.log as Record<string, unknown>).entries as unknown[];
          return {
            format: "har",
            label: "HAR 1.2",
            name: fileName.replace(/\.[^.]+$/, "") || "HAR",
            item_count: entries.length,
          };
        }
        if (typeof parsed.openapi === "string" || typeof parsed.swagger === "string") {
          const info = parsed.info as Record<string, unknown> | undefined;
          return {
            format: "openapi",
            label:
              typeof parsed.openapi === "string"
                ? `OpenAPI ${parsed.openapi}`
                : `Swagger ${String(parsed.swagger)}`,
            name: typeof info?.title === "string" ? info.title : fileName,
          };
        }
        if (parsed.info && Array.isArray(parsed.item) && !Array.isArray(parsed.values)) {
          const info = parsed.info as Record<string, unknown>;
          return {
            format: "postman_collection",
            label: "Postman Collection v2.1",
            name: typeof info.name === "string" ? info.name : fileName,
            item_count: parsed.item.length,
          };
        }
        if (Array.isArray(parsed.values) && !parsed.info && !parsed.item) {
          return {
            format: "postman_environment",
            label: "Postman Environment",
            name: typeof parsed.name === "string" ? parsed.name : fileName,
            item_count: parsed.values.length,
          };
        }
      }
    } catch {
      if (/^openapi:\s*/m.test(trimmed) || /^swagger:\s*/m.test(trimmed)) {
        return {
          format: "openapi",
          label: "OpenAPI / Swagger",
          name: fileName.replace(/\.[^.]+$/, "") || "OpenAPI",
        };
      }
      if (/^_type:\s*export/m.test(trimmed) && /^resources:/m.test(trimmed)) {
        return {
          format: "insomnia",
          label: "Insomnia v4",
          name: fileName.replace(/\.[^.]+$/, "") || "Insomnia",
        };
      }
    }
    return {
      format: "unknown",
      label: "未知格式",
      detail: "未能匹配 Postman / OpenAPI / Insomnia / HAR 格式特征",
    };
  }

  async inspectImportFile(path: string): Promise<DetectedImportInfo> {
    this.record("inspectImportFile", path);
    const preset = this.inspectFileResults.get(path);
    if (preset) {
      return clone(preset);
    }
    const lower = path.toLowerCase();
    const stem = path.split(/[\\/]/).pop()?.replace(/\.[^.]+$/, "") ?? "导入文件";
    if (lower.endsWith(".har")) {
      return { format: "har", label: "HAR 1.2", name: stem, item_count: 1 };
    }
    if (lower.endsWith(".yaml") || lower.endsWith(".yml")) {
      return { format: "openapi", label: "OpenAPI / Swagger", name: stem, item_count: 1 };
    }
    if (lower.includes("insomnia")) {
      return { format: "insomnia", label: "Insomnia v4", name: stem, item_count: 1 };
    }
    if (lower.includes("environment")) {
      return {
        format: "postman_environment",
        label: "Postman Environment",
        name: stem,
        item_count: 1,
      };
    }
    if (lower.endsWith(".json")) {
      return {
        format: "postman_collection",
        label: "Postman Collection v2.1",
        name: stem,
        item_count: 1,
      };
    }
    return {
      format: "unknown",
      label: "未知格式",
      detail: "未能匹配 Postman / OpenAPI / Insomnia / HAR 格式特征",
    };
  }

  async importInsomniaText(text: string): Promise<InsomniaImportResultDto> {
    this.record("importInsomniaText", text);
    if (this.importInsomniaResult) {
      const res = clone(this.importInsomniaResult);
      for (const col of res.collections) {
        this.collections.push(clone(col));
      }
      for (const env of res.environments) {
        this.environments.push(clone(env));
      }
      return res;
    }
    const collection: Collection = {
      id: newId(),
      name: "导入的 Insomnia 集合",
      variables: [],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    this.collections.push(collection);
    return { collections: [clone(collection)], environments: [], warnings: [], saved: true };
  }

  async importInsomniaFile(path: string): Promise<InsomniaImportResultDto> {
    this.record("importInsomniaFile", path);
    return this.importInsomniaText(path);
  }

  async importHarText(
    text: string,
    options: Partial<HarImportOptions> = {},
  ): Promise<HarImportResultDto> {
    this.record("importHarText", text, options);
    if (this.importHarResult) {
      const res = clone(this.importHarResult);
      this.collections.push(clone(res.collection));
      return res;
    }
    const collection: Collection = {
      id: newId(),
      name: options.collection_name?.trim() || "导入的 HAR 集合",
      variables: [],
      auth: { type: "inherit" },
      scripts: { events: [] },
      items: [],
    };
    this.collections.push(collection);
    return {
      collection: clone(collection),
      warnings: [],
      total_entries: 1,
      imported_entries: 1,
      skipped_static_assets: 0,
      skipped_duplicates: 0,
      saved: true,
    };
  }

  async importHarFile(
    path: string,
    options: Partial<HarImportOptions> = {},
  ): Promise<HarImportResultDto> {
    this.record("importHarFile", path, options);
    return this.importHarText(path, options);
  }

  async exportMarkdown(
    collectionId: string,
    options: Partial<MarkdownExportOptions> = {},
    folderId: string | null = null,
  ): Promise<ExportPayload> {
    this.record("exportMarkdown", collectionId, options, folderId);
    if (this.exportMarkdownResult) {
      return clone(this.exportMarkdownResult);
    }
    const collection = this.collections.find((item) => item.id === collectionId);
    if (!collection) {
      throw { kind: "not_found", message: `集合不存在: ${collectionId}` } satisfies KitepostError;
    }
    const includeSecrets = options.include_secrets ?? false;
    const stem = collection.name.replace(/[^\w\u4e00-\u9fa5-]+/g, "_") || "collection";
    return {
      file_name: `${stem}.md`,
      content: `# ${collection.name}\n\n${collection.description ?? ""}\n`,
      include_secrets: includeSecrets,
    };
  }

  private buildWebDavStatus(): WebDavStatusDto {
    const configured = this.webdavConfig.remote_url.trim().length > 0;
    let state: WebDavStatusDto["state"] = "unconfigured";
    if (!this.webdavConfig.enabled || !configured) {
      state = "unconfigured";
    } else if (this.webdavPendingConflicts.length > 0) {
      state = "conflict";
    } else if (this.webdavLastError) {
      state = "error";
    } else if (this.webdavLastSyncedAtMs !== null) {
      state = "synced";
    } else {
      state = "idle";
    }
    return {
      state,
      enabled: this.webdavConfig.enabled,
      configured,
      e2ee_enabled: this.webdavConfig.e2ee_enabled,
      last_synced_at_ms: this.webdavLastSyncedAtMs,
      last_error: this.webdavLastError,
      pending_conflicts: clone(this.webdavPendingConflicts),
    };
  }

  async getWebDavConfig(): Promise<WebDavConfigDto> {
    this.record("getWebDavConfig");
    return clone(this.webdavConfig);
  }

  async saveWebDavConfig(args: SaveWebDavConfigArgs): Promise<WebDavConfigDto> {
    this.record("saveWebDavConfig", args);
    const hasPassword =
      args.password !== undefined && args.password !== null
        ? args.password.length > 0
        : this.webdavConfig.has_password;
    const hasPassphrase =
      args.e2ee_passphrase !== undefined && args.e2ee_passphrase !== null
        ? args.e2ee_passphrase.length > 0
        : this.webdavConfig.has_e2ee_passphrase;
    this.webdavConfig = {
      ...clone(args.config),
      has_password: hasPassword,
      has_e2ee_passphrase: hasPassphrase,
      credentials_session_only: Boolean(args.session_only && (hasPassword || hasPassphrase)),
    };
    this.webdavLastError = null;
    this.webdavPendingConflicts = [];
    this.emit("webdav_status_changed", this.buildWebDavStatus());
    return clone(this.webdavConfig);
  }

  async clearWebDavCredentials(): Promise<WebDavConfigDto> {
    this.record("clearWebDavCredentials");
    this.webdavConfig = {
      ...this.webdavConfig,
      has_password: false,
      has_e2ee_passphrase: false,
      credentials_session_only: false,
    };
    this.emit("webdav_status_changed", this.buildWebDavStatus());
    return clone(this.webdavConfig);
  }

  async getWebDavStatus(): Promise<WebDavStatusDto> {
    this.record("getWebDavStatus");
    return this.buildWebDavStatus();
  }

  async testWebDavConnection(
    args: TestWebDavConnectionArgs = {},
  ): Promise<WebDavTestResult> {
    this.record("testWebDavConnection", args);
    if (this.webdavTestResult) {
      return clone(this.webdavTestResult);
    }
    const url = (args.config?.remote_url ?? this.webdavConfig.remote_url).trim();
    if (!url) {
      throw { kind: "input", message: "WebDAV 服务器地址不能为空" } satisfies KitepostError;
    }
    return {
      ok: true,
      remote_url: url,
      has_manifest: false,
      remote_encrypted: null,
      message: "连接成功，远端目录读写正常",
    };
  }

  async syncWebDav(mode: SyncMode = "bidirectional"): Promise<SyncOutcome> {
    this.record("syncWebDav", mode);
    if (!this.webdavConfig.enabled) {
      throw {
        kind: "input",
        message: "当前工作区未启用 WebDAV 同步，请先在同步设置中开启",
      } satisfies KitepostError;
    }
    if (!this.webdavConfig.remote_url.trim()) {
      throw { kind: "input", message: "WebDAV 服务器地址不能为空" } satisfies KitepostError;
    }
    const outcome: SyncOutcome = this.webdavSyncOutcome
      ? clone(this.webdavSyncOutcome)
      : {
          status: "synced",
          mode,
          synced_at_ms: Date.now(),
          uploaded_collections: this.collections.length,
          uploaded_environments: this.environments.length,
          downloaded_collections: 0,
          downloaded_environments: 0,
          deleted_local: 0,
          deleted_remote: 0,
          conflicts: [],
        };
    if (outcome.status === "conflict") {
      this.webdavPendingConflicts = clone(outcome.conflicts);
      this.webdavLastError = null;
    } else {
      this.webdavPendingConflicts = [];
      this.webdavLastError = null;
      this.webdavLastSyncedAtMs = outcome.synced_at_ms;
    }
    this.emit("webdav_status_changed", this.buildWebDavStatus());
    return outcome;
  }

  async resolveWebDavConflicts(resolutions: ConflictResolution[]): Promise<SyncOutcome> {
    this.record("resolveWebDavConflicts", resolutions);
    const outcome: SyncOutcome = this.webdavResolveOutcome
      ? clone(this.webdavResolveOutcome)
      : {
          status: "synced",
          mode: "bidirectional",
          synced_at_ms: Date.now(),
          uploaded_collections: 0,
          uploaded_environments: 0,
          downloaded_collections: 0,
          downloaded_environments: 0,
          deleted_local: 0,
          deleted_remote: 0,
          conflicts: [],
        };
    this.webdavPendingConflicts = outcome.status === "conflict" ? clone(outcome.conflicts) : [];
    if (outcome.status === "synced") {
      this.webdavLastSyncedAtMs = outcome.synced_at_ms;
      this.webdavLastError = null;
    }
    this.emit("webdav_status_changed", this.buildWebDavStatus());
    return outcome;
  }

  async exportCollection(
    collectionId: string,
    includeSecrets: boolean,
  ): Promise<ExportPayload> {
    this.record("exportCollection", collectionId, includeSecrets);
    if (this.exportCollectionResult) {
      return this.exportCollectionResult;
    }
    return {
      file_name: "collection.postman_collection.json",
      content: JSON.stringify({ info: { name: "exported" }, includeSecrets }),
      include_secrets: includeSecrets,
    };
  }

  async exportEnvironment(
    environmentId: string,
    includeSecrets: boolean,
  ): Promise<ExportPayload> {
    this.record("exportEnvironment", environmentId, includeSecrets);
    if (this.exportEnvironmentResult) {
      return this.exportEnvironmentResult;
    }
    return {
      file_name: "environment.postman_environment.json",
      content: JSON.stringify({ name: "exported", includeSecrets }),
      include_secrets: includeSecrets,
    };
  }

  async writeTextFile(path: string, content: string): Promise<string> {
    this.record("writeTextFile", path, content);
    this.exportedFiles.push({ path, content });
    return path;
  }

  async importCurl(command: string): Promise<CurlImportDto> {
    this.record("importCurl", command);
    if (this.importCurlResult) {
      return clone(this.importCurlResult);
    }
    return {
      request: {
        id: newId(),
        name: "cURL 请求",
        method: "GET",
        url: "http://example.test",
        path_params: [],
        query: [],
        headers: [],
        body: { type: "none" },
        auth: { type: "inherit" },
        scripts: { events: [] },
      },
      warnings: [],
      blocked: false,
    };
  }

  async exportCurl(
    request: Request,
    redactSecrets: boolean,
    collectionId?: string | null,
    environmentId?: string | null,
  ): Promise<string> {
    if (collectionId !== undefined || environmentId !== undefined) {
      this.record("exportCurl", request, redactSecrets, collectionId, environmentId);
    } else {
      this.record("exportCurl", request, redactSecrets);
    }
    return `${this.curlOutput} # redact=${redactSecrets}`;
  }

  async generateSnippet(args: GenerateSnippetArgs): Promise<string> {
    this.record("generateSnippet", args);
    const redact = args.redact_secrets ?? true;
    const url = args.request.url || "http://example.test";
    switch (args.target) {
      case "curl":
        return `curl -X ${args.request.method} '${url}' # redact=${redact}`;
      case "js_fetch":
        return `await fetch('${url}', { method: '${args.request.method}' }); // redact=${redact}`;
      case "python_requests":
        return `requests.request('${args.request.method}', '${url}') # redact=${redact}`;
      case "go_net_http":
        return `http.NewRequest("${args.request.method}", "${url}", nil) // redact=${redact}`;
      case "rust_reqwest":
        return `client.request(reqwest::Method::${args.request.method}, "${url}") // redact=${redact}`;
      case "http_raw":
        return `${args.request.method} ${url} HTTP/1.1\r\n# redact=${redact}`;
    }
  }

  async pickOpenFile(args: FileDialogArgs): Promise<string | null> {
    this.record("pickOpenFile", args);
    return this.openFilePath;
  }

  async pickSaveFile(args: FileDialogArgs): Promise<string | null> {
    this.record("pickSaveFile", args);
    return this.saveFilePath;
  }

  async pickFolder(args: FileDialogArgs = {}): Promise<string | null> {
    this.record("pickFolder", args);
    return this.folderPath;
  }

  async listen<K extends keyof BackendEventMap>(
    event: K,
    handler: (payload: BackendEventMap[K]) => void,
  ): Promise<() => void> {
    const set = this.listeners.get(event) ?? new Set<(payload: unknown) => void>();
    set.add(handler as (payload: unknown) => void);
    this.listeners.set(event, set);
    return () => {
      set.delete(handler as (payload: unknown) => void);
    };
  }
}
