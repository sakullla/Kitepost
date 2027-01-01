//! Variable template resolution (`{{name}}`) with recursion and cycle
//! detection.
//!
//! Resolution supports the full request model surface: URL, query parameters,
//! request headers, request body (raw / urlencoded / multipart) and the
//! effective authentication fields. Variables are resolved recursively
//! (`a = "{{b}}"`), cycles and excessive nesting are reported as template
//! errors, and missing variables are collected together with their field
//! location so callers can block the send and show every problem at once.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ErrorKind, KitepostError, Result};
use crate::model::{
    Auth, Collection, Environment, Folder, FormPart, Param, Request, RequestBody, Variable,
};
use crate::redact::PATH_SEGMENT_ENCODE_SET;

/// Built-in dynamic variable names evaluated on demand when not shadowed by a
/// user-defined variable in scope.
pub const BUILTIN_DYNAMIC_VARIABLES: &[&str] = &[
    "$uuid",
    "$guid",
    "$timestamp",
    "$timestampMs",
    "$isoTimestamp",
    "$randomInt",
    "$randomString",
    "$randomEmail",
    "$randomBoolean",
];

/// Returns true when `name` is one of the 9 built-in dynamic variables.
pub fn is_builtin_dynamic_variable(name: &str) -> bool {
    BUILTIN_DYNAMIC_VARIABLES.contains(&name)
}

