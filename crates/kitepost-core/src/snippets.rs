//! Multi-language HTTP client code snippet generator (R13).
//!
//! Generates ready-to-run client code from a [`Request`] plus its resolved
//! effective [`Auth`] and [`Redactor`] across six targets:
//! - cURL (delegated to [`crate::curl`])
//! - JavaScript (`fetch`)
//! - Python (`requests`)
//! - Go (`net/http`)
//! - Rust (`reqwest`)
//! - Raw HTTP/1.1 request message
//!
//! By default (`SnippetOptions { redact_secrets: true }`), `{{variable}}`
//! references are preserved while secret-flagged parameters, literal
//! credentials, Cookie header values and all secrets registered in the
//! workspace/session [`Redactor`] are replaced with `***REDACTED***`.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::auth::resolve_auth;
use crate::curl::{build_full_url, encode_component, export_curl_with_context, CurlExportOptions};
use crate::error::{KitepostError, Result};
use crate::model::{
    ApiKeyLocation, Auth, Collection, Folder, FormPart, HttpMethod, Param, Request, RequestBody,
};
use crate::redact::{
    redact_cookie_header_value, redact_request_snapshot, Redactor, REDACTED_PLACEHOLDER,
};

/// Supported code snippet output targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnippetTarget {
    Curl,
    JsFetch,
    PythonRequests,
    GoNetHttp,
    RustReqwest,
    HttpRaw,
}

impl SnippetTarget {
    /// All supported snippet targets in UI display order.
    pub const ALL: [SnippetTarget; 6] = [
        SnippetTarget::Curl,
        SnippetTarget::JsFetch,
        SnippetTarget::PythonRequests,
        SnippetTarget::GoNetHttp,
        SnippetTarget::RustReqwest,
        SnippetTarget::HttpRaw,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Curl => "curl",
            Self::JsFetch => "js_fetch",
            Self::PythonRequests => "python_requests",
            Self::GoNetHttp => "go_net_http",
            Self::RustReqwest => "rust_reqwest",
            Self::HttpRaw => "http_raw",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Curl => "cURL",
            Self::JsFetch => "JavaScript (fetch)",
            Self::PythonRequests => "Python (requests)",
            Self::GoNetHttp => "Go (net/http)",
            Self::RustReqwest => "Rust (reqwest)",
            Self::HttpRaw => "HTTP (原始报文)",
        }
    }
}

impl fmt::Display for SnippetTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SnippetTarget {
    type Err = KitepostError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "curl" | "shell" => Ok(Self::Curl),
            "js_fetch" | "js" | "javascript" | "fetch" => Ok(Self::JsFetch),
            "python_requests" | "python" | "py" | "requests" => Ok(Self::PythonRequests),
            "go_net_http" | "go" | "golang" => Ok(Self::GoNetHttp),
            "rust_reqwest" | "rust" | "rs" | "reqwest" => Ok(Self::RustReqwest),
            "http_raw" | "http" | "raw" => Ok(Self::HttpRaw),
            other => Err(KitepostError::input(format!(
                "不支持的代码片段语言: {other}"
            ))),
        }
    }
}

fn default_redact_secrets() -> bool {
    true
}

/// Options controlling multi-language snippet generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetOptions {
    /// Replace secret-flagged parameters, literal credentials, cookie values
    /// and registered secrets with placeholders while keeping `{{variable}}`
    /// references intact. Defaults to `true`.
    #[serde(default = "default_redact_secrets")]
    pub redact_secrets: bool,
}

impl Default for SnippetOptions {
    fn default() -> Self {
        Self {
            redact_secrets: true,
        }
    }
}

/// Normalized request representation shared across all non-cURL emitters.
struct PreparedSnippet {
    method: HttpMethod,
    full_url: String,
    headers: Vec<(String, String)>,
    basic_auth: Option<(String, String)>,
    body: RequestBody,
    redact_secrets: bool,
}

