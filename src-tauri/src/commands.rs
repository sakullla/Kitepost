//! Tauri command adapters for the desktop backend.
//!
//! Every command is a thin wrapper over [`crate::service::AppService`]; no
//! business rules live here. Struct-style commands take a single argument
//! named `args` (frontend: `invoke("command_name", { args: { ... } })`) whose
//! fields use the same snake_case JSON field names as the core model.
//!
//! Command surface (see `service.rs` for argument structs):
//!
//! * Workspace: `get_data_dir`, `get_workspace`, `get_logs`
//! * Collections: `list_collections`, `get_collection`, `create_collection`,
//!   `save_collection`, `rename_collection`, `delete_collection`
//! * Folders: `create_folder`, `save_folder`, `delete_folder`
//! * Requests: `create_request`, `save_request`, `delete_request`,
//!   `duplicate_item`, `move_item`
//! * Environments/settings: `list_environments`, `get_environment`,
//!   `create_environment`, `save_environment`, `delete_environment`,
//!   `get_settings`, `save_settings`, `set_active_environment`
//! * History: `list_history`, `clear_history`
//! * Single send: `send_request`, `cancel_request`, `get_current_result`
//! * Batch runs: `start_run`, `stop_run`, `get_run_progress`, `get_run_result`,
//!   `get_active_run`
//! * Import/export: `import_postman_text`, `import_postman_file`,
//!   `import_environment_text`, `import_environment_file`, `export_collection`,
//!   `export_environment`, `write_text_file`, `import_curl`, `export_curl`
//! * File dialogs: `pick_open_file`, `pick_save_file`
//!
//! Events emitted by the service (listen with `@tauri-apps/api/event`):
//! `single_request_started`, `single_request_result`, `run_started`,
//! `request_started`, `assertion_result`, `request_finished`, `run_progress`,
//! `run_finished`.

use kitepost_core::cookies::StoredCookie;
use kitepost_core::error::{KitepostError, Result};
use kitepost_core::model::{Collection, Environment, Folder, HistoryEntry, Request, Settings};
use kitepost_core::runner::RunProgress;
use kitepost_core::webdav::{SyncOutcome, WebDavTestResult};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::service::{
    ActiveRunInfo, AppPreferences, AppService, CancelRequestArgs, ClearCookiesArgs,
    CreateCollectionArgs, CreateEnvironmentArgs, CreateFolderArgs, CreateRequestArgs,
    CurlImportDto, DataDirInfo, DeleteCookieArgs, DeleteFolderArgs, DeleteRequestArgs,
    DetectImportTextArgs, DetectedImportInfoDto, DuplicateItemArgs, ExportCollectionArgs,
    ExportCurlArgs, ExportEnvironmentArgs, ExportMarkdownArgs, ExportPayload, ExportRunReportArgs,
    GenerateSnippetArgs, GetByIdArgs, HarImportResultDto, ImportCurlArgs, ImportHarFileArgs,
    ImportHarTextArgs, ImportOpenApiFileArgs, ImportOpenApiTextArgs, ImportResultDto,
    InsomniaImportResultDto, ItemMutation, LogEntry, MoveItemArgs, PathArgs, RenameCollectionArgs,
    ResolveWebDavConflictsArgs, ResponseIdArgs, RunIdArgs, RunResultDto, SaveAppPrefsArgs,
    SaveCollectionArgs, SaveEnvironmentArgs, SaveFolderArgs, SaveRequestArgs, SaveResponseBodyArgs,
    SaveSettingsArgs, SaveWebDavConfigArgs, SendRequestArgs, SendResponse,
    SetActiveEnvironmentArgs, StartRunArgs, StartRunResponse, SwitchWorkspaceArgs, SyncWebDavArgs,
    TestWebDavConnectionArgs, TextArgs, UpsertCookieArgs, WebDavConfigDto, WebDavStatusDto,
    WorkspaceSnapshot, WriteTextFileArgs,
};

// ---------------------------------------------------------------------------
// Workspace / logs / preferences / multi-workspace
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_data_dir(service: State<'_, AppService>) -> DataDirInfo {
    service.data_dir_info()
}

