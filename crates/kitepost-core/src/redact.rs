//! Unified secret redaction.
//!
//! Sensitive values are registered once (from secret-flagged variables, runtime
//! secrets, etc.) and then applied to every string that may leave the process:
//! history snapshots, logs, reports, cURL export and JSON payloads. Variable
//! references such as `{{token}}` are never secret values themselves and stay
//! readable so templates can still be edited.

use std::collections::BTreeSet;

use percent_encoding::{
    percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS, NON_ALPHANUMERIC,
};
use serde_json::Value;
use url::{form_urlencoded, Url};

use crate::cookies::{is_sensitive_cookie, StoredCookie};
use crate::model::{
    ApiKeyLocation, Auth, Collection, Environment, Folder, FormPart, HttpOptions, Item, Param,
    ProxyConfig, Request, RequestBody, ScriptEvent, Scripts, Settings, Variable,
};

/// Placeholder substituted for every registered sensitive value.
pub const REDACTED_PLACEHOLDER: &str = "***REDACTED***";

/// WHATWG URL standard special-query percent-encode set (`http`/`https` query
/// component): C0 controls + space, `"`, `#`, `<`, `>`, `'`.
///
/// Using this set directly with [`utf8_percent_encode`] avoids the `#`
/// fragment truncation and `\t`/`\r`/`\n` stripping performed by [`Url::parse`].
const WHATWG_QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'\'');

/// RFC 3986 unreserved path-segment encode set: encodes every non-alphanumeric
/// character except `-`, `_`, `.`, `~` (so `/`, `?`, `#`, `%`, spaces, etc. are
/// percent-encoded consistently with path-parameter substitution).
pub(crate) const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// A reusable set of sensitive values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redactor {
    /// All registered secrets (original + derived URL-encoded variants) sorted
    /// by descending byte length so longer values win when one secret is a
    /// substring of another.
    secrets: Vec<String>,
    /// Original (non-derived) sensitive values registered by callers.
    raw_secrets: BTreeSet<String>,
    /// Original sensitive values whose URL/form-encoded variants have already
    /// been generated, keeping [`Self::register_url_encoded_variants_for_existing`]
    /// strictly idempotent.
    url_encoded_expanded: BTreeSet<String>,
}

