//! Browser DevTools HAR 1.2 (`.har`) importer (R8).
//!
//! Converts HTTP entries from `log.entries` into a Kitepost [`Collection`].
//! By default:
//! - Static assets (CSS, JS, images, fonts, media, source maps) are filtered.
//! - HTTP/2 pseudo-headers (`:method`, `:path`, ...) and noisy browser/framing
//!   headers (`sec-ch-*`, `sec-fetch-*`, `upgrade-insecure-requests`, ...) are
//!   stripped.
//! - Sensitive headers (`Authorization`, `Proxy-Authorization`, `Cookie`,
//!   `X-API-Key`, `X-Auth-Token`, etc.) are automatically flagged `secret: true`.
//!
//! No network requests are made and invalid inputs or name conflicts fail
//! before any workspace file is written.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;
use uuid::Uuid;

use crate::error::{KitepostError, Result};
pub use crate::import_postman::ImportWarning;
use crate::model::{
    Auth, Collection, FormPart, HttpMethod, Item, Param, Request, RequestBody, Scripts,
};
use crate::redact::{is_sensitive_header_name, is_variable_reference};
use crate::store::{validate_collection, Workspace};

fn default_true() -> bool {
    true
}

/// Options controlling HAR 1.2 import filtering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarImportOptions {
    /// Optional explicit name for the imported collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_name: Option<String>,
    /// Skip static web assets (CSS, JS, images, fonts, media, source maps).
    #[serde(default = "default_true")]
    pub filter_static_assets: bool,
    /// Strip HTTP/2 pseudo-headers and noisy browser/transport headers.
    #[serde(default = "default_true")]
    pub strip_browser_headers: bool,
    /// Drop duplicate entries with identical method and URL (including query).
    #[serde(default)]
    pub deduplicate: bool,
}

impl Default for HarImportOptions {
    fn default() -> Self {
        Self {
            collection_name: None,
            filter_static_assets: true,
            strip_browser_headers: true,
            deduplicate: false,
        }
    }
}

/// Result of importing a HAR 1.2 document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedHar {
    pub collection: Collection,
    pub warnings: Vec<ImportWarning>,
    pub total_entries: usize,
    pub imported_entries: usize,
    pub skipped_static_assets: usize,
    pub skipped_duplicates: usize,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Parse a HAR 1.2 JSON document into a Kitepost [`Collection`].
pub fn import_har_text(text: &str, options: HarImportOptions) -> Result<ImportedHar> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(corrupt("$", "HAR 文档为空"));
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|err| corrupt("$", format!("解析 HAR JSON 失败: {err}")))?;
    import_har_value(&value, options)
}

/// Read and parse a local HAR 1.2 file.
pub fn import_har_file(
    path: impl AsRef<Path>,
    mut options: HarImportOptions,
) -> Result<ImportedHar> {
    let path = path.as_ref();
    let text = fs::read_to_string(path).map_err(|err| {
        let mut error = KitepostError::from(err);
        if error.path.is_none() {
            error.path = Some(path.display().to_string());
        }
        error
    })?;
    if options
        .collection_name
        .as_deref()
        .is_none_or(|n| n.trim().is_empty())
    {
        if let Some(stem) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            options.collection_name = Some(stem.to_string());
        }
    }
    import_har_text(&text, options)
}

/// Parse a HAR 1.2 document and atomically save the resulting collection into
/// `workspace`.
pub fn import_har_into_workspace(
    workspace: &mut Workspace,
    text: &str,
    options: HarImportOptions,
) -> Result<ImportedHar> {
    let imported = import_har_text(text, options)?;
    workspace.save_collection(imported.collection.clone())?;
    Ok(imported)
}

/// Read a local HAR 1.2 file and atomically save the resulting collection into
/// `workspace`.
pub fn import_har_file_into_workspace(
    workspace: &mut Workspace,
    path: impl AsRef<Path>,
    options: HarImportOptions,
) -> Result<ImportedHar> {
    let imported = import_har_file(path, options)?;
    workspace.save_collection(imported.collection.clone())?;
    Ok(imported)
}

// ---------------------------------------------------------------------------
// Conversion core
// ---------------------------------------------------------------------------