#[tauri::command]
pub fn get_workspace(service: State<'_, AppService>) -> WorkspaceSnapshot {
    service.workspace_snapshot()
}

#[tauri::command]
pub fn get_logs(service: State<'_, AppService>) -> Vec<LogEntry> {
    service.logs()
}

#[tauri::command]
pub fn get_app_prefs(service: State<'_, AppService>) -> AppPreferences {
    service.app_prefs()
}

#[tauri::command]
pub fn save_app_prefs(
    service: State<'_, AppService>,
    args: SaveAppPrefsArgs,
) -> Result<AppPreferences> {
    service.save_app_prefs(args.prefs)
}

#[tauri::command]
pub fn list_recent_workspaces(service: State<'_, AppService>) -> Vec<String> {
    service.list_recent_workspaces()
}

#[tauri::command]
pub fn switch_workspace(
    service: State<'_, AppService>,
    args: SwitchWorkspaceArgs,
) -> Result<WorkspaceSnapshot> {
    service.switch_workspace(&args.path)
}

#[tauri::command]
pub fn reset_default_workspace(service: State<'_, AppService>) -> Result<WorkspaceSnapshot> {
    service.reset_default_workspace()
}

#[tauri::command]
pub fn open_data_dir(service: State<'_, AppService>) -> Result<String> {
    service.open_data_dir()
}

// ---------------------------------------------------------------------------
// Collections / folders / requests
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_collections(service: State<'_, AppService>) -> Vec<Collection> {
    service.list_collections()
}

#[tauri::command]
pub fn get_collection(service: State<'_, AppService>, args: GetByIdArgs) -> Result<Collection> {
    service.get_collection(args.id)
}

#[tauri::command]
pub fn create_collection(
    service: State<'_, AppService>,
    args: CreateCollectionArgs,
) -> Result<Collection> {
    service.create_collection(args)
}

#[tauri::command]
pub fn save_collection(
    service: State<'_, AppService>,
    args: SaveCollectionArgs,
) -> Result<Collection> {
    service.save_collection(args.collection)
}

#[tauri::command]
pub fn rename_collection(
    service: State<'_, AppService>,
    args: RenameCollectionArgs,
) -> Result<Collection> {
    service.rename_collection(args.id, args.name)
}

#[tauri::command]
pub fn delete_collection(service: State<'_, AppService>, args: GetByIdArgs) -> Result<()> {
    service.delete_collection(args.id)
}

#[tauri::command]
pub fn create_folder(service: State<'_, AppService>, args: CreateFolderArgs) -> Result<Folder> {
    service.create_folder(args)
}

#[tauri::command]
pub fn save_folder(service: State<'_, AppService>, args: SaveFolderArgs) -> Result<Folder> {
    service.save_folder(args)
}

#[tauri::command]
pub fn delete_folder(service: State<'_, AppService>, args: DeleteFolderArgs) -> Result<()> {
    service.delete_folder(args)
}

#[tauri::command]
pub fn create_request(service: State<'_, AppService>, args: CreateRequestArgs) -> Result<Request> {
    service.create_request(args)
}

#[tauri::command]
pub fn save_request(service: State<'_, AppService>, args: SaveRequestArgs) -> Result<Request> {
    service.save_request(args)
}

#[tauri::command]
pub fn delete_request(service: State<'_, AppService>, args: DeleteRequestArgs) -> Result<()> {
    service.delete_request(args)
}

#[tauri::command]
pub fn duplicate_item(
    service: State<'_, AppService>,
    args: DuplicateItemArgs,
) -> Result<ItemMutation> {
    service.duplicate_item(args)
}

#[tauri::command]
pub fn move_item(service: State<'_, AppService>, args: MoveItemArgs) -> Result<Collection> {
    service.move_item(args)
}

// ---------------------------------------------------------------------------
// Environments / settings / history
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_environments(service: State<'_, AppService>) -> Vec<Environment> {
    service.list_environments()
}

#[tauri::command]
pub fn get_environment(service: State<'_, AppService>, args: GetByIdArgs) -> Result<Environment> {
    service.get_environment(args.id)
}

#[tauri::command]
pub fn create_environment(
    service: State<'_, AppService>,
    args: CreateEnvironmentArgs,
) -> Result<Environment> {
    service.create_environment(args)
}