impl Redactor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_values<I, S>(values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut redactor = Self::new();
        for value in values {
            redactor.register_value(value.as_ref());
        }
        redactor
    }

    fn insert_secret_entry(&mut self, value: &str) {
        if value.is_empty()
            || is_variable_reference(value)
            || self.secrets.iter().any(|existing| existing == value)
        {
            return;
        }
        self.secrets.push(value.to_string());
        self.secrets
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    }

    fn expand_url_encoded_variants(&mut self, raw: &str) {
        if !self.url_encoded_expanded.insert(raw.to_string()) {
            return;
        }
        let form_encoded: String = form_urlencoded::byte_serialize(raw.as_bytes()).collect();
        if form_encoded != raw {
            self.insert_secret_entry(&form_encoded);
        }
        let pct_encoded = utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string();
        if pct_encoded != raw && pct_encoded != form_encoded {
            self.insert_secret_entry(&pct_encoded);
        }
        let query_encoded = utf8_percent_encode(raw, WHATWG_QUERY_ENCODE_SET).to_string();
        if query_encoded != raw && query_encoded != form_encoded && query_encoded != pct_encoded {
            self.insert_secret_entry(&query_encoded);
        }
        let path_encoded = utf8_percent_encode(raw, PATH_SEGMENT_ENCODE_SET).to_string();
        if path_encoded != raw
            && path_encoded != form_encoded
            && path_encoded != pct_encoded
            && path_encoded != query_encoded
        {
            self.insert_secret_entry(&path_encoded);
        }
    }

    /// Register a sensitive value. Empty values are ignored so that redaction
    /// can never insert placeholders between every character, and pure
    /// `{{variable}}` references are never registered because they are
    /// template references rather than secret literals (registering one would
    /// corrupt unrelated history/report fields that use the same reference).
    /// Literal values that merely contain braces (for example
    /// `prefix{{x}}suffix-secret`) are still registered normally.
    pub fn register_value(&mut self, value: impl AsRef<str>) -> &mut Self {
        let value = value.as_ref();
        if value.is_empty() || is_variable_reference(value) {
            return self;
        }
        self.raw_secrets.insert(value.to_string());
        self.insert_secret_entry(value);
        self
    }

    /// Alias for [`Redactor::register_value`] with clearer intent at call sites.
    pub fn register_secret(&mut self, value: impl AsRef<str>) -> &mut Self {
        self.register_value(value)
    }

    /// Register a sensitive value together with its URL/form-encoded
    /// representations so secrets containing `+`, `/`, `=`, `@`, `#`, spaces,
    /// etc. are redacted even inside percent-encoded URLs and transport errors.
    pub fn register_url_encoded_value(&mut self, value: impl AsRef<str>) -> &mut Self {
        let raw = value.as_ref();
        if raw.is_empty() || is_variable_reference(raw) {
            return self;
        }
        self.register_value(raw);
        self.expand_url_encoded_variants(raw);
        self
    }

    /// Register URL/form-encoded variants for every original (non-derived)
    /// secret held by this redactor that has not yet been expanded.
    ///
    /// Calling this method repeatedly (for example on each request in a batch)
    /// is idempotent and never re-encodes already derived `%XX` variants.
    pub fn register_url_encoded_variants_for_existing(&mut self) -> &mut Self {
        let pending: Vec<String> = self
            .raw_secrets
            .iter()
            .filter(|secret| !self.url_encoded_expanded.contains(*secret))
            .cloned()
            .collect();
        for secret in pending {
            self.expand_url_encoded_variants(&secret);
        }
        self
    }

    /// Merge all registered secrets from another redactor while preserving
    /// original vs. derived URL-encoded tracking.
    pub fn merge(&mut self, other: &Redactor) -> &mut Self {
        for secret in &other.secrets {
            self.insert_secret_entry(secret);
        }
        for raw in &other.raw_secrets {
            self.raw_secrets.insert(raw.clone());
        }
        for expanded in &other.url_encoded_expanded {
            self.url_encoded_expanded.insert(expanded.clone());
        }
        self
    }

    /// Register the value of a variable only when it is flagged `secret`.
    pub fn register_variable(&mut self, variable: &Variable) -> &mut Self {
        if variable.secret {
            self.register_value(&variable.value);
        }
        self
    }

    pub fn register_variables<'a, I>(&mut self, variables: I) -> &mut Self
    where
        I: IntoIterator<Item = &'a Variable>,
    {
        for variable in variables {
            self.register_variable(variable);
        }
        self
    }

    /// Register secret variables from a collection and every nested folder.
    pub fn register_collection(&mut self, collection: &Collection) -> &mut Self {
        self.register_variables(&collection.variables);
        for item in &collection.items {
            self.register_item(item);
        }
        self
    }

    fn register_item(&mut self, item: &Item) {
        match item {
            Item::Folder(folder) => {
                self.register_variables(&folder.variables);
                for child in &folder.items {
                    self.register_item(child);
                }
            }
            Item::Request(request) => {
                if let Some(proxy) = request
                    .http_options
                    .as_ref()
                    .and_then(|opts| opts.proxy.as_ref())
                {
                    self.register_proxy(proxy);
                }
            }
        }
    }

    pub fn register_environment(&mut self, environment: &Environment) -> &mut Self {
        self.register_variables(&environment.variables)
    }

    /// Register proxy credentials (both the explicit `password` field and any
    /// inline password embedded in `proxy.url`).
    pub fn register_proxy(&mut self, proxy: &ProxyConfig) -> &mut Self {
        if let Some(password) = &proxy.password {
            self.register_value(password);
        }
        if let Some(raw_url) = &proxy.url {
            if let Ok(parsed) = Url::parse(raw_url.trim()) {
                if let Some(password) = parsed.password() {
                    if let Ok(decoded) = percent_decode_str(password).decode_utf8() {
                        if decoded != password {
                            self.register_value(decoded.as_ref());
                            self.insert_secret_entry(password);
                        } else {
                            self.register_value(password);
                        }
                    } else {
                        self.register_value(password);
                    }
                }
            }
        }
        self
    }

    /// Register secrets stored in workspace settings (such as custom proxy passwords).
    pub fn register_settings(&mut self, settings: &Settings) -> &mut Self {
        if let Some(proxy) = &settings.proxy {
            self.register_proxy(proxy);
        }
        self
    }

    /// Register a cookie's value when it is considered sensitive.
    pub fn register_cookie(&mut self, cookie: &StoredCookie) -> &mut Self {
        if is_sensitive_cookie(cookie) {
            self.register_value(&cookie.value);
        }
        self
    }

    pub fn register_cookies<'a, I>(&mut self, cookies: I) -> &mut Self
    where
        I: IntoIterator<Item = &'a StoredCookie>,
    {
        for cookie in cookies {
            self.register_cookie(cookie);
        }
        self
    }

    /// True when the input contains any registered sensitive value.
    pub fn contains_secret(&self, input: &str) -> bool {
        self.secrets.iter().any(|secret| input.contains(secret))
    }

    pub fn secrets(&self) -> &[String] {
        &self.secrets
    }

    /// Replace every registered sensitive value in `input` with
    /// [`REDACTED_PLACEHOLDER`]. Longest match wins; the scan is single-pass so
    /// the placeholder itself is never re-processed.
    pub fn redact(&self, input: &str) -> String {
        if self.secrets.is_empty() || input.is_empty() {
            return input.to_string();
        }
        let mut output = String::with_capacity(input.len());
        let mut index = 0usize;
        while index < input.len() {
            let rest = &input[index..];
            if let Some(secret) = self
                .secrets
                .iter()
                .find(|secret| rest.starts_with(secret.as_str()))
            {
                output.push_str(REDACTED_PLACEHOLDER);
                index += secret.len();
                continue;
            }
            // Advance by one UTF-8 scalar so multi-byte strings stay valid.
            let ch = rest
                .chars()
                .next()
                .expect("index is always on a valid char boundary");
            output.push(ch);
            index += ch.len_utf8();
        }
        output
    }

    /// Redact every string value inside a JSON value. Object keys are kept so
    /// report schemas remain machine-readable.
    pub fn redact_json(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.redact(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.redact_json(v)).collect())
            }
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (key, value) in map {
                    out.insert(key.clone(), self.redact_json(value));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
}