fn format_utc_rfc3339(now: SystemTime) -> String {
    let dur = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs() as i64;
    let millis = dur.subsec_millis();
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Evaluate a built-in dynamic variable (`$uuid`, `$guid`, `$timestamp`,
/// `$timestampMs`, `$isoTimestamp`, `$randomInt`, `$randomString`,
/// `$randomEmail`, `$randomBoolean`). Returns `None` for unknown names.
pub fn resolve_dynamic_variable(name: &str) -> Option<String> {
    match name {
        "$uuid" | "$guid" => Some(Uuid::new_v4().to_string()),
        "$timestamp" => {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            Some(secs.to_string())
        }
        "$timestampMs" => {
            let millis = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            Some(millis.to_string())
        }
        "$isoTimestamp" => Some(format_utc_rfc3339(SystemTime::now())),
        "$randomInt" => {
            let bytes = Uuid::new_v4().into_bytes();
            let raw = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Some((raw % 1001).to_string())
        }
        "$randomString" => {
            const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
            let bytes = Uuid::new_v4().into_bytes();
            let mut out = String::with_capacity(16);
            for b in bytes {
                out.push(ALNUM[(b as usize) % ALNUM.len()] as char);
            }
            Some(out)
        }
        "$randomEmail" => {
            const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
            let bytes = Uuid::new_v4().into_bytes();
            let mut local = String::with_capacity(8);
            for &b in &bytes[..8] {
                local.push(LOWER[(b as usize) % LOWER.len()] as char);
            }
            Some(format!("user_{local}@example.com"))
        }
        "$randomBoolean" => {
            let b = Uuid::new_v4().into_bytes()[0];
            Some(if b & 1 == 1 { "true" } else { "false" }.to_string())
        }
        _ => None,
    }
}

/// Maximum nesting depth allowed while recursively expanding variable values.
pub const MAX_TEMPLATE_DEPTH: usize = 32;

/// Read-only variable lookup used while expanding `{{name}}` placeholders.
pub trait VariableLookup {
    fn lookup(&self, name: &str) -> Option<String>;
}

impl<F> VariableLookup for F
where
    F: Fn(&str) -> Option<String>,
{
    fn lookup(&self, name: &str) -> Option<String> {
        self(name)
    }
}

fn collect_enabled(variables: &[Variable]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for variable in variables {
        if variable.enabled && !variable.key.is_empty() {
            map.insert(variable.key.clone(), variable.value.clone());
        }
    }
    map
}

/// Layered variable scope with precedence:
/// local → environment → inner folders … outer folders → collection.
///
/// Disabled variables are ignored. Later duplicate definitions inside the
/// same layer overwrite earlier ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariableScope {
    local: BTreeMap<String, String>,
    environment: BTreeMap<String, String>,
    /// Folder layers ordered innermost first (highest folder priority first).
    folders: Vec<BTreeMap<String, String>>,
    collection: BTreeMap<String, String>,
}

impl VariableScope {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a scope whose environment layer is populated from `variables`.
    pub fn from_variables(variables: &[Variable]) -> Self {
        let mut scope = Self::new();
        scope.environment = collect_enabled(variables);
        scope
    }

    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let mut scope = Self::new();
        for (key, value) in pairs {
            scope.set_environment(key, value);
        }
        scope
    }

    // ----- mutable layer accessors (for scripts / runners) -----

    pub fn set_local(&mut self, key: impl Into<String>, value: impl Into<String>) -> &mut Self {
        self.local.insert(key.into(), value.into());
        self
    }

    pub fn unset_local(&mut self, key: &str) -> Option<String> {
        self.local.remove(key)
    }

    pub fn set_environment(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> &mut Self {
        self.environment.insert(key.into(), value.into());
        self
    }

    pub fn unset_environment(&mut self, key: &str) -> Option<String> {
        self.environment.remove(key)
    }

    pub fn local_get(&self, key: &str) -> Option<&str> {
        self.local.get(key).map(String::as_str)
    }

    pub fn environment_get(&self, key: &str) -> Option<&str> {
        self.environment.get(key).map(String::as_str)
    }

    pub fn collection_get(&self, key: &str) -> Option<&str> {
        self.collection.get(key).map(String::as_str)
    }

    pub fn local_variables(&self) -> &BTreeMap<String, String> {
        &self.local
    }

    pub fn environment_variables(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    // ----- consuming builders -----

    pub fn with_local(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.set_local(key, value);
        self
    }

    pub fn with_local_map(mut self, map: BTreeMap<String, String>) -> Self {
        self.local = map;
        self
    }

    pub fn with_environment(mut self, environment: &Environment) -> Self {
        self.environment = collect_enabled(&environment.variables);
        self
    }

    pub fn with_environment_variables(mut self, variables: &[Variable]) -> Self {
        self.environment = collect_enabled(variables);
        self
    }

    pub fn with_collection(mut self, collection: &Collection) -> Self {
        self.collection = collect_enabled(&collection.variables);
        self
    }

    /// Populate the collection and folder layers from a collection and its
    /// folder chain (`folders` is ordered outermost → innermost, matching
    /// [`crate::model::FlatRequest::folders`]).
    pub fn with_collection_context(mut self, collection: &Collection, folders: &[&Folder]) -> Self {
        self.collection = collect_enabled(&collection.variables);
        self.folders = folders
            .iter()
            .rev()
            .map(|folder| collect_enabled(&folder.variables))
            .collect();
        self
    }

    /// Look up a variable using the layered precedence order.
    pub fn get(&self, key: &str) -> Option<&str> {
        if let Some(value) = self.local.get(key) {
            return Some(value.as_str());
        }
        if let Some(value) = self.environment.get(key) {
            return Some(value.as_str());
        }
        for layer in &self.folders {
            if let Some(value) = layer.get(key) {
                return Some(value.as_str());
            }
        }
        self.collection.get(key).map(String::as_str)
    }
}

impl VariableLookup for VariableScope {
    fn lookup(&self, name: &str) -> Option<String> {
        self.get(name).map(str::to_owned)
    }
}

/// Where an unresolved variable was referenced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableLocation {
    Url,
    PathParam,
    Query,
    Header,
    Body,
    Auth,
}

impl VariableLocation {
    /// Stable machine-readable code (also used in serialized error details).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::PathParam => "path_param",
            Self::Query => "query",
            Self::Header => "header",
            Self::Body => "body",
            Self::Auth => "auth",
        }
    }

    /// Human-readable Chinese label used in error messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Url => "URL",
            Self::PathParam => "路径参数",
            Self::Query => "查询参数",
            Self::Header => "请求头",
            Self::Body => "请求体",
            Self::Auth => "鉴权",
        }
    }
}