#[tauri::command]
pub fn save_environment(
    service: State<'_, AppService>,
    args: SaveEnvironmentArgs,
) -> Result<Environment> {
    service.save_environment(args.environment)
}

#[tauri::command]
pub fn delete_environment(service: State<'_, AppService>, args: GetByIdArgs) -> Result<()> {
    service.delete_environment(args.id)
}

#[tauri::command]
pub fn get_settings(service: State<'_, AppService>) -> Settings {
    service.settings()
}

#[tauri::command]
pub fn save_settings(service: State<'_, AppService>, args: SaveSettingsArgs) -> Result<Settings> {
    service.save_settings(args.settings)
}

#[tauri::command]
pub fn set_active_environment(
    service: State<'_, AppService>,
    args: SetActiveEnvironmentArgs,
) -> Result<Settings> {
    service.set_active_environment(args.environment_id)
}

#[tauri::command]
pub fn list_history(service: State<'_, AppService>) -> Vec<HistoryEntry> {
    service.list_history()
}

#[tauri::command]
pub fn clear_history(service: State<'_, AppService>) -> Result<usize> {
    service.clear_history()
}

// ---------------------------------------------------------------------------
// Cookies
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_cookies(service: State<'_, AppService>) -> Vec<StoredCookie> {
    service.list_cookies()
}

#[tauri::command]
pub fn upsert_cookie(
    service: State<'_, AppService>,
    args: UpsertCookieArgs,
) -> Result<Vec<StoredCookie>> {
    service.upsert_cookie(args.cookie)
}

#[tauri::command]
pub fn delete_cookie(service: State<'_, AppService>, args: DeleteCookieArgs) -> Result<bool> {
    service.delete_cookie(args)
}

#[tauri::command]
pub fn clear_cookies(service: State<'_, AppService>, args: ClearCookiesArgs) -> Result<usize> {
    service.clear_cookies(args.domain.as_deref())
}

// ---------------------------------------------------------------------------
// Single request send / cancel / response cache
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn send_request(
    service: State<'_, AppService>,
    args: SendRequestArgs,
) -> Result<SendResponse> {
    service.send_request(args).await
}

#[tauri::command]
pub fn cancel_request(service: State<'_, AppService>, args: CancelRequestArgs) -> bool {
    service.cancel_request_in_tab(args.tab_id.as_deref(), args.request_seq, args.request_id)
}

#[tauri::command]
pub fn get_current_result(service: State<'_, AppService>) -> Option<SendResponse> {
    service.current_result()
}

#[tauri::command]
pub fn get_response_full_text(
    service: State<'_, AppService>,
    args: ResponseIdArgs,
) -> Result<String> {
    service.get_response_full_text(args.response_id)
}

#[tauri::command]
pub fn save_response_body(
    service: State<'_, AppService>,
    args: SaveResponseBodyArgs,
) -> Result<String> {
    service.save_response_body(args.response_id, &args.path)
}

#[tauri::command]
pub fn release_response(service: State<'_, AppService>, args: ResponseIdArgs) -> bool {
    service.release_response(args.response_id)
}

// ---------------------------------------------------------------------------
// Batch runs
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn start_run(service: State<'_, AppService>, args: StartRunArgs) -> Result<StartRunResponse> {
    service.start_run(args)
}

#[tauri::command]
pub fn stop_run(service: State<'_, AppService>, args: RunIdArgs) -> Result<bool> {
    service.stop_run(args.run_id)
}

#[tauri::command]
pub fn get_run_progress(service: State<'_, AppService>, args: RunIdArgs) -> Result<RunProgress> {
    service.run_progress(args.run_id)
}

#[tauri::command]
pub fn get_run_result(service: State<'_, AppService>, args: RunIdArgs) -> Result<RunResultDto> {
    service.run_result(args.run_id)
}

#[tauri::command]
pub fn get_active_run(service: State<'_, AppService>) -> Option<ActiveRunInfo> {
    service.active_run()
}

#[tauri::command]
pub fn export_run_report(
    service: State<'_, AppService>,
    args: ExportRunReportArgs,
) -> Result<ExportPayload> {
    service.export_run_report(args)
}

