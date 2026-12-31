import type { Backend } from "../backend";
import { clone, newId } from "../lib";
import type {
  BackendEventMap,
  Collection,
  CreateRequestArgs,
  CurlImportDto,
  DataDirInfo,
  Environment,
  ExportPayload,
  FileDialogArgs,
  Folder,
  HistoryEntry,
  ImportResultDto,
  Item,
  ItemMutation,
  KitepostError,
  MoveItemArgs,
  Request,
  RequestResultDto,
  RunProgress,
  RunResultDto,
  SendRequestArgs,
  SendResponse,
  Settings,
  StartRunArgs,
  StartRunResponse,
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
  collections: Collection[];
  environments: Environment[];
  settings: Settings;
  history: HistoryEntry[];
  workspaceWarnings: WorkspaceSnapshot["warnings"] = [];
  calls: BackendCall[] = [];
  listeners = new Map<string, Set<(payload: unknown) => void>>();
  openFilePath: string | null = null;
  saveFilePath: string | null = "C:/tmp/export.json";
  exportedFiles: Array<{ path: string; content: string }> = [];
  exportCollectionResult: ExportPayload | null = null;
  exportEnvironmentResult: ExportPayload | null = null;
  importCurlResult: CurlImportDto | null = null;
  curlOutput = "curl http://example.test";
  runs: Map<string, RunResultDto> = new Map();
  runCounter = 0;

  constructor(initial?: {
    collections?: Collection[];
    environments?: Environment[];
    settings?: Settings;
    history?: HistoryEntry[];
  }) {
    this.collections = clone(initial?.collections ?? []);
    this.environments = clone(initial?.environments ?? []);
    this.settings = clone(initial?.settings ?? {});
    this.history = clone(initial?.history ?? []);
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
    return { data_dir: "/data", workspace_dir: "/data" };
  }

  async getWorkspace(): Promise<WorkspaceSnapshot> {
    this.record("getWorkspace");
    return clone({
      data_dir: "/data/kitepost",
      collections: this.collections,
      environments: this.environments,
      settings: this.settings,
      history: this.history,
      warnings: this.workspaceWarnings,
    });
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
      id: newId(),
      name: args.name,
      method: args.method ?? "GET",
      url: args.url ?? "",
      query: [],
      headers: [],
      body: { type: "none" },
      auth: { type: "inherit" },
      scripts: { events: [] },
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

  async sendRequest(args: SendRequestArgs): Promise<SendResponse> {
    this.record("sendRequest", args);
    const result: RequestResultDto = {
      request_id: args.request_id,
      name: args.request.name,
      path: (args.request.name || "临时请求"),
      method: args.request.method,
      status: "passed",
      request_sent: true,
      http_status: 200,
      duration_ms: 5,
      assertions: [],
      script_errors: [],
      response: {
        status: 200,
        status_text: "OK",
        headers: [["content-type", "application/json"]],
        body_text: '{"ok":true}',
        body_len: 11,
        body_is_utf8: true,
        body_json: { ok: true },
        url: args.request.url,
        duration_ms: 5,
      },
    };
    return {
      request_seq: args.request_seq,
      request_id: args.request_id,
      accepted: true,
      result,
    };
  }

  async cancelRequest(requestSeq: number, requestId: string): Promise<boolean> {
    this.record("cancelRequest", requestSeq, requestId);
    return true;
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

  async exportCurl(request: Request, redactSecrets: boolean): Promise<string> {
    this.record("exportCurl", request, redactSecrets);
    return `${this.curlOutput} # redact=${redactSecrets}`;
  }

  async pickOpenFile(args: FileDialogArgs): Promise<string | null> {
    this.record("pickOpenFile", args);
    return this.openFilePath;
  }

  async pickSaveFile(args: FileDialogArgs): Promise<string | null> {
    this.record("pickSaveFile", args);
    return this.saveFilePath;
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