/// Structurally redact every cookie value inside a `Cookie` header while
/// preserving cookie names (and pure `{{variable}}` template references).
pub fn redact_cookie_header_value(value: &str, redactor: &Redactor) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = trimmed
        .split(';')
        .filter_map(|segment| {
            let segment = segment.trim();
            if segment.is_empty() {
                return None;
            }
            match segment.split_once('=') {
                Some((name, raw_val)) => {
                    let safe_name = redactor.redact(name.trim());
                    let val = raw_val.trim();
                    let safe_val = if val.is_empty() || is_variable_reference(val) {
                        val.to_string()
                    } else {
                        REDACTED_PLACEHOLDER.to_string()
                    };
                    Some(format!("{safe_name}={safe_val}"))
                }
                None => Some(REDACTED_PLACEHOLDER.to_string()),
            }
        })
        .collect();
    parts.join("; ")
}

/// Structurally redact the cookie value inside a `Set-Cookie` response header
/// while keeping the cookie name and non-secret attributes (such as `Path`,
/// `HttpOnly`, `Secure`, `SameSite`) visible for timeline diagnosis.
pub fn redact_set_cookie_header_value(value: &str, redactor: &Redactor) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut segments = trimmed.split(';');
    let mut out = Vec::new();
    if let Some(first) = segments.next() {
        let first = first.trim();
        match first.split_once('=') {
            Some((name, raw_val)) => {
                let safe_name = redactor.redact(name.trim());
                let val = raw_val.trim();
                let safe_val = if val.is_empty() {
                    String::new()
                } else {
                    REDACTED_PLACEHOLDER.to_string()
                };
                out.push(format!("{safe_name}={safe_val}"));
            }
            None if !first.is_empty() => out.push(REDACTED_PLACEHOLDER.to_string()),
            None => {}
        }
    }
    for attr in segments {
        let attr = attr.trim();
        if !attr.is_empty() {
            out.push(redactor.redact(attr));
        }
    }
    out.join("; ")
}