fn corrupt(path: impl Into<String>, message: impl Into<String>) -> KitepostError {
    let path = path.into();
    let message = message.into();
    KitepostError::corrupt_data(format!("{path}: {message}")).with_path(path)
}

fn push_warning(
    warnings: &mut Vec<ImportWarning>,
    path: impl Into<String>,
    reason: impl Into<String>,
) {
    let warning = ImportWarning::new(path, reason);
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

fn import_har_value(value: &Value, options: HarImportOptions) -> Result<ImportedHar> {
    let Some(root) = value.as_object() else {
        return Err(corrupt("$", "HAR JSON 顶层必须为对象"));
    };
    let Some(log) = root.get("log").and_then(Value::as_object) else {
        return Err(corrupt("log", "HAR 文档缺少 log 对象"));
    };
    let Some(entries) = log.get("entries").and_then(Value::as_array) else {
        return Err(corrupt("log.entries", "HAR 文档缺少 log.entries 数组"));
    };

    let mut warnings = Vec::new();
    if let Some(version) = log.get("version").and_then(Value::as_str) {
        if !version.starts_with("1.") {
            push_warning(
                &mut warnings,
                "log.version",
                format!("HAR 版本为 {version}，按 HAR 1.2 兼容解析"),
            );
        }
    }

    let total_entries = entries.len();
    let mut skipped_static_assets = 0usize;
    let mut skipped_duplicates = 0usize;
    let mut seen_dedup_keys: HashSet<(HttpMethod, String)> = HashSet::new();
    let mut items: Vec<Item> = Vec::new();
    let mut first_host: Option<String> = None;

    for (index, entry) in entries.iter().enumerate() {
        let entry_path = format!("log.entries[{index}]");
        let Some(entry_obj) = entry.as_object() else {
            push_warning(&mut warnings, entry_path, "HAR 条目不是对象，已跳过");
            continue;
        };
        let Some(req_obj) = entry_obj.get("request").and_then(Value::as_object) else {
            push_warning(
                &mut warnings,
                format!("{entry_path}.request"),
                "HAR 条目缺少 request 对象，已跳过",
            );
            continue;
        };

        let raw_url = req_obj
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if raw_url.is_empty() {
            push_warning(
                &mut warnings,
                format!("{entry_path}.request.url"),
                "请求缺少 URL，已跳过",
            );
            continue;
        }

        let parsed_url = match Url::parse(raw_url) {
            Ok(url) => url,
            Err(_) => {
                push_warning(
                    &mut warnings,
                    format!("{entry_path}.request.url"),
                    format!("无效 URL {raw_url:?}，已跳过"),
                );
                continue;
            }
        };

        let scheme = parsed_url.scheme();
        if scheme != "http" && scheme != "https" {
            push_warning(
                &mut warnings,
                format!("{entry_path}.request.url"),
                format!("非 HTTP/HTTPS 协议 ({scheme})，已跳过"),
            );
            continue;
        }

        let response_mime = entry_obj
            .get("response")
            .and_then(Value::as_object)
            .and_then(|resp| resp.get("content"))
            .and_then(Value::as_object)
            .and_then(|content| content.get("mimeType"))
            .and_then(Value::as_str);

        if options.filter_static_assets && is_static_asset(&parsed_url, response_mime) {
            skipped_static_assets += 1;
            continue;
        }

        let raw_method = req_obj
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET");
        let method = match HttpMethod::from_str(raw_method) {
            Ok(m) => m,
            Err(_) => {
                push_warning(
                    &mut warnings,
                    format!("{entry_path}.request.method"),
                    format!("不支持的 HTTP 方法 {raw_method}，已跳过"),
                );
                continue;
            }
        };

        if options.deduplicate {
            let dedup_key = (method, raw_url.to_string());
            if !seen_dedup_keys.insert(dedup_key) {
                skipped_duplicates += 1;
                continue;
            }
        }

        if first_host.is_none() {
            first_host = parsed_url.host_str().map(str::to_string);
        }

        let (base_url, query) = extract_url_and_query(&parsed_url, req_obj);
        let headers = parse_har_headers(
            req_obj,
            options.strip_browser_headers,
            &format!("{entry_path}.request"),
            &mut warnings,
        );
        let body = parse_har_body(
            req_obj.get("postData"),
            &format!("{entry_path}.request.postData"),
            &mut warnings,
        );

        let name = build_request_name(method, &parsed_url);

        items.push(Item::Request(Request {
            id: Uuid::new_v4(),
            name,
            description: None,
            method,
            url: base_url,
            path_params: Vec::new(),
            query,
            headers,
            body,
            auth: Auth::Inherit,
            scripts: Scripts::new(),
            timeout_ms: None,
            http_options: None,
        }));
    }

    let collection_name = resolve_collection_name(options.collection_name, log, first_host);
    let imported_entries = items.len();
    let collection = Collection {
        id: Uuid::new_v4(),
        name: collection_name,
        description: None,
        variables: Vec::new(),
        auth: Auth::Inherit,
        scripts: Scripts::new(),
        items,
    };
    validate_collection(&collection)?;

    Ok(ImportedHar {
        collection,
        warnings,
        total_entries,
        imported_entries,
        skipped_static_assets,
        skipped_duplicates,
    })
}

fn resolve_collection_name(
    explicit: Option<String>,
    log: &Map<String, Value>,
    first_host: Option<String>,
) -> String {
    if let Some(name) = explicit
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return name;
    }
    if let Some(title) = log
        .get("pages")
        .and_then(Value::as_array)
        .and_then(|pages| pages.first())
        .and_then(Value::as_object)
        .and_then(|page| page.get("title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        if let Ok(url) = Url::parse(title) {
            if let Some(host) = url.host_str() {
                return format!("HAR - {host}");
            }
        }
        return format!("HAR - {}", truncate_label(title, 48));
    }
    if let Some(host) = first_host {
        return format!("HAR - {host}");
    }
    "HAR 导入集合".to_string()
}