// ---------------------------------------------------------------------------
// Import / export / cURL
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn import_postman_text(
    service: State<'_, AppService>,
    args: TextArgs,
) -> Result<ImportResultDto> {
    service.import_postman_text(&args.text)
}

#[tauri::command]
pub fn import_postman_file(
    service: State<'_, AppService>,
    args: PathArgs,
) -> Result<ImportResultDto> {
    service.import_postman_file(&args.path)
}

#[tauri::command]
pub fn import_environment_text(
    service: State<'_, AppService>,
    args: TextArgs,
) -> Result<ImportResultDto> {
    service.import_environment_text(&args.text)
}

#[tauri::command]
pub fn import_environment_file(
    service: State<'_, AppService>,
    args: PathArgs,
) -> Result<ImportResultDto> {
    service.import_environment_file(&args.path)
}

#[tauri::command]
pub fn export_collection(
    service: State<'_, AppService>,
    args: ExportCollectionArgs,
) -> Result<ExportPayload> {
    service.export_collection(args)
}

#[tauri::command]
pub fn export_environment(
    service: State<'_, AppService>,
    args: ExportEnvironmentArgs,
) -> Result<ExportPayload> {
    service.export_environment(args)
}

#[tauri::command]
pub fn write_text_file(service: State<'_, AppService>, args: WriteTextFileArgs) -> Result<String> {
    service.write_text_file(&args.path, &args.content)
}

#[tauri::command]
pub fn import_openapi_text(
    service: State<'_, AppService>,
    args: ImportOpenApiTextArgs,
) -> Result<ImportResultDto> {
    service.import_openapi_text(args)
}

#[tauri::command]
pub fn import_openapi_file(
    service: State<'_, AppService>,
    args: ImportOpenApiFileArgs,
) -> Result<ImportResultDto> {
    service.import_openapi_file(args)
}

#[tauri::command]
pub fn import_curl(service: State<'_, AppService>, args: ImportCurlArgs) -> Result<CurlImportDto> {
    service.import_curl(&args.command)
}

#[tauri::command]
pub fn export_curl(service: State<'_, AppService>, args: ExportCurlArgs) -> String {
    service.export_curl(args)
}

#[tauri::command]
pub fn generate_snippet(service: State<'_, AppService>, args: GenerateSnippetArgs) -> String {
    service.generate_snippet(args)
}

#[tauri::command]
pub fn detect_import_text(
    service: State<'_, AppService>,
    args: DetectImportTextArgs,
) -> DetectedImportInfoDto {
    service.detect_import_text(&args.file_name, &args.text)
}

#[tauri::command]
pub fn inspect_import_file(
    service: State<'_, AppService>,
    args: PathArgs,
) -> Result<DetectedImportInfoDto> {
    service.inspect_import_file(&args.path)
}

#[tauri::command]
pub fn import_insomnia_text(
    service: State<'_, AppService>,
    args: TextArgs,
) -> Result<InsomniaImportResultDto> {
    service.import_insomnia_text(&args.text)
}

#[tauri::command]
pub fn import_insomnia_file(
    service: State<'_, AppService>,
    args: PathArgs,
) -> Result<InsomniaImportResultDto> {
    service.import_insomnia_file(&args.path)
}

#[tauri::command]
pub fn import_har_text(
    service: State<'_, AppService>,
    args: ImportHarTextArgs,
) -> Result<HarImportResultDto> {
    service.import_har_text(args)
}

#[tauri::command]
pub fn import_har_file(
    service: State<'_, AppService>,
    args: ImportHarFileArgs,
) -> Result<HarImportResultDto> {
    service.import_har_file(args)
}

#[tauri::command]
pub fn export_markdown(
    service: State<'_, AppService>,
    args: ExportMarkdownArgs,
) -> Result<ExportPayload> {
    service.export_markdown(args)
}

// ---------------------------------------------------------------------------
// WebDAV sync
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_webdav_config(service: State<'_, AppService>) -> WebDavConfigDto {
    service.get_webdav_config()
}