/// Returns true only when the whole string is a single `{{variable}}`
/// reference (whitespace trimmed). Such references are not secrets and should
/// survive history/export sanitisation.
pub fn is_variable_reference(value: &str) -> bool {
    let trimmed = value.trim();
    if !(trimmed.starts_with("{{") && trimmed.ends_with("}}")) {
        return false;
    }
    if trimmed.len() < 4 {
        return false;
    }
    let inner = &trimmed[2..trimmed.len() - 2];
    !inner.is_empty() && !inner.contains("{{") && !inner.contains("}}")
}

fn redact_secret_value(value: &str, redactor: &Redactor) -> String {
    if value.is_empty() || is_variable_reference(value) {
        return value.to_string();
    }
    let redacted = redactor.redact(value);
    if redacted != value {
        return redacted;
    }
    if value.contains("{{") && value.contains("}}") {
        // Mixed template text: keep the reference visible and only rely on
        // registered values for literal substrings.
        return redacted;
    }
    REDACTED_PLACEHOLDER.to_string()
}

fn redact_param(param: &Param, redactor: &Redactor) -> Param {
    let value = if param.secret {
        redact_secret_value(&param.value, redactor)
    } else {
        redactor.redact(&param.value)
    };
    Param {
        key: redactor.redact(&param.key),
        value,
        enabled: param.enabled,
        secret: param.secret,
    }
}

fn redact_form_part(part: &FormPart, redactor: &Redactor) -> FormPart {
    match part {
        FormPart::Field {
            key,
            value,
            enabled,
        } => FormPart::Field {
            key: redactor.redact(key),
            value: redactor.redact(value),
            enabled: *enabled,
        },
        FormPart::File {
            key,
            path,
            enabled,
            content_type,
        } => FormPart::File {
            key: redactor.redact(key),
            path: redactor.redact(path),
            enabled: *enabled,
            content_type: content_type.as_ref().map(|v| redactor.redact(v)),
        },
    }
}

fn redact_auth(auth: &Auth, redactor: &Redactor) -> Auth {
    match auth {
        Auth::Inherit => Auth::Inherit,
        Auth::None => Auth::None,
        Auth::Basic { username, password } => Auth::Basic {
            username: redactor.redact(username),
            password: redact_secret_value(password, redactor),
        },
        Auth::Bearer { token } => Auth::Bearer {
            token: redact_secret_value(token, redactor),
        },
        Auth::ApiKey {
            location,
            key,
            value,
        } => Auth::ApiKey {
            location: match location {
                ApiKeyLocation::Header => ApiKeyLocation::Header,
                ApiKeyLocation::Query => ApiKeyLocation::Query,
            },
            key: redactor.redact(key),
            value: redact_secret_value(value, redactor),
        },
    }
}

fn redact_proxy_url(raw: &str, redactor: &Redactor) -> String {
    let mut url_text = redactor.redact(raw);
    if let Ok(mut parsed) = Url::parse(url_text.trim()) {
        if let Some(password) = parsed.password() {
            if !password.is_empty() && !is_variable_reference(password) {
                let _ = parsed.set_password(Some(REDACTED_PLACEHOLDER));
                url_text = parsed.to_string();
            }
        }
    }
    url_text
}

fn redact_proxy(proxy: &ProxyConfig, redactor: &Redactor) -> ProxyConfig {
    ProxyConfig {
        mode: proxy.mode,
        url: proxy
            .url
            .as_ref()
            .map(|url| redact_proxy_url(url, redactor)),
        username: proxy.username.as_ref().map(|u| redactor.redact(u)),
        password: proxy
            .password
            .as_ref()
            .map(|p| redact_secret_value(p, redactor)),
        no_proxy: proxy.no_proxy.as_ref().map(|np| redactor.redact(np)),
    }
}

