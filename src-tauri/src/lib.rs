//! Tauri 2 desktop backend for Kitepost (task T6).
//!
//! The backend is a thin shell around [`kitepost_core`]: `service::AppService`
//! owns the local JSON workspace and drives the shared core pipeline (single
//! requests, batch runs, scripting, assertions, imports/exports, cURL), while
//! `commands::*` exposes it to the React frontend as typed Tauri commands and
//! `service` events. No business rules are implemented in this crate.

pub mod commands;
pub mod service;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};
use tauri::{DragDropEvent, Emitter, Manager, WindowEvent};

use crate::service::{
    AppService, EventSink, EVENT_FILE_DRAG_ENTER, EVENT_FILE_DRAG_LEAVE, EVENT_FILE_DROP,
};

/// Event sink that forwards service events to all webviews.
struct TauriEventSink {
    app: tauri::AppHandle,
}

impl EventSink for TauriEventSink {
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.app.emit(event, payload);
    }
}

fn drag_paths_to_strings(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect()
}

/// Map a Tauri window drag-drop event to the frontend event name and JSON
/// payload (`file_drag_enter`, `file_drag_leave`, `file_drop`).
pub(crate) fn drag_drop_event_to_payload(event: &DragDropEvent) -> Option<(&'static str, Value)> {
    match event {
        DragDropEvent::Enter { paths, .. } => Some((
            EVENT_FILE_DRAG_ENTER,
            json!({ "paths": drag_paths_to_strings(paths) }),
        )),
        DragDropEvent::Leave => Some((EVENT_FILE_DRAG_LEAVE, json!({}))),
        DragDropEvent::Drop { paths, .. } => Some((
            EVENT_FILE_DROP,
            json!({ "paths": drag_paths_to_strings(paths) }),
        )),
        DragDropEvent::Over { .. } => None,
        _ => None,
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
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(drag_event) = event {
                if let Some((event_name, payload)) = drag_drop_event_to_payload(drag_event) {
                    let _ = window.app_handle().emit(event_name, payload);
                }
            }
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
            commands::detect_import_text,
            commands::inspect_import_file,
            commands::import_insomnia_text,
            commands::import_insomnia_file,
            commands::import_har_text,
            commands::import_har_file,
            commands::export_markdown,
            commands::get_webdav_config,
            commands::save_webdav_config,
            commands::clear_webdav_credentials,
            commands::get_webdav_status,
            commands::test_webdav_connection,
            commands::sync_webdav,
            commands::resolve_webdav_conflicts,
            commands::pick_open_file,
            commands::pick_save_file,
            commands::pick_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Kitepost desktop application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::PhysicalPosition;

    #[test]
    fn maps_window_drag_drop_events_to_frontend_payloads() {
        let enter = DragDropEvent::Enter {
            paths: vec![PathBuf::from("/tmp/api.yaml")],
            position: PhysicalPosition::new(10.0, 20.0),
        };
        let (event, payload) = drag_drop_event_to_payload(&enter).expect("enter event");
        assert_eq!(event, EVENT_FILE_DRAG_ENTER);
        assert_eq!(payload["paths"], json!(["/tmp/api.yaml"]));

        let over = DragDropEvent::Over {
            position: PhysicalPosition::new(12.0, 22.0),
        };
        assert!(drag_drop_event_to_payload(&over).is_none());

        let leave = DragDropEvent::Leave;
        let (event, payload) = drag_drop_event_to_payload(&leave).expect("leave event");
        assert_eq!(event, EVENT_FILE_DRAG_LEAVE);
        assert_eq!(payload, json!({}));

        let drop = DragDropEvent::Drop {
            paths: vec![
                PathBuf::from("/tmp/insomnia.json"),
                PathBuf::from("/tmp/capture.har"),
            ],
            position: PhysicalPosition::new(15.0, 25.0),
        };
        let (event, payload) = drag_drop_event_to_payload(&drop).expect("drop event");
        assert_eq!(event, EVENT_FILE_DROP);
        assert_eq!(
            payload["paths"],
            json!(["/tmp/insomnia.json", "/tmp/capture.har"])
        );
    }
}
