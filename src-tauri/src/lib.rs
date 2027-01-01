//! Tauri 2 desktop backend for Kitepost (task T6).
//!
//! The backend is a thin shell around [`kitepost_core`]: `service::AppService`
//! owns the local JSON workspace and drives the shared core pipeline (single
//! requests, batch runs, scripting, assertions, imports/exports, cURL), while
//! `commands::*` exposes it to the React frontend as typed Tauri commands and
//! `service` events. No business rules are implemented in this crate.

pub mod commands;
pub mod service;

use std::sync::Arc;

use serde_json::Value;
use tauri::{Emitter, Manager};

use crate::service::{AppService, EventSink};

/// Event sink that forwards service events to all webviews.
struct TauriEventSink {
    app: tauri::AppHandle,
}

impl EventSink for TauriEventSink {
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.app.emit(event, payload);
    }
}

/// Launch the desktop application.
///
/// The workspace root defaults to the OS application-data directory for this
/// app (`<app data dir>/dev.kitepost.app`), which uses the same JSON layout as
/// the CLI's `--workspace <dir>` flag.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir().map_err(|error| {
                std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!("无法确定应用数据目录: {error}"),
                )
            })?;
            let config_dir = app.path().app_config_dir().map_err(|error| {
                std::io::Error::new(
                    std::io::ErrorKind::Other,
                    format!("无法确定应用配置目录: {error}"),
                )
            })?;
            let sink = Arc::new(TauriEventSink {
                app: app.handle().clone(),
            });
            let service = AppService::open_with_config(&data_dir, &config_dir, sink)?;
            app.manage(service);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_data_dir,
            commands::get_workspace,
            commands::get_logs,
            commands::get_app_prefs,
            commands::save_app_prefs,
            commands::list_recent_workspaces,
            commands::switch_workspace,
            commands::reset_default_workspace,
            commands::open_data_dir,
            commands::list_collections,
            commands::get_collection,
            commands::create_collection,
            commands::save_collection,
            commands::rename_collection,
            commands::delete_collection,
            commands::create_folder,
            commands::save_folder,
            commands::delete_folder,
            commands::create_request,
            commands::save_request,
            commands::delete_request,
            commands::duplicate_item,
            commands::move_item,
            commands::list_environments,
            commands::get_environment,
            commands::create_environment,
            commands::save_environment,
            commands::delete_environment,
            commands::get_settings,
            commands::save_settings,
            commands::set_active_environment,
            commands::list_history,
            commands::clear_history,
            commands::list_cookies,
            commands::upsert_cookie,
            commands::delete_cookie,
            commands::clear_cookies,
            commands::send_request,
            commands::cancel_request,
            commands::get_current_result,
            commands::get_response_full_text,
            commands::save_response_body,
            commands::release_response,
            commands::start_run,
            commands::stop_run,
            commands::get_run_progress,
            commands::get_run_result,
            commands::get_active_run,
            commands::export_run_report,
            commands::import_postman_text,
            commands::import_postman_file,
            commands::import_environment_text,
            commands::import_environment_file,
            commands::import_openapi_text,
            commands::import_openapi_file,
            commands::export_collection,
            commands::export_environment,
            commands::write_text_file,
            commands::import_curl,
            commands::export_curl,
            commands::generate_snippet,
            commands::pick_open_file,
            commands::pick_save_file,
            commands::pick_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Kitepost desktop application");
}