impl fmt::Display for VariableLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// One unresolved variable occurrence, including its field location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingVariable {
    pub name: String,
    pub location: VariableLocation,
    /// Field path inside the request, e.g. `url`, `query[0].value`,
    /// `headers[1].key`, `body.text`, `auth.bearer.token`.
    pub field: String,
}

impl fmt::Display for MissingVariable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}（{}: {}）",
            self.name,
            self.location.label(),
            self.field
        )
    }
}

/// Failure while expanding a single template string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateFailure {
    /// One or more variables could not be found.
    Missing(Vec<String>),
    /// Variable expansion forms a cycle, e.g. `a -> b -> a`.
    Cycle(Vec<String>),
    /// Recursive expansion exceeded [`MAX_TEMPLATE_DEPTH`].
    DepthExceeded { variable: String, limit: usize },
}

impl fmt::Display for TemplateFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(names) => write!(f, "缺少必需变量: {}", names.join(", ")),
            Self::Cycle(chain) => write!(f, "变量循环引用: {}", chain.join(" -> ")),
            Self::DepthExceeded { variable, limit } => {
                write!(f, "变量递归层级超过上限 {limit}: {variable}")
            }
        }
    }
}

impl std::error::Error for TemplateFailure {}

impl TemplateFailure {
    /// Convert to the shared structured error type.
    pub fn into_error(self, field: Option<&str>) -> KitepostError {
        match self {
            Self::Missing(names) => {
                let message = format!("缺少必需变量: {}", names.join(", "));
                let details = match field {
                    Some(field) => serde_json::json!({ "missing_names": names, "field": field }),
                    None => serde_json::json!({ "missing_names": names }),
                };
                KitepostError::new(ErrorKind::MissingVariable, message).with_details(details)
            }
            Self::Cycle(chain) => {
                let message = format!("变量循环引用: {}", chain.join(" -> "));
                let details = match field {
                    Some(field) => serde_json::json!({ "cycle": chain, "field": field }),
                    None => serde_json::json!({ "cycle": chain }),
                };
                let mut error =
                    KitepostError::new(ErrorKind::Template, message).with_details(details);
                if let Some(field) = field {
                    error = error.with_path(field.to_string());
                }
                error
            }
            Self::DepthExceeded { variable, limit } => {
                let message = format!("变量递归层级超过上限 {limit}: {variable}");
                let details = match field {
                    Some(field) => {
                        serde_json::json!({ "variable": variable, "limit": limit, "field": field })
                    }
                    None => serde_json::json!({ "variable": variable, "limit": limit }),
                };
                let mut error =
                    KitepostError::new(ErrorKind::Template, message).with_details(details);
                if let Some(field) = field {
                    error = error.with_path(field.to_string());
                }
                error
            }
        }
    }
}

