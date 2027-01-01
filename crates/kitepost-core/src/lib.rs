//! Kitepost core: shared domain model, local JSON workspace storage, secret
//! redaction, and (filled in by follow-up tasks) request execution, scripting,
//! import/export, batch runs and reports.

pub mod auth;
pub mod cookies;
pub mod curl;
pub mod error;
pub mod http;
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

pub use error::{ErrorKind, KitepostError, Result};
pub use model::*;
pub use redact::{Redactor, REDACTED_PLACEHOLDER};
pub use store::Workspace;
pub use template::{extract_path_param_names, BUILTIN_DYNAMIC_VARIABLES};

/// Crate version surfaced by the CLI skeleton and desktop shell.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
