// Frontend facade over the Tauri IPC surface implemented in
// src-tauri/src/commands.rs. Components only depend on the `Backend`
// interface so tests can substitute an in-memory implementation.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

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
  ImportResultDto,
  InsomniaImportResultDto,
  ItemMutation,
  LogEntry,
  MarkdownExportOptions,
  MoveItemArgs,
  OpenApiGrouping,
  ReportFormat,
  Request,
  RunProgress,
  RunResultDto,
  SaveWebDavConfigArgs,
  SendRequestArgs,
  SendResponse,
  Settings,
  StartRunArgs,
  StartRunResponse,
  StoredCookie,
  SyncMode,
  SyncOutcome,
  TestWebDavConnectionArgs,
  WebDavConfigDto,
  WebDavStatusDto,
  WebDavTestResult,
  WorkspaceSnapshot,
} from "./types";

export interface Backend {
  getDataDir(): Promise<DataDirInfo>;
  getWorkspace(): Promise<WorkspaceSnapshot>;
  getLogs(): Promise<LogEntry[]>;
  getSettings(): Promise<Settings>;
  saveSettings(settings: Settings): Promise<Settings>;

  getAppPrefs(): Promise<AppPreferences>;
  saveAppPrefs(prefs: AppPreferences): Promise<AppPreferences>;
  listRecentWorkspaces(): Promise<string[]>;
  switchWorkspace(path: string): Promise<WorkspaceSnapshot>;
  resetDefaultWorkspace(): Promise<WorkspaceSnapshot>;
  openDataDir(): Promise<string>;

  getCollection(id: string): Promise<Collection>;
  createCollection(name: string, description?: string | null): Promise<Collection>;
  saveCollection(collection: Collection): Promise<Collection>;
  renameCollection(id: string, name: string): Promise<Collection>;
  deleteCollection(id: string): Promise<void>;

  createFolder(
    collectionId: string,
    parentFolderId: string | null,
    name: string,
  ): Promise<Folder>;
  saveFolder(collectionId: string, folder: Folder): Promise<Folder>;
  deleteFolder(collectionId: string, folderId: string): Promise<void>;

  createRequest(args: CreateRequestArgs): Promise<Request>;
  saveRequest(collectionId: string, request: Request): Promise<Request>;
  deleteRequest(collectionId: string, requestId: string): Promise<void>;
  duplicateItem(collectionId: string, itemId: string): Promise<ItemMutation>;
  moveItem(args: MoveItemArgs): Promise<Collection>;

  createEnvironment(name: string): Promise<Environment>;
  saveEnvironment(environment: Environment): Promise<Environment>;
  deleteEnvironment(id: string): Promise<void>;
  setActiveEnvironment(environmentId: string | null): Promise<Settings>;

  clearHistory(): Promise<number>;

  listCookies(): Promise<StoredCookie[]>;
  upsertCookie(cookie: StoredCookie): Promise<StoredCookie[]>;
  deleteCookie(domain: string, path: string, name: string): Promise<boolean>;
  clearCookies(domain?: string | null): Promise<number>;

  sendRequest(args: SendRequestArgs): Promise<SendResponse>;
  cancelRequest(requestSeq: number, requestId: string, tabId?: string | null): Promise<boolean>;
  getResponseFullText(responseId: string): Promise<string>;
  saveResponseBody(responseId: string, path: string): Promise<string>;
  releaseResponse(responseId: string): Promise<boolean>;

  startRun(args: StartRunArgs): Promise<StartRunResponse>;
  stopRun(runId: string): Promise<boolean>;
  getRunProgress(runId: string): Promise<RunProgress>;
  getRunResult(runId: string): Promise<RunResultDto>;
  getActiveRun(): Promise<ActiveRunInfo | null>;
  exportRunReport(runId: string, format: ReportFormat): Promise<ExportPayload>;

  importPostmanText(text: string): Promise<ImportResultDto>;
  importPostmanFile(path: string): Promise<ImportResultDto>;
  importEnvironmentText(text: string): Promise<ImportResultDto>;
  importEnvironmentFile(path: string): Promise<ImportResultDto>;
  importOpenApiText(text: string, grouping?: OpenApiGrouping): Promise<ImportResultDto>;
  importOpenApiFile(path: string, grouping?: OpenApiGrouping): Promise<ImportResultDto>;
  detectImportText(fileName: string, text: string): Promise<DetectedImportInfo>;
  inspectImportFile(path: string): Promise<DetectedImportInfo>;
  importInsomniaText(text: string): Promise<InsomniaImportResultDto>;
  importInsomniaFile(path: string): Promise<InsomniaImportResultDto>;
  importHarText(text: string, options?: Partial<HarImportOptions>): Promise<HarImportResultDto>;
  importHarFile(path: string, options?: Partial<HarImportOptions>): Promise<HarImportResultDto>;
  exportCollection(collectionId: string, includeSecrets: boolean): Promise<ExportPayload>;
  exportEnvironment(environmentId: string, includeSecrets: boolean): Promise<ExportPayload>;
  exportMarkdown(
    collectionId: string,
    options?: Partial<MarkdownExportOptions>,
    folderId?: string | null,
  ): Promise<ExportPayload>;
  writeTextFile(path: string, content: string): Promise<string>;

