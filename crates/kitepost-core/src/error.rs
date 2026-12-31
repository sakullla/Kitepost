//! Shared error types used by the core, the CLI and the desktop backend.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Broad classification for every error surfaced by Kitepost.
///
/// The CLI and desktop frontend map this classification to stable user-facing
/// messages and exit codes, so modules should prefer adding context rather than
/// inventing ad-hoc error strings only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// Caller supplied data that failed validation (bad input, invalid model).
    Input,
    /// A requested collection, environment, request or file does not exist.
    NotFound,
    /// A name or identity conflicts with an existing workspace item.
    Conflict,
    /// A file on disk cannot be parsed or does not match its expected identity.
    CorruptData,
    /// Filesystem or operating-system failure.
    Io,
    /// Template variables remain unresolved or are invalid.
    MissingVariable,
    /// Template syntax/recursion error.
    Template,
    /// Authentication configuration is invalid.
    Auth,
    /// Script exception, unsupported script API, timeout or memory limit.
    Script,
    /// Generic transport failure while sending a request.
    Http,
    /// Request exceeded its timeout.
    Timeout,
    /// TLS certificate/handshake validation failed.
    Tls,
    /// The caller cancelled an in-flight operation.
    Cancelled,
    /// Feature or imported construct is not supported.
    Unsupported,
    /// Internal invariant failure.
    Internal,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::CorruptData => "corrupt_data",
            Self::Io => "io",
            Self::MissingVariable => "missing_variable",
            Self::Template => "template",
            Self::Auth => "auth",
            Self::Script => "script",
            Self::Http => "http",
            Self::Timeout => "timeout",
            Self::Tls => "tls",
            Self::Cancelled => "cancelled",
            Self::Unsupported => "unsupported",
            Self::Internal => "internal",
        }
    }
}

/// Structured error shared across kitepost-core, CLI reports and Tauri commands.
///
/// Additional contextual fields (`path`, `stage`, `call`) are intentionally
/// optional because they are primarily used for request/script diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Error)]
#[error("{message}")]
pub struct KitepostError {
    pub kind: ErrorKind,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl KitepostError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            path: None,
            stage: None,
            call: None,
            details: None,
        }
    }

    pub fn input(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Input, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Conflict, message)
    }

    pub fn corrupt_data(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::CorruptData, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Io, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unsupported, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, message)
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    pub fn with_stage(mut self, stage: impl Into<String>) -> Self {
        self.stage = Some(stage.into());
        self
    }

    pub fn with_call(mut self, call: impl Into<String>) -> Self {
        self.call = Some(call.into());
        self
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn is_kind(&self, kind: ErrorKind) -> bool {
        self.kind == kind
    }

    /// Returns a clone with all string contexts passed through `redactor`.
    pub fn redacted(self, redactor: &crate::redact::Redactor) -> Self {
        Self {
            kind: self.kind,
            message: redactor.redact(&self.message),
            path: self.path.map(|v| redactor.redact(&v)),
            stage: self.stage.map(|v| redactor.redact(&v)),
            call: self.call.map(|v| redactor.redact(&v)),
            details: self.details.map(|v| redactor.redact_json(&v)),
        }
    }
}

impl From<std::io::Error> for KitepostError {
    fn from(value: std::io::Error) -> Self {
        let kind = match value.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::AlreadyExists => ErrorKind::Conflict,
            std::io::ErrorKind::InvalidInput => ErrorKind::Input,
            _ => ErrorKind::Io,
        };
        Self::new(kind, value.to_string())
    }
}

impl From<serde_json::Error> for KitepostError {
    fn from(value: serde_json::Error) -> Self {
        let kind = if value.is_data() || value.is_syntax() || value.is_eof() {
            ErrorKind::CorruptData
        } else {
            ErrorKind::Io
        };
        Self::new(kind, value.to_string())
    }
}

/// Convenience result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, KitepostError>;