fn redact_http_options(options: &HttpOptions, redactor: &Redactor) -> HttpOptions {
    HttpOptions {
        follow_redirects: options.follow_redirects,
        max_redirects: options.max_redirects,
        verify_tls: options.verify_tls,
        proxy: options
            .proxy
            .as_ref()
            .map(|proxy| redact_proxy(proxy, redactor)),
        auto_send_cookies: options.auto_send_cookies,
        auto_store_cookies: options.auto_store_cookies,
    }
}

/// Produce a history/export-safe copy of a request snapshot:
/// - all registered secret values are replaced;
/// - secret-flagged parameters and credential literals become placeholders;
/// - pure `{{variable}}` references remain intact;
/// - scripts are redacted for accidental embedded secrets.
pub fn redact_request_snapshot(request: &Request, redactor: &Redactor) -> Request {
    let body = match &request.body {
        RequestBody::None => RequestBody::None,
        RequestBody::Raw { content_type, text } => RequestBody::Raw {
            content_type: redactor.redact(content_type),
            text: redactor.redact(text),
        },
        RequestBody::UrlEncoded { params } => RequestBody::UrlEncoded {
            params: params.iter().map(|p| redact_param(p, redactor)).collect(),
        },
        RequestBody::Multipart { parts } => RequestBody::Multipart {
            parts: parts
                .iter()
                .map(|p| redact_form_part(p, redactor))
                .collect(),
        },
        RequestBody::Binary { path, content_type } => RequestBody::Binary {
            path: redactor.redact(path),
            content_type: content_type.as_ref().map(|ct| redactor.redact(ct)),
        },
    };

    let mut scripts = request.scripts.clone();
    for event in &mut scripts.events {
        event.code = redactor.redact(&event.code);
    }

    Request {
        id: request.id,
        name: redactor.redact(&request.name),
        description: request
            .description
            .as_ref()
            .map(|description| redactor.redact(description)),
        method: request.method,
        url: redactor.redact(&request.url),
        path_params: request
            .path_params
            .iter()
            .map(|p| redact_param(p, redactor))
            .collect(),
        query: request
            .query
            .iter()
            .map(|p| redact_param(p, redactor))
            .collect(),
        headers: request
            .headers
            .iter()
            .map(|p| redact_param(p, redactor))
            .collect(),
        body,
        auth: redact_auth(&request.auth, redactor),
        scripts,
        timeout_ms: request.timeout_ms,
        http_options: request
            .http_options
            .as_ref()
            .map(|opts| redact_http_options(opts, redactor)),
    }
}

/// Returns true when every registered secret is absent from `text`.
pub fn is_redacted(text: &str, redactor: &Redactor) -> bool {
    !redactor.contains_secret(text)
}

/// Returns true when a header name typically carries authentication or session
/// credentials (used by HAR import auto-secret detection and export redaction).
pub fn is_sensitive_header_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "apikey"
            | "x-auth-token"
            | "x-access-token"
            | "x-session-token"
            | "x-csrf-token"
            | "x-xsrf-token"
            | "x-secret-key"
    ) {
        return true;
    }
    lower.contains("secret")
        || lower.contains("token")
        || lower.contains("api-key")
        || lower.contains("apikey")
        || lower.contains("password")
}

/// Redact a single sensitive header value while keeping scheme prefixes
/// (`Bearer`, `Basic`) and `{{variable}}` references legible.
pub fn redact_sensitive_header_value(name: &str, value: &str, redactor: &Redactor) -> String {
    if name.eq_ignore_ascii_case("cookie") {
        return redact_cookie_header_value(value, redactor);
    }
    if name.eq_ignore_ascii_case("set-cookie") {
        return redact_set_cookie_header_value(value, redactor);
    }
    let trimmed = value.trim();
    if trimmed.is_empty() || is_variable_reference(trimmed) {
        return value.to_string();
    }
    if name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
    {
        if let Some((scheme, rest)) = trimmed.split_once(' ') {
            let rest_trimmed = rest.trim();
            if !scheme.is_empty() && !rest_trimmed.is_empty() {
                let redacted_rest = redact_secret_value(rest_trimmed, redactor);
                return format!("{scheme} {redacted_rest}");
            }
        }
    }
    redact_secret_value(value, redactor)
}