/// Generate a code snippet for `request` using an already resolved
/// `effective_auth` and workspace/session `redactor`.
pub fn generate_snippet(
    request: &Request,
    effective_auth: &Auth,
    redactor: &Redactor,
    target: SnippetTarget,
    options: SnippetOptions,
) -> String {
    if target == SnippetTarget::Curl {
        return export_curl_with_context(
            request,
            effective_auth,
            redactor,
            CurlExportOptions {
                redact_secrets: options.redact_secrets,
            },
        );
    }

    let prepared = prepare_snippet(request, effective_auth, redactor, options);
    match target {
        SnippetTarget::Curl => unreachable!("handled above"),
        SnippetTarget::JsFetch => emit_js_fetch(&prepared),
        SnippetTarget::PythonRequests => emit_python_requests(&prepared),
        SnippetTarget::GoNetHttp => emit_go_net_http(&prepared),
        SnippetTarget::RustReqwest => emit_rust_reqwest(&prepared),
        SnippetTarget::HttpRaw => emit_http_raw(&prepared),
    }
}

/// Convenience wrapper that resolves inherited auth from `collection` and
/// `folders` (outermost → innermost) before generating the snippet.
pub fn generate_snippet_for_collection(
    collection: &Collection,
    folders: &[&Folder],
    request: &Request,
    redactor: &Redactor,
    target: SnippetTarget,
    options: SnippetOptions,
) -> String {
    let effective_auth = resolve_auth(collection, folders, request);
    generate_snippet(request, &effective_auth, redactor, target, options)
}

fn upsert_header(headers: &mut Vec<(String, String)>, name: String, value: String) {
    if let Some((_, existing_value)) = headers
        .iter_mut()
        .find(|(existing_key, _)| existing_key.eq_ignore_ascii_case(&name))
    {
        *existing_value = value;
    } else {
        headers.push((name, value));
    }
}

fn upsert_query(query: &mut Vec<Param>, key: String, value: String) {
    if let Some(existing) = query
        .iter_mut()
        .find(|param| param.enabled && param.key == key)
    {
        existing.value = value;
    } else {
        query.push(Param {
            key,
            value,
            enabled: true,
            secret: false,
        });
    }
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case(name))
}

fn prepare_snippet(
    request: &Request,
    effective_auth: &Auth,
    redactor: &Redactor,
    options: SnippetOptions,
) -> PreparedSnippet {
    let mut working = request.clone();
    working.auth = effective_auth.clone();

    let sanitized = if options.redact_secrets {
        let mut effective_redactor = redactor.clone();
        effective_redactor.register_url_encoded_variants_for_existing();
        let mut redacted = redact_request_snapshot(&working, &effective_redactor);
        for header in &mut redacted.headers {
            if header.enabled && header.key.eq_ignore_ascii_case("cookie") {
                header.value = redact_cookie_header_value(&header.value, &effective_redactor);
            }
        }
        redacted
    } else {
        working
    };

    let mut headers: Vec<(String, String)> = sanitized
        .headers
        .iter()
        .filter(|header| header.enabled && !header.key.trim().is_empty())
        .map(|header| (header.key.clone(), header.value.clone()))
        .collect();
    let mut query = sanitized.query.clone();
    let mut basic_auth = None;

    match &sanitized.auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { username, password } => {
            headers.retain(|(key, _)| !key.eq_ignore_ascii_case("authorization"));
            basic_auth = Some((username.clone(), password.clone()));
        }
        Auth::Bearer { token } => {
            upsert_header(
                &mut headers,
                "Authorization".to_string(),
                format!("Bearer {token}"),
            );
        }
        Auth::ApiKey {
            location,
            key,
            value,
        } => {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                match location {
                    ApiKeyLocation::Header => {
                        upsert_header(&mut headers, trimmed.to_string(), value.clone());
                    }
                    ApiKeyLocation::Query => {
                        upsert_query(&mut query, trimmed.to_string(), value.clone());
                    }
                }
            }
        }
    }

    match &sanitized.body {
        RequestBody::Raw { content_type, .. } => {
            if !content_type.trim().is_empty() && !has_header(&headers, "content-type") {
                headers.push(("Content-Type".to_string(), content_type.clone()));
            }
        }
        RequestBody::Multipart { .. } => {
            // Align with http::prepare_request_with_auth: drop any manual
            // Content-Type header so each client / raw HTTP emitter generates a
            // valid multipart/form-data header with its own boundary.
            headers.retain(|(key, _)| !key.eq_ignore_ascii_case("content-type"));
        }
        RequestBody::Binary { path, content_type } => {
            if !has_header(&headers, "content-type") {
                let resolved_ct = content_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|ct| !ct.is_empty())
                    .unwrap_or_else(|| crate::http::infer_binary_content_type(path));
                headers.push(("Content-Type".to_string(), resolved_ct.to_string()));
            }
        }
        RequestBody::None | RequestBody::UrlEncoded { .. } => {}
    }

    let full_url = build_full_url(&sanitized.url, &sanitized.path_params, &query);

    PreparedSnippet {
        method: sanitized.method,
        full_url,
        headers,
        basic_auth,
        body: sanitized.body,
        redact_secrets: options.redact_secrets,
    }
}

