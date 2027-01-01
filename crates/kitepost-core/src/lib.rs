//! Kitepost core: shared domain model, local JSON workspace storage, secret
//! redaction, and (filled in by follow-up tasks) request execution, scripting,
//! import/export, batch runs and reports.

pub mod auth;
pub mod cookies;
pub mod curl;
pub mod error;
pub mod export_markdown;
pub mod http;
pub mod import_detect;
pub mod import_har;
pub mod import_insomnia;
pub mod import_openapi;
pub mod import_postman;
pub mod model;
pub mod redact;
pub mod report;
pub mod runner;
pub mod script;
pub mod snippets;
pub mod store;
pub mod template;
pub mod webdav;

pub use error::{ErrorKind, KitepostError, Result};
pub use export_markdown::{
    export_collection_markdown, export_folder_markdown, MarkdownExportOptions,
};
pub use import_detect::{
    detect_import_format, inspect_import_file, inspect_import_text, DetectedImportFormat,
    DetectedImportInfo,
};
pub use import_har::{
    import_har_file, import_har_file_into_workspace, import_har_into_workspace, import_har_text,
    HarImportOptions, ImportedHar,
};
pub use import_insomnia::{
    import_insomnia_file, import_insomnia_file_into_workspace, import_insomnia_into_workspace,
    import_insomnia_text, ImportedInsomnia,
};
pub use model::*;
pub use redact::{Redactor, REDACTED_PLACEHOLDER};
pub use store::Workspace;
pub use template::{extract_path_param_names, BUILTIN_DYNAMIC_VARIABLES};
pub use webdav::{
    resolve_webdav_conflicts, sync_webdav, test_webdav_connection, ConflictResolution,
    ConflictResolutionChoice, E2eeEnvelope, SyncBaselineState, SyncConflict, SyncConflictKind,
    SyncEntityKind, SyncMode, SyncOutcome, SyncStatus, WebDavConfig, WebDavCredentials,
    WebDavTestResult, WebDavTransportOptions,
};

/// Crate version surfaced by the CLI skeleton and desktop shell.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