/// Redact authentication credentials for export/documentation/non-E2EE sync.
pub fn sanitize_auth_for_export(auth: &Auth, redactor: &Redactor) -> Auth {
    redact_auth(auth, redactor)
}

fn sanitize_variables_for_export(variables: &[Variable], redactor: &Redactor) -> Vec<Variable> {
    variables
        .iter()
        .map(|variable| {
            let value = if variable.secret {
                redact_secret_value(&variable.value, redactor)
            } else {
                redactor.redact(&variable.value)
            };
            Variable {
                key: redactor.redact(&variable.key),
                value,
                enabled: variable.enabled,
                secret: variable.secret,
            }
        })
        .collect()
}

fn sanitize_scripts_for_export(scripts: &Scripts, redactor: &Redactor) -> Scripts {
    Scripts {
        events: scripts
            .events
            .iter()
            .map(|event| ScriptEvent {
                stage: event.stage,
                code: redactor.redact(&event.code),
            })
            .collect(),
    }
}

/// Sanitize a single request for export/documentation/non-E2EE sync: applies
/// [`redact_request_snapshot`] and additionally redacts sensitive auth/cookie
/// headers even when their `secret` flag was not manually checked.
pub fn sanitize_request_for_export(request: &Request, redactor: &Redactor) -> Request {
    let mut sanitized = redact_request_snapshot(request, redactor);
    for header in &mut sanitized.headers {
        if is_sensitive_header_name(&header.key) {
            header.value = redact_sensitive_header_value(&header.key, &header.value, redactor);
        }
    }
    sanitized
}

fn sanitize_folder_for_export(folder: &Folder, redactor: &Redactor) -> Folder {
    Folder {
        id: folder.id,
        name: redactor.redact(&folder.name),
        description: folder
            .description
            .as_ref()
            .map(|description| redactor.redact(description)),
        variables: sanitize_variables_for_export(&folder.variables, redactor),
        auth: redact_auth(&folder.auth, redactor),
        scripts: sanitize_scripts_for_export(&folder.scripts, redactor),
        items: sanitize_items_for_export(&folder.items, redactor),
    }
}

fn sanitize_items_for_export(items: &[Item], redactor: &Redactor) -> Vec<Item> {
    items
        .iter()
        .map(|item| match item {
            Item::Request(request) => Item::Request(sanitize_request_for_export(request, redactor)),
            Item::Folder(folder) => Item::Folder(sanitize_folder_for_export(folder, redactor)),
        })
        .collect()
}

/// Produce an export/sync-safe copy of a [`Collection`] with all secret-flagged
/// variables, credentials, proxy passwords and sensitive headers replaced by
/// [`REDACTED_PLACEHOLDER`] while keeping `{{variable}}` references intact.
pub fn sanitize_collection_for_export(
    collection: &Collection,
    extra_redactor: Option<&Redactor>,
) -> Collection {
    let mut redactor = extra_redactor.cloned().unwrap_or_default();
    redactor.register_collection(collection);
    redactor.register_url_encoded_variants_for_existing();
    Collection {
        id: collection.id,
        name: redactor.redact(&collection.name),
        description: collection
            .description
            .as_ref()
            .map(|description| redactor.redact(description)),
        variables: sanitize_variables_for_export(&collection.variables, &redactor),
        auth: redact_auth(&collection.auth, &redactor),
        scripts: sanitize_scripts_for_export(&collection.scripts, &redactor),
        items: sanitize_items_for_export(&collection.items, &redactor),
    }
}

/// Produce an export/sync-safe copy of an [`Environment`] with secret-flagged
/// variable literals replaced by [`REDACTED_PLACEHOLDER`] while keeping
/// `{{variable}}` references intact.
pub fn sanitize_environment_for_export(
    environment: &Environment,
    extra_redactor: Option<&Redactor>,
) -> Environment {
    let mut redactor = extra_redactor.cloned().unwrap_or_default();
    redactor.register_environment(environment);
    redactor.register_url_encoded_variants_for_existing();
    Environment {
        id: environment.id,
        name: redactor.redact(&environment.name),
        variables: sanitize_variables_for_export(&environment.variables, &redactor),
    }
}