fn filename_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("file")
        .to_string()
}

fn has_duplicate_header_names(headers: &[(String, String)]) -> bool {
    for (idx, (key, _)) in headers.iter().enumerate() {
        if headers[idx + 1..]
            .iter()
            .any(|(other, _)| other.eq_ignore_ascii_case(key))
        {
            return true;
        }
    }
    false
}

fn js_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn python_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn go_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn rust_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{{{:04x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ---------------------------------------------------------------------------
// JavaScript (fetch)
// ---------------------------------------------------------------------------

fn emit_js_fetch(snippet: &PreparedSnippet) -> String {
    let mut lines: Vec<String> = Vec::new();
    let headers = &snippet.headers;

    if let RequestBody::Binary { path, .. } = &snippet.body {
        lines.push("import { readFileSync } from \"node:fs\";".to_string());
        lines.push(String::new());
        lines.push(format!("const body = readFileSync({});", js_string(path)));
    }

    let mut body_expr: Option<String> = None;
    match &snippet.body {
        RequestBody::None => {}
        RequestBody::Raw { text, .. } => {
            body_expr = Some(js_string(text));
        }
        RequestBody::UrlEncoded { params } => {
            let enabled: Vec<&Param> = params.iter().filter(|p| p.enabled).collect();
            if enabled.is_empty() {
                body_expr = Some("new URLSearchParams()".to_string());
            } else {
                lines.push("const body = new URLSearchParams([".to_string());
                for param in enabled {
                    lines.push(format!(
                        "  [{}, {}],",
                        js_string(&param.key),
                        js_string(&param.value)
                    ));
                }
                lines.push("]);".to_string());
                body_expr = Some("body".to_string());
            }
        }
        RequestBody::Multipart { parts } => {
            lines.push("const body = new FormData();".to_string());
            for part in parts.iter().filter(|part| part.is_enabled()) {
                match part {
                    FormPart::Field { key, value, .. } => {
                        lines.push(format!(
                            "body.append({}, {});",
                            js_string(key),
                            js_string(value)
                        ));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let file_name = filename_from_path(path);
                        let blob_expr = match content_type.as_deref().filter(|ct| !ct.is_empty()) {
                            Some(ct) => format!(
                                "new Blob([/* file: {} */], {{ type: {} }})",
                                path.replace("*/", "*\\/"),
                                js_string(ct)
                            ),
                            None => {
                                format!("new Blob([/* file: {} */])", path.replace("*/", "*\\/"))
                            }
                        };
                        lines.push(format!(
                            "body.append({}, {}, {});",
                            js_string(key),
                            blob_expr,
                            js_string(&file_name)
                        ));
                    }
                }
            }
            body_expr = Some("body".to_string());
        }
        RequestBody::Binary { .. } => {
            body_expr = Some("body".to_string());
        }
    }

    let basic_auth_header_expr = snippet.basic_auth.as_ref().map(|(user, pass)| {
        let creds = format!("{user}:{pass}");
        format!("`Basic ${{btoa({})}}`", js_string(&creds))
    });

    if !lines.is_empty() && !lines.last().unwrap().is_empty() {
        lines.push(String::new());
    }

    lines.push(format!(
        "const response = await fetch({}, {{",
        js_string(&snippet.full_url)
    ));
    lines.push(format!("  method: {},", js_string(snippet.method.as_str())));

    let total_headers = headers.len() + usize::from(basic_auth_header_expr.is_some());
    if total_headers > 0 {
        if has_duplicate_header_names(headers) {
            lines.push("  headers: [".to_string());
            if let Some(auth_expr) = &basic_auth_header_expr {
                lines.push(format!("    [\"Authorization\", {auth_expr}],"));
            }
            for (key, value) in headers {
                lines.push(format!("    [{}, {}],", js_string(key), js_string(value)));
            }
            lines.push("  ],".to_string());
        } else {
            lines.push("  headers: {".to_string());
            if let Some(auth_expr) = &basic_auth_header_expr {
                lines.push(format!("    \"Authorization\": {auth_expr},"));
            }
            for (key, value) in headers {
                lines.push(format!("    {}: {},", js_string(key), js_string(value)));
            }
            lines.push("  },".to_string());
        }
    }

    if let Some(expr) = body_expr {
        if expr == "body" {
            lines.push("  body,".to_string());
        } else {
            lines.push(format!("  body: {expr},"));
        }
    }

    lines.push("});".to_string());
    lines.push(String::new());
    lines.push("const text = await response.text();".to_string());
    lines.push("console.log(response.status, text);".to_string());

    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Python (requests)
// ---------------------------------------------------------------------------

fn emit_python_requests(snippet: &PreparedSnippet) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("import requests".to_string());
    lines.push(String::new());
    lines.push(format!("url = {}", python_string(&snippet.full_url)));

    let has_headers = !snippet.headers.is_empty();
    if has_headers {
        // requests accepts a dict; collapse duplicate header keys with ", ".
        let mut merged: Vec<(String, String)> = Vec::new();
        for (key, value) in &snippet.headers {
            if let Some((_, existing)) = merged
                .iter_mut()
                .find(|(existing_key, _)| existing_key.eq_ignore_ascii_case(key))
            {
                existing.push_str(", ");
                existing.push_str(value);
            } else {
                merged.push((key.clone(), value.clone()));
            }
        }
        lines.push("headers = {".to_string());
        for (key, value) in merged {
            lines.push(format!(
                "    {}: {},",
                python_string(&key),
                python_string(&value)
            ));
        }
        lines.push("}".to_string());
    }

    if let Some((user, pass)) = &snippet.basic_auth {
        lines.push(format!(
            "auth = ({}, {})",
            python_string(user),
            python_string(pass)
        ));
    }

    let mut call_args: Vec<String> =
        vec![python_string(snippet.method.as_str()), "url".to_string()];
    if has_headers {
        call_args.push("headers=headers".to_string());
    }
    if snippet.basic_auth.is_some() {
        call_args.push("auth=auth".to_string());
    }

    match &snippet.body {
        RequestBody::None => {
            lines.push(format!(
                "response = requests.request({})",
                call_args.join(", ")
            ));
        }
        RequestBody::Raw { text, .. } => {
            lines.push(format!("data = {}.encode(\"utf-8\")", python_string(text)));
            call_args.push("data=data".to_string());
            lines.push(format!(
                "response = requests.request({})",
                call_args.join(", ")
            ));
        }
        RequestBody::UrlEncoded { params } => {
            let enabled: Vec<&Param> = params.iter().filter(|p| p.enabled).collect();
            lines.push("data = [".to_string());
            for param in enabled {
                lines.push(format!(
                    "    ({}, {}),",
                    python_string(&param.key),
                    python_string(&param.value)
                ));
            }
            lines.push("]".to_string());
            call_args.push("data=data".to_string());
            lines.push(format!(
                "response = requests.request({})",
                call_args.join(", ")
            ));
        }
        RequestBody::Multipart { parts } => {
            let enabled: Vec<&FormPart> = parts.iter().filter(|p| p.is_enabled()).collect();
            lines.push("files = [".to_string());
            for part in enabled {
                match part {
                    FormPart::Field { key, value, .. } => {
                        lines.push(format!(
                            "    ({}, (None, {})),",
                            python_string(key),
                            python_string(value)
                        ));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let file_name = filename_from_path(path);
                        match content_type.as_deref().filter(|ct| !ct.is_empty()) {
                            Some(ct) => {
                                lines.push(format!(
                                    "    ({}, ({}, open({}, \"rb\"), {})),",
                                    python_string(key),
                                    python_string(&file_name),
                                    python_string(path),
                                    python_string(ct)
                                ));
                            }
                            None => {
                                lines.push(format!(
                                    "    ({}, ({}, open({}, \"rb\"))),",
                                    python_string(key),
                                    python_string(&file_name),
                                    python_string(path)
                                ));
                            }
                        }
                    }
                }
            }
            lines.push("]".to_string());
            call_args.push("files=files".to_string());
            lines.push(format!(
                "response = requests.request({})",
                call_args.join(", ")
            ));
        }
        RequestBody::Binary { path, .. } => {
            call_args.push("data=payload".to_string());
            lines.push(format!(
                "with open({}, \"rb\") as payload:",
                python_string(path)
            ));
            lines.push(format!(
                "    response = requests.request({})",
                call_args.join(", ")
            ));
        }
    }

    lines.push("print(response.status_code, response.text)".to_string());
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Go (net/http)
// ---------------------------------------------------------------------------

fn emit_go_net_http(snippet: &PreparedSnippet) -> String {
    let mut imports: Vec<&'static str> = vec!["fmt", "io", "net/http"];
    let mut body_setup: Vec<String> = Vec::new();
    let mut extra_headers: Vec<(String, String)> = Vec::new();
    let body_arg: &'static str;

    match &snippet.body {
        RequestBody::None => {
            body_arg = "nil";
        }
        RequestBody::Raw { text, .. } => {
            imports.push("strings");
            body_setup.push(format!(
                "\tpayload := strings.NewReader({})",
                go_string(text)
            ));
            body_arg = "payload";
        }
        RequestBody::UrlEncoded { params } => {
            imports.push("net/url");
            imports.push("strings");
            body_setup.push("\tform := url.Values{}".to_string());
            for param in params.iter().filter(|p| p.enabled) {
                body_setup.push(format!(
                    "\tform.Add({}, {})",
                    go_string(&param.key),
                    go_string(&param.value)
                ));
            }
            body_setup.push("\tpayload := strings.NewReader(form.Encode())".to_string());
            if !has_header(&snippet.headers, "content-type") {
                extra_headers.push((
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                ));
            }
            body_arg = "payload";
        }
        RequestBody::Multipart { parts } => {
            imports.push("bytes");
            imports.push("mime/multipart");
            let enabled: Vec<&FormPart> = parts.iter().filter(|p| p.is_enabled()).collect();
            let has_files = enabled
                .iter()
                .any(|part| matches!(part, FormPart::File { .. }));
            if has_files {
                imports.push("os");
                imports.push("path/filepath");
            }
            body_setup.push("\tvar payload bytes.Buffer".to_string());
            body_setup.push("\twriter := multipart.NewWriter(&payload)".to_string());
            for (index, part) in enabled.iter().enumerate() {
                match part {
                    FormPart::Field { key, value, .. } => {
                        body_setup.push(format!(
                            "\tif err := writer.WriteField({}, {}); err != nil {{\n\t\tpanic(err)\n\t}}",
                            go_string(key),
                            go_string(value)
                        ));
                    }
                    FormPart::File { key, path, .. } => {
                        let fvar = format!("file{index}");
                        let pvar = format!("part{index}");
                        body_setup.push(format!(
                            "\t{fvar}, err := os.Open({})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer {fvar}.Close()",
                            go_string(path)
                        ));
                        body_setup.push(format!(
                            "\t{pvar}, err := writer.CreateFormFile({}, filepath.Base({}))\n\tif err != nil {{\n\t\tpanic(err)\n\t}}",
                            go_string(key),
                            go_string(path)
                        ));
                        body_setup.push(format!(
                            "\tif _, err := io.Copy({pvar}, {fvar}); err != nil {{\n\t\tpanic(err)\n\t}}"
                        ));
                    }
                }
            }
            body_setup
                .push("\tif err := writer.Close(); err != nil {\n\t\tpanic(err)\n\t}".to_string());
            body_arg = "&payload";
        }
        RequestBody::Binary { path, .. } => {
            imports.push("os");
            body_setup.push(format!(
                "\tpayload, err := os.Open({})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer payload.Close()",
                go_string(path)
            ));
            body_arg = "payload";
        }
    }

    imports.sort();
    imports.dedup();

    let mut lines: Vec<String> = Vec::new();
    lines.push("package main".to_string());
    lines.push(String::new());
    lines.push("import (".to_string());
    for pkg in imports {
        lines.push(format!("\t\"{pkg}\""));
    }
    lines.push(")".to_string());
    lines.push(String::new());
    lines.push("func main() {".to_string());
    lines.extend(body_setup);
    lines.push(format!(
        "\treq, err := http.NewRequest({}, {}, {})",
        go_string(snippet.method.as_str()),
        go_string(&snippet.full_url),
        body_arg
    ));
    lines.push("\tif err != nil {\n\t\tpanic(err)\n\t}".to_string());

    if let Some((user, pass)) = &snippet.basic_auth {
        lines.push(format!(
            "\treq.SetBasicAuth({}, {})",
            go_string(user),
            go_string(pass)
        ));
    }

    for (key, value) in snippet.headers.iter().chain(extra_headers.iter()) {
        lines.push(format!(
            "\treq.Header.Add({}, {})",
            go_string(key),
            go_string(value)
        ));
    }

    if matches!(snippet.body, RequestBody::Multipart { .. })
        && !has_header(&snippet.headers, "content-type")
    {
        lines.push("\treq.Header.Set(\"Content-Type\", writer.FormDataContentType())".to_string());
    }

    lines.push(String::new());
    lines.push("\tresp, err := (&http.Client{}).Do(req)".to_string());
    lines.push("\tif err != nil {\n\t\tpanic(err)\n\t}".to_string());
    lines.push("\tdefer resp.Body.Close()".to_string());
    lines.push(String::new());
    lines.push("\tbody, err := io.ReadAll(resp.Body)".to_string());
    lines.push("\tif err != nil {\n\t\tpanic(err)\n\t}".to_string());
    lines.push("\tfmt.Println(resp.StatusCode, string(body))".to_string());
    lines.push("}".to_string());

    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Rust (reqwest)
// ---------------------------------------------------------------------------

fn emit_rust_reqwest(snippet: &PreparedSnippet) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("use reqwest::{Client, Method};".to_string());
    if matches!(snippet.body, RequestBody::Multipart { .. }) {
        lines.push("use reqwest::multipart;".to_string());
    }
    lines.push(String::new());
    lines.push("#[tokio::main]".to_string());
    lines.push("async fn main() -> Result<(), Box<dyn std::error::Error>> {".to_string());
    lines.push("    let client = Client::new();".to_string());

    let mut body_chain: Option<String> = None;
    match &snippet.body {
        RequestBody::None => {}
        RequestBody::Raw { text, .. } => {
            body_chain = Some(format!("        .body({})", rust_string(text)));
        }
        RequestBody::UrlEncoded { params } => {
            let enabled: Vec<&Param> = params.iter().filter(|p| p.enabled).collect();
            if enabled.is_empty() {
                lines.push("    let form: &[(&str, &str)] = &[];".to_string());
            } else {
                lines.push("    let form: &[(&str, &str)] = &[".to_string());
                for param in enabled {
                    lines.push(format!(
                        "        ({}, {}),",
                        rust_string(&param.key),
                        rust_string(&param.value)
                    ));
                }
                lines.push("    ];".to_string());
            }
            body_chain = Some("        .form(form)".to_string());
        }
        RequestBody::Multipart { parts } => {
            let enabled: Vec<&FormPart> = parts.iter().filter(|p| p.is_enabled()).collect();
            lines.push("    let mut form = multipart::Form::new();".to_string());
            for (index, part) in enabled.iter().enumerate() {
                match part {
                    FormPart::Field { key, value, .. } => {
                        lines.push(format!(
                            "    form = form.text({}, {});",
                            rust_string(key),
                            rust_string(value)
                        ));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let file_name = filename_from_path(path);
                        let pvar = format!("part_{index}");
                        lines.push(format!(
                            "    let mut {pvar} = multipart::Part::bytes(std::fs::read({})?).file_name({});",
                            rust_string(path),
                            rust_string(&file_name)
                        ));
                        if let Some(ct) = content_type.as_deref().filter(|ct| !ct.is_empty()) {
                            lines.push(format!(
                                "    {pvar} = {pvar}.mime_str({})?;",
                                rust_string(ct)
                            ));
                        }
                        lines.push(format!(
                            "    form = form.part({}, {pvar});",
                            rust_string(key)
                        ));
                    }
                }
            }
            body_chain = Some("        .multipart(form)".to_string());
        }
        RequestBody::Binary { path, .. } => {
            lines.push(format!(
                "    let payload = std::fs::read({})?;",
                rust_string(path)
            ));
            body_chain = Some("        .body(payload)".to_string());
        }
    }

    lines.push(format!(
        "    let response = client\n        .request(Method::{}, {})",
        snippet.method.as_str(),
        rust_string(&snippet.full_url)
    ));

    if let Some((user, pass)) = &snippet.basic_auth {
        lines.push(format!(
            "        .basic_auth({}, Some({}))",
            rust_string(user),
            rust_string(pass)
        ));
    }

    for (key, value) in &snippet.headers {
        lines.push(format!(
            "        .header({}, {})",
            rust_string(key),
            rust_string(value)
        ));
    }

    if let Some(chain) = body_chain {
        lines.push(chain);
    }

    lines.push("        .send()".to_string());
    lines.push("        .await?;".to_string());
    lines.push(String::new());
    lines.push("    println!(\"{} {}\", response.status(), response.text().await?);".to_string());
    lines.push("    Ok(())".to_string());
    lines.push("}".to_string());

    lines.join("\n")
}

// ---------------------------------------------------------------------------
// HTTP (raw wire message)
// ---------------------------------------------------------------------------

fn sanitize_http_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn strip_userinfo(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

fn split_authority_and_target(after_scheme: &str) -> (Option<String>, String) {
    let slash_idx = after_scheme.find('/');
    let query_idx = after_scheme.find('?');
    let (authority, target) = match (slash_idx, query_idx) {
        (Some(s), Some(q)) if q < s => (&after_scheme[..q], format!("/{}", &after_scheme[q..])),
        (Some(s), _) => (&after_scheme[..s], after_scheme[s..].to_string()),
        (None, Some(q)) => (&after_scheme[..q], format!("/{}", &after_scheme[q..])),
        (None, None) => (after_scheme, "/".to_string()),
    };
    let host = strip_userinfo(authority);
    ((!host.is_empty()).then(|| host.to_string()), target)
}

fn split_http_host_and_target(raw_url: &str) -> (Option<String>, String) {
    let trimmed = raw_url.trim();
    let without_fragment = trimmed
        .split_once('#')
        .map_or(trimmed, |(before, _)| before);

    if !without_fragment.contains("{{") {
        if let Ok(parsed) = Url::parse(without_fragment) {
            let host = parsed.host_str().map(|h| match parsed.port() {
                Some(port) => format!("{h}:{port}"),
                None => h.to_string(),
            });
            let mut target = parsed.path().to_string();
            if target.is_empty() {
                target.push('/');
            }
            if let Some(query) = parsed.query() {
                target.push('?');
                target.push_str(query);
            }
            return (host, target);
        }
    }

    // Handle template URLs (such as `https://api.example.com/users/{{id}}` or
    // `https://user:pass@{{host}}/items?a=1`) without percent-encoding `{{...}}`
    // and without leaking userinfo into the Host header.
    if let Some((scheme, after_scheme)) = without_fragment.split_once("://") {
        if !scheme.is_empty() && !scheme.contains(['/', '?', '#', ' ', '@']) {
            return split_authority_and_target(after_scheme);
        }
    }

    if without_fragment.starts_with("{{") {
        if let Some(close_idx) = without_fragment.find("}}") {
            let after_var = &without_fragment[close_idx + 2..];
            if after_var.is_empty()
                || after_var.starts_with('/')
                || after_var.starts_with('?')
                || after_var.starts_with(':')
                || after_var.starts_with('@')
            {
                return split_authority_and_target(without_fragment);
            }
            let var_host = &without_fragment[..close_idx + 2];
            return (Some(var_host.to_string()), format!("/{after_var}"));
        }
    }

    let target = if without_fragment.is_empty() {
        "/".to_string()
    } else if without_fragment.starts_with('/') {
        without_fragment.to_string()
    } else {
        format!("/{without_fragment}")
    };
    (None, target)
}

fn emit_http_raw(snippet: &PreparedSnippet) -> String {
    let (host, target) = split_http_host_and_target(&snippet.full_url);
    let mut headers: Vec<(String, String)> = Vec::new();

    if let Some(host_val) = host {
        if !has_header(&snippet.headers, "host") {
            headers.push(("Host".to_string(), sanitize_http_line(&host_val)));
        }
    }

    if let Some((user, pass)) = &snippet.basic_auth {
        let auth_val = if snippet.redact_secrets {
            if (user.contains("{{") || pass.contains("{{"))
                && !user.contains(REDACTED_PLACEHOLDER)
                && !pass.contains(REDACTED_PLACEHOLDER)
            {
                format!("Basic {user}:{pass}")
            } else {
                format!("Basic {REDACTED_PLACEHOLDER}")
            }
        } else if user.contains("{{") || pass.contains("{{") {
            format!("Basic {user}:{pass}")
        } else {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
            format!("Basic {encoded}")
        };
        headers.push(("Authorization".to_string(), sanitize_http_line(&auth_val)));
    }

    for (key, value) in &snippet.headers {
        headers.push((sanitize_http_line(key), sanitize_http_line(value)));
    }

    let body_text = match &snippet.body {
        RequestBody::None => None,
        RequestBody::Raw { text, .. } => Some(text.clone()),
        RequestBody::UrlEncoded { params } => {
            if !has_header(&headers, "content-type") {
                headers.push((
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                ));
            }
            let pairs: Vec<String> = params
                .iter()
                .filter(|p| p.enabled)
                .map(|p| {
                    format!(
                        "{}={}",
                        encode_component(&p.key),
                        encode_component(&p.value)
                    )
                })
                .collect();
            Some(pairs.join("&"))
        }
        RequestBody::Multipart { parts } => {
            const BOUNDARY: &str = "----KitepostBoundary";
            if !has_header(&headers, "content-type") {
                headers.push((
                    "Content-Type".to_string(),
                    format!("multipart/form-data; boundary={BOUNDARY}"),
                ));
            }
            let mut body = String::new();
            for part in parts.iter().filter(|p| p.is_enabled()) {
                body.push_str(&format!("--{BOUNDARY}\r\n"));
                match part {
                    FormPart::Field { key, value, .. } => {
                        body.push_str(&format!(
                            "Content-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                            sanitize_http_line(key).replace('"', "\\\""),
                            value
                        ));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let file_name = filename_from_path(path);
                        body.push_str(&format!(
                            "Content-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\n",
                            sanitize_http_line(key).replace('"', "\\\""),
                            sanitize_http_line(&file_name).replace('"', "\\\"")
                        ));
                        let ct = content_type
                            .as_deref()
                            .filter(|v| !v.trim().is_empty())
                            .unwrap_or("application/octet-stream");
                        body.push_str(&format!("Content-Type: {}\r\n\r\n", sanitize_http_line(ct)));
                        body.push_str(&format!("<binary file: {path}>\r\n"));
                    }
                }
            }
            body.push_str(&format!("--{BOUNDARY}--"));
            Some(body)
        }
        RequestBody::Binary { path, .. } => {
            if !has_header(&headers, "content-type") {
                headers.push((
                    "Content-Type".to_string(),
                    crate::http::infer_binary_content_type(path).to_string(),
                ));
            }
            Some(format!("<binary file: {path}>"))
        }
    };

    let mut out = format!(
        "{} {} HTTP/1.1",
        snippet.method.as_str(),
        sanitize_http_line(&target)
    );
    for (key, value) in headers {
        out.push_str(&format!("\r\n{key}: {value}"));
    }
    if let Some(body) = body_text {
        out.push_str("\r\n\r\n");
        out.push_str(&body);
    }
    out
}
