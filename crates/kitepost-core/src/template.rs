//! Variable template resolution (`{{name}}`) with recursion and cycle
//! detection.
//!
//! Resolution supports the full request model surface: URL, query parameters,
//! request headers, request body (raw / urlencoded / multipart) and the
//! effective authentication fields. Variables are resolved recursively
//! (`a = "{{b}}"`), cycles and excessive nesting are reported as template
//! errors, and missing variables are collected together with their field
//! location so callers can block the send and show every problem at once.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{ErrorKind, KitepostError, Result};
use crate::model::{
    Auth, Collection, Environment, Folder, FormPart, Param, Request, RequestBody, Variable,
};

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
                    match lookup.lookup(name) {
                        None => {
                            if !missing.iter().any(|existing| existing == name) {
                                missing.push(name.to_string());
                            }
                            out.push_str(&input[index..close + 2]);
                        }
                        Some(value) => {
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
                            let resolved = resolve_inner(&value, lookup, stack, missing)?;
                            stack.pop();
                            out.push_str(&resolved);
                        }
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
    let resolved = resolve_inner(input, lookup, &mut stack, &mut missing)?;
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
        let resolved = resolve_inner(input, self.scope, &mut stack, &mut names)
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
    let mut resolver = RequestResolver {
        scope,
        missing: Vec::new(),
    };

    let url = resolver.field(&request.url, VariableLocation::Url, "url")?;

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
                Some(ct) => Some(resolver.field(
                    ct,
                    VariableLocation::Body,
                    "body.content_type",
                )?),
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

    Ok(Request {
        id: request.id,
        name: request.name.clone(),
        description: request.description.clone(),
        method: request.method,
        url,
        query,
        headers,
        body,
        auth,
        scripts: request.scripts.clone(),
        timeout_ms: request.timeout_ms,
        http_options: request.http_options.clone(),
    })
}