#[tauri::command]
pub fn save_webdav_config(
    service: State<'_, AppService>,
    args: SaveWebDavConfigArgs,
) -> Result<WebDavConfigDto> {
    service.save_webdav_config(args)
}

#[tauri::command]
pub fn clear_webdav_credentials(service: State<'_, AppService>) -> Result<WebDavConfigDto> {
    service.clear_webdav_credentials()
}

#[tauri::command]
pub fn get_webdav_status(service: State<'_, AppService>) -> WebDavStatusDto {
    service.get_webdav_status()
}

#[tauri::command]
pub async fn test_webdav_connection(
    service: State<'_, AppService>,
    args: TestWebDavConnectionArgs,
) -> Result<WebDavTestResult> {
    service.test_webdav_connection(args).await
}

#[tauri::command]
pub async fn sync_webdav(
    service: State<'_, AppService>,
    args: SyncWebDavArgs,
) -> Result<SyncOutcome> {
    service.sync_webdav(args).await
}

#[tauri::command]
pub async fn resolve_webdav_conflicts(
    service: State<'_, AppService>,
    args: ResolveWebDavConflictsArgs,
) -> Result<SyncOutcome> {
    service.resolve_webdav_conflicts(args).await
}

// ---------------------------------------------------------------------------
// Native file dialogs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileDialogArgs {
    pub title: Option<String>,
    pub filters: Option<Vec<FileFilter>>,
    pub start_dir: Option<String>,
    pub default_file_name: Option<String>,
}

fn file_path_to_string(path: FilePath) -> Result<String> {
    path.into_path()
        .map(|path| path.display().to_string())
        .map_err(|error| KitepostError::input(format!("所选文件路径无效: {error}")))
}

/// Open the native file picker. Returns the selected path, or `None` when the
/// user cancels.
#[tauri::command]
pub async fn pick_open_file(app: AppHandle, args: FileDialogArgs) -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(title) = args.title {
        builder = builder.set_title(title);
    }
    if let Some(start_dir) = args.start_dir {
        builder = builder.set_directory(start_dir);
    }
    for filter in args.filters.unwrap_or_default() {
        let extensions: Vec<String> = filter.extensions;
        let extension_refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
        builder = builder.add_filter(filter.name, &extension_refs);
    }
    builder.pick_file(move |selected| {
        let _ = tx.send(selected);
    });
    let selected = rx
        .await
        .map_err(|_| KitepostError::internal("文件选择对话框意外关闭"))?;
    match selected {
        Some(path) => file_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

/// Open the native save-file dialog. Returns the selected path, or `None` when
/// the user cancels.
#[tauri::command]
pub async fn pick_save_file(app: AppHandle, args: FileDialogArgs) -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(title) = args.title {
        builder = builder.set_title(title);
    }
    if let Some(start_dir) = args.start_dir {
        builder = builder.set_directory(start_dir);
    }
    if let Some(file_name) = args.default_file_name {
        builder = builder.set_file_name(file_name);
    }
    for filter in args.filters.unwrap_or_default() {
        let extensions: Vec<String> = filter.extensions;
        let extension_refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
        builder = builder.add_filter(filter.name, &extension_refs);
    }
    builder.save_file(move |selected| {
        let _ = tx.send(selected);
    });
    let selected = rx
        .await
        .map_err(|_| KitepostError::internal("文件保存对话框意外关闭"))?;
    match selected {
        Some(path) => file_path_to_string(path).map(Some),
        None => Ok(None),
    }
}

/// Open the native folder picker. Returns the selected directory path, or
/// `None` when the user cancels.
#[tauri::command]
pub async fn pick_folder(app: AppHandle, args: FileDialogArgs) -> Result<Option<String>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut builder = app.dialog().file();
    if let Some(title) = args.title {
        builder = builder.set_title(title);
    }
    if let Some(start_dir) = args.start_dir {
        builder = builder.set_directory(start_dir);
    }
    builder.pick_folder(move |selected| {
        let _ = tx.send(selected);
    });
    let selected = rx
        .await
        .map_err(|_| KitepostError::internal("文件夹选择对话框意外关闭"))?;
    match selected {
        Some(path) => file_path_to_string(path).map(Some),
        None => Ok(None),
    }
}
