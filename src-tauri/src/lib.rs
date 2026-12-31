//! Minimal Tauri 2 application shell for task T1.
//!
//! Commands, events and service integration with `kitepost-core` are added by
//! task T6; this skeleton keeps the desktop crate buildable from the start.

/// Launch the desktop application.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error while running Kitepost desktop application");
}