  getWebDavConfig(): Promise<WebDavConfigDto>;
  saveWebDavConfig(args: SaveWebDavConfigArgs): Promise<WebDavConfigDto>;
  clearWebDavCredentials(): Promise<WebDavConfigDto>;
  getWebDavStatus(): Promise<WebDavStatusDto>;
  testWebDavConnection(args?: TestWebDavConnectionArgs): Promise<WebDavTestResult>;
  syncWebDav(mode?: SyncMode): Promise<SyncOutcome>;
  resolveWebDavConflicts(resolutions: ConflictResolution[]): Promise<SyncOutcome>;

  importCurl(command: string): Promise<CurlImportDto>;
  exportCurl(
    request: Request,
    redactSecrets: boolean,
    collectionId?: string | null,
    environmentId?: string | null,
  ): Promise<string>;
  generateSnippet(args: GenerateSnippetArgs): Promise<string>;

  pickOpenFile(args: FileDialogArgs): Promise<string | null>;
  pickSaveFile(args: FileDialogArgs): Promise<string | null>;
  pickFolder(args?: FileDialogArgs): Promise<string | null>;

  listen<K extends keyof BackendEventMap>(
    event: K,
    handler: (payload: BackendEventMap[K]) => void,
  ): Promise<() => void>;
}

