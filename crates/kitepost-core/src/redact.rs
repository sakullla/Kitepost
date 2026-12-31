//! Unified secret redaction.
//!
//! Sensitive values are registered once (from secret-flagged variables, runtime
//! secrets, etc.) and then applied to every string that may leave the process:
//! history snapshots, logs, reports, cURL export and JSON payloads. Variable
//! references such as `{{token}}` are never secret values themselves and stay
//! readable so templates can still be edited.

use serde_json::Value;

use crate::model::{
    ApiKeyLocation, Auth, Collection, Environment, FormPart, Item, Param, Request, RequestBody,
    Variable,
};

/// Placeholder substituted for every registered sensitive value.
pub const REDACTED_PLACEHOLDER: &str = "***REDACTED***";

/// A reusable set of sensitive values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redactor {
    /// Secrets sorted by descending byte length so longer values win when one
    /// secret is a substring of another.
    secrets: Vec<String>,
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

    /// Register a sensitive value. Empty values are ignored so that redaction
    /// can never insert placeholders between every character, and pure
    /// `{{variable}}` references are never registered because they are
    /// template references rather than secret literals (registering one would
    /// corrupt unrelated history/report fields that use the same reference).
    /// Literal values that merely contain braces (for example
    /// `prefix{{x}}suffix-secret`) are still registered normally.
    pub fn register_value(&mut self, value: impl AsRef<str>) -> &mut Self {
        let value = value.as_ref();
        if value.is_empty()
            || is_variable_reference(value)
            || self.secrets.iter().any(|existing| existing == value)
        {
            return self;
        }
        self.secrets.push(value.to_string());
        self.secrets
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self
    }

    /// Alias for [`Redactor::register_value`] with clearer intent at call sites.
    pub fn register_secret(&mut self, value: impl AsRef<str>) -> &mut Self {
        self.register_value(value)
    }

    /// Merge all registered secrets from another redactor.
    pub fn merge(&mut self, other: &Redactor) -> &mut Self {
        for secret in &other.secrets {
            self.register_value(secret);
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
            Item::Request(_) => {}
        }
    }

    pub fn register_environment(&mut self, environment: &Environment) -> &mut Self {
        self.register_variables(&environment.variables)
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
    }
}

/// Returns true when every registered secret is absent from `text`.
pub fn is_redacted(text: &str, redactor: &Redactor) -> bool {
    !redactor.contains_secret(text)
}