fn resolve_inner<L: VariableLookup + ?Sized>(
    input: &str,
    lookup: &L,
    stack: &mut Vec<String>,
    missing: &mut Vec<String>,
    mut secret_tracker: Option<(&BTreeSet<String>, &mut Vec<String>)>,
) -> std::result::Result<String, TemplateFailure> {
    let mut out = String::with_capacity(input.len());
    let mut index = 0usize;
    while index < input.len() {
        let rest = &input[index..];
        if rest.starts_with("{{") {
            if let Some(rel_end) = rest[2..].find("}}") {
                let close = index + 2 + rel_end;
                let raw_name = &input[index + 2..close];
                let name = raw_name.trim();
                if !name.is_empty() {
                    if let Some(value) = lookup.lookup(name) {
                        if let Some(position) = stack.iter().position(|entry| entry == name) {
                            let mut chain = stack[position..].to_vec();
                            chain.push(name.to_string());
                            return Err(TemplateFailure::Cycle(chain));
                        }
                        if stack.len() >= MAX_TEMPLATE_DEPTH {
                            return Err(TemplateFailure::DepthExceeded {
                                variable: name.to_string(),
                                limit: MAX_TEMPLATE_DEPTH,
                            });
                        }
                        stack.push(name.to_string());
                        let resolved = resolve_inner(
                            &value,
                            lookup,
                            stack,
                            missing,
                            secret_tracker.as_mut().map(|(s, c)| (*s, &mut **c)),
                        )?;
                        stack.pop();
                        if let Some((secret_names, collected)) = secret_tracker.as_mut() {
                            if secret_names.contains(name) && !resolved.is_empty() {
                                collected.push(resolved.clone());
                            }
                        }
                        out.push_str(&resolved);
                    } else if let Some(dynamic_value) = resolve_dynamic_variable(name) {
                        out.push_str(&dynamic_value);
                    } else {
                        if !missing.iter().any(|existing| existing == name) {
                            missing.push(name.to_string());
                        }
                        out.push_str(&input[index..close + 2]);
                    }
                    index = close + 2;
                    continue;
                }
            }
        }
        let ch = rest.chars().next().expect("index is on a char boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    Ok(out)
}

/// Expand all `{{name}}` placeholders in `input` recursively.
///
/// Missing variables are returned as [`TemplateFailure::Missing`] (and the
/// placeholder stays in place). Cycles are detected via the active expansion
/// stack and reported as [`TemplateFailure::Cycle`].
pub fn resolve_str<L: VariableLookup + ?Sized>(
    input: &str,
    lookup: &L,
) -> std::result::Result<String, TemplateFailure> {
    let mut stack = Vec::new();
    let mut missing = Vec::new();
    let resolved = resolve_inner(input, lookup, &mut stack, &mut missing, None)?;
    if missing.is_empty() {
        Ok(resolved)
    } else {
        Err(TemplateFailure::Missing(missing))
    }
}

/// Build the structured `missing_variable` error listing every occurrence.
pub fn missing_variable_error(missing: &[MissingVariable]) -> KitepostError {
    let listed = missing
        .iter()
        .map(|item| item.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    KitepostError::new(
        ErrorKind::MissingVariable,
        format!("缺少必需变量: {listed}"),
    )
    .with_details(serde_json::json!({ "missing": missing }))
}

/// Extract structured missing-variable records from an error created by this
/// module. Returns an empty vector for other errors.
pub fn missing_variables_from_error(error: &KitepostError) -> Vec<MissingVariable> {
    if error.kind != ErrorKind::MissingVariable {
        return Vec::new();
    }
    error
        .details
        .as_ref()
        .and_then(|details| details.get("missing"))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

struct RequestResolver<'a> {
    scope: &'a VariableScope,
    missing: Vec<MissingVariable>,
    secret_names: Option<&'a BTreeSet<String>>,
    resolved_secrets: Vec<String>,
}

impl RequestResolver<'_> {
    fn field(
        &mut self,
        input: &str,
        location: VariableLocation,
        field: impl Into<String>,
    ) -> Result<String> {
        let field = field.into();
        let mut stack = Vec::new();
        let mut names = Vec::new();
        let tracker = self
            .secret_names
            .map(|secret_names| (secret_names, &mut self.resolved_secrets));
        let resolved = resolve_inner(input, self.scope, &mut stack, &mut names, tracker)
            .map_err(|failure| failure.into_error(Some(&field)))?;
        for name in names {
            self.missing.push(MissingVariable {
                name,
                location,
                field: field.clone(),
            });
        }
        Ok(resolved)
    }

    fn param(
        &mut self,
        param: &mut Param,
        location: VariableLocation,
        prefix: &str,
        index: usize,
    ) -> Result<()> {
        if !param.enabled {
            return Ok(());
        }
        let key_field = format!("{prefix}[{index}].key");
        let value_field = format!("{prefix}[{index}].value");
        let key = self.field(&param.key, location, key_field)?;
        let value = self.field(&param.value, location, value_field)?;
        param.key = key;
        param.value = value;
        Ok(())
    }
}

/// Resolve every template in a request against `scope`, using
/// `effective_auth` (from [`crate::auth::resolve_auth`]) for authentication
/// fields. The returned request has its `auth` set to the resolved effective
/// auth.
///
/// Disabled parameters/headers/body parts are not resolved and therefore never
/// block the send. All unresolved occurrences are collected before failing.
pub fn resolve_request(
    request: &Request,
    effective_auth: &Auth,
    scope: &VariableScope,
) -> Result<Request> {
    resolve_request_inner(request, effective_auth, scope, None).map(|(resolved, _)| resolved)
}

/// Single-pass request template resolution that additionally collects the
/// exact resolved values of every variable whose name is in `secret_names`
/// (including secret variables whose templates contain built-in dynamic
/// variables such as `{{$uuid}}`).
pub fn resolve_request_with_secrets(
    request: &Request,
    effective_auth: &Auth,
    scope: &VariableScope,
    secret_names: &BTreeSet<String>,
) -> Result<(Request, Vec<String>)> {
    resolve_request_inner(request, effective_auth, scope, Some(secret_names))
}

fn resolve_request_inner(
    request: &Request,
    effective_auth: &Auth,
    scope: &VariableScope,
    secret_names: Option<&BTreeSet<String>>,
) -> Result<(Request, Vec<String>)> {
    let mut resolver = RequestResolver {
        scope,
        missing: Vec::new(),
        secret_names,
        resolved_secrets: Vec::new(),
    };

    let url = resolver.field(&request.url, VariableLocation::Url, "url")?;

    let mut path_params = request.path_params.clone();
    for (index, param) in path_params.iter_mut().enumerate() {
        resolver.param(param, VariableLocation::PathParam, "path_params", index)?;
    }

    let mut query = request.query.clone();
    for (index, param) in query.iter_mut().enumerate() {
        resolver.param(param, VariableLocation::Query, "query", index)?;
    }

    let mut headers = request.headers.clone();
    for (index, param) in headers.iter_mut().enumerate() {
        resolver.param(param, VariableLocation::Header, "headers", index)?;
    }

    let body = match &request.body {
        RequestBody::None => RequestBody::None,
        RequestBody::Raw { content_type, text } => RequestBody::Raw {
            content_type: resolver.field(
                content_type,
                VariableLocation::Body,
                "body.content_type",
            )?,
            text: resolver.field(text, VariableLocation::Body, "body.text")?,
        },
        RequestBody::UrlEncoded { params } => {
            let mut resolved = params.clone();
            for (index, param) in resolved.iter_mut().enumerate() {
                resolver.param(param, VariableLocation::Body, "body.url_encoded", index)?;
            }
            RequestBody::UrlEncoded { params: resolved }
        }
        RequestBody::Multipart { parts } => {
            let mut resolved = parts.clone();
            for (index, part) in resolved.iter_mut().enumerate() {
                if !part.is_enabled() {
                    continue;
                }
                let prefix = format!("body.multipart[{index}]");
                match part {
                    FormPart::Field { key, value, .. } => {
                        *key =
                            resolver.field(key, VariableLocation::Body, format!("{prefix}.key"))?;
                        *value = resolver.field(
                            value,
                            VariableLocation::Body,
                            format!("{prefix}.value"),
                        )?;
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        *key =
                            resolver.field(key, VariableLocation::Body, format!("{prefix}.key"))?;
                        *path = resolver.field(
                            path,
                            VariableLocation::Body,
                            format!("{prefix}.path"),
                        )?;
                        if let Some(value) = content_type {
                            *value = resolver.field(
                                value,
                                VariableLocation::Body,
                                format!("{prefix}.content_type"),
                            )?;
                        }
                    }
                }
            }
            RequestBody::Multipart { parts: resolved }
        }
        RequestBody::Binary { path, content_type } => RequestBody::Binary {
            path: resolver.field(path, VariableLocation::Body, "body.path")?,
            content_type: match content_type {
                Some(ct) => {
                    Some(resolver.field(ct, VariableLocation::Body, "body.content_type")?)
                }
                None => None,
            },
        },
    };

    let mut auth = effective_auth.clone();
    match &mut auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { username, password } => {
            let resolved_username =
                resolver.field(username, VariableLocation::Auth, "auth.basic.username")?;
            let resolved_password =
                resolver.field(password, VariableLocation::Auth, "auth.basic.password")?;
            *username = resolved_username;
            *password = resolved_password;
        }
        Auth::Bearer { token } => {
            let resolved_token =
                resolver.field(token, VariableLocation::Auth, "auth.bearer.token")?;
            *token = resolved_token;
        }
        Auth::ApiKey { key, value, .. } => {
            let resolved_key = resolver.field(key, VariableLocation::Auth, "auth.api_key.key")?;
            let resolved_value =
                resolver.field(value, VariableLocation::Auth, "auth.api_key.value")?;
            *key = resolved_key;
            *value = resolved_value;
        }
    }

    if !resolver.missing.is_empty() {
        return Err(missing_variable_error(&resolver.missing));
    }

    Ok((
        Request {
            id: request.id,
            name: request.name.clone(),
            description: request.description.clone(),
            method: request.method,
            url,
            path_params,
            query,
            headers,
            body,
            auth,
            scripts: request.scripts.clone(),
            timeout_ms: request.timeout_ms,
            http_options: request.http_options.clone(),
        },
        resolver.resolved_secrets,
    ))
}

// ---------------------------------------------------------------------------
// URL path parameter (`:name`) extraction & substitution
// ---------------------------------------------------------------------------

fn skip_template_span(input: &str, index: usize) -> Option<usize> {
    if input[index..].starts_with("{{") {
        if let Some(rel_end) = input[index + 2..].find("}}") {
            return Some(index + 2 + rel_end + 2);
        }
    }
    None
}

fn find_path_range(url: &str) -> Option<Range<usize>> {
    // 1. Stop before query `?` or fragment `#` outside `{{...}}`.
    let mut path_end = url.len();
    let mut i = 0usize;
    while i < url.len() {
        if let Some(next) = skip_template_span(url, i) {
            i = next;
            continue;
        }
        let ch = url[i..].chars().next().expect("valid char boundary");
        if ch == '?' || ch == '#' {
            path_end = i;
            break;
        }
        i += ch.len_utf8();
    }

    let prefix = &url[..path_end];

    // 2. Locate `://` before any `/` (outside `{{...}}`).
    let mut scheme_sep: Option<usize> = None;
    let mut first_slash: Option<usize> = None;
    let mut j = 0usize;
    while j < prefix.len() {
        if let Some(next) = skip_template_span(prefix, j) {
            j = next;
            continue;
        }
        if prefix[j..].starts_with("://") {
            scheme_sep = Some(j);
            break;
        }
        let ch = prefix[j..].chars().next().expect("valid char boundary");
        if ch == '/' {
            first_slash = Some(j);
            break;
        }
        j += ch.len_utf8();
    }

    if let Some(sep) = scheme_sep {
        let mut k = sep + 3;
        while k < prefix.len() {
            if let Some(next) = skip_template_span(prefix, k) {
                k = next;
                continue;
            }
            let ch = prefix[k..].chars().next().expect("valid char boundary");
            if ch == '/' {
                return Some(k..path_end);
            }
            k += ch.len_utf8();
        }
        None
    } else {
        first_slash.map(|start| start..path_end)
    }
}

fn split_path_segments_outside_templates(path: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut seg_start = 0usize;
    let mut i = 0usize;
    while i < path.len() {
        if let Some(next) = skip_template_span(path, i) {
            i = next;
            continue;
        }
        let ch = path[i..].chars().next().expect("valid char boundary");
        if ch == '/' {
            segments.push(&path[seg_start..i]);
            seg_start = i + 1;
        }
        i += ch.len_utf8();
    }
    segments.push(&path[seg_start..]);
    segments
}

fn is_valid_path_param_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Extract `:name` path parameter names from the path portion of `url`,
/// preserving first-appearance order and deduplicating repeats.
///
/// Strictly excludes schemes (`https://`), ports (`:8080`), userinfo
/// (`user:pass@`), query strings (`?a=:b`), fragments (`#c:d`), custom colon
/// suffixes (`/v1/items:batchGet`) and anything inside `{{...}}` templates.
pub fn extract_path_param_names(url: &str) -> Vec<String> {
    let Some(range) = find_path_range(url) else {
        return Vec::new();
    };
    let path = &url[range];
    let mut names = Vec::new();
    for segment in split_path_segments_outside_templates(path) {
        if let Some(name) = segment.strip_prefix(':') {
            if is_valid_path_param_name(name) && !names.iter().any(|existing| existing == name) {
                names.push(name.to_string());
            }
        }
    }
    names
}

/// Strictly substitute `:name` path parameters in `url` using enabled
/// `path_params` entries, percent-encoding each value for a URL path segment.
///
/// Returns [`ErrorKind::Input`] when any `:name` placeholder in the URL path
/// is missing, disabled or empty.
pub fn substitute_path_params(url: &str, path_params: &[Param]) -> Result<String> {
    let Some(range) = find_path_range(url) else {
        return Ok(url.to_string());
    };
    let mut values = BTreeMap::<&str, &str>::new();
    for param in path_params {
        if param.enabled && !param.key.is_empty() {
            values.insert(param.key.as_str(), param.value.as_str());
        }
    }
    let path = &url[range.clone()];
    let segments = split_path_segments_outside_templates(path);
    let mut rebuilt = Vec::with_capacity(segments.len());
    for segment in segments {
        if let Some(name) = segment.strip_prefix(':') {
            if is_valid_path_param_name(name) {
                match values.get(name).copied() {
                    Some(val) if !val.is_empty() => {
                        rebuilt.push(utf8_percent_encode(val, PATH_SEGMENT_ENCODE_SET).to_string());
                        continue;
                    }
                    _ => {
                        return Err(
                            KitepostError::input(format!("缺少路径参数 :{name} 的有效值"))
                                .with_path(format!("path_params.{name}"))
                                .with_details(serde_json::json!({ "path_param": name })),
                        );
                    }
                }
            }
        }
        rebuilt.push(segment.to_string());
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..range.start]);
    out.push_str(&rebuilt.join("/"));
    out.push_str(&url[range.end..]);
    Ok(out)
}