export function createTauriBackend(): Backend {
  return {
    getDataDir: () => invoke("get_data_dir"),
    getWorkspace: () => invoke("get_workspace"),
    getLogs: () => invoke("get_logs"),
    getSettings: () => invoke("get_settings"),
    saveSettings: (settings) => invoke("save_settings", { args: { settings } }),

    getAppPrefs: () => invoke("get_app_prefs"),
    saveAppPrefs: (prefs) => invoke("save_app_prefs", { args: { prefs } }),
    listRecentWorkspaces: () => invoke("list_recent_workspaces"),
    switchWorkspace: (path) => invoke("switch_workspace", { args: { path } }),
    resetDefaultWorkspace: () => invoke("reset_default_workspace"),
    openDataDir: () => invoke("open_data_dir"),

    getCollection: (id) => invoke("get_collection", { args: { id } }),
    createCollection: (name, description = null) =>
      invoke("create_collection", { args: { name, description } }),
    saveCollection: (collection) => invoke("save_collection", { args: { collection } }),
    renameCollection: (id, name) => invoke("rename_collection", { args: { id, name } }),
    deleteCollection: (id) => invoke("delete_collection", { args: { id } }),

    createFolder: (collectionId, parentFolderId, name) =>
      invoke("create_folder", {
        args: { collection_id: collectionId, parent_folder_id: parentFolderId, name },
      }),
    saveFolder: (collectionId, folder) =>
      invoke("save_folder", { args: { collection_id: collectionId, folder } }),
    deleteFolder: (collectionId, folderId) =>
      invoke("delete_folder", { args: { collection_id: collectionId, folder_id: folderId } }),

    createRequest: (args) => invoke("create_request", { args }),
    saveRequest: (collectionId, request) =>
      invoke("save_request", { args: { collection_id: collectionId, request } }),
    deleteRequest: (collectionId, requestId) =>
      invoke("delete_request", {
        args: { collection_id: collectionId, request_id: requestId },
      }),
    duplicateItem: (collectionId, itemId) =>
      invoke("duplicate_item", { args: { collection_id: collectionId, item_id: itemId } }),
    moveItem: (args) => invoke("move_item", { args }),

    createEnvironment: (name) => invoke("create_environment", { args: { name } }),
    saveEnvironment: (environment) => invoke("save_environment", { args: { environment } }),
    deleteEnvironment: (id) => invoke("delete_environment", { args: { id } }),
    setActiveEnvironment: (environmentId) =>
      invoke("set_active_environment", { args: { environment_id: environmentId } }),

    clearHistory: () => invoke("clear_history"),

    listCookies: () => invoke("list_cookies"),
    upsertCookie: (cookie) => invoke("upsert_cookie", { args: { cookie } }),
    deleteCookie: (domain, path, name) =>
      invoke("delete_cookie", { args: { domain, path, name } }),
    clearCookies: (domain = null) => invoke("clear_cookies", { args: { domain } }),

    sendRequest: (args) => invoke("send_request", { args }),
    cancelRequest: (requestSeq, requestId, tabId = null) =>
      invoke("cancel_request", {
        args: { request_seq: requestSeq, request_id: requestId, tab_id: tabId },
      }),
    getResponseFullText: (responseId) =>
      invoke("get_response_full_text", { args: { response_id: responseId } }),
    saveResponseBody: (responseId, path) =>
      invoke("save_response_body", { args: { response_id: responseId, path } }),
    releaseResponse: (responseId) =>
      invoke("release_response", { args: { response_id: responseId } }),

    startRun: (args) => invoke("start_run", { args }),
    stopRun: (runId) => invoke("stop_run", { args: { run_id: runId } }),
    getRunProgress: (runId) => invoke("get_run_progress", { args: { run_id: runId } }),
    getRunResult: (runId) => invoke("get_run_result", { args: { run_id: runId } }),
    getActiveRun: () => invoke("get_active_run"),
    exportRunReport: (runId, format) =>
      invoke("export_run_report", { args: { run_id: runId, format } }),

    importPostmanText: (text) => invoke("import_postman_text", { args: { text } }),
    importPostmanFile: (path) => invoke("import_postman_file", { args: { path } }),
    importEnvironmentText: (text) => invoke("import_environment_text", { args: { text } }),
    importEnvironmentFile: (path) => invoke("import_environment_file", { args: { path } }),
    importOpenApiText: (text, grouping = "tags") =>
      invoke("import_openapi_text", { args: { text, grouping } }),
    importOpenApiFile: (path, grouping = "tags") =>
      invoke("import_openapi_file", { args: { path, grouping } }),
    detectImportText: (fileName, text) =>
      invoke("detect_import_text", { args: { file_name: fileName, text } }),
    inspectImportFile: (path) => invoke("inspect_import_file", { args: { path } }),
    importInsomniaText: (text) => invoke("import_insomnia_text", { args: { text } }),
    importInsomniaFile: (path) => invoke("import_insomnia_file", { args: { path } }),
    importHarText: (text, options = {}) =>
      invoke("import_har_text", { args: { text, options } }),
    importHarFile: (path, options = {}) =>
      invoke("import_har_file", { args: { path, options } }),
    exportCollection: (collectionId, includeSecrets) =>
      invoke("export_collection", {
        args: { collection_id: collectionId, include_secrets: includeSecrets },
      }),
    exportEnvironment: (environmentId, includeSecrets) =>
      invoke("export_environment", {
        args: { environment_id: environmentId, include_secrets: includeSecrets },
      }),
    exportMarkdown: (collectionId, options = {}, folderId = null) =>
      invoke("export_markdown", {
        args: { collection_id: collectionId, folder_id: folderId, options },
      }),
    writeTextFile: (path, content) => invoke("write_text_file", { args: { path, content } }),

    getWebDavConfig: () => invoke("get_webdav_config"),
    saveWebDavConfig: (args) => invoke("save_webdav_config", { args }),
    clearWebDavCredentials: () => invoke("clear_webdav_credentials"),
    getWebDavStatus: () => invoke("get_webdav_status"),
    testWebDavConnection: (args = {}) => invoke("test_webdav_connection", { args }),
    syncWebDav: (mode = "bidirectional") => invoke("sync_webdav", { args: { mode } }),
    resolveWebDavConflicts: (resolutions) =>
      invoke("resolve_webdav_conflicts", { args: { resolutions } }),

    importCurl: (command) => invoke("import_curl", { args: { command } }),
    exportCurl: (request, redactSecrets, collectionId = null, environmentId = null) =>
      invoke("export_curl", {
        args: {
          request,
          redact_secrets: redactSecrets,
          collection_id: collectionId,
          environment_id: environmentId,
        },
      }),
    generateSnippet: (args) => invoke("generate_snippet", { args }),

    pickOpenFile: (args) => invoke("pick_open_file", { args }),
    pickSaveFile: (args) => invoke("pick_save_file", { args }),
    pickFolder: (args = {}) => invoke("pick_folder", { args }),

    listen: (event, handler) =>
      listen(event, (message) => handler(message.payload as BackendEventMap[typeof event])),
  };
}

export const tauriBackend: Backend = createTauriBackend();
