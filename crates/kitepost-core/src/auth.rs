//! Authentication inheritance and request application.
//!
//! Inheritance walks request → innermost folder → … → outermost folder →
//! collection and stops at the first value that is not [`Auth::Inherit`].
//! [`Auth::None`] is a deliberate "no auth" override: it stops inheritance and
//! ensures no inherited credentials are attached.
//!
//! Templates inside auth fields must be resolved before [`apply_auth`] runs
//! (the HTTP preparation pipeline does this via `template::resolve_request`).

use base64::Engine as _;

use crate::error::{ErrorKind, KitepostError, Result};
use crate::model::{ApiKeyLocation, Auth, Collection, Folder, Param, Request};
use crate::redact::Redactor;

/// Resolve the effective auth configuration for a request.
///
/// `folders` is ordered outermost → innermost (the same order as
/// [`crate::model::FlatRequest::folders`]). The result never contains
/// [`Auth::Inherit`]; a chain that only inherits results in [`Auth::None`].
pub fn resolve_auth(collection: &Collection, folders: &[&Folder], request: &Request) -> Auth {
    if !matches!(request.auth, Auth::Inherit) {
        return request.auth.clone();
    }
    for folder in folders.iter().rev() {
        if !matches!(folder.auth, Auth::Inherit) {
            return folder.auth.clone();
        }
    }
    match &collection.auth {
        Auth::Inherit => Auth::None,
        other => other.clone(),
    }
}

fn set_header(headers: &mut Vec<Param>, name: &str, value: &str) {
    if let Some(existing) = headers
        .iter_mut()
        .find(|param| param.enabled && param.key.eq_ignore_ascii_case(name))
    {
        existing.value = value.to_string();
        existing.secret = true;
        return;
    }
    headers.push(Param {
        key: name.to_string(),
        value: value.to_string(),
        enabled: true,
        secret: true,
    });
}

fn set_query(query: &mut Vec<Param>, key: &str, value: &str) {
    if let Some(existing) = query
        .iter_mut()
        .find(|param| param.enabled && param.key == key)
    {
        existing.value = value.to_string();
        existing.secret = true;
        return;
    }
    query.push(Param {
        key: key.to_string(),
        value: value.to_string(),
        enabled: true,
        secret: true,
    });
}

/// Apply resolved auth values to ordered request headers and query parameters.
///
/// - `Basic` / `Bearer` set (or override in place) the `Authorization` header.
/// - `ApiKey` in `Header` mode sets a header with the configured name.
/// - `ApiKey` in `Query` mode appends/replaces a query parameter.
/// - `None` / `Inherit` add nothing, so explicitly disabling auth never leaks
///   inherited credentials.
/// - Empty bearer tokens and empty API key names are rejected with
///   [`ErrorKind::Auth`].
pub fn apply_auth(auth: &Auth, headers: &mut Vec<Param>, query: &mut Vec<Param>) -> Result<()> {
    match auth {
        Auth::Inherit | Auth::None => Ok(()),
        Auth::Basic { username, password } => {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
            set_header(headers, "Authorization", &format!("Basic {encoded}"));
            Ok(())
        }
        Auth::Bearer { token } => {
            let token = token.trim();
            if token.is_empty() {
                return Err(KitepostError::new(ErrorKind::Auth, "Bearer Token 不能为空"));
            }
            set_header(headers, "Authorization", &format!("Bearer {token}"));
            Ok(())
        }
        Auth::ApiKey {
            location,
            key,
            value,
        } => {
            let key = key.trim();
            if key.is_empty() {
                return Err(KitepostError::new(ErrorKind::Auth, "API Key 名称不能为空"));
            }
            match location {
                ApiKeyLocation::Header => set_header(headers, key, value),
                ApiKeyLocation::Query => set_query(query, key, value),
            }
            Ok(())
        }
    }
}

/// Register credential literals contained in an auth configuration with the
/// shared redactor (used for logs/history/export safety).
pub fn register_auth_secrets(auth: &Auth, redactor: &mut Redactor) {
    match auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { password, .. } => {
            redactor.register_value(password);
        }
        Auth::Bearer { token } => {
            redactor.register_value(token);
        }
        Auth::ApiKey { value, .. } => {
            redactor.register_value(value);
        }
    }
}