/// Snippet path-segment encode set: encodes `/`, `?`, `#`, `%`, spaces, etc.,
/// while leaving `*` readable so `***REDACTED***` stays intact.
const SNIPPET_PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'*');

fn encode_snippet_path_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut literal_start = 0usize;
    let mut i = 0usize;
    while i < value.len() {
        if let Some(next) = skip_template_span(value, i) {
            if literal_start < i {
                out.push_str(
                    &utf8_percent_encode(&value[literal_start..i], SNIPPET_PATH_SEGMENT_ENCODE_SET)
                        .to_string(),
                );
            }
            out.push_str(&value[i..next]);
            i = next;
            literal_start = i;
            continue;
        }
        let ch = value[i..].chars().next().expect("valid char boundary");
        i += ch.len_utf8();
    }
    if literal_start < value.len() {
        out.push_str(
            &utf8_percent_encode(&value[literal_start..], SNIPPET_PATH_SEGMENT_ENCODE_SET)
                .to_string(),
        );
    }
    out
}

/// Lenient path-parameter substitution for cURL and 6-language code snippet
/// generation: substitutes enabled non-empty `path_params` with path-segment
/// encoding while keeping `{{...}}` template references and `***REDACTED***`
/// readable; unpopulated `:name` placeholders remain in place.
pub(crate) fn substitute_path_params_for_snippet(url: &str, path_params: &[Param]) -> String {
    let Some(range) = find_path_range(url) else {
        return url.to_string();
    };
    let mut values = BTreeMap::<&str, &str>::new();
    for param in path_params {
        if param.enabled && !param.key.is_empty() {
            values.insert(param.key.as_str(), param.value.as_str());
        }
    }
    if values.is_empty() {
        return url.to_string();
    }
    let path = &url[range.clone()];
    let segments = split_path_segments_outside_templates(path);
    let mut rebuilt = Vec::with_capacity(segments.len());
    for segment in segments {
        if let Some(name) = segment.strip_prefix(':') {
            if is_valid_path_param_name(name) {
                if let Some(val) = values.get(name).copied() {
                    if !val.is_empty() {
                        rebuilt.push(encode_snippet_path_segment(val));
                        continue;
                    }
                }
            }
        }
        rebuilt.push(segment.to_string());
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..range.start]);
    out.push_str(&rebuilt.join("/"));
    out.push_str(&url[range.end..]);
    out
}