fn build_request_name(method: HttpMethod, url: &Url) -> String {
    let path = url.path();
    let display_path = if path.is_empty() { "/" } else { path };
    format!("{} {}", method.as_str(), truncate_label(display_path, 72))
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        text.to_string()
    } else {
        let prefix: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn extract_url_and_query(parsed_url: &Url, req_obj: &Map<String, Value>) -> (String, Vec<Param>) {
    let mut base = parsed_url.clone();
    base.set_query(None);
    base.set_fragment(None);
    let base_url = base.to_string();

    if let Some(qs_arr) = req_obj.get("queryString").and_then(Value::as_array) {
        if !qs_arr.is_empty() {
            let mut params = Vec::with_capacity(qs_arr.len());
            for item in qs_arr {
                if let Some(obj) = item.as_object() {
                    let key = obj
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let value = obj
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if !key.is_empty() || !value.is_empty() {
                        params.push(Param::new(key, value));
                    }
                }
            }
            return (base_url, params);
        }
    }

    let query: Vec<Param> = parsed_url
        .query_pairs()
        .map(|(k, v)| Param::new(k.into_owned(), v.into_owned()))
        .collect();
    (base_url, query)
}

fn parse_har_headers(
    req_obj: &Map<String, Value>,
    strip_browser_headers: bool,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Vec<Param> {
    let mut headers = Vec::new();
    let mut has_cookie_header = false;

    if let Some(raw_headers) = req_obj.get("headers").and_then(Value::as_array) {
        for (idx, item) in raw_headers.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let value = obj
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            if name.starts_with(':') {
                if !strip_browser_headers {
                    push_warning(
                        warnings,
                        format!("{path}.headers[{idx}]"),
                        format!("已移除 HTTP/2 伪请求头 {name}"),
                    );
                }
                continue;
            }
            if strip_browser_headers && is_browser_noise_header(name) {
                continue;
            }
            if name.eq_ignore_ascii_case("cookie") {
                has_cookie_header = true;
            }
            let secret = is_sensitive_header_name(name)
                && !value.is_empty()
                && !is_variable_reference(&value);
            headers.push(Param {
                key: name.to_string(),
                value,
                enabled: true,
                secret,
            });
        }
    }

    // If HAR omitted the Cookie header but captured structured `cookies`, synthesize one marked secret.
    if !has_cookie_header {
        if let Some(cookies) = req_obj.get("cookies").and_then(Value::as_array) {
            let pairs: Vec<String> = cookies
                .iter()
                .filter_map(Value::as_object)
                .filter_map(|c| {
                    let k = c.get("name").and_then(Value::as_str)?.trim();
                    let v = c.get("value").and_then(Value::as_str).unwrap_or("");
                    if k.is_empty() {
                        None
                    } else {
                        Some(format!("{k}={v}"))
                    }
                })
                .collect();
            if !pairs.is_empty() {
                headers.push(Param {
                    key: "Cookie".to_string(),
                    value: pairs.join("; "),
                    enabled: true,
                    secret: true,
                });
            }
        }
    }

    headers
}

fn parse_har_body(
    post_data: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> RequestBody {
    let Some(obj) = post_data.and_then(Value::as_object) else {
        return RequestBody::None;
    };

    let raw_mime = obj
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let base_mime = raw_mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let params_arr = obj.get("params").and_then(Value::as_array);
    let has_params = params_arr.is_some_and(|p| !p.is_empty());

    if base_mime == "application/x-www-form-urlencoded" && has_params {
        let mut params = Vec::new();
        if let Some(entries) = params_arr {
            for entry in entries {
                if let Some(p) = entry.as_object() {
                    let key = p
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let value = p
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if !key.is_empty() || !value.is_empty() {
                        params.push(Param::new(key, value));
                    }
                }
            }
        }
        return RequestBody::UrlEncoded { params };
    }

    if base_mime == "multipart/form-data" && has_params {
        let mut parts = Vec::new();
        if let Some(entries) = params_arr {
            for entry in entries {
                if let Some(p) = entry.as_object() {
                    let key = p
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if let Some(file_name) = p
                        .get("fileName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let content_type = p
                            .get("contentType")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        parts.push(FormPart::File {
                            key,
                            path: file_name.to_string(),
                            enabled: true,
                            content_type,
                        });
                    } else {
                        let value = p
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        parts.push(FormPart::Field {
                            key,
                            value,
                            enabled: true,
                        });
                    }
                }
            }
        }
        return RequestBody::Multipart { parts };
    }

    if let Some(text) = obj.get("text").and_then(Value::as_str) {
        if !text.is_empty() {
            let content_type = if raw_mime.is_empty() {
                "text/plain".to_string()
            } else {
                raw_mime.to_string()
            };
            return RequestBody::Raw {
                content_type,
                text: text.to_string(),
            };
        }
    }

    if !raw_mime.is_empty() {
        push_warning(
            warnings,
            path,
            format!("HAR postData ({raw_mime}) 无可用正文内容，按空请求体处理"),
        );
    }
    RequestBody::None
}

fn is_static_asset(url: &Url, response_mime: Option<&str>) -> bool {
    const STATIC_EXTENSIONS: &[&str] = &[
        ".css", ".js", ".mjs", ".cjs", ".map", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg",
        ".ico", ".bmp", ".avif", ".tif", ".tiff", ".woff", ".woff2", ".ttf", ".otf", ".eot",
        ".mp3", ".mp4", ".webm", ".ogg", ".wav", ".flac", ".m4a", ".m4v", ".avi", ".mov",
    ];
    let lower_path = url.path().to_ascii_lowercase();
    if STATIC_EXTENSIONS
        .iter()
        .any(|ext| lower_path.ends_with(ext))
    {
        return true;
    }

    if let Some(mime) = response_mime {
        let base_mime = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if base_mime.starts_with("image/")
            || base_mime.starts_with("font/")
            || base_mime.starts_with("audio/")
            || base_mime.starts_with("video/")
            || base_mime.starts_with("application/font-")
            || matches!(
                base_mime.as_str(),
                "text/css"
                    | "text/javascript"
                    | "application/javascript"
                    | "application/x-javascript"
                    | "application/ecmascript"
                    | "application/vnd.ms-fontobject"
            )
        {
            return true;
        }
    }

    false
}

fn is_browser_noise_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.starts_with("sec-ch-")
        || lower.starts_with("sec-fetch-")
        || matches!(
            lower.as_str(),
            "upgrade-insecure-requests"
                | "priority"
                | "dnt"
                | "sec-gpc"
                | "purpose"
                | "x-purpose"
                | "host"
                | "content-length"
                | "connection"
                | "accept-encoding"
                | "te"
                | "transfer-encoding"
                | "keep-alive"
        )
}
