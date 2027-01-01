import type { Backend } from "../backend";
import { clone, createEmptyRequest, newId } from "../lib";
import type {
  ActiveRunInfo,
  AppPreferences,
  BackendEventMap,
  Collection,
  CreateRequestArgs,
  CurlImportDto,
  DataDirInfo,
  Environment,
  ExportPayload,
  FileDialogArgs,
  Folder,
  GenerateSnippetArgs,
  HistoryEntry,
  ImportResultDto,
  Item,
  ItemMutation,
  KitepostError,
  LogEntry,
  MoveItemArgs,
  OpenApiGrouping,
  ReportFormat,
  Request,
  RequestResultDto,
  RunProgress,
  RunResultDto,
  SendRequestArgs,
  SendResponse,
  Settings,
  StartRunArgs,
  StartRunResponse,
  StoredCookie,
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
    ui: {
      theme: "system",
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
  importCurlResult: CurlImportDto | null = null;
  importOpenApiResult: ImportResultDto | null = null;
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
        headers: args.request.headers
          .filter((header) => header.enabled && header.key.trim())
          .map((header) => [header.key, header.secret ? "***REDACTED***" : header.value]),
        tls_verification_skipped: args.request.http_options?.verify_tls === false,
        follow_redirects: args.request.http_options?.follow_redirects ?? true,
      },
      response: {
        response_id: responseId,
        status: 200,
        status_text: "OK",
        headers: [["content-type", "application/json"]],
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
