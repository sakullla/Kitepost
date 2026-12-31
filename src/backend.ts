// Frontend facade over the Tauri IPC surface implemented in
// src-tauri/src/commands.rs. Components only depend on the `Backend`
// interface so tests can substitute an in-memory implementation.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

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
  ImportResultDto,
  ItemMutation,
  MoveItemArgs,
  Request,
  RunProgress,
  RunResultDto,
  SendRequestArgs,
  SendResponse,
  StartRunArgs,
  StartRunResponse,
  WorkspaceSnapshot,
} from "./types";

export interface Backend {
  getDataDir(): Promise<DataDirInfo>;
  getWorkspace(): Promise<WorkspaceSnapshot>;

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
  setActiveEnvironment(environmentId: string | null): Promise<WorkspaceSnapshot["settings"]>;

  clearHistory(): Promise<number>;

  sendRequest(args: SendRequestArgs): Promise<SendResponse>;
  cancelRequest(requestSeq: number, requestId: string): Promise<boolean>;

  startRun(args: StartRunArgs): Promise<StartRunResponse>;
  stopRun(runId: string): Promise<boolean>;
  getRunProgress(runId: string): Promise<RunProgress>;
  getRunResult(runId: string): Promise<RunResultDto>;

  importPostmanText(text: string): Promise<ImportResultDto>;
  importPostmanFile(path: string): Promise<ImportResultDto>;
  importEnvironmentText(text: string): Promise<ImportResultDto>;
  importEnvironmentFile(path: string): Promise<ImportResultDto>;
  exportCollection(collectionId: string, includeSecrets: boolean): Promise<ExportPayload>;
  exportEnvironment(environmentId: string, includeSecrets: boolean): Promise<ExportPayload>;
  writeTextFile(path: string, content: string): Promise<string>;

  importCurl(command: string): Promise<CurlImportDto>;
  exportCurl(request: Request, redactSecrets: boolean): Promise<string>;

  pickOpenFile(args: FileDialogArgs): Promise<string | null>;
  pickSaveFile(args: FileDialogArgs): Promise<string | null>;

  listen<K extends keyof BackendEventMap>(
    event: K,
    handler: (payload: BackendEventMap[K]) => void,
  ): Promise<() => void>;
}

export function createTauriBackend(): Backend {
  return {
    getDataDir: () => invoke("get_data_dir"),
    getWorkspace: () => invoke("get_workspace"),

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

    sendRequest: (args) => invoke("send_request", { args }),
    cancelRequest: (requestSeq, requestId) =>
      invoke("cancel_request", {
        args: { request_seq: requestSeq, request_id: requestId },
      }),

    startRun: (args) => invoke("start_run", { args }),
    stopRun: (runId) => invoke("stop_run", { args: { run_id: runId } }),
    getRunProgress: (runId) => invoke("get_run_progress", { args: { run_id: runId } }),
    getRunResult: (runId) => invoke("get_run_result", { args: { run_id: runId } }),

    importPostmanText: (text) => invoke("import_postman_text", { args: { text } }),
    importPostmanFile: (path) => invoke("import_postman_file", { args: { path } }),
    importEnvironmentText: (text) => invoke("import_environment_text", { args: { text } }),
    importEnvironmentFile: (path) => invoke("import_environment_file", { args: { path } }),
    exportCollection: (collectionId, includeSecrets) =>
      invoke("export_collection", {
        args: { collection_id: collectionId, include_secrets: includeSecrets },
      }),
    exportEnvironment: (environmentId, includeSecrets) =>
      invoke("export_environment", {
        args: { environment_id: environmentId, include_secrets: includeSecrets },
      }),
    writeTextFile: (path, content) => invoke("write_text_file", { args: { path, content } }),

    importCurl: (command) => invoke("import_curl", { args: { command } }),
    exportCurl: (request, redactSecrets) =>
      invoke("export_curl", { args: { request, redact_secrets: redactSecrets } }),

    pickOpenFile: (args) => invoke("pick_open_file", { args }),
    pickSaveFile: (args) => invoke("pick_save_file", { args }),

    listen: (event, handler) =>
      listen(event, (message) => handler(message.payload as BackendEventMap[typeof event])),
  };
}

export const tauriBackend: Backend = createTauriBackend();
